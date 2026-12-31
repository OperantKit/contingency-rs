# Multiple / Chained / Tandem — 系列複合

:gb: [English version](../../en/algorithms/multiple-chained-tandem.md)

## 参考文献

Ferster, C. B., & Skinner, B. F. (1957). *Schedules of reinforcement*.
Appleton-Century-Crofts.

Harper, D. N., & McLean, A. P. (1992). Resistance to change and the law
of effect. *JEAB*, 57(3), 317-337. https://doi.org/10.1901/jeab.1992.57-317

Igaki, T., & Sakagami, T. (2004). Resistance to change in goldfish.
*Behavioural Processes*, 66(2), 139-152.
https://doi.org/10.1016/j.beproc.2004.01.009

Kelleher, R. T., & Gollub, L. R. (1962). A review of positive
conditioned reinforcement. *JEAB*, 5(4 Suppl), 543-597.
https://doi.org/10.1901/jeab.1962.5-s543

Lattal, K. A. (1972). Response-reinforcer independence and conventional
extinction after fixed-interval and variable-interval schedules. *JEAB*,
18(1), 133-140. https://doi.org/10.1901/jeab.1972.18-133

Pinkston, J. W., & Foss, E. K. (2018). The role of response force on the
persistence and structure of behavior during extinction. *JEAB*, 109(1),
194-209. https://doi.org/10.1002/jeab.306

Podlesnik, C. A., Jimenez-Gomez, C., Ward, R. D., & Shahan, T. A. (2006).
Resistance to change of responding maintained by unsignaled delays to
reinforcement: A response-bout analysis. *JEAB*, 85(3), 329-347.
https://doi.org/10.1901/jeab.2006.47-05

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
提示時間を持つ FT・VT・RT・FI・VI が遷移で待つのは、最後の強化子の残りの時間だけ。

外側の複合スケジュールが `now` に並びを restart すると
([プロトコル](../protocol.md))、最初のコンポーネントが活性になり、すべての
時計が 0 に戻り、最初のコンポーネントの時計は `now` から進む。

## `Multiple` (`mult`)

コンポーネントが交替で働き、それぞれが独自の S^D を持つ。交替のしかたは次の設定で決まる:

- **いつ替わるか。** 既定では、活性コンポーネント上での強化が一次強化子を供給し、
  次の step から次のコンポーネントが活性になる。`component_duration = d` を与えると、
  各コンポーネントは入った時刻から `d` 時間単位のあいだ、強化の有無にかかわらず働き続ける。
  交替は期間の終わりの時刻に起こり (その時刻に step が無くても同じ)、終わりちょうどの
  step は次のコンポーネントに属する。Reynolds (1961, p. 58) は第 1 コンポーネント 3 分・第 2 コンポーネント
  3 分を交互に行った。Ferster and Skinner (1957) も強化と無関係に 4 分ごとに替える手続きを
  報告している。期間は時刻 0 (外側の複合が restart したときはその時刻) から数える。コンポーネントの時計と同じ。
  1 回で 1,000,000 期間より多く通り過ぎる step は `State` エラーになる。
- **次にどれが来るか。** 既定は循環の順 (最後の次は 0)。無作為の順では、次のコンポーネントを
  直前に離れたものも含めた全コンポーネントから等確率で引くので、同じコンポーネントが続くこと
  もある。Ferster and Skinner (1957) はコンポーネントが「たいていは無作為に」交替すると定義している。
  種で順序が決まり、リセットで同じ順序を繰り返す。最初のコンポーネントは常に 0。
- **強化子の間に時計を止めるか。** 既定では止めないので、長さ `d` のコンポーネントには強化子の時間も
  入る。`reinforcer_duration = r` を与えると、強化子のたびに、期間とコンポーネントの時計が `r` のあいだ止まる。
  コンポーネントは強化子の時間を除いて `d` 続き、次の間隔は強化子が終わってから始まり、強化子の間の
  反応はコンポーネントに渡さない。Harper and McLean (1992) と Igaki and Sakagami (2004) は両方のタイマーを
  止めた。`r` はコンポーネントごとに変えられる (Harper and McLean では 2 秒と 6 秒)。コンポーネントの側の設定は
  要らないので、FT だけでなく FI・VI・FR でも効く。`step` に渡す時刻から強化子の時間を既に除いているときは
  使わないこと。提示時間を自分でも持つコンポーネントや、入れ子の `Multiple` は、同じ強化子を 2 回は除かない。

