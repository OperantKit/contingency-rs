//! Time-based and extinction reinforcement schedules.
//!
//! This module implements the schedules whose reinforcement rule
//! depends on elapsed time alone (or on nothing at all, in the case of
//! extinction):
//!
//! * [`FT`] — Fixed Time. A reinforcer is delivered every `interval`
//!   time units, independently of the subject's behavior.
//! * [`VT`] — Variable Time. Like [`FT`], but inter-reinforcer
//!   intervals are drawn from a Fleshler-Hoffman progression with a
//!   configured mean.
//! * [`RT`] — Random Time. Inter-reinforcer intervals are sampled from
//!   an exponential distribution (memoryless).
//! * [`EXT`] — Extinction. No response is ever reinforced.
//!
//! All three time-based schedules are **response-independent**: the
//! `event` argument to [`Schedule::step`] is ignored for the
//! reinforcement decision. The event, if supplied, is still validated
//! to have the same timestamp as `now` — consistent contract across
//! the schedule family.
//!
//! # Start of the clock
//!
//! A schedule used alone starts its clock on its first step. As a
//! component of a sequence compound (Multiple, Chained, Tandem, Mixed)
//! it starts at the transition into it ([`Schedule::activate`]).
//! With a reinforcer duration, an interval that begins or goes on at a
//! transition waits only as far as the last reinforcer of the compound is
//! still presented: after the completion of a non-terminal link, once that
//! reinforcer has ended, it begins at once.
//!
//! # Single-fire per step
//!
//! If [`Schedule::step`] is called with a `now` that has advanced by
//! more than one scheduled interval since the last call, **only one**
//! reinforcer is emitted. The caller is responsible for stepping
//! frequently enough that this behaviour matches the experimenter's
//! intent.
//!
//! # Interval origin
//!
//! [`Timing`] decides where the next interval is timed from:
//!
//! * [`Timing::FromReinforcer`] (the default): the timer stops while the
//!   reinforcer is presented and the next interval is timed from the end
//!   of the reinforcer — the step that delivered it plus the configured
//!   reinforcer duration (0 by default). Session time excluding
//!   reinforcer time advances by exactly one interval per reinforcer,
//!   and a late step delays every later reinforcer. Procedures that stop
//!   the timers during reinforcement and exclude reinforcement time from
//!   the session include Catania and Reynolds (1968, p. 329), Igaki and
//!   Sakagami (2004, p. 142) and Thrailkill et al. (2018). A caller that
//!   already passes a `now` excluding reinforcer time leaves the
//!   duration at 0.
//! * [`Timing::ByTheClock`]: each interval is timed from the end of the
//!   preceding interval rather than from the reinforcer, as in the
//!   random-interval schedules of Farmer (1963, p. 607) and the fixed
//!   intervals timed "by the clock" (Hearst, 1958, p. 47). The clock is
//!   not stopped during reinforcement (Catania & Reynolds, 1968, p. 378),
//!   so neither the reinforcer duration nor late steps accumulate. A due
//!   time that falls while the previous reinforcer is still presented is
//!   delivered as soon as that reinforcer ends (the 0-s interval of
//!   Catania & Reynolds, 1968, p. 378).
//!
//! # References
//!
//! - Bancroft, S. L., & Bourret, J. C. (2008). Generating variable and
//!   random schedules of reinforcement using Microsoft Excel macros.
//!   *Journal of Applied Behavior Analysis*, 41(2), 227-235.
//!   <https://doi.org/10.1901/jaba.2008.41-227>
//! - Catania, A. C., & Reynolds, G. S. (1968). A quantitative analysis
//!   of the responding maintained by interval schedules of
//!   reinforcement. *Journal of the Experimental Analysis of Behavior*,
//!   11(3, Pt. 2), 327-383. <https://doi.org/10.1901/jeab.1968.11-s327>
//! - Farmer, J. (1963). Properties of behavior under random interval
//!   reinforcement schedules. *Journal of the Experimental Analysis of
//!   Behavior*, 6(4), 607-616. <https://doi.org/10.1901/jeab.1963.6-607>
//! - Fleshler, M., & Hoffman, H. S. (1962). A progression for
//!   generating variable-interval schedules. *Journal of the
//!   Experimental Analysis of Behavior*, 5(4), 529-530.
//!   <https://doi.org/10.1901/jeab.1962.5-529>
//! - Hearst, E. (1958). The behavioral effects of some temporally
//!   defined schedules of reinforcement. *Journal of the Experimental
//!   Analysis of Behavior*, 1(1), 45-55.
//!   <https://doi.org/10.1901/jeab.1958.1-45>
//! - Igaki, T., & Sakagami, T. (2004). Resistance to change in
//!   goldfish. *Behavioural Processes*, 66(2), 139-152.
//!   <https://doi.org/10.1016/j.beproc.2004.01.009>
//! - Skinner, B. F. (1957). *Schedules of reinforcement* (with
//!   C. B. Ferster). Appleton-Century-Crofts.
//! - Thrailkill, E. A., Kimball, R. T., Kelley, M. E., Craig, A. R., &
//!   Podlesnik, C. A. (2018). Greater reinforcement rate during training
//!   increases spontaneous recovery. *Journal of the Experimental
//!   Analysis of Behavior*, 109(1), 238-252.
//!   <https://doi.org/10.1002/jeab.307>
//! - Zeiler, M. D. (1968). Fixed and variable schedules of
//!   response-independent reinforcement. *Journal of the Experimental
//!   Analysis of Behavior*, 11(4), 405-414.
//!   <https://doi.org/10.1901/jeab.1968.11-405>

#[allow(unused_imports)]
use crate::prelude::*;

use crate::helpers::py_random::PyRandom;

use crate::{
    constants::TIME_TOL,
    errors::ContingencyError,
    helpers::checks::{check_event, check_time},
    helpers::fleshler_hoffman::{check_intervals, generate_intervals},
    schedule::{Schedule, Wake},
    types::{Outcome, Reinforcer, ResponseEvent},
    Result,
};

// ---------------------------------------------------------------------
// Interval origin
// ---------------------------------------------------------------------

/// Where the next inter-reinforcer interval of [`FT`], [`VT`] and [`RT`]
/// is timed from. FI and VI take the same setting; see
/// [`crate::schedules::interval`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Timing {
    /// The default. The timer stops while the reinforcer is presented
    /// and the next interval is timed from the end of the reinforcer
    /// (the step that delivered it plus the configured reinforcer
    /// duration). Session time excluding reinforcer time therefore
    /// advances by exactly one interval per reinforcer, and a step that
    /// comes late delays every later reinforcer.
    #[default]
    FromReinforcer,
    /// Each interval is timed from the end of the preceding interval
    /// ("by the clock"), not from the reinforcer. The clock keeps running
    /// during reinforcement, so the reinforcer duration and late steps do
    /// not accumulate: the reinforcer comes on the first step at or after
    /// each due time. A due time that falls while the previous reinforcer
    /// is still presented (an interval shorter than the reinforcer) is
    /// delivered on the first step at or after that reinforcer ends — a
    /// 0-s interval from its end. Due times that one step passes over are
    /// delivered once, not queued; VT and RT use up one interval per
    /// dropped due time.
    ByTheClock,
}

impl Timing {
    /// Parse the spec name: `"from_reinforcer"` or `"by_the_clock"`.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] for any other name.
    pub fn parse(name: &str) -> Result<Self> {
        match name {
            "from_reinforcer" => Ok(Self::FromReinforcer),
            "by_the_clock" => Ok(Self::ByTheClock),
            other => Err(ContingencyError::Config(format!(
                "timing must be \"from_reinforcer\" or \"by_the_clock\", got {other:?}"
            ))),
        }
    }

    /// The spec name of this timing.
    pub fn name(self) -> &'static str {
        match self {
            Self::FromReinforcer => "from_reinforcer",
            Self::ByTheClock => "by_the_clock",
        }
    }
}

