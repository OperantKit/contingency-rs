//! Concurrent compound schedule with Changeover Delay (COD) and
//! Fixed-Ratio Changeover (FRCO).
//!
//! A concurrent schedule presents two or more component schedules on
//! distinct *operanda* (keys, levers, buttons). Each component is a
//! standalone [`Schedule`]; responses on operandum `k` are routed to
//! `components[k]`. The composite returns the [`Outcome`] produced by
//! the component that received the event, subject to changeover gating.
//!
//! # Changeover Delay (COD)
//!
//! When the subject switches from operandum A to operandum B, no
//! response on B is reinforced for `cod` time units after the switch.
//! This discourages rapid alternation and superstitious changeover
//! responding. The timer resets on every subsequent changeover: "since
//! the last changeover".
//!
//! A reinforcer that B's component sets up during the COD is *held*,
//! not lost: it is delivered by the first response on B after the COD
//! ends, and B's component does not start its next interval (or ratio)
//! until that delivery. This is the procedure of Herrnstein (1961):
//! "no response was reinforced within 1.5 seconds of a changeover",
//! with the programmed reinforcer kept until collected. Under a limited
//! hold it is kept only until the hold elapses (see [`Concurrent`]).
//!
//! If no changeover has yet occurred (e.g. the very first response of
//! a session), COD is not active. This implements the standard
//! "since-last-changeover" semantics of Catania (1963): each fresh
//! switch re-anchors the COD clock.
//!
//! # Fixed-Ratio Changeover (FRCO)
//!
//! With `frco > 0`, a switch is not counted as a changeover until the
//! subject has emitted `frco` *consecutive* responses on the new
//! operandum. The COD timer arms only on the `frco`-th such response
//! (and at that response's timestamp). Responses `1..frco-1` are not
//! reinforced and do not reach the component: they do not count toward
//! its ratio, and a reinforcer it has set up waits. The `frco`-th
//! response reaches the component and can be reinforced, so `frco = 1`
//! is the same as no requirement, as an FR 1 changeover is the same as
//! a COD of zero (Pliskoff & Fetterman, 1981, p. 25). A response on any
//! other operandum breaks the run: with three or more operanda, the
//! responses on one new operandum do not count toward a switch to
//! another. A punisher of the operandum receives every response on it.
//!
//! The published procedure has one main key and a separate changeover
//! key. The ratio is responded on the changeover key, the schedules stop
//! during it, and the first response on the main key after it can be
//! reinforced (Dreyfus et al., 1993; Pliskoff & Fetterman, 1981). It does
//! not say how to count with one operandum per schedule. Two things are
//! choices of this implementation: the ratio is counted on the new
//! operandum and includes the response that can be reinforced, and the
//! clocks of the components go on during the ratio.
//!
//! # Reinforcers that fall on the same step
//!
//! The components run independently, so several of them can produce a
//! reinforcer on one step, while an [`Outcome`] carries one. None is
//! lost: the response's own reinforcer or punisher takes the step, and
//! the reinforcers the other components produced on their time ticks
//! are delivered one per step on the following steps, oldest first.
//!
//! # Choice analytics NOT in scope
//!
//! This schedule handles only reinforcement *gating*. Choice
//! allocation, exclusive-choice detection, and other analytics live
//! in `session-analyzer` and consume the event log, not the schedule
//! itself.
//!
//! # References
//!
//! Catania, A. C. (1963). Concurrent performances: Reinforcement
//! interaction and response independence. *Journal of the Experimental
//! Analysis of Behavior*, 6(2), 253-263.
//! <https://doi.org/10.1901/jeab.1963.6-253>
//!
//! Dreyfus, L. R., DePorto-Callan, D., & Pesillo, S. A. (1993).
//! Changeover contingencies and choice on concurrent schedules. *Animal
//! Learning & Behavior*, 21(3), 203-213.
//! <https://doi.org/10.3758/BF03197983>
//!
//! Herrnstein, R. J. (1961). Relative and absolute strength of
//! response as a function of frequency of reinforcement. *Journal of
//! the Experimental Analysis of Behavior*, 4(3), 267-272.
//! <https://doi.org/10.1901/jeab.1961.4-267>
//!
//! Pliskoff, S. S., & Fetterman, J. G. (1981). Undermatching and
//! overmatching: The fixed-ratio changeover requirement. *Journal of the
//! Experimental Analysis of Behavior*, 36(1), 21-27.
//! <https://doi.org/10.1901/jeab.1981.36-21>

#[allow(unused_imports)]
use crate::prelude::*;

use alloc::collections::VecDeque;
use core::ops::Range;

use crate::schedules::own_reinforcers::OwnReinforcers;
use crate::{
    constants::TIME_TOL,
    errors::ContingencyError,
    schedule::{Schedule, Wake},
    schedules::table::{
        as_any, schedule_by_table, At, Counted, Delay, Inside, Labels, Missed, Next, Note, Rule,
        Table, Takes,
    },
    types::{MetaValue, Outcome, Reinforcer},
    Result,
};

/// Punishment of changeover responses in a [`Concurrent`].
///
/// A punishment schedule here receives a response only when that
/// response confirms a changeover (the same test that arms COD; with
/// FRCO it is the FRCO-th consecutive response on the new operandum).
/// Every other step, including responses that do not change over, is a
/// time tick for it.
pub enum ChangeoverPunish {
    /// One schedule shared by every changeover direction: with `FR 2`,
    /// every second changeover overall is punished, whatever its
    /// direction.
    All(Box<dyn Schedule>),
    /// One schedule per `(from, to)` direction; directions without an
    /// entry are not punished.
    Directional(IndexMap<(String, String), Box<dyn Schedule>>),
}

/// Concurrent schedule with changeover gating (COD + FRCO).
///
/// Construct with an ordered map of component schedules keyed by
/// operandum identifier. Responses bearing `operandum == k` are
/// routed to `components[k]`; all other components are advanced with
/// `None` so that time-based components (FT, VT, RT) can still tick.
///
/// # Priority of the returned outcome
///
/// 1. Event-side reinforcement (not COD-gated), a punisher, or the net
///    of the two.
/// 2. The oldest undelivered tick-side reinforcement (never COD-gated);
///    those of one step are in insertion order.
/// 3. Event-side un-reinforced outcome, preserving its `meta`.
/// 4. Empty outcome.
///
/// # Reinforcers that fall on the same step
///
/// A step delivers at most one reinforcer. A tick-side reinforcer that
/// does not get its step is kept and delivered by the next step without
/// an event-side reinforcer or a punisher, with the time of that step.
/// The component that produced it does not wait: its next cycle has
/// already started. Stepping again with the same `now` and no event
/// delivers the next one without advancing the clock. `reset` and
/// `restart` discard what is still undelivered.
///
/// # Whose reinforcer
///
/// A reinforced outcome has `meta["operandum"]`, the key of the component
/// that produced the reinforcer. It is not always the operandum of the last
/// response: a component can be completed by time.
///
/// # Holding reinforcers under COD
///
/// While COD is active on the responded operandum, a reinforcer that
/// the response would produce is held and the step returns an
/// un-reinforced outcome carrying `meta["cod_suppressed"] = true` and
/// `meta["operandum"]`. The first response on that operandum after the
/// COD collects the held reinforcer. If a tick-side reinforcer is
/// delivered on that step, it is returned instead, with
/// `meta["cod_suppressed"] = true` and its own operandum. How it is held
/// depends on the component:
///
/// - FR, VR, RR, FI, VI, RI ([`Schedule::probe_response`] returns
///   `Some`): the response is first tried on a clone. If the clone
///   would reinforce, the real component receives only a time tick, so
///   the reinforcer stays set up and its next interval or ratio does
///   not start until delivery. A response that would not reinforce is
///   applied as usual, so it counts toward a ratio.
/// - [`crate::schedules::LimitedHold`] is held the same way, but only
///   until its hold elapses: the window keeps running during the COD.
///   If it closes first, the reinforcer is withdrawn and the next
///   interval starts, as when no response is made; if the COD ends
///   first, the first response in what is left of the window collects
///   the reinforcer. (A `LimitedHold` over a user-defined schedule that
///   offers no probe is held like any other component.)
/// - Any other component (time-based, differential, nested compound):
///   the response is applied as usual, so the component sees every
///   response, and the reinforcer it produces is kept by `Concurrent`
///   until delivery. The component's own next cycle starts at once.
///
/// A reinforcer is presented from its delivery on. A component with a
/// `reinforcer_duration` leaves out no time for one that is held.
///
/// Rationale: a time-based component that fires on a step must not
/// be silently dropped just because another operandum also saw a
/// response on the same step. Preferring the event-side outcome when
/// both reinforce matches the single-outcome API; when the event side
/// does not reinforce, tick-side reinforcement is surfaced rather
/// than consumed.
pub struct Concurrent {
    table: Table,
}

/// The rule of a [`Concurrent`]. Places: the components, the punishers of
/// `punish`, the changeover punishers.
struct Choice {
    /// The operanda, with their numbers in the table.
    keys: IndexMap<String, Counted>,
    cod: f64,
    frco: u32,
    cod_directional: Option<IndexMap<(String, String), f64>>,
    /// For each punisher of `punish`: the component whose responses it takes.
    punish: Vec<usize>,
    punish_changeover: Changeovers,
    /// The component whose operandum the responses are on.
    last: Option<usize>,
    switch_time: Option<f64>,
    active_cod: f64,
    /// The component of the FRCO run in progress.
    new: Option<usize>,
    consecutive_new_count: u32,
    /// Reinforcers held by the compound (components without a
    /// [`Schedule::probe_response`]), per component, oldest first.
    pending: Vec<VecDeque<Reinforcer>>,
    /// Reinforced tick-side outcomes not delivered yet, oldest first.
    deferred: VecDeque<Outcome>,
    /// The last reinforcers of the components, by their index.
    own: OwnReinforcers,
    /// The components that produced a reinforcer on the current step.
    produced: Vec<usize>,
    turn: Turn,
}

/// Which changeovers each changeover punisher takes.
enum Changeovers {
    None,
    /// The one punisher takes all of them.
    All,
    /// `(from, to)` of each.
    Directional(Vec<(String, String)>),
}

/// The step in progress.
#[derive(Default)]
struct Turn {
    /// The place of the schedule that answers next.
    asked: usize,
    /// The component whose operandum the response is on.
    hit: Option<usize>,
    /// The response is one of the FRCO run before the last: its component
    /// does not receive it.
    counting: bool,
    /// The COD holds back the reinforcers of this response.
    gated: bool,
    /// It did.
    held: bool,
    /// What the component at `hit` said.
    outcome: Outcome,
    /// The component switched from, when the response confirms a changeover.
    changeover_from: Option<usize>,
    punishers: Vec<Reinforcer>,
    changeover_punished: bool,
}

