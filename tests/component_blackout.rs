//! The blackout between the components of `Multiple` and `Mixed`. The times
//! were worked out by hand.

use contingency::spec::from_spec;
use contingency::types::MetaValue;
use contingency::{ContingencyError, ResponseEvent, Schedule};
use serde_json::{json, Value};

/// What is in force: a component, the blackout, or nothing any more.
#[derive(Debug, Clone, Copy, PartialEq)]
enum At {
    Component(i64),
    Dark,
    Over,
}
use At::{Component, Dark, Over};

fn try_build(
    ty: &str,
    components: Value,
    settings: Value,
) -> Result<Box<dyn Schedule>, ContingencyError> {
    let mut params = settings;
    params["components"] = components;
    from_spec(&json!({"type": ty, "params": params}))
}

fn step(s: &mut dyn Schedule, t: f64) -> (bool, At) {
    let out = s.step(t, Some(&ResponseEvent::new(t))).unwrap();
    let at = match out.meta.get("current_component") {
        Some(MetaValue::Int(i)) => Component(*i),
        Some(MetaValue::Str(name)) => {
            Component(name.strip_prefix("comp_").unwrap().parse().unwrap())
        }
        None if out.meta.get("blackout") == Some(&MetaValue::Bool(true)) => Dark,
        None if out.meta.get("finished") == Some(&MetaValue::Bool(true)) => Over,
        _ => panic!("{out:?}"),
    };
    assert!(!out.reinforced || matches!(at, Component(_)));
    (out.reinforced, at)
}

/// Reinforcement times, and when what is in force changes; one response
/// per second.
fn run(components: Value, settings: Value, last: u32) -> (Vec<u32>, Vec<(u32, At)>) {
    let mut both = Vec::new();
    for ty in ["Multiple", "Mixed"] {
        let mut s = try_build(ty, components.clone(), settings.clone()).unwrap();
        for _ in 0..2 {
            let (mut fired, mut changes) = (Vec::new(), Vec::<(u32, At)>::new());
            for i in 0..=last {
                let (hit, at) = step(&mut *s, f64::from(i));
                if hit {
                    fired.push(i);
                }
                if changes.last().map(|c| c.1) != Some(at) {
                    changes.push((i, at));
                }
            }
            both.push((fired, changes));
            s.reset();
        }
    }
    assert!(both.iter().all(|r| *r == both[0]), "{both:?}");
    both.swap_remove(0)
}

fn fi_ext() -> Value {
    json!([{"type": "FI", "params": {"interval": 5.0}}, {"type": "EXT", "params": {}}])
}

/// The clocks stop: the interval that ran out at 10, the end, reinforces at
/// the return at 26, and the second presentation lasts 10 too. There is no
/// blackout before the first component and after the last.
#[test]
fn a_blackout_separates_the_components() {
    let settings = json!({"component_duration": 10.0, "per_session": 2, "blackout": 3.0});
    let (fired, changes) = run(fi_ext(), settings, 60);
    assert_eq!(fired, [5, 26, 31]);
    assert_eq!(
        changes,
        [
            (0, Component(0)),
            (10, Dark),
            (13, Component(1)),
            (23, Dark),
            (26, Component(0)),
            (36, Dark),
            (39, Component(1)),
            (49, Over)
        ]
    );
}

/// A reinforcer of 2 at 5: the component ends at 12. The reinforcers at 28
/// and 35 make the second presentation last until 42.
#[test]
fn a_blackout_with_the_time_of_the_reinforcers_left_out() {
    let settings = json!({"component_duration": 10.0, "blackout": 3.0, "reinforcer_duration": 2.0});
    let (fired, changes) = run(fi_ext(), settings, 45);
    assert_eq!(fired, [5, 28, 35]);
    assert_eq!(
        changes,
        [
            (0, Component(0)),
            (12, Dark),
            (15, Component(1)),
            (25, Dark),
            (28, Component(0)),
            (42, Dark),
            (45, Component(1))
        ]
    );
}

/// Components that change after each reinforcer: the blackout follows the
/// reinforcer, which the component before it keeps.
#[test]
fn a_blackout_after_each_reinforcer() {
    let components =
        || json!([{"type": "FR", "params": {"n": 1}}, {"type": "FR", "params": {"n": 2}}]);
    let (fired, changes) = run(components(), json!({"blackout": 3.0}), 8);
    assert_eq!(fired, [0, 4, 7]);
    assert_eq!(
        changes,
        [
            (0, Component(0)),
            (1, Dark),
            (3, Component(1)),
            (5, Dark),
            (7, Component(0)),
            (8, Dark)
        ]
    );
    let settings = json!({"blackout": 3.0, "reinforcer_duration": 2.0});
    let (fired, changes) = run(components(), settings, 11);
    assert_eq!(fired, [0, 6, 11]);
    assert_eq!(
        changes,
        [
            (0, Component(0)),
            (2, Dark),
            (5, Component(1)),
            (8, Dark),
            (11, Component(0))
        ]
    );
}

