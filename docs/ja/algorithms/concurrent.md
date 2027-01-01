# Concurrent — 切り替え遅延 / 比率付き複合

:gb: [English version](../../en/algorithms/concurrent.md)

## 参考文献

Catania, A. C. (1963). Concurrent performances: Reinforcement
interaction and response independence. *Journal of the Experimental
Analysis of Behavior*, 6(2), 253-263.
https://doi.org/10.1901/jeab.1963.6-253

Dreyfus, L. R., DePorto-Callan, D., & Pesillo, S. A. (1993). Changeover
contingencies and choice on concurrent schedules. *Animal Learning &
Behavior*, 21(3), 203-213. https://doi.org/10.3758/BF03197983

Herrnstein, R. J. (1961). Relative and absolute strength of response
as a function of frequency of reinforcement. *JEAB*, 4(3), 267-272.
https://doi.org/10.1901/jeab.1961.4-267

Newby, W., Memmott, J., & Kendall, S. B. (1978). Effects of a limited
hold on changeovers maintained by concurrent interval schedules of
reinforcement. *The Psychological Record*, 28(3), 445-453.
https://doi.org/10.1007/BF03394556

Pliskoff, S. S., & Fetterman, J. G. (1981). Undermatching and
overmatching: The fixed-ratio changeover requirement. *Journal of the
Experimental Analysis of Behavior*, 36(1), 21-27.
https://doi.org/10.1901/jeab.1981.36-21

## 数学的定義

`Concurrent` スケジュールは、`k >= 2` 個のコンポーネント・スケジュ
ールを別々の operandum 上で提示する。`event.operandum == key` の
反応は `components[key]` にルーティングされ、他のすべてのコンポ
ーネントは同じ `now` で tick を受け取る。

### 切り替え遅延 (COD)

被験体が operandum A から B に切り替えたとき、切り替え後 `cod`
時間単位の間、新しい operandum 上の反応は強化されない。タイマー
は切り替え反応でアンカーし、その後の確定した切り替えごとに再
アンカーする。

COD の間に B のコンポーネントが設定した強化子は捨てられず、
**保持される**。COD が明けた後の B への最初の反応で渡され、B の
コンポーネントはその受け渡しまで次の間隔 (または比率) を始めな
い。COD の間に B を離れても、強化子は B に残る。これは Herrnstein
(1961) の手続きである。切り替えから 1.5 秒以内の反応は強化され
ず、設定された強化子は取られるまで残っていた。
この保持は、別のコンポーネントが時間経過で出す強化子には影響しない。

`LimitedHold` のコンポーネントは自分の期限を守る。COD の間もホールドの
時間は進む。COD が明ける前に期限が切れると、反応が無かったときと同じく
強化子は撤回され、次の間隔が始まる。COD が先に明けたら、残りのウィンドウ
の中の最初の反応が強化される。Newby, Memmott, & Kendall (1978) は
リミテッドホールドと COD をこの形で組み合わせた。リミテッドホールドの
下では、強化子はホールドの時間だけ利用できた。別の複合スケジュールの中に
入れた `LimitedHold` はこの扱いにならず、ほかの入れ子の複合と同じく、
強化子は待ち行列に積まれる。

### 同じ step に重なった強化子

コンポーネントは独立に動くので、1 つの step で複数が強化子を出すことが
ある。一方、`Outcome` が持てる強化子は 1 つである。重なった強化子は
失われない。

- その反応の強化子、罰、または両者を差し引いた結果が、その step を取る。
- 別のコンポーネントが時間経過で出した強化子は列に積み、上のどれも
  無い次の step から、古い順に 1 step に 1 つずつ渡す (同じ step の
  ものは挿入順)。強化子の時刻は、渡した step の時刻になる。
- 強化子を出したコンポーネントは受け渡しを待たない。次の周期は、強化
  子が出る時刻に始まる。

