//! The retention interval of delayed matching-to-sample.
//!
//! `retention_interval` is the time from the end of the sample to the
//! onset of the comparisons: the sample is off, the comparisons are not
//! yet on, and responses have no effect (Berryman, Cumming, & Nevin,
//! 1963; White, 1985). It is a phase of its own, `"retention"`, between
//! `"sample"` and `"choice"`.
//!
//! Berryman, R., Cumming, W. W., & Nevin, J. A. (1963). Acquisition of
//! delayed matching in the pigeon. *Journal of the Experimental Analysis
//! of Behavior, 6*(1), 101-107. <https://doi.org/10.1901/jeab.1963.6-101>
//!
//! White, K. G. (1985). Characteristics of forgetting functions in
//! delayed matching to sample. *Journal of the Experimental Analysis of
//! Behavior, 44*(1), 15-34. <https://doi.org/10.1901/jeab.1985.44-15>

use serde_json::{json, Value};

use contingency::spec::from_spec;
use contingency::types::MetaValue;
use contingency::{Outcome, ResponseEvent, Schedule};

/// A spec with `extra` merged over a 2-comparison, 1 s ITI, 3 s choice
/// schedule.
fn build(extra: Value) -> Box<dyn Schedule> {
    let mut params = json!({
        "n_comparisons": 2,
        "choice_timeout": 3.0,
        "iti": 1.0,
        "seed": 7,
    });
    for (k, v) in extra.as_object().unwrap() {
        params[k] = v.clone();
    }
    from_spec(&json!({"type": "MatchingToSample", "params": params})).unwrap()
}

fn state_str(sched: &dyn Schedule, key: &str) -> String {
    match sched.state().get(key).unwrap() {
        MetaValue::Str(v) => v.clone(),
        other => panic!("not a string: {other:?}"),
    }
}

fn phase(sched: &dyn Schedule) -> String {
    state_str(sched, "phase")
}

fn trial_index(sched: &dyn Schedule) -> MetaValue {
    sched.state().get("trial_index").unwrap().clone()
}

fn press(sched: &mut dyn Schedule, op: &str, t: f64) -> Outcome {
    sched.step(t, Some(&ResponseEvent::on(op, t))).unwrap()
}

fn right(sched: &dyn Schedule) -> String {
    state_str(sched, "correct_operandum")
}

fn wrong(sched: &dyn Schedule) -> &'static str {
    if right(sched) == "choice_0" {
        "choice_1"
    } else {
        "choice_0"
    }
}

fn outcome_label(out: &Outcome) -> Option<&str> {
    match out.meta.get("trial_outcome") {
        Some(MetaValue::Str(s)) => Some(s),
        _ => None,
    }
}

#[test]
fn a_timed_sample_is_followed_by_the_retention_interval_and_the_choice() {
    let mut m = build(json!({"sample_duration": 2.0, "retention_interval": 5.0}));
    for (t, expected) in [
        (0.0, "sample"),
        (1.9, "sample"),
        (2.0, "retention"),
        (6.9, "retention"),
        (7.0, "choice"),
    ] {
        m.step(t, None).unwrap();
        assert_eq!(phase(m.as_ref()), expected, "t = {t}");
    }
}

#[test]
fn responses_during_the_retention_interval_have_no_effect() {
    let mut m = build(json!({
        "sample_duration": 1.0,
        "retention_interval": 4.0,
        // Counts every correct choice: a response passed on would show.
        "consequence": {"type": "FR", "params": {"n": 2}},
        "incorrect": {"type": "FR", "params": {"n": 1}},
    }));
    m.step(0.0, None).unwrap();
    m.step(1.0, None).unwrap();
    let correct = right(m.as_ref());
    for (op, t) in [
        (correct.as_str(), 1.5),
        (wrong(m.as_ref()), 2.0),
        ("sample", 2.5),
        ("main", 3.0),
        (correct.as_str(), 4.9),
    ] {
        let out = press(m.as_mut(), op, t);
        assert!(!out.reinforced, "{op}");
        assert_eq!(outcome_label(&out), None, "{op}");
        assert_eq!(phase(m.as_ref()), "retention", "{op}");
    }
    // They neither restart nor prolong the interval.
    m.step(5.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "choice");
    // First correct choice of FR 2: none of the above was counted.
    let out = press(m.as_mut(), &correct, 5.5);
    assert_eq!(outcome_label(&out), Some("correct"));
    assert!(!out.reinforced);
}

