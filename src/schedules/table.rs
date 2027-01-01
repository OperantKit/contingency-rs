//! How schedules inside one another are run.
//!
//! A compound schedule and everything inside it stand in one [`Table`], a
//! row for each schedule. The rows hold what the types decide (a [`Rule`]
//! for each compound, the schedule itself for a simple one); the table
//! decides who is asked and in what order.
//!
//! # The call stack
//!
//! A rule does not call the schedules inside it. It returns
//! [`Next::Ask`] and is entered again with the answer, and the table keeps
//! the rules that wait for an answer in a list. Notes between steps
//! ([`Note`]) go through a list as well, and the rows of a table are
//! dropped one after the other. How deep schedules may be nested therefore
//! depends on the memory, not on the size of the call stack.
//!
//! # Steps that are left out
//!
//! Most steps change nothing: an FR 50 matters at the fiftieth response, an
//! FI 30 s after thirty seconds. Every row knows the earliest time and the
//! number of responses before which nothing can happen inside it
//! ([`Wake`]), and the table does not enter it before. It writes down how
//! many steps it left out ([`Missed`]) and hands that on when it enters the
//! row the next time. [`Wake`] may be too early, which costs a visit; it
//! must never be too late.
//!
//! # Restarts at one moment
//!
//! When an [`crate::schedules::Alternative`] inside others delivers a
//! reinforcer, each of them starts what is inside it again at the same
//! moment. The second restart does nothing that the first has not done, so
//! the table holds restarts back until the end of the step, puts them
//! together and tells them from the outside inwards, each row once
//! ([`Waiting`]).

#[allow(unused_imports)]
use crate::prelude::*;

use alloc::collections::{BTreeMap, BinaryHeap};
use core::any::Any;
use core::ops::Range;

use crate::constants::{MAX_TRIALS_PER_STEP, TIME_TOL};
use crate::helpers::checks::{check_event, check_time};
use crate::schedule::{Schedule, Wake};
use crate::schedules::second_order::UNIT_COMPLETION_OPERANDUM;
use crate::types::{MetaValue, Outcome, Reinforcer, ResponseEvent};
use crate::Result;

/// So many operanda are counted apart. A response on any other is never
/// left out.
const COUNTED: usize = 8;

/// No schedule in this place.
const NOBODY: u32 = u32::MAX;

/// Steps that a schedule was not told about.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Missed {
    any: bool,
    /// When the last of them was, on the schedule's clock.
    pub(crate) last: f64,
    /// The responses among them, by operandum.
    responses: [u32; COUNTED],
}

impl Missed {
    /// The same steps on a clock that stands at `last`.
    pub(crate) fn at(self, last: f64) -> Self {
        Self { last, ..self }
    }

    /// The same steps for a schedule that takes the responses on one
    /// operandum only, or none.
    pub(crate) fn only(self, operandum: Option<Counted>) -> Self {
        let mut responses = [0; COUNTED];
        if let Some(Counted(i)) = operandum.filter(|o| o.0 < COUNTED) {
            responses[i] = self.responses[i];
        }
        Self { responses, ..self }
    }

    fn total(&self) -> u64 {
        self.responses.iter().map(|&n| u64::from(n)).sum()
    }
}

/// The number of an operandum in its table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Counted(usize);

impl Counted {
    /// Before the rule stands in a table.
    pub(crate) const UNKNOWN: Self = Self(COUNTED);
}

/// The operanda whose responses can be left out until [`Wake::after`]. A
/// response on another needs a visit: it is refused, or it can do something
/// at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Takes(u8);

impl Takes {
    pub(crate) const ALL: Self = Self(u8::MAX);
    pub(crate) const NONE: Self = Self(0);

    pub(crate) fn and(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub(crate) fn has(self, operandum: Counted) -> bool {
        operandum.0 < COUNTED && self.0 >> operandum.0 & 1 == 1
    }

    pub(crate) fn with(self, operandum: Counted) -> Self {
        if operandum.0 < COUNTED {
            Self(self.0 | 1 << operandum.0)
        } else {
            self
        }
    }
}

/// What a schedule is told between steps. Each stands for the method of
/// [`Schedule`] of the same name.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Note {
    Reset,
    /// `times`: so many restarts at this moment. `pass`: after
    /// [`Note::PassOver`] at `now`.
    Restart {
        now: f64,
        unused: bool,
        times: u32,
        pass: bool,
    },
    Activate(f64, Option<f64>),
    LastReinforcer(f64, Option<f64>),
    Leave(f64),
    PassOver(f64),
    OtherReinforcer,
    StartOver,
    CancelSetUp(f64),
}

/// The response of a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Response {
    /// The one the table was given.
    Given,
    /// The completion of a unit of a second-order schedule.
    Unit,
}

/// What a rule does next.
pub(crate) enum Next {
    /// Step the schedule in this place at this time, and enter the rule
    /// again with its answer.
    Ask(usize, f64, Option<Response>),
    /// The answer is in [`At::said`]. An outcome is large, and there it is
    /// not moved from hand to hand.
    Said,
}

/// The `meta` of a step at which nothing happens. An outer schedule writes
/// first and has the last word.
pub(crate) struct Labels(BTreeMap<String, MetaValue>);

impl Labels {
    pub(crate) fn add(&mut self, key: &str, value: impl FnOnce() -> MetaValue) {
        if !self.0.contains_key(key) {
            self.0.insert(key.to_string(), value());
        }
    }

    pub(crate) fn add_all(&mut self, labels: BTreeMap<String, MetaValue>) {
        if self.0.is_empty() {
            self.0 = labels;
            return;
        }
        for (key, value) in labels {
            self.0.entry(key).or_insert(value);
        }
    }
}

/// Whether a reinforcer is on its way ([`Schedule::is_delaying`]).
pub(crate) enum Delay {
    Yes,
    No,
    /// It is if it is for one of the schedules in these places.
    Inside(Range<usize>),
}

