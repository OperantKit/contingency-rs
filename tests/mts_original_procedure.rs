//! `MatchingToSample` run as Cumming & Berryman (1961) ran it.
//!
//! The procedure of Cumming, W. W., & Berryman, R. (1961). Some data on
//! matching behavior in the pigeon. *Journal of the Experimental Analysis
//! of Behavior, 4*(3), 281-284. <https://doi.org/10.1901/jeab.1961.4-281>
//! (pp. 281-282):
//!
//! * a trial starts with the standard (sample) on the center key, and a
//!   response to it presents the comparisons on the side keys
//!   (`observing_response`);
//! * while the comparisons are lit, a further response to the center key
//!   has no effect, nor have responses to unlit keys
//!   (`ignore_noncomparison_responses`);
//! * a matching choice operates the magazine for 3 s, a nonmatching
//!   choice darkens the chamber for 3 s, and the 25 s intertrial interval
//!   starts at the end of either (`consequence_duration`,
//!   `incorrect_duration`);
//! * the comparisons stay lit until a choice: there is no limit on the
//!   choice latency (`unlimited_choice`);
//! * each of the 12 conditions of their Table 1 — the sample hue, the
//!   nonmatching hue and the side of the matching key — is presented once
//!   per randomized block (`shuffle_positions: false` with the 12
//!   conditions as trial types).

use serde_json::{json, Value};

use contingency::schedules::{MatchingToSample, TrialType};
use contingency::spec::from_spec;
use contingency::types::MetaValue;
use contingency::{ResponseEvent, Schedule};

/// The 12 stimulus conditions of Table 1 (left, right comparison).
fn table_1() -> Value {
    let rows = [
        ("red", "blue", "red"),
        ("red", "red", "blue"),
        ("red", "green", "red"),
        ("red", "red", "green"),
        ("blue", "red", "blue"),
        ("blue", "blue", "red"),
        ("blue", "green", "blue"),
        ("blue", "blue", "green"),
        ("green", "red", "green"),
        ("green", "green", "red"),
        ("green", "blue", "green"),
        ("green", "green", "blue"),
    ];
    Value::Array(
        rows.iter()
            .map(|(sample, left, right)| {
                json!({"sample": sample, "correct": sample, "comparisons": [left, right]})
            })
            .collect(),
    )
}

fn original_params() -> Value {
    json!({
        "n_comparisons": 2,
        "observing_response": true,
        "ignore_noncomparison_responses": true,
        "consequence_duration": 3.0,
        "incorrect_duration": 3.0,
        "unlimited_choice": true,
        "iti": 25.0,
        "seed": 3,
        "trial_types": table_1(),
        "shuffle_positions": false,
    })
}

fn build(params: Value) -> Box<dyn Schedule> {
    from_spec(&json!({"type": "MatchingToSample", "params": params})).unwrap()
}

fn original() -> Box<dyn Schedule> {
    build(original_params())
}

fn state_str(sched: &dyn Schedule, key: &str) -> String {
    match sched.state().get(key).unwrap() {
        MetaValue::Str(v) => v.clone(),
        other => panic!("not a string: {other:?}"),
    }
}

fn state_int(sched: &dyn Schedule, key: &str) -> i64 {
    match sched.state().get(key).unwrap() {
        MetaValue::Int(v) => *v,
        other => panic!("not an int: {other:?}"),
    }
}

fn phase(sched: &dyn Schedule) -> String {
    state_str(sched, "phase")
}

fn press(sched: &mut dyn Schedule, op: &str, t: f64) -> contingency::Outcome {
    sched.step(t, Some(&ResponseEvent::on(op, t))).unwrap()
}

fn wrong_operandum(sched: &dyn Schedule) -> &'static str {
    if state_str(sched, "correct_operandum") == "choice_0" {
        "choice_1"
    } else {
        "choice_0"
    }
}

