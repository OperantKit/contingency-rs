# contingency-rs

:jp: [日本語版 README](README.ja.md)

contingency-rs is the OperantKit reinforcement-schedule engine, written in Rust: given a schedule such as FR 5 or a concurrent VI VI, and the responses as they happen, it decides when a reinforcer is delivered. Use it when the program that runs your chamber or task is not written in Python: a Rust or C controller, a browser experiment (WebAssembly, with a [jsPsych](https://www.jspsych.org/) plugin), a Swift or Kotlin app, or a hardware-in-the-loop (HIL) test rig. Within [OperantKit](https://github.com/OperantKit) it is the engine: the conformance fixtures in the `conformance/` directory of [contingency-py](https://github.com/OperantKit/contingency-py) are the specification, this crate replays them, and contingency-py's Python classes run on this crate.

- **Checked against the conformance fixtures.** This crate is the engine; the fixtures kept in contingency-py are the specification. `tests/conformance.rs` replays every fixture, including the seeded ones; the seeded draws match because the crate ports CPython's `random.Random`. contingency-py's schedule classes run on this crate.
- **Variable schedules use the Fleshler–Hoffman (1962) progression,** and concurrent schedules apply the changeover delay (COD): the time after a switch between operanda (levers, keys) during which no response is reinforced. When reinforcers of several components fall on the same step, they are delivered one per step instead of being lost.
- **One engine for several hosts:** Rust, C, Python, WebAssembly, and Swift/Kotlin call the same schedule code.

Notes for AI coding agents are in [AGENTS.md](AGENTS.md).

## Installation

The crate (named `contingency`) is not on crates.io. Add it to your `Cargo.toml` as a git dependency; `indexmap` is needed to key the components of a concurrent schedule. Building it needs Rust 1.85 or newer; older toolchains stop while reading the manifest of a dependency.

```toml
[dependencies]
contingency = { git = "https://github.com/OperantKit/contingency-rs" }
indexmap = "2"
```

## Example

A concurrent VI 30-s VI 60-s schedule with a 2-s COD, driven by a simulated subject that responds every 0.5 s and switches operanda every 10 s for 10 minutes:

```rust
use contingency::{ResponseEvent, ScheduleBuilder};
use indexmap::IndexMap;

fn main() -> contingency::Result<()> {
    // Conc VI 30-s VI 60-s, COD 2 s; Fleshler-Hoffman intervals (n = 12) with fixed seeds.
    let mut components = IndexMap::new();
    components.insert("left".to_string(), ScheduleBuilder::vi(30.0, 12, Some(42))?);
    components.insert("right".to_string(), ScheduleBuilder::vi(60.0, 12, Some(7))?);
    let mut schedule = ScheduleBuilder::concurrent(components, 2.0, 0)?;

    // Simulated subject: one response every 0.5 s, switching operanda every 10 s, for 10 min.
    let (mut left, mut right) = (0, 0);
    for i in 1..=1200 {
        let now = i as f64 * 0.5;
        let operandum = if (i / 20) % 2 == 0 { "left" } else { "right" };
        let outcome = schedule.step(now, Some(&ResponseEvent::on(operandum, now)))?;
        if outcome.reinforced {
            if operandum == "left" { left += 1 } else { right += 1 }
        }
    }
    println!("left={left} right={right}"); // left=16 right=8 — identical on every run, and to contingency-py with the same seeds
    assert_eq!((left, right), (16, 8));
    Ok(())
}
```

`schedule.step(now, event)` advances the clock to `now`; `event` is `Some(&ResponseEvent)` for a response or `None` for the passage of time, and `outcome.reinforced` says whether a reinforcer is delivered at `now`.

## What is included

| Area | Contents |
|---|---|
| Simple schedules | FR, VR, RR, CRF, FI, VI, RI, FT, VT, RT, EXT, limited hold, response-reinforcer contingency (DeltaP) |
| Compound schedules | Concurrent (with COD, fixed-ratio changeover, direction-specific COD, punishment per operandum, of every changeover, or per changeover direction), Multiple, Mixed, Chained, Tandem, Alternative, Conjunctive, Interpolate, Overlay, second-order |
| Differential and progressive | DRO (resetting, momentary), DRL, DRH, percentile, Lag (variability), progressive ratio (arithmetic, geometric, Richardson–Roberts), adjusting, interlocking |
| Other procedures | Timeout, response cost, Sidman avoidance, discriminated avoidance, escape, matching-to-sample (with correction trials), go/no-go |
| Value generators | Fleshler–Hoffman (Fleshler & Hoffman, 1962) and the Hantula (1991) variant, in `helpers::fleshler_hoffman` |
| Hardware abstraction layer (`hw`) | An apparatus interface with a virtual backend and a serial-port backend (`serial` feature) |
| HIL bridge | The `contingency-hil` binary: a TCP server that takes responses as newline-delimited JSON, runs a schedule, and sends reinforcers back. The schedule is given as a JSON spec and built by `spec::from_spec`, so every schedule in this table can run on it (`contingency-hil --help`) |
| Serial HIL runner | The `contingency-hil-serial` binary (`serial` feature): runs CRF on a serial device through the serial backend and fetches the device's latency report, for host-side timing runs (`contingency-hil-serial --help`) |
| Bindings | C (`include/contingency.h`, generated by cbindgen), Python (`python` feature, module `contingency_core`; `maturin develop` builds it into the active virtual environment), WebAssembly (`wasm32` target), Swift/Kotlin (`uniffi` feature). Every binding also takes a schedule spec and builds it with `spec::from_spec` (`opk_from_spec`, `contingency_core.from_spec` with a dict or a JSON string, `Schedule.fromSpec`, `UniffiSchedule.fromSpec`), so every schedule in this table can be built through them. With the `dsl` feature they also take contingency-dsl text (see below). The Python `Outcome`, `Reinforcer`, and `ResponseEvent` take the same constructor arguments and defaults as in contingency-py; `tests/python/` holds the pytest suite and a `contingency-conformance run` adapter |
| jsPsych plugin | [`jspsych/`](jspsych/README.md): runs FR, VI, CRF, or EXT for one trial in the browser |

Cargo features: `python`, `uniffi`, `serial`, `dsl`; none is on by default.

With the `dsl` feature, `dsl::from_dsl_str` builds a schedule from [contingency-dsl](https://github.com/OperantKit/contingency-dsl) text, parsed by [contingency-dsl-rs](https://github.com/OperantKit/contingency-dsl-rs); times are in seconds. `dsl::spec_from_dsl_str` returns the schedule spec of a text, and `dsl::to_spec` that of a syntax tree. An annotation that no extension defines is ignored; `dsl::check_annotations` rejects it. The components of a `Conc` are the operanda `c0`, `c1`, and so on. An `@algorithm` line fixes the seed:

```toml
[dependencies]
contingency = { git = "https://github.com/OperantKit/contingency-rs", features = ["dsl"] }
```

```rust,ignore
use contingency::dsl::from_dsl_str;

let schedule = from_dsl_str("@algorithm(\"fleshler-hoffman\", n=12, seed=42)\nConc(VI 30-s, VI 60-s, COD=2-s)")?;
```

The bindings take the same text when the library is built with the `dsl` feature:

| Host | Call | Rejected text |
|---|---|---|
| C | `opk_from_dsl("FR 5")`; define `CONTINGENCY_DSL` before including `contingency.h` | NULL; message in `opk_last_error_message` |
| Python | `contingency_core.from_dsl("FR 5")` or `Schedule.from_dsl`; build with `maturin develop --features python,dsl` | `ValueError` |
| WebAssembly | `Schedule.fromDsl("FR 5")`; build with `wasm-pack build --target web -- --features dsl` | throws `Error` |
| Swift/Kotlin | `UniffiSchedule.fromDsl` with `--features uniffi,dsl` | `Config` error |

The behavior the two engines share (time tolerance 1e-9, when each schedule starts timing, how COD gates reinforcement, and so on) is listed in section 5 of [the Python–Rust correspondence](docs/en/correspondence.md). The schedule interface is described in [protocol.md](docs/en/protocol.md).

## Limitations

- Not on crates.io; the API can still change.
- The `dsl` feature needs `std`. `dsl::from_dsl_str` takes one schedule (with its `let` bindings and declarations), not a phase sequence, and returns an error for what the engine does not run (for example a blackout between components) and for nested wrappers inside `PUNISH` (for example `(FR5 ResponseCost(amount=2)) ResponseCost(amount=3)`). It also rejects a program nested deeper than 32 levels (`dsl::MAX_DEPTH`; an `Alt` or `Conj` of *n* components counts as *n* - 1 levels) and one of more than 100,000 schedules, wrappers included, once `let` and `Repeat` are written out (`dsl::MAX_SCHEDULES`). An unoptimized build needs about 1.5 MB of stack for the deepest program it accepts; a release build about 130 KB. A very large `window` of `Pctl` or `n` of `@algorithm` is not limited and can exhaust memory, which ends the host process; do not pass text from untrusted sources.
- `contingency-hil` drops `stimulus` messages, and it ignores `reinforcer` messages sent by the host.
- `contingency-hil` advances the schedule only when a `response` message arrives. Nothing on the wire tells it that time has passed, so a reinforcer that a time-based schedule (FT, VT, RT, and similar) would deliver between responses is not sent.
- The jsPsych plugin supports FR, VI, CRF, and EXT only.

## Development

```sh
git clone https://github.com/OperantKit/contingency-rs
git clone https://github.com/OperantKit/contingency-py   # the conformance tests read ../contingency-py/conformance/
cd contingency-rs
cargo test
```

The Rust code blocks in both READMEs run as doctests (`cargo test --doc`).

## References

- Fleshler, M., & Hoffman, H. S. (1962). A progression for generating variable-interval schedules. *Journal of the Experimental Analysis of Behavior*, 5(4), 529-530. https://doi.org/10.1901/jeab.1962.5-529
- Hantula, D. A. (1991). A simple BASIC program to generate values for variable-interval schedules of reinforcement. *Journal of Applied Behavior Analysis*, 24(4), 799-801. https://doi.org/10.1901/jaba.1991.24-799

## License

MIT. See [LICENSE](LICENSE).
