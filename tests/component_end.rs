//! What happens when the time of a component of `Multiple` or `Mixed` is
//! over during a delay of reinforcement, and to a reinforcer that was set
//! up and not obtained. The times were worked out by hand.

use contingency::spec::from_spec;
use contingency::types::MetaValue;
use contingency::{ContingencyError, ResponseEvent, Schedule};
use serde_json::{json, Value};

fn fi(t: f64) -> Value {
    json!({"type": "FI", "params": {"interval": t}})
}

fn ft(t: f64) -> Value {
    json!({"type": "FT", "params": {"interval": t}})
}

fn ext() -> Value {
    json!({"type": "EXT", "params": {}})
}

fn tandem(links: Value) -> Value {
    json!({"type": "Tandem", "params": {"components": links}})
}

fn try_build(
    ty: &str,
    components: Value,
    settings: Value,
) -> Result<Box<dyn Schedule>, ContingencyError> {
    let mut params = settings;
    params["components"] = components;
    from_spec(&json!({"type": ty, "params": params}))
}

/// Reinforcement times and component onsets of steps 1 s apart; a
/// response at every step for which `responds` is true.
fn run(
    components: Value,
    settings: Value,
    last: u32,
    responds: fn(u32) -> bool,
) -> (Vec<u32>, Vec<u32>) {
    let mut both = Vec::new();
    for ty in ["Multiple", "Mixed"] {
        let mut s = try_build(ty, components.clone(), settings.clone()).unwrap();
        for _ in 0..2 {
            let (mut fired, mut onsets, mut current) = (Vec::new(), Vec::new(), None);
            for i in 0..=last {
                let t = f64::from(i);
                let event = responds(i).then(|| ResponseEvent::new(t));
                let out = s.step(t, event.as_ref()).unwrap();
                if out.reinforced {
                    fired.push(i);
                }
                let component: Option<MetaValue> = out.meta.get("current_component").cloned();
                if component != current {
                    onsets.push(i);
                    current = component;
                }
            }
            both.push((fired, onsets));
            s.reset();
        }
    }
    assert!(both.iter().all(|r| *r == both[0]), "{both:?}");
    both.swap_remove(0)
}

fn always(_: u32) -> bool {
    true
}

/// FI 5 is completed at 5, so the reinforcer is due at 8; the component is
/// over at 6. The step at 8 still belongs to it, so the next one shows at
/// 9; it lasts 6 from 8.
#[test]
fn finish_keeps_the_component_until_the_reinforcer() {
    let components = json!([tandem(json!([fi(5.0), ft(3.0)])), ext()]);
    let settings = json!({"component_duration": 6.0, "at_end": "finish"});
    let (fired, onsets) = run(components.clone(), settings, 30, always);
    // Back at 14: FI until 19, delay until 22, although 20 is the end.
    assert_eq!(fired, [8, 22]);
    assert_eq!(onsets, [0, 9, 14, 23, 28]);

    // Cut, the default: the rest of the delay runs in the next presentation.
    for settings in [
        json!({"component_duration": 6.0}),
        json!({"component_duration": 6.0, "at_end": "cut"}),
        json!({"component_duration": 6.0, "at_end": "cut", "unobtained": "keep"}),
    ] {
        let (fired, onsets) = run(components.clone(), settings, 15, always);
        assert_eq!(fired, [14]);
        assert_eq!(onsets, [0, 6, 12]);
    }
}

/// The reinforcer lasts 4: the component goes on until 12, when the
/// reinforcer is over, and the next one lasts 6 from there.
#[test]
fn finish_with_the_time_of_the_reinforcers_left_out() {
    let components = json!([tandem(json!([fi(5.0), ft(3.0)])), ext()]);
    let settings = json!({"component_duration": 6.0, "at_end": "finish",
                          "reinforcer_duration": 4.0});
    let (fired, onsets) = run(components, settings, 25, always);
    assert_eq!(fired, [8]);
    assert_eq!(onsets, [0, 12, 18]);
}

/// Only a delay keeps the component: an interval that is still running, or
/// has run out without a response, does not. Nor does an FT that no
/// response has started.
#[test]
fn finish_does_not_wait_for_a_response() {
    let settings = || json!({"component_duration": 6.0, "at_end": "finish"});
    for first in [
        fi(5.0),
        fi(20.0),
        ft(20.0),
        tandem(json!([fi(5.0), ft(3.0)])),
    ] {
        let (fired, onsets) = run(json!([first, ext()]), settings(), 11, |_| false);
        assert_eq!(fired, Vec::<u32>::new());
        assert_eq!(onsets, [0, 6]);
    }
}

/// Without a step in between, the reinforcer comes at the first step after
/// the delay, and the component changes there.
#[test]
fn finish_with_steps_far_apart() {
    let mut s = try_build(
        "Mixed",
        json!([tandem(json!([fi(5.0), ft(3.0)])), ext()]),
        json!({"component_duration": 6.0, "at_end": "finish"}),
    )
    .unwrap();
    let mut at = |t: f64| {
        let out = s.step(t, Some(&ResponseEvent::new(t))).unwrap();
        (out.reinforced, out.meta["current_component"].clone())
    };
    assert_eq!(at(5.0), (false, MetaValue::Int(0)));
    assert_eq!(at(20.0), (true, MetaValue::Int(0)));
    assert_eq!(at(25.9), (false, MetaValue::Int(1)));
    assert_eq!(at(26.0), (false, MetaValue::Int(0)));
}

