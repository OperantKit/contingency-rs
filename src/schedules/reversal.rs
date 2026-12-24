//! Probabilistic reversal within a session, a discrete-trial choice
//! between two operanda.
//!
//! On each trial a choice of one operandum (the *high side*) is
//! reinforced with a high probability and a choice of the other (the
//! *low side*) with a low one. When the high side has been chosen a set
//! number of times in a row, the two sides exchange their
//! probabilities, again and again over the session.
//!
//! # Rule
//!
//! With `n` the number of consecutive choices of the high side, the
//! choice that makes `n >= criterion` reverses the contingency from the
//! next trial on, and `n` starts again from 0. A choice counts whether
//! or not it was reinforced (Dalton et al., 2016); a choice of the low
//! side sets `n` to 0. Each outcome is an independent draw (Verharen et
//! al., 2020).
//!
//! # Values of the originals
//!
//! |                          | Bari 2010 | Dalton 2016 | Verharen 2020 |
//! |--------------------------|-----------|-------------|---------------|
//! | probabilities            | .8 / .2   | .8 / .2     | .8 / .2       |
//! | criterion                | 8         | 8           | 8             |
//! | time to choose           | 30 s      | 10 s from lever insertion | no limit |
//! | after a reinforcer       | not stated | ITI 15 s   | until the reward is consumed |
//! | after a nonreinforcement | 2.5 s     | ITI 15 s    | 10 s          |
//! | after an omission        | 5 s       | ITI 15 s    | no omissions  |
//! | end of the session       | 200 trials or 40 min | 200 trials | 90 min |
//!
//! The ITI of Dalton et al. is probably timed from the start of a trial:
//! 200 trials with an ITI of 15 s are given as 50 min in total. The
//! `iti` here runs from the end of a trial, so with the same number the
//! session is longer. Their levers were inserted 3 s after the start of
//! the trial; here the time to choose runs from its start.
//!
//! No original states what an omitted trial does to the count. Dalton et
//! al. require the correct lever "on eight consecutive trials", which
//! taken literally an omission interrupts, but they also leave omitted
//! trials out when they count reversals per trial; Bari et al. write of
//! consecutive occasions; the task of Verharen et al. has no omissions.
//! [`OmissionRule`] offers both readings.
//!
//! # References
//!
//! Bari, A., Theobald, D. E., Caprioli, D., Mar, A. C., Aidoo-Micah, A.,
//! Dalley, J. W., & Robbins, T. W. (2010). Serotonin modulates
//! sensitivity to reward and negative feedback in a probabilistic
//! reversal learning task in rats. *Neuropsychopharmacology*, 35(6),
//! 1290-1301. <https://doi.org/10.1038/npp.2009.233>
//!
//! Dalton, G. L., Wang, N. Y., Phillips, A. G., & Floresco, S. B.
//! (2016). Multifaceted contributions by different regions of the
//! orbitofrontal and medial prefrontal cortex to probabilistic reversal
//! learning. *Journal of Neuroscience*, 36(6), 1996-2006.
//! <https://doi.org/10.1523/JNEUROSCI.3366-15.2016>
//!
//! Verharen, J. P. H., den Ouden, H. E. M., Adan, R. A. H., &
//! Vanderschuren, L. J. M. J. (2020). Modulation of value-based decision
//! making behavior by subregions of the rat prefrontal cortex.
//! *Psychopharmacology*, 237, 1267-1280.
//! <https://doi.org/10.1007/s00213-020-05454-7>

#[allow(unused_imports)]
use crate::prelude::*;

use alloc::collections::BTreeMap;

use crate::constants::{MAX_TRIALS_PER_STEP, TIME_TOL};
use crate::errors::ContingencyError;
use crate::helpers::checks::{check_event, check_time};
use crate::helpers::py_random::PyRandom;
use crate::schedule::Schedule;
use crate::types::{MetaValue, Outcome, Reinforcer, ResponseEvent};
use crate::Result;

/// The two operanda; the side of a trial is an index into it.
const OPERANDA: [&str; 2] = ["choice_0", "choice_1"];

/// What an omitted trial does to the count of consecutive choices.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OmissionRule {
    /// An omission is no choice: the count stays as it was.
    #[default]
    KeepCount,
    /// The count starts again from 0.
    ResetCount,
}

