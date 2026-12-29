# contingency-rs

:gb: [English README](README.md)

contingency-rs は、OperantKit の強化スケジュールエンジン本体で、Rust で書かれています。FR 5 や並立 VI VI のようなスケジュールと、起きた反応を順に渡すと、強化子をいつ提示するかを決めます。実験箱や課題を動かすプログラムが Python でないときに使います。たとえば Rust や C の制御プログラム、ブラウザの実験 (WebAssembly。[jsPsych](https://www.jspsych.org/) 用プラグインつき)、Swift や Kotlin のアプリ、ハードウェア・イン・ザ・ループ (HIL) の試験装置です。[OperantKit](https://github.com/OperantKit) の中ではエンジン本体にあたります。仕様は [contingency-py](https://github.com/OperantKit/contingency-py) の `conformance/` にある適合性 fixture で、本クレートはそれらを再生して検証します。contingency-py の Python のクラスは本クレートの上で動きます。

- **適合テストの fixture に照らして検査しています。** この crate がエンジン本体で、contingency-py に置いた fixture が仕様です。`tests/conformance.rs` は、乱数の種を持つ物を含むすべての fixture を再生します。CPython の `random.Random` を移植しているので、種付きの抽選も一致します。contingency-py のスケジュールのクラスは、この crate の上で動きます。
- **変動スケジュールの値は Fleshler–Hoffman (1962) の数列で作ります。** 並立スケジュールでは切り替え遅延 (COD) を扱います。COD は、オペランダム (レバーやキー) を切り替えた直後に反応を強化しない時間のことです。複数の成分の強化子が同じ step に重なったときは、失わずに 1 step に 1 つずつ渡します。
- **1 つのエンジンを複数の環境から呼べます。** Rust・C・Python・WebAssembly・Swift/Kotlin が同じスケジュールのコードを使います。

AI のコーディングエージェント向けの案内は [AGENTS.md](AGENTS.md) にあります。

## インストール

クレート (名前は `contingency`) は crates.io に登録されていません。`Cargo.toml` に git の依存として加えます。並立スケジュールの成分に名前を付けるため `indexmap` も必要です。ビルドには Rust 1.85 以上が要ります。それより古い版では、依存のクレートの manifest を読むところで止まります。

```toml
[dependencies]
contingency = { git = "https://github.com/OperantKit/contingency-rs" }
indexmap = "2"
```

## 例

COD 2 秒の並立 VI 30 秒 VI 60 秒スケジュールを、0.5 秒ごとに反応し 10 秒ごとにオペランダムを切り替える仮想被験体で 10 分間動かします。

```rust
use contingency::{ResponseEvent, ScheduleBuilder};
use indexmap::IndexMap;

fn main() -> contingency::Result<()> {
    // 並立 VI 30 秒 VI 60 秒、COD 2 秒。Fleshler-Hoffman の間隔（n = 12）、種は固定。
    let mut components = IndexMap::new();
    components.insert("left".to_string(), ScheduleBuilder::vi(30.0, 12, Some(42))?);
    components.insert("right".to_string(), ScheduleBuilder::vi(60.0, 12, Some(7))?);
    let mut schedule = ScheduleBuilder::concurrent(components, 2.0, 0)?;

    // 仮想被験体: 0.5 秒ごとに 1 反応、10 秒ごとにオペランダムを切り替え、10 分間。
    let (mut left, mut right) = (0, 0);
    for i in 1..=1200 {
        let now = i as f64 * 0.5;
        let operandum = if (i / 20) % 2 == 0 { "left" } else { "right" };
        let outcome = schedule.step(now, Some(&ResponseEvent::on(operandum, now)))?;
        if outcome.reinforced {
            if operandum == "left" { left += 1 } else { right += 1 }
        }
    }
    println!("left={left} right={right}"); // left=16 right=8 — 毎回同じで、同じ種の contingency-py とも一致する
    assert_eq!((left, right), (16, 8));
    Ok(())
}
```

`schedule.step(now, event)` は時計を `now` まで進めます。`event` は反応なら `Some(&ResponseEvent)`、時間の経過だけなら `None` です。`outcome.reinforced` は `now` に強化子を提示するかどうかを表します。

## 含まれるもの

| 分野 | 内容 |
|---|---|
| 単一スケジュール | FR、VR、RR、CRF、FI、VI、RI、FT、VT、RT、EXT、リミテッドホールド、反応‐強化子随伴性 (DeltaP) |
| 複合スケジュール | 並立 (COD、固定比率の切替要件、方向別の COD、操作体ごとの罰、すべての切り替えへの罰、切り替えの向きごとの罰つき)、多元、混合、連鎖、連接、選択、連言、挿入、重畳、二次スケジュール |
| 分化強化と累進 | DRO (リセット型・瞬時型)、DRL、DRH、パーセンタイル、Lag (変動性の分化強化)、累進比率 (等差・等比・Richardson–Roberts)、調整、連動 |
| その他の手続き | タイムアウト、反応コスト、Sidman 型回避、弁別回避、逃避、見本合わせ (修正試行つき)、Go/No-Go |
| 値の生成 | Fleshler–Hoffman (Fleshler & Hoffman, 1962) と Hantula (1991) の変法。`helpers::fleshler_hoffman` にあります |
| ハードウェア抽象化層 (`hw`) | 装置のインタフェースと、仮想の装置、シリアルポート接続 (`serial` 機能) |
| HIL ブリッジ | `contingency-hil` バイナリ。改行区切りの JSON で反応を受け取り、スケジュールを動かして強化子を送り返す TCP サーバです。スケジュールは JSON の spec で渡し、`spec::from_spec` で組み立てるので、この表のスケジュールはどれも動かせます (`contingency-hil --help`) |
| シリアルの HIL 実行 | `contingency-hil-serial` バイナリ (`serial` 機能)。シリアル接続で機器に CRF を回し、機器が測った遅れの記録を受け取る、ホスト側の時間計測用の道具です (`contingency-hil-serial --help`) |
| バインディング | C (`include/contingency.h`、cbindgen で生成)、Python (`python` 機能、モジュール名 `contingency_core`。`maturin develop` で今の仮想環境に入ります)、WebAssembly (`wasm32` ターゲット)、Swift/Kotlin (`uniffi` 機能)。どのバインディングも、スケジュールの spec を受け取って `spec::from_spec` で組み立てる口を持つので (`opk_from_spec`・`contingency_core.from_spec` (dict か JSON の文字列)・`Schedule.fromSpec`・`UniffiSchedule.fromSpec`)、この表のスケジュールはどれもそこから組めます。`dsl` 機能を有効にすると contingency-dsl の文字列も受け取ります (下を参照)。Python の `Outcome`・`Reinforcer`・`ResponseEvent` は contingency-py と同じ引数と既定値で作れます。`tests/python/` に pytest のテストと `contingency-conformance run` 用のアダプタがあります |
| jsPsych プラグイン | [`jspsych/`](jspsych/README.ja.md): ブラウザで 1 試行のあいだ FR・VI・CRF・EXT を動かします |

Cargo の機能 (feature) は `python`・`uniffi`・`serial`・`dsl` で、既定ではどれも無効です。

`dsl` 機能を有効にすると、`dsl::from_dsl_str` が [contingency-dsl](https://github.com/OperantKit/contingency-dsl) の文字列からスケジュールを組み立てます。文字列を読むのは [contingency-dsl-rs](https://github.com/OperantKit/contingency-dsl-rs) で、時間の単位は秒です。文字列をスケジュールの spec に変えるのは `dsl::spec_from_dsl_str`、構文木を変えるのは `dsl::to_spec` です。どの拡張も定めていない注釈は無視します。`dsl::check_annotations` はそれをエラーにします。`Conc` の成分のオペランダムは `c0`・`c1`・… になります。シードは `@algorithm` の行で決めます。

```toml
[dependencies]
contingency = { git = "https://github.com/OperantKit/contingency-rs", features = ["dsl"] }
```

```rust,ignore
use contingency::dsl::from_dsl_str;

let schedule = from_dsl_str("@algorithm(\"fleshler-hoffman\", n=12, seed=42)\nConc(VI 30-s, VI 60-s, COD=2-s)")?;
```

`dsl` 機能を有効にして build すると、各バインディングも同じ文字列を受け取ります。

| 呼ぶ側 | 呼び方 | 受け付けない文字列のとき |
|---|---|---|
| C | `opk_from_dsl("FR 5")`。`contingency.h` を読む前に `CONTINGENCY_DSL` を define します | NULL を返し、文面は `opk_last_error_message` で読めます |
| Python | `contingency_core.from_dsl("FR 5")` か `Schedule.from_dsl`。`maturin develop --features python,dsl` で build します | `ValueError` |
| WebAssembly | `Schedule.fromDsl("FR 5")`。`wasm-pack build --target web -- --features dsl` で build します | `Error` を投げます |
| Swift/Kotlin | `UniffiSchedule.fromDsl`。`--features uniffi,dsl` で build します | `Config` のエラー |

2 つのエンジンが共有する振る舞い (時間の許容差 1e-9、各スケジュールがいつ時間を数え始めるか、COD が強化をどう止めるか、など) は [Python と Rust の対応表](docs/ja/correspondence.md) の 5 節にあります。スケジュールのインタフェースは [protocol.md](docs/ja/protocol.md) に書いてあります。

## 制限

- crates.io に登録されておらず、API は変わることがあります。
- `dsl` 機能には `std` が要ります。`dsl::from_dsl_str` が受け取るのは 1 つのスケジュール (`let` と宣言を含む) で、フェーズの列は受け取りません。エンジンが動かせないもの (たとえば成分のあいだのブラックアウト) と、`PUNISH` の中で包みを重ねた書き方 (たとえば `(FR5 ResponseCost(amount=2)) ResponseCost(amount=3)`) はエラーになります。32 段 (`dsl::MAX_DEPTH`。`Alt`・`Conj` は成分 *n* 個を *n* - 1 段と数えます) より深い入れ子と、`let` と `Repeat` を書き下すとスケジュールが包みも含めて 100,000 個 (`dsl::MAX_SCHEDULES`) を超えるプログラムもエラーになります。受け付ける最も深いプログラムに要るスタックは、最適化なしの build で約 1.5 MB、release の build で約 130 KB です。`Pctl` の `window` と `@algorithm` の `n` には上限が無く、とても大きな数を書くとメモリが尽きて呼び出し元のプロセスが落ちます。信頼できない相手の文字列は渡さないでください。
- `contingency-hil` は `stimulus` メッセージを捨て、ホストから送られた `reinforcer` メッセージも無視します。
- `contingency-hil` がスケジュールを進めるのは `response` メッセージが届いたときだけです。時間が経ったことを伝えるメッセージが無いので、時間で強化するスケジュール (FT・VT・RT など) が反応と反応のあいだに出すはずの強化子は送られません。
- jsPsych プラグインが扱えるのは FR・VI・CRF・EXT だけです。

## 開発

```sh
git clone https://github.com/OperantKit/contingency-rs
git clone https://github.com/OperantKit/contingency-py   # the conformance tests read ../contingency-py/conformance/
cd contingency-rs
cargo test
```

両方の README の Rust のコードブロックは doctest として実行されます (`cargo test --doc`)。

## 参考文献

- Fleshler, M., & Hoffman, H. S. (1962). A progression for generating variable-interval schedules. *Journal of the Experimental Analysis of Behavior*, 5(4), 529-530. https://doi.org/10.1901/jeab.1962.5-529
- Hantula, D. A. (1991). A simple BASIC program to generate values for variable-interval schedules of reinforcement. *Journal of Applied Behavior Analysis*, 24(4), 799-801. https://doi.org/10.1901/jaba.1991.24-799

## ライセンス

MIT です。[LICENSE](LICENSE) を参照してください。
