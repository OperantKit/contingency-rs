# Schedules

:jp: [日本語版](../ja/schedules.md)

| Area | Contents |
|---|---|
| Simple schedules | FR, VR, RR, CRF, FI, VI, RI, FT, VT, RT, EXT, limited hold, response-reinforcer contingency (DeltaP) |
| Compound schedules | Concurrent (with COD, fixed-ratio changeover, direction-specific COD, punishment per operandum, of every changeover, or per changeover direction), Multiple, Mixed, Chained, Tandem, Alternative, Conjunctive, Interpolate, Overlay, second-order |
| Differential and progressive | DRO (resetting, momentary), DRL, DRH, percentile, Lag (variability), progressive ratio (arithmetic, geometric, Richardson–Roberts), adjusting, interlocking |
| Other procedures | Timeout, response cost, Sidman avoidance, discriminated avoidance, escape, matching-to-sample (with correction trials), go/no-go |
| Value generators | Fleshler–Hoffman (Fleshler & Hoffman, 1962) and the Hantula (1991) variant, in `helpers::fleshler_hoffman` |

[C, Python, WebAssembly, and Swift/Kotlin →](bindings.md)

## A concurrent schedule

Components are keyed by operandum, so add `indexmap = "2"` to `[dependencies]`.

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

**Variable schedules use the Fleshler–Hoffman (1962) progression,** and concurrent schedules apply the changeover delay (COD): the time after a switch between operanda (levers, keys) during which no response is reinforced. When reinforcers of several components fall on the same step, they are delivered one per step instead of being lost.

## Behavior shared with contingency-py

The behavior the two engines share (time tolerance 1e-9, when each schedule starts timing, how COD gates reinforcement, and so on) is listed in section 5 of [the Python–Rust correspondence](correspondence.md). The schedule interface is described in [protocol.md](protocol.md).

## References

- Fleshler, M., & Hoffman, H. S. (1962). A progression for generating variable-interval schedules. *Journal of the Experimental Analysis of Behavior*, 5(4), 529-530. https://doi.org/10.1901/jeab.1962.5-529
- Hantula, D. A. (1991). A simple BASIC program to generate values for variable-interval schedules of reinforcement. *Journal of Applied Behavior Analysis*, 24(4), 799-801. https://doi.org/10.1901/jaba.1991.24-799