impl Turn {
    fn begin(&mut self) {
        self.asked = 0;
        self.hit = None;
        self.counting = false;
        self.gated = false;
        self.held = false;
        self.changeover_from = None;
        self.changeover_punished = false;
        self.punishers.clear();
        // It is left over only from a step that ended in an error.
        if self.outcome.reinforced || !self.outcome.meta.is_empty() {
            self.outcome = Outcome::empty();
        }
    }
}

impl core::fmt::Debug for Concurrent {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let rule: &Choice = self.table.rule();
        let key = |i: usize| rule.keys.get_index(i).map(|(key, _)| key);
        let punish: Vec<_> = rule.punish.iter().map(|&i| key(i)).collect();
        let changeovers = match &rule.punish_changeover {
            Changeovers::None => None,
            Changeovers::All => Some(vec![("*".to_string(), "*".to_string())]),
            Changeovers::Directional(directions) => Some(directions.clone()),
        };
        f.debug_struct("Concurrent")
            .field("components", &rule.keys.keys().collect::<Vec<_>>())
            .field("cod", &rule.cod)
            .field("frco", &rule.frco)
            .field(
                "cod_directional",
                &rule
                    .cod_directional
                    .as_ref()
                    .map(|m| m.keys().collect::<Vec<_>>()),
            )
            .field("punish", &punish)
            .field("punish_changeover", &changeovers)
            .field("last_operandum", &rule.last.and_then(key))
            .field("switch_time", &rule.switch_time)
            .field("active_cod", &rule.active_cod)
            .field("new_operandum", &rule.new.and_then(key))
            .field("consecutive_new_count", &rule.consecutive_new_count)
            .field("last_now", &self.table.last_now())
            .field("pending", &rule.pending)
            .field("deferred", &rule.deferred)
            .finish()
    }
}

impl Concurrent {
    /// Construct a concurrent schedule.
    ///
    /// # Parameters
    ///
    /// * `components` — ordered map of operandum key → component
    ///   schedule. Must contain at least two entries. Insertion order
    ///   is preserved for tick-side priority.
    /// * `cod` — Changeover Delay in the caller's time units. After a
    ///   changeover, no response on the new operandum is reinforced for
    ///   `cod` time units; a reinforcer set up meanwhile is held until
    ///   the first response after the COD (under a limited hold, only
    ///   until the hold elapses). `0.0` disables COD. Must be
    ///   `>= 0` and finite.
    /// * `frco` — fixed-ratio changeover: number of consecutive responses on
    ///   a new operandum required for the switch to count as a
    ///   changeover. Those before the last of them are not reinforced and
    ///   do not reach the component. `0` and `1` treat every switch as
    ///   immediate.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `components.len() < 2`
    /// or `cod` is negative / non-finite.
    pub fn new(
        components: IndexMap<String, Box<dyn Schedule>>,
        cod: f64,
        frco: u32,
    ) -> Result<Self> {
        Self::with_extensions(components, cod, frco, None, None)
    }

    /// Extended constructor accepting optional directional COD and
    /// per-operandum punishment schedules.
    ///
    /// * `cod_directional` — per-`(from, to)` override for the base
    ///   `cod`. Keys must be `(from, to)` string pairs; self-
    ///   transitions (`(a, a)`) are rejected. Empty maps are treated
    ///   as `None`.
    /// * `punish` — per-operandum punishment schedule. Keys must be
    ///   operanda present in `components`. Each punisher is stepped
    ///   on every `step` call so its internal clock stays aligned;
    ///   only the event-matched operandum's punisher receives the
    ///   event. When a punisher fires, its reinforcement surfaces as
    ///   a negative-magnitude `SR-` outcome (or a net-magnitude
    ///   compound when the base component also fires).
    pub fn with_extensions(
        components: IndexMap<String, Box<dyn Schedule>>,
        cod: f64,
        frco: u32,
        cod_directional: Option<IndexMap<(String, String), f64>>,
        punish: Option<IndexMap<String, Box<dyn Schedule>>>,
    ) -> Result<Self> {
        if components.len() < 2 {
            return Err(ContingencyError::Config(format!(
                "Concurrent requires >= 2 components, got {}",
                components.len()
            )));
        }
        if !cod.is_finite() || cod < 0.0 {
            return Err(ContingencyError::Config(format!(
                "Concurrent requires cod >= 0 and finite, got {cod}"
            )));
        }

        // Validate cod_directional.
        let cod_directional = match cod_directional {
            Some(map) if map.is_empty() => None,
            Some(map) => {
                for (key, value) in map.iter() {
                    let (from_op, to_op) = key;
                    if from_op == to_op {
                        return Err(ContingencyError::Config(format!(
                            "Concurrent cod_directional rejects self-transition ({from_op:?}, {to_op:?})"
                        )));
                    }
                    if !value.is_finite() || *value < 0.0 {
                        return Err(ContingencyError::Config(format!(
                            "Concurrent cod_directional values must be >= 0 and finite, got {value} for ({from_op:?}, {to_op:?})"
                        )));
                    }
                }
                Some(map)
            }
            None => None,
        };

        // Validate punish.
        let punish = match punish {
            Some(map) if map.is_empty() => None,
            Some(map) => {
                for key in map.keys() {
                    if !components.contains_key(key) {
                        let mut known: Vec<&str> = components.keys().map(|s| s.as_str()).collect();
                        known.sort_unstable();
                        return Err(ContingencyError::Config(format!(
                            "Concurrent punish references unknown operandum {key:?}; known operanda: {known:?}"
                        )));
                    }
                }
                Some(map)
            }
            None => None,
        };

        let n = components.len();
        let mut inside = Vec::with_capacity(n);
        let mut keys = IndexMap::default();
        for (key, component) in components {
            keys.insert(key, Counted::UNKNOWN);
            inside.push(Some(component));
        }
        let mut takes = Vec::new();
        for (key, punisher) in punish.into_iter().flatten() {
            takes.extend(keys.get_index_of(&key));
            inside.push(Some(punisher));
        }
        let rule = Choice {
            keys,
            cod,
            frco,
            cod_directional,
            punish: takes,
            punish_changeover: Changeovers::None,
            last: None,
            switch_time: None,
            active_cod: cod,
            new: None,
            consecutive_new_count: 0,
            pending: vec![VecDeque::new(); n],
            deferred: VecDeque::new(),
            own: OwnReinforcers::new(n),
            produced: Vec::new(),
            turn: Turn::default(),
        };
        Ok(Self {
            table: Table::new(rule, inside),
        })
    }

    /// Add punishment of changeover responses.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if a directional key names
    /// an operandum not in `components` or a self-transition. An empty
    /// directional map is treated as no changeover punishment.
    pub fn with_changeover_punishment(mut self, punish: ChangeoverPunish) -> Result<Self> {
        if let ChangeoverPunish::Directional(map) = &punish {
            for (from_op, to_op) in map.keys() {
                if from_op == to_op {
                    return Err(ContingencyError::Config(format!(
                        "Concurrent changeover punishment rejects self-transition ({from_op:?}, {to_op:?})"
                    )));
                }
                for op in [from_op, to_op] {
                    if !self.rule().keys.contains_key(op) {
                        let mut known: Vec<&str> =
                            self.rule().keys.keys().map(|s| s.as_str()).collect();
                        known.sort_unstable();
                        return Err(ContingencyError::Config(format!(
                            "Concurrent changeover punishment references unknown operandum {op:?}; known operanda: {known:?}"
                        )));
                    }
                }
            }
        }
        let (changeovers, punishers) = match punish {
            ChangeoverPunish::All(punisher) => (Changeovers::All, vec![punisher]),
            ChangeoverPunish::Directional(map) if map.is_empty() => (Changeovers::None, vec![]),
            ChangeoverPunish::Directional(map) => {
                let (directions, punishers) = map.into_iter().unzip();
                (Changeovers::Directional(directions), punishers)
            }
        };
        let before = self.rule().keys.len() + self.rule().punish.len();
        self.table.append(before, punishers);
        self.table
            .change(|rule: &mut Choice| rule.punish_changeover = changeovers);
        Ok(self)
    }

    fn rule(&self) -> &Choice {
        self.table.rule()
    }

    /// The configured changeover delay.
    pub fn cod(&self) -> f64 {
        self.rule().cod
    }

    /// The configured fixed-ratio changeover.
    pub fn frco(&self) -> u32 {
        self.rule().frco
    }

    /// The set of component keys in insertion order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.rule().keys.keys().map(|s| s.as_str())
    }
}

schedule_by_table!(Concurrent);

impl Choice {
    /// Take what the schedule in `place` said.
    fn take(&mut self, place: usize, mut out: Outcome) {
        let n = self.keys.len();
        let turn = &mut self.turn;
        if place >= n {
            // Every punisher that fires on this response adds its magnitude.
            let punisher = place - n;
            let (takes, changeover) = match self.punish.get(punisher) {
                Some(&component) => (turn.hit == Some(component), false),
                None => (self.takes_changeover(punisher - self.punish.len()), true),
            };
            if takes && out.reinforced {
                self.turn.punishers.extend(out.reinforcer);
                self.turn.changeover_punished |= changeover;
            }
            return;
        }
        if turn.hit != Some(place) || turn.counting {
            if out.reinforced {
                // A component that is itself a `Concurrent` has named an
                // operandum of its own.
                self.deferred.push_back(self.produced_on(out, place));
                self.produced.push(place);
            }
            return;
        }
        if out.reinforced && !turn.held {
            self.produced.push(place);
            if turn.gated {
                self.pending[place].extend(out.reinforcer.take());
                turn.held = true;
            }
        }
        if !turn.held && (out.reinforced || !out.meta.is_empty()) {
            turn.outcome = out;
        }
    }

    /// Whether the response of this step goes to the changeover punisher
    /// at `index`.
    fn takes_changeover(&self, index: usize) -> bool {
        let (Some(from), Some(hit)) = (self.turn.changeover_from, self.turn.hit) else {
            return false;
        };
        match &self.punish_changeover {
            Changeovers::None => false,
            Changeovers::All => true,
            Changeovers::Directional(directions) => {
                let (from_op, to_op) = &directions[index];
                self.is_on(from, from_op) && self.is_on(hit, to_op)
            }
        }
    }

    /// `outcome` with the operandum whose component produced its reinforcer.
    fn produced_on(&self, outcome: Outcome, component: usize) -> Outcome {
        outcome.with_meta("operandum", self.key(component))
    }

    fn key(&self, component: usize) -> MetaValue {
        let key = self.keys.get_index(component).map(|(key, _)| key.clone());
        MetaValue::Str(key.unwrap_or_default())
    }

    /// Deliver the oldest reinforcer held on the operandum of `component`,
    /// for an ungated response. If the component
    /// reinforced on this response too, that reinforcer joins the back
    /// of the queue, so each response delivers at most one reinforcer.
    fn deliver_pending(&mut self, component: usize, now: f64, outcome: Outcome) -> Outcome {
        let queue = &mut self.pending[component];
        if queue.is_empty() {
            return outcome;
        }
        queue.extend(outcome.reinforcer);
        match queue.pop_front() {
            Some(held) => Outcome::reinforced(Reinforcer { time: now, ..held }),
            None => Outcome::empty(),
        }
    }

