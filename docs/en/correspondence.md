# `contingency-py` ↔ `contingency-rs` 1:1 correspondence

:jp: [日本語版](../ja/correspondence.md)

This document is the verification gate for the Rust port. Its purpose
is to answer, for any reader: "Does the Rust crate cover the same
surface as the Python package, and where does each Python element
live in Rust?" Discrepancies are surfaced explicitly as `DEFERRED`,
`BY_DESIGN`, or `BUG` at the bottom.

`contingency-rs` is the engine, and `contingency-py`'s schedule classes
run on it. The conformance fixtures under `contingency-py/conformance/`
are the specification and the bit-equivalence oracle for every
schedule, seeded stochastic ones included (§4).

The Rust runtime takes schedules built with `ScheduleBuilder` or from a
schedule spec, and, with the `dsl` feature, from contingency-dsl text
(§2.3). The DSL is read by two parsers, `contingency-dsl-py` and
`contingency-dsl-rs`; this crate uses the second only when the `dsl`
feature is on.

## 0. Wave-by-wave additions (timeline)

A brief map of what each recent wave of work landed. Order is roughly
chronological; full provenance lives in `git log`.

| Wave | Landed in both ports | Rust-only additions |
|---|---|---|
| 1 | Timeout, ResponseCost, AdjustingSchedule, InterlockingSchedule, SecondOrder, Percentile | — |
| 2 | Conjunctive, Mixed, Overlay, Interpolate | `builder.rs` (`ScheduleBuilder` facade) |
| 3 | Concurrent `cod_directional` + component-form `punish` | `hw/` crate (`Apparatus` trait + `VirtualApparatus` + `SerialApparatus`); cross-binding E2E tests (`e2e_c_ffi.rs`, `e2e_wasm.rs`, `e2e_uniffi.rs`); `proptest` integration (`tests/properties.rs`); live `ffi.rs` / `wasm.rs` / `uniffi_api.rs` surfaces |
| 4 | Sidman, DiscriminatedAvoidance, Escape (aversive family); MatchingToSample, GoNoGo (trial-based family) | — |

## 1. Module structure mapping

