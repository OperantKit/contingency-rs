# ほかの言語から呼ぶ

:gb: [English](../en/bindings.md)

| 言語 | build のしかた | spec から組み立てる関数 |
|---|---|---|
| C | ヘッダは `include/contingency.h` (cbindgen で生成) | `opk_from_spec` |
| Python | `python` 機能。`maturin develop` で、今の仮想環境にモジュール `contingency_core` が入る | `contingency_core.from_spec` (dict か JSON の文字列) |
| WebAssembly | `wasm32` ターゲット | `Schedule.fromSpec` |
| Swift/Kotlin | `uniffi` 機能 | `UniffiSchedule.fromSpec` |

[スケジュール](schedules.md) にあるものは、どれも spec から組み立てられます。`dsl` 機能を有効にすると、4 つとも contingency-dsl の文字列も受け取ります (下を参照)。

Python の `Outcome`・`Reinforcer`・`ResponseEvent` は、contingency-py と同じ引数と既定値で作れます。`tests/python/` に pytest のテストと `contingency-conformance run` 用のアダプタがあります。

Cargo の機能 (feature) は `python`・`uniffi`・`serial`・`dsl` で、既定ではどれも無効です。

## contingency-dsl の文字列

`dsl` 機能を有効にすると、`dsl::from_dsl_str` が [contingency-dsl](https://github.com/OperantKit/contingency-dsl) の文字列からスケジュールを組み立てます。文字列を読むのは [contingency-dsl-rs](https://github.com/OperantKit/contingency-dsl-rs) で、時間の単位は秒です。文字列をスケジュールの spec に変えるのは `dsl::spec_from_dsl_str`、構文木を変えるのは `dsl::to_spec` です。どの拡張も定めていない注釈は無視します。`dsl::check_annotations` はそれをエラーにします。`Conc` の成分のオペランダムは `c0`・`c1`・… になります。シードは `@algorithm` の行で決めます。

```toml
[dependencies]
contingency = { git = "https://github.com/OperantKit/contingency-rs", features = ["dsl"] }
```

```rust,ignore
use contingency::dsl::from_dsl_str;

let schedule = from_dsl_str("@algorithm(\"fleshler-hoffman\", n=12, seed=42)\nConc(VI 30-s, VI 60-s, COD=2-s)")?;
```

文字列にシードが無いと、値は毎回変わります。`dsl::from_dsl_str_seeded` は、こうした値に使うシードを受け取ります。文字列全体の外側に `@algorithm` で書いたのと同じ働きで、使われたかどうかも返します。文字列に書いたシードが優先します。

```rust,ignore
let (schedule, taken) = from_dsl_str_seeded("Conc(VI 30-s, VI 60-s)", 42)?;
```

`@reinforcer(duration=, clock_resume="post_consumption")` を付けると、強化子の時間を間隔から除きます。次の `FI 5-s` は、前の強化の 9 秒後に強化します。

```rust,ignore
let schedule = from_dsl_str("@reinforcer(\"food\", duration=4-s, clock_resume=\"post_consumption\")\nFI 5-s")?;
```

`clock_resume="availability"` では、間隔を前の間隔の終わりから計ります。`RI` や `DRO` のように、時計にこの設定が無いスケジュールは断ります。

`Mult`・`Mix` の成分がいつ替わるかは `@components` で決めます。強化子の時間は、成分の時間からも除きます。成分のあいだの暗期は `BO` で入れます。

```rust,ignore
let schedule = from_dsl_str("@reinforcer(\"food\", duration=4-s, clock_resume=\"post_consumption\")\nMult(VI 30-s, EXT, BO=10-s) @components(duration=60-s, order=\"random\")")?;
```

`dsl` 機能を有効にして build すると、各バインディングも同じ文字列を受け取ります。

| 呼ぶ側 | 呼び方 | 受け付けない文字列のとき |
|---|---|---|
| C | `opk_from_dsl("FR 5")`。`contingency.h` を読む前に `CONTINGENCY_DSL` を define します | NULL を返し、文面は `opk_last_error_message` で読めます |
| Python | `contingency_core.from_dsl("FR 5")` か `Schedule.from_dsl`。`maturin develop --features python,dsl` で build します | `ValueError` |
| WebAssembly | `Schedule.fromDsl("FR 5")`。`wasm-pack build --target web -- --features dsl` で build します | `Error` を投げます |
| Swift/Kotlin | `UniffiSchedule.fromDsl`。`--features uniffi,dsl` で build します | `Config` のエラー |

## `dsl` 機能の制限

`dsl` 機能には `std` が要ります。`dsl::from_dsl_str` が受け取るのは 1 つのスケジュール (`let` と宣言を含む) で、フェーズの列は受け取りません。エンジンが動かせないもの (たとえば 0 より大きい `RD` や、ほかのスケジュールの中の `@components` の `per_session`) と、`PUNISH` の中で包みを重ねた書き方 (たとえば `(FR5 ResponseCost(amount=2)) ResponseCost(amount=3)`) はエラーになります。入れ子の深さに上限は無く、メモリの許すかぎり重ねられます。呼び出し元のスタックの大きさには左右されません。`let` と `Repeat` を書き下すとスケジュールが包みも含めて 100,000 個を超えるプログラムはエラーになります (`dsl::MAX_SCHEDULES`)。`Pctl` の `window` と `@algorithm` の `n` には上限が無く、とても大きな数を書くとメモリが尽きて呼び出し元のプロセスが落ちます。信頼できない相手の文字列は渡さないでください。