/// What a compound type decides.
///
/// While a rule is entered it is out of its table, so it can ask the table
/// about the schedules inside.
pub(crate) trait Rule: Send + Any {
    /// Go on with a step. `place` counts the times the rule was entered in
    /// this step; `said` is the answer it asked for, `None` the first time.
    fn step(&mut self, place: usize, said: Option<Outcome>, at: &mut At<'_>) -> Result<Next>;

    /// Take a note, and pass it on with [`At::say`].
    fn told(&mut self, note: Note, at: &mut At<'_>);

    /// Before a note is taken: bring the rule to the time of the note. To
    /// be asked again after what it said was told, return `true`.
    fn catch_up(&mut self, _note: Note, _at: &mut At<'_>) -> bool {
        false
    }

    /// Whether [`Rule::told`] or [`Rule::catch_up`] asks about the state of
    /// what is inside. It must then have been told everything before.
    fn asks_inside(&self, _note: Note) -> bool {
        false
    }

    /// Whether a second restart at the same moment is not the same as one.
    fn counts_restarts(&self) -> bool {
        false
    }

    /// Whether [`Rule::quiet`] never writes anything, here or inside.
    fn is_silent(&self, _inside: &Inside<'_>) -> bool {
        false
    }

    /// Whether what is left of the last reinforcer goes on after a restart.
    fn keeps_reinforcer(&self) -> bool {
        false
    }

    /// When something can happen here or inside. `now` is the last time
    /// that the rule knows of. A time that is computed goes through
    /// [`early`].
    fn wake(&self, now: f64, inside: &Inside<'_>) -> Wake;

    fn takes(&self, inside: &Inside<'_>) -> Takes;

    /// Both of the above, which are asked for together at every visit: one
    /// virtual call does for two.
    fn look(&self, now: f64, inside: &Inside<'_>) -> (Wake, Takes) {
        (self.wake(now, inside), self.takes(inside))
    }

    /// The part of the steps left out that the schedule in `place` would
    /// have been asked for.
    fn missed(&mut self, place: usize, missed: Missed) -> Option<Missed>;

    /// Write what a step at `now` says when nothing happens. Returns the
    /// schedule inside that goes on writing, and its time.
    fn quiet(&self, now: f64, operandum: Option<&str>, labels: &mut Labels)
        -> Option<(usize, f64)>;

    fn delay(&self, _inside: &Inside<'_>) -> Delay {
        Delay::No
    }

    fn needs_no_response(&self, _inside: &Inside<'_>) -> bool {
        false
    }

    /// The places of the schedules that have to tell whether a reinforcer
    /// is set up for this one to tell it; `None` if it cannot.
    fn tells_set_up(&self) -> Option<Range<usize>> {
        None
    }

    fn state(&self) -> BTreeMap<String, MetaValue> {
        BTreeMap::new()
    }

    /// Ask the table for the numbers of the operanda that the rule names.
    fn number(&mut self, _number: &mut dyn FnMut(&str) -> Counted) {}

    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/// The schedules inside a row, as its rule sees them.
pub(crate) struct Inside<'t> {
    rows: &'t [Row],
    places: &'t [u32],
}

impl Inside<'_> {
    fn row(&self, place: usize) -> &Row {
        &self.rows[self.places[place] as usize]
    }

    pub(crate) fn len(&self) -> usize {
        self.places.len()
    }

    pub(crate) fn is_silent(&self, place: usize) -> bool {
        self.row(place).silent
    }

    pub(crate) fn wake(&self, place: usize) -> Wake {
        self.row(place).wake
    }

    pub(crate) fn takes(&self, place: usize) -> Takes {
        self.row(place).takes
    }

    pub(crate) fn needs_no_response(&self, place: usize) -> bool {
        self.row(place).needs_no_response
    }
}

enum Kind {
    Simple(Box<dyn Schedule>),
    /// `None` while the rule is entered.
    Compound(Option<Box<dyn Rule>>),
}

struct Row {
    kind: Kind,
    /// The rows inside, all of them before this one.
    inside: Vec<u32>,
    /// For each of them: whether it has not been stepped since it was
    /// built, reset, restarted or last reinforced. The interval it has
    /// drawn is then not used up, and a restart times the same one again.
    unused: Vec<bool>,
    missed: Missed,
    wake: Wake,
    takes: Takes,
    needs_no_response: bool,
    /// [`Rule::is_silent`].
    silent: bool,
    waiting: Option<Waiting>,
    /// The time of the last note, if that was [`Note::Leave`] and nothing has
    /// happened since. A restart takes leave at every level on its way in.
    left: Option<f64>,
}

impl Row {
    /// The end of what the rule was taken out for.
    #[inline]
    fn put_back(&mut self, rule: Box<dyn Rule>) {
        if let Kind::Compound(place) = &mut self.kind {
            *place = Some(rule);
        }
    }
}

/// Notes held back until the end of the step. They begin with a restart, and
/// all are of the moment `now`.
struct Waiting {
    now: f64,
    /// First [`Note::PassOver`].
    pass: bool,
    unused: bool,
    times: u32,
    /// What came between the restarts. Few have it, and it would make every
    /// row larger.
    between: Option<Box<Betweens>>,
    /// After the restarts [`Note::OtherReinforcer`],
    other: bool,
    /// [`Note::LastReinforcer`]
    last: Option<Option<f64>>,
    /// and [`Note::Activate`].
    activate: Option<Option<f64>>,
}

#[derive(Default)]
struct Betweens {
    /// The first [`Note::Activate`] between the restarts: a clock that had not
    /// begun began there.
    began: Option<Between>,
    /// The last note between the restarts, after `began`, that says when the
    /// last reinforcer came: what is left of that one goes on after a restart.
    heard: Option<Between>,
}

/// A note between restarts.
#[derive(Clone, Copy)]
struct Between {
    note: Note,
    /// So many restarts came before.
    after: u32,
    /// [`Note::OtherReinforcer`] did as well.
    other: bool,
}

impl Waiting {
    fn new(now: f64, unused: bool, times: u32, pass: bool) -> Self {
        Self {
            now,
            pass,
            unused,
            times,
            between: None,
            other: false,
            last: None,
            activate: None,
        }
    }

    /// Hold `note` back as well. Returns whether that is possible.
    ///
    /// `keeps`: [`Table::keeps_reinforcer`].
    fn add(&mut self, note: Note, keeps: bool) -> bool {
        match note {
            // It does nothing after a restart at the same moment, so it can
            // go first.
            Note::PassOver(now) if now == self.now => self.pass = true,
            Note::Restart {
                now, times, pass, ..
            } if now == self.now => {
                self.pass |= pass;
                let last = self
                    .last
                    .take()
                    .map(|since| Note::LastReinforcer(now, since));
                let activate = self.activate.take().map(|since| Note::Activate(now, since));
                let began = self.between.as_ref().is_some_and(|b| b.began.is_some());
                let counts = keeps || (activate.is_some() && !began);
                if let Some(note) = activate.or(last).filter(|_| counts) {
                    let between = self.between.get_or_insert_with(Box::default);
                    let new = Some(Between {
                        note,
                        after: self.times,
                        other: self.other,
                    });
                    if activate.is_some() && between.began.is_none() {
                        between.began = new;
                        between.heard = None;
                    } else {
                        between.heard = new;
                    }
                }
                self.times += times;
            }
            Note::OtherReinforcer if self.activate.is_none() => self.other = true,
            Note::LastReinforcer(now, since) if now == self.now && self.activate.is_none() => {
                self.last = Some(since);
            }
            Note::Activate(now, since) if now == self.now => self.activate = Some(since),
            _ => return false,
        }
        true
    }

    /// Say what is held back, in order.
    fn say(&self, mut say: impl FnMut(Note)) {
        if self.pass {
            say(Note::PassOver(self.now));
        }
        let mut done = 0;
        let mut restart_up_to = |times: u32, say: &mut dyn FnMut(Note)| {
            if times > done {
                say(Note::Restart {
                    now: self.now,
                    unused: done > 0 || self.unused,
                    times: times - done,
                    pass: false,
                });
                done = times;
            }
        };
        let between = self.between.as_deref();
        let between = between.map(|between| [&between.began, &between.heard]);
        for between in between.into_iter().flatten().flatten() {
            restart_up_to(between.after, &mut say);
            if between.other {
                say(Note::OtherReinforcer);
            }
            say(between.note);
        }
        restart_up_to(self.times, &mut say);
        if self.other {
            say(Note::OtherReinforcer);
        }
        if let Some(since) = self.last {
            say(Note::LastReinforcer(self.now, since));
        }
        if let Some(since) = self.activate {
            say(Note::Activate(self.now, since));
        }
    }
}

/// A rule that waits for an answer.
struct Frame {
    row: u32,
    entered: usize,
    now: f64,
    response: Option<Response>,
    asked: usize,
}

enum Work {
    Tell(u32, Note),
    /// The rule at this row catches up, at most so often, and takes the note.
    CatchUp(u32, Note, u64),
    Look(u32),
}

/// What the schedule itself says while it sleeps. Nothing of it changes until
/// it wakes, and a copy takes less time than writing it again.
#[derive(Default)]
struct Asleep {
    /// The operandum of the last response left out, or `None` at a step
    /// without one. The component of a concurrent schedule depends on it.
    on: Option<Counted>,
    /// So many steps like that in a row: it is kept from the second on.
    steps: u8,
    meta: BTreeMap<String, MetaValue>,
}

/// A schedule and everything inside it.
pub struct Table {
    /// What is inside a row stands before it; the last row is the schedule
    /// itself.
    rows: Vec<Row>,
    operanda: Vec<String>,
    last_now: Option<f64>,
    /// Steps may have been left out since the last [`Table::settle_all`].
    stepped: bool,
    /// [`Rule::keeps_reinforcer`] of any of them.
    keeps_reinforcer: bool,
    asleep: Asleep,
    given: ResponseEvent,
    number: Counted,
    unit: ResponseEvent,
    frames: Vec<Frame>,
    work: Vec<Work>,
    /// Empty lists for [`At::say`], to use again.
    says: Vec<Vec<(usize, Note)>>,
    waiting: Vec<u32>,
    /// Rows inside that hold notes back while others are told. What is around
    /// a row stands after it, so the largest goes first.
    held: BinaryHeap<u32>,
    /// Rows told since something was held back.
    told: Vec<u32>,
    /// Rows that finished this step, for when something inside changes later.
    done: Vec<u32>,
    /// For tests: enter every row at every step.
    #[cfg(test)]
    pub(crate) every: bool,
}

impl Table {
    /// Put `rule` around `inside`. A schedule that is a table itself gives
    /// up its rows; any other becomes a row of its own.
    pub(crate) fn new<R: Rule>(rule: R, inside: Vec<Option<Box<dyn Schedule>>>) -> Self {
        let mut parts: Vec<Option<Self>> = inside
            .into_iter()
            .map(|schedule| {
                schedule.map(|mut schedule| {
                    schedule
                        .take_table()
                        .unwrap_or_else(|| Self::simple(schedule))
                })
            })
            .collect();
        // The largest keeps its place, so that nesting one more schedule
        // around many does not move them.
        let largest =
            (0..parts.len()).max_by_key(|&i| parts[i].as_ref().map_or(0, |t| t.rows.len()));
        let mut places = vec![NOBODY; parts.len()];
        let mut table = match largest.and_then(|i| Some((i, parts[i].take()?))) {
            Some((i, mut table)) => {
                table.settle_all();
                places[i] = table.root();
                table
            }
            None => Self::empty(),
        };
        for (place, part) in places.iter_mut().zip(parts) {
            if let Some(part) = part {
                *place = table.take_in(part);
            }
        }
        let mut rule: Box<dyn Rule> = Box::new(rule);
        rule.number(&mut |name| table.number(name));
        table.rows.push(Row {
            kind: Kind::Compound(Some(rule)),
            unused: vec![true; places.len()],
            inside: places,
            missed: Missed::default(),
            wake: Wake::EVERY,
            takes: Takes::ALL,
            needs_no_response: false,
            silent: false,
            waiting: None,
            left: None,
        });
        table.last_now = None;
        table.look_at_root();
        table
    }

    fn empty() -> Self {
        Self {
            rows: Vec::new(),
            operanda: Vec::new(),
            last_now: None,
            stepped: false,
            keeps_reinforcer: false,
            asleep: Asleep::default(),
            given: ResponseEvent::on("", 0.0),
            number: Counted::UNKNOWN,
            unit: ResponseEvent::on(UNIT_COMPLETION_OPERANDUM, 0.0),
            frames: Vec::new(),
            work: Vec::new(),
            says: Vec::new(),
            waiting: Vec::new(),
            held: BinaryHeap::new(),
            told: Vec::new(),
            done: Vec::new(),
            #[cfg(test)]
            every: false,
        }
    }

    fn simple(schedule: Box<dyn Schedule>) -> Self {
        let mut table = Self::empty();
        table.rows.push(Row {
            needs_no_response: schedule.needs_no_response(),
            kind: Kind::Simple(schedule),
            inside: Vec::new(),
            unused: Vec::new(),
            missed: Missed::default(),
            wake: Wake::EVERY,
            takes: Takes::ALL,
            silent: true,
            waiting: None,
            left: None,
        });
        table.look(0);
        table
    }

    /// Append the rows of `other` and return its last one.
    fn take_in(&mut self, mut other: Self) -> u32 {
        other.settle_all();
        self.keeps_reinforcer |= other.keeps_reinforcer;
        let first = self.rows.len() as u32;
        for mut row in other.rows {
            for place in row.inside.iter_mut().filter(|p| **p != NOBODY) {
                *place += first;
            }
            if let Kind::Compound(Some(rule)) = &mut row.kind {
                rule.number(&mut |name| self.number(name));
            }
            self.rows.push(row);
            // The numbers of the operanda may have changed.
            self.look(self.root());
        }
        self.root()
    }

    fn root(&self) -> u32 {
        self.rows.len() as u32 - 1
    }

    /// The number of an operandum; the first few get one of their own.
    fn number(&mut self, name: &str) -> Counted {
        if let Some(i) = self.operanda.iter().position(|o| o == name) {
            return Counted(i);
        }
        if self.operanda.len() < COUNTED {
            self.operanda.push(name.to_string());
            return Counted(self.operanda.len() - 1);
        }
        Counted::UNKNOWN
    }

    /// The rule of the schedule itself.
    pub(crate) fn rule<R: Rule>(&self) -> &R {
        match &self.rows[self.root() as usize].kind {
            Kind::Compound(Some(rule)) => rule.as_any().downcast_ref(),
            _ => None,
        }
        .expect("a compound keeps its own rule")
    }

    /// Change the settings of the schedule itself.
    pub(crate) fn change<R: Rule, T>(&mut self, change: impl FnOnce(&mut R) -> T) -> T {
        let root = self.root() as usize;
        let rule = match &mut self.rows[root].kind {
            Kind::Compound(Some(rule)) => rule.as_any_mut().downcast_mut(),
            _ => None,
        };
        let changed = change(rule.expect("a compound keeps its own rule"));
        self.look_at_root();
        changed
    }

    /// Put schedules after the first `n` places of the schedule itself, in
    /// place of what was there.
    pub(crate) fn append(&mut self, n: usize, schedules: Vec<Box<dyn Schedule>>) {
        let mut row = self.rows.pop().expect("a table has a row");
        row.inside.truncate(n);
        row.unused.truncate(n);
        for mut schedule in schedules {
            let part = schedule
                .take_table()
                .unwrap_or_else(|| Self::simple(schedule));
            row.inside.push(self.take_in(part));
            row.unused.push(true);
        }
        self.rows.push(row);
        self.look_at_root();
    }

    /// Put another schedule in a place of the schedule itself.
    pub(crate) fn put(&mut self, place: usize, schedule: Option<Box<dyn Schedule>>) {
        let mut row = self.rows.pop().expect("a table has a row");
        row.inside[place] = match schedule {
            None => NOBODY,
            Some(mut schedule) => {
                let part = schedule
                    .take_table()
                    .unwrap_or_else(|| Self::simple(schedule));
                self.take_in(part)
            }
        };
        row.unused[place] = true;
        self.rows.push(row);
        self.look_at_root();
    }

    /// When the schedule itself was stepped last.
    pub(crate) fn last_now(&self) -> Option<f64> {
        self.last_now
    }

    // -----------------------------------------------------------------
    // What a row knows about the time to come
    // -----------------------------------------------------------------

    fn look_at_root(&mut self) {
        self.asleep.steps = 0;
        let root = self.root();
        let row = &self.rows[root as usize];
        if let Kind::Compound(Some(rule)) = &row.kind {
            // The places left free have no row to ask about.
            let inside = self.inside(root);
            let needs = rule.needs_no_response(&inside);
            let keeps = rule.keeps_reinforcer();
            let silent = rule.is_silent(&inside);
            self.keeps_reinforcer |= keeps;
            let row = &mut self.rows[root as usize];
            (row.needs_no_response, row.silent) = (needs, silent);
        }
        self.look(root);
    }

    fn inside(&self, id: u32) -> Inside<'_> {
        Inside {
            rows: &self.rows,
            places: &self.rows[id as usize].inside,
        }
    }

    /// Work out again when `id` has to be entered.
    fn look(&mut self, id: u32) {
        let row = &self.rows[id as usize];
        let (wake, takes) = match &row.kind {
            Kind::Simple(schedule) => (wake_of(schedule.as_ref()), Takes::ALL),
            Kind::Compound(Some(rule)) => rule.look(row.missed.last, &self.inside(id)),
            // It is entered again, and looks when it has finished.
            Kind::Compound(None) => return,
        };
        let row = &mut self.rows[id as usize];
        (row.wake, row.takes) = (wake, takes);
    }

    /// Whether nothing can happen in `id` at a step.
    #[inline]
    fn sleeps(&self, id: u32, now: f64, response: Option<Response>) -> bool {
        #[cfg(test)]
        if self.every {
            return false;
        }
        let row = &self.rows[id as usize];
        let heard = match response {
            None => false,
            Some(Response::Given) => row.wake.after <= 1 || !row.takes.has(self.number),
            Some(Response::Unit) => true,
        };
        // A trial-based schedule can set the clock of an outcome schedule back.
        row.wake.time > now && row.missed.last <= now && !heard
    }

    /// Leave a step of `id` out.
    #[inline]
    fn leave_out(&mut self, id: u32, now: f64, response: bool) {
        let row = &mut self.rows[id as usize];
        row.missed.any = true;
        row.missed.last = now;
        if response {
            row.missed.responses[self.number.0] += 1;
            if row.wake.after != u64::MAX {
                row.wake.after -= 1;
            }
            // The count must not run over.
            if row.missed.responses[self.number.0] == u32::MAX {
                row.wake = Wake::EVERY;
            }
        }
    }

    /// Hand the steps left out at `id` on by one level.
    #[inline]
    fn settle(&mut self, id: u32) {
        if self.rows[id as usize].missed.any {
            self.settle_missed(id);
        }
    }

    fn settle_missed(&mut self, id: u32) {
        let missed = self.rows[id as usize].missed;
        let row = &mut self.rows[id as usize];
        row.missed = Missed::default().at(missed.last);
        row.left = None;
        if let Kind::Simple(schedule) = &mut self.rows[id as usize].kind {
            schedule.missed(missed.last, missed.total());
            return;
        }
        for place in 0..self.rows[id as usize].inside.len() {
            let row = &mut self.rows[id as usize];
            let child = row.inside[place];
            let Kind::Compound(Some(rule)) = &mut row.kind else {
                unreachable!("a rule is back before its row is entered again")
            };
            let Some(part) = rule.missed(place, missed).filter(|_| child != NOBODY) else {
                continue;
            };
            row.unused[place] = false;
            let child = &mut self.rows[child as usize];
            child.missed.any = true;
            child.missed.last = part.last;
            for (sum, n) in child.missed.responses.iter_mut().zip(part.responses) {
                *sum += n;
            }
            if child.wake.after != u64::MAX {
                child.wake.after = child.wake.after.saturating_sub(part.total());
            }
        }
    }

    fn settle_all(&mut self) {
        if core::mem::take(&mut self.stepped) {
            for id in (0..self.rows.len() as u32).rev() {
                self.settle(id);
            }
        }
    }

    // -----------------------------------------------------------------
    // Questions and notes
    // -----------------------------------------------------------------

    fn delays(&self, id: u32) -> bool {
        let mut ask = vec![id];
        while let Some(id) = ask.pop() {
            let row = &self.rows[id as usize];
            match &row.kind {
                Kind::Simple(schedule) => {
                    if schedule.is_delaying() {
                        return true;
                    }
                }
                Kind::Compound(Some(rule)) => match rule.delay(&self.inside(id)) {
                    Delay::Yes => return true,
                    Delay::No => {}
                    Delay::Inside(places) => {
                        ask.extend(row.inside[places].iter().filter(|p| **p != NOBODY));
                    }
                },
                Kind::Compound(None) => unreachable!("only what is inside is asked"),
            }
        }
        false
    }

    /// Whether `id` and everything inside can tell what is set up.
    fn tells(&self, id: u32) -> bool {
        let mut ask = vec![id];
        while let Some(id) = ask.pop() {
            let row = &self.rows[id as usize];
            match &row.kind {
                Kind::Simple(schedule) => {
                    if !schedule.tells_set_up() {
                        return false;
                    }
                }
                Kind::Compound(rule) => match rule.as_ref().and_then(|r| r.tells_set_up()) {
                    Some(places) => ask.extend(&row.inside[places]),
                    None => return false,
                },
            }
        }
        true
    }

    /// The first place of the schedule itself that cannot tell.
    pub(crate) fn cannot_tell(&self) -> Option<usize> {
        let inside = &self.rows[self.root() as usize].inside;
        inside.iter().position(|&id| !self.tells(id))
    }

    /// Tell `id` a note and everything that follows from it inside. Only
    /// [`Note::PassOver`] can fail; where it follows from another note, the
    /// next step says so.
    fn tell(&mut self, id: u32, note: Note) -> Result<()> {
        self.settle(id);
        self.tell_or_hold(id, note);
        let mut told = Ok(());
        let mut held = false;
        loop {
            let now = match self.work.pop() {
                None => {
                    if !self.release() {
                        break;
                    }
                    held = true;
                    Ok(())
                }
                Some(Work::Look(id)) => {
                    self.look(id);
                    self.told.push(id);
                    Ok(())
                }
                Some(Work::Tell(id, note)) => {
                    self.settle(id);
                    if self.can_hold(id, note) {
                        self.hold(id, note);
                        self.held.push(id);
                    } else {
                        self.tell_or_hold(id, note);
                    }
                    Ok(())
                }
                Some(Work::CatchUp(id, note, left)) => {
                    if !self.held.is_empty() && self.asks_inside(id, note) {
                        self.work.push(Work::CatchUp(id, note, left));
                        held |= self.release();
                        Ok(())
                    } else {
                        self.take_note(id, note, left)
                    }
                }
            };
            told = told.and(now);
        }
        let mut again = core::mem::take(&mut self.told);
        if held {
            // They looked at what is inside before it was told.
            again.sort_unstable();
            again.dedup();
            for &id in &again {
                self.look(id);
            }
        }
        again.clear();
        self.told = again;
        match note {
            Note::PassOver(_) => told,
            _ => Ok(()),
        }
    }

    /// Whether `note` begins what a row inside holds back. Every level says
    /// several notes after a restart; told one by one they would double at
    /// each level.
    fn can_hold(&self, id: u32, note: Note) -> bool {
        let row = &self.rows[id as usize];
        matches!(note, Note::Restart { .. })
            && matches!(row.kind, Kind::Compound(_))
            && row.waiting.is_none()
    }

    fn hold(&mut self, id: u32, note: Note) {
        let Note::Restart {
            now,
            unused,
            times,
            pass,
        } = note
        else {
            unreachable!("a restart comes first")
        };
        self.rows[id as usize].waiting = Some(Waiting::new(now, unused, times, pass));
    }

    /// Tell next what the outermost row in [`Table::held`] holds back.
    /// Returns whether there was one.
    fn release(&mut self) -> bool {
        let Some(id) = self.held.pop() else {
            return false;
        };
        if let Some(waiting) = self.rows[id as usize].waiting.take() {
            self.tell_all(id, &waiting);
        }
        true
    }

    /// Tell what was held back at `id` next. The first of them is not held
    /// back again.
    fn tell_all(&mut self, id: u32, waiting: &Waiting) {
        let from = self.work.len();
        waiting.say(|note| self.work.push(Work::Tell(id, note)));
        if let Some(Work::Tell(_, first)) = self.work.get(from) {
            self.work[from] = Work::CatchUp(id, *first, MAX_TRIALS_PER_STEP);
        }
        self.work[from..].reverse();
    }

    /// Whether the rule at `id` asks what is inside when it takes `note`.
    fn asks_inside(&self, id: u32, note: Note) -> bool {
        match &self.rows[id as usize].kind {
            Kind::Compound(Some(rule)) => rule.asks_inside(note),
            _ => false,
        }
    }

    /// Hold `note` back at `id` if others are; otherwise it is told next.
    fn tell_or_hold(&mut self, id: u32, note: Note) {
        let keeps = self.keeps_reinforcer;
        let waiting = &mut self.rows[id as usize].waiting;
        if waiting.as_mut().is_some_and(|w| w.add(note, keeps)) {
            return;
        }
        if let Some(waiting) = waiting.take() {
            self.work.push(Work::Tell(id, note));
            self.tell_all(id, &waiting);
            return;
        }
        let mut note = note;
        if let Note::Restart { now, pass, .. } = &mut note {
            if core::mem::take(pass) {
                let first = Note::PassOver(*now);
                self.work.push(Work::Tell(id, note));
                note = first;
            }
        }
        self.work.push(Work::CatchUp(id, note, MAX_TRIALS_PER_STEP));
    }

    fn take_note(&mut self, id: u32, mut note: Note, left: u64) -> Result<()> {
        let row = &mut self.rows[id as usize];
        let left_at = match note {
            Note::Leave(now) => Some(now),
            _ => None,
        };
        if left_at.is_some() && row.left == left_at {
            return Ok(());
        }
        row.left = None;
        let rule = match &mut row.kind {
            Kind::Simple(schedule) => {
                note.tell(schedule.as_mut())?;
                self.look(id);
                return Ok(());
            }
            Kind::Compound(rule) => rule.take(),
        };
        let mut rule = rule.expect("a rule is back before its row is told");
        if let Note::Restart { now, times, .. } = &mut note {
            if *times > 1 && rule.counts_restarts() {
                let again = Note::Restart {
                    now: *now,
                    unused: true,
                    times: *times - 1,
                    pass: false,
                };
                self.work.push(Work::Tell(id, again));
                *times = 1;
            }
        }
        let mut at = At {
            table: self,
            row: id,
            now: f64::NAN,
            response: None,
            said: None,
            say: Vec::new(),
        };
        let again = left > 0 && rule.catch_up(note, &mut at);
        if !again {
            rule.told(note, &mut at);
        }
        let mut say = at.say;
        let row = &mut self.rows[id as usize];
        row.put_back(rule);
        if again {
            self.work.push(Work::CatchUp(id, note, left - 1));
        } else {
            row.left = left_at;
            match note {
                Note::Reset => {
                    row.unused.fill(true);
                    row.missed.last = f64::NEG_INFINITY;
                }
                Note::Restart { now, .. }
                | Note::Activate(now, _)
                | Note::LastReinforcer(now, _) => row.missed.last = now,
                _ => {}
            }
            self.work.push(Work::Look(id));
        }
        for (place, note) in say.drain(..).rev() {
            let child = self.rows[id as usize].inside[place];
            if child != NOBODY {
                self.work.push(Work::Tell(child, note));
            }
        }
        if say.capacity() > 0 {
            self.says.push(say);
        }
        Ok(())
    }

    /// Tell the notes held back, to the outermost first.
    #[inline]
    fn tell_waiting(&mut self) -> Result<()> {
        if self.waiting.is_empty() {
            return Ok(());
        }
        self.tell_all_waiting()
    }

    fn tell_all_waiting(&mut self) -> Result<()> {
        let mut told = Ok(());
        while let Some(id) = self.waiting.pop() {
            let Some(waiting) = self.rows[id as usize].waiting.take() else {
                continue;
            };
            waiting.say(|note| {
                let next = self.tell(id, note);
                if told.is_ok() {
                    told = next;
                }
            });
        }
        // They looked at what is inside before it was told.
        for i in 0..self.done.len() {
            self.look(self.done[i]);
        }
        self.done.clear();
        told
    }

    // -----------------------------------------------------------------
    // A step
    // -----------------------------------------------------------------

    /// A step, or `None` if nothing happened at it.
    pub(crate) fn advance(
        &mut self,
        now: f64,
        event: Option<&ResponseEvent>,
    ) -> Result<Option<Outcome>> {
        let last_now = self.last_now;
        if self.sleeps_through(now, event)? {
            return Ok(None);
        }
        self.wake_up(now, event.is_some(), last_now).map(Some)
    }

    /// Begin a step. Returns whether nothing happens at it, and then it is
    /// over.
    #[inline(always)]
    fn sleeps_through(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<bool> {
        check_time(now, self.last_now)?;
        check_event(now, event)?;
        self.last_now = Some(now);
        self.stepped = true;
        if let Some(event) = event {
            if self.number == Counted::UNKNOWN
                || !same_name(&self.given.operandum, &event.operandum)
            {
                self.number = self.number(&event.operandum);
                self.given.operandum.clone_from(&event.operandum);
            }
        }
        let root = self.root();
        let asleep = self.sleeps(root, now, event.map(|_| Response::Given));
        if asleep {
            self.leave_out(root, now, event.is_some());
        }
        Ok(asleep)
    }

    /// The rest of a step at which something can happen.
    #[inline(never)]
    fn wake_up(&mut self, now: f64, responds: bool, last_now: Option<f64>) -> Result<Outcome> {
        self.asleep.steps = 0;
        // The answer is written where the caller takes it: an outcome is large,
        // and none of the calls below moves it.
        let mut answer = Ok(Outcome::empty());
        if let Ok(said) = &mut answer {
            let response = responds.then_some(Response::Given);
            let mut ran = self.run(self.root(), now, response, said);
            if ran.is_err() || !self.waiting.is_empty() {
                ran = self.end_step(ran, last_now);
            }
            self.done.clear();
            if let Err(error) = ran {
                answer = Err(error);
            }
        }
        answer
    }

    /// The end of a step that failed or that held notes back.
    #[inline(never)]
    fn end_step(&mut self, ran: Result<()>, last_now: Option<f64>) -> Result<()> {
        if ran.is_err() {
            // The step can be tried again.
            self.last_now = last_now;
            let root = self.root();
            self.rows[root as usize].wake = Wake::EVERY;
            while let Some(frame) = self.frames.pop() {
                self.rows[frame.row as usize].wake = Wake::EVERY;
            }
        }
        let told = self.tell_waiting();
        ran.and(told)
    }

    /// The answer is put in `said`.
    #[inline]
    fn run(
        &mut self,
        root: u32,
        now: f64,
        response: Option<Response>,
        said: &mut Outcome,
    ) -> Result<()> {
        self.begin(root, now);
        // Most rules answer at once, and then no frame is needed.
        let Next::Ask(place, asked_at, asks) = self.go_on(root, 0, now, response, None, said)?
        else {
            self.look(root);
            self.done.push(root);
            return Ok(());
        };
        self.frames.push(Frame {
            row: root,
            entered: 1,
            now,
            response,
            asked: place,
        });
        self.run_frames(place, asked_at, asks, said)
    }

    /// The rest of a step after the rule in the only frame has asked.
    #[inline(never)]
    fn run_frames(
        &mut self,
        place: usize,
        now: f64,
        response: Option<Response>,
        said: &mut Outcome,
    ) -> Result<()> {
        let mut answered = self.ask(self.root(), place, now, response, said)?;
        while let Some(frame) = self.frames.last_mut() {
            let (id, now, response) = (frame.row, frame.now, frame.response);
            let entered = frame.entered;
            frame.entered += 1;
            let heard = if answered {
                let asked = frame.asked;
                self.rows[id as usize].unused[asked] = said.reinforced;
                Some(core::mem::take(said))
            } else {
                None
            };
            match self.go_on(id, entered, now, response, heard, said)? {
                Next::Ask(place, now, response) => {
                    if let Some(frame) = self.frames.last_mut() {
                        frame.asked = place;
                    }
                    answered = self.ask(id, place, now, response, said)?;
                }
                Next::Said => {
                    self.frames.pop();
                    self.look(id);
                    self.done.push(id);
                    answered = true;
                }
            }
        }
        Ok(())
    }

    /// Ask the schedule in `place` of `id`. Returns whether its answer is in
    /// `said` already; if not, it was entered.
    fn ask(
        &mut self,
        id: u32,
        place: usize,
        now: f64,
        response: Option<Response>,
        said: &mut Outcome,
    ) -> Result<bool> {
        let child = self.rows[id as usize].inside[place];
        if self.sleeps(child, now, response) {
            *said = self.quiet(child, now, response);
            self.leave_out(child, now, response.is_some());
            return Ok(true);
        }
        if let Kind::Simple(_) = self.rows[child as usize].kind {
            self.step_simple(child, now, response, said)?;
            return Ok(true);
        }
        self.enter(child, now, response);
        Ok(false)
    }

    /// A step of a schedule with nothing inside, without a frame. The answer
    /// is put in `said`.
    #[inline(always)]
    fn step_simple(
        &mut self,
        id: u32,
        now: f64,
        response: Option<Response>,
        said: &mut Outcome,
    ) -> Result<()> {
        self.settle(id);
        let row = &mut self.rows[id as usize];
        row.missed.last = now;
        row.left = None;
        // In case of an error.
        row.wake = Wake::EVERY;
        let Kind::Simple(schedule) = &mut row.kind else {
            unreachable!("the caller has asked")
        };
        let event = match response {
            None => None,
            Some(Response::Given) => Some(&mut self.given),
            Some(Response::Unit) => Some(&mut self.unit),
        };
        let event = event.map(|event| {
            event.time = now;
            &*event
        });
        let mut answer = schedule.step(now, event);
        let Ok(out) = &mut answer else {
            return answer.map(|_| ());
        };
        core::mem::swap(said, out);
        (row.wake, row.takes) = (wake_of(schedule.as_ref()), Takes::ALL);
        Ok(())
    }

    #[inline]
    fn begin(&mut self, id: u32, now: f64) {
        self.settle(id);
        let row = &mut self.rows[id as usize];
        row.missed.last = now;
        row.left = None;
    }

    fn enter(&mut self, id: u32, now: f64, response: Option<Response>) {
        self.begin(id, now);
        self.frames.push(Frame {
            row: id,
            entered: 0,
            now,
            response,
            asked: 0,
        });
    }

    fn event(&mut self, now: f64, response: Option<Response>) -> Option<&ResponseEvent> {
        let event = match response? {
            Response::Given => &mut self.given,
            Response::Unit => &mut self.unit,
        };
        event.time = now;
        Some(event)
    }

    #[inline(always)]
    fn go_on(
        &mut self,
        id: u32,
        entered: usize,
        now: f64,
        response: Option<Response>,
        heard: Option<Outcome>,
        said: &mut Outcome,
    ) -> Result<Next> {
        let rule = match &mut self.rows[id as usize].kind {
            Kind::Simple(_) => unreachable!("a simple schedule is stepped without a frame"),
            Kind::Compound(rule) => rule.take(),
        };
        let mut rule = rule.expect("a rule is entered once at a time");
        let mut at = At {
            table: self,
            row: id,
            now,
            response,
            said: Some(said),
            say: Vec::new(),
        };
        let next = rule.step(entered, heard, &mut at);
        let mut say = at.say;
        if say.capacity() > 0 {
            say.clear();
            self.says.push(say);
        }
        self.rows[id as usize].put_back(rule);
        next
    }

    /// What the schedule itself says at a step that was left out.
    #[inline]
    fn say_asleep(&mut self, now: f64, responds: bool) -> Outcome {
        let root = self.root();
        if self.rows[root as usize].silent {
            return Outcome::empty();
        }
        let on = responds.then_some(self.number);
        if self.asleep.on != on {
            self.asleep.steps = 0;
            self.asleep.on = on;
        }
        if self.asleep.steps < 2 {
            self.asleep.steps += 1;
            let out = self.quiet(root, now, on.map(|_| Response::Given));
            if self.asleep.steps == 2 {
                self.asleep.meta.clone_from(&out.meta);
            }
            return out;
        }
        Outcome {
            reinforced: false,
            reinforcer: None,
            meta: self.asleep.meta.clone(),
        }
    }

    /// What `id` says when nothing happens.
    fn quiet(&self, mut id: u32, mut now: f64, response: Option<Response>) -> Outcome {
        if self.rows[id as usize].silent {
            return Outcome::empty();
        }
        let operandum = response.map(|response| match response {
            Response::Given => self.given.operandum.as_str(),
            Response::Unit => self.unit.operandum.as_str(),
        });
        let mut labels = Labels(BTreeMap::new());
        while let Kind::Compound(Some(rule)) = &self.rows[id as usize].kind {
            let Some((place, time)) = rule.quiet(now, operandum, &mut labels) else {
                break;
            };
            (id, now) = (self.rows[id as usize].inside[place], time);
        }
        Outcome {
            reinforced: false,
            reinforcer: None,
            meta: labels.0,
        }
    }

    // -----------------------------------------------------------------
    // The methods of `Schedule`
    // -----------------------------------------------------------------

    pub(crate) fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        let last_now = self.last_now;
        if self.sleeps_through(now, event)? {
            return Ok(self.say_asleep(now, event.is_some()));
        }
        self.wake_up(now, event.is_some(), last_now)
    }

    pub(crate) fn note(&mut self, note: Note) -> Result<()> {
        if let Note::Reset | Note::Restart { .. } = note {
            self.last_now = None;
        }
        self.asleep.steps = 0;
        self.tell(self.root(), note)
    }

    pub(crate) fn wake(&self) -> Wake {
        self.rows[self.root() as usize].wake
    }

    pub(crate) fn is_delaying(&self) -> bool {
        self.delays(self.root())
    }

    pub(crate) fn tells_set_up(&self) -> bool {
        self.tells(self.root())
    }

    pub(crate) fn needs_no_response(&self) -> bool {
        self.rows[self.root() as usize].needs_no_response
    }

    pub(crate) fn state(&self) -> BTreeMap<String, MetaValue> {
        match &self.rows[self.root() as usize].kind {
            Kind::Compound(Some(rule)) => rule.state(),
            _ => BTreeMap::new(),
        }
    }

    pub(crate) fn take(&mut self) -> Self {
        core::mem::replace(self, Self::empty())
    }
}

/// When a simple schedule has to be entered.
#[inline]
fn wake_of(schedule: &dyn Schedule) -> Wake {
    let wake = schedule.wake();
    Wake {
        time: early(wake.time),
        ..wake
    }
}

/// `a == b` for names of operanda. Most are a few bytes long, which two loads
/// compare in less time than a call takes.
#[inline]
fn same_name(a: &str, b: &str) -> bool {
    fn ends<const N: usize>(name: &str) -> Option<(&[u8; N], &[u8; N])> {
        let name = name.as_bytes();
        Some((name.first_chunk()?, name.last_chunk()?))
    }
    a.len() == b.len()
        && match a.len() {
            4..=8 => ends::<4>(a) == ends::<4>(b),
            9..=16 => ends::<8>(a) == ends::<8>(b),
            _ => a == b,
        }
}

/// A little before `time`: what the arithmetic of the clocks can lose.
pub(crate) fn early(time: f64) -> f64 {
    if time.is_finite() {
        time - 2.0 * TIME_TOL - libm::fabs(time) * 1e-14
    } else {
        time
    }
}

impl Note {
    fn tell(self, schedule: &mut dyn Schedule) -> Result<()> {
        match self {
            Self::Reset => schedule.reset(),
            Self::Restart { now, unused, .. } => schedule.restart(now, unused),
            Self::Activate(now, since) => schedule.activate(now, since),
            Self::LastReinforcer(now, since) => schedule.last_reinforcer(now, since),
            Self::Leave(now) => schedule.leave(now),
            Self::PassOver(now) => return schedule.pass_over(now),
            Self::OtherReinforcer => schedule.other_reinforcer(),
            Self::StartOver => schedule.start_over(),
            Self::CancelSetUp(now) => schedule.cancel_set_up(now),
        }
        Ok(())
    }
}

/// Where a rule stands: its row, the step, and the table around it.
pub(crate) struct At<'t> {
    table: &'t mut Table,
    row: u32,
    /// The time of the step.
    pub(crate) now: f64,
    pub(crate) response: Option<Response>,
    /// [`At::said`]; `None` while a note is taken.
    said: Option<&'t mut Outcome>,
    say: Vec<(usize, Note)>,
}

impl At<'_> {
    fn row(&mut self) -> &mut Row {
        &mut self.table.rows[self.row as usize]
    }

