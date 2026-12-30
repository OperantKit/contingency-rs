//! Timeouts after the errors of the trial-based schedules.
//!
//! Ferster and Appel (1961, p. 46): during a time-out that followed a
//! nonmatching response the keys were disconnected and the programmer of
//! the variable interval of the matching responses stopped. Terman and
//! Terman (1973, p. 440): in a go/no-go procedure a false alarm started a
//! 5-s timeout and a miss had no consequence.
//!
//! # References
//!
//! Ferster, C. B., & Appel, J. B. (1961). Punishment of S-delta responding
//! in matching to sample by time out from positive reinforcement. *Journal
//! of the Experimental Analysis of Behavior*, 4(1), 45-56.
//! <https://doi.org/10.1901/jeab.1961.4-45>
//!
//! Terman, M., & Terman, J. S. (1973). Latency differentiation of hits and
//! false alarms in an operant-psychophysical test. *Journal of the
//! Experimental Analysis of Behavior*, 20(3), 439-445.
//! <https://doi.org/10.1901/jeab.1973.20-439>

use contingency::spec::from_spec;
use contingency::types::{MetaValue, Outcome, ResponseEvent};
use contingency::Schedule;
use serde_json::{json, Value};

fn tick(s: &mut dyn Schedule, now: f64) -> Outcome {
    s.step(now, None).unwrap()
}

fn respond(s: &mut dyn Schedule, now: f64, operandum: &str) -> Outcome {
    s.step(now, Some(&ResponseEvent::on(operandum, now)))
        .unwrap()
}

fn text(s: &dyn Schedule, key: &str) -> String {
    match s.state().get(key) {
        Some(MetaValue::Str(v)) => v.clone(),
        other => panic!("{key}: {other:?}"),
    }
}

fn is_go(s: &dyn Schedule) -> bool {
    s.state().get("current_is_go") == Some(&MetaValue::Bool(true))
}

fn meta<'a>(out: &'a Outcome, key: &str) -> &'a str {
    match out.meta.get(key) {
        Some(MetaValue::Str(v)) => v,
        other => panic!("{key}: {other:?}"),
    }
}

/// `GoNoGo` (window 2, ITI 1) whose first trial is a Go trial or not.
fn gonogo(go: bool, extra: Value) -> Box<dyn Schedule> {
    for seed in 0..100 {
        let mut params = json!({"response_window": 2.0, "iti": 1.0, "seed": seed});
        for (key, value) in extra.as_object().unwrap() {
            params[key] = value.clone();
        }
        let s = from_spec(&json!({"type": "GoNoGo", "params": params})).unwrap();
        if is_go(s.as_ref()) == go {
            return s;
        }
    }
    panic!("no seed");
}

#[test]
fn a_false_alarm_starts_a_timeout_and_then_the_iti() {
    let mut s = gonogo(false, json!({"false_alarm_duration": 10.0}));
    tick(s.as_mut(), 0.0);
    let out = respond(s.as_mut(), 0.5, "main");
    assert_eq!(meta(&out, "trial_outcome"), "false_alarm");
    assert_eq!(meta(&out, "phase"), "consequence");
    assert!(!out.reinforced);
    // Responses during the timeout do nothing and do not lengthen it.
    for now in [1.0, 6.0, 10.4] {
        let out = respond(s.as_mut(), now, "main");
        assert!(!out.reinforced);
        assert_eq!(meta(&out, "phase"), "consequence");
        assert!(!out.meta.contains_key("trial_outcome"));
    }
    assert_eq!(meta(&tick(s.as_mut(), 10.5), "phase"), "iti");
    assert_eq!(meta(&tick(s.as_mut(), 11.4), "phase"), "iti");
    let out = tick(s.as_mut(), 11.5);
    assert_ne!(meta(&out, "phase"), "iti");
    assert_eq!(out.meta.get("trial_index"), Some(&MetaValue::Int(1)));
}

#[test]
fn a_miss_starts_a_timeout_at_the_end_of_the_window() {
    for extra in [
        json!({"miss_duration": 4.0}),
        json!({"miss_duration": 4.0, "miss": {"type": "EXT"}}),
    ] {
        let mut s = gonogo(true, extra);
        tick(s.as_mut(), 0.0);
        let out = tick(s.as_mut(), 2.5);
        assert_eq!(meta(&out, "trial_outcome"), "incorrect");
        assert_eq!(meta(&out, "phase"), "consequence");
        // It runs from the end of the window (2), not from the tick.
        assert_eq!(meta(&tick(s.as_mut(), 5.9), "phase"), "consequence");
        assert_eq!(meta(&tick(s.as_mut(), 6.0), "phase"), "iti");
    }
}

#[test]
fn each_error_has_its_own_duration() {
    // The miss has no timeout when only the false alarm has one, and the
    // other way round.
    let mut s = gonogo(true, json!({"false_alarm_duration": 10.0}));
    tick(s.as_mut(), 0.0);
    assert_eq!(meta(&tick(s.as_mut(), 2.0), "phase"), "iti");
    let mut s = gonogo(false, json!({"miss_duration": 10.0}));
    tick(s.as_mut(), 0.0);
    assert_eq!(meta(&respond(s.as_mut(), 0.5, "main"), "phase"), "iti");
}

#[test]
fn a_hit_and_a_correct_withhold_start_no_timeout() {
    let both = json!({"miss_duration": 10.0, "false_alarm_duration": 10.0});
    let mut s = gonogo(true, both.clone());
    tick(s.as_mut(), 0.0);
    let out = respond(s.as_mut(), 0.5, "main");
    assert!(out.reinforced);
    assert_eq!(meta(&out, "phase"), "iti");
    let mut s = gonogo(false, both);
    tick(s.as_mut(), 0.0);
    let out = tick(s.as_mut(), 2.0);
    assert_eq!(meta(&out, "trial_outcome"), "correct_withhold");
    assert_eq!(meta(&out, "phase"), "iti");
}

