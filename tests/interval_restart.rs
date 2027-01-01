//! Interval schedules inside other compounds are timed from the
//! reinforcer.
//!
//! `Alternative` and `Conjunctive` start the next cycle of their
//! components at the reinforcer with `Schedule::restart`, and
//! `SecondOrder` does so for its unit at a unit completion. These tests
//! check that FI, VI and RI (with or without a limited hold) are timed
//! from there when a compound stands in between.

use contingency::prelude::IndexMap;
use contingency::schedules::{
    Alternative, Chained, ChangeoverPunish, Concurrent, Conjunctive, Interpolate, LimitedHold,
    Mixed, Multiple, Overlay, ResponseCost, SecondOrder, Tandem, Timeout, EXT, FI, FR, RI, VI,
};
use contingency::{ArmableSchedule, Outcome, ResponseEvent, Schedule};

type Boxed = Box<dyn Schedule>;
type Wrap = fn(Boxed) -> Boxed;
type Make = fn() -> Boxed;

const OP: &str = "a";

fn respond(s: &mut dyn Schedule, now: f64) -> Outcome {
    s.step(now, Some(&ResponseEvent::on(OP, now))).unwrap()
}

fn fi(interval: f64) -> Boxed {
    Box::new(FI::new(interval).unwrap())
}

fn fr(ratio: u64) -> Boxed {
    Box::new(FR::new(ratio as _).unwrap())
}

fn vi() -> Boxed {
    Box::new(VI::new(2.0, 4, Some(3)).unwrap())
}

fn ri() -> Boxed {
    Box::new(RI::new(2.0, Some(3)).unwrap())
}

fn held_vi() -> Boxed {
    Box::new(LimitedHold::new(VI::new(2.0, 4, Some(3)).unwrap(), 0.6).unwrap())
}

fn ext() -> Boxed {
    Box::new(EXT::new())
}

fn alt(first: Boxed, second: Boxed) -> Boxed {
    Box::new(Alternative::new(first, second))
}

fn conc(entries: Vec<(&str, Boxed)>) -> Concurrent {
    let map: IndexMap<String, Boxed> = entries
        .into_iter()
        .map(|(k, s)| (k.to_string(), s))
        .collect();
    Concurrent::new(map, 0.0, 0).unwrap()
}

fn conc_punished(target: Boxed) -> Boxed {
    let mut map: IndexMap<String, Boxed> = IndexMap::default();
    map.insert(OP.to_string(), ext());
    map.insert("b".to_string(), ext());
    let mut punish: IndexMap<String, Boxed> = IndexMap::default();
    punish.insert(OP.to_string(), target);
    Box::new(Concurrent::with_extensions(map, 0.0, 0, None, Some(punish)).unwrap())
}

/// Compounds that reinforce exactly when the schedule they are given
/// does, as long as they stay in their first component.
fn transparent() -> Vec<(&'static str, Wrap)> {
    vec![
        ("ResponseCost", |s| {
            Box::new(ResponseCost::new(s, 1.0, "token".to_string(), None).unwrap())
        }),
        // Shorter than the response grid, so no response falls into it.
        ("Timeout", |s| {
            Box::new(Timeout::new(s, 0.1, false).unwrap())
        }),
        ("Overlay base", |s| {
            Box::new(Overlay::new(s, ext()).unwrap())
        }),
        ("Overlay punisher", |s| {
            Box::new(Overlay::new(ext(), s).unwrap())
        }),
        ("Interpolate base", |s| {
            Box::new(Interpolate::new(s, ext(), 1e6, 1.0, None).unwrap())
        }),
        ("Interpolate probe", |s| {
            Box::new(Interpolate::new(ext(), s, 1e6, 1e5, Some(0.0)).unwrap())
        }),
        ("Concurrent", |s| {
            Box::new(conc(vec![(OP, s), ("b", ext())]))
        }),
        ("Concurrent second", |s| {
            Box::new(conc(vec![("b", ext()), (OP, s)]))
        }),
        ("Concurrent punish", conc_punished),
        ("Multiple", |s| {
            Box::new(Multiple::new(vec![s, ext()], None).unwrap())
        }),
        ("Mixed", |s| Box::new(Mixed::new(vec![s, ext()]).unwrap())),
        ("SecondOrder unit", |s| Box::new(SecondOrder::new(fr(1), s))),
        ("SecondOrder overall", |s| {
            Box::new(SecondOrder::new(s, fr(1)))
        }),
        ("Alternative", |s| alt(fr(1_000_000), s)),
        ("Conjunctive", |s| {
            Box::new(Conjunctive::new(fr(1), s).unwrap())
        }),
    ]
}

