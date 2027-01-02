//! The `Schedule` trait — single abstraction every schedule implements.
//!
//! A schedule is a stateful object driven forward by `step`. Each step
//! advances an internal clock to `now` and optionally registers a
//! `ResponseEvent`. The schedule returns an `Outcome` describing
//! whether the step produced reinforcement.
//!
//! Mirrors `contingency.interfaces.Schedule` in Python.

#[allow(unused_imports)]
use crate::prelude::*;

use alloc::collections::BTreeMap;

use crate::types::MetaValue;
use crate::{Outcome, ResponseEvent, Result};

/// When a step can do more than pass the time ([`Schedule::wake`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wake {
    /// Not before this time on the schedule's clock, unless `after` says so.
    pub time: f64,
    /// Not before so many more responses, unless `time` says so.
    pub after: u64,
}

/// cbindgen:ignore
impl Wake {
    /// Every step has to be taken.
    pub const EVERY: Self = Self {
        time: f64::NEG_INFINITY,
        after: 1,
    };
    /// Every response has to be taken; a step without one only passes the
    /// time.
    pub(crate) const RESPONSE: Self = Self {
        time: f64::INFINITY,
        after: 1,
    };
    /// No step does more than pass the time.
    pub const NEVER: Self = Self {
        time: f64::INFINITY,
        after: u64::MAX,
    };

    /// When the first of two schedules wakes.
    #[must_use]
    pub fn or(self, other: Self) -> Self {
        Self {
            time: self.time.min(other.time),
            after: self.after.min(other.after),
        }
    }
}

/// A reinforcement schedule.
///
/// # Thread safety
///
/// The trait requires `Send` so schedules may be moved across threads
/// and held inside a `Mutex` behind a UniFFI `Arc`-shared object. All
/// concrete implementations in this crate satisfy `Send` naturally
/// (they hold only `f64` / integers / `PyRandom` / `Vec` / `Box<dyn
/// Schedule>` fields, none of which introduce `!Send` state).
pub trait Schedule: Send {
    /// Advance to `now` and optionally register a response.
    ///
    /// # Contract
    ///
    /// - `now` must be `>=` the previous step's `now` (within `TIME_TOL`).
    ///   Non-monotonic input returns `Err(ContingencyError::State(..))`.
    /// - If `event` is `Some`, `event.time` must equal `now` within
    ///   `TIME_TOL`.
    /// - The returned `Outcome` obeys the invariant that `reinforced`
    ///   iff `reinforcer.is_some()`.
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome>;

