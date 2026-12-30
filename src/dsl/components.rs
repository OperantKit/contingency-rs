//! `@components`: how `Mult` or `Mix` presents its components.
//!
//! The expression says which schedules alternate and leaves open when they
//! change. The annotation says that, and its parameters go to
//! [`Multiple`](crate::schedules::Multiple) and
//! [`Mixed`](crate::schedules::Mixed).

use std::cell::{Cell, RefCell};

use contingency_dsl::ast::{
    Annotation, AnnotationValue, Compound, JsonValue, ScheduleExpr, SpecialKind,
};
use contingency_dsl::enums::Combinator;

use super::{config, map_children, unrepresentable, Result};

/// A time as written: the value and its unit.
pub(super) type Time = (f64, Option<String>);

/// What the annotation asks of one `Mult` or `Mix`.
pub(super) struct Presentation {
    pub(super) duration: Option<Time>,
    pub(super) random: bool,
    pub(super) max_in_a_row: Option<u32>,
    pub(super) per_session: Option<u32>,
    /// `at_end="finish"`.
    pub(super) finish: bool,
    /// `unobtained="cancel"`.
    pub(super) cancel: bool,
    /// Time left out after a reinforcer of each component.
    pub(super) reinforcers: Option<Vec<Time>>,
}

/// The `@components` of a program on its way to its `Mult` or `Mix`.
pub(super) struct Components<'a> {
    program: &'a [Annotation],
    root: &'a ScheduleExpr,
    /// No `@components` read yet.
    first: Cell<bool>,
    /// Read, and not yet taken by its `Mult` or `Mix`.
    pending: RefCell<Option<Presentation>>,
}

impl<'a> Components<'a> {
    pub(super) fn new(program: &'a [Annotation], root: &'a ScheduleExpr) -> Self {
        Self {
            program,
            root,
            first: Cell::new(true),
            pending: RefCell::new(None),
        }
    }

    /// Read the `@components` among the `annotations` of `expr`.
    ///
    /// It applies to `expr` when that is a `Mult` or `Mix`, and otherwise to
    /// the only one inside it.
    pub(super) fn annotate(&self, annotations: &[Annotation], expr: &ScheduleExpr) -> Result<()> {
        let mut found = annotations.iter().filter(|a| a.keyword == "components");
        let Some(annotation) = found.next() else {
            return Ok(());
        };
        if found.next().is_some() || self.pending.borrow().is_some() {
            return Err(config(
                "@components: more than one for the same Mult or Mix",
            ));
        }
        let mut presentation = read(annotation, self.program)?;
        let target = bare(expr);
        if alternation(target).is_none() {
            match count_alternations(target)? {
                0 => return Err(config("@components applies to Mult and Mix")),
                1 => {}
                n => {
                    return Err(unrepresentable(format!(
                        "@components: there are {n} Mult or Mix here; write it on the one it is for"
                    )))
                }
            }
        }
        // The presentations of a session are counted once, so nothing may
        // restart or leave the schedule that counts them.
        if presentation.per_session.is_some() && !self.is_whole(target) {
            return Err(unrepresentable(
                "@components per_session on a Mult or Mix that is not the whole schedule",
            ));
        }
        if presentation.finish {
            self.check_finish()?;
        }
        if self.first.replace(false) {
            presentation.reinforcers = self.reinforcers(target)?;
        }
        *self.pending.borrow_mut() = Some(presentation);
        Ok(())
    }

    fn is_whole(&self, target: &ScheduleExpr) -> bool {
        std::ptr::eq(target, bare(self.root))
    }

    /// `at_end="finish"` keeps a component until its reinforcer is over. The
    /// schedules know how long that is only when it stops their clocks.
    fn check_finish(&self) -> Result<()> {
        let runs_on =
            |a: &Annotation| is_reinforcer(a) && param(a, "duration").is_some() && !stops_clock(a);
        let mut found = self.program.iter().any(runs_on);
        any_annotation(self.root, &mut |a| found |= runs_on(a))?;
        if found {
            return Err(unrepresentable(
                "@components at_end=\"finish\" with a @reinforcer(duration=) that does not stop the \
                 clock: write clock_resume=\"post_consumption\"",
            ));
        }
        Ok(())
    }

    /// The settings for the `Mult` or `Mix` being translated.
    pub(super) fn take(&self) -> Option<Presentation> {
        self.pending.borrow_mut().take()
    }

