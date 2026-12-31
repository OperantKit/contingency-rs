# 装置との通信形式

:gb: [English](../en/apparatus-wire.md)

セッションを動かすプログラム (*ホスト*) と、装置の役をするプログラム (*装置*) のあいだのメッセージです。スケジュールを動かすのはホストです。装置は、反応を知らせ、強化子を提示し、刺激を切り替えます。スケジュールのことは知りません。

`hw::wire` に、メッセージの Rust の型があります。`contingency-hil` は、この形式で話す装置です ([HIL](hil.md))。

ホストとマイコンをつなぐシリアルの線の形式ではありません。

## 行

- 1 行に JSON オブジェクトを 1 つ、UTF-8 で書き、`\n` で終えます。どのメッセージかは、キー `type` で分かります。
- 何で運ぶかには依りません。行の流れが 2 本あれば足ります。子プロセスの標準入力と標準出力でも、TCP ソケットでも同じです。
- 受け取る側は、知らないキーと、知らない `type` のメッセージを無視します。
- 受け取る側は、読めない行を飛ばして次の行へ進みます。装置は、その行を `error` でも知らせます。
- オペランダム・強化子の出口 (チャネル)・刺激は、文字列の名前で表します。両側に同じ名前を設定しておきます。名前の一覧を送るメッセージはありません。

## ホストから装置へ

```jsonl
{"type":"start","session_id":"s1"}
{"type":"reinforcer","time":4.0,"operandum":"left","channel":"food","duration":3.0,"magnitude":1.0,"label":"SR+"}
{"type":"reinforcer","time":9.5,"channel":"food"}
{"type":"stimulus","time":0.0,"stimulus":"house_light","on":true}
{"type":"stop"}
```

| `type` | キー | | 意味 |
|---|---|---|---|
| `start` | `session_id` | 省略可 | セッションを始めます。装置は `ready` を返し、そこから反応を知らせます。 |
| `reinforcer` | `time` | 必須 | 強化子を今提示します。`time` は、ホストが決めた時刻です。 |
| | `channel` | 必須 | 提示する機器 (給餌器など)。 |
| | `duration` | 省略可 | 提示する長さ (秒、0 以上)。省くと、装置の側の設定を使います。 |
| | `operandum` | 省略可 | その強化子が属するオペランダム。 |
| | `magnitude` | 省略可 | スケジュールの `Reinforcer::magnitude`。省くと 1.0。 |
| | `label` | 省略可 | スケジュールの `Reinforcer::label`。省くと `SR+`。 |
| `stimulus` | `time`・`stimulus`・`on` | 必須 | 刺激を出します (`true`)、または消します (`false`)。 |
| `stop` | | | セッションを終えます。 |

## 装置からホストへ

```jsonl
{"type":"ready","time":0.0}
{"type":"response","time":1.25,"operandum":"left"}
{"type":"reinforcer_done","time":7.0,"channel":"food"}
{"type":"error","message":"unknown reinforcer channel: \"water\""}
```

| `type` | キー | | 意味 |
|---|---|---|---|
| `ready` | `time` | 必須 | 装置が始まりました。 |
| `response` | `time`・`operandum` | 必須 | オペランダムへの反応。 |
| `reinforcer_done` | `time`・`channel` | 必須 | 強化子の提示が終わりました。 |
| `error` | `message` | 必須 | 行で頼まれたことができませんでした。セッションは続きます。 |

装置は、`reinforcer` 1 つごとに、提示が終わったときに `reinforcer_done` を 1 つ返します。提示できないときは `error` を返します。先に `stop` が来たときは、どちらも送りません。

## 時刻

`time` は、メッセージを送る側の時計の秒です。2 つの時計は原点が違い、それを合わせるメッセージはありません。自分の時計でスケジュールを進めるホストは、`response` を読んだ瞬間を反応の時刻にし、`time` は記録として残します。行は反応より後に届くので、`time` が、スケジュールがもう進んだ時刻より前になることがあるからです。

## セッションの終わり

`stop` を受け取ると、装置は出力を切り、流れを閉じます。ホストが `stop` を送らずに流れを閉じたときも、同じことをします。
