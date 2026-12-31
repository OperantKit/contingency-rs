//! Values that would exhaust the memory, overflow or not return are errors.

use contingency::helpers::fleshler_hoffman::N_INTERVALS_MAX;
use contingency::schedules::{
    DeltaP, Percentile, PercentileDirection, PercentileTarget, VI, VR, VT, WINDOW_MAX,
};
use contingency::{ContingencyError, ResponseEvent, Schedule};

fn is_config<T>(result: contingency::Result<T>) -> bool {
    matches!(result, Err(ContingencyError::Config(_)))
}

fn percentile(window: usize) -> contingency::Result<Percentile> {
    Percentile::new(
        PercentileTarget::Irt,
        50,
        window,
        PercentileDirection::Below,
    )
}

#[test]
fn n_intervals_has_a_largest_value() {
    assert!(VR::new(5.0, N_INTERVALS_MAX, Some(1)).is_ok());
    assert!(VI::new(5.0, N_INTERVALS_MAX, Some(1)).is_ok());
    assert!(VT::new(5.0, N_INTERVALS_MAX, Some(1)).is_ok());
    for n in [N_INTERVALS_MAX + 1, i64::MAX as usize, usize::MAX] {
        assert!(is_config(VR::new(5.0, n, Some(1))), "VR {n}");
        assert!(is_config(VI::new(5.0, n, Some(1))), "VI {n}");
        assert!(is_config(VT::new(5.0, n, Some(1))), "VT {n}");
    }
}

#[test]
fn the_window_of_percentile_has_a_largest_value() {
    assert!(percentile(WINDOW_MAX).is_ok());
    for window in [WINDOW_MAX + 1, u32::MAX as usize, usize::MAX] {
        assert!(is_config(percentile(window)), "{window}");
    }
}

/// The ratios of one series add up to `mean * n_intervals`, which has to be
/// a number that `f64` counts exactly: up to 2^53.
#[test]
fn the_ratios_of_vr_can_be_added_up() {
    let largest = 9_007_199_254_740_992.0;
    assert!(VR::new(largest, 1, Some(1)).is_ok());
    assert!(VR::new(largest / 16.0, 16, Some(1)).is_ok());
    assert!(is_config(VR::new(largest + 2.0, 1, Some(1))));
    assert!(is_config(VR::new(largest / 8.0, 16, Some(1))));
    assert!(is_config(VR::new(1e300, 12, Some(0))));
}

#[test]
fn the_intervals_of_vi_and_vt_can_be_added_up() {
    assert!(VI::new(1e300, 12, Some(1)).is_ok());
    assert!(VT::new(1e300, 12, Some(1)).is_ok());
    for mean in [f64::MAX, f64::MAX / 12.0] {
        assert!(is_config(VI::new(mean, 12, Some(1))), "VI {mean}");
        assert!(is_config(VT::new(mean, 12, Some(1))), "VT {mean}");
    }
    assert!(is_config(VI::new(f64::INFINITY, 12, Some(1))));
}

#[test]
fn one_step_of_delta_p_passes_a_million_cycles_at_most() {
    let mut schedule = DeltaP::new(0.5, 1.0, 1.0, Some(1)).unwrap();
    schedule.step(0.0, None).unwrap();
    schedule
        .step(250.0, Some(&ResponseEvent::new(250.0)))
        .unwrap();
    let before = format!("{schedule:?}");
    // 500 cycles are over; 1,000,001 more end at 500,250.5.
    let late = schedule.step(500_250.5, None);
    assert!(
        matches!(late, Err(ContingencyError::State(_))),
        "{:?}",
        late.map(|o| o.reinforced)
    );
    assert_eq!(format!("{schedule:?}"), before, "the step changed nothing");
    assert!(schedule.step(500_250.0, None).unwrap().reinforced);
}

/// A `now` that is no number, or infinite, ends the step for each schedule
/// that searches for its next opportunity.
#[test]
fn limited_hold_returns_at_any_time() {
    let specs = [
        r#"{"type":"FI","params":{"interval":5.0}}"#,
        r#"{"type":"FI","params":{"interval":5.0,"timing":"by_the_clock"}}"#,
        r#"{"type":"VI","params":{"mean_interval":5.0,"seed":1}}"#,
        r#"{"type":"VI","params":{"mean_interval":5.0,"seed":1,"timing":"by_the_clock"}}"#,
        r#"{"type":"RI","params":{"mean_interval":5.0,"seed":1}}"#,
    ];
    for inner in specs {
        for now in [f64::NAN, f64::INFINITY, 1e300, f64::MAX] {
            let (done, returned) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let spec =
                    format!(r#"{{"type":"LimitedHold","params":{{"inner":{inner},"hold":2.0}}}}"#);
                let mut s = contingency::from_spec(&serde_json::from_str(&spec).unwrap()).unwrap();
                let _ = s.step(0.0, Some(&ResponseEvent::new(0.0)));
                let _ = s.step(now, Some(&ResponseEvent::new(now)));
                let _ = s.step(now, None);
                done.send(()).unwrap();
            });
            returned
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap_or_else(|_| panic!("{inner} at {now} does not return"));
        }
    }
}
