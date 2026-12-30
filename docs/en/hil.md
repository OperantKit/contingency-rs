# Apparatus and hardware-in-the-loop

:jp: [日本語版](../ja/hil.md)

## The `hw` module

`hw` has an apparatus interface with a virtual backend and a serial-port backend. The serial backend needs the `serial` feature.

## `contingency-hil`

A TCP server for a test rig. It takes responses as newline-delimited JSON, runs a schedule, and sends reinforcers back. The schedule is given as a JSON spec and built by `spec::from_spec`, so every schedule of [Schedules](schedules.md) can run on it. For the options, run `contingency-hil --help`.

- It drops `stimulus` messages, and it ignores `reinforcer` messages sent by the host.
- It advances the schedule only when a `response` message arrives. Nothing on the wire tells it that time has passed, so a reinforcer that a time-based schedule (FT, VT, RT, and similar) would deliver between responses is not sent.

## `contingency-hil-serial`

A tool for host-side timing runs (`serial` feature). It runs CRF on a serial device through the serial backend and fetches the device's latency report. For the options, run `contingency-hil-serial --help`.
