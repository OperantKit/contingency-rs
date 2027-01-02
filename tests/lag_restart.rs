//! `Lag` inside the compounds that restart their components.
//!
//! Alternative and Conjunctive restart their components at each
//! reinforcer, and SecondOrder its unit at each completion. The
//! comparison set of a Lag is the previous `n` units (Page & Neuringer,
//! 1985), reinforced or not, so it outlives the restart.

use serde_json::{json, Value};

use contingency::spec::from_spec;
use contingency::{ResponseEvent, Schedule};

type Sched = Box<dyn Schedule>;

fn respond(s: &mut Sched, now: f64, op: &str) -> bool {
    s.step(now, Some(&ResponseEvent::on(op, now)))
        .unwrap()
        .reinforced
}

/// One response per second from `start`; 1 where it was reinforced.
fn run(s: &mut Sched, start: f64, ops: &str) -> Vec<u8> {
    ops.chars()
        .enumerate()
        .map(|(i, op)| u8::from(respond(s, start + i as f64, &op.to_string())))
        .collect()
}

fn lag(n: u32, length: u32) -> Value {
    json!({"type": "Lag", "params": {"n": n, "length": length}})
}

fn leaf(kind: &str, params: Value) -> Value {
    json!({"type": kind, "params": params})
}

fn ext() -> Value {
    leaf("EXT", json!({}))
}

fn alternative(first: Value, second: Value) -> Value {
    leaf("Alternative", json!({"first": first, "second": second}))
}

/// Compounds of a Lag 1 that reinforce exactly when the Lag does.
fn transparent() -> Vec<(&'static str, Value)> {
    let fr1 = || leaf("FR", json!({"n": 1}));
    vec![
        ("Alternative", alternative(lag(1, 1), ext())),
        ("Alternative, second", alternative(ext(), lag(1, 1))),
        (
            "Conjunctive",
            leaf("Conjunctive", json!({"first": lag(1, 1), "second": fr1()})),
        ),
        (
            "SecondOrder",
            leaf("SecondOrder", json!({"overall": fr1(), "unit": lag(1, 1)})),
        ),
        ("nested", alternative(alternative(lag(1, 1), ext()), ext())),
        // Multiple puts the clock of its component back to 0.
        (
            "Multiple inside",
            alternative(
                leaf("Multiple", json!({"components": [lag(1, 1), lag(1, 1)]})),
                ext(),
            ),
        ),
        (
            "Timeout inside",
            alternative(
                leaf("Timeout", json!({"inner": lag(1, 1), "duration": 0.5})),
                ext(),
            ),
        ),
    ]
}

#[test]
fn a_lag_in_a_compound_decides_as_it_does_alone() {
    let mut alone = from_spec(&lag(1, 1)).unwrap();
    let expected = run(&mut alone, 1.0, "aaabba");
    assert_eq!(expected, [1, 0, 0, 1, 0, 1]);
    let wrong: Vec<_> = transparent()
        .into_iter()
        .map(|(name, spec)| (name, run(&mut from_spec(&spec).unwrap(), 5.0, "aaabba")))
        .filter(|(_, got)| *got != expected)
        .collect();
    assert!(wrong.is_empty(), "differ from Lag 1 alone: {wrong:?}");
}

#[test]
fn all_n_units_outlive_the_restart() {
    let mut s = from_spec(&alternative(lag(2, 1), ext())).unwrap();
    assert_eq!(run(&mut s, 1.0, "abacbca"), [1, 1, 0, 1, 1, 0, 1]);
}

#[test]
fn reset_of_the_compound_still_empties_the_comparison_set() {
    for (name, spec) in transparent() {
        let mut s = from_spec(&spec).unwrap();
        run(&mut s, 1.0, "aaabba");
        s.reset();
        assert_eq!(run(&mut s, 1.0, "aab"), [1, 0, 1], "{name}");
    }
}

#[test]
fn a_reinforcer_of_the_other_component_keeps_the_comparison_set() {
    let ft = leaf("FT", json!({"interval": 10.0}));
    let mut s = from_spec(&alternative(lag(1, 1), ft)).unwrap();
    assert!(respond(&mut s, 1.0, "a"));
    // FT is timed from the reinforcer at 1.
    assert!(!s.step(2.0, None).unwrap().reinforced);
    assert!(s.step(12.0, None).unwrap().reinforced);
    assert!(!respond(&mut s, 13.0, "a"));
    assert!(respond(&mut s, 14.0, "b"));
}

#[test]
fn a_reinforcer_inside_a_unit_drops_the_open_unit() {
    let ft = leaf("FT", json!({"interval": 10.0}));
    let mut s = from_spec(&alternative(lag(1, 2), ft)).unwrap();
    assert_eq!(run(&mut s, 1.0, "LR"), [0, 1]);
    // FT, timed from the reinforcer at 2, reinforces one response into
    // the next unit.
    assert!(!respond(&mut s, 3.0, "L"));
    assert!(s.step(13.0, None).unwrap().reinforced);
    // The unit starts again: R L closes at its second response and
    // differs from L R; then L R differs from R L, and a repeat does not.
    assert_eq!(run(&mut s, 14.0, "RLLRLR"), [0, 1, 0, 1, 0, 0]);
}
