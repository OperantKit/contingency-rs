//! Interpolate compound schedule — mid-session probe windows.
//!
//! An Interpolate runs a `base` schedule as the default for the
//! session and periodically swaps to a `probe` schedule for a brief
//! window (`probe_duration`). Only one component is "on" at a time:
//! during a probe window only `probe` receives events and ticks;
//! outside the window only `base` does. The meta dictionary reports
//! the current window via `in_probe: bool`.
//!
//! The first probe window opens at `first_probe_at` (default:
//! `interval` after session start — the anchor is the first `step`'s
//! `now`). Successive probe windows open every `interval` seconds
//! from that anchor, i.e. at `anchor + first_probe_at + k * interval`
//! for `k >= 0`. A window covers `[probe_start, probe_start +
//! probe_duration)`.
//!
//! # References
//!
//! Catania, A. C., & Reynolds, G. S. (1968). A quantitative analysis
//! of responding maintained by interval schedules of reinforcement.
//! *Journal of the Experimental Analysis of Behavior*, 11(3s),
//! 327-383. <https://doi.org/10.1901/jeab.1968.11-s327>

#[allow(unused_imports)]
use crate::prelude::*;

use crate::constants::TIME_TOL;
use crate::errors::ContingencyError;
use crate::schedule::{Schedule, Wake};
use crate::schedules::own_reinforcers::OwnReinforcers;
use crate::schedules::table::{
    as_any, early, schedule_by_table, At, Inside, Labels, Missed, Next, Note, Rule, Table, Takes,
};
use crate::types::{MetaValue, Outcome};
use crate::Result;

/// Interpolate compound schedule.
pub struct Interpolate {
    table: Table,
}

/// Places: the base schedule, the probe.
struct Probed {
    interval: f64,
    probe_duration: f64,
    first_probe_at: f64,
    anchor: Option<f64>,
    /// The component in force at the last step, for as long as it stays so.
    spell: Spell,
    /// Of the base and of the probe.
    own: OwnReinforcers,
}

/// From `from` until `to` one component is in force. `to` is a little before
/// the change, so that no rounding error matters until then.
#[derive(Clone, Copy)]
struct Spell {
    from: f64,
    to: f64,
    in_probe: bool,
    /// [`Probed::next_change`], for [`Rule::wake`].
    change: f64,
}

impl Spell {
    /// Nothing is known.
    const NONE: Self = Self {
        from: f64::INFINITY,
        to: f64::NEG_INFINITY,
        in_probe: false,
        change: f64::NEG_INFINITY,
    };

    fn has(&self, now: f64) -> bool {
        self.from <= now && now < self.to
    }
}

impl core::fmt::Debug for Interpolate {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let rule: &Probed = self.table.rule();
        f.debug_struct("Interpolate")
            .field("interval", &rule.interval)
            .field("probe_duration", &rule.probe_duration)
            .field("first_probe_at", &rule.first_probe_at)
            .field("anchor", &rule.anchor)
            .field("last_now", &self.table.last_now())
            .finish()
    }
}

impl Interpolate {
    /// Construct an `Interpolate` schedule.
    ///
    /// `first_probe_at = None` defaults to `interval`.
    pub fn new(
        base: Box<dyn Schedule>,
        probe: Box<dyn Schedule>,
        interval: f64,
        probe_duration: f64,
        first_probe_at: Option<f64>,
    ) -> Result<Self> {
        if !interval.is_finite() || interval <= 0.0 {
            return Err(ContingencyError::Config(format!(
                "Interpolate requires interval > 0, got {interval}"
            )));
        }
        if !probe_duration.is_finite() || probe_duration <= 0.0 {
            return Err(ContingencyError::Config(format!(
                "Interpolate requires probe_duration > 0, got {probe_duration}"
            )));
        }
        if probe_duration >= interval {
            return Err(ContingencyError::Config(format!(
                "Interpolate requires probe_duration ({probe_duration}) < interval ({interval})"
            )));
        }
        let first = match first_probe_at {
            None => interval,
            Some(v) => {
                if !v.is_finite() || v < 0.0 {
                    return Err(ContingencyError::Config(format!(
                        "Interpolate requires first_probe_at >= 0, got {v}"
                    )));
                }
                v
            }
        };
        let rule = Probed {
            interval,
            probe_duration,
            first_probe_at: first,
            anchor: None,
            spell: Spell::NONE,
            own: OwnReinforcers::new(2),
        };
        Ok(Self {
            table: Table::new(rule, vec![Some(base), Some(probe)]),
        })
    }