    fn is_on(&self, component: usize, operandum: &str) -> bool {
        let key = self.keys.get_index(component);
        key.is_some_and(|(key, _)| key == operandum)
    }

    /// The COD of a changeover between two components: that of the direction
    /// if it has one of its own, otherwise the base.
    fn resolve_cod(&self, from: usize, to: usize) -> f64 {
        let mut directions = self.cod_directional.iter().flatten();
        let own = directions.find(|((a, b), _)| self.is_on(from, a) && self.is_on(to, b));
        own.map_or(self.cod, |(_, &cod)| cod)
    }

    /// The component on `operandum`. A response on an operandum that has none
    /// is rejected.
    fn component_on(&self, operandum: &str) -> Result<usize> {
        if let Some(component) = self.keys.get_index_of(operandum) {
            return Ok(component);
        }
        let mut known: Vec<&str> = self.keys.keys().map(|s| s.as_str()).collect();
        known.sort_unstable();
        Err(ContingencyError::Config(format!(
            "Response event references unknown operandum {operandum:?}; \
             known operanda: {known:?}"
        )))
    }

    /// Update changeover bookkeeping for a response on `component`.
    /// Returns the component switched from when this response confirms
    /// a changeover.
    fn register(&mut self, component: usize, now: f64) -> Option<usize> {
        let from = match self.last {
            // The first response ever is not a changeover.
            None => {
                self.last = Some(component);
                self.consecutive_new_count = 0;
                return None;
            }
            Some(last) if last == component => {
                self.new = None;
                self.consecutive_new_count = 0;
                return None;
            }
            Some(last) => last,
        };
        if self.frco > 0 {
            // Only the frco-th response in a row on this operandum confirms.
            if self.new != Some(component) {
                self.new = Some(component);
                self.consecutive_new_count = 0;
            }
            self.consecutive_new_count += 1;
            if self.consecutive_new_count < self.frco {
                return None;
            }
            self.new = None;
        }
        self.switch_time = Some(now);
        self.active_cod = self.resolve_cod(from, component);
        self.last = Some(component);
        self.consecutive_new_count = 0;
        Some(from)
    }

    /// Whether a response on `component` leaves the changeover bookkeeping as
    /// it is, or nothing depends on that.
    fn stays(&self, component: usize) -> bool {
        let counts = self.cod > 0.0
            || self.frco > 0
            || self.cod_directional.is_some()
            || !matches!(self.punish_changeover, Changeovers::None);
        !counts
            || (self.last == Some(component)
                && self.new.is_none()
                && self.consecutive_new_count == 0)
    }

    /// Forget the changeover bookkeeping and the undelivered reinforcers.
    fn clear_changeover(&mut self) {
        self.last = None;
        self.switch_time = None;
        self.active_cod = self.cod;
        self.new = None;
        self.consecutive_new_count = 0;
        self.pending.iter_mut().for_each(VecDeque::clear);
        self.deferred.clear();
        self.own.clear();
    }

    /// Is reinforcement on `component` currently COD-gated?
    fn cod_active(&self, component: usize, now: f64) -> bool {
        let since = self.switch_time.map(|switched| now - switched);
        self.active_cod > 0.0
            && self.last == Some(component)
            && since.is_some_and(|since| since < self.active_cod - TIME_TOL)
    }
}

impl Choice {
    /// Before any schedule inside is stepped.
    fn begin(&mut self, at: &mut At<'_>) -> Result<()> {
        self.turn.begin();
        let now = at.now;
        if at.response.is_some() {
            let known = at
                .operandum()
                .and_then(|number| self.keys.values().position(|&key| key == number));
            let hit = match (known, at.event()) {
                (None, Some(event)) => self.component_on(&event.operandum)?,
                (known, _) => known.unwrap_or_default(),
            };
            self.turn.hit = Some(hit);
            // Update changeover bookkeeping. This happens before gating so
            // that the response which completes a changeover is itself
            // covered by the COD window it opens (Catania, 1963).
            self.turn.changeover_from = self.register(hit, now);
            self.turn.counting = self.new.is_some();
            self.turn.gated = self.cod_active(hit, now);
        }
        // What earlier steps left over is delivered at `now` at the earliest.
        for r in self
            .deferred
            .iter_mut()
            .filter_map(|o| o.reinforcer.as_mut())
        {
            r.time = now;
        }
        self.produced.clear();
        Ok(())
    }

    /// Whether the schedule in `place` receives the response of this step.
    /// Every other one is stepped with a tick.
    fn responds(&mut self, place: usize, at: &mut At<'_>) -> Result<bool> {
        let n = self.keys.len();
        if place >= n {
            let punisher = place - n;
            return Ok(match self.punish.get(punisher) {
                Some(&component) => self.turn.hit == Some(component),
                None => self.takes_changeover(punisher - self.punish.len()),
            });
        }
        if self.turn.hit != Some(place) || self.turn.counting {
            return Ok(false);
        }
        // Under COD, a reinforcer the component would deliver is held until
        // the first response after the COD (Herrnstein, 1961). A component
        // that can tell keeps it set up.
        if self.turn.gated && at.probe(place).transpose()? == Some(true) {
            self.turn.held = true;
            return Ok(false);
        }
        Ok(true)
    }

    /// Whether no schedule inside had anything to say, and nothing is left
    /// over from before.
    fn nothing_happened(&self) -> bool {
        let turn = &self.turn;
        !turn.held
            && !turn.outcome.reinforced
            && turn.outcome.meta.is_empty()
            && turn.punishers.is_empty()
            && self.produced.is_empty()
            && self.deferred.is_empty()
            && turn.hit.is_none_or(|hit| self.pending[hit].is_empty())
    }

    /// The outcome of the step, once every schedule inside has said its own.
    fn settle(&mut self, now: f64) -> Outcome {
        let turn = core::mem::take(&mut self.turn);
        let Some(hit) = turn.hit else {
            // Pure tick: a time-based component may have fired.
            return self.deferred.pop_front().unwrap_or_default();
        };
        let outcome = if turn.gated || turn.counting {
            turn.outcome
        } else {
            self.deliver_pending(hit, now, turn.outcome)
        };
        let punishers = turn.punishers;
        let changeover_punished = turn.changeover_punished;
        let punish_outcome: Option<Reinforcer> = punishers.first().map(|first| Reinforcer {
            time: first.time,
            magnitude: punishers.iter().map(|r| r.magnitude).sum(),
            label: first.label.clone(),
        });

        let cod_suppressed = turn.held;
        let base_fired = outcome.reinforced;
        let punisher_fired = punish_outcome.is_some();

        if cod_suppressed && !punisher_fired {
            // The reinforcer stays held and is not delivered on this
            // response. A tick-side reinforcer is still delivered, with
            // `cod_suppressed` recording the hold.
            if let Some(tick) = self.deferred.pop_front() {
                return tick.with_meta("cod_suppressed", MetaValue::Bool(true));
            }
            return self.produced_on(
                Outcome::empty().with_meta("cod_suppressed", MetaValue::Bool(true)),
                hit,
            );
        }

        if base_fired && punisher_fired {
            let b = outcome.reinforcer.as_ref().unwrap();
            let p = punish_outcome.as_ref().unwrap();
            let net = b.magnitude - p.magnitude;
            let label = if net > 0.0 {
                "SR+"
            } else if net < 0.0 {
                "SR-"
            } else {
                "SR0"
            };
            let mut out = Outcome {
                reinforced: true,
                reinforcer: Some(Reinforcer {
                    time: b.time,
                    magnitude: net,
                    label: label.to_string(),
                }),
                ..Outcome::default()
            };
            out.meta.insert("operandum".to_string(), self.key(hit));
            out.meta
                .insert("base_fired".to_string(), MetaValue::Bool(true));
            out.meta
                .insert("punisher_fired".to_string(), MetaValue::Bool(true));
            out.meta
                .insert("net_magnitude".to_string(), MetaValue::Float(net));
            if changeover_punished {
                out.meta
                    .insert("changeover_punished".to_string(), MetaValue::Bool(true));
            }
            return out;
        }

        if punisher_fired {
            let p = punish_outcome.as_ref().unwrap();
            let mut out = Outcome {
                reinforced: true,
                reinforcer: Some(Reinforcer {
                    time: p.time,
                    magnitude: -p.magnitude,
                    label: "SR-".to_string(),
                }),
                ..Outcome::default()
            };
            out.meta.insert("operandum".to_string(), self.key(hit));
            out.meta
                .insert("punisher_fired".to_string(), MetaValue::Bool(true));
            out.meta
                .insert("base_fired".to_string(), MetaValue::Bool(false));
            if cod_suppressed {
                out.meta
                    .insert("cod_suppressed".to_string(), MetaValue::Bool(true));
            }
            if changeover_punished {
                out.meta
                    .insert("changeover_punished".to_string(), MetaValue::Bool(true));
            }
            return out;
        }

        if base_fired {
            return self.produced_on(outcome, hit);
        }
        self.deferred.pop_front().unwrap_or(outcome)
    }
}

impl Rule for Choice {
    fn step(&mut self, _: usize, said: Option<Outcome>, at: &mut At<'_>) -> Result<Next> {
        let first = match said {
            None => {
                self.begin(at)?;
                0
            }
            Some(out) => {
                self.take(self.turn.asked, out);
                self.turn.asked + 1
            }
        };
        let now = at.now;
        for place in first..at.len() {
            let response = at.response;
            let responds = self.responds(place, at)?;
            if !responds && at.pass_asleep(place) {
                continue;
            }
            if at.step_simple(place, responds)? {
                let out = core::mem::take(at.said());
                self.take(place, out);
                continue;
            }
            self.turn.asked = place;
            return Ok(Next::Ask(place, now, response.filter(|_| responds)));
        }
        if self.nothing_happened() {
            return Ok(at.answer(Outcome::empty()));
        }
        let outcome = self.settle(now);
        let punisher_alone = outcome.meta.get("base_fired") == Some(&MetaValue::Bool(false));
        let delivers = match outcome.meta.get("operandum") {
            Some(MetaValue::Str(key)) if outcome.reinforced && !punisher_alone => {
                self.keys.get_index_of(key)
            }
            _ => None,
        };
        // A reinforcer is presented when it is delivered. The component took
        // that to be when it produced it.
        for &i in self.produced.iter().filter(|&&i| Some(i) != delivers) {
            at.say(i, Note::LastReinforcer(now, self.own.since(i, now)));
        }
        if let Some(i) = delivers {
            self.own.deliver(i, now);
            if !self.produced.contains(&i) {
                at.say(i, Note::LastReinforcer(now, Some(0.0)));
            }
        }
        at.tell()?;
        Ok(at.answer(outcome))
    }

