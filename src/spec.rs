//! Schedule spec → runtime [`Schedule`] builder.
//!
//! A *schedule spec* is the JSON object that the conformance fixtures
//! store under `"schedule"`:
//!
//! ```json
//! {"type": "FR", "params": {"n": 5}}
//! ```
//!
//! [`from_spec`] is the single mapping from that object to a boxed
//! [`Schedule`]. It mirrors `build_schedule_from_spec` in contingency-py
//! (`contingency.conformance.spec`) and accepts the same 37 `type` tags:
//! the 36 schedule classes plus `CRF` (an alias for `FR 1`).
//!
//! # Rules
//!
//! * `type` is case-sensitive. `params` may be omitted or `null` when a
//!   type takes no parameters (`CRF`, `EXT`).
//! * Nested schedules use the same `{"type", "params"}` shape. An
//!   optional nested schedule may be absent or `null`; both mean "none".
//! * Integer parameters (`n`, `n_intervals`, `seed`, `response_count`,
//!   `frco`, `rank`, `window`, `initial_ratio`, `n_comparisons`, and the
//!   `start` / `step_size` of a progressive ratio, `length` of a Lag)
//!   must be JSON integers;
//!   `5.0` is rejected.
//! * Times are unitless reals in the engine's clock unit.
//! * `Percentile.target` accepts only `"irt"`; `AdjustingSchedule.target`
//!   accepts only `"ratio"` and `"interval"`. `Percentile.direction`
//!   defaults to `"above"`.
//! * `LimitedHold.inner` must be `FI`, `VI`, or `RI` (the armable
//!   schedules).
//! * `Concurrent` optionally takes `cod_directional`, an array of
//!   `{"from", "to", "cod"}` objects (a repeated pair is rejected), and
//!   `punish`, an object of operandum to schedule spec; both are passed
//!   to [`Concurrent::with_extensions`]. Changeover punishment is either
//!   `punish_changeover` (one schedule spec shared by every changeover
//!   direction) or `punish_directional` (an array of
//!   `{"from", "to", "schedule"}` objects); giving both is rejected.
//!   They are passed to [`Concurrent::with_changeover_punishment`].
//!   The components keep the order the JSON object lists them in (it
//!   decides which component wins a tie on one tick). This needs the
//!   `std` feature; a build without `std` reads an object's keys in
//!   ascending order.
//! * `Multiple` and `Mixed` optionally take `component_duration` (components change
//!   every that many time units instead of after each reinforcement;
//!   [`Multiple::with_component_duration`]) and `order`, `"cyclic"`
//!   (default) or `"random"` ([`Multiple::with_random_order`]); `seed`
//!   pins the random order and is rejected with the cyclic order.
//!   `reinforcer_duration`, a number or an array with one number per
//!   component, stops the clocks while a reinforcer is presented
//!   ([`Multiple::with_reinforcer_duration`]).
//! * `ProbabilisticReversal` takes `iti` and optionally the other fields
//!   of [`ReversalConfig`] under their names, except that the omission
//!   rule is the boolean `omission_resets_count` (default `false`,
//!   [`OmissionRule::KeepCount`]).
//!
//! Every malformed spec — unknown type, missing or mistyped parameter —
//! returns [`ContingencyError::Config`]; parameter values that the
//! schedule constructors reject surface their own `Config` error.
//!
//! # Example
//!
//! ```
//! use contingency::spec::from_spec;
//! use contingency::{ResponseEvent, Schedule};
//!
//! let spec = serde_json::json!({"type": "FR", "params": {"n": 2}});
//! let mut schedule = from_spec(&spec).unwrap();
//! let ev = ResponseEvent::new(0.5);
//! assert!(!schedule.step(0.5, Some(&ev)).unwrap().reinforced);
//! let ev = ResponseEvent::new(1.0);
//! assert!(schedule.step(1.0, Some(&ev)).unwrap().reinforced);
//! ```

#[allow(unused_imports)]
use crate::prelude::*;

use alloc::collections::BTreeMap;
use core::cell::RefCell;

use serde_json::{Map, Value};

use crate::json::{self, shown};
use crate::schedules::{
    arithmetic, crf, geometric, richardson_roberts, AdjustingSchedule, AdjustingTarget,
    Alternative, Chained, ChangeoverPunish, Concurrent, Conjunctive, Correction, DeltaP,
    DiscriminatedAvoidance, DroMode, Escape, GoNoGo, InterlockingSchedule, Interpolate, Lag,
    LimitedHold, MatchingToSample, Mixed, Multiple, Overlay, Percentile, PercentileDirection,
    PercentileTarget, ProgressiveRatio, ResponseCost, SecondOrder, Sidman, Tandem, Timeout, Timing,
    TrialType, DRH, DRL, DRO, EXT, FI, FR, FT, RI, RR, RT, VI, VR, VT,
};
use crate::schedules::{OmissionRule, ProbabilisticReversal, ReversalConfig};
use crate::{ContingencyError, Result, Schedule};

const CHANGEOVER_FORMS_CONFLICT: &str =
    "\"punish_changeover\" and \"punish_directional\" cannot both be given";

