//! `timing` and `reinforcer_duration` of the interval and time schedules
//! inside compounds, against times worked out by hand.

use contingency::spec::from_spec;
use contingency::types::MetaValue;
use contingency::{ContingencyError, ResponseEvent, Schedule};
use serde_json::{json, Value};

fn timed(ty: &str, interval: f64, by_the_clock: bool, duration: f64) -> Value {
    let timing = if by_the_clock {
        "by_the_clock"
    } else {
        "from_reinforcer"
    };
    json!({"type": ty, "params": {
        "interval": interval, "timing": timing, "reinforcer_duration": duration}})
}

fn vi(ty: &str, mean: f64) -> Value {
    json!({"type": ty, "params": {
        "mean_interval": mean, "seed": 1, "timing": "by_the_clock"}})
}

fn fr(n: u32) -> Value {
    json!({"type": "FR", "params": {"n": n}})
}

fn ext() -> Value {
    json!({"type": "EXT", "params": {}})
}

fn mult(components: &[Value], mut settings: Value) -> Value {
    settings["components"] = Value::from(components.to_vec());
    json!({"type": "Multiple", "params": settings})
}

/// 0, `every`, 2 `every`, ... up to `last`.
fn grid(every: f64, last: f64) -> Vec<f64> {
    (0..=(last / every).round() as u32)
        .map(|i| f64::from(i) * every)
        .collect()
}

/// The times of reinforcement with responses at `responses` (on
/// `operandum`) and a tick at each of `ticks`.
fn run_on(
    spec: &Value,
    responses: &[(f64, &str)],
    ticks: &[f64],
) -> Vec<(f64, contingency::Outcome)> {
    let mut schedule: Box<dyn Schedule> = from_spec(spec).unwrap();
    let mut times: Vec<f64> = responses
        .iter()
        .map(|r| r.0)
        .chain(ticks.to_vec())
        .collect();
    times.sort_by(f64::total_cmp);
    times.dedup();
    times
        .into_iter()
        .map(|now| {
            let event = responses
                .iter()
                .find(|r| r.0 == now)
                .map(|r| ResponseEvent::on(r.1, now));
            (now, schedule.step(now, event.as_ref()).unwrap())
        })
        .collect()
}

fn run(spec: &Value, responses: &[f64], ticks: &[f64]) -> Vec<f64> {
    let responses: Vec<(f64, &str)> = responses.iter().map(|t| (*t, "main")).collect();
    run_on(spec, &responses, ticks)
        .into_iter()
        .filter(|(_, out)| out.reinforced)
        .map(|(now, _)| now)
        .collect()
}

#[test]
fn an_interval_left_by_time_is_restarted_where_it_was_left() {
    // The first component is left at 7, 3 before the end of its interval.
    // FR 3 delivers at 9 and restarts it, so the interval ends at 12,
    // whatever the times of the steps.
    for ty in ["FI", "FT"] {
        let first = mult(
            &[timed(ty, 10.0, true, 0.0), ext()],
            json!({"component_duration": 7.0}),
        );
        let spec = json!({"type": "Alternative", "params": {"first": first, "second": fr(3)}});
        for every in [4.0, 2.0, 1.0, 0.5, 0.25] {
            let mut ticks = grid(every, 9.0);
            ticks.push(12.0 - 0.125);
            assert_eq!(
                run(&spec, &[5.0, 8.0, 9.0, 11.875, 12.0], &ticks),
                [9.0, 12.0],
                "{ty}, a step every {every}"
            );
        }
    }
}

#[test]
fn opportunities_not_obtained_by_the_clock_are_all_cancelled() {
    let cancel = || json!({"component_duration": 12.0, "unobtained": "cancel"});
    // Left at 12 with the opportunity of 10. The next is that of 15, which
    // is 3 after the return at 24. FT delivers those of 5 and 10 itself.
    for (ty, want) in [("FI", vec![27.0]), ("FT", vec![5.0, 10.0, 27.0])] {
        let spec = mult(&[timed(ty, 5.0, true, 0.0), ext()], cancel());
        let responses: Vec<f64> = grid(0.5, 28.0).into_iter().filter(|t| *t >= 24.0).collect();
        assert_eq!(run(&spec, &responses, &grid(0.5, 24.0)), want, "{ty}");
    }
    let held = json!({"type": "LimitedHold", "params": {
        "inner": timed("FI", 5.0, true, 0.0), "hold": 4.0}});
    let spec = mult(&[held, ext()], cancel());
    assert_eq!(run(&spec, &[24.0, 26.5, 27.0], &grid(0.5, 24.0)), [27.0]);
    // At least one interval of the series is over by the end of the component.
    let spec = mult(&[vi("VI", 3.0), ext()], cancel());
    assert_eq!(run(&spec, &[24.0], &grid(0.5, 24.0)), [0.0; 0]);
}

