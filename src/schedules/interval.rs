//! Interval-family reinforcement schedules: FI, VI, RI, LimitedHold.
//!
//! In interval schedules a reinforcer becomes available only after a
//! specified amount of time has elapsed since the last reinforcement.
//! The subject must emit at least one response after the interval
//! elapses to actually obtain the reinforcer — this distinguishes
//! interval schedules from *time* schedules (FT/VT/RT), where the
//! reinforcer is delivered automatically on interval expiry regardless
//! of behaviour.
//!
//! Port of `contingency.schedules.interval` in Python. The condition
//! preserved from the Swift original is
//! `numOfResponses > previousNumOfResponses AND elapsed >= interval`:
//! reinforcement is produced only on the *response* that is both
//! emitted at `now` *and* past the currently armed target time. A
//! plain time tick with `event = None` never produces reinforcement.
//!
//! # Interval origin
//!
//! `with_timing(timing, reinforcer_duration)` decides where the next
//! interval is timed from, as for the time schedules ([`Timing`]):
//!
//! * [`Timing::FromReinforcer`] (the default): the timer stops while the
//!   reinforcer is presented and the next interval begins at the end of
//!   the reinforcer (Catania & Reynolds, 1968).
//! * [`Timing::ByTheClock`]: each interval is timed from the end of the
//!   preceding one, during reinforcement too (Hearst, 1958, p. 47). An opportunity that comes due while the reinforcer is
//!   presented can be taken as soon as that reinforcer ends (the 0-s
//!   interval of Catania & Reynolds, 1968, p. 378). Due times that pass
//!   while an earlier opportunity waits for a response are not queued.
//!
//! The reinforcer duration is 0 unless it is given, and the intervals are
//! then timed from the *start* of the reinforcer: a caller that presents
//! a reinforcer for some time and gives neither the duration nor a `now`
//! excluding that time shortens every interval by it. A caller whose
//! `now` already excludes the reinforcers leaves the duration at 0.
//! Responses during the presentation are never reinforced. RI has no such
//! setting.
//!
//! In [`crate::schedules::Concurrent`], and in
//! [`crate::schedules::Interpolate`] with a probe duration, only the
//! reinforcers of the schedule itself stop its timer. In the compounds that start the next
//! cycle of every component at a reinforcer ([`Schedule::restart`]) or
//! enter one component at a time ([`Schedule::activate`]) it is the
//! compound's reinforcer, whichever component delivered it.
//!
//! # LimitedHold wrapping
//!
//! Classical FI/VI/RI have no "missed opportunity" notion: any
//! response after the interval qualifies, no matter how late. The
//! [`LimitedHold`] decorator adds a bounded availability window: if
//! no qualifying response is emitted within `hold` time units of the
//! interval elapsing, the opportunity is withdrawn and the inner
//! schedule is re-armed from scratch (a new interval is drawn without
//! any reinforcer being delivered).
//!
//! The wrapping is expressed through the [`ArmableSchedule`] trait
//! (see `schedule.rs`) which FI, VI, and RI implement. `LimitedHold`
//! itself is only `Schedule`, not `ArmableSchedule`, so it cannot be
//! double-wrapped.
//!
//! # References
//!
//! - Ferster, C. B., & Skinner, B. F. (1957). *Schedules of
//!   reinforcement*. Appleton-Century-Crofts.
//! - Fleshler, M., & Hoffman, H. S. (1962). A progression for
//!   generating variable-interval schedules. *Journal of the
//!   Experimental Analysis of Behavior*, 5(4), 529-530.
//!   <https://doi.org/10.1901/jeab.1962.5-529>
//! - Catania, A. C., & Reynolds, G. S. (1968). A quantitative
//!   analysis of the responding maintained by interval schedules of
//!   reinforcement. *Journal of the Experimental Analysis of
//!   Behavior*, 11(3 Pt 2), 327-383.
//!   <https://doi.org/10.1901/jeab.1968.11-s327>
//! - Hearst, E. (1958). The behavioral effects of some temporally
//!   defined schedules of reinforcement. *Journal of the Experimental
//!   Analysis of Behavior*, 1(1), 45-55.
//!   <https://doi.org/10.1901/jeab.1958.1-45>
//! - Nevin, J. A. (1974). Response strength in multiple schedules.
//!   *Journal of the Experimental Analysis of Behavior*, 21(3),
//!   389-408. <https://doi.org/10.1901/jeab.1974.21-389>
//! - Newby, W., Memmott, J., & Kendall, S. B. (1978). Effects of a
//!   limited hold on changeovers maintained by concurrent interval
//!   schedules of reinforcement. *The Psychological Record*, 28(3),
//!   445-453. <https://doi.org/10.1007/BF03394556>

#[allow(unused_imports)]
use crate::prelude::*;

use crate::constants::TIME_TOL;
use crate::errors::ContingencyError;
use crate::helpers::checks::check_step;
use crate::helpers::fleshler_hoffman::{check_intervals, generate_intervals};
use crate::helpers::py_random::PyRandom;
use crate::schedule::{ArmableSchedule, Schedule, Wake};
use crate::schedules::time_based::{check_passed, too_late, Timing};
use crate::types::{Outcome, Reinforcer, ResponseEvent};
use crate::Result;

// ---------------------------------------------------------------------------
// Presentation of the reinforcer
// ---------------------------------------------------------------------------

/// The timing settings of an interval schedule and the end of the
/// reinforcer being presented, on the schedule's own clock.
#[derive(Debug, Clone, Copy)]
struct Presentation {
    timing: Timing,
    duration: f64,
    began: f64,
    ends: f64,
}

impl Default for Presentation {
    fn default() -> Self {
        Self {
            timing: Timing::default(),
            duration: 0.0,
            began: f64::NEG_INFINITY,
            ends: f64::NEG_INFINITY,
        }
    }
}

impl Presentation {
    fn configured(timing: Timing, duration: f64) -> Result<Self> {
        if !duration.is_finite() || duration < 0.0 {
            return Err(ContingencyError::Config(format!(
                "reinforcer_duration must be finite and >= 0, got {duration}"
            )));
        }
        Ok(Self {
            timing,
            duration,
            ..Self::default()
        })
    }

    fn by_the_clock(&self) -> bool {
        self.timing == Timing::ByTheClock
    }

    /// A reinforcer is delivered at `now`. Returns the time it ends.
    fn begin(&mut self, now: f64) -> f64 {
        self.began = now;
        self.ends = now + self.duration;
        self.ends
    }

    fn in_progress(&self, now: f64) -> bool {
        self.duration > 0.0 && now + TIME_TOL < self.ends
    }

