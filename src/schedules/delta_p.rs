//! Response-reinforcer contingency schedule (Hammond, 1980).
//!
//! The session is divided into a repeating cycle of fixed length. At the
//! end of each cycle a reinforcer is delivered with one probability if at
//! least one response occurred during the cycle, and with a second,
//! independent probability if none did:
//!
//! ```text
//! delta_p = p(reinforcer | response) - p(reinforcer | no response)
//! ```
//!
//! `delta_p` is positive when responding raises the probability of
//! reinforcement, zero when responding makes no difference, and negative
//! when responding lowers it. The cycles are not signaled.
//!
//! Hammond (1980) used a 1-sec cycle, and decided the reinforcers of each
//! cycle in advance on a two-channel paper tape (one channel for cycles
//! with a response, one for cycles without). Here one random number is
//! drawn per cycle and compared with the probability that applies, which
//! gives each cycle the same probabilities. With `p_nor == 0` the
//! procedure is a random-interval schedule in the sense of Hammond (1980):
//! a cycle of length T, and a probability for the cycles with a response.
//! It is not [`crate::schedules::RI`], which draws exponential intervals
//! and holds an arranged reinforcer until the next response.
//!
//! # References
//!
//! - Hammond, L. J. (1980). The effect of contingency upon the appetitive
//!   conditioning of free-operant behavior. *Journal of the Experimental
//!   Analysis of Behavior*, 34(3), 297-304.
//!   <https://doi.org/10.1901/jeab.1980.34-297>

#[allow(unused_imports)]
use crate::prelude::*;

use crate::constants::{MAX_TRIALS_PER_STEP, TIME_TOL};
use crate::helpers::py_random::PyRandom;

use crate::{
    errors::ContingencyError,
    helpers::checks::{check_event, check_time},
    schedule::{Schedule, Wake},
    types::{MetaValue, Outcome, Reinforcer, ResponseEvent},
    Result,
};

/// The boundary tolerance as a fraction of the cycle. It has to absorb the
/// rounding error of a clock that adds ticks up, which grows over a session.
const BOUNDARY_TOL: f64 = 1e-6;

/// The coarsest clock that is accepted, as a fraction of the cycle.
const COARSEST_CLOCK: f64 = 1e-3;

/// The spacing of `f64` values at `x`, as Python's `math.ulp`: the gap
/// from `|x|` to the next larger value (to the next smaller one at the
/// largest finite value). `x` must be finite.
fn ulp(x: f64) -> f64 {
    let a = f64::from_bits(x.to_bits() & !(1u64 << 63));
    if a == f64::MAX {
        a - f64::from_bits(a.to_bits() - 1)
    } else {
        f64::from_bits(a.to_bits() + 1) - a
    }
}

fn probability(name: &str, value: f64) -> Result<f64> {
    if (0.0..=1.0).contains(&value) {
        Ok(value)
    } else {
        Err(ContingencyError::Config(format!(
            "DeltaP requires {name} in [0, 1], got {value}"
        )))
    }
}

