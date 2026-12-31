//! Mixed (MIX) compound schedule.
//!
//! A mixed schedule alternates between two or more component
//! schedules on each reinforcement — exactly like `Multiple` but
//! without distinctive stimuli. The subject receives no external cue
//! indicating which component is currently in effect; only the
//! experimenter's record (the integer `current_component` index in
//! meta) tracks the active component.
//!
//! Inactive components are not stepped — only the active component
//! receives `(now, event)`, and each component runs on its own clock
//! that stops while it is inactive (as in [`Multiple`](super::Multiple)).
//! On reinforcement the active index advances (wrapping to 0 after the
//! last component). As in `Multiple`, components can change by time
//! instead ([`Mixed::with_component_duration`]), follow each other at
//! random ([`Mixed::with_random_order`]), and leave the time of the
//! reinforcers out ([`Mixed::with_reinforcer_duration`]).
//!
//! # References
//!
//! Ferster, C. B., & Skinner, B. F. (1957). *Schedules of
//! reinforcement* (pp. 623-626). Appleton-Century-Crofts.

#[allow(unused_imports)]
use crate::prelude::*;

use alloc::collections::BTreeMap;
use core::fmt;

use crate::errors::ContingencyError;
use crate::schedule::Schedule;
use crate::schedules::sequence::Alternation;
use crate::types::{MetaValue, Outcome, ResponseEvent};
use crate::Result;

/// Mixed (`mix`) compound schedule.
///
/// Two or more independent component schedules alternate on
/// reinforcement, with no distinctive stimuli. Exactly one component
/// is active at a time. The active index is exposed as
/// `Outcome.meta["current_component"] = Int(index)`.
pub struct Mixed {
    alternation: Alternation,
}

impl fmt::Debug for Mixed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("Mixed");
        self.alternation.debug_fields(&mut out);
        out.finish()
    }
}

impl Mixed {
    /// Construct a mixed schedule over `>= 2` components.
    pub fn new(components: Vec<Box<dyn Schedule>>) -> Result<Self> {
        if components.len() < 2 {
            return Err(ContingencyError::Config(format!(
                "Mixed requires >= 2 components, got {}",
                components.len()
            )));
        }
        Ok(Self {
            alternation: Alternation::new(components),
        })
    }

    /// Number of component schedules.
    pub fn n_components(&self) -> usize {
        self.alternation.n_components()
    }

    /// Index of the currently active component.
    pub fn active_index(&self) -> usize {
        self.alternation.active_index()
    }

    /// Change components every `duration` time units instead of after
    /// each reinforcement, as
    /// [`Multiple::with_component_duration`](super::Multiple::with_component_duration)
    /// does.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] unless `duration` is finite
    /// and positive.
    pub fn with_component_duration(mut self, duration: f64) -> Result<Self> {
        self.alternation.set_component_duration(duration)?;
        Ok(self)
    }

    /// Choose each next component at random, as
    /// [`Multiple::with_random_order`](super::Multiple::with_random_order)
    /// does.
    pub fn with_random_order(mut self, seed: Option<u64>) -> Self {
        self.alternation.set_random_order(seed);
        self
    }

    /// Present the same component at most `max` times in a row, as
    /// [`Multiple::with_max_in_a_row`](super::Multiple::with_max_in_a_row)
    /// does.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `max` is 0 or the order is
    /// not random.
    pub fn with_max_in_a_row(mut self, max: u32) -> Result<Self> {
        self.alternation.set_max_in_a_row(max)?;
        Ok(self)
    }

    /// Present each component `presentations` times, as
    /// [`Multiple::with_per_session`](super::Multiple::with_per_session)
    /// does.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `presentations` is 0.
    pub fn with_per_session(mut self, presentations: u32) -> Result<Self> {
        self.alternation.set_per_session(presentations)?;
        Ok(self)
    }

    /// Keep a component whose time is over until the reinforcer of a delay
    /// in progress, as
    /// [`Multiple::with_delay_finished`](super::Multiple::with_delay_finished)
    /// does.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if a component cannot tell.
    pub fn with_delay_finished(mut self) -> Result<Self> {
        self.alternation.set_finish_delay()?;
        Ok(self)
    }