    /// [`Schedule::step`], but `None` when nothing happened at the step.
    ///
    /// The compound schedules answer `None` without building the
    /// [`Outcome`] whose `meta` would only say where they stand.
    fn advance(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Option<Outcome>> {
        self.step(now, event).map(Some)
    }

    /// When a step can do more than pass the time.
    ///
    /// Until then every step returns [`Outcome::empty`] and changes nothing
    /// but the time and the number of responses, so an enclosing compound
    /// leaves the steps out and tells their number to [`Schedule::missed`]
    /// before it calls any other method. The answer holds until the next
    /// call of a method that takes `&mut self`. A time that is too early
    /// costs a step; one that is too late loses a reinforcer. The default,
    /// [`Wake::EVERY`], is right for every schedule.
    fn wake(&self) -> Wake {
        Wake::EVERY
    }

    /// Take account of steps that an enclosing compound left out because of
    /// [`Schedule::wake`]: the last of them was at `last`, and `responses`
    /// of them carried a response.
    fn missed(&mut self, _last: f64, _responses: u64) {}

    /// The rows of a compound schedule, which is of no use afterwards.
    #[doc(hidden)]
    fn take_table(&mut self) -> Option<crate::schedules::table::Table> {
        None
    }

    /// Return the schedule to its post-construction state.
    fn reset(&mut self);

    /// Close the current session and start the next one, whose clock
    /// starts again at 0.
    ///
    /// The default is [`Schedule::reset`]: a session starts from the
    /// post-construction state. [`crate::schedules::Lag`] keeps its
    /// completed units, so the comparison set is continuous over
    /// sessions (Page & Neuringer, 1985). The compound and wrapper
    /// schedules (Timeout, ResponseCost, Tandem and the others) use the
    /// default and do not pass the call on, so a Lag inside them is reset.
    fn new_session(&mut self) {
        self.reset();
    }

    /// Start the next cycle at `now`, where an enclosing compound has
    /// just delivered a reinforcer.
    ///
    /// Called by [`crate::schedules::Alternative`] and
    /// [`crate::schedules::Conjunctive`] on their components, and by
    /// [`crate::schedules::SecondOrder`] on its unit at a unit
    /// completion. `reinforced` is whether this schedule itself
    /// reinforced on its last step, or has not been stepped since it was
    /// built, reset or restarted. `now` may be on another clock than
    /// the last step: the sequence compounds set the clocks of their
    /// components back to 0.
    ///
    /// The default is [`Schedule::reset`]. FI, VI, RI and
    /// [`crate::schedules::LimitedHold`] time an interval from `now`
    /// instead, because `reset` would put its start back at time 0 while
    /// the clock goes on: the interval already drawn if `reinforced`,
    /// the next one otherwise. VR, VT and RT go on with their series in
    /// the same way and RR goes on with its draws; FT, VT and RT time the
    /// interval from `now`. DeltaP goes on with its draws and
    /// times its next cycle from `now`. A progressive ratio keeps its
    /// requirement, which only its own reinforcers raise, and counts it
    /// from the reinforcer. Sidman times the next shock and
    /// DiscriminatedAvoidance the inter-trial interval from `now`; Escape
    /// goes on with its trial if `reinforced` and otherwise times the
    /// inter-trial interval from `now`. The compounds (Alternative, Conjunctive,
    /// Concurrent, Multiple, Mixed, Chained, Tandem, SecondOrder,
    /// Overlay, Interpolate, Timeout, ResponseCost) return to their
    /// post-construction state and pass the call on to their components.
    /// Lag keeps its completed units and drops the responses of a unit
    /// left open.
    fn restart(&mut self, _now: f64, _reinforced: bool) {
        self.reset();
    }

    /// Tell the schedule that it came into force at `now`, before any
    /// step there.
    ///
    /// Called by the sequence compounds (Multiple, Chained, Tandem,
    /// Mixed) on the component they enter, with the transition on that
    /// component's own clock, and on their first component when they are
    /// restarted. `since_reinforcer` is the time since the last reinforcer
    /// the compound delivered (0 when the transition delivered it), or
    /// `None` if there was none; completing a non-terminal link of a
    /// chain delivers none.
    ///
    /// The default does nothing. FT, VT, RT and DRO, which otherwise
    /// start their clock on their first step, start it at `now` instead;
    /// a clock that has started keeps the time it had accumulated. FI, VI,
    /// FT, VT and RT with a reinforcer duration wait only for what is left
    /// of the compound's last reinforcer. The compounds and wrappers pass
    /// the call on to their components; the trial-based schedules only tell
    /// them how much of the reinforcer is left. A schedule that is never
    /// told, such as one used alone, starts its clock on its first step.
    fn activate(&mut self, _now: f64, _since_reinforcer: Option<f64>) {}

    /// Tell the schedule that the last reinforcer came `since` before
    /// `now`, or that none did (`None`), in place of what it assumed.
    ///
    /// The interval and time schedules with a reinforcer duration then wait
    /// for what is left of that reinforcer and no longer. Called by
    /// [`crate::schedules::SecondOrder`] on its unit after
    /// [`Schedule::restart`], when a unit completion delivers no
    /// reinforcer. The default does nothing; the compounds and wrappers
    /// pass the call on. Unlike [`Schedule::activate`] it starts no clock.
    fn last_reinforcer(&mut self, _now: f64, _since: Option<f64>) {}

    /// Tell the schedule that its clock stops at `now`, because another
    /// component comes into force.
    ///
    /// The last step may have been earlier, and [`Schedule::restart`] can
    /// come before the next [`Schedule::activate`], at a time on another
    /// clock. A schedule timed by the clock needs to know how far its
    /// interval had come. The default does nothing; the compounds and
    /// wrappers pass the call on.
    fn leave(&mut self, _now: f64) {}

    /// Tell the schedule that the time up to `now` passes without a step.
    ///
    /// [`crate::schedules::Conjunctive`] calls it on a component that is met
    /// and waits for the other. A schedule timed by the clock drops the
    /// intervals that end meanwhile. The default does nothing; the compounds
    /// and wrappers pass the call on.
    ///
    /// # Errors
    ///
    /// Returns [`crate::ContingencyError::State`] when more intervals would
    /// be dropped than a step may pass over.
    fn pass_over(&mut self, _now: f64) -> Result<()> {
        Ok(())
    }

    /// Tell the schedule that a reinforcer was delivered that is not one of
    /// its own.
    ///
    /// The time of a reinforcer ([`Schedule::last_reinforcer`]) does not say
    /// whose it is, because the clock of a component stands still while
    /// another is in force. A compound with a reinforcer duration for each
    /// component, or whose components wait only for their own reinforcers,
    /// needs to know. The default does nothing; the compounds and wrappers
    /// pass the call on.
    fn other_reinforcer(&mut self) {}

    /// Forget where the interval in progress stands on the clock: the delay
    /// of reinforcement that it timed was cancelled, and the next one lasts
    /// a whole interval from the next [`Schedule::activate`] or step.
    ///
    /// Only a schedule timed by the clock keeps its place over
    /// [`Schedule::restart`], so the default does nothing. The compounds
    /// that can be a delay ([`Schedule::needs_no_response`]) pass the call
    /// on.
    fn start_over(&mut self) {}

    /// Report whether a response `event` at `now` would reinforce,
    /// without changing this schedule's state.
    ///
    /// Returns `Some(..)` only for schedules whose reinforcer can be
    /// held inside the schedule: a time tick never reinforces them and
    /// responses matter only through the reinforcing one, so a caller
    /// may withhold that response (stepping with `None` instead) to
    /// keep the reinforcer set up. FR, VR, RR, FI, VI and RI implement
    /// it by trying the response on a clone;
    /// [`crate::schedules::LimitedHold`] asks the schedule it wraps and
    /// answers `false` once the hold has elapsed. The default `None`
    /// means the schedule offers no such probe. [`crate::schedules::Concurrent`]
    /// uses it to hold reinforcers during a changeover delay.
    fn probe_response(&self, _now: f64, _event: &ResponseEvent) -> Option<Result<bool>> {
        None
    }

    /// Whether the schedule can tell what a component of
    /// [`crate::schedules::Multiple`] has to tell at the end of its time:
    /// whether a reinforcer is on its way ([`Schedule::is_delaying`]), and
    /// how to take back one that is set up ([`Schedule::cancel_set_up`]).
    /// The default is `false`, and `Multiple` and `Mixed` then refuse the
    /// settings that ask for it.
    fn tells_set_up(&self) -> bool {
        false
    }

    /// Whether the schedule reinforces without a response (FT, VT, RT and
    /// DRO, and sequences of them). As the last links of a chain or tandem
    /// schedule these are a delay of reinforcement.
    fn needs_no_response(&self) -> bool {
        false
    }

    /// Whether the response requirement has been met and the reinforcer
    /// comes after a delay, without another response.
    fn is_delaying(&self) -> bool {
        false
    }

    /// Cancel a reinforcer that is set up at `now` and has not been
    /// delivered: an interval that has run out, or a delay in progress.
    /// The next interval starts at `now`; after a delay, a chain goes back
    /// to its first link. An interval that is still running
    /// is left as it is. The default does nothing.
    fn cancel_set_up(&mut self, _now: f64) {}

    /// The observable state of the schedule after the last step.
    ///
    /// Read-only: calling it changes nothing. The default is empty.
    /// Compound schedules with a position report it here, under the
    /// same names as the Python classes' attributes: `active_index`
    /// (Multiple, Chained, Tandem, Mixed), `unit_completions`
    /// (SecondOrder), `in_timeout` (Timeout) and `balance`
    /// (ResponseCost; left out while the balance is unlimited).
    fn state(&self) -> BTreeMap<String, MetaValue> {
        BTreeMap::new()
    }
}

/// Interval-family schedules wrappable by `LimitedHold` expose two
/// protected hooks. Kept as a separate trait (not part of `Schedule`)
/// so `LimitedHold` can wrap any implementation without leaking the
/// internals into the public `Schedule` surface.
pub trait ArmableSchedule: Schedule {
    /// Absolute monotonic time at which the currently armed interval
    /// elapses.
    fn arm_time(&self) -> f64;

