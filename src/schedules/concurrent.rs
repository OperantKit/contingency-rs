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
//! with the programmed reinforcer kept until collected.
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
//! (and at that response's timestamp). Responses `1..frco-1` on the
//! new operandum are not yet "a changeover" and are therefore not
//! gated; reinforcement on those early responses is allowed. A response
//! on any other operandum breaks the run: with three or more operanda,
//! the responses on one new operandum do not count toward a switch to
//! another.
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
//! Herrnstein, R. J. (1961). Relative and absolute strength of
//! response as a function of frequency of reinforcement. *Journal of
//! the Experimental Analysis of Behavior*, 4(3), 267-272.
//! <https://doi.org/10.1901/jeab.1961.4-267>

#[allow(unused_imports)]
use crate::prelude::*;

use alloc::collections::VecDeque;

use crate::schedules::own_reinforcers::OwnReinforcers;
use crate::{
    constants::TIME_TOL,
    errors::ContingencyError,
    helpers::checks::{check_event, check_time},
    schedule::Schedule,
    schedules::tracked::Tracked,
    types::{MetaValue, Outcome, Reinforcer, ResponseEvent},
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

impl ChangeoverPunish {
    fn tracked(self) -> TrackedChangeoverPunish {
        match self {
            Self::All(s) => TrackedChangeoverPunish::All(Tracked::new(s)),
            Self::Directional(map) => TrackedChangeoverPunish::Directional(tracked(map)),
        }
    }
}

/// [`ChangeoverPunish`] as held by a [`Concurrent`].
enum TrackedChangeoverPunish {
    All(Tracked),
    Directional(IndexMap<(String, String), Tracked>),
}

impl TrackedChangeoverPunish {
    fn schedules_mut(&mut self) -> Vec<&mut Tracked> {
        match self {
            Self::All(s) => vec![s],
            Self::Directional(map) => map.values_mut().collect(),
        }
    }
}

fn tracked<K: core::hash::Hash + Eq>(map: IndexMap<K, Box<dyn Schedule>>) -> IndexMap<K, Tracked> {
    map.into_iter().map(|(k, s)| (k, Tracked::new(s))).collect()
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
    components: IndexMap<String, Tracked>,
    cod: f64,
    frco: u32,
    cod_directional: Option<IndexMap<(String, String), f64>>,
    punish: Option<IndexMap<String, Tracked>>,
    punish_changeover: Option<TrackedChangeoverPunish>,
    last_operandum: Option<String>,
    switch_time: Option<f64>,
    active_cod: f64,
    /// Operandum of the FRCO run in progress.
    new_operandum: Option<String>,
    consecutive_new_count: u32,
    last_now: Option<f64>,
    /// Reinforcers held by the compound (components without a
    /// [`Schedule::probe_response`]), per operandum, oldest first.
    pending: IndexMap<String, VecDeque<Reinforcer>>,
    /// Reinforced tick-side outcomes not delivered yet, oldest first.
    deferred: VecDeque<Outcome>,
    /// The last reinforcers of the components, by their index.
    own: OwnReinforcers,
    /// The components that produced a reinforcer on the current step.
    produced: Vec<usize>,
}

impl core::fmt::Debug for Concurrent {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Concurrent")
            .field("components", &self.components.keys().collect::<Vec<_>>())
            .field("cod", &self.cod)
            .field("frco", &self.frco)
            .field(
                "cod_directional",
                &self
                    .cod_directional
                    .as_ref()
                    .map(|m| m.keys().collect::<Vec<_>>()),
            )
            .field(
                "punish",
                &self.punish.as_ref().map(|m| m.keys().collect::<Vec<_>>()),
            )
            .field(
                "punish_changeover",
                &self.punish_changeover.as_ref().map(|c| match c {
                    TrackedChangeoverPunish::All(_) => vec![("*".to_string(), "*".to_string())],
                    TrackedChangeoverPunish::Directional(m) => m.keys().cloned().collect(),
                }),
            )
            .field("last_operandum", &self.last_operandum)
            .field("switch_time", &self.switch_time)
            .field("active_cod", &self.active_cod)
            .field("new_operandum", &self.new_operandum)
            .field("consecutive_new_count", &self.consecutive_new_count)
            .field("last_now", &self.last_now)
            .field("pending", &self.pending)
            .field("deferred", &self.deferred)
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
    ///   the first response after the COD. `0.0` disables COD. Must be
    ///   `>= 0` and finite.
    /// * `frco` — fixed-ratio changeover: number of consecutive responses on
    ///   a new operandum required for the switch to count as a
    ///   changeover. `0` treats every switch as immediate.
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

        Ok(Self {
            own: OwnReinforcers::new(components.len()),
            produced: Vec::new(),
            components: tracked(components),
            cod,
            frco,
            cod_directional,
            punish: punish.map(tracked),
            punish_changeover: None,
            last_operandum: None,
            switch_time: None,
            active_cod: cod,
            new_operandum: None,
            consecutive_new_count: 0,
            last_now: None,
            pending: IndexMap::default(),
            deferred: VecDeque::new(),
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
            if map.is_empty() {
                self.punish_changeover = None;
                return Ok(self);
            }
            for (from_op, to_op) in map.keys() {
                if from_op == to_op {
                    return Err(ContingencyError::Config(format!(
                        "Concurrent changeover punishment rejects self-transition ({from_op:?}, {to_op:?})"
                    )));
                }
                for op in [from_op, to_op] {
                    if !self.components.contains_key(op) {
                        let mut known: Vec<&str> =
                            self.components.keys().map(|s| s.as_str()).collect();
                        known.sort_unstable();
                        return Err(ContingencyError::Config(format!(
                            "Concurrent changeover punishment references unknown operandum {op:?}; known operanda: {known:?}"
                        )));
                    }
                }
            }
        }
        self.punish_changeover = Some(punish.tracked());
        Ok(self)
    }

    /// The configured changeover delay.
    pub fn cod(&self) -> f64 {
        self.cod
    }

    /// The configured fixed-ratio changeover.
    pub fn frco(&self) -> u32 {
        self.frco
    }

    /// The set of component keys in insertion order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.components.keys().map(|s| s.as_str())
    }

    /// Step `component` with `event` while COD gates its operandum.
    ///
    /// For components with a [`Schedule::probe_response`] the response
    /// is first tried on a clone. If the clone would reinforce, the real
    /// component only receives a time tick, so the reinforcer stays set
    /// up (and its next interval or ratio does not start) until the
    /// first response after the COD. Any other component receives the
    /// response as usual and a reinforcer it produces is queued in
    /// `pending[event.operandum]` for later delivery.
    ///
    /// Returns `(outcome, held)`.
    fn step_gated(
        component: &mut Tracked,
        pending: &mut IndexMap<String, VecDeque<Reinforcer>>,
        now: f64,
        event: &ResponseEvent,
    ) -> Result<(Outcome, bool)> {
        if let Some(would_reinforce) = component.probe_response(now, event) {
            if would_reinforce? {
                component.step(now, None)?;
                return Ok((Outcome::empty(), true));
            }
            return Ok((component.step(now, Some(event))?, false));
        }
        let out = component.step(now, Some(event))?;
        if out.reinforced {
            if let Some(reinforcer) = out.reinforcer {
                pending
                    .entry(event.operandum.clone())
                    .or_default()
                    .push_back(reinforcer);
                return Ok((Outcome::empty(), true));
            }
        }
        Ok((out, false))
    }

    /// Deliver the oldest reinforcer held by `Concurrent` on
    /// `operandum`. Called for an ungated response. If the component
    /// reinforced on this response too, that reinforcer joins the back
    /// of the queue, so each response delivers at most one reinforcer.
    fn deliver_pending(&mut self, operandum: &str, now: f64, outcome: Outcome) -> Outcome {
        let Some(queue) = self.pending.get_mut(operandum) else {
            return outcome;
        };
        queue.extend(outcome.reinforcer);
        let held = queue.pop_front().expect("pending queues are never empty");
        if queue.is_empty() {
            self.pending.shift_remove(operandum);
        }
        Outcome::reinforced(Reinforcer { time: now, ..held })
    }

    /// Advance all components. Only `event_operandum` receives `event`;
    /// the rest receive `None`, and a reinforcer they produce joins the
    /// back of `deferred`. Returns the outcome of the event-matched
    /// component (empty without an event) and a flag indicating whether
    /// that component set up a reinforcer which COD is holding back
    /// (only when `gated`).
    fn advance_components(
        &mut self,
        now: f64,
        event: Option<&ResponseEvent>,
        gated: bool,
    ) -> Result<(Outcome, bool)> {
        // What earlier steps left over is delivered at `now` at the
        // earliest.
        for r in self
            .deferred
            .iter_mut()
            .filter_map(|o| o.reinforcer.as_mut())
        {
            r.time = now;
        }

        let mut event_outcome = Outcome::empty();
        let mut held = false;
        self.produced.clear();
        for (index, (key, component)) in self.components.iter_mut().enumerate() {
            match event.filter(|ev| &ev.operandum == key) {
                Some(ev) if gated => {
                    let waiting = self.pending.get(key).map_or(0, VecDeque::len);
                    (event_outcome, held) =
                        Self::step_gated(component, &mut self.pending, now, ev)?;
                    if self.pending.get(key).map_or(0, VecDeque::len) > waiting {
                        self.produced.push(index);
                    }
                }
                Some(ev) => {
                    event_outcome = component.step(now, Some(ev))?;
                    if event_outcome.reinforced {
                        self.produced.push(index);
                    }
                }
                None => {
                    let out = component.step(now, None)?;
                    if out.reinforced {
                        self.deferred.push_back(produced_on(out, key));
                        self.produced.push(index);
                    }
                }
            }
        }
        Ok((event_outcome, held))
    }

    /// Resolve the COD to arm for a switch `from_op -> to_op`. Uses
    /// the directional override when present; otherwise the base.
    fn resolve_cod(&self, from_op: &str, to_op: &str) -> f64 {
        if let Some(map) = self.cod_directional.as_ref() {
            if let Some(v) = map.get(&(from_op.to_string(), to_op.to_string())) {
                return *v;
            }
        }
        self.cod
    }

    /// Reject a response on an operandum that has no component.
    fn check_operandum(&self, operandum: &str) -> Result<()> {
        if self.components.contains_key(operandum) {
            return Ok(());
        }
        let mut known: Vec<&str> = self.components.keys().map(|s| s.as_str()).collect();
        known.sort_unstable();
        Err(ContingencyError::Config(format!(
            "Response event references unknown operandum {operandum:?}; \
             known operanda: {known:?}"
        )))
    }

    /// Update changeover bookkeeping for a response at `operandum`.
    /// Returns the operandum switched from when this response confirms
    /// a changeover.
    fn register_event(&mut self, operandum: &str, now: f64) -> Option<String> {
        match self.last_operandum.as_deref() {
            None => {
                // First response ever: not a changeover.
                self.last_operandum = Some(operandum.to_string());
                self.consecutive_new_count = 0;
                None
            }
            Some(last) if last == operandum => {
                // Stayed on the same operandum: reset streak.
                self.new_operandum = None;
                self.consecutive_new_count = 0;
                None
            }
            Some(_) => {
                // Differs from previously confirmed operandum.
                if self.frco == 0 {
                    // Immediate changeover.
                    let from_op = self.last_operandum.clone().unwrap();
                    self.switch_time = Some(now);
                    self.active_cod = self.resolve_cod(&from_op, operandum);
                    self.last_operandum = Some(operandum.to_string());
                    self.consecutive_new_count = 0;
                    Some(from_op)
                } else {
                    // Build the streak; only confirm on the frco-th
                    // response in a row on this operandum.
                    if self.new_operandum.as_deref() != Some(operandum) {
                        self.new_operandum = Some(operandum.to_string());
                        self.consecutive_new_count = 0;
                    }
                    self.consecutive_new_count += 1;
                    if self.consecutive_new_count >= self.frco {
                        let from_op = self.last_operandum.clone().unwrap();
                        self.switch_time = Some(now);
                        self.active_cod = self.resolve_cod(&from_op, operandum);
                        self.last_operandum = Some(operandum.to_string());
                        self.new_operandum = None;
                        self.consecutive_new_count = 0;
                        Some(from_op)
                    } else {
                        None
                    }
                }
            }
        }
    }

    /// Forget the changeover bookkeeping and the undelivered reinforcers.
    fn clear_changeover(&mut self) {
        self.last_operandum = None;
        self.switch_time = None;
        self.active_cod = self.cod;
        self.new_operandum = None;
        self.consecutive_new_count = 0;
        self.last_now = None;
        self.pending.clear();
        self.deferred.clear();
        self.own.clear();
    }

    /// Is reinforcement on `operandum` currently COD-gated?
    fn cod_active(&self, operandum: &str, now: f64) -> bool {
        if self.active_cod <= 0.0 {
            return false;
        }
        let Some(switch_time) = self.switch_time else {
            return false;
        };
        let Some(ref last) = self.last_operandum else {
            return false;
        };
        if last != operandum {
            return false;
        }
        (now - switch_time) < self.active_cod - TIME_TOL
    }
}

