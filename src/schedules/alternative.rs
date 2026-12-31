//! Alternative compound schedule — whichever-first of two components.
//!
//! An `Alternative` schedule presents two component schedules
//! concurrently on a single operandum. Both components run in parallel;
//! reinforcement is delivered as soon as **either** component's
//! criterion is met. When a reinforcer is delivered, **both**
//! components start their next cycle from it.
//!
//! The canonical example combines a response-based schedule with a
//! time-based schedule, e.g. `Alternative::new(Box::new(FR::new(10)?),
//! Box::new(FT::new(60.0)?))` — the subject is reinforced after the
//! 10th response *or* after 60 seconds, whichever comes first.
//!
//! # Binary shape
//!
//! `Alternative` is strictly binary. To compose three or more
//! components, nest Alternatives:
//! `Alternative::new(Box::new(Alternative::new(a, b)), c)`.
//! Keeping the shape binary simplifies reasoning about tie-breaking and
//! avoids an ambiguous ordering over arbitrary-arity components.
//!
//! # Event forwarding
//!
//! On every [`Schedule::step`] call, the provided `now` and `event` are
//! forwarded to **both** components unchanged. This is the semantics
//! required by the definition: a response that satisfies `FR(10)` does
//! not *affect* `FT(60)`'s decision (`FT` is response-independent), but
//! `FT` must still advance its clock to `now` and validate that
//! `event.time == now`. Both components therefore maintain their own
//! internal state independently; the `Alternative` wrapper only gates
//! which outcome is surfaced.
//!
//! # Tie-breaking
//!
//! If both components would reinforce on the same step — a rare but
//! possible situation — the first component wins deterministically. The
//! second component still starts its next cycle along with the first.
//!
//! # After a reinforcer
//!
//! After a win, [`Schedule::restart`] is invoked on **both** components.
//! Interval components (FI, VI, RI, with or without a limited hold) time
//! their next interval from the reinforcer, whichever component
//! delivered it: a fixed interval is "measured from the preceding
//! reinforcement" (Ferster & Skinner, 1957, chapter 2). VI and RI take
//! the next interval of their series. VR takes the next ratio of its
//! series, RR goes on with its draws, and VT and RT take their next
//! interval and time it from the next step. A progressive ratio, whose
//! requirement only its own reinforcers raise, counts its current
//! requirement from the reinforcer. The same holds inside a
//! component that is itself a compound. Every other schedule returns to
//! its post-construction state.
//!
//! An external [`Schedule::reset`] call returns both components to their
//! post-construction state and clears the Alternative's own
//! monotonic-time bookkeeping.
//!
//! # References
//!
//! Ferster, C. B., & Skinner, B. F. (1957). *Schedules of
//! reinforcement*. Appleton-Century-Crofts.

#[allow(unused_imports)]
use crate::prelude::*;

use crate::helpers::checks::{check_event, check_time};
use crate::schedule::Schedule;
use crate::schedules::tracked::Tracked;
use crate::types::{MetaValue, Outcome, ResponseEvent};
use crate::Result;

/// Alternative compound schedule of two components (whichever-first).
///
/// Both components are stepped on every call with the same `now` and
/// `event`. If either returns a reinforced [`Outcome`], both components
/// start their next cycle ([`Schedule::restart`]) and the reinforced
/// outcome is propagated with `meta["alternative_winner"]` set to
/// `"first"` or `"second"`. If both would reinforce simultaneously, the
/// first component wins; both still start their next cycle.
///
/// # References
///
/// Ferster, C. B., & Skinner, B. F. (1957). *Schedules of
/// reinforcement*. Appleton-Century-Crofts.
pub struct Alternative {
    first: Tracked,
    second: Tracked,
    last_now: Option<f64>,
}

impl Alternative {
    /// Construct an Alternative of two component schedules.
    ///
    /// `first` wins on simultaneous satisfaction.
    pub fn new(first: Box<dyn Schedule>, second: Box<dyn Schedule>) -> Self {
        Self {
            first: Tracked::new(first),
            second: Tracked::new(second),
            last_now: None,
        }
    }
}

impl Schedule for Alternative {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        check_time(now, self.last_now)?;
        check_event(now, event)?;
        self.last_now = Some(now);

