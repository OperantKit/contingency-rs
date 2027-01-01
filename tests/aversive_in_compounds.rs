//! Schedules that start again after a reinforcer of the compound around them.
//!
//! EXT never reinforces, so `Alternative(S, EXT)` reinforces when S alone does,
//! and so does any nesting of the two.

use contingency::{from_spec, Outcome, ResponseEvent, Schedule};
use serde_json::{json, Value};

fn build(spec: &Value) -> Box<dyn Schedule> {
    from_spec(spec).unwrap_or_else(|e| panic!("from_spec({spec}) failed: {e}"))
}

fn alt(first: Value, second: Value) -> Value {
    json!({"type": "Alternative", "params": {"first": first, "second": second}})
}

fn ext() -> Value {
    json!({"type": "EXT"})
}

/// The reinforcer of a step. A compound has labels of its own.
fn told(out: &Outcome) -> String {
    format!("{:?} {:?}", out.reinforced, out.reinforcer)
}

/// Every `tick`, and a response at every `every`th step (0: none).
fn compare(spec: &Value, tick: f64, every: usize, operandum: &str) -> Result<(), String> {
    let around = [
        alt(spec.clone(), ext()),
        alt(ext(), spec.clone()),
        alt(alt(ext(), spec.clone()), ext()),
    ];
    for compound in around {
        let (mut alone, mut inside) = (build(spec), build(&compound));
        for i in 0..1500 {
            let now = i as f64 * tick;
            let event =
                (every > 0 && i % every == every - 1).then(|| ResponseEvent::on(operandum, now));
            let a = told(&alone.step(now, event.as_ref()).unwrap());
            let b = told(&inside.step(now, event.as_ref()).unwrap());
            if a != b {
                return Err(format!("{compound} every {every} at {now}: alone {a}"));
            }
        }
    }
    Ok(())
}