fn interval_schedules() -> Vec<(&'static str, Make)> {
    vec![
        ("FI", || fi(2.0)),
        ("VI", vi),
        ("RI", ri),
        ("LimitedHold", held_vi),
    ]
}

/// The response times, 0.25 apart, that `s` reinforces.
fn reinforced_at(s: &mut dyn Schedule, n: u32) -> Vec<f64> {
    (1..=n)
        .map(|i| f64::from(i) * 0.25)
        .filter(|&t| respond(s, t).reinforced)
        .collect()
}

#[test]
fn second_order_unit_is_timed_from_its_completion() {
    let mut s = SecondOrder::new(fr(1), fi(2.0));
    for (t, want) in [
        (2.0, true),
        (2.25, false),
        (2.5, false),
        (2.75, false),
        (4.0, true),
        (5.75, false),
        (6.0, true),
    ] {
        assert_eq!(respond(&mut s, t).reinforced, want, "at {t}");
    }
    assert_eq!(s.unit_completions(), 3);
}

#[test]
fn second_order_unit_without_a_reinforcer_is_timed_from_its_completion() {
    // FR 3 (FI 2): the first two completions deliver nothing.
    let mut s = SecondOrder::new(fr(3), fi(2.0));
    assert_eq!(reinforced_at(&mut s, 60), vec![6.0, 12.0]);
}

#[test]
fn second_order_with_fr1_overall_is_its_unit() {
    for (name, make) in interval_schedules() {
        let mut s = SecondOrder::new(fr(1), make());
        let want = reinforced_at(make().as_mut(), 400);
        assert_eq!(reinforced_at(&mut s, 400), want, "{name}");
    }
}

#[test]
fn second_order_unit_that_is_a_compound_is_timed_from_its_completion() {
    for (name, wrap) in transparent() {
        let mut s = SecondOrder::new(fr(1), wrap(fi(2.0)));
        let want: Vec<f64> = (1..=10).map(|i| f64::from(i) * 2.0).collect();
        assert_eq!(reinforced_at(&mut s, 80), want, "{name}");
    }
}

#[test]
fn second_order_unit_compound_starts_from_its_first_component() {
    // FR 1 (tandem FI 2 FR 1): the unit's clock runs from its
    // completion, not from the first step after it.
    let unit = Tandem::new(vec![fi(2.0), fr(1)]).unwrap();
    let mut s = SecondOrder::new(fr(1), Box::new(unit));
    assert_eq!(reinforced_at(&mut s, 30), vec![2.25, 4.5, 6.75]);
}

#[test]
fn out_of_reach_alternative_leaves_the_compound_as_it_is() {
    for (wrapper, wrap) in transparent() {
        for (name, make) in interval_schedules() {
            let want = reinforced_at(make().as_mut(), 400);
            assert!(want.len() > 5);
            let mut s = alt(fr(1_000_000), wrap(make()));
            assert_eq!(
                reinforced_at(s.as_mut(), 400),
                want,
                "{wrapper} of {name}, second"
            );
            let mut s = alt(wrap(make()), fr(1_000_000));
            assert_eq!(
                reinforced_at(s.as_mut(), 400),
                want,
                "{wrapper} of {name}, first"
            );
            let mut s = Conjunctive::new(fr(1), wrap(make())).unwrap();
            assert_eq!(
                reinforced_at(&mut s, 400),
                want,
                "{wrapper} of {name}, conjunctive"
            );
        }
    }
}

#[test]
fn nested_compounds_pass_the_reinforcer_on() {
    for (outer_name, outer) in transparent() {
        for (inner_name, inner) in transparent() {
            // Unit completions carry an operandum Concurrent does not know.
            if outer_name == "SecondOrder overall" && inner_name.starts_with("Concurrent") {
                continue;
            }
            for (name, make) in interval_schedules() {
                let want = reinforced_at(make().as_mut(), 200);
                let mut s = alt(fr(1_000_000), outer(inner(make())));
                assert_eq!(
                    reinforced_at(s.as_mut(), 200),
                    want,
                    "{outer_name} of {inner_name} of {name}"
                );
            }
        }
    }
}