    fn child(&self, place: usize) -> u32 {
        self.table.rows[self.row as usize].inside[place]
    }

    pub(crate) fn len(&self) -> usize {
        self.table.rows[self.row as usize].inside.len()
    }

    /// Whether there is a schedule in `place`.
    pub(crate) fn has(&self, place: usize) -> bool {
        self.child(place) != NOBODY
    }

    /// Step the schedule in `place` as this one was stepped.
    pub(crate) fn ask(&self, place: usize) -> Next {
        Next::Ask(place, self.now, self.response)
    }

    /// The response of the step.
    pub(crate) fn event(&mut self) -> Option<&ResponseEvent> {
        self.table.event(self.now, self.response)
    }

    /// Whether a response is reinforced by the schedule in `place`, if it
    /// is a simple one that can say so ([`Schedule::probe_response`]).
    pub(crate) fn probe(&mut self, place: usize) -> Option<Result<bool>> {
        let (child, now) = (self.child(place), self.now);
        self.table.settle(child);
        self.table.look(child);
        self.event()?;
        let event = match self.response? {
            Response::Given => &self.table.given,
            Response::Unit => &self.table.unit,
        };
        match &self.table.rows[child as usize].kind {
            Kind::Simple(schedule) => schedule.probe_response(now, event),
            Kind::Compound(_) => None,
        }
    }

