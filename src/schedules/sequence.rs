//! Sequence-family compound schedules: [`Multiple`], [`Chained`], and
//! [`Tandem`].
//!
//! All three schedules compose a list of component schedules and expose
//! the same [`Schedule`] trait as their primitive constituents. They
//! differ in *what happens when the active component reinforces*:
//!
//! * [`Multiple`] — components alternate cyclically. Each carries its
//!   own discriminative stimulus (S^D). When the active component
//!   produces a reinforcer, the primary reinforcer is delivered and the
//!   next component becomes active.
//! * [`Chained`] — components form a chain with distinct S^Ds. Only the
//!   terminal component produces primary reinforcement. Completing a
//!   non-terminal component is a *conditioned* reinforcement event: the
//!   S^D changes but no [`Reinforcer`] is delivered.
//! * [`Tandem`] — the chained topology but **without** distinctive
//!   stimuli. The subject receives no external cue that a link has
//!   advanced; only the experimenter's record (the
//!   ``current_component`` integer index in ``meta``) tracks link
//!   transitions.
//!
//! # Time-stepping inactive components
//!
//! Inactive components are *not* stepped. Only the active component
//! receives [`Schedule::step`] calls. This matches the operant-chamber
//! convention that inactive components are "off": their clocks do not
//! advance while another S^D is in effect.
//!
//! Each component therefore runs on its own clock, which advances only
//! while that component is active. The compound translates `now` into
//! the component's clock before stepping it and translates the
//! reinforcer time back. A newly-activated component's clock resumes on
//! its first step *after* the transition, at the time it had accumulated
//! while active (0 on its first activation). Time-based schedules (FI,
//! FT, VI, VT, RI, RT, DRO) therefore count from their first step after
//! activation — not from session start or from the component's last
//! reinforcer — exactly as in a real operant chamber where the S^D and
//! the clock both restart on link entry. The first component runs from
//! time 0, as a standalone schedule does, or from the reinforcer at
//! which an enclosing compound restarts it ([`Schedule::restart`], which
//! sets every clock back to 0). The gap between the transition
//! and that first step is counted by no component, so drive time-based
//! links with a step grid fine enough for the intended timing.
//!
//! # References
//!
//! Ferster, C. B., & Skinner, B. F. (1957). *Schedules of reinforcement*.
//! Appleton-Century-Crofts.
//!
//! Kelleher, R. T., & Gollub, L. R. (1962). A review of positive
//! conditioned reinforcement. *Journal of the Experimental Analysis of
//! Behavior*, 5(4 Suppl), 543-597.
//! <https://doi.org/10.1901/jeab.1962.5-s543>
//!
//! Reynolds, G. S. (1961). Behavioral contrast. *Journal of the
//! Experimental Analysis of Behavior*, 4(1), 57-71.
//! <https://doi.org/10.1901/jeab.1961.4-57>

#[allow(unused_imports)]
use crate::prelude::*;

use alloc::collections::{BTreeMap, BTreeSet};
use core::fmt;

use crate::errors::ContingencyError;
use crate::helpers::checks::{check_event, check_time};
use crate::schedule::Schedule;
use crate::types::{MetaValue, Outcome, ResponseEvent};
use crate::Result;

// ---------------------------------------------------------------------
// Shared validation helpers
// ---------------------------------------------------------------------

fn validate_components(components: &[Box<dyn Schedule>]) -> Result<()> {
    if components.len() < 2 {
        return Err(ContingencyError::Config(format!(
            "compound schedule requires >= 2 components, got {}",
            components.len()
        )));
    }
    Ok(())
}

fn default_stimuli(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("comp_{i}")).collect()
}

fn validate_stimuli(stimuli: Option<Vec<String>>, n_components: usize) -> Result<Vec<String>> {
    let names = match stimuli {
        None => return Ok(default_stimuli(n_components)),
        Some(v) => v,
    };
    if names.len() != n_components {
        return Err(ContingencyError::Config(format!(
            "stimuli length ({}) must equal components length ({})",
            names.len(),
            n_components
        )));
    }
    let unique: BTreeSet<&String> = names.iter().collect();
    if unique.len() != names.len() {
        return Err(ContingencyError::Config(format!(
            "stimulus names must be unique, got {names:?}"
        )));
    }
    Ok(names)
}

// ---------------------------------------------------------------------
// Per-component clocks
// ---------------------------------------------------------------------

/// Per-component clocks that stop while a component is inactive.
///
/// A component's local time is `now - offset`. When a component is
/// entered, its clock stays stopped until the component's first step,
/// and resumes there at the local time it had when it was last left (0
/// for a component that has never run). The first component runs from
/// time 0, as a standalone schedule does, or from the last
/// [`ComponentClocks::restart`].
#[derive(Debug, Clone)]
pub(crate) struct ComponentClocks {
    offsets: Vec<f64>,
    stopped: Vec<f64>,
    pending: Vec<bool>,
    /// Per component: not stepped since it was built, reset, restarted
    /// or last reinforced.
    unused: Vec<bool>,
}

impl ComponentClocks {
    pub(crate) fn new(n: usize) -> Self {
        Self {
            offsets: vec![0.0; n],
            stopped: vec![0.0; n],
            pending: vec![false; n],
            unused: vec![true; n],
        }
    }

