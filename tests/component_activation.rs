//! A component that keeps its own clock is timed from the moment it
//! comes into force.
//!
//! `Multiple`, `Chained`, `Tandem` and `Mixed` tell the component they
//! enter when it came into force (`Schedule::activate`), so FT, VT, RT
//! and DRO count from the transition on their first activation as on
//! later ones, and not from the next step after it. "In tand FR 300 FI 5
//! a response is reinforced after the lapse of 5 seconds, timed from the
//! completion of 300 responses" (Ferster & Skinner, 1957, ch. 2, def. H).

use contingency::prelude::IndexMap;
use contingency::schedules::{
    Alternative, Chained, Concurrent, Conjunctive, Interpolate, Mixed, Multiple, Overlay,
    ResponseCost, SecondOrder, Tandem, Timeout, DRO, EXT, FR, FT, RT, VT,
};
use contingency::{ResponseEvent, Schedule};

type Boxed = Box<dyn Schedule>;

const OP: &str = "a";

fn fr(ratio: u64) -> Boxed {
    Box::new(FR::new(ratio as _).unwrap())
}

fn ft(interval: f64) -> Boxed {
    Box::new(FT::new(interval).unwrap())
}

fn ext() -> Boxed {
    Box::new(EXT::new())
}

fn chain(components: Vec<Boxed>) -> Boxed {
    Box::new(Chained::new(components, None).unwrap())
}

fn tand(components: Vec<Boxed>) -> Boxed {
    Box::new(Tandem::new(components).unwrap())
}

fn mult(components: Vec<Boxed>) -> Boxed {
    Box::new(Multiple::new(components, None).unwrap())
}

fn mix(components: Vec<Boxed>) -> Boxed {
    Box::new(Mixed::new(components).unwrap())
}

fn respond(s: &mut dyn Schedule, now: f64) -> bool {
    let event = ResponseEvent::on(OP, now);
    s.step(now, Some(&event)).unwrap().reinforced
}

fn tick(s: &mut dyn Schedule, now: f64) -> bool {
    s.step(now, None).unwrap().reinforced
}

/// Reinforcement times with a response every second from 0 to `last`.
fn every_second(s: &mut dyn Schedule, last: u32) -> Vec<f64> {
    (0..=last)
        .map(f64::from)
        .filter(|&t| respond(s, t))
        .collect()
}

#[test]
fn chained_ft_link_is_timed_from_the_completion_in_every_cycle() {
    // FR 5 is completed at 4 and 19; FT 10 ends 10 s after each.
    let mut s = chain(vec![fr(5), ft(10.0)]);
    assert_eq!(every_second(&mut s, 30), vec![14.0, 29.0]);
}

#[test]
fn tandem_multiple_and_mixed_time_ft_from_the_transition() {
    let mut s = tand(vec![fr(5), ft(10.0)]);
    assert_eq!(every_second(&mut s, 30), vec![14.0, 29.0]);
    // FR 3 reinforces at 2, FT 4 at 6, FR 3 at 9, FT 4 at 13.
    for mut s in [mult(vec![fr(3), ft(4.0)]), mix(vec![fr(3), ft(4.0)])] {
        assert_eq!(every_second(&mut s, 14), vec![2.0, 6.0, 9.0, 13.0]);
    }
}

#[test]
fn ft_link_is_timed_from_the_completion_without_steps_in_between() {
    let mut s = tand(vec![fr(3), ft(5.0)]);
    for t in [0.0, 1.0, 2.0] {
        assert!(!respond(&mut s, t));
    }
    assert!(respond(&mut s, 7.0));
}

#[test]
fn vt_and_rt_links_time_their_first_interval_from_the_completion() {
    let make: [fn() -> Boxed; 2] = [
        || Box::new(VT::new(6.0, 4, Some(3)).unwrap()),
        || Box::new(RT::new(6.0, Some(3)).unwrap()),
    ];
    for make in make {
        // The first reinforcer of the schedule alone, started at 0.
        let grid = |k: u32| f64::from(k) * 0.125;
        let mut alone = make();
        let first = (0..800).map(grid).find(|&t| tick(&mut alone, t)).unwrap();
        assert!(first > 0.125);

        let mut s = tand(vec![fr(1), make()]);
        assert!(!respond(&mut s, 3.0));
        let t = (25..800).map(grid).find(|&t| tick(&mut s, t)).unwrap();
        assert_eq!(t, 3.0 + first);
    }
}

#[test]
fn dro_link_is_timed_from_the_completion() {
    for make in [DRO::resetting, DRO::momentary] {
        let mut s = tand(vec![fr(3), Box::new(make(5.0).unwrap())]);
        for t in [0.0, 1.0, 2.0] {
            assert!(!respond(&mut s, t));
        }
        // The response that completed FR 3 does not count in the DRO.
        assert!(!tick(&mut s, 3.5));
        assert!(!tick(&mut s, 6.5));
        assert!(tick(&mut s, 7.0));
    }
}

#[test]
fn a_response_on_the_first_step_of_a_dro_link_counts() {
    // Resetting: the response at 4 restarts the 5 s.
    let mut s = tand(vec![fr(1), Box::new(DRO::resetting(5.0).unwrap())]);
    respond(&mut s, 0.0);
    assert!(!respond(&mut s, 4.0));
    assert!(!tick(&mut s, 8.5));
    assert!(tick(&mut s, 9.0));
    // Non-resetting: it spoils the interval from 0 to 5 only.
    let mut s = tand(vec![fr(1), Box::new(DRO::momentary(5.0).unwrap())]);
    respond(&mut s, 0.0);
    assert!(!respond(&mut s, 4.0));
    assert!(!tick(&mut s, 5.0));
    assert!(tick(&mut s, 10.0));
}

