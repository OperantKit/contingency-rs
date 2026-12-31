//! `@reinforcer(duration=, clock_resume=)`: when the clock of a schedule runs
//! again after a reinforcer.
//!
//! * `"post_consumption"`: when the reinforcer is over. Its duration is left
//!   out of the schedule: `reinforcer_duration` of the interval and time
//!   schedules, or of the outermost `Mult` / `Mix`, which stops its whole
//!   components.
//! * `"availability"`: when the reinforcer became available, so each interval
//!   is timed from the end of the preceding one (Cumming & Schoenfeld, 1958):
//!   `timing="by_the_clock"`.
//! * `"delivery"`: when the reinforcer is delivered. The schedules do this
//!   without a setting.
//!
//! The nearest `@reinforcer` decides. In `Conc` the reinforcers of a component
//! stop only its own clock; in any other compound a reinforcer is the
//! compound's, so its parts must agree on it.
//!
//! # References
//!
//! Cumming, W. W., & Schoenfeld, W. N. (1958). Behavior under extended
//! exposure to a high-value fixed interval reinforcement schedule. *Journal of
//! the Experimental Analysis of Behavior*, 1(3), 245-263.
//! <https://doi.org/10.1901/jeab.1958.1-245>

use std::cell::{Cell, RefCell};

use contingency_dsl::ast::{
    Annotation, AnnotationValue, AversiveKind, CombinatorParamValue, Compound, JsonValue,
    ModifierKind, ScheduleExpr, SecondOrderSlot, SpecialKind,
};
use contingency_dsl::enums::{Combinator, Distribution, Domain};

use super::{
    config, entries, expr_from_json, field, map_children, object, unrepresentable, Result,
};

/// A time as written: the value and its unit.
pub(super) type Time = (f64, Option<String>);

/// What a `@reinforcer` asks of the clock.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Clock {
    /// `clock_resume="availability"`.
    pub(super) by_the_clock: bool,
    /// The time to leave out; 0 for none.
    pub(super) duration: Time,
}

impl Clock {
    fn asks(&self) -> bool {
        self.by_the_clock || self.leaves_out()
    }

    fn leaves_out(&self) -> bool {
        self.duration.0 != 0.0
    }
}

/// What is around the expression being translated.
pub(super) struct Clocks {
    /// The annotations, the outermost first.
    path: RefCell<Path>,
    /// Whether a `Mult` or `Mix` stops the whole expression.
    stopped: Cell<bool>,
    /// Whether a `@reinforcer` of the program asks anything of the clock.
    asked: bool,
}

type Path = Vec<Vec<Annotation>>;

impl Clocks {
    /// For the translation of `root`, the whole schedule of a program.
    ///
    /// # Errors
    ///
    /// For what the schedules cannot do.
    pub(super) fn new(program: &[Annotation], root: &ScheduleExpr) -> Result<Self> {
        let mut asked = program.iter().any(asks);
        any_annotation(root, &mut |a| asked |= asks(a))?;
        let path = vec![program.to_vec()];
        if asked {
            check(root, &path, false)?;
        }
        Ok(Self {
            path: RefCell::new(path),
            stopped: Cell::new(false),
            asked,
        })
    }

    /// Translate what the `annotations` are around.
    pub(super) fn under<T>(
        &self,
        annotations: &[Annotation],
        translate: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        self.path.borrow_mut().push(annotations.to_vec());
        let out = translate();
        self.path.borrow_mut().pop();
        out
    }

    /// Translate the components of a `Mult` or `Mix`. Gives how long it stops
    /// after a reinforcer of each component too, if it does.
    pub(super) fn stopped_by<T>(
        &self,
        alternation: &Compound,
        translate: impl FnOnce() -> Result<T>,
    ) -> Result<(T, Option<Vec<Time>>)> {
        let outer = self.stopped.get();
        let mut durations = None;
        if self.asked && !outer {
            let clocks = component_clocks(alternation, &self.path.borrow())?;
            if clocks.iter().any(stops) {
                durations = Some(
                    clocks
                        .into_iter()
                        .map(|c| if stops(&c) { c.duration } else { (0.0, None) })
                        .collect(),
                );
            }
        }
        self.stopped.set(outer || durations.is_some());
        let out = translate();
        self.stopped.set(outer);
        Ok((out?, durations))
    }

    /// What the interval or time schedule being translated is told of its
    /// clock.
    pub(super) fn clock(&self) -> Result<Clock> {
        if !self.asked {
            return Ok(Clock::default());
        }
        let clock = clock(&self.path.borrow())?;
        if self.stopped.get() && !clock.by_the_clock {
            return Ok(Clock::default());
        }
        Ok(clock)
    }
}

