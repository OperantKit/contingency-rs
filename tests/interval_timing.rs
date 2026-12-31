//! Where FI and VI time the next interval from
//! (`with_timing(timing, reinforcer_duration)`).
//!
//! From the reinforcer, the timer stops while the reinforcer is
//! presented and the next interval begins at its end (Catania &
//! Reynolds, 1968). By the clock, each
//! interval is timed from the end of the preceding one and goes on
//! during reinforcement (Hearst, 1958).

use contingency::prelude::IndexMap;
use contingency::schedules::{
    Alternative, Chained, Concurrent, Conjunctive, LimitedHold, Mixed, Multiple, ResponseCost,
    SecondOrder, Tandem, Timing, EXT, FI, FR, FT, VI,
};
use contingency::spec::from_spec;
use contingency::{ResponseEvent, Schedule};
use serde_json::json;

type Boxed = Box<dyn Schedule>;
const OP: &str = "a";

fn respond_on(s: &mut dyn Schedule, op: &str, now: f64) -> bool {
    s.step(now, Some(&ResponseEvent::on(op, now)))
        .unwrap()
        .reinforced
}

fn respond(s: &mut dyn Schedule, now: f64) -> bool {
    respond_on(s, OP, now)
}

/// Reinforced times of a response every `dt` in `(0, until]`.
fn times(s: &mut dyn Schedule, dt: f64, until: f64) -> Vec<f64> {
    let n = (until / dt).round() as u32;
    (1..=n)
        .map(|i| f64::from(i) * dt)
        .filter(|&t| respond(s, t))
        .collect()
}

fn fi(interval: f64, timing: Timing, duration: f64) -> FI {
    FI::new(interval)
        .unwrap()
        .with_timing(timing, duration)
        .unwrap()
}

fn fi_held(interval: f64, duration: f64) -> Boxed {
    Box::new(fi(interval, Timing::FromReinforcer, duration))
}

fn vi(timing: Timing, duration: f64) -> VI {
    VI::new(10.0, 6, Some(3))
        .unwrap()
        .with_timing(timing, duration)
        .unwrap()
}

fn fr(n: u64) -> Boxed {
    Box::new(FR::new(n as _).unwrap())
}

// --- Alone -----------------------------------------------------------

#[test]
fn fi_is_timed_from_the_end_of_the_reinforcer() {
    let mut s = fi(10.0, Timing::FromReinforcer, 4.0);
    assert_eq!(times(&mut s, 1.0, 60.0), vec![10.0, 24.0, 38.0, 52.0]);
}

#[test]
fn a_reinforcer_longer_than_the_interval_does_not_shorten_the_interval() {
    let mut s = fi(10.0, Timing::FromReinforcer, 12.0);
    assert_eq!(times(&mut s, 1.0, 60.0), vec![10.0, 32.0, 54.0]);
}

#[test]
fn with_no_duration_every_schedule_runs_as_built_by_new() {
    let pairs: Vec<(Boxed, Boxed)> = vec![
        (
            Box::new(FI::new(10.0).unwrap()),
            Box::new(fi(10.0, Timing::FromReinforcer, 0.0)),
        ),
        (
            Box::new(VI::new(10.0, 6, Some(3)).unwrap()),
            Box::new(vi(Timing::FromReinforcer, 0.0)),
        ),
    ];
    for (mut plain, mut timed) in pairs {
        assert_eq!(
            times(plain.as_mut(), 0.5, 500.0),
            times(timed.as_mut(), 0.5, 500.0)
        );
    }
}

#[test]
fn vi_delivers_the_same_series_later_by_the_reinforcer_time() {
    // The subject does not respond while the reinforcer is presented;
    // session time without the reinforcers is then the same as with
    // reinforcers of no duration.
    let run = |mut s: Boxed, d: f64| -> Vec<f64> {
        let (mut spent, mut out) = (0.0, vec![]);
        for i in 1..=2000u32 {
            let session = f64::from(i) * 0.5;
            if respond(s.as_mut(), session + spent) {
                out.push(session);
                spent += d;
            }
        }
        out
    };
    let make = |d| Box::new(vi(Timing::FromReinforcer, d));
    let plain = run(make(0.0), 0.0);
    assert!(plain.len() > 50);
    assert_eq!(run(make(4.0), 4.0), plain);
}

