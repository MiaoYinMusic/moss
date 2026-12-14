# 速度变化、编曲段落和标记

状态：已经实现，2026-12-14。两个人的检查见 `scripts/drive-arrangement.py`。用法以 Logic Pro 为准。和其他功能一样有两条硬要求：**两个人共享时结果一样**；**每个功能都有一个 agent 能直接调用的操作**。

## 1. 用户看到的

- **G** 显示全局轨道，在标尺下面，从上到下：Arrangement、Marker、Signature、Tempo。⌥G 选择显示哪几条。
- **Tempo**：一条线。点是一次速度变化，默认直接跳到新速度，也可以设成渐变，拉成曲线。控制条里的速度显示播放头处的速度，改它就是改播放头前面的那个点。没有点时和现在一样，整首歌一个速度。
- **Marker**：在某个位置记一个名字，比如“副歌进”。
- **Arrangement**：把歌分成段落（Intro、Verse、Chorus），从头开始，一段接一段，中间没有空。拖动一段，这一段里所有轨道的内容一起走，后面的让开；⌥ 拖是复制；删除先清空内容，再按一次去掉这一段，后面的往前补。

## 2. 速度怎样存

工程的 `Field::BPM` 还是原来的意思：开头的速度。变化的地方是自动化点，地址是新的 `Automated::Tempo`，值是 BPM。`add_points`、`change_points`、`move_points`、`delete_points`、复制、粘贴、撤销、共享都沿用现有的，agent 也只学一套。

- 点的字段 65（`Field::BEND`，早就留好了）：没有值，速度保持到下一个点再跳；有值（−1 到 1），从这个点渐变到下一个点，0 是直线。
- 渐变在内部是一串小台阶，每个十六分音符一级，Logic 也是这样。所以**速度在任何时候都是一段一段不变的**，换算只有加减乘除，两台 Mac 算出来的数字完全相同。不能用 `ln`、`powf` 这类结果可能随系统版本变的函数。
- 位置 0 或更早的点不算数，开头的速度由 `BPM` 决定。`set_bpm` 改开头的速度，`set_tempo_at(tick, bpm)` 改那一处正在起作用的速度。

`TempoMap` 由 `Project` 算好，别处只用它换算：

```rust
impl TempoMap {
    /// Frames at SAMPLE_RATE since tick 0. Negative before it.
    pub fn frames_at(&self, tick: f64) -> f64;
    pub fn tick_at(&self, frames: f64) -> f64;
    pub fn bpm_at(&self, tick: f64) -> Bpm;
    /// `Some` if it does not change between these two.
    pub fn steady(&self, start: Ticks, end: Ticks) -> Option<Bpm>;
    /// The part from `start` on, with `start` as its zero.
    pub fn from(&self, start: Ticks, end: Ticks) -> TempoMap;
}
```

`Project::bpm()` 只剩下“开头的速度”这一个意思。所有拿它来换算的地方都要改成 `tempo()`，逐个检查。**没有速度点时，所有数字、配方的哈希和文件必须和以前一模一样**，否则每个老工程都要重新渲染。这一条要有测试。

## 3. 引擎

引擎里位置和时间的换算只在 `Stretch` 一处。它从“起点 + 每帧多少 tick”变成“起点 + 速度表”：

- `Plan.bpm` 换成 `Plan.tempo: TempoMap`（里面是 `Arc`，音频线程只读，不分配内存，也不在那里释放最后一份）。
- 音符、控制器、自动化、循环、节拍器都经过 `tick_at` 和 `frame_of`，自动变对。
- 音频片段从准确的那一帧开始，按自己的速度放完，和现在一样。
- 给插件的 `Transport`：当时的 BPM、拍数，以及 `position_samples = frames_at(position)`。
- 预备拍用开始录音处的速度，不看前面的变化。
- 速度表在每次变速处结束当前音频块，下一块给插件新速度，正在响的音符和音频不打断。每段恒速时间用一个 `Run`，只传起点和速率，`heard_at` 和输入的 `Segment` 因此仍是直线换算。这样跨线程的播放头环形缓冲只存数字，不用保管旧表。录音按连续性把这些段合到同一遍里。
- 播放中改速度：从现在的 tick 继续，和今天改 BPM 一样。