    /// Cancel a reinforcer that was set up and not obtained, as
    /// [`Multiple::with_unobtained_cancelled`](super::Multiple::with_unobtained_cancelled)
    /// does.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if a component cannot tell.
    pub fn with_unobtained_cancelled(mut self) -> Result<Self> {
        self.alternation.set_cancel_unobtained()?;
        Ok(self)
    }

    /// Separate the components by a blackout of `duration`, as
    /// [`Multiple::with_blackout`](super::Multiple::with_blackout) does.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] unless `duration` is finite
    /// and not negative.
    pub fn with_blackout(mut self, duration: f64) -> Result<Self> {
        self.alternation.set_blackout(duration)?;
        Ok(self)
    }

    /// Stop the clocks of the schedule for `duration` after each
    /// reinforcer it delivers, as
    /// [`Multiple::with_reinforcer_duration`](super::Multiple::with_reinforcer_duration)
    /// does.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] unless `duration` is finite
    /// and not negative.
    pub fn with_reinforcer_duration(self, duration: f64) -> Result<Self> {
        let n = self.n_components();
        self.with_reinforcer_durations(vec![duration; n])
    }

    /// [`Mixed::with_reinforcer_duration`] with one duration per component.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] unless there is one duration
    /// per component, each finite and not negative.
    pub fn with_reinforcer_durations(mut self, durations: Vec<f64>) -> Result<Self> {
        self.alternation.set_reinforcer_durations(durations)?;
        Ok(self)
    }

    /// Time units each component stays in force, if components change
    /// by time.
    pub fn component_duration(&self) -> Option<f64> {
        self.alternation.component_duration()
    }

    /// Whether the next component is chosen at random.
    pub fn is_random_order(&self) -> bool {
        self.alternation.is_random_order()
    }

    /// How many times in a row a component can be presented, if limited.
    pub fn max_in_a_row(&self) -> Option<u32> {
        self.alternation.max_in_a_row()
    }

    /// Presentations of each component, if limited.
    pub fn per_session(&self) -> Option<u32> {
        self.alternation.per_session()
    }

    /// Whether every component has been presented
    /// [`Mixed::per_session`] times.
    pub fn is_finished(&self) -> bool {
        self.alternation.is_finished()
    }

    /// Whether a component goes on until the reinforcer of a delay in
    /// progress.
    pub fn finishes_delay(&self) -> bool {
        self.alternation.finishes_delay()
    }

    /// Whether a reinforcer that was not obtained is cancelled at the end
    /// of a presentation.
    pub fn cancels_unobtained(&self) -> bool {
        self.alternation.cancels_unobtained()
    }

    /// How long the blackout between two components lasts, if there is one.
    pub fn blackout(&self) -> Option<f64> {
        self.alternation.blackout()
    }

    /// How long the clocks stop after a reinforcer of each component, if
    /// they do.
    pub fn reinforcer_durations(&self) -> Option<&[f64]> {
        self.alternation.reinforcer_durations()
    }
}

