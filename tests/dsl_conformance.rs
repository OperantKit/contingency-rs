//! contingency-dsl → schedule spec, against the corpus in contingency-py
//! (`conformance/dsl/`), and the schedules built from DSL text against the
//! schedule fixtures of the same corpus.
//!
//! The corpus root is `CONTINGENCY_CONFORMANCE_DIR` when set, otherwise the
//! sibling `../contingency-py/conformance/`.

#![cfg(feature = "dsl")]

use std::collections::BTreeSet;
use std::path::PathBuf;

use contingency::dsl::{
    check_annotations, from_dsl_str, spec_from_dsl_str, to_spec, BridgeError, MAX_SCHEDULES,
};
use contingency::spec::{from_spec, SPEC_TYPES};
use contingency::{ContingencyError, Outcome, ResponseEvent, Schedule};
use contingency_dsl::{expand_bindings, parse};
use serde_json::Value;

const FLOAT_TOL: f64 = 1e-9;

fn corpus_root() -> PathBuf {
    match std::env::var_os("CONTINGENCY_CONFORMANCE_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../contingency-py/conformance"),
    }
}

fn read_json(path: PathBuf) -> Value {
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Every case as `(file/id, case)`.
fn cases() -> Vec<(String, Value)> {
    let dir = corpus_root().join("dsl");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for path in files {
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        for case in read_json(path)["cases"].as_array().expect("cases") {
            out.push((
                format!("{stem}/{}", case["id"].as_str().expect("id")),
                case.clone(),
            ));
        }
    }
    assert!(!out.is_empty(), "no case in {}", dir.display());
    out
}

fn translate(source: &str) -> Result<Value, BridgeError> {
    to_spec(&expand_bindings(parse(source)?), 1.0)
}

/// The first difference. Objects must have the same keys (`Concurrent`
/// components also in the same order), an integer is not a float, and
/// floats agree within [`FLOAT_TOL`].
fn difference(expected: &Value, observed: &Value, at: &str) -> Option<String> {
    let mismatch = || Some(format!("{at}: expected {expected}, got {observed}"));
    match (expected, observed) {
        (Value::Object(e), Value::Object(o)) => {
            let keys = |m: &serde_json::Map<String, Value>| m.keys().cloned().collect::<Vec<_>>();
            let (mut ek, mut ok) = (keys(e), keys(o));
            if !at.ends_with(".components") {
                ek.sort();
                ok.sort();
            }
            if ek != ok {
                return Some(format!("{at}: expected keys {ek:?}, got {ok:?}"));
            }
            e.iter()
                .find_map(|(k, v)| difference(v, &o[k], &format!("{at}.{k}")))
        }
        (Value::Array(e), Value::Array(o)) if e.len() == o.len() => e
            .iter()
            .zip(o)
            .enumerate()
            .find_map(|(i, (a, b))| difference(a, b, &format!("{at}[{i}]"))),
        (Value::Number(e), Value::Number(o)) if e.is_f64() && o.is_f64() => {
            let gap = (e.as_f64().unwrap() - o.as_f64().unwrap()).abs();
            if gap <= FLOAT_TOL {
                None
            } else {
                mismatch()
            }
        }
        (e, o) if e == o => None,
        _ => mismatch(),
    }
}

fn spec_types(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::Array(items) => items.iter().for_each(|v| spec_types(v, out)),
        Value::Object(map) => {
            if let (Some(Value::String(ty)), true) = (map.get("type"), map.contains_key("params")) {
                out.insert(ty.clone());
            }
            map.values().for_each(|v| spec_types(v, out));
        }
        _ => {}
    }
}

