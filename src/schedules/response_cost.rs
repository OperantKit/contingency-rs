//! Response-cost schedule wrapper — Weiner (1962); Hackenberg (2009).
//!
//! Each target response debits `amount` from a score, and each
//! reinforcer from the inner schedule credits `payoff` to the same
//! score; a shock or a punisher credits nothing. Every response reaches
//! the inner schedule whatever the score: the score never gates
//! responding.
//!
//! This follows Weiner (1962, p. 202). One counter held the subject's
//! score: it added 100 points for each detected signal and, in the
//! cost condition, subtracted one point for each observer response
//! (cost/payoff = 1/100). An observer response produced a scheduled
//! signal regardless of the score; the procedure describes no rule that
//! makes a response ineffective when the score is low. Weiner does not
//! say what happened below zero, so the score here is plain arithmetic
//! and may become negative.
//!
//! When `initial_balance` is `None`, no score is kept and the cost is
//! nominal. `payoff` defaults to 0 (no credit) and is set with
//! [`ResponseCost::with_payoff`].
//!
//! # References
//!
//! Hackenberg, T. D. (2009). Token reinforcement: A review and
//! analysis. *Journal of the Experimental Analysis of Behavior*,
//! 91(2), 257-286. <https://doi.org/10.1901/jeab.2009.91-257>
//!
//! Weiner, H. (1962). Some effects of response cost upon human operant
//! behavior. *Journal of the Experimental Analysis of Behavior*, 5(2),
//! 201-208. <https://doi.org/10.1901/jeab.1962.5-201>

#[allow(unused_imports)]
use crate::prelude::*;

use alloc::collections::BTreeMap;

use crate::errors::ContingencyError;
use crate::schedule::{Schedule, Wake};
use crate::schedules::table::{
    as_any, schedule_by_table, At, Inside, Labels, Missed, Next, Note, Rule, Table, Takes,
};
use crate::types::{MetaValue, Outcome};
use crate::Result;

/// Response-cost wrapper.
///
/// See module docs.
pub struct ResponseCost {
    table: Table,
}

/// Places: the wrapped schedule.
struct Cost {
    amount: f64,
    unit: String,
    initial_balance: Option<f64>,
    payoff: f64,
    balance: Option<f64>,
}

impl Cost {
    /// The answer of the inner schedule: a response costs `amount`, then a
    /// reinforcer credits the payoff. A step that fails costs nothing,
    /// because it can be tried again.
    fn hear(&mut self, responded: bool, outcome: &Outcome) {
        let Some(balance) = &mut self.balance else {
            return;
        };
        if responded {
            *balance -= self.amount;
        }
        if has_reinforcer(outcome) {
            *balance += self.payoff;
        }
    }
}

/// Whether a reinforcer was delivered. A shock or a punisher alone is also
/// `reinforced`, with a negative magnitude; one that came together with a
/// reinforcer has `base_fired`.
fn has_reinforcer(outcome: &Outcome) -> bool {
    let punished = outcome
        .reinforcer
        .as_ref()
        .is_some_and(|r| r.magnitude <= 0.0);
    outcome.reinforced
        && (!punished || outcome.meta.get("base_fired") == Some(&MetaValue::Bool(true)))
}

impl core::fmt::Debug for ResponseCost {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let rule: &Cost = self.table.rule();
        f.debug_struct("ResponseCost")
            .field("amount", &rule.amount)
            .field("unit", &rule.unit)
            .field("initial_balance", &rule.initial_balance)
            .field("payoff", &rule.payoff)
            .field("balance", &rule.balance)
            .field("last_now", &self.table.last_now())
            .finish()
    }
}

impl ResponseCost {
    /// Construct a ResponseCost wrapper.
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `amount <= 0` or
    /// `initial_balance < 0`.
    pub fn new(
        inner: Box<dyn Schedule>,
        amount: f64,
        unit: String,
        initial_balance: Option<f64>,
    ) -> Result<Self> {
        if !amount.is_finite() || amount <= 0.0 {
            return Err(ContingencyError::Config(format!(
                "ResponseCost requires amount > 0, got {amount}"
            )));
        }
        if let Some(b) = initial_balance {
            if !b.is_finite() || b < 0.0 {
                return Err(ContingencyError::Config(format!(
                    "ResponseCost requires initial_balance >= 0, got {b}"
                )));
            }
        }
        let rule = Cost {
            amount,
            unit,
            initial_balance,
            payoff: 0.0,
            balance: initial_balance,
        };
        Ok(Self {
            table: Table::new(rule, vec![Some(inner)]),
        })
    }

