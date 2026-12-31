//! The ends of the components and the blackouts with schedules inside the
//! components, and inside other schedules. The times were worked out by
//! hand.

use contingency::spec::from_spec;
use contingency::types::MetaValue;
use contingency::{ResponseEvent, Schedule};
use serde_json::{json, Value};

fn schedule(ty: &str, params: Value) -> Value {
    json!({"type": ty, "params": params})
}

fn timed(ty: &str, t: f64) -> Value {
    schedule(ty, json!({"interval": t}))
}

fn fr(n: u32) -> Value {
    schedule("FR", json!({"n": n}))
}

fn ext() -> Value {
    schedule("EXT", json!({}))
}

fn mixed(components: Value, mut settings: Value) -> Value {
    settings["components"] = components;
    schedule("Mixed", settings)
}

/// What each step says: `!` for a reinforcer, `-` during a blackout, `.`
/// otherwise. A step is a time and the operandum of a response, if any.
fn run(spec: &Value, steps: &[(f64, &str)]) -> String {
    let mut s: Box<dyn Schedule> = from_spec(spec).unwrap();
    steps
        .iter()
        .map(|&(t, operandum)| {
            let event = (!operandum.is_empty()).then(|| ResponseEvent::on(operandum, t));
            let out = s.step(t, event.as_ref()).unwrap();
            match out.meta.get("blackout") {
                _ if out.reinforced => '!',
                Some(MetaValue::Bool(true)) => '-',
                _ => '.',
            }
        })
        .collect()
}

/// The delay is over at 11, but the changeover delay, until 12, keeps the
/// reinforcer: the component ends there, without a reinforcer.
#[test]
fn a_finished_delay_can_end_without_a_reinforcer() {
    let conc = schedule(
        "Concurrent",
        json!({"components": {
            "a": ext(),
            "b": schedule("Tandem", json!({"components": [fr(1), timed("FT", 3.0)]}))},
            "cod": 4.0}),
    );
    let spec = mixed(
        json!([conc, fr(1)]),
        json!({"component_duration": 10.0, "at_end": "finish"}),
    );
    // FR 1 from 11 to 21; the changeover delay has 1 left at the return.
    let steps = [
        (1.0, "a"),
        (8.0, "b"),
        (11.0, "b"),
        (12.0, "b"),
        (20.9, "b"),
        (21.0, "b"),
        (22.0, "b"),
    ];
    assert_eq!(run(&spec, &steps), "...!!.!");
}

/// The tandem on `b` is completed at 8, within the changeover delay.
#[test]
fn cancel_takes_back_what_a_changeover_delay_holds() {
    let conc = schedule(
        "Concurrent",
        json!({"components": {"a": fr(1),
            "b": schedule("Tandem", json!({"components": [fr(1), fr(1)]}))},
            "cod": 3.0}),
    );
    let steps = [
        (1.0, "a"),
        (7.0, "b"),
        (8.0, "b"),
        (12.0, ""),
        (21.0, "b"),
        (22.0, "b"),
    ];
    for (unobtained, want) in [("keep", "!...!!"), ("cancel", "!....!")] {
        let spec = mixed(
            json!([conc, ext()]),
            json!({"component_duration": 10.0, "unobtained": unobtained}),
        );
        assert_eq!(run(&spec, &steps), want, "{unobtained}");
    }
}

/// A delay is one with a punisher on it, and with another way to end it.
#[test]
fn a_delay_inside_another_schedule() {
    let ft = timed("FT", 5.0);
    for delay in [
        ft.clone(),
        schedule("Overlay", json!({"base": ft, "punisher": fr(9)})),
        schedule("Alternative", json!({"first": ft, "second": fr(9)})),
        schedule("Alternative", json!({"first": fr(9), "second": ft})),
        schedule(
            "Concurrent",
            json!({"components": {"main": ft, "x": ext()}}),
        ),
    ] {
        let component = schedule("Tandem", json!({"components": [fr(1), delay]}));
        let spec = |settings: Value| mixed(json!([component, ext()]), settings);
        let steps = [
            (0.0, ""),
            (8.0, "main"),
            (11.0, ""),
            (13.0, ""),
            (14.0, ""),
            (22.9, ""),
            (24.0, ""),
        ];
        let finish = spec(json!({"component_duration": 10.0, "at_end": "finish"}));
        assert_eq!(run(&finish, &steps), "...!...", "{delay}");
        let cancel = spec(json!({"component_duration": 10.0, "unobtained": "cancel"}));
        assert_eq!(run(&cancel, &steps), ".......", "{delay}");
        let keep = spec(json!({"component_duration": 10.0}));
        assert_eq!(run(&keep, &steps), "......!", "{delay}");
    }
}

