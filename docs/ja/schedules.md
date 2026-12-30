# スケジュール

:gb: [English](../en/schedules.md)

| 分野 | 内容 |
|---|---|
| 単一スケジュール | FR、VR、RR、CRF、FI、VI、RI、FT、VT、RT、EXT、リミテッドホールド、反応‐強化子随伴性 (DeltaP) |
| 複合スケジュール | 並立 (COD、固定比率の切替要件、方向別の COD、操作体ごとの罰、すべての切り替えへの罰、切り替えの向きごとの罰つき)、多元、混合、連鎖、連接、選択、連言、挿入、重畳、二次スケジュール |
| 分化強化と累進 | DRO (リセット型・瞬時型)、DRL、DRH、パーセンタイル、Lag (変動性の分化強化)、累進比率 (等差・等比・Richardson–Roberts)、調整、連動 |
| その他の手続き | タイムアウト、反応コスト、Sidman 型回避、弁別回避、逃避、見本合わせ (修正試行つき)、Go/No-Go |
| 値の生成 | Fleshler–Hoffman (Fleshler & Hoffman, 1962) と Hantula (1991) の変法。`helpers::fleshler_hoffman` にあります |

[C・Python・WebAssembly・Swift/Kotlin から使う →](bindings.md)

## 並立スケジュールの例

成分にオペランダムの名前を付けるため、`[dependencies]` に `indexmap = "2"` を加えます。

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

**変動スケジュールの値は Fleshler–Hoffman (1962) の数列で作ります。** 並立スケジュールでは切り替え遅延 (COD) を扱います。COD は、オペランダム (レバーやキー) を切り替えた直後に反応を強化しない時間のことです。複数の成分の強化子が同じ step に重なったときは、失わずに 1 step に 1 つずつ渡します。

## contingency-py と共有する振る舞い

2 つのエンジンが共有する振る舞い (時間の許容差 1e-9、各スケジュールがいつ時間を数え始めるか、COD が強化をどう止めるか、など) は [Python と Rust の対応表](correspondence.md) の 5 節にあります。スケジュールのインタフェースは [protocol.md](protocol.md) に書いてあります。

## 参考文献

- Fleshler, M., & Hoffman, H. S. (1962). A progression for generating variable-interval schedules. *Journal of the Experimental Analysis of Behavior*, 5(4), 529-530. https://doi.org/10.1901/jeab.1962.5-529
- Hantula, D. A. (1991). A simple BASIC program to generate values for variable-interval schedules of reinforcement. *Journal of Applied Behavior Analysis*, 24(4), 799-801. https://doi.org/10.1901/jaba.1991.24-799
