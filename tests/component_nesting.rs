//! The ends of the components and the blackouts with schedules inside the
//! components, and inside other schedules. The times were worked out by
//! hand.

use contingency::spec::from_spec;
use contingency::types::MetaValue;
use contingency::{ResponseEvent, Schedule};
use serde_json::{json, Value};

fn schedule(ty: &str, params: Value) -> Value {
    json!({"type": ty, "params": params})
}

fn timed(ty: &str, t: f64) -> Value {
    schedule(ty, json!({"interval": t}))
}

fn fr(n: u32) -> Value {
    schedule("FR", json!({"n": n}))
}

fn ext() -> Value {
    schedule("EXT", json!({}))
}

fn mixed(components: Value, mut settings: Value) -> Value {
    settings["components"] = components;
    schedule("Mixed", settings)
}

/// What each step says: `!` for a reinforcer, `-` during a blackout, `.`
/// otherwise. A step is a time and the operandum of a response, if any.
fn run(spec: &Value, steps: &[(f64, &str)]) -> String {
    let mut s: Box<dyn Schedule> = from_spec(spec).unwrap();
    steps
        .iter()
        .map(|&(t, operandum)| {
            let event = (!operandum.is_empty()).then(|| ResponseEvent::on(operandum, t));
            let out = s.step(t, event.as_ref()).unwrap();
            match out.meta.get("blackout") {
                _ if out.reinforced => '!',
                Some(MetaValue::Bool(true)) => '-',
                _ => '.',
            }
        })
        .collect()
}

/// The delay is over at 11, but the changeover delay, until 12, keeps the
/// reinforcer: the component ends there, without a reinforcer.
#[test]
fn a_finished_delay_can_end_without_a_reinforcer() {
    let conc = schedule(
        "Concurrent",
        json!({"components": {
            "a": ext(),
            "b": schedule("Tandem", json!({"components": [fr(1), timed("FT", 3.0)]}))},
            "cod": 4.0}),
    );
    let spec = mixed(
        json!([conc, fr(1)]),
        json!({"component_duration": 10.0, "at_end": "finish"}),
    );
    // FR 1 from 11 to 21; the changeover delay has 1 left at the return.
    let steps = [
        (1.0, "a"),
        (8.0, "b"),
        (11.0, "b"),
        (12.0, "b"),
        (20.9, "b"),
        (21.0, "b"),
        (22.0, "b"),
    ];
    assert_eq!(run(&spec, &steps), "...!!.!");
}

/// The tandem on `b` is completed at 8, within the changeover delay.
#[test]
fn cancel_takes_back_what_a_changeover_delay_holds() {
    let conc = schedule(
        "Concurrent",
        json!({"components": {"a": fr(1),
            "b": schedule("Tandem", json!({"components": [fr(1), fr(1)]}))},
            "cod": 3.0}),
    );
    let steps = [
        (1.0, "a"),
        (7.0, "b"),
        (8.0, "b"),
        (12.0, ""),
        (21.0, "b"),
        (22.0, "b"),
    ];
    for (unobtained, want) in [("keep", "!...!!"), ("cancel", "!....!")] {
        let spec = mixed(
            json!([conc, ext()]),
            json!({"component_duration": 10.0, "unobtained": unobtained}),
        );
        assert_eq!(run(&spec, &steps), want, "{unobtained}");
    }
}

/// A delay is one with a punisher on it, and with another way to end it.
#[test]
fn a_delay_inside_another_schedule() {
    let ft = timed("FT", 5.0);
    for delay in [
        ft.clone(),
        schedule("Overlay", json!({"base": ft, "punisher": fr(9)})),
        schedule("Alternative", json!({"first": ft, "second": fr(9)})),
        schedule("Alternative", json!({"first": fr(9), "second": ft})),
        schedule(
            "Concurrent",
            json!({"components": {"main": ft, "x": ext()}}),
        ),
    ] {
        let component = schedule("Tandem", json!({"components": [fr(1), delay]}));
        let spec = |settings: Value| mixed(json!([component, ext()]), settings);
        let steps = [
            (0.0, ""),
            (8.0, "main"),
            (11.0, ""),
            (13.0, ""),
            (14.0, ""),
            (22.9, ""),
            (24.0, ""),
        ];
        let finish = spec(json!({"component_duration": 10.0, "at_end": "finish"}));
        assert_eq!(run(&finish, &steps), "...!...", "{delay}");
        let cancel = spec(json!({"component_duration": 10.0, "unobtained": "cancel"}));
        assert_eq!(run(&cancel, &steps), ".......", "{delay}");
        let keep = spec(json!({"component_duration": 10.0}));
        assert_eq!(run(&keep, &steps), "......!", "{delay}");
    }
}

