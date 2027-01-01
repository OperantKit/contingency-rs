//! Trial-based (discrete-trial) schedules — MTS and Go/NoGo.
//!
//! Rust port of `contingency.schedules.trial_based`. Implements two
//! canonical trial-based paradigms:
//!
//! * [`MatchingToSample`] (MTS) — after a sample stimulus is presented,
//!   the subject chooses among `N` comparison stimuli; the choice matching
//!   the sample is correct.
//! * [`GoNoGo`] — on each trial a Go or NoGo stimulus is presented;
//!   responding on Go is correct, withholding on NoGo is correct.
//!
//! Both drive two kinds of input: ticks (`step(now, None)`) that advance
//! the internal clock, and response events evaluated during
//! response-eligible phases. During the ITI, sample presentation and the
//! retention interval responses are ignored but ticks drive phase
//! transitions.
//!
//! # References
//!
//! Berryman, R., Cumming, W. W., & Nevin, J. A. (1963). Acquisition of
//! delayed matching in the pigeon. *Journal of the Experimental Analysis
//! of Behavior*, 6(1), 101-107. <https://doi.org/10.1901/jeab.1963.6-101>
//!
//! Cumming, W. W., & Berryman, R. (1961). Some data on matching behavior
//! in the pigeon. *Journal of the Experimental Analysis of Behavior*,
//! 4(3), 281-284. <https://doi.org/10.1901/jeab.1961.4-281>
//!
//! Cumming, W. W., & Berryman, R. (1965). The complex discriminated
//! operant: Studies of matching-to-sample and related problems. In D. I.
//! Mostofsky (Ed.), *Stimulus Generalization* (pp. 284-330). Stanford
//! University Press.
//!
//! Ferster, C. B., & Appel, J. B. (1961). Punishment of S-delta responding
//! in matching to sample by time out from positive reinforcement. *Journal
//! of the Experimental Analysis of Behavior*, 4(1), 45-56.
//! <https://doi.org/10.1901/jeab.1961.4-45>
//!
//! Nevin, J. A. (1969). Signal detection theory and operant behavior.
//! *Journal of the Experimental Analysis of Behavior*, 12(3), 475-480.
//! <https://doi.org/10.1901/jeab.1969.12-475>
//!
//! Terman, M., & Terman, J. S. (1973). Latency differentiation of hits and
//! false alarms in an operant-psychophysical test. *Journal of the
//! Experimental Analysis of Behavior*, 20(3), 439-445.
//! <https://doi.org/10.1901/jeab.1973.20-439>

#[allow(unused_imports)]
use crate::prelude::*;

use alloc::collections::BTreeMap;

use crate::helpers::py_random::PyRandom;

use crate::constants::{MAX_TRIALS_PER_STEP, TIME_TOL};
use crate::errors::ContingencyError;

use crate::schedule::{Schedule, Wake};
use crate::schedules::table::{
    as_any, early, schedule_by_table, At, Inside, Labels, Missed, Next, Note, Response, Rule,
    Table, Takes,
};
use crate::types::{MetaValue, Outcome, Reinforcer};
use crate::Result;

fn require_nonneg(name: &str, value: f64) -> Result<f64> {
    if !value.is_finite() || value < 0.0 {
        return Err(ContingencyError::Config(format!(
            "{name} must be >= 0, got {value}"
        )));
    }
    Ok(value)
}

fn require_positive(name: &str, value: f64) -> Result<f64> {
    if !value.is_finite() || value <= 0.0 {
        return Err(ContingencyError::Config(format!(
            "{name} must be > 0, got {value}"
        )));
    }
    Ok(value)
}

fn make_rng(seed: Option<u64>) -> PyRandom {
    PyRandom::from_optional_seed(seed)
}

/// The schedules of the correct outcomes run on a clock that leaves the
/// timeouts out, `stopped` in all. Put the time of what one said at `local`,
/// which is `now` here, back. Ferster & Appel (1961, p. 46) stopped the
/// programmer of the variable interval during a timeout.
fn back_from(said: &mut Outcome, local: f64, stopped: f64, now: f64) {
    if let Some(r) = said.reinforcer.as_mut() {
        // `local + stopped` can differ from `now` in the last digit.
        r.time = if r.time == local {
            now
        } else {
            r.time + stopped
        };
    }
}

/// Pass a note on to the outcome schedules. Those in the first `correct`
/// places leave the timeouts out. The schedules keep their clocks; those with
/// a reinforcer duration wait only for what is left of the last reinforcer.
fn tell_outcomes(note: Note, correct: usize, stopped: f64, at: &mut At<'_>) {
    for i in 0..at.len() {
        let local = |now: f64| if i < correct { now - stopped } else { now };
        let note = match note {
            Note::Reset | Note::Restart { .. } => Note::Reset,
            Note::Activate(now, since) | Note::LastReinforcer(now, since) => {
                Note::LastReinforcer(local(now), since)
            }
            Note::Leave(now) => Note::Leave(local(now)),
            Note::PassOver(now) => Note::PassOver(local(now)),
            Note::OtherReinforcer => note,
            Note::StartOver | Note::CancelSetUp(_) => return,
        };
        at.say(i, note);
    }
}

/// An outcome schedule that was asked.
struct Asked {
    place: usize,
    /// The time of the trial that it was asked for, and on its own clock.
    now: f64,
    local: f64,
    meta: Meta,
}

// ---------------------------------------------------------------------------
// MatchingToSample
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MtsPhase {
    Sample,
    Retention,
    Choice,
    Consequence,
    Iti,
}

/// Correction procedure of [`MatchingToSample`]: whether a baseline
/// trial that ends incorrect is presented again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Correction {
    /// No correction trials.
    #[default]
    Disabled,
    /// Repeat the trial until it is answered correctly.
    Unlimited,
    /// Repeat the trial at most `limit` times (`limit >= 1`), then draw
    /// the next trial.
    Bounded(u32),
}

/// One MTS trial type: a sample, its correct comparison, and the full
/// comparison set (exactly `n_comparisons` distinct stimuli).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrialType {
    /// Sample stimulus name.
    pub sample: String,
    /// Comparison that is correct for this sample.
    pub correct: String,
    /// Comparison stimuli presented on the trial.
    pub comparisons: Vec<String>,
}

impl TrialType {
    /// Construct a trial type.
    pub fn new<S, C, I, T>(sample: S, correct: C, comparisons: I) -> Self
    where
        S: Into<String>,
        C: Into<String>,
        I: IntoIterator<Item = T>,
        T: Into<String>,
    {
        Self {
            sample: sample.into(),
            correct: correct.into(),
            comparisons: comparisons.into_iter().map(Into::into).collect(),
        }
    }
}

fn validate_trial_types(name: &str, types: &[TrialType], n_comparisons: u32) -> Result<()> {
    for tt in types {
        if tt.comparisons.len() != n_comparisons as usize {
            return Err(ContingencyError::Config(format!(
                "{name}: trial type for sample {:?} must have {n_comparisons} comparisons, got {}",
                tt.sample,
                tt.comparisons.len()
            )));
        }
        for (i, c) in tt.comparisons.iter().enumerate() {
            if tt.comparisons[..i].contains(c) {
                return Err(ContingencyError::Config(format!(
                    "{name}: duplicate comparison {c:?} for sample {:?}",
                    tt.sample
                )));
            }
        }
        if !tt.comparisons.contains(&tt.correct) {
            return Err(ContingencyError::Config(format!(
                "{name}: correct {:?} is not among the comparisons for sample {:?}",
                tt.correct, tt.sample
            )));
        }
    }
    Ok(())
}

type Meta = alloc::collections::BTreeMap<String, MetaValue>;

/// Matching-to-sample (MTS) discrete-trial schedule.
///
/// A trial unfolds as `sample -> choice -> iti`. Comparison stimuli are
/// exposed as operanda `choice_0 ... choice_{N-1}`; exactly one is
/// designated correct (sampled uniformly at random at trial start).
///
/// With [`MatchingToSample::with_trial_types`], each block presents every
/// baseline and probe trial type once in a shuffled order, and the
/// comparison positions are shuffled at the start of each trial. Probe
/// trials are scored but never consequated. Each block is shuffled anew,
/// or the order of the first is repeated
/// ([`MatchingToSample::with_reshuffled_blocks`]).
///
/// With [`MatchingToSample::with_correction`], a baseline trial that ends
/// incorrect (a wrong choice or a timeout) is followed, after the ITI, by
/// the same trial: the same correct operandum, sample and comparison
/// positions, with no draw from the random stream. Probe trials are not
/// repeated. Outcome meta then also reports `correction_trial`.
///
/// # Delayed matching-to-sample
///
/// With [`MatchingToSample::with_retention_interval`] a trial unfolds as
/// `sample -> retention -> choice -> iti`. The retention interval is the
/// time from the end of the sample to the onset of the comparisons
/// (Berryman et al., 1963; White, 1985): neither is on, and responses
/// have no effect. `sample_duration` stays the time the sample is on.
/// Blough (1959) instead repeated the sample after a response during the
/// interval; this schedule does not offer that.
///
/// # The procedure of Cumming & Berryman (1961)
///
/// The defaults time the sample, score any response during the choice
/// that is not on the correct comparison as incorrect, end an
/// unanswered choice after `choice_timeout`, start the ITI at the
/// choice and shuffle the comparison positions. Cumming & Berryman
/// (1961, pp. 281-282) differ on each point, and each has a setting:
///
/// * the comparisons appear on a response to the sample —
///   [`MatchingToSample::with_observing_response`];
/// * with the comparisons lit, a further response to the sample key has
///   no effect — [`MatchingToSample::with_noncomparison_responses_ignored`];
/// * 3 s of grain or of blackout, and the 25 s ITI starts at its end —
///   [`MatchingToSample::with_outcome_durations`];
/// * the comparisons stay lit until a choice — `choice_timeout =
///   f64::INFINITY`;
/// * each of 12 conditions (sample hue, nonmatching hue, side of the
///   matching key) once per randomized block — trial types listed with
///   their sides and [`MatchingToSample::with_shuffled_positions`]`(false)`;
/// * the order is drawn each day and the block repeated to the end of the
///   session — [`MatchingToSample::with_reshuffled_blocks`]`(false)`.
///
/// The last point is a reading: the sentence on the order (p. 282) does
/// not say whether the block is shuffled again before it is repeated. One
/// order is the likelier meaning. Blough (1959, p. 152) repeated a
/// randomized program after every 20 presentations, and Berryman et al.
/// (1963, p. 102) changed the order of their trials only several times
/// during the experiment, and took the unchanged accuracy after a change
/// as evidence that the birds did not go by the sequence.
///
/// # References
///
/// Berryman, R., Cumming, W. W., & Nevin, J. A. (1963). Acquisition of
/// delayed matching in the pigeon. *Journal of the Experimental Analysis
/// of Behavior*, 6(1), 101-107. <https://doi.org/10.1901/jeab.1963.6-101>
///
/// Blough, D. S. (1959). Delayed matching in the pigeon. *Journal of the
/// Experimental Analysis of Behavior*, 2(2), 151-160.
/// <https://doi.org/10.1901/jeab.1959.2-151>
///
/// Cumming, W. W., & Berryman, R. (1961). Some data on matching behavior
/// in the pigeon. *Journal of the Experimental Analysis of Behavior*,
/// 4(3), 281-284. <https://doi.org/10.1901/jeab.1961.4-281>
///
/// Cumming, W. W., & Berryman, R. (1965). The complex discriminated
/// operant: Studies of matching-to-sample and related problems. In
/// D. I. Mostofsky (Ed.), *Stimulus Generalization* (pp. 284-330).
/// Stanford University Press.
///
/// White, K. G. (1985). Characteristics of forgetting functions in
/// delayed matching to sample. *Journal of the Experimental Analysis of
/// Behavior*, 44(1), 15-34. <https://doi.org/10.1901/jeab.1985.44-15>
pub struct MatchingToSample {
    table: Table,
}

