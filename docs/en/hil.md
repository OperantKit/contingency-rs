# Apparatus and hardware-in-the-loop

:jp: [日本語版](../ja/hil.md)

## The `hw` module

`hw` has an apparatus interface with a virtual backend and a serial-port backend. The serial backend needs the `serial` feature.

## `contingency-hil`

A virtual apparatus in its own process. It stands for the apparatus when you try out a host without hardware. The host runs the schedule and sends the reinforcers; `contingency-hil` reports responses and says when a reinforcer is over. The messages are those of the [apparatus wire format](apparatus-wire.md).

Responses come from a file of `response` messages, whose `time` is in seconds from `start`:

```sh
printf '%s\n' '{"type":"response","time":0.5,"operandum":"left"}' '{"type":"response","time":1.2,"operandum":"left"}' > responses.jsonl
contingency-hil --operandum left --responses responses.jsonl
```

- It talks over standard input and output. With `--port` it listens on TCP instead. It serves one session and exits.
- `--operandum`, `--channel` and `--stimulus` name what the apparatus has. A message that uses another name is answered with `error`.
- A reinforcer without `duration` is over at once.
- It takes no schedule. To run one, build it with `spec::from_spec` or a [binding](bindings.md) in the host.

## `contingency-hil-serial`

A tool for host-side timing runs (`serial` feature). It runs CRF on a serial device through the serial backend and fetches the device's latency report. For the options, run `contingency-hil-serial --help`.