    /// Step `component` (at `index`) on its own clock and map the
    /// reinforcer time back to `now`.
    pub(crate) fn step(
        &mut self,
        index: usize,
        component: &mut dyn Schedule,
        now: f64,
        event: Option<&ResponseEvent>,
    ) -> Result<Outcome> {
        if self.pending[index] {
            self.offsets[index] = now - self.stopped[index];
            self.pending[index] = false;
        }
        let local = now - self.offsets[index];
        let local_event = event.map(|e| ResponseEvent {
            time: local,
            operandum: e.operandum.clone(),
        });
        let mut inner = component.step(local, local_event.as_ref())?;
        self.unused[index] = inner.reinforced;
        if let Some(r) = inner.reinforcer.as_mut() {
            r.time = now;
        }
        Ok(inner)
    }

    /// Stop `leaving`'s clock at `now` and mark `entering` to resume on
    /// its next step.
    pub(crate) fn switch(&mut self, leaving: usize, entering: usize, now: f64) {
        self.stopped[leaving] = now - self.offsets[leaving];
        self.pending[entering] = true;
    }

    pub(crate) fn reset(&mut self) {
        let n = self.offsets.len();
        *self = Self::new(n);
    }

    /// Start the next cycle of every component, on clocks set back to 0.
    /// The first component's clock runs from `now`.
    pub(crate) fn restart(&mut self, components: &mut [Box<dyn Schedule>], now: f64) {
        for (component, unused) in components.iter_mut().zip(&self.unused) {
            component.restart(0.0, *unused);
        }
        self.reset();
        self.offsets[0] = now;
    }
}

// ---------------------------------------------------------------------
// Multiple
// ---------------------------------------------------------------------

/// Multiple (``mult``) compound schedule.
///
/// Two or more independent component schedules alternate in the
/// presence of distinctive discriminative stimuli (S^D). Exactly one
/// component is active at a time; responses and ticks are routed only
/// to that component. When the active component produces a reinforcer,
/// the primary reinforcer is delivered and the active index advances
/// (wrapping to 0 after the last component). The returned
/// [`Outcome::meta`] entry ``current_component`` always carries the
/// stimulus NAME of the component that just produced the step's result
/// (i.e., the component that just fired on reinforced steps, or the
/// currently-active component on non-reinforced steps).
///
/// Inactive components are not stepped; see the module docstring.
///
/// # References
///
/// Ferster, C. B., & Skinner, B. F. (1957). *Schedules of
/// reinforcement*. Appleton-Century-Crofts.
///
/// Reynolds, G. S. (1961). Behavioral contrast. *Journal of the
/// Experimental Analysis of Behavior*, 4(1), 57-71.
/// <https://doi.org/10.1901/jeab.1961.4-57>
pub struct Multiple {
    components: Vec<Box<dyn Schedule>>,
    stimuli: Vec<String>,
    active_index: usize,
    last_now: Option<f64>,
    clocks: ComponentClocks,
}

impl fmt::Debug for Multiple {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Multiple")
            .field("n_components", &self.components.len())
            .field("stimuli", &self.stimuli)
            .field("active_index", &self.active_index)
            .field("last_now", &self.last_now)
            .finish()
    }
}

impl Multiple {
    /// Construct a Multiple schedule from a vector of components and an
    /// optional vector of per-component stimulus labels.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if
    /// * `components.len() < 2`, or
    /// * `stimuli.is_some()` and its length does not match the number
    ///   of components, or
    /// * duplicate stimulus names are provided.
    pub fn new(components: Vec<Box<dyn Schedule>>, stimuli: Option<Vec<String>>) -> Result<Self> {
        validate_components(&components)?;
        let stimuli = validate_stimuli(stimuli, components.len())?;
        let clocks = ComponentClocks::new(components.len());
        Ok(Self {
            components,
            stimuli,
            active_index: 0,
            last_now: None,
            clocks,
        })
    }

    /// The active component index.
    pub fn active_index(&self) -> usize {
        self.active_index
    }

    /// Total number of components.
    pub fn n_components(&self) -> usize {
        self.components.len()
    }

    /// Stimulus label of the currently active component.
    pub fn current_stimulus(&self) -> &str {
        &self.stimuli[self.active_index]
    }
}

impl Multiple {
    /// Make `index` the active component, stopping the leaving
    /// component's clock at `now`.
    fn enter(&mut self, index: usize, now: f64) {
        self.clocks.switch(self.active_index, index, now);
        self.active_index = index;
    }
}

impl Schedule for Multiple {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        check_time(now, self.last_now)?;
        check_event(now, event)?;
        self.last_now = Some(now);

        let stim_before = self.stimuli[self.active_index].clone();
        let inner = self.clocks.step(
            self.active_index,
            self.components[self.active_index].as_mut(),
            now,
            event,
        )?;

        if inner.reinforced {
            // Primary reinforcement; then advance (wrap) for the next step.
            self.enter((self.active_index + 1) % self.components.len(), now);
            let mut meta = inner.meta.clone();
            meta.insert("current_component".to_string(), MetaValue::Str(stim_before));
            return Ok(Outcome {
                reinforced: true,
                reinforcer: inner.reinforcer,
                meta,
            });
        }

        let mut meta = inner.meta.clone();
        meta.insert("current_component".to_string(), MetaValue::Str(stim_before));
        Ok(Outcome {
            reinforced: false,
            reinforcer: None,
            meta,
        })
    }

    fn state(&self) -> BTreeMap<String, MetaValue> {
        let mut state = BTreeMap::new();
        state.insert(
            "active_index".to_string(),
            MetaValue::Int(self.active_index as i64),
        );
        state
    }

    fn reset(&mut self) {
        self.active_index = 0;
        self.last_now = None;
        self.clocks.reset();
        for c in self.components.iter_mut() {
            c.reset();
        }
    }

    fn restart(&mut self, now: f64, _reinforced: bool) {
        self.active_index = 0;
        self.last_now = None;
        self.clocks.restart(&mut self.components, now);
    }
}

