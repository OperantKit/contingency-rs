//! A component schedule together with whether its current cycle is
//! still ahead of it.

#[allow(unused_imports)]
use crate::prelude::*;

use crate::schedule::Schedule;
use crate::types::{Outcome, ResponseEvent};
use crate::Result;

/// A component of a compound that passes [`Schedule::restart`] on.
///
/// `unused` is true while the component has not been stepped since it
/// was built, reset, restarted or last reinforced: the interval it has
/// drawn has not been used, so a restart times that same interval from
/// the reinforcer. Otherwise a restart takes the next one.
pub(crate) struct Tracked {
    inner: Box<dyn Schedule>,
    unused: bool,
}

impl Tracked {
    pub(crate) fn new(inner: Box<dyn Schedule>) -> Self {
        Self {
            inner,
            unused: true,
        }
    }

    pub(crate) fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        let outcome = self.inner.step(now, event)?;
        self.unused = outcome.reinforced;
        Ok(outcome)
    }

    pub(crate) fn probe_response(&self, now: f64, event: &ResponseEvent) -> Option<Result<bool>> {
        self.inner.probe_response(now, event)
    }

    pub(crate) fn reset(&mut self) {
        self.inner.reset();
        self.unused = true;
    }

    pub(crate) fn restart(&mut self, now: f64) {
        self.inner.restart(now, self.unused);
        self.unused = true;
    }

    pub(crate) fn activate(&mut self, now: f64, since_reinforcer: Option<f64>) {
        self.inner.activate(now, since_reinforcer);
    }

    pub(crate) fn tells_set_up(&self) -> bool {
        self.inner.tells_set_up()
    }

    pub(crate) fn needs_no_response(&self) -> bool {
        self.inner.needs_no_response()
    }

    pub(crate) fn is_delaying(&self) -> bool {
        self.inner.is_delaying()
    }

    pub(crate) fn cancel_set_up(&mut self, now: f64) {
        self.inner.cancel_set_up(now);
    }

    pub(crate) fn leave(&mut self, now: f64) {
        self.inner.leave(now);
    }

    pub(crate) fn pass_over(&mut self, now: f64) -> Result<()> {
        self.inner.pass_over(now)
    }

    pub(crate) fn other_reinforcer(&mut self) {
        self.inner.other_reinforcer();
    }

    pub(crate) fn start_over(&mut self) {
        self.inner.start_over();
    }

    pub(crate) fn last_reinforcer(&mut self, now: f64, since: Option<f64>) {
        self.inner.last_reinforcer(now, since);
    }
}
