//! Timeout (TO) schedule wrapper — Leitenberg (1965).
//!
//! A timeout (TO) is a period following reinforcement during which the
//! underlying reinforcement schedule is suspended: responses do not
//! advance the inner schedule, and no reinforcement is available. When
//! `reset_on_response` is true, any response during the timeout
//! extends the window (punishment contingency for responding in
//! timeout).
//!
//! # References
//!
//! Leitenberg, H. (1965). Is time-out from positive reinforcement an
//! aversive event? A review of the experimental evidence.
//! *Psychological Bulletin*, 64(6), 428-441.
//! <https://doi.org/10.1037/h0022657>

#[allow(unused_imports)]
use crate::prelude::*;

use alloc::collections::BTreeMap;

use crate::constants::TIME_TOL;
use crate::errors::ContingencyError;
use crate::schedule::{Schedule, Wake};
use crate::schedules::table::{
    as_any, early, schedule_by_table, At, Inside, Labels, Missed, Next, Note, Rule, Table, Takes,
};
use crate::types::{MetaValue, Outcome};
use crate::Result;

/// Timeout (TO) wrapper.
///
/// After the inner schedule reinforces, the wrapper enters a timeout
/// window of `duration` during which responses are ignored and no
/// reinforcement is possible. If `reset_on_response` is true, a
/// response within the window restarts the timeout clock.
///
/// # References
///
/// Leitenberg, H. (1965). Is time-out from positive reinforcement an
/// aversive event? A review of the experimental evidence.
/// *Psychological Bulletin*, 64(6), 428-441.
pub struct Timeout {
    table: Table,
}

/// Places: the wrapped schedule.
struct Window {
    duration: f64,
    reset_on_response: bool,
    timeout_ends: Option<f64>,
}

impl core::fmt::Debug for Timeout {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let rule: &Window = self.table.rule();
        f.debug_struct("Timeout")
            .field("duration", &rule.duration)
            .field("reset_on_response", &rule.reset_on_response)
            .field("timeout_ends", &rule.timeout_ends)
            .field("last_now", &self.table.last_now())
            .finish()
    }
}

impl Timeout {
    /// Construct a Timeout wrapper.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `duration <= 0` or not finite.
    pub fn new(inner: Box<dyn Schedule>, duration: f64, reset_on_response: bool) -> Result<Self> {
        if !duration.is_finite() || duration <= 0.0 {
            return Err(ContingencyError::Config(format!(
                "Timeout requires duration > 0, got {duration}"
            )));
        }
        let rule = Window {
            duration,
            reset_on_response,
            timeout_ends: None,
        };
        Ok(Self {
            table: Table::new(rule, vec![Some(inner)]),
        })
    }

    /// The configured timeout duration.
    pub fn duration(&self) -> f64 {
        self.table.rule::<Window>().duration
    }

    /// Whether a response during the timeout restarts its clock.
    pub fn reset_on_response(&self) -> bool {
        self.table.rule::<Window>().reset_on_response
    }

    /// Whether the wrapper is currently in a timeout window.
    pub fn in_timeout(&self) -> bool {
        self.table.rule::<Window>().timeout_ends.is_some()
    }
}

impl Window {
    /// A timeout starts at the reinforcer.
    fn hear(&mut self, now: f64, outcome: &mut Outcome) {
        if outcome.reinforced {
            self.timeout_ends = Some(now + self.duration);
            let started = MetaValue::Bool(true);
            outcome.meta.insert("timeout_started".to_string(), started);
        }
    }
}

schedule_by_table!(Timeout);

impl Rule for Window {
    fn step(&mut self, _place: usize, said: Option<Outcome>, at: &mut At<'_>) -> Result<Next> {
        let now = at.now;
        if let Some(mut outcome) = said {
            self.hear(now, &mut outcome);
            return Ok(at.answer(outcome));
        }
        // Clear the timeout if the clock has advanced past its end.
        if self.timeout_ends.is_some_and(|ends| now + TIME_TOL >= ends) {
            self.timeout_ends = None;
        }
        // Still in timeout: optionally extend on response, never step
        // inner.
        if self.timeout_ends.is_some() {
            if at.response.is_some() && self.reset_on_response {
                self.timeout_ends = Some(now + self.duration);
            }
            return Ok(
                at.answer(Outcome::empty().with_meta("timeout_active", MetaValue::Bool(true)))
            );
        }
        if !at.step_simple(0, at.response.is_some())? {
            return Ok(at.ask(0));
        }
        self.hear(now, at.said());
        Ok(Next::Said)
    }

    fn told(&mut self, note: Note, at: &mut At<'_>) {
        match note {
            Note::Reset | Note::Restart { .. } => self.timeout_ends = None,
            Note::CancelSetUp(_) => return,
            _ => {}
        }
        at.pass_on(note);
    }

    fn wake(&self, _now: f64, inside: &Inside<'_>) -> Wake {
        match self.timeout_ends {
            None => inside.wake(0),
            Some(ends) => Wake {
                time: early(ends),
                after: if self.reset_on_response { 1 } else { u64::MAX },
            },
        }
    }

