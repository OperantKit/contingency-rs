//! How many times in a row a component of `Multiple` or `Mixed` can be
//! presented, and how many times in a session.

use contingency::spec::from_spec;
use contingency::types::MetaValue;
use contingency::{ContingencyError, ResponseEvent, Schedule};
use serde_json::{json, Value};

fn schedule(ty: &str, components: usize, settings: Value) -> Box<dyn Schedule> {
    try_schedule(ty, components, settings).unwrap()
}

fn try_schedule(
    ty: &str,
    components: usize,
    settings: Value,
) -> Result<Box<dyn Schedule>, ContingencyError> {
    let mut params = settings;
    params["components"] = (0..components)
        .map(|_| json!({"type": "FI", "params": {"interval": 5.0}}))
        .collect();
    from_spec(&json!({"type": ty, "params": params}))
}

/// The component in force at `t`, or `None` when all have been presented.
fn component_at(s: &mut dyn Schedule, t: f64) -> Option<usize> {
    let out = s.step(t, Some(&ResponseEvent::new(t))).unwrap();
    match out.meta.get("current_component") {
        Some(MetaValue::Int(i)) => Some(*i as usize),
        Some(MetaValue::Str(name)) => Some(name.strip_prefix("comp_").unwrap().parse().unwrap()),
        None => {
            assert_eq!(out.meta.get("finished"), Some(&MetaValue::Bool(true)));
            assert!(!out.reinforced);
            None
        }
        other => panic!("current_component: {other:?}"),
    }
}

/// The components presented, one per period of 10, over `n` periods.
fn presented(s: &mut dyn Schedule, n: usize) -> Vec<Option<usize>> {
    (0..n)
        .map(|k| component_at(s, k as f64 * 10.0 + 1.0))
        .collect()
}

fn longest_run(order: &[usize]) -> usize {
    let mut longest = 0;
    let mut run = 0;
    for (i, c) in order.iter().enumerate() {
        run = if i > 0 && order[i - 1] == *c {
            run + 1
        } else {
            1
        };
        longest = longest.max(run);
    }
    longest
}

#[test]
fn a_fixed_order_ends_after_the_presentations_of_a_session() {
    for ty in ["Multiple", "Mixed"] {
        let settings = json!({"component_duration": 10.0, "per_session": 2});
        let mut s = schedule(ty, 2, settings);
        assert_eq!(component_at(&mut *s, 39.0), Some(1));
        // The period ends at 40, and nothing is reinforced after it.
        for t in 40..60 {
            assert_eq!(component_at(&mut *s, f64::from(t)), None, "t = {t}");
        }
        assert_eq!(s.state()["finished"], MetaValue::Bool(true));
        s.reset();
        assert_eq!(s.state()["finished"], MetaValue::Bool(false));
        assert_eq!(
            presented(&mut *s, 5),
            vec![Some(0), Some(1), Some(0), Some(1), None]
        );
    }
}

/// Podlesnik et al. (2006): three components, 12 presentations of each, the
/// same one no more than twice in a row, the first one random too.
#[test]
fn every_component_is_presented_per_session_times() {
    let mut firsts = [0; 3];
    for seed in 0..60 {
        let mut s = schedule(
            "Multiple",
            3,
            json!({"component_duration": 10.0, "order": "random", "seed": seed,
                   "max_in_a_row": 2, "per_session": 12}),
        );
        let all = presented(&mut *s, 37);
        assert_eq!(all[36], None);
        let order: Vec<usize> = all[..36].iter().map(|c| c.unwrap()).collect();
        for c in 0..3 {
            assert_eq!(order.iter().filter(|&&o| o == c).count(), 12, "seed {seed}");
        }
        assert!(longest_run(&order) <= 2, "seed {seed}: {order:?}");
        firsts[order[0]] += 1;
        s.reset();
        assert_eq!(presented(&mut *s, 37), all, "reset replays the order");
    }
    assert!(firsts.iter().all(|&n| n >= 8), "{firsts:?}");
}