#[test]
fn losing_compound_is_timed_from_the_reinforcer() {
    // FR 2 wins at 2.5, so the FI 4 is due at 6.5.
    for (name, wrap) in transparent() {
        let mut s = alt(wrap(fi(4.0)), fr(2));
        assert!(!respond(s.as_mut(), 1.0).reinforced, "{name}");
        assert!(respond(s.as_mut(), 2.5).reinforced, "{name}");
        assert!(!respond(s.as_mut(), 6.0).reinforced, "{name}");
        let o = respond(s.as_mut(), 6.5);
        assert!(o.reinforced, "{name}");
        assert_eq!(
            o.meta.get("alternative_winner"),
            Some(&contingency::types::MetaValue::Str("first".into())),
            "{name}"
        );
    }
}

#[test]
fn sequence_families_run_their_first_component_from_the_reinforcer() {
    // FI 2 then one response: reinforced 2.25 after every reinforcer.
    let chains: Vec<(&str, Boxed)> = vec![
        (
            "Chained",
            Box::new(Chained::new(vec![fi(2.0), fr(1)], None).unwrap()),
        ),
        (
            "Tandem",
            Box::new(Tandem::new(vec![fi(2.0), fr(1)]).unwrap()),
        ),
    ];
    for (name, chain) in chains {
        let mut s = alt(fr(1_000_000), chain);
        assert_eq!(
            reinforced_at(s.as_mut(), 40),
            vec![2.25, 4.5, 6.75, 9.0],
            "{name}"
        );
    }
}

#[test]
fn sequence_families_run_a_later_component_from_its_entry() {
    // FR 1 at 0.25, then FI 2 from that completion to 2.25 (Ferster &
    // Skinner, 1957, ch. 2, def. H: "timed from the completion").
    let chains: Vec<(&str, Boxed)> = vec![
        (
            "Chained",
            Box::new(Chained::new(vec![fr(1), fi(2.0)], None).unwrap()),
        ),
        (
            "Tandem",
            Box::new(Tandem::new(vec![fr(1), fi(2.0)]).unwrap()),
        ),
    ];
    for (name, chain) in chains {
        let mut s = alt(fr(1_000_000), chain);
        assert_eq!(
            reinforced_at(s.as_mut(), 40),
            vec![2.25, 4.5, 6.75, 9.0],
            "{name}"
        );
    }
}

#[test]
fn a_losing_sequence_goes_back_to_its_first_component() {
    // The chain is in its FI 2 link when FR 3 wins at 1.0; it then
    // needs a response (2.0) and 2 time units from that completion.
    let chain = Chained::new(vec![fr(1), fi(2.0)], None).unwrap();
    let mut s = alt(Box::new(chain), fr(3));
    assert!(!respond(s.as_mut(), 0.25).reinforced);
    assert!(!respond(s.as_mut(), 0.5).reinforced);
    assert!(respond(s.as_mut(), 1.0).reinforced);
    assert!(!respond(s.as_mut(), 2.0).reinforced);
    s.step(2.1, None).unwrap(); // a tick after the completion changes nothing
    assert!(!respond(s.as_mut(), 3.9).reinforced);
    // FR 3 completes here too, and the chain is listed first.
    let o = respond(s.as_mut(), 4.0);
    assert_eq!(
        o.meta.get("alternative_winner"),
        Some(&contingency::types::MetaValue::Str("first".into()))
    );
}

/// The intervals a fresh copy of `s` takes, in order.
fn series<S: ArmableSchedule>(mut s: S, n: usize) -> Vec<f64> {
    let mut out = vec![s.arm_time()];
    while out.len() < n {
        s.withdraw_and_rearm(0.0);
        out.push(s.arm_time());
    }
    out
}

#[test]
fn every_component_of_a_chain_takes_its_series_one_by_one() {
    // A component that has not run since it drew an interval keeps it;
    // drawing another would use every second interval of the series.
    const GRID: f64 = 0.01;
    let first = || VI::new(2.0, 4, Some(3)).unwrap();
    let second = || RI::new(1.0, Some(8)).unwrap();
    let n = 12;
    let mut chain = Chained::new(vec![Box::new(first()), Box::new(second())], None).unwrap();
    let (mut a, mut b) = (Vec::new(), Vec::new());
    let mut start = 0.0;
    let mut i = 0u32;
    while b.len() < n {
        i += 1;
        let t = f64::from(i) * GRID;
        let o = respond(&mut chain, t);
        if o.meta.contains_key("chain_transition") {
            a.push(t - start);
            start = t; // the link's clock starts at the transition
        } else if o.reinforced {
            b.push(t - start);
            start = t;
            chain.restart(t, true);
        }
    }
    for (got, want) in [(a, series(first(), n)), (b, series(second(), n))] {
        for (g, w) in got.iter().zip(&want) {
            assert!(
                (g - w).abs() <= GRID + 1e-9 || (*w < GRID && *g <= GRID + 1e-9),
                "got {got:?}, want {want:?}"
            );
        }
    }
}

