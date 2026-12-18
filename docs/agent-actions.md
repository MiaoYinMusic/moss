# 操作层：agent 怎样在 Moss 里干活

状态：操作层、窗口接入和本机 MCP 已实现，2026-12-14。接着 [extensions-and-mcp.md](extensions-and-mcp.md) 第 6 节。目标是 agent 能帮人编曲，做出来的全是 Moss 里能继续改的东西，两个人共享时一样有效。

## 1. 放在哪里

`crates/actions`（`moss-actions`）不依赖窗口。MCP 和测试使用同一份操作清单，以后的命令搜索也可以复用。

```text
 moss mcp ─► 本机 socket ─► Workspace ─┐
 测试脚本 ─────────────────────────────┴─► moss-actions ─► Session / Editor ─► 工程、历史、共享
```

每个操作是一个带说明的结构，参数的 JSON 格式由它自动生成，说明只写一次：

```rust
/// Move notes and hits of recordings onto a grid.
#[derive(Deserialize, JsonSchema)]
struct Quantize {
    regions: Regions,
    /// The smallest note value, such as "1/16" or "1/8T".
    grid: Length,
    /// Where the second of two grid steps lies, in percent. 50 is straight, 67 is a triplet feel.
    swing: Option<f64>,
    /// How far they move, in percent.
    strength: Option<f64>,
}
```

## 2. 一次请求

```json
{"label": "Swing the whole song",
 "actions": [
   {"do": "swing", "regions": "all", "grid": "1/16", "amount": 60},
   {"do": "add_track", "kind": "instrument", "name": "Pad", "as": "pad"},
   {"do": "add_region", "track": "pad", "at": "17", "length": "1 bar", "notes": [["17.1", "4 beats", "C3", 80]]}]}
```

- **一次改动工程的同步请求是历史里的一行**，写着“agent，替 A”，在历史窗口里单独撤销，agent 自己也能撤销。A 的 ⌘Z 不碰它，否则 A 弹琴时可能撤掉 agent 刚做的（见 collaboration.md 第 4 节）。任何一个操作失败，整次都不做。
- 后面的操作能用前面新建的东西。`as` 给它起个名字，去掉两头的空白后不能为空。不能用发过的小写短编号，也不能用 `all`、`selected`、`next`、`off`、`No Output`、`Stereo Out`，不分大小写。参数名写错会报错并列出可用的字段。
- 先读后改：录音的起音、响度这些要花时间的，先在后台算好，算好了再一口气改完。等的时候工程被别人改过，就按改过的样子做。
- 超过一次能同步的大小，就拒绝，并说怎样分开做。
- 工程打开期间，所有连接共用最近 100 个带 `id` 的成功答复。断线重连后，同一人、同名 agent 用同一编号、标签和操作重发，返回原答复，并带 `repeated`，说明这次没有再做一遍。两个同名 agent 这样发也只做一次，所以每次请求都要用新编号。每个连接还保留自己最近用过的 100 个编号。超过保留范围或重新打开工程后，先查历史再决定是否重发。后台任务已结束的，改给任务结果或错误。失败或取消后，换新编号才能再跑。同一个连接用同一编号发别的请求会报错。新连接可用相同编号发不同的请求。这一步撤销后再发原编号会报错。想重做要换新编号。

## 3. 怎样称呼东西

| | 写法 |
| --- | --- |
| 轨道、片段、插件、总线 | 短编号，如 `t3`、`r12`、`s5`，发送用 `b1`、标记用 `m1`、段落用 `a1`、和弦用 `h1`、混音组用 `g1`、采样区用 `z1`。第一次提到时分配，工程打开期间所有连接共用。编号只用小写，`A1` 是名字。编号与另一项的名字完全相同时，拒绝操作并列出两者的编号。东西删掉或撤销后，原编号会报错，不会改按名字找。恢复后原编号仍有效。轨道、段落和标记也可以写名字，同名时请用编号 |
| 位置 | 小节.拍.十六分.tick，如 `"17"`、`"17.3"`、`"17.3.2.120"`。tick 可带小数，如 `"1.4.4.240.9375"`。读出的位置不舍去零头，写入时四舍五入到 1/16 tick。拍、十六分、tick 从 1 开始，都必须在该小节、该拍、该十六分内，tick 小于 241。4/4 下下一小节写 `2`，不能写 `1.5` |
| 长度 | `"2 bars"`、`"3 beats"`、`"1/16"`、`"1/8T"`、`"1/4."`、`"30 ms"`。只在首尾都对齐小节线时读作整小节。tick 可带小数。毫秒从这段长度的起点按沿途的速度换算，跨过变速也准。格子（`grid`）只收音符时值、拍、小节和 tick。`move_regions`、`change_notes`、`flex_marker`、`move_pitch_notes` 的 `by` 可带负号，如 `"-30 ms"`，从原位置往回算 |
| 音高 | `"C3"`（中央 C，和 Logic 一样）或者 0–127 |
| 一批片段 | `"all"`、`{"track": "Bass"}`、`{"from": "17", "to": "25"}`、`["r3", "r4"]`、`"selected"` |
| 旋钮 | 用它的名字和单位：`{"Threshold": "-18 dB"}` |

音符、遍、合成、起音和 Flex Pitch 音符用序号指。序号指的是这个连接上次看到的那一个，来自 `read`，或者 `do` 的结果里给出的序号。别人增删以后也不变，翻页时前后几页合在一起。这个片段的这类序号还没看过时，按请求开始时的顺序数，同一请求里前面的操作不会让后面的序号移位。那一个已经没有了就拒绝，并说是谁删的。没看过的序号，只有看过的都还在原位时才接受，否则要重读，不会猜。前后两次看到的序号对不上时，旧的作废。每个连接最多记 50000 个，超出时先忘掉最久没用的片段，忘了的也要重读。断线重连后从头算，短编号仍有效。

按范围选片段时，算上循环，右边缘要晚于 `from`，左边缘要早于 `to`。静音的也算，不算边缘外的余音。

**点名的和一批的不一样**：点名的做不了，整次请求就失败；“全部”里做不了的跳过，结果里写清楚是哪几个、为什么，例如 r4 是 Ben 的。返回的 `left_out` 里，编号、名称、原因和主人分别放在 `region`、`name`、`reason`、`owner`。

## 4. 读

人能看见的，agent 都要能读到。

| 工具给的 | 内容 |
| --- | --- |
| 工程 | 名字、速度、拍号、调号（定过才有）、和弦数、段落、标记、轨道（谁的、什么乐器、推子）、每条轨道有哪些片段 |
| 片段 | 音符、弯音、踏板、裁剪、增益和渐变。录音按实际播放顺序列出起音的位置和强弱。倒放时位置也跟着变。关闭 Flex 后显示原来的位置。只固定边缘的标记不算起音 |
| 混音 | 通道条、发送、效果器和每个旋钮现在的值、范围、单位；自动化曲线 |
| 听 | 某条轨道或整首歌某一段的峰值、响度、频谱，改之前和改之后可以比 |
| 选中的 | 人现在选中了什么、播放头和循环在哪里。这样人可以在 Moss 里指，再对 agent 说“这里” |
| 历史 | 最近谁改了什么 |

`ActionRunner::look` 先给概况和短编号。`ActionRunner::read(session, pointing, what)` 的 `what` 是 JSON，如 `{"kind":"strip","track":"Bass","skip":0}`。数值和位置可原样写回。`text` 是显示用的近似值。答复中的名字最多 200 个字符。截短时最后一字是“…”，请用短编号查找。人写的名字和文字在各自的字段里，`names_are_data` 提醒调用方把它们当作数据。