/// `outcome` with the operandum whose component produced its reinforcer. A
/// component that is itself a `Concurrent` has named one of its own.
fn produced_on(outcome: Outcome, operandum: &str) -> Outcome {
    outcome.with_meta("operandum", MetaValue::Str(operandum.to_string()))
}

impl Concurrent {
    fn step_components(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        check_time(now, self.last_now)?;
        check_event(now, event)?;
        if let Some(event) = event {
            self.check_operandum(&event.operandum)?;
        }
        self.last_now = Some(now);

        let Some(event) = event else {
            // Pure tick: advance every component. A time-based
            // component may fire; no changeover is involved.
            self.advance_components(now, None, false)?;
            // Also advance punishment components' clocks on pure ticks.
            if let Some(punish) = self.punish.as_mut() {
                for p in punish.values_mut() {
                    let _ = p.step(now, None)?;
                }
            }
            if let Some(cp) = self.punish_changeover.as_mut() {
                for p in cp.schedules_mut() {
                    let _ = p.step(now, None)?;
                }
            }
            return Ok(self.deferred.pop_front().unwrap_or_default());
        };

        let operandum = event.operandum.clone();

        // Update changeover bookkeeping. This happens before gating so
        // that the response which completes a changeover is itself
        // covered by the COD window it opens (Catania, 1963).
        let changeover_from = self.register_event(&operandum, now);
        let gated = self.cod_active(&operandum, now);

        // Step components; only the matched one sees the event. Under
        // COD, a reinforcer the matched component would deliver is held
        // until the first response after the COD (Herrnstein, 1961).
        let (outcome, held) = self.advance_components(now, Some(event), gated)?;
        let outcome = if gated {
            outcome
        } else {
            self.deliver_pending(&operandum, now, outcome)
        };

        // Advance punishment schedules; only the matched operandum's
        // punisher receives the event, the rest receive a tick.
        // A changeover punisher receives the response only when it
        // confirms a changeover in its direction. Every punisher that
        // fires on this response adds its magnitude.
        let mut punishers: Vec<Reinforcer> = Vec::new();
        if let Some(punish) = self.punish.as_mut() {
            for (key, p) in punish.iter_mut() {
                if key == &operandum {
                    let out = p.step(now, Some(event))?;
                    if out.reinforced {
                        punishers.extend(out.reinforcer);
                    }
                } else {
                    let _ = p.step(now, None)?;
                }
            }
        }
        let mut changeover_punished = false;
        if let Some(cp) = self.punish_changeover.as_mut() {
            let mut fire = |p: &mut Tracked, hit: bool| -> Result<()> {
                if hit {
                    let out = p.step(now, Some(event))?;
                    if out.reinforced {
                        changeover_punished = true;
                        punishers.extend(out.reinforcer);
                    }
                } else {
                    let _ = p.step(now, None)?;
                }
                Ok(())
            };
            match cp {
                TrackedChangeoverPunish::All(p) => fire(p, changeover_from.is_some())?,
                TrackedChangeoverPunish::Directional(map) => {
                    for ((from_op, to_op), p) in map.iter_mut() {
                        let hit = changeover_from.as_deref() == Some(from_op.as_str())
                            && to_op == &operandum;
                        fire(p, hit)?;
                    }
                }
            }
        }
        let punish_outcome: Option<Reinforcer> = punishers.first().map(|first| Reinforcer {
            time: first.time,
            magnitude: punishers.iter().map(|r| r.magnitude).sum(),
            label: first.label.clone(),
        });

        let cod_suppressed = held;
        let base_fired = outcome.reinforced;
        let punisher_fired = punish_outcome.is_some();

        if cod_suppressed && !punisher_fired {
            // The reinforcer stays held and is not delivered on this
            // response. A tick-side reinforcer is still delivered, with
            // `cod_suppressed` recording the hold.
            if let Some(tick) = self.deferred.pop_front() {
                return Ok(tick.with_meta("cod_suppressed", MetaValue::Bool(true)));
            }
            return Ok(Outcome::empty()
                .with_meta("cod_suppressed", MetaValue::Bool(true))
                .with_meta("operandum", MetaValue::Str(operandum)));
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
            out.meta
                .insert("operandum".to_string(), MetaValue::Str(operandum));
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
            return Ok(out);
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
            out.meta
                .insert("operandum".to_string(), MetaValue::Str(operandum));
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
            return Ok(out);
        }

        if base_fired {
            return Ok(produced_on(outcome, &operandum));
        }
        Ok(self.deferred.pop_front().unwrap_or(outcome))
    }
}