    /// The number of the operandum of the response, if it is counted.
    pub(crate) fn operandum(&self) -> Option<Counted> {
        let number = self.table.number;
        (self.response == Some(Response::Given) && number.0 < COUNTED).then_some(number)
    }

    /// Step the schedule in `place` without a response here and now if
    /// nothing can happen at that step.
    pub(crate) fn pass_asleep(&mut self, place: usize) -> bool {
        let (child, now) = (self.child(place), self.now);
        let asleep = self.table.sleeps(child, now, None);
        if asleep {
            self.table.leave_out(child, now, false);
            self.row().unused[place] = false;
        }
        asleep
    }

    /// Step the schedule in `place` at once if it is a simple one: those need
    /// not be asked through the table. Returns whether it is, and then
    /// [`At::said`] is its answer.
    #[inline]
    pub(crate) fn step_simple(&mut self, place: usize, responds: bool) -> Result<bool> {
        self.step_simple_at(place, self.now, responds)
    }

    /// [`At::step_simple`] at `now` on the clock of the schedule in `place`.
    #[inline]
    pub(crate) fn step_simple_at(
        &mut self,
        place: usize,
        now: f64,
        responds: bool,
    ) -> Result<bool> {
        let child = self.child(place);
        let Kind::Simple(_) = self.table.rows[child as usize].kind else {
            return Ok(false);
        };
        let response = self.response.filter(|_| responds);
        if self.table.sleeps(child, now, response) {
            self.table.leave_out(child, now, responds);
            self.row().unused[place] = false;
            *self.said() = Outcome::empty();
            return Ok(true);
        }
        let said = self.said.as_deref_mut().expect("a step has an answer");
        self.table.step_simple(child, now, response, said)?;
        let reinforced = said.reinforced;
        self.row().unused[place] = reinforced;
        Ok(true)
    }