#[test]
fn only_the_component_that_reinforced_keeps_its_interval() {
    // Overlay(VI, VI) and conc VI VI: after a reinforcer the other
    // component is re-timed with the next interval of its series.
    let want = series(VI::new(2.0, 4, Some(3)).unwrap(), 2);
    let slow = || VI::new(200.0, 4, Some(9)).unwrap();
    let slow_series = series(slow(), 2);
    let win = want[0];

    let overlay: Boxed = Box::new(Overlay::new(vi(), Box::new(slow())).unwrap());
    let concurrent: Boxed = Box::new(conc(vec![(OP, vi()), ("b", Box::new(slow()))]));
    for (name, mut s, op) in [("Overlay", overlay, OP), ("Concurrent", concurrent, "b")] {
        assert!(respond(s.as_mut(), win).reinforced, "{name}");
        s.restart(win, true);
        let due = win + slow_series[1];
        for (t, hit) in [(due - 0.01, false), (due, true)] {
            let o = s.step(t, Some(&ResponseEvent::on(op, t))).unwrap();
            let slow_hit = match name {
                "Overlay" => {
                    o.meta.get("punisher_fired") == Some(&contingency::types::MetaValue::Bool(true))
                }
                _ => o.reinforced,
            };
            assert_eq!(slow_hit, hit, "{name} at {t}");
        }
    }
}

#[test]
fn changeover_punisher_is_timed_from_the_reinforcer() {
    let make = |all: bool| -> Boxed {
        let punish = if all {
            ChangeoverPunish::All(fi(4.0))
        } else {
            let mut map: IndexMap<(String, String), Boxed> = IndexMap::default();
            map.insert((OP.to_string(), "b".to_string()), fi(4.0));
            ChangeoverPunish::Directional(map)
        };
        let c = conc(vec![(OP, ext()), ("b", ext())])
            .with_changeover_punishment(punish)
            .unwrap();
        Box::new(c)
    };
    for all in [true, false] {
        for (t, hit) in [(6.4, false), (6.5, true)] {
            let mut s = alt(make(all), fr(2));
            respond(s.as_mut(), 1.0);
            assert!(respond(s.as_mut(), 2.5).reinforced);
            respond(s.as_mut(), 3.0);
            // A changeover, and the second response after FR 2 paid off.
            let o = s.step(t, Some(&ResponseEvent::on("b", t))).unwrap();
            let punished = o.reinforcer.map(|r| r.label) == Some("SR-".to_string());
            assert_eq!(punished, hit, "all={all} at {t}");
        }
    }
}

#[test]
fn a_reinforcer_held_by_cod_draws_one_interval() {
    // The limited hold itself is probed, so its next interval is not
    // drawn yet at the restart. Inside Alternative it has no probe:
    // Concurrent holds the reinforcer and the next interval has already
    // been drawn.
    let held = || Box::new(LimitedHold::new(VI::new(2.0, 4, Some(3)).unwrap(), 50.0).unwrap());
    let intervals = series(VI::new(2.0, 4, Some(3)).unwrap(), 3);
    for (name, component) in [
        ("limited hold", held() as Boxed),
        ("nested in Alternative", alt(held(), ext())),
    ] {
        let probe = component.probe_response(0.0, &ResponseEvent::on(OP, 0.0));
        assert_eq!(probe.is_some(), name == "limited hold");
        let map: IndexMap<String, Boxed> =
            vec![(OP.to_string(), component), ("b".to_string(), ext())]
                .into_iter()
                .collect();
        let mut c = Concurrent::new(map, 5.0, 0).unwrap();
        c.step(0.01, Some(&ResponseEvent::on("b", 0.01))).unwrap();
        let t = intervals[0] + 0.1;
        let o = respond(&mut c, t);
        assert!(!o.reinforced, "{name}");
        assert!(o.meta.contains_key("cod_suppressed"), "{name}");
        c.restart(t, false);
        let due = t + intervals[1];
        assert!(!respond(&mut c, due - 0.01).reinforced, "{name}");
        assert!(respond(&mut c, due).reinforced, "{name}");
    }
}