impl Schedule for Mixed {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        let (index, mut outcome) = self.alternation.step(now, event)?;
        if let Some(index) = index {
            outcome.meta.insert(
                "current_component".to_string(),
                MetaValue::Int(index as i64),
            );
        }
        Ok(outcome)
    }

    fn state(&self) -> BTreeMap<String, MetaValue> {
        self.alternation.state()
    }

    fn reset(&mut self) {
        self.alternation.reset();
    }

    fn restart(&mut self, now: f64, _reinforced: bool) {
        self.alternation.restart(now);
    }

    fn activate(&mut self, now: f64, since_reinforcer: Option<f64>) {
        self.alternation.activate(now, since_reinforcer);
    }

    fn last_reinforcer(&mut self, now: f64, since: Option<f64>) {
        self.alternation.last_reinforcer(now, since);
    }

    fn leave(&mut self, now: f64) {
        self.alternation.leave(now);
    }

    fn pass_over(&mut self, now: f64) -> Result<()> {
        self.alternation.pass_over(now)
    }

    fn other_reinforcer(&mut self) {
        self.alternation.other_reinforcer();
    }

    fn start_over(&mut self) {
        self.alternation.start_over();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedules::FR;

    fn respond(s: &mut Mixed, now: f64) -> Outcome {
        let ev = ResponseEvent::new(now);
        s.step(now, Some(&ev)).expect("step should succeed")
    }

    fn idx(o: &Outcome) -> i64 {
        match o.meta.get("current_component") {
            Some(MetaValue::Int(i)) => *i,
            other => panic!("current_component missing or wrong type: {:?}", other),
        }
    }

    // --- Construction --------------------------------------------------

    #[test]
    fn accepts_two_schedules() {
        let m = Mixed::new(vec![
            Box::new(FR::new(2).unwrap()),
            Box::new(FR::new(3).unwrap()),
        ])
        .unwrap();
        assert_eq!(m.n_components(), 2);
    }

    #[test]
    fn accepts_three_components() {
        let m = Mixed::new(vec![
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(2).unwrap()),
            Box::new(FR::new(3).unwrap()),
        ])
        .unwrap();
        assert_eq!(m.n_components(), 3);
    }

    #[test]
    fn requires_at_least_two_components() {
        let err = Mixed::new(vec![Box::new(FR::new(1).unwrap())]).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn rejects_empty_components() {
        let err = Mixed::new(vec![]).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn active_index_starts_at_zero() {
        let m = Mixed::new(vec![
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(1).unwrap()),
        ])
        .unwrap();
        assert_eq!(m.active_index(), 0);
    }

    // --- Alternation ---------------------------------------------------

    #[test]
    fn advances_on_each_reinforcement() {
        let mut m = Mixed::new(vec![
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(1).unwrap()),
        ])
        .unwrap();
        assert_eq!(m.active_index(), 0);

        let out = respond(&mut m, 1.0);
        assert!(out.reinforced);
        assert_eq!(m.active_index(), 1);

        let out = respond(&mut m, 2.0);
        assert!(out.reinforced);
        assert_eq!(m.active_index(), 0);
    }

    #[test]
    fn three_components_cycle() {
        let mut m = Mixed::new(vec![
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(1).unwrap()),
        ])
        .unwrap();
        let mut seen = Vec::new();
        for t in 1..=6 {
            let out = respond(&mut m, t as f64);
            seen.push(idx(&out));
        }
        assert_eq!(seen, vec![0, 1, 2, 0, 1, 2]);
    }

    #[test]
    fn non_reinforced_step_does_not_advance() {
        let mut m = Mixed::new(vec![
            Box::new(FR::new(3).unwrap()),
            Box::new(FR::new(3).unwrap()),
        ])
        .unwrap();
        respond(&mut m, 1.0);
        respond(&mut m, 2.0);
        assert_eq!(m.active_index(), 0);
    }

    #[test]
    fn only_active_component_is_stepped() {
        let mut m = Mixed::new(vec![
            Box::new(FR::new(3).unwrap()),
            Box::new(FR::new(2).unwrap()),
        ])
        .unwrap();
        respond(&mut m, 1.0);
        respond(&mut m, 2.0);
        respond(&mut m, 3.0); // component 0 reinforces → switch to 1
        assert_eq!(m.active_index(), 1);
        assert!(!respond(&mut m, 4.0).reinforced);
        assert!(respond(&mut m, 5.0).reinforced);
    }

    #[test]
    fn fi_component_clock_pauses_while_inactive() {
        let mut m = Mixed::new(vec![
            Box::new(crate::schedules::FI::new(10.0).unwrap()),
            Box::new(FR::new(20).unwrap()),
        ])
        .unwrap();
        // FI from 0 -> SR+ at 10; FR 20 at 11..30; FI resumes at the
        // reinforcer at 30 with 10 s already used -> SR+ at 40.
        let times: Vec<f64> = (0..=45)
            .map(f64::from)
            .filter(|&t| respond(&mut m, t).reinforced)
            .collect();
        assert_eq!(times, vec![10.0, 30.0, 40.0]);
    }

    // --- Meta ----------------------------------------------------------

    #[test]
    fn current_component_is_int() {
        let mut m = Mixed::new(vec![
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(1).unwrap()),
        ])
        .unwrap();
        let out = respond(&mut m, 1.0);
        match out.meta.get("current_component") {
            Some(MetaValue::Int(0)) => {}
            other => panic!("expected Int(0), got {:?}", other),
        }
    }

    #[test]
    fn non_reinforced_step_still_reports_index() {
        let mut m = Mixed::new(vec![
            Box::new(FR::new(3).unwrap()),
            Box::new(FR::new(3).unwrap()),
        ])
        .unwrap();
        let out = respond(&mut m, 1.0);
        assert!(!out.reinforced);
        assert_eq!(idx(&out), 0);
    }

    #[test]
    fn reinforced_step_reports_firing_component() {
        let mut m = Mixed::new(vec![
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(1).unwrap()),
        ])
        .unwrap();
        let o1 = respond(&mut m, 1.0);
        assert!(o1.reinforced);
        assert_eq!(idx(&o1), 0);
        let o2 = respond(&mut m, 2.0);
        assert_eq!(idx(&o2), 1);
    }

    // --- Reset ---------------------------------------------------------

    #[test]
    fn reset_returns_to_initial_index() {
        let mut m = Mixed::new(vec![
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(1).unwrap()),
        ])
        .unwrap();
        respond(&mut m, 1.0);
        respond(&mut m, 2.0);
        assert_eq!(m.active_index(), 2);
        m.reset();
        assert_eq!(m.active_index(), 0);
    }

    #[test]
    fn reset_clears_component_state() {
        let mut m = Mixed::new(vec![
            Box::new(FR::new(3).unwrap()),
            Box::new(FR::new(3).unwrap()),
        ])
        .unwrap();
        respond(&mut m, 1.0);
        respond(&mut m, 2.0);
        m.reset();
        assert!(!respond(&mut m, 10.0).reinforced);
        assert!(!respond(&mut m, 11.0).reinforced);
        assert!(respond(&mut m, 12.0).reinforced);
    }

    #[test]
    fn reset_allows_time_to_restart() {
        let mut m = Mixed::new(vec![
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(1).unwrap()),
        ])
        .unwrap();
        m.step(10.0, None).unwrap();
        m.reset();
        m.step(1.0, None).unwrap();
    }

    // --- State errors --------------------------------------------------

    #[test]
    fn non_monotonic_now_raises() {
        let mut m = Mixed::new(vec![
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(1).unwrap()),
        ])
        .unwrap();
        m.step(1.0, None).unwrap();
        let err = m.step(0.5, None).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    #[test]
    fn event_time_mismatch_raises() {
        let mut m = Mixed::new(vec![
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(1).unwrap()),
        ])
        .unwrap();
        let ev = ResponseEvent::new(2.0);
        let err = m.step(1.0, Some(&ev)).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    // --- Reinforcer timing --------------------------------------------

    #[test]
    fn reinforcer_timestamped_at_now() {
        let mut m = Mixed::new(vec![
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(1).unwrap()),
        ])
        .unwrap();
        let out = respond(&mut m, 3.25);
        assert!(out.reinforced);
        assert_eq!(out.reinforcer.as_ref().unwrap().time, 3.25);
    }

    // --- Component clock ----------------------------------------------

    // An FI component is timed from the preceding reinforcement
    // (Ferster & Skinner, 1957, ch. 2, def. C), including one produced by
    // the other component. mix FR 3 FI 4, one response per second: FR at
    // 3 s, FI 4 s later at 7 s, FR at 10 s, FI at 14 s.
    #[test]
    fn fi_component_is_timed_from_the_preceding_reinforcement() {
        let mut m = Mixed::new(vec![
            Box::new(FR::new(3).unwrap()),
            Box::new(crate::schedules::FI::new(4.0).unwrap()),
        ])
        .unwrap();
        let times: Vec<f64> = (1..=14)
            .map(f64::from)
            .filter(|&t| respond(&mut m, t).reinforced)
            .collect();
        assert_eq!(times, vec![3.0, 7.0, 10.0, 14.0]);
    }
}