    /// Answer with `out`.
    #[inline]
    pub(crate) fn answer(&mut self, out: Outcome) -> Next {
        *self.said() = out;
        Next::Said
    }

    /// What the rule answers with: at first the answer to the last
    /// [`At::step_simple`].
    #[inline]
    pub(crate) fn said(&mut self) -> &mut Outcome {
        self.said.as_deref_mut().expect("a step has an answer")
    }

    /// Make [`At::said`] a reinforcer of this step with no labels.
    pub(crate) fn reinforce(&mut self) -> &mut Outcome {
        let now = self.now;
        let said = self.said();
        said.reinforced = true;
        match &mut said.reinforcer {
            Some(reinforcer) => reinforcer.set(now),
            none => *none = Some(Reinforcer::at(now)),
        }
        if !said.meta.is_empty() {
            said.meta = BTreeMap::new();
        }
        said
    }

    /// Whether time alone does nothing to the schedule in `place` at the
    /// time of the step.
    pub(crate) fn is_idle(&self, place: usize) -> bool {
        self.table.rows[self.child(place) as usize].wake.time > self.now
    }

    pub(crate) fn is_delaying(&self, place: usize) -> bool {
        self.table.delays(self.child(place))
    }

    pub(crate) fn needs_no_response(&self, place: usize) -> bool {
        self.table.rows[self.child(place) as usize].needs_no_response
    }

