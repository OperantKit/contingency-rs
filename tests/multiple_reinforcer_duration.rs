//! `Multiple::with_reinforcer_duration`: the clocks of the multiple
//! schedule stop while a reinforcer is presented.
//!
//! "Component and VI timing was suspended during reinforcement" (Harper
//! & McLean, 1992, Experiment 1), so a component lasts its duration without the
//! time of its reinforcers, and an interval that was running goes on from
//! where it was.

use contingency::schedules::{Alternative, Mixed, Multiple, EXT, FI, FR, FT, VI};
use contingency::types::MetaValue;
use contingency::{ContingencyError, ResponseEvent, Schedule};

type Boxed = Box<dyn Schedule>;

fn ft(t: f64) -> Boxed {
    Box::new(FT::new(t).unwrap())
}
fn fi(t: f64) -> Boxed {
    Box::new(FI::new(t).unwrap())
}
fn fr(n: u64) -> Boxed {
    Box::new(FR::new(n as _).unwrap())
}
fn vi(t: f64, seed: u64) -> Boxed {
    Box::new(VI::new(t, 12, Some(seed)).unwrap())
}
fn mult(components: Vec<Boxed>) -> Multiple {
    Multiple::new(components, None).unwrap()
}

/// `(reinforced, component)` of a response at `t`.
fn respond(s: &mut dyn Schedule, t: f64) -> (bool, String) {
    let out = s.step(t, Some(&ResponseEvent::new(t))).unwrap();
    if let Some(r) = &out.reinforcer {
        assert_eq!(r.time, t);
    }
    let name = match out.meta.get("current_component") {
        Some(MetaValue::Str(name)) => name.clone(),
        _ => String::new(),
    };
    (out.reinforced, name)
}

/// Reinforcement times and component onsets, one response per second.
fn every_second(s: &mut dyn Schedule, last: u32) -> (Vec<f64>, Vec<f64>) {
    let (mut fired, mut onsets, mut current) = (Vec::new(), Vec::new(), String::new());
    for t in (0..=last).map(f64::from) {
        let (hit, name) = respond(s, t);
        if hit {
            fired.push(t);
        }
        if name != current {
            onsets.push(t);
            current = name;
        }
    }
    (fired, onsets)
}

#[test]
fn a_component_lasts_its_duration_without_its_reinforcers() {
    let timed = || {
        mult(vec![ft(5.0), ft(5.0)])
            .with_component_duration(10.0)
            .unwrap()
    };
    // Without the setting the periods run on: changes at 10, 20, 30, 40.
    let (_, onsets) = every_second(&mut timed(), 40);
    assert_eq!(onsets, vec![0.0, 10.0, 20.0, 30.0, 40.0]);
    // 4-s reinforcers. Component 0 reinforces at 5 (until 9) and ends at
    // 14; component 1 reinforces at 19 (until 23) and ends at 28. The FT
    // that ran out at that moment reinforces when component 0 returns.
    let mut s = timed().with_reinforcer_duration(4.0).unwrap();
    let (fired, onsets) = every_second(&mut s, 64);
    assert_eq!(fired, vec![5.0, 19.0, 28.0, 37.0, 46.0, 55.0, 64.0]);
    assert_eq!(onsets, vec![0.0, 14.0, 28.0, 46.0, 64.0]);
}

/// Run `make()` with 4-s reinforcers on the real clock and without them
/// on the clock that leaves them out: the same steps must reinforce.
fn same_as_without_the_reinforcer_time(make: impl Fn() -> Multiple, steps: u32) -> usize {
    let mut with = make().with_reinforcer_duration(4.0).unwrap();
    let mut without = make();
    let mut excluded = 0.0;
    let mut hits = 0;
    for i in 0..steps {
        let t = f64::from(i) * 0.5;
        let expected = respond(&mut without, t);
        assert_eq!(respond(&mut with, t + excluded), expected, "at {t}");
        if expected.0 {
            hits += 1;
            for during in [0.0, 0.5, 2.0, 3.5] {
                assert!(!respond(&mut with, t + excluded + during).0);
            }
            excluded += 4.0;
        }
    }
    hits
}

#[test]
fn interval_and_ratio_components_stop_with_the_component_clock() {
    let hits = same_as_without_the_reinforcer_time(
        || {
            mult(vec![vi(15.0, 7), vi(40.0, 11)])
                .with_component_duration(60.0)
                .unwrap()
        },
        4000,
    );
    assert!(hits > 50, "{hits}");
    let hits = same_as_without_the_reinforcer_time(
        || {
            mult(vec![fi(7.0), fr(9)])
                .with_component_duration(30.0)
                .unwrap()
                .with_random_order(Some(3))
        },
        2000,
    );
    assert!(hits > 50, "{hits}");
    // Components that change after each reinforcement.
    assert!(same_as_without_the_reinforcer_time(|| mult(vec![vi(9.0, 5), fr(4)]), 1000) > 20);
}

#[test]
fn a_response_during_the_reinforcer_does_not_count() {
    let mut s = mult(vec![fr(3), fr(3)])
        .with_component_duration(100.0)
        .unwrap()
        .with_reinforcer_duration(4.0)
        .unwrap();
    // FR 3 at 2; the responses at 3, 4 and 5 fall in the reinforcer, the
    // one at 6 is the first after it.
    assert_eq!(every_second(&mut s, 14).0, vec![2.0, 8.0, 14.0]);
}