/// Every `type` tag that [`from_spec`] accepts, in the order of the
/// spec tables (atomic, wrappers, differential, compound, progressive
/// and adjusting, aversive, trial-based).
pub const SPEC_TYPES: [&str; 39] = [
    "FR",
    "CRF",
    "EXT",
    "VR",
    "RR",
    "FI",
    "VI",
    "RI",
    "FT",
    "VT",
    "RT",
    "DeltaP",
    "LimitedHold",
    "Timeout",
    "ResponseCost",
    "DRO",
    "DRL",
    "DRH",
    "Percentile",
    "Lag",
    "Concurrent",
    "Alternative",
    "Conjunctive",
    "Multiple",
    "Mixed",
    "Chained",
    "Tandem",
    "Interpolate",
    "Overlay",
    "SecondOrder",
    "ProgressiveRatio",
    "InterlockingSchedule",
    "AdjustingSchedule",
    "Sidman",
    "DiscriminatedAvoidance",
    "Escape",
    "MatchingToSample",
    "GoNoGo",
    "ProbabilisticReversal",
];

/// Build a boxed [`Schedule`] from a schedule spec
/// (`{"type": ..., "params": {...}}`).
///
/// # Errors
///
/// Returns [`ContingencyError::Config`] when the spec is not an object,
/// names an unknown `type`, lacks a required parameter, carries a
/// parameter of the wrong JSON type, or holds a value the schedule's
/// constructor rejects.
pub fn from_spec(spec: &Value) -> Result<Box<dyn Schedule>> {
    // Every spec stands after the specs around it, so in reverse order what is
    // inside a schedule is built before it.
    let mut specs = vec![spec];
    let mut next = 0;
    while let Some(&around) = specs.get(next) {
        specs.extend(specs_inside(around));
        next += 1;
    }
    let built = Built::default();
    for &inside in specs[1..].iter().rev() {
        let schedule = build(inside, &built);
        built.borrow_mut().insert(inside, schedule);
    }
    build(spec, &built)
}

/// Build a boxed [`Schedule`] from the JSON text of a schedule spec.
///
/// Schedules can nest as deep as memory allows. `serde_json` stops reading
/// at 128 levels, and drops a value on the call stack.
///
/// # Errors
///
/// Returns [`ContingencyError::Config`] when the text is not JSON, and for
/// what [`from_spec`] rejects.
pub fn from_spec_str(json: &str) -> Result<Box<dyn Schedule>> {
    let spec = json::read(json).map_err(|e| config(format!("invalid JSON: {e}")))?;
    from_spec(&spec)
}

/// The schedules built so far, and the errors, until the schedule around them
/// asks for them.
type Built = RefCell<BTreeMap<*const Value, Result<Box<dyn Schedule>>>>;

fn is_spec(value: &Value) -> bool {
    value.get("type").is_some_and(Value::is_string)
}

/// The specs in the parameters of `spec`, without those inside them. A limited
/// hold builds its interval schedule itself ([`build_limited_hold`]).
fn specs_inside(spec: &Value) -> Vec<&Value> {
    let mut found = Vec::new();
    if spec.get("type").and_then(Value::as_str) == Some("LimitedHold") {
        return found;
    }
    let mut look: Vec<&Value> = spec.get("params").into_iter().collect();
    while let Some(value) = look.pop() {
        match value {
            Value::Object(map) => look.extend(map.values().filter(|v| !is_spec(v))),
            Value::Array(list) => look.extend(list.iter().filter(|v| !is_spec(v))),
            _ => continue,
        }
        match value {
            Value::Object(map) => found.extend(map.values().filter(|v| is_spec(v))),
            Value::Array(list) => found.extend(list.iter().filter(|v| is_spec(v))),
            _ => {}
        }
    }
    found
}

/// Build the schedule of `spec`; what is inside it is in `built`.
fn build(spec: &Value, built: &Built) -> Result<Box<dyn Schedule>> {
    let obj = spec.as_object().ok_or_else(|| {
        config(format!(
            "schedule spec must be an object, got {}",
            shown(spec)
        ))
    })?;
    let ty = obj
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| config("schedule spec requires a string \"type\"".to_string()))?;
    let empty = Map::new();
    let params = match obj.get("params") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(m)) => m,
        Some(other) => {
            return Err(config(format!(
                "{ty}: \"params\" must be an object, got {}",
                shown(other)
            )))
        }
    };
    let p = Params {
        ty,
        map: params,
        built,
    };
    match ty {
        "Timeout" | "ResponseCost" => build_wrapper(&p),
        "Concurrent" => build_concurrent(&p),
        "Alternative" | "Conjunctive" | "Interpolate" | "Overlay" | "SecondOrder" => build_pair(&p),
        "Multiple" | "Mixed" | "Chained" | "Tandem" => build_list(&p),
        "MatchingToSample" => build_matching_to_sample(&p),
        "GoNoGo" => build_go_no_go(&p),
        _ => build_leaf(&p),
    }
}

// -----------------------------------------------------------------------------
// One function per group of types
// -----------------------------------------------------------------------------