/// By the clock, how many intervals one step may pass over. Each takes a
/// draw from the series, so a step has to end.
const MAX_PASSED: f64 = 100_000.0;

/// An error when more than [`MAX_PASSED`] intervals of `mean` fit in the
/// `time` since the next was due.
pub(super) fn check_passed(time: f64, mean: f64) -> Result<()> {
    if time / mean > MAX_PASSED {
        return Err(ContingencyError::State(format!(
            "more than {MAX_PASSED} intervals are over since the last reinforcer; \
             a series timed by the clock needs a nearer time"
        )));
    }
    Ok(())
}

/// A little before the first time at which [`check_passed`] fails for
/// intervals of `mean`, the next of which was due at `due`.
pub(super) fn too_late(due: f64, mean: f64) -> f64 {
    due + mean * (MAX_PASSED * (1.0 - 1e-9))
}

/// The start of the current interval, kept by [`Timing`].
#[derive(Debug, Clone, Default)]
struct IntervalClock {
    timing: Timing,
    reinforcer_duration: f64,
    /// The first step's `now`, or the activation: the origin of the
    /// clock grid.
    origin: Option<f64>,
    /// When the current interval began.
    start: Option<f64>,
    /// When the last reinforcer ends (its step plus the reinforcer duration).
    busy_until: Option<f64>,
    /// The time of the last step or restart, on the current clock.
    mark: f64,
}

impl IntervalClock {
    /// [`Schedule::wake`] with an interval of `interval` in progress.
    fn wake(&self, interval: f64) -> Wake {
        // The first step starts the clock.
        let Some(start) = self.start else {
            return Wake::EVERY;
        };
        Wake {
            time: (start + interval).max(self.busy_until.unwrap_or(f64::NEG_INFINITY)),
            after: u64::MAX,
        }
    }

    fn configured(timing: Timing, reinforcer_duration: f64) -> Result<Self> {
        if !reinforcer_duration.is_finite() || reinforcer_duration < 0.0 {
            return Err(ContingencyError::Config(format!(
                "reinforcer_duration must be finite and >= 0, got {reinforcer_duration}"
            )));
        }
        Ok(Self {
            timing,
            reinforcer_duration,
            ..Self::default()
        })
    }

    /// Whether an interval of `required` has elapsed at `now` (by the
    /// clock, also whether the last reinforcer has ended). The first call
    /// anchors the clock at `now` and returns `false`.
    fn due(&mut self, now: f64, required: f64) -> bool {
        self.mark = now;
        let Some(start) = self.start else {
            self.origin = Some(now);
            self.start = Some(now);
            return false;
        };
        let ended = self.busy_until.is_none_or(|end| now + TIME_TOL >= end);
        now - start + TIME_TOL >= required && ended
    }

    /// The schedule came into force at `now`, `since_reinforcer` after the
    /// last reinforcer. A clock that has not started starts at `now`.
    /// Timed from the reinforcer, the interval goes on when the rest of
    /// that reinforcer is over; this replaces what was left of the
    /// presentation known before, because this clock stood still while
    /// another component was in force.
    fn activate(&mut self, now: f64, since_reinforcer: Option<f64>) {
        let rest =
            since_reinforcer.map_or(0.0, |since| (self.reinforcer_duration - since).max(0.0));
        let known = self.busy_until.map_or(0.0, |end| (end - now).max(0.0));
        let start = self.start.unwrap_or(now);
        self.origin.get_or_insert(now);
        self.busy_until = Some(now + rest);
        self.start = Some(match self.timing {
            Timing::FromReinforcer => start - known + rest,
            Timing::ByTheClock => start,
        });
    }

    /// [`Schedule::last_reinforcer`]. Without a reinforcer duration, or
    /// before the clock has started, there is nothing to wait for.
    fn last_reinforcer(&mut self, now: f64, since: Option<f64>) {
        if self.reinforcer_duration > 0.0 && self.start.is_some() {
            self.activate(now, since);
        }
    }

    /// Start the next interval after a reinforcer delivered at `now` that
    /// ended an interval of `spent` (VT, RT). By the clock the caller then
    /// drops the intervals that also ended by `now` with [`Self::skip`].
    fn begin_next(&mut self, now: f64, spent: f64) {
        let start = self.start.unwrap_or(now);
        self.busy_until = Some(now + self.reinforcer_duration);
        self.start = Some(match self.timing {
            Timing::FromReinforcer => now + self.reinforcer_duration,
            Timing::ByTheClock => start + spent,
        });
    }

    /// FT: like [`Self::begin_next`] with every interval `interval`. By
    /// the clock the next due time is the first multiple of `interval`
    /// from the origin after `now`, computed directly so that neither a
    /// long gap nor the float sum of many intervals is iterated.
    fn begin_next_fixed(&mut self, now: f64, interval: f64) {
        self.busy_until = Some(now + self.reinforcer_duration);
        self.start = Some(
            self.last_on_the_clock(now, interval)
                .unwrap_or(now + self.reinforcer_duration),
        );
    }

    /// By the clock, whether the interval `required` that has just begun
    /// already ended at `now` (so it is dropped rather than queued).
    fn passed(&self, now: f64, required: f64) -> bool {
        match (self.timing, self.start) {
            (Timing::ByTheClock, Some(start)) => start + required <= now + TIME_TOL,
            _ => false,
        }
    }

    /// Drop the interval `required`; `false` if the start could not
    /// advance (an interval below the float resolution of the start), so
    /// the caller stops dropping instead of looping.
    fn skip(&mut self, required: f64) -> bool {
        match self.start {
            Some(start) if start + required > start => {
                self.start = Some(start + required);
                true
            }
            _ => false,
        }
    }

    /// Whether an interval of `required` is over at `now` and its
    /// reinforcer has not been delivered.
    fn is_set_up(&self, now: f64, required: f64) -> bool {
        self.start
            .is_some_and(|start| now - start + TIME_TOL >= required)
    }

    /// Take back the reinforcer of an interval of `spent` that is over at
    /// `now`. By the clock the caller then drops the intervals that also
    /// ended by `now` with [`Self::skip`] (VT, RT).
    fn cancel(&mut self, now: f64, spent: f64) {
        self.start = Some(match (self.timing, self.start) {
            (Timing::ByTheClock, Some(start)) => start + spent,
            _ => now,
        });
    }

    /// FT: like [`Self::cancel`] with every interval `interval`.
    fn cancel_fixed(&mut self, now: f64, interval: f64) {
        self.start = Some(self.last_on_the_clock(now, interval).unwrap_or(now));
    }

    /// [`Self::wake`] of a series: [`Self::check_passed`] can fail before the
    /// reinforcer in progress ends.
    fn wake_series(&self, interval: f64, mean: f64) -> Wake {
        let wake = self.wake(interval);
        match (self.timing, self.start) {
            (Timing::ByTheClock, Some(start)) => Wake {
                time: wake.time.min(too_late(start, mean)),
                ..wake
            },
            _ => wake,
        }
    }

    /// By the clock, [`check_passed`] at `now` for intervals of `mean`.
    fn check_passed(&self, now: f64, mean: f64) -> Result<()> {
        match (self.timing, self.start) {
            (Timing::ByTheClock, Some(start)) => check_passed(now - start, mean),
            _ => Ok(()),
        }
    }

    /// [`Schedule::start_over`]. Returns whether an interval had begun.
    fn start_over(&mut self) -> bool {
        let begun = self.timing == Timing::ByTheClock && self.start.is_some();
        if begun {
            self.reset();
        }
        begun
    }

    /// By the clock, the last multiple of `interval` from the origin by
    /// `now`.
    fn last_on_the_clock(&self, now: f64, interval: f64) -> Option<f64> {
        let origin = self.origin.filter(|_| self.timing == Timing::ByTheClock)?;
        let k = ((now + TIME_TOL - origin) / interval).floor();
        Some(origin + k * interval)
    }

