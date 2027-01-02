//! A seed for the draws that the text gives no seed for.
#![cfg(feature = "dsl")]

use contingency::dsl::{from_dsl_str_seeded, spec_from_dsl_str, spec_from_dsl_str_seeded};
use contingency::{ResponseEvent, Schedule};

/// Times of the reinforced responses, one response every 0.5 s.
fn reinforced(schedule: &mut dyn Schedule) -> Vec<f64> {
    (1..400)
        .map(|i| f64::from(i) * 0.5)
        .filter(|&t| {
            let response = ResponseEvent::new(t);
            schedule.step(t, Some(&response)).unwrap().reinforced
        })
        .collect()
}

#[test]
fn equals_an_algorithm_around_the_text() {
    for text in [
        "VI 10-s",
        "RI 10-s",
        "VR 5",
        "Conc(VI 10-s, VI 10-s, COD=2-s)",
        "Mult(VI 5-s, VR 3) @components(duration=60-s, order=\"random\")",
    ] {
        let (spec, taken) = spec_from_dsl_str_seeded(text, 7).unwrap();
        let written = format!("@algorithm(\"fleshler-hoffman\", seed=7)\n{text}");
        assert_eq!(spec, spec_from_dsl_str(&written).unwrap(), "{text}");
        assert!(taken, "{text}");
    }
}

#[test]
fn the_same_seed_gives_the_same_session() {
    let run = |seed| reinforced(from_dsl_str_seeded("VI 10-s", seed).unwrap().0.as_mut());
    assert_eq!(run(7), run(7));
    assert_ne!(run(7), run(8));
}

#[test]
fn components_draw_different_values() {
    let (spec, _) = spec_from_dsl_str_seeded("Conc(VI 10-s, VI 10-s)", 7).unwrap();
    let text = spec.to_string();
    assert!(
        text.contains("\"seed\":7") && text.contains("\"seed\":8"),
        "{text}"
    );
}

#[test]
fn a_seed_in_the_text_goes_first() {
    let text = "VI 10-s @algorithm(\"fleshler-hoffman\", seed=3)";
    let (spec, taken) = spec_from_dsl_str_seeded(text, 7).unwrap();
    assert_eq!(spec, spec_from_dsl_str(text).unwrap());
    assert!(!taken);
    // An annotation without a seed leaves the draws to the seed around it.
    let text = "VI 10-s @algorithm(\"fleshler-hoffman\", n=6)";
    assert!(spec_from_dsl_str_seeded(text, 7).unwrap().1);
}

#[test]
fn a_schedule_without_draws_takes_none() {
    for text in ["FR 3", "Conc(FR 3, FI 10-s)", "EXT"] {
        let (spec, taken) = spec_from_dsl_str_seeded(text, 7).unwrap();
        assert_eq!(spec, spec_from_dsl_str(text).unwrap(), "{text}");
        assert!(!taken, "{text}");
    }
}

#[test]
fn a_seed_beyond_the_range_is_refused() {
    assert!(spec_from_dsl_str_seeded("VI 10-s", u64::MAX).is_err());
}