/// A type that holds no other schedule (a `LimitedHold` holds an atomic one).
fn build_leaf(p: &Params<'_>) -> Result<Box<dyn Schedule>> {
    let ty = p.ty;
    let schedule: Box<dyn Schedule> = match ty {
        "FR" => Box::new(FR::new(p.req_u64("n")?)?),
        "CRF" => Box::new(crf()),
        "EXT" => Box::new(EXT::new()),
        "VR" => Box::new(VR::new(
            p.req_f64("mean")?,
            p.opt_usize("n_intervals")?.unwrap_or(12),
            p.opt_u64("seed")?,
        )?),
        "RR" => Box::new(RR::new(p.req_f64("probability")?, p.opt_u64("seed")?)?),
        "FI" => Box::new(build_fi(p)?),
        "VI" => Box::new(build_vi(p)?),
        "RI" => Box::new(build_ri(p)?),
        "FT" => Box::new(build_ft(p)?),
        "VT" => Box::new(build_vt(p)?),
        "RT" => Box::new(build_rt(p)?),
        "DeltaP" => Box::new(DeltaP::new(
            p.req_f64("interval")?,
            p.req_f64("p_r")?,
            p.req_f64("p_nor")?,
            p.opt_u64("seed")?,
        )?),
        "LimitedHold" => build_limited_hold(p, p.req_spec_value("inner")?, p.req_f64("hold")?)?,
        "DRO" => {
            let mode = match p.opt_str("dro_type")?.unwrap_or("resetting") {
                "resetting" => DroMode::Resetting,
                "momentary" => DroMode::Momentary,
                other => return Err(p.bad_value("dro_type", other)),
            };
            Box::new(DRO::new(p.req_f64("interval")?, mode)?)
        }
        "DRL" => Box::new(DRL::new(p.req_f64("interval")?)?),
        "DRH" => Box::new(DRH::new(
            p.req_u32("response_count")?,
            p.req_f64("time_window")?,
        )?),
        "Percentile" => {
            let target = match p.req_str("target")? {
                "irt" => PercentileTarget::Irt,
                other => return Err(p.bad_value("target", other)),
            };
            let direction = match p.opt_str("direction")?.unwrap_or("above") {
                "above" => PercentileDirection::Above,
                "below" => PercentileDirection::Below,
                other => return Err(p.bad_value("direction", other)),
            };
            let rank = u8::try_from(p.req_u64("rank")?)
                .map_err(|_| config(format!("{ty}: \"rank\" must be in 0..=100")))?;
            Box::new(Percentile::new(
                target,
                rank,
                p.req_usize("window")?,
                direction,
            )?)
        }
        "Lag" => Box::new(Lag::new(
            p.req_usize("n")?,
            p.opt_usize("length")?.unwrap_or(1),
        )?),
        "ProgressiveRatio" => {
            let step_fn = match p.req_str("step")? {
                "arithmetic" => arithmetic(
                    p.opt_u32("start")?.unwrap_or(1),
                    p.opt_u32("step_size")?.unwrap_or(1),
                )?,
                "geometric" => geometric(
                    p.opt_u32("start")?.unwrap_or(1),
                    p.opt_f64("ratio")?.unwrap_or(2.0),
                )?,
                "richardson_roberts" => richardson_roberts(),
                other => return Err(p.bad_value("step", other)),
            };
            Box::new(ProgressiveRatio::new(step_fn))
        }
        "InterlockingSchedule" => Box::new(InterlockingSchedule::new(
            p.req_u64("initial_ratio")?,
            p.req_f64("decay_time")?,
        )?),
        "AdjustingSchedule" => {
            let target = match p.req_str("target")? {
                "ratio" => AdjustingTarget::Ratio,
                "interval" => AdjustingTarget::Interval,
                other => return Err(p.bad_value("target", other)),
            };
            Box::new(AdjustingSchedule::new(
                target,
                p.req_f64("start")?,
                p.req_f64("step")?,
                p.opt_f64("minimum")?,
                p.opt_f64("maximum")?,
            )?)
        }
        "Sidman" => Box::new(Sidman::new(
            p.req_f64("shock_shock_interval")?,
            p.req_f64("response_shock_interval")?,
            p.opt_f64("shock_magnitude")?.unwrap_or(1.0),
        )?),
        "DiscriminatedAvoidance" => Box::new(DiscriminatedAvoidance::new(
            p.req_f64("warning_duration")?,
            p.req_f64("iti")?,
            p.opt_f64("shock_magnitude")?.unwrap_or(1.0),
        )?),
        "Escape" => Box::new(Escape::new(
            p.req_f64("trial_duration")?,
            p.req_f64("iti")?,
            p.opt_f64("shock_magnitude")?.unwrap_or(1.0),
        )?),
        "ProbabilisticReversal" => Box::new(ProbabilisticReversal::new(p.req_reversal_config()?)?),
        _ => return Err(unknown_type(ty)),
    };
    Ok(schedule)
}

/// `Timeout` or `ResponseCost`.
fn build_wrapper(p: &Params<'_>) -> Result<Box<dyn Schedule>> {
    let ty = p.ty;
    let schedule: Box<dyn Schedule> = match ty {
        "Timeout" => Box::new(Timeout::new(
            p.req_schedule("inner")?,
            p.req_f64("duration")?,
            p.opt_bool("reset_on_response")?.unwrap_or(false),
        )?),
        "ResponseCost" => Box::new(
            ResponseCost::new(
                p.req_schedule("inner")?,
                p.req_f64("amount")?,
                p.opt_str("unit")?.unwrap_or("token").to_string(),
                p.opt_f64("initial_balance")?,
            )?
            .with_payoff(p.opt_f64("payoff")?.unwrap_or(0.0))?
            .with_floor_at_zero(p.opt_bool("floor_at_zero")?.unwrap_or(false))?,
        ),
        _ => return Err(unknown_type(ty)),
    };
    Ok(schedule)
}