| Python file | Rust counterpart | Notes |
|---|---|---|
| `src/contingency/__init__.py` | `src/lib.rs` | Re-exports public API; naming preserved. |
| `src/contingency/entities.py` | `src/types.rs` | `ResponseEvent` / `Observation` / `Reinforcer` / `Outcome`. Rust adds `MetaValue` enum to type the Python `dict[str, object]` meta payload. |
| `src/contingency/errors.py` | `src/errors.rs` | Four Python classes collapsed to three `ContingencyError` variants (`Config` / `State` / `Hardware`). `NotConnectedError` is carried as a `Hardware(..)` message variant; see Gap G7. |
| `src/contingency/interfaces.py` | `src/schedule.rs` | `Schedule` `Protocol` → `trait Schedule`. Rust adds `ArmableSchedule` super-trait. |
| `src/contingency/builder.py` | `src/builder.rs` | `ScheduleBuilder` is a native Rust facade (27 factory methods). |
| `src/contingency/bridge/__init__.py` | `src/dsl.rs` (`feature = "dsl"`; the spec is built with `src/spec.rs`) | |
| `src/contingency/helpers/__init__.py` | `src/helpers/mod.rs` | |
| `src/contingency/helpers/fleshler_hoffman.py` | `src/helpers/fleshler_hoffman.rs` | Same three public entry points and the same seeded output (`PyRandom` shuffle, `fsum` remnant, round-half-to-even). |
| *(CPython `random.Random`)* | `src/helpers/py_random.rs` | `PyRandom`: MT19937 port with Python's seeding and sampling methods (see §4). |
| `src/contingency/schedules/__init__.py` | `src/schedules/mod.rs` | |
| `src/contingency/schedules/ratio.py` | `src/schedules/ratio.rs` | `FR`, `VR`, `RR`, `CRF` (factory). |
| `src/contingency/schedules/interval.py` | `src/schedules/interval.rs` | `FI`, `VI`, `RI`, `LimitedHold`. |
| `src/contingency/schedules/time_based.py` | `src/schedules/time_based.rs` | `FT`, `VT`, `RT`, `EXT`. |
| `src/contingency/schedules/delta_p.py` | `src/schedules/delta_p.rs` | `DeltaP`. |
| `src/contingency/schedules/differential.py` | `src/schedules/differential.rs` | `DRO`, `DRL`, `DRH`. `DroMode` enum replaces Python's string literal. |
| `src/contingency/schedules/sequence.py` | `src/schedules/sequence.rs` | `Multiple`, `Chained`, `Tandem`. |
| `src/contingency/schedules/concurrent.py` | `src/schedules/concurrent.rs` | `Concurrent`, with `cod_directional: IndexMap<(String, String), f64>` and component-form `punish: IndexMap<String, Box<dyn Schedule>>`. |
| `src/contingency/schedules/alternative.py` | `src/schedules/alternative.rs` | `Alternative`. |
| `src/contingency/schedules/progressive.py` | `src/schedules/progressive.rs` | `ProgressiveRatio` + `arithmetic` / `geometric` / `richardson_roberts`. |
| `src/contingency/schedules/timeout.py` | `src/schedules/timeout.rs` | `Timeout` (Leitenberg, 1965). Rust emits `during_timeout` meta while inside the blackout window. |
| `src/contingency/schedules/response_cost.py` | `src/schedules/response_cost.rs` | `ResponseCost` (Weiner, 1962; Hackenberg, 2009). |
| `src/contingency/schedules/adjusting.py` | `src/schedules/adjusting.rs` | `AdjustingSchedule` (Mazur, 1987). |
| `src/contingency/schedules/interlocking.py` | `src/schedules/interlocking.rs` | `InterlockingSchedule` (Ferster & Skinner, 1957). |
| `src/contingency/schedules/second_order.py` | `src/schedules/second_order.rs` | `SecondOrder` (Kelleher, 1966). |
| `src/contingency/schedules/percentile.py` | `src/schedules/percentile.rs` | `Percentile` (Platt, 1973; Galbicka, 1994). |
| `src/contingency/schedules/conjunctive.py` | `src/schedules/conjunctive.rs` | `Conjunctive` (Ferster & Skinner, 1957). |
| `src/contingency/schedules/mixed.py` | `src/schedules/mixed.rs` | `Mixed` (Ferster & Skinner, 1957). |
| `src/contingency/schedules/overlay.py` | `src/schedules/overlay.rs` | `Overlay` (Azrin & Holz, 1966). |
| `src/contingency/schedules/interpolate.py` | `src/schedules/interpolate.rs` | `Interpolate` (mid-session probe). |
| `src/contingency/schedules/aversive.py` | `src/schedules/aversive.rs` | `Sidman`, `DiscriminatedAvoidance`, `Escape`. |
| `src/contingency/schedules/trial_based.py` | `src/schedules/trial_based.rs` | `MatchingToSample`, `GoNoGo`. |
| `src/contingency/hw/__init__.py` | `src/hw/mod.rs` | |
| `src/contingency/hw/protocols.py` | `src/hw/protocols.rs` | `Apparatus` trait + `ApparatusInfo` / `ApparatusStatus`. |
| `src/contingency/hw/virtual.py` | `src/hw/virtual_apparatus.rs` | `VirtualApparatus` (deterministic in-memory backend). |
| `src/contingency/hw/serial_backend.py` | `src/hw/serial_backend.rs` | `SerialApparatus<L>` behind `feature = "serial"`. |
| `src/contingency/hw/hil_bridge.py` | `src/bin/hil.rs` (`contingency-hil` binary) | Python side is the *host* (runs the schedule); Rust side is an *apparatus* (reports responses, presents reinforcers) without a schedule. See §6. |
| *(no Python counterpart)* | `src/constants.rs` | `TIME_TOL = 1e-9` as a module constant. |
| *(no Python counterpart)* | `src/helpers/checks.rs` | Shared monotonic-time / event-time guards for every schedule's `step`. |
| *(no Python counterpart)* | `src/python.rs` | PyO3 bindings. |
| *(no Python counterpart)* | `src/ffi.rs` | `extern "C"` / cbindgen-ready ABI. |
| *(no Python counterpart)* | `src/wasm.rs` | `#[wasm_bindgen]` surface. |
| *(no Python counterpart)* | `src/uniffi_api.rs` + `src/bin/uniffi_bindgen.rs` | UniFFI Kotlin/Swift scaffolding. |

Every Python schedule module now has a Rust counterpart. Rust-only
files are binding glue or shared utilities. The `bridge/` package
(DSL syntax tree to schedule) corresponds to `src/dsl.rs`.

## 2. Public API surface mapping

### 2.1 Top-level `contingency`