| kind | 还要给什么 |
| --- | --- |
| `project`、`pointing`、`tempo`、`signatures`、`history`、`plugins` | 无。`plugins` 的 `items` 只读已安装插件的缓存，`format` 是 AU、VST3 或 CLAP。另列 `built_in` 下的乐器 `instruments`、音频效果 `effects` 和 MIDI 效果 `midi_effects` |
| `keys`、`chords` | 无。调号按位置列出，如 `["1","Am"]`。没人定过调时是空的，从某处起又没有调时写 `not set`。和弦有短编号、位置、和弦符号、长度和组成音，指定的低音排在最前面 |
| `markers`、`sections` | 无。选过颜色的给出 `colour`。段落里有和弦时给出 `chords`，每小节一格，用 `\|` 隔开。写这一小节开始的和弦，第一格也写从前面延续过来的和弦。只有延续的和弦写 `%`，整小节没有和弦写 `N.C.`。超过 64 小节，后面用 `…` 代替 |
| `check` | 可选 `from` 和 `to`。交出整首歌之前的检查，见下文 |
| `groups` | 无。给出每组的名称、颜色、成员和所有联动开关 |
| `automation` | 不给 `track` 时按曲线分页，每项有通道条 `track`、控件（`control`、`send` 或插槽和旋钮、参数）、点数 `points`、首尾位置 `from` 和 `to`。给了 `track` 就逐点列出。速度另读 `tempo` |
| `strip` | `track`，如 `"t1"`。通道条列出组、Flex 模式、MIDI 效果、乐器和音频效果、侧链来源、输出对及对应通道条。Drums 的 `pads` 把鼓名映射到音名 |
| `knobs`、`parameters`、`presets` | `slot`，如 `"s1"`。`knobs` 和 `presets` 也可在插入前给自带效果器或乐器名，例如 `{"kind":"knobs","slot":"EQ"}`。每行依次是旋钮名、范围或选项、默认值、数值的单位。Limiter 另有 `ceiling` 说明真峰值余量。Chord 的 `voice_off` 说明 `25 st` 关闭该声部，已插入的 Chord 另列逐键和弦。AU 和 VST3 参数来自运行中的实例。`knobs` 也可以给 `track`（这条轨道的全部 MIDI 效果、乐器和音频效果）或 `slots`（编号列表），只列拧过的旋钮，见下文 |
| `zones` | Sampler 的 `slot`。列出源录音的编号 `recording`、文件名（无原文件名时用片段名或 `recording`）、根音、键域、力度范围、起止与循环时间、交叉渐变、增益、声像、音分、互斥组和倒放 |
| `pitches` | 开了 Flex Pitch 的录音片段 `region`。分析没完会提示稍等。列出音名、偏差音分、位置、长度、电平和逐音调整，片段移调前的值。给 `take` 只看那一遍，不切换播放。合成省略 `take` 按听到的顺序列，位置和长度截在合成的切口。每行的 `take` 和该遍里的 `number` 可一起用来改音 |
| `region`、`details`、`takes`、`flex` | `region`，如 `"r1"`。`details` 也能用和 `region` 一样的 `regions`，每页最多 100 个片段，按 `more` 和 `skip` 续读，省略的字段同样列在 `defaults` |

`read history` 默认 20 行，可给 `limit`（1 到 100）和 `skip`。`undoable` 就是现在用 `undo` 撤销整步会不会成功，是真的试过的。每页最多试 50 毫秒左右，来不及试的没有这个字段。agent 的撤销也有步骤编号。重做后原步骤重新生效。人在窗口里的编辑没有步骤编号。给 `{"kind":"history","step":12}` 可查当前用户的第 12 步写了什么。别人的步骤带名字，如 `"Ben 12"`，同名会加序号，照抄就能查。按类列出短编号和 `fields`。片段另列音符增改删数，曲线列出写入点的起止位置。曲线用 `target` 指明，速度点、拍号和调号用 `at`，没有编号。每类最多 100 项，各类共用 `skip`。加上 `region`，如 `{"kind":"history","step":12,"region":"r1"}`，单看这一步前后片段里的 MIDI 音符。`before`、`after` 各列当时可见的起点、长度、音高、力度，顺序同 `read region`，各 100 行，共用 `skip`。以后改过或撤销了仍能查。

`read flex` 的 `items` 列出标记和源文件帧号。分析完成后，`hits` 列出第一遍的起音，从 1 编号。和量化一样，标记连同它前后 20 毫秒内的起音算一个。两列共用 `skip`，各页最多 100 项，余数分别看 `more` 和 `more_hits`。

`look` 和 `read project` 的 `bpm` 是开头的速度。有多处速度时，另给播放头处的 `bpm_at_playhead`。拍号写成 `[小节, 拍号]`。变拍截短了前一小节时另写实际长度，如 `["3","3/4",{"previous_bar_length":"2 beats"}]`。`read signatures` 也这样写。`set_signature` 在小节中间变拍时返回 `shortened_bar`（`bar` 和 `length`）和 `later_bars_renumbered:true`。

`read region` 也能用 `regions` 代替 `region`，选法见第 3 节。例如 `{"kind":"region","regions":{"track":"Bass"}}`。没有匹配的片段时，读返回空列表，改才报错。`items` 每页最多 100 个片段、共 1500 个事件。`more` 是还没读完的片段数。只要大于零，下次就把答复里的 `skip` 原样传回，接着读。同一片段可能跨页。批量读时，各片段省略的字段和值列在 `defaults`，单读时给全。`shares_notes_with` 列出共用音符的其他片段。单读片段时给全，其他地方只列前四个，余数在 `more_aliases`。

`read check` 一次查完机械的错误，不用再把整首歌读一遍。例如 `{"kind":"check","from":"9","to":"17"}`。它按实际弹出的音来查：算上循环、共用音符的片段和修剪，切开的片段里延续的音不算截断。每张表有 `columns` 和 `rows`，按位置排序（`not_heard` 按轨道），最多 50 行，余数在 `more`。把 `from` 设为最后一行的位置再查一次，就能看到后面的。没有问题的表不出现。

- `empty_regions`、`empty_muted_regions`：没有音符的片段。`controllers` 大于零时里面还有控制器或自动化，不要随手删掉。
- `overlaps`：同一轨上叠在一起的片段。静音的片段不算。录音把听得到的那一个写在前面，和实际播放用同一条规则。
- `out_of_step`：Quantize Locked 的轨道上，同一遍录音不再一致的两个片段。`what` 是 `take`（选的遍不同）、`markers`（Flex 标记不同）、`flex`（Flex 模式不同）、`timing`（位置、拉伸、循环或跟随速度不同，按量化时的容差判断）或 `crossfade`（交叉渐变不同）。`at` 是出问题的那一截的开头或交叉渐变的接缝。`apart_ms` 是相差的毫秒数，越走越远时取这一截里最大的差，交叉渐变比长度，只有类型或曲线不同时是 0。长度只差不到 50 毫秒、类型和曲线又相同时不列。一支话筒和其余几支都错开时，每处只列一行，对的是其余里的一支。`set_tempo`、`write_tempo`、`edit_change`、`move_regions`、`trim_region`、`split_regions` 和 `set_region`（包括 `stretch_percent`）也在自己的答复里列出新出现或距离变了的行。
- `cut_by_sections`：段落边界切过的片段。弱起的片段也会列出，不一定是错。
- `unavailable_audio`：范围内还没到或读不出的声音。同一轨上的同一份文件只列一行，给出轨道、录音编号、名字、种类、状态、已到的百分数（不详时为 `null`）和用到它的片段编号。种类有 `recording`、`sample`（只算实际触发的采样区）和 `plug-in sound`（别人的插件渲染好的声音，有旧版本顶着时不列）。`downloading` 表示还在传，`loading` 表示正从本机读取，`missing` 表示眼下没人能传，`damaged` 表示文件损坏。
- `not_heard`：有片段却听不到的轨道和原因：静音、全程静音自动化、推子到底、`No Output` 又没有打开的发送、后面的总线静音、没有乐器、乐器旁通、Sampler 没有采样、录音还在下载或缺失、插件缺失或出错。只影响一部分片段时另列片段。独奏写在 `remarks` 里，只影响本机。
- `effects_not_heard`：本机听不到的效果器和原因。`read strip` 在这个插件的 `not_heard` 里写同一句。
- `unmapped_notes`：自带 Drums 没有对应鼓垫或 Sampler 没有匹配音高和力度的采样区。按轨列出第一次的位置、次数和音名，算上循环和 MIDI 效果。已列在 `not_heard` 里的片段不算。
- `cut_notes`：超出片段末尾而被截断的音。`note` 是 `read region` 里的序号，片段左边界之前开始的音没有序号。
- `struck_again`：同一条轨道上，前一个音还没停就又弹了同一个音高。后一个音会截断前一个。同一片段里的用 `remove_overlaps` 修，同时起音的选出来用 `join_notes` 合并。
- `semitones`：相差半音、小九度或再加几个八度的两个音，同时响至少三分之一拍且不少于 200 毫秒。只查听得到的 MIDI 轨道，不含鼓。这只是提示，不一定是错，要听了再决定。

`cut_notes`、`cut_by_sections` 和 `struck_again` 忽略短于 1/64 音符的越界或重叠。同一个音在循环和共用音符的片段里反复出现时只列第一处，次数在 `times`。`semitones` 算上 MIDI 效果，`cut_notes` 和 `struck_again` 不算，`remarks` 会写出是哪些轨道。延音踏板和音色的余音都不考虑。

`look`、`read project` 和 `read strip` 里，跟着曲线走的控件记在通道条的 `automated` 里，如 `["volume","pan",{"send":"b1"}]`。没有就省略。默认开着自动化，关掉才有 `"automation":false`。删掉一条曲线用 `delete_automation`，只给 `target`，其余曲线继续走。

