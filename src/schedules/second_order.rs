//! Second-order schedule — Kelleher (1966).
//!
//! A second-order schedule nests an inner "unit" schedule inside an
//! outer "overall" schedule. Completions of the unit count as single
//! responses toward the overall schedule's requirement; only the
//! overall's reinforcement is subject-visible.
//!
//! Semantics (direct port from the Python reference):
//!
//! 1. Every `step` delegates to the unit schedule.
//! 2. If the unit reinforces, that reinforcer is suppressed, the unit
//!    starts its next cycle at `now` ([`Schedule::restart`]: FI, VI and
//!    RI time their next interval from there, Lag keeps its completed
//!    units), and a synthesised `ResponseEvent` tagged
//!    `operandum = "__unit_completion__"` is fed to the overall at
//!    the same `now`.
//! 3. If the unit does *not* reinforce, the overall is still stepped
//!    with `event = None` so time-based overalls accumulate elapsed
//!    time correctly.
//! 4. When the overall reinforces on the synthetic event, the
//!    returned outcome carries `meta["second_order"] = true`.
//!
//! # References
//!
//! Kelleher, R. T. (1966). Chaining and conditioned reinforcement. In
//! W. K. Honig (Ed.), *Operant behavior: Areas of research and
//! application* (pp. 160-212). Appleton-Century-Crofts.

#[allow(unused_imports)]
use crate::prelude::*;

use alloc::collections::BTreeMap;

use crate::schedule::{Schedule, Wake};
use crate::schedules::table::{
    as_any, schedule_by_table, At, Inside, Labels, Missed, Next, Note, Response, Rule, Table, Takes,
};
use crate::types::{MetaValue, Outcome};
use crate::Result;

/// Operandum tag for the internally-synthesised unit-completion event.
pub const UNIT_COMPLETION_OPERANDUM: &str = "__unit_completion__";

/// Nested second-order schedule `overall(unit)`.
pub struct SecondOrder {
    table: Table,
}

/// Places: the overall schedule, the unit.
struct Units {
    /// When this schedule (or a compound around it) last delivered.
    last_reinforcer: Option<f64>,
    unit_completions: u64,
    /// The unit was completed at the step in progress.
    completed: bool,
}

impl core::fmt::Debug for SecondOrder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let rule: &Units = self.table.rule();
        f.debug_struct("SecondOrder")
            .field("last_now", &self.table.last_now())
            .field("unit_completions", &rule.unit_completions)
            .finish()
    }
}

impl SecondOrder {
    /// Construct a second-order schedule.
    pub fn new(overall: Box<dyn Schedule>, unit: Box<dyn Schedule>) -> Self {
        let rule = Units {
            last_reinforcer: None,
            unit_completions: 0,
            completed: false,
        };
        Self {
            table: Table::new(rule, vec![Some(overall), Some(unit)]),
        }
    }

    /// Cumulative unit completions since construction or last reset.
    pub fn unit_completions(&self) -> u64 {
        self.table.rule::<Units>().unit_completions
    }
}

schedule_by_table!(SecondOrder);

impl Rule for Units {
    fn step(&mut self, place: usize, said: Option<Outcome>, at: &mut At<'_>) -> Result<Next> {
        let now = at.now;
        let overall = match (place, said) {
            (1, Some(unit)) => {
                self.completed = unit.reinforced;
                if self.completed {
                    at.restart(1, now, 1);
                    at.tell_later()?;
                    self.unit_completions += 1;
                }
                return Ok(Next::Ask(0, now, self.completed.then_some(Response::Unit)));
            }
            (_, Some(overall)) => overall,
            _ => return Ok(at.ask(1)),
        };
        if overall.reinforced {
            self.last_reinforcer = Some(now);
            if !self.completed {
                // Time brought it, in the middle of a unit.
                at.say(1, Note::OtherReinforcer);
                at.say(1, Note::LastReinforcer(now, Some(0.0)));
                at.tell_later()?;
            }
            return Ok(at.answer(overall.with_meta("second_order", MetaValue::Bool(true))));
        }
        if self.completed {
            let since = self.last_reinforcer.map(|t| now - t);
            at.say(1, Note::LastReinforcer(now, since));
            at.tell_later()?;
            return Ok(
                at.answer(Outcome::empty().with_meta("unit_completed", MetaValue::Bool(true)))
            );
        }
        Ok(at.answer(Outcome::empty()))
    }