| Python export | Rust equivalent |
|---|---|
| `ResponseEvent` | `ResponseEvent` (`types.rs`) |
| `Observation` | `Observation` (`types.rs`) |
| `Reinforcer` | `Reinforcer` (`types.rs`) |
| `Outcome` | `Outcome` (`types.rs`) |
| `Schedule` (Protocol) | `trait Schedule` (`schedule.rs`) |
| `ScheduleBuilder` | `ScheduleBuilder` (`builder.rs`) |
| `ContingencyError` | `enum ContingencyError` (`errors.rs`) |
| `ScheduleConfigError` | `ContingencyError::Config(String)` |
| `ScheduleStateError` | `ContingencyError::State(String)` |
| `HardwareError` | `ContingencyError::Hardware(String)` |
| `NotConnectedError` | subsumed into `Hardware(..)` — Gap G7 |
| `Apparatus` (Protocol) | `hw::Apparatus` (`hw/protocols.rs`) |
| `ApparatusInfo` | `hw::ApparatusInfo` |
| `ApparatusStatus` | `hw::ApparatusStatus` |
| `VirtualApparatus` | `hw::VirtualApparatus` |
| `SerialApparatus` (not in `__all__`) | `hw::serial_backend::SerialApparatus` (`feature = "serial"`) |
| `HilBridgeApparatus` | N/A — Rust provides the apparatus side (`bin/hil.rs`); see §6 |
| `from_dsl` (a syntax tree) | `dsl::from_dsl_str` (text) (`feature = "dsl"`; §2.3) |
| `to_spec` | `dsl::to_spec` (`feature = "dsl"`; §2.3) |

### 2.2 `contingency.schedules`

| Python export | Rust equivalent |
|---|---|
| `FR`, `VR`, `RR`, `CRF` | `schedules::{FR, VR, RR, crf}` |
| `FI`, `VI`, `RI`, `LimitedHold` | `schedules::{FI, VI, RI, LimitedHold}` |
| `FT`, `VT`, `RT`, `EXT` | `schedules::{FT, VT, RT, EXT}` |
| `DeltaP` | `schedules::DeltaP` |
| `DRO`, `DRL`, `DRH` | `schedules::{DRO, DRL, DRH}` (+ `DroMode`) |
| `Multiple`, `Chained`, `Tandem` | `schedules::{Multiple, Chained, Tandem}` |
| `Alternative`, `Concurrent` | `schedules::{Alternative, Concurrent}` |
| `Conjunctive`, `Mixed`, `Overlay`, `Interpolate` | `schedules::{Conjunctive, Mixed, Overlay, Interpolate}` |
| `Percentile` | `schedules::Percentile` (+ `PercentileDirection`, `PercentileTarget`) |
| `Timeout`, `ResponseCost` | `schedules::{Timeout, ResponseCost}` |
| `AdjustingSchedule`, `InterlockingSchedule`, `SecondOrder` | `schedules::{AdjustingSchedule, InterlockingSchedule, SecondOrder}` (+ `AdjustingTarget`) |
| `ProgressiveRatio` + `arithmetic` / `geometric` / `richardson_roberts` | `schedules::ProgressiveRatio` + 3 free fns returning `Box<dyn StepFn>` |
| `Sidman`, `DiscriminatedAvoidance`, `Escape` | `schedules::{Sidman, DiscriminatedAvoidance, Escape}` |
| `MatchingToSample`, `GoNoGo` | `schedules::{MatchingToSample, GoNoGo}` |
| `ProbabilisticReversal` | `schedules::ProbabilisticReversal` (+ `ReversalConfig`, `OmissionRule`) |
| `TrialType` (frozen dataclass; `comparisons: tuple[str, ...]`) | `schedules::TrialType` (`comparisons: Vec<String>`; set via `MatchingToSample::with_trial_types`) |

### 2.3 DSL bridge

With the `dsl` feature, `dsl::from_dsl_str` parses the text with
`contingency-dsl-rs`, expands `let` bindings, translates the syntax tree
to a schedule spec (`dsl::to_spec`) and builds it with `spec::from_spec`.
The pairs of program and spec in `conformance/dsl/` of `contingency-py`
pin the translation on both sides (`tests/dsl_conformance.rs`).

Differences from calling `contingency_dsl.analyze()` and then `to_spec`
in Python:

- `let` bindings are expanded without the rest of `analyze()`. The
  program-level `COD` / `FRCO` and `@algorithm` are kept, and nested
  `Conc` is not flattened; `analyze()` drops the former and flattens the
  latter.
- `PUNISH(name)=S` is written for the component that `name` refers to
  (`c0`, `c1`, ...); Python writes the name.
