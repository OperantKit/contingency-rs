//! Within-session probabilistic reversal through `spec::from_spec`.
//!
//! Each test checks one rule of the procedure: which choices count
//! towards the reversal, what a reversal swaps and when, how a trial
//! ends, and what the outcome meta reports. Probabilities of 1 and 0
//! make the outcome of a choice tell which side was the high one.
//!
//! # References
//!
//! Bari, A., Theobald, D. E., Caprioli, D., Mar, A. C., Aidoo-Micah, A.,
//! Dalley, J. W., & Robbins, T. W. (2010). Serotonin modulates
//! sensitivity to reward and negative feedback in a probabilistic
//! reversal learning task in rats. *Neuropsychopharmacology*, 35(6),
//! 1290-1301. <https://doi.org/10.1038/npp.2009.233>
//!
//! Dalton, G. L., Wang, N. Y., Phillips, A. G., & Floresco, S. B.
//! (2016). Multifaceted contributions by different regions of the
//! orbitofrontal and medial prefrontal cortex to probabilistic reversal
//! learning. *Journal of Neuroscience*, 36(6), 1996-2006.
//! <https://doi.org/10.1523/JNEUROSCI.3366-15.2016>

use serde_json::{json, Value};

use contingency::spec::from_spec;
use contingency::types::MetaValue;
use contingency::{ContingencyError, Outcome, ResponseEvent, Schedule};

fn build(params: Value) -> Result<Box<dyn Schedule>, ContingencyError> {
    from_spec(&json!({"type": "ProbabilisticReversal", "params": params}))
}

/// Certain outcomes, `choice_0` high first, criterion 3, ITI 5.
fn certain(extra: Value) -> Box<dyn Schedule> {
    let mut params = json!({
        "high_probability": 1.0, "low_probability": 0.0, "criterion": 3,
        "iti": 5.0, "initial_high": 0, "seed": 1,
    });
    for (key, value) in extra.as_object().unwrap() {
        params[key] = value.clone();
    }
    build(params.clone()).unwrap_or_else(|e| panic!("{params}: {e}"))
}

fn choose(s: &mut dyn Schedule, now: f64, side: u8) -> Outcome {
    s.step(now, Some(&ResponseEvent::on(format!("choice_{side}"), now)))
        .unwrap()
}

fn tick(s: &mut dyn Schedule, now: f64) -> Outcome {
    s.step(now, None).unwrap()
}

/// Choose `sides` on successive trials, 10 s apart from `start`.
fn run(s: &mut dyn Schedule, start: f64, sides: &[u8]) -> Vec<Outcome> {
    let at = |i: usize| start + 10.0 * i as f64;
    (0..sides.len())
        .map(|i| choose(s, at(i), sides[i]))
        .collect()
}

fn text<'a>(o: &'a Outcome, key: &str) -> &'a str {
    match o.meta.get(key) {
        Some(MetaValue::Str(s)) => s,
        other => panic!("meta[{key}] = {other:?}"),
    }
}

fn number(o: &Outcome, key: &str) -> f64 {
    match o.meta.get(key) {
        Some(MetaValue::Float(x)) => *x,
        other => panic!("meta[{key}] = {other:?}"),
    }
}

fn count(o: &Outcome, key: &str) -> i64 {
    match o.meta.get(key) {
        Some(MetaValue::Int(i)) => *i,
        other => panic!("meta[{key}] = {other:?}"),
    }
}

fn reversed(o: &Outcome) -> bool {
    match o.meta.get("reversed") {
        Some(MetaValue::Bool(b)) => *b,
        other => panic!("meta[reversed] = {other:?}"),
    }
}

#[test]
fn the_criterion_choice_is_the_last_one_under_the_old_contingency() {
    let mut s = certain(json!({}));
    let o = run(&mut *s, 0.0, &[0, 0, 0, 0, 1]);
    // The third choice in a row completes the criterion: it is still
    // reinforced as a choice of the high side, and the next trial is the
    // first one with the sides exchanged.
    assert!(o[0].reinforced && o[1].reinforced && o[2].reinforced);
    assert_eq!(
        o.iter().map(reversed).collect::<Vec<_>>(),
        [false, false, true, false, false]
    );
    assert_eq!(text(&o[2], "high_operandum"), "choice_0");
    assert_eq!(count(&o[1], "consecutive_high"), 2);
    assert_eq!(
        (count(&o[2], "reversals"), count(&o[2], "consecutive_high")),
        (1, 0)
    );
    assert_eq!(text(&o[3], "high_operandum"), "choice_1");
    assert!(!o[3].reinforced);
    assert!(o[4].reinforced);
}