/// Nobody stepped the schedule when the time was over at 5.
#[test]
fn cancel_takes_back_a_response_independent_reinforcer() {
    let vt = schedule(
        "VT",
        json!({"mean_interval": 5.0, "n_intervals": 1, "seed": 1}),
    );
    let dro = schedule("DRO", json!({"interval": 5.0}));
    let momentary = schedule("DRO", json!({"interval": 5.0, "dro_type": "momentary"}));
    let ft = timed("FT", 5.0);
    let either = schedule(
        "Alternative",
        json!({"first": timed("FI", 100.0), "second": ft}),
    );
    for component in [ft, vt, dro, momentary, either] {
        let steps = [
            (0.0, ""),
            (4.0, ""),
            (12.0, ""),
            (20.0, ""),
            (24.9, ""),
            (25.0, ""),
        ];
        for (unobtained, want) in [("keep", "...!.!"), ("cancel", ".....!")] {
            let spec = mixed(
                json!([component, ext()]),
                json!({"component_duration": 10.0, "unobtained": unobtained}),
            );
            // Whether it comes at the return, at 20. An alternative schedule
            // starts its timers anew after a reinforcer.
            let got = run(&spec, &steps);
            assert_eq!(got[..4], want[..4], "{unobtained} {component}");
        }
    }
}

/// The inner reinforcer comes at 1, the outer FR 1 is completed at 2. Its
/// reinforcer lasts until 5, and then comes the inner blackout until 10.
#[test]
fn a_blackout_after_a_reinforcer_survives_a_change_outside() {
    let inner = mixed(
        json!([fr(1), fr(1)]),
        json!({"blackout": 5.0, "reinforcer_duration": 3.0}),
    );
    let steps: Vec<(f64, &str)> = (1..=10).map(|t| (f64::from(t), "main")).collect();
    assert_eq!(
        run(&mixed(json!([inner, fr(1)]), json!({})), &steps),
        "!!..-----!"
    );
}

/// The inner component changes at 4 and its blackout is over at 6. The
/// outer FR 1 is completed at 19, and back at 20 its reinforcer lasts until
/// 22, which is no blackout.
#[test]
fn a_blackout_that_is_over_is_not_shown_again() {
    let inner = mixed(
        json!([ext(), ext()]),
        json!({"component_duration": 4.0, "blackout": 2.0, "reinforcer_duration": 3.0}),
    );
    let spec = mixed(json!([inner, fr(1)]), json!({"component_duration": 10.0}));
    let steps = [
        (0.0, ""),
        (5.0, ""),
        (7.0, ""),
        (9.0, ""),
        (19.0, "main"),
        (20.0, ""),
        (21.5, ""),
    ];
    assert_eq!(run(&spec, &steps), ".-..!..");
}

/// The FI 6 is reinforced at 6, during the blackout from 5 to 7. The
/// reinforcer lasts until 12, and the FI 3 runs from there.
#[test]
fn a_restart_during_a_blackout_starts_with_the_reinforcer() {
    for blackout in [0.0, 2.0] {
        let inner = mixed(
            json!([timed("FI", 3.0), ext()]),
            json!({"component_duration": 5.0, "reinforcer_duration": 6.0, "blackout": blackout}),
        );
        let spec = schedule(
            "Alternative",
            json!({"first": inner, "second": timed("FI", 6.0)}),
        );
        let steps = [
            (0.0, ""),
            (5.5, ""),
            (6.0, "main"),
            (9.9, "main"),
            (10.0, "main"),
        ];
        let got = run(&spec, &steps);
        assert_eq!(&got[2..], "!..", "{blackout}");
    }
}

#[test]
fn a_time_without_end_is_an_error() {
    let spec = mixed(json!([ext(), ext()]), json!({"component_duration": 1.0}));
    let mut s = from_spec(&spec).unwrap();
    assert!(s.step(f64::INFINITY, None).is_err());
}