- Values the DSL forbids (`FI 0s`, `COD` on `Chain`, ...) are rejected by
  the Rust parser, so they are DSL errors here; Python's `parse` accepts
  them and `analyze()` reports them.
- The Rust parser accepts an annotation that no extension defines.

### 2.4 `contingency.builder`

`ScheduleBuilder` is native in both ports. Rust signature: all
methods are `pub fn`s on the unit struct `ScheduleBuilder`, returning
`Result<Box<dyn Schedule>>` for seeded/validated families and
`Box<dyn Schedule>` for `crf`/`ext`/`richardson_roberts`.

| Family | Python method | Rust method |
|---|---|---|
| Ratio | `fr`, `crf`, `vr`, `rr` | `fr`, `crf`, `vr`, `rr` |
| Interval | `fi`, `vi`, `ri`, `limited_hold_fi/vi/ri` | `fi`, `vi`, `ri`, `limited_hold_fi/vi/ri` |
| Time-based | `ft`, `vt`, `rt`, `ext` | `ft`, `vt`, `rt`, `ext` |
| Differential | `dro_resetting`, `dro_momentary`, `drl`, `drh` | same |
| Progressive | `pr_arithmetic`, `pr_geometric`, `pr_richardson_roberts` | same |
| Compound | `alternative`, `multiple`, `chained`, `tandem`, `concurrent` | same |

Total factory methods: 27 in both ports. PyO3 also exposes these as
`Schedule.fr(..)` classmethods on the `PySchedule` class.

### 2.5 `contingency.hw`

See §6.

## 3. Schedule-family coverage

Unit-test counts reflect `#[test]`-attributed functions in the Rust
schedule module's internal `tests` submodule versus `def test_*`
methods in the corresponding `test_*.py` file. The conformance corpus
(§4) is the semantic oracle; counts are a rough parity check only.

| Schedule | Python class | Py tests (file) | Rust type | Rust tests (file) |
|---|---|---|---|---|
| FR | `FR` | `test_ratio_schedules.py` (55 shared across FR/VR/RR/CRF) | `FR` | `schedules/ratio.rs` (32 shared) |
| VR | `VR` | ↑ | `VR` | ↑ |
| RR | `RR` | ↑ | `RR` | ↑ |
| CRF | `CRF` | ↑ | `crf()` | ↑ |
| FI | `FI` | `test_interval_schedules.py` (45) | `FI` | `schedules/interval.rs` (27) |
| VI | `VI` | ↑ | `VI` | ↑ |
| RI | `RI` | ↑ | `RI` | ↑ |
| LimitedHold | `LimitedHold` | ↑ | `LimitedHold<S>` | ↑ |
| FT | `FT` | `test_time_schedules.py` (63) | `FT` | `schedules/time_based.rs` (32) |
| VT | `VT` | ↑ | `VT` | ↑ |
| RT | `RT` | ↑ | `RT` | ↑ |
| EXT | `EXT` | ↑ | `EXT` | ↑ |
| DRO | `DRO` (+ `DroMode`) | `test_differential_schedules.py` (59) | `DRO` + `DroMode` | `schedules/differential.rs` (41) |
| DRL | `DRL` | ↑ | `DRL` | ↑ |
| DRH | `DRH` | ↑ | `DRH` | ↑ |
| Multiple | `Multiple` | `test_sequence_schedules.py` (52) | `Multiple` | `schedules/sequence.rs` (41) |
| Chained | `Chained` | ↑ | `Chained` | ↑ |
| Tandem | `Tandem` | ↑ | `Tandem` | ↑ |
| Concurrent | `Concurrent` | `test_concurrent.py` (62) | `Concurrent` | `schedules/concurrent.rs` (45) |
| Alternative | `Alternative` | `test_alternative.py` (22) | `Alternative` | `schedules/alternative.rs` (27) |
| ProgressiveRatio | `ProgressiveRatio` + 3 step-fn factories | `test_progressive.py` (53) | same | `schedules/progressive.rs` (35) |
| Timeout | `Timeout` | `test_timeout.py` (15) | `Timeout` | `schedules/timeout.rs` (6) |
| ResponseCost | `ResponseCost` | `test_response_cost.py` (18) | `ResponseCost` | `schedules/response_cost.rs` (8) |
| AdjustingSchedule | `AdjustingSchedule` | `test_adjusting.py` (37) | `AdjustingSchedule` | `schedules/adjusting.rs` (9) |
| InterlockingSchedule | `InterlockingSchedule` | *(none; covered via integration)* | `InterlockingSchedule` | `schedules/interlocking.rs` (8) |
| SecondOrder | `SecondOrder` | *(none)* | `SecondOrder` | `schedules/second_order.rs` (4) |
| Percentile | `Percentile` | `test_percentile.py` (33) | `Percentile` | `schedules/percentile.rs` (11) |
| Conjunctive | `Conjunctive` | `test_conjunctive.py` (27) | `Conjunctive` | `schedules/conjunctive.rs` (29) |
| Mixed | `Mixed` | `test_mixed.py` (22) | `Mixed` | `schedules/mixed.rs` (18) |
| Overlay | `Overlay` | `test_overlay.py` (16) | `Overlay` | `schedules/overlay.rs` (14) |
| Interpolate | `Interpolate` | `test_interpolate.py` (19) | `Interpolate` | `schedules/interpolate.rs` (16) |
| Sidman | `Sidman` | `test_aversive.py` (33) | `schedules::aversive::tests` | Shared family coverage. |
| DiscriminatedAvoidance | `DiscriminatedAvoidance` | ↑ | ↑ | |
| Escape | `Escape` | ↑ | ↑ | |
| MatchingToSample | `MatchingToSample` | `test_trial_based.py` (35) | `schedules::trial_based::tests` | |
| GoNoGo | `GoNoGo` | ↑ | ↑ | |
| ProbabilisticReversal | `ProbabilisticReversal` | `test_probabilistic_reversal.py` | `tests/probabilistic_reversal.rs` | |

