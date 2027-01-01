//! Sequence-family compound schedules: [`Multiple`], [`Chained`], and
//! [`Tandem`].
//!
//! All three schedules compose a list of component schedules and expose
//! the same [`Schedule`] trait as their primitive constituents. They
//! differ in *what happens when the active component reinforces*:
//!
//! * [`Multiple`] — components alternate. Each carries its own
//!   discriminative stimulus (S^D). By default, when the active component
//!   produces a reinforcer, the primary reinforcer is delivered and the
//!   next component in cyclic order becomes active; components can
//!   instead change every fixed time and follow each other at random.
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
//! reinforcer time back. A newly-activated component's clock resumes at
//! the transition (the time of the step on which the preceding component
//! completed or reinforced), at the time it had accumulated while active
//! (0 on its first activation). Interval schedules (FI, VI, RI) therefore
//! count from the transition, not from the next step after it, whether or
//! not the caller steps in between: "In tand FR 300 FI 5 a response is
//! reinforced after the lapse of 5 seconds, timed from the completion of
//! 300 responses" (Ferster & Skinner, 1957, ch. 2, def. H). Schedules that
//! start their own clock (FT, VT, RT, DRO) are told of the transition
//! ([`Schedule::activate`]) and count from it as well, on their first
//! activation as on later ones. The first component runs as a standalone
//! schedule does (from time 0, or from its first step for FT, VT, RT and
//! DRO), or from the reinforcer at which an enclosing compound restarts
//! it ([`Schedule::restart`], which sets every clock back to 0).
//!
//! # References
//!
//! Ferster, C. B., & Skinner, B. F. (1957). *Schedules of reinforcement*.
//! Appleton-Century-Crofts.
//!
//! Harper, D. N., & McLean, A. P. (1992). Resistance to change and the law
//! of effect. *Journal of the Experimental Analysis of Behavior*, 57(3),
//! 317-337. <https://doi.org/10.1901/jeab.1992.57-317>
//!
//! Igaki, T., & Sakagami, T. (2004). Resistance to change in goldfish.
//! *Behavioural Processes*, 66(2), 139-152.
//! <https://doi.org/10.1016/j.beproc.2004.01.009>
//!
//! Kelleher, R. T., & Gollub, L. R. (1962). A review of positive
//! conditioned reinforcement. *Journal of the Experimental Analysis of
//! Behavior*, 5(4 Suppl), 543-597.
//! <https://doi.org/10.1901/jeab.1962.5-s543>
//!
//! Lattal, K. A. (1972). Response-reinforcer independence and conventional
//! extinction after fixed-interval and variable-interval schedules. *Journal
//! of the Experimental Analysis of Behavior*, 18(1), 133-140.
//! <https://doi.org/10.1901/jeab.1972.18-133>
//!
//! Pinkston, J. W., & Foss, E. K. (2018). The role of response force on the
//! persistence and structure of behavior during extinction. *Journal of the
//! Experimental Analysis of Behavior*, 109(1), 194-209.
//! <https://doi.org/10.1002/jeab.306>
//!
//! Podlesnik, C. A., Jimenez-Gomez, C., Ward, R. D., & Shahan, T. A. (2006).
//! Resistance to change of responding maintained by unsignaled delays to
//! reinforcement: A response-bout analysis. *Journal of the Experimental
//! Analysis of Behavior*, 85(3), 329-347.
//! <https://doi.org/10.1901/jeab.2006.47-05>
//!
//! Reynolds, G. S. (1961). Behavioral contrast. *Journal of the
//! Experimental Analysis of Behavior*, 4(1), 57-71.
//! <https://doi.org/10.1901/jeab.1961.4-57>

#[allow(unused_imports)]
use crate::prelude::*;

use alloc::collections::{BTreeMap, BTreeSet};
use core::fmt;
use core::ops::Range;

use crate::constants::{MAX_TRIALS_PER_STEP, TIME_TOL};
use crate::errors::ContingencyError;
use crate::schedule::{Schedule, Wake};
use crate::schedules::component_order::ComponentOrder;
use crate::schedules::table::{
    as_any, early, schedule_by_table, At, Delay, Inside, Labels, Missed, Next, Note, Rule, Table,
    Takes,
};
use crate::types::{MetaValue, Outcome};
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
/// entered, its clock resumes at the transition time, at the local time
/// it had when it was last left (0 for a component that has never run).
/// The first component runs from time 0, as a standalone schedule does,
/// or from the last [`ComponentClocks::restart`].
#[derive(Debug, Clone)]
struct ComponentClocks {
    offsets: Vec<f64>,
    stopped: Vec<f64>,
    /// When the compound (or one around it) last delivered a reinforcer.
    last_reinforcer: Option<f64>,
}

impl ComponentClocks {
    fn new(n: usize) -> Self {
        Self {
            offsets: vec![0.0; n],
            stopped: vec![0.0; n],
            last_reinforcer: None,
        }
    }

    /// The time at `now` on the clock of the component at `index`.
    fn local(&self, index: usize, now: f64) -> f64 {
        now - self.offsets[index]
    }

    /// The time that `local` on the clock of the component at `index` is.
    fn global(&self, index: usize, local: f64) -> f64 {
        local + self.offsets[index]
    }

    /// Stop `leaving`'s clock at `now` and start `entering`'s clock at
    /// `now`, from the local time it had when it was last left, and tell
    /// the entered component. A component that follows itself stays in
    /// force, so it is not told.
    fn switch(&mut self, at: &mut At<'_>, leaving: usize, entering: usize, now: f64) {
        self.stopped[leaving] = self.local(leaving, now);
        at.say(leaving, Note::Leave(self.stopped[leaving]));
        self.offsets[entering] = now - self.stopped[entering];
        if entering != leaving {
            // A change that takes effect late can lie before the reinforcer.
            let since = self
                .last_reinforcer
                .filter(|&t| t <= now + TIME_TOL)
                .map(|t| (now - t).max(0.0));
            at.say(entering, Note::Activate(self.stopped[entering], since));
        }
    }

    /// The component at `index`, which is not active, starts its next cycle
    /// when it is entered.
    fn abandon(&mut self, at: &mut At<'_>, index: usize) {
        at.abandon(index);
        self.stopped[index] = 0.0;
    }

    /// `time` that these clocks leave out passes: the last reinforcer is
    /// longer ago.
    fn leave_out(&mut self, time: f64) {
        self.last_reinforcer = self.last_reinforcer.map(|t| t - time);
    }

    /// Tell the active component (at `index`) how long ago the last
    /// reinforcer is by now, if there was one.
    fn went_on(&self, at: &mut At<'_>, index: usize, now: f64) {
        if let Some(t) = self.last_reinforcer {
            let since = Some((now - t).max(0.0));
            at.say(index, Note::LastReinforcer(self.local(index, now), since));
        }
    }

    /// The component at `index` delivers a reinforcer of the compound at
    /// `now`.
    fn deliver(&mut self, at: &mut At<'_>, index: usize, now: f64) {
        self.last_reinforcer = Some(now);
        for i in (0..self.offsets.len()).filter(|&i| i != index) {
            at.say(i, Note::OtherReinforcer);
        }
    }

    /// Tell the active component (at `index`) that the compound came
    /// into force at `now`.
    fn activate(&mut self, at: &mut At<'_>, index: usize, now: f64, since: Option<f64>) {
        self.last_reinforcer = since.map(|since| now - since);
        at.say(index, Note::Activate(self.local(index, now), since));
    }

    /// The compound's last reinforcer came `since` before `now`. The
    /// active component is told now; the others when they are entered
    /// ([`Schedule::activate`]).
    fn last_reinforcer(&mut self, at: &mut At<'_>, index: usize, now: f64, since: Option<f64>) {
        self.last_reinforcer = since.map(|since| now - since);
        at.say(index, Note::LastReinforcer(self.local(index, now), since));
    }

