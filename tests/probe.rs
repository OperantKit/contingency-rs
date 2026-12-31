//! `Schedule::probe_response` answers what a step on a copy would do.

use contingency::schedules::{Timing, FI, FR, RI, RR, VI, VR};
use contingency::{ResponseEvent, Schedule};

fn agrees<S: Schedule + Clone>(name: &str, mut schedule: S) {
    let mut reinforced = 0;
    let mut now = 0.0;
    for i in 0..2_000_u32 {
        now += f64::from(i * 7 % 11) * 0.1;
        // Every ninth is too early, and every seventh is off its own time.
        let at = if i % 9 == 8 { now - 1.0 } else { now };
        let event = ResponseEvent::new(if i % 7 == 6 { at + 1.0 } else { at });
        let probed = schedule.probe_response(at, &event).expect("can be probed");
        let stepped = schedule.clone().step(at, Some(&event));
        assert_eq!(probed, stepped.map(|out| out.reinforced), "{name} at {at}");
        // A step without a response in between.
        let response = (i % 5 != 4).then(|| ResponseEvent::new(now));
        let out = schedule.step(now, response.as_ref()).unwrap();
        reinforced += u32::from(out.reinforced);
    }
    assert!(reinforced > 50, "{name}: {reinforced}");
}

#[test]
fn a_probe_is_a_step_on_a_copy() {
    agrees("FR", FR::new(3).unwrap());
    agrees("VR", VR::new(4.0, 5, Some(1)).unwrap());
    // More draws than one state of the generator holds.
    agrees("RR", RR::new(0.3, Some(2)).unwrap());
    agrees("RI", RI::new(2.0, Some(3)).unwrap());
    for timing in [Timing::FromReinforcer, Timing::ByTheClock] {
        for food in [0.0, 1.5] {
            let fi = FI::new(2.0).unwrap().with_timing(timing, food).unwrap();
            agrees("FI", fi);
            let vi = VI::new(2.0, 5, Some(4)).unwrap();
            agrees("VI", vi.with_timing(timing, food).unwrap());
        }
    }
}

#[test]
fn a_probe_that_passes_too_many_intervals_is_the_error_of_the_step() {
    let vi = VI::new(1e-3, 5, Some(4)).unwrap();
    let vi = vi.with_timing(Timing::ByTheClock, 0.0).unwrap();
    let event = ResponseEvent::new(1e9);
    let probed = vi.probe_response(1e9, &event).unwrap();
    assert!(probed.is_err());
    let stepped = vi.clone().step(1e9, Some(&event));
    assert_eq!(probed, stepped.map(|out| out.reinforced));
}