#[test]
fn a_reinforcer_just_before_the_end_leaves_the_rest_of_the_component() {
    let make = || {
        mult(vec![fi(9.0), Box::new(EXT::new())])
            .with_component_duration(10.0)
            .unwrap()
            .with_reinforcer_duration(4.0)
            .unwrap()
    };
    let mut s = make();
    assert_eq!(respond(&mut s, 9.5), (true, "comp_0".into()));
    // 0.5 s of the component are left when the reinforcer ends at 13.5.
    assert_eq!(respond(&mut s, 13.5).1, "comp_0");
    assert_eq!(respond(&mut s, 13.75).1, "comp_0");
    assert_eq!(respond(&mut s, 14.0).1, "comp_1");
    assert_eq!(respond(&mut s, 23.75).1, "comp_1");
    assert_eq!(respond(&mut s, 24.0).1, "comp_0");
    // A response exactly at the end belongs to the next component.
    let mut s = make();
    assert_eq!(respond(&mut s, 10.0), (false, "comp_1".into()));
}

#[test]
fn each_component_can_have_its_own_reinforcer_duration() {
    // 2-s and 6-s reinforcers (Harper & McLean, 1992, Experiment 1).
    let mut s = mult(vec![fi(6.0), fi(6.0)])
        .with_component_duration(10.0)
        .unwrap()
        .with_reinforcer_durations(vec![2.0, 6.0])
        .unwrap();
    let (fired, onsets) = every_second(&mut s, 28);
    assert_eq!(fired, vec![6.0, 18.0]);
    assert_eq!(onsets, vec![0.0, 12.0, 28.0]);
}

#[test]
fn the_end_of_the_reinforcers_does_not_drift() {
    let mut s = mult(vec![fi(0.1), fi(0.1)])
        .with_component_duration(1e9)
        .unwrap()
        .with_reinforcer_duration(0.7)
        .unwrap();
    for k in 0..200_000_u32 {
        let t = f64::from(k + 1) * 0.1 + f64::from(k) * 0.7;
        assert!(!respond(&mut s, t - 1e-6).0, "{k}");
        assert!(respond(&mut s, t).0, "{k}");
    }
}

#[test]
fn reset_and_restart() {
    let make = || {
        mult(vec![fi(5.0), fi(5.0)])
            .with_component_duration(8.0)
            .unwrap()
            .with_reinforcer_duration(3.0)
            .unwrap()
    };
    let mut s = make();
    let first = every_second(&mut s, 60);
    s.reset();
    assert_eq!(every_second(&mut s, 60), first);
    // Alternative restarts the multiple after each reinforcer; the next
    // cycle starts when the reinforcer is over: 5, then 5 + 3 + 5.
    let mut alt = Alternative::new(Box::new(make()), fr(1_000_000));
    assert_eq!(every_second(&mut alt, 21).0, vec![5.0, 13.0, 21.0]);
    // Also after a reinforcer of the other component (FR 3 at 2).
    let mut alt = Alternative::new(Box::new(make()), fr(3));
    for t in [0.0, 1.0] {
        assert!(!respond(&mut alt, t).0);
    }
    assert!(respond(&mut alt, 2.0).0);
    assert!(!respond(&mut alt, 9.5).0);
    assert!(respond(&mut alt, 10.0).0);
}

#[test]
fn a_nested_multiple_waits_only_for_a_reinforcer_still_presented() {
    let inner = || {
        mult(vec![fi(5.0), fi(5.0)])
            .with_reinforcer_duration(3.0)
            .unwrap()
    };
    // FR 1 at 0 enters the inner one, which waits until 3; FI 5 at 8. FR 1
    // at 9 enters it again: the reinforcer of 9 ends at 12, FI 5 at 17.
    let mut s = Mixed::new(vec![fr(1), Box::new(inner())]).unwrap();
    let fired: Vec<f64> = (0..=18)
        .map(f64::from)
        .filter(|&t| s.step(t, Some(&ResponseEvent::new(t))).unwrap().reinforced)
        .collect();
    assert_eq!(fired, vec![0.0, 8.0, 9.0, 17.0, 18.0]);
}

#[test]
fn bad_durations_are_rejected() {
    let two = || mult(vec![fr(1), fr(1)]);
    for bad in [-1.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            two().with_reinforcer_duration(bad),
            Err(ContingencyError::Config(_))
        ));
    }
    assert!(two().with_reinforcer_durations(vec![1.0]).is_err());
    assert!(two().with_reinforcer_durations(vec![1.0, -1.0]).is_err());
    let s = two().with_reinforcer_durations(vec![2.0, 0.0]).unwrap();
    assert_eq!(s.reinforcer_durations(), Some(&[2.0, 0.0][..]));
    assert_eq!(
        s.state().get("reinforcer_duration"),
        Some(&MetaValue::FloatList(vec![2.0, 0.0]))
    );
    assert_eq!(two().reinforcer_durations(), None);
    assert_eq!(two().state().get("reinforcer_duration"), None);
}
