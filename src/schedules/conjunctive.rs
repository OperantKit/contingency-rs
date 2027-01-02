//! Conjunctive (CONJ, AND) compound schedule.
//!
//! A conjunctive schedule reinforces when **both** component schedules
//! have been satisfied since the preceding reinforcement, in either
//! order. Ferster and Skinner (1957) give the example of a response
//! reinforced "when at least 5 minutes have elapsed since the
//! preceding reinforcement and after at least 300 responses";
//! Herrnstein and Morse (1958) state it as a response reinforced after
//! time *t* and *n* − 1 unreinforced responses; Zeiler (1976) notes
//! that the order in which the requirements are met is irrelevant.
//! `Conj(FR3, FI5)` with one response per second from `t = 0`
//! reinforces at 5 s, 10 s, 15 s, ...
//!
//! # Binary shape
//!
//! `Conjunctive` is strictly binary. Compose three or more conjuncts
//! by nesting: `Conjunctive::new(Box::new(Conjunctive::new(a, b)?), c)?`.
//! A satisfied inner conjunctive marks its slot in the outer one, so
//! the grouping does not change the outcome.
//!
//! # Event forwarding & held requirements
//!
//! Each `step` forwards `(now, event)` to every component that has not
//! yet been satisfied since the preceding reinforcement. A component
//! that reinforces is marked satisfied and receives no further steps
//! until the conjunctive reinforces, so a random series (VR, VI, RR,
//! RI) advances once per reinforcer. When the last unsatisfied
//! component is satisfied the conjunctive reinforces on that step,
//! even a step without a response when that component is a time
//! schedule (FT, VT, RT): Zeiler (1976) reports that when the ratio was
//! completed first, food occurred as soon as the time elapsed. Both
//! components then start their next cycle ([`Schedule::restart`]) at the
//! reinforcer: FI, VI and RI, with or without a limited hold, and FT, VT,
//! RT and DRO, also inside a component that is itself a compound, are
//! timed from it; VR, RR, VI, VT and RT go on with their series; a
//! progressive ratio keeps the requirement it has reached; Lag keeps the
//! completed units it compares with; every other schedule returns to its post-construction state. A satisfied mark is
//! kept until the reinforcer, also for a component with a limited hold.
//!
//! As a component of [`crate::schedules::Multiple`] or
//! [`crate::schedules::Mixed`], a conjunctive schedule keeps what has
//! been satisfied until its next presentation. Those schedules refuse
//! `at_end="finish"` and `unobtained="cancel"` for it, because it does
//! not tell whether a reinforcer is set up.
//!
//! # References
//!
//! Ferster, C. B., & Skinner, B. F. (1957). *Schedules of
//! reinforcement*. Appleton-Century-Crofts.
//! https://doi.org/10.1037/10627-000
//!
//! Herrnstein, R. J., & Morse, W. H. (1958). A conjunctive schedule of
//! reinforcement. *Journal of the Experimental Analysis of Behavior,
//! 1*(1), 15-24. https://doi.org/10.1901/jeab.1958.1-15
//!
//! Zeiler, M. D. (1976). Conjunctive schedules of response-dependent and
//! response-independent reinforcement. *Journal of the Experimental
//! Analysis of Behavior, 26*(3), 505-521.
//! https://doi.org/10.1901/jeab.1976.26-505

#[allow(unused_imports)]
use crate::prelude::*;

use crate::schedule::{Schedule, Wake};
use crate::schedules::table::{
    as_any, schedule_by_table, At, Inside, Labels, Missed, Next, Note, Rule, Table, Takes,
};
use crate::types::{MetaValue, Outcome};
use crate::Result;