## 4. 音频片段

片段在时间线上的长度由两张表决定：工程的速度表，和录音自己的速度。

- **录音自己的速度**：录的时候工程可能正在变速，所以录音除了 `bpm`，还可以有一张表（来源对象上新的 `Field::TEMPO`，相对于第 0 拍）。没有就是固定的 `bpm`。分段文件夹也一样。
- **不跟随速度**：声音按原速放。时间线上的一点对应录音里同样秒数的一点，所以跨过速度变化时，`Clip` 里“来源 tick ↔ 时间线 tick”的换算是折线，不再是一个 `ratio`。`to_source`、`to_timeline`、`edge_at`、`tick_of_frame`、`frame_of_tick` 都走同一个函数，画波形也走它。
- **跟随速度**：拍子对拍子。片段范围里速度和录音的速度都不变时，还是一个 `speed`，和现在一样。否则把两张表和 Flex 标记合成一张 `FlexMap`（`speed` 是 1），交给现有的拉伸。
- **循环**：每一遍用 tick 排，长度一样。不跟随速度的声音在每一遍里按自己的速度放，不够长就留空，太长就切掉。

## 5. 别人听到的：渲染和打印

- 渲染乐器的配方里，原来的 BPM 换成“这一遍所在位置的速度表，从来源的第 0 拍算起，到来源的结尾”。不变时哈希和以前一样。
- 同一个来源放在速度不同的两处，是两个配方，渲染两份；循环的每一遍也是。相同的只渲染一次。
- `Version` 记下渲染时的速度表（版本对象上的 `Field::TEMPO`）。配方对不上时，用两张表合成 `FlexMap` 拉伸着先听，和今天“换了速度先拉伸”一样。
- 变速工程并轨时，如果一个乐器每遍的渲染都已在本机、配方都对，插件也没有待保存的改动，乐器主人也用这些渲染。这样循环起点落在两帧之间时，两个人不会因为取整顺序不同而错开一帧。实时播放仍用乐器。
- 打印别人听不到的效果器时，保留 `PrintBirth` 里的起始 BPM，变化另写在打印对象的 `Field::TEMPO`，旧版仍能读。

## 6. 一起播放

`Room` 里有开始的拍数、服务器时间和 BPM。收到的人用**自己的速度表**从那一拍往后推算。`bpm` 是那一拍处的速度，两边不一样就说明还没收到同一次修改，像现在一样先等。

## 7. 段落和标记

