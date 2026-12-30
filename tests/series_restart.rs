//! VR, RR, VT, RT, DeltaP and progressive ratio keep their series inside
//! Alternative and Conjunctive.
//!
//! In a variable-ratio schedule reinforcements follow "a random series
//! of ratios" (Ferster & Skinner, 1957, chapter 2), each counted from
//! the preceding reinforcement. A component must therefore take the next
//! value of its series after a reinforcer, whichever component delivered
//! it, and not the first value again.

use contingency::helpers::fleshler_hoffman::generate_ratios;
use contingency::helpers::py_random::PyRandom;
use contingency::schedules::{
    arithmetic, Alternative, Chained, Conjunctive, DeltaP, Mixed, Multiple, ProgressiveRatio,
    SecondOrder, Tandem, EXT, FR, RR, RT, VR, VT,
};
use contingency::{ResponseEvent, Schedule};

type Boxed = Box<dyn Schedule>;
type Make = fn() -> Boxed;

const OUT_OF_REACH: u64 = 1_000_000;

fn fr(n: u64) -> Boxed {
    Box::new(FR::new(n).unwrap())
}

fn vr() -> Boxed {
    Box::new(VR::new(20.0, 12, Some(7)).unwrap())
}

fn rr() -> Boxed {
    Box::new(RR::new(0.1, Some(7)).unwrap())
}

fn alt(first: Boxed, second: Boxed) -> Boxed {
    Box::new(Alternative::new(first, second))
}

/// The ratios `VR 20` with seed 7 takes, over several passes.
fn vr_series(passes: usize) -> Vec<u64> {
    let mut rng = PyRandom::from_optional_seed(Some(7));
    (0..passes)
        .flat_map(|_| generate_ratios(20.0, 12, Some(rng.randrange(0, 2_147_483_647))))
        .collect()
}

/// The numbers of the responses, one per time unit, that `s` reinforces.
fn reinforced_at(s: &mut dyn Schedule, n: u32) -> Vec<u32> {
    (1..=n)
        .filter(|&i| {
            let t = f64::from(i);
            s.step(t, Some(&ResponseEvent::new(t))).unwrap().reinforced
        })
        .collect()
}

#[test]
fn an_out_of_reach_alternative_leaves_vr_and_rr_as_they_are() {
    for (name, make) in [("VR", vr as Make), ("RR", rr)] {
        let want = reinforced_at(make().as_mut(), 5000);
        assert!(want.len() > 200, "{name}");
        let compounds: Vec<(&str, Boxed)> = vec![
            ("Alternative first", alt(make(), fr(OUT_OF_REACH))),
            ("Alternative second", alt(fr(OUT_OF_REACH), make())),
            (
                "Alternative nested",
                alt(alt(make(), fr(OUT_OF_REACH)), fr(OUT_OF_REACH)),
            ),
            (
                "Conjunctive",
                Box::new(Conjunctive::new(make(), fr(1)).unwrap()),
            ),
            (
                "SecondOrder unit",
                alt(Box::new(SecondOrder::new(fr(1), make())), fr(OUT_OF_REACH)),
            ),
        ];
        for (compound, mut s) in compounds {
            assert_eq!(
                reinforced_at(s.as_mut(), 5000),
                want,
                "{compound} of {name}"
            );
        }
    }
}

#[test]
fn a_vr_that_loses_takes_the_next_ratio() {
    // alt FR 15 VR 20: each cycle ends at the smaller of 15 and the
    // ratio in turn, so the lengths show the series of the VR.
    let want: Vec<u64> = vr_series(5).iter().map(|&r| r.min(15)).collect();
    assert!(want.contains(&15) && want.iter().any(|&r| r < 15));
    let mut s = alt(fr(15), vr());
    let at = reinforced_at(s.as_mut(), want.iter().sum::<u64>() as u32);
    let mut last = 0;
    let got: Vec<u64> = at
        .iter()
        .map(|&i| {
            let length = i - last;
            last = i;
            u64::from(length)
        })
        .collect();
    assert_eq!(got, want);
}

