//! Interlocking schedule — Ferster & Skinner (1957).
//!
//! The ratio requirement decreases linearly with the time since the last
//! reinforcer and reaches 1 at the end of the window `T` (Ferster &
//! Skinner, 1957, p. 222). The decision follows the apparatus of Berryman
//! and Nevin (1962, p. 214): a response arm advances one step per response
//! and a time arm is driven by a motor; the contingency is set up when the
//! arms meet. With `n` responses and elapsed time `t` since the last
//! reinforcer, they meet when `n / R_0 + t / T >= 1`, that is when
//! `n * T >= R_0 * (T - t)`, and the response that makes them meet is
//! reinforced. As a whole number of responses the requirement is
//!
//! ```text
//! R(t) = max(1, ceil(R_0 * (1 - t / T)))
//! ```
//!
//! and it is 1 once `t >= T`. With the motor stopped this is FR `R_0`;
//! with responses ignored the first response after `T` is reinforced.
//!
//! # References
//!
//! Ferster, C. B., & Skinner, B. F. (1957). *Schedules of
//! reinforcement* (pp. 501-502). Appleton-Century-Crofts.
//!
//! Berryman, R., & Nevin, J. A. (1962). Interlocking schedules of
//! reinforcement. *Journal of the Experimental Analysis of Behavior*,
//! 5(2), 213-223. <https://doi.org/10.1901/jeab.1962.5-213>

#[allow(unused_imports)]
use crate::prelude::*;

use alloc::collections::BTreeMap;

use crate::errors::ContingencyError;
use crate::helpers::checks::{check_event, check_time};
use crate::helpers::decimal::linear_decay_ceil;
use crate::schedule::{Schedule, Wake};
use crate::types::{MetaValue, Outcome, Reinforcer, ResponseEvent};
use crate::Result;

/// Linearly-decaying interlocking ratio/interval schedule.
#[derive(Debug)]
pub struct InterlockingSchedule {
    r0: u64,
    t_window: f64,
    count: u64,
    anchor: Option<f64>,
    last_now: Option<f64>,
}

impl InterlockingSchedule {
    /// Construct an interlocking schedule.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `initial_ratio < 1` or
    /// `decay_time <= 0` / non-finite.
    pub fn new(initial_ratio: u64, decay_time: f64) -> Result<Self> {
        if initial_ratio < 1 {
            return Err(ContingencyError::Config(format!(
                "InterlockingSchedule requires initial_ratio >= 1, got {initial_ratio}"
            )));
        }
        if !decay_time.is_finite() || decay_time <= 0.0 {
            return Err(ContingencyError::Config(format!(
                "InterlockingSchedule requires decay_time > 0, got {decay_time}"
            )));
        }
        Ok(Self {
            r0: initial_ratio,
            t_window: decay_time,
            count: 0,
            anchor: None,
            last_now: None,
        })
    }

    /// The ratio requirement `R_0` at `t = 0` since last reinforcement.
    pub fn initial_ratio(&self) -> u64 {
        self.r0
    }

    /// The time window `T` after which the requirement is 1.
    pub fn decay_time(&self) -> f64 {
        self.t_window
    }

    /// Responses emitted since the last reinforcement (or anchor).
    pub fn response_count(&self) -> u64 {
        self.count
    }

    /// Effective requirement at `now`.
    ///
    /// If the schedule has not been anchored yet (no prior step), the
    /// reference time is implicitly `now` — so this returns `R_0`.
    ///
    /// This is the smallest `n >= 1` with `n * T >= R_0 * (T - t)`. The
    /// times are taken as the decimal numbers they print as, so the
    /// comparison is exact: at `R_0 = 10, T = 10` the requirement is 2 at
    /// `t = 8` and 3 at `t = 7.5`.
    pub fn current_requirement(&self, now: f64) -> u64 {
        let Some(anchor) = self.anchor else {
            return self.r0;
        };
        let elapsed = now - anchor;
        if elapsed < 0.0 {
            return self.r0;
        }
        if !elapsed.is_finite() {
            // An infinite or NaN time: past any window.
            return 1;
        }
        // Compared with `T` exactly, not as the rounded `elapsed`.
        linear_decay_ceil(self.r0, anchor, now, self.t_window).max(1)
    }
}

impl Schedule for InterlockingSchedule {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        check_time(now, self.last_now)?;
        check_event(now, event)?;
        self.last_now = Some(now);

        // Anchor on the first tick.
        if self.anchor.is_none() {
            self.anchor = Some(now);
        }
        if event.is_none() {
            return Ok(Outcome::empty());
        }