    fn reset(&mut self) {
        *self = Self::new(self.offsets.len());
    }

    /// Start the next cycle of every component, on clocks set back to 0.
    /// The clock of the component at `first`, which comes into force, runs
    /// from the reinforcer at `now`. The caller has told the component that was
    /// in force that it is left.
    fn restart(&mut self, at: &mut At<'_>, first: usize, now: f64, times: u32) {
        at.restart_all(0.0, times);
        self.reset();
        self.offsets[first] = now;
        self.last_reinforcer = Some(now);
        at.say(first, Note::Activate(0.0, Some(0.0)));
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
/// to that component. By default, when the active component produces a
/// reinforcer, the primary reinforcer is delivered and the active index
/// advances (wrapping to 0 after the last component);
/// [`Multiple::with_component_duration`] changes components by time
/// instead and [`Multiple::with_random_order`] draws the next component
/// at random; [`Multiple::with_reinforcer_duration`] stops the clocks
/// while a reinforcer is presented. The returned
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
    table: Table,
}

/// The key of the component or link in [`Outcome::meta`].
const COMPONENT: &str = "current_component";

/// The rule of [`Multiple`] and [`Mixed`](super::Mixed): which component is
/// in force, and when it changes.
pub(crate) struct Alternation {
    /// The names of the components, if they have stimuli.
    stimuli: Option<Vec<String>>,
    active_index: usize,
    clocks: ComponentClocks,
    /// Change components by time instead of by reinforcement.
    component_duration: Option<f64>,
    /// When the first period began (time-based changes): time 0, or the
    /// last restart.
    period_origin: f64,
    /// Periods that have ended since `period_origin`.
    periods_ended: u64,
    order: ComponentOrder,
    /// Every component has been presented as often as the session asks.
    finished: bool,
    /// Stop every clock while a reinforcer is presented and during a
    /// blackout.
    presentation: Option<Presentation>,
    /// Keep a component whose time is over until the reinforcer of a
    /// delay in progress.
    finish_delay: bool,
    /// The delay that a component was kept for was over at this time.
    kept_until: Option<f64>,
    /// Cancel at the end of a presentation what was set up and not
    /// obtained.
    cancel_unobtained: bool,
}

impl fmt::Debug for Multiple {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("Multiple");
        out.field("stimuli", &self.rule().stimuli());
        self.rule().debug_fields(self.table.last_now(), &mut out);
        out.finish()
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
        Ok(Self {
            table: Alternation::table(components, Some(stimuli)),
        })
    }

    fn rule(&self) -> &Alternation {
        self.table.rule()
    }

    /// The active component index.
    pub fn active_index(&self) -> usize {
        self.rule().active_index
    }

    /// Total number of components.
    pub fn n_components(&self) -> usize {
        self.rule().n_components()
    }

    /// Stimulus label of the currently active component.
    pub fn current_stimulus(&self) -> &str {
        &self.rule().stimuli()[self.active_index()]
    }

    /// Change components every `duration` time units instead of after
    /// each reinforcement. Reinforcement no longer changes the
    /// component; each component stays in force for `duration` from the
    /// time it was entered, and the change takes effect at the end of
    /// that period even when no step falls on it. A step exactly at the
    /// end belongs to the next component. Periods are counted from time 0
    /// (or from the time an enclosing compound restarts the schedule), as
    /// the component clocks are: a first step at a later time finds the
    /// periods before it already ended.
    ///
    /// Reynolds (1961, p. 58) ran cycles of 3 min of the first component
    /// followed by 3 min of the second; Ferster and Skinner (1957) also
    /// report changes every 4 min "without respect to reinforcement".
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] unless `duration` is finite
    /// and positive.
    pub fn with_component_duration(mut self, duration: f64) -> Result<Self> {
        self.table
            .change(|rule: &mut Alternation| rule.set_component_duration(duration))?;
        Ok(self)
    }

    /// Choose each next component at random, with equal probability
    /// over all components, the one just left included (so the same
    /// component can follow itself). Without this the components follow
    /// in cyclic order. The first component is always component 0.
    ///
    /// Ferster and Skinner (1957) define the multiple schedule as
    /// "alternating usually at random", and report a key colour that
    /// "happened to remain the same" after reinforcement.
    ///
    /// `seed` pins the order; [`Schedule::reset`] replays it.
    pub fn with_random_order(mut self, seed: Option<u64>) -> Self {
        self.table
            .change(|rule: &mut Alternation| rule.set_random_order(seed));
        self
    }

    /// Present the same component at most `max` times in a row. A
    /// component that has reached the limit is left out of the next draw;
    /// the others keep equal probabilities. Podlesnik et al. (2006) drew a
    /// random sequence in which a component could not occur more than twice
    /// in a row.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `max` is 0 or the order is
    /// not random (call [`Multiple::with_random_order`] first).
    pub fn with_max_in_a_row(mut self, max: u32) -> Result<Self> {
        self.table
            .change(|rule: &mut Alternation| rule.set_max_in_a_row(max))?;
        Ok(self)
    }

    /// Present each component `presentations` times. After the last one no
    /// component is in force: nothing is reinforced, and `meta` has
    /// `finished` instead of `current_component`. Ending the session is up
    /// to the caller.
    ///
    /// In a random order the components, the first one included, are then
    /// drawn without replacement from a list that holds each of them
    /// `presentations` times, so each draw is in proportion to what is left
    /// in the list. With [`Multiple::with_max_in_a_row`] a component after
    /// which the rest of the list could not be presented within the limit
    /// is left out of the draw.
    ///
    /// The count starts again when an enclosing compound restarts the
    /// schedule.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `presentations` is 0.
    pub fn with_per_session(mut self, presentations: u32) -> Result<Self> {
        self.table
            .change(|rule: &mut Alternation| rule.set_per_session(presentations))?;
        Ok(self)
    }

    /// Keep a component whose time is over during a delay of reinforcement
    /// until the reinforcer is delivered. The next component's time starts
    /// there. Without this the component ends at once, and the rest of the
    /// delay runs when the component comes back.
    ///
    /// Podlesnik et al. (2006) held components "until after the hopper
    /// presentation". A delay of reinforcement is what
    /// [`Schedule::is_delaying`] tells: the response requirement has been
    /// met and the reinforcer comes without another response, as in the FT
    /// link of `tandem VI FT`. An interval that has run out waits for a
    /// response and does not keep the component. The time of a reinforcer
    /// itself is left out with [`Multiple::with_reinforcer_duration`].
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if a component is of a type
    /// that cannot tell ([`Schedule::tells_set_up`]).
    pub fn with_delay_finished(mut self) -> Result<Self> {
        let cannot_tell = self.table.cannot_tell();
        self.table
            .change(|rule: &mut Alternation| rule.set_finish_delay(cannot_tell))?;
        Ok(self)
    }

    /// Cancel at the end of a presentation a reinforcer that was set up and
    /// not obtained: an interval that ran out without a response, or a
    /// delay that was cut. The next interval starts with the next
    /// presentation of the component. An interval that has not run out goes
    /// on from where it was, as it does without this setting; without it,
    /// the reinforcer is held for the next presentation.
    ///
    /// Both are in use: Podlesnik et al. (2006) held the reinforcers,
    /// Lattal (1972) cancelled them at the end of the component.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if a component is of a type
    /// that cannot tell ([`Schedule::tells_set_up`]).
    pub fn with_unobtained_cancelled(mut self) -> Result<Self> {
        let cannot_tell = self.table.cannot_tell();
        self.table
            .change(|rule: &mut Alternation| rule.set_cancel_unobtained(cannot_tell))?;
        Ok(self)
    }

    /// Separate the components by a blackout of `duration`: it begins when
    /// a presentation ends (after the reinforcer, if that is left out with
    /// [`Multiple::with_reinforcer_duration`]) and delays the next one. A
    /// component that follows itself is separated from itself too. There is
    /// none before the first presentation and after the last one of
    /// [`Multiple::with_per_session`]. 0 is the same as no blackout.
    ///
    /// During the blackout no component is in force: a response is not
    /// passed on, every clock stands still, and `meta` has `blackout`
    /// instead of `current_component`. Pinkston and Foss (2018): "At the
    /// end of a component, the VI timer was stopped and a 10-s blackout was
    /// interposed between components."
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] unless `duration` is finite
    /// and not negative.
    pub fn with_blackout(mut self, duration: f64) -> Result<Self> {
        self.table
            .change(|rule: &mut Alternation| rule.set_blackout(duration))?;
        Ok(self)
    }

    /// Stop the clocks of the schedule for `duration` after each
    /// reinforcer it delivers: the periods of
    /// [`Multiple::with_component_duration`] and the clocks of the
    /// components. A component then lasts its duration without the time
    /// of its reinforcers, and the next interval of a component starts
    /// when the reinforcer is over. This needs no setting in the
    /// components, so it works for any of them. A component that has a
    /// reinforcer duration of its own ([`FI::with_timing`](super::FI::with_timing)) does not
    /// leave out the same reinforcer twice: it waits only for what its
    /// duration is longer. A response during the
    /// reinforcer is not passed on to the component.
    ///
    /// Do not use it when the caller already leaves the reinforcers out
    /// of the times it passes to [`Schedule::step`].
    ///
    /// Harper and McLean (1992): "Component and VI timing was suspended during
    /// reinforcement"; Igaki and Sakagami (2004) stopped both timers too.
    /// The setting also applies when components change after each
    /// reinforcement. When an enclosing compound restarts or enters this
    /// schedule after a reinforcer of its own, the clocks wait for the
    /// rest of the duration of the component in force.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] unless `duration` is finite
    /// and not negative.
    pub fn with_reinforcer_duration(self, duration: f64) -> Result<Self> {
        let n = self.n_components();
        self.with_reinforcer_durations(vec![duration; n])
    }

    /// [`Multiple::with_reinforcer_duration`] with one duration per
    /// component, as in Harper and McLean (1992), where the reinforcers of one
    /// component lasted 2 s and those of the other 6 s.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] unless there is one duration
    /// per component, each finite and not negative.
    pub fn with_reinforcer_durations(mut self, durations: Vec<f64>) -> Result<Self> {
        self.table
            .change(|rule: &mut Alternation| rule.set_reinforcer_durations(durations))?;
        Ok(self)
    }

    /// How long the clocks stop after a reinforcer of each component, if
    /// they do.
    pub fn reinforcer_durations(&self) -> Option<&[f64]> {
        self.rule().reinforcer_durations()
    }

    /// Time units each component stays in force, if components change
    /// by time.
    pub fn component_duration(&self) -> Option<f64> {
        self.rule().component_duration()
    }

    /// Whether the next component is chosen at random.
    pub fn is_random_order(&self) -> bool {
        self.rule().is_random_order()
    }

    /// How many times in a row a component can be presented, if limited.
    pub fn max_in_a_row(&self) -> Option<u32> {
        self.rule().max_in_a_row()
    }

    /// Presentations of each component, if limited.
    pub fn per_session(&self) -> Option<u32> {
        self.rule().per_session()
    }

    /// Whether every component has been presented
    /// [`Multiple::per_session`] times.
    pub fn is_finished(&self) -> bool {
        self.rule().is_finished()
    }

    /// Whether a component goes on until the reinforcer of a delay in
    /// progress.
    pub fn finishes_delay(&self) -> bool {
        self.rule().finishes_delay()
    }

    /// Whether a reinforcer that was not obtained is cancelled at the end
    /// of a presentation.
    pub fn cancels_unobtained(&self) -> bool {
        self.rule().cancels_unobtained()
    }

    /// How long the blackout between two components lasts, if there is one.
    pub fn blackout(&self) -> Option<f64> {
        self.rule().blackout()
    }
}