/// Parameters of [`ProbabilisticReversal`].
#[derive(Debug, Clone, PartialEq)]
pub struct ReversalConfig {
    /// Probability that a choice of the high side is reinforced.
    pub high_probability: f64,
    /// Probability that a choice of the low side is reinforced.
    pub low_probability: f64,
    /// Consecutive choices of the high side that reverse the contingency.
    pub criterion: u32,
    /// Number of reversals after which there are no more; `None` for no
    /// limit. `consecutive_high` then goes on past the criterion.
    pub max_reversals: Option<u32>,
    /// Intertrial interval, from the end of a trial.
    pub iti: f64,
    /// Time to choose from the start of the trial, after which the trial
    /// is omitted; `None` to wait for a choice.
    pub choice_timeout: Option<f64>,
    /// Time added to the ITI after a choice that was not reinforced.
    pub nonreinforcement_timeout: f64,
    /// Time added to the ITI after an omission.
    pub omission_timeout: f64,
    /// What an omission does to the count of consecutive choices.
    pub omission_rule: OmissionRule,
    /// The high side of the first trial, 0 or 1; `None` to draw it.
    pub initial_high: Option<u8>,
    /// Seed of the random draws.
    pub seed: Option<u64>,
}

impl Default for ReversalConfig {
    /// Probabilities .8 and .2 and a criterion of 8, as in the three
    /// originals; no limit, no intervals, the first high side drawn.
    fn default() -> Self {
        Self {
            high_probability: 0.8,
            low_probability: 0.2,
            criterion: 8,
            max_reversals: None,
            iti: 0.0,
            choice_timeout: None,
            nonreinforcement_timeout: 0.0,
            omission_timeout: 0.0,
            omission_rule: OmissionRule::KeepCount,
            initial_high: None,
            seed: None,
        }
    }
}

impl ReversalConfig {
    fn validate(&self) -> Result<()> {
        let fail = |message: String| Err(ContingencyError::Config(message));
        let (high, low) = (self.high_probability, self.low_probability);
        for (name, p) in [("high_probability", high), ("low_probability", low)] {
            if !(0.0..=1.0).contains(&p) {
                return fail(format!("{name} must be in [0, 1], got {p}"));
            }
        }
        if high <= low {
            return fail(format!(
                "high_probability must be greater than low_probability, got {high} and {low}"
            ));
        }
        if self.criterion == 0 {
            return fail("criterion must be >= 1, got 0".to_string());
        }
        for (name, x) in [
            ("iti", self.iti),
            ("nonreinforcement_timeout", self.nonreinforcement_timeout),
            ("omission_timeout", self.omission_timeout),
        ] {
            if !x.is_finite() || x < 0.0 {
                return fail(format!("{name} must be finite and >= 0, got {x}"));
            }
        }
        let longest = self.nonreinforcement_timeout.max(self.omission_timeout);
        if !(self.iti + longest).is_finite() {
            return fail("the sum of iti and a time-out must be finite".to_string());
        }
        if let Some(x) = self.choice_timeout {
            if !x.is_finite() || x <= TIME_TOL {
                return fail(format!(
                    "choice_timeout must be finite and > {TIME_TOL}, got {x}"
                ));
            }
        }
        match self.initial_high {
            Some(side) if side > 1 => fail(format!("initial_high must be 0 or 1, got {side}")),
            _ => Ok(()),
        }
    }
}

/// How the last trial ended.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Ended {
    at: f64,
    /// Time from the end of the trial to the start of the next one.
    interval: f64,
    /// The side chosen; `None` for an omission.
    choice: Option<usize>,
    /// Whether the choice completed the criterion.
    reversed: bool,
}