#[test]
fn a_reversal_on_the_last_trial_is_counted_without_another_step() {
    let mut s = certain(json!({"criterion": 1}));
    let o = choose(&mut *s, 0.0, 0);
    assert!(reversed(&o));
    assert_eq!((count(&o, "reversals"), count(&o, "trial_index")), (1, 0));
}

#[test]
fn a_low_choice_starts_the_count_again() {
    let mut s = certain(json!({}));
    let o = run(&mut *s, 0.0, &[0, 0, 1, 0, 0, 0]);
    assert_eq!(count(&o[2], "consecutive_high"), 0);
    assert_eq!(
        o.iter().map(reversed).collect::<Vec<_>>(),
        [false, false, false, false, false, true]
    );
}

#[test]
fn choices_count_whether_or_not_they_are_reinforced() {
    // High is worth only .3: most of the choices that count are not
    // reinforced, and every eighth one still reverses.
    let mut s = build(json!({
        "high_probability": 0.3, "low_probability": 0.0, "criterion": 8,
        "iti": 0.0, "initial_high": 0, "seed": 4,
    }))
    .unwrap();
    let (mut side, mut unreinforced) = (0, 0);
    for i in 0..80 {
        let o = choose(&mut *s, f64::from(i), side);
        unreinforced += u32::from(!o.reinforced);
        assert_eq!(reversed(&o), i % 8 == 7, "trial {i}");
        if reversed(&o) {
            side = 1 - side;
        }
    }
    assert!(unreinforced > 40, "{unreinforced}");
}

#[test]
fn the_outcomes_follow_the_two_probabilities() {
    let mut s = build(json!({"iti": 0.0, "initial_high": 1, "max_reversals": 0, "seed": 2}))
        .expect("0.8 and 0.2 are the defaults");
    let n = 20_000;
    let mut wins = [0.0_f64; 2];
    for i in 0..n {
        let side = (i % 2) as u8;
        wins[usize::from(side)] +=
            f64::from(u8::from(choose(&mut *s, f64::from(i), side).reinforced));
    }
    let half = f64::from(n) / 2.0;
    assert!((wins[0] / half - 0.2).abs() < 0.02, "{wins:?}");
    assert!((wins[1] / half - 0.8).abs() < 0.02, "{wins:?}");
}

#[test]
fn reversals_stop_at_the_maximum() {
    let mut s = certain(json!({"criterion": 2, "max_reversals": 1}));
    let o = run(&mut *s, 0.0, &[0, 0, 1, 1, 1, 1]);
    assert_eq!(
        o.iter().map(reversed).collect::<Vec<_>>(),
        [false, true, false, false, false, false]
    );
    assert_eq!(count(&o[5], "reversals"), 1);
    assert_eq!(count(&o[5], "consecutive_high"), 4);
    assert!(o[5].reinforced);

    let mut none = certain(json!({"criterion": 1, "max_reversals": 0}));
    assert!(run(&mut *none, 0.0, &[0, 0, 0])
        .iter()
        .all(|o| o.reinforced && !reversed(o)));
}

#[test]
fn an_omission_ends_the_trial_and_by_default_leaves_the_count() {
    for (resets, want) in [(false, 2), (true, 0)] {
        let mut s = certain(json!({"choice_timeout": 10.0, "omission_resets_count": resets}));
        run(&mut *s, 0.0, &[0, 0]);
        // Trial 2 starts at 15 and is omitted at 25.
        let o = tick(&mut *s, 24.5);
        assert_eq!((text(&o, "phase"), count(&o, "omissions")), ("trial", 0));
        let o = tick(&mut *s, 25.0);
        assert!(!o.reinforced);
        assert_eq!(
            (text(&o, "phase"), text(&o, "trial_outcome")),
            ("iti", "omission")
        );
        assert_eq!(number(&o, "trial_ended"), 25.0);
        assert!(!o.meta.contains_key("choice"));
        assert_eq!(count(&o, "omissions"), 1);
        assert_eq!(count(&o, "consecutive_high"), want);
        // The next choice of the high side is the third one of the count
        // only if the omission left it.
        assert_eq!(reversed(&choose(&mut *s, 30.0, 0)), !resets);
    }
}