/// Places: the schedule of a correct choice, that of an incorrect one.
struct Matching {
    n_comparisons: u32,
    sample_duration: f64,
    retention_interval: f64,
    choice_timeout: f64,
    iti: f64,
    seed: Option<u64>,
    rng: PyRandom,
    phase: MtsPhase,
    phase_started: Option<f64>,
    trial_index: u64,
    correct_operandum: String,
    pending_outcome_label: Option<&'static str>,
    trial_types: Option<Vec<TrialType>>,
    n_baseline_types: usize,
    block_order: Vec<usize>,
    block_pos: usize,
    current_type_index: Option<usize>,
    current_positions: Vec<String>,
    correction: Correction,
    repeats_done: u32,
    repeat_next: bool,
    on_correction_trial: bool,
    observing_response: bool,
    ignore_noncomparison: bool,
    consequence_duration: f64,
    incorrect_duration: f64,
    shuffle_positions: bool,
    /// Shuffle every block; otherwise repeat the order of the first.
    reshuffle_blocks: bool,
    outcome_duration: f64,
    /// Whether the consequence phase is the timeout of an incorrect choice.
    in_timeout: bool,
    /// Time of the timeouts so far, which the clock of `consequence` leaves out.
    stopped: f64,
    asked: Option<Asked>,
}

impl core::fmt::Debug for MatchingToSample {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let rule: &Matching = self.table.rule();
        f.debug_struct("MatchingToSample")
            .field("n_comparisons", &rule.n_comparisons)
            .field("sample_duration", &rule.sample_duration)
            .field("retention_interval", &rule.retention_interval)
            .field("choice_timeout", &rule.choice_timeout)
            .field("iti", &rule.iti)
            .field("phase", &rule.phase)
            .field("trial_index", &rule.trial_index)
            .field("correct_operandum", &rule.correct_operandum)
            .field("trial_types", &rule.trial_types)
            .field("n_baseline_types", &rule.n_baseline_types)
            .field("current_type_index", &rule.current_type_index)
            .field("correction", &rule.correction)
            .field("on_correction_trial", &rule.on_correction_trial)
            .field("observing_response", &rule.observing_response)
            .field("ignore_noncomparison", &rule.ignore_noncomparison)
            .field("consequence_duration", &rule.consequence_duration)
            .field("incorrect_duration", &rule.incorrect_duration)
            .field("shuffle_positions", &rule.shuffle_positions)
            .field("reshuffle_blocks", &rule.reshuffle_blocks)
            .field("outcome_duration", &rule.outcome_duration)
            .finish()
    }
}

impl MatchingToSample {
    /// Construct a matching-to-sample schedule.
    pub fn new(
        n_comparisons: u32,
        sample_duration: f64,
        choice_timeout: f64,
        consequence: Option<Box<dyn Schedule>>,
        incorrect: Option<Box<dyn Schedule>>,
        iti: f64,
        seed: Option<u64>,
    ) -> Result<Self> {
        if n_comparisons < 2 {
            return Err(ContingencyError::Config(format!(
                "n_comparisons must be >= 2, got {n_comparisons}"
            )));
        }
        let sd = require_nonneg("sample_duration", sample_duration)?;
        // `f64::INFINITY` keeps the comparisons on until a choice.
        let ct = if choice_timeout == f64::INFINITY {
            choice_timeout
        } else {
            require_positive("choice_timeout", choice_timeout)?
        };
        let it = require_nonneg("iti", iti)?;
        let mut rng = make_rng(seed);
        let correct = format!("choice_{}", rng.randbelow(n_comparisons as u64));
        let phase = if sd > 0.0 {
            MtsPhase::Sample
        } else {
            MtsPhase::Choice
        };
        let rule = Matching {
            n_comparisons,
            sample_duration: sd,
            retention_interval: 0.0,
            choice_timeout: ct,
            iti: it,
            seed,
            rng,
            phase,
            phase_started: None,
            trial_index: 0,
            correct_operandum: correct,
            pending_outcome_label: None,
            trial_types: None,
            n_baseline_types: 0,
            block_order: Vec::new(),
            block_pos: 0,
            current_type_index: None,
            current_positions: Vec::new(),
            correction: Correction::Disabled,
            repeats_done: 0,
            repeat_next: false,
            on_correction_trial: false,
            observing_response: false,
            ignore_noncomparison: false,
            consequence_duration: 0.0,
            incorrect_duration: 0.0,
            shuffle_positions: true,
            reshuffle_blocks: true,
            outcome_duration: 0.0,
            in_timeout: false,
            stopped: 0.0,
            asked: None,
        };
        Ok(Self {
            table: Table::new(rule, vec![consequence, incorrect]),
        })
    }

    fn rule(&self) -> &Matching {
        self.table.rule()
    }

    /// Present the comparisons on a response to the sample (operandum
    /// `"sample"`) rather than after `sample_duration`.
    ///
    /// Cumming & Berryman (1961, p. 281): a response to the standard on
    /// the center key presents the comparisons, and the standard stays
    /// on. With a retention interval the response ends the sample and
    /// starts the interval (Berryman et al., 1963; White, 1985). Requires
    /// `sample_duration == 0`.
    pub fn with_observing_response(mut self, enabled: bool) -> Result<Self> {
        self.table
            .change(|rule: &mut Matching| rule.set_observing_response(enabled))?;
        Ok(self)
    }

    /// Time from the end of the sample to the onset of the comparisons,
    /// reported as the phase `"retention"`. `0` (the default) presents
    /// the comparisons at the end of the sample.
    ///
    /// Responses during the interval have no effect (Berryman et al.,
    /// 1963; White, 1985): they do not end the trial, reach the outcome
    /// schedules or change the interval. A response at the very end of
    /// the interval falls in the choice. `choice_timeout` counts from the
    /// onset of the comparisons, and a correction trial has the interval
    /// too. Without a sample time (`sample_duration == 0`, no observing
    /// response) the interval starts with the trial. When it is above 0,
    /// the outcome that scores a trial reports `retention_interval`.
    pub fn with_retention_interval(mut self, interval: f64) -> Result<Self> {
        self.table
            .change(|rule: &mut Matching| rule.set_retention_interval(interval))?;
        Ok(self)
    }

    /// Whether, during the choice, a response to an operandum other than
    /// `choice_0 ... choice_{N-1}` has no effect (`true`) or ends the
    /// trial as incorrect (`false`, the default).
    ///
    /// Cumming & Berryman (1961, p. 282): with the comparisons lit, a
    /// further response to the center key had no effect, nor had pecks
    /// on unlit keys.
    pub fn with_noncomparison_responses_ignored(mut self, ignored: bool) -> Self {
        self.table
            .change(|rule: &mut Matching| rule.set_noncomparison_responses_ignored(ignored));
        self
    }

    /// Durations of the consequence of a correct choice and of an
    /// incorrect one (a wrong choice or a timeout). The ITI starts when
    /// the duration ends; responses during it have no effect. Both `0`
    /// (the default) start the ITI at the choice. Probe trials have no
    /// consequence and start the ITI at the choice, and so does a correct
    /// choice the `consequence` schedule does not reinforce (the duration
    /// is the time of a delivered reinforcer).
    ///
    /// The clock of the `consequence` schedule stands still during the
    /// incorrect duration, a timeout (Ferster & Appel, 1961, p. 46): with
    /// `FI(20)` and 10 s, two incorrect choices put the reinforcer off by
    /// 20 s.
    ///
    /// Cumming & Berryman (1961, p. 282): 3 s of grain after a matching
    /// choice, 3 s of blackout after a nonmatching one, and the ITI
    /// starts at the end of either.
    pub fn with_outcome_durations(mut self, correct: f64, incorrect: f64) -> Result<Self> {
        self.table
            .change(|rule: &mut Matching| rule.set_outcome_durations(correct, incorrect))?;
        Ok(self)
    }

    /// Whether the comparisons of a trial type are shuffled over the
    /// positions on each trial (`true`, the default) or presented in the
    /// order listed (`false`: `comparisons[0]` on `choice_0`).
    ///
    /// With `false`, listing each arrangement as its own trial type
    /// balances the positions within a block, as the 12 conditions of
    /// Cumming & Berryman (1961, Table 1) did.
    pub fn with_shuffled_positions(mut self, shuffle: bool) -> Result<Self> {
        self.table
            .change(|rule: &mut Matching| rule.set_shuffled_positions(shuffle))?;
        Ok(self)
    }