/// Probabilistic reversal within a session.
///
/// The operanda are `choice_0` and `choice_1`; a response to any other
/// has no effect, nor has one during the interval between trials. The
/// first trial starts at the first `step`. Later trials start when the
/// interval ends and an omission falls at the end of `choice_timeout`,
/// at those times and not at the step that notices them. A response
/// exactly at the end of `choice_timeout` is too late, as in
/// [`crate::schedules::GoNoGo`] (`MatchingToSample` still accepts it).
///
/// See the [module documentation](self) for the rule of the reversal.
/// The choice that completes the criterion is itself reinforced with
/// the high probability. The schedule does not end the session: the
/// caller stops after a number of trials, a time, or `reversals`.
///
/// # Outcome meta
///
/// Every step reports the position after the step:
///
/// * `phase`: `"trial"` or `"iti"`;
/// * `trial_index`: 0-based; an ITI belongs to the trial before it;
/// * `trial_started`: start time of the trial;
/// * `high_operandum`: the high side of this trial. On the choice that
///   completes the criterion it is still the old one;
/// * `consecutive_high`: the count towards the criterion (it passes the
///   criterion once `max_reversals` is reached);
/// * `reversals`: reversals completed, this trial included;
/// * `omissions`: trials omitted, this trial included;
/// * during the ITI, about the trial that ended: `trial_ended`,
///   `trial_outcome` (`"high"`, `"low"` or `"omission"`), `reversed`,
///   and `choice` (the operandum) unless it was omitted.
///
/// The step of a choice is always reported in the ITI, also when the
/// interval is 0. Omitted trials that a late step passes are reported
/// only by the counts.
///
/// # Inside a compound
///
/// The trials keep their
/// sequence, their counts and the random stream when an enclosing
/// compound starts a new cycle ([`Schedule::restart`]): an ITI in
/// progress runs its remaining time, and a trial in progress when
/// another component delivered the reinforcer is given up for the next
/// one, without counting as a choice or an omission. A compound reports
/// its own meta, not the one above. The originals have no such
/// arrangement.
///
/// # Long steps
///
/// One step that passes more than a million trials is a
/// [`ContingencyError::State`] error; the schedule must then be reset.
///
/// # Random draws
///
/// From one seeded stream: at construction the first high side, unless
/// it is given (`choice_0` when the draw is below .5); then one draw per
/// choice, reinforced when it is below the probability of the side.
#[derive(Debug, Clone)]
pub struct ProbabilisticReversal {
    config: ReversalConfig,
    rng: PyRandom,
    /// High side of the current trial.
    high: usize,
    trial_index: u64,
    trial_started: Option<f64>,
    consecutive_high: u64,
    reversals: u64,
    omissions: u64,
    /// Set during the ITI.
    ended: Option<Ended>,
    last_now: Option<f64>,
}

impl ProbabilisticReversal {
    /// Construct the schedule.
    ///
    /// # Errors
    ///
    /// [`ContingencyError::Config`] when a probability is outside
    /// `[0, 1]`, the high one is not greater than the low one,
    /// `criterion` is 0, an interval is not finite and `>= 0`,
    /// `choice_timeout` is not finite and above the time tolerance, or `initial_high` is
    /// neither 0 nor 1.
    pub fn new(config: ReversalConfig) -> Result<Self> {
        config.validate()?;
        let mut rng = PyRandom::from_optional_seed(config.seed);
        let high = Self::first_high(&config, &mut rng);
        Ok(Self {
            config,
            rng,
            high,
            trial_index: 0,
            trial_started: None,
            consecutive_high: 0,
            reversals: 0,
            omissions: 0,
            ended: None,
            last_now: None,
        })
    }

    fn first_high(config: &ReversalConfig, rng: &mut PyRandom) -> usize {
        match config.initial_high {
            Some(side) => usize::from(side),
            None => usize::from(rng.random() >= 0.5),
        }
    }

    /// The parameters.
    pub fn config(&self) -> &ReversalConfig {
        &self.config
    }

    /// Current 0-based trial index.
    pub fn trial_index(&self) -> u64 {
        self.trial_index
    }