#[test]
fn comparisons_appear_only_after_a_response_to_the_sample() {
    let mut m = original();
    m.step(0.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "sample");
    // No response to the sample for 7 s: the comparisons stay off.
    for t in [1.0, 2.0, 5.0, 7.0] {
        m.step(t, None).unwrap();
        assert_eq!(phase(m.as_ref()), "sample", "t = {t}");
    }
    // A response to a comparison key before the comparisons are lit has
    // no effect.
    let out = press(m.as_mut(), "choice_0", 7.0);
    assert!(!out.reinforced);
    assert!(!out.meta.contains_key("trial_outcome"));
    assert_eq!(phase(m.as_ref()), "sample");
    press(m.as_mut(), "sample", 7.5);
    assert_eq!(phase(m.as_ref()), "choice");
}

#[test]
fn a_response_to_the_center_key_during_the_choice_has_no_effect() {
    let mut m = original();
    press(m.as_mut(), "sample", 1.0);
    for (op, t) in [
        ("sample", 2.0),
        ("sample", 2.5),
        ("main", 3.0),
        ("choice_2", 3.5),
    ] {
        let out = press(m.as_mut(), op, t);
        assert!(!out.reinforced, "{op}");
        assert!(!out.meta.contains_key("trial_outcome"), "{op}");
        assert_eq!(phase(m.as_ref()), "choice", "{op}");
    }
    let right = state_str(m.as_ref(), "correct_operandum");
    let out = press(m.as_mut(), &right, 4.0);
    assert!(out.reinforced);
}

#[test]
fn the_iti_starts_after_the_3_s_reinforcement() {
    let mut m = original();
    press(m.as_mut(), "sample", 1.0);
    let right = state_str(m.as_ref(), "correct_operandum");
    let out = press(m.as_mut(), &right, 5.0);
    assert!(out.reinforced);
    assert_eq!(out.reinforcer.unwrap().time, 5.0);
    assert_eq!(phase(m.as_ref()), "consequence");
    m.step(7.9, None).unwrap();
    assert_eq!(phase(m.as_ref()), "consequence");
    m.step(8.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "iti");
    m.step(32.9, None).unwrap();
    assert_eq!(phase(m.as_ref()), "iti");
    assert_eq!(state_int(m.as_ref(), "trial_index"), 0);
    m.step(33.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "sample");
    assert_eq!(state_int(m.as_ref(), "trial_index"), 1);
}

#[test]
fn the_iti_starts_after_the_3_s_blackout() {
    let mut m = original();
    press(m.as_mut(), "sample", 1.0);
    let wrong = wrong_operandum(m.as_ref());
    let out = press(m.as_mut(), wrong, 5.0);
    assert!(!out.reinforced);
    assert_eq!(
        out.meta.get("trial_outcome"),
        Some(&MetaValue::Str("incorrect".into()))
    );
    m.step(32.9, None).unwrap();
    assert_eq!(phase(m.as_ref()), "iti");
    m.step(33.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "sample");
}

#[test]
fn consequence_and_blackout_durations_may_differ() {
    let mut params = original_params();
    params["consequence_duration"] = json!(4.0);
    params["incorrect_duration"] = json!(10.0);
    let mut m = build(params);
    press(m.as_mut(), "sample", 0.0);
    let right = state_str(m.as_ref(), "correct_operandum");
    press(m.as_mut(), &right, 1.0);
    m.step(29.9, None).unwrap();
    assert_eq!(phase(m.as_ref()), "iti");
    m.step(30.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "sample");
    press(m.as_mut(), "sample", 31.0);
    let wrong = wrong_operandum(m.as_ref());
    press(m.as_mut(), wrong, 32.0);
    m.step(66.9, None).unwrap();
    assert_eq!(phase(m.as_ref()), "iti");
    m.step(67.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "sample");
}

#[test]
fn responses_during_the_consequence_have_no_effect() {
    let mut m = original();
    press(m.as_mut(), "sample", 1.0);
    let right = state_str(m.as_ref(), "correct_operandum");
    press(m.as_mut(), &right, 5.0);
    for op in ["sample", "choice_0", "choice_1"] {
        let out = press(m.as_mut(), op, 6.0);
        assert!(!out.reinforced);
        assert_eq!(phase(m.as_ref()), "consequence");
    }
}