/// The clock of an [`Alternation`] that leaves out the time during which a
/// reinforcer is presented, and the blackouts between the components.
#[derive(Debug, Clone)]
struct Presentation {
    /// Whether the reinforcers are left out; otherwise `durations` are 0.
    reinforcers: bool,
    /// How long a reinforcer of each component lasts.
    durations: Vec<f64>,
    /// Reinforcers delivered by each component.
    delivered: Vec<u64>,
    /// Time left out besides the reinforcers counted in `delivered`.
    other: f64,
    /// How long a blackout lasts; 0 for none.
    blackout: f64,
    /// Blackouts that have begun.
    blackouts: u64,
    /// The component that delivered last, if no other schedule has since.
    last: Option<usize>,
    /// The last blackout: when it began, and the component before it.
    dark: Option<(f64, usize)>,
    /// When the reinforcer presented last, or the blackout after it, is
    /// over.
    until: f64,
}

impl Presentation {
    fn new(n: usize) -> Self {
        Self {
            reinforcers: false,
            delivered: vec![0; n],
            durations: vec![0.0; n],
            other: 0.0,
            blackout: 0.0,
            blackouts: 0,
            last: None,
            dark: None,
            until: f64::NEG_INFINITY,
        }
    }

    /// Time left out once the current reinforcer is over. Counted from
    /// the numbers of reinforcers so that rounding does not accumulate.
    fn left_out(&self) -> f64 {
        let counted: f64 = self
            .delivered
            .iter()
            .zip(&self.durations)
            .map(|(&n, d)| n as f64 * d)
            .sum();
        counted + self.blackouts as f64 * self.blackout + self.other
    }

    /// Whether a reinforcer is presented, or a blackout is in effect, at
    /// `now`.
    fn is_on(&self, now: f64) -> bool {
        now + TIME_TOL < self.until
    }

    /// The time of this clock at `now`. It stands still during a
    /// reinforcer.
    fn clock(&self, now: f64) -> f64 {
        now.max(self.until) - self.left_out()
    }

    /// The component at `index` delivers a reinforcer at `now`.
    fn deliver(&mut self, index: usize, now: f64) {
        self.last = Some(index);
        self.delivered[index] += 1;
        self.until = now + self.durations[index];
        self.dark = None;
    }

    /// How long the last reinforcer is presented. It is that of the component
    /// that delivered it, which need not be in force any more, or of the one
    /// at `active` if it came from outside.
    fn last_duration(&self, active: usize) -> f64 {
        self.durations[self.last.unwrap_or(active)]
    }

    /// A blackout follows the component at `index`, which ends at `clock`
    /// on this clock.
    fn darken(&mut self, index: usize, clock: f64) {
        let begins = clock + self.left_out();
        self.blackouts += 1;
        self.until = begins + self.blackout;
        self.dark = Some((begins, index));
    }

    /// Whether a blackout is in effect at `now`, given that
    /// [`Presentation::is_on`].
    fn is_dark(&self, now: f64) -> bool {
        self.dark
            .is_some_and(|(begins, _)| now + TIME_TOL >= begins)
    }

    /// What is left at `now` of a reinforcer, and of the blackout after it.
    fn left(&self, now: f64) -> (f64, f64) {
        if !self.is_on(now) {
            return (0.0, 0.0);
        }
        let dark_from = self.dark.map_or(self.until, |(begins, _)| begins.max(now));
        (dark_from - now, self.until - dark_from)
    }

    /// Stop this clock from `now` for a reinforcer of `rest` and then a
    /// blackout of `dark`, in place of what was left of both.
    fn hold(&mut self, now: f64, rest: f64, dark: f64) {
        let clock = self.clock(now);
        self.dark = self
            .dark
            .filter(|_| dark > 0.0)
            .map(|(_, before)| (now + rest, before));
        self.until = now + rest + dark;
        self.other += self.clock(now) - clock;
    }