時間を進めずに次の 1 つを受け取りたいときは、同じ `now` でイベント
なしの step をもう一度呼ぶ。セッションが終わった時点で列に残っていた
強化子は渡されない。`reset` と `restart` も列を捨てる。外側の
`Alternative` と `Conjunctive` は、強化子を渡すたびにコンポーネントを
`restart` する。1 step に 2 つ以上の強化子が出続けると、列は伸び
続ける。

### 固定比率切替 (FRCO)

`frco > 0` の場合、切り替えは新しい operandum 上で `frco` 回連続で
反応して初めて *チェンジオーバーとしてカウントされる*。COD タイマ
ーはその `frco` 番目の反応でのみアームされる。反応 `1..frco-1` は
強化されず、コンポーネントにも渡らない。コンポーネントは tick だけで
進むので、その反応は比率の回数に入らず、用意済みの強化子は残る。
`frco` 番目の反応はコンポーネントに渡り、強化されうる。したがって
`frco = 1` は要求なしと同じになる (Pliskoff & Fetterman, 1981, p. 25)。
他の operandum への反応が入ると連続は途切れる。operandum が 3 つ以上の
とき、ある新しい operandum への反応は、別の operandum への切り替えの
回数に数えない。operandum ごとの罰スケジュールは、その operandum への
反応を全部受け取る。時間経過で出た強化子は、ほかの step と同じように
渡す。

論文の手続きでは、主キー 1 つと、別の切り替えキーを使う。比率は
切り替えキーへの反応で満たし、その間はスケジュールが止まり、満たした
後の主キーへの最初の反応が強化されうる (Dreyfus, DePorto-Callan, &
Pesillo, 1993; Pliskoff & Fetterman, 1981)。スケジュールごとに operandum
がある場合の数え方は書かれていない。次の 2 点はこの実装の選択である。
比率は新しい operandum 上で数え、強化されうる反応もその回数に含める。
比率の間もコンポーネントの時計は進む。

## 状態変数

| 名前 | 型 | 用途 |
|---|---|---|
| `components` | dict[str, Schedule] | operandum キーごとのコンポーネント・スケジュール。 |
| `cod` | float (const) | COD 持続時間 (`>= 0`; `0` で無効)。 |
| `frco` | int (const) | FRCO 閾値 (`>= 0`; `0` で無効)。 |
| `last_operandum` | str? | 最新の **確定** 反応の operandum。 |
| `switch_time` | float? | 最後の確定チェンジオーバーの時刻 (COD 用)。 |
| `new_operandum` | str? | 進行中の FRCO 連続の operandum。 |
| `consecutive_new_count` | int | FRCO 連続中のランニング・カウント。 |
| `pending` | dict[str, list[Reinforcer]] | 複合側が operandum ごとに保持する強化子 (古い順。FR/VR/RR/FI/VI/RI/LimitedHold 以外のコンポーネント用)。 |
| `deferred` | list[Outcome] | 時間経過で出て、まだ渡していない強化子 (古い順)。 |
| `last_now` | float? | 単調時間チェック用。 |

## Step 擬似コード

```
fn step(now, event):
    check_monotonic(last_now, now)
    check_event_time(now, event)
    if event is not None and event.operandum not in components:
        raise Config(...)
    last_now = now

    if event is None:
        // 純 tick: 全コンポーネントを進める。チェンジオーバー・ロジックなし。
        advance_components(now, None, gated=false)
        return deferred.pop_first() or Outcome()

    operandum = event.operandum

    // ゲーティング前にチェンジオーバー状態を登録する。チェンジオーバー
    // 反応自体はそれが開く COD の対象となる。
    register_event(operandum, now)
    gated = cod_active(operandum, now)
    // FRCO の連続の途中。全コンポーネントが tick を受け取る。
    counting = new_operandum is not None

    outcome, held = advance_components(now, None if counting else event, gated)
    if not gated and not counting:
        outcome = deliver_pending(operandum, now, outcome)

    if 罰が発火した:
        // 罰だけ、または `outcome` との差し引き。`deferred` は待つ。
        return 罰の outcome

    if held:
        // 強化子はコンポーネントに設定されたまま残る。時間経過で出た
        // 強化子は渡す。
        if deferred is not empty:
            return deferred.pop_first() with meta["cod_suppressed"] = true
        // それ以外は、この反応が COD のために強化されなかったことを
        // meta に記録する。
        return Outcome::unreinforced_with_meta({
            "cod_suppressed": true, "operandum": operandum,
        })
    if outcome.reinforced:
        return outcome
    return deferred.pop_first() or outcome
```

