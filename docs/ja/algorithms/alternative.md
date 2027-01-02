# Alternative — どちらか先に発火する二項複合

> :gb: [English version](../../en/algorithms/alternative.md)

## 参考文献

Ferster, C. B., & Skinner, B. F. (1957). *Schedules of reinforcement*.
Appleton-Century-Crofts.

## 数学的定義

2 つのコンポーネント・スケジュールから成る二項複合。各ステップで
同じ `(now, event)` が **両方** のコンポーネントに転送される。
いずれかが強化済み outcome を返したら、両コンポーネントが次の周期に
入り、強化済み outcome が `meta["alternative_winner"] ∈ {"first",
"second"}` とともに表面化される。

両方が同じステップで強化することになった場合、**first が勝つ**。
いずれにせよ両方が次の周期に入る。

## 状態変数

| 名前 | 型 |
|---|---|
| `first` | Schedule |
| `second` | Schedule |
| `last_now` | float? |

## Step 擬似コード

```
fn step(now, event):
    // 単調 + イベント検証
    first_outcome = first.step(now, event)
    second_outcome = second.step(now, event)

    if first_outcome.reinforced:
        first.restart(now, first_outcome.reinforced)
        second.restart(now, second_outcome.reinforced)
        return Outcome::reinforced_with_meta(
            first_outcome.reinforcer,
            {"alternative_winner": "first"})
    if second_outcome.reinforced:
        first.restart(now, first_outcome.reinforced)
        second.restart(now, second_outcome.reinforced)
        return Outcome::reinforced_with_meta(
            second_outcome.reinforcer,
            {"alternative_winner": "second"})
    return Outcome::unreinforced()
```

## 強化の後

`restart(now, reinforced)` は、コンポーネントの次の周期を強化の時点から
始める:

- FI・VI・RI (limited hold の有無を問わない): どちらのコンポーネントが
  強化子を出したかに関わらず、次の間隔を `now` から計る ("measured from
  the preceding reinforcement", Ferster & Skinner, 1957, 第 2 章)。VI と
  RI は系列の次の間隔を取る。自身が強化したコンポーネントは、その step で
  引き済みなので、もう 1 つは引かない。
- VR は系列の次の比率を取り、強化から数える ("a random series of ratios",
  第 2 章)。RR は抽選を続ける。
- FT・VT・RT も次の間隔を強化の時点から計る。VT・RT は系列の次の間隔を取る。
- DeltaP は抽選を続け、次の周期を `now` から計る。強化した step の反応は、
  DeltaP 自身が強化したときだけ次の周期に数える。そうでなければ、その強化子を
  得た反応である。
- 累進比率: 自身の強化で要求数が 1 段上がり、相手のコンポーネントの強化では
  変わらない。どちらでも反応は強化から数え直す。
- Sidman: 次のショックは、強化子からショック-ショック間隔の後に来る。その step に
  反応があれば、反応-ショック間隔の後に来る。強化された反応もショックを延期する。
- DiscriminatedAvoidance: 試行が終わり、試行間間隔を強化子から計る。
- Escape: 自身のショックでは試行は変わらない。相手のコンポーネントの強化子で
  試行が終わり、試行間間隔をその強化子から計る。
- 複合スケジュール (一覧は [プロトコル](../protocol.md)): 構築直後の状態に
  戻り、中の成分には同じことをする。`Multiple`・`Mixed`・`Chained`・
  `Tandem` は最初のコンポーネントに戻り、その時計は `now` から進む。
- Lag は、比べる相手の完了した単位を残し、書きかけの単位の反応を捨てる。
- ほかのスケジュール: `reset()`。

## Reset セマンティクス

- `first.reset()`, `second.reset()`, `last_now = None`。

## エッジケース

- 厳密に二項。3 個以上のコンポーネントには左結合ネストを使用する:
  `Alternative(Alternative(a, b), c)` (DSL ブリッジの挙動を反映)。
- どちら (もし勝つなら) が勝つかに関わらず、両方のコンポーネントが
  各呼び出しでステップされる — これは反応ベースと時間ベースのコン
  ポーネントが正しく競争できるようにするために必須。
- 勝ち後、両方のコンポーネントは強化の時点から次の周期に入る。

## 決定性

コンポーネントの決定性を継承する。

## Swift オリジナルとの差異

legacy Swift パッケージに Alternative は存在しない。