        // Forward the same (now, event) to both components so each
        // maintains its own state independently.
        let first_outcome = self.first.step(now, event)?;
        let second_outcome = self.second.step(now, event)?;

        if first_outcome.reinforced {
            self.first.restart(now);
            self.second.restart(now);
            self.second.other_reinforcer();
            let mut out = Outcome {
                reinforced: true,
                reinforcer: first_outcome.reinforcer,
                ..Outcome::default()
            };
            out.meta.insert(
                "alternative_winner".to_string(),
                MetaValue::Str("first".to_string()),
            );
            return Ok(out);
        }
        if second_outcome.reinforced {
            self.first.restart(now);
            self.second.restart(now);
            self.first.other_reinforcer();
            let mut out = Outcome {
                reinforced: true,
                reinforcer: second_outcome.reinforcer,
                ..Outcome::default()
            };
            out.meta.insert(
                "alternative_winner".to_string(),
                MetaValue::Str("second".to_string()),
            );
            return Ok(out);
        }
        Ok(Outcome::empty())
    }

    fn reset(&mut self) {
        self.first.reset();
        self.second.reset();
        self.last_now = None;
    }

    fn restart(&mut self, now: f64, _reinforced: bool) {
        self.first.restart(now);
        self.second.restart(now);
        self.last_now = None;
    }

    fn activate(&mut self, now: f64, since_reinforcer: Option<f64>) {
        self.first.activate(now, since_reinforcer);
        self.second.activate(now, since_reinforcer);
    }

    fn tells_set_up(&self) -> bool {
        self.first.tells_set_up() && self.second.tells_set_up()
    }

    /// One component that needs none is enough.
    fn needs_no_response(&self) -> bool {
        self.first.needs_no_response() || self.second.needs_no_response()
    }

    fn is_delaying(&self) -> bool {
        self.first.is_delaying() || self.second.is_delaying()
    }

    fn cancel_set_up(&mut self, now: f64) {
        self.first.cancel_set_up(now);
        self.second.cancel_set_up(now);
    }

    fn last_reinforcer(&mut self, now: f64, since: Option<f64>) {
        self.first.last_reinforcer(now, since);
        self.second.last_reinforcer(now, since);
    }

    fn leave(&mut self, now: f64) {
        self.first.leave(now);
        self.second.leave(now);
    }

    fn pass_over(&mut self, now: f64) -> Result<()> {
        self.first.pass_over(now)?;
        self.second.pass_over(now)
    }

    fn other_reinforcer(&mut self) {
        self.first.other_reinforcer();
        self.second.other_reinforcer();
    }

    fn start_over(&mut self) {
        self.first.start_over();
        self.second.start_over();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::ContingencyError;
    use crate::schedules::{Conjunctive, LimitedHold, FI, FR, FT, RI, VI};

    fn respond(s: &mut Alternative, now: f64) -> Outcome {
        let ev = ResponseEvent::new(now);
        s.step(now, Some(&ev)).expect("step should succeed")
    }

    fn winner(o: &Outcome) -> Option<&str> {
        match o.meta.get("alternative_winner") {
            Some(MetaValue::Str(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    // --- FR + FT: whichever-first ---------------------------------------

    #[test]
    fn fr_wins_on_third_response_then_ft_wins_after_reset() {
        // Alt(FR(3), FT(5.0)): response-win on 3rd response, then after
        // reset, a 5-s silent window should trigger FT.
        let mut alt = Alternative::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FT::new(5.0).unwrap()),
        );

        // FR counts responses; FT anchors on first step and waits 5 s.
        let o1 = respond(&mut alt, 1.0);
        assert!(!o1.reinforced);
        let o2 = respond(&mut alt, 2.0);
        assert!(!o2.reinforced);
        let o3 = respond(&mut alt, 3.0);
        assert!(o3.reinforced);
        assert_eq!(winner(&o3), Some("first"));
        assert_eq!(o3.reinforcer.as_ref().unwrap().time, 3.0);

        // After the FR win, both components were reset. A plain step at
        // t=3.0 re-anchors FT; no response there so FR stays at 0.
        let o_anchor = alt.step(3.0, None).unwrap();
        assert!(!o_anchor.reinforced);

        // No response for 5 s → FT fires at t=8.0.
        let o_time = alt.step(8.0, None).unwrap();
        assert!(o_time.reinforced);
        assert_eq!(winner(&o_time), Some("second"));
    }

    // --- FR(10) + FT(1.0): FR can beat FT when responses are dense --------

    #[test]
    fn fr10_beats_ft1_with_20hz_responding() {
        // 10 responses in 0.5 s (20 Hz) — FR(10) fires on the 10th
        // before FT(1.0) ever gets the chance.
        let mut alt = Alternative::new(
            Box::new(FR::new(10).unwrap()),
            Box::new(FT::new(1.0).unwrap()),
        );

        let mut fired_at: Option<f64> = None;
        for i in 1..=20 {
            let t = i as f64 * 0.05; // 20 Hz
            let o = respond(&mut alt, t);
            if o.reinforced {
                assert_eq!(winner(&o), Some("first"));
                fired_at = Some(t);
                break;
            }
        }
        assert!(fired_at.is_some());
        let t = fired_at.unwrap();
        assert!(
            (t - 0.5).abs() < 1e-9,
            "expected first fire at t=0.5, got {t}"
        );
    }

    #[test]
    fn ft1_beats_fr10_with_2hz_responding() {
        // Alt(FR(10), FT(1.0)) stepped every 0.5 s with a response —
        // at t=1.0 only 3 responses have occurred, but FT has elapsed.
        let mut alt = Alternative::new(
            Box::new(FR::new(10).unwrap()),
            Box::new(FT::new(1.0).unwrap()),
        );

        let ev0 = ResponseEvent::new(0.0);
        let o0 = alt.step(0.0, Some(&ev0)).unwrap();
        assert!(!o0.reinforced);

        let ev_half = ResponseEvent::new(0.5);
        let o_half = alt.step(0.5, Some(&ev_half)).unwrap();
        assert!(!o_half.reinforced);

        let ev1 = ResponseEvent::new(1.0);
        let o_win = alt.step(1.0, Some(&ev1)).unwrap();
        assert!(o_win.reinforced);
        assert_eq!(winner(&o_win), Some("second"));
    }

    // --- Tie-breaking ---------------------------------------------------

    #[test]
    fn tie_break_first_wins_on_simultaneous_satisfaction() {
        // FR(1) fires on any response; FT(0.001) fires on any step past
        // its interval. Anchor FT at t=0, then respond at t=0.002:
        // both would fire but first (FR) must win.
        let mut alt = Alternative::new(
            Box::new(FR::new(1).unwrap()),
            Box::new(FT::new(0.001).unwrap()),
        );

        let o_anchor = alt.step(0.0, None).unwrap();
        assert!(!o_anchor.reinforced);

        let o = respond(&mut alt, 0.002);
        assert!(o.reinforced);
        assert_eq!(winner(&o), Some("first"));
    }

    #[test]
    fn tie_break_resets_both_components() {
        // After a tie-break win on "first", the second component must
        // also have been reset. We detect this by observing that FT's
        // anchor is cleared: a subsequent plain step does not fire
        // until a full FT interval elapses from the re-anchor.
        let mut alt = Alternative::new(
            Box::new(FR::new(1).unwrap()),
            Box::new(FT::new(0.001).unwrap()),
        );
        alt.step(0.0, None).unwrap();
        // Tie at t=0.002: first wins.
        let o = respond(&mut alt, 0.002);
        assert!(o.reinforced);
        assert_eq!(winner(&o), Some("first"));

        // FT was reset. A plain step at t=0.002 re-anchors; a plain step
        // at t=0.003 (elapsed 0.001 ≥ interval) should fire on FT as
        // "second" — confirming FT was reset and re-anchored, rather
        // than still holding its pre-win anchor.
        let o_anchor = alt.step(0.002, None).unwrap();
        assert!(!o_anchor.reinforced);
        let o_next = alt.step(0.003, None).unwrap();
        assert!(o_next.reinforced);
        assert_eq!(winner(&o_next), Some("second"));
    }

    // --- Reset ---------------------------------------------------------

    #[test]
    fn reset_clears_both_components_and_bookkeeping() {
        let mut alt = Alternative::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FT::new(5.0).unwrap()),
        );

        alt.step(0.0, None).unwrap();
        respond(&mut alt, 1.0);
        respond(&mut alt, 2.0);

        alt.reset();

        // After reset, last_now is cleared so we can step at an earlier
        // absolute time without a monotonicity error.
        let o_anchor = alt.step(10.0, None).unwrap();
        assert!(!o_anchor.reinforced);

        // FR count was cleared: need 3 *new* responses to fire.
        respond(&mut alt, 11.0);
        respond(&mut alt, 12.0);
        let o_win = respond(&mut alt, 13.0);
        assert!(o_win.reinforced);
        assert_eq!(winner(&o_win), Some("first"));
    }

    #[test]
    fn win_resets_fr_component_counter() {
        // FR(3) + long FT. After the first FR3 win, a second cycle must
        // also require exactly 3 more responses.
        let mut alt = Alternative::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FT::new(100.0).unwrap()),
        );

        respond(&mut alt, 1.0);
        respond(&mut alt, 2.0);
        let o_win1 = respond(&mut alt, 3.0);
        assert!(o_win1.reinforced);
        assert_eq!(winner(&o_win1), Some("first"));

        // Second cycle.
        let o4 = respond(&mut alt, 4.0);
        assert!(!o4.reinforced);
        let o5 = respond(&mut alt, 5.0);
        assert!(!o5.reinforced);
        let o6 = respond(&mut alt, 6.0);
        assert!(o6.reinforced);
        assert_eq!(winner(&o6), Some("first"));
    }

    // --- Winner meta ---------------------------------------------------

    #[test]
    fn winner_meta_first_set_correctly() {
        let mut alt = Alternative::new(
            Box::new(FR::new(1).unwrap()),
            Box::new(FT::new(100.0).unwrap()),
        );
        let o = respond(&mut alt, 0.5);
        assert!(o.reinforced);
        assert_eq!(winner(&o), Some("first"));
    }

    #[test]
    fn winner_meta_second_set_correctly() {
        let mut alt = Alternative::new(
            Box::new(FR::new(100).unwrap()),
            Box::new(FT::new(1.0).unwrap()),
        );
        let o_anchor = alt.step(0.0, None).unwrap();
        assert!(!o_anchor.reinforced);
        let o = alt.step(1.0, None).unwrap();
        assert!(o.reinforced);
        assert_eq!(winner(&o), Some("second"));
    }

    #[test]
    fn non_reinforced_outcome_has_no_winner_meta() {
        let mut alt = Alternative::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FT::new(5.0).unwrap()),
        );
        let o = alt.step(0.5, None).unwrap();
        assert!(!o.reinforced);
        assert!(!o.meta.contains_key("alternative_winner"));
    }

    // --- Event forwarded to both components ---------------------------

    #[test]
    fn event_forwarded_to_both_components() {
        // Second component is FR — if the event were dropped, FR would
        // never count responses and would never fire.
        let mut alt = Alternative::new(
            Box::new(FT::new(100.0).unwrap()),
            Box::new(FR::new(3).unwrap()),
        );

        respond(&mut alt, 1.0);
        respond(&mut alt, 2.0);
        let o = respond(&mut alt, 3.0);
        assert!(o.reinforced);
        assert_eq!(winner(&o), Some("second"));
    }

    // --- Nested alternatives (3+ components) --------------------------

    #[test]
    fn nested_alternatives_chain_three_components() {
        // Alt(Alt(FR3, FT100), FR5): first matchable is FR3.
        let inner = Alternative::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FT::new(100.0).unwrap()),
        );
        let mut outer = Alternative::new(Box::new(inner), Box::new(FR::new(5).unwrap()));

        respond(&mut outer, 1.0);
        respond(&mut outer, 2.0);
        let o = respond(&mut outer, 3.0);
        assert!(o.reinforced);
        // Inner alternative wins → outer reports "first".
        assert_eq!(winner(&o), Some("first"));
    }

    // --- Interval components are timed from the reinforcer --------------

    #[test]
    fn fi_is_timed_from_the_reinforcer_it_delivered() {
        // Alt(FR 5, FI 2): FI wins at 2.0, so the next interval ends at
        // 4.0 and responses before that count toward FR 5 only.
        let mut alt = Alternative::new(
            Box::new(FR::new(5).unwrap()),
            Box::new(FI::new(2.0).unwrap()),
        );
        let o = respond(&mut alt, 2.0);
        assert_eq!(winner(&o), Some("second"));
        for t in [2.25, 2.5, 2.75] {
            assert!(!respond(&mut alt, t).reinforced, "reinforced at {t}");
        }
        let o = respond(&mut alt, 4.0);
        assert_eq!(winner(&o), Some("second"));
    }

    #[test]
    fn fi_is_timed_from_the_reinforcer_the_other_component_delivered() {
        // Alt(FR 3, FI 2): FR wins at 1.5, so the interval that started
        // at 0 is dropped and a new one runs from 1.5 to 3.5.
        let mut alt = Alternative::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FI::new(2.0).unwrap()),
        );
        respond(&mut alt, 0.5);
        respond(&mut alt, 1.0);
        let o = respond(&mut alt, 1.5);
        assert_eq!(winner(&o), Some("first"));
        assert!(!respond(&mut alt, 3.0).reinforced);
        let o = respond(&mut alt, 3.5);
        assert_eq!(winner(&o), Some("second"));
    }

    #[test]
    fn fi_is_timed_from_a_reinforcer_both_components_satisfied() {
        // Alt(FR 2, FI 2) at 2.0: both criteria are met and FR wins.
        let mut alt = Alternative::new(
            Box::new(FR::new(2).unwrap()),
            Box::new(FI::new(2.0).unwrap()),
        );
        respond(&mut alt, 1.0);
        let o = respond(&mut alt, 2.0);
        assert_eq!(winner(&o), Some("first"));
        assert!(!respond(&mut alt, 2.5).reinforced);
        // FR 2 completes at 3.0, before FI 2 (due at 4.0).
        assert_eq!(winner(&respond(&mut alt, 3.0)), Some("first"));
        assert_eq!(winner(&respond(&mut alt, 5.0)), Some("second"));
    }

    #[test]
    fn vi_and_ri_draw_the_next_interval_once_per_reinforcer() {
        // With FR out of reach, Alt(FR 1000, X) must be X itself: the
        // series goes on, with one draw per reinforcer.
        let cases: [fn() -> Box<dyn Schedule>; 3] = [
            || Box::new(FI::new(2.0).unwrap()),
            || Box::new(VI::new(2.0, 5, Some(3)).unwrap()),
            || Box::new(RI::new(2.0, Some(3)).unwrap()),
        ];
        for make in cases {
            let mut alone = make();
            let mut alt = Alternative::new(Box::new(FR::new(1000).unwrap()), make());
            let mut swapped = Alternative::new(make(), Box::new(FR::new(1000).unwrap()));
            for i in 1..=400 {
                let t = i as f64 * 0.25;
                let ev = ResponseEvent::new(t);
                let want = alone.step(t, Some(&ev)).unwrap().reinforced;
                assert_eq!(respond(&mut alt, t).reinforced, want, "at {t}");
                assert_eq!(respond(&mut swapped, t).reinforced, want, "at {t}");
            }
        }
    }

    #[test]
    fn vi_and_ri_are_rearmed_when_the_other_component_delivers() {
        // Same draw and same start as a withdrawn opportunity.
        use crate::schedule::ArmableSchedule;
        let mut vi = VI::new(2.0, 5, Some(3)).unwrap();
        let mut expected = VI::new(2.0, 5, Some(3)).unwrap();
        vi.step(0.5, None).unwrap();
        vi.restart(0.5, false);
        expected.withdraw_and_rearm(0.5);
        assert_eq!(vi.arm_time(), expected.arm_time());

        let mut ri = RI::new(2.0, Some(3)).unwrap();
        let mut expected = RI::new(2.0, Some(3)).unwrap();
        ri.step(0.5, None).unwrap();
        ri.restart(0.5, false);
        expected.withdraw_and_rearm(0.5);
        assert_eq!(ri.arm_time(), expected.arm_time());
    }

    #[test]
    fn limited_hold_component_is_timed_from_the_reinforcer() {
        let held = LimitedHold::new(FI::new(2.0).unwrap(), 10.0).unwrap();
        let mut alt = Alternative::new(Box::new(FR::new(5).unwrap()), Box::new(held));
        assert!(respond(&mut alt, 2.0).reinforced);
        assert!(!respond(&mut alt, 2.25).reinforced);
        assert!(respond(&mut alt, 4.0).reinforced);
    }

    #[test]
    fn nested_components_are_timed_from_the_reinforcer() {
        // FR 2 wins at 2.5, so the FI 4 inside the other component runs
        // from 2.5 to 6.5.
        let inner = Alternative::new(
            Box::new(FR::new(50).unwrap()),
            Box::new(FI::new(4.0).unwrap()),
        );
        let mut alt = Alternative::new(Box::new(FR::new(2).unwrap()), Box::new(inner));
        respond(&mut alt, 1.0);
        assert_eq!(winner(&respond(&mut alt, 2.5)), Some("first"));
        assert!(!respond(&mut alt, 6.0).reinforced);

        // Conj(FR 1, FI 4) wins at 4.0 (next due 8.0), then FR 3 wins at
        // 7.0 (next due 11.0).
        let inner = Conjunctive::new(
            Box::new(FR::new(1).unwrap()),
            Box::new(FI::new(4.0).unwrap()),
        )
        .unwrap();
        let mut alt = Alternative::new(Box::new(FR::new(3).unwrap()), Box::new(inner));
        assert_eq!(winner(&respond(&mut alt, 4.0)), Some("second"));
        assert!(!respond(&mut alt, 5.0).reinforced);
        assert!(!respond(&mut alt, 6.0).reinforced);
        assert_eq!(winner(&respond(&mut alt, 7.0)), Some("first"));
        assert!(!respond(&mut alt, 8.0).reinforced);
        assert!(!respond(&mut alt, 10.5).reinforced);
    }

    #[test]
    fn interval_component_in_first_place_loses_to_the_ratio() {
        // FR 2 wins at 1.0 as the second component: FI 2 then ends at 3.0.
        let mut alt = Alternative::new(
            Box::new(FI::new(2.0).unwrap()),
            Box::new(FR::new(2).unwrap()),
        );
        respond(&mut alt, 0.5);
        assert_eq!(winner(&respond(&mut alt, 1.0)), Some("second"));
        assert!(!respond(&mut alt, 2.5).reinforced);
        assert_eq!(winner(&respond(&mut alt, 3.0)), Some("first"));

        // The VI series goes on by one interval there: 1.0 + the second.
        let mut alt = Alternative::new(
            Box::new(VI::new(40.0, 5, Some(3)).unwrap()),
            Box::new(FR::new(2).unwrap()),
        );
        let mut vi = VI::new(40.0, 5, Some(3)).unwrap();
        vi.restart(1.0, false);
        respond(&mut alt, 0.5);
        assert_eq!(winner(&respond(&mut alt, 1.0)), Some("second"));
        let due = crate::schedule::ArmableSchedule::arm_time(&vi);
        assert!(!alt.step(due + 0.001, None).unwrap().reinforced);
        assert_eq!(winner(&respond(&mut alt, due + 0.001)), Some("first"));
    }

    #[test]
    fn simultaneous_satisfaction_draws_one_interval() {
        // VI 4.0 is due and FR 2 completes on the same response.
        let mut alt = Alternative::new(
            Box::new(FR::new(2).unwrap()),
            Box::new(VI::new(4.0, 5, Some(3)).unwrap()),
        );
        let mut vi = VI::new(4.0, 5, Some(3)).unwrap();
        respond(&mut alt, 0.01);
        assert_eq!(winner(&respond(&mut alt, 30.0)), Some("first"));
        vi.restart(30.0, false);
        let due = crate::schedule::ArmableSchedule::arm_time(&vi);
        assert_eq!(winner(&respond(&mut alt, due)), Some("second"));
    }

    #[test]
    fn limited_hold_takes_one_interval_per_reinforcer() {
        let make = || -> Box<dyn Schedule> {
            Box::new(LimitedHold::new(VI::new(2.0, 5, Some(3)).unwrap(), 0.6).unwrap())
        };
        let mut alone = make();
        let mut alt = Alternative::new(Box::new(FR::new(1000).unwrap()), make());
        for i in 1..=400 {
            let t = i as f64 * 0.25;
            let ev = ResponseEvent::new(t);
            let want = alone.step(t, Some(&ev)).unwrap().reinforced;
            assert_eq!(respond(&mut alt, t).reinforced, want, "at {t}");
        }

        // FR 3 wins at 1.5: the held FI 2 is due at 3.5.
        let held = LimitedHold::new(FI::new(2.0).unwrap(), 1.0).unwrap();
        let mut alt = Alternative::new(Box::new(FR::new(3).unwrap()), Box::new(held));
        respond(&mut alt, 0.5);
        respond(&mut alt, 1.0);
        assert_eq!(winner(&respond(&mut alt, 1.5)), Some("first"));
        assert!(!respond(&mut alt, 3.0).reinforced);
        assert_eq!(winner(&respond(&mut alt, 3.5)), Some("second"));
    }

    #[test]
    fn a_nested_winner_is_not_restarted_twice() {
        let vi = || VI::new(2.0, 5, Some(3)).unwrap();
        let big = || FR::new(1000).unwrap();
        let nested: [Box<dyn Schedule>; 4] = [
            Box::new(Alternative::new(Box::new(big()), Box::new(vi()))),
            Box::new(Alternative::new(Box::new(vi()), Box::new(big()))),
            Box::new(Conjunctive::new(Box::new(FR::new(1).unwrap()), Box::new(vi())).unwrap()),
            Box::new(Conjunctive::new(Box::new(vi()), Box::new(FR::new(1).unwrap())).unwrap()),
        ];
        for inner in nested {
            let mut alone = vi();
            let mut alt = Alternative::new(Box::new(big()), inner);
            for i in 1..=400 {
                let t = i as f64 * 0.25;
                let ev = ResponseEvent::new(t);
                let want = alone.step(t, Some(&ev)).unwrap().reinforced;
                assert_eq!(respond(&mut alt, t).reinforced, want, "at {t}");
            }
        }
    }

    #[test]
    fn a_nested_loser_restarts_both_of_its_components() {
        // FR 2 wins at 2.5: whichever place the FI 4 has inside the other
        // component, it is due at 6.5.
        let fi = || Box::new(FI::new(4.0).unwrap());
        let big = || Box::new(FR::new(1000).unwrap());
        let fr1 = || Box::new(FR::new(1).unwrap());
        let nested: [Box<dyn Schedule>; 4] = [
            Box::new(Alternative::new(fi(), big())),
            Box::new(Alternative::new(big(), fi())),
            Box::new(Conjunctive::new(fi(), fr1()).unwrap()),
            Box::new(Conjunctive::new(fr1(), fi()).unwrap()),
        ];
        for inner in nested {
            let mut alt = Alternative::new(inner, Box::new(FR::new(2).unwrap()));
            respond(&mut alt, 1.0);
            assert_eq!(winner(&respond(&mut alt, 2.5)), Some("second"));
            assert!(!respond(&mut alt, 6.0).reinforced);
            assert_eq!(winner(&respond(&mut alt, 6.5)), Some("first"));
        }
    }

    #[test]
    fn external_reset_still_returns_to_time_zero() {
        let mut alt = Alternative::new(
            Box::new(FR::new(5).unwrap()),
            Box::new(FI::new(2.0).unwrap()),
        );
        assert!(respond(&mut alt, 2.0).reinforced);
        alt.reset();
        assert!(!respond(&mut alt, 1.0).reinforced);
        assert!(respond(&mut alt, 2.0).reinforced);
    }

    // --- State errors --------------------------------------------------

    #[test]
    fn rejects_non_monotonic_now() {
        let mut alt = Alternative::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FT::new(5.0).unwrap()),
        );
        alt.step(1.0, None).unwrap();
        let err = alt.step(0.5, None).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    #[test]
    fn rejects_event_time_not_equal_now() {
        let mut alt = Alternative::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(FT::new(5.0).unwrap()),
        );
        let ev = ResponseEvent::new(2.0);
        let err = alt.step(1.0, Some(&ev)).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }
}