/// Nobody stepped the schedule when the time was over at 5.
#[test]
fn cancel_takes_back_a_response_independent_reinforcer() {
    let vt = schedule(
        "VT",
        json!({"mean_interval": 5.0, "n_intervals": 1, "seed": 1}),
    );
    let dro = schedule("DRO", json!({"interval": 5.0}));
    let momentary = schedule("DRO", json!({"interval": 5.0, "dro_type": "momentary"}));
    let ft = timed("FT", 5.0);
    let either = schedule(
        "Alternative",
        json!({"first": timed("FI", 100.0), "second": ft}),
    );
    for component in [ft, vt, dro, momentary, either] {
        let steps = [
            (0.0, ""),
            (4.0, ""),
            (12.0, ""),
            (20.0, ""),
            (24.9, ""),
            (25.0, ""),
        ];
        for (unobtained, want) in [("keep", "...!.!"), ("cancel", ".....!")] {
            let spec = mixed(
                json!([component, ext()]),
                json!({"component_duration": 10.0, "unobtained": unobtained}),
            );
            // Whether it comes at the return, at 20. An alternative schedule
            // starts its timers anew after a reinforcer.
            let got = run(&spec, &steps);
            assert_eq!(got[..4], want[..4], "{unobtained} {component}");
        }
    }
}

/// The inner reinforcer comes at 1, the outer FR 1 is completed at 2. Its
/// reinforcer lasts until 5, and then comes the inner blackout until 10.
#[test]
fn a_blackout_after_a_reinforcer_survives_a_change_outside() {
    let inner = mixed(
        json!([fr(1), fr(1)]),
        json!({"blackout": 5.0, "reinforcer_duration": 3.0}),
    );
    let steps: Vec<(f64, &str)> = (1..=10).map(|t| (f64::from(t), "main")).collect();
    assert_eq!(
        run(&mixed(json!([inner, fr(1)]), json!({})), &steps),
        "!!..-----!"
    );
}

/// The inner component changes at 4 and its blackout is over at 6. The
/// outer FR 1 is completed at 19, and back at 20 its reinforcer lasts until
/// 22, which is no blackout.
#[test]
fn a_blackout_that_is_over_is_not_shown_again() {
    let inner = mixed(
        json!([ext(), ext()]),
        json!({"component_duration": 4.0, "blackout": 2.0, "reinforcer_duration": 3.0}),
    );
    let spec = mixed(json!([inner, fr(1)]), json!({"component_duration": 10.0}));
    let steps = [
        (0.0, ""),
        (5.0, ""),
        (7.0, ""),
        (9.0, ""),
        (19.0, "main"),
        (20.0, ""),
        (21.5, ""),
    ];
    assert_eq!(run(&spec, &steps), ".-..!..");
}

/// The FI 6 is reinforced at 6, during the blackout from 5 to 7. The
/// reinforcer lasts until 12, and the FI 3 runs from there.
#[test]
fn a_restart_during_a_blackout_starts_with_the_reinforcer() {
    for blackout in [0.0, 2.0] {
        let inner = mixed(
            json!([timed("FI", 3.0), ext()]),
            json!({"component_duration": 5.0, "reinforcer_duration": 6.0, "blackout": blackout}),
        );
        let spec = schedule(
            "Alternative",
            json!({"first": inner, "second": timed("FI", 6.0)}),
        );
        let steps = [
            (0.0, ""),
            (5.5, ""),
            (6.0, "main"),
            (9.9, "main"),
            (10.0, "main"),
        ];
        let got = run(&spec, &steps);
        assert_eq!(&got[2..], "!..", "{blackout}");
    }
}

#[test]
fn a_time_without_end_is_an_error() {
    let spec = mixed(json!([ext(), ext()]), json!({"component_duration": 1.0}));
    let mut s = from_spec(&spec).unwrap();
    assert!(s.step(f64::INFINITY, None).is_err());
}