    /// Set the score credited for each reinforcer of the inner schedule
    /// (Weiner, 1962: 100 points per detection against a cost of 1).
    ///
    /// # Errors
    ///
    /// Returns [`ContingencyError::Config`] if `payoff` is negative or
    /// not finite.
    pub fn with_payoff(mut self, payoff: f64) -> Result<Self> {
        if !payoff.is_finite() || payoff < 0.0 {
            return Err(ContingencyError::Config(format!(
                "ResponseCost requires payoff >= 0, got {payoff}"
            )));
        }
        self.table.change(|rule: &mut Cost| rule.payoff = payoff);
        Ok(self)
    }

    /// The score credited per reinforcer.
    pub fn payoff(&self) -> f64 {
        self.table.rule::<Cost>().payoff
    }

    /// The per-response cost amount.
    pub fn amount(&self) -> f64 {
        self.table.rule::<Cost>().amount
    }

    /// The resource unit label.
    pub fn unit(&self) -> &str {
        &self.table.rule::<Cost>().unit
    }

    /// The current score (`None` if none is kept). It may be negative.
    pub fn balance(&self) -> Option<f64> {
        self.table.rule::<Cost>().balance
    }
}

schedule_by_table!(ResponseCost);

impl Rule for Cost {
    fn step(&mut self, _place: usize, said: Option<Outcome>, at: &mut At<'_>) -> Result<Next> {
        if let Some(outcome) = said {
            self.hear(at.response.is_some(), &outcome);
            return Ok(at.answer(outcome));
        }
        // Every response reaches the inner schedule, whatever the score.
        if !at.step_simple(0, at.response.is_some())? {
            return Ok(at.ask(0));
        }
        self.hear(at.response.is_some(), at.said());
        Ok(Next::Said)
    }

    fn told(&mut self, note: Note, at: &mut At<'_>) {
        match note {
            Note::Reset | Note::Restart { .. } => self.balance = self.initial_balance,
            Note::CancelSetUp(_) => return,
            _ => {}
        }
        at.pass_on(note);
    }

    fn wake(&self, _now: f64, inside: &Inside<'_>) -> Wake {
        let wake = inside.wake(0);
        match self.balance {
            None => wake,
            Some(_) => Wake { after: 1, ..wake },
        }
    }

    fn takes(&self, inside: &Inside<'_>) -> Takes {
        inside.takes(0)
    }

    fn missed(&mut self, _place: usize, missed: Missed) -> Option<Missed> {
        Some(missed)
    }

    fn is_silent(&self, inside: &Inside<'_>) -> bool {
        inside.is_silent(0)
    }

    fn quiet(
        &self,
        now: f64,
        _operandum: Option<&str>,
        _labels: &mut Labels,
    ) -> Option<(usize, f64)> {
        Some((0, now))
    }

    fn state(&self) -> BTreeMap<String, MetaValue> {
        let mut state = BTreeMap::new();
        if let Some(balance) = self.balance {
            state.insert("balance".to_string(), MetaValue::Float(balance));
        }
        state
    }

    as_any!();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedules::FR;
    use crate::types::ResponseEvent;

    fn respond<S: Schedule>(s: &mut S, now: f64) -> Outcome {
        let ev = ResponseEvent::new(now);
        s.step(now, Some(&ev)).expect("step should succeed")
    }

    #[test]
    fn construct_rejects_non_positive_amount() {
        let inner = Box::new(FR::new(1).unwrap());
        assert!(matches!(
            ResponseCost::new(inner, 0.0, "tok".into(), None),
            Err(ContingencyError::Config(_))
        ));
        let inner = Box::new(FR::new(1).unwrap());
        assert!(matches!(
            ResponseCost::new(inner, -1.0, "tok".into(), None),
            Err(ContingencyError::Config(_))
        ));
    }

    #[test]
    fn construct_rejects_negative_initial_balance() {
        let inner = Box::new(FR::new(1).unwrap());
        assert!(matches!(
            ResponseCost::new(inner, 1.0, "tok".into(), Some(-1.0)),
            Err(ContingencyError::Config(_))
        ));
    }

    #[test]
    fn unlimited_balance_passes_through() {
        let mut s =
            ResponseCost::new(Box::new(FR::new(1).unwrap()), 5.0, "tok".into(), None).unwrap();
        for t in 1..=3 {
            let o = respond(&mut s, t as f64);
            assert!(o.reinforced);
        }
        assert!(s.balance().is_none());
    }