    /// Resample the next interval anchored at `now`, *without*
    /// delivering a reinforcer. Used by `LimitedHold` to withdraw a
    /// missed opportunity.
    fn withdraw_and_rearm(&mut self, now: f64);
}

// -----------------------------------------------------------------------
// Blanket impls for boxed trait objects.
//
// These let `Box<dyn Schedule>` and `Box<dyn ArmableSchedule>` satisfy
// generic bounds like `S: Schedule` / `S: ArmableSchedule`. Without them
// a caller who type-erases a schedule (e.g. in the Python bindings) is
// unable to re-instantiate `LimitedHold<S>` over the erased value.
// -----------------------------------------------------------------------

impl<T: Schedule + ?Sized> Schedule for Box<T> {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        (**self).step(now, event)
    }

    fn advance(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Option<Outcome>> {
        (**self).advance(now, event)
    }

    fn wake(&self) -> Wake {
        (**self).wake()
    }

    fn missed(&mut self, last: f64, responses: u64) {
        (**self).missed(last, responses)
    }

    fn take_table(&mut self) -> Option<crate::schedules::table::Table> {
        (**self).take_table()
    }

    fn reset(&mut self) {
        (**self).reset()
    }

    fn new_session(&mut self) {
        (**self).new_session()
    }

    fn restart(&mut self, now: f64, reinforced: bool) {
        (**self).restart(now, reinforced)
    }

    fn activate(&mut self, now: f64, since_reinforcer: Option<f64>) {
        (**self).activate(now, since_reinforcer)
    }

    fn last_reinforcer(&mut self, now: f64, since: Option<f64>) {
        (**self).last_reinforcer(now, since)
    }

    fn leave(&mut self, now: f64) {
        (**self).leave(now)
    }

    fn pass_over(&mut self, now: f64) -> Result<()> {
        (**self).pass_over(now)
    }

    fn other_reinforcer(&mut self) {
        (**self).other_reinforcer()
    }

    fn start_over(&mut self) {
        (**self).start_over()
    }

    fn probe_response(&self, now: f64, event: &ResponseEvent) -> Option<Result<bool>> {
        (**self).probe_response(now, event)
    }

    fn tells_set_up(&self) -> bool {
        (**self).tells_set_up()
    }

    fn needs_no_response(&self) -> bool {
        (**self).needs_no_response()
    }

    fn is_delaying(&self) -> bool {
        (**self).is_delaying()
    }

    fn cancel_set_up(&mut self, now: f64) {
        (**self).cancel_set_up(now)
    }

    fn state(&self) -> BTreeMap<String, MetaValue> {
        (**self).state()
    }
}

impl<T: ArmableSchedule + ?Sized> ArmableSchedule for Box<T> {
    fn arm_time(&self) -> f64 {
        (**self).arm_time()
    }

    fn withdraw_and_rearm(&mut self, now: f64) {
        (**self).withdraw_and_rearm(now)
    }
}
