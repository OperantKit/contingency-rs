//! What a component hears from the schedule around it: which notes, how many
//! of them, and what comes of a note that fails.

use std::sync::{Arc, Mutex};

use contingency::schedule::Wake;
use contingency::schedules::{Alternative, Conjunctive, SecondOrder, EXT, FR};
use contingency::{
    from_spec, ContingencyError, Outcome, Reinforcer, ResponseEvent, Result, Schedule,
};
use serde_json::json;

type Heard = Arc<Mutex<Vec<String>>>;

/// Reinforces every response, and writes down what it hears.
struct Listener {
    heard: Heard,
    /// It cannot pass over what comes after this time.
    limit: f64,
}

impl Listener {
    fn boxed(heard: &Heard, limit: f64) -> Box<Self> {
        let heard = heard.clone();
        Box::new(Self { heard, limit })
    }

    fn hear(&self, note: String) {
        self.heard.lock().unwrap().push(note);
    }
}

impl Schedule for Listener {
    fn step(&mut self, now: f64, event: Option<&ResponseEvent>) -> Result<Outcome> {
        Ok(match event {
            Some(_) => Outcome::reinforced(Reinforcer::at(now)),
            None => Outcome::empty(),
        })
    }

    fn wake(&self) -> Wake {
        Wake {
            time: f64::INFINITY,
            after: 1,
        }
    }

    fn reset(&mut self) {
        self.hear("reset".into());
    }

    fn restart(&mut self, now: f64, _reinforced: bool) {
        self.hear(format!("restart {now}"));
    }

    fn activate(&mut self, now: f64, _since: Option<f64>) {
        self.hear(format!("activate {now}"));
    }

    fn last_reinforcer(&mut self, now: f64, _since: Option<f64>) {
        self.hear(format!("last reinforcer {now}"));
    }

    fn other_reinforcer(&mut self) {
        self.hear("other reinforcer".into());
    }

    fn pass_over(&mut self, now: f64) -> Result<()> {
        if now > self.limit {
            return Err(ContingencyError::State("too far".into()));
        }
        Ok(())
    }
}

fn respond(schedule: &mut dyn Schedule, now: f64) -> Result<Outcome> {
    schedule.step(now, Some(&ResponseEvent::new(now)))
}

fn fr(n: u64) -> Box<FR> {
    Box::new(FR::new(n).unwrap())
}

#[test]
fn restarts_of_one_moment_are_heard_once() {
    let heard = Heard::default();
    let inner = Alternative::new(Listener::boxed(&heard, f64::MAX), Box::new(EXT::new()));
    let mut outer = Alternative::new(Box::new(inner), Box::new(EXT::new()));
    assert!(respond(&mut outer, 1.0).unwrap().reinforced);
    let restarts = |heard: &Heard| {
        let heard = heard.lock().unwrap();
        heard.iter().filter(|n| n.starts_with("restart")).count()
    };
    assert_eq!(restarts(&heard), 1, "{heard:?}");

    let heard = Heard::default();
    let unit = Listener::boxed(&heard, f64::MAX);
    let inner = SecondOrder::new(fr(2), unit);
    let mut outer = Alternative::new(Box::new(inner), fr(1));
    assert!(respond(&mut outer, 1.0).unwrap().reinforced);
    assert_eq!(restarts(&heard), 1, "{heard:?}");
}

#[test]
fn a_step_says_that_a_component_could_not_pass_over() {
    let heard = Heard::default();
    let mut both = Conjunctive::new(Listener::boxed(&heard, 10.0), fr(3)).unwrap();
    assert!(!respond(&mut both, 1.0).unwrap().reinforced);
    assert!(!respond(&mut both, 2.0).unwrap().reinforced);
    let said = respond(&mut both, 20.0);
    assert!(
        matches!(&said, Err(ContingencyError::State(why)) if why == "too far"),
        "{said:?}"
    );
}

/// A component fails at the steps at which it would fail alone.
#[test]
fn a_component_that_failed_is_asked_again() {
    let series = json!({"type": "VI", "params": {
        "mean_interval": 1.0, "n_intervals": 3, "seed": 1,
        "timing": "by_the_clock", "reinforcer_duration": 0.3,
    }});
    let inside = json!({"type": "Alternative", "params": {
        "first": {"type": "EXT", "params": {}}, "second": series,
    }});
    let far = 2e6;
    for spec in [&series, &inside] {
        let mut schedule = from_spec(spec).unwrap();
        schedule.step(0.0, None).unwrap();
        schedule.restart(far, true);
        for now in [far + 0.1, far + 0.1 - 5e-10] {
            assert!(schedule.step(now, None).is_err(), "{now} of {spec}");
        }
        assert!(schedule.pass_over(far + 0.1).is_err(), "{spec}");
        assert!(schedule.step(far + 0.11, None).is_err(), "{spec}");
    }
}

#[test]
fn a_pass_over_that_failed_is_tried_again() {
    let heard = Heard::default();
    let mut both = Conjunctive::new(Listener::boxed(&heard, 0.5), fr(3)).unwrap();
    assert!(!respond(&mut both, 1.0).unwrap().reinforced);
    for now in [2.0, 3.0, 4.0] {
        assert!(respond(&mut both, now).is_err(), "{now}");
    }
}

/// Until `wake` a step changes nothing, and it is not an error either.
#[test]
fn a_series_by_the_clock_wakes_before_it_is_too_late() {
    for ty in ["VI", "VT", "RT"] {
        let mut params = json!({"mean_interval": 1.0, "seed": 1,
            "timing": "by_the_clock", "reinforcer_duration": 0.7});
        if ty != "RT" {
            params["n_intervals"] = json!(3);
        }
        let mut series = from_spec(&json!({"type": ty, "params": params})).unwrap();
        series.step(0.0, None).unwrap();
        // A reinforcer of another component is presented until 0.7 s later.
        let late = 200_000.0;
        series.last_reinforcer(late, Some(0.0));
        let wake = series.wake().time;
        assert!(series.step(late + 0.1, None).is_err(), "{ty}");
        assert!(wake <= late + 0.1, "{ty}: {wake}");
    }
}