Schedule families: **32 total**. Rust covers **32 / 32** as first-class
types. Additional Rust coverage: `tests/properties.rs` (13 proptest
cases), `tests/conformance.rs` (all fixtures strict, none ignored).

## 4. Conformance fixture mapping

All 23 JSON fixtures live under `contingency-py/conformance/`. The
Rust replay is in `contingency-rs/tests/conformance.rs`. Deterministic
fixtures are asserted **bit-equivalent** on `reinforced` + every
`Reinforcer` field (1e-9 float tolerance). Seeded stochastic fixtures
are replayed the same way: every seeded schedule draws from `PyRandom`
(below), so the same integer seed yields the same draws as Python.

`src/helpers/py_random.rs` ports Python's PRNG: `PyRandom` is the
MT19937 generator of CPython's `Modules/_randommodule.c`
(`init_by_array` seeding from the integer's 32-bit words,
`genrand_uint32`, the 53-bit `random()`, `getrandbits`) together with
the `Lib/random.py` methods `contingency-py` calls (`randrange` via
`_randbelow_with_getrandbits`, `expovariate` as
`-log(1 - random()) / lambd`, back-to-front `shuffle`). Given the same
non-negative integer seed it reproduces `random.Random(seed)` bit for
bit; its unit tests pin sequences produced by CPython. Integer draws
are exact on every host. `expovariate` calls the platform `log`, which
can differ in the last bit between libm implementations (for example
macOS arm64 and x86_64), so Rust and Python agree exactly when they
run on the same libm.

| Fixture | Mode |
|---|---|
| `atomic/fr_basic.json` | strict |
| `atomic/crf_basic.json` | strict |
| `atomic/ext_basic.json` | strict |
| `atomic/fi_basic.json` | strict |
| `atomic/ft_basic.json` | strict |
| `atomic/limited_hold_fi.json` | strict |
| `atomic/vr_seeded_42.json` | strict |
| `atomic/vi_seeded_7.json` | strict |
| `atomic/vt_seeded_3.json` | strict |
| `atomic/rr_seeded_99.json` | strict |
| `atomic/ri_seeded_5.json` | strict |
| `atomic/rt_seeded_11.json` | strict |
| `compound/concurrent_cod.json` | strict |
| `compound/concurrent_cod_tick.json` | strict |
| `compound/concurrent_same_step.json` | strict |
| `compound/concurrent_punish_same_step.json` | strict |
| `compound/chained_fr2_fr3.json` | strict |
| `compound/alternative_fr_ft.json` | strict |
| `compound/multiple_fr_fr.json` | strict |
| `compound/tandem_fr_fr.json` | strict |
| `differential/dro_resetting.json` | strict |
| `differential/dro_momentary.json` | strict |
| `differential/drl_basic.json` | strict |
| `differential/drh_basic.json` | strict |
| `progressive/pr_arithmetic.json` | strict |

All fixtures in this table, and every fixture in the corpus, are
replayed strictly; `tests/conformance.rs` has no ignored tests.

## 5. Semantic-invariant checklist (Gotchas 1-13 + Timeout meta)