#[test]
fn restart_takes_a_new_time_origin() {
    // Enclosing sequences set a component's clock back to 0.
    for (name, make) in interval_schedules() {
        for (wrapper, wrap) in transparent() {
            for (clock, label) in [(0.0, "from 0"), (1000.0, "from 1000")] {
                let mut s = wrap(make());
                let mut alone = make();
                let (mut k, mut first) = (0, 0.0);
                while first == 0.0 {
                    k += 1;
                    let t = f64::from(k) * 0.25;
                    alone.step(t, Some(&ResponseEvent::on(OP, t))).unwrap();
                    if respond(s.as_mut(), t).reinforced {
                        first = t;
                    }
                }
                s.restart(clock, true);
                for i in 1..=100 {
                    let dt = f64::from(i) * 0.25;
                    let want = respond(alone.as_mut(), first + dt).reinforced;
                    let got = respond(s.as_mut(), clock + dt).reinforced;
                    assert_eq!(got, want, "{wrapper} of {name} {label}, +{dt}");
                    if got {
                        break;
                    }
                }
            }
        }
    }
}

#[test]
fn compounds_nested_in_a_chain_are_timed_from_the_reinforcer() {
    for (name, wrap) in transparent() {
        let chain = Chained::new(vec![wrap(fi(2.0)), fr(1)], None).unwrap();
        let mut s = alt(fr(1_000_000), Box::new(chain));
        assert_eq!(
            reinforced_at(s.as_mut(), 40),
            vec![2.25, 4.5, 6.75, 9.0],
            "{name}"
        );
        let chain = Chained::new(vec![fr(1), wrap(fi(2.0))], None).unwrap();
        let mut s = alt(fr(1_000_000), Box::new(chain));
        assert_eq!(
            reinforced_at(s.as_mut(), 40),
            vec![2.25, 4.5, 6.75, 9.0],
            "{name}"
        );
    }
}

#[test]
fn reset_still_returns_to_time_zero() {
    for (name, wrap) in transparent() {
        let mut s = alt(fr(1_000_000), wrap(vi()));
        let want = reinforced_at(s.as_mut(), 100);
        s.reset();
        assert_eq!(reinforced_at(s.as_mut(), 100), want, "{name}");
    }
}

fn held(hold: f64) -> Boxed {
    Box::new(LimitedHold::new(VI::new(2.0, 4, Some(3)).unwrap(), hold).unwrap())
}

#[test]
fn losing_compound_takes_the_next_interval_of_the_series() {
    // FR 3 wins at 0.2, before any interval below is due.
    let vi_series = series(VI::new(2.0, 4, Some(3)).unwrap(), 2);
    let ri_series = series(RI::new(2.0, Some(3)).unwrap(), 2);
    let cases: [(&str, Make, f64); 3] = [
        ("VI", vi, vi_series[1]),
        ("RI", ri, ri_series[1]),
        ("LimitedHold", || held(50.0), vi_series[1]),
    ];
    for (wrapper, wrap) in transparent() {
        for (name, make, next) in cases {
            for (winner, mut s) in [
                ("first", alt(wrap(make()), fr(3))),
                ("second", alt(fr(3), wrap(make()))),
            ] {
                let what = format!("{wrapper} of {name}, {winner}");
                assert!(!respond(s.as_mut(), 0.05).reinforced, "{what}");
                assert!(!respond(s.as_mut(), 0.1).reinforced, "{what}");
                assert!(respond(s.as_mut(), 0.2).reinforced, "{what}");
                assert!(!respond(s.as_mut(), 0.2 + next - 0.01).reinforced, "{what}");
                let o = respond(s.as_mut(), 0.2 + next);
                assert_eq!(
                    o.meta.get("alternative_winner"),
                    Some(&contingency::types::MetaValue::Str(winner.into())),
                    "{what}"
                );
            }
        }
    }
}

