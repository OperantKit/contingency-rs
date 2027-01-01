//! Behaviour of the `Lag` schedule built from its spec.
//!
//! A unit is `length` consecutive responses, read as the sequence of
//! their operanda. Units do not overlap. At the end of each unit the
//! schedule reinforces iff the unit differs from every one of the
//! previous `n` units (fewer while fewer have been emitted). Every
//! completed unit enters the comparison list, reinforced or not.

use serde_json::json;

use contingency::spec::from_spec;
use contingency::{ResponseEvent, Schedule};

fn run(spec: serde_json::Value, ops: &[&str]) -> Vec<bool> {
    let mut s = from_spec(&spec).unwrap();
    ops.iter()
        .enumerate()
        .map(|(i, op)| {
            let now = (i + 1) as f64;
            let ev = ResponseEvent::on(*op, now);
            s.step(now, Some(&ev)).unwrap().reinforced
        })
        .collect()
}

#[test]
fn lag1_single_responses() {
    let got = run(
        json!({"type": "Lag", "params": {"n": 1}}),
        &["L", "R", "R", "L"],
    );
    assert_eq!(got, vec![true, true, false, true]);
}

#[test]
fn lag2_length2_units() {
    // Units LL, LR, LL, RR, LL.
    let ops = ["L", "L", "L", "R", "L", "L", "R", "R", "L", "L"];
    let got = run(
        json!({"type": "Lag", "params": {"n": 2, "length": 2}}),
        &ops,
    );
    let ends: Vec<bool> = got.iter().skip(1).step_by(2).copied().collect();
    assert_eq!(ends, vec![true, true, false, true, false]);
    // Responses inside a unit are never reinforced.
    assert!(got.iter().step_by(2).all(|r| !r));
}

#[test]
fn unreinforced_units_stay_in_the_comparison_list() {
    // Lag 2: L (yes), L (no: = L), R (yes), L (no: L is among R, L).
    let got = run(
        json!({"type": "Lag", "params": {"n": 2}}),
        &["L", "L", "R", "L"],
    );
    assert_eq!(got, vec![true, false, true, false]);
}

#[test]
fn lag0_reinforces_every_unit() {
    let got = run(json!({"type": "Lag", "params": {"n": 0}}), &["L", "L", "L"]);
    assert_eq!(got, vec![true, true, true]);
    let got = run(
        json!({"type": "Lag", "params": {"n": 0, "length": 2}}),
        &["L", "L", "L", "L"],
    );
    assert_eq!(got, vec![false, true, false, true]);
}

#[test]
fn single_operandum_lag1_stops_after_first() {
    let got = run(json!({"type": "Lag", "params": {"n": 1}}), &["main"; 4]);
    assert_eq!(got, vec![true, false, false, false]);
}

#[test]
fn ticks_do_not_advance_and_reset_clears_history() {
    let mut s = from_spec(&json!({"type": "Lag", "params": {"n": 1}})).unwrap();
    assert!(!s.step(0.5, None).unwrap().reinforced);
    let ev = ResponseEvent::on("L", 1.0);
    assert!(s.step(1.0, Some(&ev)).unwrap().reinforced);
    s.reset();
    let ev = ResponseEvent::on("L", 0.2);
    assert!(s.step(0.2, Some(&ev)).unwrap().reinforced);
}

#[test]
fn rejects_non_monotonic_time() {
    let mut s = from_spec(&json!({"type": "Lag", "params": {"n": 1}})).unwrap();
    let ev = ResponseEvent::on("L", 2.0);
    s.step(2.0, Some(&ev)).unwrap();
    let ev = ResponseEvent::on("L", 1.0);
    assert!(s.step(1.0, Some(&ev)).is_err());
}

// ---------------------------------------------------------------------
// Comparison continuous over sessions (Page & Neuringer, 1985, pp. 432,
// 442): `new_session` closes a session but keeps the completed units,
// so the first trials of a session are compared with the last trials of
// the previous one.
// ---------------------------------------------------------------------

/// The 8-response sequence (on L / R) that spells the bits of `k`.
fn seq8(k: u8) -> Vec<&'static str> {
    (0..8)
        .rev()
        .map(|b| if (k >> b) & 1 == 1 { "R" } else { "L" })
        .collect()
}