    fn reset(&mut self) {
        *self = Self {
            reinforcers: self.reinforcers,
            durations: core::mem::take(&mut self.durations),
            blackout: self.blackout,
            ..Self::new(self.delivered.len())
        };
    }
}

impl Alternation {
    /// The caller checks the number of components.
    pub(crate) fn table(components: Vec<Box<dyn Schedule>>, stimuli: Option<Vec<String>>) -> Table {
        let n = components.len();
        let rule = Self {
            stimuli,
            active_index: 0,
            clocks: ComponentClocks::new(n),
            component_duration: None,
            period_origin: 0.0,
            periods_ended: 0,
            order: ComponentOrder::new(n),
            finished: false,
            presentation: None,
            finish_delay: false,
            kept_until: None,
            cancel_unobtained: false,
        };
        Table::new(rule, components.into_iter().map(Some).collect())
    }

    fn stimuli(&self) -> &[String] {
        self.stimuli.as_deref().unwrap_or_default()
    }

    pub(crate) fn active_index(&self) -> usize {
        self.active_index
    }

    pub(crate) fn n_components(&self) -> usize {
        self.clocks.offsets.len()
    }

    /// See [`Multiple::with_component_duration`].
    pub(crate) fn set_component_duration(&mut self, duration: f64) -> Result<()> {
        if !(duration.is_finite() && duration > 0.0) {
            return Err(ContingencyError::Config(format!(
                "component_duration must be finite and > 0, got {duration}"
            )));
        }
        self.component_duration = Some(duration);
        Ok(())
    }

    /// See [`Multiple::with_random_order`].
    pub(crate) fn set_random_order(&mut self, seed: Option<u64>) {
        self.order.set_random(seed);
        self.begin();
    }

    /// See [`Multiple::with_max_in_a_row`].
    pub(crate) fn set_max_in_a_row(&mut self, max: u32) -> Result<()> {
        self.order.set_max_in_a_row(max)?;
        self.begin();
        Ok(())
    }

    /// See [`Multiple::with_per_session`].
    pub(crate) fn set_per_session(&mut self, presentations: u32) -> Result<()> {
        self.order.set_per_session(presentations)?;
        self.begin();
        Ok(())
    }

    /// Settle the first component, once the order is known.
    fn begin(&mut self) {
        self.order.reset();
        self.active_index = self.order.begin();
    }

    /// See [`Multiple::with_delay_finished`].
    pub(crate) fn set_finish_delay(&mut self, cannot_tell: Option<usize>) -> Result<()> {
        check_tells_set_up("at_end \"finish\"", cannot_tell)?;
        self.finish_delay = true;
        Ok(())
    }

    /// See [`Multiple::with_unobtained_cancelled`].
    pub(crate) fn set_cancel_unobtained(&mut self, cannot_tell: Option<usize>) -> Result<()> {
        check_tells_set_up("unobtained \"cancel\"", cannot_tell)?;
        self.cancel_unobtained = true;
        Ok(())
    }

    /// See [`Multiple::with_reinforcer_durations`].
    pub(crate) fn set_reinforcer_durations(&mut self, durations: Vec<f64>) -> Result<()> {
        if durations.len() != self.n_components() {
            return Err(ContingencyError::Config(format!(
                "reinforcer_duration has {} values for {} components",
                durations.len(),
                self.n_components()
            )));
        }
        if let Some(bad) = durations.iter().find(|d| !(d.is_finite() && **d >= 0.0)) {
            return Err(ContingencyError::Config(format!(
                "reinforcer_duration must be finite and >= 0, got {bad}"
            )));
        }
        let presentation = self.presentation_mut();
        presentation.reinforcers = true;
        presentation.durations = durations;
        Ok(())
    }

    /// See [`Multiple::with_blackout`].
    pub(crate) fn set_blackout(&mut self, duration: f64) -> Result<()> {
        if !(duration.is_finite() && duration >= 0.0) {
            return Err(ContingencyError::Config(format!(
                "blackout must be finite and >= 0, got {duration}"
            )));
        }
        if duration > 0.0 {
            self.presentation_mut().blackout = duration;
        }
        Ok(())
    }

    fn presentation_mut(&mut self) -> &mut Presentation {
        let n = self.n_components();
        self.presentation
            .get_or_insert_with(|| Presentation::new(n))
    }

    pub(crate) fn blackout(&self) -> Option<f64> {
        let blackout = self.presentation.as_ref()?.blackout;
        (blackout > 0.0).then_some(blackout)
    }

    pub(crate) fn component_duration(&self) -> Option<f64> {
        self.component_duration
    }

    pub(crate) fn is_random_order(&self) -> bool {
        self.order.is_random()
    }

    pub(crate) fn max_in_a_row(&self) -> Option<u32> {
        self.order.max_in_a_row()
    }

    pub(crate) fn per_session(&self) -> Option<u32> {
        self.order.per_session()
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished
    }

    pub(crate) fn finishes_delay(&self) -> bool {
        self.finish_delay
    }

    pub(crate) fn cancels_unobtained(&self) -> bool {
        self.cancel_unobtained
    }

    pub(crate) fn reinforcer_durations(&self) -> Option<&[f64]> {
        self.presentation
            .as_ref()
            .filter(|p| p.reinforcers)
            .map(|p| p.durations.as_slice())
    }

    pub(crate) fn debug_fields(&self, last_now: Option<f64>, out: &mut fmt::DebugStruct<'_, '_>) {
        out.field("n_components", &self.n_components())
            .field("active_index", &self.active_index)
            .field("last_now", &last_now)
            .field("component_duration", &self.component_duration)
            .field("random_order", &self.is_random_order())
            .field("max_in_a_row", &self.max_in_a_row())
            .field("per_session", &self.per_session())
            .field("finish_delay", &self.finish_delay)
            .field("cancel_unobtained", &self.cancel_unobtained)
            .field("reinforcer_durations", &self.reinforcer_durations())
            .field("blackout", &self.blackout());
    }

    /// The time without the reinforcers, if they are left out.
    fn clock(&self, now: f64) -> f64 {
        self.presentation.as_ref().map_or(now, |p| p.clock(now))
    }

    /// The presentation of the active component ends at `now`, on the
    /// clock without the reinforcers.
    fn end_presentation(&mut self, at: &mut At<'_>, now: f64) {
        let index = self.active_index;
        if self.cancel_unobtained {
            at.say(index, Note::CancelSetUp(self.clocks.local(index, now)));
        }
        let Some(next) = self.order.next(index) else {
            self.finished = true;
            return;
        };
        if let Some(blackout) = self.blackout() {
            self.presentation_mut().darken(index, now);
            self.clocks.leave_out(blackout);
            if next == index {
                // It stays in force, and the reinforcer went on in the
                // blackout.
                self.clocks.went_on(at, index, now);
            }
        }
        self.clocks.switch(at, index, next, now);
        self.active_index = next;
    }

    /// If a period has ended by `now`, make the first one that has take
    /// effect, at its own end time. The ends are `period_origin + k *
    /// duration`, computed afresh each time so that rounding does not
    /// accumulate.
    fn change_by_time(&mut self, at: &mut At<'_>, now: f64) -> bool {
        let Some(duration) = self.component_duration else {
            return false;
        };
        let end = if let Some(end) = self.kept_until.take() {
            self.period_origin = end;
            self.periods_ended = 0;
            end
        } else {
            if !self.is_over(now) || self.waits_for_reinforcer(at) {
                return false;
            }
            self.periods_ended += 1;
            self.period_origin + self.periods_ended as f64 * duration
        };
        self.end_presentation(at, end);
        true
    }