強化の結果には、必ず `meta["operandum"]` が付く。値は、強化子を生んだ
コンポーネントのキー。コンポーネントは時間だけでも完了するので、最後に
反応した operandum とは限らない。`Conc(Tand(FR 1, FT 5), FR 5)` で左の
コンポーネントが生んだ強化子は、右に反応した後でも左の物になる。

### `advance_components(now, event, gated)`

`deferred` にある強化子の時刻をすべて `now` にしてから、マッチしたコン
ポーネント以外のすべてを `(now, None)` でステップし、マッチしたものは
`(now, event)` でステップする。`gated` のときは、マッチしたものを代わり
に `step_gated` でステップする。他のコンポーネントの強化した outcome は
`deferred` の末尾に積む。`(outcome, held)` を返す。`outcome` はマッチ
したコンポーネントのもの (イベントが無ければ空)。`held` は、`step_gated` がマッチしたコンポーネントに強化子を保持
したときに限り `true`。

根拠: 純 tick で発火する時間ベース・コンポーネント (FT/VT/RT) は、
イベントが別の operandum に到着したからといって暗黙に破棄されて
はならない。

### `step_gated(component, now, event)`

```
if component is FR | VR | RR | FI | VI | RI | LimitedHold:
    probe = deep_copy(component)
    if probe.step(now, event).reinforced:
        component.step(now, None)  // tick のみ: 強化子は設定されたまま
        return Outcome(), held=true
    return component.step(now, event), held=false

out = component.step(now, event)
if out.reinforced:
    pending[event.operandum].push(out.reinforcer)
    return Outcome(), held=true
return out, held=false
```

比率・時隔スケジュールでは、反応をまず複製で試す。強化するはずなら、
本物のコンポーネントには時間の tick だけを渡す。そのため時隔スケ
ジュールはアームされたまま、比率スケジュールは要求数の 1 反応手前
のまま残り、COD 明けの最初の反応がそれを満たし、次の間隔や比率は
そこから始まる。強化しない反応は本物のコンポーネントに適用するの
で、COD 中の反応も比率の数に入る。`LimitedHold` は時間の tick でも
期限を確かめるので、ウィンドウは期限どおりに閉じる。

それ以外のコンポーネント (FT/VT/RT、DRO/DRL/DRH、入れ子の複合)
は tick で強化したり、すべての反応を見る必要があったりするので、
反応を渡さないと強化子が失われるか、コンポーネントの状態が狂う。
そこで反応は通常どおり適用し、出た強化子を `pending` に積む。コン
ポーネント自身の次の周期はすぐに始まる。

Rust 版では型の判定に `Schedule::probe_response` を使う。FR・VR・RR・
FI・VI・RI は自分の `clone` を step して `Some(強化するか)` を返す。
`LimitedHold` は内側のスケジュールの答えを返し、ウィンドウが閉じた後は
`Some(false)` を返す。それ以外のスケジュール (利用者定義の
スケジュールと、`probe_response` を持たない利用者定義のスケジュールを
包んだ `LimitedHold` を含む) は既定の `None` を返して待ち行列の経路に入る。`pending` は
`IndexMap<String, VecDeque<Reinforcer>>` である。

### `deliver_pending(operandum, now, outcome)`

ゲートされていない反応について `advance_components` の後に呼ぶ。
`pending[operandum]` が空なら入力をそのまま返す。そうでなければ、
この反応でコンポーネントが出した強化子を列の末尾に積み、最も古い
ものを `time = now` で渡す。1 反応で渡す強化
子は高々 1 つである。`reset()` は `pending` を空にする。

### `register_event(operandum, now)`

- 史上初の反応 (`last_operandum is None`): operandum を記録し、連続
  をリセット。チェンジオーバーではない。
