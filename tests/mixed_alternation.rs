//! `Mixed` changes components as `Multiple` does: after each reinforcer,
//! or by time, in the order given or at random, with or without the time
//! of the reinforcers. Only the name of the component in `meta` differs.

use contingency::schedules::{Mixed, Multiple, EXT, FI, FR, VI};
use contingency::spec::from_spec;
use contingency::types::MetaValue;
use contingency::{ContingencyError, ResponseEvent, Schedule};
use serde_json::json;

type Boxed = Box<dyn Schedule>;

fn fi_ext() -> Vec<Boxed> {
    vec![Box::new(FI::new(5.0).unwrap()), Box::new(EXT::new())]
}

/// `(reinforced, component index)` of a response at `t`.
fn respond(s: &mut dyn Schedule, t: f64) -> (bool, i64) {
    let out = s.step(t, Some(&ResponseEvent::new(t))).unwrap();
    let index = match out.meta.get("current_component") {
        Some(MetaValue::Int(i)) => *i,
        Some(MetaValue::Str(name)) => name.strip_prefix("comp_").unwrap().parse().unwrap(),
        other => panic!("current_component: {other:?}"),
    };
    (out.reinforced, index)
}

fn run(s: &mut dyn Schedule, seconds: u32) -> Vec<(bool, i64)> {
    (0..=seconds).map(|t| respond(s, f64::from(t))).collect()
}

fn onsets(steps: &[(bool, i64)]) -> Vec<usize> {
    (0..steps.len())
        .filter(|&i| i == 0 || steps[i].1 != steps[i - 1].1)
        .collect()
}

#[test]
fn components_change_every_duration() {
    let mut s = Mixed::new(fi_ext())
        .unwrap()
        .with_component_duration(60.0)
        .unwrap();
    assert_eq!(s.component_duration(), Some(60.0));
    assert_eq!(onsets(&run(&mut s, 200)), vec![0, 60, 120, 180]);
    // Without it, extinction never ends.
    let mut plain = Mixed::new(fi_ext()).unwrap();
    assert_eq!(onsets(&run(&mut plain, 200)), vec![0, 6]);
}

#[test]
fn the_time_of_the_reinforcers_is_left_out() {
    let mut s = Mixed::new(fi_ext())
        .unwrap()
        .with_component_duration(10.0)
        .unwrap()
        .with_reinforcer_duration(4.0)
        .unwrap();
    assert_eq!(s.reinforcer_durations(), Some(&[4.0, 4.0][..]));
    // FI 5 reinforces at 5 (until 9); the component ends at 14, and
    // extinction at 24, where the interval that ran out reinforces.
    let steps = run(&mut s, 24);
    assert_eq!(onsets(&steps), vec![0, 14, 24]);
    let hits: Vec<usize> = (0..steps.len()).filter(|&i| steps[i].0).collect();
    assert_eq!(hits, vec![5, 24]);
}

#[test]
fn mixed_decides_as_multiple_does() {
    let components = || -> Vec<Boxed> {
        vec![
            Box::new(VI::new(7.0, 12, Some(3)).unwrap()),
            Box::new(FR::new(9).unwrap()),
            Box::new(EXT::new()),
        ]
    };
    for (duration, random, reinforcer) in [
        (None, false, None),
        (Some(20.0), false, None),
        (Some(20.0), true, None),
        (Some(20.0), true, Some(vec![2.0, 6.0, 0.0])),
        (Some(20.0), false, Some(vec![3.0; 3])),
    ] {
        let mut mixed = Mixed::new(components()).unwrap();
        let mut multiple = Multiple::new(components(), None).unwrap();
        if let Some(d) = duration {
            mixed = mixed.with_component_duration(d).unwrap();
            multiple = multiple.with_component_duration(d).unwrap();
        }
        if random {
            mixed = mixed.with_random_order(Some(11));
            multiple = multiple.with_random_order(Some(11));
            assert!(mixed.is_random_order());
        }
        if let Some(r) = reinforcer {
            mixed = mixed.with_reinforcer_durations(r.clone()).unwrap();
            multiple = multiple.with_reinforcer_durations(r).unwrap();
        }
        let first = run(&mut mixed, 600);
        assert_eq!(first, run(&mut multiple, 600));
        assert!(first.iter().any(|s| s.0) && first.iter().any(|s| s.1 == 1));
        mixed.reset();
        assert_eq!(run(&mut mixed, 600), first);
        mixed.restart(700.0, true);
        multiple.restart(700.0, true);
        for t in 701..900 {
            let t = f64::from(t);
            assert_eq!(respond(&mut mixed, t), respond(&mut multiple, t), "at {t}");
        }
    }
}

#[test]
fn invalid_settings_are_rejected() {
    let mixed = || Mixed::new(fi_ext()).unwrap();
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            mixed().with_component_duration(bad),
            Err(ContingencyError::Config(_))
        ));
    }
    for bad in [-1.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            mixed().with_reinforcer_duration(bad),
            Err(ContingencyError::Config(_))
        ));
    }
    assert!(mixed().with_reinforcer_durations(vec![1.0]).is_err());
}

#[test]
fn the_spec_takes_the_same_settings_as_multiple() {
    let components = json!([
        {"type": "FI", "params": {"interval": 5.0}},
        {"type": "EXT", "params": {}},
    ]);
    let build = |extra: serde_json::Value| {
        let mut params = json!({ "components": components });
        for (k, v) in extra.as_object().unwrap() {
            params[k] = v.clone();
        }
        from_spec(&json!({"type": "Mixed", "params": params}))
    };
    let mut s =
        build(json!({"component_duration": 10.0, "reinforcer_duration": [4.0, 0.0]})).unwrap();
    assert_eq!(onsets(&run(s.as_mut(), 24)), vec![0, 14, 24]);
    let state = s.state();
    assert_eq!(state["component_duration"], MetaValue::Float(10.0));
    assert_eq!(
        state["reinforcer_duration"],
        MetaValue::FloatList(vec![4.0, 0.0])
    );
    let s = build(json!({"order": "random", "seed": 4})).unwrap();
    assert_eq!(s.state()["random_order"], MetaValue::Bool(true));
    for bad in [
        json!({"seed": 4}),
        json!({"order": "blocked"}),
        json!({"component_duration": 0.0}),
        json!({"reinforcer_duration": "long"}),
    ] {
        assert!(build(bad.clone()).is_err(), "{bad}");
    }
}