#[test]
fn a_component_entered_by_time_is_timed_from_the_end_of_the_period() {
    let parts = vec![ext(), ft(5.0)];
    let s = Multiple::new(parts, None).unwrap();
    let mut s = s.with_component_duration(12.0).unwrap();
    // FT 5 is in force from 12 to 24 and, with 2 s already elapsed,
    // from 36. No step falls on the changes.
    let times = [0.0, 10.0, 13.0, 16.5, 17.0, 22.0, 25.0, 35.0, 38.5, 39.0];
    let fired: Vec<f64> = times.into_iter().filter(|&t| tick(&mut s, t)).collect();
    assert_eq!(fired, vec![17.0, 22.0, 39.0]);
}

#[test]
fn compounds_and_wrappers_pass_the_activation_on() {
    type Case = (&'static str, fn() -> Boxed, f64);
    let wrap: Vec<Case> = vec![
        ("alt", || Box::new(Alternative::new(ft(10.0), ext())), 14.0),
        ("alt2", || Box::new(Alternative::new(ext(), ft(10.0))), 14.0),
        (
            "conj",
            || Box::new(Conjunctive::new(ft(10.0), fr(1)).unwrap()),
            14.0,
        ),
        (
            "conj2",
            || Box::new(Conjunctive::new(fr(1), ft(10.0)).unwrap()),
            14.0,
        ),
        (
            "overlay",
            || Box::new(Overlay::new(ft(10.0), ext()).unwrap()),
            14.0,
        ),
        (
            "punisher",
            || Box::new(Overlay::new(ext(), ft(10.0)).unwrap()),
            14.0,
        ),
        (
            "timeout",
            || Box::new(Timeout::new(ft(10.0), 1.0, false).unwrap()),
            14.0,
        ),
        (
            "cost",
            || Box::new(ResponseCost::new(ft(10.0), 1.0, "point".into(), None).unwrap()),
            14.0,
        ),
        (
            "second-order unit",
            || Box::new(SecondOrder::new(fr(1), ft(10.0))),
            14.0,
        ),
        (
            "second-order overall",
            || Box::new(SecondOrder::new(ft(10.0), fr(1))),
            14.0,
        ),
        (
            "interpolate",
            || Box::new(Interpolate::new(ft(10.0), ext(), 100.0, 1.0, None).unwrap()),
            14.0,
        ),
        (
            "concurrent",
            || {
                let mut map: IndexMap<String, Boxed> = IndexMap::new();
                map.insert(OP.to_string(), ft(10.0));
                map.insert("b".to_string(), ext());
                Box::new(Concurrent::new(map, 0.0, 0).unwrap())
            },
            14.0,
        ),
        ("mult", || mult(vec![ft(10.0), ext()]), 14.0),
        ("mix", || mix(vec![ft(10.0), ext()]), 14.0),
        // The inner FT 10 ends at 14; the next response completes FR 1.
        ("chain", || chain(vec![ft(10.0), fr(1)]), 15.0),
        ("tand", || tand(vec![ft(10.0), fr(1)]), 15.0),
    ];
    for (name, make, expected) in wrap {
        let mut s = chain(vec![fr(5), make()]);
        assert_eq!(every_second(&mut s, 18), vec![expected], "{name}");
    }
}

#[test]
fn a_restarted_compound_times_its_first_component_from_the_reinforcer() {
    for inner in [chain, tand] {
        // FR 4 wins at 3 and restarts the inner chain there, so its FT 5
        // ends at 8 and the response at 9 completes FR 1.
        let parts = vec![ft(5.0), fr(1)];
        let mut s = Alternative::new(inner(parts), fr(4));
        for t in [0.0, 1.0, 2.0] {
            assert!(!respond(&mut s, t));
        }
        assert!(respond(&mut s, 3.0));
        for t in [4.0, 5.0, 6.0, 7.0, 8.0] {
            assert!(!tick(&mut s, t));
        }
        assert!(respond(&mut s, 9.0));
    }
}

#[test]
fn reset_forgets_the_activation() {
    let mut s = chain(vec![fr(5), ft(10.0)]);
    let first = every_second(&mut s, 30);
    s.reset();
    assert_eq!(every_second(&mut s, 30), first);
}

#[test]
fn interpolate_passes_the_activation_to_the_component_in_force() {
    let window = |base, probe, duration, first| -> Boxed {
        Box::new(Interpolate::new(base, probe, 100.0, duration, Some(first)).unwrap())
    };
    // The probe is in force from the first step at 1 to 6, so the base
    // FT 10 starts on its own first step at 6, as it does alone.
    let mut s = chain(vec![fr(1), window(ft(10.0), ext(), 5.0, 0.0)]);
    assert_eq!(every_second(&mut s, 16), vec![16.0]);
    // A probe in force at the transition is timed from it.
    let mut s = chain(vec![fr(5), window(ext(), ft(3.0), 20.0, 0.0)]);
    assert_eq!(every_second(&mut s, 8), vec![7.0]);
}