/// `Concurrent`.
fn build_concurrent(p: &Params<'_>) -> Result<Box<dyn Schedule>> {
    let ty = p.ty;
    let schedule: Box<dyn Schedule> = match ty {
        "Concurrent" => {
            let mut components: IndexMap<String, Box<dyn Schedule>> = IndexMap::default();
            for (key, cspec) in p.req_object("components")? {
                components.insert(key.clone(), p.nested("components", cspec)?);
            }
            let punish = match p.opt_object("punish")? {
                None => None,
                Some(map) => {
                    let mut out: IndexMap<String, Box<dyn Schedule>> = IndexMap::default();
                    for (key, pspec) in map {
                        out.insert(key.clone(), p.nested("punish", pspec)?);
                    }
                    Some(out)
                }
            };
            let changeover = match (
                p.get("punish_changeover").filter(|v| !v.is_null()),
                p.get("punish_directional").filter(|v| !v.is_null()),
            ) {
                (Some(_), Some(_)) => {
                    return Err(config(format!("{ty}: {CHANGEOVER_FORMS_CONFLICT}")));
                }
                (Some(cspec), None) => {
                    Some(ChangeoverPunish::All(p.nested("punish_changeover", cspec)?))
                }
                (None, Some(_)) => Some(ChangeoverPunish::Directional(
                    p.req_punish_directional("punish_directional")?,
                )),
                (None, None) => None,
            };
            let conc = Concurrent::with_extensions(
                components,
                p.opt_f64("cod")?.unwrap_or(0.0),
                p.opt_u32("frco")?.unwrap_or(0),
                p.opt_cod_directional("cod_directional")?,
                punish,
            )?;
            Box::new(match changeover {
                Some(cp) => conc.with_changeover_punishment(cp)?,
                None => conc,
            })
        }
        _ => return Err(unknown_type(ty)),
    };
    Ok(schedule)
}

/// A type that holds two schedules.
fn build_pair(p: &Params<'_>) -> Result<Box<dyn Schedule>> {
    let ty = p.ty;
    let schedule: Box<dyn Schedule> = match ty {
        "Alternative" => Box::new(Alternative::new(
            p.req_schedule("first")?,
            p.req_schedule("second")?,
        )),
        "Conjunctive" => Box::new(Conjunctive::new(
            p.req_schedule("first")?,
            p.req_schedule("second")?,
        )?),
        "Interpolate" => Box::new(Interpolate::new(
            p.req_schedule("base")?,
            p.req_schedule("probe")?,
            p.req_f64("interval")?,
            p.req_f64("probe_duration")?,
            p.opt_f64("first_probe_at")?,
        )?),
        "Overlay" => Box::new(Overlay::new(
            p.req_schedule("base")?,
            p.req_schedule("punisher")?,
        )?),
        "SecondOrder" => Box::new(SecondOrder::new(
            p.req_schedule("overall")?,
            p.req_schedule("unit")?,
        )),
        _ => return Err(unknown_type(ty)),
    };
    Ok(schedule)
}

/// How the components of `Multiple` and `Mixed` alternate.
struct AlternationParams {
    component_duration: Option<f64>,
    /// One value for every component, or one per component.
    reinforcer_duration: Option<Vec<f64>>,
    /// `Some(seed)` for the random order.
    random_order: Option<Option<u64>>,
    max_in_a_row: Option<u32>,
    per_session: Option<u32>,
    finish_delay: bool,
    cancel_unobtained: bool,
    blackout: Option<f64>,
}

fn alternation_params(p: &Params<'_>, components: usize) -> Result<AlternationParams> {
    let ty = p.ty;
    let reinforcer_duration = match p.get("reinforcer_duration") {
        None => None,
        Some(v) => {
            let durations = match (v.as_f64(), v.as_array()) {
                (Some(duration), _) => Some(vec![duration; components]),
                (None, Some(list)) => list.iter().map(Value::as_f64).collect(),
                (None, None) => None,
            };
            Some(durations.ok_or_else(|| {
                p.wrong_type("reinforcer_duration", "a number or an array of numbers", v)
            })?)
        }
    };
    let seed = p.opt_u64("seed")?;
    let random_order = match p.opt_str("order")?.unwrap_or("cyclic") {
        "cyclic" if seed.is_some() => {
            return Err(config(format!("{ty}.seed needs order \"random\"")))
        }
        "cyclic" => None,
        "random" => Some(seed),
        other => {
            return Err(config(format!(
                "{ty}.order must be \"cyclic\" or \"random\", got {other:?}"
            )))
        }
    };
    Ok(AlternationParams {
        component_duration: p.opt_f64("component_duration")?,
        reinforcer_duration,
        random_order,
        max_in_a_row: p.opt_u32("max_in_a_row")?,
        per_session: p.opt_u32("per_session")?,
        finish_delay: is_second(p, "at_end", ["cut", "finish"])?,
        blackout: p.opt_f64("blackout")?,
        cancel_unobtained: is_second(p, "unobtained", ["keep", "cancel"])?,
    })
}

/// Whether `key` names the second of two `choices`. The first is the
/// default.
fn is_second(p: &Params<'_>, key: &str, choices: [&str; 2]) -> Result<bool> {
    match p.opt_str(key)? {
        None => Ok(false),
        Some(value) if value == choices[0] => Ok(false),
        Some(value) if value == choices[1] => Ok(true),
        Some(other) => Err(config(format!(
            "{}.{key} must be {:?} or {:?}, got {other:?}",
            p.ty, choices[0], choices[1]
        ))),
    }
}

fn build_multiple(p: &Params<'_>) -> Result<Multiple> {
    let mut mult = Multiple::new(
        p.req_schedule_list("components")?,
        p.opt_str_vec("stimuli")?,
    )?;
    let params = alternation_params(p, mult.n_components())?;
    if let Some(duration) = params.component_duration {
        mult = mult.with_component_duration(duration)?;
    }
    if let Some(durations) = params.reinforcer_duration {
        mult = mult.with_reinforcer_durations(durations)?;
    }
    if let Some(seed) = params.random_order {
        mult = mult.with_random_order(seed);
    }
    if let Some(max) = params.max_in_a_row {
        mult = mult.with_max_in_a_row(max)?;
    }
    if let Some(presentations) = params.per_session {
        mult = mult.with_per_session(presentations)?;
    }
    if params.finish_delay {
        mult = mult.with_delay_finished()?;
    }
    if params.cancel_unobtained {
        mult = mult.with_unobtained_cancelled()?;
    }
    if let Some(duration) = params.blackout {
        mult = mult.with_blackout(duration)?;
    }
    Ok(mult)
}