#[test]
fn fi_by_the_clock_keeps_its_grid() {
    let mut s = fi(10.0, Timing::ByTheClock, 3.0);
    assert_eq!(
        times(&mut s, 3.0, 60.0),
        vec![12.0, 21.0, 30.0, 42.0, 51.0, 60.0]
    );
    // A reinforcer missed for more than an interval is not queued.
    let mut s = fi(10.0, Timing::ByTheClock, 0.0);
    let got: Vec<bool> = [35.0, 36.0, 39.0, 40.0, 49.0, 50.0]
        .iter()
        .map(|&t| respond(&mut s, t))
        .collect();
    assert_eq!(got, [true, false, false, true, false, true]);
    // Due during the reinforcer: available as soon as it ends.
    let mut s = fi(4.0, Timing::ByTheClock, 5.0);
    assert_eq!(times(&mut s, 0.5, 20.0), vec![4.0, 9.0, 14.0, 19.0]);
}

#[test]
fn fi_by_the_clock_does_not_drift() {
    let mut s = fi(0.1, Timing::ByTheClock, 0.0);
    let n = (1..=100_000u32)
        .filter(|&i| respond(&mut s, f64::from(i) / 10.0))
        .count();
    assert_eq!(n, 100_000);
}

#[test]
fn vi_by_the_clock_does_not_depend_on_late_responses_or_the_reinforcer() {
    let fine = times(&mut vi(Timing::ByTheClock, 0.0), 0.01, 300.0);
    let coarse = times(&mut vi(Timing::ByTheClock, 1.0), 1.5, 300.0);
    let mut expected: Vec<f64> = fine
        .iter()
        .map(|t| (t / 1.5 - 1e-6).ceil() * 1.5)
        .filter(|&t| t <= 300.0)
        .collect();
    expected.dedup();
    assert!(expected.len() >= 15);
    assert_eq!(coarse, expected);
}

#[test]
fn a_spec_of_ri_with_a_time_origin_is_an_error() {
    for (key, value) in [
        ("timing", json!("by_the_clock")),
        ("reinforcer_duration", json!(4.0)),
    ] {
        let mut params = json!({"mean_interval": 5.0, "seed": 5});
        assert!(from_spec(&json!({"type": "RI", "params": params})).is_ok());
        params[key] = value;
        assert!(from_spec(&json!({"type": "RI", "params": params})).is_err());
    }
}

#[test]
fn rejects_a_bad_duration_and_reports_the_settings() {
    for bad in [-1.0, f64::NAN, f64::INFINITY] {
        let t = Timing::FromReinforcer;
        assert!(FI::new(1.0).unwrap().with_timing(t, bad).is_err());
        assert!(VI::new(1.0, 2, None).unwrap().with_timing(t, bad).is_err());
    }
    let s = fi(10.0, Timing::ByTheClock, 2.0);
    assert_eq!(
        (s.timing(), s.reinforcer_duration()),
        (Timing::ByTheClock, 2.0)
    );
}

#[test]
fn reset_forgets_the_last_reinforcer() {
    for timing in [Timing::FromReinforcer, Timing::ByTheClock] {
        let all: Vec<Boxed> = vec![Box::new(fi(10.0, timing, 4.0)), Box::new(vi(timing, 4.0))];
        for mut s in all {
            let first = times(s.as_mut(), 0.5, 100.0);
            s.reset();
            assert_eq!(times(s.as_mut(), 0.5, 100.0), first);
        }
    }
}

// --- Specs -----------------------------------------------------------

