//! `Concurrent` names the operandum whose component produced a reinforcer.

use contingency::spec::from_spec;
use contingency::types::MetaValue;
use contingency::{ResponseEvent, Schedule};
use serde_json::{json, Value};

fn conc(first: Value, second: Value, cod: f64) -> Box<dyn Schedule> {
    from_spec(&json!({"type": "Concurrent", "params": {
        "components": {"left": first, "right": second}, "cod": cod}}))
    .unwrap()
}

fn fr(n: u32) -> Value {
    json!({"type": "FR", "params": {"n": n}})
}

fn ft(interval: f64) -> Value {
    json!({"type": "FT", "params": {"interval": interval}})
}

/// `FT 5` that begins at a response.
fn delayed() -> Value {
    json!({"type": "Tandem", "params": {"components": [fr(1), ft(5.0)]}})
}

/// The time and the operandum of each reinforcer, stepped every 0.5.
fn reinforcers(
    schedule: &mut dyn Schedule,
    responses: &[(f64, &str)],
    end: f64,
) -> Vec<(f64, String)> {
    let mut out = Vec::new();
    for i in 0..=(end * 2.0) as u32 {
        let now = f64::from(i) / 2.0;
        let event = responses
            .iter()
            .find(|(t, _)| *t == now)
            .map(|(_, op)| ResponseEvent::on(*op, now));
        let step = schedule.step(now, event.as_ref()).unwrap();
        if step.reinforced {
            let Some(MetaValue::Str(op)) = step.meta.get("operandum") else {
                panic!("no operandum at {now}: {:?}", step.meta);
            };
            out.push((now, op.clone()));
        }
    }
    out
}

#[test]
fn a_reinforcer_that_time_completes_is_of_the_component_that_was_timing() {
    let mut left = conc(delayed(), fr(5), 0.0);
    assert_eq!(
        reinforcers(left.as_mut(), &[(1.0, "left"), (3.0, "right")], 8.0),
        [(6.0, "left".to_string())]
    );
    // The order of the components does not matter.
    let mut right = conc(fr(5), delayed(), 0.0);
    assert_eq!(
        reinforcers(right.as_mut(), &[(1.0, "right"), (3.0, "left")], 8.0),
        [(6.0, "right".to_string())]
    );
}

#[test]
fn a_reinforcer_before_any_response_has_an_operandum_too() {
    let mut s = conc(fr(5), ft(5.0), 0.0);
    assert_eq!(
        reinforcers(s.as_mut(), &[], 6.0),
        [(5.0, "right".to_string())]
    );
}

#[test]
fn a_response_that_is_reinforced_names_its_operandum() {
    let mut s = conc(fr(1), fr(1), 0.0);
    assert_eq!(
        reinforcers(s.as_mut(), &[(1.0, "left"), (2.0, "right")], 3.0),
        [(1.0, "left".to_string()), (2.0, "right".to_string())]
    );
}

#[test]
fn a_reinforcer_on_a_step_with_a_response_elsewhere_keeps_its_operandum() {
    // Both at 5: the response is reinforced first, and the other waits a step.
    let mut s = conc(fr(1), ft(5.0), 0.0);
    assert_eq!(
        reinforcers(s.as_mut(), &[(5.0, "left")], 6.0),
        [(5.0, "left".to_string()), (5.5, "right".to_string())]
    );
    // A response held by the changeover delay, on the step of the other.
    let mut s = conc(fr(1), ft(4.0), 3.0);
    assert_eq!(
        reinforcers(s.as_mut(), &[(1.0, "right"), (4.0, "left")], 5.0),
        [(4.0, "right".to_string())]
    );
}
