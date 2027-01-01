//! Timeout (TO) schedule wrapper — Leitenberg (1965).
//!
//! A timeout (TO) is a period following reinforcement during which the
//! underlying reinforcement schedule is suspended: responses do not
//! advance the inner schedule, and no reinforcement is available. When
//! `reset_on_response` is true, any response during the timeout
//! extends the window (punishment contingency for responding in
//! timeout).
//!
//! # The clock of the wrapped schedule
//!
//! The clock of the wrapped schedule stands still during the timeout, as
//! that of a component of `Multiple` does while another is in force. In
//! FI 1 TO 5, a fixed interval of one minute follows each timeout of five
//! (Ferster & Skinner, 1957, chapter 5): a clock that went on would have run
//! out before the timeout ended. Counts of responses are not affected.
//!
//! # References
//!
//! Ferster, C. B., & Skinner, B. F. (1957). *Schedules of
//! reinforcement*. Appleton-Century-Crofts.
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
/// response within the window restarts the timeout clock. The clock of the
/// inner schedule stands still meanwhile.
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
    /// When the timeout in progress, or the last one, began.
    began: f64,
    /// The time of the timeouts that are over, which the clock of the
    /// wrapped schedule leaves out.
    left_out: f64,
    /// During a timeout: when the last reinforcer came.
    last_reinforcer: Option<f64>,
}

impl Window {
    /// The time at `now` on the clock of the wrapped schedule.
    fn local(&self, now: f64) -> f64 {
        match self.timeout_ends {
            Some(_) => self.began - self.left_out,
            None => now - self.left_out,
        }
    }

    /// End the timeout if it is over at `now`: the clock of the wrapped
    /// schedule goes on from the end of the timeout. Returns whether the
    /// wrapped schedule is in force.
    fn go_on(&mut self, now: f64, at: &mut At<'_>) -> bool {
        let Some(ends) = self.timeout_ends else {
            return true;
        };
        if now + TIME_TOL < ends {
            return false;
        }
        let local = self.local(ends);
        self.timeout_ends = None;
        self.left_out += ends - self.began;
        let since = self.last_reinforcer.map(|t| (ends - t).max(0.0));
        at.say(0, Note::Activate(local, since));
        true
    }

    /// Take the answer of the wrapped schedule: a timeout starts at the
    /// reinforcer.
    fn hear(&mut self, at: &mut At<'_>) -> Result<Next> {
        let now = at.now;
        let outcome = at.said();
        if outcome.reinforced {
            if let Some(reinforcer) = outcome.reinforcer.as_mut() {
                reinforcer.time = now;
            }
            let started = MetaValue::Bool(true);
            outcome.meta.insert("timeout_started".to_string(), started);
            at.say(0, Note::Leave(self.local(now)));
            at.tell()?;
            self.timeout_ends = Some(now + self.duration);
            self.began = now;
            self.last_reinforcer = Some(now);
        }
        Ok(Next::Said)
    }

    fn clear(&mut self) {
        self.timeout_ends = None;
        self.began = 0.0;
        self.left_out = 0.0;
        self.last_reinforcer = None;
    }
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
            began: 0.0,
            left_out: 0.0,
            last_reinforcer: None,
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

schedule_by_table!(Timeout);

impl Rule for Window {
    fn step(&mut self, _place: usize, said: Option<Outcome>, at: &mut At<'_>) -> Result<Next> {
        if let Some(outcome) = said {
            at.answer(outcome);
            return self.hear(at);
        }
        let now = at.now;
        // Still in timeout: optionally extend on response, never step
        // inner.
        if !self.go_on(now, at) {
            if at.response.is_some() && self.reset_on_response {
                self.timeout_ends = Some(now + self.duration);
            }
            return Ok(
                at.answer(Outcome::empty().with_meta("timeout_active", MetaValue::Bool(true)))
            );
        }
        at.tell()?;
        let local = self.local(now);
        if !at.step_simple_at(0, local, at.response.is_some())? {
            return Ok(Next::Ask(0, local, at.response));
        }
        self.hear(at)
    }

    fn told(&mut self, note: Note, at: &mut At<'_>) {
        match note {
            Note::Reset => {
                self.clear();
                at.pass_on(note);
            }
            Note::Restart { now, times, .. } => {
                if now < self.began {
                    // The clock was set back.
                    self.clear();
                } else if self.timeout_ends.take().is_some() {
                    self.left_out += now - self.began;
                }
                at.restart_all(self.local(now), times);
            }
            Note::Activate(now, since) => {
                if self.go_on(now, at) {
                    at.say(0, Note::Activate(self.local(now), since));
                } else {
                    self.last_reinforcer = since.map(|since| now - since);
                }
            }
            Note::LastReinforcer(now, since) => {
                if self.go_on(now, at) {
                    at.say(0, Note::LastReinforcer(self.local(now), since));
                } else {
                    self.last_reinforcer = since.map(|since| now - since);
                }
            }
            Note::Leave(now) => {
                if self.go_on(now, at) {
                    at.say(0, Note::Leave(self.local(now)));
                }
            }
            Note::PassOver(now) => {
                if self.go_on(now, at) {
                    at.say(0, Note::PassOver(self.local(now)));
                }
            }
            Note::OtherReinforcer | Note::StartOver => at.pass_on(note),
            Note::CancelSetUp(_) => {}
        }
    }

    fn wake(&self, _now: f64, inside: &Inside<'_>) -> Wake {
        match self.timeout_ends {
            None => {
                let wake = inside.wake(0);
                Wake {
                    time: early(wake.time + self.left_out),
                    ..wake
                }
            }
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
        self.timeout_ends
            .is_none()
            .then(|| missed.at(self.local(missed.last)))
    }

    fn quiet(
        &self,
        now: f64,
        _operandum: Option<&str>,
        labels: &mut Labels,
    ) -> Option<(usize, f64)> {
        if self.timeout_ends.is_none() {
            return Some((0, self.local(now)));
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
