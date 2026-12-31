//! contingency-dsl → schedule spec → runtime [`Schedule`] (feature `dsl`).
//!
//! [`from_dsl_str`] parses a contingency-dsl program with the
//! [`contingency_dsl`] crate, translates its syntax tree to a schedule
//! spec with [`to_spec`], and builds the schedule with [`from_spec`].
//! `to_spec` mirrors `contingency.bridge.to_spec` of contingency-py; the
//! pairs of program and spec in `conformance/dsl/` of contingency-py pin
//! the translation, and `tests/dsl_conformance.rs` replays them.
//!
//! # Spec conventions
//!
//! * Times are plain numbers in the caller's clock unit (seconds by
//!   default); the DSL's time units and `time_unit_seconds` are applied
//!   here.
//! * Whole-number parameters are JSON integers; an optional value that is
//!   absent is left out. `seed` is written only when `@algorithm(seed=...)`
//!   is in scope; successive schedules take `seed`, `seed + 1`, ...
//! * `Concurrent` keys are `c0`, `c1`, ...; `Multiple` / `Chained` stimuli
//!   are `s0`, `s1`, ...
//! * Values the DSL fixes but the spec defaults differently are written
//!   explicitly: `Percentile.direction` (`below` when the DSL names none)
//!   and the `iti` of `MatchingToSample` / `GoNoGo`.
//! * `FT t` as the `incorrect` or `falseAlarm` of `MTS` / `GoNoGo` is a
//!   timeout, not a schedule: it is written as `incorrect_duration`,
//!   `miss_duration` or `false_alarm_duration`. `VT` and `RT` there are a
//!   [`BridgeError::Config`]. As a `consequence` they are schedules.
//! * `@components` is written on its `Mult` or `Mix`: `duration` as
//!   `component_duration`, and `order`, `max_in_a_row`, `per_session`,
//!   `at_end` and `unobtained` under their own names. `"fixed"`, `"cut"` and
//!   `"keep"` are the defaults and are left out. It applies to the `Mult` or `Mix` it is written
//!   on, or to the only one inside what it is written on. A random order
//!   takes its seed after the components have taken theirs.
//! * `@reinforcer(duration=, clock_resume=)` says when the clock runs again
//!   after a reinforcer. `"post_consumption"` leaves the duration of the
//!   reinforcer out: it is written as `reinforcer_duration` of the outermost
//!   `Multiple` / `Mixed`, which stops its whole components, and of an `FI`,
//!   `VI`, `FT`, `VT` or `RT` outside them. `"availability"` is written as
//!   `timing: "by_the_clock"` of these five. `"delivery"` is what the
//!   schedules do without a setting. The nearest `@reinforcer` decides.
//! * `BO` of a `Mult` or `Mix` is written as `blackout`; `BO = 0s` is the
//!   same as none and is left out.
//! * `LH`, `COD`, `FRCO` and `BO` declared before the schedule are written
//!   into the spec as if they were written on the schedule. `RD = 0s` is
//!   dropped.
//!
//! # What has no spec form
//!
//! These return [`BridgeError::Unrepresentable`]: `at_end="finish"` with a `@reinforcer(duration=)` that
//! does not stop the clock, `per_session` of a `Mult` / `Mix` that is not the
//! whole schedule, `clock_resume` on a schedule whose clock has no such setting
//! (`RI`, `DRO`, `DRL`, a timeout, ...) outside a `Mult` / `Mix`, or that
//! differs between the parts of a compound other than `Conc`, `Overlay` with a `target` other than `all` /
//! `changeover`, any other combinator parameter the spec has no key for,
//! `Pctl` with a target other than `IRT`, `Adj` with target `delay` or
//! `amount`, and the declaration form `MTS(samples=...)`.
//!
//! # What is dropped
//!
//! `Interpolate(count=)` (the window is fitted from `onset`), `mode`,
//! `ShockDuration` and `MaxShock` of `DiscrimAv`, and `type` of `MTS`
//! have no counterpart in the runtime; contingency-py drops the same ones.
//!
//! # Example
//!
//! ```
//! use contingency::dsl::from_dsl_str;
//! use contingency::{ResponseEvent, Schedule};
//!
//! let mut schedule = from_dsl_str("FR 2").unwrap();
//! let ev = ResponseEvent::new(0.5);
//! assert!(!schedule.step(0.5, Some(&ev)).unwrap().reinforced);
//! let ev = ResponseEvent::new(1.0);
//! assert!(schedule.step(1.0, Some(&ev)).unwrap().reinforced);
//! ```

mod components;
mod reinforcer_time;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use contingency_dsl::annotations::category_of;
use contingency_dsl::ast::{
    AdjustingSchedule, AnnotatedSchedule, Annotation, AnnotationValue, Atomic, AversiveKind,
    AversiveParam, AversiveSchedule, CombinatorParamValue, Compound, CompoundParam, DirRef,
    DirectionalCOD, DirectionalEntry, IdentifierRef, InterlockingSchedule, JsonValue, LimitedHold,
    Modifier, ModifierKind, NumericPayload, Program, ProgramSchedule, PunishParam, ResponseCost,
    ResponseCostWrapped, ScheduleExpr, ScheduleType, SecondOrder, SecondOrderSlot, Special,
    SpecialKind, Timeout, TimeoutWrapped, TrialBased, TrialParam,
};
use contingency_dsl::enums::{Combinator, Distribution, Domain};
use contingency_dsl::{
    expand_bindings, expr_to_json, parse, tokenize, AnnotationExtension, ApparatusExtension,
    ContextExtension, DslError, MeasurementExtension, SourceSpan, StimulusExtension,
    SubjectsExtension, TemporalExtension, Token, TokenType,
};
use serde_json::{Map, Value};

use crate::schedules::LAG_MAX;
use crate::spec::from_spec;
use crate::{ContingencyError, Schedule};

use components::Components;
use reinforcer_time::{Clocks, Time};