/// Reinforce each cycle with a probability that depends on responding in it.
///
/// The first [`Schedule::step`] anchors the cycles: cycle `k` covers
/// `[start + k * interval, start + (k + 1) * interval)`, so a response
/// exactly on a boundary belongs to the cycle that begins there. Times
/// within `1e-6 * interval` before a boundary are read as the boundary.
/// A `now` whose floating-point spacing exceeds `1e-3 * interval` is a
/// [`ContingencyError::State`]. A response on any operandum counts, and
/// more than one response in a cycle has the effect of one.
///
/// A cycle is decided on the first step at or after its end, and the
/// reinforcer carries the time of that step. Tick the schedule at the
/// cycle ends; the response on a step that closes a cycle does not take
/// part in the decision for that cycle. One random number
/// (`random.Random(seed).random()` through [`PyRandom`]) is drawn per
/// cycle whatever the responses were, so two sessions with the same
/// `seed` use the same number in the same cycle.
///
/// A step that arrives late decides every cycle that has ended (cycles
/// after the first had no response, because a response is a step) but
/// delivers at most one reinforcer, as the time-based schedules do; its
/// work is proportional to the number of cycles that ended. The `meta`
/// of a reinforced [`Outcome`] has `cycle` (index of the first cycle
/// reinforced on this step), `cycle_responded` (whether that cycle had a
/// response) and `cycles_due` (the number of cycles that called for a
/// reinforcer on this step; above 1 means that reinforcers were lost to
/// late stepping).
///
/// [`Self::reset`] restores the RNG to the state it had at construction,
/// so the draw sequence replays bit-identically, also without a seed.
/// [`Schedule::restart`] goes on with the draws and times the next cycle
/// from the reinforcer.
#[derive(Debug, Clone)]
pub struct DeltaP {
    interval: f64,
    p_r: f64,
    p_nor: f64,
    tol: f64,
    initial_rng: PyRandom,
    rng: PyRandom,
    start: Option<f64>,
    cycle: u64,
    responded: bool,
    last_now: Option<f64>,
}

impl DeltaP {
    /// Construct a DeltaP schedule with cycle length `interval`, the
    /// probability `p_r` for a cycle with a response and `p_nor` for a
    /// cycle without one.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `interval` is not finite
    /// and `> 0`, or a probability is outside `[0, 1]`.
    pub fn new(interval: f64, p_r: f64, p_nor: f64, seed: Option<u64>) -> Result<Self> {
        if !(interval.is_finite() && interval > 0.0) {
            return Err(ContingencyError::Config(format!(
                "DeltaP requires a finite interval > 0, got {interval}"
            )));
        }
        let p_r = probability("p_r", p_r)?;
        let p_nor = probability("p_nor", p_nor)?;
        let initial_rng = PyRandom::from_optional_seed(seed);
        Ok(Self {
            interval,
            p_r,
            p_nor,
            tol: interval * BOUNDARY_TOL,
            rng: initial_rng.clone(),
            initial_rng,
            start: None,
            cycle: 0,
            responded: false,
            last_now: None,
        })
    }

    /// The cycle length.
    pub fn interval(&self) -> f64 {
        self.interval
    }

    /// Probability of a reinforcer for a cycle with a response.
    pub fn p_r(&self) -> f64 {
        self.p_r
    }

    /// Probability of a reinforcer for a cycle without a response.
    pub fn p_nor(&self) -> f64 {
        self.p_nor
    }

    /// The programmed contingency, `p_r - p_nor`.
    pub fn delta_p(&self) -> f64 {
        self.p_r - self.p_nor
    }

    fn check(&self, now: f64, event: Option<&ResponseEvent>) -> Result<()> {
        if !now.is_finite() {
            return Err(ContingencyError::State(format!(
                "DeltaP requires a finite now, got {now}"
            )));
        }
        if self.is_coarse(now) {
            return Err(ContingencyError::State(format!(
                "DeltaP cannot resolve a cycle of {} at now={now}",
                self.interval
            )));
        }
        check_time(now, self.last_now)?;
        // `check_event` lets a NaN event time through (every comparison
        // with NaN is false); contingency-py's DeltaP rejects it.
        if let Some(ev) = event {
            if ev.time.is_nan() {
                return Err(ContingencyError::State(format!(
                    "event.time ({}) must equal now ({now})",
                    ev.time
                )));
            }
        }
        check_event(now, event)
    }

    /// Whether the clock cannot tell the cycles apart at `now`.
    fn is_coarse(&self, now: f64) -> bool {
        ulp(now) > self.interval * COARSEST_CLOCK
    }

    /// When the cycle at `index` ends. Computed from the index, not by
    /// adding up intervals, so that rounding errors do not accumulate.
    fn end_of(&self, index: u64, start: f64) -> f64 {
        start + ((index + 1) as f64) * self.interval - self.tol
    }

