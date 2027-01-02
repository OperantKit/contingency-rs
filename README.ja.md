# contingency-rs

:gb: [English README](README.md)

**強化随伴性の実行系。**

強化スケジュールを、時刻と反応の列を受け取り、強化の判定を返す状態機械として実装する。`operantkit-py` と `operantkit` のセッションは、この判定の上に立つ。Rust・C・Swift・Kotlin・Python・WebAssembly から、同一の実装を呼び出せる。

```text
step : (状態, 時刻, 反応?) → (状態′, 判定)
```

## 保証

| 性質 | 内容 |
|---|---|
| **決定性** | 乱数の種を定めたスケジュールは、同一の入力列に対し、同一の判定列を返す。 |
| **時刻の外在性** | 時計を持たない。時刻は入力であり、実時間の実験とシミュレーションは同一の意味論に従う。 |
| **入力の整合性** | 逆行する時刻と、`now` に一致しない反応時刻は、判定せずエラーとする。 |
| **判定の一意性** | 1 回の `step` は 1 つの判定を返す。強化子は高々 1 つで、その時刻は `now` に等しい。 |
| **復元可能性** | `reset` は、種を定めたスケジュールを構築直後の状態に戻す。 |
| **適合性** | 判定は、実装から独立した[適合テスト](https://github.com/OperantKit/contingency-py/tree/main/conformance)の全件と照合される。 |

契約の全文は [Schedule Protocol](docs/ja/protocol.md) に定める。

## 合成

スケジュールの合成は、ふたたびスケジュールである。並立・連鎖・多元・選択は、成分と同じ `step` を持ち、さらに別の合成の成分となる。

| 族 | スケジュール |
|---|---|
| 比率・時隔・時間 | FR、VR、RR、FI、VI、RI、FT、VT、RT、EXT |
| 分化強化・累進 | DRO、DRL、DRH、パーセンタイル、Lag、累進比率、調整、連動 |
| 合成 | 並立 (切替遅延つき)、多元、混合、連鎖、連接、選択、連言、挿入、重畳、二次 |
| 嫌悪制御 | シドマン型回避、弁別回避、逃避、反応コスト、タイムアウト |
| 離散試行 | 見本合わせ、Go/No-Go |

[定義と引数](docs/ja/schedules.md)

## インタフェース

```rust
use contingency::{ResponseEvent, ScheduleBuilder};

fn main() -> contingency::Result<()> {
    let mut schedule = ScheduleBuilder::fr(3)?;

    assert!(!schedule.step(1.0, Some(&ResponseEvent::new(1.0)))?.reinforced);
    assert!(!schedule.step(2.0, Some(&ResponseEvent::new(2.0)))?.reinforced);
    assert!(!schedule.step(2.5, None)?.reinforced); // 反応を伴わない時間の経過
    assert!(schedule.step(3.0, Some(&ResponseEvent::new(3.0)))?.reinforced);

    assert!(schedule.step(1.0, None).is_err()); // 時刻の逆行
    Ok(())
}
```

`dsl` 機能は、[contingency-dsl](https://github.com/OperantKit/contingency-dsl) の式からスケジュールを構成する。

```rust,ignore
let mut schedule = contingency::dsl::from_dsl_str("Alt(FR 20, FI 60-s)")?;
```

## 導入

Rust 1.85 以上を要する。crates.io には登録していない。

```toml
[dependencies]
contingency = { git = "https://github.com/OperantKit/contingency-rs", features = ["dsl"] }
```

| 対象 | 経路 |
|---|---|
| C、Swift、Kotlin、WebAssembly | [バインディング](docs/ja/bindings.md) |
| Python | [contingency-py](https://github.com/OperantKit/contingency-py) |
| jsPsych | [プラグイン](jspsych/README.ja.md) (FR・VI・CRF・EXT) |
| マイクロコントローラ | `--no-default-features` により `no_std` で構築する。`alloc` と、乱数の種の指定を要する。 |

## 性能

`FR 5` は 1 判定あたり約 0.1 マイクロ秒、`Mult(Chain(FR 5, FI 30-s), EXT)` は約 0.6 マイクロ秒を要する。Apple M1、release build、100 万回の `step` の平均による。

## 境界

- 時間の精度を保証しない。精度は、時刻を与える側の時計と装置が定める。
- セッションの進行、装置の入出力、記録を扱わない。
- 信頼できない入力を `dsl` 機能に渡してはならない。巨大な数を含む式はメモリを枯渇させうる。[制限の詳細](docs/ja/bindings.md#dsl-機能の制限)
- API は安定していない。

## 位置

| 層 | パッケージ |
|---|---|
| 式の解析 | [contingency-dsl-rs](https://github.com/OperantKit/contingency-dsl-rs) |
| **強化の判定** | **contingency-rs** |
| セッションの進行 | [experiment-core-rs](https://github.com/OperantKit/experiment-core-rs) |
| 記録 | [session-recorder-rs](https://github.com/OperantKit/session-recorder-rs) |

## 検証

適合テストは contingency-py が持つ。隣に clone して実行する。

```sh
git clone https://github.com/OperantKit/contingency-rs
git clone https://github.com/OperantKit/contingency-py
cd contingency-rs
cargo test
```

## 文書

- [Schedule Protocol](docs/ja/protocol.md)
- [contingency-py との対応](docs/ja/correspondence.md)
- [HIL とシリアル接続の機器](docs/ja/hil.md)
- [装置との通信形式](docs/ja/apparatus-wire.md)
- [AI のコーディングエージェント向けの案内](AGENTS.md)

MIT ライセンス。[LICENSE](LICENSE)