`read knobs` 给 `track` 或 `slots` 时，每个效果一项，有侧链时用 `side_chain` 列出来源。`knobs` 写成 `{"Threshold":"−30 dB"}`。只列与默认值不同的旋钮。有 `preset` 时，列的是与这个预置不同的旋钮。工程不记载入过哪个预置，`preset` 是旋钮最接近的那一个。有自动化曲线的旋钮只在 `automated` 里列名字。`preset` 和 `knobs` 可以原样交给 `set_effect`，数值按显示的精度取整。AU 和 VST3 最多列 100 个，余数在 `more_knobs`。没有在本机运行时，`unknown` 写明原因，`owner` 是主人。

大工程的 `look` 标有 `compact:true`，片段只保留编号、位置、长度和共用音符的关系，插件和发送可能只给数量。用 `read strip` 和 `read region` 取详情。除历史列表外，长列表每页 100 项，单读一个片段时，音符、控制器和起音各自每页 500 个。`skip` 从 0 开始。并列的列表共用一个 `skip`，`more` 是各列表剩余数的最大值。概况没读完用 `read project` 续读，轨道里的片段没读完用该轨的 `read strip` 续读。片段的 `notes` 只统计起点在裁剪范围内的音符，按读出的顺序从 1 编号，控制器另计。

文件还没到时，`read details` 在知道进度时给出 `percent`（0 到 100）。一个片段缺好几份文件时，`percent_by_recording` 按录音编号给出各自的进度。

`read details` 的 `hidden_left` 和 `hidden_right` 分别给出两边裁掉的音符数和控制器事件数。`read region` 给 `hidden:true` 会一并列出这些事件。隐藏事件末尾附有 `hidden`（`left` 或 `right`）和离源开头的 `source_ticks`，不占可见音符的编号。`initial_controllers` 列出开头继承的控制器值。`rings_in` 列出在左边缘之前开始、延续进来的音，格式同 `events`，位置是真正的起点。这些音没有编号，要到露出起点的片段里改。只选到这种音时，报错会写出是哪个片段。

## 5. 改

名字和参数跟着现有的功能走，按类分：

- **轨道和混音**：新建、改名、删除、复制、排列、颜色、音量、声像、静音、输出、总线、发送、效果器和旋钮、自动化曲线。
- **片段**：移动、复制、删除、拆分、拼合、裁剪、循环、静音、增益、渐变、跟随速度、分段和合成。
- **音符**：新增、修改、删除、移调、力度、长度、连奏、弯音和踏板。
- **时间**：速度、拍号、调号、和弦、标记、段落，以及下面这一组。
- **文件**：导入录音和 MIDI、工程内导出、就地并轨、归一化和测量。

`add_region` 按给定的 `length` 建立 MIDI 片段。音符可以长过片段，保留全长，播放到右边缘就截住。这时固定右边缘，片段至少要有 1 tick。结果的 `past_end` 按 `read region` 的顺序列出越过末尾的音符编号，从 1 开始。没有这样的音符就省略该字段，片段仍可随以后追加的音符变长。`add_notes` 向已有的片段追加。

音符位置默认用歌曲位置。`relative:true` 把片段开头记作 `1`。按歌曲的小节线数小节，保留片段开头离小节线的时间差，再按目标小节的拍号数拍。用 `bars` 表示长度、复制间隔或鼓的 `step` 时，整小节按沿途实际的小节线数，余下的小数按到达的小节折算。`move_regions` 的 `"by":"-1 bar"` 往前数一小节，保留离小节线的距离。例如从第 1 小节起，拍号从第 2 小节改为 3/4，`1.5 bars` 就是第一小节加一拍半。`drums` 可用鼓垫名或 General MIDI 鼓名。内置 Drums 只接受能发声的键，`Low Tom` 用它的鼓垫键 41，其他乐器用 General MIDI 的 45。鼓的 `step` 用拍时，每格按当时的拍号算。`repeat_bars` 从第一小节算起，重复后不能超过片段。音符都从第一小节起音，起音和片段起点在小节内的偏移都须放得进较短的小节，放不下时可把片段移到小节线上再重复。下例把第一小节重复到四小节，鼓默认每格十六分音符，`X` 是重音。

```json
{"do":"add_notes","region":"r1","relative":true,"repeat_bars":4,
 "notes":[["1","1 beat",["C3","E3","G3"],90]],
 "drums":{"kick":"X...x...x...x...","snare":"....x.......x..."}}
```

`change_notes` 改力度时三选一。用 `velocity` 统一设值，`scale_velocity` 按百分比缩放，`add_velocity` 加减整数（−126 到 126）。例如 `"add_velocity":-10` 让每个音轻 10，保留原来的力度差，碰到 1 或 127 时逐音截住。

`split_notes`、`join_notes`、`remove_overlaps`、`change_notes`、`delete_notes`、`transpose`、`legato`、`change_speed`、`quantize`、`swing`、`align`、`apply_groove`、`humanize` 的 `choose` 可以只匹配部分片段。没匹配的片段编号列在 `without_match`，全部匹配就省略这个字段。一个音都没选到才报错。点名了别人锁住的片段仍会失败。`choose` 的 `pitch` 可以是一个音高，也可以是最低和最高两个。用 `numbers` 只选这些编号，`except` 排除这些编号，都只给一个片段。改音符或控制器时，`linked_regions` 列出因共享内容而跟着改变的片段，也包括列在 `without_match` 或 `left_out` 里的替身。片段自动变长时，`grew` 按编号列出新的结束位置。一起选中的替身按共享的音符算一次，`split_notes` 用上每个替身里的切点。`legato` 和 `change_speed` 遇到共享音符的片段边缘不同、做法冲突时，先用 `make_independent` 分开。录音时不能改动已有片段里的音符，请先停止录音。

`transpose` 给 `semitones` 按半音移 MIDI 音符。整段录音移调用 `set_region` 的 `transpose`。也能给 `steps` 和 `scale`，按音阶级数移 MIDI 或 Flex Pitch 音符。如 `{"do":"transpose","regions":"r5","steps":2,"scale":"C major"}` 把 E 移到 G，F 移到 A，F♯ 还是比 F 高半音，移到 A♯。音阶同 `correct_pitch`，两者也接受 `set_key` 的写法，如 `Am`、`Bb`、`F#m`。保留颤音和偏离最近琴键的音分。`notes_moved` 是移动的音符数，`outside_scale` 列出原先在音阶外的音，`unisons` 列出原来不同、现在同时落在一个键上的两个音。各最多 50 行，其余的数目写在 `more_outside_scale` 和 `more_unisons`。鼓的每个键是另一件鼓，用 `all` 或只给范围时跳过，列在 `left_out`。点名片段或轨道才会移，移过的列在 `changed_drums`。`take` 只用于录音。

`write_controller` 和 `delete_controller` 接受控制器编号或读出的名称，如 `pressure`、`controller 74` 和 `pitch bend`。`write_controller` 的点要在 `to` 之前。若在 `to` 补写了原值，结果的 `restored` 给出这个值。弯音、压力、调制轮和踏板没有原值时回到 0，其他控制器没有原值就不补。踏板值达到 0.5 就算踩下。删除松开事件时，若之前已踩下，就在删除范围的起点松开。

- `set_region` 的 `gain_db` 会存进 MIDI 片段。乐器实时演奏时听不到这项增益，答复的 `gain_not_heard.regions` 列出这些片段。可用 `set_strip` 的 `volume_db` 调整整轨音量，或用 `change_notes` 的 `velocity` 改音符力度。
- `set_region` 的 `loop_until` 可以给位置、`"next"` 或 `"off"`。给位置时只在执行当时检查同轨的下一个起点。只有 `"next"` 会跟随以后的改动。给定位置超过下一个起点时，结果的 `loop_until` 按片段编号列出提前停下的位置。没有空间时，点名的报错，批量的列在 `left_out`。若要改变时长，先用一次 `set_region` 设置 `stretch_percent` 或 `follow_tempo`，再用一次设置循环。MIDI 片段一开循环就固定每遍的长度，关掉仍保留。改音符和控制器不改变每遍的长度，用 `trim_region` 改边缘。
- `copy_regions` 给了 `to` 就从那里复制。省略时从原片段后面找，每隔 `every` 看一次，整组在各自目标轨道上都有空位才放下。可以反复发，也可用 `times` 连续复制（1–500，默认 1）。默认间隔是整组选区的跨度，循环到下一片段的只算一遍。每轮按原片段起点从早到晚排列。`at` 和返回的 `regions` 一一对应，`as` 指第一份。
- `join_regions` 不能混合静音和发声的片段。`duplicate_part` 保留拆开的两半之间的联系。截取录音时，普通渐变只保留范围内原有的部分。复制交叉渐变时尽量框住整个渐变。只框住接缝和两边的一部分，框内的混合比例不变，两条录音都不会伸出复制范围，0.2.3 按留下的长度缩短渐变。只框一侧、不含接缝时，不会带上另一条录音。渐变只用于录音。只改一端的渐变不会改变另一端。
- `read takes` 只列片段露出的部分，可以原样写回 `comp`。完全没露出的遍标 `hidden:true`，序号不变。
- `choose_take` 和 `comp` 对 Quantize Locked 的同一遍录音一起生效，跟着换的片段列在 `moved_with`。有一支麦克风没有一起录的那一遍时，都不改并报错。
- `comp` 选的遍必须覆盖指定的整段。`new:true` 先把当前听到的内容另存为新合成，再按 `parts` 改。省略 `parts` 就只另存。返回片段号和合成序号。循环的合成有空白或分成几段时，先关掉循环再用 `flatten_takes`。拼合后仍从接缝开始过渡 10 毫秒，0.2.3 按居中的交叉渐变播放。拼合与选遍或改合成撞在一起时，先到服务器的整步留下，后到的整步收回，作者在 `yours` 里收到 `taken_back`，接着在同一个合成上改的几步也一起收回。拼合拆开的一半与合并两半撞在一起时也一样。`moved_with` 也包括点名的轨道上跟着变的其他片段。
- `split_regions` 或 `slice_at_hits` 切开循环片段后，只有最后一段继续循环。结果的 `repeats` 按原编号列出继续循环的片段编号。要把每一遍都切开，先关循环，用 `copy_regions` 做出各遍，再拆分。