#[test]
fn specs_carry_the_settings() {
    for (ty, params) in [
        ("FI", json!({"interval": 10.0})),
        (
            "VI",
            json!({"mean_interval": 10.0, "n_intervals": 6, "seed": 3}),
        ),
    ] {
        let plain = times(
            from_spec(&json!({"type": ty, "params": params}))
                .unwrap()
                .as_mut(),
            0.5,
            200.0,
        );
        let mut held = params.clone();
        held["reinforcer_duration"] = json!(4.0);
        let spec = json!({"type": ty, "params": held});
        let held_times = times(from_spec(&spec).unwrap().as_mut(), 0.5, 200.0);
        assert!(held_times.len() < plain.len(), "{ty}");
        let lh = json!({"type": "LimitedHold", "params": {"hold": 0.5, "inner": spec}});
        assert_eq!(
            times(from_spec(&lh).unwrap().as_mut(), 0.5, 200.0),
            held_times,
            "{ty}"
        );
        let mut bad = params.clone();
        bad["timing"] = json!("clock");
        assert!(
            from_spec(&json!({"type": ty, "params": bad})).is_err(),
            "{ty}"
        );
    }
}

// --- Limited hold ----------------------------------------------------

#[test]
fn the_hold_opens_when_the_interval_ends_and_not_during_the_reinforcer() {
    let lh = |timing, d| LimitedHold::new(fi(5.0, timing, d), 2.0).unwrap();
    // Reinforced at 5, presented until 8, available 13-15.
    for (t, want) in [(12.9, false), (13.0, true)] {
        let mut s = lh(Timing::FromReinforcer, 3.0);
        assert!(respond(&mut s, 5.0));
        assert_eq!(respond(&mut s, t), want, "{t}");
    }
    let mut s = lh(Timing::FromReinforcer, 3.0);
    assert!(respond(&mut s, 5.0));
    assert!(!respond(&mut s, 15.5));
    // Withdrawn at 15.5: no reinforcer, so no reinforcer time is added.
    assert!(!respond(&mut s, 20.4));
    assert!(respond(&mut s, 20.5));

    // By the clock, a withdrawn opportunity does not move the grid.
    let mut s = lh(Timing::ByTheClock, 0.0);
    assert!(!respond(&mut s, 7.5));
    assert!(!respond(&mut s, 9.9));
    assert!(respond(&mut s, 10.0));
    let mut s = lh(Timing::ByTheClock, 0.0);
    assert!(respond(&mut s, 36.0), "the opportunity set up at 35");
    // Due at 10 during the reinforcer of 5-11: the hold runs 11-13.
    for (t, want) in [(10.9, false), (13.0, true), (13.1, false)] {
        let mut s = lh(Timing::ByTheClock, 6.0);
        assert!(respond(&mut s, 5.0));
        assert_eq!(respond(&mut s, t), want, "{t}");
    }
}

#[test]
fn vi_by_the_clock_withdraws_without_moving() {
    // Every time a fine subject is reinforced is a due time; a held
    // schedule offers each due time for its hold only.
    let free = times(&mut vi(Timing::ByTheClock, 0.0), 0.01, 200.0);
    let mut held = LimitedHold::new(vi(Timing::ByTheClock, 0.0), 0.5).unwrap();
    for t in times(&mut held, 0.7, 200.0) {
        assert!(
            free.iter().any(|&due| due <= t + 0.011 && t <= due + 0.511),
            "{t}"
        );
    }
}

// --- Compounds -------------------------------------------------------

#[test]
fn concurrent_stops_only_the_clock_of_the_component_that_delivered() {
    let map: IndexMap<String, Boxed> = [
        ("a".to_string(), fi_held(10.0, 4.0)),
        ("b".to_string(), fi_held(12.0, 4.0)),
    ]
    .into_iter()
    .collect();
    let mut s = Concurrent::new(map, 0.0, 0).unwrap();
    assert!(respond_on(&mut s, "a", 10.0));
    // b goes on during the reinforcer of a: due at 12.
    assert!(respond_on(&mut s, "b", 14.0));
    assert!(!respond_on(&mut s, "a", 23.9));
    assert!(respond_on(&mut s, "a", 24.0));
    assert!(!respond_on(&mut s, "b", 29.9));
    assert!(respond_on(&mut s, "b", 30.0));
}

#[test]
fn a_reinforcer_held_by_the_changeover_delay_is_timed_when_delivered() {
    let map: IndexMap<String, Boxed> = [
        ("a".to_string(), fi_held(10.0, 4.0)),
        ("b".to_string(), Box::new(EXT::new()) as Boxed),
    ]
    .into_iter()
    .collect();
    let mut s = Concurrent::new(map, 2.0, 0).unwrap();
    assert!(!respond_on(&mut s, "b", 9.0));
    assert!(!respond_on(&mut s, "a", 11.0));
    assert!(respond_on(&mut s, "a", 13.0));
    assert!(!respond_on(&mut s, "a", 26.9));
    assert!(respond_on(&mut s, "a", 27.0));
}