/// Why a contingency-dsl program did not become a schedule.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BridgeError {
    /// The text is not a valid contingency-dsl program.
    #[error("{0}")]
    Dsl(#[from] contingency_dsl::DslError),

    /// The program is valid, but the spec has no form for a construct in it.
    #[error("no spec form: {0}")]
    Unrepresentable(String),

    /// The program asks for something the engine rejects.
    #[error(transparent)]
    Config(#[from] ContingencyError),
}

impl From<BridgeError> for ContingencyError {
    /// [`BridgeError::Config`] gives back the engine's error; the others
    /// become [`ContingencyError::Config`] with the same message.
    fn from(err: BridgeError) -> Self {
        match err {
            BridgeError::Config(inner) => inner,
            other => ContingencyError::Config(other.to_string()),
        }
    }
}

type Result<T> = std::result::Result<T, BridgeError>;

/// The deepest nesting [`from_dsl_str`] accepts, with `let` names replaced
/// by what they stand for. `Alt` and `Conj` of *n* components count as
/// *n* - 1 levels, the pairs the spec writes them in; brackets of any kind
/// count as a level each.
///
/// The parser and the spec builder recurse, so text without a limit could
/// end the host process with a stack overflow.
pub const MAX_DEPTH: usize = 32;

/// The largest number of schedules [`from_dsl_str`] builds from one program,
/// simple ones, wrappers and compounds alike, with `let` names replaced and
/// `Repeat` written out.
pub const MAX_SCHEDULES: u64 = 100_000;

/// Build a schedule from contingency-dsl text, with times in seconds.
///
/// # Errors
///
/// [`BridgeError::Dsl`] when the text is not a valid program of one
/// schedule, [`BridgeError::Unrepresentable`] when the spec has no form
/// for it, and [`BridgeError::Config`] when the engine rejects it or the
/// program is larger than [`MAX_DEPTH`] or [`MAX_SCHEDULES`].
pub fn from_dsl_str(source: &str) -> Result<Box<dyn Schedule>> {
    Ok(from_spec(&spec_from_dsl_str(source)?)?)
}

/// Translate contingency-dsl text to the schedule spec that [`from_dsl_str`]
/// builds its schedule from, with times in seconds.
///
/// # Errors
///
/// Those of [`from_dsl_str`], except that the engine may still reject the
/// spec.
pub fn spec_from_dsl_str(source: &str) -> Result<Value> {
    // Before anything that recurses. Text that has no tokens is left to the
    // parser, which reports it.
    if let Ok(tokens) = tokenize(source) {
        check_nesting(&tokens)?;
    }
    // The parser panics on some incomplete text; in a C host the panic would
    // end the process.
    let program = std::panic::catch_unwind(|| parse(source))
        .unwrap_or_else(|_| Err(DslError::parse("the parser failed", SourceSpan::new(1, 1))))?;
    check_source(&tokenize(source)?)?;
    check_extent(&program)?;
    to_spec(&expand_bindings(program), 1.0)
}

/// Reject an annotation that none of the apparatus, context, measurement,
/// stimulus, subjects and temporal extensions defines. The full name of an
/// annotation, such as `@procedure.components`, is known too.
///
/// [`from_dsl_str`] and [`spec_from_dsl_str`] ignore such an annotation, so a
/// misspelled `@algorithm(seed=...)` leaves the schedule unseeded.
///
/// # Errors
///
/// [`BridgeError::Dsl`] for the first such annotation, and for text that has
/// no tokens.
pub fn check_annotations(source: &str) -> Result<()> {
    let extensions: [&dyn AnnotationExtension; 6] = [
        &ApparatusExtension,
        &ContextExtension,
        &MeasurementExtension,
        &StimulusExtension,
        &SubjectsExtension,
        &TemporalExtension,
    ];
    let tokens = tokenize(source)?;
    for (i, at) in tokens.iter().enumerate() {
        if at.ty != TokenType::At {
            continue;
        }
        let word = |n: usize| tokens.get(i + n).map_or("", |t| t.value.as_str());
        let full = tokens.get(i + 2).is_some_and(|t| t.ty == TokenType::Dot);
        let (keyword, name) = if full {
            (word(3), format!("{}.{}", word(1), word(3)))
        } else {
            (word(1), word(1).to_string())
        };
        let known = extensions
            .iter()
            .any(|e| e.annotation_keywords().contains(&keyword));
        if !known || (full && category_of(keyword) != Some(word(1))) {
            return Err(DslError::semantic(
                format!("unknown annotation '@{name}'"),
                SourceSpan::new(at.line, at.col),
            )
            .into());
        }
    }
    Ok(())
}

/// Translate a parsed program to a schedule spec
/// (`{"type": ..., "params": {...}}`).
///
/// `let` bindings must be expanded first
/// ([`contingency_dsl::expand_bindings`]); a reference that is left is a
/// [`BridgeError::Config`]. `time_unit_seconds` is the number of clock
/// units in one second: `1.0` for a clock in seconds, `1000.0` for one in
/// milliseconds.
///
/// The syntax tree does not hold everything the text says: a schedule in
/// `PUNISH` with nested wrappers, for example
/// `(FR5 ResponseCost(amount=2)) ResponseCost(amount=3)`, keeps only one of
/// them, and an `@algorithm` number beyond 64 bits is 0. [`from_dsl_str`]
/// rejects such text; this function cannot see it.
///
/// # Errors
///
/// [`BridgeError::Unrepresentable`] for a construct with no spec form (see
/// the [module documentation](self)); [`BridgeError::Config`] for a program
/// the engine does not run.
pub fn to_spec(program: &Program, time_unit_seconds: f64) -> Result<Value> {
    let ProgramSchedule::Operant(schedule) = &program.schedule else {
        return Err(config("the program has no operant schedule"));
    };
    let schedule = apply_program_decls(program, schedule.clone())?;
    let scope = algorithm_scope(&program.program_annotations, None)?;
    let clocks = Clocks::new(&program.program_annotations, &schedule)?;
    let components = Components::new(&program.program_annotations, &schedule);
    components.annotate(&program.program_annotations, &schedule)?;
    let translator = Translator {
        time_unit_seconds,
        components,
        clocks,
    };
    translator.expr(&schedule, scope.as_ref())
}

/// Reject text whose brackets nest deeper than [`MAX_DEPTH`].
fn check_nesting(tokens: &[Token]) -> Result<()> {
    let mut depth = 0_usize;
    for token in tokens {
        match token.ty {
            TokenType::LParen | TokenType::LBracket | TokenType::LBrace => depth += 1,
            TokenType::RParen | TokenType::RBracket | TokenType::RBrace => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
        if depth > MAX_DEPTH {
            return Err(too_deep());
        }
    }
    Ok(())
}

fn too_deep() -> BridgeError {
    config(format!(
        "the program nests deeper than {MAX_DEPTH} levels \
         (n components of Alt or Conj count as n - 1)"
    ))
}

/// How large a schedule is once `let` names are replaced.
#[derive(Clone, Copy)]
struct Extent {
    depth: usize,
    schedules: u64,
}

/// Reject a program that is larger than [`MAX_DEPTH`] or [`MAX_SCHEDULES`],
/// without replacing its `let` names.
fn check_extent(program: &Program) -> Result<()> {
    let ProgramSchedule::Operant(schedule) = &program.schedule else {
        return Ok(());
    };
    // A binding can refer only to the bindings before it.
    let mut lets = BTreeMap::new();
    for binding in &program.bindings {
        let extent = extent(&binding.value, &lets)?;
        lets.insert(binding.name.as_str(), extent);
    }
    extent(schedule, &lets)?;
    Ok(())
}

fn extent(expr: &ScheduleExpr, lets: &BTreeMap<&str, Extent>) -> Result<Extent> {
    if let ScheduleExpr::IdentifierRef(r) = expr {
        if let Some(bound) = lets.get(r.name.as_str()) {
            return Ok(*bound);
        }
    }
    let mut depth = 0;
    let mut schedules = 0_u64;
    let mut add = |inner: Extent| {
        depth = inner.depth.max(depth);
        schedules = schedules.saturating_add(inner.schedules);
    };
    map_children(expr.clone(), &mut |child| {
        add(extent(&child, lets)?);
        Ok(child)
    })?;
    match expr {
        ScheduleExpr::Compound(c) if matches!(c.combinator, Combinator::Alt | Combinator::Conj) => {
            depth += c.components.len().saturating_sub(2);
        }
        ScheduleExpr::Modifier(m) if m.kind == ModifierKind::Repeat => {
            // A float-to-integer cast saturates.
            schedules = schedules.saturating_mul(m.value.unwrap_or(1.0) as u64);
        }
        _ => {}
    }
    let extent = Extent {
        depth: depth + 1,
        schedules: schedules.saturating_add(1),
    };
    if extent.depth > MAX_DEPTH {
        return Err(too_deep());
    }
    if extent.schedules > MAX_SCHEDULES {
        return Err(config(format!(
            "the program has more than {MAX_SCHEDULES} schedules"
        )));
    }
    Ok(extent)
}

/// Reject text that the parser accepts but whose syntax tree says something
/// else (see [`to_spec`]).
fn check_source(tokens: &[Token]) -> Result<()> {
    let tokens: Vec<&Token> = tokens
        .iter()
        .filter(|t| {
            !matches!(
                t.ty,
                TokenType::Newline | TokenType::Indent | TokenType::Dedent
            )
        })
        .collect();
    for (i, token) in tokens.iter().enumerate() {
        if token.ty == TokenType::KwArgName && token.value == "PUNISH" {
            check_punisher(&tokens[i..])?;
        }
        // seed=<number>, n=<number>
        if token.ty == TokenType::Number && !token.value.contains('.') {
            let mut before = tokens[..i].iter().rev().peekable();
            before.next_if(|t| t.ty == TokenType::Minus);
            let named = before.next().is_some_and(|t| t.ty == TokenType::Equals)
                && before
                    .next()
                    .is_some_and(|t| matches!(t.value.as_str(), "seed" | "n"));
            if named && token.value.parse::<i64>().is_err() {
                return Err(config(format!("{} is out of range", token.value)));
            }
        }
    }
    Ok(())
}

/// `tokens` start at a `PUNISH`. Its schedule must not have a wrapper around
/// a group that already has one, nor an LH on a trial that has one.
fn check_punisher(tokens: &[&Token]) -> Result<()> {
    let is_wrapper = |t: &Token| {
        matches!(t.value.as_str(), "TO" | "Timeout" | "ResponseCost") || t.ty == TokenType::At
    };
    let is_trial = |t: &Token| matches!(t.value.as_str(), "MTS" | "GoNoGo");
    let has_lh = |group: &[&Token]| group.iter().any(|t| t.ty == TokenType::Lh);

    // The schedule starts after `PUNISH ( ... ) =` and ends at the comma or
    // the parenthesis that closes the Conc.
    let Some(equals) = tokens.iter().position(|t| t.ty == TokenType::Equals) else {
        return Ok(());
    };
    let schedule = &tokens[equals + 1..];
    let mut open = Vec::new();
    for (i, token) in schedule.iter().enumerate() {
        match token.ty {
            TokenType::LParen => open.push(i),
            TokenType::Comma if open.is_empty() => break,
            TokenType::RParen => {
                let Some(start) = open.pop() else { break };
                let Some(next) = schedule.get(i + 1) else {
                    break;
                };
                let inside = &schedule[start + 1..i];
                let before = start.checked_sub(1).map(|b| schedule[b]);
                let grouping = before.is_none_or(|t| {
                    matches!(
                        t.ty,
                        TokenType::LParen | TokenType::Comma | TokenType::Equals
                    )
                });
                let nested = if grouping {
                    (is_wrapper(next)
                        && next.ty != TokenType::At
                        && inside.iter().any(|t| is_wrapper(t)))
                        || (next.ty == TokenType::Lh
                            && has_lh(inside)
                            && inside.iter().any(|t| is_trial(t)))
                } else {
                    before.is_some_and(is_trial) && next.ty == TokenType::Lh && has_lh(inside)
                };
                if nested {
                    return Err(config(
                        "a schedule in PUNISH cannot nest LH, TO, ResponseCost or @algorithm \
                         in parentheses, nor give a trial two LH",
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn config(msg: impl Into<String>) -> BridgeError {
    BridgeError::Config(ContingencyError::Config(msg.into()))
}

fn unrepresentable(msg: impl Into<String>) -> BridgeError {
    BridgeError::Unrepresentable(msg.into())
}

// -----------------------------------------------------------------------------
// Spec values
// -----------------------------------------------------------------------------

/// `{"type": ty, "params": {...}}`; a `Value::Null` parameter is left out.
fn spec<const N: usize>(ty: &str, params: [(&str, Value); N]) -> Value {
    let map: Map<String, Value> = params
        .into_iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(key, value)| (key.to_string(), value))
        .collect();
    serde_json::json!({"type": ty, "params": map})
}

fn real(value: f64) -> Result<Value> {
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .ok_or_else(|| config(format!("a schedule parameter must be finite, got {value}")))
}

/// `value` truncated toward zero, as Python's `int()`.
fn integer(value: f64) -> Result<i64> {
    let whole = value.trunc();
    // 2^63 is exactly representable; i64::MAX is not.
    if (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&whole) {
        Ok(whole as i64)
    } else {
        Err(config(format!("{value} is out of range for an integer")))
    }
}

// -----------------------------------------------------------------------------
// @algorithm
// -----------------------------------------------------------------------------

/// The `@algorithm` settings in force for a subtree. The seed counter is
/// shared by the schedules of the scope.
#[derive(Clone)]
struct Scope {
    name: String,
    n: Option<i64>,
    seeds: Option<Rc<Cell<Option<i64>>>>,
}

/// Merge an `@algorithm` annotation onto the enclosing scope; fields the
/// annotation omits are inherited.
fn algorithm_scope(annotations: &[Annotation], outer: Option<&Scope>) -> Result<Option<Scope>> {
    let mut found = annotations.iter().filter(|a| a.keyword == "algorithm");
    let Some(annotation) = found.next() else {
        return Ok(outer.cloned());
    };
    if found.next().is_some() {
        return Err(config(
            "@algorithm may appear at most once per program or schedule",
        ));
    }
    let name = match &annotation.positional {
        Some(AnnotationValue::Str(s)) if s == "fleshler-hoffman" || s == "arithmetic" => s.clone(),
        other => {
            return Err(config(format!(
                "@algorithm name must be \"fleshler-hoffman\" or \"arithmetic\", got {other:?}"
            )))
        }
    };
    let param = |key: &str| annotation.params.as_ref().and_then(|p| p.get(key));
    let n = match param("n") {
        Some(value) => {
            let n = whole_number(value, "n")?;
            if n < 1 {
                return Err(config(format!("@algorithm 'n' must be >= 1, got {n}")));
            }
            Some(n)
        }
        None => outer.and_then(|o| o.n),
    };
    let seeds = match param("seed") {
        Some(value) => Some(Rc::new(Cell::new(Some(whole_number(value, "seed")?)))),
        None => outer.and_then(|o| o.seeds.clone()),
    };
    Ok(Some(Scope { name, n, seeds }))
}

fn whole_number(value: &AnnotationValue, field: &str) -> Result<i64> {
    match value {
        AnnotationValue::Int(i) | AnnotationValue::Json(JsonValue::Int(i)) => Ok(*i),
        AnnotationValue::Float(f) | AnnotationValue::Json(JsonValue::Float(f))
            if f.fract() == 0.0 =>
        {
            integer(*f)
        }
        other => Err(config(format!(
            "@algorithm {field:?} must be a whole number, got {other:?}"
        ))),
    }
}

/// The next seed of the scope, or `Null` when no seed is in scope.
fn next_seed(scope: Option<&Scope>) -> Result<Value> {
    let Some(seeds) = scope.and_then(|s| s.seeds.as_ref()) else {
        return Ok(Value::Null);
    };
    let seed = seeds
        .get()
        .ok_or_else(|| config("@algorithm seed is out of range"))?;
    seeds.set(seed.checked_add(1));
    Ok(Value::from(seed))
}

/// `(seed, n_intervals)` of a VI, VR or VT.
fn fleshler_hoffman(kind: &str, scope: Option<&Scope>) -> Result<(Value, Value)> {
    let Some(s) = scope else {
        return Ok((Value::Null, Value::Null));
    };
    if s.name != "fleshler-hoffman" {
        return Err(config(format!(
            "{kind} values are generated only by fleshler-hoffman; @algorithm({:?}) is not supported",
            s.name
        )));
    }
    Ok((next_seed(scope)?, s.n.map_or(Value::Null, Value::from)))
}

// -----------------------------------------------------------------------------
// Program-level declarations
// -----------------------------------------------------------------------------

/// The program's schedule with `LH`, `COD`, `FRCO` and `BO` written into it.
fn apply_program_decls(program: &Program, mut schedule: ScheduleExpr) -> Result<ScheduleExpr> {
    for decl in &program.param_decls {
        match decl.name.as_str() {
            "LH" => {
                if decl.value.is_nan() || decl.value <= 0.0 {
                    return Err(config(format!(
                        "program-level LH must be greater than zero, got {}",
                        decl.value
                    )));
                }
                schedule = apply_lh(schedule, decl.value, decl.time_unit.as_deref());
            }
            "COD" | "FRCO" => {
                let value = CompoundParam {
                    value: decl.value,
                    time_unit: decl.time_unit.clone(),
                };
                schedule = apply_param(schedule, &[Combinator::Conc], &decl.name, &value)?;
            }
            "BO" => {
                let value = CompoundParam {
                    value: decl.value,
                    time_unit: decl.time_unit.clone(),
                };
                let alternating = [Combinator::Mult, Combinator::Mix];
                schedule = apply_param(schedule, &alternating, "BO", &value)?;
            }
            "RD" if decl.value != 0.0 => {
                return Err(config(
                    "program-level RD declaration: the engine has no reinforcement delay \
                     (write the delay into the schedule, e.g. Tand(S, FT d))",
                ));
            }
            "RD" => {}
            other => {
                return Err(config(format!(
                    "unknown program-level parameter declaration: {other:?}"
                )))
            }
        }
    }
    Ok(schedule)
}

/// Put `LH` on every leaf that has none. Ratio schedules and `EXT` are left
/// without it (an LH on them is vacuous); a leaf the engine cannot hold gets
/// one and is rejected when built, as the written form is.
fn apply_lh(expr: ScheduleExpr, hold: f64, unit: Option<&str>) -> ScheduleExpr {
    let boxed = |inner: Box<ScheduleExpr>| Box::new(apply_lh(*inner, hold, unit));
    match expr {
        ScheduleExpr::Atomic(a) if a.schedule_type.domain == Domain::Ratio => {
            ScheduleExpr::Atomic(a)
        }
        ScheduleExpr::Modifier(m) if m.kind == ModifierKind::Pr => ScheduleExpr::Modifier(m),
        ScheduleExpr::Modifier(mut m) if m.kind == ModifierKind::Repeat && m.inner.is_some() => {
            m.inner = m.inner.map(boxed);
            ScheduleExpr::Modifier(m)
        }
        ScheduleExpr::TimeoutWrapped(mut w) => {
            w.inner = boxed(w.inner);
            ScheduleExpr::TimeoutWrapped(w)
        }
        ScheduleExpr::ResponseCostWrapped(mut w) => {
            w.inner = boxed(w.inner);
            ScheduleExpr::ResponseCostWrapped(w)
        }
        ScheduleExpr::Compound(mut c) => {
            c.components = c
                .components
                .into_iter()
                .map(|e| apply_lh(e, hold, unit))
                .collect();
            ScheduleExpr::Compound(c)
        }
        ScheduleExpr::Annotated(a) => {
            let AnnotatedSchedule { expr, annotations } = *a;
            ScheduleExpr::Annotated(Box::new(AnnotatedSchedule {
                expr: apply_lh(expr, hold, unit),
                annotations,
            }))
        }
        leaf @ (ScheduleExpr::Atomic(_)
        | ScheduleExpr::Modifier(_)
        | ScheduleExpr::SecondOrder(_)) => ScheduleExpr::LimitedHold(LimitedHold {
            hold_duration: hold,
            inner: Box::new(leaf),
            time_unit: unit.map(str::to_string),
        }),
        other => other,
    }
}

/// Set `name` on every `Conc` that does not set it, however deeply nested.
/// On directional COD entries with no base, the value becomes the base.
fn apply_param(
    expr: ScheduleExpr,
    combinators: &[Combinator],
    name: &str,
    value: &CompoundParam,
) -> Result<ScheduleExpr> {
    let mut expr = map_children(expr, &mut |child| {
        apply_param(child, combinators, name, value)
    })?;
    if let ScheduleExpr::Compound(c) = &mut expr {
        if combinators.contains(&c.combinator) {
            match c
                .params
                .get_or_insert_with(BTreeMap::new)
                .entry(name.to_string())
                .or_insert_with(|| CombinatorParamValue::Scalar(value.clone()))
            {
                CombinatorParamValue::Directional(d) if d.base.is_none() => {
                    d.base = Some(value.clone());
                }
                _ => {}
            }
        }
    }
    Ok(expr)
}

type ChildFn<'a> = &'a mut dyn FnMut(ScheduleExpr) -> Result<ScheduleExpr>;

/// `expr` with `f` applied to each schedule directly inside it: components,
/// wrapped schedules, `PUNISH` schedules and the schedules of a trial.
/// (The two slots of a second-order schedule hold atomic schedules only.)
fn map_children(expr: ScheduleExpr, f: ChildFn) -> Result<ScheduleExpr> {
    Ok(match expr {
        ScheduleExpr::Compound(mut c) => {
            c.components = c
                .components
                .into_iter()
                .map(&mut *f)
                .collect::<Result<_>>()?;
            for param in c.params.iter_mut().flat_map(BTreeMap::values_mut) {
                if let CombinatorParamValue::Punish(p) = param {
                    map_punish(&mut p.payload, f)?;
                }
            }
            ScheduleExpr::Compound(c)
        }
        ScheduleExpr::Modifier(mut m) => {
            if let Some(inner) = m.inner.take() {
                m.inner = Some(Box::new(f(*inner)?));
            }
            ScheduleExpr::Modifier(m)
        }
        ScheduleExpr::LimitedHold(mut w) => {
            w.inner = Box::new(f(*w.inner)?);
            ScheduleExpr::LimitedHold(w)
        }
        ScheduleExpr::TimeoutWrapped(mut w) => {
            w.inner = Box::new(f(*w.inner)?);
            ScheduleExpr::TimeoutWrapped(w)
        }
        ScheduleExpr::ResponseCostWrapped(mut w) => {
            w.inner = Box::new(f(*w.inner)?);
            ScheduleExpr::ResponseCostWrapped(w)
        }
        ScheduleExpr::Annotated(a) => {
            let AnnotatedSchedule { expr, annotations } = *a;
            ScheduleExpr::Annotated(Box::new(AnnotatedSchedule {
                expr: f(expr)?,
                annotations,
            }))
        }
        ScheduleExpr::TrialBased(mut t) => {
            for param in t.params.values_mut() {
                if let TrialParam::Schedule(inner) = param {
                    **inner = f((**inner).clone())?;
                }
            }
            ScheduleExpr::TrialBased(t)
        }
        other => other,
    })
}

/// Apply `f` to every schedule of a `PUNISH` payload, in place.
fn map_punish(payload: &mut JsonValue, f: ChildFn) -> Result<()> {
    let JsonValue::Object(forms) = payload else {
        return Err(config("unsupported PUNISH parameter value"));
    };
    for (form, value) in forms.iter_mut() {
        if form == "changeover" {
            *value = expr_to_json(&f(expr_from_json(value)?)?);
        } else if let JsonValue::Array(entries) = value {
            for entry in entries {
                if let JsonValue::Object(map) = entry {
                    if let Some(schedule) = map.get_mut("schedule") {
                        *schedule = expr_to_json(&f(expr_from_json(schedule)?)?);
                    }
                }
            }
        }
    }
    Ok(())
}

// -----------------------------------------------------------------------------
// Syntax tree → spec
// -----------------------------------------------------------------------------

struct Translator<'a> {
    components: Components<'a>,
    clocks: Clocks,
    time_unit_seconds: f64,
}

impl Translator<'_> {
    fn scaled(&self, value: f64, unit: Option<&str>) -> Result<f64> {
        let factor = match unit {
            None | Some("s") => 1.0,
            Some("ms") => 0.001,
            Some("min") => 60.0,
            Some(other) => return Err(config(format!("unsupported time unit {other:?}"))),
        };
        Ok(value * factor * self.time_unit_seconds)
    }

    fn time(&self, value: f64, unit: Option<&str>) -> Result<Value> {
        real(self.scaled(value, unit)?)
    }

    fn written(&self, (value, unit): &Time) -> Result<Value> {
        self.time(*value, unit.as_deref())
    }

    /// The spec of an interval or time schedule: `params`, and what its
    /// `@reinforcer` asks of its clock.
    fn timed<const N: usize>(&self, ty: &str, params: [(&str, Value); N]) -> Result<Value> {
        let clock = self.clocks.clock()?;
        let mut out = spec(ty, params);
        if clock.by_the_clock {
            out["params"]["timing"] = Value::from("by_the_clock");
        }
        if clock.duration.0 != 0.0 {
            out["params"]["reinforcer_duration"] = self.written(&clock.duration)?;
        }
        Ok(out)
    }

    fn expr(&self, node: &ScheduleExpr, scope: Option<&Scope>) -> Result<Value> {
        match node {
            ScheduleExpr::Annotated(a) => {
                self.components.annotate(&a.annotations, &a.expr)?;
                let inner = algorithm_scope(&a.annotations, scope)?;
                self.clocks
                    .under(&a.annotations, || self.expr(&a.expr, inner.as_ref()))
            }
            ScheduleExpr::Atomic(a) => self.atomic(a, scope),
            ScheduleExpr::Special(s) => Ok(spec(
                match s.kind {
                    SpecialKind::Ext => "EXT",
                    SpecialKind::Crf => "CRF",
                },
                [],
            )),
            ScheduleExpr::Compound(c) => self.compound(c, scope),
            ScheduleExpr::Modifier(m) => self.modifier(m, scope),
            ScheduleExpr::LimitedHold(lh) => match fold_trial_based_lh(lh)? {
                Some(trial) => self.trial_based(&trial, scope),
                None => Ok(spec(
                    "LimitedHold",
                    [
                        ("inner", self.expr(&lh.inner, scope)?),
                        (
                            "hold",
                            self.time(lh.hold_duration, lh.time_unit.as_deref())?,
                        ),
                    ],
                )),
            },
            ScheduleExpr::SecondOrder(so) => Ok(spec(
                "SecondOrder",
                [
                    ("overall", self.slot(&so.overall, scope)?),
                    ("unit", self.slot(&so.unit, scope)?),
                ],
            )),
            ScheduleExpr::IdentifierRef(r) => Err(unresolved(&r.name)),
            ScheduleExpr::TimeoutWrapped(w) => Ok(spec(
                "Timeout",
                [
                    ("inner", self.expr(&w.inner, scope)?),
                    (
                        "duration",
                        self.time(w.timeout.duration, w.timeout.duration_unit.as_deref())?,
                    ),
                    (
                        "reset_on_response",
                        Value::from(w.timeout.reset_on_response),
                    ),
                ],
            )),
            ScheduleExpr::ResponseCostWrapped(w) => Ok(spec(
                "ResponseCost",
                [
                    ("inner", self.expr(&w.inner, scope)?),
                    ("amount", real(w.response_cost.amount)?),
                    ("unit", Value::from(w.response_cost.unit.as_str())),
                ],
            )),
            ScheduleExpr::AversiveSchedule(a) => self.aversive(a),
            ScheduleExpr::TrialBased(t) => self.trial_based(t, scope),
            ScheduleExpr::AdjustingSchedule(a) => self.adjusting(a),
            ScheduleExpr::InterlockingSchedule(i) => Ok(spec(
                "InterlockingSchedule",
                [
                    ("initial_ratio", Value::from(i.interlock_r0)),
                    (
                        "decay_time",
                        self.time(i.interlock_t.value, i.interlock_t.time_unit.as_deref())?,
                    ),
                ],
            )),
            ScheduleExpr::ExtensionCall(call) => Err(config(format!(
                "{}.{} is a schedule of an imported module, which the engine does not run",
                call.module, call.name
            ))),
            ScheduleExpr::Respondent(_) | ScheduleExpr::RespondentExtension(_) => {
                Err(config("a respondent expression is not a schedule"))
            }
        }
    }

    fn slot(&self, slot: &SecondOrderSlot, scope: Option<&Scope>) -> Result<Value> {
        match slot {
            SecondOrderSlot::Atomic(a) => self.atomic(a, scope),
            SecondOrderSlot::Ref(name) => Err(unresolved(name)),
        }
    }

    fn atomic(&self, a: &Atomic, scope: Option<&Scope>) -> Result<Value> {
        let time = || self.time(a.value, a.time_unit.as_deref());
        match (a.schedule_type.distribution, a.schedule_type.domain) {
            (Distribution::Fixed, Domain::Ratio) => {
                let n = integer(a.value)?;
                if a.value.fract() != 0.0 || n < 1 {
                    return Err(config(format!(
                        "FR requires a positive integer ratio, got {}",
                        a.value
                    )));
                }
                Ok(spec("FR", [("n", Value::from(n))]))
            }
            (Distribution::Fixed, Domain::Interval) => self.timed("FI", [("interval", time()?)]),
            (Distribution::Fixed, Domain::Time) => self.timed("FT", [("interval", time()?)]),
            (Distribution::Variable, domain) => {
                let (ty, key, mean) = match domain {
                    Domain::Ratio => ("VR", "mean", real(a.value)?),
                    Domain::Interval => ("VI", "mean_interval", time()?),
                    Domain::Time => ("VT", "mean_interval", time()?),
                };
                let (seed, n_intervals) = fleshler_hoffman(ty, scope)?;
                let params = [(key, mean), ("seed", seed), ("n_intervals", n_intervals)];
                if domain == Domain::Ratio {
                    Ok(spec(ty, params))
                } else {
                    self.timed(ty, params)
                }
            }
            (Distribution::Random, Domain::Ratio) => {
                if a.value.is_nan() || a.value <= 0.0 {
                    return Err(config(format!(
                        "RR requires a positive mean to convert to a probability, got {}",
                        a.value
                    )));
                }
                Ok(spec(
                    "RR",
                    [
                        ("probability", real(1.0 / a.value)?),
                        ("seed", next_seed(scope)?),
                    ],
                ))
            }
            (Distribution::Random, domain) => {
                let params = [("mean_interval", time()?), ("seed", next_seed(scope)?)];
                if domain == Domain::Interval {
                    Ok(spec("RI", params))
                } else {
                    self.timed("RT", params)
                }
            }
        }
    }

    fn compound(&self, c: &Compound, scope: Option<&Scope>) -> Result<Value> {
        // Before the components, which may hold a `Mult` or `Mix` too.
        let presentation = match c.combinator {
            Combinator::Mult | Combinator::Mix => self.components.take(),
            _ => None,
        };
        let translate = || {
            c.components
                .iter()
                .map(|e| self.expr(e, scope))
                .collect::<Result<Vec<Value>>>()
        };
        let (components, reinforcers) = match c.combinator {
            Combinator::Mult | Combinator::Mix => self.clocks.stopped_by(c, translate)?,
            _ => (translate()?, None),
        };
        let empty = BTreeMap::new();
        let params = c.params.as_ref().unwrap_or(&empty);
        let name = c.combinator.as_str();

        let allowed: &[&str] = match c.combinator {
            Combinator::Conc => &["COD", "FRCO", "PUNISH"],
            Combinator::Overlay => &["target"],
            Combinator::Interpolate | Combinator::Interp => &["count", "onset"],
            Combinator::Mult | Combinator::Mix => &["BO"],
            _ => &[],
        };
        let unsupported: Vec<&str> = params
            .keys()
            .map(String::as_str)
            .filter(|key| !allowed.contains(key))
            .collect();
        if !unsupported.is_empty() {
            return Err(unrepresentable(format!(
                "{name} parameter(s) {unsupported:?}"
            )));
        }

        match c.combinator {
            Combinator::Conc => self.concurrent(components, params, scope),
            Combinator::Alt | Combinator::Conj => {
                let ty = if c.combinator == Combinator::Alt {
                    "Alternative"
                } else {
                    "Conjunctive"
                };
                let count = components.len();
                // The spec takes two schedules: fold to the left.
                components
                    .into_iter()
                    .reduce(|acc, next| spec(ty, [("first", acc), ("second", next)]))
                    .filter(|_| count >= 2)
                    .ok_or_else(|| config(format!("{name} requires >= 2 components, got {count}")))
            }
            Combinator::Mult | Combinator::Mix => {
                let stimuli = match c.combinator {
                    Combinator::Mult => stimulus_names(components.len()),
                    _ => Value::Null,
                };
                let (mut duration, mut order, mut seed) = (Value::Null, Value::Null, Value::Null);
                let (mut max_in_a_row, mut per_session) = (Value::Null, Value::Null);
                let (mut at_end, mut unobtained) = (Value::Null, Value::Null);
                if let Some(p) = presentation {
                    if let Some(d) = &p.duration {
                        duration = self.written(d)?;
                    }
                    if p.random {
                        order = Value::from("random");
                        seed = next_seed(scope)?;
                    }
                    max_in_a_row = p.max_in_a_row.map_or(Value::Null, Value::from);
                    per_session = p.per_session.map_or(Value::Null, Value::from);
                    if p.finish {
                        at_end = Value::from("finish");
                    }
                    if p.cancel {
                        unobtained = Value::from("cancel");
                    }
                }
                let reinforcers = match reinforcers {
                    None => Value::Null,
                    Some(durations) => {
                        let all = durations
                            .iter()
                            .map(|d| self.written(d))
                            .collect::<Result<Vec<_>>>()?;
                        if all.iter().all(|d| *d == all[0]) {
                            all[0].clone()
                        } else {
                            Value::from(all)
                        }
                    }
                };
                // BO = 0 means no blackout, the same as omitting it.
                let blackout = match params.get("BO") {
                    None => Value::Null,
                    Some(CombinatorParamValue::Scalar(p)) if p.value == 0.0 => Value::Null,
                    Some(CombinatorParamValue::Scalar(p)) if p.value > 0.0 => {
                        self.time(p.value, p.time_unit.as_deref())?
                    }
                    Some(other) => {
                        return Err(config(format!(
                            "{name} BO must be a time >= 0, got {other:?}"
                        )))
                    }
                };
                Ok(spec(
                    if c.combinator == Combinator::Mult {
                        "Multiple"
                    } else {
                        "Mixed"
                    },
                    [
                        ("components", Value::from(components)),
                        ("stimuli", stimuli),
                        ("component_duration", duration),
                        ("order", order),
                        ("seed", seed),
                        ("max_in_a_row", max_in_a_row),
                        ("per_session", per_session),
                        ("at_end", at_end),
                        ("unobtained", unobtained),
                        ("reinforcer_duration", reinforcers),
                        ("blackout", blackout),
                    ],
                ))
            }
            Combinator::Chain => {
                let stimuli = stimulus_names(components.len());
                Ok(spec(
                    "Chained",
                    [
                        ("components", Value::from(components)),
                        ("stimuli", stimuli),
                    ],
                ))
            }
            Combinator::Tand => Ok(spec("Tandem", [("components", Value::from(components))])),
            Combinator::Overlay => overlay(c, components, params),
            Combinator::Interpolate | Combinator::Interp => {
                let [base, probe] = pair("Interpolate", components)?;
                let onset = match params.get("onset") {
                    None => None,
                    Some(CombinatorParamValue::Scalar(p)) => {
                        Some(self.scaled(p.value, p.time_unit.as_deref())?)
                    }
                    Some(_) => return Err(config("unsupported onset parameter value")),
                };
                let interval = onset.filter(|o| *o > 0.0).unwrap_or(1.0);
                Ok(spec(
                    "Interpolate",
                    [
                        ("base", base),
                        ("probe", probe),
                        ("interval", real(interval)?),
                        ("probe_duration", real(interval / 2.0)?),
                        ("first_probe_at", onset.map_or(Ok(Value::Null), real)?),
                    ],
                ))
            }
        }
    }

    fn concurrent(
        &self,
        components: Vec<Value>,
        params: &BTreeMap<String, CombinatorParamValue>,
        scope: Option<&Scope>,
    ) -> Result<Value> {
        let mut cod = real(0.0)?;
        let mut cod_directional = Value::Null;
        match params.get("COD") {
            None => {}
            Some(CombinatorParamValue::Scalar(p)) => {
                cod = self.time(p.value, p.time_unit.as_deref())?;
            }
            Some(CombinatorParamValue::Directional(d)) => {
                if let Some(base) = &d.base {
                    cod = self.time(base.value, base.time_unit.as_deref())?;
                }
                // A repeated pair keeps its first position and its last value.
                let mut pairs: Vec<(String, String, Value)> = Vec::new();
                for entry in &d.directional {
                    let (from, to) = (operandum(&entry.from_ref), operandum(&entry.to_ref));
                    let value = self.time(entry.value, entry.time_unit.as_deref())?;
                    match pairs.iter_mut().find(|p| p.0 == from && p.1 == to) {
                        Some(seen) => seen.2 = value,
                        None => pairs.push((from, to, value)),
                    }
                }
                if !pairs.is_empty() {
                    cod_directional = pairs
                        .into_iter()
                        .map(|(from, to, cod)| {
                            serde_json::json!({"from": from, "to": to, "cod": cod})
                        })
                        .collect();
                }
            }
            Some(_) => return Err(config("unsupported COD parameter value")),
        }
        let frco = match params.get("FRCO") {
            None => 0,
            Some(CombinatorParamValue::Scalar(p)) => integer(p.value)?,
            Some(_) => return Err(config("unsupported FRCO parameter value")),
        };
        let count = components.len();
        let components: Map<String, Value> = components
            .into_iter()
            .enumerate()
            .map(|(i, value)| (format!("c{i}"), value))
            .collect();
        let (punish, punish_changeover, punish_directional) = match params.get("PUNISH") {
            None => (Value::Null, Value::Null, Value::Null),
            Some(CombinatorParamValue::Punish(p)) => self.punish(&p.payload, count, scope)?,
            Some(_) => return Err(config("unsupported PUNISH parameter value")),
        };
        Ok(spec(
            "Concurrent",
            [
                ("components", Value::Object(components)),
                ("cod", cod),
                ("frco", Value::from(frco)),
                ("cod_directional", cod_directional),
                ("punish", punish),
                ("punish_changeover", punish_changeover),
                ("punish_directional", punish_directional),
            ],
        ))
    }

    /// `(punish, punish_changeover, punish_directional)` of a `Conc`, each
    /// `Null` when the DSL has none.
    fn punish(
        &self,
        payload: &JsonValue,
        count: usize,
        scope: Option<&Scope>,
    ) -> Result<(Value, Value, Value)> {
        let forms = object(payload)?;
        if let Some(unknown) = forms
            .keys()
            .find(|k| !["component", "changeover", "directional"].contains(&k.as_str()))
        {
            return Err(config(format!("unknown PUNISH form {unknown:?}")));
        }
        let schedule = |value: &JsonValue| self.expr(&expr_from_json(value)?, scope);

        let mut punish = Map::new();
        for entry in entries(forms, "component")? {
            let entry = object(entry)?;
            punish.insert(
                operandum(&dir_ref_from_json(field(entry, "component")?)?),
                schedule(field(entry, "schedule")?)?,
            );
        }
        let changeover = forms.get("changeover").map_or(Ok(Value::Null), &schedule)?;
        let mut directional: Vec<Value> = Vec::new();
        let mut seen: Vec<(String, String)> = Vec::new();
        for entry in entries(forms, "directional")? {
            let entry = object(entry)?;
            let from = operandum(&dir_ref_from_json(field(entry, "from")?)?);
            let to = operandum(&dir_ref_from_json(field(entry, "to")?)?);
            for op in [&from, &to] {
                if !(0..count).any(|i| *op == format!("c{i}")) {
                    return Err(config(format!(
                        "PUNISH direction references {op:?}, which the Conc does not have ({count} components)"
                    )));
                }
            }
            if seen.contains(&(from.clone(), to.clone())) {
                return Err(config(format!("PUNISH({from}->{to}) set more than once")));
            }
            let schedule = schedule(field(entry, "schedule")?)?;
            directional.push(serde_json::json!({"from": from, "to": to, "schedule": schedule}));
            seen.push((from, to));
        }
        let or_null = |empty: bool, value: Value| if empty { Value::Null } else { value };
        Ok((
            or_null(punish.is_empty(), Value::Object(punish)),
            changeover,
            or_null(directional.is_empty(), Value::from(directional)),
        ))
    }

    fn modifier(&self, m: &Modifier, scope: Option<&Scope>) -> Result<Value> {
        let name = m.kind.as_str();
        match m.kind {
            ModifierKind::Drl | ModifierKind::Drh | ModifierKind::Dro => {
                let value = m
                    .value
                    .ok_or_else(|| config(format!("{name} requires a numeric value")))?;
                let time = self.time(value, m.time_unit.as_deref())?;
                Ok(match m.kind {
                    ModifierKind::Drl => spec("DRL", [("interval", time)]),
                    // The DSL value is an IRT threshold: two responses within
                    // the window.
                    ModifierKind::Drh => spec(
                        "DRH",
                        [("response_count", Value::from(2)), ("time_window", time)],
                    ),
                    _ => spec(
                        "DRO",
                        [("interval", time), ("dro_type", Value::from("resetting"))],
                    ),
                })
            }
            ModifierKind::Pr => {
                let start = Value::from(integer(m.pr_start.unwrap_or(1.0))?);
                match m.pr_step.as_deref() {
                    None | Some("linear") | Some("hodos") => Ok(spec(
                        "ProgressiveRatio",
                        [
                            ("step", Value::from("arithmetic")),
                            ("start", start),
                            (
                                "step_size",
                                Value::from(integer(m.pr_increment.unwrap_or(1.0))?),
                            ),
                        ],
                    )),
                    Some("geometric") | Some("exponential") => Ok(spec(
                        "ProgressiveRatio",
                        [
                            ("step", Value::from("geometric")),
                            ("start", start),
                            ("ratio", real(m.pr_ratio.unwrap_or(2.0))?),
                        ],
                    )),
                    Some(other) => Err(config(format!("unknown PR step {other:?}"))),
                }
            }
            ModifierKind::Repeat => {
                let (Some(value), Some(inner)) = (m.value, &m.inner) else {
                    return Err(config(
                        "Repeat requires an integer value and an inner schedule",
                    ));
                };
                let count = integer(value)?;
                if count < 2 {
                    return Err(config(format!("Repeat requires a count >= 2, got {count}")));
                }
                // Each copy is translated on its own: it draws its own seeds.
                let components: Vec<Value> = (0..count)
                    .map(|_| self.expr(inner, scope))
                    .collect::<Result<_>>()?;
                let stimuli = stimulus_names(components.len());
                Ok(spec(
                    "Chained",
                    [
                        ("components", Value::from(components)),
                        ("stimuli", stimuli),
                    ],
                ))
            }
            ModifierKind::Pctl => {
                let target = m
                    .pctl_target
                    .as_deref()
                    .ok_or_else(|| config("Pctl requires a target dimension"))?;
                let rank = m.pctl_rank.ok_or_else(|| config("Pctl requires a rank"))?;
                if !target.eq_ignore_ascii_case("irt") {
                    return Err(unrepresentable(format!(
                        "Pctl target {target:?}; only IRT is supported"
                    )));
                }
                Ok(spec(
                    "Percentile",
                    [
                        ("target", Value::from("irt")),
                        ("rank", Value::from(rank)),
                        ("window", Value::from(m.pctl_window.unwrap_or(20))),
                        (
                            "direction",
                            Value::from(m.pctl_dir.as_deref().unwrap_or("below")),
                        ),
                    ],
                ))
            }
            ModifierKind::Lag => {
                let value = m.value.unwrap_or(f64::NAN);
                let max = LAG_MAX as f64;
                if m.time_unit.is_some() || value.fract() != 0.0 || !(0.0..=max).contains(&value) {
                    return Err(config(format!(
                        "Lag requires a unitless integer n in [0, {LAG_MAX}], got {:?}",
                        m.value
                    )));
                }
                let length = m.length.unwrap_or(1);
                if !(1..=LAG_MAX as i64).contains(&length) {
                    return Err(config(format!(
                        "Lag length must be an integer in [1, {LAG_MAX}], got {length}"
                    )));
                }
                Ok(spec(
                    "Lag",
                    [
                        ("n", Value::from(integer(value)?)),
                        ("length", Value::from(length)),
                    ],
                ))
            }
        }
    }

    fn adjusting(&self, a: &AdjustingSchedule) -> Result<Value> {
        let temporal = match a.adj_target.as_str() {
            "ratio" => false,
            "interval" => true,
            other => {
                return Err(unrepresentable(format!(
                    "Adj target {other:?}; the spec supports \"ratio\" and \"interval\""
                )))
            }
        };
        let number = |p: &NumericPayload| match (temporal, &p.time_unit) {
            (true, unit) => self.time(p.value, unit.as_deref()),
            (false, None) => real(p.value),
            (false, Some(unit)) => Err(config(format!(
                "Adj(ratio) is dimensionless, got the time unit {unit:?}"
            ))),
        };
        let optional = |p: &Option<NumericPayload>| p.as_ref().map_or(Ok(Value::Null), number);
        Ok(spec(
            "AdjustingSchedule",
            [
                ("target", Value::from(a.adj_target.as_str())),
                ("start", number(&a.adj_start)?),
                ("step", number(&a.adj_step)?),
                ("minimum", optional(&a.adj_min)?),
                ("maximum", optional(&a.adj_max)?),
            ],
        ))
    }

    fn aversive(&self, a: &AversiveSchedule) -> Result<Value> {
        let time = |key: &str| match a.params.get(key) {
            Some(AversiveParam::Numeric(p)) => self.time(p.value, p.time_unit.as_deref()),
            Some(AversiveParam::Str(s)) => Err(config(format!(
                "{} parameter {key:?} must be a time, got {s:?}",
                a.kind.as_str()
            ))),
            None => Err(config(format!(
                "{} requires parameter {key:?}",
                a.kind.as_str()
            ))),
        };
        let magnitude = match a.params.get("magnitude") {
            None => real(1.0)?,
            Some(AversiveParam::Numeric(p)) => real(p.value)?,
            Some(AversiveParam::Str(s)) => {
                return Err(config(format!("unsupported shock magnitude {s:?}")))
            }
        };
        let magnitude = ("shock_magnitude", magnitude);
        Ok(match a.kind {
            AversiveKind::Sidman => spec(
                "Sidman",
                [
                    ("shock_shock_interval", time("SSI")?),
                    ("response_shock_interval", time("RSI")?),
                    magnitude,
                ],
            ),
            AversiveKind::DiscrimAv => spec(
                "DiscriminatedAvoidance",
                [
                    ("warning_duration", time("CSUSInterval")?),
                    ("iti", time("ITI")?),
                    magnitude,
                ],
            ),
            AversiveKind::Escape => {
                let iti = time("SafeDuration")?;
                let trial_duration = if a.params.contains_key("MaxShock") {
                    time("MaxShock")?
                } else {
                    real(1e9)?
                };
                spec(
                    "Escape",
                    [("trial_duration", trial_duration), ("iti", iti), magnitude],
                )
            }
        })
    }

    fn trial_based(&self, t: &TrialBased, scope: Option<&Scope>) -> Result<Value> {
        let time = |key: &str, unit_key: &str| -> Result<Option<Value>> {
            let value = match t.params.get(key) {
                None => return Ok(None),
                Some(TrialParam::Float(v)) => *v,
                Some(TrialParam::Int(v)) => *v as f64,
                Some(other) => return Err(config(format!("{key} must be a time, got {other:?}"))),
            };
            let unit = match t.params.get(unit_key) {
                Some(TrialParam::Str(unit)) => Some(unit.as_str()),
                _ => None,
            };
            self.time(value, unit).map(Some)
        };
        let nested = |key: &str| match t.params.get(key) {
            None => Ok(Value::Null),
            Some(TrialParam::Schedule(s)) => self.expr(s, scope),
            Some(other) => Err(config(format!("{key} must be a schedule, got {other:?}"))),
        };
        // The schedule of an error and the duration of its timeout.
        let error = |key: &str| error_outcome(key, nested(key)?);
        let zero = real(0.0)?;

        match t.trial_type.as_str() {
            "MTS" => {
                if t.params.contains_key("samples") {
                    return Err(unrepresentable(
                        "MTS(samples=...) describes trial structure, not a running schedule",
                    ));
                }
                let correction = mts_correction(t.params.get("correction"))?;
                let comparisons = match t.params.get("comparisons") {
                    Some(TrialParam::Int(n)) => Value::from(*n),
                    Some(TrialParam::Float(f)) => Value::from(integer(*f)?),
                    _ => return Err(config("MTS requires a 'comparisons' parameter")),
                };
                let iti = time("ITI", "ITI_unit")?.unwrap_or_else(|| zero.clone());
                let sample = time("delay", "delay_unit")?.unwrap_or(zero);
                let choice = match time("limitedHold", "limitedHoldUnit")? {
                    Some(choice) => choice,
                    None => real(5.0)?,
                };
                // In this order: each nested schedule takes the next seed.
                let consequence = nested("consequence")?;
                let (incorrect, incorrect_duration) = error("incorrect")?;
                Ok(spec(
                    "MatchingToSample",
                    [
                        ("n_comparisons", comparisons),
                        ("sample_duration", sample),
                        ("choice_timeout", choice),
                        ("consequence", consequence),
                        ("incorrect", incorrect),
                        ("incorrect_duration", incorrect_duration),
                        ("iti", iti),
                        ("seed", next_seed(scope)?),
                        ("correction", correction),
                    ],
                ))
            }
            "GoNoGo" => {
                if t.params.contains_key("limitedHold") {
                    return Err(config(
                        "GoNoGo LH: the engine bounds the response by responseWindow only",
                    ));
                }
                let window = time("responseWindow", "responseWindowUnit")?
                    .ok_or_else(|| config("GoNoGo requires a 'responseWindow' parameter"))?;
                // In this order: each nested schedule takes the next seed.
                let consequence = nested("consequence")?;
                let (miss, miss_duration) = error("incorrect")?;
                let (false_alarm, false_alarm_duration) = error("falseAlarm")?;
                Ok(spec(
                    "GoNoGo",
                    [
                        ("go_probability", real(0.5)?),
                        ("response_window", window),
                        ("iti", time("ITI", "ITI_unit")?.unwrap_or(zero)),
                        ("correct_go_schedule", consequence),
                        ("miss", miss),
                        ("miss_duration", miss_duration),
                        ("false_alarm", false_alarm),
                        ("false_alarm_duration", false_alarm_duration),
                        ("seed", next_seed(scope)?),
                    ],
                ))
            }
            other => Err(config(format!("unknown trial type {other:?}"))),
        }
    }
}

/// Split the spec of `incorrect` or `falseAlarm` into a schedule and the
/// duration of a timeout: `FT t` after an error is a timeout of `t`, not a
/// schedule of reinforcement. The other time schedules, which would
/// reinforce errors by the clock, and an `FT` inside another schedule are
/// rejected.
fn error_outcome(key: &str, schedule: Value) -> Result<(Value, Value)> {
    if schedule["type"] == "FT" {
        let interval = &schedule["params"]["interval"];
        if interval.as_f64().is_some_and(|t| t <= 0.0) {
            return Err(config(format!(
                "{key}: FT requires interval > 0, got {interval}"
            )));
        }
        return Ok((Value::Null, interval.clone()));
    }
    if has_time_schedule(&schedule) {
        return Err(config(format!(
            "{key}: a time schedule after an error is a timeout, and only a plain FT \
             gives its duration, as in {key}=FT10s"
        )));
    }
    Ok((schedule, Value::Null))
}

/// Whether `schedule`, or a schedule inside it, is a time schedule.
fn has_time_schedule(schedule: &Value) -> bool {
    matches!(schedule["type"].as_str(), Some("FT" | "VT" | "RT"))
        || ["inner", "overall", "unit"]
            .iter()
            .filter_map(|key| schedule["params"].get(*key))
            .any(has_time_schedule)
}

fn unresolved(name: &str) -> BridgeError {
    config(format!(
        "unresolved reference {name:?}; call contingency_dsl::expand_bindings first"
    ))
}

fn stimulus_names(count: usize) -> Value {
    (0..count).map(|i| Value::from(format!("s{i}"))).collect()
}

fn pair(name: &str, components: Vec<Value>) -> Result<[Value; 2]> {
    <[Value; 2]>::try_from(components).map_err(|c| {
        config(format!(
            "{name} requires exactly 2 components, got {}",
            c.len()
        ))
    })
}

/// A 1-based component number or a name, as a `Concurrent` key.
fn operandum(reference: &DirRef) -> String {
    match reference {
        DirRef::Index(i) => format!("c{}", i - 1),
        DirRef::Name(name) => name.clone(),
    }
}

fn overlay(
    c: &Compound,
    components: Vec<Value>,
    params: &BTreeMap<String, CombinatorParamValue>,
) -> Result<Value> {
    let [mut base, punisher] = pair("Overlay", components)?;
    let target = match params.get("target") {
        None => "all",
        Some(CombinatorParamValue::Raw(JsonValue::String(s))) => s.as_str(),
        Some(_) => return Err(config("unsupported Overlay target value")),
    };
    match target {
        "all" => Ok(spec("Overlay", [("base", base), ("punisher", punisher)])),
        "changeover" => {
            // The runtime of Conc(..., PUNISH(changeover)=P).
            if !matches!(&c.components[0], ScheduleExpr::Compound(b) if b.combinator == Combinator::Conc)
            {
                return Err(config("Overlay target=changeover requires a Conc baseline"));
            }
            let params = base["params"]
                .as_object_mut()
                .ok_or_else(|| config("Overlay baseline has no params"))?;
            if params.contains_key("punish_changeover") || params.contains_key("punish_directional")
            {
                return Err(config(
                    "Overlay target=changeover over a Conc that already punishes changeovers \
                     (PUNISH(changeover) or PUNISH(x->y)) is ambiguous",
                ));
            }
            params.insert("punish_changeover".to_string(), punisher);
            Ok(base)
        }
        other => Err(unrepresentable(format!("Overlay target {other:?}"))),
    }
}

/// `MTS(...) LH10s` means `MTS(..., LH=10s)`. `None` when the held schedule
/// is not a trial.
fn fold_trial_based_lh(lh: &LimitedHold) -> Result<Option<TrialBased>> {
    let inner = match lh.inner.as_ref() {
        ScheduleExpr::LimitedHold(inner) => fold_trial_based_lh(inner)?,
        ScheduleExpr::TrialBased(t) => Some(t.clone()),
        _ => None,
    };
    let Some(mut trial) = inner else {
        return Ok(None);
    };
    if trial.params.contains_key("limitedHold") {
        return Err(config(format!(
            "{} has more than one LH; write one",
            trial.trial_type
        )));
    }
    trial
        .params
        .insert("limitedHold".into(), TrialParam::Float(lh.hold_duration));
    if let Some(unit) = &lh.time_unit {
        trial
            .params
            .insert("limitedHoldUnit".into(), TrialParam::Str(unit.clone()));
    }
    Ok(Some(trial))
}

/// The spec form of `correction`, `Null` when disabled.
fn mts_correction(param: Option<&TrialParam>) -> Result<Value> {
    let Some(param) = param else {
        return Ok(Value::Null);
    };
    if let TrialParam::Json(JsonValue::Object(map)) = param {
        match (map.get("mode"), map.get("limit")) {
            (Some(JsonValue::String(m)), _) if m == "disabled" => return Ok(Value::Null),
            (Some(JsonValue::String(m)), _) if m == "unlimited" => {
                return Ok(serde_json::json!({"mode": "unlimited"}))
            }
            (Some(JsonValue::String(m)), Some(JsonValue::Int(limit)))
                if m == "bounded" && *limit >= 1 =>
            {
                return Ok(serde_json::json!({"mode": "bounded", "limit": limit}))
            }
            _ => {}
        }
    }
    Err(config(format!(
        "MTS correction: unsupported value {param:?}"
    )))
}

// -----------------------------------------------------------------------------
// PUNISH schedules: JSON → syntax tree
// -----------------------------------------------------------------------------
//
// The parser keeps the schedules of PUNISH(...) as the JSON that
// `contingency_dsl::expr_to_json` writes. `expr_from_json` is its inverse
// for operant schedules.

type Object = BTreeMap<String, JsonValue>;

fn malformed(what: &str) -> BridgeError {
    config(format!("malformed PUNISH schedule: {what}"))
}

fn object(value: &JsonValue) -> Result<&Object> {
    match value {
        JsonValue::Object(map) => Ok(map),
        _ => Err(malformed("expected an object")),
    }
}

fn field<'a>(map: &'a Object, key: &str) -> Result<&'a JsonValue> {
    map.get(key).ok_or_else(|| malformed(key))
}

fn entries<'a>(map: &'a Object, key: &str) -> Result<&'a [JsonValue]> {
    match map.get(key) {
        None => Ok(&[]),
        Some(JsonValue::Array(items)) => Ok(items),
        Some(_) => Err(malformed(key)),
    }
}

fn opt<'a>(map: &'a Object, key: &str) -> Option<&'a JsonValue> {
    map.get(key).filter(|v| **v != JsonValue::Null)
}