    /// When an opportunity due at `due` can first be taken: by the clock
    /// it may come due while the reinforcer is presented.
    fn available(&self, due: f64) -> f64 {
        let during = due + TIME_TOL >= self.began;
        if self.duration > 0.0 && self.by_the_clock() && during {
            due.max(self.ends)
        } else {
            due
        }
    }

    /// When a response can take the opportunity due at `due`, as far as is
    /// known at `mark`.
    fn available_from(&self, due: f64, mark: f64) -> f64 {
        if self.in_progress(mark) {
            due.max(self.ends)
        } else {
            due
        }
    }

    /// The last reinforcer came `since` before `now` (`None`: there was
    /// none), whatever was assumed before. Returns how much later than
    /// planned the timer goes on (0 by the clock).
    fn last_reinforcer(&mut self, now: f64, since: Option<f64>) -> f64 {
        if self.duration == 0.0 {
            return 0.0;
        }
        let rest = since.map_or(0.0, |since| (self.duration - since).max(0.0));
        let known = (self.ends - now).max(0.0);
        // When neither is left, the last presentation on this clock is over
        // and stays where it was.
        if known > 0.0 || rest > 0.0 {
            if known == 0.0 {
                self.began = now;
            }
            self.ends = now + rest;
        }
        if self.by_the_clock() {
            0.0
        } else {
            rest - known
        }
    }

    /// By the clock, how far a restart at `now` moves the times of the
    /// schedule, whose last step was at `mark`: a compound that sets the
    /// clocks of its components back restarts them at an earlier time.
    /// On the same clock the intervals keep their place.
    fn clock_shift(now: f64, mark: f64) -> f64 {
        (now - mark).min(0.0)
    }

    fn reset(&mut self) {
        self.began = f64::NEG_INFINITY;
        self.ends = f64::NEG_INFINITY;
    }
}

// ---------------------------------------------------------------------------
// FI — Fixed Interval
// ---------------------------------------------------------------------------

/// Fixed-Interval schedule.
///
/// The first response emitted at or after `interval` time units since
/// the last reinforcement ([`FI::with_timing`] says from which moment; or since construction / the last call to
/// [`Schedule::reset`]) produces a reinforcer. Responses during the
/// interval do not reset the timer and do not produce reinforcement.
///
/// # Construction
///
/// ```
/// use contingency::schedules::FI;
/// let _fi = FI::new(10.0).unwrap();
/// ```
#[derive(Debug, Clone)]
pub struct FI {
    interval: f64,
    arm_time: f64,
    presentation: Presentation,
    /// By the clock: the time the intervals are counted from.
    origin: f64,
    /// The time of the last step or restart, on the current clock.
    clock_mark: f64,
    last_now: Option<f64>,
}

impl FI {
    /// Construct a fixed-interval schedule with the given `interval`.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] when `interval <= 0`.
    pub fn new(interval: f64) -> Result<Self> {
        if interval.is_nan() || interval <= 0.0 {
            return Err(ContingencyError::Config(format!(
                "interval must be > 0, got {interval}"
            )));
        }
        Ok(Self {
            interval,
            arm_time: interval,
            presentation: Presentation::default(),
            origin: 0.0,
            clock_mark: 0.0,
            last_now: None,
        })
    }

    /// Set where each interval is timed from and how long a reinforcer
    /// is presented (see the module documentation). Without this call the
    /// timing is `Timing::FromReinforcer` with a reinforcer duration of 0.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `reinforcer_duration` is
    /// negative or non-finite.
    pub fn with_timing(mut self, timing: Timing, reinforcer_duration: f64) -> Result<Self> {
        self.presentation = Presentation::configured(timing, reinforcer_duration)?;
        Ok(self)
    }

    /// Where each interval is timed from.
    pub fn timing(&self) -> Timing {
        self.presentation.timing
    }

    /// The configured reinforcer duration.
    pub fn reinforcer_duration(&self) -> f64 {
        self.presentation.duration
    }

    /// By the clock, the first end of an interval after `now`. Computed
    /// from the origin, so that rounding does not accumulate.
    fn next_on_the_clock(&self, now: f64) -> f64 {
        let k = ((now + TIME_TOL - self.origin) / self.interval).floor() + 1.0;
        self.origin + k * self.interval
    }

    /// Whether a response at `now` is reinforced.
    fn is_due(&self, now: f64) -> bool {
        now + TIME_TOL >= self.arm_time && !self.presentation.in_progress(now)
    }
}

impl Schedule for FI {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        check_step(now, self.last_now, event)?;
        self.last_now = Some(now);
        self.clock_mark = now;

        if event.is_none() {
            return Ok(Outcome::empty());
        }

        if self.is_due(now) {
            let reinforcer = Reinforcer::at(now);
            let end = self.presentation.begin(now);
            self.arm_time = if self.presentation.by_the_clock() {
                self.next_on_the_clock(now)
            } else {
                end + self.interval
            };
            return Ok(Outcome::reinforced(reinforcer));
        }

        Ok(Outcome::empty())
    }

    fn wake(&self) -> Wake {
        let due = self
            .presentation
            .available_from(self.arm_time, self.clock_mark);
        // A step without a response changes nothing, even when it is late.
        set_up_wake(due, self.clock_mark)
    }

    fn missed(&mut self, last: f64, _responses: u64) {
        self.last_now = Some(last);
        self.clock_mark = last;
    }

    fn probe_response(&self, now: f64, event: &ResponseEvent) -> Option<Result<bool>> {
        Some(check_step(now, self.last_now, Some(event)).map(|()| self.is_due(now)))
    }

    fn reset(&mut self) {
        self.arm_time = self.interval;
        self.presentation.reset();
        self.origin = 0.0;
        self.clock_mark = 0.0;
        self.last_now = None;
    }

    /// By the clock the interval in progress goes on, on the clock `now`
    /// is on, whichever component delivered.
    fn restart(&mut self, now: f64, _reinforced: bool) {
        let end = self.presentation.begin(now);
        if self.presentation.by_the_clock() {
            let shift = Presentation::clock_shift(now, self.clock_mark);
            self.origin += shift;
            self.arm_time += shift;
        } else {
            self.arm_time = end + self.interval;
        }
        self.clock_mark = now;
        self.last_now = None;
    }

    fn tells_set_up(&self) -> bool {
        true
    }

    /// By the clock every opportunity that has come by `now` is cancelled,
    /// one that waits for the end of a reinforcer too.
    fn cancel_set_up(&mut self, now: f64) {
        if now + TIME_TOL >= self.arm_time {
            self.arm_time = if self.presentation.by_the_clock() {
                self.next_on_the_clock(now)
            } else {
                now + self.interval
            };
        }
    }

    /// Timed from the reinforcer, the interval waits only for what is
    /// left of the compound's last reinforcer.
    fn activate(&mut self, now: f64, since_reinforcer: Option<f64>) {
        self.last_reinforcer(now, since_reinforcer);
    }

    fn last_reinforcer(&mut self, now: f64, since: Option<f64>) {
        self.arm_time += self.presentation.last_reinforcer(now, since);
    }

    fn leave(&mut self, now: f64) {
        self.clock_mark = self.clock_mark.max(now);
    }

    fn pass_over(&mut self, now: f64) -> Result<()> {
        self.leave(now);
        if self.presentation.by_the_clock() {
            self.cancel_set_up(now);
        }
        Ok(())
    }

    fn start_over(&mut self) {
        if self.presentation.by_the_clock() {
            self.origin = self.clock_mark;
            self.arm_time = self.origin + self.interval;
            self.presentation.reset();
        }
    }
}

