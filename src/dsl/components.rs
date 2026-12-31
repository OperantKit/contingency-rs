//! `@components`: how `Mult` or `Mix` presents its components.
//!
//! The expression says which schedules alternate and leaves open when they
//! change. The annotation says that, and its parameters go to
//! [`Multiple`](crate::schedules::Multiple) and
//! [`Mixed`](crate::schedules::Mixed).
//!
//! The time of the reinforcers is left out of the components by
//! [`reinforcer_time`](super::reinforcer_time).

use std::cell::RefCell;

use contingency_dsl::ast::{Annotation, AnnotationValue, Compound, JsonValue, ScheduleExpr};
use contingency_dsl::enums::Combinator;

use super::reinforcer_time::{any_annotation, bare, is_reinforcer, param, stops_clock, time, Time};
use super::{config, unrepresentable, visit, Result};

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
}

/// The `@components` of a program on its way to its `Mult` or `Mix`.
pub(super) struct Components {
    program: Vec<Annotation>,
    /// The whole schedule. The expressions being translated share its nodes.
    root: ScheduleExpr,
    /// Read, and not yet taken by its `Mult` or `Mix`.
    pending: RefCell<Option<Presentation>>,
}

impl Components {
    pub(super) fn new(program: &[Annotation], root: &ScheduleExpr) -> Self {
        Self {
            program: program.to_vec(),
            root: root.clone(),
            pending: RefCell::new(None),
        }
    }

    /// [`Components::annotate`] for the annotations of the program.
    pub(super) fn annotate_program(&self) -> Result<()> {
        self.annotate(&self.program, &self.root)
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
        let presentation = read(annotation, &self.program)?;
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
        *self.pending.borrow_mut() = Some(presentation);
        Ok(())
    }

    fn is_whole(&self, target: &ScheduleExpr) -> bool {
        std::ptr::eq(target, bare(&self.root))
    }

    /// `at_end="finish"` keeps a component until its reinforcer is over. The
    /// schedules know how long that is only when it stops their clocks.
    fn check_finish(&self) -> Result<()> {
        let runs_on =
            |a: &Annotation| is_reinforcer(a) && param(a, "duration").is_some() && !stops_clock(a);
        let mut found = self.program.iter().any(runs_on);
        any_annotation(&self.root, &mut |a| found |= runs_on(a))?;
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
    let mut n = 0;
    visit(expr, &mut |e| n += usize::from(alternation(e).is_some()))?;
    Ok(n)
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