#[test]
fn a_response_at_the_end_of_the_interval_is_a_choice() {
    let mut m = build(json!({"retention_interval": 4.0}));
    m.step(0.0, None).unwrap();
    let correct = right(m.as_ref());
    let out = press(m.as_mut(), &correct, 4.0);
    assert!(out.reinforced);
    assert_eq!(outcome_label(&out), Some("correct"));
}

#[test]
fn a_response_at_the_end_of_the_sample_falls_in_the_retention_interval() {
    let mut m = build(json!({"sample_duration": 2.0, "retention_interval": 4.0}));
    m.step(0.0, None).unwrap();
    let correct = right(m.as_ref());
    let out = press(m.as_mut(), &correct, 2.0);
    assert_eq!(outcome_label(&out), None);
    assert_eq!(phase(m.as_ref()), "retention");
}

#[test]
fn the_choice_limit_counts_from_the_comparison_onset() {
    let mut m = build(json!({"sample_duration": 1.0, "retention_interval": 4.0}));
    m.step(0.0, None).unwrap();
    // One step passes the sample and the retention interval; the
    // comparisons came on at t = 5, so the 3 s limit ends at t = 8.
    let out = m.step(8.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "choice");
    assert_eq!(outcome_label(&out), None);
    let out = m.step(8.1, None).unwrap();
    assert_eq!(outcome_label(&out), Some("incorrect"));
    // The ITI runs from t = 8.
    m.step(9.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "sample");
    m.step(10.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "retention");
}

#[test]
fn without_a_sample_time_the_trial_starts_with_the_retention_interval() {
    let mut m = build(json!({"retention_interval": 4.0}));
    assert_eq!(phase(m.as_ref()), "retention");
    m.step(0.0, None).unwrap();
    m.step(3.9, None).unwrap();
    assert_eq!(phase(m.as_ref()), "retention");
    m.step(4.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "choice");
}

#[test]
fn an_observing_response_ends_the_sample_and_starts_the_interval() {
    let mut m = build(json!({"observing_response": true, "retention_interval": 4.0}));
    m.step(0.0, None).unwrap();
    m.step(30.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "sample");
    let out = press(m.as_mut(), "sample", 31.0);
    assert_eq!(
        out.meta.get("phase"),
        Some(&MetaValue::Str("retention".into()))
    );
    // A further response to the sample key does not restart the interval.
    press(m.as_mut(), "sample", 33.0);
    m.step(34.9, None).unwrap();
    assert_eq!(phase(m.as_ref()), "retention");
    m.step(35.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "choice");
}

#[test]
fn a_correction_trial_has_its_retention_interval() {
    let mut m = build(json!({
        "sample_duration": 1.0,
        "retention_interval": 4.0,
        "correction": {"mode": "unlimited"},
    }));
    m.step(0.0, None).unwrap();
    let correct = right(m.as_ref());
    let bad = wrong(m.as_ref());
    let out = press(m.as_mut(), bad, 5.0);
    assert_eq!(outcome_label(&out), Some("incorrect"));
    // ITI 5-6, sample 6-7, retention 7-11.
    let out = m.step(6.0, None).unwrap();
    assert_eq!(
        out.meta.get("correction_trial"),
        Some(&MetaValue::Bool(true))
    );
    assert_eq!(phase(m.as_ref()), "sample");
    m.step(7.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "retention");
    m.step(10.9, None).unwrap();
    assert_eq!(phase(m.as_ref()), "retention");
    assert_eq!(right(m.as_ref()), correct);
    assert!(press(m.as_mut(), &correct, 11.0).reinforced);
}

#[test]
fn the_outcome_of_a_trial_reports_its_retention_interval() {
    let mut m = build(json!({"retention_interval": 4.0}));
    let out = m.step(0.0, None).unwrap();
    assert!(!out.meta.contains_key("retention_interval"));
    let correct = right(m.as_ref());
    let out = press(m.as_mut(), &correct, 4.5);
    assert_eq!(
        out.meta.get("retention_interval"),
        Some(&MetaValue::Float(4.0))
    );
    // ITI to 5.5, retention to 9.5, limit at 12.5: scored by a timeout.
    m.step(5.5, None).unwrap();
    let out = m.step(13.0, None).unwrap();
    assert_eq!(outcome_label(&out), Some("incorrect"));
    assert_eq!(
        out.meta.get("retention_interval"),
        Some(&MetaValue::Float(4.0))
    );
}