    /// How long the clocks stop after a reinforcer of each component of
    /// `target`: the duration of its `@reinforcer` with
    /// `clock_resume="post_consumption"`.
    ///
    /// The clocks stop at the reinforcers that the `Mult` or `Mix` delivers,
    /// so it must be the whole schedule: inside another one, a completion may
    /// deliver nothing (a link of a chain), or a reinforcer may come from
    /// elsewhere (`Conc`).
    fn reinforcers(&self, target: &ScheduleExpr) -> Result<Option<Vec<Time>>> {
        let mut stops = self.program.iter().any(stops_clock);
        any_annotation(self.root, &mut |a| stops |= stops_clock(a))?;
        if !stops {
            return Ok(None);
        }
        let Some(compound) = alternation(target).filter(|_| self.is_whole(target)) else {
            return Err(unrepresentable(
                "@reinforcer(clock_resume=\"post_consumption\") with @components on a Mult or Mix \
                 that is not the whole schedule",
            ));
        };
        let mut outer = vec![self.program];
        outer.extend(levels(self.root));
        let durations = compound
            .components
            .iter()
            .map(|component| {
                let mut path = outer.clone();
                path.extend(levels(component));
                let component = bare(component);
                any_deeper_reinforcer(component)?;
                let extinction =
                    matches!(component, ScheduleExpr::Special(s) if s.kind == SpecialKind::Ext);
                left_out(&path, extinction)
            })
            .collect::<Result<Vec<Time>>>()?;
        Ok(durations.iter().any(|d| d.0 != 0.0).then_some(durations))
    }
}

/// `expr` without the annotations around it.
fn bare(expr: &ScheduleExpr) -> &ScheduleExpr {
    match expr {
        ScheduleExpr::Annotated(a) => bare(&a.expr),
        other => other,
    }
}

/// The annotations around `expr`, the outermost first.
fn levels(expr: &ScheduleExpr) -> Vec<&[Annotation]> {
    let mut out = Vec::new();
    let mut at = expr;
    while let ScheduleExpr::Annotated(a) = at {
        out.push(a.annotations.as_slice());
        at = &a.expr;
    }
    out
}

fn alternation(expr: &ScheduleExpr) -> Option<&Compound> {
    match expr {
        ScheduleExpr::Compound(c) if matches!(c.combinator, Combinator::Mult | Combinator::Mix) => {
            Some(c)
        }
        _ => None,
    }
}

fn count_alternations(expr: &ScheduleExpr) -> Result<usize> {
    let mut n = usize::from(alternation(expr).is_some());
    map_children(expr.clone(), &mut |child| {
        n += count_alternations(&child)?;
        Ok(child)
    })?;
    Ok(n)
}

/// Call `f` with every annotation on and inside `expr`.
fn any_annotation(expr: &ScheduleExpr, f: &mut dyn FnMut(&Annotation)) -> Result<()> {
    if let ScheduleExpr::Annotated(a) = expr {
        a.annotations.iter().for_each(&mut *f);
    }
    map_children(expr.clone(), &mut |child| {
        any_annotation(&child, f)?;
        Ok(child)
    })?;
    Ok(())
}

fn param<'a>(annotation: &'a Annotation, key: &str) -> Option<&'a AnnotationValue> {
    annotation.params.as_ref()?.get(key)
}

/// `@punisher` is an alias of `@reinforcer` that keeps its name in `label`.
fn is_reinforcer(annotation: &Annotation) -> bool {
    annotation.keyword == "reinforcer" && annotation.label.as_deref() != Some("punisher")
}

fn stops_clock(annotation: &Annotation) -> bool {
    is_reinforcer(annotation)
        && matches!(param(annotation, "clock_resume"), Some(AnnotationValue::Str(s)) if s == "post_consumption")
}

/// Reject a `@reinforcer` inside a component that says how long it lasts:
/// the clocks stop for one duration per component.
fn any_deeper_reinforcer(component: &ScheduleExpr) -> Result<()> {
    let mut found = false;
    any_annotation(component, &mut |a| {
        found |= is_reinforcer(a)
            && (param(a, "clock_resume").is_some() || param(a, "duration").is_some());
    })?;
    if found {
        return Err(unrepresentable(
            "@reinforcer with a duration or clock_resume inside a component of a Mult or Mix with \
             @components: write it on the component",
        ));
    }
    Ok(())
}