#[test]
fn a_response_at_the_end_of_the_choice_time_is_too_late() {
    let mut s = certain(json!({"choice_timeout": 10.0}));
    tick(&mut *s, 0.0);
    let o = choose(&mut *s, 10.0, 0);
    assert!(!o.reinforced);
    assert_eq!(text(&o, "trial_outcome"), "omission");
}

#[test]
fn without_a_choice_time_a_trial_waits() {
    let mut s = certain(json!({}));
    tick(&mut *s, 0.0);
    let o = tick(&mut *s, 1e6);
    assert_eq!((text(&o, "phase"), count(&o, "trial_index")), ("trial", 0));
    assert!(choose(&mut *s, 1e6, 0).reinforced);
}

#[test]
fn time_outs_add_to_the_iti() {
    let extra = json!({"choice_timeout": 10.0, "nonreinforcement_timeout": 2.5,
                       "omission_timeout": 4.0});
    // (response, end of the trial, start of the next one)
    for (side, ended, next) in [(Some(0), 1.0, 6.0), (Some(1), 1.0, 8.5), (None, 10.0, 19.0)] {
        let mut s = certain(extra.clone());
        tick(&mut *s, 0.0);
        if let Some(side) = side {
            choose(&mut *s, 1.0, side);
        }
        let o = tick(&mut *s, next - 0.5);
        assert_eq!(
            (text(&o, "phase"), number(&o, "trial_ended")),
            ("iti", ended)
        );
        let o = tick(&mut *s, next);
        assert_eq!((text(&o, "phase"), count(&o, "trial_index")), ("trial", 1));
        assert_eq!(number(&o, "trial_started"), next);
    }
}

#[test]
fn responses_in_the_iti_or_elsewhere_have_no_effect() {
    let mut s = certain(json!({}));
    for operandum in ["main", "choice_2", "choice_00"] {
        let o = s
            .step(0.0, Some(&ResponseEvent::on(operandum, 0.0)))
            .unwrap();
        assert!(!o.reinforced);
        assert_eq!((text(&o, "phase"), count(&o, "trial_index")), ("trial", 0));
    }
    assert!(choose(&mut *s, 1.0, 0).reinforced);
    // During the ITI the meta goes on describing the trial that ended.
    let o = choose(&mut *s, 2.0, 0);
    assert!(!o.reinforced);
    assert_eq!(count(&o, "consecutive_high"), 1);
    assert_eq!(
        (text(&o, "choice"), text(&o, "trial_outcome")),
        ("choice_0", "high")
    );
    // At the end of the ITI the next trial is on.
    assert!(choose(&mut *s, 6.0, 0).reinforced);
}

#[test]
fn trial_times_do_not_depend_on_when_steps_fall() {
    let mut s = certain(json!({"choice_timeout": 10.0}));
    tick(&mut *s, 0.0);
    // Omitted trials at 0, 15, 30; one late step passes the first two.
    let o = tick(&mut *s, 32.0);
    assert_eq!(
        (count(&o, "trial_index"), number(&o, "trial_started")),
        (2, 30.0)
    );
    assert_eq!(count(&o, "omissions"), 2);
}

#[test]
fn a_step_over_too_many_trials_is_an_error() {
    let mut s = certain(json!({"choice_timeout": 10.0}));
    tick(&mut *s, 0.0);
    assert!(matches!(
        s.step(1e12, None),
        Err(ContingencyError::State(_))
    ));
}

#[test]
fn the_first_high_side_is_drawn_and_reset_repeats_it() {
    let mut first = [0; 2];
    for seed in 0..200 {
        let mut s = build(json!({"iti": 1.0, "seed": seed})).unwrap();
        let trials = |s: &mut dyn Schedule| {
            (0..40)
                .map(|i| choose(s, 10.0 * f64::from(i), (i % 3 == 0) as u8))
                .collect::<Vec<_>>()
        };
        let before = trials(&mut *s);
        first[usize::from(text(&before[0], "high_operandum") == "choice_1")] += 1;
        s.reset();
        assert_eq!(trials(&mut *s), before);
    }
    assert!(first.iter().all(|&n| n > 70), "{first:?}");
}

#[test]
fn eight_consecutive_choices_are_the_default_criterion() {
    let mut s = build(json!({"iti": 0.0, "initial_high": 0, "seed": 1})).unwrap();
    for i in 0..8 {
        assert_eq!(reversed(&choose(&mut *s, f64::from(i), 0)), i == 7);
    }
}