fn build_mixed(p: &Params<'_>) -> Result<Mixed> {
    let mut mixed = Mixed::new(p.req_schedule_list("components")?)?;
    let params = alternation_params(p, mixed.n_components())?;
    if let Some(duration) = params.component_duration {
        mixed = mixed.with_component_duration(duration)?;
    }
    if let Some(durations) = params.reinforcer_duration {
        mixed = mixed.with_reinforcer_durations(durations)?;
    }
    if let Some(seed) = params.random_order {
        mixed = mixed.with_random_order(seed);
    }
    if let Some(max) = params.max_in_a_row {
        mixed = mixed.with_max_in_a_row(max)?;
    }
    if let Some(presentations) = params.per_session {
        mixed = mixed.with_per_session(presentations)?;
    }
    if params.finish_delay {
        mixed = mixed.with_delay_finished()?;
    }
    if params.cancel_unobtained {
        mixed = mixed.with_unobtained_cancelled()?;
    }
    if let Some(duration) = params.blackout {
        mixed = mixed.with_blackout(duration)?;
    }
    Ok(mixed)
}

/// A type that holds a list of schedules.
fn build_list(p: &Params<'_>) -> Result<Box<dyn Schedule>> {
    let ty = p.ty;
    let schedule: Box<dyn Schedule> = match ty {
        "Multiple" => Box::new(build_multiple(p)?),
        "Mixed" => Box::new(build_mixed(p)?),
        "Chained" => Box::new(Chained::new(
            p.req_schedule_list("components")?,
            p.opt_str_vec("stimuli")?,
        )?),
        "Tandem" => Box::new(Tandem::new(p.req_schedule_list("components")?)?),
        _ => return Err(unknown_type(ty)),
    };
    Ok(schedule)
}

/// `MatchingToSample`.
fn build_matching_to_sample(p: &Params<'_>) -> Result<Box<dyn Schedule>> {
    let ty = p.ty;
    let schedule: Box<dyn Schedule> = match ty {
        "MatchingToSample" => {
            // `unlimited_choice: true` keeps the comparisons on until a
            // choice; it cannot be combined with `choice_timeout`.
            let unlimited = p.opt_bool("unlimited_choice")?.unwrap_or(false);
            let choice_timeout = match (unlimited, p.opt_f64("choice_timeout")?) {
                (true, Some(_)) => {
                    return Err(config(
                        "MatchingToSample: unlimited_choice excludes choice_timeout".into(),
                    ))
                }
                (true, None) => f64::INFINITY,
                (false, ct) => ct.unwrap_or(5.0),
            };
            Box::new(
                MatchingToSample::new(
                    p.req_u32("n_comparisons")?,
                    p.opt_f64("sample_duration")?.unwrap_or(0.0),
                    choice_timeout,
                    p.opt_schedule("consequence")?,
                    p.opt_schedule("incorrect")?,
                    p.opt_f64("iti")?.unwrap_or(1.0),
                    p.opt_u64("seed")?,
                )?
                .with_trial_types(
                    p.opt_trial_types("trial_types")?,
                    p.opt_trial_types("probe_trial_types")?,
                )?
                .with_shuffled_positions({
                    let shuffle = p.opt_bool("shuffle_positions")?.unwrap_or(true);
                    if !shuffle && p.get("trial_types").is_none() {
                        return Err(config(
                            "MatchingToSample: shuffle_positions false requires trial_types".into(),
                        ));
                    }
                    shuffle
                })?
                .with_reshuffled_blocks({
                    let reshuffle = p.opt_bool("reshuffle_blocks")?.unwrap_or(true);
                    if !reshuffle && p.get("trial_types").is_none() {
                        return Err(config(
                            "MatchingToSample: reshuffle_blocks false requires trial_types".into(),
                        ));
                    }
                    reshuffle
                })
                .with_correction(p.opt_correction("correction")?)?
                .with_observing_response(p.opt_bool("observing_response")?.unwrap_or(false))?
                .with_retention_interval(p.opt_f64("retention_interval")?.unwrap_or(0.0))?
                .with_noncomparison_responses_ignored(
                    p.opt_bool("ignore_noncomparison_responses")?
                        .unwrap_or(false),
                )
                .with_outcome_durations(
                    p.opt_f64("consequence_duration")?.unwrap_or(0.0),
                    p.opt_f64("incorrect_duration")?.unwrap_or(0.0),
                )?,
            )
        }
        _ => return Err(unknown_type(ty)),
    };
    Ok(schedule)
}

/// `GoNoGo`.
fn build_go_no_go(p: &Params<'_>) -> Result<Box<dyn Schedule>> {
    let ty = p.ty;
    let schedule: Box<dyn Schedule> = match ty {
        "GoNoGo" => Box::new(
            GoNoGo::new(
                p.opt_f64("go_probability")?.unwrap_or(0.5),
                p.opt_f64("response_window")?.unwrap_or(5.0),
                p.opt_f64("iti")?.unwrap_or(5.0),
                p.opt_schedule("correct_go_schedule")?,
                p.opt_schedule("correct_nogo_schedule")?,
                p.opt_schedule("false_alarm")?,
                p.opt_u64("seed")?,
            )?
            .with_miss(p.opt_schedule("miss")?)
            .with_error_durations(
                p.opt_f64("miss_duration")?.unwrap_or(0.0),
                p.opt_f64("false_alarm_duration")?.unwrap_or(0.0),
            )?,
        ),
        _ => return Err(unknown_type(ty)),
    };
    Ok(schedule)
}