/// A delay in one alternative of a concurrent schedule keeps the component
/// too, and a reinforcer of the other one does not end it.
#[test]
fn finish_with_a_concurrent_component() {
    let conc = json!({"type": "Concurrent", "params": {"components": {
        "main": tandem(json!([fi(5.0), ft(5.0)])), "other": ft(8.0)}}});
    let settings = json!({"component_duration": 6.0, "at_end": "finish"});
    let (fired, onsets) = run(json!([conc, ext()]), settings, 12, always);
    assert_eq!(fired, [8, 10]);
    assert_eq!(onsets, [0, 11]);
}

/// The interval ran out at 5 and no response came before the end at 10.
#[test]
fn cancel_takes_back_a_reinforcer_that_was_not_obtained() {
    let responds: fn(u32) -> bool = |t| t >= 11;
    let run_with = |components: Value, unobtained: &str| {
        let settings = json!({"component_duration": 10.0, "unobtained": unobtained});
        run(components, settings, 29, responds).0
    };
    let components = json!([fi(5.0), ext()]);
    assert_eq!(run_with(components.clone(), "keep"), [20, 25]);
    // The next interval starts with the next presentation.
    assert_eq!(run_with(components, "cancel"), [25]);

    // An interval that has not run out goes on where it was.
    for unobtained in ["keep", "cancel"] {
        assert_eq!(run_with(json!([fi(13.0), ext()]), unobtained), [23]);
    }
}

#[test]
fn cancel_with_other_components() {
    let settings = || json!({"component_duration": 10.0, "unobtained": "cancel"});
    let late: fn(u32) -> bool = |t| t >= 11;
    let alternative = json!({"type": "Alternative",
        "params": {"first": fi(5.0), "second": {"type": "FR", "params": {"n": 50}}}});
    let concurrent = json!({"type": "Concurrent",
        "params": {"components": {"main": fi(5.0), "other": fi(100.0)}}});
    let hold = json!({"type": "LimitedHold", "params": {"inner": fi(5.0), "hold": 8.0}});
    for component in [
        alternative,
        concurrent,
        hold,
        tandem(json!([fi(5.0), ft(1.0)])),
    ] {
        let first = i32::from(component["type"] == "Tandem") as u32 + 25;
        let (fired, _) = run(json!([component, ext()]), settings(), 27, late);
        assert_eq!(fired, [first], "{component}");
    }
    // The FR 3 after the interval is still to come: nothing is set up.
    let link = json!({"type": "FR", "params": {"n": 3}});
    let (fired, _) = run(
        json!([tandem(json!([fi(5.0), link])), ext()]),
        settings(),
        25,
        late,
    );
    assert_eq!(fired, [23]);
}

/// Cut during the delay and cancelled: the component starts again from its
/// first link, with a new interval.
#[test]
fn cancel_during_a_delay() {
    let settings = json!({"component_duration": 7.0, "at_end": "cut", "unobtained": "cancel"});
    let components = json!([tandem(json!([fi(5.0), ft(3.0)])), ext()]);
    let (fired, _) = run(components, settings.clone(), 60, always);
    assert_eq!(fired, Vec::<u32>::new());

    // A delay of 2 is over within the next presentations: 5 + 2 = 7 is the
    // end itself, so only the shorter one of 1 is delivered.
    let components = json!([tandem(json!([fi(5.0), ft(1.0)])), ext()]);
    let (fired, _) = run(components, settings, 21, always);
    assert_eq!(fired, [6, 19]);
}

/// VI goes on with its next interval, as after a missed limited hold.
#[test]
fn cancel_takes_the_next_interval_of_a_vi() {
    let vi = json!({"type": "VI", "params": {"mean_interval": 5.0, "n_intervals": 12, "seed": 3}});
    let mut alone = from_spec(&vi).unwrap();
    // The first two intervals, from a schedule used alone.
    let mut times = Vec::new();
    for i in 0..60_000 {
        let t = f64::from(i) / 100.0;
        if alone
            .step(t, Some(&ResponseEvent::new(t)))
            .unwrap()
            .reinforced
        {
            times.push(t);
        }
    }
    let (first, second) = (times[0], times[1] - times[0]);
    let end = first + 1.0;
    let mut s = try_build(
        "Mixed",
        json!([vi, ext()]),
        json!({"component_duration": end, "unobtained": "cancel"}),
    )
    .unwrap();
    // Back at 2 * end; the second interval runs from there.
    let start = 2.0 * end;
    let mut hits = (0..60_000)
        .map(|i| start + f64::from(i) / 100.0)
        .filter(|&t| {
            t < start + end && s.step(t, Some(&ResponseEvent::new(t))).unwrap().reinforced
        });
    if second < end {
        let hit = hits.next().unwrap();
        assert!((hit - start - second).abs() < 0.03, "{hit} {second}");
    } else {
        assert_eq!(hits.next(), None);
    }
}

#[test]
fn settings_that_cannot_be_followed_are_errors() {
    let plain = json!([fi(5.0), ext()]);
    let unit = json!({"type": "SecondOrder", "params": {"overall": fi(5.0), "unit": fi(1.0)}});
    for (components, settings) in [
        (plain.clone(), json!({"at_end": "wait"})),
        (plain, json!({"unobtained": "lose"})),
        // The schedule cannot tell what is set up inside this component.
        (json!([unit.clone(), ext()]), json!({"at_end": "finish"})),
        (json!([unit, ext()]), json!({"unobtained": "cancel"})),
    ] {
        for ty in ["Multiple", "Mixed"] {
            let result = try_build(ty, components.clone(), settings.clone());
            assert!(
                matches!(result, Err(ContingencyError::Config(_))),
                "{settings}"
            );
        }
    }
}