    /// High side of the current trial.
    pub fn high_operandum(&self) -> &'static str {
        OPERANDA[self.high]
    }

    /// Consecutive choices of the high side so far.
    pub fn consecutive_high(&self) -> u64 {
        self.consecutive_high
    }

    /// Reversals completed.
    pub fn reversals(&self) -> u64 {
        self.reversals
    }

    /// Trials omitted.
    pub fn omissions(&self) -> u64 {
        self.omissions
    }

    /// Current phase (`"trial"` or `"iti"`).
    pub fn phase(&self) -> &'static str {
        if self.ended.is_some() {
            "iti"
        } else {
            "trial"
        }
    }

    fn start_next_trial(&mut self, at: f64) {
        // A reversal takes effect here, so that the meta of the trial
        // that completed the criterion names the side that was high.
        if self.ended.take().is_some_and(|ended| ended.reversed) {
            self.high = 1 - self.high;
        }
        self.trial_index += 1;
        self.trial_started = Some(at);
    }

    fn omit(&mut self, at: f64) {
        self.omissions += 1;
        if self.config.omission_rule == OmissionRule::ResetCount {
            self.consecutive_high = 0;
        }
        self.ended = Some(Ended {
            at,
            interval: self.config.iti + self.config.omission_timeout,
            choice: None,
            reversed: false,
        });
    }

    /// End the trial with a choice; whether it is reinforced.
    fn choose(&mut self, at: f64, side: usize) -> bool {
        let is_high = side == self.high;
        let probability = if is_high {
            self.config.high_probability
        } else {
            self.config.low_probability
        };
        let reinforced = self.rng.random() < probability;

        self.consecutive_high = if is_high {
            self.consecutive_high + 1
        } else {
            0
        };
        let may_reverse = self
            .config
            .max_reversals
            .is_none_or(|max| self.reversals < u64::from(max));
        let reversed = may_reverse && self.consecutive_high >= u64::from(self.config.criterion);
        if reversed {
            self.reversals += 1;
            self.consecutive_high = 0;
        }
        let time_out = if reinforced {
            0.0
        } else {
            self.config.nonreinforcement_timeout
        };
        self.ended = Some(Ended {
            at,
            interval: self.config.iti + time_out,
            choice: Some(side),
            reversed,
        });
        reinforced
    }

    /// Pass every omission and trial start due by `now`.
    fn advance(&mut self, now: f64) -> Result<()> {
        let first = self.trial_index;
        loop {
            if self.trial_index - first > MAX_TRIALS_PER_STEP {
                return Err(ContingencyError::State(format!(
                    "a step to {now} passes more than {MAX_TRIALS_PER_STEP} trials"
                )));
            }
            let started = *self.trial_started.get_or_insert(now);
            match (self.ended, self.config.choice_timeout) {
                (Some(ended), _) if now + TIME_TOL >= ended.at + ended.interval => {
                    self.start_next_trial(ended.at + ended.interval);
                }
                (None, Some(timeout)) if now + TIME_TOL >= started + timeout => {
                    self.omit(started + timeout);
                }
                _ => return Ok(()),
            }
        }
    }

    fn position(&self) -> BTreeMap<String, MetaValue> {
        let count = |n: u64| MetaValue::Int(n as i64);
        let name = |side: usize| MetaValue::Str(OPERANDA[side].into());
        let mut out = BTreeMap::new();
        out.insert("phase".into(), MetaValue::Str(self.phase().into()));
        out.insert("trial_index".into(), count(self.trial_index));
        out.insert("high_operandum".into(), name(self.high));
        out.insert("consecutive_high".into(), count(self.consecutive_high));
        out.insert("reversals".into(), count(self.reversals));
        out.insert("omissions".into(), count(self.omissions));
        if let Some(started) = self.trial_started {
            out.insert("trial_started".into(), MetaValue::Float(started));
        }
        if let Some(ended) = self.ended {
            let outcome = match ended.choice {
                None => "omission",
                Some(side) if side == self.high => "high",
                Some(_) => "low",
            };
            out.insert("trial_ended".into(), MetaValue::Float(ended.at));
            out.insert("trial_outcome".into(), MetaValue::Str(outcome.into()));
            out.insert("reversed".into(), MetaValue::Bool(ended.reversed));
            if let Some(side) = ended.choice {
                out.insert("choice".into(), name(side));
            }
        }
        out
    }
}

impl Schedule for ProbabilisticReversal {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        check_time(now, self.last_now)?;
        check_event(now, event)?;
        self.last_now = Some(now);
        self.advance(now)?;

        let side = event.and_then(|e| OPERANDA.iter().position(|name| *name == e.operandum));
        let mut outcome = Outcome::empty();
        if let (Some(side), None) = (side, self.ended) {
            if self.choose(now, side) {
                outcome = Outcome::reinforced(Reinforcer::at(now));
            }
        }
        outcome.meta = self.position();
        Ok(outcome)
    }

    fn state(&self) -> BTreeMap<String, MetaValue> {
        self.position()
    }

    /// The sequence of trials goes on (see the type's documentation).
    fn restart(&mut self, now: f64, reinforced: bool) {
        // `now` may be on another clock than the last step.
        let shift = now - self.last_now.replace(now).unwrap_or(now);
        match &mut self.ended {
            Some(ended) => {
                ended.at += shift;
                self.trial_started = self.trial_started.map(|started| started + shift);
            }
            // Not stepped since it was last started: the same trial.
            None if reinforced => self.trial_started = self.trial_started.map(|_| now),
            None => self.start_next_trial(now),
        }
    }

    fn reset(&mut self) {
        self.rng = PyRandom::from_optional_seed(self.config.seed);
        self.high = Self::first_high(&self.config, &mut self.rng);
        self.trial_index = 0;
        self.trial_started = None;
        self.consecutive_high = 0;
        self.reversals = 0;
        self.omissions = 0;
        self.ended = None;
        self.last_now = None;
    }
}
