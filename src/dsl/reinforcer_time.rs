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
use std::rc::Rc;

use contingency_dsl::ast::{
    Annotation, AnnotationValue, AversiveKind, CombinatorParamValue, Compound, JsonValue,
    ModifierKind, ScheduleExpr, SecondOrderSlot, SpecialKind,
};
use contingency_dsl::enums::{Combinator, Distribution, Domain};

use super::{
    config, entries, expr_from_json, field, object, unrepresentable, visit, Call, Result,
    Trampoline,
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
    /// The nearest reinforcers around what is being translated, the
    /// innermost last.
    path: RefCell<Vec<Nearest>>,
    /// Whether a `Mult` or `Mix` stops the whole expression.
    stopped: Cell<bool>,
    /// Whether a `@reinforcer` of the program asks anything of the clock.
    asked: bool,
}

/// The `@reinforcer`s written on the nearest expression that has any.
type Nearest = Rc<[Annotation]>;

/// The nearest with `annotations` inside `around`.
fn inside(around: &Nearest, annotations: &[Annotation]) -> Nearest {
    let found: Vec<Annotation> = annotations
        .iter()
        .filter(|a| is_reinforcer(a))
        .cloned()
        .collect();
    if found.is_empty() {
        Rc::clone(around)
    } else {
        found.into()
    }
}

impl Clocks {
    /// For the translation of `root`, the whole schedule of a program.
    ///
    /// # Errors
    ///
    /// For what the schedules cannot do.
    pub(super) fn new(program: &[Annotation], root: &ScheduleExpr) -> Result<Self> {
        let mut asked = program.iter().any(asks);
        any_annotation(root, &mut |a| asked |= asks(a))?;
        let nothing: Nearest = Rc::new([]);
        let around = inside(&nothing, program);
        if asked {
            let calls = Trampoline::default();
            let around = Rc::clone(&around);
            calls.run(check(calls.clone(), root.clone(), around, false))?;
        }
        Ok(Self {
            path: RefCell::new(vec![around]),
            stopped: Cell::new(false),
            asked,
        })
    }

    fn nearest(&self) -> Nearest {
        let path = self.path.borrow();
        path.last().map_or_else(|| Rc::new([]), Rc::clone)
    }

    /// What is translated until [`Clocks::leave`] stands inside
    /// `annotations`.
    pub(super) fn enter(&self, annotations: &[Annotation]) {
        let nearest = inside(&self.nearest(), annotations);
        self.path.borrow_mut().push(nearest);
    }

    pub(super) fn leave(&self) {
        self.path.borrow_mut().pop();
    }