    /// What holds instead of a component at `now`: the presentation of a
    /// reinforcer, a blackout, or the end of the session.
    fn stopped(&self, now: f64) -> Option<(Option<usize>, Outcome)> {
        let say = |key: &str| {
            let mut out = Outcome::empty();
            out.meta.insert(key.to_string(), MetaValue::Bool(true));
            (None, out)
        };
        match self.presentation.as_ref().filter(|p| p.is_on(now)) {
            Some(p) if p.is_dark(now) => Some(say("blackout")),
            // The next component may be the active one already.
            Some(p) => {
                let index = p.dark.map_or(self.active_index, |(_, before)| before);
                Some((Some(index), Outcome::empty()))
            }
            None => self.finished.then(|| say("finished")),
        }
    }

    /// Whether the component in force goes on after its time is over.
    fn waits_for_reinforcer(&self, at: &At<'_>) -> bool {
        self.finish_delay && at.is_delaying(self.active_index)
    }

    /// Whether the time of the component in force is over at `now`.
    fn is_over(&self, now: f64) -> bool {
        self.component_duration.is_some_and(|duration| {
            now + TIME_TOL >= self.period_origin + (self.periods_ended + 1) as f64 * duration
        })
    }

    fn name(&self, index: usize) -> MetaValue {
        match &self.stimuli {
            Some(stimuli) => MetaValue::Str(stimuli[index].clone()),
            None => MetaValue::Int(index as i64),
        }
    }

    /// Up to the step of the component in force.
    fn begin_step(&mut self, at: &mut At<'_>) -> Result<Next> {
        let now = at.now;
        if now == f64::INFINITY && self.component_duration.is_some() {
            return Err(ContingencyError::State(
                "components that change by time need a finite now".to_string(),
            ));
        }
        // Each change can begin a blackout, which moves the later ones.
        self.check_passed(at)?;
        let clock = loop {
            if let Some((index, mut out)) = self.stopped(now) {
                if let Some(index) = index {
                    out = out.with_meta(COMPONENT, self.name(index));
                }
                return Ok(at.answer(out));
            }
            let clock = self.clock(now);
            if !self.change_by_time(at, clock) {
                break clock;
            }
            at.tell()?;
        };
        let index = self.active_index;
        Ok(Next::Ask(
            index,
            self.clocks.local(index, clock),
            at.response,
        ))
    }

    /// The component in force said `inner`.
    fn end_step(&mut self, mut inner: Outcome, at: &mut At<'_>) -> Result<Outcome> {
        let now = at.now;
        let clock = self.clock(now);
        let index = self.active_index;
        if let Some(r) = inner.reinforcer.as_mut() {
            r.time = now;
        }
        if inner.reinforced {
            // Primary reinforcement; unless components change by time,
            // the next component is in force from the next step.
            let mut presented = 0.0;
            if let Some(p) = self.presentation.as_mut() {
                p.deliver(index, now);
                presented = p.durations[index];
            }
            // The next component starts when the reinforcer is over.
            self.clocks.deliver(at, index, clock - presented);
            if presented > 0.0 {
                // A component with a reinforcer duration of its own does not
                // leave out the same reinforcer again.
                self.clocks
                    .last_reinforcer(at, index, clock, Some(presented));
            }
            if self.component_duration.is_none() {
                self.end_presentation(at, clock);
            }
            at.tell()?;
        } else {
            inner.reinforcer = None;
        }
        if self.is_over(clock) && !self.waits_for_reinforcer(at) {
            // The component was kept for a delay, which is over now. It
            // stays in force while the reinforcer is presented. There is
            // none if a changeover delay holds it for a response.
            self.kept_until = Some(clock);
        }
        Ok(inner.with_meta(COMPONENT, self.name(index)))
    }

    fn state_of(&self) -> BTreeMap<String, MetaValue> {
        let mut state = BTreeMap::new();
        state.insert(
            "active_index".to_string(),
            MetaValue::Int(self.active_index as i64),
        );
        // How components change, so a caller can tell that this engine
        // honours the settings (an older one ignores them).
        state.insert(
            "random_order".to_string(),
            MetaValue::Bool(self.is_random_order()),
        );
        if let Some(max) = self.max_in_a_row() {
            state.insert("max_in_a_row".to_string(), MetaValue::Int(max.into()));
        }
        if let Some(presentations) = self.per_session() {
            state.insert(
                "per_session".to_string(),
                MetaValue::Int(presentations.into()),
            );
            state.insert("finished".to_string(), MetaValue::Bool(self.finished));
        }
        if self.finish_delay {
            state.insert("at_end".to_string(), MetaValue::Str("finish".to_string()));
        }
        if self.cancel_unobtained {
            state.insert(
                "unobtained".to_string(),
                MetaValue::Str("cancel".to_string()),
            );
        }
        if let Some(duration) = self.component_duration {
            state.insert("component_duration".to_string(), MetaValue::Float(duration));
        }
        if let Some(durations) = self.reinforcer_durations() {
            state.insert(
                "reinforcer_duration".to_string(),
                MetaValue::FloatList(durations.to_vec()),
            );
        }
        if let Some(blackout) = self.blackout() {
            state.insert("blackout".to_string(), MetaValue::Float(blackout));
        }
        state
    }

    /// An error when more components would be passed by `now` than a step
    /// may pass.
    fn check_passed(&self, at: &At<'_>) -> Result<()> {
        let now = at.now;
        let Some(duration) = self.component_duration else {
            return Ok(());
        };
        let began = self
            .kept_until
            .unwrap_or(self.period_origin + self.periods_ended as f64 * duration);
        let too_many = (self.clock(now) - began) / duration > MAX_TRIALS_PER_STEP as f64;
        if too_many && !self.finished && !self.waits_for_reinforcer(at) {
            return Err(ContingencyError::State(format!(
                "a step to {now} passes more than {MAX_TRIALS_PER_STEP} components"
            )));
        }
        Ok(())
    }

    /// The time at `now` of the clock of the components, or the end of the
    /// period in progress if that is earlier.
    fn clock_in_force(&self, now: f64) -> f64 {
        let clock = self.clock(now);
        self.component_duration.map_or(clock, |duration| {
            clock.min(self.period_origin + (self.periods_ended + 1) as f64 * duration)
        })
    }

    /// The last reinforcer came `since` before `now`: wait for what is left
    /// of it. Returns `now` and `since` for the components.
    fn wait(&mut self, now: f64, since: Option<f64>) -> (f64, Option<f64>) {
        let index = self.active_index;
        let mut since = since;
        if let Some(p) = self.presentation.as_mut() {
            let rest = since.map_or(0.0, |since| (p.last_duration(index) - since).max(0.0));
            // A blackout that was interrupted goes on.
            let (_, dark) = p.left(now);
            p.hold(now, rest, dark);
            since = since.map(|since| since + rest + dark);
        }
        (self.clock(now), since)
    }
}

fn check_tells_set_up(setting: &str, cannot_tell: Option<usize>) -> Result<()> {
    match cannot_tell {
        None => Ok(()),
        Some(i) => Err(ContingencyError::Config(format!(
            "{setting}: component {i} is of a type that cannot tell whether a \
             reinforcer is set up"
        ))),
    }
}

impl Rule for Alternation {
    fn step(&mut self, _place: usize, said: Option<Outcome>, at: &mut At<'_>) -> Result<Next> {
        // Whether a component is delaying is asked below.
        at.tell_waiting()?;
        match said {
            None => self.begin_step(at),
            Some(inner) => self.end_step(inner, at).map(|out| at.answer(out)),
        }
    }