    /// Whether each block of trial types is shuffled anew (`true`, the
    /// default) or the order of the first block is repeated until the
    /// schedule is reset or restarted (`false`), as Blough (1959, p. 152)
    /// did with a program of 20 trials. Without trial types it has no
    /// effect (in a spec, `reshuffle_blocks: false` then is an error).
    ///
    /// The block is the whole list of baseline and probe trial types. A
    /// program longer than the number of different trial types is a list
    /// with each of them several times, shuffled as a whole. Berryman et
    /// al. (1963, p. 102) gave 84 trials, each of 12 conditions seven
    /// times, in an order from a set of random permutations: if that is
    /// one order of the 12, list them once; if it is one order of the 84,
    /// list them seven times. Seven different orders of the 12, repeated
    /// together, cannot be set, nor can an order of your own: the order is
    /// always drawn from the seed.
    ///
    /// Only the order of the trial types is repeated. The comparison
    /// positions are still shuffled on each trial, unless
    /// [`MatchingToSample::with_shuffled_positions`]`(false)` fixes them.
    /// A reset draws the order again from the seed: the same one, or a new
    /// one without a seed.
    pub fn with_reshuffled_blocks(mut self, reshuffle: bool) -> Self {
        self.table
            .change(|rule: &mut Matching| rule.reshuffle_blocks = reshuffle);
        self
    }

    /// Set the correction procedure. `Bounded(0)` is rejected.
    pub fn with_correction(mut self, correction: Correction) -> Result<Self> {
        self.table
            .change(|rule: &mut Matching| rule.set_correction(correction))?;
        Ok(self)
    }

    /// The correction procedure.
    pub fn correction(&self) -> Correction {
        self.rule().correction
    }

    /// Whether the current trial repeats an incorrect trial.
    pub fn is_correction_trial(&self) -> bool {
        self.rule().on_correction_trial
    }

    /// Attach baseline and probe trial types.
    ///
    /// `None` for `trial_types` keeps the default behaviour (one correct
    /// operandum drawn uniformly per trial); `probe_trial_types` then must
    /// also be `None`. The random stream restarts from the seed so the
    /// first trial matches a schedule constructed with trial types.
    pub fn with_trial_types(
        mut self,
        trial_types: Option<Vec<TrialType>>,
        probe_trial_types: Option<Vec<TrialType>>,
    ) -> Result<Self> {
        self.table
            .change(|rule: &mut Matching| rule.set_trial_types(trial_types, probe_trial_types))?;
        Ok(self)
    }

    /// Sample of the current trial; `None` without trial types.
    pub fn current_sample(&self) -> Option<&str> {
        let types = self.rule().trial_types.as_ref()?;
        self.rule()
            .current_type_index
            .map(|i| types[i].sample.as_str())
    }

    /// Comparisons of the current trial in position order (`choice_0` first).
    pub fn current_comparisons(&self) -> &[String] {
        &self.rule().current_positions
    }

    /// Whether the current trial is a probe (unconsequated) trial.
    pub fn is_probe_trial(&self) -> bool {
        self.rule().is_probe_trial()
    }

    /// Number of comparison stimuli per trial.
    pub fn n_comparisons(&self) -> u32 {
        self.rule().n_comparisons
    }

    /// Current 0-based trial index.
    pub fn trial_index(&self) -> u64 {
        self.rule().trial_index
    }

    /// Retention interval; `0` without one.
    pub fn retention_interval(&self) -> f64 {
        self.rule().retention_interval
    }

    /// Current phase as a string (`"sample"`, `"retention"`, `"choice"`,
    /// `"consequence"` or `"iti"`).
    pub fn phase(&self) -> &'static str {
        self.rule().phase()
    }

    /// Operandum designated as correct for the current trial.
    pub fn correct_operandum(&self) -> &str {
        &self.rule().correct_operandum
    }

    /// Inter-trial interval.
    pub fn iti(&self) -> f64 {
        self.rule().iti
    }
}

schedule_by_table!(MatchingToSample);

impl Matching {
    fn set_observing_response(&mut self, enabled: bool) -> Result<()> {
        if enabled && self.sample_duration > 0.0 {
            return Err(ContingencyError::Config(format!(
                "observing_response requires sample_duration == 0, got {}",
                self.sample_duration
            )));
        }
        self.observing_response = enabled;
        self.phase = self.initial_phase();
        Ok(())
    }

    fn set_retention_interval(&mut self, interval: f64) -> Result<()> {
        self.retention_interval = require_nonneg("retention_interval", interval)?;
        self.phase = self.initial_phase();
        Ok(())
    }

    fn set_noncomparison_responses_ignored(&mut self, ignored: bool) {
        self.ignore_noncomparison = ignored;
    }

    fn set_outcome_durations(&mut self, correct: f64, incorrect: f64) -> Result<()> {
        self.consequence_duration = require_nonneg("consequence_duration", correct)?;
        self.incorrect_duration = require_nonneg("incorrect_duration", incorrect)?;
        Ok(())
    }

    fn set_shuffled_positions(&mut self, shuffle: bool) -> Result<()> {
        self.shuffle_positions = shuffle;
        if self.trial_types.is_some() {
            // Redraw the first trial from the seed with the new rule.
            self.rng = make_rng(self.seed);
            self.clear_block();
            self.correct_operandum = self.pick_correct();
        }
        Ok(())
    }

    fn initial_phase(&self) -> MtsPhase {
        if self.observing_response || self.sample_duration > 0.0 {
            MtsPhase::Sample
        } else {
            self.phase_after_sample()
        }
    }

    fn phase_after_sample(&self) -> MtsPhase {
        if self.retention_interval > 0.0 {
            MtsPhase::Retention
        } else {
            MtsPhase::Choice
        }
    }

    fn comparison_index(&self, operandum: &str) -> Option<u32> {
        let suffix = operandum.strip_prefix("choice_")?;
        if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let idx: u32 = suffix.parse().ok()?;
        (idx < self.n_comparisons).then_some(idx)
    }

    fn set_correction(&mut self, correction: Correction) -> Result<()> {
        if correction == Correction::Bounded(0) {
            return Err(ContingencyError::Config(
                "correction limit must be >= 1, got 0".into(),
            ));
        }
        self.correction = correction;
        Ok(())
    }

    fn set_trial_types(
        &mut self,
        trial_types: Option<Vec<TrialType>>,
        probe_trial_types: Option<Vec<TrialType>>,
    ) -> Result<()> {
        let Some(baseline) = trial_types else {
            if probe_trial_types.is_some() {
                return Err(ContingencyError::Config(
                    "probe_trial_types requires trial_types".into(),
                ));
            }
            return Ok(());
        };
        if baseline.is_empty() {
            return Err(ContingencyError::Config(
                "trial_types must contain at least one trial type".into(),
            ));
        }
        validate_trial_types("trial_types", &baseline, self.n_comparisons)?;
        let probes = probe_trial_types.unwrap_or_default();
        validate_trial_types("probe_trial_types", &probes, self.n_comparisons)?;
        self.n_baseline_types = baseline.len();
        let mut all = baseline;
        all.extend(probes);
        self.trial_types = Some(all);
        self.rng = make_rng(self.seed);
        self.clear_block();
        self.correct_operandum = self.pick_correct();
        Ok(())
    }

    /// Whether the current trial is a probe (unconsequated) trial.
    fn is_probe_trial(&self) -> bool {
        self.current_type_index
            .is_some_and(|i| i >= self.n_baseline_types)
    }

