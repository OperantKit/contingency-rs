//! The clock of a schedule in `Timeout` stands still during the timeout, and
//! FT, VT and RT in `Alternative` are timed from the reinforcer.
//!
//! Ferster, C. B., & Skinner, B. F. (1957). *Schedules of reinforcement*.
//! Appleton-Century-Crofts. Chapter 5 (FI 1 TO 5: a fixed interval of a
//! minute after each timeout of five) and chapter 2 (a fixed interval is
//! measured from the preceding reinforcement).

use contingency::schedules::{Alternative, Multiple, SecondOrder, Timeout, Timing, FI, FR, FT, VI};
use contingency::{ResponseEvent, Schedule};

/// The times of the reinforcers with a response every `every` until `end`.
fn responding(s: &mut dyn Schedule, every: f64, end: f64) -> Vec<f64> {
    let mut times = Vec::new();
    for i in 0..=(end / every) as u32 {
        let now = f64::from(i) * every;
        let out = s.step(now, Some(&ResponseEvent::new(now))).unwrap();
        if let Some(r) = out.reinforcer {
            assert_eq!(r.time, now);
            times.push(now);
        }
    }
    times
}

#[test]
fn a_fixed_interval_follows_the_timeout() {
    let mut s = Timeout::new(Box::new(FI::new(60.0).unwrap()), 300.0, false).unwrap();
    assert_eq!(
        responding(&mut s, 1.0, 1200.0),
        [60.0, 420.0, 780.0, 1140.0]
    );
}

#[test]
fn a_variable_interval_is_lengthened_by_the_timeout() {
    let mut alone = VI::new(20.0, 12, Some(7)).unwrap();
    let alone = responding(&mut alone, 1.0, 200.0);
    let inner = VI::new(20.0, 12, Some(7)).unwrap();
    let mut s = Timeout::new(Box::new(inner), 30.0, false).unwrap();
    let times = responding(&mut s, 1.0, 400.0);
    for (i, (with, without)) in times.iter().zip(&alone).enumerate() {
        assert_eq!(*with, without + 30.0 * i as f64);
    }
    assert!(times.len() > 3);
}

#[test]
fn a_ratio_is_not_changed() {
    let mut s = Timeout::new(Box::new(FR::new(3).unwrap()), 5.0, false).unwrap();
    assert_eq!(responding(&mut s, 1.0, 20.0), [2.0, 9.0, 16.0]);
}

#[test]
fn a_reinforcer_presented_in_the_timeout_is_not_waited_for_again() {
    let inner = FI::new(10.0)
        .unwrap()
        .with_timing(Timing::FromReinforcer, 3.0)
        .unwrap();
    let mut s = Timeout::new(Box::new(inner), 5.0, false).unwrap();
    assert_eq!(responding(&mut s, 1.0, 45.0), [10.0, 25.0, 40.0]);
}

#[test]
fn a_reset_by_a_response_stops_the_clock_longer() {
    let mut s = Timeout::new(Box::new(FI::new(10.0).unwrap()), 5.0, true).unwrap();
    for (now, responds, expected) in [
        (0.0, false, false),
        (10.0, true, true),
        (13.0, true, false), // the timeout now ends at 18
        (27.0, true, false),
        (28.0, true, true),
    ] {
        let event = ResponseEvent::new(now);
        let out = s.step(now, responds.then_some(&event)).unwrap();
        assert_eq!(out.reinforced, expected, "at {now}");
    }
}

#[test]
fn the_clocks_of_a_compound_stand_still() {
    let mult = Multiple::new(
        vec![
            Box::new(FI::new(10.0).unwrap()),
            Box::new(FI::new(20.0).unwrap()),
        ],
        None,
    )
    .unwrap();
    let mut s = Timeout::new(Box::new(mult), 30.0, false).unwrap();
    assert_eq!(responding(&mut s, 1.0, 130.0), [10.0, 60.0, 100.0]);
}

#[test]
fn a_restart_during_the_timeout_ends_it() {
    let inner = Timeout::new(Box::new(FI::new(10.0).unwrap()), 50.0, false).unwrap();
    let mut s = Alternative::new(Box::new(inner), Box::new(FT::new(1000.0).unwrap()));
    assert_eq!(responding(&mut s, 1.0, 35.0), [10.0, 20.0, 30.0]);
}

#[test]
fn a_fixed_time_in_alternative_is_timed_from_the_reinforcer() {
    let mut s = Alternative::new(
        Box::new(FR::new(3).unwrap()),
        Box::new(FT::new(5.0).unwrap()),
    );
    for now in [1.0, 2.0, 3.0] {
        let out = s.step(now, Some(&ResponseEvent::new(now))).unwrap();
        assert_eq!(out.reinforced, now == 3.0);
    }
    assert!(!s.step(7.5, None).unwrap().reinforced);
    assert!(s.step(8.0, None).unwrap().reinforced);
}

#[test]
fn a_fixed_time_as_the_unit_of_second_order_is_timed_from_the_last_unit() {
    let unit = Box::new(FT::new(5.0).unwrap());
    let mut s = SecondOrder::new(Box::new(FR::new(2).unwrap()), unit);
    assert_eq!(responding(&mut s, 1.0, 40.0), [10.0, 20.0, 30.0, 40.0]);
}