/// Whether a `Mult` or `Mix` stops for the reinforcers of a component.
fn stops(clock: &Clock) -> bool {
    !clock.by_the_clock && clock.leaves_out()
}

// -----------------------------------------------------------------------------
// The syntax tree
// -----------------------------------------------------------------------------

/// `expr` without the annotations around it.
pub(super) fn bare(expr: &ScheduleExpr) -> &ScheduleExpr {
    match expr {
        ScheduleExpr::Annotated(a) => bare(&a.expr),
        other => other,
    }
}

/// `path` and the annotations around `expr`.
fn path_to(path: &[Vec<Annotation>], expr: &ScheduleExpr) -> Path {
    let mut out = path.to_vec();
    let mut at = expr;
    while let ScheduleExpr::Annotated(a) = at {
        out.push(a.annotations.clone());
        at = &a.expr;
    }
    out
}

/// Call `f` with every annotation on and inside `expr`.
pub(super) fn any_annotation(expr: &ScheduleExpr, f: &mut dyn FnMut(&Annotation)) -> Result<()> {
    if let ScheduleExpr::Annotated(a) = expr {
        a.annotations.iter().for_each(&mut *f);
    }
    map_children(expr.clone(), &mut |child| {
        any_annotation(&child, f)?;
        Ok(child)
    })?;
    Ok(())
}

fn is_extinction(expr: &ScheduleExpr) -> bool {
    matches!(expr, ScheduleExpr::Special(s) if s.kind == SpecialKind::Ext)
}

// -----------------------------------------------------------------------------
// The annotation
// -----------------------------------------------------------------------------

pub(super) fn param<'a>(annotation: &'a Annotation, key: &str) -> Option<&'a AnnotationValue> {
    annotation.params.as_ref()?.get(key)
}

/// `@punisher` is an alias of `@reinforcer` that keeps its name in `label`.
pub(super) fn is_reinforcer(annotation: &Annotation) -> bool {
    annotation.keyword == "reinforcer" && annotation.label.as_deref() != Some("punisher")
}

fn resumes_at(annotation: &Annotation, when: &str) -> bool {
    is_reinforcer(annotation)
        && matches!(param(annotation, "clock_resume"), Some(AnnotationValue::Str(s)) if s == when)
}

pub(super) fn stops_clock(annotation: &Annotation) -> bool {
    resumes_at(annotation, "post_consumption")
}

fn asks(annotation: &Annotation) -> bool {
    stops_clock(annotation) || resumes_at(annotation, "availability")
}

/// A number, with its time unit if it has one.
pub(super) fn time(value: &AnnotationValue) -> Option<Time> {
    let number = |v: &JsonValue| match v {
        JsonValue::Int(i) => Some(*i as f64),
        JsonValue::Float(f) => Some(*f),
        _ => None,
    };
    match value {
        AnnotationValue::Int(i) => Some((*i as f64, None)),
        AnnotationValue::Float(f) => Some((*f, None)),
        AnnotationValue::Json(JsonValue::Object(map)) => match map.get("time_unit") {
            Some(JsonValue::String(unit)) => Some((number(map.get("value")?)?, Some(unit.clone()))),
            _ => None,
        },
        AnnotationValue::Json(v) => Some((number(v)?, None)),
        AnnotationValue::Str(_) => None,
    }
}

/// The nearest `@reinforcer` of `path` (the outermost first), when it says
/// anything of the clock.
fn nearest(path: &[Vec<Annotation>]) -> Result<Option<&Annotation>> {
    let level = path
        .iter()
        .rev()
        .map(|level| {
            level
                .iter()
                .filter(|a| is_reinforcer(a))
                .collect::<Vec<_>>()
        })
        .find(|level| !level.is_empty())
        .unwrap_or_default();
    if level.len() > 1 {
        return Err(unrepresentable(
            "clock_resume with more than one @reinforcer: which one a schedule delivers is not \
             known",
        ));
    }
    Ok(level
        .first()
        .copied()
        .filter(|a| param(a, "clock_resume").is_some()))
}