impl Schedule for Concurrent {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        let outcome = self.step_components(now, event)?;
        let punisher_alone = outcome.meta.get("base_fired") == Some(&MetaValue::Bool(false));
        let delivers = match outcome.meta.get("operandum") {
            Some(MetaValue::Str(key)) if outcome.reinforced && !punisher_alone => {
                self.components.get_index_of(key)
            }
            _ => None,
        };
        // A reinforcer is presented when it is delivered. The component took
        // that to be when it produced it.
        for &index in self.produced.iter().filter(|&&i| Some(i) != delivers) {
            self.components[index].last_reinforcer(now, self.own.since(index, now));
        }
        if let Some(index) = delivers {
            self.own.deliver(index, now);
            if !self.produced.contains(&index) {
                self.components[index].last_reinforcer(now, Some(0.0));
            }
        }
        Ok(outcome)
    }

    fn reset(&mut self) {
        for (_, component) in self.components.iter_mut() {
            component.reset();
        }
        if let Some(punish) = self.punish.as_mut() {
            for p in punish.values_mut() {
                p.reset();
            }
        }
        if let Some(cp) = self.punish_changeover.as_mut() {
            for p in cp.schedules_mut() {
                p.reset();
            }
        }
        self.clear_changeover();
    }

    fn restart(&mut self, now: f64, _reinforced: bool) {
        for s in self.components.values_mut() {
            s.restart(now);
        }
        for s in self.punish.iter_mut().flat_map(|m| m.values_mut()) {
            s.restart(now);
        }
        if let Some(cp) = self.punish_changeover.as_mut() {
            for s in cp.schedules_mut() {
                s.restart(now);
            }
        }
        self.clear_changeover();
    }

    fn activate(&mut self, now: f64, since_reinforcer: Option<f64>) {
        self.own.hear(now, since_reinforcer);
        for (index, s) in self.components.values_mut().enumerate() {
            s.activate(now, self.own.since(index, now));
        }
        for s in self.punish.iter_mut().flat_map(|m| m.values_mut()) {
            s.activate(now, since_reinforcer);
        }
        if let Some(cp) = self.punish_changeover.as_mut() {
            for s in cp.schedules_mut() {
                s.activate(now, since_reinforcer);
            }
        }
    }

    fn tells_set_up(&self) -> bool {
        self.components.values().all(|s| s.tells_set_up())
    }

    /// Not with a changeover requirement, which can hold the reinforcer for
    /// a response.
    fn needs_no_response(&self) -> bool {
        self.cod == 0.0
            && self.frco == 0
            && self.cod_directional.is_none()
            && self.components.values().any(|s| s.needs_no_response())
    }

    /// A reinforcer that waits for the next step because another one came
    /// first is on its way too.
    fn is_delaying(&self) -> bool {
        !self.deferred.is_empty() || self.components.values().any(|s| s.is_delaying())
    }

    fn cancel_set_up(&mut self, now: f64) {
        self.pending.clear();
        self.deferred.clear();
        for s in self.components.values_mut() {
            s.cancel_set_up(now);
        }
    }

    fn last_reinforcer(&mut self, now: f64, since: Option<f64>) {
        self.own.hear(now, since);
        for (index, s) in self.components.values_mut().enumerate() {
            s.last_reinforcer(now, self.own.since(index, now));
        }
        for s in self.punish.iter_mut().flat_map(|m| m.values_mut()) {
            s.last_reinforcer(now, since);
        }
        if let Some(cp) = self.punish_changeover.as_mut() {
            for s in cp.schedules_mut() {
                s.last_reinforcer(now, since);
            }
        }
    }

    fn leave(&mut self, now: f64) {
        for s in self.components.values_mut() {
            s.leave(now);
        }
        for s in self.punish.iter_mut().flat_map(|m| m.values_mut()) {
            s.leave(now);
        }
        if let Some(cp) = self.punish_changeover.as_mut() {
            for s in cp.schedules_mut() {
                s.leave(now);
            }
        }
    }

    fn pass_over(&mut self, now: f64) -> Result<()> {
        for s in self.components.values_mut() {
            s.pass_over(now)?;
        }
        for s in self.punish.iter_mut().flat_map(|m| m.values_mut()) {
            s.pass_over(now)?;
        }
        if let Some(cp) = self.punish_changeover.as_mut() {
            for s in cp.schedules_mut() {
                s.pass_over(now)?;
            }
        }
        Ok(())
    }

    fn other_reinforcer(&mut self) {
        self.own.clear();
        for s in self.components.values_mut() {
            s.other_reinforcer();
        }
        for s in self.punish.iter_mut().flat_map(|m| m.values_mut()) {
            s.other_reinforcer();
        }
        if let Some(cp) = self.punish_changeover.as_mut() {
            for s in cp.schedules_mut() {
                s.other_reinforcer();
            }
        }
    }

    fn start_over(&mut self) {
        for s in self.components.values_mut() {
            s.start_over();
        }
    }
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedules::{
        differential::{DroMode, DRO},
        interval::FI,
        ratio::FR,
        time_based::FT,
    };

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
        assert!(out.reinforced);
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
        assert!(sch.step(0.1, Some(&ev("right", 0.1))).unwrap().reinforced);
        assert!(sch.step(0.2, Some(&ev("right", 0.2))).unwrap().reinforced);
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
        assert!(out.reinforced);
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
                assert_eq!(out.reinforced, !held);
                held
            })
            .collect()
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