#[test]
fn an_interval_of_0_leaves_the_schedule_as_it_was() {
    for extra in [
        json!({}),
        json!({"sample_duration": 1.0}),
        json!({"observing_response": true}),
    ] {
        let mut with = extra.clone();
        with["retention_interval"] = json!(0.0);
        let mut a = build(extra);
        let mut b = build(with);
        for i in 0..200 {
            let t = f64::from(i) * 0.25;
            let ops = ["sample", "choice_0", "choice_1"];
            let event = (i % 2 == 0).then(|| ResponseEvent::on(ops[i as usize / 2 % 3], t));
            let x = a.step(t, event.as_ref()).unwrap();
            let y = b.step(t, event.as_ref()).unwrap();
            assert_eq!(x.reinforced, y.reinforced, "t = {t}");
            assert_eq!(x.meta, y.meta, "t = {t}");
            assert!(!y.meta.contains_key("retention_interval"));
            assert_ne!(phase(b.as_ref()), "retention");
        }
    }
}

#[test]
fn reset_returns_to_the_start_of_the_trial() {
    let mut m = build(json!({"retention_interval": 4.0}));
    m.step(0.0, None).unwrap();
    m.step(4.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "choice");
    m.reset();
    assert_eq!(phase(m.as_ref()), "retention");
    m.step(100.0, None).unwrap();
    m.step(103.9, None).unwrap();
    assert_eq!(phase(m.as_ref()), "retention");
    m.step(104.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "choice");
}

#[test]
fn a_bad_retention_interval_is_rejected() {
    for bad in [json!(-1.0), json!("4"), json!(true)] {
        let r = from_spec(&json!({"type": "MatchingToSample", "params": {
            "n_comparisons": 2, "retention_interval": bad.clone()}}));
        assert!(r.is_err(), "accepted {bad}");
    }
}

#[test]
fn a_probe_trial_has_the_interval_and_an_incorrect_choice_reports_it() {
    let mut m = build(json!({
        "retention_interval": 4.0,
        "trial_types": [{"sample": "A1", "correct": "B1", "comparisons": ["B1", "B2"]}],
        "probe_trial_types": [{"sample": "B1", "correct": "A1", "comparisons": ["A1", "A2"]}],
    }));
    let mut probes = Vec::new();
    // Each trial: retention 4 s, choice at its end, ITI 1 s.
    for trial in 0..4 {
        let t = f64::from(trial) * 5.0;
        m.step(t, None).unwrap();
        let bad = wrong(m.as_ref());
        assert_eq!(outcome_label(&press(m.as_mut(), bad, t + 3.0)), None);
        assert_eq!(phase(m.as_ref()), "retention");
        let out = press(m.as_mut(), bad, t + 4.0);
        assert_eq!(outcome_label(&out), Some("incorrect"));
        assert_eq!(
            out.meta.get("retention_interval"),
            Some(&MetaValue::Float(4.0))
        );
        assert!(out.meta.contains_key("sample") && out.meta.contains_key("choice"));
        probes.push(out.meta.get("probe").unwrap() == &MetaValue::Bool(true));
    }
    assert_eq!(probes.iter().filter(|p| **p).count(), 2);
}

#[test]
fn a_trial_with_every_phase_runs_them_in_order() {
    let mut m = build(json!({
        "observing_response": true,
        "ignore_noncomparison_responses": true,
        "retention_interval": 4.0,
        "unlimited_choice": true,
        "choice_timeout": null,
        "consequence_duration": 3.0,
        "iti": 20.0,
    }));
    press(m.as_mut(), "sample", 1.0);
    // Sample to 1, retention to 5, choice at 8, consequence to 11, ITI
    // to 31.
    m.step(5.0, None).unwrap();
    assert_eq!(phase(m.as_ref()), "choice");
    let correct = right(m.as_ref());
    assert!(press(m.as_mut(), &correct, 8.0).reinforced);
    for (t, expected) in [
        (8.0, "consequence"),
        (10.9, "consequence"),
        (11.0, "iti"),
        (30.9, "iti"),
        (31.0, "sample"),
    ] {
        m.step(t, None).unwrap();
        assert_eq!(phase(m.as_ref()), expected, "t = {t}");
    }
}