impl ArmableSchedule for FI {
    fn arm_time(&self) -> f64 {
        self.presentation.available(self.arm_time)
    }

    /// By the clock the next opportunity is the one of the interval that
    /// ended last by `now`, or the next to end if that is the one
    /// withdrawn.
    fn withdraw_and_rearm(&mut self, now: f64) {
        self.arm_time = if self.presentation.by_the_clock() {
            let withdrawn = self.arm_time();
            let last = self.next_on_the_clock(now) - self.interval;
            if last > withdrawn + TIME_TOL {
                last
            } else {
                self.next_on_the_clock(withdrawn)
            }
        } else {
            now + self.interval
        };
    }
}

// ---------------------------------------------------------------------------
// VI — Variable Interval
// ---------------------------------------------------------------------------

/// Variable-Interval schedule with a Fleshler-Hoffman sequence.
///
/// Intervals are drawn from a shuffled Fleshler-Hoffman progression
/// with arithmetic mean equal to `mean_interval`. When the sequence
/// is exhausted a fresh sequence is generated deterministically from
/// the internal master RNG so that a single seed pins the whole
/// trajectory of the schedule.
#[derive(Debug, Clone)]
pub struct VI {
    mean_interval: f64,
    n_intervals: usize,
    master_seed: Option<u64>,
    master_rng: PyRandom,
    sequence: Vec<f64>,
    cursor: usize,
    arm_time: f64,
    presentation: Presentation,
    /// The time of the last step or restart, on the current clock.
    clock_mark: f64,
    last_now: Option<f64>,
}

impl VI {
    /// Construct a variable-interval schedule with the given
    /// `mean_interval`, Fleshler-Hoffman cycle size `n_intervals`,
    /// and optional RNG `seed`.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] when `mean_interval <= 0`,
    /// `n_intervals == 0`, `n_intervals` exceeds
    /// [`N_INTERVALS_MAX`][crate::helpers::fleshler_hoffman::N_INTERVALS_MAX]
    /// or the intervals do not add up to a finite number.
    pub fn new(mean_interval: f64, n_intervals: usize, seed: Option<u64>) -> Result<Self> {
        if mean_interval.is_nan() || mean_interval <= 0.0 {
            return Err(ContingencyError::Config(format!(
                "mean_interval must be > 0, got {mean_interval}"
            )));
        }
        if n_intervals == 0 {
            return Err(ContingencyError::Config(format!(
                "n_intervals must be >= 1, got {n_intervals}"
            )));
        }
        check_intervals("VI", mean_interval, n_intervals)?;
        let mut master_rng = make_master_rng(seed);
        let sequence = Self::generate(mean_interval, n_intervals, &mut master_rng);
        let arm_time = sequence[0];
        Ok(Self {
            mean_interval,
            n_intervals,
            master_seed: seed,
            master_rng,
            sequence,
            cursor: 1,
            arm_time,
            presentation: Presentation::default(),
            clock_mark: 0.0,
            last_now: None,
        })
    }

    /// Set where each interval is timed from and how long a reinforcer
    /// is presented (see the module documentation). Without this call the
    /// timing is `Timing::FromReinforcer` with a reinforcer duration of 0.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `reinforcer_duration` is
    /// negative or non-finite.
    pub fn with_timing(mut self, timing: Timing, reinforcer_duration: f64) -> Result<Self> {
        self.presentation = Presentation::configured(timing, reinforcer_duration)?;
        Ok(self)
    }

    /// Where each interval is timed from.
    pub fn timing(&self) -> Timing {
        self.presentation.timing
    }

    /// The configured reinforcer duration.
    pub fn reinforcer_duration(&self) -> f64 {
        self.presentation.duration
    }

    /// By the clock, add intervals of the series until one ends after
    /// `after`. Stops at an interval too short to move the time. Does
    /// nothing if those are too many, which the next step reports.
    fn advance_past(&mut self, after: f64) {
        if check_passed(after - self.arm_time, self.mean_interval).is_err() {
            return;
        }
        while self.arm_time <= after {
            let next = self.arm_time + self.next_interval();
            if next <= self.arm_time {
                return;
            }
            self.arm_time = next;
        }
    }

    fn generate(mean_interval: f64, n_intervals: usize, master_rng: &mut PyRandom) -> Vec<f64> {
        // Derive a per-cycle sub-seed from the master RNG so the
        // full trajectory is deterministic given the constructor
        // seed. Same draw as the Python `random.Random.getrandbits(64)`.
        let subseed: u64 = master_rng.getrandbits(64);
        generate_intervals(mean_interval, n_intervals, Some(subseed))
    }

    fn next_interval(&mut self) -> f64 {
        if self.cursor >= self.sequence.len() {
            self.sequence =
                Self::generate(self.mean_interval, self.n_intervals, &mut self.master_rng);
            self.cursor = 0;
        }
        let value = self.sequence[self.cursor];
        self.cursor += 1;
        value
    }

    /// Whether a response at `now` is reinforced.
    fn is_due(&self, now: f64) -> bool {
        now + TIME_TOL >= self.arm_time && !self.presentation.in_progress(now)
    }
}

impl Schedule for VI {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        check_step(now, self.last_now, event)?;
        if self.presentation.by_the_clock() {
            check_passed(now - self.arm_time, self.mean_interval)?;
        }
        self.last_now = Some(now);
        self.clock_mark = now;

        if event.is_none() {
            return Ok(Outcome::empty());
        }

        if self.is_due(now) {
            let reinforcer = Reinforcer::at(now);
            let end = self.presentation.begin(now);
            if self.presentation.by_the_clock() {
                self.advance_past(now + TIME_TOL);
            } else {
                self.arm_time = end + self.next_interval();
            }
            return Ok(Outcome::reinforced(reinforcer));
        }