    fn told(&mut self, note: Note, at: &mut At<'_>) {
        let active = self.active_index;
        match note {
            Note::Reset => {
                self.begin();
                self.finished = false;
                self.kept_until = None;
                self.period_origin = 0.0;
                self.periods_ended = 0;
                if let Some(p) = self.presentation.as_mut() {
                    p.reset();
                }
                self.clocks.reset();
                at.say_to_all(note);
            }
            // The random order, if any, goes on from where it was: a restart
            // starts the next cycle, not the same sequence again. The
            // presentations of `per_session` are counted from the restart.
            Note::Restart { now, times, .. } => {
                let left_at = self.clock_in_force(now);
                at.say(active, Note::Leave(self.clocks.local(active, left_at)));
                self.active_index = self.order.begin();
                self.finished = false;
                self.kept_until = None;
                if let Some(p) = self.presentation.as_mut() {
                    // A reinforcer this schedule has just delivered goes on.
                    // There is no blackout before the first component.
                    let rest = match p.left(now) {
                        (rest, _) if rest > 0.0 => rest,
                        _ => p.durations[self.active_index],
                    };
                    p.hold(now, rest, 0.0);
                }
                let clock = self.clock(now);
                self.period_origin = clock;
                self.periods_ended = 0;
                self.clocks.restart(at, self.active_index, clock, times);
            }
            Note::Activate(now, since) => {
                let (clock, since) = self.wait(now, since);
                self.clocks.activate(at, active, clock, since);
            }
            Note::LastReinforcer(now, since) => {
                let (clock, since) = self.wait(now, since);
                self.clocks.last_reinforcer(at, active, clock, since);
            }
            Note::Leave(now) => {
                let clock = self.clock(now);
                at.say(active, Note::Leave(self.clocks.local(active, clock)));
            }
            // The components do not change meanwhile.
            Note::PassOver(now) => {
                let clock = self.clock_in_force(now);
                at.say(active, Note::PassOver(self.clocks.local(active, clock)));
            }
            Note::OtherReinforcer => {
                if let Some(p) = self.presentation.as_mut() {
                    p.last = None;
                }
                at.say_to_all(note);
            }
            Note::StartOver => at.say_to_all(note),
            Note::CancelSetUp(_) => {}
        }
    }

    /// Where this schedule comes back into force or leaves it, make the next
    /// change take effect that was due before. An enclosing schedule left it
    /// there, and nobody may have stepped it since the last of them.
    ///
    /// A period that ends exactly then had not ended when the schedule
    /// was left. It ends at the next step. If there are too many, the next
    /// step says so.
    fn catch_up(&mut self, note: Note, at: &mut At<'_>) -> bool {
        let (Note::Leave(now) | Note::Activate(now, _)) = note else {
            return false;
        };
        self.stopped(now).is_none() && self.change_by_time(at, self.clock(now) - 2.0 * TIME_TOL)
    }

    fn asks_inside(&self, _note: Note) -> bool {
        self.finish_delay
    }

    fn keeps_reinforcer(&self) -> bool {
        self.presentation.is_some()
    }

    /// Each restart begins the order anew.
    fn counts_restarts(&self) -> bool {
        true
    }

    fn wake(&self, now: f64, inside: &Inside<'_>) -> Wake {
        if let Some(p) = self.presentation.as_ref().filter(|p| p.is_on(now)) {
            let dark = p.dark.filter(|_| !p.is_dark(now));
            let change = dark.map_or(p.until, |(begins, _)| begins.min(p.until));
            return Wake {
                time: early(change),
                after: u64::MAX,
            };
        }
        if self.finished {
            return Wake::NEVER;
        }
        if self.kept_until.is_some() || self.is_over(self.clock(now)) {
            return Wake::EVERY;
        }
        let wake = inside.wake(self.active_index);
        let mut time = self.clocks.global(self.active_index, wake.time);
        if let Some(duration) = self.component_duration {
            time = time.min(self.period_origin + (self.periods_ended + 1) as f64 * duration);
        }
        let left_out = self.presentation.as_ref().map_or(0.0, |p| p.left_out());
        Wake {
            time: early(time + left_out),
            ..wake
        }
    }

    fn takes(&self, inside: &Inside<'_>) -> Takes {
        inside.takes(self.active_index)
    }

    fn missed(&mut self, place: usize, missed: Missed) -> Option<Missed> {
        if place != self.active_index || self.stopped(missed.last).is_some() {
            return None;
        }
        let clock = self.clock(missed.last);
        Some(missed.at(self.clocks.local(place, clock)))
    }

    fn quiet(
        &self,
        now: f64,
        _operandum: Option<&str>,
        labels: &mut Labels,
    ) -> Option<(usize, f64)> {
        let Some((index, out)) = self.stopped(now) else {
            let index = self.active_index;
            labels.add(COMPONENT, || self.name(index));
            return Some((index, self.clocks.local(index, self.clock(now))));
        };
        if let Some(index) = index {
            labels.add(COMPONENT, || self.name(index));
        }
        labels.add_all(out.meta);
        None
    }

    fn state(&self) -> BTreeMap<String, MetaValue> {
        self.state_of()
    }

    as_any!();
}

schedule_by_table!(Multiple);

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
    table: Table,
}

impl fmt::Debug for Chained {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Chained")
            .field("n_components", &self.n_components())
            .field("stimuli", &self.rule().stimuli)
            .field("active_index", &self.active_index())
            .field("last_now", &self.table.last_now())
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
        Ok(Self {
            table: Links::table(components, stimuli),
        })
    }

    fn rule(&self) -> &Links {
        self.table.rule()
    }

    /// The active link index.
    pub fn active_index(&self) -> usize {
        self.rule().active_index
    }

    /// Total number of links.
    pub fn n_components(&self) -> usize {
        self.rule().clocks.offsets.len()
    }

    /// Stimulus label of the currently active link.
    pub fn current_stimulus(&self) -> &str {
        &self.rule().stimuli[self.active_index()]
    }

    /// Whether the currently active link is the terminal link.
    pub fn is_terminal(&self) -> bool {
        self.active_index() + 1 == self.n_components()
    }
}

schedule_by_table!(Chained);

/// The rule of [`Chained`] and [`Tandem`]. The places are the links.
struct Links {
    /// The names of the links; none in a [`Tandem`].
    stimuli: Vec<String>,
    active_index: usize,
    clocks: ComponentClocks,
}

impl Links {
    fn table(components: Vec<Box<dyn Schedule>>, stimuli: Vec<String>) -> Table {
        let rule = Self {
            stimuli,
            active_index: 0,
            clocks: ComponentClocks::new(components.len()),
        };
        Table::new(rule, components.into_iter().map(Some).collect())
    }

    /// Make `index` the active link, stopping the clock of the link that is
    /// left at `now`.
    fn enter(&mut self, at: &mut At<'_>, index: usize, now: f64) {
        self.clocks.switch(at, self.active_index, index, now);
        self.active_index = index;
    }

    /// The active link.
    fn name(&self) -> MetaValue {
        match self.stimuli.get(self.active_index) {
            Some(stimulus) => MetaValue::Str(stimulus.clone()),
            None => MetaValue::Int(self.active_index as i64),
        }
    }
}

impl Rule for Links {
    fn step(&mut self, _place: usize, said: Option<Outcome>, at: &mut At<'_>) -> Result<Next> {
        let (now, active) = (at.now, self.active_index);
        let Some(mut inner) = said else {
            let local = self.clocks.local(active, now);
            return Ok(Next::Ask(active, local, at.response));
        };
        if !inner.reinforced {
            inner.reinforcer = None;
        } else if active + 1 == at.len() {
            // Primary reinforcement; cycle back to link 0.
            if let Some(r) = inner.reinforcer.as_mut() {
                r.time = now;
            }
            self.clocks.deliver(at, active, now);
            self.enter(at, 0, now);
        } else {
            // Non-terminal completion: conditioned reinforcement =
            // transition to next link; no primary reinforcer.
            self.enter(at, active + 1, now);
            inner.reinforced = false;
            inner.reinforcer = None;
            inner = inner.with_meta("chain_transition", MetaValue::Bool(true));
        }
        at.tell()?;
        Ok(at.answer(inner.with_meta(COMPONENT, self.name())))
    }

    fn asks_inside(&self, note: Note) -> bool {
        matches!(note, Note::CancelSetUp(_))
    }