#[test]
fn the_comparisons_stay_lit_until_a_choice() {
    let mut m = original();
    press(m.as_mut(), "sample", 1.0);
    for t in [10.0, 100.0, 10_000.0] {
        let out = m.step(t, None).unwrap();
        assert!(!out.meta.contains_key("trial_outcome"));
        assert_eq!(phase(m.as_ref()), "choice", "t = {t}");
    }
    let right = state_str(m.as_ref(), "correct_operandum");
    assert!(press(m.as_mut(), &right, 10_001.0).reinforced);
}

#[test]
fn each_condition_of_table_1_is_presented_once_per_block_with_its_sides() {
    let mut m = original();
    let mut t = 0.0;
    let mut seen = Vec::new();
    for _ in 0..24 {
        press(m.as_mut(), "sample", t);
        let index = state_int(m.as_ref(), "current_type_index") as usize;
        let positions = m.state().get("current_positions").unwrap().clone();
        let table = table_1();
        let listed: Vec<String> = table[index]["comparisons"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        assert_eq!(positions, MetaValue::StrList(listed));
        seen.push(index);
        let right = state_str(m.as_ref(), "correct_operandum");
        press(m.as_mut(), &right, t + 1.0);
        t += 1.0 + 3.0 + 25.0;
        m.step(t, None).unwrap();
    }
    for block in seen.chunks(12) {
        let mut sorted = block.to_vec();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..12).collect::<Vec<_>>());
    }
}

#[test]
fn the_defaults_keep_the_timed_sample_and_the_choice_limit() {
    let mut m = build(json!({
        "n_comparisons": 2,
        "sample_duration": 2.0,
        "choice_timeout": 5.0,
        "iti": 25.0,
        "seed": 3,
    }));
    m.step(0.0, None).unwrap();
    m.step(2.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "choice");
    // Without `ignore_noncomparison_responses` any other operandum ends
    // the trial as incorrect, and the ITI starts at the choice.
    let out = press(m.as_mut(), "sample", 3.0);
    assert_eq!(
        out.meta.get("trial_outcome"),
        Some(&MetaValue::Str("incorrect".into()))
    );
    m.step(27.9, None).unwrap();
    assert_eq!(phase(m.as_ref()), "iti");
    m.step(28.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "sample");
}

#[test]
fn a_timeout_starts_the_blackout_before_the_iti() {
    let mut m = build(json!({
        "n_comparisons": 2,
        "choice_timeout": 5.0,
        "incorrect_duration": 3.0,
        "iti": 10.0,
        "seed": 3,
    }));
    m.step(0.0, None).unwrap();
    let out = m.step(6.0, None).unwrap();
    assert_eq!(
        out.meta.get("trial_outcome"),
        Some(&MetaValue::Str("incorrect".into()))
    );
    m.step(17.9, None).unwrap();
    assert_eq!(phase(m.as_ref()), "iti");
    m.step(18.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "choice");
}

#[test]
fn reset_returns_to_the_sample_awaiting_its_response() {
    let mut m = original();
    press(m.as_mut(), "sample", 1.0);
    m.reset();
    m.step(0.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "sample");
    m.step(50.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "sample");
}

#[test]
fn bad_original_procedure_specs_are_rejected() {
    let cases = [
        json!({"n_comparisons": 2, "observing_response": true, "sample_duration": 2.0}),
        json!({"n_comparisons": 2, "consequence_duration": -1.0}),
        json!({"n_comparisons": 2, "incorrect_duration": "3"}),
        json!({"n_comparisons": 2, "unlimited_choice": true, "choice_timeout": 5.0}),
        json!({"n_comparisons": 2, "observing_response": 1}),
        json!({"n_comparisons": 2, "shuffle_positions": "no"}),
    ];
    for params in cases {
        let r = from_spec(&json!({"type": "MatchingToSample", "params": params.clone()}));
        assert!(r.is_err(), "accepted {params}");
    }
}