    /// The components of a `Mult` or `Mix` are translated next. Gives how
    /// long it stops after a reinforcer of each component, if it does, and
    /// what to pass to [`Clocks::set_stopped`] after them.
    pub(super) fn stop(&self, alternation: &Compound) -> Result<(bool, Option<Vec<Time>>)> {
        let outer = self.stopped.get();
        let mut durations = None;
        if self.asked && !outer {
            let clocks = component_clocks(alternation, &self.nearest())?;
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
        Ok((outer, durations))
    }

    pub(super) fn is_stopped(&self) -> bool {
        self.stopped.get()
    }

    pub(super) fn set_stopped(&self, stopped: bool) {
        self.stopped.set(stopped);
    }

    /// What the interval or time schedule being translated is told of its
    /// clock.
    pub(super) fn clock(&self) -> Result<Clock> {
        if !self.asked {
            return Ok(Clock::default());
        }
        let clock = clock(&self.nearest())?;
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
    let mut at = expr;
    while let ScheduleExpr::Annotated(a) = at {
        at = &a.expr;
    }
    at
}

/// The nearest `@reinforcer`s of what is inside the annotations of `expr`.
fn inside_of(around: &Nearest, expr: &ScheduleExpr) -> Nearest {
    let mut out = Rc::clone(around);
    let mut at = expr;
    while let ScheduleExpr::Annotated(a) = at {
        out = inside(&out, &a.annotations);
        at = &a.expr;
    }
    out
}

/// Call `f` with every annotation on and inside `expr`.
pub(super) fn any_annotation(expr: &ScheduleExpr, f: &mut dyn FnMut(&Annotation)) -> Result<()> {
    visit(expr, &mut |e| {
        if let ScheduleExpr::Annotated(a) = e {
            a.annotations.iter().for_each(&mut *f);
        }
    })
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

/// The one of `nearest`, when it says anything of the clock.
fn only(nearest: &Nearest) -> Result<Option<&Annotation>> {
    if nearest.len() > 1 {
        return Err(unrepresentable(
            "clock_resume with more than one @reinforcer: which one a schedule delivers is not \
             known",
        ));
    }
    Ok(nearest
        .first()
        .filter(|a| param(a, "clock_resume").is_some()))
}

/// What the nearest `@reinforcer` asks of the clock.
fn clock(around: &Nearest) -> Result<Clock> {
    let Some(annotation) = only(around)? else {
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
fn component_clocks(alternation: &Compound, around: &Nearest) -> Result<Vec<Clock>> {
    alternation
        .components
        .iter()
        .map(|component| {
            let around = inside_of(around, component);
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
            if is_extinction(component) && only(&around)?.is_none() {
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

fn said(around: &Nearest) -> Result<Said> {
    Ok(vec![match only(around)? {
        None => None,
        Some(_) => Some(clock(around)?),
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
async fn check(
    calls: Trampoline,
    expr: ScheduleExpr,
    around: Nearest,
    stopped: bool,
) -> Result<(Said, bool)> {
    let around = &inside_of(&around, &expr);
    let parts = Parts {
        calls,
        around: Rc::clone(around),
        stopped,
    };
    let timed = |what: &str| {
        let said = said(around)?;
        refuse(what, &said, stopped)?;
        Ok((said, true))
    };
    match bare(&expr) {
        ScheduleExpr::Special(s) if s.kind == SpecialKind::Ext => Ok((Said::new(), false)),
        ScheduleExpr::Special(_) => Ok((said(around)?, false)),
        ScheduleExpr::Atomic(a) => match (a.schedule_type.distribution, a.schedule_type.domain) {
            (_, Domain::Ratio) => Ok((said(around)?, false)),
            (Distribution::Random, Domain::Interval) => timed("RI"),
            _ => Ok((said(around)?, true)),
        },
        ScheduleExpr::Compound(c) => match c.combinator {
            Combinator::Mult | Combinator::Mix if !stopped => {
                let clocks = component_clocks(c, around)?;
                parts.each(&c.components, clocks.iter().any(stops)).await?;
                let mut all = Said::new();
                join(&mut all, clocks.into_iter().map(Some).collect());
                Ok((all, true))
            }
            Combinator::Conc => {
                parts.punishers(&punishers(c)?).await?;
                parts.each(&c.components, stopped).await
            }
            Combinator::Overlay => {
                let (base, punisher) = c.components.split_at(c.components.len().min(1));
                parts.punishers(punisher).await?;
                parts.agree(base).await
            }
            Combinator::Interpolate | Combinator::Interp => {
                let out = parts.agree(&c.components).await?;
                refuse("Interpolate", &out.0, stopped)?;
                Ok(out)
            }
            _ => parts.agree(&c.components).await,
        },
        ScheduleExpr::LimitedHold(w) => parts.one(&w.inner).await,
        ScheduleExpr::ResponseCostWrapped(w) => parts.one(&w.inner).await,
        ScheduleExpr::TimeoutWrapped(w) => {
            let out = parts.one(&w.inner).await?;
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
            parts.agree(&slots).await
        }
        ScheduleExpr::Modifier(m) => match (m.kind, &m.inner) {
            (ModifierKind::Repeat, Some(inner)) => parts.one(inner).await,
            (ModifierKind::Pr | ModifierKind::Lag, _) => Ok((said(around)?, false)),
            (kind, _) => timed(kind.as_str()),
        },
        ScheduleExpr::AdjustingSchedule(a) if a.adj_target == "ratio" => Ok((said(around)?, false)),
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

/// Checks what is inside a schedule.
struct Parts {
    calls: Trampoline,
    around: Nearest,
    stopped: bool,
}

impl Parts {
    async fn check(&self, part: &ScheduleExpr, stopped: bool) -> Result<(Said, bool)> {
        let around = Rc::clone(&self.around);
        let call: Call<_> = Box::pin(check(self.calls.clone(), part.clone(), around, stopped));
        self.calls.enter(call).await
    }

    async fn each(&self, parts: &[ScheduleExpr], stopped: bool) -> Result<(Said, bool)> {
        let (mut all, mut timed) = (Said::new(), false);
        for part in parts {
            let (said, keeps_time) = self.check(part, stopped).await?;
            join(&mut all, said);
            timed |= keeps_time;
        }
        Ok((all, timed))
    }

    /// The parts of a schedule that delivers one reinforcer.
    async fn agree(&self, parts: &[ScheduleExpr]) -> Result<(Said, bool)> {
        let (all, timed) = self.each(parts, self.stopped).await?;
        if timed && !self.stopped && all.len() > 1 {
            return Err(unrepresentable(
                "@reinforcer(clock_resume=) that differs between the parts of a schedule with one \
                 reinforcer: write it on the whole",
            ));
        }
        Ok((all, timed))
    }

    async fn one(&self, inner: &ScheduleExpr) -> Result<(Said, bool)> {
        self.agree(std::slice::from_ref(inner)).await
    }

    /// The clock of a punisher runs on during a reinforcer.
    async fn punishers(&self, punishers: &[ScheduleExpr]) -> Result<()> {
        for punisher in punishers {
            let (said, timed) = self.check(punisher, false).await?;
            if timed {
                refuse("a baseline whose punisher keeps time", &said, self.stopped)?;
            }
        }
        Ok(())
    }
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