/// `mix` of FT 3.9 and EXT, 3.1 each, for 10.8 at a time in turn with EXT.
///
/// Without a step before 24, FT is in force from 0 to 3.1, from 6.2 to 9.3
/// and, after the outer component from 10.8 to 21.6, from 23.2 on. It is
/// entered at 6.2, where its clock shows 3.1, so FT 3.9 is over at 7.0 on
/// its clock: 3.1 at 9.3, and 0.8 more at 24.0.
#[test]
fn an_inner_period_that_ended_before_the_outer_one_counts() {
    let inner = mixed(
        json!([timed("FT", 3.9), ext()]),
        json!({"component_duration": 3.1}),
    );
    let spec = schedule(
        "Multiple",
        json!({"components": [inner, ext()], "component_duration": 10.8}),
    );
    assert_eq!(run(&spec, &[(23.9, "")]), ".");
    assert_eq!(run(&spec, &[(24.0, "")]), "!");
    // The next interval begins at 24.0 and is cut at 26.3 (2.3 of 3.9).
    assert_eq!(run(&spec, &[(24.0, ""), (26.2, ""), (30.9, "")]), "!..");
}

/// Alternations by time worked out piece by piece, to compare with.
enum Reference {
    Ft {
        interval: f64,
        clock: f64,
        from: Option<f64>,
    },
    Ext,
    Alternation {
        parts: Vec<Reference>,
        duration: f64,
        active: usize,
        left: f64,
    },
}

impl Reference {
    /// The schedule comes into force.
    fn enter(&mut self) {
        match self {
            Self::Ft { clock, from, .. } => {
                from.get_or_insert(*clock);
            }
            Self::Ext => {}
            Self::Alternation { parts, active, .. } => parts[*active].enter(),
        }
    }

    /// The next component, if the time of the active one is over.
    fn change(&mut self) {
        if let Self::Alternation {
            parts,
            duration,
            active,
            left,
        } = self
        {
            if *left == 0.0 {
                *active = (*active + 1) % parts.len();
                *left = *duration;
                parts[*active].enter();
            }
        }
    }

    /// `time` passes with the schedule in force.
    fn pass(&mut self, mut time: f64) {
        while time > 0.0 {
            self.change();
            match self {
                Self::Ft { clock, .. } => {
                    *clock += time;
                    return;
                }
                Self::Ext => return,
                Self::Alternation {
                    parts,
                    active,
                    left,
                    ..
                } => {
                    let piece = time.min(*left);
                    parts[*active].pass(piece);
                    *left -= piece;
                    time -= piece;
                }
            }
        }
    }

    /// A step without a response: whether it reinforces.
    fn step(&mut self) -> bool {
        self.change();
        match self {
            Self::Ft {
                interval,
                clock,
                from,
            } => {
                let over = from.is_some_and(|from| *clock - from >= *interval);
                if over || from.is_none() {
                    *from = Some(*clock);
                }
                over
            }
            Self::Ext => false,
            Self::Alternation { parts, active, .. } => parts[*active].step(),
        }
    }
}

/// Numbers in quarters, which add up without rounding.
struct Quarters(u64);

impl Quarters {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % n
    }

    fn up_to(&mut self, max: u64) -> f64 {
        (self.below(4 * max) + 1) as f64 / 4.0
    }

    fn schedule(&mut self, depth: u32) -> (Value, Reference) {
        if depth == 0 || self.below(4) == 0 {
            if self.below(3) == 0 {
                return (ext(), Reference::Ext);
            }
            let interval = self.up_to(8);
            let reference = Reference::Ft {
                interval,
                clock: 0.0,
                from: None,
            };
            return (timed("FT", interval), reference);
        }
        let duration = self.up_to(12);
        let (specs, parts): (Vec<_>, Vec<_>) = (0..2 + self.below(2))
            .map(|_| self.schedule(depth - 1))
            .unzip();
        let ty = ["Multiple", "Mixed"][self.below(2) as usize];
        let spec = schedule(
            ty,
            json!({"components": specs, "component_duration": duration}),
        );
        let reference = Reference::Alternation {
            parts,
            duration,
            active: 0,
            left: duration,
        };
        (spec, reference)
    }
}

/// Steps that skip whole periods, at every level of the nesting.
#[test]
fn nested_periods_agree_with_the_reference_at_any_step() {
    let mut draw = Quarters(7);
    let mut reinforced = 0;
    for case in 0..5000 {
        let (spec, mut reference) = draw.schedule(3);
        let mut s: Box<dyn Schedule> = from_spec(&spec).unwrap();
        let longest = [1, 6, 40][case % 3];
        let mut now = 0.0;
        for _ in 0..40 {
            let time = draw.up_to(longest);
            now += time;
            reference.pass(time);
            let want = reference.step();
            assert_eq!(
                s.step(now, None).unwrap().reinforced,
                want,
                "{spec} at {now}"
            );
            reinforced += u32::from(want);
        }
    }
    assert!(reinforced > 1000, "{reinforced}");
}
