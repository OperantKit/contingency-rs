# 装置とハードウェア・イン・ザ・ループ (HIL)

:gb: [English](../en/hil.md)

## `hw` モジュール

`hw` には、装置のインタフェースと、仮想の装置、シリアルポート接続があります。シリアルポート接続には `serial` 機能が要ります。

## `contingency-hil`

別のプロセスで動く仮想の装置です。機器なしでホストを試すときに、装置の代わりになります。スケジュールを動かして強化子を送るのはホストで、`contingency-hil` は反応を知らせ、強化子が終わったことを返します。メッセージは [装置との通信形式](apparatus-wire.md) のものです。

反応は、`response` メッセージを並べたファイルで渡します。`time` は `start` からの秒です。

```sh
printf '%s\n' '{"type":"response","time":0.5,"operandum":"left"}' '{"type":"response","time":1.2,"operandum":"left"}' > responses.jsonl
contingency-hil --operandum left --responses responses.jsonl
```

- 標準入力と標準出力で話します。`--port` を付けると、代わりに TCP で待ちます。1 セッションを終えると終了します。
- `--operandum`・`--channel`・`--stimulus` で、装置にある物の名前を決めます。ほかの名前を使ったメッセージには `error` を返します。
- `duration` の無い強化子は、すぐに終わります。
- スケジュールは受け取りません。動かすときは、ホストの側で `spec::from_spec` か [バインディング](bindings.md) から組み立てます。

## `contingency-hil-serial`

ホスト側の時間を測る道具です (`serial` 機能)。シリアル接続で機器に CRF を回し、機器が測った遅れの記録を受け取ります。オプションは `contingency-hil-serial --help` で見られます。