#[test]
fn a_correct_choice_left_unreinforced_by_the_consequence_starts_the_iti_at_once() {
    let mut params = original_params();
    params["consequence"] = json!({"type": "FR", "params": {"n": 2}});
    let mut m = build(params);
    press(m.as_mut(), "sample", 0.0);
    let right = state_str(m.as_ref(), "correct_operandum");
    let out = press(m.as_mut(), &right, 1.0);
    assert!(!out.reinforced);
    assert_eq!(out.meta.get("phase"), Some(&MetaValue::Str("iti".into())));
    m.step(25.9, None).unwrap();
    assert_eq!(phase(m.as_ref()), "iti");
    m.step(26.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "sample");
    // The second correct choice completes FR 2: 3 s of reinforcement.
    press(m.as_mut(), "sample", 27.0);
    let right = state_str(m.as_ref(), "correct_operandum");
    let out = press(m.as_mut(), &right, 28.0);
    assert!(out.reinforced);
    assert_eq!(phase(m.as_ref()), "consequence");
    m.step(55.9, None).unwrap();
    assert_eq!(phase(m.as_ref()), "iti");
    m.step(56.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "sample");
}

#[test]
fn fixed_positions_without_trial_types_are_rejected() {
    let r = from_spec(&json!({"type": "MatchingToSample", "params": {
        "n_comparisons": 2, "shuffle_positions": false}}));
    assert!(r.is_err());
}

// One order of the trial types, repeated through the session
// (`reshuffle_blocks: false`).

/// Run `n` trials of `original_params` timing from `t0`, each ended by a
/// correct choice, and return the trial type and the comparison positions
/// of each.
fn run_trials(m: &mut dyn Schedule, n: usize, t0: f64) -> Vec<(usize, MetaValue)> {
    let mut t = t0;
    let mut seen = Vec::new();
    for _ in 0..n {
        press(m, "sample", t);
        seen.push((
            state_int(m, "current_type_index") as usize,
            m.state().get("current_positions").unwrap().clone(),
        ));
        let right = state_str(m, "correct_operandum");
        press(m, &right, t + 1.0);
        t += 1.0 + 3.0 + 25.0;
        m.step(t, None).unwrap();
    }
    seen
}

fn order(seen: &[(usize, MetaValue)]) -> Vec<usize> {
    seen.iter().map(|(index, _)| *index).collect()
}

fn repeated_params() -> Value {
    let mut params = original_params();
    params["reshuffle_blocks"] = json!(false);
    params
}

#[test]
fn the_order_of_the_first_block_is_repeated_through_the_session() {
    // 140 trials a day: 11 blocks of 12 and 8 trials of the next.
    let seen = order(&run_trials(build(repeated_params()).as_mut(), 140, 0.0));
    let mut sorted = seen[..12].to_vec();
    sorted.sort_unstable();
    assert_eq!(sorted, (0..12).collect::<Vec<_>>());
    for (trial, index) in seen.iter().enumerate() {
        assert_eq!(*index, seen[trial % 12], "trial {trial}");
    }
}

#[test]
fn by_default_each_block_is_shuffled_anew() {
    let seen = run_trials(original().as_mut(), 36, 0.0);
    let blocks = order(&seen);
    assert_ne!(blocks[..12], blocks[12..24]);
    assert_ne!(blocks[12..24], blocks[24..]);
    let mut params = original_params();
    params["reshuffle_blocks"] = json!(true);
    assert_eq!(run_trials(build(params).as_mut(), 36, 0.0), seen);
    // The first block does not depend on the setting.
    let repeated = run_trials(build(repeated_params()).as_mut(), 12, 0.0);
    assert_eq!(repeated, seen[..12]);
}

#[test]
fn reset_starts_the_repeated_order_from_its_beginning() {
    let mut m = build(repeated_params());
    let first = run_trials(m.as_mut(), 24, 0.0);
    m.reset();
    run_trials(m.as_mut(), 5, 0.0);
    m.reset();
    assert_eq!(run_trials(m.as_mut(), 24, 0.0), first);
}