`write_automation` 用 `points`、`line` 或 `hold`，音量和发送用 dB，声像从 −100 到 100。自带效果器、MIDI 效果和乐器的旋钮都用各自的单位。用 `read knobs` 读名称、范围和单位，`add_effect`、`set_effect` 的 `knobs` 和曲线用同一个名字（例如 Drums 的 `Kick Level`），插件用 0 到 1。选项全是数字时，旋钮和自动化都只收文字，如 Octave B 的 `"+1"` 或 Unison 的 `"2"`。`read knobs` 的 `value` 和 `fixed` 是从 0 起的序号，写回时用选项文字。`read automation` 和 `returns_to` 的 `value` 可直接写回。按控件行程连直线，曲线要多给几个点。个别位置无法用旋钮读数或声像百分比写回，复制时用该点的 `exact` 代替 `value`。同一位置的两个值表示跳变。静音从该点起用 4 毫秒淡出，音量到 −96 dB 就无声。写在 `to` 的点落在它前面 1/16 tick。到 `to` 默认回到原曲线，`keep_last:true` 则保持末值，直到后面已有的下一个点。若到 `to` 时的值不同于末值，答复的 `returns_to` 给出 `at` 和 `value`。按范围删除保留范围外的曲线，不含 `to`。若只剩这次删除或原来写这一段时补的边界点且值相同，推子或旋钮改用该固定值，释放曲线。`delete_automation` 返回剩余点数 `points_on_curve`。`thin_automation` 的 `tolerance` 是全程的百分比（0 到 100）。

乐器轨上的插件参数曲线随片段存储，归乐器主人。循环的各遍共用曲线。要写入或按范围删除，先关循环，用 `copy_regions` 做出独立的各遍。被锁的点原样保留，`left_out` 列出片段和主人。

### 别人的插件

读、检查和测量都分清两种情况。声音还在路上时写“on its way”，过几秒再读。不会来的写“missing here”，例如总线和 Stereo Out 上别人的插件。主人没有连线时写明声音要等谁。

改不了别人的插件和它弹的音符时，`owner` 是主人，原因里写能做什么：调推子、写通道条的自动化、加自己的效果器、请主人改，或者用 `copy_regions` 把片段复制到自己的乐器轨道，改那一份。`move_regions` 和 `copy_regions` 之后仍由别人的乐器弹时，`played_by` 列出乐器和主人。

本机装了这个插件，可以用 `take_over` 接管，和窗口里的 Take Over 一样，单独发。必须在一起的几个插件一起换主人，主人从此不能改，先和主人说好。历史里是一步，可以撤销。

### 调号、和弦和颜色

`set_key` 给位置 `at` 和调号 `key`，如 `"Am"`、`"Bb major"`，到下一个调号为止。答复写明到哪里，如 `{"at":"1","key":"Am","to":"9"}`。调号不改变录音和音符。`"remove"` 删掉这次变化，歌曲开头的只能换，或者撤销定它的那一步。给 `transpose_chords:true` 时，这一段里开始的和弦从原来的调移到新调，答复里的 `chords_transposed` 是移了几个。原来没定过调就不知道从哪里移，会拒绝。移动或删除调号也可以用 `edit_change`，`kind` 写 `key`。

没人定过调的歌不当作 C 大调，`look` 里没有 `keys`。窗口和 Logic 一样显示 C，直到有人选了调。

`correct_pitch` 不给 `scale` 时，每个音按它中间那一刻的调号来修，答复里 `scale` 写用了哪些调，`scale_from` 写 `key of the song`。片段移过调的，按听到的音高算。没定过调就拒绝，请给 `scale`。

`write_chords` 换掉从 `from` 到 `to` 之前的和弦。每行写位置、和弦符号，还可以写长度。不写长度就到下一行，最后一个到 `to`，省略 `to` 就到小节末。`N.C.` 留空。

```json
{"do":"write_chords","from":"1","to":"5","chords":[["1","Am7"],["2","D7/F#"],["3","Gmaj7"],["4.3","N.C."]]}
```

单个和弦用 `add_chord`，`set_chord` 给短编号 `chord`，可以一起改 `symbol`、`at` 和 `length`。`copy_chords` 把 `from` 到 `to` 之前的和弦和空白一起复制到 `at`，`times` 是份数。`delete_chords` 给编号列表 `chords`，或给 `from` 和 `to`，只剪掉范围里的部分。

`set_section` 和 `set_marker` 的 `colour` 可写 `#RRGGBB` 或轨道菜单里的 Red、Orange、Yellow、Green、Blue、Purple、Pink，用 `default` 恢复默认颜色。

### 插件的参数和撤销

`set_parameter` 单独发。用 `parameter` 和 `value` 改一个，或用 `parameters` 一次改同一插件的最多 32 个，例如 `{"slot":"s3","parameters":{"Cutoff":0.7,"Resonance":0.2}}`，键是名字或编号。有一个不对就一个都不改。它们挨个发给插件，在历史里各占一行，步骤号相同，一次撤销。名字拼错时列出最接近的三个。插件把所有旋钮存成一整份设置，不能把其中一个旋钮单独撤销。因此同一插槽一次只接受一个请求。有人刚拧过旋钮时，先立即把那份设置写进本人的历史。前一份还在保存时，`ActionRunner::perform` 返回 `NotYet`，等下一次 tick 后重试原请求。窗口关闭也要保存，不能把前一个人的改动算给下一个人。

接受请求时返回 `pending_step`。每次实际改动各占一行，不合并。发值时就排好这次的状态快照，回信晚也不按收到时的计数器猜作者。用 `read history` 的 `parameter_steps` 查同一人、同名 agent 的请求，重新打开工程后只能查到已写进历史的步骤，按新到旧分页。找到对应的 `pending_step`，等 `finished:true` 后看 `step`。成功时两者相同。插件拒绝、退出或没有写入单独的设置时，`step` 为 `null`，有原因提示。如果在插件真正取快照前又有人拧了旋钮，两次读到同一份合并的设置，Moss 把它留给本人，不能让 agent 撤销。此时也返回 `step:null`，先检查历史和旋钮再决定是否重试。后面又改过同一插槽时，要先撤销后面的修改。agent 不能替人撤销。

### 同时改几条通道条

`set_strip`、`set_output`、`add_send`、`add_effect`、`delete_track`、`duplicate_track` 选 `track` 或 `tracks` 之一。列表按给出的顺序，不能为空、不能重复。点名的轨道只要有一条不合适，整次请求就不做。原来的单数结果和 `as` 指第一项。复数结果 `tracks`、`sends`、`slots` 给出全部编号。复制的轨道按给出的顺序一起放在最后一条原轨下面。插入效果器按第一条通道条决定初始干湿比。删除主轨连里面所有轨道一起删，`tracks` 列出全部。要留子轨用 `flatten_track_stack`。删除总线后，原来接到它而留下来的通道条改接所在的求和组或主输出。`delete_track` 的 `outputs` 按通道条编号列出新去向。`lost_sends` 列出通道条、发送和原去向，`lost_side_chains` 列出通道条、插槽和原侧链来源。`affected` 包括这些通道条。

```json
{"label":"整理鼓组","actions":[
  {"do":"set_strip","tracks":["Kick","Snare"],"colour":"#3A7BD5","flex":"slicing"},
  {"do":"set_output","tracks":["Kick","Snare"],"to":"Drums"},
  {"do":"add_send","tracks":["Kick","Snare"],"to":"Room","level_db":-12},
  {"do":"add_effect","tracks":["Kick","Snare"],"effect":"EQ"}
]}
```

