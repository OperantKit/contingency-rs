# Multiple / Chained / Tandem — sequence compounds

:jp: [日本語版](../../ja/algorithms/multiple-chained-tandem.md)

## References

Ferster, C. B., & Skinner, B. F. (1957). *Schedules of reinforcement*.
Appleton-Century-Crofts.

Kelleher, R. T., & Gollub, L. R. (1962). A review of positive
conditioned reinforcement. *JEAB*, 5(4 Suppl), 543-597.
https://doi.org/10.1901/jeab.1962.5-s543

Reynolds, G. S. (1961). Behavioral contrast. *JEAB*, 4(1), 57-71.
https://doi.org/10.1901/jeab.1961.4-57

## Shared definition

All three compose `N >= 2` component schedules and expose the same
`Schedule` protocol. They differ in what happens when the active
component reinforces.

**Inactive components are not stepped.** Only the active component
receives `step()` calls. Each component runs on its own clock, which
advances only while that component is active: the compound passes the
component its own time and maps the reinforcer time back. A newly
activated component's clock resumes **at the transition** (the step on
which the preceding component completed or reinforced), at the time it
had accumulated while active (0 on its first activation). Interval
schedules (FI, VI, RI) in a later component therefore count from the
transition, whether or not the caller steps between the transition and
the next response: "In tand FR 300 FI 5 a response is reinforced after
the lapse of 5 seconds, timed from the completion of 300 responses"
(Ferster & Skinner, 1957). Schedules that start their own clock (FT, VT,
RT, DRO) are told of the transition and count from it too, on their
first activation as on later ones: with one response per second,
`chain FR 5 FT 10` reinforces 10 s after every completion of the ratio.
The first
component at the start of a session is not entered by a transition, so
there FT, VT, RT and DRO start at their first step, as they do alone.

When an enclosing compound restarts the sequence at `now`
([protocol](../protocol.md)), the first component becomes active, every
clock goes back to 0, and the first component's clock runs from `now`.

## `Multiple` (`mult`)

Components take turns, each with its own S^D. Two settings decide how:

- **When the component changes.** By default, reinforcement on the
  active component delivers a primary reinforcer and makes the next
  component active from the next step. With `component_duration = d`,
  each component stays in force for `d` time units from the time it was
  entered, whatever reinforcers it delivers; the change takes effect at
  the end of the period even when no step falls on it, and a step
  exactly at the end belongs to the next component. Reynolds (1961,
  p. 58) ran 3 min of the first component followed by 3 min of the
  second; Ferster and Skinner (1957) also report changes every 4 min
  without respect to reinforcement. Periods count from time 0 (or from
  a restart by an enclosing compound), as the component clocks do.
- **Which component comes next.** By default the cyclic order (wrapping
  to 0 after the last). With the random order, each next component is
  drawn with equal probability from all components, the one just left
  included, so a component can follow itself; Ferster and Skinner (1957)
  define the components as alternating "usually at random". A seed pins
  the order and reset replays it. The first component is always
  component 0.

### State

| Name | Type |
|---|---|
| `components` | list[Schedule] |
| `stimuli` | list[str] (unique) |
| `active` | int (active index) |
| `last_now` | float? |
| `component_duration` | float? (time-based changes) |
| `period_origin`, `periods_ended` | float, int (time-based changes: periods end at `period_origin + k * d`) |
| `order` | cyclic, or random with a seeded generator |

### Step pseudocode

```
fn step(now, event):
    // monotonic + event validation
    if component_duration is d:
        while now >= (end = period_origin + (periods_ended + 1) * d):  // within TIME_TOL
            periods_ended += 1
            active = next()                    // clocks switch at `end`
    inner = components[active].step(now, event)
    stim = stimuli[active]
    meta = dict(inner.meta)
    meta["current_component"] = stim
    if inner.reinforced:
        if component_duration is None:
            active = next()
        return Outcome::reinforced_with_meta(inner.reinforcer, meta)
    return Outcome::unreinforced_with_meta(meta)
```

where `next()` is `(active + 1) mod N` in the cyclic order and a uniform
draw from `0..N` in the random order.

### Reset

- `active = 0`
- Reset every component.
- `last_now = None`
- `period_origin = 0`, `periods_ended = 0`; the random order starts again from its seed. An enclosing compound's restart at `now` sets `period_origin = now` and lets the random order go on.

## `Chained` (`chain`)

Sequential chain through components with distinct S^Ds. Non-terminal
completions are **conditioned** reinforcement: S^D changes but **no**
primary `Reinforcer` is delivered. Only the terminal (last) link
delivers primary reinforcement; after that, `active` cycles back to 0.

### Step pseudocode

```
fn step(now, event):
    inner = components[active].step(now, event)
    if inner.reinforced:
        if active == N - 1:        // terminal
            active = 0
            meta = dict(inner.meta)
            meta["current_component"] = stimuli[active]
            return Outcome::reinforced_with_meta(inner.reinforcer, meta)
        // non-terminal: conditioned reinforcement
        active += 1
        meta = dict(inner.meta)
        meta["current_component"] = stimuli[active]
        meta["chain_transition"] = true
        return Outcome::unreinforced_with_meta(meta)
    meta = dict(inner.meta)
    meta["current_component"] = stimuli[active]
    return Outcome::unreinforced_with_meta(meta)
```

### Reset

Same as `Multiple`.

## `Tandem` (`tand`)

Structurally identical to `Chained` but without distinctive S^Ds.
The subject receives no external cue on link transitions. `meta`
carries an **integer** `current_component` index rather than a
stimulus label.

### Step pseudocode

Identical to `Chained` except `meta["current_component"] = active`
(the integer index).

## Edge cases (all three)

- `< 2` components: `Config`.
- Stimulus labels must be unique and of the correct length (Multiple /
  Chained).
- `None` events still advance the wrapper's time bookkeeping but the
  active component decides whether to reinforce.
- `meta["chain_transition"]` is set on non-terminal completions in
  `Chained` / `Tandem` — useful for sessions recording link
  transitions.

## Determinism

Inherits component determinism. No RNG in the compound itself.

## Divergence from Swift original

No sequence compounds in the legacy Swift package. Multiple, Chained,
Tandem are new in `contingency-py`.