    fn told(&mut self, note: Note, at: &mut At<'_>) {
        let n = self.keys.len();
        match note {
            Note::Reset | Note::Restart { .. } => {
                self.clear_changeover();
                at.pass_on(note);
            }
            Note::Activate(now, since) | Note::LastReinforcer(now, since) => {
                self.own.hear(now, since);
                for i in 0..at.len() {
                    let since = if i < n { self.own.since(i, now) } else { since };
                    let note = match note {
                        Note::Activate(..) => Note::Activate(now, since),
                        _ => Note::LastReinforcer(now, since),
                    };
                    at.say(i, note);
                }
            }
            Note::OtherReinforcer => {
                self.own.clear();
                at.pass_on(note);
            }
            Note::StartOver => (0..n).for_each(|i| at.say(i, note)),
            Note::CancelSetUp(_) => {
                self.pending.iter_mut().for_each(VecDeque::clear);
                self.deferred.clear();
                (0..n).for_each(|i| at.say(i, note));
            }
            Note::Leave(_) | Note::PassOver(_) => at.pass_on(note),
        }
    }

    fn wake(&self, _now: f64, inside: &Inside<'_>) -> Wake {
        if !self.deferred.is_empty() {
            return Wake::EVERY;
        }
        (0..inside.len()).fold(Wake::NEVER, |wake, i| {
            let mut one = inside.wake(i);
            if one.after <= 1 {
                // Only a response on its own operandum matters, and `takes`
                // says so.
                one.after = u64::MAX;
            }
            wake.or(one)
        })
    }

    fn takes(&self, inside: &Inside<'_>) -> Takes {
        let n = self.keys.len();
        let mut takes = Takes::NONE;
        for (i, &number) in self.keys.values().enumerate() {
            let punishers = self.punish.iter().enumerate().filter(|(_, &c)| c == i);
            let mut all = core::iter::once(i).chain(punishers.map(|(j, _)| n + j));
            let quiet = |place| inside.takes(place).has(number) && inside.wake(place).after > 1;
            if self.stays(i) && self.pending[i].is_empty() && all.all(quiet) {
                takes = takes.with(number);
            }
        }
        takes
    }

    fn missed(&mut self, place: usize, missed: Missed) -> Option<Missed> {
        let n = self.keys.len();
        let component = if place < n {
            Some(place)
        } else {
            self.punish.get(place - n).copied()
        };
        let number = component.and_then(|i| self.keys.get_index(i)).map(|k| *k.1);
        Some(missed.only(number))
    }

    fn is_silent(&self, inside: &Inside<'_>) -> bool {
        (0..self.keys.len()).all(|i| inside.is_silent(i))
    }

    fn quiet(
        &self,
        now: f64,
        operandum: Option<&str>,
        _labels: &mut Labels,
    ) -> Option<(usize, f64)> {
        let component = self.keys.get_index_of(operandum?)?;
        Some((component, now))
    }

    /// A reinforcer that waits for the next step because another one came
    /// first is on its way too.
    fn delay(&self, _inside: &Inside<'_>) -> Delay {
        if self.deferred.is_empty() {
            Delay::Inside(0..self.keys.len())
        } else {
            Delay::Yes
        }
    }

    /// Not with a changeover requirement, which can hold the reinforcer for
    /// a response. An FRCO of one is no requirement.
    fn needs_no_response(&self, inside: &Inside<'_>) -> bool {
        self.cod == 0.0
            && self.frco <= 1
            && self.cod_directional.is_none()
            && (0..self.keys.len()).any(|i| inside.needs_no_response(i))
    }

    fn tells_set_up(&self) -> Option<Range<usize>> {
        Some(0..self.keys.len())
    }

    fn number(&mut self, number: &mut dyn FnMut(&str) -> Counted) {
        for (key, counted) in &mut self.keys {
            *counted = number(key);
        }
    }

    as_any!();
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedules::{
        differential::{DroMode, DRO},
        interval::{LimitedHold, FI},
        ratio::FR,
        time_based::{EXT, FT},
    };
    use crate::types::ResponseEvent;

    fn make_two(
        left: Box<dyn Schedule>,
        right: Box<dyn Schedule>,
    ) -> IndexMap<String, Box<dyn Schedule>> {
        let mut m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        m.insert("left".into(), left);
        m.insert("right".into(), right);
        m
    }

    fn ev(op: &str, t: f64) -> ResponseEvent {
        ResponseEvent::on(op, t)
    }

    // --- Config validation ------------------------------------------------

    #[test]
    fn config_requires_two_components() {
        let mut m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        m.insert("only".into(), Box::new(FR::new(1).unwrap()));
        let err = Concurrent::new(m, 0.0, 0).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn config_rejects_empty_components() {
        let m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        let err = Concurrent::new(m, 0.0, 0).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn config_rejects_negative_cod() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let err = Concurrent::new(comps, -0.1, 0).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn config_rejects_nan_cod() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let err = Concurrent::new(comps, f64::NAN, 0).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn config_defaults_accepted() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let sch = Concurrent::new(comps, 0.0, 0).unwrap();
        assert_eq!(sch.cod(), 0.0);
        assert_eq!(sch.frco(), 0);
    }

    // --- Basic routing ----------------------------------------------------

    #[test]
    fn two_fr_components_independent_reinforcement() {
        let comps = make_two(Box::new(FR::new(3).unwrap()), Box::new(FR::new(5).unwrap()));
        let mut sch = Concurrent::new(comps, 0.0, 0).unwrap();

        assert!(!sch.step(0.1, Some(&ev("left", 0.1))).unwrap().reinforced);
        assert!(!sch.step(0.2, Some(&ev("left", 0.2))).unwrap().reinforced);
        let out = sch.step(0.3, Some(&ev("left", 0.3))).unwrap();
        assert!(out.reinforced);
        assert_eq!(out.reinforcer.as_ref().unwrap().time, 0.3);

        for t in [0.4, 0.5, 0.6, 0.7] {
            assert!(!sch.step(t, Some(&ev("right", t))).unwrap().reinforced);
        }
        let out = sch.step(0.8, Some(&ev("right", 0.8))).unwrap();
        assert!(out.reinforced);
        assert_eq!(out.reinforcer.as_ref().unwrap().time, 0.8);
    }

    #[test]
    fn three_component_routing() {
        let mut m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        m.insert("A".into(), Box::new(FR::new(1).unwrap()));
        m.insert("B".into(), Box::new(FR::new(2).unwrap()));
        m.insert("C".into(), Box::new(FR::new(3).unwrap()));
        let mut sch = Concurrent::new(m, 0.0, 0).unwrap();

        assert!(sch.step(0.1, Some(&ev("A", 0.1))).unwrap().reinforced);
        assert!(!sch.step(0.2, Some(&ev("B", 0.2))).unwrap().reinforced);
        assert!(sch.step(0.3, Some(&ev("B", 0.3))).unwrap().reinforced);
        assert!(!sch.step(0.4, Some(&ev("C", 0.4))).unwrap().reinforced);
        assert!(!sch.step(0.5, Some(&ev("C", 0.5))).unwrap().reinforced);
        assert!(sch.step(0.6, Some(&ev("C", 0.6))).unwrap().reinforced);
    }

    #[test]
    fn unknown_operandum_is_config_error() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 0.0, 0).unwrap();
        let err = sch.step(0.1, Some(&ev("center", 0.1))).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn response_on_unknown_operandum_leaves_the_clock() {
        let comps = make_two(Box::new(FR::new(2).unwrap()), Box::new(FR::new(2).unwrap()));
        let mut sch = Concurrent::new(comps, 0.0, 0).unwrap();
        let err = sch.step(5.0, Some(&ev("x", 5.0))).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
        assert!(!sch.step(1.0, Some(&ev("left", 1.0))).unwrap().reinforced);
        // Later steps are still checked against the last accepted one.
        let err = sch.step(0.5, Some(&ev("x", 0.5))).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
        assert!(sch.step(1.5, Some(&ev("left", 1.5))).unwrap().reinforced);
    }