    fn told(&mut self, note: Note, at: &mut At<'_>) {
        let active = self.active_index;
        match note {
            Note::Reset => {
                self.active_index = 0;
                self.clocks.reset();
                at.say_to_all(note);
            }
            Note::Restart { now, times, .. } => {
                at.say(active, Note::Leave(self.clocks.local(active, now)));
                self.active_index = 0;
                self.clocks.restart(at, 0, now, times);
            }
            Note::Activate(now, since) => self.clocks.activate(at, active, now, since),
            Note::LastReinforcer(now, since) => {
                self.clocks.last_reinforcer(at, active, now, since);
            }
            Note::Leave(now) => at.say(active, Note::Leave(self.clocks.local(active, now))),
            Note::PassOver(now) => at.say(active, Note::PassOver(self.clocks.local(active, now))),
            Note::OtherReinforcer | Note::StartOver => at.say_to_all(note),
            // The delay in progress is cancelled, and the chain goes back to
            // its first link; or the last interval before the delay is.
            Note::CancelSetUp(now) => {
                let n = at.len();
                let free = |from: usize| (from..n).all(|i| at.needs_no_response(i));
                let delaying =
                    (active > 0 && free(active)) || (active + 1 == n && at.is_delaying(active));
                if delaying {
                    self.enter(at, 0, now);
                    self.clocks.abandon(at, active);
                } else if free(active + 1) {
                    at.say(active, Note::CancelSetUp(self.clocks.local(active, now)));
                }
            }
        }
    }

    fn wake(&self, _now: f64, inside: &Inside<'_>) -> Wake {
        let wake = inside.wake(self.active_index);
        Wake {
            time: early(self.clocks.global(self.active_index, wake.time)),
            ..wake
        }
    }

    fn takes(&self, inside: &Inside<'_>) -> Takes {
        inside.takes(self.active_index)
    }

    fn missed(&mut self, place: usize, missed: Missed) -> Option<Missed> {
        let local = self.clocks.local(place, missed.last);
        (place == self.active_index).then(|| missed.at(local))
    }

    fn quiet(
        &self,
        now: f64,
        _operandum: Option<&str>,
        labels: &mut Labels,
    ) -> Option<(usize, f64)> {
        labels.add(COMPONENT, || self.name());
        let active = self.active_index;
        Some((active, self.clocks.local(active, now)))
    }

    /// The links from the active one on are a delay of reinforcement when they
    /// need no response and the links before them have been completed.
    fn delay(&self, inside: &Inside<'_>) -> Delay {
        let rest = self.active_index..inside.len();
        if self.active_index > 0 && rest.clone().all(|i| inside.needs_no_response(i)) {
            Delay::Yes
        } else if rest.len() == 1 {
            Delay::Inside(rest)
        } else {
            Delay::No
        }
    }

    fn needs_no_response(&self, inside: &Inside<'_>) -> bool {
        (0..inside.len()).all(|i| inside.needs_no_response(i))
    }

    fn tells_set_up(&self) -> Option<Range<usize>> {
        Some(0..self.clocks.offsets.len())
    }

    fn state(&self) -> BTreeMap<String, MetaValue> {
        let mut state = BTreeMap::new();
        state.insert(
            "active_index".to_string(),
            MetaValue::Int(self.active_index as i64),
        );
        state
    }

    as_any!();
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
    table: Table,
}

impl fmt::Debug for Tandem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tandem")
            .field("n_components", &self.n_components())
            .field("active_index", &self.active_index())
            .field("last_now", &self.table.last_now())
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
        Ok(Self {
            table: Links::table(components, Vec::new()),
        })
    }

    fn rule(&self) -> &Links {
        self.table.rule()
    }

    /// The active link index.
    pub fn active_index(&self) -> usize {
        self.rule().active_index
    }

    /// Total number of links.
    pub fn n_components(&self) -> usize {
        self.rule().clocks.offsets.len()
    }

    /// Whether the currently active link is the terminal link.
    pub fn is_terminal(&self) -> bool {
        self.active_index() + 1 == self.n_components()
    }
}