    fn takes(&self, inside: &Inside<'_>) -> Takes {
        match self.timeout_ends {
            None => inside.takes(0),
            Some(_) => Takes::ALL,
        }
    }

    fn missed(&mut self, _place: usize, missed: Missed) -> Option<Missed> {
        self.timeout_ends.is_none().then_some(missed)
    }

    fn quiet(
        &self,
        now: f64,
        _operandum: Option<&str>,
        labels: &mut Labels,
    ) -> Option<(usize, f64)> {
        if self.timeout_ends.is_none() {
            return Some((0, now));
        }
        labels.add("timeout_active", || MetaValue::Bool(true));
        None
    }

    fn state(&self) -> BTreeMap<String, MetaValue> {
        let mut state = BTreeMap::new();
        state.insert(
            "in_timeout".to_string(),
            MetaValue::Bool(self.timeout_ends.is_some()),
        );
        state
    }

    as_any!();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedules::FR;
    use crate::types::ResponseEvent;

    fn respond<S: Schedule>(s: &mut S, now: f64) -> Outcome {
        let ev = ResponseEvent::new(now);
        s.step(now, Some(&ev)).expect("step should succeed")
    }

    #[test]
    fn construct_rejects_non_positive_duration() {
        let inner = Box::new(FR::new(1).unwrap());
        assert!(matches!(
            Timeout::new(inner, 0.0, false),
            Err(ContingencyError::Config(_))
        ));
        let inner = Box::new(FR::new(1).unwrap());
        assert!(matches!(
            Timeout::new(inner, -1.0, false),
            Err(ContingencyError::Config(_))
        ));
    }

    #[test]
    fn suspends_inner_during_timeout_window() {
        // FR(1) would reinforce every response; Timeout(2.0) gates it.
        let mut s = Timeout::new(Box::new(FR::new(1).unwrap()), 2.0, false).unwrap();
        let o1 = respond(&mut s, 0.0);
        assert!(o1.reinforced);
        assert_eq!(o1.meta.get("timeout_started"), Some(&MetaValue::Bool(true)));
        // Within timeout: response returns unreinforced with active flag.
        let o2 = respond(&mut s, 1.0);
        assert!(!o2.reinforced);
        assert_eq!(o2.meta.get("timeout_active"), Some(&MetaValue::Bool(true)));
        // Exactly at end of timeout: clock advances past end; inner stepped.
        let o3 = respond(&mut s, 2.0);
        assert!(o3.reinforced);
    }

    #[test]
    fn reset_on_response_extends_window() {
        let mut s = Timeout::new(Box::new(FR::new(1).unwrap()), 2.0, true).unwrap();
        let o0 = respond(&mut s, 0.0);
        assert!(o0.reinforced);
        // Responding at t=1.0 within the timeout extends it to 3.0.
        let o1 = respond(&mut s, 1.0);
        assert!(!o1.reinforced);
        assert_eq!(o1.meta.get("timeout_active"), Some(&MetaValue::Bool(true)));
        // Now at t=2.0 we would have exited the original window but the
        // window was extended to 3.0 — still active.
        let o2 = respond(&mut s, 2.0);
        assert!(!o2.reinforced);
        assert_eq!(o2.meta.get("timeout_active"), Some(&MetaValue::Bool(true)));
        // After the extended window ends (t=3.0 now >= extended_ends=3.0
        // because the last extension was at t=1.0 → ends=3.0, and the
        // tick at t=2.0 also extended → ends=4.0). Use a silent tick to
        // simply let the clock pass the end without further extension.
        let o_tick = s.step(5.0, None).unwrap();
        assert!(!o_tick.reinforced);
        // Now the timeout is cleared; the next response reinforces.
        let o3 = respond(&mut s, 5.0);
        assert!(o3.reinforced);
    }

    #[test]
    fn reset_clears_timeout() {
        let mut s = Timeout::new(Box::new(FR::new(1).unwrap()), 10.0, false).unwrap();
        respond(&mut s, 0.0);
        assert!(s.in_timeout());
        s.reset();
        assert!(!s.in_timeout());
        // Fresh schedule — next response reinforces immediately.
        let o = respond(&mut s, 0.0);
        assert!(o.reinforced);
    }

    #[test]
    fn rejects_non_monotonic_time() {
        let mut s = Timeout::new(Box::new(FR::new(1).unwrap()), 1.0, false).unwrap();
        respond(&mut s, 5.0);
        let ev = ResponseEvent::new(4.0);
        assert!(matches!(
            s.step(4.0, Some(&ev)),
            Err(ContingencyError::State(_))
        ));
    }

    #[test]
    fn rejects_mismatched_event_time() {
        let mut s = Timeout::new(Box::new(FR::new(1).unwrap()), 1.0, false).unwrap();
        let ev = ResponseEvent::new(0.5);
        assert!(matches!(
            s.step(1.0, Some(&ev)),
            Err(ContingencyError::State(_))
        ));
    }
}
