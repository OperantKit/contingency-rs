//! Tests for `Schedule::state` — the observable position of compound
//! schedules after the last step.

use serde_json::{json, Value};

use contingency::spec::from_spec;
use contingency::types::MetaValue;
use contingency::{ResponseEvent, Schedule};

fn build(spec: Value) -> Box<dyn Schedule> {
    from_spec(&spec).unwrap_or_else(|e| panic!("from_spec({spec}) failed: {e}"))
}

fn respond(schedule: &mut dyn Schedule, now: f64) {
    let ev = ResponseEvent::on("main", now);
    schedule.step(now, Some(&ev)).unwrap();
}

fn get(schedule: &dyn Schedule, key: &str) -> Option<MetaValue> {
    schedule.state().get(key).cloned()
}

fn fr(n: u64) -> Value {
    json!({"type": "FR", "params": {"n": n}})
}

#[test]
fn atomic_schedules_report_no_state() {
    let s = build(fr(3));
    assert!(s.state().is_empty());
}

#[test]
fn sequences_report_the_active_component() {
    for ty in ["Multiple", "Chained", "Tandem", "Mixed"] {
        let mut s = build(json!({"type": ty, "params": {"components": [fr(1), fr(2)]}}));
        assert_eq!(
            get(s.as_ref(), "active_index"),
            Some(MetaValue::Int(0)),
            "{ty}"
        );
        respond(s.as_mut(), 1.0);
        assert_eq!(
            get(s.as_ref(), "active_index"),
            Some(MetaValue::Int(1)),
            "{ty}"
        );
        respond(s.as_mut(), 2.0);
        respond(s.as_mut(), 3.0);
        assert_eq!(
            get(s.as_ref(), "active_index"),
            Some(MetaValue::Int(0)),
            "{ty}"
        );
        respond(s.as_mut(), 4.0);
        s.reset();
        assert_eq!(
            get(s.as_ref(), "active_index"),
            Some(MetaValue::Int(0)),
            "{ty}"
        );
    }
}

#[test]
fn second_order_reports_unit_completions() {
    let mut s = build(json!({"type": "SecondOrder", "params": {"overall": fr(3), "unit": fr(2)}}));
    assert_eq!(get(s.as_ref(), "unit_completions"), Some(MetaValue::Int(0)));
    for i in 1..=4 {
        respond(s.as_mut(), f64::from(i));
    }
    assert_eq!(get(s.as_ref(), "unit_completions"), Some(MetaValue::Int(2)));
    s.reset();
    assert_eq!(get(s.as_ref(), "unit_completions"), Some(MetaValue::Int(0)));
}

#[test]
fn timeout_reports_whether_a_timeout_runs() {
    let mut s = build(json!({"type": "Timeout", "params": {"inner": fr(1), "duration": 5.0}}));
    assert_eq!(get(s.as_ref(), "in_timeout"), Some(MetaValue::Bool(false)));
    respond(s.as_mut(), 1.0);
    assert_eq!(get(s.as_ref(), "in_timeout"), Some(MetaValue::Bool(true)));
    s.reset();
    assert_eq!(get(s.as_ref(), "in_timeout"), Some(MetaValue::Bool(false)));
}

#[test]
fn response_cost_reports_a_limited_balance_only() {
    let mut s = build(json!({"type": "ResponseCost", "params": {
        "inner": fr(5), "amount": 1.0, "initial_balance": 3.0
    }}));
    assert_eq!(get(s.as_ref(), "balance"), Some(MetaValue::Float(3.0)));
    respond(s.as_mut(), 1.0);
    assert_eq!(get(s.as_ref(), "balance"), Some(MetaValue::Float(2.0)));
    s.reset();
    assert_eq!(get(s.as_ref(), "balance"), Some(MetaValue::Float(3.0)));

    let unlimited =
        build(json!({"type": "ResponseCost", "params": {"inner": fr(5), "amount": 1.0}}));
    assert_eq!(get(unlimited.as_ref(), "balance"), None);
}

#[test]
fn response_cost_spec_payoff_credits_each_reinforcer() {
    // Weiner (1962): one score, -1 per response, +100 per reinforcer.
    let mut s = build(json!({"type": "ResponseCost", "params": {
        "inner": fr(1), "amount": 1.0, "initial_balance": 0.0, "payoff": 100.0
    }}));
    respond(s.as_mut(), 1.0);
    assert_eq!(get(s.as_ref(), "balance"), Some(MetaValue::Float(99.0)));
}