schedule_by_table!(Tandem);

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedules::{FR, FT};
    use crate::types::ResponseEvent;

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

    // ----- Multiple: alternation by time and at random -----------------

    fn vi(mean: f64, seed: u64) -> Box<dyn Schedule> {
        Box::new(crate::schedules::VI::new(mean, 12, Some(seed)).unwrap())
    }

    fn tick(s: &mut dyn Schedule, now: f64) -> Outcome {
        s.step(now, None).expect("step should succeed")
    }

    /// Reynolds (1961, p. 58): a session of 30 cycles, each 3 min of the
    /// first component followed by 3 min of the second, both VI 3 min.
    /// The component changes with time, not with reinforcement.
    #[test]
    fn multiple_vi3_vi3_alternates_every_180_s() {
        let mut m = Multiple::new(
            vec![vi(180.0, 7), vi(180.0, 11)],
            Some(vec!["red".into(), "green".into()]),
        )
        .unwrap()
        .with_component_duration(180.0)
        .unwrap();
        let mut reinforced = [0_u32; 2];
        for i in 0..(30 * 360) {
            let now = f64::from(i);
            let o = respond(&mut m, now);
            let k = ((i / 180) % 2) as usize;
            let want = ["red", "green"][k];
            assert_eq!(meta_str(&o, "current_component"), Some(want), "t = {now}");
            if o.reinforced {
                reinforced[k] += 1;
            }
        }
        // Both components reinforced many times without ending a period.
        assert!(reinforced.iter().all(|&r| r >= 10), "{reinforced:?}");
    }

    #[test]
    fn multiple_timed_reinforcement_does_not_change_component() {
        let mut m = Multiple::new(vec![fr(1), fr(1)], None)
            .unwrap()
            .with_component_duration(10.0)
            .unwrap();
        for i in 1..10 {
            let o = respond(&mut m, f64::from(i));
            assert!(o.reinforced);
            assert_eq!(meta_str(&o, "current_component"), Some("comp_0"));
        }
        let o = respond(&mut m, 10.0);
        assert!(o.reinforced);
        assert_eq!(meta_str(&o, "current_component"), Some("comp_1"));
    }

    /// The component changes at the end of its period, not at the next
    /// step: the leaving component's clock stops at the boundary.
    #[test]
    fn multiple_timed_change_happens_at_the_boundary_not_the_next_step() {
        use crate::schedules::FI;
        let mut m = Multiple::new(vec![Box::new(FI::new(15.0).unwrap()), fr(1000)], None)
            .unwrap()
            .with_component_duration(10.0)
            .unwrap();
        respond(&mut m, 0.0);
        // Steps at 0 and 21 only: boundaries 10 (-> comp_1) and 20
        // (-> comp_0) both pass; FI has run 10 s + 1 s = 11 s.
        let o = respond(&mut m, 21.0);
        assert_eq!(meta_str(&o, "current_component"), Some("comp_0"));
        assert!(!o.reinforced);
        assert!(!tick(&mut m, 24.9).reinforced);
        // 10 s (0-10) + 5 s (20-25) = 15 s on the FI clock.
        assert!(respond(&mut m, 25.0).reinforced);
    }

    /// Periods end at `k * duration` from the start, without rounding
    /// drift over a long session.
    #[test]
    fn multiple_timed_periods_do_not_drift() {
        let mut m = Multiple::new(vec![fr(1), fr(1)], None)
            .unwrap()
            .with_component_duration(0.1)
            .unwrap();
        let k = 30_001_u32;
        let o = tick(&mut m, f64::from(k) * 0.1);
        let want = if k % 2 == 0 { "comp_0" } else { "comp_1" };
        assert_eq!(meta_str(&o, "current_component"), Some(want));
    }

    /// An enclosing compound's restart starts a new cycle: the periods
    /// count from the restart and the random order goes on, not again.
    #[test]
    fn multiple_restart_counts_periods_from_it_and_continues_the_order() {
        let make = || {
            Multiple::new(vec![fr(1), fr(1), fr(1)], None)
                .unwrap()
                .with_component_duration(10.0)
                .unwrap()
                .with_random_order(Some(2))
        };
        let names = |m: &mut Multiple, from: f64| -> Vec<String> {
            (0..40)
                .map(|p| {
                    let o = tick(m, from + f64::from(p) * 10.0 + 5.0);
                    meta_str(&o, "current_component").unwrap().to_string()
                })
                .collect()
        };
        let mut m = make();
        let first = names(&mut m, 0.0);
        m.restart(1000.0, true);
        // Periods restart at 1000: 1000-1010 is component 0 again.
        let o = tick(&mut m, 1005.0);
        assert_eq!(meta_str(&o, "current_component"), Some("comp_0"));
        let mut again = make();
        assert_eq!(names(&mut again, 0.0), first);
        assert_ne!(names(&mut m, 1000.0)[1..], first[1..]);
    }

    #[test]
    fn multiple_component_duration_must_be_positive_and_finite() {
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let r = Multiple::new(vec![fr(1), fr(1)], None)
                .unwrap()
                .with_component_duration(bad);
            assert!(r.is_err(), "duration {bad} accepted");
        }
    }

    fn random_sequence(seed: u64, n: usize) -> Vec<String> {
        let mut m = Multiple::new(vec![fr(1), fr(1), fr(1)], None)
            .unwrap()
            .with_random_order(Some(seed));
        (0..n)
            .map(|i| {
                let o = respond(&mut m, (i + 1) as f64);
                assert!(o.reinforced);
                meta_str(&o, "current_component").unwrap().to_string()
            })
            .collect()
    }

    /// Ferster & Skinner (1957): components change "at random" after
    /// reinforcement, and the same key colour can come again.
    #[test]
    fn multiple_random_order_can_repeat_a_component_and_uses_all() {
        let seq = random_sequence(3, 300);
        assert!(seq.windows(2).any(|w| w[0] == w[1]), "no repeat");
        for name in ["comp_0", "comp_1", "comp_2"] {
            let k = seq.iter().filter(|s| *s == name).count();
            assert!(k > 60, "{name}: {k} of 300");
        }
        assert_eq!(seq, random_sequence(3, 300));
        assert_ne!(seq, random_sequence(4, 300));
    }

    #[test]
    fn multiple_random_order_reset_replays_the_sequence() {
        let mut m = Multiple::new(vec![fr(1), fr(1), fr(1)], None)
            .unwrap()
            .with_random_order(Some(5));
        let first: Vec<i64> = (1..=40)
            .map(|i| {
                respond(&mut m, f64::from(i));
                m.active_index() as i64
            })
            .collect();
        m.reset();
        let second: Vec<i64> = (1..=40)
            .map(|i| {
                respond(&mut m, f64::from(i));
                m.active_index() as i64
            })
            .collect();
        assert_eq!(first, second);
        assert!(first.windows(2).any(|w| w[0] == w[1]));
    }

    /// Ferster & Skinner (1957): "Changes occurred every 4 minutes
    /// without respect to reinforcement", in random order.
    #[test]
    fn multiple_timed_and_random_changes_only_at_period_ends() {
        let mut m = Multiple::new(vec![fr(1), fr(1)], None)
            .unwrap()
            .with_component_duration(240.0)
            .unwrap()
            .with_random_order(Some(9));
        let mut per_period: Vec<Vec<String>> = vec![Vec::new(); 20];
        for i in 0..(240 * 20) {
            let o = respond(&mut m, f64::from(i));
            per_period[(i / 240) as usize]
                .push(meta_str(&o, "current_component").unwrap().to_string());
        }
        let firsts: Vec<&String> = per_period
            .iter()
            .map(|p| {
                assert!(p.iter().all(|s| s == &p[0]), "changed inside a period");
                &p[0]
            })
            .collect();
        assert!(firsts.windows(2).any(|w| w[0] == w[1]), "no repeat");
        assert!(firsts.windows(2).any(|w| w[0] != w[1]), "no change");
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
        // FR(2) first, then FT(1.0). After the FR reinforces at 1.0, FT
        // becomes active; the tick at 1.0 anchors its own clock, so it
        // fires at 2.0.
        let mut m = Multiple::new(
            vec![fr(2), ft(1.0)],
            Some(vec!["red".into(), "green".into()]),
        )
        .unwrap();
        respond(&mut m, 0.0);
        let o_rf = respond(&mut m, 1.0);
        assert!(o_rf.reinforced);
        // FT is now active from 1.0; the step 1s later fires.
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
        // FT is now active; the tick at t anchors its own clock (not
        // earlier); therefore the next step at t+0.4 must NOT yet reinforce,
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
    // Time-based links count from the transition into the link (the
    // completion of the preceding link or the preceding reinforcer). A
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
        // FR 5 completes at t=4 and the FI link starts there -> SR+ at 34.
        // FR 5 again at 35..39; FI link starts at 39 -> SR+ at 69.
        assert_eq!(reinforcement_times(&mut c, 75), vec![34.0, 69.0]);
    }

    #[test]
    fn tandem_fi_terminal_counts_from_link_entry() {
        let mut t = Tandem::new(vec![fr(5), fi(30.0)]).unwrap();
        assert_eq!(reinforcement_times(&mut t, 75), vec![34.0, 69.0]);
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
        // FR 5 completes at 4 and the FT link starts there -> SR+ at 14.
        // FR 5 again at 15..19; the FT link starts at 19 -> SR+ at 29.
        assert_eq!(out, vec![14.0, 29.0]);
    }

    /// Step a response at each time in `times` and collect SR+ times.
    fn reinforced_at(s: &mut dyn Schedule, times: &[f64]) -> Vec<f64> {
        times
            .iter()
            .copied()
            .filter(|&t| respond(s, t).reinforced)
            .collect()
    }

    // Ferster & Skinner (1957, ch. 2, def. H): "In tand FR 300 FI 5 a response is
    // reinforced after the lapse of 5 seconds, timed from the completion
    // of 300 responses." FR 3 completes at 2 s, so FI 5 elapses at 7 s
    // and the response at 7.5 s is reinforced, even when no step falls
    // between the completion and the next response.
    #[test]
    fn tandem_fi_link_is_timed_from_the_completion_of_the_ratio() {
        let mut t = Tandem::new(vec![fr(3), fi(5.0)]).unwrap();
        let times = [0.0, 1.0, 2.0, 3.0, 6.0, 7.5, 8.5];
        assert_eq!(reinforced_at(&mut t, &times), vec![7.5]);
    }

    #[test]
    fn chained_fi_link_is_timed_from_the_completion_of_the_ratio() {
        let mut c = Chained::new(vec![fr(3), fi(5.0)], None).unwrap();
        let times = [0.0, 1.0, 2.0, 3.0, 6.0, 7.5, 8.5];
        assert_eq!(reinforced_at(&mut c, &times), vec![7.5]);
    }

    #[test]
    fn multiple_fi_component_is_timed_from_the_component_change() {
        // FR 3 at 0, 1, 2 -> SR+ at 2 and the FI 4 component starts at 2.
        let mut m = Multiple::new(vec![fr(3), fi(4.0)], None).unwrap();
        let times = [0.0, 1.0, 2.0, 3.0, 5.5, 6.5];
        assert_eq!(reinforced_at(&mut m, &times), vec![2.0, 6.5]);
    }

    #[test]
    fn multiple_fi_component_clock_pauses_while_inactive() {
        let mut m =
            Multiple::new(vec![fi(10.0), fr(20)], Some(vec!["a".into(), "b".into()])).unwrap();
        // FI from 0 -> SR+ at 10; FR 20 at 11..30; FI resumes at the
        // reinforcer at 30 with 10 s already used -> SR+ at 40.
        assert_eq!(reinforcement_times(&mut m, 45), vec![10.0, 30.0, 40.0]);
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
