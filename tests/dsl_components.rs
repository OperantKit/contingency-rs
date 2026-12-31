//! `@components`, and the time of the reinforcers in its components, in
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

/// Podlesnik et al. (2006): the component is held until the hopper
/// presentation is over, and its time leaves the presentation out.
#[test]
fn a_delay_in_progress_is_finished() {
    let text = "@reinforcer(\"food\", duration=2-s, clock_resume=\"post_consumption\")\n\
                Mult(Tand(FI 5-s, FT 3-s), EXT) @components(duration=6-s, at_end=\"finish\")";
    assert_eq!(every_second(text, 20), (vec![8], vec![0, 10, 16]));
}

/// Podlesnik et al. (2006): 60-s components separated by 20 s, in a random
/// order with the same one no more than twice in a row, 12 of each; a
/// component is held until the food of a delay in progress is over, the
/// food is left out of its time, and what was not obtained is kept.
#[test]
fn the_multiple_schedule_of_podlesnik_et_al() {
    let text = "@algorithm(\"fleshler-hoffman\", n=13, seed=1)\n\
        @reinforcer(\"food\", duration=2-s, clock_resume=\"post_consumption\")\n\
        Mult(VI 60-s, Tand(VI 59.5-s, FT 0.5-s), Tand(VI 57-s, FT 3-s), BO=20-s)\n\
          @components(duration=60-s, order=\"random\", max_in_a_row=2, per_session=12,\n\
                      at_end=\"finish\", unobtained=\"keep\")";
    let mut s = from_dsl_str(text).unwrap();
    // (component, length without food, reinforcers) of each presentation.
    let mut presented: Vec<(String, f64, u32)> = Vec::new();
    let mut dark = 0.0;
    let mut before = None;
    let mut over = false;
    let step = 0.1;
    for i in 0..60_000 {
        let t = f64::from(i) * step;
        let out = s.step(t, Some(&ResponseEvent::new(t))).unwrap();
        let now = match out.meta.get("current_component") {
            Some(MetaValue::Str(name)) => Some(name.clone()),
            _ => None,
        };
        over = out.meta.contains_key("finished");
        if over {
            break;
        }
        match &now {
            None => dark += step,
            Some(name) => {
                if before.as_ref() != now.as_ref() {
                    presented.push((name.clone(), 0.0, 0));
                }
                let last = presented.last_mut().unwrap();
                last.1 += step;
                if out.reinforced {
                    last.1 -= 2.0;
                    last.2 += 1;
                }
            }
        }
        before = now;
    }
    assert!(over);
    assert_eq!(presented.len(), 36);
    for name in ["s0", "s1", "s2"] {
        assert_eq!(presented.iter().filter(|p| p.0 == name).count(), 12);
    }
    assert!(presented
        .windows(3)
        .all(|w| w[0].0 != w[1].0 || w[1].0 != w[2].0));
    assert!((dark - 35.0 * 20.0).abs() < 0.2 * 35.0, "{dark}");
    for (name, length, _) in &presented {
        // Only a delay, of 3 s at most, makes a component longer.
        let longest = if name == "s2" { 63.2 } else { 60.7 };
        assert!(*length > 59.8 && *length < longest, "{name} {length}");
    }
    assert!(presented.iter().any(|p| p.0 == "s2" && p.1 > 60.3));
    assert!(presented.iter().map(|p| p.2).sum::<u32>() > 25);
}

#[test]
fn a_count_can_be_written_with_a_point() {
    for text in ["2", "2.0"] {
        let text = format!("Mult(FR 2, FR 3) @components(per_session={text})");
        let spec = spec_from_dsl_str(&text).unwrap();
        assert_eq!(spec["params"]["per_session"], 2);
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
        "Mult(FR 2, FR 3) @components(at_end=\"wait\")".to_string(),
        "Mult(FR 2, FR 3) @components(unobtained=1)".to_string(),
        "Mult(FR 2, FR 3, BO=-5-s)".to_string(),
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
    for name in ["components", "procedure.components"] {
        let text = format!("Mult(FI 5-s, EXT) @{name}(duration=60-s)");
        check_annotations(&text).unwrap();
        assert_eq!(every_second(&text, 125).1, [0, 60, 120]);
    }
    for wrong in ["subjects.components", "procedure.component"] {
        let text = format!("Mult(FI 5-s, EXT) @{wrong}(duration=60-s)");
        assert!(check_annotations(&text).is_err(), "{wrong}");
        assert!(from_dsl_str(&text).is_err(), "{wrong}");
    }
}

/// The names of an import are read; a schedule of it cannot be run.
#[test]
fn a_schedule_of_an_imported_module_is_refused() {
    assert!(from_dsl_str("import contingency_lab\nFR 5").is_ok());
    let result = from_dsl_str("import contingency_lab\nConc(FR 5, contingency_lab.Foo(3))");
    assert!(matches!(result, Err(BridgeError::Config(_))));
}
