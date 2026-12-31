# Apparatus wire format

:jp: [日本語版](../ja/apparatus-wire.md)

The messages between a program that runs a session (the *host*) and a program that stands for the apparatus (the *apparatus*). The host runs the schedule. The apparatus reports responses, presents reinforcers and switches stimuli; it does not know the schedule.

`hw::wire` has the messages as Rust types. `contingency-hil` is an apparatus that speaks this format ([HIL](hil.md)).

This is not the format of the serial line between a host and a microcontroller.

## Lines

- One JSON object per line, in UTF-8, ended by `\n`. The key `type` says which message it is.
- The format does not depend on what carries it. Two streams of lines are enough: the standard input and output of a child process, or a TCP socket.
- A receiver ignores keys it does not know and messages whose `type` it does not know.
- A receiver skips a line that it cannot read and goes on with the next one. An apparatus also reports the line with `error`.
- Operanda, reinforcer channels and stimuli are named by strings. Both sides are set up with the same names; the format does not send a list of them.

## Host to apparatus

```jsonl
{"type":"start","session_id":"s1"}
{"type":"reinforcer","time":4.0,"operandum":"left","channel":"food","duration":3.0,"magnitude":1.0,"label":"SR+"}
{"type":"reinforcer","time":9.5,"channel":"food"}
{"type":"stimulus","time":0.0,"stimulus":"house_light","on":true}
{"type":"stop"}
```

| `type` | Key | | Meaning |
|---|---|---|---|
| `start` | `session_id` | optional | Begin a session. The apparatus answers with `ready` and reports responses from then on. |
| `reinforcer` | `time` | required | Present a reinforcer now. `time` is when the host decided it. |
| | `channel` | required | The device that presents it, such as a feeder. |
| | `duration` | optional | How long to present it, in seconds, 0 or more. Without it the apparatus uses its own setting. |
| | `operandum` | optional | The operandum that the reinforcer belongs to. |
| | `magnitude` | optional | `Reinforcer::magnitude` of the schedule. 1.0 without it. |
| | `label` | optional | `Reinforcer::label` of the schedule. `SR+` without it. |
| `stimulus` | `time`, `stimulus`, `on` | required | Switch a stimulus on (`true`) or off (`false`). |
| `stop` | | | End the session. |

## Apparatus to host

```jsonl
{"type":"ready","time":0.0}
{"type":"response","time":1.25,"operandum":"left"}
{"type":"reinforcer_done","time":7.0,"channel":"food"}
{"type":"error","message":"unknown reinforcer channel: \"water\""}
```

| `type` | Key | | Meaning |
|---|---|---|---|
| `ready` | `time` | required | The apparatus has started. |
| `response` | `time`, `operandum` | required | A response on an operandum. |
| `reinforcer_done` | `time`, `channel` | required | The presentation of a reinforcer is over. |
| `error` | `message` | required | The apparatus could not do what a line asked. The session goes on. |

The apparatus answers each `reinforcer` with one `reinforcer_done` when its presentation is over, or with `error` if it cannot present it. When `stop` comes first, neither is sent.

## Time

`time` is in seconds on the clock of the side that sends the message. The two clocks have different zero points, and no message aligns them. A host that steps a schedule on its own clock takes the moment at which it reads a `response` as the time of the response, and keeps `time` as a record: a line arrives after the response it reports, so `time` can lie before a step that the schedule has already made.

## End of a session

After `stop` the apparatus switches its outputs off and closes its stream. When the host closes its stream without `stop`, the apparatus does the same.