    fn reset(&mut self) {
        self.origin = None;
        self.start = None;
        self.busy_until = None;
        self.mark = 0.0;
    }

    /// A compound delivered a reinforcer at `now`, which may be on another
    /// clock than the last step. By the clock the interval in progress goes
    /// on. Timed from the reinforcer, the next one begins at the end of the
    /// reinforcer; without a reinforcer duration it begins at the next step
    /// or at [`Schedule::activate`]. Returns whether a new interval begins.
    fn restart(&mut self, now: f64) -> bool {
        let started = self.start.is_some();
        if self.timing == Timing::ByTheClock {
            let shift = (now - self.mark).min(0.0);
            self.origin = self.origin.map(|t| t + shift);
            self.start = self.start.map(|t| t + shift);
            self.busy_until = started.then_some(now + self.reinforcer_duration);
            self.mark = now;
            return false;
        }
        self.reset();
        if started && self.reinforcer_duration > 0.0 {
            let end = now + self.reinforcer_duration;
            self.origin = Some(now);
            self.busy_until = Some(end);
            self.start = Some(end);
        }
        true
    }

    fn leave(&mut self, now: f64) {
        self.mark = self.mark.max(now);
    }
}

// ---------------------------------------------------------------------
// FT — Fixed Time
// ---------------------------------------------------------------------

/// Fixed-Time schedule: a reinforcer every `interval` time units.
///
/// Response-independent: `event` is validated but ignored for the
/// reinforcement decision. The first [`Schedule::step`] call anchors
/// the schedule's internal clock at `now`; the first reinforcer
/// therefore fires after one full `interval` has elapsed from that
/// first step.
///
/// Only one reinforcer is emitted per step; missed intervals are
/// **not** queued.
///
/// # References
///
/// - Skinner, B. F. (1957). *Schedules of reinforcement*.
/// - Zeiler, M. D. (1968). Fixed and variable schedules of
///   response-independent reinforcement. *JEAB*, 11(4), 405-414.
#[derive(Debug, Clone)]
pub struct FT {
    interval: f64,
    clock: IntervalClock,
    last_now: Option<f64>,
}

impl FT {
    /// Construct an FT schedule with the given fixed interval.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `interval <= 0` or is
    /// non-finite.
    pub fn new(interval: f64) -> Result<Self> {
        if !interval.is_finite() || interval <= 0.0 {
            return Err(ContingencyError::Config(format!(
                "FT requires interval > 0, got {interval}"
            )));
        }
        Ok(Self {
            interval,
            clock: IntervalClock::default(),
            last_now: None,
        })
    }

    /// Set where each interval is timed from and how long a reinforcer
    /// is presented (see [`Timing`]). [`Self::new`] gives
    /// `Timing::FromReinforcer` with a reinforcer duration of 0.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `reinforcer_duration` is
    /// negative or non-finite.
    pub fn with_timing(mut self, timing: Timing, reinforcer_duration: f64) -> Result<Self> {
        self.clock = IntervalClock::configured(timing, reinforcer_duration)?;
        Ok(self)
    }

    /// Where each interval is timed from.
    pub fn timing(&self) -> Timing {
        self.clock.timing
    }

    /// The configured reinforcer duration.
    pub fn reinforcer_duration(&self) -> f64 {
        self.clock.reinforcer_duration
    }

    /// The configured fixed interval.
    pub fn interval(&self) -> f64 {
        self.interval
    }
}

impl Schedule for FT {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        check_time(now, self.last_now)?;
        check_event(now, event)?;
        self.last_now = Some(now);
        if !self.clock.due(now, self.interval) {
            return Ok(Outcome::empty());
        }
        self.clock.begin_next_fixed(now, self.interval);
        Ok(Outcome::reinforced(Reinforcer::at(now)))
    }

    fn wake(&self) -> Wake {
        self.clock.wake(self.interval)
    }

    fn missed(&mut self, last: f64, _responses: u64) {
        self.last_now = Some(last);
        self.clock.mark = last;
    }

    fn reset(&mut self) {
        self.clock.reset();
        self.last_now = None;
    }

    /// The next interval is timed from the reinforcer at `now`, or goes on
    /// by the clock (see [`Timing`]).
    fn restart(&mut self, now: f64, _reinforced: bool) {
        self.clock.restart(now);
        self.last_now = None;
    }

    /// The first interval begins at `now` (see [`Timing`]); one that has
    /// begun goes on.
    fn activate(&mut self, now: f64, since_reinforcer: Option<f64>) {
        self.clock.activate(now, since_reinforcer);
    }

    fn last_reinforcer(&mut self, now: f64, since: Option<f64>) {
        self.clock.last_reinforcer(now, since);
    }

    fn leave(&mut self, now: f64) {
        self.clock.leave(now);
    }

    fn pass_over(&mut self, now: f64) -> Result<()> {
        self.leave(now);
        if self.clock.passed(now, self.interval) {
            self.clock.cancel_fixed(now, self.interval);
        }
        Ok(())
    }

    fn start_over(&mut self) {
        self.clock.start_over();
    }

    fn tells_set_up(&self) -> bool {
        true
    }

    fn needs_no_response(&self) -> bool {
        true
    }

    fn cancel_set_up(&mut self, now: f64) {
        if self.clock.is_set_up(now, self.interval) {
            self.clock.cancel_fixed(now, self.interval);
        }
    }
}

// ---------------------------------------------------------------------
// VT — Variable Time
// ---------------------------------------------------------------------

/// Variable-Time schedule driven by a Fleshler-Hoffman progression.
///
/// A pool of `n_intervals` intervals with arithmetic mean
/// `mean_interval` is generated via
/// [`generate_intervals`][crate::helpers::fleshler_hoffman::generate_intervals].
/// The first interval becomes the current requirement. When the pool
/// is exhausted, a fresh pool is generated using a sub-seed drawn from
/// the master RNG, preserving determinism.
///
/// The first call to [`Schedule::step`] anchors the clock at `now`;
/// the first reinforcer therefore fires after one interval has elapsed
/// from that first step.
///
/// # Determinism
///
/// [`Self::reset`] rebuilds the master RNG from the original seed and
/// regenerates the opening sequence, making the post-reset trajectory
/// bit-identical to the first run (for a given seed). Cross-port
/// bit-identity with Python is *not* guaranteed — both ports use
/// different RNG engines.
///
/// # References
///
/// - Fleshler, M., & Hoffman, H. S. (1962). *JEAB*, 5(4), 529-530.
/// - Zeiler, M. D. (1968). *JEAB*, 11(4), 405-414.
#[derive(Debug, Clone)]
pub struct VT {
    mean: f64,
    n_intervals: usize,
    master_seed: Option<u64>,
    master_rng: PyRandom,
    sequence: Vec<f64>,
    cursor: usize,
    required: f64,
    clock: IntervalClock,
    last_now: Option<f64>,
}

impl VT {
    /// Construct a VT schedule with the given mean interval.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `mean_interval <= 0` or
    /// non-finite, if `n_intervals == 0` or exceeds
    /// [`N_INTERVALS_MAX`][crate::helpers::fleshler_hoffman::N_INTERVALS_MAX],
    /// or if the intervals do not add up to a finite number.
    pub fn new(mean_interval: f64, n_intervals: usize, seed: Option<u64>) -> Result<Self> {
        if !mean_interval.is_finite() || mean_interval <= 0.0 {
            return Err(ContingencyError::Config(format!(
                "VT requires mean_interval > 0, got {mean_interval}"
            )));
        }
        if n_intervals == 0 {
            return Err(ContingencyError::Config(
                "VT requires n_intervals >= 1".into(),
            ));
        }
        check_intervals("VT", mean_interval, n_intervals)?;
        let master_rng = PyRandom::from_optional_seed(seed);
        let mut this = Self {
            mean: mean_interval,
            n_intervals,
            master_seed: seed,
            master_rng,
            sequence: Vec::new(),
            cursor: 0,
            required: 0.0,
            clock: IntervalClock::default(),
            last_now: None,
        };
        this.reload_sequence();
        Ok(this)
    }