#[test]
fn an_rr_that_loses_goes_on_with_its_draws() {
    // RR reinforces on the same responses as it does alone; FR adds
    // reinforcers of its own.
    let alone = reinforced_at(rr().as_mut(), 2000);
    let mut s = alt(rr(), fr(7));
    let both = reinforced_at(s.as_mut(), 2000);
    assert!(both.len() > alone.len());
    assert!(alone.iter().all(|i| both.contains(i)));
}

#[test]
fn a_vr_inside_a_sequence_goes_on_with_its_series() {
    let want: Vec<u32> = vr_series(4).iter().map(|&r| r as u32 + 1).collect();
    let chains: Vec<(&str, Boxed)> = vec![
        (
            "Chained",
            Box::new(Chained::new(vec![vr(), fr(1)], None).unwrap()),
        ),
        ("Tandem", Box::new(Tandem::new(vec![vr(), fr(1)]).unwrap())),
    ];
    for (name, chain) in chains {
        let mut s = alt(chain, fr(OUT_OF_REACH));
        let at = reinforced_at(s.as_mut(), want.iter().sum());
        let got: Vec<u32> = std::iter::once(at[0])
            .chain(at.windows(2).map(|w| w[1] - w[0]))
            .collect();
        assert_eq!(got, want, "{name}");
    }
    // A restart sends these back to their first component.
    let ext = || -> Boxed { Box::new(EXT::new()) };
    let alone = reinforced_at(vr().as_mut(), 2000);
    let multiple = Multiple::new(vec![vr(), ext()], None).unwrap();
    let mixed = Mixed::new(vec![vr(), ext()]).unwrap();
    let parts: Vec<(&str, Boxed)> =
        vec![("Multiple", Box::new(multiple)), ("Mixed", Box::new(mixed))];
    for (name, part) in parts {
        let mut s = alt(part, fr(OUT_OF_REACH));
        assert_eq!(reinforced_at(s.as_mut(), 2000), alone, "{name}");
    }
}

#[test]
fn vt_and_rt_go_on_with_their_series() {
    // After a restart the clock of FT, VT and RT starts on the next
    // step, one time unit later than it does alone.
    let vt = || -> Boxed { Box::new(VT::new(20.0, 12, Some(7)).unwrap()) };
    let rt = || -> Boxed { Box::new(RT::new(20.0, Some(7)).unwrap()) };
    let lengths = |s: &mut dyn Schedule| -> Vec<u32> {
        let at = reinforced_at(s, 3000);
        at.windows(2).map(|w| w[1] - w[0]).collect()
    };
    for (name, make) in [("VT", &vt as &dyn Fn() -> Boxed), ("RT", &rt)] {
        let alone = lengths(make().as_mut());
        let mut s = alt(fr(OUT_OF_REACH), make());
        let got = lengths(s.as_mut());
        assert!(got.len() > 50, "{name}");
        let want: Vec<u32> = alone.iter().take(got.len()).map(|l| l + 1).collect();
        assert_eq!(got, want, "{name}");
    }
}

#[test]
fn a_losing_vt_or_rt_takes_the_next_interval() {
    let make: [(&str, Make); 2] = [
        ("VT", || Box::new(VT::new(20.0, 12, Some(7)).unwrap())),
        ("RT", || Box::new(RT::new(20.0, Some(7)).unwrap())),
    ];
    for (name, make) in make {
        // FR 15 cuts every cycle at 15; the shorter ones show the series.
        let mut s = alt(fr(15), make());
        let at = reinforced_at(s.as_mut(), 1500);
        let mut lengths: Vec<u32> = at.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(lengths.contains(&15), "{name}");
        lengths.sort_unstable();
        lengths.dedup();
        assert!(lengths.len() > 4, "{name}: {lengths:?}");
    }
}

fn pr() -> Boxed {
    // 1, 6, 11, 16, ...
    Box::new(ProgressiveRatio::new(arithmetic(1, 5).unwrap()))
}