#[test]
fn a_negative_duration_is_rejected() {
    for key in ["miss_duration", "false_alarm_duration"] {
        let mut params = json!({});
        params[key] = json!(-1.0);
        assert!(from_spec(&json!({"type": "GoNoGo", "params": params})).is_err());
    }
}

/// Answers `errors` trials wrong, then right until a reinforcer. Returns the
/// time and the reinforcer time.
fn mts_until_reinforced(incorrect_duration: f64, errors: u32) -> (f64, f64) {
    let mut s = from_spec(&json!({"type": "MatchingToSample", "params": {
        "n_comparisons": 2, "iti": 1.0, "seed": 1,
        "consequence": {"type": "FI", "params": {"interval": 20.0}},
        "incorrect_duration": incorrect_duration,
    }}))
    .unwrap();
    let mut done = 0;
    for step in 0..2000 {
        let now = f64::from(step) * 0.5;
        if text(s.as_ref(), "phase") != "choice" {
            tick(s.as_mut(), now);
        }
        if text(s.as_ref(), "phase") == "choice" {
            let right = text(s.as_ref(), "correct_operandum");
            let wrong = if right == "choice_0" {
                "choice_1"
            } else {
                "choice_0"
            };
            let out = respond(s.as_mut(), now, if done < errors { wrong } else { &right });
            done += 1;
            if let Some(r) = out.reinforcer {
                return (now, r.time);
            }
        }
    }
    panic!("no reinforcer");
}

#[test]
fn the_clock_of_the_correct_schedule_stops_during_a_timeout_of_mts() {
    let (without, _) = mts_until_reinforced(0.0, 2);
    let (with, reinforcer) = mts_until_reinforced(10.0, 2);
    // Two timeouts of 10 s put the reinforcer off by 20 s, no less.
    assert!(without >= 20.0);
    assert_eq!(with, without + 20.0);
    // The reinforcer carries the time of the session, not of the clock.
    assert_eq!(reinforcer, with);
}

/// Misses the first two Go trials, then responds on every Go trial until a
/// reinforcer. Returns its time and the number of misses.
fn gonogo_until_reinforced(miss_duration: f64) -> f64 {
    let mut s = from_spec(&json!({"type": "GoNoGo", "params": {
        "response_window": 2.0, "iti": 1.0, "seed": 1,
        "correct_go_schedule": {"type": "FI", "params": {"interval": 20.0}},
        "miss_duration": miss_duration,
    }}))
    .unwrap();
    let mut misses = 0;
    for step in 0..2000 {
        let now = f64::from(step) * 0.5;
        let out = tick(s.as_mut(), now);
        if out.meta.get("trial_outcome") == Some(&MetaValue::Str("incorrect".into())) {
            misses += 1;
        }
        if misses >= 2 && text(s.as_ref(), "phase") == "go" {
            let out = respond(s.as_mut(), now, "main");
            if let Some(r) = out.reinforcer {
                assert_eq!(r.time, now);
                return now;
            }
        }
    }
    panic!("no reinforcer");
}

#[test]
fn the_clock_of_the_correct_schedule_stops_during_a_timeout_of_gonogo() {
    assert_eq!(
        gonogo_until_reinforced(10.0),
        gonogo_until_reinforced(0.0) + 20.0
    );
}

#[test]
fn reset_starts_the_clock_again() {
    let spec = json!({"type": "MatchingToSample", "params": {
        "n_comparisons": 2, "iti": 1.0, "seed": 1, "incorrect_duration": 10.0,
        "consequence": {"type": "FI", "params": {"interval": 20.0}},
    }});
    let mut s = from_spec(&spec).unwrap();
    let run = |s: &mut dyn Schedule| -> Vec<bool> {
        (0..1000)
            .map(|step| respond(s, f64::from(step) * 0.5, "choice_0").reinforced)
            .collect()
    };
    let first = run(s.as_mut());
    s.reset();
    assert_eq!(run(s.as_mut()), first);
    assert!(first.iter().any(|r| *r));
}

#[test]
fn a_late_step_reports_the_phase_it_reaches() {
    let extra = json!({"miss_duration": 3.0, "miss": {"type": "EXT", "params": {}}});
    for (now, phase) in [(2.0, "consequence"), (5.5, "iti")] {
        let mut s = gonogo(true, extra.clone());
        tick(s.as_mut(), 0.0);
        let out = tick(s.as_mut(), now);
        assert_eq!(meta(&out, "trial_outcome"), "incorrect");
        assert_eq!(meta(&out, "phase"), phase);
        assert_eq!(text(s.as_ref(), "phase"), phase);
    }
}

#[test]
fn a_reinforcer_after_a_timeout_has_the_time_of_the_response() {
    let mut s = from_spec(&json!({
        "type": "MatchingToSample",
        "params": {
            "n_comparisons": 2, "consequence": {"type": "CRF", "params": {}},
            "incorrect_duration": 0.1, "iti": 0.1, "seed": 1,
        },
    }))
    .unwrap();
    let mut reinforced = 0;
    for step in 0..500 {
        let now = f64::from(step) * 0.1;
        tick(s.as_mut(), now);
        let out = respond(s.as_mut(), now, "choice_0");
        if let Some(r) = out.reinforcer {
            assert_eq!(r.time, now);
            reinforced += 1;
        }
    }
    assert!(reinforced > 50);
}
