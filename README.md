# contingency-rs

:jp: [日本語版 README](README.ja.md)

**An execution engine for contingencies of reinforcement.**

A schedule of reinforcement is implemented as a state machine that takes a sequence of times and responses and returns decisions to reinforce. Sessions of `operantkit-py` and `operantkit` rest on these decisions. Rust, C, Swift, Kotlin, Python, and WebAssembly call one and the same implementation.

```text
step : (state, time, response?) → (state′, outcome)
```

## Guarantees

| Property | Statement |
|---|---|
| **Determinism** | A schedule with a fixed seed returns the same outcomes for the same sequence of inputs. |
| **External time** | The engine holds no clock. Time is an input, and real-time experiments and simulations obey the same semantics. |
| **Consistent input** | A time that runs backward, or a response time that differs from `now`, is an error and yields no decision. |
| **One decision per step** | Each `step` returns one outcome. It carries at most one reinforcer, whose time equals `now`. |
| **Restoration** | `reset` returns a schedule with a fixed seed to its state at construction. |
| **Conformance** | Decisions are checked against every case of a [conformance suite](https://github.com/OperantKit/contingency-py/tree/main/conformance) kept apart from the implementation. |

The full contract is set out in the [Schedule Protocol](docs/en/protocol.md).

## Composition

A composition of schedules is itself a schedule. Concurrent, chained, multiple, and alternative schedules have the same `step` as their components, and can be components in turn.

| Family | Schedules |
|---|---|
| Ratio, interval, and time | FR, VR, RR, FI, VI, RI, FT, VT, RT, EXT |
| Differential and progressive | DRO, DRL, DRH, percentile, Lag, progressive ratio, adjusting, interlocking |
| Compositions | concurrent (with a changeover delay), multiple, mixed, chained, tandem, alternative, conjunctive, interpolated, overlay, second-order |
| Aversive control | Sidman avoidance, discriminated avoidance, escape, response cost, timeout |
| Discrete trials | matching-to-sample, go/no-go |

[Definitions and parameters](docs/en/schedules.md)

## Interface

```rust
use contingency::{ResponseEvent, ScheduleBuilder};

fn main() -> contingency::Result<()> {
    let mut schedule = ScheduleBuilder::fr(3)?;

    assert!(!schedule.step(1.0, Some(&ResponseEvent::new(1.0)))?.reinforced);
    assert!(!schedule.step(2.0, Some(&ResponseEvent::new(2.0)))?.reinforced);
    assert!(!schedule.step(2.5, None)?.reinforced); // time passes without a response
    assert!(schedule.step(3.0, Some(&ResponseEvent::new(3.0)))?.reinforced);

    assert!(schedule.step(1.0, None).is_err()); // time runs backward
    Ok(())
}
```

The `dsl` feature constructs a schedule from a [contingency-dsl](https://github.com/OperantKit/contingency-dsl) expression.

```rust,ignore
let mut schedule = contingency::dsl::from_dsl_str("Alt(FR 20, FI 60-s)")?;
```

## Installation

Rust 1.85 or newer is required. The crate is not on crates.io.

```toml
[dependencies]
contingency = { git = "https://github.com/OperantKit/contingency-rs", features = ["dsl"] }
```

| Target | Route |
|---|---|
| C, Swift, Kotlin, WebAssembly | [Bindings](docs/en/bindings.md) |
| Python | [contingency-py](https://github.com/OperantKit/contingency-py) |
| jsPsych | [Plugin](jspsych/README.md) (FR, VI, CRF, and EXT) |
| Microcontrollers | `--no-default-features` builds the core as `no_std`. It needs `alloc` and explicit seeds. |

## Performance

One decision takes about 0.1 microseconds for `FR 5` and about 0.6 microseconds for `Mult(Chain(FR 5, FI 30-s), EXT)`: the mean of one million calls to `step`, in a release build on an Apple M1.

## Scope

- Timing accuracy is not guaranteed. It is set by the clock and the apparatus that supply the time.
- Running a session, device input and output, and recording lie outside this crate.
- Untrusted input must not be passed to the `dsl` feature. An expression with a very large number can exhaust memory. [Limits in detail](docs/en/bindings.md#limits-of-the-dsl-feature)
- The API is not stable.

## Position

| Layer | Package |
|---|---|
| Parsing expressions | [contingency-dsl-rs](https://github.com/OperantKit/contingency-dsl-rs) |
| **Deciding reinforcement** | **contingency-rs** |
| Running sessions | [experiment-core-rs](https://github.com/OperantKit/experiment-core-rs) |
| Recording | [session-recorder-rs](https://github.com/OperantKit/session-recorder-rs) |

## Verification

The conformance suite belongs to contingency-py. Clone it next to this repository.

```sh
git clone https://github.com/OperantKit/contingency-rs
git clone https://github.com/OperantKit/contingency-py
cd contingency-rs
cargo test
```

## Documents

- [Schedule Protocol](docs/en/protocol.md)
- [Correspondence with contingency-py](docs/en/correspondence.md)
- [HIL and serial devices](docs/en/hil.md)
- [Apparatus wire format](docs/en/apparatus-wire.md)
- [Notes for AI coding agents](AGENTS.md)

MIT License. [LICENSE](LICENSE)