    /// Each cycle takes a draw, so a step has to end.
    fn check_cycles(&self, now: f64) -> Result<()> {
        let too_many = |start| now >= self.end_of(self.cycle + MAX_TRIALS_PER_STEP, start);
        if self.start.is_some_and(too_many) {
            return Err(ContingencyError::State(format!(
                "a step to {now} passes more than {MAX_TRIALS_PER_STEP} cycles of DeltaP"
            )));
        }
        Ok(())
    }

    /// Decide every cycle that has ended by `now`.
    fn close_cycles(&mut self, start: f64, now: f64) -> Outcome {
        let mut due: i64 = 0;
        let mut first: Option<(u64, bool)> = None;
        while now >= self.end_of(self.cycle, start) {
            let probability = if self.responded { self.p_r } else { self.p_nor };
            if self.rng.random() < probability {
                due += 1;
                if first.is_none() {
                    first = Some((self.cycle, self.responded));
                }
            }
            self.cycle += 1;
            self.responded = false;
        }
        match first {
            None => Outcome::empty(),
            Some((cycle, responded)) => Outcome::reinforced(Reinforcer::at(now))
                .with_meta("cycle", MetaValue::Int(cycle as i64))
                .with_meta("cycle_responded", MetaValue::Bool(responded))
                .with_meta("cycles_due", MetaValue::Int(due)),
        }
    }
}

