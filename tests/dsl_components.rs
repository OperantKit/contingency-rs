//! `@components` and `@reinforcer(clock_resume="post_consumption")` in
//! contingency-dsl text. The corpus (`conformance/dsl/components.json`)
//! pins the specs; here are what the schedules then do, and the texts that
//! are errors.
#![cfg(feature = "dsl")]

use contingency::dsl::{check_annotations, from_dsl_str, spec_from_dsl_str, BridgeError};
use contingency::types::MetaValue;
use contingency::{ResponseEvent, Schedule};

/// Reinforcement times and component onsets, one response per second.
fn every_second(text: &str, last: u32) -> (Vec<u32>, Vec<u32>) {
    let mut s: Box<dyn Schedule> = from_dsl_str(text).unwrap_or_else(|e| panic!("{text}: {e}"));
    let (mut fired, mut onsets, mut current) = (Vec::new(), Vec::new(), None);
    for i in 0..=last {
        let t = f64::from(i);
        let out = s.step(t, Some(&ResponseEvent::new(t))).unwrap();
        if out.reinforced {
            fired.push(i);
        }
        let component: Option<MetaValue> = out.meta.get("current_component").cloned();
        if component != current {
            onsets.push(i);
            current = component;
        }
    }
    (fired, onsets)
}

#[test]
fn components_change_every_60_s() {
    for combinator in ["Mult", "Mix"] {
        let plain = format!("{combinator}(FI 5-s, EXT)");
        // Without the annotation, extinction never ends.
        assert_eq!(every_second(&plain, 240), (vec![5], vec![0, 6]));
        let (fired, onsets) = every_second(&format!("{plain} @components(duration=60-s)"), 240);
        assert_eq!(onsets, vec![0, 60, 120, 180, 240]);
        // The interval that ran out at 60 s reinforces at the return.
        let first: Vec<u32> = (5..60).step_by(5).collect();
        let second: Vec<u32> = (120..180).step_by(5).collect();
        assert_eq!(fired, [first, second, vec![240]].concat());
    }
}

#[test]
fn the_time_of_the_reinforcers_is_left_out() {
    let text = "@reinforcer(\"food\", duration=4-s, clock_resume=\"post_consumption\")\n\
                Mult(FI 5-s, EXT) @components(duration=10-s)";
    assert_eq!(every_second(text, 24), (vec![5, 24], vec![0, 14, 24]));
}

#[test]
fn a_seed_repeats_the_random_order() {
    let text = |seed: u32| {
        format!(
            "@algorithm(\"fleshler-hoffman\", seed={seed})\n\
             Mult(FR 5, EXT, FR 9) @components(duration=10-s, order=\"random\")"
        )
    };
    assert_eq!(every_second(&text(1), 600), every_second(&text(1), 600));
    assert_ne!(every_second(&text(1), 600), every_second(&text(2), 600));
}

#[test]
fn what_is_refused_is_named() {
    for name in ["at_end=\"cut\"", "unobtained=\"cancel\""] {
        let text =
            format!("Mult(FI 5-s, EXT) @components(duration=60-s, order=\"random\", {name})");
        let error = spec_from_dsl_str(&text).expect_err(&text);
        assert!(matches!(error, BridgeError::Unrepresentable(_)), "{error}");
        let message = error.to_string();
        let key = name.split('=').next().unwrap();
        assert!(
            message.contains("@components") && message.contains(key),
            "{message}"
        );
        assert!(!message.contains("duration"), "{message}");
    }
}

#[test]
fn malformed_annotations_are_errors() {
    let food = "@reinforcer(\"food\", clock_resume=\"post_consumption\")";
    for text in [
        "Mult(FR 2, FR 3) @components(duration=0-s)".to_string(),
        "Mult(FR 2, FR 3) @components(duration=-5-s)".to_string(),
        "Mult(FR 2, FR 3) @components(duration=\"long\")".to_string(),
        "Mult(FR 2, FR 3) @components(duration=50%)".to_string(),
        "Mult(FR 2, FR 3) @components(order=\"blocked\")".to_string(),
        "Mult(FR 2, FR 3) @components(order=1)".to_string(),
        "Mult(FR 2, FR 3) @components(max_in_a_row=2)".to_string(),
        "Mult(FR 2, FR 3) @components(order=\"random\", max_in_a_row=0)".to_string(),
        "Mult(FR 2, FR 3) @components(per_session=0)".to_string(),
        "Mult(FR 2, FR 3) @components(per_session=1.5)".to_string(),
        "Mult(FR 2, FR 3) @components(per_session=\"all\")".to_string(),
        "Mult(FR 2, FR 3) @components(order=\"fixed\") @components(duration=5-s)".to_string(),
        "@components(order=\"fixed\")\nMult(FR 2, FR 3) @components(duration=5-s)".to_string(),
        "FI 5-s @components(duration=60-s)".to_string(),
        "Chain(FR 1, FR 2) @components(duration=60-s)".to_string(),
        // How long is the reinforcer?
        format!("{food}\nMult(FI 5-s, EXT) @components(duration=60-s)"),
        // The clock_resume of the second component is not said.
        "Mult(FI 5-s @reinforcer(\"food\", duration=2-s, clock_resume=\"post_consumption\"), \
         FI 5-s) @components(duration=60-s)"
            .to_string(),
    ] {
        let result = spec_from_dsl_str(&text);
        assert!(
            matches!(result, Err(BridgeError::Config(_) | BridgeError::Dsl(_))),
            "{text}: {result:?}"
        );
    }
}

#[test]
fn a_punisher_does_not_stop_the_clocks() {
    let text = "@punisher(\"shock\", duration=1-s, clock_resume=\"post_consumption\")\n\
                Mult(FI 5-s, EXT) @components(duration=60-s)";
    let spec = spec_from_dsl_str(text).unwrap();
    assert!(
        spec["params"].get("reinforcer_duration").is_none(),
        "{spec}"
    );
}

#[test]
fn components_is_a_known_annotation() {
    check_annotations("Mult(FI 5-s, EXT) @components(duration=60-s)").unwrap();
}
