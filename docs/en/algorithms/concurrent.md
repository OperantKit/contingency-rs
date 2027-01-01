# Concurrent — compound with Changeover Delay / Ratio

:jp: [日本語版](../../ja/algorithms/concurrent.md)

## References

Catania, A. C. (1963). Concurrent performances: Reinforcement
interaction and response independence. *Journal of the Experimental
Analysis of Behavior*, 6(2), 253-263.
https://doi.org/10.1901/jeab.1963.6-253

Dreyfus, L. R., DePorto-Callan, D., & Pesillo, S. A. (1993). Changeover
contingencies and choice on concurrent schedules. *Animal Learning &
Behavior*, 21(3), 203-213. https://doi.org/10.3758/BF03197983

Herrnstein, R. J. (1961). Relative and absolute strength of response
as a function of frequency of reinforcement. *JEAB*, 4(3), 267-272.
https://doi.org/10.1901/jeab.1961.4-267

Newby, W., Memmott, J., & Kendall, S. B. (1978). Effects of a limited
hold on changeovers maintained by concurrent interval schedules of
reinforcement. *The Psychological Record*, 28(3), 445-453.
https://doi.org/10.1007/BF03394556

Pliskoff, S. S., & Fetterman, J. G. (1981). Undermatching and
overmatching: The fixed-ratio changeover requirement. *Journal of the
Experimental Analysis of Behavior*, 36(1), 21-27.
https://doi.org/10.1901/jeab.1981.36-21

## Mathematical definition

A `Concurrent` schedule presents `k >= 2` component schedules on
distinct operanda. Responses with `event.operandum == key` are routed
to `components[key]`; all other components receive a tick at the same
`now`.

### Changeover Delay (COD)

When the subject switches from operandum A to B, no response on the
new operandum is reinforced for `cod` time units after the switch.
The timer anchors on the switching response and re-anchors on every
subsequent confirmed switch.

A reinforcer that B's component sets up during the COD is **held**,
not lost. It is delivered by the first response on B after the COD
ends, and B's component does not start its next interval (or ratio)
until that delivery. Switching away from B during the COD keeps the
reinforcer on B. This is the procedure of Herrnstein (1961): no
response was reinforced within 1.5 s of a changeover, and the
programmed reinforcer stayed available until collected. The hold does
not affect reinforcers that other components produce on their ticks.

A `LimitedHold` component keeps its own deadline: the hold runs on
during the COD. If it elapses before the COD ends, the reinforcer is
withdrawn and the next interval starts, as when no response is made.
If the COD ends first, the first response in what is left of the
window is reinforced. Newby, Memmott, and Kendall (1978) combined a
limited hold with a COD in this way: under the limited hold a
reinforcer stayed available only for the duration of the hold. A
`LimitedHold` nested inside another compound does not follow this
rule; its reinforcer is queued like that of any other nested compound.

### Reinforcers that fall on the same step

The components run independently, so several can produce a reinforcer
on one step, while an `Outcome` carries one. None is lost:

- A reinforcer of the response, a punisher, or the net of the two
  takes the step.
- The reinforcers other components produced on their ticks are queued
  and delivered one per step, oldest first (those of one step in
  insertion order), by the next steps that have no such outcome. The
  reinforcer carries the time of the step that delivers it.
- The producing component does not wait for the delivery: its next
  cycle starts when the reinforcer is due.

A caller that wants the next one without letting time pass can step
again with the same `now` and no event. A reinforcer still queued when
the session ends is not delivered, and `reset` or `restart` discards
the queue: an enclosing `Alternative` or `Conjunctive` restarts its
components at each reinforcer it delivers. If components keep producing more
than one reinforcer per step, the queue grows.

### Fixed-Ratio Changeover (FRCO)

With `frco > 0`, a switch only *counts* as a changeover after `frco`
consecutive responses on the new operandum. The COD timer arms only
on the `frco`-th such response. Responses `1..frco-1` are not
reinforced and do not reach the component: it is stepped with a tick,
so they do not count toward its ratio, and a reinforcer it has set up
waits. The `frco`-th response reaches the component and can be
reinforced, so `frco = 1` is the same as no requirement (Pliskoff &
Fetterman, 1981, p. 25). A response on any other operandum breaks the
run: with three or more operanda, the responses on one new operandum do
not count toward a switch to another. A punisher of the operandum
receives every response on it, and a reinforcer that time produces is
delivered as on any other step.

