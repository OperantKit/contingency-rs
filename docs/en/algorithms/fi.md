# FI — Fixed Interval

:jp: [日本語版](../../ja/algorithms/fi.md)

## References

Ferster, C. B., & Skinner, B. F. (1957). *Schedules of reinforcement*.
Appleton-Century-Crofts.

Catania, A. C., & Reynolds, G. S. (1968). A quantitative analysis of
the responding maintained by interval schedules of reinforcement.
*Journal of the Experimental Analysis of Behavior*, 11(3, Pt. 2),
327-383. https://doi.org/10.1901/jeab.1968.11-s327

## Mathematical definition

The first response emitted at or after `interval` time units since
construction (or since the previous reinforcer) is reinforced.
Responses during the interval do not reset the clock and are not
reinforced. Ticks (`event=None`) never reinforce — the schedule
requires a response.

Criterion (Swift original): `numOfResponses > previousNumOfResponses
AND elapsed >= interval`.

## State variables

| Name | Type | Purpose |
|---|---|---|
| `interval` | float (const) | Fixed interval length (`> 0`). |
| `arm_time` | float | Absolute time at which the next response can reinforce. Initialised to `interval`. |
| `last_now` | float? | Monotonic-time check. |

## Step pseudocode

```
fn step(now, event):
    check_monotonic(now, last_now)
    check_event_time(now, event)
    last_now = now
    if event is None:
        return Outcome::unreinforced()
    if now + TIME_TOL >= arm_time:
        arm_time = now + interval
        return Outcome::reinforced(Reinforcer { time: now })
    return Outcome::unreinforced()
```

## Reset semantics

- `arm_time = interval`
- `last_now = None`

## Edge cases

- `interval <= 0` raises `Config`.
- The initial `arm_time = interval` means the first interval is
  anchored at `t = 0`, **not** at the first step. A caller whose first
  step arrives at `now = 0` behaves identically to one whose first
  step arrives at `now = interval / 2`, provided the caller never
  presents a response before `interval`.
- Boundary equality: a response with `now == arm_time` reinforces
  (inclusive comparison with `TIME_TOL` slack).

## Interval origin and the duration of the reinforcer

`FI(interval, timing=..., reinforcer_duration=...)` sets where the next
interval is timed from. `VI`, `FT`, `VT` and `RT` take the same two
arguments. `RI` does not take them.

| `timing` | Next interval |
|---|---|
| `from_reinforcer` (default) | Begins when the reinforcer ends: `arm_time = now + reinforcer_duration + interval` (Catania & Reynolds, 1968). |
| `by_the_clock` | Is timed from the end of the preceding interval, during reinforcement too (Hearst, 1958). An opportunity that comes due while the reinforcer is presented can be taken as soon as it ends. Intervals that end while an earlier opportunity waits for a response are not queued. |

**Give the duration, or pass a `now` that leaves the reinforcers out.**
`reinforcer_duration` is 0 unless it is given, and the interval is then
timed from the *start* of the reinforcer. With 4 s of food and neither,
FI 10 leaves 6 s from the end of the food to the next reinforcer, and a
reinforcer longer than the interval leaves none. Do not do both: the time
would be left out twice.

With FI 10, a 4-s reinforcer and a response every second, reinforcers come
at 10, 24, 38, 52. Responses during the presentation are not reinforced.

In a compound:

- `Concurrent`, and `Interpolate` with a probe duration: only the
  schedule's own reinforcers stop its timer. A reinforcer from outside the
  compound stops the timers of all. A reinforcer held under the COD is
  presented, and stops the timer, when it is delivered.
- `Alternative`, `Conjunctive`: the compound's reinforcer counts once,
  whichever component delivered it.
- `Multiple`, `Chained`, `Tandem`, `Mixed`: a component that is entered
  waits only for what is left of the last reinforcer.
- `Multiple` and `Mixed` with a `reinforcer_duration` of their own stop the
  component for it. A component that has a duration as well does not leave
  the same reinforcer out again: it waits only for what its duration is
  longer.
- A link of `Chained` or `Tandem`, or a unit of `SecondOrder`, that ends
  without a reinforcer adds no reinforcer time.

Hearst, E. (1958). The behavioral effects of some temporally defined
schedules of reinforcement. *Journal of the Experimental Analysis of
Behavior*, 1(1), 45-55. https://doi.org/10.1901/jeab.1958.1-45

## LimitedHold hook

- `_arm_time` (read) — the currently armed expiry time.
- `_withdraw_and_rearm(now)` — sets `arm_time = now + interval`
  without emitting a reinforcer. Used by `LimitedHold` on window
  expiry.

## Determinism

Deterministic. No RNG.

## Divergence from Swift original

Swift computed elapsed time from a `ResponseEntity.milliseconds`
field. This port owns an absolute `arm_time` anchor so the elapsed
calculation is the subtraction `now - last_reinforcement`. The `>`
vs `>=` condition is preserved via the `TIME_TOL`-padded inclusive
comparison.