        Ok(Outcome::empty())
    }

    fn wake(&self) -> Wake {
        let due = self
            .presentation
            .available_from(self.arm_time, self.clock_mark);
        if self.presentation.by_the_clock() {
            // A step that is too late is an error, even while a reinforcer
            // is presented.
            if self.clock_mark + TIME_TOL >= due {
                return Wake::EVERY;
            }
            return Wake {
                time: due.min(too_late(self.arm_time, self.mean_interval)),
                after: u64::MAX,
            };
        }
        set_up_wake(due, self.clock_mark)
    }

    fn missed(&mut self, last: f64, _responses: u64) {
        self.last_now = Some(last);
        self.clock_mark = last;
    }

    fn probe_response(&self, now: f64, event: &ResponseEvent) -> Option<Result<bool>> {
        let on_time = |()| match self.presentation.by_the_clock() {
            true => check_passed(now - self.arm_time, self.mean_interval).map(|_| ()),
            false => Ok(()),
        };
        Some(
            check_step(now, self.last_now, Some(event))
                .and_then(on_time)
                .map(|()| self.is_due(now)),
        )
    }

    fn reset(&mut self) {
        self.master_rng = make_master_rng(self.master_seed);
        self.sequence = Self::generate(self.mean_interval, self.n_intervals, &mut self.master_rng);
        self.cursor = 1;
        self.arm_time = self.sequence[0];
        self.presentation.reset();
        self.clock_mark = 0.0;
        self.last_now = None;
    }

    /// By the clock the interval in progress goes on, on the clock `now`
    /// is on, whichever component delivered.
    fn restart(&mut self, now: f64, reinforced: bool) {
        let end = self.presentation.begin(now);
        if self.presentation.by_the_clock() {
            self.arm_time += Presentation::clock_shift(now, self.clock_mark);
        } else if reinforced {
            self.arm_time = end + self.sequence[self.cursor - 1];
        } else {
            self.arm_time = end + self.next_interval();
        }
        self.clock_mark = now;
        self.last_now = None;
    }

    fn tells_set_up(&self) -> bool {
        true
    }

    /// By the clock every opportunity that has come by `now` is cancelled,
    /// one that waits for the end of a reinforcer too.
    fn cancel_set_up(&mut self, now: f64) {
        if now + TIME_TOL >= self.arm_time {
            if self.presentation.by_the_clock() {
                self.advance_past(now + TIME_TOL);
            } else {
                self.arm_time = now + self.next_interval();
            }
        }
    }

    /// Timed from the reinforcer, the interval waits only for what is
    /// left of the compound's last reinforcer.
    fn activate(&mut self, now: f64, since_reinforcer: Option<f64>) {
        self.last_reinforcer(now, since_reinforcer);
    }

    fn last_reinforcer(&mut self, now: f64, since: Option<f64>) {
        self.arm_time += self.presentation.last_reinforcer(now, since);
    }

    fn leave(&mut self, now: f64) {
        self.clock_mark = self.clock_mark.max(now);
    }

    fn pass_over(&mut self, now: f64) -> Result<()> {
        self.leave(now);
        if self.presentation.by_the_clock() {
            check_passed(now - self.arm_time, self.mean_interval)?;
            self.advance_past(now + TIME_TOL);
        }
        Ok(())
    }

    fn start_over(&mut self) {
        if self.presentation.by_the_clock() {
            let current = self.sequence[self.cursor - 1];
            let begun = self.arm_time != self.clock_mark + current;
            let interval = if begun { self.next_interval() } else { current };
            self.arm_time = self.clock_mark + interval;
            self.presentation.reset();
        }
    }
}

impl ArmableSchedule for VI {
    fn arm_time(&self) -> f64 {
        self.presentation.available(self.arm_time)
    }

    /// By the clock the next opportunity is the first to come due after
    /// the withdrawn one.
    fn withdraw_and_rearm(&mut self, now: f64) {
        if self.presentation.by_the_clock() {
            let withdrawn = self.arm_time();
            self.advance_past(withdrawn);
        } else {
            self.arm_time = now + self.next_interval();
        }
    }
}

// ---------------------------------------------------------------------------
// RI — Random Interval
// ---------------------------------------------------------------------------

/// Random-Interval schedule with exponentially distributed intervals.
///
/// Each interval is drawn independently from `Exp(1 / mean_interval)`,
/// giving a memoryless reinforcement process with constant hazard
/// rate `1 / mean_interval`.
///
/// The RNG's state at construction is captured (via clone) so that
/// [`Schedule::reset`] restores bit-identical behaviour of subsequent
/// draws.
#[derive(Debug, Clone)]
pub struct RI {
    mean_interval: f64,
    initial_rng: PyRandom,
    current_rng: PyRandom,
    /// The interval drawn last.
    interval: f64,
    arm_time: f64,
    last_now: Option<f64>,
}

impl RI {
    /// Construct a random-interval schedule with the given
    /// `mean_interval` and optional RNG `seed`.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] when `mean_interval <= 0`.
    pub fn new(mean_interval: f64, seed: Option<u64>) -> Result<Self> {
        if mean_interval.is_nan() || mean_interval <= 0.0 {
            return Err(ContingencyError::Config(format!(
                "mean_interval must be > 0, got {mean_interval}"
            )));
        }
        let rng = make_master_rng(seed);
        let initial_rng = rng.clone();
        let mut current_rng = rng;
        let interval = draw_exp(&mut current_rng, mean_interval);
        Ok(Self {
            mean_interval,
            initial_rng,
            current_rng,
            interval,
            arm_time: interval,
            last_now: None,
        })
    }

    /// Whether a response at `now` is reinforced.
    fn is_due(&self, now: f64) -> bool {
        now + TIME_TOL >= self.arm_time
    }
}

impl Schedule for RI {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        check_step(now, self.last_now, event)?;
        self.last_now = Some(now);

        if event.is_none() {
            return Ok(Outcome::empty());
        }

        if self.is_due(now) {
            let reinforcer = Reinforcer::at(now);
            self.withdraw_and_rearm(now);
            return Ok(Outcome::reinforced(reinforcer));
        }

        Ok(Outcome::empty())
    }

    fn wake(&self) -> Wake {
        set_up_wake(self.arm_time, self.last_now.unwrap_or(f64::NEG_INFINITY))
    }

    fn missed(&mut self, last: f64, _responses: u64) {
        self.last_now = Some(last);
    }

    fn probe_response(&self, now: f64, event: &ResponseEvent) -> Option<Result<bool>> {
        Some(check_step(now, self.last_now, Some(event)).map(|()| self.is_due(now)))
    }

    fn reset(&mut self) {
        self.current_rng = self.initial_rng.clone();
        self.interval = draw_exp(&mut self.current_rng, self.mean_interval);
        self.arm_time = self.interval;
        self.last_now = None;
    }

    fn restart(&mut self, now: f64, reinforced: bool) {
        if reinforced {
            self.arm_time = now + self.interval;
        } else {
            self.withdraw_and_rearm(now);
        }
        self.last_now = None;
    }

    fn tells_set_up(&self) -> bool {
        true
    }

    fn cancel_set_up(&mut self, now: f64) {
        if now + TIME_TOL >= self.arm_time() {
            self.withdraw_and_rearm(now);
        }
    }
}