fn opt_f64(map: &Object, key: &str) -> Result<Option<f64>> {
    match opt(map, key) {
        None => Ok(None),
        Some(JsonValue::Float(f)) => Ok(Some(*f)),
        Some(JsonValue::Int(i)) => Ok(Some(*i as f64)),
        Some(_) => Err(malformed(key)),
    }
}

fn req_f64(map: &Object, key: &str) -> Result<f64> {
    opt_f64(map, key)?.ok_or_else(|| malformed(key))
}

fn opt_i64(map: &Object, key: &str) -> Result<Option<i64>> {
    match opt(map, key) {
        None => Ok(None),
        Some(JsonValue::Int(i)) => Ok(Some(*i)),
        Some(_) => Err(malformed(key)),
    }
}

fn opt_string(map: &Object, key: &str) -> Result<Option<String>> {
    match opt(map, key) {
        None => Ok(None),
        Some(JsonValue::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(malformed(key)),
    }
}

fn req_string(map: &Object, key: &str) -> Result<String> {
    opt_string(map, key)?.ok_or_else(|| malformed(key))
}

fn dir_ref_from_json(value: &JsonValue) -> Result<DirRef> {
    match value {
        JsonValue::Int(i) => Ok(DirRef::Index(*i)),
        JsonValue::String(s) => Ok(DirRef::Name(s.clone())),
        _ => Err(malformed("component reference")),
    }
}

fn payload_from_json(value: &JsonValue) -> Result<NumericPayload> {
    let map = object(value)?;
    Ok(NumericPayload {
        value: req_f64(map, "value")?,
        time_unit: opt_string(map, "time_unit")?,
    })
}

fn boxed_from_json(map: &Object, key: &str) -> Result<Box<ScheduleExpr>> {
    Ok(Box::new(expr_from_json(field(map, key)?)?))
}

fn expr_from_json(value: &JsonValue) -> Result<ScheduleExpr> {
    let map = object(value)?;
    let ty = req_string(map, "type")?;
    let mut expr = match ty.as_str() {
        "Atomic" => ScheduleExpr::Atomic(atomic_from_json(map)?),
        "Special" => ScheduleExpr::Special(Special {
            kind: match req_string(map, "kind")?.as_str() {
                "EXT" => SpecialKind::Ext,
                "CRF" => SpecialKind::Crf,
                _ => return Err(malformed("kind")),
            },
        }),
        "Compound" => ScheduleExpr::Compound(compound_from_json(map)?),
        "Modifier" => ScheduleExpr::Modifier(modifier_from_json(map)?),
        "LimitedHold" => ScheduleExpr::LimitedHold(LimitedHold {
            hold_duration: req_f64(map, "hold_duration")?,
            inner: boxed_from_json(map, "inner")?,
            time_unit: opt_string(map, "time_unit")?,
        }),
        "SecondOrder" => ScheduleExpr::SecondOrder(SecondOrder {
            overall: slot_from_json(field(map, "overall")?)?,
            unit: slot_from_json(field(map, "unit")?)?,
        }),
        "IdentifierRef" => ScheduleExpr::IdentifierRef(IdentifierRef {
            name: req_string(map, "name")?,
        }),
        "AversiveSchedule" => ScheduleExpr::AversiveSchedule(aversive_from_json(map)?),
        "TrialBased" | "MTS" => ScheduleExpr::TrialBased(trial_from_json(map, &ty)?),
        "AdjustingSchedule" => {
            let optional = |key: &str| opt(map, key).map(payload_from_json).transpose();
            ScheduleExpr::AdjustingSchedule(AdjustingSchedule {
                adj_target: req_string(map, "adj_target")?,
                adj_start: payload_from_json(field(map, "adj_start")?)?,
                adj_step: payload_from_json(field(map, "adj_step")?)?,
                adj_min: optional("adj_min")?,
                adj_max: optional("adj_max")?,
            })
        }
        "InterlockingSchedule" => ScheduleExpr::InterlockingSchedule(InterlockingSchedule {
            interlock_r0: opt_i64(map, "interlock_R0")?.ok_or_else(|| malformed("interlock_R0"))?,
            interlock_t: payload_from_json(field(map, "interlock_T")?)?,
        }),
        "AnnotatedSchedule" => expr_from_json(field(map, "expr")?)?,
        other => return Err(malformed(other)),
    };

    // The serializer writes wrappers onto the schedule they wrap. The
    // grammar fixes their order: LH, then TO, then ResponseCost.
    if !matches!(expr, ScheduleExpr::TrialBased(_)) {
        if let Some(hold_duration) = opt_f64(map, "limitedHold")? {
            expr = ScheduleExpr::LimitedHold(LimitedHold {
                hold_duration,
                inner: Box::new(expr),
                time_unit: opt_string(map, "limitedHoldUnit")?,
            });
        }
    }
    if let Some(timeout) = opt(map, "timeout") {
        let timeout = object(timeout)?;
        expr = ScheduleExpr::TimeoutWrapped(TimeoutWrapped {
            inner: Box::new(expr),
            timeout: Timeout {
                duration: req_f64(timeout, "duration")?,
                duration_unit: opt_string(timeout, "durationUnit")?,
                reset_on_response: matches!(
                    timeout.get("resetOnResponse"),
                    Some(JsonValue::Bool(true))
                ),
            },
        });
    }
    if let Some(cost) = opt(map, "responseCost") {
        let cost = object(cost)?;
        expr = ScheduleExpr::ResponseCostWrapped(ResponseCostWrapped {
            inner: Box::new(expr),
            response_cost: ResponseCost {
                amount: req_f64(cost, "amount")?,
                unit: req_string(cost, "unit")?,
            },
        });
    }
    let annotations: Vec<Annotation> = entries(map, "annotations")?
        .iter()
        .map(annotation_from_json)
        .collect::<Result<_>>()?;
    if !annotations.is_empty() {
        expr = ScheduleExpr::Annotated(Box::new(AnnotatedSchedule { expr, annotations }));
    }
    Ok(expr)
}

fn atomic_from_json(map: &Object) -> Result<Atomic> {
    let code = |key: &str| req_string(map, key);
    let (dist, domain) = (code("dist")?, code("domain")?);
    Ok(Atomic {
        schedule_type: ScheduleType {
            distribution: Distribution::ALL
                .into_iter()
                .find(|d| dist == d.code().to_string())
                .ok_or_else(|| malformed("dist"))?,
            domain: Domain::ALL
                .into_iter()
                .find(|d| domain == d.code().to_string())
                .ok_or_else(|| malformed("domain"))?,
        },
        value: req_f64(map, "value")?,
        time_unit: opt_string(map, "time_unit")?,
    })
}

fn slot_from_json(value: &JsonValue) -> Result<SecondOrderSlot> {
    match expr_from_json(value)? {
        ScheduleExpr::Atomic(a) => Ok(SecondOrderSlot::Atomic(a)),
        ScheduleExpr::IdentifierRef(r) => Ok(SecondOrderSlot::Ref(r.name)),
        _ => Err(malformed("second-order slot")),
    }
}

fn compound_from_json(map: &Object) -> Result<Compound> {
    let scalar = |p: &JsonValue| {
        payload_from_json(p).map(|n| CompoundParam {
            value: n.value,
            time_unit: n.time_unit,
        })
    };
    let mut params = BTreeMap::new();
    if let Some(raw) = opt(map, "params") {
        for (key, value) in object(raw)? {
            let param = match value {
                JsonValue::Object(_) if key == "PUNISH" => {
                    CombinatorParamValue::Punish(PunishParam {
                        payload: value.clone(),
                    })
                }
                JsonValue::Object(m) if m.contains_key("directional") => {
                    let directional = entries(m, "directional")?
                        .iter()
                        .map(|entry| {
                            let entry = object(entry)?;
                            Ok(DirectionalEntry {
                                from_ref: dir_ref_from_json(field(entry, "from")?)?,
                                to_ref: dir_ref_from_json(field(entry, "to")?)?,
                                value: req_f64(entry, "value")?,
                                time_unit: opt_string(entry, "time_unit")?,
                            })
                        })
                        .collect::<Result<_>>()?;
                    CombinatorParamValue::Directional(DirectionalCOD {
                        base: opt(m, "base").map(scalar).transpose()?,
                        directional,
                    })
                }
                JsonValue::Object(_) => CombinatorParamValue::Scalar(scalar(value)?),
                other => CombinatorParamValue::Raw(other.clone()),
            };
            params.insert(key.clone(), param);
        }
    }
    Ok(Compound {
        combinator: Combinator::from_keyword(&req_string(map, "combinator")?)
            .ok_or_else(|| malformed("combinator"))?,
        components: entries(map, "components")?
            .iter()
            .map(expr_from_json)
            .collect::<Result<_>>()?,
        params: Some(params).filter(|p| !p.is_empty()),
    })
}

fn modifier_from_json(map: &Object) -> Result<Modifier> {
    let kind = match req_string(map, "modifier")?.as_str() {
        "DRL" => ModifierKind::Drl,
        "DRH" => ModifierKind::Drh,
        "DRO" => ModifierKind::Dro,
        "PR" => ModifierKind::Pr,
        "Repeat" => ModifierKind::Repeat,
        "Pctl" => ModifierKind::Pctl,
        "Lag" => ModifierKind::Lag,
        _ => return Err(malformed("modifier")),
    };
    let inner = match opt(map, "inner") {
        Some(inner) => Some(Box::new(expr_from_json(inner)?)),
        None => None,
    };
    Ok(Modifier {
        kind,
        value: opt_f64(map, "value")?,
        time_unit: opt_string(map, "time_unit")?,
        inner,
        pr_step: opt_string(map, "pr_step")?,
        pr_start: opt_f64(map, "pr_start")?,
        pr_increment: opt_f64(map, "pr_increment")?,
        pr_ratio: opt_f64(map, "pr_ratio")?,
        pctl_target: opt_string(map, "pctl_target")?,
        pctl_rank: opt_i64(map, "pctl_rank")?,
        pctl_window: opt_i64(map, "pctl_window")?,
        pctl_dir: opt_string(map, "pctl_dir")?,
        length: opt_i64(map, "length")?,
    })
}

fn aversive_from_json(map: &Object) -> Result<AversiveSchedule> {
    let kind = match req_string(map, "kind")?.as_str() {
        "Sidman" => AversiveKind::Sidman,
        "DiscrimAv" => AversiveKind::DiscrimAv,
        "Escape" => AversiveKind::Escape,
        _ => return Err(malformed("kind")),
    };
    let params = object(field(map, "params")?)?
        .iter()
        .map(|(key, value)| {
            let param = match value {
                JsonValue::String(s) => AversiveParam::Str(s.clone()),
                other => AversiveParam::Numeric(payload_from_json(other)?),
            };
            Ok((key.clone(), param))
        })
        .collect::<Result<_>>()?;
    Ok(AversiveSchedule { kind, params })
}

fn trial_from_json(map: &Object, ty: &str) -> Result<TrialBased> {
    // The declaration form MTS(samples=...) nests its parameters.
    let (trial_type, source) = if ty == "MTS" {
        ("MTS".to_string(), object(field(map, "params")?)?)
    } else {
        (req_string(map, "trial_type")?, map)
    };
    let mut params = BTreeMap::new();
    for (key, value) in source {
        let param = match key.as_str() {
            // The node itself and the wrappers around it.
            "type" | "trial_type" | "timeout" | "responseCost" | "annotations" => continue,
            "consequence" | "incorrect" | "falseAlarm" => {
                TrialParam::Schedule(Box::new(expr_from_json(value)?))
            }
            _ => match value {
                JsonValue::Int(i) => TrialParam::Int(*i),
                JsonValue::Float(f) => TrialParam::Float(*f),
                JsonValue::String(s) => TrialParam::Str(s.clone()),
                other => TrialParam::Json(other.clone()),
            },
        };
        params.insert(key.clone(), param);
    }
    Ok(TrialBased { trial_type, params })
}

fn annotation_from_json(value: &JsonValue) -> Result<Annotation> {
    let map = object(value)?;
    let convert = |v: &JsonValue| match v {
        JsonValue::String(s) => AnnotationValue::Str(s.clone()),
        JsonValue::Int(i) => AnnotationValue::Int(*i),
        JsonValue::Float(f) => AnnotationValue::Float(*f),
        other => AnnotationValue::Json(other.clone()),
    };
    let params = match opt(map, "params") {
        Some(raw) => Some(
            object(raw)?
                .iter()
                .map(|(key, v)| (key.clone(), convert(v)))
                .collect(),
        ),
        None => None,
    };
    Ok(Annotation {
        keyword: req_string(map, "keyword")?,
        positional: opt(map, "positional").map(convert),
        params,
        label: opt_string(map, "label")?,
    })
}