#[test]
fn an_opportunity_that_came_during_the_reinforcer_is_cancelled_too() {
    // The interval of 9 is over when the component ends at 10, but its
    // reinforcer waits for the one that began at 8. The next is that of 12.
    for ty in ["FI", "FT"] {
        let spec = mult(
            &[timed(ty, 3.0, true, 5.0), ext()],
            json!({"component_duration": 10.0, "unobtained": "cancel"}),
        );
        let times = grid(0.5, 26.0);
        assert_eq!(run(&spec, &times, &times), [3.0, 8.0, 22.0], "{ty}");
    }
}

#[test]
fn a_delay_by_the_clock_that_was_cancelled_starts_over() {
    // The delay of the response at 8 is cut at 10. That of the response at
    // 25 lasts all of its 3.
    for by_the_clock in [false, true] {
        let delayed = json!({"type": "Tandem", "params": {"components": [
            timed("FI", 5.0, false, 0.0), timed("FT", 3.0, by_the_clock, 0.0)]}});
        let spec = mult(
            &[delayed, ext()],
            json!({"component_duration": 10.0, "unobtained": "cancel"}),
        );
        for every in [0.5, 0.125] {
            assert_eq!(
                run(&spec, &[8.0, 25.0], &grid(every, 30.0)),
                [28.0],
                "by the clock: {by_the_clock}, every {every}"
            );
        }
    }
}

#[test]
fn an_inner_multiple_waits_for_the_reinforcer_of_the_component_that_delivered() {
    let fi = || timed("FI", 10.0, false, 0.0);
    let seconds = grid(1.0, 60.0);
    for (durations, outer) in [([6.0, 2.0], 2.0), ([2.0, 6.0], 1.0)] {
        let inner = mult(&[fi(), fi()], json!({"reinforcer_duration": durations}));
        // Each interval begins at the end of the reinforcer before it.
        let mut want = vec![10.0];
        while let Some(last) = want.last().filter(|t| **t < 45.0) {
            want.push(last + durations[(want.len() - 1) % 2] + 10.0);
        }
        want.retain(|t| *t <= 60.0);
        assert_eq!(run(&inner, &seconds, &[]), want);
        let around = mult(
            &[inner, ext()],
            json!({"component_duration": 1000.0, "reinforcer_duration": outer}),
        );
        assert_eq!(
            run(&around, &seconds, &[]),
            want,
            "{durations:?} in {outer}"
        );
    }
}

#[test]
fn a_reinforcer_that_ends_in_the_blackout_is_not_waited_for_again() {
    // Blackout 10 and interval 10, whether the component changes or not.
    let fi = || timed("FI", 10.0, false, 6.0);
    let spec = mult(
        &[fi(), fi()],
        json!({"order": "random", "seed": 1, "blackout": 10.0}),
    );
    let want: Vec<f64> = (0..10).map(|i| 10.0 + 20.0 * f64::from(i)).collect();
    assert_eq!(run(&spec, &grid(0.5, 195.0), &[]), want);
}

#[test]
fn a_hold_is_not_extended_when_there_was_no_reinforcer() {
    // Open for the first component's times 10 to 13. It is left at 11 and
    // comes back at 22, so the hold is over at 24.
    for by_the_clock in [false, true] {
        let held = json!({"type": "LimitedHold", "params": {
            "inner": timed("FI", 10.0, by_the_clock, 4.0), "hold": 3.0}});
        let spec = mult(&[held, ext()], json!({"component_duration": 11.0}));
        assert_eq!(run(&spec, &[24.0], &[]), [24.0]);
        assert_eq!(run(&spec, &[24.5], &[]), [0.0; 0]);
    }
}

#[test]
fn a_time_with_too_many_intervals_before_it_is_an_error() {
    for ty in ["VI", "VT"] {
        for far in [f64::INFINITY, 1e12] {
            let mut schedule = from_spec(&vi(ty, 3.0)).unwrap();
            let event = |t| Some(ResponseEvent::new(t));
            schedule.step(0.0, event(0.0).as_ref()).unwrap();
            let refused = schedule.step(far, event(far).as_ref());
            assert!(matches!(refused, Err(ContingencyError::State(_))), "{ty}");
            // The refused step changed nothing.
            let mut other = from_spec(&vi(ty, 3.0)).unwrap();
            other.step(0.0, event(0.0).as_ref()).unwrap();
            for t in grid(0.5, 60.0) {
                let (a, b) = (
                    schedule.step(t, event(t).as_ref()).unwrap(),
                    other.step(t, event(t).as_ref()).unwrap(),
                );
                assert_eq!(a.reinforced, b.reinforced, "{ty} at {t}");
            }
        }
    }
}

