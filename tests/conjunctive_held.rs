//! `Conjunctive` keeps a requirement that has been met until the reinforcer:
//! against the rule of Herrnstein and Morse (1958), and inside the
//! components of `Multiple`.

use contingency::helpers::py_random::PyRandom;
use contingency::schedules::{Conjunctive, DeltaP, Multiple, Tandem, EXT, FI, FR, FT};
use contingency::{ResponseEvent, Schedule};

fn step(s: &mut dyn Schedule, t: f64, responds: bool) -> bool {
    let event = ResponseEvent::new(t);
    s.step(t, responds.then_some(&event)).unwrap().reinforced
}

fn conj(first: Box<dyn Schedule>, second: Box<dyn Schedule>) -> Box<dyn Schedule> {
    Box::new(Conjunctive::new(first, second).unwrap())
}

fn fr(n: u64) -> Box<dyn Schedule> {
    Box::new(FR::new(n).unwrap())
}

fn fi(t: f64) -> Box<dyn Schedule> {
    Box::new(FI::new(t).unwrap())
}

fn ft(t: f64) -> Box<dyn Schedule> {
    Box::new(FT::new(t).unwrap())
}

/// The ratios of Herrnstein and Morse (1958) with FI 15 min, for three
/// rates of responding: the response reinforced is the first one after
/// 15 min and n - 1 responses since the preceding reinforcer.
#[test]
fn ratio_and_interval_follow_the_rule_of_the_original() {
    for n in [10, 40, 120, 240] {
        for (seed, rate) in [(1, 0.3), (2, 0.05), (3, 0.01)] {
            let mut rng = PyRandom::from_seed(seed);
            let mut a = conj(fi(900.0), fr(n));
            let mut b = conj(fr(n), fi(900.0));
            let (mut from, mut count, mut reinforcers) = (0.0, 0, 0);
            for i in 0..=288_000_u32 {
                let t = f64::from(i) * 0.5;
                let responds = i > 0 && rng.random() < rate;
                count += u64::from(responds);
                let want = responds && count >= n && t - from >= 900.0;
                if want {
                    (from, count) = (t, 0);
                    reinforcers += 1;
                }
                assert_eq!(step(a.as_mut(), t, responds), want, "FR {n} at {t}");
                assert_eq!(step(b.as_mut(), t, responds), want, "FR {n} at {t}");
            }
            assert!(reinforcers > 4, "FR {n}: {reinforcers}");
        }
    }
}

/// With FT the reinforcer comes as soon as the time is over, if the
/// ratio has been met. The time is counted from the reinforcer, also
/// when the next step comes later.
#[test]
fn ratio_and_time_need_no_response_at_the_end() {
    for (seed, rate) in [(1, 0.6), (2, 0.2), (3, 0.05)] {
        let mut rng = PyRandom::from_seed(seed);
        let mut flat = conj(fr(3), ft(5.0));
        let mut nested = conj(fr(2), conj(ft(5.0), fr(3)));
        let (mut from, mut count, mut t) = (0.0, 0, 0.0);
        step(flat.as_mut(), 0.0, false);
        step(nested.as_mut(), 0.0, false);
        for _ in 0..20_000 {
            t += 0.25 * f64::from(1 + (rng.random() * 4.0) as u32);
            let responds = rng.random() < rate;
            count += u32::from(responds);
            let want = count >= 3 && t - from >= 5.0;
            if want {
                (from, count) = (t, 0);
            }
            assert_eq!(step(flat.as_mut(), t, responds), want, "at {t}");
            assert_eq!(step(nested.as_mut(), t, responds), want, "nested at {t}");
        }
    }
}

/// A requirement met in one presentation counts in the next one, and the
/// interval does not run during the blackout and the other component.
#[test]
fn a_met_requirement_is_kept_between_the_presentations_of_a_component() {
    let mut s = Multiple::new(vec![conj(fr(2), fi(15.0)), Box::new(EXT::new())], None)
        .unwrap()
        .with_component_duration(10.0)
        .unwrap()
        .with_blackout(5.0)
        .unwrap();
    // First component: 0-10, 30-40, 60-70. FR 2 is met at 2.
    let responses = [1.0, 2.0, 35.0, 60.0];
    let got: Vec<f64> = (0..=140)
        .map(|i| f64::from(i) * 0.5)
        .filter(|&t| step(&mut s, t, responses.contains(&t)))
        .collect();
    assert_eq!(got, [35.0]);
}

/// It does not tell whether a reinforcer is set up, so the settings that
/// ask for it are refused.
#[test]
fn a_component_that_is_conjunctive_has_no_delay_and_nothing_to_cancel() {
    let make = || {
        Multiple::new(vec![conj(fr(2), ft(5.0)), Box::new(EXT::new())], None)
            .unwrap()
            .with_component_duration(10.0)
            .unwrap()
    };
    assert!(make().with_delay_finished().is_err());
    assert!(make().with_unobtained_cancelled().is_err());
}

/// The cycle of DeltaP after the reinforcer has no response yet, although
/// the cycle before it was met by a response long ago.
#[test]
fn a_response_before_the_reinforcer_does_not_count_for_the_next_cycle() {
    // P(R) = 1, P(no R) = 0: a cycle with a response reinforces at its end.
    let mut s = conj(
        Box::new(DeltaP::new(2.0, 1.0, 0.0, Some(1)).unwrap()),
        ft(7.0),
    );
    // The response at 1 meets DeltaP at 2, where the next one falls.
    let responses = [1.0, 2.0];
    let got: Vec<f64> = (0..=20)
        .map(f64::from)
        .filter(|&t| step(s.as_mut(), t, responses.contains(&t)))
        .collect();
    assert_eq!(got, [7.0]);
}

/// The requirements are met again in a tandem link after it is entered.
#[test]
fn a_link_starts_without_a_met_requirement() {
    let mut s = Tandem::new(vec![conj(fr(2), fi(4.0)), fr(1)]).unwrap();
    let got: Vec<f64> = (0..=14)
        .map(f64::from)
        .filter(|&t| step(&mut s, t, t > 0.0))
        .collect();
    // 4 s of the first link and one response, from each reinforcer.
    assert_eq!(got, [5.0, 10.0]);
}