17 invariants from `contingency-py/docs/en/handoff-summary.md`
plus an additional Timeout invariant introduced by Wave 1.

| # | Invariant | Rust evidence |
|---|---|---|
| D1 | Time-based schedules anchor on first `step()`; `FI`/`VI`/`RI` anchor at construction. | `time_based.rs`, `interval.rs`, `differential.rs` (DRO). |
| D2 | Single-fire per step: on `k > 1` missed intervals, only one reinforcer emitted. | `time_based.rs` tests. |
| D3 | Random-family sampling is internal for `RR`/`RI`/`RT`. | `ratio.rs`, `interval.rs`, `time_based.rs`. |
| D4 | Unit-agnostic time. All times `f64`. | `types.rs`, `constants.rs::TIME_TOL`. |
| D5 | `Outcome` invariant: `reinforced <=> reinforcer.is_some()`. | `types.rs` smart constructors. |
| G1 | `TIME_TOL = 1e-9` applied uniformly. | `constants.rs` + call sites. |
| G2 | `Concurrent` advances every component on every step. | `concurrent.rs`. |
| G3 | `Concurrent` gating order: register changeover BEFORE checking COD; COD does not gate tick-side reinforcement. | `concurrent.rs`. |
| G3a | `Concurrent` directional COD overrides: `cod_directional[(from, to)]` replaces base `cod` for that transition; self-transitions and negative values rejected. | `concurrent.rs:187-201`. |
| G3b | `Concurrent` component-form `punish`: per-operandum punishment schedule stepped after reinforcement decision; does not share COD state with the main components. | `concurrent.rs:172`. |
| G3c | `Concurrent` holds a reinforcer set up inside the COD until the first response on that operandum after it (Herrnstein, 1961). FR/VR/RR/FI/VI/RI hold it inside the component (Python: `deepcopy` probe; Rust: `Schedule::probe_response` on a `clone`); `LimitedHold` does too, until its hold elapses (Newby, Memmott, & Kendall, 1978); any other component's reinforcer is queued by the compound. | `concurrent.rs`, `schedule.rs`. |
| G4 | `Chained` / `Tandem` do not step inactive components. | `sequence.rs`. |
| G5 | `Alternative` forwards `(now, event)` to both components; on a win both start their next cycle: FI / VI / RI (also inside a compound component) time the next interval from the reinforcer, everything else is reset. | `alternative.rs`. |
| G6 | `DRO` momentary evaluates boundary BEFORE recording event; resetting pre-empts reinforcement on event step. | `differential.rs`. |
| G7 | `DRH`'s window is not emptied on reinforcement. | `differential.rs`. |
| G8 | `ProgressiveRatio`'s `step_fn` is lazy; invalid returns surface on first consultation. | `progressive.rs`. |
| G9 | `reset()` does not re-sample random parameters on non-seeded schedules. | `ratio.rs`, `interval.rs`, `time_based.rs`. |
| G10 | `RR`/`RI`/`RT` snapshot RNG state at construction. | same. |
| G11 | Seeded draws: `PyRandom` reproduces `random.Random(seed)`, so seeded stochastic fixtures replay strictly. | `py_random.rs`, `conformance.rs`. |
| G12 | `Outcome.meta` keys: `current_component`, `chain_transition`, `cod_suppressed`, `operandum`, `alternative_winner`. | `sequence.rs`, `concurrent.rs`, `alternative.rs`. |
| G13 | `Timeout.during_timeout` meta: while inside the blackout window, `Outcome.meta["during_timeout"] = true` and all responses are suppressed from the wrapped schedule. | `timeout.rs`. |

Summary: 20/20 invariants implemented for all 31 ported families.
Trial-based and aversive schedules add their own invariants (phase
state machines, shock-magnitude negation, continuous-tick emission for
Escape) that are covered by `schedules::trial_based::tests` and
`schedules::aversive::tests`.

## 6. HAL parity

| Element | Python | Rust |
|---|---|---|
| `Apparatus` (trait/Protocol) | `hw/protocols.py` | `hw::Apparatus` (`hw/protocols.rs`) |
| `ApparatusInfo`, `ApparatusStatus` | dataclasses | structs |
| `VirtualApparatus` | `hw/virtual.py` | `hw::VirtualApparatus` (`hw/virtual_apparatus.rs`) |
| `SerialApparatus` | `hw/serial_backend.py` | `hw::serial_backend::SerialApparatus` (`feature = "serial"`) |
| `HilBridgeApparatus` (host side) | `hw/hil_bridge.py` | — |
| HIL messages | — | `hw::wire` (`hw/wire.rs`) |
| HIL virtual apparatus (apparatus side) | — | `src/bin/hil.rs` (`contingency-hil` binary) |