/// Emit the units `ks` (8 responses each) from `start` on, one response
/// per second, and return whether each unit was reinforced.
fn emit_units(s: &mut Box<dyn Schedule>, start: f64, ks: &[u8]) -> (Vec<bool>, f64) {
    let mut now = start;
    let mut out = Vec::new();
    for &k in ks {
        let mut last = false;
        for op in seq8(k) {
            let ev = ResponseEvent::on(op, now);
            last = s.step(now, Some(&ev)).unwrap().reinforced;
            now += 1.0;
        }
        out.push(last);
    }
    (out, now)
}

fn lag50_after_a_session_of(ks: &[u8]) -> Box<dyn Schedule> {
    let mut s = from_spec(&json!({"type": "Lag", "params": {"n": 50, "length": 8}})).unwrap();
    let (got, _) = emit_units(&mut s, 0.0, ks);
    assert!(got.iter().all(|r| *r), "all distinct units are reinforced");
    s
}

#[test]
fn new_session_compares_the_first_trial_with_the_previous_session() {
    // Session 1: 50 distinct sequences 0..49.
    let ks: Vec<u8> = (0..50).collect();
    let mut s = lag50_after_a_session_of(&ks);
    s.new_session();
    // The clock of the new session starts again at 0.
    let (got, _) = emit_units(&mut s, 0.0, &[10]);
    assert_eq!(
        got,
        vec![false],
        "sequence 10 was emitted in the last 50 trials"
    );

    let mut s = lag50_after_a_session_of(&ks);
    s.new_session();
    let (got, _) = emit_units(&mut s, 0.0, &[200]);
    assert_eq!(got, vec![true], "sequence 200 is new");
}

#[test]
fn reset_still_forgets_the_previous_session() {
    let ks: Vec<u8> = (0..50).collect();
    let mut s = lag50_after_a_session_of(&ks);
    s.reset();
    let (got, _) = emit_units(&mut s, 0.0, &[10]);
    assert_eq!(got, vec![true]);
}

#[test]
fn trial_10_is_compared_with_9_current_and_41_previous_trials() {
    // Experiment 5 (p. 442): Trial 10 must differ from the 9 previous
    // trials of the current session and the last 41 completed trials
    // of the preceding session. Session 1 emits 0..99 (100 trials), so
    // its last 41 are 59..99 and 58 has left the comparison set.
    let ks: Vec<u8> = (0..100).collect();
    let tenth = |k: u8| {
        let mut s = from_spec(&json!({"type": "Lag", "params": {"n": 50, "length": 8}})).unwrap();
        emit_units(&mut s, 0.0, &ks);
        s.new_session();
        let (got, now) = emit_units(&mut s, 0.0, &(200..209).collect::<Vec<u8>>());
        assert!(got.iter().all(|r| *r));
        emit_units(&mut s, now, &[k]).0[0]
    };
    assert!(
        !tenth(59),
        "59 is among the last 41 of the previous session"
    );
    assert!(tenth(58), "58 is the 42nd from the end");
}

#[test]
fn an_unfinished_unit_does_not_carry_into_the_next_session() {
    // Only completed trials enter the comparison set ("the last 41
    // completed trials", p. 442); the responses of a trial left open at
    // the end of a session are dropped.
    let mut s = from_spec(&json!({"type": "Lag", "params": {"n": 50, "length": 8}})).unwrap();
    emit_units(&mut s, 0.0, &[0]);
    for (i, op) in ["R", "R", "R"].iter().enumerate() {
        let now = 100.0 + i as f64;
        assert!(
            !s.step(now, Some(&ResponseEvent::on(*op, now)))
                .unwrap()
                .reinforced
        );
    }
    s.new_session();
    // A full unit 0 (eight L) in the new session: compared with unit 0
    // of the previous session, so it is not reinforced. Had the three R
    // been kept, the unit would have closed after five responses.
    let mut now = 0.0;
    let mut got = Vec::new();
    for op in seq8(0) {
        got.push(
            s.step(now, Some(&ResponseEvent::on(op, now)))
                .unwrap()
                .reinforced,
        );
        now += 1.0;
    }
    assert_eq!(got, vec![false; 8]);
    assert_eq!(
        s.state().get("current_unit"),
        Some(&contingency::types::MetaValue::StrList(vec![]))
    );
}