#[test]
fn every_case_matches() {
    let mut failures = Vec::new();
    for (id, case) in cases() {
        let input = case["input"].as_str().expect("input");
        let observed = translate(input);
        match (case.get("spec"), case.get("error").and_then(Value::as_str)) {
            (Some(expected), None) => match observed {
                Ok(spec) => failures.extend(
                    difference(expected, &spec, "spec").map(|d| format!("{id} {input:?}: {d}")),
                ),
                Err(e) => failures.push(format!("{id} {input:?}: {e}")),
            },
            (None, Some("SpecUnrepresentable")) => {
                if !matches!(observed, Err(BridgeError::Unrepresentable(_))) {
                    failures.push(format!(
                        "{id} {input:?}: expected Unrepresentable, got {observed:?}"
                    ));
                }
            }
            _ => failures.push(format!("{id}: the case is not in a form this test reads")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Spec types that no case of the corpus produces: contingency-dsl has no
/// syntax for DeltaP, and the corpus has no case for
/// ProbabilisticReversal.
const WITHOUT_DSL_FORM: [&str; 2] = ["DeltaP", "ProbabilisticReversal"];

#[test]
fn corpus_covers_every_spec_type() {
    let mut covered = BTreeSet::new();
    for (_, case) in cases() {
        spec_types(case.get("spec").unwrap_or(&Value::Null), &mut covered);
    }
    let known: BTreeSet<String> = SPEC_TYPES
        .iter()
        .filter(|t| !WITHOUT_DSL_FORM.contains(t))
        .map(|s| s.to_string())
        .collect();
    assert_eq!(covered, known);
}

#[test]
fn every_representable_case_builds() {
    for (id, case) in cases() {
        let input = case["input"].as_str().expect("input");
        match from_dsl_str(input) {
            Ok(_) => assert!(case.get("spec").is_some(), "{id}: built {input:?}"),
            Err(BridgeError::Unrepresentable(_)) => assert!(case.get("error").is_some(), "{id}"),
            Err(e) => panic!("{id} {input:?}: {e}"),
        }
    }
}

#[test]
fn spec_from_text_is_the_checked_translation() {
    for (id, case) in cases() {
        let input = case["input"].as_str().expect("input");
        assert_eq!(
            spec_from_dsl_str(input).ok(),
            translate(input).ok(),
            "{id} {input:?}"
        );
    }
    // Rejected by the checks, not by the translation.
    let source = "Conc(FR3, FR5, PUNISH(1)=(FR5 ResponseCost(amount=2)) ResponseCost(amount=3))";
    assert!(translate(source).is_ok(), "{source}");
    let result = spec_from_dsl_str(source);
    assert!(matches!(result, Err(BridgeError::Config(_))), "{result:?}");
}

/// [`from_dsl_str`] ignores an annotation that no extension defines.
#[test]
fn unknown_annotations_are_found() {
    for keyword in [
        "algorithm",
        "baseline",
        "brief",
        "chamber",
        "clock",
        "dependent_measure",
        "deprivation",
        "hardware",
        "history",
        "hw",
        "interface",
        "iri_window",
        "logging",
        "microstructure",
        "n",
        "operandum",
        "phase_end",
        "reinforcer",
        "sd",
        "session_end",
        "species",
        "steady_state",
        "strain",
        "training_volume",
        "warmup",
        "warmup_exclude",
    ] {
        check_annotations(&format!("@{keyword}(\"x\")\nFR5")).unwrap();
        check_annotations(&format!("FR5 @{keyword}(\"x\")")).unwrap();
    }
    check_annotations("FR5 @sd(\"mail@host\")").unwrap();
    for (source, at) in [
        ("VI 10-s @algoritm(seed=3)", "line 1, col 9"),
        ("@species(\"rat\")\n@foo\nFR5", "line 2, col 1"),
        ("Conc(FR5, FR6 @omission)", "line 1, col 15"),
    ] {
        assert!(from_dsl_str(source).is_ok(), "{source}");
        let Err(BridgeError::Dsl(error)) = check_annotations(source) else {
            panic!("{source}");
        };
        let message = error.to_string();
        assert!(message.contains(at), "{source}: {message}");
        assert!(message.contains("unknown annotation '@"), "{message}");
    }
    assert!(check_annotations("FR5 @").is_err());
}

// -----------------------------------------------------------------------------
// Decisions of the built schedules
// -----------------------------------------------------------------------------

/// Fixture operandum → the key that the DSL gives the component.
type Rename = &'static [(&'static str, &'static str)];

/// Replay the steps of a schedule fixture on `schedule`; `rename` maps the
/// fixture's operanda to the keys that the DSL gives the components.
fn replay(fixture: &Value, schedule: &mut dyn Schedule, rename: &[(&str, &str)], label: &str) {
    let steps = fixture["steps"].as_array().expect("steps");
    assert!(!steps.is_empty(), "{label}: no step");
    for (i, step) in steps.iter().enumerate() {
        let event = step["event"].as_object().map(|e| {
            let operandum = e["operandum"].as_str().expect("operandum");
            let key = rename
                .iter()
                .find(|(from, _)| *from == operandum)
                .map_or(operandum, |(_, to)| to);
            ResponseEvent::on(key, e["time"].as_f64().expect("time"))
        });
        let outcome = schedule
            .step(step["now"].as_f64().expect("now"), event.as_ref())
            .unwrap_or_else(|e| panic!("{label} step {i}: {e}"));
        assert_eq!(
            Value::from(outcome.reinforced),
            step["expect"]["reinforced"],
            "{label} step {i}"
        );
        if let Some(expected) = step["expect"]["reinforcer"].as_object() {
            let reinforcer = outcome.reinforcer.expect("reinforcer");
            let close = |key: &str, observed: f64| {
                let value = expected[key].as_f64().expect(key);
                assert!(
                    (value - observed).abs() <= FLOAT_TOL,
                    "{label} step {i} {key}"
                );
            };
            close("time", reinforcer.time);
            close("magnitude", reinforcer.magnitude);
        }
    }
}

#[test]
fn schedules_from_text_replay_the_schedule_fixtures() {
    const SIDES: Rename = &[("left", "c0"), ("right", "c1")];
    const AB: Rename = &[("a", "c0"), ("b", "c1")];
    let pairs: [(&str, &str, Rename); 23] = [
        ("FR5", "atomic/fr_basic.json", &[]),
        ("CRF", "atomic/crf_basic.json", &[]),
        ("EXT", "atomic/ext_basic.json", &[]),
        ("FI 10-s", "atomic/fi_basic.json", &[]),
        ("FT 5-s", "atomic/ft_basic.json", &[]),
        ("FI5s LH2s", "atomic/limited_hold_fi.json", &[]),
        (
            "@algorithm(\"fleshler-hoffman\", n=12, seed=7)\nVI10s",
            "atomic/vi_seeded_7.json",
            &[],
        ),
        (
            "@algorithm(\"fleshler-hoffman\", n=12, seed=42)\nVR5",
            "atomic/vr_seeded_42.json",
            &[],
        ),
        (
            "@algorithm(\"fleshler-hoffman\", seed=5)\nRI5s",
            "atomic/ri_seeded_5.json",
            &[],
        ),
        (
            "Sidman(SSI=5s, RSI=3s)",
            "aversive/sidman_ssi5_rsi3.json",
            &[],
        ),
        ("Alt(FR5, FT10s)", "compound/alternative_fr_ft.json", &[]),
        ("Conj(FR3, FI5s)", "compound/conjunctive_fr3_fi5.json", &[]),
        ("Chain(FR2, FI5s)", "compound/chained_fr2_fi5.json", &[]),
        ("Mult(FR2, FR3)", "compound/multiple_fr_fr.json", &[]),
        ("FR2(FR3)", "compound/second_order_fr2_fr3.json", &[]),
        (
            "Conc(FR3, FR3, COD=1s)",
            "compound/concurrent_cod.json",
            SIDES,
        ),
        (
            "Conc(FT5s, FI3s, COD=2s)",
            "compound/concurrent_cod_tick.json",
            AB,
        ),
        ("DRO5s", "differential/dro_resetting.json", &[]),
        ("DRL3s", "differential/drl_basic.json", &[]),
        (
            "PR(linear, start=1, increment=1)",
            "progressive/pr_arithmetic.json",
            &[],
        ),
        (
            "Interlock(R0=4, T=8s)",
            "progressive/interlocking_r4_t8.json",
            &[],
        ),
        (
            "FI10s TO(duration=5s, reset_on_response=false)",
            "wrapper/timeout_fi10_to5.json",
            &[],
        ),
        (
            "FR2 TO(duration=3s, reset_on_response=false)",
            "wrapper/timeout_fr2_to3.json",
            &[],
        ),
    ];
    for (source, path, rename) in pairs {
        let fixture = read_json(corpus_root().join(path));
        let mut schedule = from_dsl_str(source).unwrap_or_else(|e| panic!("{source}: {e}"));
        replay(
            &fixture,
            schedule.as_mut(),
            rename,
            &format!("{source} {path}"),
        );
    }
}

/// Outcomes of a subject that responds every 0.5 s and changes operandum
/// every 10 s, with a time tick between responses, for 20 minutes.
fn run(mut schedule: Box<dyn Schedule>) -> Vec<Outcome> {
    let mut out = Vec::new();
    for i in 1..=2400u32 {
        let now = f64::from(i) * 0.5;
        out.push(schedule.step(now - 0.25, None).unwrap());
        let operandum = if (i / 20) % 2 == 0 { "c0" } else { "c1" };
        let event = ResponseEvent::on(operandum, now);
        out.push(schedule.step(now, Some(&event)).unwrap());
    }
    out
}

#[test]
fn concurrent_vi_vi_with_cod_decides_as_its_spec() {
    let source = "Conc(VI 30-s, VI 60-s, COD=2-s)";
    let expected = cases()
        .into_iter()
        .find(|(_, case)| case["input"] == source)
        .map(|(_, case)| case["spec"].clone())
        .expect("the corpus has this program");
    assert_eq!(
        difference(&expected, &translate(source).unwrap(), "spec"),
        None
    );
    // The program draws its intervals from the OS; a seed makes the
    // decisions comparable.
    assert!(from_dsl_str(source).is_ok());

    let mut seeded = expected;
    for (key, seed) in [("c0", 42), ("c1", 43)] {
        let params = &mut seeded["params"]["components"][key]["params"];
        params["seed"] = seed.into();
        params["n_intervals"] = 12.into();
    }
    let program = format!("@algorithm(\"fleshler-hoffman\", n=12, seed=42)\n{source}");
    let from_text = run(from_dsl_str(&program).unwrap());
    let from_json = run(from_spec(&seeded).unwrap());
    let reinforced = from_text.iter().filter(|o| o.reinforced).count();
    assert!(reinforced > 10, "{reinforced} reinforcers");
    assert_eq!(from_text, from_json);

    // The comparison sees the COD: the same program without it decides
    // otherwise.
    seeded["params"]["cod"] = 0.0.into();
    assert_ne!(from_text, run(from_spec(&seeded).unwrap()));
}

// -----------------------------------------------------------------------------
// What the corpus does not hold
// -----------------------------------------------------------------------------

#[test]
fn errors_are_told_apart() {
    assert!(matches!(
        from_dsl_str("Conc(FR, VI)"),
        Err(BridgeError::Dsl(_))
    ));
    assert!(matches!(
        from_dsl_str("Pctl(latency, 50)"),
        Err(BridgeError::Unrepresentable(_))
    ));
    for source in [
        // FR cannot be held, and the engine has no reinforcement delay.
        "FR5 LH2s",
        "RD = 1s\nFR5",
        "@algorithm(\"arithmetic\", seed=1)\nVI30s",
        "GoNoGo(responseWindow=2s, consequence=CRF, ITI=1s, LH=1s)",
        "MTS(comparisons=2, consequence=CRF, ITI=1s, LH=1s) LH2s",
        "Overlay(Conc(FR3, FR5, PUNISH(changeover)=FR2), FR4, target=changeover)",
        // References inside PUNISH and trials are not expanded.
        "let a = FR2\nConc(FR3, FR5, PUNISH(1)=a)",
    ] {
        match from_dsl_str(source).map(|_| ()) {
            Err(BridgeError::Config(ContingencyError::Config(_))) => {}
            other => panic!("{source}: {other:?}"),
        }
    }
    let err: ContingencyError = from_dsl_str("Pctl(latency, 50)")
        .map(|_| ())
        .unwrap_err()
        .into();
    assert!(matches!(err, ContingencyError::Config(_)));
}

#[test]
fn time_unit_seconds_scales_every_time_and_no_count() {
    let program = parse("Conc(VI30s, FR5, COD=500ms)").unwrap();
    let spec = to_spec(&program, 1000.0).unwrap();
    let components = &spec["params"]["components"];
    assert_eq!(components["c0"]["params"]["mean_interval"], 30_000.0);
    assert_eq!(components["c1"]["params"]["n"], 5);
    assert_eq!(spec["params"]["cod"], 500.0);
}

#[test]
fn program_declarations_survive_let_bindings() {
    let spec = translate("COD = 2s\nlet a = FI5s\nConc(a, FR2)").unwrap();
    assert_eq!(spec["params"]["cod"], 2.0);
}

#[test]
fn repeat_gives_each_copy_its_own_seed() {
    let spec = translate("@algorithm(\"fleshler-hoffman\", seed=3)\nRepeat(2, RI5s)").unwrap();
    let components = &spec["params"]["components"];
    assert_eq!(components[0]["params"]["seed"], 3);
    assert_eq!(components[1]["params"]["seed"], 4);
}

/// A punisher goes through the JSON that the parser keeps for `PUNISH`: it
/// must give the spec that the same schedule has outside.
#[test]
fn a_punisher_has_the_spec_of_the_same_schedule() {
    for source in [
        "FR5",
        "EXT",
        "VI 30-s",
        "RT500ms",
        "FI30s LH10s",
        "FI30s LH10s TO(duration=5s, reset_on_response=true)",
        "FI30s LH10s TO(duration=5s, reset_on_response=true) ResponseCost(amount=2, unit=\"point\")",
        "FR5 ResponseCost(amount=2)",
        "VI30s @algorithm(\"fleshler-hoffman\", n=6, seed=9)",
        "FR5(FI30s)",
        "Conc(FR1, VI20s, COD=1s, COD(1->2)=500ms, FRCO=2, PUNISH(1)=FR2, PUNISH(2->1)=FT3s)",
        "Conc(FR1, FR2, PUNISH(changeover)=FI2s LH1s)",
        "Overlay(Conc(FR3, FR5), FR2, target=changeover)",
        "Interpolate(FR2, EXT, count=3, onset=10s)",
        "Chain(FR2, Tand(FR3, FT2s), Mix(FR1, FR2))",
        "DRL10s",
        "DRH2s",
        "DRO500ms",
        "PR(geometric, start=3, ratio=1.5)",
        "PR 5",
        "Repeat(3, FR5)",
        "Pctl(IRT, 75, window=3, dir=above)",
        "Lag(5, length=4)",
        "Adj(ratio, start=5, step=2, min=1, max=20)",
        "Interlock(R0=4, T=8s)",
        "Sidman(SSI=5s, RSI=3s)",
        "DiscrimAv(CSUSInterval=10s, ITI=3min, mode=fixed, ShockDuration=0.5s)",
        "Escape(SafeDuration=2s, MaxShock=3s)",
        "MTS(comparisons=2, consequence=FR3, ITI=1s, delay=1s, LH=3s, correction=2)",
        "MTS(comparisons=2, consequence=CRF, ITI=1s) LH3s",
        "GoNoGo(responseWindow=2s, consequence=CRF, ITI=1s, falseAlarm=FT10s)",
    ] {
        let alone = translate(source).unwrap_or_else(|e| panic!("{source}: {e}"));
        let punished = translate(&format!("Conc(FR3, FR5, PUNISH(2)={source})"))
            .unwrap_or_else(|e| panic!("PUNISH(2)={source}: {e}"));
        assert_eq!(punished["params"]["punish"]["c1"], alone, "{source}");
    }
    let err = translate("Conc(FR3, FR5, PUNISH(2)=MTS(samples=3, comparisons=3))");
    assert!(
        matches!(err, Err(BridgeError::Unrepresentable(_))),
        "{err:?}"
    );
}

#[test]
fn program_cod_reaches_a_conc_inside_punish() {
    let spec = translate("COD = 1s\nConc(FR3, FR5, PUNISH(1)=Conc(FR1, FR2))").unwrap();
    assert_eq!(spec["params"]["punish"]["c0"]["params"]["cod"], 1.0);
    let own = translate("COD = 1s\nConc(FR3, FR5, PUNISH(1)=Conc(FR1, FR2, COD=3s))").unwrap();
    assert_eq!(own["params"]["punish"]["c0"]["params"]["cod"], 3.0);
}

#[test]
fn wrappers_out_of_the_grammar_order_do_not_parse() {
    // `expr_from_json` reads the wrappers in this order. (Parentheses can
    // nest them in another order: see the test below.)
    for source in [
        "FI5s ResponseCost(amount=2) TO(duration=1s, reset_on_response=false)",
        "FI5s TO(duration=1s, reset_on_response=false) LH2s",
        "FI5s ResponseCost(amount=2) LH2s",
    ] {
        assert!(parse(source).is_err(), "{source}");
    }
}

/// The parser keeps a punisher as JSON that merges the wrappers around a
/// schedule, so nested wrappers would give another schedule: they are
/// rejected, not read.
#[test]
fn nested_wrappers_in_a_punisher_are_rejected() {
    for punisher in [
        "(FI5s TO(duration=1s, reset_on_response=false)) TO(duration=2s, reset_on_response=false)",
        "(FR5 ResponseCost(amount=2)) ResponseCost(amount=3)",
        "(FR5 ResponseCost(amount=2)) Timeout(duration=1s, reset_on_response=false)",
        "(FI5s ResponseCost(amount=2)) TO(duration=1s, reset_on_response=false)",
        "(VI5s @algorithm(\"fleshler-hoffman\", seed=1)) ResponseCost(amount=1)",
        "MTS(comparisons=2, consequence=CRF, ITI=1s, LH=1s) LH2s",
        "MTS(comparisons=2, consequence=CRF, ITI=1s, LH=1min) LH2",
        "(MTS(comparisons=2, consequence=CRF, ITI=1s) LH1s) LH2s",
        "Alt(FR2, (FR5 ResponseCost(amount=2)) ResponseCost(amount=3))",
    ] {
        for head in ["", "COD = 1s\n"] {
            for form in ["1", "changeover", "1->2"] {
                let source = format!("{head}Conc(FR3, FR5, PUNISH({form})={punisher})");
                let result = from_dsl_str(&source).map(|_| ());
                assert!(
                    matches!(result, Err(BridgeError::Config(_))),
                    "{source}: {result:?}"
                );
            }
        }
    }
    for source in [
        // One wrapper around a group, and nested wrappers outside PUNISH.
        "Conc(FR3, FR5, PUNISH(1)=(FI5s LH2s) TO(duration=1s, reset_on_response=false))",
        "Conc(FR3, FR5, PUNISH(1)=(FR5) ResponseCost(amount=2))",
        "Conc((FR5 ResponseCost(amount=2)) ResponseCost(amount=3), FR5, PUNISH(1)=FR2)",
        "(FR5 ResponseCost(amount=2)) ResponseCost(amount=3)",
    ] {
        assert!(from_dsl_str(source).is_ok(), "{source}");
    }
}

#[test]
fn an_algorithm_number_out_of_range_is_rejected() {
    let max = i64::MAX;
    let beyond = i128::from(max) * 10;
    for source in [
        format!("@algorithm(\"fleshler-hoffman\", seed={beyond})\nVI5s"),
        format!("@algorithm(\"fleshler-hoffman\", n={beyond})\nVI5s"),
        format!("VI5s @algorithm(\"fleshler-hoffman\", seed=-{beyond})"),
        // The second schedule's seed would be beyond i64.
        format!("@algorithm(\"fleshler-hoffman\", seed={max})\nConc(VI5s, VI6s)"),
    ] {
        let result = from_dsl_str(&source).map(|_| ());
        assert!(
            matches!(result, Err(BridgeError::Config(_))),
            "{source}: {result:?}"
        );
    }
}

/// On a thread with a stack that a recursion could not go far on.
#[cfg(not(target_family = "wasm"))]
fn on_a_small_stack(run: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
#[cfg(not(target_family = "wasm"))]
fn a_program_can_nest_deeply() {
    let nest =
        |open: &str, close: &str, n: usize| format!("{}FR 1{}", open.repeat(n), close.repeat(n));
    let wide = |name: &str, n: usize| format!("{name}(FR 1{})", ", FR 1".repeat(n - 1));
    let chain = |n: usize| {
        let lets: String = (1..n)
            .map(|i| format!("let a{i} = Alt(a{}, FR 1)\n", i - 1))
            .collect();
        format!("let a0 = FR 1\n{lets}a{}", n - 1)
    };
    let n = 2_000;
    on_a_small_stack(move || {
        for source in [
            nest("(", ")", n),
            nest("Alt(FR 1, ", ")", n),
            nest("Conj(FR 1, ", ")", n),
            nest("Mult(FR 1, ", ")", n),
            nest("Chain(FR 1, ", ")", n),
            nest("Conc(", ", FR 1)", n),
            nest("(", " TO(duration=1s, reset_on_response=false))", n),
            nest("(", " ResponseCost(amount=2))", n),
            nest("(", " @species(\"rat\"))", n),
            nest("Conc(FR 1, FR 1, PUNISH(changeover)=", ")", 200),
            format!(
                "LH = 5s\nCOD = 1s\nBO = 1s\n{}",
                nest("Mult(FI 1s, ", ")", n)
            ),
            format!(
                "@reinforcer(\"food\", duration=3s, clock_resume=\"post_consumption\")\n{}",
                nest("Alt(FI 1s, ", ")", n)
            ),
            wide("Alt", n),
            wide("Conj", n),
            chain(n),
        ] {
            let result = from_dsl_str(&source).map(|_| ());
            assert_eq!(result, Ok(()), "{source:.120}");
        }
        for source in [
            "(".repeat(n),
            nest("Repeat(2, ", ")", n),
            format!("FR 1 @x({}1{})", "[".repeat(n), "]".repeat(n)),
            // The error is outside or inside what nests.
            format!("Overlay({}, FR 1, target=x)", nest("Alt(FR 1, ", ")", n)),
            format!("{}VI 0{}", "Alt(FR 1, ".repeat(n), ")".repeat(n)),
        ] {
            let _ = from_dsl_str(&source).map(|_| ());
        }
    });
}

#[test]
fn a_program_of_too_many_schedules_is_rejected() {
    let doubling: String = (1..64)
        .map(|i| format!("let a{i} = Alt(a{0}, a{0})\n", i - 1))
        .collect();
    let repeats = 64;
    for source in [
        format!("let a0 = FR 1\n{doubling}a63"),
        format!(
            "{}FR 1{}",
            "Repeat(2, ".repeat(repeats),
            ")".repeat(repeats)
        ),
        "Repeat(100000, FR 1)".to_string(),
    ] {
        let Err(BridgeError::Config(error)) = from_dsl_str(&source).map(|_| ()) else {
            panic!("{source:.80}");
        };
        assert!(error.to_string().contains("more than"), "{error}");
    }
}

#[test]
fn a_parser_panic_is_an_error() {
    let result = from_dsl_str("Compound(cs_list=[tone, light], mode=").map(|_| ());
    assert!(result.is_err(), "{result:?}");
}

#[test]
fn a_program_with_too_many_schedules_is_rejected() {
    // Each name stands for twice as many schedules as the one before.
    let doubling = |n: usize| {
        let lets: String = (1..=n)
            .map(|i| format!("let a{i} = Tand(a{0}, a{0})\n", i - 1))
            .collect();
        format!("let a0 = FR 1\n{lets}a{n}")
    };
    for source in [
        // The Repeat itself is one more.
        format!("Repeat({}, FR 1)", MAX_SCHEDULES - 1),
        "Repeat(300, Repeat(300, FR 1))".to_string(),
        doubling(10),
        // A name that is not used does not add to the schedule.
        format!(
            "let a = Repeat({}, FR 1)\nConc(FR 5, FR 6)",
            MAX_SCHEDULES - 1
        ),
    ] {
        assert!(from_dsl_str(&source).is_ok(), "{source}");
    }
    for source in [
        format!("Repeat({MAX_SCHEDULES}, FR 1)"),
        // Wrappers count.
        format!("Repeat({}, FR 1 ResponseCost(amount=1))", MAX_SCHEDULES / 2),
        "Repeat(1000000000000000000000000, FR 1)".to_string(),
        "Repeat(1000, Repeat(1000, FR 1))".to_string(),
        "Conc(FR 1, FR 1, PUNISH(changeover)=Repeat(1000000, FR 1))".to_string(),
        doubling(30),
        format!("let a = Repeat({}, FR 1)\nTand(a, FR 1)", MAX_SCHEDULES - 2),
    ] {
        let result = from_dsl_str(&source).map(|_| ());
        let Err(BridgeError::Config(error)) = result else {
            panic!("{source}: {result:?}");
        };
        assert!(error.to_string().contains("more than"), "{error}");
    }
}

#[test]
fn program_lh_reaches_the_leaves_it_can_hold() {
    let held = |inner: &str| {
        serde_json::json!({
            "type": "LimitedHold",
            "params": {"inner": translate(inner).unwrap(), "hold": 2.0},
        })
    };
    let lh = |source: &str| translate(&format!("LH = 2s\n{source}")).unwrap();
    for source in ["FR5", "VR5", "RR5", "CRF", "EXT", "PR 5"] {
        assert_eq!(lh(source), translate(source).unwrap(), "{source}");
    }
    for source in ["FI5s", "FT5s", "DRL5s", "Lag 2", "FR3(FI5s)"] {
        assert_eq!(lh(source), held(source), "{source}");
    }
    assert_eq!(
        lh("FI5s ResponseCost(amount=2)")["params"]["inner"],
        held("FI5s")
    );
    for i in 0..2 {
        assert_eq!(
            lh("Repeat(2, FI5s)")["params"]["components"][i],
            held("FI5s")
        );
    }
    let seeded = lh("VI5s @algorithm(\"fleshler-hoffman\", seed=3)");
    assert_eq!(seeded["type"], "LimitedHold");
    assert_eq!(seeded["params"]["inner"]["params"]["seed"], 3);
}

#[test]
fn program_declarations_reach_trials_and_punishers() {
    let fa = "GoNoGo(responseWindow=2s, consequence=CRF, ITI=1s, falseAlarm=Conc(FR1, FR2))";
    let spec = translate(&format!("COD = 1s\nFRCO = 3\n{fa}")).unwrap();
    assert_eq!(spec["params"]["false_alarm"]["params"]["cod"], 1.0);
    assert_eq!(spec["params"]["false_alarm"]["params"]["frco"], 3);

    for (source, at) in [
        (
            "Conc(FR3, FR5, PUNISH(1)=Mult(FR1, FR2))",
            "/params/punish/c0",
        ),
        (
            "GoNoGo(responseWindow=2s, consequence=CRF, ITI=1s, falseAlarm=Mult(FR1, FR2))",
            "/params/false_alarm",
        ),
    ] {
        let spec = translate(&format!("BO = 5s\n{source}")).unwrap();
        let mult = spec.pointer(at).unwrap_or_else(|| panic!("{spec}"));
        assert_eq!(mult["params"]["blackout"], 5.0, "{source}");
    }
}

/// A declaration makes `to_spec` rewrite the schedules inside PUNISH.
#[test]
fn a_declaration_that_changes_nothing_leaves_punishers_as_they_are() {
    for source in [
        "FI30s LH10s TO(duration=5s, reset_on_response=true) ResponseCost(amount=2)",
        "VI30s @algorithm(\"fleshler-hoffman\", n=6, seed=9)",
        "FR5(FI30s)",
        "MTS(comparisons=2, consequence=FR3, ITI=1s, delay=1s, LH=3s, correction=2)",
        "GoNoGo(responseWindow=2s, consequence=CRF, ITI=1s, falseAlarm=FT10s)",
        "Adj(ratio, start=5, step=2, min=1)",
        "Interlock(R0=4, T=8s)",
        "DiscrimAv(CSUSInterval=10s, ITI=3min, mode=fixed, ShockDuration=0.5s)",
        "PR(geometric, start=3, ratio=1.5)",
    ] {
        let program = format!("Conc(FR3, FR5, COD=0s, PUNISH(2)={source})");
        assert_eq!(
            translate(&format!("COD = 0s\n{program}")).unwrap(),
            translate(&program).unwrap(),
            "{source}"
        );
    }
}

#[test]
fn a_fixed_time_after_an_error_is_the_duration_of_a_timeout() {
    let mts = translate("MTS(comparisons=2, consequence=CRF, incorrect=FT500ms, ITI=1s)").unwrap();
    assert_eq!(mts["params"]["incorrect_duration"], 0.5);
    assert!(mts["params"].get("incorrect").is_none());

    // `falseAlarm` is `incorrect` when it is left out.
    let both =
        translate("GoNoGo(responseWindow=2s, consequence=CRF, incorrect=FT10s, ITI=1s)").unwrap();
    assert_eq!(both["params"]["miss_duration"], 10.0);
    assert_eq!(both["params"]["false_alarm_duration"], 10.0);
    for key in ["miss", "false_alarm"] {
        assert!(both["params"].get(key).is_none(), "{key}");
    }

    // A fixed time after a correct response stays a schedule.
    let correct = translate("MTS(comparisons=2, consequence=FT10s, ITI=1s)").unwrap();
    assert_eq!(correct["params"]["consequence"]["type"], "FT");
}

#[test]
fn an_error_followed_by_a_fixed_time_is_never_reinforced() {
    let mut s =
        from_dsl_str("MTS(comparisons=2, consequence=EXT, incorrect=FT10s, ITI=5s)").unwrap();
    for step in 0..400 {
        let now = f64::from(step) * 0.5;
        let out = s.step(now, Some(&ResponseEvent::on("choice_0", now)));
        assert!(!out.unwrap().reinforced, "{now}");
    }
}

#[test]
fn other_time_schedules_after_an_error_are_rejected() {
    for schedule in [
        "VT10s",
        "RT10s",
        "FT10s TO(duration=5s, reset_on_response=false)",
        "VT10s ResponseCost(amount=1)",
        // A second-order schedule reinforces errors by the clock all the same.
        "FR2(FT10s)",
        "FT10s(FR2)",
        "FI30s(VT10s)",
    ] {
        for source in [
            format!("MTS(comparisons=2, consequence=CRF, incorrect={schedule}, ITI=1s)"),
            format!("GoNoGo(responseWindow=2s, consequence=CRF, incorrect={schedule}, falseAlarm=EXT, ITI=1s)"),
            format!("GoNoGo(responseWindow=2s, consequence=CRF, falseAlarm={schedule}, ITI=1s)"),
        ] {
            let err = translate(&source);
            assert!(matches!(err, Err(BridgeError::Config(_))), "{source}: {err:?}");
        }
    }
    // Schedules that reinforce errors by responses or intervals still do.
    for schedule in ["CRF", "RR5", "VR5", "VI30s", "FR2(FI5s)"] {
        let source = format!("MTS(comparisons=2, consequence=CRF, incorrect={schedule}, ITI=1s)");
        let spec = translate(&source).unwrap();
        assert!(spec["params"].get("incorrect").is_some(), "{source}");
    }
}