    /// Current phase as a string (`"sample"`, `"retention"`, `"choice"`,
    /// `"consequence"` or `"iti"`).
    fn phase(&self) -> &'static str {
        match self.phase {
            MtsPhase::Sample => "sample",
            MtsPhase::Retention => "retention",
            MtsPhase::Choice => "choice",
            MtsPhase::Consequence => "consequence",
            MtsPhase::Iti => "iti",
        }
    }

    fn clear_block(&mut self) {
        self.block_order.clear();
        self.block_pos = 0;
        self.current_type_index = None;
        self.current_positions.clear();
    }

    fn pick_correct(&mut self) -> String {
        let Some(types) = self.trial_types.as_ref() else {
            let idx = self.rng.randbelow(self.n_comparisons as u64);
            return format!("choice_{idx}");
        };
        if self.block_pos >= self.block_order.len() {
            if self.reshuffle_blocks || self.block_order.is_empty() {
                let mut order: Vec<usize> = (0..types.len()).collect();
                self.rng.shuffle(&mut order);
                self.block_order = order;
            }
            self.block_pos = 0;
        }
        let type_index = self.block_order[self.block_pos];
        self.block_pos += 1;
        let tt = &types[type_index];
        let mut positions = tt.comparisons.clone();
        if self.shuffle_positions {
            self.rng.shuffle(&mut positions);
        }
        // Validation guarantees `correct` is among the comparisons.
        let idx = positions.iter().position(|c| *c == tt.correct).unwrap_or(0);
        self.current_type_index = Some(type_index);
        self.current_positions = positions;
        format!("choice_{idx}")
    }

    fn choice_name(&self, operandum: &str) -> Option<String> {
        let suffix = operandum.strip_prefix("choice_")?;
        if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let idx: usize = suffix.parse().ok()?;
        self.current_positions.get(idx).cloned()
    }

    fn meta(&self, trial_outcome: Option<&str>) -> Meta {
        let mut meta = Meta::new();
        meta.insert("phase".into(), MetaValue::Str(self.phase().into()));
        meta.insert(
            "trial_index".into(),
            MetaValue::Int(self.trial_index as i64),
        );
        if let Some(lbl) = trial_outcome {
            meta.insert("trial_outcome".into(), MetaValue::Str(lbl.into()));
            if self.retention_interval > 0.0 {
                meta.insert(
                    "retention_interval".into(),
                    MetaValue::Float(self.retention_interval),
                );
            }
        }
        if let (Some(types), Some(i)) = (self.trial_types.as_ref(), self.current_type_index) {
            let tt = &types[i];
            meta.insert("sample".into(), MetaValue::Str(tt.sample.clone()));
            meta.insert(
                "comparisons".into(),
                MetaValue::StrList(self.current_positions.clone()),
            );
            meta.insert("correct".into(), MetaValue::Str(tt.correct.clone()));
            meta.insert("probe".into(), MetaValue::Bool(self.is_probe_trial()));
        }
        if self.correction != Correction::Disabled {
            meta.insert(
                "correction_trial".into(),
                MetaValue::Bool(self.on_correction_trial),
            );
        }
        meta
    }

    /// Decide, when a trial ends, whether the next trial repeats it.
    fn settle_correction(&mut self, label: &str) {
        let wants_repeat = label == "incorrect" && !self.is_probe_trial();
        let allowed = match self.correction {
            Correction::Disabled => false,
            Correction::Unlimited => true,
            Correction::Bounded(limit) => self.repeats_done < limit,
        };
        if wants_repeat && allowed {
            self.repeat_next = true;
            self.repeats_done = self.repeats_done.saturating_add(1);
        } else {
            self.repeat_next = false;
            self.repeats_done = 0;
        }
    }

    fn begin_trial(&mut self, now: f64) {
        self.phase = self.initial_phase();
        self.phase_started = Some(now);
        self.on_correction_trial = self.repeat_next;
        self.repeat_next = false;
        if !self.on_correction_trial {
            // A correction trial keeps the correct operandum, trial type
            // and comparison positions of the trial it repeats.
            self.correct_operandum = self.pick_correct();
        }
    }

    /// End the sample at `now`: the retention interval (if any), then
    /// the choice.
    fn end_sample(&mut self, now: f64) {
        self.phase = self.phase_after_sample();
        self.phase_started = Some(now);
    }

    fn enter_choice(&mut self, now: f64) {
        self.phase = MtsPhase::Choice;
        self.phase_started = Some(now);
    }

    /// End the trial at `now`: the consequence (if it lasts) and then
    /// the ITI.
    fn enter_iti(&mut self, now: f64, label: &'static str) {
        self.outcome_duration = if self.is_probe_trial() {
            0.0
        } else if label == "correct" {
            self.consequence_duration
        } else {
            self.incorrect_duration
        };
        self.phase = if self.outcome_duration > 0.0 {
            MtsPhase::Consequence
        } else {
            MtsPhase::Iti
        };
        self.in_timeout = self.outcome_duration > 0.0 && label == "incorrect";
        self.phase_started = Some(now);
        self.pending_outcome_label = Some(label);
        self.settle_correction(label);
    }

    fn finish_iti(&mut self, now: f64) {
        self.trial_index += 1;
        self.begin_trial(now);
    }

    fn phase_only_outcome(&mut self) -> Outcome {
        let label = self.pending_outcome_label.take();
        Outcome {
            reinforced: false,
            reinforcer: None,
            meta: self.meta(label),
        }
    }

    fn unreinforced(meta: Meta) -> Outcome {
        Outcome {
            reinforced: false,
            reinforcer: None,
            meta,
        }
    }

    /// Ask the schedule in `place`, to answer with `meta` afterwards.
    fn ask(&mut self, place: usize, meta: Meta, at: &At<'_>) -> Next {
        let now = at.now;
        let local = if place == 0 { now - self.stopped } else { now };
        self.asked = Some(Asked {
            place,
            now,
            local,
            meta,
        });
        Next::Ask(place, local, at.response)
    }

    /// The choice ended without a response.
    fn score_timeout(&mut self, at: &mut At<'_>) -> Next {
        // A late step can carry a response, which comes after the trial.
        let has_schedule = at.has(1);
        if self.trial_types.is_none() && !has_schedule {
            return at.answer(self.phase_only_outcome());
        }
        self.pending_outcome_label = None;
        let meta = self.meta(Some("incorrect"));
        if self.is_probe_trial() || !has_schedule {
            return at.answer(Self::unreinforced(meta));
        }
        match self.ask(1, meta, at) {
            Next::Ask(place, local, _) => Next::Ask(place, local, None),
            say => say,
        }
    }

    fn score_choice(&mut self, operandum: &str, at: &mut At<'_>) -> Next {
        let correct = operandum == self.correct_operandum;
        let label = if correct { "correct" } else { "incorrect" };
        self.enter_iti(at.now, label);
        self.pending_outcome_label = None;
        let mut meta = self.meta(Some(label));
        if self.trial_types.is_some() {
            if let Some(name) = self.choice_name(operandum) {
                meta.insert("choice".into(), MetaValue::Str(name));
            }
            if self.is_probe_trial() {
                // Probe trials are scored but never consequated.
                return at.answer(Self::unreinforced(meta));
            }
        }
        let place = usize::from(!correct);
        if at.has(place) {
            self.ask(place, meta, at)
        } else if correct {
            let reinforcer = Some(Reinforcer::at(at.now));
            at.answer(Outcome {
                reinforced: true,
                reinforcer,
                meta,
            })
        } else {
            at.answer(Self::unreinforced(meta))
        }
    }

    /// The schedule that was asked said `sub`.
    fn answer(&mut self, asked: Asked, mut sub: Outcome) -> Outcome {
        let mut meta = asked.meta;
        if asked.place == 0 {
            back_from(&mut sub, asked.local, self.stopped, asked.now);
            if !sub.reinforced && self.phase == MtsPhase::Consequence {
                // `consequence_duration` is the time of a delivered
                // reinforcer; a correct choice the consequence schedule
                // does not reinforce starts the ITI at once.
                self.phase = MtsPhase::Iti;
                self.outcome_duration = 0.0;
                meta.insert("phase".into(), MetaValue::Str(self.phase().into()));
            }
        }
        Outcome {
            reinforced: sub.reinforced,
            reinforcer: sub.reinforcer,
            meta,
        }
    }
}

impl Rule for Matching {
    fn step(&mut self, _place: usize, said: Option<Outcome>, at: &mut At<'_>) -> Result<Next> {
        let asked = self.asked.take();
        if let (Some(asked), Some(sub)) = (asked, said) {
            return Ok(at.answer(self.answer(asked, sub)));
        }
        // What is held back is for the time before this step.
        at.tell_waiting()?;
        let now = at.now;

        if self.phase_started.is_none() {
            self.phase_started = Some(now);
        }

        loop {
            let mut progressed = false;
            match self.phase {
                MtsPhase::Sample => {
                    let started = self.phase_started.unwrap();
                    if !self.observing_response && now - started >= self.sample_duration - TIME_TOL
                    {
                        self.end_sample(started + self.sample_duration);
                        progressed = true;
                    }
                }
                MtsPhase::Retention => {
                    let started = self.phase_started.unwrap();
                    if now - started >= self.retention_interval - TIME_TOL {
                        self.enter_choice(started + self.retention_interval);
                        progressed = true;
                    }
                }
                MtsPhase::Choice => {
                    let started = self.phase_started.unwrap();
                    if now - started > self.choice_timeout + TIME_TOL {
                        // Timeout scored incorrect.
                        self.enter_iti(started + self.choice_timeout, "incorrect");
                        return Ok(self.score_timeout(at));
                    }
                }
                MtsPhase::Consequence => {
                    let started = self.phase_started.unwrap();
                    if now - started >= self.outcome_duration - TIME_TOL {
                        if self.in_timeout {
                            self.stopped += self.outcome_duration;
                            self.in_timeout = false;
                        }
                        self.phase = MtsPhase::Iti;
                        self.phase_started = Some(started + self.outcome_duration);
                        progressed = true;
                    }
                }
                MtsPhase::Iti => {
                    let started = self.phase_started.unwrap();
                    if now - started >= self.iti - TIME_TOL {
                        self.finish_iti(started + self.iti);
                        progressed = true;
                    }
                }
            }
            if !progressed {
                break;
            }
        }

        let Some(operandum) = at.event().map(|event| event.operandum.clone()) else {
            return Ok(at.answer(self.phase_only_outcome()));
        };

        match self.phase {
            MtsPhase::Sample if self.observing_response && operandum == "sample" => {
                self.end_sample(now);
            }
            MtsPhase::Choice
                if self.ignore_noncomparison && self.comparison_index(&operandum).is_none() => {}
            MtsPhase::Choice => return Ok(self.score_choice(&operandum, at)),
            _ => {}
        }

        Ok(at.answer(self.phase_only_outcome()))
    }

    fn state(&self) -> BTreeMap<String, MetaValue> {
        let mut state = BTreeMap::new();
        state.insert("phase".to_string(), MetaValue::Str(self.phase().into()));
        state.insert(
            "trial_index".to_string(),
            MetaValue::Int(self.trial_index as i64),
        );
        state.insert(
            "correct_operandum".to_string(),
            MetaValue::Str(self.correct_operandum.clone()),
        );
        if let Some(i) = self.current_type_index {
            state.insert("current_type_index".to_string(), MetaValue::Int(i as i64));
        }
        state.insert(
            "current_positions".to_string(),
            MetaValue::StrList(self.current_positions.clone()),
        );
        state
    }

    fn told(&mut self, note: Note, at: &mut At<'_>) {
        if let Note::Reset | Note::Restart { .. } = note {
            self.reset();
        }
        tell_outcomes(note, 1, self.stopped, at);
    }

    fn wake(&self, _now: f64, _inside: &Inside<'_>) -> Wake {
        // The next step names the phase, or how a trial ended.
        let (Some(started), None) = (self.phase_started, self.pending_outcome_label) else {
            return Wake::EVERY;
        };
        let (lasts, after) = match self.phase {
            MtsPhase::Sample if self.observing_response => (f64::INFINITY, 1),
            MtsPhase::Sample => (self.sample_duration, u64::MAX),
            MtsPhase::Retention => (self.retention_interval, u64::MAX),
            MtsPhase::Choice => (self.choice_timeout, 1),
            MtsPhase::Consequence => (self.outcome_duration, u64::MAX),
            MtsPhase::Iti => (self.iti, u64::MAX),
        };
        Wake {
            time: early(started + lasts),
            after,
        }
    }

    /// The outcome schedules are only asked when a trial ends.
    fn missed(&mut self, _place: usize, _missed: Missed) -> Option<Missed> {
        None
    }