        let requirement = self.current_requirement(now);
        self.count += 1;
        if self.count >= requirement {
            self.count = 0;
            self.anchor = Some(now);
            return Ok(Outcome::reinforced(Reinforcer::at(now)));
        }
        Ok(Outcome::empty())
    }

    fn wake(&self) -> Wake {
        match self.anchor {
            // The first step is where the time counts from.
            None => Wake::EVERY,
            // What a response has to complete depends on when it comes.
            Some(_) => Wake::RESPONSE,
        }
    }

    fn missed(&mut self, last: f64, _responses: u64) {
        self.last_now = Some(last);
    }

    fn state(&self) -> BTreeMap<String, MetaValue> {
        let mut state = BTreeMap::new();
        state.insert(
            "response_count".to_string(),
            MetaValue::Int(self.count as i64),
        );
        if let Some(anchor) = self.anchor {
            state.insert("anchor".to_string(), MetaValue::Float(anchor));
        }
        state
    }

    fn reset(&mut self) {
        self.count = 0;
        self.anchor = None;
        self.last_now = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn respond<S: Schedule>(s: &mut S, now: f64) -> Outcome {
        let ev = ResponseEvent::new(now);
        s.step(now, Some(&ev)).expect("step should succeed")
    }

    #[test]
    fn construct_rejects_zero_ratio() {
        assert!(matches!(
            InterlockingSchedule::new(0, 10.0),
            Err(ContingencyError::Config(_))
        ));
    }

    #[test]
    fn construct_rejects_non_positive_decay() {
        assert!(matches!(
            InterlockingSchedule::new(5, 0.0),
            Err(ContingencyError::Config(_))
        ));
        assert!(matches!(
            InterlockingSchedule::new(5, -1.0),
            Err(ContingencyError::Config(_))
        ));
    }

    #[test]
    fn fires_on_r0_with_no_elapsed_time() {
        // Anchor is the first step at t=0.0. Rapid responding at the
        // same timestamp keeps the requirement at R_0.
        let mut s = InterlockingSchedule::new(5, 10.0).unwrap();
        for _ in 0..4 {
            assert!(!respond(&mut s, 0.0).reinforced);
        }
        let o = respond(&mut s, 0.0);
        assert!(o.reinforced);
    }

    #[test]
    fn requirement_decays_with_elapsed_time() {
        // R_0=10, T=10 → at t=5 the requirement is 5.
        let mut s = InterlockingSchedule::new(10, 10.0).unwrap();
        // Anchor the schedule at t=0.0 via a pure tick.
        let _ = s.step(0.0, None).unwrap();
        assert_eq!(s.current_requirement(5.0), 5);
        // 5 responses at t=5 should reinforce on the 5th.
        for _ in 0..4 {
            assert!(!respond(&mut s, 5.0).reinforced);
        }
        let o = respond(&mut s, 5.0);
        assert!(o.reinforced);
    }

    #[test]
    fn requirement_is_one_once_the_decay_time_has_passed() {
        // R_0=4, T=2, at t=2 elapsed >= T: the time arm has made contact,
        // so the next response is reinforced.
        let mut s = InterlockingSchedule::new(4, 2.0).unwrap();
        let _ = s.step(0.0, None).unwrap();
        assert_eq!(s.current_requirement(2.0), 1);
        assert_eq!(s.current_requirement(50.0), 1);
        let o = respond(&mut s, 2.0);
        assert!(o.reinforced);
    }

    #[test]
    fn requirement_rounds_up_between_whole_numbers() {
        // R_0=10, T=10, t=7.5: the arms touch when n/10 + 7.5/10 >= 1,
        // that is at the third response (10 * 0.25 = 2.5).
        let mut s = InterlockingSchedule::new(10, 10.0).unwrap();
        let _ = s.step(0.0, None).unwrap();
        assert_eq!(s.current_requirement(7.5), 3);
        assert!(!respond(&mut s, 7.5).reinforced);
        assert!(!respond(&mut s, 7.5).reinforced);
        assert!(respond(&mut s, 7.5).reinforced);
    }

    #[test]
    fn requirement_never_falls_below_one() {
        // R_0=10, T=10, t=9.95: 10 * 0.005 = 0.05 rounds up to 1.
        let mut s = InterlockingSchedule::new(10, 10.0).unwrap();
        let _ = s.step(0.0, None).unwrap();
        assert_eq!(s.current_requirement(9.95), 1);
    }

    #[test]
    fn non_response_tick_never_reinforces() {
        let mut s = InterlockingSchedule::new(3, 5.0).unwrap();
        for t in [0.0_f64, 1.0, 2.0, 10.0] {
            let o = s.step(t, None).unwrap();
            assert!(!o.reinforced);
        }
    }

    #[test]
    fn reset_clears_state() {
        let mut s = InterlockingSchedule::new(3, 5.0).unwrap();
        respond(&mut s, 0.0);
        respond(&mut s, 0.0);
        s.reset();
        assert_eq!(s.response_count(), 0);
        // After reset, first response counts as response 1 (not reinforced).
        assert!(!respond(&mut s, 0.0).reinforced);
    }

    #[test]
    fn rejects_non_monotonic_time() {
        let mut s = InterlockingSchedule::new(3, 5.0).unwrap();
        respond(&mut s, 5.0);
        let ev = ResponseEvent::new(4.0);
        assert!(matches!(
            s.step(4.0, Some(&ev)),
            Err(ContingencyError::State(_))
        ));
    }

    #[test]
    fn requirement_at_an_exact_integer_value() {
        // 10 * (1 - 8/10) is 1.9999999999999996 in floating point.
        let mut s = InterlockingSchedule::new(10, 10.0).unwrap();
        let _ = s.step(0.0, None).unwrap();
        assert_eq!(s.current_requirement(8.0), 2);
        assert!(!respond(&mut s, 8.0).reinforced);
        assert!(respond(&mut s, 8.0).reinforced);
    }

    #[test]
    fn requirement_at_an_exact_integer_value_with_decimal_times() {
        for (anchor, now, expected) in [
            (0.0, 0.1, 9),
            (0.0, 0.8, 2),
            (0.1, 0.5, 6),
            (0.1, 0.9, 2),
            (3.7, 3.8, 9),
        ] {
            let mut s = InterlockingSchedule::new(10, 1.0).unwrap();
            let _ = s.step(anchor, None).unwrap();
            assert_eq!(s.current_requirement(now), expected, "{anchor} {now}");
        }
    }

    #[test]
    fn requirement_matches_formula_for_integer_times() {
        for r0 in 1..=60_u64 {
            for t in 1..=60_u64 {
                let mut s = InterlockingSchedule::new(r0, t as f64).unwrap();
                let _ = s.step(0.0, None).unwrap();
                for elapsed in 0..=t {
                    let expected = (r0 * (t - elapsed)).div_ceil(t).max(1);
                    assert_eq!(s.current_requirement(elapsed as f64), expected);
                }
            }
        }
    }

    #[test]
    fn requirement_is_exact_where_floating_point_rounds_up_past_it() {
        // (4.1 - 0.1) is 3.9999999999999996 in floating point, so
        // ceil(10 * (1 - 0.39999999999999997)) would be 7.
        let mut s = InterlockingSchedule::new(10, 10.0).unwrap();
        let _ = s.step(0.1, None).unwrap();
        assert_eq!(s.current_requirement(4.1), 6);
    }

    #[test]
    fn requirement_compares_the_window_exactly() {
        // 0.4 - 0.1 is 0.30000000000000004 in floating point, equal to T,
        // but the decimal elapsed time 0.3 is below T.
        let mut s =
            InterlockingSchedule::new(1_000_000_000_000_000_000, 0.300_000_000_000_000_04).unwrap();
        let _ = s.step(0.1, None).unwrap();
        assert_eq!(s.current_requirement(0.4), 134);
        let mut s = InterlockingSchedule::new(10, 1.860_251_638_202_274_7e-9).unwrap();
        let _ = s.step(5_961_858.291_588_373, None).unwrap();
        assert_eq!(s.current_requirement(5_961_858.291_588_374), 5);
    }

    #[test]
    fn requirement_before_any_step_is_initial_ratio() {
        let s = InterlockingSchedule::new(10, 10.0).unwrap();
        assert_eq!(s.current_requirement(3.0), 10);
        assert_eq!(s.current_requirement(f64::INFINITY), 10);
        assert_eq!(s.current_requirement(f64::NAN), 10);
    }

    #[test]
    fn requirement_for_infinite_nan_and_earlier_times() {
        let mut s = InterlockingSchedule::new(10, 10.0).unwrap();
        let _ = s.step(5.0, None).unwrap();
        assert_eq!(s.current_requirement(f64::INFINITY), 1);
        assert_eq!(s.current_requirement(f64::NAN), 1);
        assert_eq!(s.current_requirement(4.0), 10);
    }

    #[test]
    fn requirement_is_one_when_elapsed_rounds_below_decay_time() {
        let mut s =
            InterlockingSchedule::new(1_000_000_000_000, 2.329_749_513_592_393_2e-8).unwrap();
        let _ = s.step(655_408.571_420_871_2, None).unwrap();
        assert_eq!(s.current_requirement(655_408.571_420_894_5), 1);
    }

    #[test]
    fn requirement_is_exact_beyond_128_bits() {
        // The shortest positive f64 has elapsed, so the requirement is just
        // below R_0 and rounds up to R_0.
        let mut s = InterlockingSchedule::new(u64::MAX, f64::MAX).unwrap();
        let _ = s.step(0.0, None).unwrap();
        assert_eq!(s.current_requirement(0.0), u64::MAX);
        assert_eq!(s.current_requirement(5e-324), u64::MAX);
        assert_eq!(s.current_requirement(f64::MAX), 1);
    }
}