    /// Queue a note for the schedule in `place`. In a step it goes out with
    /// [`At::tell`] or [`At::tell_later`].
    pub(crate) fn say(&mut self, place: usize, note: Note) {
        if self.say.capacity() == 0 {
            self.say = self.table.says.pop().unwrap_or_default();
        }
        self.say.push((place, note));
    }

    pub(crate) fn say_to_all(&mut self, note: Note) {
        for place in 0..self.len() {
            self.say(place, note);
        }
    }

    /// Restart the schedule in `place`; its next interval is one that it
    /// has not used.
    pub(crate) fn restart(&mut self, place: usize, now: f64, times: u32) {
        let unused = core::mem::replace(&mut self.row().unused[place], true);
        let restart = Note::Restart {
            now,
            unused,
            times,
            pass: false,
        };
        self.say(place, restart);
    }

    /// [`Note::PassOver`] and then [`At::restart`], both at `now`.
    pub(crate) fn pass_and_restart(&mut self, place: usize, now: f64) {
        self.restart(place, now, 1);
        if let Some((_, Note::Restart { pass, .. })) = self.say.last_mut() {
            *pass = true;
        }
    }

    pub(crate) fn restart_all(&mut self, now: f64, times: u32) {
        for place in 0..self.len() {
            self.restart(place, now, times);
        }
    }

    /// The schedule in `place`, which is not in force, starts its next cycle
    /// when it is.
    pub(crate) fn abandon(&mut self, place: usize) {
        self.row().unused[place] = true;
        let restart = Note::Restart {
            now: 0.0,
            unused: false,
            times: 1,
            pass: false,
        };
        self.say(place, restart);
        self.say(place, Note::StartOver);
    }

    /// Pass `note` on as it is.
    pub(crate) fn pass_on(&mut self, note: Note) {
        match note {
            Note::Restart { now, times, .. } => self.restart_all(now, times),
            note => self.say_to_all(note),
        }
    }

    /// Tell the queued notes now.
    pub(crate) fn tell(&mut self) -> Result<()> {
        if self.say.is_empty() {
            return Ok(());
        }
        self.table.tell_waiting()?;
        for i in 0..self.say.len() {
            let (place, note) = self.say[i];
            if self.has(place) {
                self.table.tell(self.child(place), note)?;
            }
        }
        self.say.clear();
        Ok(())
    }

    /// Tell the schedule in `place` a note at once, where it has not been
    /// asked in this step: nothing is held back for it.
    pub(crate) fn tell_unasked(&mut self, place: usize, note: Note) -> Result<()> {
        self.table.tell(self.child(place), note)
    }