#[test]
fn with_no_iti_two_choices_at_one_time_are_two_trials() {
    let mut s = certain(json!({"iti": 0.0}));
    let (a, b) = (choose(&mut *s, 1.0, 0), choose(&mut *s, 1.0, 0));
    assert_eq!((count(&a, "trial_index"), count(&b, "trial_index")), (0, 1));
    assert_eq!(count(&b, "consecutive_high"), 2);
}

#[test]
fn a_reinforcer_of_another_component_gives_up_the_trial() {
    let compound = || {
        from_spec(&json!({"type": "Alternative", "params": {
            "first": {"type": "FR", "params": {"n": 2}},
            "second": {"type": "ProbabilisticReversal", "params": {
                "high_probability": 1.0, "low_probability": 0.0, "initial_high": 0,
                "iti": 5.0, "choice_timeout": 10.0, "seed": 1}}}}))
        .unwrap()
    };
    // The FR 2 pays at t = 9, so the trial of t = 0 is given up and the
    // next one lasts from 9 to 19.
    for (at, want) in [(18.9, true), (19.0, false)] {
        let mut s = compound();
        tick(&mut *s, 0.0);
        s.step(8.0, Some(&ResponseEvent::on("main", 8.0))).unwrap();
        assert!(
            s.step(9.0, Some(&ResponseEvent::on("main", 9.0)))
                .unwrap()
                .reinforced
        );
        assert_eq!(choose(&mut *s, at, 0).reinforced, want, "t = {at}");
    }
}

#[test]
fn restart_shifts_an_iti_and_replaces_a_trial() {
    // During the ITI the remaining time runs on, on the new clock.
    let mut s = certain(json!({}));
    choose(&mut *s, 10.0, 0);
    tick(&mut *s, 12.0);
    s.restart(0.0, false);
    assert_eq!(text(&tick(&mut *s, 2.5), "phase"), "iti");
    let o = tick(&mut *s, 3.0);
    assert_eq!(
        (text(&o, "phase"), number(&o, "trial_started")),
        ("trial", 3.0)
    );
    // During a trial the next one starts; the count is kept and nothing
    // is counted as an omission.
    s.restart(4.0, false);
    let o = tick(&mut *s, 4.0);
    assert_eq!(
        (count(&o, "trial_index"), number(&o, "trial_started")),
        (2, 4.0)
    );
    assert_eq!(
        (count(&o, "consecutive_high"), count(&o, "omissions")),
        (1, 0)
    );
}

#[test]
fn trials_go_on_inside_a_compound() {
    let reversal = json!({"type": "ProbabilisticReversal", "params": {
        "criterion": 2, "iti": 3.0, "choice_timeout": 4.0, "seed": 3}});
    let mut alone = from_spec(&reversal).unwrap();
    let mut compound = from_spec(&json!({"type": "Alternative", "params": {
        "first": reversal, "second": {"type": "FR", "params": {"n": 1_000_000}}}}))
    .unwrap();
    for t in 0..2000 {
        let (now, side) = (f64::from(t), u8::from(t % 7 < 3));
        assert_eq!(
            choose(&mut *compound, now, side).reinforced,
            choose(&mut *alone, now, side).reinforced,
            "t = {t}"
        );
    }
}

#[test]
fn rejects_bad_parameters() {
    let good = json!({"iti": 1e308, "seed": 1});
    build(good.clone()).unwrap();
    for (key, value) in [
        ("high_probability", json!(1.1)),
        ("high_probability", json!(0.2)),
        ("low_probability", json!(-0.1)),
        ("low_probability", json!(0.9)),
        ("criterion", json!(0)),
        ("criterion", json!(1.5)),
        ("max_reversals", json!(-1)),
        ("iti", json!(-1.0)),
        ("iti", json!(null)),
        ("choice_timeout", json!(0.0)),
        ("choice_timeout", json!(1e-9)),
        ("omission_timeout", json!(f64::MAX)),
        ("nonreinforcement_timeout", json!(f64::MAX)),
        ("nonreinforcement_timeout", json!(-1.0)),
        ("omission_timeout", json!(-1.0)),
        ("omission_resets_count", json!("no")),
        ("initial_high", json!(2)),
        ("seed", json!("x")),
    ] {
        let mut params = good.clone();
        params[key] = value;
        assert!(
            matches!(build(params.clone()), Err(ContingencyError::Config(_))),
            "{params}"
        );
    }
}