impl Schedule for DeltaP {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        self.check(now, event)?;
        self.check_cycles(now)?;
        let start = *self.start.get_or_insert(now);
        self.last_now = Some(now);
        let outcome = self.close_cycles(start, now);
        if event.is_some() {
            self.responded = true;
        }
        Ok(outcome)
    }

    fn wake(&self) -> Wake {
        // The cycles count from the first step.
        let Some(start) = self.start else {
            return Wake::EVERY;
        };
        let end = self.end_of(self.cycle, start);
        if self.is_coarse(end) {
            // A step on such a clock is an error.
            return Wake::EVERY;
        }
        Wake {
            time: end,
            after: u64::MAX,
        }
    }

    fn missed(&mut self, last: f64, responses: u64) {
        self.last_now = Some(last);
        self.responded |= responses > 0;
    }

    fn reset(&mut self) {
        self.rng = self.initial_rng.clone();
        self.start = None;
        self.cycle = 0;
        self.responded = false;
        self.last_now = None;
    }

    /// Go on with the draws and time the next cycle from `now`. After its
    /// own reinforcer (`reinforced`) a response on that step already
    /// belongs to the next cycle; otherwise it earned the reinforcer. A
    /// [`crate::schedules::Conjunctive`] may deliver later than that step,
    /// and the response then belongs to neither.
    fn restart(&mut self, now: f64, reinforced: bool) {
        let held = self.last_now.is_some_and(|last| now - last > TIME_TOL);
        self.start = Some(now);
        self.cycle = 0;
        self.responded &= reinforced && !held;
        self.last_now = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(t: f64) -> ResponseEvent {
        ResponseEvent::new(t)
    }

    #[test]
    fn rejects_bad_parameters() {
        assert!(DeltaP::new(0.0, 0.5, 0.5, Some(0)).is_err());
        assert!(DeltaP::new(f64::INFINITY, 0.5, 0.5, Some(0)).is_err());
        assert!(DeltaP::new(f64::NAN, 0.5, 0.5, Some(0)).is_err());
        assert!(DeltaP::new(1.0, 1.5, 0.5, Some(0)).is_err());
        assert!(DeltaP::new(1.0, 0.5, -0.1, Some(0)).is_err());
        assert!(DeltaP::new(1.0, f64::NAN, 0.5, Some(0)).is_err());
        assert!(DeltaP::new(1.0, 0.0, 1.0, Some(0)).is_ok());
    }

    #[test]
    fn p_nor_zero_reinforces_only_cycles_with_a_response() {
        let mut s = DeltaP::new(1.0, 1.0, 0.0, Some(5)).unwrap();
        assert!(!s.step(0.0, None).unwrap().reinforced);
        assert!(!s.step(1.0, None).unwrap().reinforced);
        assert!(!s.step(1.5, Some(&response(1.5))).unwrap().reinforced);
        let out = s.step(2.0, None).unwrap();
        assert!(out.reinforced);
        assert_eq!(out.meta.get("cycle"), Some(&MetaValue::Int(1)));
        assert_eq!(
            out.meta.get("cycle_responded"),
            Some(&MetaValue::Bool(true))
        );
        assert!(!s.step(3.0, None).unwrap().reinforced);
    }

    #[test]
    fn late_step_delivers_one_and_counts_the_cycles_due() {
        let mut s = DeltaP::new(1.0, 1.0, 1.0, Some(5)).unwrap();
        s.step(0.0, None).unwrap();
        let out = s.step(3.5, None).unwrap();
        assert!(out.reinforced);
        assert_eq!(out.reinforcer.as_ref().map(|r| r.time), Some(3.5));
        assert_eq!(out.meta.get("cycle"), Some(&MetaValue::Int(0)));
        assert_eq!(out.meta.get("cycles_due"), Some(&MetaValue::Int(3)));
    }

    #[test]
    fn reset_replays_the_same_draws_without_a_seed() {
        let mut s = DeltaP::new(1.0, 0.5, 0.5, None).unwrap();
        let run = |s: &mut DeltaP| {
            (0..200)
                .map(|i| s.step(i as f64, None).unwrap().reinforced)
                .collect::<Vec<_>>()
        };
        let first = run(&mut s);
        s.reset();
        assert_eq!(first, run(&mut s));
    }

    #[test]
    fn rejects_a_clock_too_coarse_for_the_cycle() {
        let mut s = DeltaP::new(1e-6, 0.5, 0.5, Some(1)).unwrap();
        assert!(matches!(s.step(1e7, None), Err(ContingencyError::State(_))));
        let mut s = DeltaP::new(1e-6, 0.5, 0.5, Some(1)).unwrap();
        assert!(s.step(1e6, None).is_ok());
        let mut s = DeltaP::new(1.0, 0.5, 0.5, Some(1)).unwrap();
        assert!(matches!(
            s.step(f64::NAN, None),
            Err(ContingencyError::State(_))
        ));
    }

    #[test]
    fn rejects_an_event_off_now_and_does_not_count_it() {
        for bad in [0.4, f64::NAN] {
            let mut s = DeltaP::new(1.0, 1.0, 0.0, Some(1)).unwrap();
            s.step(0.0, None).unwrap();
            let ev = ResponseEvent::new(bad);
            assert!(matches!(
                s.step(0.5, Some(&ev)),
                Err(ContingencyError::State(_))
            ));
            assert!(!s.step(1.0, None).unwrap().reinforced);
        }
    }

    #[test]
    fn reset_clears_the_anchor_and_the_response_mark() {
        let mut s = DeltaP::new(1.0, 1.0, 0.0, Some(1)).unwrap();
        s.step(0.0, None).unwrap();
        s.step(0.5, Some(&response(0.5))).unwrap();
        s.reset();
        s.step(10.0, None).unwrap();
        assert!(!s.step(11.0, None).unwrap().reinforced);
    }

    #[test]
    fn ulp_matches_python() {
        // math.ulp(1.0) == 2**-52, math.ulp(0.0) == 5e-324
        assert_eq!(ulp(1.0), f64::EPSILON);
        assert_eq!(ulp(-1.0), f64::EPSILON);
        assert_eq!(ulp(0.0), f64::from_bits(1));
        assert_eq!(
            ulp(f64::MAX),
            f64::MAX - f64::from_bits(f64::MAX.to_bits() - 1)
        );
    }
}