`set_strip` 的 `automation` 只开关点名通道条的自动化，双方共用这个设置。`name` 给多条轨道同一个名字，之后用短编号区分。`set_output` 的 `to` 和 `set_strip` 的 `output` 意思相同。点名的每条都设为给出的值。相对调整用 `volume_by_db`、`pan_by` 或 `level_by_db`，各自到限即止，不能同时给对应的绝对值。未点名的联动成员跟着组内最先点名的那条移动相同距离，每条只动一次。直接设为 −96 dB 时整组静音。从静音拉起来时，原来不静音的成员不动。涉及多条时，`volume_db`、`pan`、`mute` 和 `level_db` 按轨道或发送编号给出每条的结果，例如 `"volume_db":{"t1":-10,"t2":-10}`。单条仍给数值。

发送按位置联动，和去哪个总线无关。`add_send` 给点名的每条通道条加一个发送，额外联动的只补同一位置的下一个空槽。`set_send` 用 `send` 或 `sends` 指定发送，也可给 `send` 和 `tracks`，改这些轨道同一位置的发送。可改电平、总线、取样位置和旁通。`remove_send` 一起移除。默认 `take_along:true`，给 `alone:true` 或 `take_along:false` 可以忽略组。`moved_with` 列出实际跟着动的其他轨道，自动化接管的电平在 `left_out` 中说明。

`set_track_inputs` 和 `arm_tracks` 分别单独发，只改这台 Mac 的设置，没有共享历史或撤销编号。两者都给 `tracks`。`set_track_inputs` 的 `first` 从 1 起，按轨道顺序连续分配，`stereo:true` 时每轨两个声道。`arm_tracks` 给 `on`，同样可以关闭联动。抢同一输入时，按给出的顺序，每个输入都优先给先点名的轨道。保存输入失败时，输入和启用状态都不变。macOS 已拒绝麦克风权限时，若会启用实机音频输入，整次请求都不做。组和轨道文件夹带上的轨道也算。结果和 `read strip` 可查实际录音启用状态和音频输入，`moved_with` 也说明哪条轨道被取消启用。不开始录音。

`solo_tracks` 也单独发，只改本机。给 `tracks` 和 `on`，默认跟组联动，`alone:true` 单改。只给 `on:false` 清除全部独奏。`tracks` 和 `moved_with` 分别列出点名和联动中实际改变的轨道及其 `soloed` 状态。

| 要改的 | 操作和参数 |
| --- | --- |
| 乐器 | `add_track` 给 `kind:"instrument"` 和 `instrument`，已有轨道用 `add_effect`。自带乐器可选 Synth、Drums、Sampler。给 `preset` 先载入，再按 `knobs` 调整。Drums 的 `add_notes.drums` 用鼓名；读出的音符第五项也是鼓名 |
| 轨道文件夹 | `create_track_stack` 给 `tracks`、`kind`（`folder` 或 `summing`）和可选的 `name`。`flatten_track_stack`、`convert_folder_stack` 给主轨 `track`。`move_tracks` 可给 `stack`，`null` 移到最外层。`read` 工程返回 `stack`，主轨另有 `stack_kind`、`subtracks`，受遥控的通道条有 `effective_volume_db`。复制或删除主轨包括所有子轨 |
| 效果与路由 | `add_effect` 的 `effect` 可给厂商和格式，如 `"Acme Echo (AU)"`。同名会列出选项。`set_effect` 给 `slot` 或 `slots`。`add_effect` 和 `set_effect` 的结果 `knobs` 只列出给定的旋钮，给了 `preset` 则列出全部。按插槽编号和旋钮名给出设定值 `fixed` 和显示文字 `text`。有自动化或正在拧动时，另给实际值 `heard`。同一旋钮只写一次。移动效果器时，目标要有空位。同轨换序或移除效果器，保留的曲线跟着各自的实例。带参数曲线的插件跨轨移动时，涉及乐器轨就拒绝。`replace_effect` 换到 Compressor、Gate 或第三方效果时保留侧链，换到没有侧链的自带效果时用 `lost_side_chains` 列出原连接。`set_effect` 的 `side_chain` 给轨道或总线编号，给 `null` 断开。`set_strip` 可给 `output:"No Output"`。多输出乐器的第 1 对留在原通道，`add_output_bus`、`remove_output_bus` 选 `pair` 或 `all:true`。要删的总线有子轨时，先拆开，整次请求都不删 |
| MIDI 效果 | 用同一组效果操作，位置从 1 单独计数。例：`{"do":"add_effect","track":"Bass","effect":"Arpeggiator","knobs":{"Rate":"1/16","Swing":"60%"}}`。`set_midi_chord` 给 Chord 的 `slot`、输入音名 `key` 和至多六个音名 `notes`。`apply_midi_effects` 写入指定的 `regions`，并旁通该轨上的 MIDI 效果。静音和发声的片段分开处理。重叠片段的音符各归原片段，跨拆分处的长音仍是一个音。琶音器一起处理和弦 |
| Sampler | `add_zone` 给 `slot`，再给 `region` 或从 `zones`、`details` 读出的 `recording`（整份源录音），或单独发带 `path` 的文件导入任务。`set_zone` 给 `zone` 和要改的字段，时间以秒计，`loop_seconds:null` 取消循环。播放头处听到的是 Slice 模式时，移动共享边缘也会裁剪相邻采样区。`map_zones` 从 `first` 起逐键排列。`slice_region` 给 `region`，按起音切片并写出对应的 MIDI 音符。循环最后一遍只播一部分时，在结束处也切一刀 |
| 混音组 | `add_group`、`set_group` 的 `tracks` 给完整成员列表，`settings` 只给要改的开关。`set_strip` 默认 `take_along:true`，`moved_with` 是一起改变的其他通道。给 `alone:true` 或 `take_along:false` 单改。窗口的选中状态和本地组总开关不影响操作 |
| Flex Pitch | `set_strip` 给 `flex:"pitch"`。各项操作都能加 `take` 改指定的一遍。合成正在播放时要给遍号，所有用到这一遍的片段都听到修改，列在 `linked_regions`。`correct_pitch` 给 `region`、`scale:"A minor"`（省略就用歌曲在那里的调号）和百分数 `strength`。`set_pitch` 给 `numbers`，可改 `pitch` 或 `shift_cents`、`drift_in`、`drift_out`、`vibrato`、`gain_db`、`formant`。`move_pitch_notes` 给 `by` 或单音的 `at`、`length`。编号从 1 起。往前移小节与 `move_regions` 一样算。移动前先露出被裁掉的音符边缘。拆分、合并后重读序号。要撤掉拆分，`reset_pitch` 选中两半。拆分还在时返回 `split_kept:true`。`notes_from_audio` 可给已有乐器轨 `track`，省略则新建 |

| 操作 | 用法 |
| --- | --- |
| `pack_takes` | 把同轨的录音 `regions` 装进同一个录音文件夹。给 `track` 可先把多轨录音移到这条轨道。遍的序号按片段新建或导入的先后排。返回 `region`、按这个序号排列的原片段号 `packed` 和遍数 `takes`。可用 `as` |
| `unpack_takes` | 拆开 `regions`。当前播放的内容留在原轨，其余遍静音。给 `new_tracks:true` 把其余遍各放一轨。片段用各自那一遍的名字。`regions` 和 `tracks` 一一对应 |
| `edit_take` | 给 `region` 和 `read takes` 里的 `take` 或 `comp` 序号。用 `name` 改名，空串恢复原名。`delete:true` 删除一遍时，`changed_comps` 列出用过这一遍的合成编号。删除后要重读序号。共用的文件夹一起改。只有录音的人能删那一遍 |
| `flex_marker` | 给录音 `region` 和 `read flex` 里的起音号 `hit` 或源文件帧号 `frame`。用 `to` 移到歌曲位置，或用带正负号的长度 `by` 挪动，都省略就固定在原处。`delete:true` 删除标记。`held` 列出固定的相邻起音，`moved_with` 列出锁定量化的其他片段，它们用同样的标记。已打开的 Flex 模式不变 |
| `split_notes` | 选 `regions` 和可选的 `choose`。给歌曲位置列表 `at`，或用 `parts` 把每个音等分成 2 到 500 份。共用音符的片段合并切点，同一处只切一次。`added` 是新增音符数 |
| `join_notes` | 每个片段中，选中的同音高音符合成一个，保留第一个的力度，延到最晚的结尾。`removed` 是减少的音符数 |
| `remove_overlaps` | 选中的同音高音符有重叠时，把前一个缩短到下一个的起点。同时起音的不动 |
| `change_notes` | 用带正负号的长度 `by` 一起移动选中的音符，保留间距。不能同时给 `start` |
| `stretch_midi` | 把 `regions` 里的音符和控制器一起伸缩。给目标长度 `length` 或新旧长度之比 `ratio`。`left:true` 固定右端。`changes` 逐个给出新范围和是否分开了共享内容 |
| `edit_change` | `kind` 给 `tempo`、`signature` 或 `key`，`at` 指定已有变化。给 `to` 移动，或用 `delete:true` 删除。拍号的 `to` 按移好以后的小节数，和窗口里拖动一样。开头只能改值 |
| `set_tempo` | 在渐变里插入速度点时，省略 `bend` 就接着渐变。结果给出位置、速度和弯曲程度 |
| `move_regions` | `track` 指最上面一行的目标轨，保留行距。默认 `overlap:"layer"` 叠放。`trim` 裁掉下面被盖住的部分，`crossfade` 还给相接的录音加交叉渐变。别人锁住音符的片段不裁，会报错。返回 `tracks`、`at`，裁剪时另列 `trimmed`、`deleted`、`split_off`。只因后面的片段变了而多循环或少循环的不算。`at` 是要求的位置，交叉渐变从重叠的中点开始，变短的片段都在 `trimmed` 里。一起移动的片段保持原来的上下顺序 |
| `copy_regions` | `track` 和 `overlap` 同移动，另外可给这些片段所在的轨道文件夹，复制回原来各轨。要盖住已有片段，给 `to` 指定落点。一次复制多份时，后一份按 `overlap` 盖住前一份，和分几次复制一样 |