The published procedure has one main key and a separate changeover key.
The ratio is responded on the changeover key, the schedules stop during
it, and the first response on the main key after it can be reinforced
(Dreyfus, DePorto-Callan, & Pesillo, 1993; Pliskoff & Fetterman, 1981).
It does not say how to count with one operandum per schedule. Two things
are choices of this implementation: the ratio is counted on the new
operandum and includes the response that can be reinforced, and the
clocks of the components go on during the ratio.

## State variables

| Name | Type | Purpose |
|---|---|---|
| `components` | dict[str, Schedule] | Component schedules by operandum key. |
| `cod` | float (const) | COD duration (`>= 0`; `0` disables). |
| `frco` | int (const) | FRCO threshold (`>= 0`; `0` disables). |
| `last_operandum` | str? | Operandum of the most recent **confirmed** response. |
| `switch_time` | float? | Time of the last confirmed changeover (for COD). |
| `new_operandum` | str? | Operandum of the FRCO streak in progress. |
| `consecutive_new_count` | int | Running count during a FRCO streak. |
| `pending` | dict[str, list[Reinforcer]] | Reinforcers held by the compound per operandum, oldest first (components other than FR/VR/RR/FI/VI/RI/LimitedHold). |
| `deferred` | list[Outcome] | Tick-side reinforcers not delivered yet, oldest first. |
| `last_now` | float? | Monotonic-time check. |

## Step pseudocode

```
fn step(now, event):
    check_monotonic(last_now, now)
    check_event_time(now, event)
    if event is not None and event.operandum not in components:
        raise Config(...)
    last_now = now

    if event is None:
        // Pure tick: advance every component; no changeover logic.
        advance_components(now, None, gated=false)
        return deferred.pop_first() or Outcome()

    operandum = event.operandum

    // Register changeover state BEFORE gating: the changeover
    // response itself is subject to the COD it opens.
    register_event(operandum, now)
    gated = cod_active(operandum, now)
    // One of the FRCO run before the last: every component gets a tick.
    counting = new_operandum is not None

    outcome, held = advance_components(now, None if counting else event, gated)
    if not gated and not counting:
        outcome = deliver_pending(operandum, now, outcome)

    if a punisher fires:
        // Alone, or as the net with `outcome`; `deferred` waits.
        return punisher outcome

    if held:
        // The reinforcer stays set up on the component. A tick-side
        // reinforcer is still delivered.
        if deferred is not empty:
            return deferred.pop_first() with meta["cod_suppressed"] = true
        // Otherwise meta records that this response was not
        // reinforced because of the COD.
        return Outcome::unreinforced_with_meta({
            "cod_suppressed": true, "operandum": operandum,
        })
    if outcome.reinforced:
        return outcome
    return deferred.pop_first() or outcome
```

Every reinforced outcome has `meta["operandum"]`: the key of the
component that produced the reinforcer. It need not be the operandum of
the last response, because time can complete a component: in
`Conc(Tand(FR 1, FT 5), FR 5)` a reinforcer that the left component set
up belongs to the left even after a response on the right.

### `advance_components(now, event, gated)`

Sets the reinforcer time of everything in `deferred` to `now`, then
steps every component with `(now, None)` except the matched one, which
gets `(now, event)`. When `gated`, the matched component is stepped
through `step_gated` instead. A reinforced outcome of any other
component joins the back of `deferred`. Returns `(outcome, held)`:
`outcome` is the matched component's (empty without an event), and
`held` is `true` iff `step_gated` held a reinforcer on the matched
component.

Rationale: a time-based component (FT/VT/RT) that fires on a pure
tick must not be silently dropped just because an event arrived on
another operandum.

### `step_gated(component, now, event)`

```
if component is FR | VR | RR | FI | VI | RI | LimitedHold:
    probe = deep_copy(component)
    if probe.step(now, event).reinforced:
        component.step(now, None)  // tick only: reinforcer stays set up
        return Outcome(), held=true
    return component.step(now, event), held=false

out = component.step(now, event)
if out.reinforced:
    pending[event.operandum].push(out.reinforcer)
    return Outcome(), held=true
return out, held=false
```

For ratio and interval schedules the response is tried on a copy
first. If it would reinforce, the real component sees only a time
tick, so an interval schedule stays armed and a ratio schedule stays
one response short of its requirement; the first response after the
COD then completes it, and the next interval or ratio starts there. A
response that would not reinforce is applied to the real component,
so responses inside the COD still count toward a ratio. A
`LimitedHold` that receives the time tick checks its deadline on it, so
its window closes on time.