- `operandum == last_operandum`: 連続をリセット
  (`new_operandum = None`、`consecutive_new_count = 0`)。
- `operandum != last_operandum`:
  - `frco == 0` の場合: `switch_time = now`、
    `last_operandum = operandum`、連続リセット。即時チェンジオーバー。
  - `frco > 0` の場合: `operandum != new_operandum` なら新しい連続を
    始める (`new_operandum = operandum`、`consecutive_new_count = 0`)。
    そのうえで `consecutive_new_count` をインクリメントし、`frco` に
    達したときチェンジオーバーを確定する (`switch_time = now`、
    `last_operandum = operandum`、連続リセット)。

### `cod_active(operandum, now)`

次のすべてが成立するとき `True` を返す:

- `cod > 0`
- `switch_time is not None`
- `operandum == last_operandum` (ゲーティングは切り替え **先** の
  operandum にのみ適用される)
- `(now - switch_time) < cod - TIME_TOL`

## Reset セマンティクス

- 各コンポーネントに対して `component.reset()`。
- `last_operandum = None`
- `switch_time = None`
- `new_operandum = None`
- `consecutive_new_count = 0`
- `last_now = None`
- `pending = {}`
- `deferred = []`

`restart(now, reinforced)` は、コンポーネントと罰のスケジュールに
`component.reset` の代わりに `component.restart` を呼び、ほかは同じことを
する。

## エッジケース

- コンポーネントが `< 2` 個: `Config`。
- 負の `cod` または `frco`: `Config`。
- イベントに未知の operandum: `Config`。拒否された反応は、時計・連続・
  コンポーネントを元のままにする。(このスケジュールを包むスケジュールは、
  エラーが届く時点で既にその step を受け取っている。)
- **ゲーティング順序**: チェンジオーバー反応はそれが開く COD
  ウィンドウに覆われる。新しい operandum に切り替えて同じ反応で
  強化子が設定された場合、その強化子は COD 明けの最初の反応まで
  保持される。
- **tick 側の強化は決してゲートされない**。A 上の反応と B 上の
  タイマー発火強化が同じ `step()` 呼び出しに落ちた場合、B の強化
  は COD ゲートされない。`deferred` の末尾に積み、先に待っているもの
  が無く、反応が強化も罰も受けなければその step で、そうでなければ後の
  step で渡す。
- **同じ tick で複数のコンポーネントが強化子を出した場合**: 挿入順に
  `deferred` へ積み、空いた step ごとに最も古いものを渡す。

## 方向別 COD

`cod_directional` で方向ごとの COD 上書きをサポートする。
`(from_operandum, to_operandum)` → 秒のマップで、マッチする
トランジションが発生したときに、そのスイッチに限り基本 `cod` を
方向別の値で置き換える。自己トランジションおよび負値は構築時に
拒否される (`Config` エラー)。マップに存在しない方向については
基本 `cod` が引き続き適用される。

Rust では `Concurrent` の `cod_directional: IndexMap<(String, String), f64>`
として実装される。Python では `dict[tuple[str, str], float]` のキーワード
引数として公開される。

## 成分形式の罰

`punish: dict[str, Schedule]` (Rust:
`IndexMap<String, Box<dyn Schedule>>`) は、強化判定後に step される
オペランダムごとの罰スケジュールを取り付ける。罰スケジュールは
メイン成分と COD 状態を **共有しない**。これらのサブスケジュール
が発行する負振幅の強化子 (`label="SR-"`) は、返却される `Outcome`
にアクティブな強化子として現れる。同じ step で反応が強化されたとき
は、差し引いた大きさを返す。別のコンポーネントが時間経過で出した強化
子は、後の step で渡す。

## 決定性

コンポーネントの決定性を継承する。複合自体に RNG はない。
`step_gated` の probe は複製なので、捨てた probe は本物のコンポー
ネントの RNG を進めない。

## Swift オリジナルとの差異

legacy Swift パッケージに並立スケジュールは存在しない。本複合は
両ポートで新規実装。