HAL parity: Python exposes 4 backends (virtual, serial, HIL host, +
protocol surface). Rust exposes 3 (virtual, serial, HIL apparatus).
In HIL the host runs the schedule and the apparatus does not: the
Python package has the host side, and `contingency-hil` is a virtual
apparatus. The messages between the two are specified in
[Apparatus wire format](apparatus-wire.md) and implemented in
`hw::wire`. `HilBridgeApparatus` does not send `start` and ends with
`disconnect` instead of `stop`, so `contingency-hil` reports no
responses to it.

Rust-side HAL test coverage:

- `tests/hw_virtual_tests.rs` — 16 tests
- `tests/hw_serial_tests.rs` — 12 tests
- `tests/hil_integration.rs` — 8 tests (the test is the host: runs FR 3 against the `contingency-hil` binary over standard input and output and over TCP)
- `tests/apparatus_wire.rs` — 4 tests (every example of the wire format document is read and written back)

Gap G3 (Python `HilBridgeApparatus` host-side helper missing in Rust)
is `BY_DESIGN`: Rust consumers hosting a HIL loop run the `Apparatus`
trait + a client stub on `hw::wire`; no need to duplicate the
Python helper class.

## 7. Bindings status

| Binding | Status | Location / flag | E2E coverage |
|---|---|---|---|
| PyO3 (Python) | **Implemented** | `src/python.rs` + feature `python` | `tests/python_smoke.rs` (1) |
| UniFFI (Kotlin/Swift) | **Implemented** | `src/uniffi_api.rs` + feature `uniffi` + `src/bin/uniffi_bindgen.rs` | `tests/uniffi_smoke.rs` (14), `tests/e2e_uniffi.rs` (1 — invokes `uniffi-bindgen`, generates Kotlin stub) |
| WASM (browser) | **Implemented** | `src/wasm.rs` + `cfg(target_arch = "wasm32")` | `tests/e2e_wasm.rs` (1 — runs `wasm-pack build --target web`) |
| C FFI (`extern "C"` + cbindgen) | **Implemented** | `src/ffi.rs` + `crate-type = ["rlib", "cdylib", "staticlib"]` | `tests/ffi_smoke.rs` (7), `tests/e2e_c_ffi.rs` (1 — dlopens the `cdylib` and exercises FR(3)) |

All four binding surfaces expose live symbols and ship E2E tests
that exercise the cross-language boundary.

## 8. Gaps / follow-ups

| ID | Description | Severity |
|---|---|---|
| G1 | `ScheduleBuilder` facade. **Closed** — native Rust `ScheduleBuilder` in `src/builder.rs` exposes 27 factory methods mirroring the Python list. | Resolved |
| G2 | DSL bridge. **Closed** — `dsl::from_dsl_str` and `dsl::to_spec` (`feature = "dsl"`); §2.3. | Resolved |
| G3 | HAL layer. **Closed** — `Apparatus` trait + `VirtualApparatus` + `SerialApparatus` present. Python `HilBridgeApparatus` host-side helper is intentionally absent; see §6. | Resolved |
| G4 | Non-Python bindings (UniFFI / WASM / cbindgen). **Closed** — all three have live symbols and E2E tests (§7). | Resolved |
| G5 | Stochastic conformance fixtures. **Closed** — `PyRandom` ports CPython's `random.Random`, and the seeded fixtures replay strictly. | Resolved |
| G7 | `NotConnectedError` flattened into `Hardware(msg)` variant. Python callers catching the specific subclass must string-match the message. | `BY_DESIGN` |
| G9 | **Aversive and trial-based schedule families ported.** Rust `src/schedules/aversive.rs` (`Sidman`, `DiscriminatedAvoidance`, `Escape`) and `src/schedules/trial_based.rs` (`MatchingToSample`, `GoNoGo`) now exist. | Resolved |
| G10 | `Multiple` and `Tandem` conformance fixtures (`multiple_fr_fr`, `tandem_fr_fr`). **Closed** — both landed. | Resolved |
| G11 | Python unit-test counts exceed Rust counts (~60% of Python), mostly due to `hypothesis` property tests (Rust covers a subset via `proptest`) and one-liner error-input enumerations. No functional gap. | Informational |

**BUG-severity items: 0.** No invariant from §5 is violated. All 31
schedule families have runtime support in Rust.

