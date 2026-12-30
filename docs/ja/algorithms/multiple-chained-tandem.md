# Multiple / Chained / Tandem — 系列複合

:gb: [English version](../../en/algorithms/multiple-chained-tandem.md)

## 参考文献

Ferster, C. B., & Skinner, B. F. (1957). *Schedules of reinforcement*.
Appleton-Century-Crofts.

Kelleher, R. T., & Gollub, L. R. (1962). A review of positive
conditioned reinforcement. *JEAB*, 5(4 Suppl), 543-597.
https://doi.org/10.1901/jeab.1962.5-s543

Reynolds, G. S. (1961). Behavioral contrast. *JEAB*, 4(1), 57-71.
https://doi.org/10.1901/jeab.1961.4-57

## 共通定義

3 つすべてが `N >= 2` 個のコンポーネント・スケジュールを合成し、
同じ `Schedule` プロトコルを公開する。活性コンポーネントが強化
したときの挙動が異なる。

**非活性コンポーネントはステップされない**。`step()` 呼び出しは
活性コンポーネントのみが受け取る。各コンポーネントは自分の時計を
持ち、その時計は活性中にだけ進む。複合スケジュールはコンポーネントに
その時計の時刻を渡し、強化子の時刻を元の時刻へ戻す。新たに活性化
したコンポーネントの時計は **遷移の時刻** (前のコンポーネントが完了または
強化した step の時刻) で、それまで活性中に経過した時間 (初めての活性化
なら 0) から再開する。したがって後のコンポーネントの間隔スケジュール
(FI・VI・RI) は、遷移と次の反応の間に呼び出し側が step を打つかどうかに
関わらず、遷移から計る ("In tand FR 300 FI 5 a response is reinforced
after the lapse of 5 seconds, timed from the completion of 300 responses";
Ferster & Skinner, 1957)。自分の時計を始めるスケジュール (FT・VT・RT・DRO) も
遷移を知らされ、初めての活性化でも 2 回目以降でも遷移から計る。毎秒 1 反応の
`chain FR 5 FT 10` は、比率の完了のたびにその 10 秒後に強化する。セッションの初めの最初のコンポーネントは遷移で
入るのではないので、FT・VT・RT・DRO は単独のときと同じく最初のステップから計る。

外側の複合スケジュールが `now` に並びを restart すると
([プロトコル](../protocol.md))、最初のコンポーネントが活性になり、すべての
時計が 0 に戻り、最初のコンポーネントの時計は `now` から進む。

## `Multiple` (`mult`)

コンポーネントが交替で働き、それぞれが独自の S^D を持つ。交替のしかたは 2 つの設定で決まる:

- **いつ替わるか。** 既定では、活性コンポーネント上での強化が一次強化子を供給し、
  次の step から次のコンポーネントが活性になる。`component_duration = d` を与えると、
  各コンポーネントは入った時刻から `d` 時間単位のあいだ、強化の有無にかかわらず働き続ける。
  交替は期間の終わりの時刻に起こり (その時刻に step が無くても同じ)、終わりちょうどの
  step は次のコンポーネントに属する。Reynolds (1961, p. 58) は第 1 コンポーネント 3 分・第 2 コンポーネント
  3 分を交互に行った。Ferster and Skinner (1957) も強化と無関係に 4 分ごとに替える手続きを
  報告している。期間は時刻 0 (外側の複合が restart したときはその時刻) から数える。コンポーネントの時計と同じ。
- **次にどれが来るか。** 既定は循環の順 (最後の次は 0)。無作為の順では、次のコンポーネントを
  直前に離れたものも含めた全コンポーネントから等確率で引くので、同じコンポーネントが続くこと
  もある。Ferster and Skinner (1957) はコンポーネントが「たいていは無作為に」交替すると定義している。
  種で順序が決まり、リセットで同じ順序を繰り返す。最初のコンポーネントは常に 0。

### 状態

| 名前 | 型 |
|---|---|
| `components` | list[Schedule] |
| `stimuli` | list[str] (一意) |
| `active` | int (活性インデックス) |
| `last_now` | float? |
| `component_duration` | float? (時間で替えるとき) |
| `period_origin`, `periods_ended` | float, int (時間で替えるとき。期間は `period_origin + k * d` で終わる) |
| `order` | 循環、または種つきの無作為 |

### Step 擬似コード

```
fn step(now, event):
    // 単調 + イベント検証
    if component_duration is d:
        while now >= (end = period_origin + (periods_ended + 1) * d):  // TIME_TOL の範囲で
            periods_ended += 1
            active = next()                    // 時計は `end` で切り替わる
    inner = components[active].step(now, event)
    stim = stimuli[active]
    meta = dict(inner.meta)
    meta["current_component"] = stim
    if inner.reinforced:
        if component_duration is None:
            active = next()
        return Outcome::reinforced_with_meta(inner.reinforcer, meta)
    return Outcome::unreinforced_with_meta(meta)
```

`next()` は循環の順では `(active + 1) mod N`、無作為の順では `0..N` からの一様な抽選。

### Reset

- `active = 0`
- すべてのコンポーネントをリセット。
- `last_now = None`
- `period_origin = 0`、`periods_ended = 0`。無作為の順は種から始め直す。外側の複合が `now` で restart したときは `period_origin = now` とし、無作為の順はそのまま続ける。

## `Chained` (`chain`)

異なる S^D を持つコンポーネントを通る系列チェイン。非終端の完了は
**条件性** 強化である: S^D は変わるが、一次 `Reinforcer` は供給
**されない**。終端 (最後の) リンクのみが一次強化を供給する。
その後 `active` は 0 に戻る。

### Step 擬似コード

```
fn step(now, event):
    inner = components[active].step(now, event)
    if inner.reinforced:
        if active == N - 1:        // 終端
            active = 0
            meta = dict(inner.meta)
            meta["current_component"] = stimuli[active]
            return Outcome::reinforced_with_meta(inner.reinforcer, meta)
        // 非終端: 条件性強化
        active += 1
        meta = dict(inner.meta)
        meta["current_component"] = stimuli[active]
        meta["chain_transition"] = true
        return Outcome::unreinforced_with_meta(meta)
    meta = dict(inner.meta)
    meta["current_component"] = stimuli[active]
    return Outcome::unreinforced_with_meta(meta)
```

### Reset

`Multiple` と同じ。

## `Tandem` (`tand`)

構造的には `Chained` と同一だが、区別的な S^D を持たない。被験体は
リンク遷移で外部手がかりを受け取らない。`meta` は刺激ラベルでは
なく **整数** の `current_component` インデックスを運ぶ。

### Step 擬似コード

`meta["current_component"] = active` (整数インデックス) である
ことを除き、`Chained` と同一。

## エッジケース (3 つすべて)

- コンポーネントが `< 2` 個: `Config`。
- 刺激ラベルは一意で正しい長さでなければならない (Multiple /
  Chained)。
- `None` イベントは依然としてラッパの時間記録を進めるが、強化する
  かどうかは活性コンポーネントが決定する。
- `meta["chain_transition"]` は `Chained` / `Tandem` の非終端完了
  時に設定される — リンク遷移を記録するセッションに有用。

## 決定性

コンポーネントの決定性を継承する。複合自体に RNG はない。

## Swift オリジナルとの差異

legacy Swift パッケージに系列複合は存在しない。Multiple、Chained、
Tandem は `contingency-py` で新規。