Any other component (FT/VT/RT, DRO/DRL/DRH, nested compounds) can
reinforce on a tick or needs to see every response, so withholding
the response would lose the reinforcer or corrupt the component. The
response is applied as usual and the reinforcer is queued in
`pending`; the component's own next cycle starts at once.

In the Rust port the type test is `Schedule::probe_response`: FR, VR,
RR, FI, VI and RI return `Some(would_reinforce)` by stepping a `clone`
of themselves, `LimitedHold` returns the answer of the schedule it
wraps, or `Some(false)` once the window has closed, and every other
schedule (including user-defined schedules, and a `LimitedHold` over a
user-defined schedule without a probe) returns the default `None` and
takes the queue path. `pending` is an `IndexMap<String, VecDeque<Reinforcer>>`.

### `deliver_pending(operandum, now, outcome)`

Called after `advance_components` for an ungated response. If
`pending[operandum]` is empty, returns `outcome`. Otherwise a
reinforcer the component produced on this response joins the back of
the queue, and the oldest one is delivered with `time = now`, so each
response delivers at most one reinforcer. `reset()` clears `pending`.

### `register_event(operandum, now)`

- First response ever (`last_operandum is None`): record operandum,
  reset streak. Not a changeover.
- `operandum == last_operandum`: reset the streak
  (`new_operandum = None`, `consecutive_new_count = 0`).
- `operandum != last_operandum`:
  - if `frco == 0`: set `switch_time = now`,
    `last_operandum = operandum`, reset streak. Immediate changeover.
  - if `frco > 0`: if `operandum != new_operandum`, start a new streak
    (`new_operandum = operandum`, `consecutive_new_count = 0`). Then
    increment `consecutive_new_count`. When it reaches `frco`, confirm
    the changeover (set `switch_time = now`,
    `last_operandum = operandum`, reset streak).

### `cod_active(operandum, now)`

Returns `True` iff:

- `cod > 0`
- `switch_time is not None`
- `operandum == last_operandum` (gating applies only to the operandum
  we have switched **to**)
- `(now - switch_time) < cod - TIME_TOL`

## Reset semantics

- `component.reset()` for every component.
- `last_operandum = None`
- `switch_time = None`
- `new_operandum = None`
- `consecutive_new_count = 0`
- `last_now = None`
- `pending = {}`
- `deferred = []`

`restart(now, reinforced)` does the same with `component.restart` in
place of `component.reset`, for the components and the punishment
schedules.

## Edge cases

- `< 2` components: `Config`.
- Negative `cod` or `frco`: `Config`.
- Unknown operandum in event: `Config`. The rejected response leaves
  the clock, the streak and the components as they were. (A schedule
  around this one has already taken the step when the error reaches it.)
- **Gating order**: the changeover response is covered by the COD
  window it opens. Switching to a new operandum and earning a
  reinforcer on the same response holds that reinforcer until the
  first response after the COD.
- **Tick-side reinforcement is never gated.** If a response on A and
  a timer-fired reinforcer on B land on the same `step()` call, B's
  reinforcer is not COD-gated. It joins the back of `deferred` and is
  delivered on that step if nothing is ahead of it and the response is
  neither reinforced nor punished, and on a later one otherwise.
- **Several components due on the same tick**: they join `deferred` in
  insertion order, and each step free for it delivers the oldest.

## Directional COD

Per-direction COD overrides are supported via `cod_directional`,
which maps `(from_operandum, to_operandum)` → seconds. When a
matching transition occurs, the directional value replaces the base
`cod` for that switch only. Self-transitions and negative values are
rejected at construction (`Config` error). The base `cod` continues
to apply to any direction not present in the map.

In the Rust port this is `cod_directional: IndexMap<(String, String), f64>`
on `Concurrent`. The Python port exposes it as a
`dict[tuple[str, str], float]` keyword argument.

## Component-form punishment

`punish: dict[str, Schedule]` (Rust:
`IndexMap<String, Box<dyn Schedule>>`) attaches a per-operandum
punishment schedule that is stepped after the reinforcement decision.
Punishment schedules do **not** share COD state with the main
components. Negative-magnitude reinforcers (`label="SR-"`) emitted by
these sub-schedules surface in the returned `Outcome` as the active
reinforcer. If the response is reinforced on the same step, the outcome
carries the net magnitude; a reinforcer another component produced on
its tick is delivered on a later step.

## Determinism

Inherits the determinism of its components. No RNG in the compound
itself. The probe in `step_gated` is a copy, so a discarded probe
does not advance the real component's RNG.

## Divergence from Swift original

No concurrent schedule in the legacy Swift package. This compound is
new in both ports.