#[test]
fn alternative_and_conjunctive_count_the_reinforcer_once() {
    let mut s = Alternative::new(fi_held(10.0, 4.0), fr(100));
    assert_eq!(times(&mut s, 1.0, 40.0), vec![10.0, 24.0, 38.0]);
    // The other component's reinforcer is the compound's reinforcer.
    let mut s = Alternative::new(fi_held(10.0, 4.0), fr(3));
    assert!([1.0, 2.0].iter().all(|&t| !respond(&mut s, t)));
    assert!(respond(&mut s, 3.0));
    assert!(!respond(&mut s, 16.9));
    assert!(respond(&mut s, 17.0));
    let mut s = Conjunctive::new(fi_held(10.0, 4.0), fr(12)).unwrap();
    assert_eq!(times(&mut s, 1.0, 40.0), vec![12.0, 26.0, 40.0]);
}

#[test]
fn a_component_waits_only_for_what_is_left_of_the_reinforcer() {
    // FI 10 with a 4-s reinforcer, then 60 s of extinction by time.
    let mut s = Multiple::new(vec![fi_held(10.0, 4.0), Box::new(EXT::new())], None)
        .unwrap()
        .with_component_duration(60.0)
        .unwrap();
    // 10, 24, 38, 52 in the first period; the next interval had run
    // 60 - 56 = 4 s, so 6 s are left at 120.
    let got = times(&mut s, 1.0, 180.0);
    assert_eq!(
        got,
        vec![10.0, 24.0, 38.0, 52.0, 126.0, 140.0, 154.0, 168.0]
    );

    // Changing after each reinforcer: on return, 10 s from the end of
    // the FR reinforcer.
    let mut s = Multiple::new(vec![fi_held(10.0, 4.0), fr(1)], None).unwrap();
    assert!(respond(&mut s, 10.0));
    assert!(respond(&mut s, 50.0));
    assert!(!respond(&mut s, 63.9));
    assert!(respond(&mut s, 64.0));
}

#[test]
fn a_link_that_delivers_no_reinforcer_adds_no_reinforcer_time() {
    let links = || vec![fr(1), fi_held(5.0, 2.0)];
    let all: Vec<Boxed> = vec![
        Box::new(Chained::new(links(), None).unwrap()),
        Box::new(Tandem::new(links()).unwrap()),
    ];
    for mut s in all {
        assert!(!respond(s.as_mut(), 1.0));
        assert!(!respond(s.as_mut(), 5.9));
        assert!(respond(s.as_mut(), 6.0));
        // Entered long after the reinforcer ended.
        assert!(!respond(s.as_mut(), 20.0));
        assert!(!respond(s.as_mut(), 24.9));
        assert!(respond(s.as_mut(), 25.0));
        // Entered 0.5 s after the reinforcer began: 1.5 s are left.
        assert!(!respond(s.as_mut(), 25.5));
        assert!(!respond(s.as_mut(), 31.9));
        assert!(respond(s.as_mut(), 32.0));
    }
    // FI as the first link: its completion delivers nothing.
    let mut s = Tandem::new(vec![fi_held(5.0, 2.0), fr(1)]).unwrap();
    assert!(!respond(&mut s, 5.0));
    assert!(respond(&mut s, 6.0));
    assert!(!respond(&mut s, 12.9));
    assert!(!respond(&mut s, 13.0));
    assert!(respond(&mut s, 13.5));
}

