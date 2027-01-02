# Alternative — whichever-first binary compound

> :jp: [日本語版](../../ja/algorithms/alternative.md)

## Reference

Ferster, C. B., & Skinner, B. F. (1957). *Schedules of reinforcement*.
Appleton-Century-Crofts.

## Mathematical definition

A binary compound of two component schedules. On every step, the
same `(now, event)` is forwarded to **both** components. If either
returns a reinforced outcome, both components start their next cycle
and the reinforced outcome is surfaced with
`meta["alternative_winner"] ∈ {"first", "second"}`.

If both would reinforce on the same step, **first wins**; both still
start their next cycle.

## State variables

| Name | Type |
|---|---|
| `first` | Schedule |
| `second` | Schedule |
| `last_now` | float? |

## Step pseudocode

```
fn step(now, event):
    // monotonic + event validation
    first_outcome = first.step(now, event)
    second_outcome = second.step(now, event)

    if first_outcome.reinforced:
        first.restart(now, first_outcome.reinforced)
        second.restart(now, second_outcome.reinforced)
        return Outcome::reinforced_with_meta(
            first_outcome.reinforcer,
            {"alternative_winner": "first"})
    if second_outcome.reinforced:
        first.restart(now, first_outcome.reinforced)
        second.restart(now, second_outcome.reinforced)
        return Outcome::reinforced_with_meta(
            second_outcome.reinforcer,
            {"alternative_winner": "second"})
    return Outcome::unreinforced()
```

## After a reinforcer

`restart(now, reinforced)` starts a component's next cycle at the
reinforcer:

- FI, VI, RI, with or without a limited hold: the next interval is timed
  from `now`, whichever component delivered the reinforcer ("measured
  from the preceding reinforcement", Ferster & Skinner, 1957, chapter 2).
  VI and RI take the next interval of their series. A component that
  itself reinforced drew it on that step, so no second one is drawn.
- VR takes the next ratio of its series and counts it from the reinforcer
  ("a random series of ratios", chapter 2). RR goes on with its draws.
- FT, VT and RT time the next interval from the reinforcer too, VT and RT
  the next one of their series.
- DeltaP goes on with its draws and times its next cycle from `now`. A
  response on the step of the reinforcer counts in that cycle only when
  DeltaP itself reinforced; otherwise it earned the reinforcer.
- Progressive ratio: its own reinforcer raises the requirement; after a
  reinforcer of the other component the requirement stays. Either way the
  count starts again from the reinforcer.
- Sidman: the next shock comes the shock-shock interval after the
  reinforcer, or the response-shock interval after it if there was a
  response on that step. A reinforced response postpones the shock too.
- DiscriminatedAvoidance: the trial ends, and the inter-trial interval runs
  from the reinforcer.
- Escape: its own shocks do not change the trial. A reinforcer of the other
  component ends the trial, and the inter-trial interval runs from it.
- Compounds (the list is in [protocol](../protocol.md)): they return to
  their post-construction state, with the same done to the schedules
  inside them. `Multiple`, `Mixed`, `Chained` and `Tandem` go
  back to their first component, whose clock runs from `now`.
- Lag keeps the completed units it compares with and drops the responses of
  a unit left open.
- Every other schedule: `reset()`.

## Reset semantics

- `first.reset()`, `second.reset()`, `last_now = None`.

## Edge cases

- Strictly binary. Use left-associative nesting for 3+ components:
  `Alternative(Alternative(a, b), c)` (mirrors the DSL bridge's
  behaviour).
- Both components are stepped on every call regardless of which (if
  any) will win — this is essential so that a response-based and a
  time-based component can race correctly.
- After a win, both components start their next cycle from the
  reinforcer.

## Determinism

Inherits component determinism.

## Divergence from Swift original

No Alternative in the legacy Swift package.