    /// Set where each interval is timed from and how long a reinforcer
    /// is presented (see [`Timing`]). [`Self::new`] gives
    /// `Timing::FromReinforcer` with a reinforcer duration of 0.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `reinforcer_duration` is
    /// negative or non-finite.
    pub fn with_timing(mut self, timing: Timing, reinforcer_duration: f64) -> Result<Self> {
        self.clock = IntervalClock::configured(timing, reinforcer_duration)?;
        Ok(self)
    }

    /// Where each interval is timed from.
    pub fn timing(&self) -> Timing {
        self.clock.timing
    }

    /// The configured reinforcer duration.
    pub fn reinforcer_duration(&self) -> f64 {
        self.clock.reinforcer_duration
    }

    /// Configured mean interval.
    pub fn mean_interval(&self) -> f64 {
        self.mean
    }

    /// Configured number of intervals per pool.
    pub fn n_intervals(&self) -> usize {
        self.n_intervals
    }

    fn next_sub_seed(&mut self) -> u64 {
        // Same draw as the Python `rng.randrange(0, 2**31 - 1)`; the
        // sub-seed seeds a fresh `PyRandom` inside `generate_intervals`.
        self.master_rng.randrange(0, 2_147_483_647)
    }

    fn reload_sequence(&mut self) {
        let sub_seed = self.next_sub_seed();
        self.sequence = generate_intervals(self.mean, self.n_intervals, Some(sub_seed));
        self.cursor = 0;
        self.required = self.sequence[0];
    }

    /// Take the next interval; by the clock, drop those that also ended by
    /// `now`.
    fn next_requirement(&mut self, now: f64) {
        self.advance_requirement();
        self.drop_passed(now);
    }

    /// Does nothing if they are too many, which the next step reports.
    fn drop_passed(&mut self, now: f64) {
        if self.clock.check_passed(now, self.mean).is_err() {
            return;
        }
        while self.clock.passed(now, self.required) && self.clock.skip(self.required) {
            self.advance_requirement();
        }
    }

    fn advance_requirement(&mut self) {
        self.cursor += 1;
        if self.cursor >= self.sequence.len() {
            self.reload_sequence();
        } else {
            self.required = self.sequence[self.cursor];
        }
    }
}

impl Schedule for VT {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        check_time(now, self.last_now)?;
        check_event(now, event)?;
        self.clock.check_passed(now, self.mean)?;
        self.last_now = Some(now);
        if !self.clock.due(now, self.required) {
            return Ok(Outcome::empty());
        }
        self.clock.begin_next(now, self.required);
        self.next_requirement(now);
        Ok(Outcome::reinforced(Reinforcer::at(now)))
    }

    fn wake(&self) -> Wake {
        self.clock.wake_series(self.required, self.mean)
    }

    fn missed(&mut self, last: f64, _responses: u64) {
        self.last_now = Some(last);
        self.clock.mark = last;
    }

    fn reset(&mut self) {
        self.master_rng = PyRandom::from_optional_seed(self.master_seed);
        self.clock.reset();
        self.last_now = None;
        self.reload_sequence();
    }

    /// The first interval begins at `now` (see [`Timing`]); one that has
    /// begun goes on.
    fn activate(&mut self, now: f64, since_reinforcer: Option<f64>) {
        self.clock.activate(now, since_reinforcer);
    }

    fn last_reinforcer(&mut self, now: f64, since: Option<f64>) {
        self.clock.last_reinforcer(now, since);
    }

    fn leave(&mut self, now: f64) {
        self.clock.leave(now);
    }

    fn pass_over(&mut self, now: f64) -> Result<()> {
        self.leave(now);
        self.clock.check_passed(now, self.mean)?;
        self.drop_passed(now);
        Ok(())
    }

    fn start_over(&mut self) {
        if self.clock.start_over() {
            self.advance_requirement();
        }
    }

    /// Time the next interval of the series from the next step. After
    /// its own reinforcer (`reinforced`) that interval has already been
    /// taken.
    fn restart(&mut self, now: f64, reinforced: bool) {
        if self.clock.restart(now) && !reinforced {
            self.advance_requirement();
        }
        self.last_now = None;
    }

    fn tells_set_up(&self) -> bool {
        true
    }

    fn needs_no_response(&self) -> bool {
        true
    }

    fn cancel_set_up(&mut self, now: f64) {
        if self.clock.is_set_up(now, self.required) {
            self.clock.cancel(now, self.required);
            self.next_requirement(now);
        }
    }
}

// ---------------------------------------------------------------------
// RT — Random Time
// ---------------------------------------------------------------------

/// Random-Time schedule with exponentially distributed intervals.
///
/// At any moment the probability of a reinforcer in the next
/// infinitesimal interval `dt` is `dt / mean_interval` independent of
/// elapsed time (memoryless property). RT is the time-based analogue
/// of RR.
///
/// Intervals are drawn via `rng.expovariate(1.0 / mean)`, i.e.
/// `-(1 - r).ln() / (1 / mean)` with `r = rng.random()`. An initial interval is drawn at
/// construction so the first reinforcer has an expected wait of
/// `mean_interval` from the first-step anchor.
///
/// [`Self::reset`] restores the RNG to the state it had at
/// construction, so the draw sequence replays bit-identically (for a
/// given seed).
///
/// # References
///
/// - Catania, A. C., & Reynolds, G. S. (1968). *JEAB*, 11(3, Pt. 2),
///   327-383.
#[derive(Debug, Clone)]
pub struct RT {
    mean: f64,
    initial_rng: PyRandom,
    current_rng: PyRandom,
    required: f64,
    clock: IntervalClock,
    last_now: Option<f64>,
}

impl RT {
    /// Construct an RT schedule with the given exponential-distribution
    /// mean.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `mean_interval <= 0` or
    /// non-finite.
    pub fn new(mean_interval: f64, seed: Option<u64>) -> Result<Self> {
        if !mean_interval.is_finite() || mean_interval <= 0.0 {
            return Err(ContingencyError::Config(format!(
                "RT requires mean_interval > 0, got {mean_interval}"
            )));
        }
        let initial_rng = PyRandom::from_optional_seed(seed);
        let mut current_rng = initial_rng.clone();
        let required = Self::draw_interval(&mut current_rng, mean_interval);
        Ok(Self {
            mean: mean_interval,
            initial_rng,
            current_rng,
            required,
            clock: IntervalClock::default(),
            last_now: None,
        })
    }

    /// Set where each interval is timed from and how long a reinforcer
    /// is presented (see [`Timing`]). [`Self::new`] gives
    /// `Timing::FromReinforcer` with a reinforcer duration of 0.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `reinforcer_duration` is
    /// negative or non-finite.
    pub fn with_timing(mut self, timing: Timing, reinforcer_duration: f64) -> Result<Self> {
        self.clock = IntervalClock::configured(timing, reinforcer_duration)?;
        Ok(self)
    }

    /// Where each interval is timed from.
    pub fn timing(&self) -> Timing {
        self.clock.timing
    }

    /// The configured reinforcer duration.
    pub fn reinforcer_duration(&self) -> f64 {
        self.clock.reinforcer_duration
    }

    /// Configured mean interval.
    pub fn mean_interval(&self) -> f64 {
        self.mean
    }

    /// Take the next interval; by the clock, drop those that also ended by
    /// `now`.
    fn next_requirement(&mut self, now: f64) {
        self.required = Self::draw_interval(&mut self.current_rng, self.mean);
        self.drop_passed(now);
    }

    /// Does nothing if they are too many, which the next step reports.
    fn drop_passed(&mut self, now: f64) {
        if self.clock.check_passed(now, self.mean).is_err() {
            return;
        }
        while self.clock.passed(now, self.required) && self.clock.skip(self.required) {
            self.required = Self::draw_interval(&mut self.current_rng, self.mean);
        }
    }