    /// Tell the queued notes at the end of the step, or before anything
    /// else is told or asked of these schedules.
    pub(crate) fn tell_later(&mut self) -> Result<()> {
        for i in 0..self.say.len() {
            let (place, note) = self.say[i];
            let child = self.child(place);
            let waits = self.table.rows[child as usize].waiting.is_some();
            if matches!(note, Note::Restart { .. }) && !waits {
                self.table.hold(child, note);
                self.table.waiting.push(child);
            } else {
                self.table.tell(child, note)?;
            }
        }
        self.say.clear();
        Ok(())
    }

    /// Tell what is held back, before a question about what is inside.
    pub(crate) fn tell_waiting(&mut self) -> Result<()> {
        self.table.tell_waiting()
    }
}

/// [`Schedule`] for a type that keeps a table in `self.table`.
macro_rules! schedule_by_table {
    ($type:ty) => {
        impl crate::schedule::Schedule for $type {
            fn step(
                &mut self,
                now: f64,
                event: Option<&crate::ResponseEvent>,
            ) -> crate::Result<crate::Outcome> {
                self.table.step(now, event)
            }

            fn advance(
                &mut self,
                now: f64,
                event: Option<&crate::ResponseEvent>,
            ) -> crate::Result<Option<crate::Outcome>> {
                self.table.advance(now, event)
            }

            fn wake(&self) -> crate::schedule::Wake {
                self.table.wake()
            }

            fn reset(&mut self) {
                // Only `pass_over` can fail.
                let _ = self.table.note(crate::schedules::table::Note::Reset);
            }

            fn restart(&mut self, now: f64, reinforced: bool) {
                let _ = self.table.note(crate::schedules::table::Note::Restart {
                    now,
                    unused: reinforced,
                    times: 1,
                    pass: false,
                });
            }

            fn activate(&mut self, now: f64, since_reinforcer: Option<f64>) {
                let note = crate::schedules::table::Note::Activate(now, since_reinforcer);
                let _ = self.table.note(note);
            }

            fn last_reinforcer(&mut self, now: f64, since: Option<f64>) {
                let note = crate::schedules::table::Note::LastReinforcer(now, since);
                let _ = self.table.note(note);
            }

            fn leave(&mut self, now: f64) {
                let _ = self.table.note(crate::schedules::table::Note::Leave(now));
            }

            fn pass_over(&mut self, now: f64) -> crate::Result<()> {
                self.table
                    .note(crate::schedules::table::Note::PassOver(now))
            }

            fn other_reinforcer(&mut self) {
                let _ = self
                    .table
                    .note(crate::schedules::table::Note::OtherReinforcer);
            }

            fn start_over(&mut self) {
                let _ = self.table.note(crate::schedules::table::Note::StartOver);
            }

            fn cancel_set_up(&mut self, now: f64) {
                let _ = self
                    .table
                    .note(crate::schedules::table::Note::CancelSetUp(now));
            }

            fn tells_set_up(&self) -> bool {
                self.table.tells_set_up()
            }

            fn needs_no_response(&self) -> bool {
                self.table.needs_no_response()
            }

            fn is_delaying(&self) -> bool {
                self.table.is_delaying()
            }

            fn state(&self) -> alloc::collections::BTreeMap<String, crate::types::MetaValue> {
                self.table.state()
            }

            fn take_table(&mut self) -> Option<crate::schedules::table::Table> {
                Some(self.table.take())
            }
        }
    };
}
pub(crate) use schedule_by_table;