/// Conjunctive (AND) compound schedule of two components.
///
/// Each component is stepped until it is satisfied and then held as
/// satisfied. Reinforcement is delivered on the step that satisfies
/// the last unsatisfied component; both then start their next cycle.
///
/// # References
///
/// Herrnstein, R. J., & Morse, W. H. (1958). A conjunctive schedule of
/// reinforcement. *Journal of the Experimental Analysis of Behavior,
/// 1*(1), 15-24. https://doi.org/10.1901/jeab.1958.1-15
pub struct Conjunctive {
    table: Table,
}

/// Places: the first component, the second.
#[derive(Default)]
struct Both {
    sides: [Side; 2],
    /// The one asked last in the step in progress.
    asked: Option<usize>,
}

#[derive(Default)]
struct Side {
    /// It has been satisfied since the preceding reinforcement.
    satisfied: bool,
    /// It has let time pass over since ([`Schedule::pass_over`]).
    passed: bool,
    /// The time that it has yet to let pass over.
    owed: Option<f64>,
}

impl Conjunctive {
    /// Construct a binary conjunctive schedule.
    pub fn new(first: Box<dyn Schedule>, second: Box<dyn Schedule>) -> Result<Self> {
        // Both arguments implement Schedule at the type level; no
        // runtime isinstance check needed. The `Result` return type
        // mirrors other schedule constructors for API uniformity.
        let rule = Both::default();
        Ok(Self {
            table: Table::new(rule, vec![Some(first), Some(second)]),
        })
    }
}

schedule_by_table!(Conjunctive);

impl Rule for Both {
    fn step(&mut self, place: usize, said: Option<Outcome>, at: &mut At<'_>) -> Result<Next> {
        if place == 0 {
            self.asked = None;
        }
        if let (Some(said), Some(asked)) = (said, self.asked) {
            self.sides[asked].satisfied = said.reinforced;
        }
        for i in self.asked.map_or(0, |asked| asked + 1)..2 {
            let side = &mut self.sides[i];
            if !side.satisfied {
                if at.step_simple(i, at.response.is_some())? {
                    side.satisfied = at.said().reinforced;
                    continue;
                }
                self.asked = Some(i);
                return Ok(at.ask(i));
            }
            if side.passed && at.is_idle(i) {
                side.owed = Some(at.now);
                continue;
            }
            side.owed = None;
            at.tell_unasked(i, Note::PassOver(at.now))?;
            // If it failed, the next step has to try again.
            side.passed = true;
        }
        if !self.sides.iter().all(|side| side.satisfied) {
            return Ok(at.answer(Outcome::empty()));
        }
        // Start the next cycle at the reinforcer: the time schedules run from
        // it, not from the next step.
        for (i, side) in self.sides.iter_mut().enumerate() {
            if side.owed.is_some() {
                at.pass_and_restart(i, at.now);
            } else {
                at.restart(i, at.now, 1);
            }
            *side = Side::default();
            at.say(i, Note::Activate(at.now, Some(0.0)));
        }
        at.tell_later()?;
        let out = at.reinforce();
        out.meta
            .insert("conjunctive".to_string(), MetaValue::Bool(true));
        Ok(Next::Said)
    }

    fn told(&mut self, note: Note, at: &mut At<'_>) {
        for (i, side) in self.sides.iter_mut().enumerate() {
            let owed = side.owed.take();
            let until = match note {
                Note::Leave(now) if side.satisfied => Some(now),
                Note::Reset | Note::PassOver(_) => None,
                _ => owed,
            };
            if let Some(until) = until {
                at.say(i, Note::PassOver(until));
            }
            if let Note::Reset | Note::Restart { .. } = note {
                *side = Side::default();
            }
            match note {
                Note::Restart { now, times, .. } => at.restart(i, now, times),
                Note::CancelSetUp(_) => {}
                note => at.say(i, note),
            }
        }
    }

    fn wake(&self, _now: f64, inside: &Inside<'_>) -> Wake {
        let side = |i: usize| {
            let Side {
                satisfied, passed, ..
            } = self.sides[i];
            match (satisfied, passed) {
                (false, _) => inside.wake(i),
                (true, false) => Wake::EVERY,
                // What is set up is dropped, when its time comes.
                (true, true) => Wake {
                    after: u64::MAX,
                    ..inside.wake(i)
                },
            }
        };
        side(0).or(side(1))
    }