    fn takes(&self, _inside: &Inside<'_>) -> Takes {
        Takes::ALL
    }

    fn quiet(
        &self,
        _now: f64,
        _operandum: Option<&str>,
        labels: &mut Labels,
    ) -> Option<(usize, f64)> {
        labels.add_all(self.meta(None));
        None
    }

    as_any!();
}

impl Matching {
    fn reset(&mut self) {
        self.rng = make_rng(self.seed);
        self.phase = self.initial_phase();
        self.phase_started = None;
        self.trial_index = 0;
        self.clear_block();
        self.correct_operandum = self.pick_correct();
        self.pending_outcome_label = None;
        self.repeats_done = 0;
        self.repeat_next = false;
        self.on_correction_trial = false;
        self.in_timeout = false;
        self.stopped = 0.0;
    }
}

// ---------------------------------------------------------------------------
// GoNoGo
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GngPhase {
    Go,
    NoGo,
    Consequence,
    Iti,
}

/// Go/NoGo discrimination schedule.
///
/// Each outcome of a trial has a schedule of its own:
///
/// | | Response | No response |
/// |---|---|---|
/// | Go | `correct_go_schedule` (`None`: CRF) | `miss` |
/// | NoGo | `false_alarm` | `correct_nogo_schedule` |
///
/// `None` gives no consequence, except for `correct_go_schedule`. The two
/// outcomes without a response are settled at the end of the response window,
/// so their schedules are stepped there with a time tick.
///
/// A miss and a false alarm can also start a timeout
/// ([`GoNoGo::with_error_durations`]).
///
/// # References
///
/// Nevin, J. A. (1969). Signal detection theory and operant behavior.
/// *Journal of the Experimental Analysis of Behavior*, 12(3), 475-480.
/// <https://doi.org/10.1901/jeab.1969.12-475>
///
/// Terman, M., & Terman, J. S. (1973). Latency differentiation of hits and
/// false alarms in an operant-psychophysical test. *Journal of the
/// Experimental Analysis of Behavior*, 20(3), 439-445.
/// <https://doi.org/10.1901/jeab.1973.20-439>
pub struct GoNoGo {
    table: Table,
}

struct Discrimination {
    go_probability: f64,
    response_window: f64,
    iti: f64,
    miss_duration: f64,
    false_alarm_duration: f64,
    /// Duration of the timeout of the current trial.
    outcome_duration: f64,
    /// Time of the timeouts so far, which the clocks of the schedules of the
    /// two correct outcomes leave out.
    stopped: f64,
    seed: Option<u64>,
    rng: PyRandom,
    phase: GngPhase,
    phase_started: Option<f64>,
    trial_index: u64,
    current_is_go: bool,
    pending_outcome_label: Option<&'static str>,
    asked: Option<Asked>,
    /// The outcome of a trial that ended without a response at the step in
    /// progress.
    resolution: Option<Outcome>,
}

/// The places of a [`Discrimination`]. The correct outcomes come first.
const CORRECT_GO: usize = 0;
const CORRECT_NOGO: usize = 1;
const FALSE_ALARM: usize = 2;
const MISS: usize = 3;

impl core::fmt::Debug for GoNoGo {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let rule: &Discrimination = self.table.rule();
        f.debug_struct("GoNoGo")
            .field("go_probability", &rule.go_probability)
            .field("response_window", &rule.response_window)
            .field("iti", &rule.iti)
            .field("miss_duration", &rule.miss_duration)
            .field("false_alarm_duration", &rule.false_alarm_duration)
            .field("phase", &rule.phase)
            .field("trial_index", &rule.trial_index)
            .field("current_is_go", &rule.current_is_go)
            .finish()
    }
}

impl GoNoGo {
    /// Construct a Go/NoGo schedule.
    pub fn new(
        go_probability: f64,
        response_window: f64,
        iti: f64,
        correct_go_schedule: Option<Box<dyn Schedule>>,
        correct_nogo_schedule: Option<Box<dyn Schedule>>,
        false_alarm: Option<Box<dyn Schedule>>,
        seed: Option<u64>,
    ) -> Result<Self> {
        if !(go_probability.is_finite() && go_probability > 0.0 && go_probability < 1.0) {
            return Err(ContingencyError::Config(format!(
                "go_probability must satisfy 0 < p < 1, got {go_probability}"
            )));
        }
        let rw = require_positive("response_window", response_window)?;
        let it = require_nonneg("iti", iti)?;
        let mut rng = make_rng(seed);
        let current_is_go = rng.random() < go_probability;
        let phase = if current_is_go {
            GngPhase::Go
        } else {
            GngPhase::NoGo
        };
        let rule = Discrimination {
            go_probability,
            response_window: rw,
            iti: it,
            miss_duration: 0.0,
            false_alarm_duration: 0.0,
            outcome_duration: 0.0,
            stopped: 0.0,
            seed,
            rng,
            phase,
            phase_started: None,
            trial_index: 0,
            current_is_go,
            pending_outcome_label: None,
            asked: None,
            resolution: None,
        };
        Ok(Self {
            table: Table::new(
                rule,
                vec![
                    correct_go_schedule,
                    correct_nogo_schedule,
                    false_alarm,
                    None,
                ],
            ),
        })
    }

    fn rule(&self) -> &Discrimination {
        self.table.rule()
    }

    /// Set the schedule of a miss, a Go trial without a response. `None`
    /// (the default) gives it no consequence.
    pub fn with_miss(mut self, miss: Option<Box<dyn Schedule>>) -> Self {
        self.table.put(MISS, miss);
        self
    }

    /// Durations of the timeout after a miss and after a false alarm. The
    /// ITI starts when the timeout ends; responses during it have no effect
    /// and do not lengthen it, and [`GoNoGo::phase`] is `"consequence"`.
    /// The timeout of a miss starts at the end of the response window. The
    /// clocks of `correct_go_schedule` and `correct_nogo_schedule` stand
    /// still during a timeout. Both `0` (the default) start the ITI at once.
    ///
    /// Terman & Terman (1973, p. 440): 5 s after a false alarm, no
    /// consequence of a miss.
    pub fn with_error_durations(mut self, miss: f64, false_alarm: f64) -> Result<Self> {
        self.table
            .change(|rule: &mut Discrimination| rule.set_error_durations(miss, false_alarm))?;
        Ok(self)
    }

    /// Probability a trial is Go.
    pub fn go_probability(&self) -> f64 {
        self.rule().go_probability
    }

    /// Response-eligibility window duration.
    pub fn response_window(&self) -> f64 {
        self.rule().response_window
    }

    /// Inter-trial interval.
    pub fn iti(&self) -> f64 {
        self.rule().iti
    }

    /// Current 0-based trial index.
    pub fn trial_index(&self) -> u64 {
        self.rule().trial_index
    }

    /// Whether the currently armed trial is a Go trial.
    pub fn current_is_go(&self) -> bool {
        self.rule().current_is_go
    }

    /// Current phase (`"go"`, `"nogo"`, `"consequence"` during the timeout
    /// of an error, or `"iti"`).
    pub fn phase(&self) -> &'static str {
        self.rule().phase()
    }
}

schedule_by_table!(GoNoGo);

impl Discrimination {
    fn set_error_durations(&mut self, miss: f64, false_alarm: f64) -> Result<()> {
        self.miss_duration = require_nonneg("miss_duration", miss)?;
        self.false_alarm_duration = require_nonneg("false_alarm_duration", false_alarm)?;
        Ok(())
    }

    /// Current phase (`"go"`, `"nogo"`, `"consequence"` during the timeout
    /// of an error, or `"iti"`).
    fn phase(&self) -> &'static str {
        match self.phase {
            GngPhase::Go => "go",
            GngPhase::NoGo => "nogo",
            GngPhase::Consequence => "consequence",
            GngPhase::Iti => "iti",
        }
    }

    fn draw_trial_type(&mut self) -> bool {
        self.rng.random() < self.go_probability
    }

    fn begin_trial(&mut self, now: f64) {
        self.current_is_go = self.draw_trial_type();
        self.phase = if self.current_is_go {
            GngPhase::Go
        } else {
            GngPhase::NoGo
        };
        self.phase_started = Some(now);
    }

    /// End the trial at `now`: the timeout of an error (if it lasts) and
    /// then the ITI.
    fn enter_iti(&mut self, now: f64, label: &'static str) {
        self.outcome_duration = match label {
            "incorrect" => self.miss_duration,
            "false_alarm" => self.false_alarm_duration,
            _ => 0.0,
        };
        self.phase = if self.outcome_duration > 0.0 {
            GngPhase::Consequence
        } else {
            GngPhase::Iti
        };
        self.phase_started = Some(now);
        self.pending_outcome_label = Some(label);
    }

    fn finish_iti(&mut self, now: f64) {
        self.trial_index += 1;
        self.begin_trial(now);
    }

    fn phase_only_outcome(&mut self) -> Outcome {
        let label = self.pending_outcome_label.take();
        Outcome {
            meta: self.meta(self.phase(), label),
            ..Outcome::empty()
        }
    }

    fn meta(&self, phase: &str, label: Option<&str>) -> Meta {
        let mut meta = Meta::new();
        meta.insert("phase".into(), MetaValue::Str(phase.into()));
        meta.insert(
            "trial_index".into(),
            MetaValue::Int(self.trial_index as i64),
        );
        if let Some(label) = label {
            meta.insert("trial_outcome".into(), MetaValue::Str(label.into()));
        }
        meta
    }

    /// Ask the schedule in `place` at `now`, to answer with `meta`
    /// afterwards.
    fn ask(&mut self, place: usize, now: f64, response: Option<Response>, meta: Meta) -> Next {
        let local = if place <= CORRECT_NOGO {
            now - self.stopped
        } else {
            now
        };
        self.asked = Some(Asked {
            place,
            now,
            local,
            meta,
        });
        Next::Ask(place, local, response)
    }

    fn score_response(&mut self, at: &mut At<'_>) -> Next {
        let is_go = self.current_is_go;
        let (label, place) = if is_go {
            ("correct", CORRECT_GO)
        } else {
            ("false_alarm", FALSE_ALARM)
        };
        // Close the trial before building the outcome: the reported
        // phase is the one the schedule is in after this step,
        // matching contingency-py.
        self.enter_iti(at.now, label);
        self.pending_outcome_label = None;
        let meta = self.meta(self.phase(), Some(label));
        if at.has(place) {
            return self.ask(place, at.now, at.response, meta);
        }
        let reinforcer = is_go.then(|| Reinforcer::at(at.now));
        at.answer(Outcome {
            reinforced: is_go,
            reinforcer,
            meta,
        })
    }

    /// The end of the response window, and how a trial without a response
    /// is scored.
    fn window_end(&self, started: f64) -> (f64, &'static str) {
        let label = if self.current_is_go {
            "incorrect"
        } else {
            "correct_withhold"
        };
        (started + self.response_window, label)
    }
}