    /// Configured interval.
    pub fn interval(&self) -> f64 {
        self.table.rule::<Probed>().interval
    }

    /// Configured probe duration.
    pub fn probe_duration(&self) -> f64 {
        self.table.rule::<Probed>().probe_duration
    }

    /// Configured first-probe offset.
    pub fn first_probe_at(&self) -> f64 {
        self.table.rule::<Probed>().first_probe_at
    }
}

impl Probed {
    /// The time since the first probe began.
    fn since_first(&self, anchor: f64, now: f64) -> f64 {
        now - anchor - self.first_probe_at
    }

    fn in_probe_window(&self, anchor: f64, now: f64) -> bool {
        let t = self.since_first(anchor, now);
        if t < -TIME_TOL {
            return false;
        }
        // Within the current interval, the window spans [0, probe_duration).
        let frac = t - (t / self.interval).floor() * self.interval;
        frac < self.probe_duration - TIME_TOL
    }

    /// When the component in force at `now` changes next.
    fn next_change(&self, anchor: f64, now: f64) -> f64 {
        let first = anchor + self.first_probe_at;
        let t = self.since_first(anchor, now);
        if t < -TIME_TOL {
            return first;
        }
        let k = (t / self.interval).floor();
        if self.in_probe_window(anchor, now) {
            first + k * self.interval + self.probe_duration
        } else {
            first + (k + 1.0) * self.interval
        }
    }
}

impl Probed {
    /// [`Probed::in_probe_window`], from what the last step has found if it
    /// still holds.
    fn in_probe(&mut self, anchor: f64, now: f64) -> bool {
        if self.spell.has(now) {
            return self.spell.in_probe;
        }
        let in_probe = self.in_probe_window(anchor, now);
        let change = self.next_change(anchor, now);
        let margin = 8.0 * TIME_TOL + 1e-12 * (now.abs() + change.abs() + anchor.abs());
        self.spell = Spell {
            from: now,
            to: change - margin,
            in_probe,
            change,
        };
        in_probe
    }
}

schedule_by_table!(Interpolate);

impl Rule for Probed {
    fn step(&mut self, _place: usize, said: Option<Outcome>, at: &mut At<'_>) -> Result<Next> {
        let anchor = *self.anchor.get_or_insert(at.now);
        let in_probe = self.in_probe(anchor, at.now);
        let place = usize::from(in_probe);
        let now = at.now;
        let mut hear = |inner: &mut Outcome| {
            if inner.reinforced {
                self.own.deliver(place, now);
            }
            let in_probe = MetaValue::Bool(in_probe);
            inner.meta.insert("in_probe".to_string(), in_probe);
        };
        if let Some(mut inner) = said {
            hear(&mut inner);
            return Ok(at.answer(inner));
        }
        if !at.step_simple(place, at.response.is_some())? {
            return Ok(at.ask(place));
        }
        hear(at.said());
        Ok(Next::Said)
    }

    fn told(&mut self, note: Note, at: &mut At<'_>) {
        match note {
            Note::Reset | Note::Restart { .. } => {
                self.anchor = None;
                self.spell = Spell::NONE;
                self.own.clear();
                at.pass_on(note);
            }
            // The component in force at `now` comes into force; the other
            // only hears of the reinforcer. The probe windows still count
            // from the first step.
            Note::Activate(now, since) => {
                self.own.hear(now, since);
                let active = usize::from(self.in_probe_window(self.anchor.unwrap_or(now), now));
                let other = 1 - active;
                at.say(active, Note::Activate(now, self.own.since(active, now)));
                at.say(other, Note::LastReinforcer(now, self.own.since(other, now)));
            }
            Note::LastReinforcer(now, since) => {
                self.own.hear(now, since);
                for i in 0..2 {
                    at.say(i, Note::LastReinforcer(now, self.own.since(i, now)));
                }
            }
            Note::OtherReinforcer => {
                self.own.clear();
                at.pass_on(note);
            }
            Note::CancelSetUp(_) => {}
            note => at.pass_on(note),
        }
    }

    fn wake(&self, now: f64, inside: &Inside<'_>) -> Wake {
        let Some(anchor) = self.anchor else {
            return Wake::EVERY;
        };
        if self.spell.has(now - 4.0 * TIME_TOL) && self.spell.has(now) {
            let wake = inside.wake(usize::from(self.spell.in_probe));
            return Wake {
                time: wake.time.min(early(self.spell.change)),
                ..wake
            };
        }
        let in_probe = self.in_probe_window(anchor, now);
        if self.in_probe_window(anchor, now - 4.0 * TIME_TOL) != in_probe {
            // The component has just changed. The clock can stand a rounding
            // error earlier at the next step, where the other is in force.
            return Wake::EVERY;
        }
        let wake = inside.wake(usize::from(in_probe));
        Wake {
            time: wake.time.min(early(self.next_change(anchor, now))),
            ..wake
        }
    }