#[test]
fn response_cost_credits_the_reinforcers_of_a_compound_and_of_time() {
    // FR 2 in a Timeout, which answers through the table: -1 at each
    // response, +10 at the reinforcer.
    let mut s = build(json!({"type": "ResponseCost", "params": {
        "inner": {"type": "Timeout", "params": {"inner": fr(2), "duration": 1.0}},
        "amount": 1.0, "initial_balance": 0.0, "payoff": 10.0
    }}));
    let mut seen = Vec::new();
    for t in [1.0, 2.0, 2.5] {
        respond(s.as_mut(), t);
        seen.push(get(s.as_ref(), "balance"));
    }
    assert_eq!(seen, [-1.0, 8.0, 7.0].map(|b| Some(MetaValue::Float(b))));

    // FT 5 reinforces without a response, at no cost.
    let mut s = build(json!({"type": "ResponseCost", "params": {
        "inner": {"type": "FT", "params": {"interval": 5.0}},
        "amount": 1.0, "initial_balance": 0.0, "payoff": 10.0
    }}));
    let reinforced: Vec<bool> = [0.0, 3.0, 5.0, 6.0]
        .iter()
        .map(|&t| s.step(t, None).unwrap().reinforced)
        .collect();
    assert_eq!(reinforced, [false, false, true, false]);
    assert_eq!(get(s.as_ref(), "balance"), Some(MetaValue::Float(10.0)));
}

/// The balances after a response at 1, 2, 3, ...
fn balances(inner: serde_json::Value, operanda: &[&str]) -> Vec<Option<MetaValue>> {
    let mut s = build(json!({"type": "ResponseCost", "params": {
        "inner": inner, "amount": 1.0, "initial_balance": 10.0, "payoff": 100.0
    }}));
    let mut seen = Vec::new();
    for (i, operandum) in operanda.iter().enumerate() {
        let now = (i + 1) as f64;
        let event = ResponseEvent {
            operandum: (*operandum).into(),
            ..ResponseEvent::new(now)
        };
        let _ = s.step(now, Some(&event));
        seen.push(get(s.as_ref(), "balance"));
    }
    seen
}

#[test]
fn response_cost_credits_no_shock_and_no_punisher() {
    let floats = |b: &[f64]| -> Vec<Option<MetaValue>> {
        b.iter().map(|&b| Some(MetaValue::Float(b))).collect()
    };
    // Every response is punished; the third is reinforced too.
    let overlay = json!({"type": "Overlay", "params": {"base": fr(3), "punisher": fr(1)}});
    assert_eq!(balances(overlay, &["main"; 3]), floats(&[9.0, 8.0, 107.0]));
    let concurrent = json!({"type": "Concurrent", "params": {
        "components": {"L": fr(3), "R": fr(3)}, "punish": {"L": fr(1)}}});
    assert_eq!(balances(concurrent, &["L"; 3]), floats(&[9.0, 8.0, 107.0]));

    let mut s = build(json!({"type": "ResponseCost", "params": {
        "inner": {"type": "Sidman", "params": {
            "shock_shock_interval": 5.0, "response_shock_interval": 20.0}},
        "amount": 1.0, "initial_balance": 10.0, "payoff": 100.0
    }}));
    s.step(0.0, None).unwrap();
    assert!(s.step(5.0, None).unwrap().reinforced);
    assert_eq!(get(s.as_ref(), "balance"), Some(MetaValue::Float(10.0)));
}

#[test]
fn response_cost_of_a_step_that_fails_is_not_taken() {
    // "X" is no operandum: the step fails and can be tried again.
    let concurrent = json!({"type": "Concurrent", "params": {
        "components": {"L": fr(2), "R": fr(2)}}});
    assert_eq!(
        balances(concurrent, &["X", "X", "L"]),
        [10.0, 10.0, 9.0].map(|b| Some(MetaValue::Float(b)))
    );
}

#[test]
fn response_cost_spec_floor_at_zero_stops_the_balance() {
    let spec = |floor: serde_json::Value| {
        json!({"type": "ResponseCost", "params": {
            "inner": fr(1), "amount": 5.0, "initial_balance": 3.0, "floor_at_zero": floor
        }})
    };
    for (floor, expected) in [(true, 0.0), (false, -2.0)] {
        let mut s = build(spec(json!(floor)));
        respond(s.as_mut(), 1.0);
        assert_eq!(
            get(s.as_ref(), "balance"),
            Some(MetaValue::Float(expected)),
            "floor_at_zero = {floor}"
        );
    }
}

#[test]
fn a_boxed_schedule_forwards_its_state() {
    let mut s = build(json!({"type": "Tandem", "params": {"components": [fr(1), fr(2)]}}));
    respond(s.as_mut(), 1.0);
    // `Schedule for Box<T>` is the path the language bindings call.
    let state = <Box<dyn Schedule> as Schedule>::state(&s);
    assert_eq!(state.get("active_index"), Some(&MetaValue::Int(1)));
}