// -----------------------------------------------------------------------------
// LimitedHold dispatch
// -----------------------------------------------------------------------------

/// `LimitedHold<S>` is generic over `S: ArmableSchedule`, so the inner
/// spec's type tag picks the concrete type here.
fn build_limited_hold(around: &Params<'_>, inner: &Value, hold: f64) -> Result<Box<dyn Schedule>> {
    let obj = inner.as_object().ok_or_else(|| {
        config(format!(
            "LimitedHold: \"inner\" must be an object, got {}",
            shown(inner)
        ))
    })?;
    let ty = obj
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| config("LimitedHold: \"inner\" requires a string \"type\"".to_string()))?;
    let empty = Map::new();
    let map = match obj.get("params") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(m)) => m,
        Some(other) => {
            return Err(config(format!(
                "{ty}: \"params\" must be an object, got {}",
                shown(other)
            )))
        }
    };
    let p = Params {
        ty,
        map,
        built: around.built,
    };
    match ty {
        "FI" => Ok(Box::new(LimitedHold::new(build_fi(&p)?, hold)?)),
        "VI" => Ok(Box::new(LimitedHold::new(build_vi(&p)?, hold)?)),
        "RI" => Ok(Box::new(LimitedHold::new(build_ri(&p)?, hold)?)),
        other => Err(config(format!(
            "LimitedHold: \"inner\" must be FI, VI, or RI, got {other:?}"
        ))),
    }
}

/// The optional `timing` (`"from_reinforcer"` by default, or
/// `"by_the_clock"`) and `reinforcer_duration` (0 by default) of FI, VI,
/// FT, VT and RT.
fn time_origin(p: &Params<'_>) -> Result<(Timing, f64)> {
    let timing = match p.opt_str("timing")? {
        None => Timing::default(),
        Some(name) => Timing::parse(name).map_err(|_| p.bad_value("timing", name))?,
    };
    Ok((timing, p.opt_f64("reinforcer_duration")?.unwrap_or(0.0)))
}

fn build_ft(p: &Params<'_>) -> Result<FT> {
    let (timing, duration) = time_origin(p)?;
    FT::new(p.req_f64("interval")?)?.with_timing(timing, duration)
}

fn build_vt(p: &Params<'_>) -> Result<VT> {
    let (timing, duration) = time_origin(p)?;
    VT::new(
        p.req_f64("mean_interval")?,
        p.opt_usize("n_intervals")?.unwrap_or(12),
        p.opt_u64("seed")?,
    )?
    .with_timing(timing, duration)
}

fn build_rt(p: &Params<'_>) -> Result<RT> {
    let (timing, duration) = time_origin(p)?;
    RT::new(p.req_f64("mean_interval")?, p.opt_u64("seed")?)?.with_timing(timing, duration)
}

fn build_fi(p: &Params<'_>) -> Result<FI> {
    let (timing, duration) = time_origin(p)?;
    FI::new(p.req_f64("interval")?)?.with_timing(timing, duration)
}

fn build_vi(p: &Params<'_>) -> Result<VI> {
    let (timing, duration) = time_origin(p)?;
    VI::new(
        p.req_f64("mean_interval")?,
        p.opt_usize("n_intervals")?.unwrap_or(12),
        p.opt_u64("seed")?,
    )?
    .with_timing(timing, duration)
}

/// RI has no setting for the origin of its intervals: a spec that asks for
/// one is an error, not ignored.
fn build_ri(p: &Params<'_>) -> Result<RI> {
    if ["timing", "reinforcer_duration"]
        .iter()
        .any(|key| p.get(key).is_some())
    {
        return Err(config(
            "RI: \"timing\" and \"reinforcer_duration\" are not supported".to_string(),
        ));
    }
    RI::new(p.req_f64("mean_interval")?, p.opt_u64("seed")?)
}

// -----------------------------------------------------------------------------
// Parameter access
// -----------------------------------------------------------------------------

fn unknown_type(ty: &str) -> ContingencyError {
    config(format!("unknown schedule type: {ty:?}"))
}

fn config(msg: String) -> ContingencyError {
    ContingencyError::Config(msg)
}

/// A spec's `params` object, tagged with its `type` for error messages.
/// A key holding JSON `null` reads the same as an absent key.
struct Params<'a> {
    ty: &'a str,
    map: &'a Map<String, Value>,
    built: &'a Built,
}

impl<'a> Params<'a> {
    /// The schedule of a spec among the parameters.
    fn nested(&self, key: &str, value: &Value) -> Result<Box<dyn Schedule>> {
        let built = self.built.borrow_mut().remove(&core::ptr::from_ref(value));
        // What is no spec was not built, and building it gives the error.
        let built = built.unwrap_or_else(|| build(value, self.built));
        built.map_err(|e| match e {
            ContingencyError::Config(msg) => config(format!("{}.{key}: {msg}", self.ty)),
            other => other,
        })
    }