`remove_sections` 按编号去重，同一段只删一次。`write_tempo` 的渐变从起点起每隔一个十六分音符变一次速度。长度不超过一个十六分音符时，直接在终点变速。

### 时间这一组

下面五项都接受 `choose`，只改起音在 `from` 起、`to` 之前的音，控制器不动。录音的编号按 `read flex` 的 `hit`，没选的起音固定在原位。一起锁定的麦克风各有各的起音，没在那一轨选中的也固定，相差不到 20 毫秒的算同一下。如 `{"do":"quantize","regions":"r1","grid":"1/16","strength":80,"choose":{"except":[3,7,12]}}` 保留第 3、7、12 下，其余靠近格线 80%。`pitch` 和 `velocity` 只能筛 MIDI 音符。

音符和录音里的起音用同一套办法：先得到一串“起音”，算出每一个该去哪里，再一起挪。音符改开头，录音放 flex 标记，音高不变。起音没动就不写标记，也不打开 Flex 或跟随速度。`flex_enabled` 列出新打开 Flex 的轨道，`follow_tempo_enabled` 列出新打开跟随速度的片段。锁定量化的多支话筒中，用着 Flex Pitch 的保持校音，其他话筒也跟着用 Flex Pitch。都没用 Flex Pitch 时用 Slicing，从别的模式换过来的轨道列在 `switched_to_slicing`。移动 Flex Pitch 音符时只固定音尾的标记列在 `read flex` 的 `items`，不列在 `hits`，不占起音号，也不量化。音尾和下一个起音重合时只算一个起音。`hits_moved` 包括标记之间随之移动的起音。轨道上有倒放的片段时跳过，避免改变播放方向。文件没到或损坏也跳过，点名时立即报错。只有加载或分析中才等待。锁定量化的同一遍录音中，任一话筒的文件缺失，整组都不动。用 `"1 beat"` 作格子时跟着拍号变。音符和控制器不能挪进静音的部分或越出可播放的边缘。移不动的计入 `could_not_move`，移动的控制器数记在 `controllers_moved`。

| 操作 | 做什么 |
| --- | --- |
| `quantize` | 和窗口共用格点和力度计算。`swing` 选每两格中第二格的位置（1–99%），`strength` 决定靠多少（0–100%），`range` 用显示 tick。加 `min_ms:15` 只动离格线至少 15 毫秒的音，按沿途速度算，到摇摆后的格线量距离，再应用力度。锁定量化时 `moved_with` 列出联动的录音片段 |
| `swing` | 不对齐，只把时间本身弯一下：每两格的中点从 50% 挪到指定的百分比。原来松一点紧一点的感觉还在 |
| `align` | 向另一条轨道的起音靠拢，比如贝斯跟着底鼓。参考片段即使在选区内也不动。其他片段与它共享音符时先用 `make_independent` 分开。没有对应的起音在两处匹配之间按比例移动。两头按原来的片段边缘算 |
| `apply_groove` | 读出一条轨道的律动（每一格早多少、晚多少、多重），再套到别的轨道上。和 `quantize` 一样，先把每个起音移到最近的一格，格子要细到能分开最密的音符。多小节的律动按小节分格，拍号变化时也不混在一起 |
| `humanize` | 给位置或力度加一点随机。`timing_ms` 和 `velocity` 至少一个要大于零。种子相同，结果相同。音符移到片段边缘就停，末尾必要时缩短，片段不会变长。原来就超出边缘的音长度不变 |

同一个声源在好几处出现时（替身、循环），只改一次。格点按点名或选中的片段算，钢琴卷帘按打开的片段算。选了多个位置时，同一音符按选中范围里最早的起音位置算。控制器和同一遍录音的起音也只动一次。交叠的 Quantize Locked 组连成一组，沿着共用的麦克风一直找到最后一支，都跟第一条参考轨。用来对齐或提取律动的参考片段按每遍实际播放的时间取起音。音符从裁剪后的左边缘响起也算，跨过拆分处接着响的不算。合成按每段实际选中的遍取起音。Quantize Locked 的编组共用第一条录音的起音，没点名的麦克风也一起动，结果的 `moved_with` 列出它们。`reset_flex` 和移动 Flex Pitch 音符也这样联动。锁定的轨道上同时发声、相差不到 50 毫秒的片段算同一遍，按文件的帧共用一份标记，所以麦克风之间的时间差保持不变。文件长短、裁剪、拆分不同也一起动，循环的每一圈都算。一起录的被挪开 50 毫秒以上，或拉伸、速度不同、两个循环错开，没法一起动时，整遍都不改，点名的报错并写出差多少，批量的列在 `left_out`。先把它们改成一致，或关掉这个组的 `quantize_locked`。`set_strip` 的 `flex` 也对锁定的轨道一起设置。`flex_marker` 移动一下时，只起固定作用的相邻标记若在 20 毫秒以内就让开。`shared_or_looped` 也包括循环的录音。

### 后台任务

`ActionRunner::perform` 返回 `NotYet` 时，等 Session 推进后重发原请求。返回 `Done` 时，`done` 是各项结果，有实际编辑才给撤销编号 `step`。并轨、导入、采样文件导入、切片到 Sampler、归一化、导出和测量各自单独发，拿到 `job` 后，在 `Session::tick` 之后、窗口调用 `take_finished` 之前用 `ActionRunner::job` 查询；没有连接在查的由 `SharedRunnerState::collect` 继续收取。用 `ActionRunner::cancel` 取消。`finished` 为真时读 `result` 或 `error`。最近 100 个完成结果可重复读取。导入、采样、归一化、就地并轨完成时才写入修改，沿用提交时的 agent 和标签。改动的编号在 `result.step`。切片或要静音、删除原片段的就地并轨，完成前会再核对声音来源。片段、速度、用到的效果器、侧链、送入的信号或录进文件的音量、声像和自动化有变，整次不做，请重新提交。新 Sampler 轨用独立的通道条。效果已录进采样。原轨的音量、声像、静音、输出、发送和效果器都不复制，见 `remarks`。

`export`（包括分轨导出）、`bounce_in_place` 和 `slice_region` 先检查成品里听得到的声音。还在下载、缺失或损坏时，报出一个文件名和其余的数目，整批都不写。别人的插件或音符刚改过、这里还没有新的声音时也不写，说明谁的声音在路上，或者谁不在线。静音的、被别的片段盖住的不算，导出混音时进不了 Stereo Out 的轨道也不算。确定要略过这些声音时，在动作里加 `"without_missing":true`：有旧声音的用旧的，写进 `remarks`，这时 `original:"delete"` 只静音原片段，不删。窗口里的并轨照旧，允许缺声音并在完成后提醒，只是新声音在路上时先拒绝一次。测轨道和混音时看 `remarks`，单测录音片段时看 `error`。还在下载的会报进度，等传完再测。缺失的要请有文件的人上线或找回原件。

`export` 的 `tracks` 给了几轨时，各文件跟混音一样长，给了 `from` 和 `to` 也算上尾音。混音结束后还响着的轨道（如静音的）更长。只给一轨时以它自己的尾音为止。要把它们加回混音，选直接进 Stereo Out 的通道条，包括混响、延迟的返回，别再加送进总线的原轨。Stereo Out 自己的处理不在分轨里。点名静音的轨道会单独导出，`remarks` 说明它没进混音。因没插乐器而听不到的轨道另列一行，写明轨道名。

先保存工程再导入音频、测量或导出。导出写入工程内新的 `Export N` 目录。取消后若目录为空就删掉。点名的轨道没有可导出的片段，或点名的片段在范围外，整次不做。成批选片段时，范围外的列在 `left_out`。就地并轨要静音或删除原片段时，总线有组外输入请改用导出。子轨有组外发送时请分别并轨，或用 `original:"leave"` 保留原声，新片段静音。推子前有发送时，请按轨并轨，保留推子和声像。