    #[test]
    fn finite_balance_decrements_per_response() {
        let mut s =
            ResponseCost::new(Box::new(FR::new(1).unwrap()), 2.0, "tok".into(), Some(5.0)).unwrap();
        let o = respond(&mut s, 1.0);
        assert!(o.reinforced);
        assert_eq!(s.balance(), Some(3.0));
        let o = respond(&mut s, 2.0);
        assert!(o.reinforced);
        assert_eq!(s.balance(), Some(1.0));
    }

    #[test]
    fn score_may_fall_below_zero_without_payoff() {
        let mut s = ResponseCost::new(Box::new(FR::new(10).unwrap()), 2.0, "tok".into(), Some(3.0))
            .unwrap();
        respond(&mut s, 1.0);
        respond(&mut s, 2.0);
        assert_eq!(s.balance(), Some(-1.0));
    }

    #[test]
    fn responses_reach_inner_after_score_runs_out() {
        // Weiner (1962, p. 202): an observer response produced a signal
        // when one was scheduled, whatever the score. With a balance of
        // 5 and a cost of 1, the 6th and later responses still count.
        let mut s = ResponseCost::new(
            Box::new(FR::new(1).unwrap()),
            1.0,
            "point".into(),
            Some(5.0),
        )
        .unwrap();
        for t in 1..=10 {
            let o = respond(&mut s, t as f64);
            assert!(o.reinforced, "response {t} should be reinforced");
            assert!(!o.meta.contains_key("cost_insufficient"));
        }
    }

    #[test]
    fn reinforcement_credits_payoff_to_the_score() {
        // Weiner (1962): cost/payoff = 1/100.
        let mut s = ResponseCost::new(
            Box::new(FR::new(2).unwrap()),
            1.0,
            "point".into(),
            Some(0.0),
        )
        .unwrap()
        .with_payoff(100.0)
        .unwrap();
        let o = respond(&mut s, 1.0);
        assert!(!o.reinforced);
        assert_eq!(s.balance(), Some(-1.0));
        let o = respond(&mut s, 2.0);
        assert!(o.reinforced);
        assert_eq!(s.balance(), Some(98.0));
    }

    #[test]
    fn payoff_is_validated() {
        for bad in [-1.0, f64::NAN, f64::INFINITY] {
            let s = ResponseCost::new(Box::new(FR::new(1).unwrap()), 1.0, "t".into(), None)
                .unwrap()
                .with_payoff(bad);
            assert!(matches!(s, Err(ContingencyError::Config(_))), "{bad}");
        }
    }

    #[test]
    fn reset_restores_initial_balance_after_credit() {
        let mut s = ResponseCost::new(Box::new(FR::new(1).unwrap()), 1.0, "t".into(), Some(2.0))
            .unwrap()
            .with_payoff(10.0)
            .unwrap();
        respond(&mut s, 1.0);
        assert_eq!(s.balance(), Some(11.0));
        s.reset();
        assert_eq!(s.balance(), Some(2.0));
    }

    #[test]
    fn tick_without_event_forwards_to_inner() {
        let mut s =
            ResponseCost::new(Box::new(FR::new(1).unwrap()), 1.0, "tok".into(), Some(0.0)).unwrap();
        // Even with 0 balance, a pure tick should pass through.
        let o = s.step(1.0, None).unwrap();
        assert!(!o.reinforced);
        assert_eq!(s.balance(), Some(0.0));
    }

    #[test]
    fn reset_restores_initial_balance() {
        let mut s =
            ResponseCost::new(Box::new(FR::new(1).unwrap()), 1.0, "tok".into(), Some(3.0)).unwrap();
        respond(&mut s, 1.0);
        respond(&mut s, 2.0);
        assert_eq!(s.balance(), Some(1.0));
        s.reset();
        assert_eq!(s.balance(), Some(3.0));
    }

    #[test]
    fn rejects_non_monotonic_time() {
        let mut s =
            ResponseCost::new(Box::new(FR::new(1).unwrap()), 1.0, "tok".into(), None).unwrap();
        respond(&mut s, 5.0);
        let ev = ResponseEvent::new(4.0);
        assert!(matches!(
            s.step(4.0, Some(&ev)),
            Err(ContingencyError::State(_))
        ));
    }
}