// ---------------------------------------------------------------------
// Chained
// ---------------------------------------------------------------------

/// Chained (``chain``) compound schedule.
///
/// A sequence of N components (links). Each link carries a distinctive
/// S^D; completing a non-terminal link produces a *conditioned*
/// reinforcement event (the S^D changes, signalling access to the next
/// link) but delivers no primary [`Reinforcer`]. Only the terminal
/// (last) link produces primary reinforcement. After primary
/// reinforcement the active link resets to 0.
///
/// The returned [`Outcome::meta`] always carries
/// ``current_component: Str`` naming the component that is active
/// *after* any advancement (i.e., on a transition, the name of the
/// newly entered link; on terminal SR+, the name of link 0 since we
/// cycled back). Non-terminal transitions additionally set
/// ``chain_transition: Bool(true)``.
///
/// Inactive components are not stepped; see the module docstring.
///
/// # References
///
/// Ferster, C. B., & Skinner, B. F. (1957). *Schedules of
/// reinforcement*. Appleton-Century-Crofts.
///
/// Kelleher, R. T., & Gollub, L. R. (1962). A review of positive
/// conditioned reinforcement. *Journal of the Experimental Analysis of
/// Behavior*, 5(4 Suppl), 543-597.
/// <https://doi.org/10.1901/jeab.1962.5-s543>
pub struct Chained {
    components: Vec<Box<dyn Schedule>>,
    stimuli: Vec<String>,
    active_index: usize,
    last_now: Option<f64>,
    clocks: ComponentClocks,
}

impl fmt::Debug for Chained {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Chained")
            .field("n_components", &self.components.len())
            .field("stimuli", &self.stimuli)
            .field("active_index", &self.active_index)
            .field("last_now", &self.last_now)
            .finish()
    }
}

impl Chained {
    /// Construct a Chained schedule from a vector of components and an
    /// optional vector of per-link stimulus labels.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if
    /// * `components.len() < 2`, or
    /// * `stimuli.is_some()` and its length does not match the number
    ///   of components, or
    /// * duplicate stimulus names are provided.
    pub fn new(components: Vec<Box<dyn Schedule>>, stimuli: Option<Vec<String>>) -> Result<Self> {
        validate_components(&components)?;
        let stimuli = validate_stimuli(stimuli, components.len())?;
        let clocks = ComponentClocks::new(components.len());
        Ok(Self {
            components,
            stimuli,
            active_index: 0,
            last_now: None,
            clocks,
        })
    }

    /// The active link index.
    pub fn active_index(&self) -> usize {
        self.active_index
    }

    /// Total number of links.
    pub fn n_components(&self) -> usize {
        self.components.len()
    }

    /// Stimulus label of the currently active link.
    pub fn current_stimulus(&self) -> &str {
        &self.stimuli[self.active_index]
    }

    /// Whether the currently active link is the terminal link.
    pub fn is_terminal(&self) -> bool {
        self.active_index + 1 == self.components.len()
    }
}

impl Chained {
    /// Make `index` the active component, stopping the leaving
    /// component's clock at `now`.
    fn enter(&mut self, index: usize, now: f64) {
        self.clocks.switch(self.active_index, index, now);
        self.active_index = index;
    }
}

impl Schedule for Chained {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        check_time(now, self.last_now)?;
        check_event(now, event)?;
        self.last_now = Some(now);

        let inner = self.clocks.step(
            self.active_index,
            self.components[self.active_index].as_mut(),
            now,
            event,
        )?;

        if inner.reinforced {
            let terminal = self.is_terminal();
            if terminal {
                // Primary reinforcement; cycle back to link 0.
                self.enter(0, now);
                let mut meta = inner.meta.clone();
                meta.insert(
                    "current_component".to_string(),
                    MetaValue::Str(self.stimuli[self.active_index].clone()),
                );
                return Ok(Outcome {
                    reinforced: true,
                    reinforcer: inner.reinforcer,
                    meta,
                });
            }
            // Non-terminal completion: conditioned reinforcement =
            // transition to next link; no primary reinforcer.
            self.enter(self.active_index + 1, now);
            let mut meta = inner.meta.clone();
            meta.insert(
                "current_component".to_string(),
                MetaValue::Str(self.stimuli[self.active_index].clone()),
            );
            meta.insert("chain_transition".to_string(), MetaValue::Bool(true));
            return Ok(Outcome {
                reinforced: false,
                reinforcer: None,
                meta,
            });
        }

        let mut meta = inner.meta.clone();
        meta.insert(
            "current_component".to_string(),
            MetaValue::Str(self.stimuli[self.active_index].clone()),
        );
        Ok(Outcome {
            reinforced: false,
            reinforcer: None,
            meta,
        })
    }

    fn state(&self) -> BTreeMap<String, MetaValue> {
        let mut state = BTreeMap::new();
        state.insert(
            "active_index".to_string(),
            MetaValue::Int(self.active_index as i64),
        );
        state
    }

    fn reset(&mut self) {
        self.active_index = 0;
        self.last_now = None;
        self.clocks.reset();
        for c in self.components.iter_mut() {
            c.reset();
        }
    }

    fn restart(&mut self, now: f64, _reinforced: bool) {
        self.active_index = 0;
        self.last_now = None;
        self.clocks.restart(&mut self.components, now);
    }
}