/// FI 5 FT 3 reinforces at 8, after the end at 6; the blackout runs from 8.
#[test]
fn a_blackout_after_a_delay_that_was_finished() {
    let components = json!([
        {"type": "Tandem", "params": {"components": [
            {"type": "FI", "params": {"interval": 5.0}},
            {"type": "FT", "params": {"interval": 3.0}}]}},
        {"type": "EXT", "params": {}}]);
    let settings = json!({"component_duration": 6.0, "at_end": "finish", "blackout": 3.0});
    let (fired, changes) = run(components, settings, 20);
    assert_eq!(fired, [8]);
    assert_eq!(
        changes,
        [
            (0, Component(0)),
            (9, Dark),
            (11, Component(1)),
            (17, Dark),
            (20, Component(0))
        ]
    );
}

/// The steps need not fall on the changes.
#[test]
fn steps_far_apart() {
    let build = || {
        let settings = json!({"component_duration": 10.0, "blackout": 3.0});
        try_build("Mixed", fi_ext(), settings).unwrap()
    };
    // 26 s make one cycle.
    for (t, want) in [
        (9.9, Component(0)),
        (10.0, Dark),
        (12.9, Dark),
        (13.0, Component(1)),
        (24.0, Dark),
        (26.0, Component(0)),
        (2600.0, Component(0)),
        (2611.0, Dark),
        (2614.0, Component(1)),
    ] {
        assert_eq!(step(&mut *build(), t).1, want, "t = {t}");
    }
    let mut s = build();
    for i in 0..2000 {
        // Times in tenths, which have no exact form.
        let tenth = i % 260;
        let want = match tenth {
            0..=99 => Component(0),
            130..=229 => Component(1),
            _ => Dark,
        };
        assert_eq!(step(&mut *s, f64::from(i) * 0.1).1, want, "i = {i}");
    }
}

/// A component that follows itself is separated from itself too.
#[test]
fn every_presentation_is_separated() {
    let settings = json!({"component_duration": 10.0, "order": "random", "seed": 4,
                          "max_in_a_row": 2, "per_session": 12, "blackout": 20.0});
    let (_, changes) = run(fi_ext(), settings, 24 * 30);
    let dark = changes.iter().filter(|c| c.1 == Dark).count();
    assert_eq!(dark, 23);
    assert_eq!(changes.len(), 24 + 23 + 1);
    assert_eq!(changes[47], (24 * 10 + 23 * 20, Over));
    let same = changes
        .windows(3)
        .filter(|w| w[1].1 == Dark && w[0].1 == w[2].1);
    assert!(same.count() > 0);
}

/// Inside another multiple schedule the blackout waits with the rest.
#[test]
fn a_blackout_that_is_interrupted_goes_on() {
    let inner = json!({"type": "Mixed", "params": {
        "components": fi_ext(), "component_duration": 10.0, "blackout": 6.0}});
    let mut s = try_build(
        "Mixed",
        json!([inner, {"type": "EXT", "params": {}}]),
        json!({"component_duration": 12.0}),
    )
    .unwrap();
    // The inner blackout began at 10; 4 of its 6 are left at 24. Its EXT
    // runs from 28 to 36 and from 48 to 50, and its next blackout until 56.
    let mut fired = Vec::new();
    for i in 0..=80 {
        let t = f64::from(i);
        if s.step(t, Some(&ResponseEvent::new(t))).unwrap().reinforced {
            fired.push(i);
        }
    }
    // Inner times 5 and 32: 32 is 8 into the third presentation, 48 + 8.
    assert_eq!(fired[..2], [5, 56]);
}

#[test]
fn zero_is_no_blackout_and_a_negative_one_is_an_error() {
    let timed = |blackout: Value| json!({"component_duration": 10.0, "blackout": blackout});
    assert_eq!(
        run(fi_ext(), timed(json!(0.0)), 60),
        run(fi_ext(), timed(Value::Null), 60)
    );
    for bad in [json!(-1.0), json!("3 s")] {
        assert!(matches!(
            try_build("Multiple", fi_ext(), timed(bad)),
            Err(ContingencyError::Config(_))
        ));
    }
    let s = try_build("Multiple", fi_ext(), timed(json!(3.0))).unwrap();
    assert_eq!(s.state()["blackout"], MetaValue::Float(3.0));
}
