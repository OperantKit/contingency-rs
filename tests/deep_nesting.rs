//! Schedules nested far deeper than the call stack of a thread would carry a
//! recursion.
#![cfg(not(target_family = "wasm"))]

use contingency::{from_spec, from_spec_str, ResponseEvent, Schedule};
use serde_json::{json, Value};

const DEPTH: usize = 5_000;

const FR1: &str = r#"{"type":"FR","params":{"n":1}}"#;

/// What stands before and after the schedule inside, for each type that
/// holds schedules.
fn around() -> Vec<(&'static str, String, String)> {
    let one = |ty: &'static str, before: &str, after: &str| {
        let open = format!(r#"{{"type":"{ty}","params":{{{before}"#).replace("FR1", FR1);
        (ty, open, format!("{after}}}}}").replace("FR1", FR1))
    };
    vec![
        one("Alternative", r#""first":"#, r#","second":FR1"#),
        one("Conjunctive", r#""first":FR1,"second":"#, ""),
        one("Tandem", r#""components":["#, ",FR1]"),
        one("Chained", r#""components":["#, ",FR1]"),
        one("Multiple", r#""components":["#, ",FR1]"),
        one(
            "Mixed",
            r#""components":[FR1,"#,
            r#"],"component_duration":1.5"#,
        ),
        one(
            "Concurrent",
            r#""components":{"a":"#,
            r#","b":FR1},"cod":0.5"#,
        ),
        one(
            "Concurrent",
            r#""components":{"a":FR1,"b":FR1},"punish_changeover":"#,
            "",
        ),
        one("Overlay", r#""base":"#, r#","punisher":FR1"#),
        one("SecondOrder", r#""overall":FR1,"unit":"#, ""),
        one(
            "Interpolate",
            r#""base":"#,
            r#","probe":FR1,"interval":2.0,"probe_duration":0.5"#,
        ),
        one("Timeout", r#""inner":"#, r#","duration":0.5"#),
        one("ResponseCost", r#""inner":"#, r#","amount":1.0"#),
        one("GoNoGo", r#""seed":1,"correct_go_schedule":"#, ""),
        one(
            "MatchingToSample",
            r#""n_comparisons":2,"seed":1,"consequence":"#,
            "",
        ),
    ]
}

fn on_a_small_stack(run: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

fn use_it(schedule: &mut Box<dyn Schedule>) {
    for i in 1..40 {
        let t = f64::from(i) * 0.3;
        let event = ResponseEvent::on(if i % 3 == 0 { "b" } else { "a" }, t);
        schedule.step(t, (i % 4 != 0).then_some(&event)).unwrap();
        schedule.advance(t, None).unwrap();
        schedule.is_delaying();
        schedule.tells_set_up();
        if i % 10 == 0 {
            schedule.leave(t);
            schedule.restart(t, i % 20 == 0);
        }
    }
    schedule.reset();
}

#[test]
fn every_compound_nests_deeply() {
    for (ty, before, after) in around() {
        on_a_small_stack(move || {
            let text = format!("{}{FR1}{}", before.repeat(DEPTH), after.repeat(DEPTH));
            let mut schedule = from_spec_str(&text).unwrap_or_else(|e| panic!("{ty}: {e}"));
            use_it(&mut schedule);
        });
    }
}

#[test]
fn all_of_them_nest_in_one_another() {
    on_a_small_stack(|| {
        let around = around();
        let (mut before, mut after) = (String::new(), String::new());
        for (_, open, close) in around.iter().cycle().take(DEPTH) {
            before.push_str(open);
            after.insert_str(0, close);
        }
        let mut schedule = from_spec_str(&format!("{before}{FR1}{after}")).unwrap();
        use_it(&mut schedule);
    });
}

#[test]
fn an_error_inside_or_outside_a_deep_spec_is_returned() {
    on_a_small_stack(|| {
        let n = 1_000;
        let (_, before, after) = around().swap_remove(0);
        let deep = format!("{}{FR1}{}", before.repeat(n), after.repeat(n));
        let inside = format!("{}{{}}{}", before.repeat(n), after.repeat(n));
        assert!(from_spec_str(&inside).is_err());
        assert!(from_spec_str(&deep[..deep.len() - 1]).is_err());
        let wrong = format!(r#"{{"type":"Overlay","params":{{"base":{deep}}}}}"#);
        let error = from_spec_str(&wrong).err().unwrap().to_string();
        assert!(error.contains("missing required param"), "{error}");
        let wrong = format!(r#"{{"type":"FR","params":{{"n":{deep}}}}}"#);
        let error = from_spec_str(&wrong).err().unwrap().to_string();
        assert!(error.contains("deeply nested"), "{error}");
    });
}

#[test]
fn text_and_value_give_the_same_schedule() {
    let spec: Value = json!({"type": "FR", "params": {"n": 2}});
    let mut from_text = from_spec_str(&spec.to_string()).unwrap();
    let mut from_value = from_spec(&spec).unwrap();
    for i in 1..6 {
        let t = f64::from(i);
        let event = ResponseEvent::on("main", t);
        assert_eq!(
            from_text.step(t, Some(&event)),
            from_value.step(t, Some(&event))
        );
    }
    let error = from_spec_str("{").err().unwrap().to_string();
    assert!(error.contains("invalid JSON"), "{error}");
}