#[test]
fn second_order_adds_the_reinforcer_time_only_after_a_reinforcer() {
    let units: [fn() -> Boxed; 4] = [
        || fi_held(5.0, 2.0),
        || Box::new(LimitedHold::new(fi(5.0, Timing::FromReinforcer, 2.0), 50.0).unwrap()),
        || Box::new(Alternative::new(fi_held(5.0, 2.0), fr(1000))),
        || Box::new(Tandem::new(vec![fi_held(4.0, 2.0), fi_held(1.0, 2.0)]).unwrap()),
    ];
    for unit in units {
        let mut s = SecondOrder::new(fr(2), unit());
        // Units end at 5 and 10 (reinforced, until 12), then 17 and 22.
        assert_eq!(times(&mut s, 0.5, 34.0), vec![10.0, 22.0, 34.0]);
    }
    // The same for FT.
    let ft = FT::new(5.0)
        .unwrap()
        .with_timing(Timing::FromReinforcer, 2.0)
        .unwrap();
    let mut s = SecondOrder::new(fr(2), Box::new(ft));
    s.step(0.0, None).unwrap();
    assert_eq!(times(&mut s, 0.5, 34.0), vec![10.0, 22.0, 34.0]);
}

#[test]
fn by_the_clock_a_compound_does_not_move_the_grid() {
    let clock = || Box::new(fi(10.0, Timing::ByTheClock, 0.0)) as Boxed;
    let mut s = Alternative::new(clock(), fr(3));
    // The FR delivers at 3; the FI still comes due at 10, then 20.
    assert!([1.0, 2.0].iter().all(|&t| !respond(&mut s, t)));
    assert!(respond(&mut s, 3.0));
    assert!(!respond(&mut s, 9.9));
    assert!(respond(&mut s, 11.0));
    assert!(!respond(&mut s, 19.9));
    assert!(respond(&mut s, 20.0));
}

#[test]
fn trial_schedules_pass_on_what_is_left_of_the_reinforcer() {
    let fi5 = json!({"type": "FI", "params": {"interval": 5.0, "reinforcer_duration": 4.0}});
    let gonogo = json!({"type": "GoNoGo", "params": {
        "response_window": 1e6, "iti": 0.0, "correct_go_schedule": fi5, "seed": 1,
        "go_probability": 0.9999999, "false_alarm": null}});
    let second = |unit: &serde_json::Value| {
        json!({"type": "SecondOrder", "params": {
            "overall": {"type": "FR", "params": {"n": 2}}, "unit": unit}})
    };
    let chain = |link: &serde_json::Value| {
        json!({"type": "Chained", "params": {"components": [
            {"type": "FR", "params": {"n": 1}}, link]}})
    };
    let run = |spec: &serde_json::Value, steps: &[f64]| -> Vec<f64> {
        let mut s = from_spec(spec).unwrap();
        steps
            .iter()
            .copied()
            .filter(|&t| {
                s.step(t, Some(&ResponseEvent::on("main", t)))
                    .unwrap()
                    .reinforced
            })
            .collect()
    };
    let every: Vec<f64> = (0..=40).map(f64::from).collect();
    assert_eq!(run(&second(&fi5), &every), vec![10.0, 24.0, 38.0]);
    // Long after the food the link starts at once.
    let steps: Vec<f64> = (1..=6).chain(30..=40).map(f64::from).collect();
    assert_eq!(run(&chain(&fi5), &steps), vec![6.0, 35.0]);
    assert_eq!(run(&chain(&gonogo), &steps), vec![6.0, 35.0]);
}

#[test]
fn by_the_clock_a_satisfied_conjunctive_component_keeps_its_grid() {
    let responses = [1.0, 10.0, 17.0, 18.0, 19.0, 20.0, 21.0];
    let components: [Boxed; 2] = [
        Box::new(fi(10.0, Timing::ByTheClock, 0.0)),
        Box::new(
            VI::new(10.0, 1, Some(1))
                .unwrap()
                .with_timing(Timing::ByTheClock, 0.0)
                .unwrap(),
        ),
    ];
    for c in components {
        let mut s = Conjunctive::new(c, fr(3)).unwrap();
        let got: Vec<f64> = responses
            .iter()
            .copied()
            .filter(|&t| respond(&mut s, t))
            .collect();
        assert_eq!(got, vec![17.0, 20.0]);
    }
}

#[test]
fn by_the_clock_a_window_open_before_the_reinforcer_is_not_opened_again() {
    let held = LimitedHold::new(fi(10.0, Timing::ByTheClock, 4.0), 2.0).unwrap();
    let ft = FT::new(11.0).unwrap();
    let mut s = Alternative::new(Box::new(held), Box::new(ft));
    s.step(0.0, None).unwrap();
    s.step(11.0, None).unwrap();
    // Due at 10, open until 12; the FT reinforcer lasts from 11 to 15.
    assert!(!respond(&mut s, 16.5));
    assert!(respond(&mut s, 20.0));
}

