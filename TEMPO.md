# 速度变化、编曲段落和标记

状态：设计，2026-12-14。用法以 Logic Pro 为准。和其他功能一样有两条硬要求：**两个人共享时结果一样**；**每个功能都有一个 agent 能直接调用的操作**。

## 1. 用户看到的

- **G** 显示全局轨道，在标尺下面：Arrangement、Marker、Tempo。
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
- `Run` 记的是起点，`heard_at` 用同一张速度表从起点往后算。预备拍时速度不变，`Run` 要记下这件事。输入那边的 `Segment` 也一样。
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
- 打印别人听不到的效果器时，`PrintBirth` 的 BPM 也同样处理。

## 6. 一起播放

`Room` 里有开始的拍数、服务器时间和 BPM。收到的人用**自己的速度表**从那一拍往后推算。`bpm` 是那一拍处的速度，两边不一样就说明还没收到同一次修改，像现在一样先等。

## 7. 段落和标记

- `Birth::Marker { tick }`，加上名字、颜色、`START`。
- `Birth::Section { length }`，加上名字、颜色、`LENGTH`、`ORDER`。位置不存，按顺序加起来就是。
- 移动、复制、删除段落归结为一个操作 `rearrange`：把时间线切成几块，按新的顺序排。片段在切口处分开；片段、自动化的点、速度点、拍号和标记跟着各自的块走。块开头没有点时补一个，让每一块里的音量、速度和拍号保持原样。**整个动作是历史里的一步。**
- 别人同时加了东西：它留在原来的时间上。两个人同时挪段落：每个片段听后来的那个人的。

## 8. 操作

| 操作 | 做什么 |
| --- | --- |
| `set_bpm(bpm)`，`set_tempo_at(tick, bpm)` | 开头的速度，某一处的速度 |
| `add_points(Automated::Tempo, …)` 等 | 加、改、移、删速度点 |
| `bend_points(of, ids, bend)` | 渐变或者跳变 |
| `add_marker`、`rename_marker`、`move_marker`、`delete_markers` | 标记 |
| `add_section(name, length)`、`rename_section`、`resize_section`、`split_section` | 段落的框 |
| `move_sections`、`copy_sections`、`clear_sections`、`remove_sections` | 段落连同内容 |

## 9. 怎样验收

1. 没有速度点的老工程：每个配方、每次并轨的文件和以前逐字节相同。
2. 从 100 跳到 140 再渐变到 80：节拍器、音符、自带的延迟、音频片段开头都落在算出来的那一帧，误差不超过 1 帧。
3. 一段不跟随速度的人声跨过速度变化，音高和速度不变；跟随速度的鼓点每一拍都在拍子上。
4. 两个人共享，乐器只有一个人有：两边并轨结果一样（同 `scripts/drive-prints.py` 的标准）。
5. 变速时录音，停下后回放和录的时候听到的对齐。
6. 挪一个段落再撤销，文档完全复原。
