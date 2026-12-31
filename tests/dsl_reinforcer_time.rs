//! `@reinforcer(duration=, clock_resume=)` without `@components`.
//!
//! The corpus (`conformance/dsl/reinforcer_time.json`) pins the specs. Here
//! are the times at which the schedules then reinforce, with one response per
//! second, and the programs that are errors.
#![cfg(feature = "dsl")]

use contingency::dsl::{from_dsl_str, spec_from_dsl_str, BridgeError};
use contingency::ResponseEvent;

const FOOD: &str = "@reinforcer(\"food\", duration=4-s, clock_resume=\"post_consumption\")";
const AVAILABLE: &str = "@reinforcer(\"food\", duration=4-s, clock_resume=\"availability\")";

/// Reinforcement times, one response per second except in `silent`.
fn reinforced(text: &str, last: u32, silent: std::ops::Range<u32>) -> Vec<u32> {
    let mut schedule = from_dsl_str(text).unwrap();
    (0..=last)
        .filter(|t| {
            let now = f64::from(*t);
            let event = (!silent.contains(t)).then(|| ResponseEvent::new(now));
            schedule.step(now, event.as_ref()).unwrap().reinforced
        })
        .collect()
}

#[test]
fn the_next_interval_begins_when_the_food_ends() {
    for (expr, times) in [
        // 5 + 4 + 5.
        ("FI 5-s", vec![5, 14, 23, 32]),
        ("FT 5-s", vec![5, 14, 23, 32]),
        // The first link is timed from the end of the food, and the second,
        // which no food precedes, from its onset: 8 + 4 + 3 + 5.
        ("Chain(FI 3-s, FI 5-s)", vec![8, 20, 32]),
        (
            "Chain(FR 1, Mult(FI 5-s, EXT) @components(duration=60-s))",
            vec![5, 14, 23, 32],
        ),
        // Mult stops for the food once, not once more in its component.
        ("Mult(FI 5-s, EXT)", vec![5]),
        (
            "Mult(FI 5-s, FI 5-s) @components(duration=60-s)",
            vec![5, 14, 23, 32],
        ),
    ] {
        assert_eq!(
            reinforced(&format!("{FOOD}\n{expr}"), 32, 0..0),
            times,
            "{expr}"
        );
    }
}

#[test]
fn without_clock_resume_the_food_takes_no_time() {
    for text in ["FI 5-s", "@reinforcer(\"food\", duration=4-s)\nFI 5-s"] {
        assert_eq!(reinforced(text, 21, 0..0), [5, 10, 15, 20], "{text}");
    }
}

#[test]
fn availability_times_the_next_interval_from_when_the_food_was_ready() {
    // Ready at 5 and taken at 7: the next is ready at 10, and the food that
    // began at 7 is over at 11.
    let ready = format!("{AVAILABLE}\nFI 5-s");
    assert_eq!(reinforced(&ready, 21, 1..7), [7, 11, 15, 20]);
    assert_eq!(reinforced("FI 5-s", 21, 1..7), [7, 12, 17]);
}

#[test]
fn programs_that_are_errors() {
    for text in [
        "@reinforcer(\"food\", clock_resume=\"post_consumption\")\nFI 5-s".to_string(),
        format!("Conc(FI 5-s {FOOD}, FI 9-s, COD=0-s)"),
    ] {
        let result = spec_from_dsl_str(&text);
        assert!(
            matches!(result, Err(BridgeError::Config(_))),
            "{text}: {result:?}"
        );
    }
}

#[test]
fn a_schedule_whose_clock_does_not_stop_is_named() {
    for (expr, named) in [
        ("RI 5-s", "RI"),
        ("DRO 5-s", "DRO"),
        ("Conc(FI 5-s, DRL 5-s, COD=0-s)", "DRL"),
    ] {
        match spec_from_dsl_str(&format!("{FOOD}\n{expr}")) {
            Err(BridgeError::Unrepresentable(message)) => {
                assert!(message.contains(named), "{message}");
            }
            other => panic!("{expr}: {other:?}"),
        }
    }
}