#[test]
fn losing_compound_does_not_skip_or_repeat_an_interval() {
    // Three losses in a row: the fourth interval is the one in force.
    let want = series(VI::new(40.0, 4, Some(3)).unwrap(), 4);
    for (name, wrap) in transparent() {
        let mut s = wrap(Box::new(VI::new(40.0, 4, Some(3)).unwrap()));
        for i in 1..=3 {
            let t = f64::from(i) * 0.01;
            assert!(!respond(s.as_mut(), t).reinforced, "{name}");
            s.restart(t, false);
        }
        let due = 0.03 + want[3];
        assert!(!respond(s.as_mut(), due - 0.001).reinforced, "{name}");
        assert!(respond(s.as_mut(), due).reinforced, "{name}");
    }
}

#[test]
fn a_component_that_was_not_stepped_keeps_its_interval() {
    // The second link never runs, so its first interval is still ahead
    // however often the chain loses, and after a reset.
    let want = series(VI::new(40.0, 4, Some(3)).unwrap(), 1)[0];
    let link = || Box::new(VI::new(40.0, 4, Some(3)).unwrap());
    let chains: Vec<(&str, Boxed)> = vec![
        (
            "Chained",
            Box::new(Chained::new(vec![fr(2), link()], None).unwrap()),
        ),
        (
            "Tandem",
            Box::new(Tandem::new(vec![fr(2), link()]).unwrap()),
        ),
    ];
    for (name, mut s) in chains {
        for again in [false, true] {
            for i in 1..=3 {
                let t = f64::from(i);
                respond(s.as_mut(), t);
                s.restart(t, false);
            }
            respond(s.as_mut(), 4.0);
            respond(s.as_mut(), 5.0); // enters the second link; its clock starts here
            assert!(!respond(s.as_mut(), 5.0 + want - 0.01).reinforced, "{name}");
            assert!(respond(s.as_mut(), 5.0 + want).reinforced, "{name}");
            s.reset();
            if again {
                break;
            }
        }
    }
    let mut s = Interpolate::new(ext(), link(), 1e6, 1e5, Some(1000.0)).unwrap();
    for i in 1..=3 {
        let t = f64::from(i);
        respond(&mut s, t);
        s.restart(t, false);
    }
    // Re-anchored at 4.0: the probe runs from 1004.0, its VI from 3.0.
    respond(&mut s, 4.0);
    assert!(respond(&mut s, 1004.0).reinforced);
    assert!(!respond(&mut s, 1004.0 + series(*link(), 2)[1] - 0.01).reinforced);
    assert!(respond(&mut s, 1004.0 + series(*link(), 2)[1]).reinforced);
}

#[test]
fn a_reset_component_keeps_its_first_interval() {
    let want = series(VI::new(40.0, 4, Some(3)).unwrap(), 1)[0];
    for (name, wrap) in transparent() {
        let mut s = wrap(Box::new(VI::new(40.0, 4, Some(3)).unwrap()));
        respond(s.as_mut(), 1.0);
        s.reset();
        s.restart(5.0, true);
        assert!(!respond(s.as_mut(), 5.0 + want - 0.01).reinforced, "{name}");
        assert!(respond(s.as_mut(), 5.0 + want).reinforced, "{name}");
    }
}

#[test]
fn a_reinforcer_the_enclosing_compound_withholds_draws_one_interval() {
    // Conj(VI, FR 2): the VI comes due on the first response, where FR 2
    // does not, and FR 3 of the enclosing Alternative wins.
    let want = series(VI::new(2.0, 4, Some(3)).unwrap(), 2);
    for swapped in [false, true] {
        let pair = (vi(), fr(2));
        let conj = if swapped {
            Conjunctive::new(pair.1, pair.0)
        } else {
            Conjunctive::new(pair.0, pair.1)
        };
        let mut s = alt(Box::new(conj.unwrap()), fr(3));
        let t = want[0] + 0.1;
        assert!(!respond(s.as_mut(), t * 0.1).reinforced);
        assert!(!respond(s.as_mut(), t * 0.2).reinforced);
        assert!(respond(s.as_mut(), t).reinforced);
        assert!(!respond(s.as_mut(), t + 0.001).reinforced);
        let o = respond(s.as_mut(), t + want[1]);
        assert_eq!(
            o.meta.get("alternative_winner"),
            Some(&contingency::types::MetaValue::Str("first".into()))
        );
    }
}