    fn draw_interval(rng: &mut PyRandom, mean: f64) -> f64 {
        // Same call as the Python `rng.expovariate(1.0 / mean)`. The
        // rate is divided by (not `mean` multiplied by) so the last ulp
        // matches the Python draw.
        rng.expovariate(1.0 / mean)
    }
}

impl Schedule for RT {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        check_time(now, self.last_now)?;
        check_event(now, event)?;
        self.clock.check_passed(now, self.mean)?;
        self.last_now = Some(now);
        if !self.clock.due(now, self.required) {
            return Ok(Outcome::empty());
        }
        self.clock.begin_next(now, self.required);
        self.next_requirement(now);
        Ok(Outcome::reinforced(Reinforcer::at(now)))
    }

    fn wake(&self) -> Wake {
        self.clock.wake_series(self.required, self.mean)
    }

    fn missed(&mut self, last: f64, _responses: u64) {
        self.last_now = Some(last);
        self.clock.mark = last;
    }

    fn reset(&mut self) {
        self.current_rng = self.initial_rng.clone();
        self.required = Self::draw_interval(&mut self.current_rng, self.mean);
        self.clock.reset();
        self.last_now = None;
    }

    /// The first interval begins at `now` (see [`Timing`]); one that has
    /// begun goes on.
    fn activate(&mut self, now: f64, since_reinforcer: Option<f64>) {
        self.clock.activate(now, since_reinforcer);
    }

    fn last_reinforcer(&mut self, now: f64, since: Option<f64>) {
        self.clock.last_reinforcer(now, since);
    }

    fn leave(&mut self, now: f64) {
        self.clock.leave(now);
    }

    fn pass_over(&mut self, now: f64) -> Result<()> {
        self.leave(now);
        self.clock.check_passed(now, self.mean)?;
        self.drop_passed(now);
        Ok(())
    }

    fn start_over(&mut self) {
        if self.clock.start_over() {
            self.required = Self::draw_interval(&mut self.current_rng, self.mean);
        }
    }

    /// Time the next interval drawn from the next step. After its own
    /// reinforcer (`reinforced`) that interval has already been drawn.
    fn restart(&mut self, now: f64, reinforced: bool) {
        if self.clock.restart(now) && !reinforced {
            self.required = Self::draw_interval(&mut self.current_rng, self.mean);
        }
        self.last_now = None;
    }

    fn tells_set_up(&self) -> bool {
        true
    }

    fn needs_no_response(&self) -> bool {
        true
    }

    fn cancel_set_up(&mut self, now: f64) {
        if self.clock.is_set_up(now, self.required) {
            self.clock.cancel(now, self.required);
            self.next_requirement(now);
        }
    }
}

// ---------------------------------------------------------------------
// EXT — Extinction
// ---------------------------------------------------------------------

/// Extinction: no response is ever reinforced.
///
/// EXT is essentially stateless — [`Schedule::step`] always returns an
/// un-reinforced [`Outcome`], regardless of `now`, `event`, or how
/// often it is called. The only dynamic state is `last_now`, retained
/// solely to enforce the monotonic-time contract shared by all
/// schedules.
///
/// # References
///
/// - Skinner, B. F. (1957). *Schedules of reinforcement*.
#[derive(Debug, Default, Clone)]
pub struct EXT {
    last_now: Option<f64>,
}

impl EXT {
    /// Construct a fresh EXT schedule.
    pub fn new() -> Self {
        Self::default()
    }
}