#[test]
fn a_reinforcer_of_conc_stops_only_its_own_component_in_multiple_too() {
    let fi = || timed("FI", 10.0, false, 6.0);
    let conc = json!({"type": "Concurrent", "params": {
        "components": {"left": fi(), "right": fi()}, "cod": 0.0}});
    let spec = mult(
        &[conc, ext()],
        json!({"component_duration": 1000.0, "reinforcer_duration": 1.0}),
    );
    let mut responses = vec![(10.0, "left")];
    responses.extend((11..=15).map(|t| (f64::from(t), "right")));
    // Multiple stops both for 1; the 5 that are left are of the left only.
    let times: Vec<f64> = run_on(&spec, &responses, &[])
        .into_iter()
        .filter(|(_, out)| out.reinforced)
        .map(|(now, _)| now)
        .collect();
    assert_eq!(times, [10.0, 11.0]);
}

#[test]
fn interpolate_tells_both_of_its_schedules_that_time_has_passed() {
    // The reinforcer of 10.5 is over long before the return at 26, so what
    // is left of the interval is all of it.
    let base = timed("FI", 10.0, false, 4.0);
    let inner = json!({"type": "Interpolate", "params": {
        "base": base, "probe": ext(), "interval": 30.0, "probe_duration": 5.0,
        "first_probe_at": 11.0}});
    let spec = mult(&[inner, ext()], json!({"component_duration": 13.0}));
    let mut responses = vec![10.5];
    responses.extend(grid(0.5, 38.0).into_iter().filter(|t| *t > 26.0));
    assert_eq!(run(&spec, &responses, &[0.0]), [10.5, 36.0]);
}

#[test]
fn time_that_passes_while_conj_waits_is_not_queued() {
    // Due at 10 and 20 before the response at 25; the next is due at 30.
    for ty in ["FT", "FI"] {
        let first = timed(ty, 10.0, true, 0.0);
        let spec = json!({"type": "Conjunctive", "params": {"first": first, "second": fr(1)}});
        let mut responses: Vec<f64> = (25..=36).map(f64::from).collect();
        responses.push(40.0);
        let ticks = grid(1.0, 40.0);
        assert_eq!(run(&spec, &responses, &ticks), [25.0, 30.0, 40.0], "{ty}");
    }
}

#[test]
fn a_reinforcer_that_time_brings_stops_the_unit() {
    // Units at 4 and 8. The food of 10 lasts until 13 and finds 2 of the
    // third unit done, so it ends at 15.
    let spec = json!({"type": "SecondOrder", "params": {
        "overall": timed("FT", 10.0, false, 0.0), "unit": timed("FI", 4.0, false, 3.0)}});
    let responses: Vec<(f64, &str)> = (0..=19).map(|t| (f64::from(t), "main")).collect();
    let units: Vec<f64> = run_on(&spec, &responses, &[])
        .into_iter()
        .filter(|(_, out)| out.meta.get("unit_completed") == Some(&MetaValue::Bool(true)))
        .map(|(now, _)| now)
        .collect();
    assert_eq!(units, [4.0, 8.0, 15.0, 19.0]);
}

#[test]
fn ri_has_neither_setting() {
    for (key, value) in [
        ("timing", json!("from_reinforcer")),
        ("reinforcer_duration", json!(0)),
    ] {
        let spec = json!({"type": "RI", "params": {"mean_interval": 5.0, key: value}});
        assert!(matches!(from_spec(&spec), Err(ContingencyError::Config(_))));
    }
}

#[test]
fn what_is_due_by_the_clock_does_not_depend_on_the_ticks() {
    // The second component is in force from 5.1 to 8.2 without a step there
    // or with one; Alternative restarts it at each reinforcer.
    let second = mult(
        &[fr(1), timed("FI", 3.7, true, 0.0), ext()],
        json!({"component_duration": 3.1, "reinforcer_duration": 2.0}),
    );
    let spec = json!({"type": "Alternative", "params": {"first": ext(), "second": second}});
    let responses = [21.3, 28.28, 39.84, 47.56];
    let sparse = run(&spec, &responses, &[]);
    assert_eq!(run(&spec, &responses, &[35.97]), sparse);
    assert_eq!(run(&spec, &responses, &grid(0.25, 47.5)), sparse);
}
