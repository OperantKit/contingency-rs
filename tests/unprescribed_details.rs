//! Details that the sources of a schedule leave open or do in more than one
//! way: the series of VR and VT, the first response of DRL, the window of DRH.

use contingency::helpers::fleshler_hoffman::{generate_intervals, generate_ratios};
use contingency::schedules::{DRH, DRL};
use contingency::{ResponseEvent, Schedule};

fn reinforced(s: &mut dyn Schedule, now: f64) -> bool {
    s.step(now, Some(&ResponseEvent::new(now)))
        .unwrap()
        .reinforced
}

/// Nevin et al. (2001) rounded the values of the progression and adjusted
/// the largest, so that the mean is the nominal value.
#[test]
fn ratios_are_the_rounded_progression_with_its_largest_value_adjusted() {
    for mean in [3_u32, 5, 10, 20, 60, 150] {
        let mut ratios = generate_ratios(f64::from(mean), 12, Some(1));
        let mut values = generate_intervals(f64::from(mean), 12, Some(1));
        ratios.sort_unstable();
        values.sort_by(f64::total_cmp);
        assert_eq!(ratios.iter().sum::<u64>(), u64::from(mean) * 12);
        for (ratio, value) in ratios.iter().zip(&values).take(11) {
            assert_eq!(*ratio as f64, value.round_ties_even().max(1.0), "VR {mean}");
        }
    }
}

/// The first response has no interresponse time; McHugh et al. (2015)
/// reinforced it. A timer that starts with the session would not.
#[test]
fn the_first_response_of_drl_is_reinforced_whenever_it_comes() {
    let mut s = DRL::new(5.0).unwrap();
    assert!(!s.step(0.0, None).unwrap().reinforced);
    assert!(reinforced(&mut s, 1.0));
    assert!(!reinforced(&mut s, 5.5));
    assert!(reinforced(&mut s, 10.5));
}

/// Three responses within 3 s (Nevin, 1974), wherever the 3 s begin.
#[test]
fn the_window_of_drh_slides() {
    let mut s = DRH::new(3, 3.0).unwrap();
    // In periods from 0 to 3 and 3 to 6 there would be two and one.
    assert!(!reinforced(&mut s, 2.0));
    assert!(!reinforced(&mut s, 2.5));
    assert!(reinforced(&mut s, 4.0));
    s.reset();
    // A response counts in full until it leaves the window.
    assert!(!reinforced(&mut s, 0.0));
    assert!(!reinforced(&mut s, 0.1));
    assert!(reinforced(&mut s, 3.0));
    assert!(!reinforced(&mut s, 3.5));
}