#[test]
fn stateful_atomic_schedules_report_their_position() {
    let mut s = build(json!({"type": "Sidman", "params": {
        "shock_shock_interval": 5.0, "response_shock_interval": 20.0}}));
    assert_eq!(
        get(s.as_ref(), "next_shock_time"),
        Some(MetaValue::Float(5.0))
    );
    respond(s.as_mut(), 1.0);
    assert_eq!(
        get(s.as_ref(), "next_shock_time"),
        Some(MetaValue::Float(21.0))
    );

    let mut s = build(json!({"type": "DiscriminatedAvoidance", "params": {
        "warning_duration": 2.0, "iti": 3.0}}));
    assert_eq!(get(s.as_ref(), "phase"), Some(MetaValue::Str("iti".into())));
    s.step(3.0, None).unwrap();
    assert_eq!(
        get(s.as_ref(), "phase"),
        Some(MetaValue::Str("warning".into()))
    );

    let s = build(json!({"type": "Escape", "params": {"trial_duration": 2.0, "iti": 3.0}}));
    assert_eq!(
        get(s.as_ref(), "phase"),
        Some(MetaValue::Str("shock".into()))
    );

    let mut s = build(json!({"type": "AdjustingSchedule", "params": {
        "target": "ratio", "start": 2.0, "step": 1.0}}));
    assert_eq!(
        get(s.as_ref(), "current_value"),
        Some(MetaValue::Float(2.0))
    );
    respond(s.as_mut(), 1.0);
    respond(s.as_mut(), 2.0);
    assert_eq!(
        get(s.as_ref(), "current_value"),
        Some(MetaValue::Float(3.0))
    );
    s.reset();
    assert_eq!(
        get(s.as_ref(), "current_value"),
        Some(MetaValue::Float(2.0))
    );

    let mut s = build(json!({"type": "InterlockingSchedule", "params": {
        "initial_ratio": 5, "decay_time": 100.0}}));
    assert_eq!(get(s.as_ref(), "response_count"), Some(MetaValue::Int(0)));
    assert_eq!(get(s.as_ref(), "anchor"), None);
    respond(s.as_mut(), 1.0);
    assert_eq!(get(s.as_ref(), "response_count"), Some(MetaValue::Int(1)));
    assert_eq!(get(s.as_ref(), "anchor"), Some(MetaValue::Float(1.0)));

    let mut s = build(json!({"type": "Percentile", "params": {
        "target": "irt", "rank": 50, "window": 3}}));
    assert_eq!(
        get(s.as_ref(), "samples"),
        Some(MetaValue::FloatList(vec![]))
    );
    respond(s.as_mut(), 1.0);
    respond(s.as_mut(), 3.0);
    assert_eq!(
        get(s.as_ref(), "samples"),
        Some(MetaValue::FloatList(vec![2.0]))
    );
}

#[test]
fn trial_based_schedules_report_their_position() {
    let s = build(json!({"type": "MatchingToSample", "params": {"n_comparisons": 3, "seed": 1}}));
    let st = s.state();
    assert_eq!(st.get("phase"), Some(&MetaValue::Str("choice".into())));
    assert_eq!(st.get("trial_index"), Some(&MetaValue::Int(0)));
    assert!(
        matches!(st.get("correct_operandum"), Some(MetaValue::Str(c)) if c.starts_with("choice_"))
    );
    assert_eq!(st.get("current_type_index"), None);

    let s = build(json!({"type": "GoNoGo", "params": {"seed": 1}}));
    let st = s.state();
    assert!(matches!(st.get("phase"), Some(MetaValue::Str(p)) if p == "go" || p == "nogo"));
    assert_eq!(st.get("trial_index"), Some(&MetaValue::Int(0)));
    assert!(matches!(st.get("current_is_go"), Some(MetaValue::Bool(_))));
}

#[test]
fn adjusting_ratio_rounds_the_requirement_half_to_even() {
    // 2.0, 2.5, 3.0, 3.5 -> requirements 2, 2, 3, 4 (Python `round`).
    let mut s = build(json!({"type": "AdjustingSchedule", "params": {
        "target": "ratio", "start": 2.0, "step": 0.5}}));
    let mut reinforced_at = Vec::new();
    for i in 1..=11 {
        let now = i as f64;
        let ev = ResponseEvent::on("main", now);
        if s.step(now, Some(&ev)).unwrap().reinforced {
            reinforced_at.push(i);
        }
    }
    assert_eq!(reinforced_at, vec![2, 4, 7, 11]);
}

#[test]
fn adjusting_ratio_start_of_one_half_rounds_to_zero_and_is_rejected() {
    // Python `round(0.5)` is 0, so contingency-py rejects this start.
    let spec = json!({"type": "AdjustingSchedule", "params": {
        "target": "ratio", "start": 0.5, "step": 1.0}});
    assert!(from_spec(&spec).is_err());
}