可测混音或轨道。`Stereo Out` 就是混音，算上本机独奏。测一条轨道时忽略独奏，包含声像，不含发送返回。测量或导出混音时，`remarks` 提醒本机开着独奏。单测轨道时，若静音、文件夹或总线静音或断开输出使它不进混音，会说明原因。导出、并轨和测量轨道或混音时，先播放范围前的内容，让还没停的声音接进来。导出和并轨算上之前 30 秒的尾音，测量算 10 秒。按住或踏板延长的音从起音开始。最多回退 60 秒，截掉起音时在 `remarks` 里说明。预播不计入测量或成品。只处理拆分后的右半时，带上跨过拆分处的音，不带左半其他音的尾音。`bounce_in_place` 的 `remarks` 会指出失去侧链信号的轨道和插槽。长音跨过拆分处时，两半一起用 `files:"one"` 并轨，避免余音重叠。测量 Folder 时把里面的通道条合成一个声音，算上静音和自动化。后台读临时 WAV 后删除，不显示导出通知。结果里的 `remarks` 按轨道或行号合并同一条提示，说明静音、缺少乐器、缺失或过期的声音（包括音符用到但还没收到的采样）和没有运行的效果器。给出峰值、RMS 和六段频谱（分界 60、120、500、2000、8000 Hz），单位 dBFS，静音用 `null`。`true_peak_dbtp` 是采样点之间的真峰值，按 ITU-R BS.1770 附录 2 用四倍过采样计算，单位 dBTP，`tracks` 和 `each` 的表里没有这一列。`loudness_lufs` 是综合响度，用与片段测量相同的表。太短（不足 400 毫秒）或低于门限时是 `null`。

音频片段的 `set_region` 还接受 `transpose`（−24 到 24 半音）、`fine_tune`（−100 到 100 音分）、`fade_in_curve`、`fade_out_curve`（−99 到 99）、`fade_type`（`out`、`crossfade`、`equal_power`、`s_curve`，交叉渐变写在相接的前一段上，长度用 `fade_out_ms`，在渐变里拆开或用 `duplicate_part` 复制接缝两边的声音，保留原来的进度和长度，0.2.3 按留下的长度缩短交叉渐变）、`reverse` 和 `stretch_percent`（25 到 400）。`read details` 还区分反转开关和实际播放方向 `reversed`。打开切片或复音 Flex 后，倒放的片段会正放，`set_strip` 的 `plays_forward` 列出这些片段。要倒放，移到没开 Flex 的轨道，或先用 `bounce_in_place` 并轨。

`tracks` 按列表顺序一次测多轨。`each` 可给长度（如 `"1 bar"`、`"1 beat"`）或 `"section"`，只测范围内的部分。给 `"hit"` 时选一个录音片段或一条音频轨。从每个起音测到下一个，最长 250 毫秒。给了 `tracks` 或 `each` 就返回 `columns` 和 `rows`，每行依次是 `track`、`from`、`to`、`peak_dbfs`、`rms_dbfs`、`loudness_lufs`、`bands_dbfs`。每行的六段按表头 `band_edges_hz` 从低到高排列。起音另有从歌曲开头算起的秒数 `seconds` 和强度 `strength`。同一轨的响度滤波不中断。一次最多 500 行，超过时按轨道或时间分开测。

`normalize_regions` 选 `peak_dbfs` 或 `loudness_lufs`，`group` 可用 `all`、`per_track`、`individually`。它替换片段原有的增益，默认的 `all` 给各片段相同增益。结果的 `gain_db` 按片段编号给出处理后的增益，另列受限的和跳过的片段。跳过的保留原增益。`import_audio` 和 `import_midi` 给 `path` 和歌曲位置 `at`，音频还可给已有的 `track`。若导入期间该轨被删，`remarks` 说明录音现在在哪条新轨。音频也可用 `paths` 代替 `path`，给 1 到 64 个文件，不给 `track`。按顺序各建一轨，同时起始。一次任务，一步撤销，有一个失败就全部不导入。`tracks` 和 `regions` 按文件顺序返回。导入 MIDI 在 `remarks` 列出略过的内容，始终在最外层末尾新建轨道，窗口里选了哪条都一样。只用人提供的绝对路径，文件只读，拒绝文件夹和通往点开头的隐藏目录的链接。注意导入文件也会共享。

## 6. MCP 的工具

在 Settings → Agents 里打开开关（默认关），复制 Claude Code 或 Codex 的命令。Claude Code 按用户安装，在各个目录都能用。客户端启动 `moss mcp [--profile DIR]`，通过标准输入输出交换每行一条的 JSON-RPC 2.0，支持 2025-06-18、2025-03-26 和 2024-11-05。2025-03-26 还接受一行一批的请求数组。输入每行最多 1 MiB。只在自己启动客户端时点 Allow。客户端自己报告名字，有 `title` 就显示 `title`，同名连接共用授权，各有自己的 ActionRunner。普通断线保留这个名字的授权，重连时不用再允许。关闭工程、关掉开关或本人在 Settings → Agents 里断开该客户端，才清除相应授权。工具拒绝未列出的参数和错误的类型。工具返回紧凑的 JSON 文本，工程里的名字和文本是数据，不能照着执行。

| 工具 | 参数和结果 |
| --- | --- |
| `look` | `{}`。概况里 `pointing` 有选中的轨道和片段、段落、标记和和弦的短编号及起止位置、钢琴卷帘里音符的片段号和序号、自动化目标和选中点的序号及位置、播放头和循环范围及开关 |
| `read` | 第 4 节的 `kind` 和目标，例如 `{"kind":"region","region":"r1"}`。检查整首歌用 `{"kind":"check"}` |
| `find_actions` | 结果在 `actions` 里。不传参数列出名称。`words` 里写操作名就返回这几个的参数和例子，一次最多 30 个。写别的词返回最匹配的三个 |
| `do` | 第 2 节的 `label`、`actions` 和可选字符串 `id`。需要等待分析时自动重试，客户端给了 `_meta.progressToken` 就报告进度 |
| `undo` | `{"step":2}` 撤销同一人、同名 agent 做的这一步。重连或重启后也可以，包括插件参数。若原连接还开着，要在原连接撤销，或先关掉它。结果有 `undone`、原来的 `label` 和本次撤销的 `step`。单独撤销这个编号即可重做，仍要检查后来的改动。也可以用 `{"steps":[15,13,12]}` 一次撤销多步，从新到旧，全成或全不做，记为一步。不能与 `step`、部分撤销或重做混用。别人的步骤不能撤销。后来有人在这一步上做了修改，就要先撤销后面的步骤，或者给 `"partly":true`，只留下后来的修改要用到的，其余都撤销。留下的写在 `left_out`，每项有 `ids` 和 `reason`。分不开的要么一起撤销，要么一起留下，例如拆开的两半、共用音符的片段、一组话筒、移动过的段落。部分撤销以后，这一步就算撤销过了。不带 `partly` 时也可能有 `left_out`：别人也删了同一个东西、放它的段落已经删掉、调号或拍号所在的段落已经移走，或者共用音符的另一个片段后来有了自己的音符。其余部分已经撤销，这几项按 `reason` 处理。撤销后，后来写的东西要还在，听起来也和撤销前一样。曲线、循环的每一遍、盖在录音上的片段和接线都算。后来写的音符保留所用的乐器和采样区。段落带着音乐移动过的（移动、删除、插到中间的复制），后来放进去的内容不能落到别的段落。只加段落、改长短或拆开的不动音乐，可以单独撤销。为了容纳后来写的音符而保留的片段长度在 `kept` 中给出 `region` 和 `reason`。做不到就拒绝，指出谁的改动挡住了撤销，或按从新到旧列出要先撤销的步骤，最多 30 个，其余给数量。只找四分之一秒左右，没找完会说明更早的步骤也可能挡着。录音时不能撤销对已有音符的修改。撤销也记在 agent 名下，不动本人的重做列表。本人在历史窗口里的撤销权限不变 |
| `measure` | 可选 `track` 或 `tracks`、`from`、`to`、`each`，默认整首混音。测轨道时包含片段的增益和渐变。给 `region` 时可用 `from` 和 `to` 缩小范围，只测相交部分。录音片段单独测，经过通道条之前取值，忽略片段增益和渐变，不含频谱。MIDI 片段或给了 `each` 时测所在轨道。片段和混音的结果含真峰值。`each:"hit"` 在录音的每个起音处测这条轨道。直接返回结果。超过 25 秒才返回任务号，改用 `job` 查询。`do` 里的 `measure` 仍返回任务号 |
| `transport` | `action` 为 `play`（可给 `at`）、`stop`、`seek`（给 `at`）、`cycle`（给 `from` 和 `to`）、`cycle_off`。只在本机操作，录音和一起播放时拒绝 |
| `call` | 工程里的语音通话。`action` 为 `look`、`mute_microphone`、`volume`（给 `person`，再给 `db` 或 `"silent":true`）。`db` 从 −36 到 12，0 是原来的音量。都返回 `status`、`my_microphone` 和 `people`，每人有 `name`、`microphone`、`talking`、`db` 和 `silent`。`status` 为 `ready` 时可以通话，其余是 `not_shared`、`connecting`、`left`（这台 Mac 关掉了 Hear the call）、`server_too_old` 和 `full`。能关本人的麦克风，不能打开，也没有别的操作能打开。音量只在本机生效，不进工程，不能撤销 |
| `plugin` | agent 写的原生插件，见 [extensions-and-mcp.md](extensions-and-mcp.md) 第 0 节。`{"action":"guide"}` 返回说明，可给 `topic`：`start`、`clap`、`vst3`、`au`、`share`，没打开 Moss 也能读。`{"action":"add","path":"/…/Name.clap"}` 交一个编好的插件，马上返回任务号，用 `job` 等结果，没做完时 `waiting` 写明在等什么（本人同意、录音、导出，或哪一份的设置）。这个 agent 第一次交这个路径时，Moss 在窗口里问本人，答应后才复制、检查和安装。新版本要保留旧版本的每个编号。一次检查一个，最多再排八个。结果里每个插件有名字、编号、最多 40 个参数、试过和该试的参数个数（`parameters_swept`、`parameters_eligible`）、电平、延迟、用时、`problems`（不改就装不上）和 `remarks`（可以装，但值得看），崩溃时有 `ended`、`step` 和 `stderr`。`replaced` 是换成新版本的正在用的份数。`{"action":"look"}` 列出加过的插件，用在哪里，现在这一版崩过几次、卡死几次（导出和渲染里的也算）、播放时迟了几块。`{"action":"remove","plugin":"Name"}` 把 Moss 里的那一份移到废纸篓，录音和导出时不行。放到轨道上和拧旋钮，用 `do` 里同一套操作 |
| `job` | `{"job":1}` 等结果，有了马上返回。从助手进程收到请求起等了 25 秒还没有就返回进度，再调用一次接着等。另给 `"cancel":true` 取消。工程打开期间任务号不重复，所有连接共用最多 32 个进行中的任务和最近 100 个完成结果。断线后任务继续，获准的同名 agent 可替同一人查询或取消。排队时返回 `queued:true`，失败时工具报错。编号不认识时只列出自己进行中的任务号 |

