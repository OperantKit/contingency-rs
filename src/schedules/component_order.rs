//! Which component of a [`Multiple`](super::Multiple) or
//! [`Mixed`](super::Mixed) comes next.
//!
//! In a random order with a number of presentations per session, the
//! components are drawn without replacement from a list that holds each
//! of them that many times. A limit on presentations in a row leaves out
//! of a draw the component that has reached it, and any component after
//! which the rest of the list could no longer be presented within the
//! limit.

#[allow(unused_imports)]
use crate::prelude::*;

use crate::errors::ContingencyError;
use crate::helpers::py_random::PyRandom;
use crate::Result;

/// Random choice of the next component.
#[derive(Debug, Clone)]
struct Draws {
    seed: Option<u64>,
    rng: PyRandom,
}

/// The order of the components, and how far it has got.
#[derive(Debug, Clone)]
pub(crate) struct ComponentOrder {
    /// Number of components.
    n: usize,
    /// Random instead of cyclic order.
    draws: Option<Draws>,
    /// Presentations in a row of the same component (random order only).
    max_in_a_row: Option<u32>,
    /// Presentations of each component.
    per_session: Option<u32>,
    /// Presentations of each component still to begin (`per_session`).
    remaining: Vec<u64>,
    /// Presentations in a row of the current component so far.
    run: u64,
}

impl ComponentOrder {
    /// Cyclic order without an end.
    pub(crate) fn new(n: usize) -> Self {
        Self {
            n,
            draws: None,
            max_in_a_row: None,
            per_session: None,
            remaining: Vec::new(),
            run: 1,
        }
    }

    pub(crate) fn set_random(&mut self, seed: Option<u64>) {
        self.draws = Some(Draws {
            seed,
            rng: PyRandom::from_optional_seed(seed),
        });
    }

    pub(crate) fn set_max_in_a_row(&mut self, max: u32) -> Result<()> {
        if max == 0 {
            return Err(ContingencyError::Config(
                "max_in_a_row must be >= 1, got 0".to_string(),
            ));
        }
        if self.draws.is_none() {
            return Err(ContingencyError::Config(
                "max_in_a_row needs a random order".to_string(),
            ));
        }
        self.max_in_a_row = Some(max);
        Ok(())
    }

    pub(crate) fn set_per_session(&mut self, presentations: u32) -> Result<()> {
        if presentations == 0 {
            return Err(ContingencyError::Config(
                "per_session must be >= 1, got 0".to_string(),
            ));
        }
        self.per_session = Some(presentations);
        Ok(())
    }

    pub(crate) fn is_random(&self) -> bool {
        self.draws.is_some()
    }

    pub(crate) fn max_in_a_row(&self) -> Option<u32> {
        self.max_in_a_row
    }

    pub(crate) fn per_session(&self) -> Option<u32> {
        self.per_session
    }

    /// Back to the state after construction: the same order again.
    pub(crate) fn reset(&mut self) {
        if let Some(draws) = self.draws.as_mut() {
            draws.rng = PyRandom::from_optional_seed(draws.seed);
        }
    }

    /// Begin a session. Returns its first component: the first one given,
    /// or one drawn from the list of a random order with `per_session`.
    pub(crate) fn begin(&mut self) -> usize {
        self.run = 0;
        let Some(presentations) = self.per_session else {
            self.run = 1;
            return 0;
        };
        self.remaining = vec![u64::from(presentations); self.n];
        if self.draws.is_some() {
            // `run` is 0, so no component counts as the current one.
            return self.next(0).unwrap_or(0);
        }
        self.run = 1;
        self.remaining[0] -= 1;
        0
    }

    /// The component after `current`, or `None` when every component has
    /// been presented `per_session` times.
    pub(crate) fn next(&mut self, current: usize) -> Option<usize> {
        let next = if self.draws.is_some() {
            self.draw(current)?
        } else {
            let next = (current + 1) % self.n;
            if self.per_session.is_some() && self.remaining[next] == 0 {
                return None;
            }
            next
        };
        if self.per_session.is_some() {
            self.remaining[next] -= 1;
        }
        self.run = self.run_after(current, next);
        Some(next)
    }

    /// Presentations in a row once `next` follows `current`.
    fn run_after(&self, current: usize, next: usize) -> u64 {
        if next == current {
            self.run + 1
        } else {
            1
        }
    }

    /// Draw from the components that may follow `current`: with equal
    /// probability, or in proportion to what is left of each in the list.
    fn draw(&mut self, current: usize) -> Option<usize> {
        let weights: Vec<u64> = (0..self.n)
            .map(|i| match (self.may_follow(current, i), self.per_session) {
                (false, _) => 0,
                (true, None) => 1,
                (true, Some(_)) => self.remaining[i],
            })
            .collect();
        let total: u64 = weights.iter().sum();
        if total == 0 {
            return None;
        }
        let mut drawn = self.draws.as_mut()?.rng.randbelow(total);
        weights.iter().position(|&w| {
            if drawn < w {
                return true;
            }
            drawn -= w;
            false
        })
    }

    /// Whether the limit allows `next` after `current`, now and for the
    /// rest of the list.
    fn may_follow(&self, current: usize, next: usize) -> bool {
        let Some(max) = self.max_in_a_row.map(u64::from) else {
            return true;
        };
        let run = self.run_after(current, next);
        if run > max {
            return false;
        }
        if self.per_session.is_none() {
            return true;
        }
        if self.remaining[next] == 0 {
            return false;
        }
        let left: u64 = self.remaining.iter().sum::<u64>() - 1;
        // The others separate the presentations of a component into at most
        // `others + 1` runs; the first run of `next` has begun.
        self.remaining.iter().enumerate().all(|(i, &r)| {
            if i == next {
                let r = r - 1;
                r <= (max - run).saturating_add(max.saturating_mul(left - r))
            } else {
                r <= max.saturating_mul(left - r + 1)
            }
        })
    }
}