/// A draw that would leave too many of one component for the end is not
/// made, so the list always runs out.
#[test]
fn the_limit_never_leaves_a_component_over() {
    for (components, max_in_a_row, per_session) in [
        (2, 1, 5),
        (2, 2, 7),
        (3, 1, 4),
        (3, 2, 6),
        (4, 1, 3),
        (2, 3, 4),
    ] {
        for seed in 0..200 {
            let mut s = schedule(
                "Mixed",
                components,
                json!({"component_duration": 10.0, "order": "random", "seed": seed,
                       "max_in_a_row": max_in_a_row, "per_session": per_session}),
            );
            let total = components * per_session;
            let all = presented(&mut *s, total + 1);
            assert_eq!(all[total], None);
            let order: Vec<usize> = all[..total].iter().map(|c| c.unwrap()).collect();
            for c in 0..components {
                assert_eq!(order.iter().filter(|&&o| o == c).count(), per_session);
            }
            assert!(longest_run(&order) <= max_in_a_row, "{order:?}");
        }
    }
}

/// Without a limit the list alone decides, so runs longer than the limit
/// above occur.
#[test]
fn per_session_alone_draws_from_the_list() {
    let mut longest = 0;
    for seed in 0..40 {
        let mut s = schedule(
            "Mixed",
            2,
            json!({"component_duration": 10.0, "order": "random", "seed": seed,
                   "per_session": 12}),
        );
        let all = presented(&mut *s, 25);
        let order: Vec<usize> = all[..24].iter().map(|c| c.unwrap()).collect();
        assert_eq!(order.iter().sum::<usize>(), 12);
        assert_eq!(all[24], None);
        longest = longest.max(longest_run(&order));
    }
    assert!(longest > 3, "{longest}");
}

#[test]
fn a_limit_alone_keeps_the_probabilities_equal() {
    let settings = |limit: Value| json!({"component_duration": 10.0, "order": "random", "seed": 5, "max_in_a_row": limit});
    let mut s = schedule("Mixed", 2, settings(json!(3)));
    let order: Vec<usize> = presented(&mut *s, 4000)
        .iter()
        .map(|c| c.unwrap())
        .collect();
    assert_eq!(order[0], 0);
    assert_eq!(longest_run(&order), 3);
    // Below the limit a component follows itself half of the time.
    let after_change: Vec<bool> = (1..order.len() - 1)
        .filter(|&i| order[i] != order[i - 1])
        .map(|i| order[i + 1] == order[i])
        .collect();
    let repeats = after_change.iter().filter(|&&r| r).count() as f64 / after_change.len() as f64;
    assert!((repeats - 0.5).abs() < 0.04, "{repeats}");
    // A limit that is never reached changes nothing.
    let mut never = schedule("Mixed", 2, settings(json!(1000)));
    let mut without = schedule("Mixed", 2, settings(Value::Null));
    assert_eq!(presented(&mut *never, 300), presented(&mut *without, 300));
}

/// Components that change after each reinforcer are counted too.
#[test]
fn presentations_that_end_at_a_reinforcer_count() {
    let mut s = from_spec(&json!({"type": "Mixed", "params": {
        "components": [{"type": "FR", "params": {"n": 1}}, {"type": "FR", "params": {"n": 2}}],
        "per_session": 2}}))
    .unwrap();
    let got: Vec<Option<usize>> = (1..9)
        .map(|t| component_at(&mut *s, f64::from(t)))
        .collect();
    assert_eq!(
        got,
        [
            Some(0),
            Some(1),
            Some(1),
            Some(0),
            Some(1),
            Some(1),
            None,
            None
        ]
    );
}

#[test]
fn settings_that_cannot_be_followed_are_errors() {
    for settings in [
        json!({"max_in_a_row": 2}),
        json!({"max_in_a_row": 0, "order": "random"}),
        json!({"per_session": 0}),
        json!({"per_session": 1.5}),
    ] {
        for ty in ["Multiple", "Mixed"] {
            assert!(
                matches!(
                    try_schedule(ty, 2, settings.clone()),
                    Err(ContingencyError::Config(_))
                ),
                "{settings}"
            );
        }
    }
}

/// Without the settings the state has no new keys.
#[test]
fn state_reports_the_settings_only_when_given() {
    let plain = schedule("Multiple", 2, json!({"component_duration": 10.0}));
    let state = plain.state();
    assert!(!["max_in_a_row", "per_session", "finished"]
        .iter()
        .any(|k| state.contains_key(*k)));
    let limited = schedule(
        "Multiple",
        2,
        json!({"order": "random", "seed": 1, "max_in_a_row": 2, "per_session": 3}),
    );
    let state = limited.state();
    assert_eq!(state["max_in_a_row"], MetaValue::Int(2));
    assert_eq!(state["per_session"], MetaValue::Int(3));
}