/// What the nearest `@reinforcer` of `path` asks of the clock.
fn clock(path: &[Vec<Annotation>]) -> Result<Clock> {
    let Some(annotation) = nearest(path)? else {
        return Err(config(
            "clock_resume on the reinforcer of some components only: write clock_resume for each",
        ));
    };
    if resumes_at(annotation, "delivery") {
        return Ok(Clock::default());
    }
    let by_the_clock = resumes_at(annotation, "availability");
    if !by_the_clock && !stops_clock(annotation) {
        return Err(config(format!(
            "@reinforcer clock_resume must be \"delivery\", \"availability\" or \
             \"post_consumption\", got {:?}",
            param(annotation, "clock_resume")
        )));
    }
    let duration =
        match param(annotation, "duration") {
            None if by_the_clock => (0.0, None),
            None => return Err(config(
                "@reinforcer(clock_resume=\"post_consumption\") needs duration, the time to leave \
                 out",
            )),
            Some(value) => match time(value) {
                Some((0.0, _)) => (0.0, None),
                // The duration of a reinforcer without a unit is in seconds.
                Some((t, unit)) if t > 0.0 => (t, unit.or_else(|| Some("s".to_string()))),
                _ => {
                    return Err(config(format!(
                        "@reinforcer duration must be a time >= 0, got {value:?}"
                    )))
                }
            },
        };
    Ok(Clock {
        by_the_clock,
        duration,
    })
}

/// What the `@reinforcer` of each component of a `Mult` or `Mix` asks.
fn component_clocks(alternation: &Compound, path: &[Vec<Annotation>]) -> Result<Vec<Clock>> {
    alternation
        .components
        .iter()
        .map(|component| {
            let around = path_to(path, component);
            let component = bare(component);
            let mut deeper = false;
            any_annotation(component, &mut |a| {
                deeper |= is_reinforcer(a)
                    && (param(a, "clock_resume").is_some() || param(a, "duration").is_some());
            })?;
            if deeper {
                return Err(unrepresentable(
                    "@reinforcer with a duration or clock_resume inside a component of a Mult or \
                     Mix: write it on the component",
                ));
            }
            // Extinction delivers nothing.
            if is_extinction(component) && nearest(&around)?.is_none() {
                return Ok(Clock::default());
            }
            clock(&around)
        })
        .collect()
}

// -----------------------------------------------------------------------------
// What the schedules cannot do
// -----------------------------------------------------------------------------

/// What the parts of a schedule say about their reinforcer: what the nearest
/// `@reinforcer` asks, or `None` when that says nothing of the clock.
type Said = Vec<Option<Clock>>;

fn said(path: &[Vec<Annotation>]) -> Result<Said> {
    Ok(vec![match nearest(path)? {
        None => None,
        Some(_) => Some(clock(path)?),
    }])
}

fn join(into: &mut Said, more: Said) {
    for one in more {
        if !into.contains(&one) {
            into.push(one);
        }
    }
}

/// Refuse `said` on `what`, whose clock has no such setting. A `Mult` or `Mix`
/// that stops for the reinforcer stops `what` too, but it does not change what
/// an interval is timed from.
fn refuse(what: &str, said: &Said, stopped: bool) -> Result<()> {
    if said
        .iter()
        .flatten()
        .any(|c| c.by_the_clock || (c.asks() && !stopped))
    {
        return Err(unrepresentable(format!(
            "@reinforcer(clock_resume=) on {what}: its clock has no such setting"
        )));
    }
    Ok(())
}