impl Rule for Discrimination {
    fn step(&mut self, _place: usize, said: Option<Outcome>, at: &mut At<'_>) -> Result<Next> {
        // What is held back is for the time before the next question.
        at.tell_waiting()?;
        let now = at.now;
        let asked = self.asked.take();
        if let (Some(asked), Some(mut sub)) = (asked, said) {
            if asked.place <= CORRECT_NOGO {
                back_from(&mut sub, asked.local, self.stopped, asked.now);
            }
            let out = Outcome {
                reinforced: sub.reinforced,
                reinforcer: sub.reinforcer,
                meta: asked.meta,
            };
            if let CORRECT_GO | FALSE_ALARM = asked.place {
                return Ok(at.answer(out));
            }
            // The trial ended without a response, and the step goes on.
            self.resolution = Some(out);
            let (boundary, label) = self.window_end(self.phase_started.unwrap_or(now));
            self.enter_iti(boundary, label);
        } else {
            self.resolution = None;
            let passed = self.phase_started.map_or(0.0, |started| now - started);
            if passed / (self.response_window + self.iti) > MAX_TRIALS_PER_STEP as f64 {
                return Err(ContingencyError::State(format!(
                    "a step to {now} passes more than {MAX_TRIALS_PER_STEP} trials"
                )));
            }
            if self.phase_started.is_none() {
                self.phase_started = Some(now);
            }
        }

        loop {
            let mut progressed = false;
            match self.phase {
                GngPhase::Go | GngPhase::NoGo => {
                    let started = self.phase_started.unwrap();
                    if now - started >= self.response_window - TIME_TOL {
                        let (boundary, label) = self.window_end(started);
                        let (phase, place) = if self.current_is_go {
                            ("iti", MISS)
                        } else {
                            ("nogo", CORRECT_NOGO)
                        };
                        if at.has(place) {
                            let meta = self.meta(phase, Some(label));
                            return Ok(self.ask(place, boundary, None, meta));
                        }
                        self.enter_iti(boundary, label);
                        progressed = true;
                    }
                }
                GngPhase::Consequence => {
                    let started = self.phase_started.unwrap();
                    if now - started >= self.outcome_duration - TIME_TOL {
                        self.stopped += self.outcome_duration;
                        self.phase = GngPhase::Iti;
                        self.phase_started = Some(started + self.outcome_duration);
                        progressed = true;
                    }
                }
                GngPhase::Iti => {
                    let started = self.phase_started.unwrap();
                    if now - started >= self.iti - TIME_TOL {
                        self.finish_iti(started + self.iti);
                        progressed = true;
                    }
                }
            }
            if !progressed {
                break;
            }
        }

        if let Some(mut out) = self.resolution.take() {
            if at.response.is_none() {
                if self.pending_outcome_label == Some("incorrect") && self.miss_duration > 0.0 {
                    // A late step can already be past the timeout.
                    let phase = self.phase().into();
                    out.meta.insert("phase".into(), MetaValue::Str(phase));
                }
                self.pending_outcome_label = None;
                return Ok(at.answer(out));
            }
        }

        if at.response.is_some() && matches!(self.phase, GngPhase::Go | GngPhase::NoGo) {
            return Ok(self.score_response(at));
        }
        Ok(at.answer(self.phase_only_outcome()))
    }

    fn state(&self) -> BTreeMap<String, MetaValue> {
        let mut state = BTreeMap::new();
        state.insert("phase".to_string(), MetaValue::Str(self.phase().into()));
        state.insert(
            "trial_index".to_string(),
            MetaValue::Int(self.trial_index as i64),
        );
        state.insert(
            "current_is_go".to_string(),
            MetaValue::Bool(self.current_is_go),
        );
        state
    }

    fn told(&mut self, note: Note, at: &mut At<'_>) {
        if let Note::Reset | Note::Restart { .. } = note {
            self.reset();
        }
        tell_outcomes(note, FALSE_ALARM, self.stopped, at);
    }

    fn wake(&self, _now: f64, _inside: &Inside<'_>) -> Wake {
        // The next step names the phase, or how a trial ended.
        let (Some(started), None) = (self.phase_started, self.pending_outcome_label) else {
            return Wake::EVERY;
        };
        let (lasts, after) = match self.phase {
            GngPhase::Go | GngPhase::NoGo => (self.response_window, 1),
            GngPhase::Consequence => (self.outcome_duration, u64::MAX),
            GngPhase::Iti => (self.iti, u64::MAX),
        };
        Wake {
            time: early(started + lasts),
            after,
        }
    }

    /// The outcome schedules are only asked when a trial ends.
    fn missed(&mut self, _place: usize, _missed: Missed) -> Option<Missed> {
        None
    }

    fn takes(&self, _inside: &Inside<'_>) -> Takes {
        Takes::ALL
    }

    fn quiet(
        &self,
        _now: f64,
        _operandum: Option<&str>,
        labels: &mut Labels,
    ) -> Option<(usize, f64)> {
        labels.add_all(self.meta(self.phase(), None));
        None
    }

    as_any!();
}