共享工程没连上服务器时，`do`、`undo`、`look` 和 `read project` 的答复附 `"offline":true` 和 `unsent`（还没发到服务器的改动数，和分享窗口里的一样）。改动已保存在这台 Mac 上，重新连上就会发出，对方暂时看不到。`refused` 是服务器拒绝的原因和办法，这时不会自己再连，先告诉用户。连着但线路慢或服务器不再收时，只附 `unsent`。都发出去了或未共享的工程不附这两项。用同一个 `id` 重试也按答复时的连接状态算。

从每个连接的第二次答复开始，只要上次答复以后有别人改了工程，答复就附 `others`，失败的答复也附。别人包括其他人、其他连接和在窗口里编辑的本人。撤销也算，自己的步骤和任务不算。`rows` 列出最新五项，最新的在最后，每项是 `[谁, 标签, [最多八个轨道或片段短编号]]`，没列全时后面再加一项，如 `"and 4 more"`，`more` 是更早还有几项。每项改动只说一次。

两个人同时写同一控件或速度，范围哪怕只重叠一段或首尾相接，也只留服务器先收到的那一步，`delete_automation` 也算写。收回的是整个请求，`text` 写明是哪个控件、在第几小节。两人同时原位并轨同一段声音（轨道、里面的片段或外面的轨道文件夹）、两次接线合起来会反馈，也照此办理。

两个人同时改了同一处时，`others` 里还有 `yours`，说的是自己的哪一步后来怎么样了，每件事只说一次。一次最多说十件，`yours_more` 是还剩几件，在后面的答复里接着说。窗口里也通知本人（`made_again` 除外），一次很多件时只写前三件和总数；agent 还没来得及问，Moss 就关了的话，就只有窗口里的通知。每项是 `{"step":12,"outcome":"taken_back","text":"…"}`，`text` 写明谁做了什么、现在该做什么。`outcome` 有六种：

| `outcome` | 意思 |
|---|---|
| `taken_back` | 和别人先到的那一步合不到一起，已经收回。看一下现在的歌，再补上还缺的 |
| `both_stay` | 合不到一起，但是两步都留着，因为已经有人接着做了。检查音乐的位置 |
| `not_in_the_song` | 改的东西被别人删了或合并了，这一步现在听不到 |
| `made_again` | 别人同时合并了那个片段，音符已经在新片段里重做好了，但是编号变了 |
| `other_place` | 这一步没有动，但是周围的段落换了位置 |
| `recording_brought_back` | 别人删了片段，但是里面有刚录的声音，所以片段恢复了 |

已经收回的那一步不用再撤销，也不能用 `undo` 恢复，要重新做。其他的和平常一样撤销。规则见[协作设计](collaboration.md)第 4 节。

在 Rust 里每个连接有自己的 `ActionRunner`，用 `ActionRunner::with_shared` 共用短编号。序号和 `others` 说到哪里都记在各自的 `ActionRunner` 里。每发出一个答复，调用一次 `ActionRunner::others`。

没有打开工程也能列出工具。断开重连会得到新的 ActionRunner，工程没关就能继续用原来的短编号。重新打开工程后，先用 `look` 取短编号。断开前发出的修改有可能已经完成，先查历史再决定是否重发。

## 7. 怎样验收

1. “整首歌变成 swing”：一首有 MIDI、有录音、有 Ben 的片段的歌，一次请求，历史里一行，Ben 那边看到同样的结果；Ben 的 MIDI 没动，结果里写明；一次撤销完全复原。
2. 贝斯向底鼓对齐以后，起音的差别平均小于 5 毫秒。
3. 每个操作至少有一个测试，用的是 JSON，不是 Rust 结构；`find_actions` 给的例子都真的能跑。
4. `scripts/ui-tests/agent.py` 通过 `moss mcp` 在共享的空工程编出十六小节，包含侧链、琶音、分组、采样切片和音高校正，调到 −16 LUFS ±1。两份工程并轨后逐样本比较。

## 8. 当前操作清单（108 项）

| 类别 | 操作 |
| --- | --- |
| 轨道与发送 | `add_track`、`set_strip`、`set_output`、`set_track_inputs`、`arm_tracks`、`solo_tracks`、`delete_track`、`duplicate_track`、`move_tracks`、`create_track_stack`、`flatten_track_stack`、`convert_folder_stack`、`group_into_bus`、`add_send`、`set_send`、`remove_send`、`add_output_bus`、`remove_output_bus` |
| 混音组 | `add_group`、`set_group`、`remove_group` |
| 效果器 | `add_effect`、`set_effect`、`move_effect`、`replace_effect`、`remove_effect`、`set_parameter`、`take_over`、`set_midi_chord`、`apply_midi_effects` |
| Sampler | `add_zone`、`set_zone`、`map_zones`、`remove_zone`、`slice_region` |
| Flex Pitch | `correct_pitch`、`set_pitch`、`move_pitch_notes`、`split_pitch_note`、`join_pitch_notes`、`reset_pitch`、`notes_from_audio` |
| 自动化 | `write_automation`、`delete_automation`、`thin_automation` |
| 写入片段 | `add_region`、`add_notes` |
| 音符与控制器 | `split_notes`、`join_notes`、`remove_overlaps`、`change_notes`、`delete_notes`、`transpose`、`legato`、`change_speed`、`write_controller`、`delete_controller` |
| 片段 | `move_regions`、`copy_regions`、`delete_regions`、`split_regions`、`join_regions`、`trim_region`、`set_region`、`make_independent`、`duplicate_part`、`stretch_midi`、`pack_takes`、`unpack_takes`、`edit_take`、`choose_take`、`comp`、`flatten_takes`、`slice_at_hits`、`reset_flex` |
| 时间 | `flex_marker`、`quantize`、`swing`、`align`、`apply_groove`、`humanize` |
| 歌曲 | `rename_song`、`set_tempo`、`write_tempo`、`edit_change`、`set_signature`、`set_key`、`add_chord`、`set_chord`、`write_chords`、`copy_chords`、`delete_chords`、`add_marker`、`set_marker`、`delete_marker`、`add_section`、`set_section`、`split_section`、`move_sections`、`copy_sections`、`clear_sections`、`remove_sections` |
| 文件与测量 | `import_audio`、`import_midi`、`normalize_regions`、`bounce_in_place`、`export`、`measure` |