#[test]
fn an_inner_schedule_not_stepped_since_its_reinforcer_draws_one_interval() {
    let want = series(VI::new(2.0, 4, Some(3)).unwrap(), 2);
    let compounds: Vec<(&str, Boxed)> = vec![
        (
            "Timeout",
            Box::new(Timeout::new(vi(), 10.0, false).unwrap()),
        ),
        (
            "ResponseCost",
            Box::new(ResponseCost::new(vi(), 1.0, "token".to_string(), Some(1.0)).unwrap()),
        ),
    ];
    for (name, mut s) in compounds {
        let t = want[0] + 0.1;
        assert!(respond(s.as_mut(), t).reinforced, "{name}");
        if name == "Timeout" {
            // The timeout drops this response, so the inner VI is not
            // stepped. ResponseCost passes every response on, so it is
            // restarted straight after its reinforcer instead.
            assert!(!respond(s.as_mut(), t + 0.05).reinforced, "{name}");
        }
        s.restart(t + 0.05, false);
        assert_eq!(s.state().get("in_timeout").cloned(), in_timeout(name));
        if name == "ResponseCost" {
            // The balance is the initial one again.
            assert_eq!(
                s.state().get("balance"),
                Some(&contingency::types::MetaValue::Float(1.0))
            );
        }
        assert!(respond(s.as_mut(), t + 0.05 + want[1]).reinforced, "{name}");
    }
}

fn in_timeout(name: &str) -> Option<contingency::types::MetaValue> {
    (name == "Timeout").then_some(contingency::types::MetaValue::Bool(false))
}

#[test]
fn restart_returns_compounds_to_their_initial_state() {
    use contingency::types::MetaValue;

    let mut s = SecondOrder::new(fr(5), fr(1));
    respond(&mut s, 1.0);
    s.restart(1.0, false);
    assert_eq!(s.unit_completions(), 0);

    let mut t = Tandem::new(vec![fr(1), fr(1)]).unwrap();
    respond(&mut t, 1.0);
    assert_eq!(t.active_index(), 1);
    t.restart(1.0, false);
    assert_eq!(t.active_index(), 0);

    // The probe window is measured from the first step after a restart.
    let mut i = Interpolate::new(ext(), ext(), 10.0, 1.0, Some(5.0)).unwrap();
    i.step(0.0, None).unwrap();
    i.restart(3.0, false);
    i.step(4.0, None).unwrap();
    for (t, want) in [(8.5, false), (9.5, true)] {
        let o = i.step(t, None).unwrap();
        assert_eq!(o.meta.get("in_probe"), Some(&MetaValue::Bool(want)));
    }

    // FRCO 2: one response on "b" before the restart does not count.
    let two = || -> IndexMap<String, Boxed> {
        vec![(OP.to_string(), fr(1)), ("b".to_string(), fr(1))]
            .into_iter()
            .collect()
    };
    let at = |op: &str, t: f64| ResponseEvent::on(op, t);
    let mut c = Concurrent::new(two(), 1.0, 2).unwrap();
    c.step(0.0, Some(&at(OP, 0.0))).unwrap();
    c.step(0.1, Some(&at("b", 0.1))).unwrap();
    c.restart(0.1, false);
    c.step(0.2, Some(&at(OP, 0.2))).unwrap();
    let o = c.step(0.3, Some(&at("b", 0.3))).unwrap();
    assert!(!o.reinforced && !o.meta.contains_key("cod_suppressed"));
    let o = c.step(0.4, Some(&at("b", 0.4))).unwrap();
    assert!(o.meta.contains_key("cod_suppressed"));
}

#[test]
fn a_component_that_ran_once_takes_one_interval_over_two_restarts() {
    let want = series(VI::new(40.0, 4, Some(3)).unwrap(), 2)[1];
    let link = || Box::new(VI::new(40.0, 4, Some(3)).unwrap());

    // The second link starts, the chain loses, and loses again before
    // the link has run a second time.
    let mut s = Chained::new(vec![fr(1), link()], None).unwrap();
    respond(&mut s, 1.0);
    respond(&mut s, 2.0);
    s.restart(2.0, false);
    s.restart(3.0, false);
    respond(&mut s, 4.0); // enters the second link; its clock starts here
    assert!(!respond(&mut s, 4.0 + want - 0.01).reinforced);
    assert!(respond(&mut s, 4.0 + want).reinforced);

    // The same for a probe that is not stepped in between.
    let mut s = Interpolate::new(ext(), link(), 1e6, 1e5, Some(0.0)).unwrap();
    respond(&mut s, 1.0);
    s.restart(2.0, false);
    s.restart(3.0, false);
    assert!(!respond(&mut s, 3.0 + want - 0.01).reinforced);
    assert!(respond(&mut s, 3.0 + want).reinforced);
}