    fn get(&self, key: &str) -> Option<&'a Value> {
        match self.map.get(key) {
            None | Some(Value::Null) => None,
            Some(v) => Some(v),
        }
    }

    fn missing(&self, key: &str) -> ContingencyError {
        config(format!("{}: missing required param {key:?}", self.ty))
    }

    fn wrong_type(&self, key: &str, expected: &str, got: &Value) -> ContingencyError {
        config(format!(
            "{}: param {key:?} must be {expected}, got {}",
            self.ty,
            shown(got)
        ))
    }

    fn bad_value(&self, key: &str, got: &str) -> ContingencyError {
        config(format!(
            "{}: unsupported value {got:?} for param {key:?}",
            self.ty
        ))
    }

    fn opt_f64(&self, key: &str) -> Result<Option<f64>> {
        self.get(key)
            .map(|v| {
                v.as_f64()
                    .ok_or_else(|| self.wrong_type(key, "a number", v))
            })
            .transpose()
    }

    fn req_f64(&self, key: &str) -> Result<f64> {
        self.opt_f64(key)?.ok_or_else(|| self.missing(key))
    }

    fn opt_u64(&self, key: &str) -> Result<Option<u64>> {
        self.get(key)
            .map(|v| {
                v.as_u64()
                    .ok_or_else(|| self.wrong_type(key, "a non-negative integer", v))
            })
            .transpose()
    }

    fn req_u64(&self, key: &str) -> Result<u64> {
        self.opt_u64(key)?.ok_or_else(|| self.missing(key))
    }

    fn opt_u32(&self, key: &str) -> Result<Option<u32>> {
        self.opt_u64(key)?
            .map(|x| {
                u32::try_from(x)
                    .map_err(|_| config(format!("{}: param {key:?} out of range: {x}", self.ty)))
            })
            .transpose()
    }

    fn req_u32(&self, key: &str) -> Result<u32> {
        self.opt_u32(key)?.ok_or_else(|| self.missing(key))
    }

    fn opt_usize(&self, key: &str) -> Result<Option<usize>> {
        self.opt_u64(key)?
            .map(|x| {
                usize::try_from(x)
                    .map_err(|_| config(format!("{}: param {key:?} out of range: {x}", self.ty)))
            })
            .transpose()
    }

    fn req_usize(&self, key: &str) -> Result<usize> {
        self.opt_usize(key)?.ok_or_else(|| self.missing(key))
    }

    fn opt_bool(&self, key: &str) -> Result<Option<bool>> {
        self.get(key)
            .map(|v| {
                v.as_bool()
                    .ok_or_else(|| self.wrong_type(key, "a boolean", v))
            })
            .transpose()
    }

    fn opt_str(&self, key: &str) -> Result<Option<&'a str>> {
        self.get(key)
            .map(|v| {
                v.as_str()
                    .ok_or_else(|| self.wrong_type(key, "a string", v))
            })
            .transpose()
    }

    fn req_str(&self, key: &str) -> Result<&'a str> {
        self.opt_str(key)?.ok_or_else(|| self.missing(key))
    }

    fn opt_str_vec(&self, key: &str) -> Result<Option<Vec<String>>> {
        let Some(v) = self.get(key) else {
            return Ok(None);
        };
        let arr = v
            .as_array()
            .ok_or_else(|| self.wrong_type(key, "an array of strings", v))?;
        arr.iter()
            .map(|x| {
                x.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| self.wrong_type(key, "an array of strings", v))
            })
            .collect::<Result<Vec<_>>>()
            .map(Some)
    }

    /// An array of `{sample, correct, comparisons}` objects, as
    /// `MatchingToSample.trial_types` / `probe_trial_types` take.
    fn opt_trial_types(&self, key: &str) -> Result<Option<Vec<TrialType>>> {
        const EXPECTED: &str = "an array of {sample, correct, comparisons} objects";
        let Some(v) = self.get(key) else {
            return Ok(None);
        };
        let arr = v
            .as_array()
            .ok_or_else(|| self.wrong_type(key, EXPECTED, v))?;
        arr.iter()
            .map(|t| {
                let obj = t
                    .as_object()
                    .ok_or_else(|| self.wrong_type(key, EXPECTED, v))?;
                let text = |field: &str| {
                    obj.get(field)
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .ok_or_else(|| self.wrong_type(key, EXPECTED, v))
                };
                let comparisons = obj
                    .get("comparisons")
                    .and_then(Value::as_array)
                    .ok_or_else(|| self.wrong_type(key, EXPECTED, v))?
                    .iter()
                    .map(|c| {
                        c.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| self.wrong_type(key, EXPECTED, v))
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(TrialType::new(
                    text("sample")?,
                    text("correct")?,
                    comparisons,
                ))
            })
            .collect::<Result<Vec<_>>>()
            .map(Some)
    }

    /// `MatchingToSample.correction`: `{"mode": "disabled"}`,
    /// `{"mode": "unlimited"}` or `{"mode": "bounded", "limit": N}` with
    /// `N >= 1`. Absent reads as disabled.
    fn opt_correction(&self, key: &str) -> Result<Correction> {
        const EXPECTED: &str = "{\"mode\": \"disabled\" | \"unlimited\"} or {\"mode\": \"bounded\", \"limit\": N >= 1}";
        let Some(v) = self.get(key) else {
            return Ok(Correction::Disabled);
        };
        let obj = v
            .as_object()
            .ok_or_else(|| self.wrong_type(key, EXPECTED, v))?;
        let mode = obj
            .get("mode")
            .and_then(Value::as_str)
            .ok_or_else(|| self.wrong_type(key, EXPECTED, v))?;
        let allowed: &[&str] = if mode == "bounded" {
            &["mode", "limit"]
        } else {
            &["mode"]
        };
        if obj.keys().any(|k| !allowed.contains(&k.as_str())) {
            return Err(self.wrong_type(key, EXPECTED, v));
        }
        match mode {
            "disabled" => Ok(Correction::Disabled),
            "unlimited" => Ok(Correction::Unlimited),
            "bounded" => {
                let limit = obj
                    .get("limit")
                    .and_then(Value::as_u64)
                    .filter(|n| *n >= 1)
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| self.wrong_type(key, EXPECTED, v))?;
                Ok(Correction::Bounded(limit))
            }
            other => Err(self.bad_value(key, other)),
        }
    }

    /// An array of `{from, to, cod}` objects, as
    /// `Concurrent.cod_directional` takes. A repeated `(from, to)` pair
    /// is rejected.
    fn opt_cod_directional(&self, key: &str) -> Result<Option<IndexMap<(String, String), f64>>> {
        const EXPECTED: &str = "an array of {from, to, cod} objects";
        let Some(v) = self.get(key) else {
            return Ok(None);
        };
        let arr = v
            .as_array()
            .ok_or_else(|| self.wrong_type(key, EXPECTED, v))?;
        let mut out: IndexMap<(String, String), f64> = IndexMap::default();
        for entry in arr {
            let obj = entry
                .as_object()
                .filter(|o| o.len() == 3)
                .ok_or_else(|| self.wrong_type(key, EXPECTED, v))?;
            let text = |field: &str| {
                obj.get(field)
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .ok_or_else(|| self.wrong_type(key, EXPECTED, v))
            };
            let pair = (text("from")?, text("to")?);
            let cod = obj
                .get("cod")
                .and_then(Value::as_f64)
                .ok_or_else(|| self.wrong_type(key, EXPECTED, v))?;
            if out.contains_key(&pair) {
                return Err(config(format!(
                    "{}: param {key:?} repeats the pair ({:?}, {:?})",
                    self.ty, pair.0, pair.1
                )));
            }
            out.insert(pair, cod);
        }
        Ok(Some(out))
    }

    fn req_punish_directional(
        &self,
        key: &str,
    ) -> Result<IndexMap<(String, String), Box<dyn Schedule>>> {
        const EXPECTED: &str = "an array of {from, to, schedule} objects";
        let v = self
            .get(key)
            .ok_or_else(|| config(format!("{}: missing required param {key:?}", self.ty)))?;
        let arr = v
            .as_array()
            .ok_or_else(|| self.wrong_type(key, EXPECTED, v))?;
        let mut out: IndexMap<(String, String), Box<dyn Schedule>> = IndexMap::default();
        for entry in arr {
            let obj = entry
                .as_object()
                .filter(|o| o.len() == 3)
                .ok_or_else(|| self.wrong_type(key, EXPECTED, v))?;
            let text = |field: &str| {
                obj.get(field)
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .ok_or_else(|| self.wrong_type(key, EXPECTED, v))
            };
            let pair = (text("from")?, text("to")?);
            let sspec = obj
                .get("schedule")
                .ok_or_else(|| self.wrong_type(key, EXPECTED, v))?;
            if out.contains_key(&pair) {
                return Err(config(format!(
                    "{}: param {key:?} repeats the pair ({:?}, {:?})",
                    self.ty, pair.0, pair.1
                )));
            }
            out.insert(pair, self.nested(key, sspec)?);
        }
        Ok(out)
    }

    /// The parameters of `ProbabilisticReversal`; only `iti` is required.
    fn req_reversal_config(&self) -> Result<ReversalConfig> {
        let default = ReversalConfig::default();
        let initial_high = match self.opt_u64("initial_high")? {
            None => None,
            Some(side @ (0 | 1)) => Some(side as u8),
            Some(other) => return Err(self.bad_value("initial_high", &other.to_string())),
        };
        let omission_rule = if self.opt_bool("omission_resets_count")?.unwrap_or(false) {
            OmissionRule::ResetCount
        } else {
            OmissionRule::KeepCount
        };
        Ok(ReversalConfig {
            high_probability: self
                .opt_f64("high_probability")?
                .unwrap_or(default.high_probability),
            low_probability: self
                .opt_f64("low_probability")?
                .unwrap_or(default.low_probability),
            criterion: self.opt_u32("criterion")?.unwrap_or(default.criterion),
            max_reversals: self.opt_u32("max_reversals")?,
            iti: self.req_f64("iti")?,
            choice_timeout: self.opt_f64("choice_timeout")?,
            nonreinforcement_timeout: self.opt_f64("nonreinforcement_timeout")?.unwrap_or(0.0),
            omission_timeout: self.opt_f64("omission_timeout")?.unwrap_or(0.0),
            omission_rule,
            initial_high,
            seed: self.opt_u64("seed")?,
        })
    }

    fn opt_object(&self, key: &str) -> Result<Option<&'a Map<String, Value>>> {
        self.get(key)
            .map(|v| {
                v.as_object()
                    .ok_or_else(|| self.wrong_type(key, "an object of schedule specs", v))
            })
            .transpose()
    }

    fn req_object(&self, key: &str) -> Result<&'a Map<String, Value>> {
        let v = self.get(key).ok_or_else(|| self.missing(key))?;
        v.as_object()
            .ok_or_else(|| self.wrong_type(key, "an object of schedule specs", v))
    }

    fn req_spec_value(&self, key: &str) -> Result<&'a Value> {
        self.get(key).ok_or_else(|| self.missing(key))
    }

    fn req_schedule(&self, key: &str) -> Result<Box<dyn Schedule>> {
        self.nested(key, self.req_spec_value(key)?)
    }

    fn opt_schedule(&self, key: &str) -> Result<Option<Box<dyn Schedule>>> {
        self.get(key).map(|v| self.nested(key, v)).transpose()
    }

    fn req_schedule_list(&self, key: &str) -> Result<Vec<Box<dyn Schedule>>> {
        let v = self.get(key).ok_or_else(|| self.missing(key))?;
        v.as_array()
            .ok_or_else(|| self.wrong_type(key, "an array of schedule specs", v))?
            .iter()
            .map(|c| self.nested(key, c))
            .collect()
    }
}