#[test]
fn a_progressive_ratio_goes_on_after_its_own_reinforcer() {
    let want = vec![1, 7, 18, 34, 55, 81];
    let compounds: Vec<(&str, Boxed)> = vec![
        ("alone", pr()),
        ("Alternative first", alt(pr(), fr(OUT_OF_REACH))),
        ("Alternative second", alt(fr(OUT_OF_REACH), pr())),
        (
            "Conjunctive",
            Box::new(Conjunctive::new(pr(), fr(1)).unwrap()),
        ),
        ("SecondOrder unit", Box::new(SecondOrder::new(fr(1), pr()))),
    ];
    for (name, mut s) in compounds {
        assert_eq!(reinforced_at(s.as_mut(), 100), want, "{name}");
    }
}

#[test]
fn a_progressive_ratio_that_loses_counts_the_same_ratio_again() {
    // FR 8 wins every cycle once the ratio is 11.
    let mut s = alt(pr(), fr(8));
    assert_eq!(reinforced_at(s.as_mut(), 40), vec![1, 7, 15, 23, 31, 39]);
    // The ratio is still 11, counted from the last reinforcer.
    let mut p = pr();
    reinforced_at(p.as_mut(), 7);
    for i in 8..=12 {
        let t = f64::from(i);
        p.step(t, Some(&ResponseEvent::new(t))).unwrap();
    }
    p.restart(12.0, false);
    let again: Vec<u32> = (13..=30)
        .filter(|&i| {
            let t = f64::from(i);
            p.step(t, Some(&ResponseEvent::new(t))).unwrap().reinforced
        })
        .collect();
    assert_eq!(again, vec![23]);
}

#[test]
fn reset_still_replays_from_the_first_value() {
    for make in [vr as Make, rr, pr] {
        let mut s = alt(fr(15), make());
        let first = reinforced_at(s.as_mut(), 500);
        s.reset();
        assert_eq!(reinforced_at(s.as_mut(), 500), first);
    }
}

/// The step numbers, four per cycle of `DeltaP`, that `s` reinforces when
/// every `every`-th step has a response.
fn reinforced_steps(s: &mut dyn Schedule, n: u32, every: u32) -> Vec<u32> {
    (0..=n)
        .filter(|&i| {
            let t = f64::from(i) * 0.25;
            let event = ResponseEvent::new(t);
            s.step(t, (i % every == 0).then_some(&event))
                .unwrap()
                .reinforced
        })
        .collect()
}

#[test]
fn an_out_of_reach_alternative_leaves_delta_p_as_it_is() {
    let delta_p = || -> Boxed { Box::new(DeltaP::new(1.0, 0.6, 0.2, Some(11)).unwrap()) };
    // Responses in some cycles only, also on the step that ends a cycle.
    for every in [3, 6, 8] {
        let want = reinforced_steps(delta_p().as_mut(), 4000, every);
        assert!(want.len() > 100);
        for mut s in [
            alt(delta_p(), fr(OUT_OF_REACH)),
            alt(fr(OUT_OF_REACH), delta_p()),
            alt(alt(delta_p(), fr(OUT_OF_REACH)), Box::new(EXT::new())),
        ] {
            assert_eq!(reinforced_steps(s.as_mut(), 4000, every), want);
        }
    }
}

#[test]
fn delta_p_times_its_cycle_from_the_reinforcer_of_the_other_component() {
    // p_r = 0 and p_nor = 1: a cycle is reinforced iff it has no response.
    let mut s = alt(
        fr(1),
        Box::new(DeltaP::new(1.0, 0.0, 1.0, Some(3)).unwrap()),
    );
    let mut reinforced = Vec::new();
    for i in 0..=16 {
        let t = f64::from(i) * 0.25;
        let event = ResponseEvent::new(t);
        // FR 1 delivers at 0.5, in the middle of the first cycle.
        if s.step(t, (i == 2).then_some(&event)).unwrap().reinforced {
            reinforced.push(t);
        }
    }
    // The response belongs to the reinforcer, not to the new cycle.
    assert_eq!(reinforced, [0.5, 1.5, 2.5, 3.5]);
}