/// The time to leave out after a reinforcer, from the nearest `@reinforcer`
/// of `path` (the outermost first).
fn left_out(path: &[&[Annotation]], extinction: bool) -> Result<Time> {
    let mut nearest = path
        .iter()
        .rev()
        .map(|level| {
            level
                .iter()
                .filter(|a| is_reinforcer(a))
                .collect::<Vec<_>>()
        })
        .filter(|level| !level.is_empty());
    let level = nearest.next().unwrap_or_default();
    let one =
        match level.as_slice() {
            [one] => Some(*one),
            [] => None,
            _ => return Err(unrepresentable(
                "clock_resume=\"post_consumption\" with more than one @reinforcer: which one a \
                 component delivers is not known",
            )),
        };
    match one.and_then(|a| Some((a, param(a, "clock_resume")?))) {
        Some((a, _)) if stops_clock(a) => match param(a, "duration") {
            None => Err(config(
                "@reinforcer(clock_resume=\"post_consumption\") needs duration, the time to leave out",
            )),
            // The duration of a reinforcer without a unit is in seconds.
            Some(value) => match time(value) {
                Some((t, unit)) if t >= 0.0 => Ok((t, unit.or_else(|| Some("s".to_string())))),
                _ => Err(config(format!(
                    "@reinforcer duration must be a time >= 0, got {value:?}"
                ))),
            },
        },
        Some((_, AnnotationValue::Str(s))) if s == "delivery" || s == "availability" => {
            Ok((0.0, None))
        }
        Some((_, other)) => Err(config(format!(
            "@reinforcer clock_resume must be \"delivery\", \"availability\" or \
             \"post_consumption\", got {other:?}"
        ))),
        // Extinction delivers nothing.
        None if extinction => Ok((0.0, None)),
        None => Err(config(
            "clock_resume=\"post_consumption\" on the reinforcer of some components only: write \
             clock_resume for each",
        )),
    }
}

/// A number, with its time unit if it has one.
fn time(value: &AnnotationValue) -> Option<Time> {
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

const PARAMETERS: [&str; 6] = [
    "duration",
    "order",
    "max_in_a_row",
    "per_session",
    "at_end",
    "unobtained",
];

fn read(annotation: &Annotation, program: &[Annotation]) -> Result<Presentation> {
    let empty = Default::default();
    let params = annotation.params.as_ref().unwrap_or(&empty);
    if params.is_empty() {
        return Err(config("@components needs at least one parameter"));
    }
    let refused: Vec<&str> = params
        .keys()
        .map(String::as_str)
        .filter(|key| !PARAMETERS.contains(key))
        .collect();
    if !refused.is_empty() {
        return Err(unrepresentable(format!(
            "@components parameter(s) {refused:?}: the schedule has no such setting"
        )));
    }
    let duration = match params.get("duration") {
        None => None,
        Some(value) => match time(value) {
            Some((t, unit)) if t > 0.0 => {
                if unit.is_none() {
                    check_clock(program)?;
                }
                Some((t, unit))
            }
            _ => {
                return Err(config(format!(
                    "@components duration must be a time > 0, got {value:?}"
                )))
            }
        },
    };
    let random = is_second(annotation, "order", ["fixed", "random"])?;
    let max_in_a_row = count(annotation, "max_in_a_row")?;
    if max_in_a_row.is_some() && !random {
        return Err(config("@components max_in_a_row needs order=\"random\""));
    }
    Ok(Presentation {
        duration,
        random,
        max_in_a_row,
        per_session: count(annotation, "per_session")?,
        finish: is_second(annotation, "at_end", ["cut", "finish"])?,
        cancel: is_second(annotation, "unobtained", ["keep", "cancel"])?,
        reinforcers: None,
    })
}

/// Whether `key` names the second of two `choices`. The first is what the
/// schedules do when it is left out.
fn is_second(annotation: &Annotation, key: &str, choices: [&str; 2]) -> Result<bool> {
    match param(annotation, key) {
        None => Ok(false),
        Some(AnnotationValue::Str(s)) if choices.contains(&s.as_str()) => Ok(s == choices[1]),
        Some(other) => Err(config(format!(
            "@components {key} must be {:?} or {:?}, got {other:?}",
            choices[1], choices[0]
        ))),
    }
}

/// An integer parameter of at least 1.
fn count(annotation: &Annotation, key: &str) -> Result<Option<u32>> {
    let Some(value) = param(annotation, key) else {
        return Ok(None);
    };
    let n = match value {
        AnnotationValue::Int(i) | AnnotationValue::Json(JsonValue::Int(i)) => {
            u32::try_from(*i).ok().filter(|n| *n >= 1)
        }
        // `2.0` is 2.
        AnnotationValue::Float(x) | AnnotationValue::Json(JsonValue::Float(x)) => {
            (x.fract() == 0.0 && *x >= 1.0 && *x <= f64::from(u32::MAX)).then_some(*x as u32)
        }
        _ => None,
    };
    n.map(Some).ok_or_else(|| {
        config(format!(
            "@components {key} must be an integer >= 1, got {value:?}"
        ))
    })
}

/// A duration without a unit is in the unit of `@clock`, which this
/// translation does not apply to the schedules. In seconds the two agree.
fn check_clock(program: &[Annotation]) -> Result<()> {
    let other = program.iter().any(|a| {
        a.keyword == "clock"
            && !matches!(param(a, "unit"), Some(AnnotationValue::Str(unit)) if unit == "s")
    });
    if other {
        return Err(unrepresentable(
            "@components duration without a unit under a @clock that is not in seconds: write the \
             unit",
        ));
    }
    Ok(())
}