impl Discrimination {
    fn reset(&mut self) {
        self.rng = make_rng(self.seed);
        self.phase_started = None;
        self.trial_index = 0;
        self.current_is_go = self.draw_trial_type();
        self.phase = if self.current_is_go {
            GngPhase::Go
        } else {
            GngPhase::NoGo
        };
        self.pending_outcome_label = None;
        self.stopped = 0.0;
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedules::{FR, FT};
    use crate::types::ResponseEvent;

    fn ev(op: &str, now: f64) -> ResponseEvent {
        ResponseEvent::on(op, now)
    }

    fn main_ev(now: f64) -> ResponseEvent {
        ResponseEvent::new(now)
    }

    fn find_go_seed() -> u64 {
        for s in 0u64..500 {
            let g = GoNoGo::new(0.5, 2.0, 1.0, None, None, None, Some(s)).unwrap();
            if g.current_is_go() {
                return s;
            }
        }
        panic!("no go seed found");
    }

    fn find_nogo_seed() -> u64 {
        for s in 0u64..500 {
            let g = GoNoGo::new(0.5, 2.0, 1.0, None, None, None, Some(s)).unwrap();
            if !g.current_is_go() {
                return s;
            }
        }
        panic!("no nogo seed found");
    }

    // ---- MTS construction -----------------------------------------------

    #[test]
    fn mts_rejects_n_below_two() {
        assert!(MatchingToSample::new(1, 0.0, 5.0, None, None, 1.0, None).is_err());
    }

    #[test]
    fn mts_rejects_negative_sample_duration() {
        assert!(MatchingToSample::new(2, -1.0, 5.0, None, None, 1.0, None).is_err());
    }

    #[test]
    fn mts_rejects_zero_choice_timeout() {
        assert!(MatchingToSample::new(2, 0.0, 0.0, None, None, 1.0, None).is_err());
    }

    #[test]
    fn mts_rejects_negative_iti() {
        assert!(MatchingToSample::new(2, 0.0, 5.0, None, None, -1.0, None).is_err());
    }

    #[test]
    fn mts_construction_ok() {
        let mts = MatchingToSample::new(3, 0.5, 2.0, None, None, 1.0, Some(7)).unwrap();
        assert_eq!(mts.n_comparisons(), 3);
        assert_eq!(mts.trial_index(), 0);
        assert_eq!(mts.iti(), 1.0);
        assert!(mts.correct_operandum().starts_with("choice_"));
    }

    // ---- MTS sample phase ------------------------------------------------

    #[test]
    fn mts_response_ignored_during_sample() {
        let mut mts = MatchingToSample::new(2, 1.0, 2.0, None, None, 1.0, Some(1)).unwrap();
        let correct = mts.correct_operandum().to_string();
        let r = ev(&correct, 0.1);
        let o = mts.step(0.1, Some(&r)).unwrap();
        assert_eq!(o.meta.get("phase"), Some(&MetaValue::Str("sample".into())));
        assert!(!o.reinforced);
        assert!(!o.meta.contains_key("trial_outcome"));
    }

    #[test]
    fn mts_tick_advances_into_choice() {
        let mut mts = MatchingToSample::new(2, 1.0, 2.0, None, None, 1.0, Some(1)).unwrap();
        mts.step(0.0, None).unwrap();
        let o = mts.step(1.5, None).unwrap();
        assert_eq!(o.meta.get("phase"), Some(&MetaValue::Str("choice".into())));
    }

    // ---- MTS choice phase ------------------------------------------------

    #[test]
    fn mts_correct_choice_defaults_to_crf() {
        let mut mts = MatchingToSample::new(3, 0.0, 5.0, None, None, 1.0, Some(123)).unwrap();
        let correct = mts.correct_operandum().to_string();
        let r = ev(&correct, 0.0);
        let o = mts.step(0.0, Some(&r)).unwrap();
        assert!(o.reinforced);
        assert_eq!(
            o.meta.get("trial_outcome"),
            Some(&MetaValue::Str("correct".into()))
        );
        assert_eq!(o.reinforcer.as_ref().unwrap().time, 0.0);
    }

    #[test]
    fn mts_incorrect_choice_no_consequence() {
        let mut mts = MatchingToSample::new(3, 0.0, 5.0, None, None, 1.0, Some(123)).unwrap();
        let correct = mts.correct_operandum().to_string();
        let other = (0..3)
            .map(|i| format!("choice_{i}"))
            .find(|s| *s != correct)
            .unwrap();
        let r = ev(&other, 0.0);
        let o = mts.step(0.0, Some(&r)).unwrap();
        assert!(!o.reinforced);
        assert_eq!(
            o.meta.get("trial_outcome"),
            Some(&MetaValue::Str("incorrect".into()))
        );
    }

    #[test]
    fn mts_consequence_schedule_passthrough() {
        let consequence: Box<dyn Schedule> = Box::new(FR::new(1).unwrap());
        let mut mts =
            MatchingToSample::new(2, 0.0, 5.0, Some(consequence), None, 1.0, Some(42)).unwrap();
        let correct = mts.correct_operandum().to_string();
        let r = ev(&correct, 0.0);
        let o = mts.step(0.0, Some(&r)).unwrap();
        assert!(o.reinforced);
        assert_eq!(
            o.meta.get("trial_outcome"),
            Some(&MetaValue::Str("correct".into()))
        );
    }

    #[test]
    fn mts_choice_timeout_scored_incorrect() {
        let mut mts = MatchingToSample::new(2, 0.0, 3.0, None, None, 1.0, Some(1)).unwrap();
        mts.step(0.0, None).unwrap();
        let o = mts.step(3.5, None).unwrap();
        assert_eq!(
            o.meta.get("trial_outcome"),
            Some(&MetaValue::Str("incorrect".into()))
        );
    }

    #[test]
    fn mts_timeout_with_incorrect_schedule() {
        let incorrect: Box<dyn Schedule> = Box::new(FT::new(1.0).unwrap());
        let mut mts =
            MatchingToSample::new(2, 0.0, 1.0, None, Some(incorrect), 1.0, Some(1)).unwrap();
        mts.step(0.0, None).unwrap();
        let o = mts.step(2.0, None).unwrap();
        assert_eq!(
            o.meta.get("trial_outcome"),
            Some(&MetaValue::Str("incorrect".into()))
        );
    }

    // ---- MTS ITI ---------------------------------------------------------

    #[test]
    fn mts_iti_transitions_to_next_trial() {
        let mut mts = MatchingToSample::new(2, 0.0, 5.0, None, None, 1.0, Some(1)).unwrap();
        let correct = mts.correct_operandum().to_string();
        let r = ev(&correct, 0.0);
        mts.step(0.0, Some(&r)).unwrap();
        // ITI: response ignored.
        let r2 = ev("choice_0", 0.5);
        let o = mts.step(0.5, Some(&r2)).unwrap();
        assert_eq!(o.meta.get("phase"), Some(&MetaValue::Str("iti".into())));
        let o = mts.step(1.2, None).unwrap();
        assert_eq!(o.meta.get("phase"), Some(&MetaValue::Str("choice".into())));
        assert_eq!(mts.trial_index(), 1);
    }

    #[test]
    fn mts_iti_response_ignored() {
        let mut mts = MatchingToSample::new(2, 0.0, 5.0, None, None, 2.0, Some(1)).unwrap();
        let correct = mts.correct_operandum().to_string();
        let r = ev(&correct, 0.0);
        mts.step(0.0, Some(&r)).unwrap();
        let r2 = ev("choice_0", 0.5);
        let o = mts.step(0.5, Some(&r2)).unwrap();
        assert_eq!(o.meta.get("phase"), Some(&MetaValue::Str("iti".into())));
        assert!(!o.reinforced);
    }

    // ---- MTS seeding / reset --------------------------------------------

    #[test]
    fn mts_seeded_determinism() {
        let m1 = MatchingToSample::new(5, 0.0, 5.0, None, None, 1.0, Some(999)).unwrap();
        let m2 = MatchingToSample::new(5, 0.0, 5.0, None, None, 1.0, Some(999)).unwrap();
        assert_eq!(m1.correct_operandum(), m2.correct_operandum());
    }

    #[test]
    fn mts_reset_returns_to_trial_zero() {
        let mut mts = MatchingToSample::new(2, 0.0, 5.0, None, None, 1.0, Some(3)).unwrap();
        let original = mts.correct_operandum().to_string();
        let r = ev(&original, 0.0);
        mts.step(0.0, Some(&r)).unwrap();
        mts.step(2.0, None).unwrap();
        assert_eq!(mts.trial_index(), 1);
        mts.reset();
        assert_eq!(mts.trial_index(), 0);
        assert_eq!(mts.correct_operandum(), original);
    }

    // ---- MTS monotonicity ------------------------------------------------

    #[test]
    fn mts_non_monotonic_rejected() {
        let mut mts = MatchingToSample::new(2, 0.0, 5.0, None, None, 1.0, Some(1)).unwrap();
        mts.step(1.0, None).unwrap();
        assert!(mts.step(0.5, None).is_err());
    }

    #[test]
    fn mts_event_time_mismatch_rejected() {
        let mut mts = MatchingToSample::new(2, 0.0, 5.0, None, None, 1.0, Some(1)).unwrap();
        let r = ev("choice_0", 2.0);
        assert!(mts.step(1.0, Some(&r)).is_err());
    }

    // ---- MTS trial types -------------------------------------------------

    fn ab_types() -> Vec<TrialType> {
        let b = ["B1", "B2", "B3"];
        ["A1", "A2", "A3"]
            .iter()
            .zip(b.iter())
            .map(|(s, c)| TrialType::new(*s, *c, b))
            .collect()
    }

    fn ba_types() -> Vec<TrialType> {
        let a = ["A1", "A2", "A3"];
        ["B1", "B2", "B3"]
            .iter()
            .zip(a.iter())
            .map(|(s, c)| TrialType::new(*s, *c, a))
            .collect()
    }

    fn mts_ab_ba(seed: u64) -> MatchingToSample {
        MatchingToSample::new(3, 0.0, 2.0, None, None, 1.0, Some(seed))
            .unwrap()
            .with_trial_types(Some(ab_types()), Some(ba_types()))
            .unwrap()
    }

    #[test]
    fn mts_trial_types_block_order_matches_python() {
        // Expected values come from contingency-py with the same seed.
        let want: [(&str, [&str; 3], &str, bool); 7] = [
            ("A1", ["B2", "B1", "B3"], "choice_1", false),
            ("A3", ["B2", "B1", "B3"], "choice_2", false),
            ("B1", ["A1", "A3", "A2"], "choice_0", true),
            ("B3", ["A2", "A1", "A3"], "choice_2", true),
            ("B2", ["A3", "A2", "A1"], "choice_1", true),
            ("A2", ["B1", "B2", "B3"], "choice_1", false),
            ("B3", ["A1", "A2", "A3"], "choice_2", true),
        ];
        let mut mts = mts_ab_ba(3);
        let mut t = 0.0;
        for (sample, comps, correct, probe) in want {
            assert_eq!(mts.current_sample(), Some(sample));
            let got: Vec<&str> = mts
                .current_comparisons()
                .iter()
                .map(String::as_str)
                .collect();
            assert_eq!(got, comps);
            assert_eq!(mts.correct_operandum(), correct);
            assert_eq!(mts.is_probe_trial(), probe);
            let r = ev(correct, t);
            let out = mts.step(t, Some(&r)).unwrap();
            assert_eq!(out.reinforced, !probe);
            t += 1.0;
            mts.step(t, None).unwrap();
        }
    }

    #[test]
    fn mts_trial_types_meta_keys() {
        let mut mts = mts_ab_ba(3);
        let r = ev("choice_0", 0.0);
        let out = mts.step(0.0, Some(&r)).unwrap();
        assert!(!out.reinforced);
        assert_eq!(out.meta.get("sample"), Some(&MetaValue::Str("A1".into())));
        assert_eq!(out.meta.get("correct"), Some(&MetaValue::Str("B1".into())));
        assert_eq!(out.meta.get("choice"), Some(&MetaValue::Str("B2".into())));
        assert_eq!(out.meta.get("probe"), Some(&MetaValue::Bool(false)));
        assert_eq!(
            out.meta.get("comparisons"),
            Some(&MetaValue::StrList(vec![
                "B2".into(),
                "B1".into(),
                "B3".into()
            ]))
        );
        assert_eq!(
            out.meta.get("trial_outcome"),
            Some(&MetaValue::Str("incorrect".into()))
        );
    }

    #[test]
    fn mts_default_meta_has_no_trial_type_keys() {
        let mut mts = MatchingToSample::new(2, 0.0, 5.0, None, None, 1.0, Some(1)).unwrap();
        let op = mts.correct_operandum().to_string();
        let out = mts.step(0.0, Some(&ev(&op, 0.0))).unwrap();
        assert!(out.meta.get("sample").is_none());
        assert!(out.meta.get("choice").is_none());
        assert_eq!(mts.current_sample(), None);
        assert!(!mts.is_probe_trial());
    }

    #[test]
    fn mts_probe_does_not_step_nested_schedules() {
        // FR 2 consequence: if the probe trial stepped it, the next
        // baseline correct choice would be reinforced.
        let mut mts = MatchingToSample::new(
            3,
            0.0,
            2.0,
            Some(Box::new(FR::new(2).unwrap())),
            None,
            1.0,
            Some(3),
        )
        .unwrap()
        .with_trial_types(Some(ab_types()), Some(ba_types()))
        .unwrap();
        let mut t = 0.0;
        let mut reinforced = Vec::new();
        for _ in 0..6 {
            let op = mts.correct_operandum().to_string();
            let out = mts.step(t, Some(&ev(&op, t))).unwrap();
            reinforced.push(out.reinforced);
            t += 1.0;
            mts.step(t, None).unwrap();
        }
        // Baseline correct trials are 0, 1, 5; FR 2 fires on the second.
        assert_eq!(reinforced, [false, true, false, false, false, false]);
    }

    #[test]
    fn mts_probe_timeout_does_not_step_incorrect() {
        let mut mts = MatchingToSample::new(
            3,
            0.0,
            2.0,
            None,
            Some(Box::new(FT::new(0.0001).unwrap())),
            1.0,
            Some(3),
        )
        .unwrap()
        .with_trial_types(Some(ab_types()), Some(ba_types()))
        .unwrap();
        // Trial 0 and 1 are baseline; answer them, then let probe trial 2 time out.
        for t in [0.0, 2.0] {
            let op = mts.correct_operandum().to_string();
            mts.step(t, Some(&ev(&op, t))).unwrap();
        }
        mts.step(3.0, None).unwrap();
        assert!(mts.is_probe_trial());
        let out = mts.step(5.5, None).unwrap();
        assert!(!out.reinforced);
        assert_eq!(
            out.meta.get("trial_outcome"),
            Some(&MetaValue::Str("incorrect".into()))
        );
        assert!(out.meta.get("choice").is_none());
    }

    #[test]
    fn mts_trial_types_reset_restarts_block() {
        let mut mts = mts_ab_ba(3);
        for t in [0.0, 2.0, 4.0] {
            let op = mts.correct_operandum().to_string();
            mts.step(t, Some(&ev(&op, t))).unwrap();
        }
        mts.reset();
        assert_eq!(mts.current_sample(), Some("A1"));
        assert_eq!(mts.correct_operandum(), "choice_1");
    }

    #[test]
    fn mts_trial_types_validation() {
        let base = || MatchingToSample::new(3, 0.0, 2.0, None, None, 1.0, Some(1)).unwrap();
        assert!(base().with_trial_types(Some(vec![]), None).is_err());
        assert!(base().with_trial_types(None, Some(ba_types())).is_err());
        assert!(base()
            .with_trial_types(Some(vec![TrialType::new("A1", "B1", ["B1", "B2"])]), None)
            .is_err());
        assert!(base()
            .with_trial_types(
                Some(vec![TrialType::new("A1", "B9", ["B1", "B2", "B3"])]),
                None
            )
            .is_err());
        assert!(base()
            .with_trial_types(
                Some(vec![TrialType::new("A1", "B1", ["B1", "B1", "B3"])]),
                None
            )
            .is_err());
        assert!(base()
            .with_trial_types(
                Some(ab_types()),
                Some(vec![TrialType::new("B1", "A1", ["A1", "A2"])])
            )
            .is_err());
    }

    // ---- GoNoGo construction --------------------------------------------

    #[test]
    fn gonogo_rejects_out_of_range_probability() {
        assert!(GoNoGo::new(0.0, 2.0, 1.0, None, None, None, None).is_err());
        assert!(GoNoGo::new(1.0, 2.0, 1.0, None, None, None, None).is_err());
    }

    #[test]
    fn gonogo_rejects_nonpositive_response_window() {
        assert!(GoNoGo::new(0.5, 0.0, 1.0, None, None, None, None).is_err());
    }

    #[test]
    fn gonogo_rejects_negative_iti() {
        assert!(GoNoGo::new(0.5, 2.0, -1.0, None, None, None, None).is_err());
    }

    // ---- GoNoGo Go trial -------------------------------------------------

    #[test]
    fn gonogo_go_response_default_crf() {
        let seed = find_go_seed();
        let mut g = GoNoGo::new(0.5, 2.0, 1.0, None, None, None, Some(seed)).unwrap();
        assert!(g.current_is_go());
        let r = main_ev(0.5);
        let o = g.step(0.5, Some(&r)).unwrap();
        assert!(o.reinforced);
        assert_eq!(
            o.meta.get("trial_outcome"),
            Some(&MetaValue::Str("correct".into()))
        );
    }

    #[test]
    fn gonogo_go_no_response_miss() {
        let seed = find_go_seed();
        let mut g = GoNoGo::new(0.5, 2.0, 1.0, None, None, None, Some(seed)).unwrap();
        g.step(0.0, None).unwrap();
        let o = g.step(2.5, None).unwrap();
        assert!(!o.reinforced);
        assert_eq!(
            o.meta.get("trial_outcome"),
            Some(&MetaValue::Str("incorrect".into()))
        );
    }

    // ---- GoNoGo NoGo trial ----------------------------------------------

    #[test]
    fn gonogo_nogo_response_is_false_alarm() {
        let seed = find_nogo_seed();
        let mut g = GoNoGo::new(0.5, 2.0, 1.0, None, None, None, Some(seed)).unwrap();
        let r = main_ev(0.5);
        let o = g.step(0.5, Some(&r)).unwrap();
        assert!(!o.reinforced);
        assert_eq!(
            o.meta.get("trial_outcome"),
            Some(&MetaValue::Str("false_alarm".into()))
        );
    }

    #[test]
    fn gonogo_nogo_response_fires_false_alarm_schedule() {
        let mut seed = None;
        for s in 0u64..500 {
            let fa: Box<dyn Schedule> = Box::new(FR::new(1).unwrap());
            let g = GoNoGo::new(0.5, 2.0, 1.0, None, None, Some(fa), Some(s)).unwrap();
            if !g.current_is_go() {
                seed = Some(s);
                break;
            }
        }
        let seed = seed.expect("no nogo seed");
        let fa: Box<dyn Schedule> = Box::new(FR::new(1).unwrap());
        let mut g = GoNoGo::new(0.5, 2.0, 1.0, None, None, Some(fa), Some(seed)).unwrap();
        let r = main_ev(0.5);
        let o = g.step(0.5, Some(&r)).unwrap();
        assert!(o.reinforced);
        assert_eq!(
            o.meta.get("trial_outcome"),
            Some(&MetaValue::Str("false_alarm".into()))
        );
    }

    #[test]
    fn gonogo_nogo_withhold_label() {
        let seed = find_nogo_seed();
        let mut g = GoNoGo::new(0.5, 2.0, 1.0, None, None, None, Some(seed)).unwrap();
        g.step(0.0, None).unwrap();
        let o = g.step(2.5, None).unwrap();
        assert_eq!(
            o.meta.get("trial_outcome"),
            Some(&MetaValue::Str("correct_withhold".into()))
        );
        assert!(!o.reinforced);
    }

    // ---- GoNoGo misses --------------------------------------------------

    /// Steps `n` trials and returns `(trial_outcome, reinforced)` of each.
    /// `respond` says whether to respond 0.5 into a Go (`true`) or NoGo trial.
    fn gonogo_trials(g: &mut GoNoGo, n: u32, respond: fn(bool) -> bool) -> Vec<(String, bool)> {
        let mut now = 0.0;
        let mut seen = Vec::new();
        for _ in 0..n {
            g.step(now, None).unwrap();
            let out = if respond(g.current_is_go()) {
                now += 0.5;
                g.step(now, Some(&main_ev(now))).unwrap()
            } else {
                now += g.response_window();
                g.step(now, None).unwrap()
            };
            let Some(MetaValue::Str(label)) = out.meta.get("trial_outcome") else {
                panic!("the trial did not end");
            };
            seen.push((label.clone(), out.reinforced));
            now += g.iti();
        }
        seen
    }

    fn every_tick() -> Box<dyn Schedule> {
        Box::new(crate::schedules::FT::new(0.001).unwrap())
    }

    #[test]
    fn gonogo_miss_schedule_follows_a_miss_and_not_a_correct_withhold() {
        let mut g = GoNoGo::new(0.5, 2.0, 1.0, None, None, None, Some(5))
            .unwrap()
            .with_miss(Some(every_tick()));
        let seen = gonogo_trials(&mut g, 40, |_| false);
        // FT starts its clock on the first miss, so that one does not reinforce.
        let misses: Vec<bool> = seen
            .iter()
            .filter(|(label, _)| label == "incorrect")
            .map(|(_, reinforced)| *reinforced)
            .collect();
        assert!(misses.len() > 5);
        assert!(!misses[0] && misses[1..].iter().all(|r| *r));
        assert!(seen
            .iter()
            .all(|(label, reinforced)| label == "incorrect" || !reinforced));
    }

    #[test]
    fn gonogo_miss_schedule_does_not_follow_a_false_alarm() {
        let mut g = GoNoGo::new(0.5, 2.0, 1.0, None, None, None, Some(5))
            .unwrap()
            .with_miss(Some(every_tick()));
        let seen = gonogo_trials(&mut g, 40, |_| true);
        assert!(seen.iter().any(|(label, _)| label == "false_alarm"));
        assert!(seen
            .iter()
            .all(|(label, reinforced)| *reinforced == (label == "correct")));
    }

    #[test]
    fn gonogo_reset_restarts_the_miss_schedule() {
        let mut g = GoNoGo::new(0.5, 2.0, 1.0, None, None, None, Some(5))
            .unwrap()
            .with_miss(Some(every_tick()));
        let first = gonogo_trials(&mut g, 20, |_| false);
        g.reset();
        assert_eq!(gonogo_trials(&mut g, 20, |_| false), first);
    }

    // ---- GoNoGo distribution / seeding / monotonicity -------------------

    #[test]
    fn gonogo_probability_distribution() {
        let trials = 2000u32;
        let p = 0.7f64;
        let mut go_count = 0u32;
        let mut g = GoNoGo::new(p, 1.0, 0.0, None, None, None, Some(42)).unwrap();
        let mut now = 0.0;
        for _ in 0..trials {
            if g.current_is_go() {
                go_count += 1;
            }
            now += 1.0;
            g.step(now, None).unwrap();
        }
        let freq = go_count as f64 / trials as f64;
        assert!((freq - p).abs() < 0.05, "freq={freq}, p={p}");
    }

    #[test]
    fn gonogo_seeded_determinism() {
        let g1 = GoNoGo::new(0.5, 2.0, 1.0, None, None, None, Some(777)).unwrap();
        let g2 = GoNoGo::new(0.5, 2.0, 1.0, None, None, None, Some(777)).unwrap();
        assert_eq!(g1.current_is_go(), g2.current_is_go());
    }

    #[test]
    fn gonogo_reset_returns_to_trial_zero() {
        let mut g = GoNoGo::new(0.5, 1.0, 0.5, None, None, None, Some(3)).unwrap();
        g.step(0.0, None).unwrap();
        g.step(2.0, None).unwrap();
        assert!(g.trial_index() >= 1);
        g.reset();
        assert_eq!(g.trial_index(), 0);
    }

    #[test]
    fn gonogo_non_monotonic_rejected() {
        let mut g = GoNoGo::new(0.5, 2.0, 1.0, None, None, None, Some(1)).unwrap();
        g.step(1.0, None).unwrap();
        assert!(g.step(0.5, None).is_err());
    }
}