    fn told(&mut self, note: Note, at: &mut At<'_>) {
        match note {
            Note::Reset => {
                self.last_reinforcer = None;
                self.unit_completions = 0;
            }
            Note::Restart { now, .. } => {
                self.last_reinforcer = Some(now);
                self.unit_completions = 0;
            }
            Note::Activate(now, since) | Note::LastReinforcer(now, since) => {
                self.last_reinforcer = since.map(|since| now - since);
            }
            Note::CancelSetUp(_) => return,
            _ => {}
        }
        at.pass_on(note);
    }

    fn wake(&self, _now: f64, inside: &Inside<'_>) -> Wake {
        // A response reaches the overall schedule only through the unit.
        let (overall, unit) = (inside.wake(0), inside.wake(1));
        Wake {
            time: overall.time.min(unit.time),
            ..unit
        }
    }

    fn takes(&self, inside: &Inside<'_>) -> Takes {
        inside.takes(1)
    }

    fn missed(&mut self, place: usize, missed: Missed) -> Option<Missed> {
        Some(if place == 0 {
            missed.only(None)
        } else {
            missed
        })
    }

    fn is_silent(&self, _inside: &Inside<'_>) -> bool {
        true
    }

    fn quiet(
        &self,
        _now: f64,
        _operandum: Option<&str>,
        _labels: &mut Labels,
    ) -> Option<(usize, f64)> {
        None
    }

    fn state(&self) -> BTreeMap<String, MetaValue> {
        let mut state = BTreeMap::new();
        state.insert(
            "unit_completions".to_string(),
            MetaValue::Int(self.unit_completions as i64),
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
    fn fr_of_fr_counts_unit_completions() {
        // FR3(FR2): 2 responses → unit completes (swallowed, counts as 1 toward overall).
        // 6 responses total → 3 unit completions → overall fires.
        let overall = Box::new(FR::new(3).unwrap());
        let unit = Box::new(FR::new(2).unwrap());
        let mut s = SecondOrder::new(overall, unit);

        let mut reinforced_at: Option<f64> = None;
        for i in 1..=6 {
            let t = i as f64;
            let o = respond(&mut s, t);
            if o.reinforced {
                reinforced_at = Some(t);
                assert_eq!(o.meta.get("second_order"), Some(&MetaValue::Bool(true)));
            } else if i % 2 == 0 {
                // Every 2nd response is a unit completion.
                assert_eq!(o.meta.get("unit_completed"), Some(&MetaValue::Bool(true)));
            }
        }
        assert_eq!(reinforced_at, Some(6.0));
        assert_eq!(s.unit_completions(), 3);
    }

    #[test]
    fn unit_reinforcer_is_suppressed() {
        let overall = Box::new(FR::new(5).unwrap());
        let unit = Box::new(FR::new(1).unwrap());
        let mut s = SecondOrder::new(overall, unit);
        // First 4 unit completions: overall not yet satisfied; outcomes
        // should not carry a subject-visible reinforcer.
        for i in 1..=4 {
            let o = respond(&mut s, i as f64);
            assert!(!o.reinforced);
            assert!(o.reinforcer.is_none());
            assert_eq!(o.meta.get("unit_completed"), Some(&MetaValue::Bool(true)));
        }
        // 5th unit completion → overall reinforces.
        let o = respond(&mut s, 5.0);
        assert!(o.reinforced);
        assert_eq!(o.meta.get("second_order"), Some(&MetaValue::Bool(true)));
    }

    #[test]
    fn reset_clears_completions() {
        let overall = Box::new(FR::new(3).unwrap());
        let unit = Box::new(FR::new(1).unwrap());
        let mut s = SecondOrder::new(overall, unit);
        respond(&mut s, 1.0);
        respond(&mut s, 2.0);
        assert_eq!(s.unit_completions(), 2);
        s.reset();
        assert_eq!(s.unit_completions(), 0);
    }

    #[test]
    fn rejects_non_monotonic_time() {
        let overall = Box::new(FR::new(3).unwrap());
        let unit = Box::new(FR::new(1).unwrap());
        let mut s = SecondOrder::new(overall, unit);
        respond(&mut s, 5.0);
        let ev = ResponseEvent::new(4.0);
        assert!(matches!(
            s.step(4.0, Some(&ev)),
            Err(crate::errors::ContingencyError::State(_))
        ));
    }
}