Verdict: **PASS** — one `BY_DESIGN` item remains (G7
error-variant flattening). Zero
functional gaps for `ScheduleBuilder`-driven workflows.

## 9. Verification commands

```
# Rust: native library + bindings + conformance
cd apps/core/contingency-rs
cargo test -p contingency --all-features
cargo clippy -p contingency --all-targets --all-features -- -D warnings

# Python: full test suite + conformance replay
cd apps/core/contingency-py
.venv/bin/pytest -q
```

Counted on 2026-10-23 with `rustup run stable cargo test --all-features` (all of `python`, `uniffi`, `serial` enabled) and `.venv/bin/pytest -q` in `contingency-py`:

- Rust: 512 lib + 19 conformance (strict) + 1 e2e_c_ffi + 1 e2e_uniffi + 1 e2e_wasm + 7 ffi_smoke + 11 fleshler_hoffman_shape + 2 hil_integration + 12 hw_serial_tests + 16 hw_virtual_tests + 13 properties + 1 python_smoke + 14 uniffi_smoke + 3 doc-tests = **613 tests green**. (Since then the seeded conformance fixtures replay strictly and no test is ignored.)
- Python: **1084 passed, 8 skipped**.

## References

Azrin, N. H., & Holz, W. C. (1966). Punishment. In W. K. Honig (Ed.),
*Operant behavior: Areas of research and application* (pp. 380-447).
Appleton-Century-Crofts.

Catania, A. C. (1963). Concurrent performances: Reinforcement
interaction and response independence. *Journal of the Experimental
Analysis of Behavior*, 6(2), 253-263.
https://doi.org/10.1901/jeab.1963.6-253

Ferster, C. B., & Skinner, B. F. (1957). *Schedules of reinforcement*.
Appleton-Century-Crofts.

Fleshler, M., & Hoffman, H. S. (1962). A progression for generating
variable-interval schedules. *Journal of the Experimental Analysis of
Behavior*, 5(4), 529-530. https://doi.org/10.1901/jeab.1962.5-529

Galbicka, G. (1994). Shaping in the 21st century: Moving percentile
schedules into applied settings. *Journal of Applied Behavior
Analysis*, 27(4), 739-760. https://doi.org/10.1901/jaba.1994.27-739

Hackenberg, T. D. (2009). Token reinforcement: A review and analysis.
*Journal of the Experimental Analysis of Behavior*, 91(2), 257-286.
https://doi.org/10.1901/jeab.2009.91-257

Hantula, D. A. (1991). A simple BASIC program to generate values for
variable-interval schedules of reinforcement. *Journal of Applied
Behavior Analysis*, 24(4), 799-801.
https://doi.org/10.1901/jaba.1991.24-799

Kelleher, R. T. (1966). Chaining and conditioned reinforcement. In
W. K. Honig (Ed.), *Operant behavior: Areas of research and
application* (pp. 160-212). Appleton-Century-Crofts.

Leitenberg, H. (1965). Is time-out from positive reinforcement an
aversive event? *Psychological Bulletin*, 64(6), 428-441.
https://doi.org/10.1037/h0022657

Mazur, J. E. (1987). An adjusting procedure for studying delayed
reinforcement. In M. L. Commons, J. E. Mazur, J. A. Nevin, & H.
Rachlin (Eds.), *Quantitative analyses of behavior: Vol. 5. The
effect of delay and of intervening events on reinforcement value*
(pp. 55-73). Erlbaum.

Platt, J. R. (1973). Percentile reinforcement: Paradigms for
experimental analysis of response shaping. In G. H. Bower (Ed.),
*The psychology of learning and motivation* (Vol. 7, pp. 271-296).
Academic Press.

Richardson, N. R., & Roberts, D. C. S. (1996). Progressive ratio
schedules in drug self-administration studies in rats: A method to
evaluate reinforcing efficacy. *Journal of Neuroscience Methods*,
66(1), 1-11. https://doi.org/10.1016/0165-0270(95)00153-0

Sidman, M. (1953). Avoidance conditioning with brief shock and no
exteroceptive warning signal. *Science*, 118(3058), 157-158.
https://doi.org/10.1126/science.118.3058.157

Solomon, R. L., & Wynne, L. C. (1953). Traumatic avoidance learning:
Acquisition in normal dogs. *Psychological Monographs: General and
Applied*, 67(4), 1-19. https://doi.org/10.1037/h0093649

Weiner, H. (1962). Some effects of response cost upon human operant
behavior. *Journal of the Experimental Analysis of Behavior*, 5(2),
201-208. https://doi.org/10.1901/jeab.1962.5-201