impl ArmableSchedule for RI {
    fn arm_time(&self) -> f64 {
        self.arm_time
    }

    fn withdraw_and_rearm(&mut self, now: f64) {
        self.interval = draw_exp(&mut self.current_rng, self.mean_interval);
        self.arm_time = now + self.interval;
    }
}

// ---------------------------------------------------------------------------
// LimitedHold — decorator
// ---------------------------------------------------------------------------

/// Limited-Hold wrapper around an interval-family schedule.
///
/// Once the inner schedule's interval elapses (i.e. `now >=
/// inner.arm_time()`) a reinforcement opportunity becomes available.
/// The opportunity remains available for `hold` time units. If the
/// subject emits a response within that window, the inner schedule
/// delivers its reinforcer normally. If the window closes before any
/// response, the opportunity is *withdrawn* — the inner schedule is
/// re-armed at `now` with a freshly sampled interval (by the clock, at
/// the next due time of the clock), and no reinforcer is produced.
///
/// The window runs on through a changeover delay of an enclosing
/// [`crate::schedules::Concurrent`]: a response inside the window that
/// the delay keeps from being reinforced does not extend it. Newby,
/// Memmott, and Kendall (1978) combined the two this way: under a
/// limited hold a reinforcer stayed available only for the duration of
/// the hold.
///
/// `LimitedHold` implements only [`Schedule`], not
/// [`ArmableSchedule`], so nesting `LimitedHold<LimitedHold<...>>`
/// will not compile.
#[derive(Debug, Clone)]
pub struct LimitedHold<S: ArmableSchedule> {
    inner: S,
    hold: f64,
    last_now: Option<f64>,
}

impl<S: ArmableSchedule> LimitedHold<S> {
    /// Construct a limited-hold decorator wrapping `inner` with the
    /// given `hold` window.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] when `hold <= 0`.
    pub fn new(inner: S, hold: f64) -> Result<Self> {
        if hold.is_nan() || hold <= 0.0 {
            return Err(ContingencyError::Config(format!(
                "hold must be > 0, got {hold}"
            )));
        }
        Ok(Self {
            inner,
            hold,
            last_now: None,
        })
    }

    fn expire_if_needed(&mut self, now: f64) {
        // By the clock, the next opportunity may have expired as well.
        loop {
            let arm_time = self.inner.arm_time();
            let expired = now > arm_time + self.hold + TIME_TOL;
            if !expired {
                return;
            }
            self.inner.withdraw_and_rearm(now);
            let later = self.inner.arm_time() > arm_time;
            if !later {
                return;
            }
        }
    }
}

impl<S: ArmableSchedule> Schedule for LimitedHold<S> {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        check_step(now, self.last_now, event)?;
        self.last_now = Some(now);

        // The inner schedule sees the time of every step as a tick, so that
        // one timed by the clock knows where its interval is when it is
        // restarted. FI, VI and RI ignore ticks otherwise.
        self.inner.step(now, None)?;

        // On any step (tick or response) first check whether the
        // previously-armed opportunity has expired; if so, withdraw
        // it and re-arm before evaluating the current event.
        self.expire_if_needed(now);

        if event.is_none() {
            return Ok(Outcome::empty());
        }

        let arm_time = self.inner.arm_time();
        if now + TIME_TOL >= arm_time && now <= arm_time + self.hold + TIME_TOL {
            // Delegate to the inner schedule so it updates its own
            // state (arm_time resample, sequence cursor, etc.) and
            // emits the canonical Outcome.
            return self.inner.step(now, event);
        }

        Ok(Outcome::empty())
    }

    fn wake(&self) -> Wake {
        let Some(last) = self.last_now else {
            return Wake::EVERY;
        };
        let inner = self.inner.wake();
        let arm_time = self.inner.arm_time();
        if last + TIME_TOL < arm_time {
            // Until then the inner schedule is not told of a response.
            Wake {
                time: inner.time.min(arm_time),
                after: u64::MAX,
            }
        } else {
            Wake {
                time: inner.time.min(arm_time + self.hold),
                after: 1,
            }
        }
    }

    fn missed(&mut self, last: f64, _responses: u64) {
        self.last_now = Some(last);
        self.inner.missed(last, 0);
    }

    /// The inner schedule's answer, and `false` once the window has
    /// closed. `None` when the inner schedule offers no probe.
    fn probe_response(&self, now: f64, event: &ResponseEvent) -> Option<Result<bool>> {
        let probed = self.inner.probe_response(now, event)?;
        // The inner schedule's clock stands at its last response inside
        // a window, so the time is checked against the wrapper's own.
        let in_window = now <= self.inner.arm_time() + self.hold + TIME_TOL;
        Some(
            check_step(now, self.last_now, Some(event))
                .and(probed)
                .map(|reinforces| reinforces && in_window),
        )
    }

    fn reset(&mut self) {
        self.inner.reset();
        self.last_now = None;
    }

    fn restart(&mut self, now: f64, reinforced: bool) {
        self.inner.restart(now, reinforced);
        self.last_now = None;
    }

    fn tells_set_up(&self) -> bool {
        true
    }

    fn cancel_set_up(&mut self, now: f64) {
        self.inner.cancel_set_up(now);
    }

    fn activate(&mut self, now: f64, since_reinforcer: Option<f64>) {
        self.inner.activate(now, since_reinforcer);
    }

    fn last_reinforcer(&mut self, now: f64, since: Option<f64>) {
        self.inner.last_reinforcer(now, since);
    }

    fn leave(&mut self, now: f64) {
        self.inner.leave(now);
    }

    fn pass_over(&mut self, now: f64) -> Result<()> {
        self.inner.pass_over(now)
    }

    fn start_over(&mut self) {
        self.inner.start_over();
    }
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

/// [`Schedule::wake`] of a schedule whose reinforcer is set up at `due`, when
/// its clock is at `mark`. From then on it waits for a response.
pub(crate) fn set_up_wake(due: f64, mark: f64) -> Wake {
    if mark + TIME_TOL >= due {
        Wake {
            time: f64::INFINITY,
            after: 1,
        }
    } else {
        Wake {
            time: due,
            after: u64::MAX,
        }
    }
}

fn make_master_rng(seed: Option<u64>) -> PyRandom {
    PyRandom::from_optional_seed(seed)
}