// ---------------------------------------------------------------------
// Tandem
// ---------------------------------------------------------------------

/// Tandem (``tand``) compound schedule.
///
/// Structurally identical to [`Chained`], but without distinctive
/// stimuli. Link transitions are invisible to the subject — only the
/// experimenter's record (the integer ``current_component`` index in
/// [`Outcome::meta`]) tracks the active link. Primary reinforcement
/// occurs only on the terminal link. After primary reinforcement the
/// active link resets to 0.
///
/// The ``current_component`` meta value is [`MetaValue::Int`] (the
/// active link index *after* any advancement), distinguishing Tandem
/// output from the string-valued [`Multiple`]/[`Chained`] output.
/// Non-terminal transitions additionally set ``chain_transition:
/// Bool(true)``.
///
/// Because the constructor accepts no stimuli argument, attempting to
/// supply stimulus labels is a compile-time error — the Rust analogue
/// of the Python ``TypeError`` contract.
///
/// Inactive components are not stepped; see the module docstring.
///
/// # References
///
/// Ferster, C. B., & Skinner, B. F. (1957). *Schedules of
/// reinforcement*. Appleton-Century-Crofts.
///
/// Kelleher, R. T., & Gollub, L. R. (1962). A review of positive
/// conditioned reinforcement. *Journal of the Experimental Analysis of
/// Behavior*, 5(4 Suppl), 543-597.
/// <https://doi.org/10.1901/jeab.1962.5-s543>
pub struct Tandem {
    components: Vec<Box<dyn Schedule>>,
    active_index: usize,
    last_now: Option<f64>,
    clocks: ComponentClocks,
}

impl fmt::Debug for Tandem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tandem")
            .field("n_components", &self.components.len())
            .field("active_index", &self.active_index)
            .field("last_now", &self.last_now)
            .finish()
    }
}

impl Tandem {
    /// Construct a Tandem schedule from a vector of components.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `components.len() < 2`.
    pub fn new(components: Vec<Box<dyn Schedule>>) -> Result<Self> {
        validate_components(&components)?;
        let clocks = ComponentClocks::new(components.len());
        Ok(Self {
            components,
            active_index: 0,
            last_now: None,
            clocks,
        })
    }

    /// The active link index.
    pub fn active_index(&self) -> usize {
        self.active_index
    }

    /// Total number of links.
    pub fn n_components(&self) -> usize {
        self.components.len()
    }

    /// Whether the currently active link is the terminal link.
    pub fn is_terminal(&self) -> bool {
        self.active_index + 1 == self.components.len()
    }
}

impl Tandem {
    /// Make `index` the active component, stopping the leaving
    /// component's clock at `now`.
    fn enter(&mut self, index: usize, now: f64) {
        self.clocks.switch(self.active_index, index, now);
        self.active_index = index;
    }
}

impl Schedule for Tandem {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        check_time(now, self.last_now)?;
        check_event(now, event)?;
        self.last_now = Some(now);

        let inner = self.clocks.step(
            self.active_index,
            self.components[self.active_index].as_mut(),
            now,
            event,
        )?;

        if inner.reinforced {
            let terminal = self.is_terminal();
            if terminal {
                self.enter(0, now);
                let mut meta = inner.meta.clone();
                meta.insert(
                    "current_component".to_string(),
                    MetaValue::Int(self.active_index as i64),
                );
                return Ok(Outcome {
                    reinforced: true,
                    reinforcer: inner.reinforcer,
                    meta,
                });
            }
            self.enter(self.active_index + 1, now);
            let mut meta = inner.meta.clone();
            meta.insert(
                "current_component".to_string(),
                MetaValue::Int(self.active_index as i64),
            );
            meta.insert("chain_transition".to_string(), MetaValue::Bool(true));
            return Ok(Outcome {
                reinforced: false,
                reinforcer: None,
                meta,
            });
        }

