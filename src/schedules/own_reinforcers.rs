//! Which component of a compound delivered its last reinforcer when.

#[allow(unused_imports)]
use crate::prelude::*;

use crate::constants::TIME_TOL;

/// For a compound whose components wait only for their own reinforcers:
/// when each delivered the last one, less the time that an enclosing
/// schedule has left out since. A reinforcer from outside the compound is
/// one of each of them.
#[derive(Debug, Clone)]
pub(super) struct OwnReinforcers {
    at: Vec<Option<f64>>,
}

impl OwnReinforcers {
    pub(super) fn new(n: usize) -> Self {
        Self { at: vec![None; n] }
    }

    /// There was no reinforcer, or the last one came from outside and
    /// [`Self::hear`] has yet to say when.
    pub(super) fn clear(&mut self) {
        self.at.fill(None);
    }

    /// The component at `index` delivers a reinforcer at `now`.
    pub(super) fn deliver(&mut self, index: usize, now: f64) {
        self.at[index] = Some(now);
    }

    /// The last reinforcer of all came `since` before `now`.
    pub(super) fn hear(&mut self, now: f64, since: Option<f64>) {
        let Some(since) = since else {
            self.clear();
            return;
        };
        let heard = now - since;
        match self.at.iter().flatten().copied().reduce(f64::max) {
            Some(last) if last >= heard - TIME_TOL => {
                let left_out = (last - heard).max(0.0);
                for t in self.at.iter_mut().flatten() {
                    *t -= left_out;
                }
            }
            _ => self.at.fill(Some(heard)),
        }
    }

    /// How long before `now` the last reinforcer for the component at
    /// `index` came.
    pub(super) fn since(&self, index: usize, now: f64) -> Option<f64> {
        self.at[index].map(|t| now - t)
    }
}