impl Schedule for EXT {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        check_time(now, self.last_now)?;
        check_event(now, event)?;
        self.last_now = Some(now);
        Ok(Outcome::empty())
    }

    fn wake(&self) -> Wake {
        Wake::NEVER
    }

    fn missed(&mut self, last: f64, _responses: u64) {
        self.last_now = Some(last);
    }

    fn reset(&mut self) {
        self.last_now = None;
    }

    fn tells_set_up(&self) -> bool {
        true
    }
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // --- FT -----------------------------------------------------------

    #[test]
    fn ft_rejects_non_positive_interval() {
        assert!(FT::new(0.0).is_err());
        assert!(FT::new(-1.0).is_err());
        assert!(FT::new(f64::NAN).is_err());
        assert!(FT::new(f64::INFINITY).is_err());
    }

    #[test]
    fn ft_first_step_anchors_no_reinforce() {
        let mut s = FT::new(5.0).unwrap();
        let o = s.step(0.0, None).unwrap();
        assert!(!o.reinforced);
    }

    #[test]
    fn ft_does_not_reinforce_before_interval() {
        let mut s = FT::new(5.0).unwrap();
        assert!(!s.step(0.0, None).unwrap().reinforced);
        for &t in &[1.0, 2.0, 3.0, 4.999] {
            assert!(!s.step(t, None).unwrap().reinforced, "fired early at t={t}");
        }
    }

    #[test]
    fn ft_reinforces_at_interval_boundary() {
        let mut s = FT::new(5.0).unwrap();
        s.step(0.0, None).unwrap();
        // Boundary within TIME_TOL should still fire.
        let o = s.step(5.0 - 1e-12, None).unwrap();
        assert!(o.reinforced);
        let r = o.reinforcer.as_ref().unwrap();
        assert!((r.time - (5.0 - 1e-12)).abs() < 1e-9);
        assert_eq!(r.label, "SR+");
        assert_eq!(r.magnitude, 1.0);
    }

    #[test]
    fn ft_reinforces_at_exactly_interval() {
        let mut s = FT::new(5.0).unwrap();
        s.step(0.0, None).unwrap();
        let o = s.step(5.0, None).unwrap();
        assert!(o.reinforced);
        assert_eq!(o.reinforcer.as_ref().unwrap().time, 5.0);
    }

    #[test]
    fn ft_single_fire_per_step_even_when_late() {
        let mut s = FT::new(5.0).unwrap();
        s.step(0.0, None).unwrap();
        // Skip ahead by >3 intervals. Only ONE reinforcer should fire.
        let o = s.step(20.0, None).unwrap();
        assert!(o.reinforced);
        assert_eq!(o.reinforcer.as_ref().unwrap().time, 20.0);
        // Next reinforcer requires a full fresh interval from t=20.
        assert!(!s.step(24.0, None).unwrap().reinforced);
        assert!(s.step(25.0, None).unwrap().reinforced);
    }

    #[test]
    fn ft_periodic_firing() {
        let mut s = FT::new(5.0).unwrap();
        s.step(0.0, None).unwrap();
        let mut fires = 0;
        let mut last_fire = 0.0;
        for i in 1..=20 {
            let t = i as f64;
            let o = s.step(t, None).unwrap();
            if o.reinforced {
                fires += 1;
                assert!((t - last_fire - 5.0).abs() < 1e-9 || last_fire == 0.0 && t == 5.0);
                last_fire = t;
            }
        }
        // fires at t = 5, 10, 15, 20 → 4 reinforcers
        assert_eq!(fires, 4);
    }

    #[test]
    fn ft_response_does_not_affect_timing() {
        let mut s = FT::new(5.0).unwrap();
        s.step(0.0, None).unwrap();
        // Responses at every tick — should make no difference.
        for i in 1..5 {
            let t = i as f64;
            let ev = ResponseEvent::new(t);
            assert!(!s.step(t, Some(&ev)).unwrap().reinforced);
        }
        let ev = ResponseEvent::new(5.0);
        assert!(s.step(5.0, Some(&ev)).unwrap().reinforced);
    }

    #[test]
    fn ft_reset_clears_anchor() {
        let mut s = FT::new(5.0).unwrap();
        s.step(0.0, None).unwrap();
        s.step(5.0, None).unwrap();
        s.reset();
        // After reset the next step anchors afresh; no reinforcer.
        assert!(!s.step(100.0, None).unwrap().reinforced);
        assert!(!s.step(104.0, None).unwrap().reinforced);
        assert!(s.step(105.0, None).unwrap().reinforced);
    }

    // --- VT -----------------------------------------------------------

    #[test]
    fn vt_rejects_invalid_params() {
        assert!(VT::new(0.0, 12, Some(0)).is_err());
        assert!(VT::new(-1.0, 12, Some(0)).is_err());
        assert!(VT::new(30.0, 0, Some(0)).is_err());
        assert!(VT::new(f64::NAN, 12, Some(0)).is_err());
    }

    #[test]
    fn vt_constructs_with_seed() {
        let s = VT::new(30.0, 12, Some(42)).unwrap();
        assert_eq!(s.mean_interval(), 30.0);
        assert_eq!(s.n_intervals(), 12);
    }

    #[test]
    fn vt_each_cycle_uses_every_fleshler_hoffman_value_once() {
        // Step exactly when each interval elapses; the realized
        // intervals, cut into blocks of n, must each be one full
        // Fleshler-Hoffman cycle (sampling without replacement).
        for n in [3usize, 4, 5] {
            let mean = 10.0;
            let mut expected = generate_intervals(mean, n, Some(0));
            expected.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let mut s = VT::new(mean, n, Some(11)).unwrap();
            assert!(!s.step(0.0, None).unwrap().reinforced);
            let mut prev = 0.0_f64;
            let mut intervals = Vec::new();
            for _ in 0..(3 * n) {
                let t = prev + s.required;
                assert!(s.step(t, None).unwrap().reinforced);
                intervals.push(t - prev);
                prev = t;
            }
            for block in intervals.chunks(n) {
                let mut got = block.to_vec();
                got.sort_by(|a, b| a.partial_cmp(b).unwrap());
                for (g, e) in got.iter().zip(&expected) {
                    assert!(
                        (g - e).abs() < 1e-9,
                        "n={n} block={block:?} expected={expected:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn vt_first_step_does_not_reinforce() {
        let mut s = VT::new(30.0, 12, Some(42)).unwrap();
        assert!(!s.step(0.0, None).unwrap().reinforced);
    }

    #[test]
    fn vt_mean_rate_matches_parameter() {
        // Simulate tightly-spaced steps and count reinforcers. The
        // empirical mean inter-reinforcement interval should be close
        // to `mean_interval`.
        let mean = 5.0;
        let mut s = VT::new(mean, 12, Some(7)).unwrap();
        let dt = 0.01;
        let horizon = 5000.0; // → ~1000 expected reinforcers
        let mut t = 0.0;
        let mut fires = 0u64;
        while t < horizon {
            let o = s.step(t, None).unwrap();
            if o.reinforced {
                fires += 1;
            }
            t += dt;
        }
        let observed_mean = horizon / fires as f64;
        // 5% tolerance band for ~1000 samples, mean 5.0.
        assert!(
            (observed_mean - mean).abs() / mean < 0.05,
            "observed={observed_mean}, expected={mean}, fires={fires}"
        );
    }

    #[test]
    fn vt_deterministic_under_seed() {
        let run = |seed: u64| -> Vec<f64> {
            let mut s = VT::new(5.0, 12, Some(seed)).unwrap();
            let mut out = Vec::new();
            let dt = 0.01;
            let mut t = 0.0;
            while t < 200.0 {
                if s.step(t, None).unwrap().reinforced {
                    out.push(t);
                }
                t += dt;
            }
            out
        };
        let a = run(123);
        let b = run(123);
        assert_eq!(a, b);
        let c = run(124);
        assert_ne!(a, c);
    }

    #[test]
    fn vt_reset_replays_trajectory() {
        let mut s = VT::new(5.0, 12, Some(99)).unwrap();
        let capture = |s: &mut VT| -> Vec<f64> {
            let dt = 0.01;
            let mut t = 0.0;
            let mut out = Vec::new();
            while t < 200.0 {
                if s.step(t, None).unwrap().reinforced {
                    out.push(t);
                }
                t += dt;
            }
            out
        };
        let first = capture(&mut s);
        s.reset();
        let second = capture(&mut s);
        assert_eq!(first, second);
        assert!(!first.is_empty());
    }

    // --- RT -----------------------------------------------------------

    #[test]
    fn rt_rejects_non_positive_mean() {
        assert!(RT::new(0.0, Some(0)).is_err());
        assert!(RT::new(-1.0, Some(0)).is_err());
        assert!(RT::new(f64::NAN, Some(0)).is_err());
    }

    #[test]
    fn rt_first_step_does_not_reinforce() {
        let mut s = RT::new(2.0, Some(1)).unwrap();
        assert!(!s.step(0.0, None).unwrap().reinforced);
    }

    #[test]
    fn rt_iri_distribution_is_approximately_exponential() {
        // Fine time grid, long horizon. The empirical mean IRI should
        // be within a few percent of the parameter.
        let mean = 2.0;
        let mut s = RT::new(mean, Some(17)).unwrap();
        let dt = 0.01;
        let horizon = 20_000.0; // ~10,000 expected reinforcers
        let mut t = 0.0;
        let mut fires = 0u64;
        let mut last_fire: Option<f64> = None;
        let mut iris: Vec<f64> = Vec::new();
        while t < horizon {
            let o = s.step(t, None).unwrap();
            if o.reinforced {
                fires += 1;
                if let Some(lf) = last_fire {
                    iris.push(t - lf);
                }
                last_fire = Some(t);
            }
            t += dt;
        }
        assert!(fires > 5_000, "too few reinforcers: {fires}");
        let obs_mean: f64 = iris.iter().copied().sum::<f64>() / iris.len() as f64;
        assert!(
            (obs_mean - mean).abs() / mean < 0.05,
            "obs mean IRI = {obs_mean}, target = {mean}"
        );
        // For exponential(λ=1/mean), variance = mean^2. Check that the
        // empirical variance is of the right order (loose bound — the
        // discretisation dt biases variance slightly downward).
        let var: f64 = iris.iter().map(|x| (x - obs_mean).powi(2)).sum::<f64>() / iris.len() as f64;
        assert!(
            var > 0.5 * mean * mean && var < 2.0 * mean * mean,
            "var = {var}, expected ~{}",
            mean * mean
        );
    }

    #[test]
    fn rt_deterministic_under_seed() {
        let run = |seed: u64| -> Vec<f64> {
            let mut s = RT::new(2.0, Some(seed)).unwrap();
            let mut out = Vec::new();
            let dt = 0.01;
            let mut t = 0.0;
            while t < 100.0 {
                if s.step(t, None).unwrap().reinforced {
                    out.push(t);
                }
                t += dt;
            }
            out
        };
        let a = run(5);
        let b = run(5);
        assert_eq!(a, b);
        let c = run(6);
        assert_ne!(a, c);
    }

    #[test]
    fn rt_reset_replays_trajectory() {
        let mut s = RT::new(2.0, Some(11)).unwrap();
        let capture = |s: &mut RT| -> Vec<f64> {
            let dt = 0.01;
            let mut t = 0.0;
            let mut out = Vec::new();
            while t < 100.0 {
                if s.step(t, None).unwrap().reinforced {
                    out.push(t);
                }
                t += dt;
            }
            out
        };
        let first = capture(&mut s);
        s.reset();
        let second = capture(&mut s);
        assert_eq!(first, second);
        assert!(!first.is_empty());
    }

    // --- EXT ----------------------------------------------------------

    #[test]
    fn ext_never_reinforces_without_events() {
        let mut s = EXT::new();
        for i in 0..100 {
            let t = i as f64 * 0.1;
            assert!(!s.step(t, None).unwrap().reinforced);
        }
    }

    #[test]
    fn ext_never_reinforces_with_events() {
        let mut s = EXT::new();
        for i in 0..100 {
            let t = i as f64 * 0.1;
            let ev = ResponseEvent::new(t);
            assert!(!s.step(t, Some(&ev)).unwrap().reinforced);
        }
    }

    #[test]
    fn ext_reset_clears_last_now() {
        let mut s = EXT::new();
        s.step(10.0, None).unwrap();
        // Non-monotonic before reset → error.
        assert!(matches!(s.step(5.0, None), Err(ContingencyError::State(_))));
        s.reset();
        // Post-reset, t=5.0 is fine.
        assert!(s.step(5.0, None).is_ok());
    }

    #[test]
    fn ext_non_monotonic_time_error() {
        let mut s = EXT::new();
        s.step(1.0, None).unwrap();
        assert!(matches!(s.step(0.5, None), Err(ContingencyError::State(_))));
    }

    #[test]
    fn ext_event_mismatch_error() {
        let mut s = EXT::new();
        let ev = ResponseEvent::new(1.5);
        assert!(matches!(
            s.step(1.0, Some(&ev)),
            Err(ContingencyError::State(_))
        ));
    }

    // --- Shared contract checks ---------------------------------------

    #[test]
    fn ft_non_monotonic_time_rejected() {
        let mut s = FT::new(5.0).unwrap();
        s.step(2.0, None).unwrap();
        assert!(matches!(s.step(1.0, None), Err(ContingencyError::State(_))));
    }

    #[test]
    fn ft_event_time_must_match_now() {
        let mut s = FT::new(5.0).unwrap();
        let ev = ResponseEvent::new(0.5);
        assert!(matches!(
            s.step(1.0, Some(&ev)),
            Err(ContingencyError::State(_))
        ));
    }

    #[test]
    fn vt_non_monotonic_time_rejected() {
        let mut s = VT::new(5.0, 12, Some(1)).unwrap();
        s.step(2.0, None).unwrap();
        assert!(matches!(s.step(1.0, None), Err(ContingencyError::State(_))));
    }

    #[test]
    fn vt_event_time_must_match_now() {
        let mut s = VT::new(5.0, 12, Some(1)).unwrap();
        let ev = ResponseEvent::new(0.5);
        assert!(matches!(
            s.step(1.0, Some(&ev)),
            Err(ContingencyError::State(_))
        ));
    }

    #[test]
    fn rt_non_monotonic_time_rejected() {
        let mut s = RT::new(2.0, Some(1)).unwrap();
        s.step(2.0, None).unwrap();
        assert!(matches!(s.step(1.0, None), Err(ContingencyError::State(_))));
    }

    #[test]
    fn rt_event_time_must_match_now() {
        let mut s = RT::new(2.0, Some(1)).unwrap();
        let ev = ResponseEvent::new(0.5);
        assert!(matches!(
            s.step(1.0, Some(&ev)),
            Err(ContingencyError::State(_))
        ));
    }

    /// Times at which `s` reinforces when stepped at every `now` in `steps`.
    fn fire_times(s: &mut dyn Schedule, steps: &[f64]) -> Vec<f64> {
        steps
            .iter()
            .filter_map(|&t| s.step(t, None).unwrap().reinforcer.map(|r| r.time))
            .collect()
    }

    fn grid(dt: f64, until: f64) -> Vec<f64> {
        let n = (until / dt).round() as usize;
        (0..=n).map(|i| i as f64 * dt).collect()
    }

    fn assert_times(got: &[f64], expected: &[f64]) {
        assert_eq!(
            got.len(),
            expected.len(),
            "got {got:?}, expected {expected:?}"
        );
        for (g, e) in got.iter().zip(expected) {
            assert!((g - e).abs() < 1e-9, "got {got:?}, expected {expected:?}");
        }
    }

    #[test]
    fn timing_parses_its_names() {
        assert_eq!(
            Timing::parse("from_reinforcer").unwrap(),
            Timing::FromReinforcer
        );
        assert_eq!(Timing::parse("by_the_clock").unwrap(), Timing::ByTheClock);
        assert!(Timing::parse("clock").is_err());
        assert_eq!(Timing::default(), Timing::FromReinforcer);
    }

    #[test]
    fn reinforcer_duration_must_be_finite_and_non_negative() {
        assert!(FT::new(5.0)
            .unwrap()
            .with_timing(Timing::FromReinforcer, -1.0)
            .is_err());
        assert!(FT::new(5.0)
            .unwrap()
            .with_timing(Timing::FromReinforcer, f64::NAN)
            .is_err());
        assert!(VT::new(5.0, 12, Some(1))
            .unwrap()
            .with_timing(Timing::ByTheClock, f64::INFINITY)
            .is_err());
        assert!(RT::new(5.0, Some(1))
            .unwrap()
            .with_timing(Timing::FromReinforcer, -0.5)
            .is_err());
    }

    #[test]
    fn ft_default_times_each_interval_from_the_reinforcer_end() {
        // FT 10 with a 3-s reinforcer, stepped every 0.5 s. The timer
        // stops while the reinforcer is presented, so in real time the
        // reinforcers come at 10, 23, 36, 49 and in session time (real
        // time minus the reinforcer time already spent) at 10, 20, 30, 40.
        let mut s = FT::new(10.0)
            .unwrap()
            .with_timing(Timing::FromReinforcer, 3.0)
            .unwrap();
        let got = fire_times(&mut s, &grid(0.5, 55.0));
        assert_times(&got, &[10.0, 23.0, 36.0, 49.0]);
        let session: Vec<f64> = got
            .iter()
            .enumerate()
            .map(|(k, t)| t - 3.0 * k as f64)
            .collect();
        assert_times(&session, &[10.0, 20.0, 30.0, 40.0]);
    }

    #[test]
    fn ft_default_lets_late_steps_accumulate() {
        // Steps every 3 s: each reinforcer is late, and the next interval
        // is timed from the step that delivered it, so the lag carries over.
        let mut s = FT::new(10.0).unwrap();
        assert_times(
            &fire_times(&mut s, &grid(3.0, 60.0)),
            &[12.0, 24.0, 36.0, 48.0, 60.0],
        );
    }

    #[test]
    fn ft_by_the_clock_holds_coarse_steps_to_the_grid() {
        // Same 3-s steps: the reinforcer comes at the first step at or
        // after 10, 20, 30, ... so the lag does not carry over.
        let mut s = FT::new(10.0)
            .unwrap()
            .with_timing(Timing::ByTheClock, 0.0)
            .unwrap();
        assert_times(
            &fire_times(&mut s, &grid(3.0, 60.0)),
            &[12.0, 21.0, 30.0, 42.0, 51.0, 60.0],
        );
    }

    #[test]
    fn ft_by_the_clock_keeps_running_during_reinforcement() {
        // FT 10 by the clock with a 3-s reinforcer: the clock is not
        // stopped, so the reinforcers stay on 10, 20, 30, 40.
        let mut s = FT::new(10.0)
            .unwrap()
            .with_timing(Timing::ByTheClock, 3.0)
            .unwrap();
        assert_times(
            &fire_times(&mut s, &grid(0.5, 45.0)),
            &[10.0, 20.0, 30.0, 40.0],
        );
        // T shorter than the reinforcer: each due time (8, 12, 16) falls
        // while the previous reinforcer is still presented, so each comes
        // as soon as that reinforcer ends — a 0-s interval from its end.
        let mut s = FT::new(4.0)
            .unwrap()
            .with_timing(Timing::ByTheClock, 5.0)
            .unwrap();
        assert_times(
            &fire_times(&mut s, &grid(0.5, 20.0)),
            &[4.0, 9.0, 14.0, 19.0],
        );
    }

    #[test]
    fn ft_by_the_clock_does_not_drift_over_many_intervals() {
        // 0.1 has no exact binary form; summing it a million times drifts by
        // more than TIME_TOL. Stepped exactly at k * 0.1, every step after
        // the first must reinforce.
        let mut s = FT::new(0.1)
            .unwrap()
            .with_timing(Timing::ByTheClock, 0.0)
            .unwrap();
        let steps: Vec<f64> = (0..=1_000_000).map(|k| k as f64 * 0.1).collect();
        assert_eq!(fire_times(&mut s, &steps).len(), 1_000_000);
    }

    #[test]
    fn by_the_clock_crosses_a_long_gap_without_iterating_it() {
        let mut s = FT::new(0.001)
            .unwrap()
            .with_timing(Timing::ByTheClock, 0.0)
            .unwrap();
        let got = fire_times(&mut s, &[0.0, 1.0e6, 1.0e6 + 0.0005, 1.0e6 + 0.001]);
        assert_times(&got, &[1.0e6, 1.0e6 + 0.001]);
        // An interval below the float resolution of the start cannot be
        // dropped; the loop stops instead of spinning.
        let mut clock = IntervalClock::configured(Timing::ByTheClock, 0.0).unwrap();
        assert!(!clock.due(1.0e16, 1.0));
        assert!(!clock.skip(1.0e-3));
    }

    #[test]
    fn ft_by_the_clock_delivers_once_for_grid_points_skipped_by_one_step() {
        let mut s = FT::new(10.0)
            .unwrap()
            .with_timing(Timing::ByTheClock, 0.0)
            .unwrap();
        assert_times(
            &fire_times(&mut s, &[0.0, 35.0, 39.0, 40.0, 49.0, 50.0]),
            &[35.0, 40.0, 50.0],
        );
    }

    #[test]
    fn ft_by_the_clock_reset_reanchors_the_grid() {
        let mut s = FT::new(10.0)
            .unwrap()
            .with_timing(Timing::ByTheClock, 0.0)
            .unwrap();
        fire_times(&mut s, &[0.0, 10.0]);
        s.reset();
        assert_times(
            &fire_times(&mut s, &[100.0, 109.0, 110.0, 121.0]),
            &[110.0, 121.0],
        );
    }

    #[test]
    fn spec_reads_timing_and_reinforcer_duration() {
        use serde_json::json;
        let build = |params| crate::spec::from_spec(&json!({"type": "FT", "params": params}));
        let mut clock = build(json!({"interval": 10.0, "timing": "by_the_clock"})).unwrap();
        assert_times(
            &fire_times(clock.as_mut(), &grid(3.0, 30.0)),
            &[12.0, 21.0, 30.0],
        );
        let mut held = build(json!({"interval": 10.0, "reinforcer_duration": 3.0})).unwrap();
        assert_times(&fire_times(held.as_mut(), &grid(0.5, 25.0)), &[10.0, 23.0]);
        assert!(build(json!({"interval": 10.0, "timing": "clock"})).is_err());
        assert!(build(json!({"interval": 10.0, "reinforcer_duration": -1.0})).is_err());
        let steps = grid(1.5, 200.0);
        let params = json!({"mean_interval": 5.0, "seed": 1,
            "timing": "by_the_clock", "reinforcer_duration": 2.0});
        let mut vt = crate::spec::from_spec(&json!({"type": "VT", "params": params})).unwrap();
        let mut vt_direct = VT::new(5.0, 12, Some(1))
            .unwrap()
            .with_timing(Timing::ByTheClock, 2.0)
            .unwrap();
        let mut vt_default = VT::new(5.0, 12, Some(1)).unwrap();
        let got = fire_times(vt.as_mut(), &steps);
        assert_times(&got, &fire_times(&mut vt_direct, &steps));
        assert_ne!(got, fire_times(&mut vt_default, &steps));
        let mut rt = crate::spec::from_spec(&json!({"type": "RT", "params": params})).unwrap();
        let mut rt_direct = RT::new(5.0, Some(1))
            .unwrap()
            .with_timing(Timing::ByTheClock, 2.0)
            .unwrap();
        let mut rt_default = RT::new(5.0, Some(1)).unwrap();
        let got = fire_times(rt.as_mut(), &steps);
        assert_times(&got, &fire_times(&mut rt_direct, &steps));
        assert_ne!(got, fire_times(&mut rt_default, &steps));
    }

    /// Expected fire times when the due times are `due`, each reinforcer
    /// lasts `duration`, and the schedule is stepped at `steps`: the first
    /// step at or after a due time and after the previous reinforcer has
    /// ended reinforces once, and due times it has passed are dropped.
    fn clock_model(due: &[f64], duration: f64, steps: &[f64]) -> Vec<f64> {
        let mut out = Vec::new();
        let mut i = 0;
        let mut busy_until = f64::NEG_INFINITY;
        for &t in steps {
            if i < due.len() && t + TIME_TOL >= due[i] && t + TIME_TOL >= busy_until {
                out.push(t);
                busy_until = t + duration;
                while i < due.len() && t + TIME_TOL >= due[i] {
                    i += 1;
                }
            }
        }
        out
    }

    fn cumulative(xs: &[f64]) -> Vec<f64> {
        xs.iter()
            .scan(0.0, |acc, x| {
                *acc += x;
                Some(*acc)
            })
            .collect()
    }

    #[test]
    fn vt_by_the_clock_fires_at_the_cumulative_interval_times() {
        let s0 = VT::new(10.0, 12, Some(3))
            .unwrap()
            .with_timing(Timing::ByTheClock, 2.0)
            .unwrap();
        let due = cumulative(&s0.sequence);
        let steps = grid(1.5, due[11] - 1.0);
        let mut s = s0.clone();
        let got = fire_times(&mut s, &steps);
        assert!(got.len() >= 8, "too few reinforcers: {got:?}");
        assert_times(&got, &clock_model(&due, 2.0, &steps));
    }

    #[test]
    fn vt_default_times_each_interval_from_the_reinforcer_end() {
        let s0 = VT::new(10.0, 12, Some(3))
            .unwrap()
            .with_timing(Timing::FromReinforcer, 2.0)
            .unwrap();
        let seq = s0.sequence.clone();
        let mut s = s0;
        let got = fire_times(&mut s, &grid(0.25, 150.0));
        // Each interval starts 2 s after the step that delivered the
        // previous reinforcer and ends at the first 0.25-s step after it.
        let mut start = 0.0;
        for (k, t) in got.iter().enumerate() {
            let due = start + seq[k];
            assert!(
                *t + TIME_TOL >= due && *t < due + 0.25,
                "k={k} t={t} due={due}"
            );
            start = t + 2.0;
        }
        assert!(got.len() >= 8);
    }

    #[test]
    fn rt_by_the_clock_fires_at_the_cumulative_draw_times() {
        let s0 = RT::new(3.0, Some(11))
            .unwrap()
            .with_timing(Timing::ByTheClock, 1.0)
            .unwrap();
        let mut rng = s0.current_rng.clone();
        let mut draws = vec![s0.required];
        for _ in 0..40 {
            draws.push(RT::draw_interval(&mut rng, 3.0));
        }
        let due = cumulative(&draws);
        let steps = grid(0.5, due[30]);
        let mut s = s0.clone();
        assert_times(&fire_times(&mut s, &steps), &clock_model(&due, 1.0, &steps));
    }

    #[test]
    fn rt_default_with_reinforcer_duration_waits_for_the_reinforcer_end() {
        let s0 = RT::new(3.0, Some(11))
            .unwrap()
            .with_timing(Timing::FromReinforcer, 1.0)
            .unwrap();
        let mut rng = s0.current_rng.clone();
        let mut start = 0.0;
        let mut required = s0.required;
        let mut s = s0;
        let got = fire_times(&mut s, &grid(0.5, 60.0));
        for t in &got {
            let due = start + required;
            assert!(*t + TIME_TOL >= due && *t < due + 0.5, "t={t} due={due}");
            start = t + 1.0;
            required = RT::draw_interval(&mut rng, 3.0);
        }
        assert!(got.len() >= 8);
    }

    // --- Outcome shape ------------------------------------------------

    #[test]
    fn ft_reinforcer_is_sr_plus_magnitude_one() {
        let mut s = FT::new(1.0).unwrap();
        s.step(0.0, None).unwrap();
        let o = s.step(1.0, None).unwrap();
        let r = o.reinforcer.unwrap();
        assert_eq!(r.label, "SR+");
        assert_eq!(r.magnitude, 1.0);
        assert_eq!(r.time, 1.0);
    }
}