#[test]
fn wrappers_and_mixed_pass_on_what_is_left_of_the_reinforcer() {
    let mut s = Mixed::new(vec![fi_held(10.0, 4.0), fr(1)]).unwrap();
    assert!(respond(&mut s, 10.0));
    assert!(respond(&mut s, 50.0));
    assert!(!respond(&mut s, 63.9));
    assert!(respond(&mut s, 64.0));
    let cost = ResponseCost::new(fi_held(5.0, 2.0), 1.0, "point".into(), None).unwrap();
    let mut s = SecondOrder::new(fr(2), Box::new(cost));
    assert_eq!(times(&mut s, 0.5, 34.0), vec![10.0, 22.0, 34.0]);
}

#[test]
fn an_outcome_schedule_without_a_duration_is_left_alone_on_entering_a_component() {
    // RT as the outcome of a trial, inside a Conjunctive that stops
    // stepping it, inside a Multiple that changes by time.
    let gonogo = |inner: serde_json::Value| {
        json!({"type": "GoNoGo", "params": {
            "correct_go_schedule": inner, "seed": 1, "iti": 0.5}})
    };
    let rt = json!({"type": "RT", "params": {"mean_interval": 4.0, "seed": 0}});
    let fi = json!({"type": "FI", "params": {"interval": 3.0}});
    let mut s = from_spec(
        &json!({"type": "Multiple", "params": {"component_duration": 7.0, "components": [
            {"type": "Conjunctive", "params": {"first": gonogo(rt), "second": gonogo(fi)}},
            {"type": "EXT"}]}}),
    )
    .unwrap();
    let mut reinforced = vec![];
    for i in 1..=600u32 {
        let t = f64::from(i) * 1.1;
        let event = ResponseEvent::on("main", t);
        let event = (i % 3 != 0).then_some(&event);
        if s.step(t, event).unwrap().reinforced {
            reinforced.push(i);
        }
    }
    // Counted with an engine that has no `Schedule::last_reinforcer`.
    assert_eq!(reinforced.len(), 33);
    assert_eq!(reinforced.iter().sum::<u32>(), 10_033);
}

/// Reinforced times of a tick every `dt` in `[0, until]`.
fn free(s: &mut dyn Schedule, dt: f64, until: f64) -> Vec<f64> {
    let n = (until / dt).round() as u32;
    (0..=n)
        .map(|i| f64::from(i) * dt)
        .filter(|&t| s.step(t, None).unwrap().reinforced)
        .collect()
}

fn ft(interval: f64, timing: Timing, duration: f64) -> FT {
    FT::new(interval)
        .unwrap()
        .with_timing(timing, duration)
        .unwrap()
}

/// Harper and McLean (1992) stopped the timers of the component and of the
/// interval for the same reinforcer: it is left out once.
#[test]
fn a_multiple_and_its_component_leave_the_same_reinforcer_out_once() {
    let mult = |own: f64, whole: f64| {
        Multiple::new(vec![fi_held(5.0, own), Box::new(EXT::new())], None)
            .unwrap()
            .with_component_duration(10.0)
            .unwrap()
            .with_reinforcer_duration(whole)
            .unwrap()
    };
    // The component ends at 14, 10 s without the reinforcer of 5-9. That
    // response belongs to EXT, so the interval that ran out there waits for
    // the return at 24.
    let once = vec![5.0, 24.0, 33.0];
    assert_eq!(times(&mut mult(0.0, 4.0), 1.0, 40.0), once);
    assert_eq!(times(&mut mult(4.0, 4.0), 1.0, 40.0), once);
    assert_eq!(times(&mut mult(1.0, 4.0), 1.0, 40.0), once);

    // The same for a time schedule, a link, and a component that changes
    // after each reinforcer.
    let same = |make: &dyn Fn(f64) -> Boxed| {
        let one = free(make(0.0).as_mut(), 0.5, 200.0);
        assert!(one.len() > 8, "{one:?}");
        assert_eq!(free(make(4.0).as_mut(), 0.5, 200.0), one);
    };
    let ft_own = |d| Box::new(ft(5.0, Timing::FromReinforcer, d)) as Boxed;
    same(&|d| {
        let m = Multiple::new(vec![ft_own(d), ft_own(d)], None).unwrap();
        Box::new(m.with_reinforcer_duration(4.0).unwrap())
    });
    same(&|d| {
        let link = Tandem::new(vec![ft_own(d), ft_own(d)]).unwrap();
        let m = Mixed::new(vec![Box::new(link), ft_own(d)]).unwrap();
        let m = m.with_component_duration(30.0).unwrap();
        Box::new(m.with_reinforcer_duration(4.0).unwrap())
    });
    // One component can follow itself.
    same(&|d| {
        let m = Multiple::new(vec![ft_own(d), ft_own(d)], None).unwrap();
        let m = m.with_random_order(Some(2));
        Box::new(m.with_reinforcer_duration(4.0).unwrap())
    });
}