/// Exponential draw with mean `mean` using the inverse-CDF method.
///
/// Same call as the Python `rng.expovariate(1.0 / mean)`, i.e.
/// `-ln(1.0 - random()) / (1.0 / mean)`. The rate is computed first and
/// then divided by, rather than multiplying by `mean`, so the last ulp
/// matches the Python draw.
fn draw_exp(rng: &mut PyRandom, mean: f64) -> f64 {
    rng.expovariate(1.0 / mean)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // ----- FI --------------------------------------------------------------

    #[test]
    fn fi_rejects_non_positive_interval() {
        assert!(matches!(
            FI::new(0.0).unwrap_err(),
            ContingencyError::Config(_)
        ));
        assert!(matches!(
            FI::new(-1.0).unwrap_err(),
            ContingencyError::Config(_)
        ));
    }

    #[test]
    fn fi_does_not_reinforce_before_interval() {
        let mut fi = FI::new(10.0).unwrap();
        for &t in &[0.0, 5.0, 9.0, 9.999] {
            let ev = ResponseEvent::new(t);
            let out = fi.step(t, Some(&ev)).unwrap();
            assert!(!out.reinforced, "unexpected reinforcement at t={t}");
        }
    }

    #[test]
    fn fi_reinforces_first_response_after_interval() {
        let mut fi = FI::new(10.0).unwrap();
        // Response during the interval is consumed but not reinforced.
        let e1 = ResponseEvent::new(5.0);
        assert!(!fi.step(5.0, Some(&e1)).unwrap().reinforced);
        // First response at/after t = interval produces SR+.
        let e2 = ResponseEvent::new(10.0);
        let out = fi.step(10.0, Some(&e2)).unwrap();
        assert!(out.reinforced);
        let r = out.reinforcer.unwrap();
        assert_eq!(r.time, 10.0);
        assert_eq!(r.label, "SR+");
    }

    #[test]
    fn fi_response_during_interval_does_not_reset_timer() {
        let mut fi = FI::new(10.0).unwrap();
        // Lots of responding in the first interval; none reinforce.
        for &t in &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0] {
            let ev = ResponseEvent::new(t);
            assert!(!fi.step(t, Some(&ev)).unwrap().reinforced);
        }
        // The very next post-interval response reinforces — proving
        // the early responses did not push the arm_time forward.
        let e = ResponseEvent::new(10.0);
        assert!(fi.step(10.0, Some(&e)).unwrap().reinforced);
    }

    #[test]
    fn fi_arm_time_resets_after_reinforcement() {
        let mut fi = FI::new(10.0).unwrap();
        let e1 = ResponseEvent::new(10.0);
        assert!(fi.step(10.0, Some(&e1)).unwrap().reinforced);
        // Immediately after, the schedule is NOT ready.
        let e2 = ResponseEvent::new(15.0);
        assert!(!fi.step(15.0, Some(&e2)).unwrap().reinforced);
        // At t = 20 (10 after the last reinforcement) it IS ready.
        let e3 = ResponseEvent::new(20.0);
        assert!(fi.step(20.0, Some(&e3)).unwrap().reinforced);
    }

    #[test]
    fn fi_tick_only_never_reinforces() {
        let mut fi = FI::new(5.0).unwrap();
        // Well past the interval, but no event emitted.
        for &t in &[1.0, 5.0, 10.0, 100.0] {
            let out = fi.step(t, None).unwrap();
            assert!(!out.reinforced);
        }
    }

    #[test]
    fn fi_rejects_non_monotonic_time() {
        let mut fi = FI::new(10.0).unwrap();
        fi.step(5.0, None).unwrap();
        let err = fi.step(4.0, None).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    #[test]
    fn fi_rejects_event_now_mismatch() {
        let mut fi = FI::new(10.0).unwrap();
        let bad = ResponseEvent::new(5.0);
        let err = fi.step(4.0, Some(&bad)).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    #[test]
    fn fi_reset_restores_initial_arm_time() {
        let mut fi = FI::new(10.0).unwrap();
        let e1 = ResponseEvent::new(10.0);
        fi.step(10.0, Some(&e1)).unwrap();
        fi.reset();
        // After reset, a response at t=5 must not reinforce, but
        // t=10 should (arm_time is back at 10 relative to clock 0).
        let e2 = ResponseEvent::new(5.0);
        assert!(!fi.step(5.0, Some(&e2)).unwrap().reinforced);
        let e3 = ResponseEvent::new(10.0);
        assert!(fi.step(10.0, Some(&e3)).unwrap().reinforced);
    }

    // ----- VI --------------------------------------------------------------

    #[test]
    fn vi_rejects_non_positive_mean() {
        assert!(matches!(
            VI::new(0.0, 12, Some(1)).unwrap_err(),
            ContingencyError::Config(_)
        ));
    }

    #[test]
    fn vi_rejects_zero_n_intervals() {
        assert!(matches!(
            VI::new(30.0, 0, Some(1)).unwrap_err(),
            ContingencyError::Config(_)
        ));
    }

    #[test]
    fn vi_mean_rate_approx_reciprocal_of_mean() {
        // Drive VI(10, n=12) with a response every 0.01 time units so
        // the response rate vastly exceeds the reinforcement rate,
        // making reinforcement rate ≈ 1/mean_interval.
        let mut vi = VI::new(10.0, 12, Some(7)).unwrap();
        let dt = 0.01_f64;
        let target_reinforcements = 1000;
        let mut reinforced = 0usize;
        let mut t = 0.0_f64;
        let mut last_rf_time = 0.0_f64;
        // Safety cap: mean_interval * target * 10 generous bound.
        let t_cap = 10.0 * target_reinforcements as f64 * 10.0;
        while reinforced < target_reinforcements && t < t_cap {
            t += dt;
            let ev = ResponseEvent::new(t);
            let out = vi.step(t, Some(&ev)).unwrap();
            if out.reinforced {
                reinforced += 1;
                last_rf_time = t;
            }
        }
        assert_eq!(reinforced, target_reinforcements);
        let avg_interval = last_rf_time / target_reinforcements as f64;
        // Each empirical IRI should be close to mean_interval; allow
        // generous tolerance as FH is mean-preserving per cycle and
        // 1000 reinforcements cover many cycles.
        assert!(
            (avg_interval - 10.0).abs() < 1.5,
            "avg_interval={avg_interval}"
        );
    }

    #[test]
    fn vi_deterministic_under_seed() {
        let a = collect_reinforcement_times_vi(VI::new(10.0, 12, Some(123)).unwrap(), 50);
        let b = collect_reinforcement_times_vi(VI::new(10.0, 12, Some(123)).unwrap(), 50);
        assert_eq!(a, b);
    }

    #[test]
    fn vi_reset_replays_trajectory() {
        let mut vi = VI::new(10.0, 12, Some(42)).unwrap();
        let first = collect_reinforcement_times_vi_mut(&mut vi, 30);
        vi.reset();
        let second = collect_reinforcement_times_vi_mut(&mut vi, 30);
        assert_eq!(first, second);
    }

    /// Sorted Fleshler-Hoffman value set for one cycle. The set does
    /// not depend on the seed (only the order does).
    fn sorted_fh_cycle(mean: f64, n: usize) -> Vec<f64> {
        let mut v = generate_intervals(mean, n, Some(0));
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v
    }

    #[test]
    fn vi_each_cycle_uses_every_fleshler_hoffman_value_once() {
        // Respond exactly when each interval elapses; the realized
        // intervals, cut into blocks of n, must each be one full
        // Fleshler-Hoffman cycle (sampling without replacement).
        for n in [3usize, 4, 5] {
            let mean = 10.0;
            let mut vi = VI::new(mean, n, Some(11)).unwrap();
            let mut prev = 0.0_f64;
            let mut intervals = Vec::new();
            for _ in 0..(3 * n) {
                let t = vi.arm_time();
                let ev = ResponseEvent::new(t);
                assert!(vi.step(t, Some(&ev)).unwrap().reinforced);
                intervals.push(t - prev);
                prev = t;
            }
            let expected = sorted_fh_cycle(mean, n);
            for block in intervals.chunks(n) {
                let mut got = block.to_vec();
                got.sort_by(|a, b| a.partial_cmp(b).unwrap());
                for (g, e) in got.iter().zip(&expected) {
                    assert!(
                        (g - e).abs() < 1e-9,
                        "n={n} block={block:?} expected={expected:?}"
                    );
                }
            }
        }
    }

    fn collect_reinforcement_times_vi(mut vi: VI, count: usize) -> Vec<f64> {
        collect_reinforcement_times_vi_mut(&mut vi, count)
    }

    fn collect_reinforcement_times_vi_mut(vi: &mut VI, count: usize) -> Vec<f64> {
        let mut out = Vec::with_capacity(count);
        let dt = 0.01_f64;
        let mut t = 0.0_f64;
        let cap = 1e7_f64;
        while out.len() < count && t < cap {
            t += dt;
            let ev = ResponseEvent::new(t);
            if vi.step(t, Some(&ev)).unwrap().reinforced {
                out.push(t);
            }
        }
        out
    }

    // ----- RI --------------------------------------------------------------

    #[test]
    fn ri_rejects_non_positive_mean() {
        assert!(matches!(
            RI::new(0.0, Some(1)).unwrap_err(),
            ContingencyError::Config(_)
        ));
    }

    #[test]
    fn ri_deterministic_under_seed() {
        let a = collect_reinforcement_times_ri(RI::new(10.0, Some(999)).unwrap(), 50);
        let b = collect_reinforcement_times_ri(RI::new(10.0, Some(999)).unwrap(), 50);
        assert_eq!(a, b);
    }

    #[test]
    fn ri_reset_replays() {
        let mut ri = RI::new(10.0, Some(7)).unwrap();
        let first = collect_reinforcement_times_ri_mut(&mut ri, 30);
        ri.reset();
        let second = collect_reinforcement_times_ri_mut(&mut ri, 30);
        assert_eq!(first, second);
    }

    #[test]
    fn ri_inter_reinforcement_intervals_approx_exponential() {
        // With continuous responding (dt tiny relative to mean) the
        // observed IRIs approximate draws from Exp(1/mean).
        let mean = 5.0_f64;
        let mut ri = RI::new(mean, Some(1337)).unwrap();
        let dt = 0.01_f64;
        let mut t = 0.0_f64;
        let mut last_rf = 0.0_f64;
        let mut iris: Vec<f64> = Vec::new();
        let target = 2000usize;
        let cap = mean * target as f64 * 10.0;
        while iris.len() < target && t < cap {
            t += dt;
            let ev = ResponseEvent::new(t);
            if ri.step(t, Some(&ev)).unwrap().reinforced {
                iris.push(t - last_rf);
                last_rf = t;
            }
        }
        assert_eq!(iris.len(), target);
        let sample_mean: f64 = iris.iter().sum::<f64>() / iris.len() as f64;
        // Standard error of the mean for Exp is mean / sqrt(N). With
        // N=2000 and mean=5.0, SE ≈ 0.11, so 5σ ≈ 0.56 is safe.
        assert!(
            (sample_mean - mean).abs() < 0.5,
            "sample_mean={sample_mean}"
        );
    }

    fn collect_reinforcement_times_ri(mut ri: RI, count: usize) -> Vec<f64> {
        collect_reinforcement_times_ri_mut(&mut ri, count)
    }

    fn collect_reinforcement_times_ri_mut(ri: &mut RI, count: usize) -> Vec<f64> {
        let mut out = Vec::with_capacity(count);
        let dt = 0.01_f64;
        let mut t = 0.0_f64;
        let cap = 1e7_f64;
        while out.len() < count && t < cap {
            t += dt;
            let ev = ResponseEvent::new(t);
            if ri.step(t, Some(&ev)).unwrap().reinforced {
                out.push(t);
            }
        }
        out
    }

    // ----- LimitedHold -----------------------------------------------------

    #[test]
    fn limited_hold_probe_answers_only_inside_the_window() {
        let lh = LimitedHold::new(FI::new(5.0).unwrap(), 2.0).unwrap();
        for (t, expected) in [
            (4.0, false),
            (5.0, true),
            (7.0, true),
            (7.1, false),
            (100.0, false),
        ] {
            let probed = lh.probe_response(t, &ResponseEvent::new(t));
            assert_eq!(probed.unwrap().unwrap(), expected, "t={t}");
        }
    }

    #[test]
    fn limited_hold_probe_rejects_what_step_rejects() {
        let mut lh = LimitedHold::new(FI::new(5.0).unwrap(), 2.0).unwrap();
        lh.step(6.5, None).unwrap();
        for (now, time) in [(5.5, 5.5), (6.8, 6.7)] {
            let probed = lh.probe_response(now, &ResponseEvent::new(time));
            assert!(matches!(
                probed.unwrap().unwrap_err(),
                ContingencyError::State(_)
            ));
        }
    }

    #[test]
    fn limited_hold_probe_predicts_the_next_step_without_mutating() {
        // A type-erased inner schedule, as the spec builder makes.
        let inner: Box<dyn ArmableSchedule> = Box::new(VI::new(5.0, 12, Some(3)).unwrap());
        let mut lh = LimitedHold::new(inner, 1.5).unwrap();
        let mut reinforced = 0;
        for i in 1..400 {
            let t = f64::from(i) * 0.7;
            let ev = ResponseEvent::new(t);
            let first = lh.probe_response(t, &ev).unwrap().unwrap();
            assert_eq!(lh.probe_response(t, &ev).unwrap().unwrap(), first);
            let out = lh.step(t, Some(&ev)).unwrap();
            assert_eq!(out.reinforced, first, "t={t}");
            reinforced += u32::from(first);
        }
        assert!(reinforced > 0);
    }

    #[test]
    fn limited_hold_rejects_non_positive_hold() {
        let fi = FI::new(5.0).unwrap();
        assert!(matches!(
            LimitedHold::new(fi.clone(), 0.0).unwrap_err(),
            ContingencyError::Config(_)
        ));
        assert!(matches!(
            LimitedHold::new(fi, -1.0).unwrap_err(),
            ContingencyError::Config(_)
        ));
    }

    #[test]
    fn limited_hold_reinforces_within_window() {
        // FI 5, hold 2: opportunity open during [5, 7].
        let mut lh = LimitedHold::new(FI::new(5.0).unwrap(), 2.0).unwrap();
        let e1 = ResponseEvent::new(6.0);
        let out = lh.step(6.0, Some(&e1)).unwrap();
        assert!(out.reinforced);
        assert_eq!(out.reinforcer.unwrap().time, 6.0);
    }

    #[test]
    fn limited_hold_does_not_reinforce_past_window() {
        // FI 5, hold 2: opportunity closes at t=7. A response at
        // t=8 is past the hold and must NOT reinforce.
        let mut lh = LimitedHold::new(FI::new(5.0).unwrap(), 2.0).unwrap();
        let e = ResponseEvent::new(8.0);
        let out = lh.step(8.0, Some(&e)).unwrap();
        assert!(!out.reinforced);
    }

    #[test]
    fn limited_hold_rearms_after_missed_opportunity() {
        // FI 5, hold 2: window [5, 7] expires without a response.
        // A tick at t=8 withdraws and re-arms at now=8, so new
        // arm_time = 13. A response at 10 must NOT reinforce
        // (elapsed only 2 since re-arm); a response at 13 must.
        let mut lh = LimitedHold::new(FI::new(5.0).unwrap(), 2.0).unwrap();
        // Tick past the hold to trigger withdrawal.
        let out_tick = lh.step(8.0, None).unwrap();
        assert!(!out_tick.reinforced);
        // Response at 10 — only 2 s since re-arm; no reinforcement.
        let e1 = ResponseEvent::new(10.0);
        assert!(!lh.step(10.0, Some(&e1)).unwrap().reinforced);
        // Response at 13 — 5 s since re-arm; reinforces.
        let e2 = ResponseEvent::new(13.0);
        assert!(lh.step(13.0, Some(&e2)).unwrap().reinforced);
    }

    #[test]
    fn limited_hold_reinforces_within_window_shorter_than_one() {
        // FI 5, hold 0.5: opportunity open during [5, 5.5]. The upper
        // edge is arm_time + hold, so a response at 5.25 reinforces.
        let mut lh = LimitedHold::new(FI::new(5.0).unwrap(), 0.5).unwrap();
        let e = ResponseEvent::new(5.25);
        assert!(lh.step(5.25, Some(&e)).unwrap().reinforced);
    }

    #[test]
    fn limited_hold_vi_rearms_with_next_interval_after_missed_opportunity() {
        // VI 10 (n = 5), hold 1: let the first opportunity lapse. The
        // tick that notices it must withdraw it and re-arm the VI at
        // now + (next interval of the cycle); a response at that time
        // reinforces.
        let vi = VI::new(10.0, 5, Some(3)).unwrap();
        let first_arm = vi.arm_time();
        let second_interval = vi.sequence[1];
        let mut lh = LimitedHold::new(vi, 1.0).unwrap();
        let t_tick = first_arm + 2.0;
        assert!(!lh.step(t_tick, None).unwrap().reinforced);
        let rearmed = lh.inner.arm_time();
        assert!(
            (rearmed - (t_tick + second_interval)).abs() < 1e-9,
            "rearmed={rearmed} expected={}",
            t_tick + second_interval
        );
        let e = ResponseEvent::new(rearmed);
        assert!(lh.step(rearmed, Some(&e)).unwrap().reinforced);
    }

    #[test]
    fn limited_hold_conformance_fi5_hold2_trajectory() {
        // Mirrors conformance/atomic/limited_hold_fi.json.
        let mut lh = LimitedHold::new(FI::new(5.0).unwrap(), 2.0).unwrap();
        let steps: Vec<(f64, Option<f64>, bool)> = vec![
            (0.0, Some(0.0), false),
            (1.0, Some(1.0), false),
            (4.0, Some(4.0), false),
            (6.0, Some(6.0), true),
            (10.0, Some(10.0), false), // window after 6 is [11, 13], still inside pre-arm
            (11.5, Some(11.5), true),
            (20.0, None, false),
            (30.0, Some(30.0), false),
        ];
        for (now, ev_time, expect_rf) in steps {
            let ev = ev_time.map(ResponseEvent::new);
            let out = lh.step(now, ev.as_ref()).unwrap();
            assert_eq!(out.reinforced, expect_rf, "unexpected outcome at now={now}");
            if expect_rf {
                assert_eq!(out.reinforcer.as_ref().unwrap().time, now);
            }
        }
    }

    #[test]
    fn limited_hold_generic_bound_compiles_for_all_armable() {
        // Type-level check that FI / VI / RI each satisfy the bound.
        let _a: LimitedHold<FI> = LimitedHold::new(FI::new(5.0).unwrap(), 2.0).unwrap();
        let _b: LimitedHold<VI> =
            LimitedHold::new(VI::new(10.0, 12, Some(1)).unwrap(), 2.0).unwrap();
        let _c: LimitedHold<RI> = LimitedHold::new(RI::new(5.0, Some(1)).unwrap(), 2.0).unwrap();
    }

    #[test]
    fn limited_hold_rejects_non_monotonic_time() {
        let mut lh = LimitedHold::new(FI::new(5.0).unwrap(), 2.0).unwrap();
        lh.step(3.0, None).unwrap();
        let err = lh.step(2.0, None).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    #[test]
    fn limited_hold_rejects_event_now_mismatch() {
        let mut lh = LimitedHold::new(FI::new(5.0).unwrap(), 2.0).unwrap();
        let bad = ResponseEvent::new(6.0);
        let err = lh.step(5.0, Some(&bad)).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    #[test]
    fn limited_hold_reset_restores_inner_and_clock() {
        let mut lh = LimitedHold::new(FI::new(5.0).unwrap(), 2.0).unwrap();
        let e = ResponseEvent::new(6.0);
        lh.step(6.0, Some(&e)).unwrap();
        lh.reset();
        // After reset, step at earlier time is allowed (clock cleared).
        let e2 = ResponseEvent::new(5.0);
        assert!(lh.step(5.0, Some(&e2)).unwrap().reinforced);
    }
}