- 标记用 `Birth::Marker { tick, author }`，改位置写 `START`。按时间排列，同一时刻按编号排。名字写在 `NAME`，留空就按现在的顺序显示 “Marker 1”、“Marker 2” 等，有名字的也算在内。
- 段落用 `Birth::SongSection { length }`，右边界离开出生处多远写 `RIGHT`，左边界写 `LEFT`，长度是出生长度加 `RIGHT` 减 `LEFT`，名字和顺序用 `NAME`、`ORDER`。两个人同时拖一段的左右两条边界，两次都算数。空名字按顺序显示 “Section 1” 等。第一段从零开始，每一段接着上一段。拖边界只改两边的长度，最后一段的右边界只改它自己。拆分也只改框，右半沿用原名；没起过名的段落和标记，复制和拆出来的也没有名字，仍按顺序编号。
- 第一次按 Delete 清掉选中段落里的片段，包括静音的和循环出来的部分，框、标记、速度、拍号和轨道自动化都留在原地。段落里已经没有片段时，再按 Delete 才把这段时间整个拿掉。
- 移动、复制、移除共用 `rearrange`。按新顺序列出原曲的时间范围，最后接上段落以后的全部内容。左端算在里面，右端属于下一块。原来相邻、现在还相邻的先合起来再切，拖回原位不写历史。多选按歌里的先后顺序插入。
- 切口两边共用声源。循环从中间切开时，先放完这一遍，再接上完整的循环。不跟随速度的录音从原来的时间表算出切口，在新位置从切口开始放。切口落在声源的两个 tick 之间时，另存相差的帧数。循环中途变速时，保留每遍之间的拍数。渐变跨过切口时记下已经走过的毫秒数。复制和 ⌥ 拖片段一样，音符和合成可以单独改，配方相同就用原来的渲染。
- 轨道自动化在接缝两侧按需补点，左边取切口前一个 tick，右边取切口本身。没画过的曲线不补。乐器的参数曲线留在声源里。速度渐变整个搬走时仍能改弯度，切开或起点挪到零时照 `TempoMap` 的台阶写点。零点的速度写 `BPM`。拍号和标记也随段落走。
- 整个动作一步撤销。别人同时加的东西留在原来的时刻。两个人同时移动同一个片段，按修改编号取后写的位置。共享时可以用 `Editor::group_within(moss_sync::MAX_CHANGE, …)` 包住操作，修改或撤销太大就整步退回。

## 8. 操作

| 操作 | 做什么 |
| --- | --- |
| `set_bpm(bpm)`，`set_tempo_at(tick, bpm)`，`set_tempo_of(id, bpm)` | 开头的速度，某一处起作用的速度，指定的那个速度点 |
| `add_tempo_point(tick, bpm)` | 新的速度点。落在渐变中间时，渐变照原来的弧线穿过它；`bpm` 是 `None` 就不改变听到的速度 |
| `clear_tempo_from(tick)` | 拿掉这里以后的速度变化，前面听起来不变 |
| `add_points(Automated::Tempo, …)` 等 | 加、改、移、删速度点 |
| `bend_points(of, ids, bend)`、`bend_tempo_start(bend)` | 渐变或者跳变，后一个管开头的速度 |
| `write_tempo(changes)` | 一次写好一段速度，每处有时间、BPM、渐变，代替那段时间里原来的点。0 是开头的速度。`write_automation` 不接受速度，会指到这里 |
| `Project::tempo_points()`、`tempo_point_at(tick)` | 读速度点，包括开头 |
| `Project::markers()`、`Project::song_sections()` | 按时间读标记和段落 |
| `add_marker(tick, name)`、`rename_marker(id, name)`、`move_markers(ids, by)`、`delete_markers(ids)` | 标记，移动量是有正负的 tick 数 |
| `add_song_section(name, length)`、`rename_song_section(id, name)` | 在末尾加段落、改名 |
| `resize_song_section(id, length)`、`split_song_section(id, at)` | 改长度、在全曲的某个 tick 拆分，返回右半的编号 |
| `move_song_sections(ids, before)`、`copy_song_sections(ids, before)` | 连内容一起插在指定段落前，`None` 表示末尾。复制返回新段落的编号 |
| `Project::song_section_has_content(id)` | 任何轨道有片段和这一段重叠就算有内容 |
| `clear_song_sections(ids)`、`remove_song_sections(ids)` | 清空片段、移除整段时间 |

## 9. 怎样验收

1. 没有速度点的老工程：每个配方、每次并轨的文件和以前逐字节相同。
2. 从 100 跳到 140 再渐变到 80：节拍器、音符、自带的延迟、音频片段开头都落在算出来的那一帧，误差不超过 1 帧。
3. 一段不跟随速度的人声跨过速度变化，音高和速度不变；跟随速度的鼓点每一拍都在拍子上。
4. 两个人共享，乐器只有一个人有：两边并轨结果一样（同 `scripts/drive-prints.py` 的标准）。
5. 变速时录音，停下后回放和录的时候听到的对齐。
6. 挪一个段落再撤销，文档完全复原。