/// The parts of [`Rule`] that are the same for every type.
macro_rules! as_any {
    () => {
        fn as_any(&self) -> &dyn core::any::Any {
            self
        }

        fn as_any_mut(&mut self) -> &mut dyn core::any::Any {
            self
        }
    };
}
pub(crate) use as_any;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helpers::py_random::PyRandom;
    use serde_json::{json, Value};

    fn pick(rng: &mut PyRandom, n: usize) -> usize {
        ((rng.random() * n as f64) as usize).min(n - 1)
    }

    fn duration(rng: &mut PyRandom) -> f64 {
        0.5 * (1 + pick(rng, 5)) as f64
    }

    /// A schedule nested up to `deep` levels.
    fn spec(rng: &mut PyRandom, deep: usize) -> Value {
        let t = duration(rng);
        let seed = pick(rng, 1_000);
        let timing = ["from_reinforcer", "by_the_clock"][pick(rng, 2)];
        let (ty, params) = match if deep == 0 {
            pick(rng, 21)
        } else {
            21 + pick(rng, 14)
        } {
            0 => ("FR", json!({"n": 1 + pick(rng, 4)})),
            1 => ("VR", json!({"mean": 2.0, "n_intervals": 3, "seed": seed})),
            2 => ("FI", json!({"interval": t, "timing": timing})),
            3 => (
                "VI",
                json!({"mean_interval": t, "n_intervals": 3, "seed": seed}),
            ),
            4 => ("RI", json!({"mean_interval": t, "seed": seed})),
            5 => (
                "FT",
                json!({"interval": t, "timing": timing, "reinforcer_duration": 0.3}),
            ),
            6 => (
                "VT",
                json!({"mean_interval": t, "n_intervals": 3, "seed": seed}),
            ),
            7 => ("RT", json!({"mean_interval": t, "seed": seed})),
            8 => ("DRL", json!({"interval": t})),
            9 => ("DRO", json!({"interval": t})),
            10 => ("DRO", json!({"interval": t, "dro_type": "momentary"})),
            11 => (
                "DRH",
                json!({"response_count": 1 + pick(rng, 3), "time_window": t}),
            ),
            12 => (
                "LimitedHold",
                json!({"hold": 0.4, "inner": {"type": "FI",
                       "params": {"interval": t, "timing": timing}}}),
            ),
            13 => (
                "LimitedHold",
                json!({"hold": 0.4, "inner": {"type": "VI",
                       "params": {"mean_interval": t, "n_intervals": 3, "seed": seed,
                                  "timing": timing, "reinforcer_duration": 0.3}}}),
            ),
            14 => ("ProgressiveRatio", json!({"step": "arithmetic"})),
            15 => (
                "AdjustingSchedule",
                json!({"target": (["ratio", "interval"][pick(rng, 2)]),
                       "start": 2.0, "step": 1.0, "minimum": 1.0}),
            ),
            16 => (
                "InterlockingSchedule",
                json!({"initial_ratio": 4, "decay_time": t}),
            ),
            17 => (
                "Percentile",
                json!({"target": "irt", "rank": 50, "window": 3}),
            ),
            18 => ("Lag", json!({"n": 1, "length": 2})),
            19 => (
                "DeltaP",
                json!({"interval": t, "p_r": 0.7, "p_nor": 0.2, "seed": seed}),
            ),
            20 => (
                "Sidman",
                json!({"shock_shock_interval": t, "response_shock_interval": 1.0}),
            ),
            n => {
                let mut inside = || spec(rng, deep - 1);
                let (a, b) = (inside(), inside());
                match n {
                    21 => ("Alternative", json!({"first": a, "second": b})),
                    22 | 23 => ("Conjunctive", json!({"first": a, "second": b})),
                    24 => ("Tandem", json!({"components": [a, b]})),
                    25 => ("Chained", json!({"components": [a, b]})),
                    26 => (
                        "Multiple",
                        json!({"components": [a, b], "component_duration": t, "blackout": 0.5}),
                    ),
                    27 => ("Mixed", json!({"components": [a, b]})),
                    28 => (
                        "Concurrent",
                        json!({"components": {"a": a, "b": b}, "cod": 0.5}),
                    ),
                    29 => ("Overlay", json!({"base": a, "punisher": b})),
                    30 => (
                        "Interpolate",
                        json!({"base": a, "probe": b, "interval": t, "probe_duration": 0.4}),
                    ),
                    31 => ("SecondOrder", json!({"overall": a, "unit": b})),
                    32 => ("Timeout", json!({"inner": a, "duration": t})),
                    33 => ("ResponseCost", json!({"inner": a, "amount": 1.0})),
                    _ => (
                        "GoNoGo",
                        json!({"seed": seed, "response_window": t, "iti": 0.5,
                               "correct_go_schedule": a, "false_alarm": b}),
                    ),
                }
            }
        };
        json!({"type": ty, "params": params})
    }

    fn table(spec: &Value) -> Option<Table> {
        crate::from_spec(spec).ok()?.take_table()
    }

    /// What a schedule says while it sleeps is written once and then copied.
    /// The copy says the same as a table that takes every step.
    #[test]
    fn what_is_said_asleep_is_kept_only_while_it_holds() {
        let mut rng = PyRandom::from_seed(21);
        let (mut copied, mut labelled) = (0, 0);
        for case in 0..1_500 {
            let spec = spec(&mut rng, 1 + case % 3);
            let (Some(mut some), Some(mut all)) = (table(&spec), table(&spec)) else {
                continue;
            };
            all.every = true;
            let mut t = 0.0;
            for step in 0..200 {
                t += [0.0, 0.01, 0.02, 0.05][pick(&mut rng, 4)];
                // Long runs on one operandum, and then another or none.
                let event = match (step / 9) % 4 {
                    0 => None,
                    n => Some(ResponseEvent::on(["", "a", "b", "c"][n], t)),
                };
                let kept = some.asleep.steps == 2;
                let got = some.step(t, event.as_ref());
                assert_eq!(got, all.step(t, event.as_ref()), "{step} at {t} of {spec}");
                let Ok(out) = got else { break };
                if kept && some.asleep.steps == 2 && !out.meta.is_empty() {
                    copied += 1;
                }
                labelled += usize::from(!out.meta.is_empty());
            }
        }
        assert!(copied > 10_000, "{copied} of {labelled}");
    }

    /// Every simple schedule of [`spec`] can be built, or the comparisons
    /// below would leave it out without a word.
    #[test]
    fn every_simple_schedule_is_compared() {
        let mut rng = PyRandom::from_seed(22);
        for _ in 0..500 {
            let spec = spec(&mut rng, 0);
            assert!(crate::from_spec(&spec).is_ok(), "{spec}");
        }
    }

    /// Leaving out the steps at which nothing can happen changes nothing: a
    /// table in which every row takes every step says the same.
    #[test]
    fn steps_left_out_make_no_difference() {
        let mut rng = PyRandom::from_seed(20);
        let (mut compared, mut reinforced) = (0, 0);
        for case in 0..3_000 {
            let spec = spec(&mut rng, 1 + case % 4);
            let (Some(mut some), Some(mut all)) = (table(&spec), table(&spec)) else {
                continue;
            };
            all.every = true;
            let mut t = 0.0;
            for step in 0..120 {
                t += [0.0, 0.05, 0.1, 0.25, 0.5, 3.0][pick(&mut rng, 6)];
                let event = match pick(&mut rng, 4) {
                    0 => None,
                    n => Some(ResponseEvent::on(["a", "a", "b", "c"][n], t)),
                };
                let event = event.as_ref();
                let want = all.step(t, event);
                // The steps of a schedule whose `advance` says nothing are
                // the ones that say what `step` says of them.
                let got = if step % 2 == 0 {
                    some.step(t, event)
                } else {
                    match some.advance(t, event) {
                        Ok(None) => {
                            assert!(!want.as_ref().unwrap().reinforced, "{step} of {spec}");
                            want.clone()
                        }
                        Ok(Some(out)) => Ok(out),
                        Err(e) => Err(e),
                    }
                };
                assert_eq!(got, want, "step {step} at {t} of {spec}");
                assert_eq!(some.state(), all.state(), "step {step} at {t} of {spec}");
                let Ok(out) = got else { break };
                reinforced += usize::from(out.reinforced);
                if step == 60 && case % 3 == 0 {
                    for table in [&mut some, &mut all] {
                        table.note(Note::Leave(t)).unwrap();
                        table
                            .note(Note::Restart {
                                now: t,
                                unused: false,
                                times: 1,
                                pass: false,
                            })
                            .unwrap();
                    }
                }
            }
            compared += 1;
        }
        assert!(
            compared > 2_000 && reinforced > 10_000,
            "{compared} {reinforced}"
        );
    }

    /// The edge of a probe falls on a step, give or take a rounding error.
    #[test]
    fn a_probe_begins_and_ends_where_a_step_would_see_it() {
        let avoidance = json!({"type": "Interpolate", "params": {
            "base": {"type": "FI", "params": {"interval": 2.0}},
            "probe": {"type": "DiscriminatedAvoidance",
                      "params": {"warning_duration": 1.0, "iti": 1.5}},
            "interval": 2.0, "probe_duration": 1.0}});
        // Its probe is in force from the moment the link before it ends.
        // Its probe is in force from the moment the link before it ends.
        let link = json!({"type": "Chained", "params": {"components": [
            {"type": "ResponseCost", "params": {
                "inner": {"type": "FR", "params": {"n": 1}}, "amount": 1.0}},
            {"type": "Interpolate", "params": {
                "base": {"type": "CRF"},
                "probe": {"type": "VT", "params": {
                    "mean_interval": 0.5, "n_intervals": 3, "seed": 374,
                    "timing": "from_reinforcer", "reinforcer_duration": 0.7}},
                "interval": 1.5, "probe_duration": 0.5, "first_probe_at": 0.0}},
            {"type": "Conjunctive", "params": {
                "first": {"type": "DRL", "params": {"interval": 0.5}},
                "second": {"type": "RI", "params": {"mean_interval": 2.0, "seed": 862}}}}]}});
        let cases: [(Value, &[(f64, bool)]); 2] = [
            (
                avoidance,
                &[
                    (1.500_000_000_000_000_2, false),
                    (2.75, false),
                    (3.0, false),
                    (3.5, false),
                    (3.75, false),
                ],
            ),
            (
                link,
                &[
                    (0.011_583_011_583_011_582, false),
                    (0.311_583_011_583_011_55, false),
                    (0.411_583_011_583_011_6, true),
                    (0.711_583_011_583_011_5, true),
                    (0.811_583_011_583_011_5, true),
                    (1.311_583_011_583_011_6, true),
                    (1.311_583_011_583_011_6, true),
                    (1.311_583_011_583_011_6, true),
                    (1.561_583_011_583_011_6, true),
                    (2.061_583_011_583_011_6, true),
                    (2.561_583_011_583_011_6, true),
                    (2.661_583_011_583_011_7, true),
                    (2.661_583_011_583_011_7, true),
                ],
            ),
        ];
        for (spec, steps) in cases {
            for shift in 0..200 {
                let shift = f64::from(shift) * 0.049;
                let (mut some, mut all) = (table(&spec).unwrap(), table(&spec).unwrap());
                all.every = true;
                for &(t, responds) in steps {
                    let t = t + shift;
                    let event = responds.then(|| ResponseEvent::on("main", t));
                    let want = all.step(t, event.as_ref());
                    assert_eq!(some.step(t, event.as_ref()), want, "{t} of {spec}");
                }
            }
        }
    }

    #[test]
    fn names_are_the_same_only_if_every_byte_is() {
        for len in 0..40 {
            let name = "x".repeat(len);
            assert!(same_name(&name, &"x".repeat(len)));
            assert!(!same_name(&name, &"x".repeat(len + 1)));
            for at in 0..len {
                let mut other = name.clone();
                other.replace_range(at..=at, "y");
                assert!(!same_name(&name, &other), "{at} of {len}");
            }
        }
    }

    /// A step costs what happens at it and not how deep the schedule is.
    #[test]
    fn a_quiet_step_enters_nothing() {
        let mut spec = json!({"type": "FI", "params": {"interval": 100.0}});
        for _ in 0..50 {
            spec = json!({"type": "Tandem", "params": {"components": [spec.take(), {"type": "FR", "params": {"n": 1}}]}});
        }
        let mut table = table(&spec).unwrap();
        table.step(0.0, None).unwrap();
        for i in 1..100 {
            assert_eq!(table.advance(f64::from(i) * 0.5, None), Ok(None));
        }
        let response = ResponseEvent::on("main", 100.0);
        assert!(table.advance(100.0, Some(&response)).unwrap().is_some());
    }

    /// A reinforcer that is set up on one operandum, or a changeover delay,
    /// does not make the responses on the other cost a visit.
    #[test]
    fn a_response_on_the_other_operandum_enters_nothing() {
        for cod in [0.0, 2.0] {
            let mut table = table(&json!({"type": "Concurrent", "params": {
                "components": {
                    "a": {"type": "FI", "params": {"interval": 100.0}},
                    "b": {"type": "FI", "params": {"interval": 1.0}}},
                "cod": cod}}))
            .unwrap();
            let mut on = |key: &str, now: f64| {
                let response = ResponseEvent::on(key, now);
                table.advance(now, Some(&response)).unwrap()
            };
            // The first response is seen, and so is the interval that ends.
            on("a", 0.5);
            on("a", 1.5);
            for i in 4..20 {
                assert_eq!(on("a", f64::from(i) * 0.5), None);
            }
            let first = on("b", 10.0).unwrap();
            assert_eq!(first.reinforced, cod == 0.0);
            let second = on("b", 12.5).unwrap();
            assert!(second.reinforced);
        }
    }

    /// The unit of the second-order schedule is completed while `second` is
    /// delivered. It restarts twice at that moment and hears in between when
    /// the last reinforcer came, of which 0.1 is left.
    #[test]
    fn what_comes_between_two_restarts_counts() {
        let mut table = table(&json!({"type": "Alternative", "params": {
            "first": {"type": "SecondOrder", "params": {
                "overall": {"type": "FI", "params": {
                    "interval": 2.0, "timing": "by_the_clock"}},
                "unit": {"type": "Mixed", "params": {
                    "components": [
                        {"type": "RR", "params": {"probability": 0.4, "seed": 525}},
                        {"type": "EXT", "params": {}}],
                    "seed": 92, "order": "random", "reinforcer_duration": 0.4}}}},
            "second": {"type": "CRF", "params": {}}}}))
        .unwrap();
        let times = [
            1.1, 2.18, 3.31, 3.92, 4.42, 5.62, 6.17, 6.27, 6.57, 6.87, 7.81, 8.31,
        ];
        let first: Vec<f64> = times
            .into_iter()
            .filter(|&now| {
                let response = ResponseEvent::on("main", now);
                let out = table.step(now, Some(&response)).unwrap();
                out.meta["alternative_winner"] == MetaValue::Str("first".to_string())
            })
            .collect();
        assert_eq!(first, [6.17, 8.31]);
    }
}