- **1 つのコンポーネントを何回出すか。** `max_in_a_row = m` は無作為の順を制限する。`m` 回続けて出た
  コンポーネントは抽選から外す。`per_session = n` は、各コンポーネントを `n` 回ずつ出す。無作為の順では、
  最初の 1 回も含めて、残っている回から戻さずに引く。両方を与えると、選ぶと残りを `m` の範囲で出し切れなく
  なるコンポーネントも外す。すべて出し終えると、どのコンポーネントも働かず、反応は効かず、`meta` には
  `current_component` の代わりに `finished: true` が入る。
- **コンポーネントの終わりに何が起こるか。** `at_end = "finish"` では、強化の遅延の途中で時間が来たコンポーネントを
  強化子が終わるまで続け、次の期間をそこから数える (Podlesnik et al., 2006)。遅延とは、反応の要件が
  満たされ、あとは反応なしで強化子が来る状態のこと (`tand VI FT` の FT)。満ちた間隔は反応を待っている
  ので、遅延ではない。既定の `"cut"` ではその場で終わる。`unobtained = "cancel"` では、用意されたまま
  得られていない強化子を終わりに取り消し、次の間隔は次の提示から始める (Lattal, 1972)。進行中の間隔は
  続きから進む。既定の `"keep"` では強化子を取っておく (Podlesnik et al., 2006)。
- **コンポーネントを何で隔てるか。** `blackout = b` は、2 つの提示のあいだに長さ `b` の暗期を入れる。同じ
  コンポーネントが続くときも入れ、最初の前と最後の後には入れない。その間は時計がすべて止まり
  (Pinkston & Foss, 2018)、反応は渡さず、`meta` には `current_component` の代わりに `blackout: true` が入る。
  `reinforcer_duration` で強化子の時間を除くときは、強化子の後に続く。

これらの設定は `Mixed` (`mix`) にもある。`Mixed` は S^D が無いだけで、交替のしかたは同じ。
contingency-dsl では、`@components(duration=, order=, max_in_a_row=, per_session=, at_end=, unobtained=)`・
`BO=`・`@reinforcer(duration=, clock_resume="post_consumption")` で指定する。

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
| `reinforcer_duration` | list[float]? (コンポーネントごとに 1 つ) |
| `until`, `left_out` | float, float (直前の強化子か暗期の終わり。これまでの両方の時間の合計) |
| `max_in_a_row`, `per_session` | int?, int? |
| `at_end`, `unobtained` | cut か finish、keep か cancel |
| `blackout` | float? |
| `finished` | bool (`per_session` の回をすべて終えた) |

### Step 擬似コード

```
fn step(now, event):
    // 単調 + イベント検証
    loop:
        if now < until:
            if 暗期の途中:
                return Outcome::unreinforced_with_meta({"blackout": true})
            return Outcome::unreinforced_with_meta({"current_component": stimuli[active]})
        if finished:
            return Outcome::unreinforced_with_meta({"finished": true})
        clock = now - left_out                 // 強化子と暗期を除かなければ 0
        if component_duration is d
                and clock >= (end = period_origin + (periods_ended + 1) * d)  // TIME_TOL の範囲で
                and not (at_end is finish and components[active] が遅延の途中):
            periods_ended += 1
            change(end)
        else:
            break
    now = clock
    inner = components[active].step(now, event)
    stim = stimuli[active]
    meta = dict(inner.meta)
    meta["current_component"] = stim
    if inner.reinforced:
        if reinforcer_duration is r:
            until = 元の now + r[active]; left_out += r[active]
        if component_duration is None:
            change(now)
        else if 時間が既に来ていた:              // at_end = finish で続いていた
            次の step で change(now) とし、期間を now から数える
        return Outcome::reinforced_with_meta(inner.reinforcer, meta)
    return Outcome::unreinforced_with_meta(meta)
```

`change(t)` は、`unobtained` が cancel なら活性コンポーネントに用意された強化子を取り消し、最後の提示の後なら
`finished` にする。そうでなければ暗期を始め (`until` と `left_out` が `b` 増える)、`active = next()` として、
その時計を `t` から進める。`next()` は循環の順では `(active + 1) mod N`、無作為の順では `0..N` からの一様な
抽選で、上の制限の範囲で引く。

### Reset

- `active = 0` (`per_session` のある無作為の順では抽選)、`finished = false`
- すべてのコンポーネントをリセット。
- `last_now = None`
- `period_origin = 0`、`periods_ended = 0`、`left_out = 0`。無作為の順は種から始め直す。外側の複合が `now` で restart したときは `period_origin = now` とし、無作為の順はそのまま続ける。`reinforcer_duration` があれば、時計はその強化子が終わってから動き始める。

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

コンポーネントの決定性を継承する。複合自体の RNG は `Multiple` の無作為な順だけで、種で決まる。

## Swift オリジナルとの差異

legacy Swift パッケージに系列複合は存在しない。Multiple、Chained、
Tandem は `contingency-py` で新規。