        let mut meta = inner.meta.clone();
        meta.insert(
            "current_component".to_string(),
            MetaValue::Int(self.active_index as i64),
        );
        Ok(Outcome {
            reinforced: false,
            reinforcer: None,
            meta,
        })
    }

    fn state(&self) -> BTreeMap<String, MetaValue> {
        let mut state = BTreeMap::new();
        state.insert(
            "active_index".to_string(),
            MetaValue::Int(self.active_index as i64),
        );
        state
    }

    fn reset(&mut self) {
        self.active_index = 0;
        self.last_now = None;
        self.clocks.reset();
        for c in self.components.iter_mut() {
            c.reset();
        }
    }

    fn restart(&mut self, now: f64, _reinforced: bool) {
        self.active_index = 0;
        self.last_now = None;
        self.clocks.restart(&mut self.components, now);
    }
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedules::{FR, FT};

    fn respond(s: &mut dyn Schedule, now: f64) -> Outcome {
        let ev = ResponseEvent::new(now);
        s.step(now, Some(&ev)).expect("step should succeed")
    }

    fn fr(n: u64) -> Box<dyn Schedule> {
        Box::new(FR::new(n).unwrap())
    }

    fn ft(interval: f64) -> Box<dyn Schedule> {
        Box::new(FT::new(interval).unwrap())
    }

    fn meta_str<'a>(o: &'a Outcome, key: &str) -> Option<&'a str> {
        match o.meta.get(key)? {
            MetaValue::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn meta_int(o: &Outcome, key: &str) -> Option<i64> {
        match o.meta.get(key)? {
            MetaValue::Int(i) => Some(*i),
            _ => None,
        }
    }

    fn meta_bool(o: &Outcome, key: &str) -> Option<bool> {
        match o.meta.get(key)? {
            MetaValue::Bool(b) => Some(*b),
            _ => None,
        }
    }

    // ----- Multiple -----------------------------------------------------

    #[test]
    fn multiple_default_stimuli() {
        let m = Multiple::new(vec![fr(1), fr(1), fr(1)], None).unwrap();
        assert_eq!(m.current_stimulus(), "comp_0");
        assert_eq!(m.n_components(), 3);
        assert_eq!(m.active_index(), 0);
    }

    #[test]
    fn multiple_routes_to_active_component_only() {
        // FR(3) active, FR(5) idle. Reinforcement should happen at the
        // 3rd response even though FR(5) would require 5.
        let mut m =
            Multiple::new(vec![fr(3), fr(5)], Some(vec!["red".into(), "green".into()])).unwrap();
        assert!(!respond(&mut m, 1.0).reinforced);
        assert!(!respond(&mut m, 2.0).reinforced);
        let o = respond(&mut m, 3.0);
        assert!(o.reinforced);
        let r = o.reinforcer.as_ref().expect("reinforcer");
        assert_eq!(r.time, 3.0);
    }

    #[test]
    fn multiple_advances_after_reinforcement_and_wraps() {
        let mut m =
            Multiple::new(vec![fr(2), fr(3)], Some(vec!["red".into(), "green".into()])).unwrap();
        respond(&mut m, 1.0);
        let o_rf = respond(&mut m, 2.0);
        assert!(o_rf.reinforced);
        assert_eq!(m.active_index(), 1);
        assert_eq!(m.current_stimulus(), "green");

        // FR(3) now active.
        assert!(!respond(&mut m, 3.0).reinforced);
        assert!(!respond(&mut m, 4.0).reinforced);
        let o2 = respond(&mut m, 5.0);
        assert!(o2.reinforced);
        // Wraps back to component 0.
        assert_eq!(m.active_index(), 0);
        assert_eq!(m.current_stimulus(), "red");
    }

    #[test]
    fn multiple_wraps_with_fr1_trio() {
        let mut m = Multiple::new(
            vec![fr(1), fr(1), fr(1)],
            Some(vec!["a".into(), "b".into(), "c".into()]),
        )
        .unwrap();
        let expected = ["a", "b", "c", "a", "b", "c"];
        for (i, want) in expected.iter().enumerate() {
            let now = (i + 1) as f64;
            let o = respond(&mut m, now);
            assert!(o.reinforced);
            assert_eq!(meta_str(&o, "current_component").unwrap(), *want);
        }
    }

    #[test]
    fn multiple_current_component_on_non_reinforced_step() {
        let mut m =
            Multiple::new(vec![fr(3), fr(3)], Some(vec!["red".into(), "green".into()])).unwrap();
        let o = respond(&mut m, 1.0);
        assert!(!o.reinforced);
        assert_eq!(meta_str(&o, "current_component").unwrap(), "red");
    }

    #[test]
    fn multiple_current_component_on_reinforced_step_is_firing_component() {
        // On reinforcement the reported stimulus is the one that just
        // fired; the next step runs under the next stimulus.
        let mut m =
            Multiple::new(vec![fr(1), fr(1)], Some(vec!["red".into(), "green".into()])).unwrap();
        let o = respond(&mut m, 1.0);
        assert!(o.reinforced);
        assert_eq!(meta_str(&o, "current_component").unwrap(), "red");
        let o2 = m.step(2.0, None).unwrap();
        assert!(!o2.reinforced);
        assert_eq!(meta_str(&o2, "current_component").unwrap(), "green");
    }

    #[test]
    fn multiple_non_response_tick_does_not_advance() {
        let mut m =
            Multiple::new(vec![fr(2), fr(2)], Some(vec!["red".into(), "green".into()])).unwrap();
        let o = m.step(1.0, None).unwrap();
        assert!(!o.reinforced);
        assert_eq!(m.active_index(), 0);
    }

    #[test]
    fn multiple_with_ft_fires_while_active() {
        // FR(2) first, then FT(1.0). After the FR reinforces, FT becomes
        // active, anchors on its first step, and fires one interval later.
        let mut m = Multiple::new(
            vec![fr(2), ft(1.0)],
            Some(vec!["red".into(), "green".into()]),
        )
        .unwrap();
        respond(&mut m, 0.0);
        let o_rf = respond(&mut m, 1.0);
        assert!(o_rf.reinforced);
        // FT is now active. First step anchors; the step 1s later fires.
        let o_anchor = m.step(1.0, None).unwrap();
        assert!(!o_anchor.reinforced);
        assert_eq!(m.active_index(), 1);
        let o_ft = m.step(2.0, None).unwrap();
        assert!(o_ft.reinforced);
        let r = o_ft.reinforcer.as_ref().expect("reinforcer");
        assert_eq!(r.time, 2.0);
        // After FT fires, cycle wraps back to the FR component.
        assert_eq!(m.active_index(), 0);
        assert_eq!(m.current_stimulus(), "red");
    }

    #[test]
    fn multiple_non_active_component_is_not_stepped() {
        // Build a Multiple with FR(2) and an FT(1.0) in the inactive
        // slot. If Multiple were (incorrectly) stepping the inactive
        // FT, the FT's anchor would advance and it would fire on its
        // first tick after activation. We verify the opposite: the FT
        // anchors only *after* becoming active.
        let mut m =
            Multiple::new(vec![fr(3), ft(0.5)], Some(vec!["a".into(), "b".into()])).unwrap();
        // Many FR-directed responses; inactive FT must not advance.
        respond(&mut m, 1.0);
        respond(&mut m, 2.0);
        let o_rf = respond(&mut m, 3.0);
        assert!(o_rf.reinforced);
        // FT is now active. Its first step anchors at t (not earlier);
        // therefore the next step at t+0.4 must NOT yet reinforce,
        // proving the inactive FT didn't silently advance its clock
        // during the preceding FR-directed responses.
        let o_anchor = m.step(3.0, None).unwrap();
        assert!(!o_anchor.reinforced);
        let o_partial = m.step(3.4, None).unwrap();
        assert!(!o_partial.reinforced);
        // At t + 0.5 (full FT interval from anchor), it must fire.
        let o_fire = m.step(3.5, None).unwrap();
        assert!(o_fire.reinforced);
    }

    #[test]
    fn multiple_reset_returns_to_component_zero() {
        let mut m = Multiple::new(vec![fr(1), fr(1)], Some(vec!["a".into(), "b".into()])).unwrap();
        respond(&mut m, 1.0);
        assert_eq!(m.active_index(), 1);
        m.reset();
        assert_eq!(m.active_index(), 0);
        assert_eq!(m.current_stimulus(), "a");
    }

    #[test]
    fn multiple_reset_clears_last_now() {
        let mut m = Multiple::new(vec![fr(1), fr(1)], None).unwrap();
        m.step(5.0, None).unwrap();
        m.reset();
        let o = m.step(0.0, None).unwrap();
        assert!(!o.reinforced);
    }

    #[test]
    fn multiple_reset_resets_each_component() {
        let mut m = Multiple::new(vec![fr(3), fr(3)], Some(vec!["a".into(), "b".into()])).unwrap();
        respond(&mut m, 1.0);
        respond(&mut m, 2.0);
        m.reset();
        assert!(!respond(&mut m, 1.0).reinforced);
        assert!(!respond(&mut m, 2.0).reinforced);
        assert!(respond(&mut m, 3.0).reinforced);
    }

    #[test]
    fn multiple_non_monotonic_time_rejected() {
        let mut m = Multiple::new(vec![fr(1), fr(1)], None).unwrap();
        m.step(5.0, None).unwrap();
        let err = m.step(1.0, None).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    #[test]
    fn multiple_event_time_mismatch_rejected() {
        let mut m = Multiple::new(vec![fr(1), fr(1)], None).unwrap();
        let ev = ResponseEvent::new(2.0);
        let err = m.step(1.0, Some(&ev)).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    // ----- Chained ------------------------------------------------------

    #[test]
    fn chained_default_stimuli() {
        let c = Chained::new(vec![fr(1), fr(1)], None).unwrap();
        assert_eq!(c.current_stimulus(), "comp_0");
        assert_eq!(c.n_components(), 2);
        assert!(!c.is_terminal());
    }

    #[test]
    fn chained_non_terminal_reinforcement_is_transition() {
        // FR2 -> FR3. Completing FR2 must NOT produce a Reinforcer;
        // only the FR3 terminal does.
        let mut c =
            Chained::new(vec![fr(2), fr(3)], Some(vec!["red".into(), "green".into()])).unwrap();
        respond(&mut c, 1.0);
        let o_trans = respond(&mut c, 2.0);
        assert!(!o_trans.reinforced);
        assert!(o_trans.reinforcer.is_none());
        assert_eq!(meta_bool(&o_trans, "chain_transition"), Some(true));
        assert_eq!(meta_str(&o_trans, "current_component").unwrap(), "green");
        assert_eq!(c.active_index(), 1);
        assert!(c.is_terminal());
    }

    #[test]
    fn chained_terminal_produces_primary_reinforcer() {
        let mut c =
            Chained::new(vec![fr(2), fr(3)], Some(vec!["red".into(), "green".into()])).unwrap();
        respond(&mut c, 1.0);
        respond(&mut c, 2.0); // transition
        respond(&mut c, 3.0);
        respond(&mut c, 4.0);
        let o = respond(&mut c, 5.0);
        assert!(o.reinforced);
        let r = o.reinforcer.as_ref().expect("reinforcer");
        assert_eq!(r.time, 5.0);
        assert!(!o.meta.contains_key("chain_transition"));
        assert_eq!(c.active_index(), 0);
        assert_eq!(c.current_stimulus(), "red");
        assert_eq!(meta_str(&o, "current_component").unwrap(), "red");
    }

    #[test]
    fn chained_non_terminal_non_transition_step_carries_stimulus() {
        let mut c = Chained::new(vec![fr(3), fr(2)], Some(vec!["a".into(), "b".into()])).unwrap();
        let o = respond(&mut c, 1.0);
        assert!(!o.reinforced);
        assert_eq!(meta_str(&o, "current_component").unwrap(), "a");
        assert!(!o.meta.contains_key("chain_transition"));
    }

    #[test]
    fn chained_transition_flag_only_on_non_terminal() {
        let mut c = Chained::new(
            vec![fr(1), fr(1), fr(1)],
            Some(vec!["a".into(), "b".into(), "c".into()]),
        )
        .unwrap();
        let o0 = respond(&mut c, 1.0);
        assert!(!o0.reinforced);
        assert_eq!(meta_bool(&o0, "chain_transition"), Some(true));
        assert_eq!(meta_str(&o0, "current_component").unwrap(), "b");

        let o1 = respond(&mut c, 2.0);
        assert!(!o1.reinforced);
        assert_eq!(meta_bool(&o1, "chain_transition"), Some(true));
        assert_eq!(meta_str(&o1, "current_component").unwrap(), "c");

        let o2 = respond(&mut c, 3.0);
        assert!(o2.reinforced);
        assert!(!o2.meta.contains_key("chain_transition"));
        assert_eq!(c.active_index(), 0);
        assert_eq!(meta_str(&o2, "current_component").unwrap(), "a");
    }

    #[test]
    fn chained_cycles_back_after_terminal() {
        let mut c = Chained::new(vec![fr(1), fr(1)], Some(vec!["x".into(), "y".into()])).unwrap();
        respond(&mut c, 1.0); // x -> y
        let o = respond(&mut c, 2.0);
        assert!(o.reinforced);
        assert_eq!(c.active_index(), 0);
        let o2 = respond(&mut c, 3.0);
        assert!(!o2.reinforced);
        assert_eq!(meta_bool(&o2, "chain_transition"), Some(true));
        let o3 = respond(&mut c, 4.0);
        assert!(o3.reinforced);
    }

    #[test]
    fn chained_non_response_tick_does_not_transition() {
        let mut c = Chained::new(vec![fr(2), fr(2)], Some(vec!["a".into(), "b".into()])).unwrap();
        let o = c.step(1.0, None).unwrap();
        assert!(!o.reinforced);
        assert_eq!(meta_str(&o, "current_component").unwrap(), "a");
        assert!(!o.meta.contains_key("chain_transition"));
        assert_eq!(c.active_index(), 0);
    }

    #[test]
    fn chained_reset_returns_to_link_zero() {
        let mut c = Chained::new(vec![fr(1), fr(1)], Some(vec!["a".into(), "b".into()])).unwrap();
        respond(&mut c, 1.0);
        assert_eq!(c.active_index(), 1);
        c.reset();
        assert_eq!(c.active_index(), 0);
        assert_eq!(c.current_stimulus(), "a");
    }

    #[test]
    fn chained_reset_resets_components() {
        let mut c = Chained::new(vec![fr(3), fr(1)], Some(vec!["a".into(), "b".into()])).unwrap();
        respond(&mut c, 1.0);
        respond(&mut c, 2.0);
        c.reset();
        let o1 = respond(&mut c, 1.0);
        let o2 = respond(&mut c, 2.0);
        let o3 = respond(&mut c, 3.0);
        assert!(!o1.reinforced && !o1.meta.contains_key("chain_transition"));
        assert!(!o2.reinforced && !o2.meta.contains_key("chain_transition"));
        assert_eq!(meta_bool(&o3, "chain_transition"), Some(true));
    }

    #[test]
    fn chained_non_monotonic_time_rejected() {
        let mut c = Chained::new(vec![fr(1), fr(1)], None).unwrap();
        c.step(5.0, None).unwrap();
        let err = c.step(1.0, None).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    #[test]
    fn chained_event_time_mismatch_rejected() {
        let mut c = Chained::new(vec![fr(1), fr(1)], None).unwrap();
        let ev = ResponseEvent::new(2.0);
        let err = c.step(1.0, Some(&ev)).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    // ----- Tandem -------------------------------------------------------

    #[test]
    fn tandem_behaves_like_chained_without_stimuli() {
        let mut t = Tandem::new(vec![fr(2), fr(3)]).unwrap();
        assert_eq!(t.n_components(), 2);
        assert_eq!(t.active_index(), 0);
        respond(&mut t, 1.0);
        let o_trans = respond(&mut t, 2.0);
        assert!(!o_trans.reinforced);
        assert_eq!(meta_bool(&o_trans, "chain_transition"), Some(true));
        assert_eq!(meta_int(&o_trans, "current_component"), Some(1));
        assert_eq!(t.active_index(), 1);
        assert!(t.is_terminal());
    }

    #[test]
    fn tandem_terminal_primary_reinforcer() {
        let mut t = Tandem::new(vec![fr(1), fr(2)]).unwrap();
        respond(&mut t, 1.0); // transition
        respond(&mut t, 2.0);
        let o = respond(&mut t, 3.0);
        assert!(o.reinforced);
        let r = o.reinforcer.as_ref().expect("reinforcer");
        assert_eq!(r.time, 3.0);
        assert_eq!(t.active_index(), 0);
        assert_eq!(meta_int(&o, "current_component"), Some(0));
        assert!(!o.meta.contains_key("chain_transition"));
    }

    #[test]
    fn tandem_meta_component_is_int_on_non_reinforced_step() {
        let mut t = Tandem::new(vec![fr(3), fr(1)]).unwrap();
        let o = respond(&mut t, 1.0);
        assert!(!o.reinforced);
        assert_eq!(meta_int(&o, "current_component"), Some(0));
    }

    #[test]
    fn tandem_non_response_tick() {
        let mut t = Tandem::new(vec![fr(2), fr(2)]).unwrap();
        let o = t.step(1.0, None).unwrap();
        assert!(!o.reinforced);
        assert_eq!(meta_int(&o, "current_component"), Some(0));
        assert_eq!(t.active_index(), 0);
    }

    #[test]
    fn tandem_reset_returns_to_link_zero() {
        let mut t = Tandem::new(vec![fr(1), fr(1)]).unwrap();
        respond(&mut t, 1.0);
        assert_eq!(t.active_index(), 1);
        t.reset();
        assert_eq!(t.active_index(), 0);
    }

    #[test]
    fn tandem_reset_resets_components() {
        let mut t = Tandem::new(vec![fr(3), fr(1)]).unwrap();
        respond(&mut t, 1.0);
        respond(&mut t, 2.0);
        t.reset();
        let o1 = respond(&mut t, 1.0);
        let o2 = respond(&mut t, 2.0);
        let o3 = respond(&mut t, 3.0);
        assert!(!o1.reinforced && !o1.meta.contains_key("chain_transition"));
        assert!(!o2.reinforced && !o2.meta.contains_key("chain_transition"));
        assert_eq!(meta_bool(&o3, "chain_transition"), Some(true));
    }

    #[test]
    fn tandem_non_monotonic_time_rejected() {
        let mut t = Tandem::new(vec![fr(1), fr(1)]).unwrap();
        t.step(5.0, None).unwrap();
        let err = t.step(1.0, None).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    #[test]
    fn tandem_event_time_mismatch_rejected() {
        let mut t = Tandem::new(vec![fr(1), fr(1)]).unwrap();
        let ev = ResponseEvent::new(2.0);
        let err = t.step(1.0, Some(&ev)).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    // ----- Time-based link anchor -------------------------------------
    //
    // Time-based links count from their first step after activation. A
    // component's clock stops while it is inactive, so neither session
    // time nor time spent in other links counts toward its interval.

    fn fi(interval: f64) -> Box<dyn Schedule> {
        Box::new(crate::schedules::FI::new(interval).unwrap())
    }

    /// Respond once per second from t=0 to `until` and collect SR+ times.
    fn reinforcement_times(s: &mut dyn Schedule, until: u32) -> Vec<f64> {
        (0..=until)
            .map(f64::from)
            .filter(|&t| respond(s, t).reinforced)
            .collect()
    }

    #[test]
    fn chained_fi_terminal_counts_from_link_entry() {
        let mut c =
            Chained::new(vec![fr(5), fi(30.0)], Some(vec!["s0".into(), "s1".into()])).unwrap();
        // FR 5 completes at t=4; FI link first stepped at 5 -> SR+ at 35.
        // FR 5 again at 36..40; FI link first stepped at 41 -> SR+ at 71.
        assert_eq!(reinforcement_times(&mut c, 75), vec![35.0, 71.0]);
    }

    #[test]
    fn tandem_fi_terminal_counts_from_link_entry() {
        let mut t = Tandem::new(vec![fr(5), fi(30.0)]).unwrap();
        assert_eq!(reinforcement_times(&mut t, 75), vec![35.0, 71.0]);
    }

    #[test]
    fn chained_ft_terminal_counts_from_link_entry() {
        let mut c =
            Chained::new(vec![fr(5), ft(10.0)], Some(vec!["s0".into(), "s1".into()])).unwrap();
        let mut out = Vec::new();
        for i in 0..40 {
            let t = f64::from(i);
            // Respond only while link 0 is active, tick otherwise.
            let ev = ResponseEvent::new(t);
            let ev = if c.active_index() == 0 {
                Some(&ev)
            } else {
                None
            };
            if c.step(t, ev).unwrap().reinforced {
                out.push(t);
            }
        }
        // FT link first stepped at 5 -> SR+ at 15; FR 5 at 16..20;
        // FT link first stepped at 21 -> SR+ at 31.
        assert_eq!(out, vec![15.0, 31.0]);
    }

    #[test]
    fn multiple_fi_component_clock_pauses_while_inactive() {
        let mut m =
            Multiple::new(vec![fi(10.0), fr(20)], Some(vec!["a".into(), "b".into()])).unwrap();
        // FI from 0 -> SR+ at 10; FR 20 at 11..30; FI resumes at 31 with
        // 10 s already used -> SR+ at 41.
        assert_eq!(reinforcement_times(&mut m, 45), vec![10.0, 30.0, 41.0]);
    }

    #[test]
    fn chained_escape_link_delivers_onset_on_entry() {
        let mut c = Chained::new(
            vec![
                fr(1),
                Box::new(crate::schedules::Escape::new(5.0, 10.0, 1.0).unwrap()),
            ],
            Some(vec!["s0".into(), "s1".into()]),
        )
        .unwrap();
        respond(&mut c, 0.0);
        let o = c.step(1.0, None).unwrap();
        assert_eq!(meta_str(&o, "aversive_event"), Some("shock_onset"));
    }

    // ----- Config errors ------------------------------------------------

    #[test]
    fn multiple_requires_two_components() {
        let err = Multiple::new(vec![fr(1)], None).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn chained_requires_two_components() {
        let err = Chained::new(vec![fr(1)], None).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn tandem_requires_two_components() {
        let err = Tandem::new(vec![fr(1)]).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn multiple_empty_rejected() {
        let err = Multiple::new(vec![], None).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn multiple_stimuli_length_mismatch_rejected() {
        let err = Multiple::new(vec![fr(1), fr(1)], Some(vec!["a".into()])).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn chained_stimuli_length_mismatch_rejected() {
        let err = Chained::new(
            vec![fr(1), fr(1)],
            Some(vec!["a".into(), "b".into(), "c".into()]),
        )
        .unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn multiple_duplicate_stimuli_rejected() {
        let err =
            Multiple::new(vec![fr(1), fr(1)], Some(vec!["red".into(), "red".into()])).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn chained_duplicate_stimuli_rejected() {
        let err = Chained::new(vec![fr(1), fr(1)], Some(vec!["g".into(), "g".into()])).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }
}