/// Refuse what the schedules cannot do in `expr`. Returns what its parts say
/// about their reinforcer, and whether one of them keeps time.
///
/// `stopped`: a `Mult` or `Mix` stops the whole of `expr`.
fn check(expr: &ScheduleExpr, path: &[Vec<Annotation>], stopped: bool) -> Result<(Said, bool)> {
    let path = &path_to(path, expr);
    // The parts of a schedule that delivers one reinforcer.
    let agree = |parts: &[ScheduleExpr]| -> Result<(Said, bool)> {
        let (all, timed) = check_each(parts, path, stopped)?;
        if timed && !stopped && all.len() > 1 {
            return Err(unrepresentable(
                "@reinforcer(clock_resume=) that differs between the parts of a schedule with one \
                 reinforcer: write it on the whole",
            ));
        }
        Ok((all, timed))
    };
    let one = |inner: &ScheduleExpr| agree(std::slice::from_ref(inner));
    let timed = |what: &str| {
        let said = said(path)?;
        refuse(what, &said, stopped)?;
        Ok((said, true))
    };
    match bare(expr) {
        ScheduleExpr::Special(s) if s.kind == SpecialKind::Ext => Ok((Said::new(), false)),
        ScheduleExpr::Special(_) => Ok((said(path)?, false)),
        ScheduleExpr::Atomic(a) => match (a.schedule_type.distribution, a.schedule_type.domain) {
            (_, Domain::Ratio) => Ok((said(path)?, false)),
            (Distribution::Random, Domain::Interval) => timed("RI"),
            _ => Ok((said(path)?, true)),
        },
        ScheduleExpr::Compound(c) => match c.combinator {
            Combinator::Mult | Combinator::Mix if !stopped => {
                let clocks = component_clocks(c, path)?;
                check_each(&c.components, path, clocks.iter().any(stops))?;
                let mut all = Said::new();
                join(&mut all, clocks.into_iter().map(Some).collect());
                Ok((all, true))
            }
            Combinator::Conc => {
                check_punishers(&punishers(c)?, path, stopped)?;
                check_each(&c.components, path, stopped)
            }
            Combinator::Overlay => {
                let (base, punisher) = c.components.split_at(c.components.len().min(1));
                check_punishers(punisher, path, stopped)?;
                agree(base)
            }
            Combinator::Interpolate | Combinator::Interp => {
                let out = agree(&c.components)?;
                refuse("Interpolate", &out.0, stopped)?;
                Ok(out)
            }
            _ => agree(&c.components),
        },
        ScheduleExpr::LimitedHold(w) => one(&w.inner),
        ScheduleExpr::ResponseCostWrapped(w) => one(&w.inner),
        ScheduleExpr::TimeoutWrapped(w) => {
            let out = one(&w.inner)?;
            refuse("a timeout", &out.0, stopped)?;
            Ok(out)
        }
        ScheduleExpr::SecondOrder(so) => {
            let slots: Vec<ScheduleExpr> = [&so.overall, &so.unit]
                .into_iter()
                .filter_map(|slot| match slot {
                    SecondOrderSlot::Atomic(a) => Some(ScheduleExpr::Atomic(a.clone())),
                    // Refused by the translation.
                    SecondOrderSlot::Ref(_) => None,
                })
                .collect();
            agree(&slots)
        }
        ScheduleExpr::Modifier(m) => match (m.kind, &m.inner) {
            (ModifierKind::Repeat, Some(inner)) => one(inner),
            (ModifierKind::Pr | ModifierKind::Lag, _) => Ok((said(path)?, false)),
            (kind, _) => timed(kind.as_str()),
        },
        ScheduleExpr::AdjustingSchedule(a) if a.adj_target == "ratio" => Ok((said(path)?, false)),
        ScheduleExpr::AdjustingSchedule(_) => timed("Adj"),
        ScheduleExpr::InterlockingSchedule(_) => timed("Interlock"),
        ScheduleExpr::AversiveSchedule(a) => timed(match a.kind {
            AversiveKind::Sidman => "Sidman",
            AversiveKind::DiscrimAv => "DiscrimAv",
            AversiveKind::Escape => "Escape",
        }),
        ScheduleExpr::TrialBased(t) => timed(t.trial_type.as_str()),
        // Refused by the translation.
        _ => Ok((Said::new(), false)),
    }
}

fn check_each(
    parts: &[ScheduleExpr],
    path: &[Vec<Annotation>],
    stopped: bool,
) -> Result<(Said, bool)> {
    let (mut all, mut timed) = (Said::new(), false);
    for part in parts {
        let (said, keeps_time) = check(part, path, stopped)?;
        join(&mut all, said);
        timed |= keeps_time;
    }
    Ok((all, timed))
}

/// The clock of a punisher runs on during a reinforcer.
fn check_punishers(
    punishers: &[ScheduleExpr],
    path: &[Vec<Annotation>],
    stopped: bool,
) -> Result<()> {
    for punisher in punishers {
        let (said, timed) = check(punisher, path, false)?;
        if timed {
            refuse("a baseline whose punisher keeps time", &said, stopped)?;
        }
    }
    Ok(())
}

/// The schedules of the `PUNISH` of a `Conc`.
fn punishers(c: &Compound) -> Result<Vec<ScheduleExpr>> {
    let Some(CombinatorParamValue::Punish(p)) = c.params.as_ref().and_then(|p| p.get("PUNISH"))
    else {
        return Ok(Vec::new());
    };
    let forms = object(&p.payload)?;
    let mut out = Vec::new();
    if let Some(schedule) = forms.get("changeover") {
        out.push(expr_from_json(schedule)?);
    }
    for form in ["directional", "component"] {
        for entry in entries(forms, form)? {
            out.push(expr_from_json(field(object(entry)?, "schedule")?)?);
        }
    }
    Ok(out)
}