/// The own reinforcer of 6 s is 2 s longer than the 4 s that the multiple
/// schedule leaves out.
#[test]
fn a_longer_reinforcer_of_the_component_leaves_its_rest_out() {
    let mut m = Multiple::new(vec![fi_held(5.0, 6.0), Box::new(EXT::new())], None)
        .unwrap()
        .with_component_duration(100.0)
        .unwrap()
        .with_reinforcer_duration(4.0)
        .unwrap();
    assert_eq!(times(&mut m, 1.0, 40.0), vec![5.0, 16.0, 27.0, 38.0]);
}

/// By the clock, a restart of the compound does not move the due times of a
/// time schedule either, and a cancelled reinforcer does not.
#[test]
fn time_schedules_by_the_clock_keep_their_grid_in_compounds() {
    let mut s = Alternative::new(Box::new(ft(10.0, Timing::ByTheClock, 0.0)), fr(1));
    let mut got = vec![];
    for t in 0..=30 {
        let t = f64::from(t);
        let event = (t == 3.0).then(|| ResponseEvent::on(OP, t));
        if s.step(t, event.as_ref()).unwrap().reinforced {
            got.push(t);
        }
    }
    assert_eq!(got, vec![3.0, 10.0, 20.0, 30.0]);
    let mut s = ft(10.0, Timing::ByTheClock, 0.0);
    s.step(0.0, None).unwrap();
    s.cancel_set_up(12.0);
    assert!(!s.step(19.0, None).unwrap().reinforced);
    assert!(s.step(20.0, None).unwrap().reinforced);
}

/// After a reinforcer of the other component, FT waits for its end.
#[test]
fn a_time_schedule_waits_for_the_reinforcer_of_the_compound() {
    let own = Box::new(ft(10.0, Timing::FromReinforcer, 4.0));
    let mut s = Alternative::new(own, fr(1));
    s.step(0.0, None).unwrap();
    assert!(respond(&mut s, 3.0));
    assert!(!s.step(16.9, None).unwrap().reinforced);
    assert!(s.step(17.0, None).unwrap().reinforced);
}

/// A trial-based unit starts its schedules again on a clock that goes on, so
/// the changes of the components from time 0 are made up for. Those before
/// the last reinforcer do not wait for it.
#[test]
fn a_change_before_the_last_reinforcer_does_not_wait_for_it() {
    let run = |own: f64| {
        let ft = json!({"type": "FT", "params": {"interval": 3.0, "reinforcer_duration": own}});
        let mult = json!({"type": "Multiple", "params": {
            "components": [ft, ft], "component_duration": 7.0}});
        let unit = json!({"type": "GoNoGo", "params": {
            "correct_go_schedule": mult, "seed": 1, "iti": 0.5}});
        let mut s = from_spec(&json!({"type": "SecondOrder", "params": {
            "overall": {"type": "FR", "params": {"n": 2}}, "unit": unit}}))
        .unwrap();
        times(s.as_mut(), 0.5, 100.0)
    };
    let plain = run(0.0);
    // Counted with an engine that has no `Schedule::last_reinforcer`.
    assert_eq!((plain.len(), plain.iter().sum::<f64>()), (86, 4886.0));
}