    fn takes(&self, inside: &Inside<'_>) -> Takes {
        inside.takes(0).and(inside.takes(1))
    }

    fn missed(&mut self, place: usize, missed: Missed) -> Option<Missed> {
        let anchor = self.anchor?;
        (usize::from(self.in_probe_window(anchor, missed.last)) == place).then_some(missed)
    }

    fn quiet(
        &self,
        now: f64,
        _operandum: Option<&str>,
        labels: &mut Labels,
    ) -> Option<(usize, f64)> {
        let in_probe = self.in_probe_window(self.anchor.unwrap_or(now), now);
        labels.add("in_probe", || MetaValue::Bool(in_probe));
        Some((usize::from(in_probe), now))
    }

    as_any!();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedules::{EXT, FR};
    use crate::types::ResponseEvent;

    fn ev(t: f64) -> ResponseEvent {
        ResponseEvent::new(t)
    }

    // --- Config --------------------------------------------------------

    #[test]
    fn rejects_non_positive_interval() {
        let err = Interpolate::new(
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(2).unwrap()),
            0.0,
            1.0,
            None,
        )
        .unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn rejects_non_positive_probe_duration() {
        let err = Interpolate::new(
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(2).unwrap()),
            10.0,
            0.0,
            None,
        )
        .unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn rejects_probe_duration_geq_interval() {
        let err = Interpolate::new(
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(2).unwrap()),
            5.0,
            5.0,
            None,
        )
        .unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn rejects_negative_first_probe_at() {
        let err = Interpolate::new(
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(2).unwrap()),
            10.0,
            1.0,
            Some(-1.0),
        )
        .unwrap_err();
        assert!(matches!(err, ContingencyError::Config(_)));
    }

    #[test]
    fn default_first_probe_at_equals_interval() {
        let sch = Interpolate::new(
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(2).unwrap()),
            10.0,
            1.0,
            None,
        )
        .unwrap();
        assert!((sch.first_probe_at() - 10.0).abs() < 1e-9);
    }

    // --- Step ---------------------------------------------------------

    #[test]
    fn starts_outside_probe() {
        let mut sch = Interpolate::new(
            Box::new(FR::new(1).unwrap()),
            Box::new(EXT::new()),
            10.0,
            2.0,
            Some(5.0),
        )
        .unwrap();
        let out = sch.step(0.0, Some(&ev(0.0))).unwrap();
        assert_eq!(out.meta.get("in_probe"), Some(&MetaValue::Bool(false)));
        assert!(out.reinforced);
    }

    #[test]
    fn enters_probe_window_at_first_probe_at() {
        let mut sch = Interpolate::new(
            Box::new(EXT::new()),
            Box::new(FR::new(1).unwrap()),
            10.0,
            2.0,
            Some(5.0),
        )
        .unwrap();
        sch.step(0.0, None).unwrap();
        let out = sch.step(5.0, Some(&ev(5.0))).unwrap();
        assert_eq!(out.meta.get("in_probe"), Some(&MetaValue::Bool(true)));
        assert!(out.reinforced);
    }

    #[test]
    fn exits_probe_window_after_probe_duration() {
        let mut sch = Interpolate::new(
            Box::new(EXT::new()),
            Box::new(FR::new(1).unwrap()),
            10.0,
            2.0,
            Some(5.0),
        )
        .unwrap();
        sch.step(0.0, None).unwrap();
        let out = sch.step(5.0, Some(&ev(5.0))).unwrap();
        assert_eq!(out.meta.get("in_probe"), Some(&MetaValue::Bool(true)));
        let out = sch.step(7.5, Some(&ev(7.5))).unwrap();
        assert_eq!(out.meta.get("in_probe"), Some(&MetaValue::Bool(false)));
        assert!(!out.reinforced);
    }

    #[test]
    fn probe_window_repeats_every_interval() {
        let mut sch = Interpolate::new(
            Box::new(EXT::new()),
            Box::new(FR::new(1).unwrap()),
            10.0,
            2.0,
            Some(5.0),
        )
        .unwrap();
        sch.step(0.0, None).unwrap();
        assert_eq!(
            sch.step(5.0, Some(&ev(5.0))).unwrap().meta.get("in_probe"),
            Some(&MetaValue::Bool(true))
        );
        assert_eq!(
            sch.step(8.0, Some(&ev(8.0))).unwrap().meta.get("in_probe"),
            Some(&MetaValue::Bool(false))
        );
        assert_eq!(
            sch.step(15.0, Some(&ev(15.0)))
                .unwrap()
                .meta
                .get("in_probe"),
            Some(&MetaValue::Bool(true))
        );
        assert_eq!(
            sch.step(16.5, Some(&ev(16.5)))
                .unwrap()
                .meta
                .get("in_probe"),
            Some(&MetaValue::Bool(true))
        );
        assert_eq!(
            sch.step(18.0, Some(&ev(18.0)))
                .unwrap()
                .meta
                .get("in_probe"),
            Some(&MetaValue::Bool(false))
        );
    }

    #[test]
    fn base_state_persists_across_probe() {
        let mut sch = Interpolate::new(
            Box::new(FR::new(3).unwrap()),
            Box::new(EXT::new()),
            10.0,
            2.0,
            Some(5.0),
        )
        .unwrap();
        sch.step(0.0, Some(&ev(0.0))).unwrap();
        sch.step(1.0, Some(&ev(1.0))).unwrap();
        // During probe (EXT), not reinforced.
        let out = sch.step(5.0, Some(&ev(5.0))).unwrap();
        assert_eq!(out.meta.get("in_probe"), Some(&MetaValue::Bool(true)));
        assert!(!out.reinforced);
        // After probe, the post-probe response completes FR(3).
        let out = sch.step(8.0, Some(&ev(8.0))).unwrap();
        assert_eq!(out.meta.get("in_probe"), Some(&MetaValue::Bool(false)));
        assert!(out.reinforced);
    }

    #[test]
    fn reset_clears_anchor_and_components() {
        let mut sch = Interpolate::new(
            Box::new(FR::new(1).unwrap()),
            Box::new(EXT::new()),
            10.0,
            2.0,
            Some(5.0),
        )
        .unwrap();
        sch.step(0.0, Some(&ev(0.0))).unwrap();
        sch.reset();
        let out = sch.step(0.0, Some(&ev(0.0))).unwrap();
        assert_eq!(out.meta.get("in_probe"), Some(&MetaValue::Bool(false)));
        assert!(out.reinforced);
    }

    #[test]
    fn non_monotonic_time_raises() {
        let mut sch = Interpolate::new(
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(2).unwrap()),
            10.0,
            1.0,
            None,
        )
        .unwrap();
        sch.step(1.0, Some(&ev(1.0))).unwrap();
        let err = sch.step(0.5, Some(&ev(0.5))).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    #[test]
    fn event_time_mismatch_raises() {
        let mut sch = Interpolate::new(
            Box::new(FR::new(1).unwrap()),
            Box::new(FR::new(2).unwrap()),
            10.0,
            1.0,
            None,
        )
        .unwrap();
        let bad = ResponseEvent::new(0.9);
        let err = sch.step(1.0, Some(&bad)).unwrap_err();
        assert!(matches!(err, ContingencyError::State(_)));
    }

    #[test]
    fn first_probe_at_zero_means_probe_active_from_start() {
        let mut sch = Interpolate::new(
            Box::new(EXT::new()),
            Box::new(FR::new(1).unwrap()),
            10.0,
            2.0,
            Some(0.0),
        )
        .unwrap();
        let out = sch.step(0.0, Some(&ev(0.0))).unwrap();
        assert_eq!(out.meta.get("in_probe"), Some(&MetaValue::Bool(true)));
        assert!(out.reinforced);
    }

    #[test]
    fn probe_window_boundary_half_open() {
        let mut sch = Interpolate::new(
            Box::new(EXT::new()),
            Box::new(FR::new(1).unwrap()),
            10.0,
            2.0,
            Some(5.0),
        )
        .unwrap();
        sch.step(0.0, None).unwrap();
        let out = sch.step(7.0, Some(&ev(7.0))).unwrap();
        assert_eq!(out.meta.get("in_probe"), Some(&MetaValue::Bool(false)));
    }

    #[test]
    fn meta_passthrough_from_inner_schedule() {
        let mut sch = Interpolate::new(
            Box::new(FR::new(1).unwrap()),
            Box::new(EXT::new()),
            10.0,
            2.0,
            Some(5.0),
        )
        .unwrap();
        let out = sch.step(0.0, Some(&ev(0.0))).unwrap();
        assert!(out.meta.contains_key("in_probe"));
    }
}