    fn takes(&self, inside: &Inside<'_>) -> Takes {
        let side = |i: usize| match self.sides[i].satisfied {
            true => Takes::ALL,
            false => inside.takes(i),
        };
        side(0).and(side(1))
    }

    fn missed(&mut self, place: usize, missed: Missed) -> Option<Missed> {
        let side = &mut self.sides[place];
        if side.satisfied {
            side.owed = Some(missed.last);
            return None;
        }
        Some(missed)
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

    as_any!();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::ContingencyError;
    use crate::schedules::{LimitedHold, FI, FR, FT, RI, RR, VI, VR};
    use crate::types::ResponseEvent;

    fn respond(s: &mut Conjunctive, now: f64) -> Outcome {
        let ev = ResponseEvent::new(now);
        s.step(now, Some(&ev)).expect("step should succeed")
    }

    // --- Basic FR + FI semantics ---------------------------------------

    #[test]
    fn no_reinforcement_until_both_criteria_met() {
        let mut conj = Conjunctive::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FI::new(5.0).unwrap()),
        )
        .unwrap();
        conj.step(0.0, None).unwrap();
        for t in [1.0, 2.0, 3.0] {
            let out = respond(&mut conj, t);
            assert!(!out.reinforced);
        }
    }

    #[test]
    fn reinforces_when_both_fire_same_step() {
        let mut conj = Conjunctive::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FI::new(5.0).unwrap()),
        )
        .unwrap();
        conj.step(0.0, None).unwrap();
        respond(&mut conj, 1.0);
        respond(&mut conj, 2.0);
        let out = respond(&mut conj, 5.0);
        assert!(out.reinforced);
        let r = out.reinforcer.as_ref().unwrap();
        assert_eq!(r.time, 5.0);
        assert_eq!(out.meta.get("conjunctive"), Some(&MetaValue::Bool(true)));
    }

    #[test]
    fn does_not_reinforce_when_only_fi_fires() {
        let mut conj = Conjunctive::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FI::new(5.0).unwrap()),
        )
        .unwrap();
        conj.step(0.0, None).unwrap();
        let out = conj.step(6.0, None).unwrap();
        assert!(!out.reinforced);
    }

    // --- FR + FT ------------------------------------------------------

    #[test]
    fn fr_alone_firing_is_suppressed() {
        let mut conj = Conjunctive::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FT::new(5.0).unwrap()),
        )
        .unwrap();
        conj.step(0.0, None).unwrap();
        respond(&mut conj, 1.0);
        respond(&mut conj, 2.0);
        let out = respond(&mut conj, 3.0);
        assert!(!out.reinforced);
    }

    #[test]
    fn ft_alone_firing_is_suppressed() {
        let mut conj = Conjunctive::new(
            Box::new(FR::new(10).unwrap()),
            Box::new(FT::new(1.0).unwrap()),
        )
        .unwrap();
        conj.step(0.0, None).unwrap();
        let out = respond(&mut conj, 1.0);
        assert!(!out.reinforced);
    }

    // --- Reset semantics ----------------------------------------------

    #[test]
    fn both_components_reset_after_joint_win() {
        let mut conj = Conjunctive::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FI::new(5.0).unwrap()),
        )
        .unwrap();
        conj.step(0.0, None).unwrap();
        respond(&mut conj, 1.0);
        respond(&mut conj, 2.0);
        let win = respond(&mut conj, 5.0);
        assert!(win.reinforced);

        let out = respond(&mut conj, 6.0);
        assert!(!out.reinforced);
        let out = respond(&mut conj, 7.0);
        assert!(!out.reinforced);
        let out = respond(&mut conj, 11.0);
        assert!(out.reinforced);
    }

    #[test]
    fn explicit_reset_clears_internal_state() {
        let mut conj = Conjunctive::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FI::new(5.0).unwrap()),
        )
        .unwrap();
        conj.step(0.0, None).unwrap();
        respond(&mut conj, 1.0);
        respond(&mut conj, 2.0);

        conj.reset();

        // After reset monotonic-time bookkeeping cleared — earlier time OK.
        conj.step(0.0, None).unwrap();
        respond(&mut conj, 1.0);
        respond(&mut conj, 2.0);
        let out = respond(&mut conj, 5.0);
        assert!(out.reinforced);
    }

    // --- Event forwarding ---------------------------------------------

    #[test]
    fn event_forwarded_to_both_components() {
        let mut conj =
            Conjunctive::new(Box::new(FR::new(3).unwrap()), Box::new(FR::new(3).unwrap())).unwrap();
        respond(&mut conj, 1.0);
        respond(&mut conj, 2.0);
        let out = respond(&mut conj, 3.0);
        assert!(out.reinforced);
    }

    // --- Interval components are timed from the reinforcer --------------

    #[test]
    fn fi_is_timed_from_the_reinforcer() {
        let mut conj = Conjunctive::new(
            Box::new(FR::new(1).unwrap()),
            Box::new(FI::new(2.0).unwrap()),
        )
        .unwrap();
        assert!(respond(&mut conj, 2.0).reinforced);
        for t in [2.25, 2.5, 2.75] {
            assert!(!respond(&mut conj, t).reinforced, "reinforced at {t}");
        }
        assert!(respond(&mut conj, 4.0).reinforced);
    }

    #[test]
    fn interval_with_fr1_is_the_interval_schedule_itself() {
        // Conj(S, CRF) is S: the series of VI and RI goes on, with one
        // draw per reinforcer.
        let cases: [fn() -> Box<dyn Schedule>; 3] = [
            || Box::new(FI::new(2.0).unwrap()),
            || Box::new(VI::new(2.0, 5, Some(3)).unwrap()),
            || Box::new(RI::new(2.0, Some(3)).unwrap()),
        ];
        for make in cases {
            let mut alone = make();
            let mut conj = Conjunctive::new(Box::new(FR::new(1).unwrap()), make()).unwrap();
            let mut swapped = Conjunctive::new(make(), Box::new(FR::new(1).unwrap())).unwrap();
            for i in 1..=400 {
                let t = i as f64 * 0.25;
                let ev = ResponseEvent::new(t);
                let want = alone.step(t, Some(&ev)).unwrap().reinforced;
                assert_eq!(respond(&mut conj, t).reinforced, want, "at {t}");
                assert_eq!(respond(&mut swapped, t).reinforced, want, "at {t}");
            }
        }
    }

    // --- State errors -------------------------------------------------

    #[test]
    fn non_monotonic_now_raises() {
        let mut conj = Conjunctive::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FI::new(5.0).unwrap()),
        )
        .unwrap();
        conj.step(1.0, None).unwrap();
        let err = conj.step(0.5, None).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    #[test]
    fn event_time_mismatch_raises() {
        let mut conj = Conjunctive::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FI::new(5.0).unwrap()),
        )
        .unwrap();
        let ev = ResponseEvent::new(2.0);
        let err = conj.step(1.0, Some(&ev)).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    // --- Meta ---------------------------------------------------------

    #[test]
    fn reinforced_outcome_has_conjunctive_flag() {
        let mut conj =
            Conjunctive::new(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap())).unwrap();
        let out = respond(&mut conj, 1.0);
        assert!(out.reinforced);
        assert_eq!(out.meta.get("conjunctive"), Some(&MetaValue::Bool(true)));
    }

    #[test]
    fn non_reinforced_outcome_has_empty_meta() {
        let mut conj = Conjunctive::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FI::new(5.0).unwrap()),
        )
        .unwrap();
        let out = conj.step(0.0, None).unwrap();
        assert!(!out.reinforced);
        assert!(!out.meta.contains_key("conjunctive"));
    }

    // --- Requirements held until the reinforcer -----------------------

    fn reinforced_times(conj: &mut Conjunctive, times: impl Iterator<Item = f64>) -> Vec<f64> {
        conj.step(0.0, None).unwrap();
        times.filter(|&t| respond(conj, t).reinforced).collect()
    }

    #[test]
    fn fr3_fi5_one_response_per_second_reinforces_at_5s() {
        // Herrnstein & Morse (1958, p. 15): after time t and n - 1
        // unreinforced responses. The ratio is met at 3 s and held.
        let mut conj = Conjunctive::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FI::new(5.0).unwrap()),
        )
        .unwrap();
        let got = reinforced_times(&mut conj, (1..=7).map(f64::from));
        assert_eq!(got, vec![5.0]);
    }

    #[test]
    fn fr3_fi5_reinforces_every_5s_at_one_response_per_second() {
        let mut conj = Conjunctive::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FI::new(5.0).unwrap()),
        )
        .unwrap();
        let got = reinforced_times(&mut conj, (1..=60).map(f64::from));
        let want: Vec<f64> = (1..=12).map(|k| f64::from(k) * 5.0).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn fr4_fi5_is_not_restricted_to_common_multiples() {
        let mut conj = Conjunctive::new(
            Box::new(FR::new(4).unwrap()),
            Box::new(FI::new(5.0).unwrap()),
        )
        .unwrap();
        let got = reinforced_times(&mut conj, (1..=20).map(f64::from));
        assert_eq!(got, vec![5.0, 10.0, 15.0, 20.0]);
    }

    #[test]
    fn interval_met_first_waits_for_the_ratio() {
        // Herrnstein & Morse (1958, p. 16): fewer than n responses by t
        // means reinforcement via the ratio component.
        let mut conj = Conjunctive::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FI::new(5.0).unwrap()),
        )
        .unwrap();
        let got = reinforced_times(&mut conj, [6.0, 7.0, 8.0, 9.0].into_iter());
        assert_eq!(got, vec![8.0]);
    }

    #[test]
    fn two_ratios_act_as_the_larger_ratio() {
        let mut conj =
            Conjunctive::new(Box::new(FR::new(3).unwrap()), Box::new(FR::new(5).unwrap())).unwrap();
        let got = reinforced_times(&mut conj, (1..=30).map(f64::from));
        let want: Vec<f64> = (1..=6).map(|k| f64::from(k) * 5.0).collect();
        assert_eq!(got, want);
    }

    // --- a satisfied component is held, not stepped ----------------

    /// Step indices (1-based) at which `s` reinforces when a response
    /// is made on every step, `dt` apart, for `n` steps.
    fn reinforced_steps(s: &mut dyn Schedule, n: u32, dt: f64) -> Vec<u32> {
        (1..=n)
            .filter(|&i| {
                let t = f64::from(i) * dt;
                let ev = ResponseEvent::new(t);
                s.step(t, Some(&ev)).unwrap().reinforced
            })
            .collect()
    }

    fn gaps(steps: &[u32]) -> Vec<u32> {
        let mut prev = 0;
        steps
            .iter()
            .map(|&s| {
                let g = s - prev;
                prev = s;
                g
            })
            .collect()
    }

    #[test]
    fn satisfied_random_component_advances_its_series_once_per_reinforcer() {
        // The k-th cycle of Conj(S, FR n) needs both the k-th requirement
        // of S alone and n responses: its length is max(g_k, n) steps,
        // where g_k is the k-th inter-reinforcement gap of S alone. A
        // satisfied S stepped on (or set back to its first requirement)
        // would use another requirement than the k-th.
        const N: u32 = 6;
        type Make = fn() -> Box<dyn Schedule>;
        let cases: [(&str, Make); 4] = [
            ("VR", || Box::new(VR::new(5.0, 6, Some(3)).unwrap())),
            ("RR", || Box::new(RR::new(0.2, Some(3)).unwrap())),
            ("VI", || Box::new(VI::new(2.0, 5, Some(3)).unwrap())),
            ("RI", || Box::new(RI::new(2.0, Some(3)).unwrap())),
        ];
        for (name, make) in cases {
            for swapped in [false, true] {
                let alone = gaps(&reinforced_steps(make().as_mut(), 4000, 0.25));
                let fr: Box<dyn Schedule> = Box::new(FR::new(u64::from(N)).unwrap());
                let mut conj = if swapped {
                    Conjunctive::new(fr, make()).unwrap()
                } else {
                    Conjunctive::new(make(), fr).unwrap()
                };
                let got = gaps(&reinforced_steps(&mut conj, 1000, 0.25));
                assert!(got.len() >= 20, "{name}: only {} reinforcers", got.len());
                let want: Vec<u32> = alone.iter().take(got.len()).map(|&g| g.max(N)).collect();
                assert_eq!(got, want, "{name}, swapped {swapped}");
            }
        }
    }

    // --- an interval met first is timed from the reinforcer --------

    #[test]
    fn fi_met_first_is_timed_from_the_reinforcer() {
        // FI 5 is met at 5 (and held), FR 2 at 6: reinforcer at 6. The
        // next FI 5 runs from 6, not from 5 where the FI itself was met,
        // so the response at 10 completes FR 2 but not the interval.
        let mut conj = Conjunctive::new(
            Box::new(FI::new(5.0).unwrap()),
            Box::new(FR::new(2).unwrap()),
        )
        .unwrap();
        let got = reinforced_times(&mut conj, [5.0, 6.0, 9.0, 10.0, 11.0].into_iter());
        assert_eq!(got, vec![6.0, 11.0]);
    }

    #[test]
    fn vi_met_first_draws_one_interval_and_times_it_from_the_reinforcer() {
        // VI alone, one response every 0.25 s, gives its intervals. In
        // the cycles where the VI is met before FR 12 (3 s), the next
        // cycle must still use the next interval of the series, timed
        // from the reinforcer, not a fresh draw at that reinforcer.
        let mut alone = VI::new(4.0, 6, Some(3)).unwrap();
        let alone_gaps = gaps(&reinforced_steps(&mut alone, 4000, 0.25));
        let mut conj = Conjunctive::new(
            Box::new(VI::new(4.0, 6, Some(3)).unwrap()),
            Box::new(FR::new(12).unwrap()),
        )
        .unwrap();
        let got = gaps(&reinforced_steps(&mut conj, 1000, 0.25));
        assert!(alone_gaps.iter().take(got.len()).any(|&g| g < 12));
        assert!(alone_gaps.iter().take(got.len()).any(|&g| g > 12));
        let want: Vec<u32> = alone_gaps
            .iter()
            .take(got.len())
            .map(|&g| g.max(12))
            .collect();
        assert_eq!(got, want);
    }

    // --- a time component met last reinforces without a response --

    #[test]
    fn ft_second_cycle_is_timed_from_the_reinforcer() {
        // Steps every 0.5 s, a response on every other step (each whole
        // second): FR 3 is met at 3 s of each cycle, FT 5 ends it at 5 s
        // from the preceding reinforcer, on a step without a response.
        let mut conj = Conjunctive::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FT::new(5.0).unwrap()),
        )
        .unwrap();
        conj.step(0.0, None).unwrap();
        let mut got = Vec::new();
        for i in 1..=60 {
            let t = f64::from(i) * 0.5;
            let ev = ResponseEvent::new(t);
            let event = (i % 2 == 0).then_some(&ev);
            if conj.step(t, event).unwrap().reinforced {
                got.push(t);
            }
        }
        assert_eq!(got, vec![5.0, 10.0, 15.0, 20.0, 25.0, 30.0]);
    }

    #[test]
    fn ft_met_first_is_timed_from_the_reinforcer() {
        // FT 2 is met on the tick at 2 and held; FR 2 ends the cycle at 3.
        // The next FT 2 runs from 3, not from 2 where the FT itself was
        // met: FR 2 is met again at 4, and the FT at 5.
        let mut conj = Conjunctive::new(
            Box::new(FT::new(2.0).unwrap()),
            Box::new(FR::new(2).unwrap()),
        )
        .unwrap();
        conj.step(0.0, None).unwrap();
        let steps = [
            (1.0, true),
            (2.0, false),
            (3.0, true),
            (3.5, true),
            (4.0, true),
            (4.5, false),
            (5.0, false),
        ];
        let got: Vec<f64> = steps
            .into_iter()
            .filter(|&(t, r)| {
                let ev = ResponseEvent::new(t);
                conj.step(t, r.then_some(&ev)).unwrap().reinforced
            })
            .map(|(t, _)| t)
            .collect();
        assert_eq!(got, vec![3.0, 5.0]);
    }

    // --- a limited hold does not clear a satisfied mark ------------

    #[test]
    fn limited_hold_met_first_stays_satisfied_after_the_hold() {
        // LH 0.5 on FI 2: the response at 2 meets it. The hold ends at
        // 2.5; the mark is kept, so FR 5 completing at 5 reinforces.
        let mut conj = Conjunctive::new(
            Box::new(LimitedHold::new(FI::new(2.0).unwrap(), 0.5).unwrap()),
            Box::new(FR::new(5).unwrap()),
        )
        .unwrap();
        let got = reinforced_times(&mut conj, (1..=5).map(f64::from));
        assert_eq!(got, vec![5.0]);
    }

    #[test]
    fn time_component_met_last_reinforces_without_a_response() {
        // Zeiler (1976, p. 506): if the ratio was completed before the
        // FT period ended, food occurred as soon as the time elapsed.
        let mut conj = Conjunctive::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FT::new(5.0).unwrap()),
        )
        .unwrap();
        conj.step(0.0, None).unwrap();
        for t in [1.0, 2.0, 3.0] {
            assert!(!respond(&mut conj, t).reinforced);
        }
        assert!(!conj.step(4.0, None).unwrap().reinforced);
        let out = conj.step(5.0, None).unwrap();
        assert!(out.reinforced);
        assert_eq!(out.reinforcer.as_ref().unwrap().time, 5.0);
    }

    #[test]
    fn nesting_is_associative() {
        let mut nested = Conjunctive::new(
            Box::new(
                Conjunctive::new(Box::new(FR::new(2).unwrap()), Box::new(FR::new(3).unwrap()))
                    .unwrap(),
            ),
            Box::new(FR::new(5).unwrap()),
        )
        .unwrap();
        let got = reinforced_times(&mut nested, (1..=30).map(f64::from));
        let want: Vec<f64> = (1..=6).map(|k| f64::from(k) * 5.0).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn ferster_skinner_example_fr300_fi300() {
        let mut conj = Conjunctive::new(
            Box::new(FR::new(300).unwrap()),
            Box::new(FI::new(300.0).unwrap()),
        )
        .unwrap();
        let got = reinforced_times(&mut conj, (1..=1500).map(f64::from));
        let want: Vec<f64> = (1..=5).map(|k| f64::from(k) * 300.0).collect();
        assert_eq!(got, want);
    }

    // --- Nested conjunctives ------------------------------------------

    #[test]
    fn three_component_conjunctive_via_nesting() {
        let inner =
            Conjunctive::new(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap())).unwrap();
        let mut conj = Conjunctive::new(Box::new(inner), Box::new(FR::new(1).unwrap())).unwrap();
        let out = respond(&mut conj, 1.0);
        assert!(out.reinforced);
    }
}