    #[test]
    fn tick_without_event_does_not_reinforce_response_based() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 0.0, 0).unwrap();
        for t in [0.0, 1.0, 10.0, 100.0] {
            let out = sch.step(t, None).unwrap();
            assert!(!out.reinforced);
            assert!(out.reinforcer.is_none());
        }
    }

    // --- COD semantics ----------------------------------------------------

    #[test]
    fn first_response_not_gated_by_cod() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 1.0, 0).unwrap();
        let out = sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        assert!(out.reinforced);
    }

    #[test]
    fn switch_within_cod_suppresses_with_meta() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 1.0, 0).unwrap();
        sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        let out = sch.step(0.5, Some(&ev("right", 0.5))).unwrap();
        assert!(!out.reinforced);
        assert!(out.reinforcer.is_none());
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
        assert_eq!(
            out.meta.get("operandum"),
            Some(&MetaValue::Str("right".into()))
        );
    }

    #[test]
    fn response_after_cod_reinforces() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 1.0, 0).unwrap();
        sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        sch.step(0.5, Some(&ev("right", 0.5))).unwrap();
        let out = sch.step(1.6, Some(&ev("right", 1.6))).unwrap();
        assert!(out.reinforced);
        assert_eq!(out.reinforcer.as_ref().unwrap().time, 1.6);
    }

    #[test]
    fn repeated_switches_reset_cod_timer() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 1.0, 0).unwrap();
        sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        assert!(!sch.step(0.2, Some(&ev("right", 0.2))).unwrap().reinforced);
        assert!(!sch.step(0.5, Some(&ev("left", 0.5))).unwrap().reinforced);
        assert!(!sch.step(0.9, Some(&ev("right", 0.9))).unwrap().reinforced);
        // 1.05 elapsed since last switch at t=0.9.
        assert!(sch.step(1.95, Some(&ev("right", 1.95))).unwrap().reinforced);
    }

    #[test]
    fn non_switching_responses_not_gated() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 5.0, 0).unwrap();
        let out = sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        assert!(out.reinforced);
        for t in [0.1, 0.2, 0.3] {
            let out = sch.step(t, Some(&ev("left", t))).unwrap();
            assert!(out.reinforced);
        }
    }

    #[test]
    fn cod_zero_never_suppresses() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 0.0, 0).unwrap();
        sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        let out = sch.step(0.0001, Some(&ev("right", 0.0001))).unwrap();
        assert!(out.reinforced);
        assert!(!out.meta.contains_key("cod_suppressed"));
    }

    #[test]
    fn cod_exactly_at_boundary_is_not_suppressed() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 1.0, 0).unwrap();
        sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        sch.step(0.5, Some(&ev("right", 0.5))).unwrap();
        // delta == 1.0 exactly → past the edge.
        let out = sch.step(1.5, Some(&ev("right", 1.5))).unwrap();
        assert!(out.reinforced);
    }

    // --- FRCO semantics ----------------------------------------------------

    #[test]
    fn cor_two_first_response_does_not_arm_cod() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 1.0, 2).unwrap();
        assert!(sch.step(0.0, Some(&ev("left", 0.0))).unwrap().reinforced);
        let out = sch.step(0.5, Some(&ev("right", 0.5))).unwrap();
        assert!(!out.reinforced);
        assert!(!out.meta.contains_key("cod_suppressed"));
    }

    #[test]
    fn cor_two_second_response_arms_cod_and_suppresses_itself() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 1.0, 2).unwrap();
        sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        sch.step(0.5, Some(&ev("right", 0.5))).unwrap();
        let out = sch.step(0.6, Some(&ev("right", 0.6))).unwrap();
        assert!(!out.reinforced);
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
    }

    #[test]
    fn cor_three_requires_three_consecutive() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 1.0, 3).unwrap();
        sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        assert!(!sch.step(0.1, Some(&ev("right", 0.1))).unwrap().reinforced);
        assert!(!sch.step(0.2, Some(&ev("right", 0.2))).unwrap().reinforced);
        let out = sch.step(0.3, Some(&ev("right", 0.3))).unwrap();
        assert!(!out.reinforced);
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
    }

    #[test]
    fn cor_streak_broken_by_returning_to_old_operandum() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 1.0, 3).unwrap();
        sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        sch.step(0.1, Some(&ev("right", 0.1))).unwrap();
        sch.step(0.2, Some(&ev("right", 0.2))).unwrap();
        sch.step(0.3, Some(&ev("left", 0.3))).unwrap();
        sch.step(0.4, Some(&ev("right", 0.4))).unwrap();
        sch.step(0.5, Some(&ev("right", 0.5))).unwrap();
        let out = sch.step(0.6, Some(&ev("right", 0.6))).unwrap();
        assert!(!out.reinforced);
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
    }

    #[test]
    fn cor_streak_on_third_operandum_not_gated_by_prior_cod() {
        let mut m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        m.insert("A".into(), Box::new(FR::new(1).unwrap()));
        m.insert("B".into(), Box::new(FR::new(1).unwrap()));
        m.insert("C".into(), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(m, 10.0, 3).unwrap();
        sch.step(0.0, Some(&ev("A", 0.0))).unwrap();
        sch.step(0.1, Some(&ev("B", 0.1))).unwrap();
        sch.step(0.2, Some(&ev("B", 0.2))).unwrap();
        let out = sch.step(0.3, Some(&ev("B", 0.3))).unwrap();
        assert!(!out.reinforced);
        let out = sch.step(0.4, Some(&ev("C", 0.4))).unwrap();
        assert!(!out.reinforced);
        assert!(!out.meta.contains_key("cod_suppressed"));
    }

    fn three_fr1(cod: f64, frco: u32) -> Concurrent {
        let mut m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        for key in ["left", "right", "key"] {
            m.insert(key.into(), Box::new(FR::new(1).unwrap()));
        }
        Concurrent::new(m, cod, frco).unwrap()
    }

    /// The responses that the COD covers (every component is FR 1).
    fn suppressed(sch: &mut Concurrent, operanda: &[&str]) -> Vec<bool> {
        operanda
            .iter()
            .enumerate()
            .map(|(i, op)| {
                let t = i as f64;
                let out = sch.step(t, Some(&ev(op, t))).unwrap();
                let held = out.meta.contains_key("cod_suppressed");
                assert!(!(out.reinforced && held));
                held
            })
            .collect()
    }

    /// The responses that are reinforced, one per second.
    fn reinforced(sch: &mut Concurrent, operanda: &[&str]) -> Vec<bool> {
        operanda
            .iter()
            .enumerate()
            .map(|(i, op)| {
                let t = i as f64;
                sch.step(t, Some(&ev(op, t))).unwrap().reinforced
            })
            .collect()
    }

    #[test]
    fn frco_reinforces_from_the_nth_response_after_a_switch() {
        let run = [
            "left", "right", "right", "right", "right", "left", "left", "left",
        ];
        let column = |frco| reinforced(&mut three_fr1(0.0, frco), &run);
        assert_eq!(column(0), [true; 8]);
        // A ratio of one is no requirement (Pliskoff & Fetterman, 1981).
        assert_eq!(column(1), [true; 8]);
        assert_eq!(
            column(3),
            [true, false, false, true, true, false, false, true]
        );
    }

    #[test]
    fn frco_counts_each_new_operandum_on_its_own() {
        assert_eq!(
            reinforced(
                &mut three_fr1(0.0, 2),
                &["left", "right", "key", "right", "right", "key", "key"]
            ),
            [true, false, false, false, true, false, true]
        );
    }

    #[test]
    fn frco_responses_do_not_count_toward_the_ratio_of_the_component() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(3).unwrap()));
        let mut sch = Concurrent::new(comps, 0.0, 2).unwrap();
        // The second response on `right` is the first of its FR 3.
        assert_eq!(
            reinforced(&mut sch, &["left", "right", "right", "right", "right"]),
            [true, false, false, false, true]
        );
    }

    #[test]
    fn frco_does_not_stop_the_clock_and_keeps_the_reinforcer_set_up() {
        let comps = make_two(
            Box::new(FR::new(1).unwrap()),
            Box::new(FI::new(2.0).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 0.0, 3).unwrap();
        // The interval of `right` ends at 2, during the ratio.
        assert_eq!(
            reinforced(
                &mut sch,
                &["left", "right", "right", "right", "right", "right"]
            ),
            [true, false, false, true, false, true]
        );
    }

    #[test]
    fn frco_keeps_what_the_cod_held() {
        let nested = || -> Box<dyn Schedule> {
            let inside: Vec<Box<dyn Schedule>> =
                vec![Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap())];
            Box::new(crate::schedules::Tandem::new(inside).unwrap())
        };
        let comps = make_two(Box::new(FR::new(1).unwrap()), nested());
        let mut sch = Concurrent::new(comps, 1.0, 2).unwrap();
        let mut at = |op: &str, t: f64| sch.step(t, Some(&ev(op, t))).unwrap();
        at("left", 0.0);
        at("right", 1.0);
        at("right", 1.1);
        // The tandem is complete, and the COD holds its reinforcer.
        assert!(at("right", 1.2).meta.contains_key("cod_suppressed"));
        at("left", 5.0);
        at("left", 5.1);
        assert!(!at("right", 10.0).reinforced);
        assert!(!at("right", 11.0).reinforced);
        assert!(at("right", 12.0).reinforced);
    }

    #[test]
    fn frco_of_one_lets_a_reinforcer_of_time_be_waited_for_as_zero_does() {
        let waits = |frco| {
            let times = || Box::new(FT::new(5.0).unwrap()) as Box<dyn Schedule>;
            let inside = Concurrent::new(make_two(times(), times()), 0.0, frco).unwrap();
            let links: Vec<Box<dyn Schedule>> =
                vec![Box::new(FR::new(1).unwrap()), Box::new(inside)];
            let components: Vec<Box<dyn Schedule>> = vec![
                Box::new(crate::schedules::Tandem::new(links).unwrap()),
                Box::new(EXT::new()),
            ];
            let mut sch = crate::schedules::Multiple::new(components, None)
                .unwrap()
                .with_component_duration(3.0)
                .unwrap()
                .with_delay_finished()
                .unwrap();
            (0..40)
                .map(|i| {
                    let t = f64::from(i) * 0.5;
                    let response = (i == 4).then(|| ev("left", t));
                    sch.step(t, response.as_ref()).unwrap().reinforced
                })
                .collect::<Vec<_>>()
        };
        assert!(waits(0).contains(&true));
        assert_eq!(waits(1), waits(0));
    }

    #[test]
    fn a_punisher_receives_the_responses_of_the_frco_run() {
        let punish = [("right".to_string(), FR::new(1).unwrap())]
            .into_iter()
            .map(|(key, one)| (key, Box::new(one) as Box<dyn Schedule>))
            .collect();
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::with_extensions(comps, 0.0, 3, None, Some(punish)).unwrap();
        let magnitudes: Vec<f64> = ["left", "right", "right", "right"]
            .iter()
            .enumerate()
            .map(|(i, op)| {
                let t = i as f64;
                let out = sch.step(t, Some(&ev(op, t))).unwrap();
                out.reinforcer.unwrap().magnitude
            })
            .collect();
        assert_eq!(magnitudes, [1.0, -1.0, -1.0, 0.0]);
    }

    #[test]
    fn frco_says_the_same_when_quiet_components_are_passed_over() {
        let make = |frco| {
            let inner = make_ab(
                Box::new(FR::new(3).unwrap()),
                Box::new(FI::new(4.0).unwrap()),
            );
            let inner = Concurrent::new(inner, 0.5, frco).unwrap();
            let held = LimitedHold::new(FI::new(6.0).unwrap(), 2.0).unwrap();
            let comps: IndexMap<String, Box<dyn Schedule>> = [
                ("a".to_string(), Box::new(inner) as Box<dyn Schedule>),
                ("b".to_string(), Box::new(held)),
                ("c".to_string(), Box::new(FR::new(5).unwrap())),
            ]
            .into_iter()
            .collect();
            Concurrent::new(comps, 1.0, frco).unwrap()
        };
        for frco in [2, 3] {
            let (mut some, mut all) = (make(frco), make(frco));
            all.table.every = true;
            let mut seed = 7_u32;
            let mut op = 0;
            let mut count = 0;
            for i in 0..4000 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let draw = seed >> 16;
                if draw % 5 == 0 {
                    op = (draw / 5 % 3) as usize;
                }
                let t = f64::from(i) * 0.25;
                let response = (draw % 4 != 0).then(|| ev(["a", "b", "c"][op], t));
                let out = some.step(t, response.as_ref()).unwrap();
                assert_eq!(out, all.step(t, response.as_ref()).unwrap(), "{frco} {t}");
                count += usize::from(out.reinforced);
            }
            assert!(count > 50, "{count}");
        }
    }

    #[test]
    fn frco_does_not_hold_back_a_reinforcer_of_time() {
        let comps = make_two(
            Box::new(FR::new(1).unwrap()),
            Box::new(FT::new(2.0).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 0.0, 3).unwrap();
        assert_eq!(
            reinforced(&mut sch, &["left", "right", "right", "right"]),
            [true, false, true, false]
        );
    }

    #[test]
    fn cor_counts_each_new_operandum_on_its_own() {
        let mut sch = three_fr1(50.0, 2);
        assert_eq!(
            suppressed(&mut sch, &["left", "right", "key", "key", "key"]),
            [false, false, false, true, true]
        );
    }

    #[test]
    fn cor_streak_broken_by_a_third_operandum() {
        let mut sch = three_fr1(50.0, 2);
        assert_eq!(
            suppressed(
                &mut sch,
                &["left", "right", "key", "right", "key", "right", "right"]
            ),
            [false, false, false, false, false, false, true]
        );
    }

    #[test]
    fn cor_streak_broken_by_the_old_operandum_among_three() {
        let mut sch = three_fr1(50.0, 2);
        assert_eq!(
            suppressed(&mut sch, &["left", "key", "left", "key", "key"]),
            [false, false, false, false, true]
        );
    }

    #[test]
    fn cor_streak_survives_ticks_and_rejected_responses() {
        let mut sch = three_fr1(50.0, 2);
        sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        sch.step(1.0, Some(&ev("right", 1.0))).unwrap();
        sch.step(2.0, None).unwrap();
        sch.step(3.0, Some(&ev("x", 3.0))).unwrap_err();
        let out = sch.step(3.0, Some(&ev("right", 3.0))).unwrap();
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
    }

    #[test]
    fn cor_streak_restarts_after_a_confirmed_changeover() {
        let mut sch = three_fr1(50.0, 2);
        assert_eq!(
            suppressed(
                &mut sch,
                &["left", "right", "right", "key", "left", "key", "key"]
            ),
            [false, false, true, false, false, false, true]
        );
    }

    #[test]
    fn cor_one_is_an_immediate_switch_among_three() {
        let mut sch = three_fr1(50.0, 1);
        assert_eq!(
            suppressed(&mut sch, &["left", "right", "key"]),
            [false, true, true]
        );
    }

    #[test]
    fn cor_direction_is_from_the_last_confirmed_operandum() {
        let mut m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        for key in ["left", "right", "key"] {
            m.insert(key.into(), Box::new(FR::new(1).unwrap()));
        }
        let mut directional: IndexMap<(String, String), f64> = IndexMap::new();
        directional.insert(("left".into(), "key".into()), 50.0);
        let mut sch = Concurrent::with_extensions(m, 0.0, 2, Some(directional), None).unwrap();
        assert_eq!(
            suppressed(&mut sch, &["left", "right", "key", "key"]),
            [false, false, false, true]
        );
    }

    #[test]
    fn cor_zero_immediate_switch() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 1.0, 0).unwrap();
        sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        let out = sch.step(0.5, Some(&ev("right", 0.5))).unwrap();
        assert!(!out.reinforced);
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
    }

    // --- Time advancement -------------------------------------------------

    #[test]
    fn tick_advances_ft_component() {
        let comps = make_two(
            Box::new(FT::new(1.0).unwrap()),
            Box::new(FR::new(1).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 0.0, 0).unwrap();
        sch.step(0.0, None).unwrap();
        let out = sch.step(1.0, None).unwrap();
        assert!(out.reinforced);
        assert_eq!(out.reinforcer.as_ref().unwrap().time, 1.0);
    }

    #[test]
    fn event_on_right_still_ticks_left_ft() {
        let comps = make_two(
            Box::new(FT::new(1.0).unwrap()),
            Box::new(FR::new(2).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 0.0, 0).unwrap();
        sch.step(0.0, None).unwrap();
        sch.step(0.5, Some(&ev("right", 0.5))).unwrap();
        let out = sch.step(1.0, None).unwrap();
        assert!(out.reinforced);
    }

    #[test]
    fn tick_reinforcement_surfaces_even_when_event_present() {
        let comps = make_two(
            Box::new(FT::new(1.0).unwrap()),
            Box::new(FR::new(3).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 0.0, 0).unwrap();
        sch.step(0.0, None).unwrap();
        let out = sch.step(1.0, Some(&ev("right", 1.0))).unwrap();
        assert!(out.reinforced);
        assert_eq!(out.reinforcer.as_ref().unwrap().time, 1.0);
    }

    #[test]
    fn tick_reinforcement_not_gated_by_event_cod() {
        let comps = make_two(
            Box::new(FT::new(1.0).unwrap()),
            Box::new(FR::new(3).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 5.0, 0).unwrap();
        sch.step(0.0, Some(&ev("right", 0.0))).unwrap();
        let out = sch.step(1.0, Some(&ev("right", 1.0))).unwrap();
        assert!(out.reinforced);
        assert!(!out.meta.contains_key("cod_suppressed"));
    }

    // --- State errors -----------------------------------------------------

    #[test]
    fn non_monotonic_time_is_state_error() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 0.0, 0).unwrap();
        sch.step(1.0, None).unwrap();
        let err = sch.step(0.5, None).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    #[test]
    fn event_time_mismatch_is_state_error() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 0.0, 0).unwrap();
        let err = sch.step(1.0, Some(&ev("left", 1.1))).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    #[test]
    fn time_within_tolerance_accepted() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 0.0, 0).unwrap();
        sch.step(1.0, None).unwrap();
        sch.step(1.0 - 1e-12, None).unwrap();
    }

    // --- Reset ------------------------------------------------------------

    #[test]
    fn reset_clears_changeover_state() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 1.0, 0).unwrap();
        sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        sch.step(0.5, Some(&ev("right", 0.5))).unwrap();
        sch.reset();
        let out = sch.step(0.0, Some(&ev("right", 0.0))).unwrap();
        assert!(out.reinforced);
    }

    #[test]
    fn reset_resets_component_state() {
        let comps = make_two(Box::new(FR::new(3).unwrap()), Box::new(FR::new(3).unwrap()));
        let mut sch = Concurrent::new(comps, 0.0, 0).unwrap();
        sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        sch.step(0.1, Some(&ev("left", 0.1))).unwrap();
        sch.reset();
        assert!(!sch.step(0.2, Some(&ev("left", 0.2))).unwrap().reinforced);
        assert!(!sch.step(0.3, Some(&ev("left", 0.3))).unwrap().reinforced);
        assert!(sch.step(0.4, Some(&ev("left", 0.4))).unwrap().reinforced);
    }

    #[test]
    fn reset_clears_last_now() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 0.0, 0).unwrap();
        sch.step(10.0, None).unwrap();
        sch.reset();
        sch.step(0.0, None).unwrap();
    }

    #[test]
    fn reset_clears_cor_streak() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 1.0, 2).unwrap();
        sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        sch.step(0.1, Some(&ev("right", 0.1))).unwrap();
        sch.reset();
        assert!(sch.step(0.0, Some(&ev("right", 0.0))).unwrap().reinforced);
    }

    #[test]
    fn reset_clears_the_operandum_of_the_streak() {
        let mut sch = three_fr1(50.0, 2);
        suppressed(&mut sch, &["left", "right"]);
        sch.reset();
        assert_eq!(
            suppressed(&mut sch, &["left", "right", "right"]),
            [false, false, true]
        );
    }

    // --- Suppression meta -------------------------------------------------

    #[test]
    fn suppressed_outcome_carries_full_meta() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 1.0, 0).unwrap();
        sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        let out = sch.step(0.3, Some(&ev("right", 0.3))).unwrap();
        assert!(!out.reinforced);
        assert!(out.reinforcer.is_none());
        assert_eq!(out.meta.len(), 2);
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
        assert_eq!(
            out.meta.get("operandum"),
            Some(&MetaValue::Str("right".into()))
        );
    }

    #[test]
    fn non_suppressed_outcome_has_no_cod_meta() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::new(comps, 1.0, 0).unwrap();
        let out = sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        assert!(!out.meta.contains_key("cod_suppressed"));
    }

    // --- Directional COD ------------------------------------------------

    #[test]
    fn directional_cod_rejects_self_transition() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut dir: IndexMap<(String, String), f64> = IndexMap::new();
        dir.insert(("left".into(), "left".into()), 2.0);
        let err = Concurrent::with_extensions(comps, 0.0, 0, Some(dir), None).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn directional_cod_rejects_negative_value() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut dir: IndexMap<(String, String), f64> = IndexMap::new();
        dir.insert(("left".into(), "right".into()), -1.0);
        let err = Concurrent::with_extensions(comps, 0.0, 0, Some(dir), None).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn directional_cod_governs_each_direction() {
        let mut m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        m.insert("a".into(), Box::new(FR::new(1).unwrap()));
        m.insert("b".into(), Box::new(FR::new(1).unwrap()));
        let mut dir: IndexMap<(String, String), f64> = IndexMap::new();
        dir.insert(("a".into(), "b".into()), 2.0);
        dir.insert(("b".into(), "a".into()), 1.0);
        let mut sch = Concurrent::with_extensions(m, 0.0, 0, Some(dir), None).unwrap();

        // Anchor on 'a'.
        assert!(sch.step(0.0, Some(&ev("a", 0.0))).unwrap().reinforced);
        // Switch a->b at t=1.5: within 2s COD.
        let out = sch.step(1.5, Some(&ev("b", 1.5))).unwrap();
        assert!(!out.reinforced);
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
        // Past 2s COD at t=3.6.
        let out = sch.step(3.6, Some(&ev("b", 3.6))).unwrap();
        assert!(out.reinforced);
        // Switch b->a at t=4.0: 1s COD.
        let out = sch.step(4.0, Some(&ev("a", 4.0))).unwrap();
        assert!(!out.reinforced);
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
        // Past 1s COD at t=5.1.
        let out = sch.step(5.1, Some(&ev("a", 5.1))).unwrap();
        assert!(out.reinforced);
    }

    #[test]
    fn directional_cod_base_fallback_when_entry_missing() {
        let mut m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        m.insert("a".into(), Box::new(FR::new(1).unwrap()));
        m.insert("b".into(), Box::new(FR::new(1).unwrap()));
        m.insert("c".into(), Box::new(FR::new(1).unwrap()));
        let mut dir: IndexMap<(String, String), f64> = IndexMap::new();
        dir.insert(("a".into(), "b".into()), 2.0);
        let mut sch = Concurrent::with_extensions(m, 0.5, 0, Some(dir), None).unwrap();
        // a->c uses base cod (0.5).
        assert!(sch.step(0.0, Some(&ev("a", 0.0))).unwrap().reinforced);
        let out = sch.step(0.1, Some(&ev("c", 0.1))).unwrap();
        assert!(!out.reinforced);
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
        let out = sch.step(0.7, Some(&ev("c", 0.7))).unwrap();
        assert!(out.reinforced);
    }

    // --- Punish ---------------------------------------------------------

    #[test]
    fn punish_rejects_unknown_operandum() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(1).unwrap()));
        let mut p: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        p.insert("c".into(), Box::new(FR::new(2).unwrap()));
        let err = Concurrent::with_extensions(comps, 0.0, 0, None, Some(p)).unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn punish_reinforcement_and_punishment_net_magnitude() {
        let mut m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        m.insert("a".into(), Box::new(FR::new(1).unwrap()));
        m.insert("b".into(), Box::new(FR::new(1).unwrap()));
        let mut p: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        p.insert("a".into(), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::with_extensions(m, 0.0, 0, None, Some(p)).unwrap();
        let out = sch.step(0.0, Some(&ev("a", 0.0))).unwrap();
        assert!(out.reinforced);
        assert_eq!(out.meta.get("base_fired"), Some(&MetaValue::Bool(true)));
        assert_eq!(out.meta.get("punisher_fired"), Some(&MetaValue::Bool(true)));
        match out.meta.get("net_magnitude") {
            Some(MetaValue::Float(v)) => assert!(v.abs() < 1e-9),
            other => panic!("net_magnitude missing/wrong: {:?}", other),
        }
        let r = out.reinforcer.as_ref().unwrap();
        assert_eq!(r.label, "SR0");
    }

    #[test]
    fn punish_only_fires_when_base_does_not() {
        let mut m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        m.insert("a".into(), Box::new(FR::new(2).unwrap()));
        m.insert("b".into(), Box::new(FR::new(1).unwrap()));
        let mut p: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        p.insert("a".into(), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::with_extensions(m, 0.0, 0, None, Some(p)).unwrap();
        let out = sch.step(0.0, Some(&ev("a", 0.0))).unwrap();
        assert!(out.reinforced);
        assert_eq!(out.meta.get("punisher_fired"), Some(&MetaValue::Bool(true)));
        assert_eq!(out.meta.get("base_fired"), Some(&MetaValue::Bool(false)));
        let r = out.reinforcer.as_ref().unwrap();
        assert_eq!(r.label, "SR-");
        assert!((r.magnitude - (-1.0)).abs() < 1e-9);
    }

    #[test]
    fn punish_on_other_operandum_does_not_trigger() {
        let mut m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        m.insert("a".into(), Box::new(FR::new(1).unwrap()));
        m.insert("b".into(), Box::new(FR::new(1).unwrap()));
        let mut p: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        p.insert("b".into(), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::with_extensions(m, 0.0, 0, None, Some(p)).unwrap();
        // Respond on 'a': base fires, b's punisher should not advance.
        let out = sch.step(0.0, Some(&ev("a", 0.0))).unwrap();
        assert!(out.reinforced);
        let r = out.reinforcer.as_ref().unwrap();
        assert_eq!(r.label, "SR+");
    }

    #[test]
    fn punish_reset_clears_state() {
        let mut m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        m.insert("a".into(), Box::new(FR::new(2).unwrap()));
        m.insert("b".into(), Box::new(FR::new(1).unwrap()));
        let mut p: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        p.insert("a".into(), Box::new(FR::new(2).unwrap()));
        let mut sch = Concurrent::with_extensions(m, 0.0, 0, None, Some(p)).unwrap();
        sch.step(0.0, Some(&ev("a", 0.0))).unwrap();
        sch.reset();
        // After reset: neither base (FR2) nor punisher (FR2) fires on 1st response.
        let out = sch.step(1.0, Some(&ev("a", 1.0))).unwrap();
        assert!(!out.reinforced);
    }

    // --- Held reinforcers (Herrnstein, 1961) -----------------------------

    fn make_ab(a: Box<dyn Schedule>, b: Box<dyn Schedule>) -> IndexMap<String, Box<dyn Schedule>> {
        let mut m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        m.insert("a".into(), a);
        m.insert("b".into(), b);
        m
    }

    #[test]
    fn suppressed_reinforcer_is_held_until_cod_ends() {
        let comps = make_ab(
            Box::new(FR::new(1).unwrap()),
            Box::new(FI::new(5.0).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 1.5, 0).unwrap();
        sch.step(0.0, Some(&ev("a", 0.0))).unwrap();
        // FI 5 on b is set up at t=5. Switch a -> b at t=6: within COD.
        let out = sch.step(6.0, Some(&ev("b", 6.0))).unwrap();
        assert!(!out.reinforced);
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
        // First b response after the 1.5-s COD collects the held reinforcer.
        let out = sch.step(7.6, Some(&ev("b", 7.6))).unwrap();
        assert!(out.reinforced);
        assert_eq!(out.reinforcer.as_ref().unwrap().time, 7.6);
    }

    #[test]
    fn held_reinforcer_survives_switching_back() {
        let comps = make_ab(
            Box::new(FR::new(100).unwrap()),
            Box::new(FI::new(5.0).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 1.5, 0).unwrap();
        sch.step(0.0, Some(&ev("a", 0.0))).unwrap();
        assert!(!sch.step(6.0, Some(&ev("b", 6.0))).unwrap().reinforced);
        sch.step(6.5, Some(&ev("a", 6.5))).unwrap();
        // Back to b: a new COD starts at t=7.
        assert!(!sch.step(7.0, Some(&ev("b", 7.0))).unwrap().reinforced);
        assert!(sch.step(8.6, Some(&ev("b", 8.6))).unwrap().reinforced);
    }

    #[test]
    fn next_interval_starts_at_delivery_not_at_setup() {
        let comps = make_ab(
            Box::new(FR::new(1).unwrap()),
            Box::new(FI::new(5.0).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 1.5, 0).unwrap();
        sch.step(0.0, Some(&ev("a", 0.0))).unwrap();
        sch.step(6.0, Some(&ev("b", 6.0))).unwrap(); // held
        assert!(sch.step(7.6, Some(&ev("b", 7.6))).unwrap().reinforced);
        // Next FI 5 is timed from the delivery at 7.6, so it sets up at 12.6.
        assert!(!sch.step(12.0, Some(&ev("b", 12.0))).unwrap().reinforced);
        assert!(sch.step(12.7, Some(&ev("b", 12.7))).unwrap().reinforced);
    }

    /// EXT on "a", `LimitedHold(FI 10, hold)` on "b", COD 3.
    fn ext_and_fi10_limited_hold(hold: f64) -> Concurrent {
        let b = LimitedHold::new(FI::new(10.0).unwrap(), hold).unwrap();
        Concurrent::new(make_ab(Box::new(EXT::new()), Box::new(b)), 3.0, 0).unwrap()
    }

    #[test]
    fn limited_hold_that_closes_during_cod_withdraws_the_reinforcer() {
        // The window is 10-12 s and the COD runs until 12.5 s.
        let mut sch = ext_and_fi10_limited_hold(2.0);
        sch.step(1.0, Some(&ev("a", 1.0))).unwrap();
        sch.step(9.5, Some(&ev("b", 9.5))).unwrap();
        let out = sch.step(11.0, Some(&ev("b", 11.0))).unwrap();
        assert!(!out.reinforced);
        assert_eq!(out.meta["cod_suppressed"], MetaValue::Bool(true));
        // The next interval starts at the step that finds the window
        // closed (13 s), so the following window is 23-25 s.
        assert_eq!(
            reinforced_on(
                &mut sch,
                &[(13.0, "b"), (22.9, "b"), (23.0, "b"), (24.0, "b")]
            ),
            [false, false, true, false]
        );
    }

    #[test]
    fn limited_hold_that_closes_on_a_gated_response_withdraws_the_reinforcer() {
        // The response at 12.2 s is inside the COD and after the window.
        let mut sch = ext_and_fi10_limited_hold(2.0);
        sch.step(1.0, Some(&ev("a", 1.0))).unwrap();
        sch.step(9.5, Some(&ev("b", 9.5))).unwrap();
        sch.step(11.0, Some(&ev("b", 11.0))).unwrap();
        let out = sch.step(12.2, Some(&ev("b", 12.2))).unwrap();
        assert!(out.meta.is_empty());
        assert_eq!(
            reinforced_on(&mut sch, &[(13.0, "b"), (22.1, "b"), (22.2, "b")]),
            [false, false, true]
        );
    }

    #[test]
    fn limited_hold_still_open_after_cod_reinforces_until_it_closes() {
        // The window is 10-15 s; responses at 11 s are inside the COD.
        for (t, expected) in [(12.5, true), (15.0, true), (15.1, false)] {
            let mut sch = ext_and_fi10_limited_hold(5.0);
            sch.step(1.0, Some(&ev("a", 1.0))).unwrap();
            sch.step(9.5, Some(&ev("b", 9.5))).unwrap();
            sch.step(11.0, Some(&ev("b", 11.0))).unwrap();
            assert_eq!(
                sch.step(t, Some(&ev("b", t))).unwrap().reinforced,
                expected,
                "t={t}"
            );
        }
    }

    #[test]
    fn limited_hold_that_closes_on_a_tick_during_cod_starts_the_next_interval() {
        let mut sch = ext_and_fi10_limited_hold(2.0);
        sch.step(1.0, Some(&ev("a", 1.0))).unwrap();
        sch.step(9.5, Some(&ev("b", 9.5))).unwrap();
        sch.step(11.0, Some(&ev("b", 11.0))).unwrap();
        sch.step(12.1, None).unwrap();
        assert_eq!(
            reinforced_on(&mut sch, &[(13.0, "b"), (22.0, "b"), (22.1, "b")]),
            [false, false, true]
        );
    }

    #[test]
    fn limited_hold_keeps_its_deadline_across_a_second_changeover() {
        // Window 10-15 s. Back on "b" at 11.8 s, the COD runs until 14.8 s.
        for (t, expected) in [(14.7, false), (14.8, true), (15.1, false)] {
            let mut sch = ext_and_fi10_limited_hold(5.0);
            sch.step(1.0, Some(&ev("a", 1.0))).unwrap();
            for (at, op) in [(9.5, "b"), (11.0, "b"), (11.5, "a"), (11.8, "b")] {
                assert!(!sch.step(at, Some(&ev(op, at))).unwrap().reinforced);
            }
            assert_eq!(
                sch.step(t, Some(&ev("b", t))).unwrap().reinforced,
                expected,
                "t={t}"
            );
        }
    }

    #[test]
    fn next_interval_of_limited_hold_starts_at_delivery_after_cod() {
        let mut sch = ext_and_fi10_limited_hold(5.0);
        sch.step(1.0, Some(&ev("a", 1.0))).unwrap();
        sch.step(9.5, Some(&ev("b", 9.5))).unwrap();
        // One reinforcer at 13 s; the next window opens at 23 s.
        assert_eq!(
            reinforced_on(
                &mut sch,
                &[
                    (11.0, "b"),
                    (12.0, "b"),
                    (13.0, "b"),
                    (21.0, "b"),
                    (23.0, "b")
                ]
            ),
            [false, false, true, false, true]
        );
    }

    #[test]
    fn time_based_reinforcer_is_held_not_lost() {
        let comps = make_ab(
            Box::new(FR::new(100).unwrap()),
            Box::new(FT::new(5.0).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 2.0, 0).unwrap();
        sch.step(0.0, Some(&ev("a", 0.0))).unwrap();
        // FT 5 fires on the b response at 5.5, which opens a 2-s COD.
        let out = sch.step(5.5, Some(&ev("b", 5.5))).unwrap();
        assert!(!out.reinforced);
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
        let out = sch.step(7.6, Some(&ev("b", 7.6))).unwrap();
        assert!(out.reinforced);
        assert_eq!(out.reinforcer.as_ref().unwrap().time, 7.6);
    }

    fn reinforced_on(sch: &mut Concurrent, steps: &[(f64, &str)]) -> Vec<bool> {
        steps
            .iter()
            .map(|&(t, op)| sch.step(t, Some(&ev(op, t))).unwrap().reinforced)
            .collect()
    }

    #[test]
    fn tick_reinforcement_survives_hold_on_event_side() {
        // On a step where COD holds the event-side reinforcer, a
        // reinforcer another component delivers on its tick is still
        // returned.
        let comps = make_ab(
            Box::new(FT::new(5.0).unwrap()),
            Box::new(FI::new(3.0).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 2.0, 0).unwrap();
        let got = reinforced_on(&mut sch, &[(0.0, "a"), (4.0, "b"), (5.0, "b"), (7.0, "b")]);
        assert_eq!(got, vec![false, false, true, true]);
    }

    #[test]
    fn tick_reinforcer_on_hold_step_records_hold() {
        let comps = make_ab(
            Box::new(FT::new(5.0).unwrap()),
            Box::new(FI::new(3.0).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 2.0, 0).unwrap();
        sch.step(0.0, Some(&ev("a", 0.0))).unwrap();
        sch.step(4.0, Some(&ev("b", 4.0))).unwrap();
        let out = sch.step(5.0, Some(&ev("b", 5.0))).unwrap();
        assert_eq!(out.reinforcer.as_ref().unwrap().time, 5.0);
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
        assert_eq!(out.meta.get("operandum"), Some(&MetaValue::Str("a".into())));
    }

    #[test]
    fn tick_reinforcement_survives_queued_hold() {
        // Same as above when the event-side reinforcer is queued by
        // `Concurrent` (a component it does not hold in place).
        let comps = make_ab(
            Box::new(FT::new(5.0).unwrap()),
            Box::new(FT::new(1.0).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 2.0, 0).unwrap();
        let got = reinforced_on(&mut sch, &[(0.0, "a"), (4.0, "b"), (5.0, "b"), (7.0, "b")]);
        assert_eq!(got, vec![false, false, true, true]);
    }

    #[test]
    fn punisher_on_hold_step_defers_the_tick_reinforcer() {
        // The punisher takes the step; the tick reinforcer is delivered
        // on the next one.
        let comps = make_ab(
            Box::new(FT::new(5.0).unwrap()),
            Box::new(FI::new(3.0).unwrap()),
        );
        let mut p: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        p.insert("b".into(), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::with_extensions(comps, 2.0, 0, None, Some(p)).unwrap();
        sch.step(0.0, Some(&ev("a", 0.0))).unwrap();
        sch.step(4.0, Some(&ev("b", 4.0))).unwrap();
        let out = sch.step(5.0, Some(&ev("b", 5.0))).unwrap();
        assert_eq!(out.reinforcer.as_ref().unwrap().label, "SR-");
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
        assert_eq!(delivered(&mut sch, 5.1), Some((5.1, "SR+".into())));
        assert_eq!(delivered(&mut sch, 5.2), None);
    }

    // --- Reinforcers that fall on the same step ----------------------------

    /// Time and label of the reinforcer a time tick at `t` delivers.
    fn delivered(sch: &mut Concurrent, t: f64) -> Option<(f64, String)> {
        let r = sch.step(t, None).unwrap().reinforcer?;
        Some((r.time, r.label))
    }

    #[test]
    fn tick_reinforcers_of_one_step_are_delivered_one_per_step() {
        let mut m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        for key in ["a", "b", "c"] {
            m.insert(key.into(), Box::new(FT::new(5.0).unwrap()));
        }
        let mut sch = Concurrent::new(m, 0.0, 0).unwrap();
        let times: Vec<f64> = [0.0, 5.0, 6.0, 7.0, 8.0, 10.0, 11.0, 12.0, 13.0]
            .into_iter()
            .filter(|&t| delivered(&mut sch, t).is_some())
            .collect();
        // Each FT 5 keeps its own clock, so the second set is due at 10.
        assert_eq!(times, [5.0, 6.0, 7.0, 10.0, 11.0, 12.0]);
    }

    #[test]
    fn deferred_reinforcer_can_be_collected_at_the_same_time() {
        let ft = || Box::new(FT::new(5.0).unwrap());
        let mut sch = Concurrent::new(make_ab(ft(), ft()), 0.0, 0).unwrap();
        assert_eq!(delivered(&mut sch, 0.0), None);
        assert!(delivered(&mut sch, 5.0).is_some());
        assert_eq!(delivered(&mut sch, 5.0), Some((5.0, "SR+".into())));
        assert_eq!(delivered(&mut sch, 5.0), None);
    }

    #[test]
    fn event_reinforcer_goes_first_and_the_tick_reinforcer_waits() {
        let comps = make_ab(
            Box::new(FT::new(5.0).unwrap()),
            Box::new(FR::new(1).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 0.0, 0).unwrap();
        assert_eq!(delivered(&mut sch, 0.0), None);
        // Reinforced responses at 5 and 6 take their steps.
        for t in [5.0, 6.0] {
            let out = sch.step(t, Some(&ev("b", t))).unwrap();
            assert!(out.reinforced);
        }
        assert_eq!(delivered(&mut sch, 6.5), Some((6.5, "SR+".into())));
        assert_eq!(delivered(&mut sch, 7.0), None);
    }

    #[test]
    fn deferred_reinforcer_is_delivered_on_an_unreinforced_response() {
        let comps = make_ab(
            Box::new(FT::new(5.0).unwrap()),
            Box::new(FR::new(2).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 0.0, 0).unwrap();
        assert_eq!(delivered(&mut sch, 0.0), None);
        let got = reinforced_on(&mut sch, &[(4.0, "b"), (5.0, "b"), (6.0, "b"), (7.0, "b")]);
        // 5: the ratio; 6: the FT reinforcer due at 5; 7: the next ratio.
        assert_eq!(got, vec![false, true, true, true]);
    }

    #[test]
    fn delivery_after_cod_defers_the_tick_reinforcer() {
        let comps = make_ab(
            Box::new(FT::new(7.0).unwrap()),
            Box::new(FT::new(5.0).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 2.0, 0).unwrap();
        // The FT 5 reinforcer is held at 5.5 and delivered at 7.6, the
        // step on which FT 7 pays too.
        let got = reinforced_on(&mut sch, &[(0.0, "a"), (5.5, "b"), (7.6, "b")]);
        assert_eq!(got, vec![false, false, true]);
        assert_eq!(delivered(&mut sch, 8.0), Some((8.0, "SR+".into())));
        assert_eq!(delivered(&mut sch, 9.0), None);
    }

    #[test]
    fn deferred_reinforcer_on_a_hold_step_records_the_hold() {
        let ft = || Box::new(FT::new(5.0).unwrap());
        let mut m: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        m.insert("a".into(), ft());
        m.insert("b".into(), Box::new(FR::new(1).unwrap()));
        m.insert("c".into(), ft());
        let mut sch = Concurrent::new(m, 2.0, 0).unwrap();
        sch.step(0.0, Some(&ev("a", 0.0))).unwrap();
        assert!(delivered(&mut sch, 5.0).is_some());
        // The switch to b holds the FR 1 reinforcer; c's is delivered.
        let out = sch.step(5.5, Some(&ev("b", 5.5))).unwrap();
        assert_eq!(out.reinforcer.as_ref().unwrap().time, 5.5);
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
        assert_eq!(delivered(&mut sch, 6.0), None);
    }

    #[test]
    fn net_outcome_of_a_punished_reinforcer_defers_the_tick_reinforcer() {
        let comps = make_ab(
            Box::new(FT::new(5.0).unwrap()),
            Box::new(FR::new(1).unwrap()),
        );
        let mut p: IndexMap<String, Box<dyn Schedule>> = IndexMap::new();
        p.insert("b".into(), Box::new(FR::new(1).unwrap()));
        let mut sch = Concurrent::with_extensions(comps, 0.0, 0, None, Some(p)).unwrap();
        assert_eq!(delivered(&mut sch, 0.0), None);
        let out = sch.step(5.0, Some(&ev("b", 5.0))).unwrap();
        assert_eq!(out.reinforcer.as_ref().unwrap().label, "SR0");
        assert_eq!(delivered(&mut sch, 5.1), Some((5.1, "SR+".into())));
    }

    #[test]
    fn reset_and_restart_clear_deferred_reinforcers() {
        let ft = || Box::new(FT::new(5.0).unwrap());
        let mut sch = Concurrent::new(make_ab(ft(), ft()), 0.0, 0).unwrap();
        assert_eq!(delivered(&mut sch, 0.0), None);
        assert!(delivered(&mut sch, 5.0).is_some());
        sch.reset();
        assert_eq!(delivered(&mut sch, 0.0), None);
        assert!(delivered(&mut sch, 5.0).is_some());
        sch.restart(0.0, true);
        assert_eq!(delivered(&mut sch, 0.0), None);
    }

    #[test]
    fn responses_inside_cod_still_reach_dro() {
        let comps = make_ab(
            Box::new(FR::new(100).unwrap()),
            Box::new(DRO::new(2.0, DroMode::Momentary).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 1.0, 0).unwrap();
        sch.step(0.0, Some(&ev("a", 0.0))).unwrap();
        // The b response at 2.0 lands on the DRO boundary inside COD.
        assert!(!sch.step(2.0, Some(&ev("b", 2.0))).unwrap().reinforced);
        sch.step(3.5, None).unwrap();
        // [2, 4) contains the b response at 2.0, so DRO must not pay at 4.0.
        assert!(!sch.step(4.0, None).unwrap().reinforced);
        // The DRO reinforcer set up at 2.0 is collected by the next b response.
        assert!(sch.step(4.5, Some(&ev("b", 4.5))).unwrap().reinforced);
    }

    #[test]
    fn held_ratio_reinforcer_restarts_count_after_delivery() {
        let comps = make_two(Box::new(FR::new(1).unwrap()), Box::new(FR::new(2).unwrap()));
        let mut sch = Concurrent::new(comps, 10.0, 0).unwrap();
        sch.step(0.0, Some(&ev("left", 0.0))).unwrap();
        sch.step(1.0, Some(&ev("right", 1.0))).unwrap();
        // Ratio completed inside COD: held, not delivered.
        let out = sch.step(1.5, Some(&ev("right", 1.5))).unwrap();
        assert!(!out.reinforced);
        assert_eq!(out.meta.get("cod_suppressed"), Some(&MetaValue::Bool(true)));
        // First response after COD collects it.
        assert!(sch.step(12.0, Some(&ev("right", 12.0))).unwrap().reinforced);
        // The count then restarts: two fresh responses are needed.
        assert!(!sch.step(12.1, Some(&ev("right", 12.1))).unwrap().reinforced);
        assert!(sch.step(12.2, Some(&ev("right", 12.2))).unwrap().reinforced);
    }

    #[test]
    fn reset_clears_held_reinforcers() {
        let comps = make_ab(
            Box::new(FR::new(100).unwrap()),
            Box::new(FT::new(5.0).unwrap()),
        );
        let mut sch = Concurrent::new(comps, 2.0, 0).unwrap();
        sch.step(0.0, Some(&ev("a", 0.0))).unwrap();
        assert!(!sch.step(5.5, Some(&ev("b", 5.5))).unwrap().reinforced); // queued
        sch.reset();
        // Fresh session: no queued reinforcer to collect on b.
        assert!(!sch.step(0.0, Some(&ev("b", 0.0))).unwrap().reinforced);
    }
}