#[test]
fn a_longer_table_lists_each_trial_type_several_times() {
    // 84 trials, each of the 12 conditions seven times.
    let rows = table_1();
    let table: Vec<Value> = (0..84)
        .map(|i| rows.as_array().unwrap()[i % 12].clone())
        .collect();
    let mut params = repeated_params();
    params["trial_types"] = Value::Array(table);
    let seen = order(&run_trials(build(params).as_mut(), 252, 0.0));
    let mut sorted = seen[..84].to_vec();
    sorted.sort_unstable();
    assert_eq!(sorted, (0..84).collect::<Vec<_>>());
    assert_eq!(seen[..84], seen[84..168]);
    assert_eq!(seen[..84], seen[168..]);
}

#[test]
fn the_positions_are_still_shuffled_on_each_trial() {
    let mut params = repeated_params();
    params["shuffle_positions"] = json!(true);
    let seen = run_trials(build(params).as_mut(), 60, 0.0);
    let index = order(&seen);
    assert!((12..60).all(|trial| index[trial] == index[trial % 12]));
    assert!((12..60).any(|trial| seen[trial].1 != seen[trial % 12].1));
}

#[test]
fn a_correction_trial_does_not_use_up_a_place_in_the_repeated_order() {
    let mut params = repeated_params();
    params["correction"] = json!({"mode": "unlimited"});
    let mut m = build(params);
    let first = order(&run_trials(m.as_mut(), 12, 0.0));
    let mut t = 12.0 * 29.0;
    press(m.as_mut(), "sample", t);
    let wrong = wrong_operandum(m.as_ref());
    press(m.as_mut(), wrong, t + 1.0);
    t += 29.0;
    m.step(t, None).unwrap();
    // The repeat of the first trial, then the rest of the order.
    assert_eq!(order(&run_trials(m.as_mut(), 12, t)), first);
}

#[test]
fn probe_trials_keep_their_places_in_the_repeated_order() {
    let types = table_1();
    let mut params = repeated_params();
    params["trial_types"] = Value::Array(types.as_array().unwrap()[..8].to_vec());
    params["probe_trial_types"] = Value::Array(types.as_array().unwrap()[8..].to_vec());
    let seen = order(&run_trials(build(params).as_mut(), 36, 0.0));
    assert_eq!(seen[..12], seen[12..24]);
    assert_eq!(seen[..12], seen[24..]);
    assert!(seen[..12].iter().any(|index| *index >= 8));
}

#[test]
fn a_repeated_order_without_trial_types_is_rejected() {
    for params in [
        json!({"n_comparisons": 2, "reshuffle_blocks": false}),
        json!({"n_comparisons": 2, "reshuffle_blocks": "no", "trial_types": table_1()}),
    ] {
        let r = from_spec(&json!({"type": "MatchingToSample", "params": params.clone()}));
        assert!(r.is_err(), "accepted {params}");
    }
}

#[test]
fn the_builder_takes_the_setting_before_or_after_the_trial_types() {
    let types = || -> Vec<TrialType> {
        (0..8)
            .map(|i| TrialType::new(format!("s{i}"), "a", ["a", "b"]))
            .collect()
    };
    let base = || MatchingToSample::new(2, 0.0, 5.0, None, None, 0.0, Some(0)).unwrap();
    let blocks = |mut m: MatchingToSample| -> Vec<String> {
        (0..24)
            .map(|trial| {
                let t = f64::from(trial);
                m.step(t, None).unwrap();
                let sample = m.current_sample().unwrap().to_string();
                let right = m.correct_operandum().to_string();
                press(&mut m, &right, t);
                sample
            })
            .collect()
    };
    let after = blocks(
        base()
            .with_trial_types(Some(types()), None)
            .unwrap()
            .with_reshuffled_blocks(false),
    );
    assert_eq!(after[..8], after[8..16]);
    assert_eq!(after[..8], after[16..]);
    let before = blocks(
        base()
            .with_reshuffled_blocks(false)
            .with_trial_types(Some(types()), None)
            .unwrap(),
    );
    assert_eq!(before, after);
    let reshuffled = blocks(base().with_trial_types(Some(types()), None).unwrap());
    assert_eq!(reshuffled[..8], after[..8]);
    assert_ne!(reshuffled[..8], reshuffled[8..16]);
}