#[test]
fn ext_changes_nothing() {
    let of = |ty: &str, params: Value| json!({"type": ty, "params": params});
    let specs = [
        of("FR", json!({"n": 3})),
        of("VR", json!({"mean": 3.0, "n_intervals": 6, "seed": 7})),
        of("RR", json!({"probability": 0.3, "seed": 7})),
        of("FI", json!({"interval": 3.0})),
        of(
            "VI",
            json!({"mean_interval": 3.0, "n_intervals": 6, "seed": 7}),
        ),
        of("RI", json!({"mean_interval": 3.0, "seed": 7})),
        of(
            "ProgressiveRatio",
            json!({"step": "arithmetic", "start": 1, "step_size": 1}),
        ),
        of(
            "InterlockingSchedule",
            json!({"initial_ratio": 4, "decay_time": 8.0}),
        ),
        of(
            "Sidman",
            json!({"shock_shock_interval": 5.0, "response_shock_interval": 2.0}),
        ),
        of(
            "DiscriminatedAvoidance",
            json!({"warning_duration": 2.0, "iti": 3.0}),
        ),
        of("Escape", json!({"trial_duration": 2.0, "iti": 3.0})),
        of("MatchingToSample", json!({"n_comparisons": 2, "seed": 7})),
        of("ProbabilisticReversal", json!({"iti": 1.0, "seed": 1})),
    ];
    let mut wrong = Vec::new();
    for spec in &specs {
        for tick in [0.25, 1.0] {
            for every in [0, 1, 3, 7, 50] {
                if let Err(e) = compare(spec, tick, every, "main") {
                    wrong.push(e);
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The times at which `spec`, stepped every 0.5 up to `end`, delivers a shock.
fn shocks(spec: &Value, responses: &[f64], end: f64) -> Vec<f64> {
    let mut schedule = build(spec);
    let steps = (0..).map(|i| f64::from(i) * 0.5).take_while(|&t| t <= end);
    steps
        .filter(|&now| {
            let event = responses.contains(&now).then(|| ResponseEvent::new(now));
            let out = schedule.step(now, event.as_ref()).unwrap();
            out.reinforcer.is_some_and(|r| r.label == "SR-")
        })
        .collect()
}

fn of(ty: &str, params: Value) -> Value {
    json!({"type": ty, "params": params})
}

fn sidman() -> Value {
    of(
        "Sidman",
        json!({"shock_shock_interval": 5.0, "response_shock_interval": 8.0}),
    )
}

fn avoidance() -> Value {
    of(
        "DiscriminatedAvoidance",
        json!({"warning_duration": 2.0, "iti": 3.0}),
    )
}

fn escape() -> Value {
    of("Escape", json!({"trial_duration": 1.5, "iti": 3.0}))
}

#[test]
fn the_reinforcer_of_another_component_starts_the_interval_again() {
    // Food at 7.0 without a response.
    let food = of("FT", json!({"interval": 7.0}));
    let with_food = |s: Value| of("Alternative", json!({"first": s, "second": food.clone()}));
    assert_eq!(shocks(&with_food(sidman()), &[], 16.0), [5.0, 10.0, 15.0]);
    // A response at 3.0 postpones the shock to 11.0, which comes after the food.
    assert_eq!(shocks(&with_food(sidman()), &[3.0], 13.0), [12.0]);
    // Each shock starts FT again, so no food comes before the shock at 5.0.
    assert_eq!(shocks(&with_food(avoidance()), &[], 11.0), [5.0, 10.0]);
    // The response at 4.0 avoids the shock, and the next trial, due at 7.0,
    // starts 3.0 after the food.
    assert_eq!(shocks(&with_food(avoidance()), &[4.0], 12.5), [12.0]);
}

#[test]
fn a_reinforced_response_postpones_the_shock() {
    let crf = of("FR", json!({"n": 1}));
    for (first, second) in [(sidman(), crf.clone()), (crf, sidman())] {
        let spec = of("Alternative", json!({"first": first, "second": second}));
        assert_eq!(shocks(&spec, &[2.0], 16.0), [10.0, 15.0]);
    }
}

#[test]
fn a_reinforcer_ends_the_trial_of_escape() {
    // The response at 1.0 ends the shock and is reinforced; the next shock
    // comes after the whole inter-trial interval.
    let spec = of(
        "Alternative",
        json!({"first": escape(), "second": {"type": "FR", "params": {"n": 1}}}),
    );
    assert_eq!(shocks(&spec, &[1.0], 7.0), [0.0, 0.5, 4.0, 4.5, 5.0]);
}

fn multiple(first: Value) -> Value {
    let food = json!({"type": "FR", "params": {"n": 1}});
    of("Multiple", json!({"components": [first, food]}))
}

#[test]
fn the_clock_of_a_component_stops_while_another_is_presented() {
    // The shock at 5.0 presents the second component and the food at 8.0 the
    // first one again, which goes on where it was.
    for schedule in [sidman(), avoidance()] {
        assert_eq!(shocks(&multiple(schedule), &[8.0], 14.0), [5.0, 13.0]);
    }
    // The first response ends the shock and is reinforced, so the whole
    // inter-trial interval is left when the food at 8.0 comes.
    let food = json!({"type": "FR", "params": {"n": 1}});
    let spec = multiple(alt(food, escape()));
    assert_eq!(shocks(&spec, &[0.0, 8.0], 11.0), [11.0]);
}

#[test]
fn a_compound_that_starts_again_begins_its_first_component_anew() {
    // The response at 0.5 is reinforced and starts Multiple again, and the
    // shock of its first component is on from the beginning.
    let food = json!({"type": "FR", "params": {"n": 1}});
    let spec = alt(multiple(alt(food, escape())), ext());
    assert_eq!(shocks(&spec, &[0.5], 1.0), [0.0, 1.0]);
}

#[test]
fn a_shock_met_in_conjunctive_starts_the_interval_at_its_reinforcer() {
    let spec = of(
        "Conjunctive",
        json!({"first": sidman(), "second": {"type": "FR", "params": {"n": 1}}}),
    );
    let mut schedule = build(&spec);
    let reinforced: Vec<f64> = (0..60)
        .map(|i| f64::from(i) * 0.5)
        .filter(|&now| {
            let event = (now == 9.0 || now >= 10.0).then(|| ResponseEvent::new(now));
            schedule.step(now, event.as_ref()).unwrap().reinforced
        })
        .collect();
    assert_eq!(reinforced, [9.0]);
}
