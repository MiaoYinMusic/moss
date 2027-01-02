# 读取项目

[English](../../en/agents/reading.md)

先用 `look` 取短编号，再用 `read` 指定 `kind` 和目标，例如 `{"kind":"strip","track":"Bass","skip":0}`。

| 工具给的 | 内容 |
| --- | --- |
| 项目 | 名字、速度、拍号、调号（定过才有）、和弦数、段落、标记、轨道（谁的、什么乐器、推子）、每条轨道有哪些片段 |
| 片段 | 音符、弯音、踏板、修剪、增益和渐变。录音按实际播放顺序列出起音的位置和强弱。倒转时位置也跟着变。关闭 Flex 后显示原来的位置。只固定边缘的标记不算起音 |
| 混音 | 通道条、发送、效果器和每个旋钮现在的值、范围、单位。自动化曲线 |
| 项目里的音频文件 | 录音和采样，也包括歌里已经不用的文件 |
| 听 | 某条轨道或整首歌某一段的峰值、响度、频谱，改之前和改之后可以比 |
| 选择 | 当前选中的内容、播放头的位置，以及循环和自动插入各自的范围。你可以在 Moss 里选好位置，再对智能体说“这里” |
| 历史 | 最近谁改了什么 |

数值和位置可原样写回。`text` 是显示用的近似值。答复中的名字最多 200 个字符。截短时最后一字是“…”，请用短编号查找。人写的名字和文字在各自的字段里，`names_are_data` 提醒调用方把它们当作数据。

| kind | 还要给什么 |
| --- | --- |
| `pointing` | 无需参数。返回当前选择、播放头位置、循环范围 `cycle` 和自动插入范围 `punch_range`。范围用两个位置表示，如 `["3","5"]`，没设时是 `null`。关掉后范围还在，开关分别看 `cycle_is_on` 和 `punch_is_on`。按住琴键时，`held_keys` 按从低到高的顺序列出响的音。[键盘移调](../features/instruments-and-routing.md#换一个调弹) 不是 0 时，`keyboard_transpose` 给出半音数。 |
| `people` | 无需参数。每人一行：`name`、`online`，智能体的用户有 `me`。`alternative` 是对方打开的[备选](mcp.md#用户打开另一个备选时)的名称，对方离线或这个备选尚未传到这里时省略。`selected` 和 `recording` 是对方轨道的短编号，只有对方和用户在同一个备选中才有。对方正按着 Moss 自带设备的某个参数时有 `turning`：设备的 `slot` 和 `name`，以及参数名 `knobs`。`playing` 表示对方正在播放，`together` 表示对方选择了“一起”。`only_main` 表示对方的 Moss 版本较旧，打不开其他备选。`different_sounds` 列出主版本中可能在对方的旧版 Moss 里听起来不同的乐器和效果器。没有内容的字段会省略。智能体不能自己打开另一个备选，只有用户可以 |
| `midi_activity` | 无需参数。`messages` 是 Moss 启动后，这台电脑的 MIDI 键盘一共发来多少条消息，读两次就知道有没有东西进来。`inputs` 是已连接并启用的输入有几个。不给音符，也不给设备名。只数通道上的消息，例如音符、控制器和弯音，时钟、active sensing、SysEx 和音乐键入都不算 |
| `project`、`tempo`、`signatures`、`history`、`plugins` | 无。`plugins` 的 `items` 只读已安装插件的缓存，`format` 是 AU、VST3 或 CLAP。另列 `built_in` 下的乐器 `instruments`、音频效果 `effects` 和 MIDI 效果 `midi_effects`。`starred` 和 `group` 见[个人收藏和插件分组](#个人收藏和插件分组) |
| `keys`、`chords` | 无。调号按位置列出，如 `["1","Am"]`。没人定过调时是空的，从某处起又没有调时写 `not set`。和弦有短编号、位置、和弦符号、长度和组成音，指定的低音排在最前面 |
| `templates` | 不用参数。`items` 是各个[模板](editing.md#模板)的名字。模板属于用户，不属于项目 |
| `markers`、`sections` | 无。选过颜色的给出 `colour`。段落里有和弦时给出 `chords`，每小节一格，用 `\|` 隔开。写这一小节开始的和弦，第一格也写从前面延续过来的和弦。只有延续的和弦写 `%`，整小节没有和弦写 `N.C.`。超过 64 小节，后面用 `…` 代替 |
| `check` | 可选 `from` 和 `to`。交出整首歌之前的检查，见下文 |
| `groups` | 无。给出每组的名称、颜色、成员和所有联动开关 |
| `automation` | 不给 `track` 时按曲线分页，每项有通道条 `track`、控件（`control`、`send` 或插槽和旋钮、参数）、点数 `points`、首尾位置 `from` 和 `to`。给了 `track` 就逐点列出，[通往下一点的线弯曲](editing.md#自动化)时带 `bend`。单独删除下一点时，这个点保留弯度。删除一段时间范围时，切口外留下的线段会重新计算弯度。速度另读 `tempo` |
| `strip` | `track`，如 `"t1"`。通道条列出组、Flex 模式、MIDI 效果、乐器和音频效果、侧链来源、输出对及对应通道条。在本机运行的插件有音符输入时给 `takes_notes`，有音符输出时给 `sends_notes`，见[给第三方效果器的音符](../features/instruments-and-routing.md#给第三方效果器的音符)。Drums 的 `pads` 把鼓名映射到音名，`pad_sounds` 列出每个鼓垫现在用的声音 |
| `knobs`、`parameters`、`presets` | `slot`，如 `"s1"`。`knobs` 和 `presets` 也可在插入前给自带效果器或乐器名，例如 `{"kind":"knobs","slot":"EQ"}`。每行依次是旋钮名、范围或选项、默认值、数值的单位。按名字读 EQ 时，各频段的同一个旋钮合成一行，如 `Band 1–8 Gain`。旋钮多于一页的设备另有 `groups` 列出各组，Drums 按鼓垫分组。给 `group` 只读一组，例如 `{"kind":"knobs","slot":"s1","group":"Kick"}`，空名 `""` 是不属于任何组的旋钮。Compressor、Gate、Limiter 和 Delay 另有从范围里看不出来的说明，例如 `lookahead`、`mode`、`ceiling` 和 `freeze`。Chord 的 `voice_off` 说明 `25 st` 关闭该声部，已插入的 Chord 另列逐键和弦，Arpeggiator 另列画好的 `pattern`，写法与 [`set_midi_pattern`](editing.md#效果器和路由) 相同。AU、VST3 和 CLAP 的参数值来自运行中的实例。只有共享的自动化参数名可用时，列出编号和名字。`knobs` 和 `parameters` 也可以给 `track`（这条轨道的全部 MIDI 效果、乐器和音频效果）或 `slots`（编号列表），只列拧过的旋钮，见下文。自带设备的每条预置有 `name`，有值时还会列出 `category`、`good_for`、`own`、`starred` 或无法使用的原因 `unusable`。`search` 的每个词都要出现在名称、类别或 `good_for` 里。只有设备有预置类别时才给 `category` |
| `audio` | [项目里的音频文件](#项目里的音频文件)，每个文件一行，新的在前。只看没用到的文件，给 `{"kind":"audio","unused":true}` |
| `zones` | Sampler 的 `slot`。列出源录音的编号 `recording`、文件名（无原文件名时用片段名或 `recording`）、根音、键域、力度范围、起止与循环时间、交叉渐变、增益、声像、音分、专用组和倒转。有循环时另有 `loop_in_release` 和 `back_and_forth`。轮流播放的录音紧跟在它的区域后面，`round_robin_of` 是那个区域 |
| `pitches` | 开了 Flex Pitch 的录音片段 `region`。分析没完会提示稍等。列出音名、偏差音分、位置、长度、电平和逐音调整，片段移调前的值。给 `take` 只看那个分段，不切换播放。合成省略 `take` 按听到的顺序列，位置和长度截在合成的切口。每行的 `take` 和该分段里的 `number` 可一起用来改音 |
| `waveform` | 音频片段 `region`，想看细一点就再给 `from` 和 `to`。读取合成片段时，只需这个范围内用到的录音就绪。最多 100 行 `rows`，每行一样长，给出位置和这一段里最低、最高的采样值（-1 到 1，未计增益和淡变）。只要片段用到的某个已就绪录音左右声道不同，`stereo` 就为 true，每行先列左声道，再列右声道，次序见 `columns`。其他情况下，每行只列一对采样值。循环只列第一遍 |
| `region`、`details`、`takes`、`flex` | `region`，如 `"r1"`。`details` 也能用和 `region` 一样的 `regions`，每页最多 100 个片段，按 `more` 和 `skip` 续读，省略的字段同样列在 `defaults`。把 `read takes` 里的序号交给 [`audition_take`](mcp.md#本机走带)，让用户试听这个分段 |

[堆栈](editing.md#同时改几条通道条)的主轨道和子轨道可用 `read project` 查看。每条轨道有 `stack`，主轨道有 `stack_kind` 和 `subtracks`，文件夹堆栈里的轨道另给 `effective_volume_db`。`muted` 只说轨道自己的静音。轨道自己没有静音，却因为外面的堆栈静音而没有声音时，`muted_by` 给出那个堆栈。

轨道带 `freeze` 时，说明它在这台 Mac 上[冻结](editing.md#冻结轨道)了（`frozen`）、正在冻结（`freezing`），或者冻结以后变过、又由插件播放（`changed`）。`read strip` 也给出这一项。

`read zones` 中的 `loop_in_release: null` 表示沿用 Moss 0.2.14 及更早版本的规则，正向循环会缩短一个交叉渐变的时长。向 `set_zone` 传入 `null` 可保留这条规则。`true` 和 `false` 都使用完整的循环长度。

## 项目里的音频文件

`read audio` 的 `items` 每页最多 100 个文件。`more` 大于 0 时，用返回的 `skip` 续读。每行有和 `details`、`zones` 一样的录音编号 `recording`、名字 `name`，还有和历史记录里一样的 `person` 和 `unix_ms`。

- `uses` 是用到这个文件的片段 `regions` 和 Sampler 采样区域 `zones` 的总数。这两项和轨道 `tracks` 都列短编号。一个分段文件夹里，同一文件只算一次。没选来听的分段也算。
- `uses` 是 0，而其他[备选](mcp.md#用户打开另一个备选时)用到这个文件时，`used_in` 列出它们，删掉的也算。有人用更高版本的 Moss 改过的备选也会列出，因为这个版本看不出它们用到什么。这样的文件不算 `unused`。
- `seconds` 是整个文件的秒数。只知道采样区域的起止位置时为 `null`。Moss 读过文件概况后，还列出格式 `format`、采样率 `sample_rate`（Hz）、位深 `bits`（已知时）、声道数 `channels` 和字节数 `bytes`。
- 没用到的文件在本机磁盘上，`state` 也是 `ready`。其他状态有 `loading`、`downloading`（这两种都给进度 `percent`）、`damaged`、`unsupported`、`missing` 和 `with others`。最后一种表示别人可能有这个文件。`unsupported` 表示这个 Moss 在 Linux 或 Windows 上运行，在那里还不能读取音频文件。文件本身可能完好，不要替换它。读清单不会下载。用 [`add_audio`](editing.md#写入片段) 把它加到歌里就会取回来。

## 个人收藏和插件分组

`read plugins` 也给出本人的[个人收藏和插件分组](../features/instruments-and-routing.md#个人收藏和插件分组)。`items` 里收藏的插件有 `"starred":true`，在分组里的有 `groups`，列出分组名。`built_in.starred` 是自带插件里收藏的那些。

`groups` 按本人排的顺序列出分组，每个有名字 `name`、里面自带插件的名字 `built_in`，以及另外装了几个插件 `installed`。有几个现在用不了时才有 `unavailable`：没有安装、在设置里停用了，或者还没扫描。没有内容的字段会省略。收藏文件读不出来时，`favorites_problem` 说明原因，这时没有星标和分组，只问一个 `group` 会报错，原因相同。

`{"kind":"plugins","starred":true}` 只列收藏，`{"kind":"plugins","group":"Vocals"}` 只列一个分组。两者都筛选 `items` 和 `built_in` 里的三个列表，也可以一起用。要改就用 [`favorites`](mcp.md#个人收藏和插件分组)。

## 历史记录

`read history` 默认 20 行，可给 `limit`（1 到 100）和 `skip`。`undoable` 就是现在用 `undo` 撤销整步会不会成功，是真的试过的。

每页最多试 50 毫秒左右，来不及试的没有这个字段。智能体的撤销也有步骤编号。重做后原步骤重新生效。人在窗口里的编辑没有步骤编号。给 `{"kind":"history","step":12}` 可查当前用户的第 12 步写了什么。

`actions` 列出那次请求里的各个操作。每行有编号 `action`、名称 `do` 和它改过的东西的 `ids`，最多 20 个，其余的数量在 `more_ids`。没有编号的用 `what` 写明类别。已经撤销的带 `"undone":true`。把编号交给 [`undo`](mcp.md#撤销和重做) 就能只撤销这几个操作。

别人的步骤带名字，如 `"乙 12"`，同名会加序号，照抄就能查。按类列出短编号和 `fields`。片段另列音符增改删数，曲线列出写入点的起止位置。曲线用 `target` 指明，速度点、拍号和调号用 `at`，没有编号。

效果器行用 `device` 给出设备名称，并列出固定值有变化的旋钮名称和分组。Moss 比较这一步结束时的设置与略去这一步后的设置。此版本无法读取或命名的旋钮保留编号。如果这一步保存了预置名，`preset` 会给出这个名字。带 `preset_inferred: true` 时，名称来自唯一匹配的出厂预置。总线也可匹配只输出湿声的设置。

每类最多 100 项，各类共用 `skip`。加上 `region`，如 `{"kind":"history","step":12,"region":"r1"}`，单看这一步前后片段里的 MIDI 音符。

`before`、`after` 各列当时可见的起点、长度、音高、力度，顺序同 `read region`，各 100 行，共用 `skip`。以后改过或撤销了仍能查。

## 起音和速度

`read flex` 的 `items` 列出标记和源文件帧号。分析完成后，`hits` 列出第一遍的起音，从 1 编号。和量化一样，标记连同它前后 20 毫秒内的起音算一个。起音的位置是刚开始变响的地方，上面有标记时就是标记的位置。如果拆分处落在起音中间，这个起音算在最响处所在的片段里，位置就是最响处。每列每页最多 100 项。`more` 是剩余标记数，`more_hits` 是剩余起音数。只要其中一个大于零，就把答复里的 `skip` 传回，继续读两列。

`look` 和 `read project` 的 `bpm` 是开头的速度。有多处速度时，另给播放头处的 `bpm_at_playhead`。拍号写成 `[小节, 拍号]`。变拍截短了前一小节时另写实际长度，如 `["3","3/4",{"previous_bar_length":"2 beats"}]`。

`read signatures` 也这样写。

## 片段和分页

`read region` 也能用 `regions` 代替 `region`，选法见[对象和编号](actions.md#对象和编号)。例如 `{"kind":"region","regions":{"track":"Bass"}}`。

没有匹配的片段时，读返回空列表，改才报错。`items` 每页最多 100 个片段、共 1500 个事件。`more` 是还没读完的片段数。只要大于零，下次就把答复里的 `skip` 原样传回，接着读。

同一片段可能跨页。批量读时，各片段省略的字段和值列在 `defaults`，单读时给全。`shares_notes_with` 列出共用音符的其他片段。单读片段时可分页读全，其他地方只列前四个，余数在 `more_aliases`。

大项目的 `look` 标有 `compact:true`，片段只保留编号、位置、长度和共用音符的关系，插件和发送可能只给数量。用 `read strip` 和 `read region` 取详情。

除历史记录列表外，长列表通常每页 100 项。`skip` 从 0 开始。并列的列表共用一个 `skip`。用 `read region` 单读一个片段时，音符、控制器和起音各自每页最多 500 项，`more` 是这三列剩余数的最大值。

概况没读完用 `read project` 续读，轨道里的片段没读完用该轨的 `read strip` 续读。片段的 `notes` 只统计起点在修剪范围内的音符，按读出的顺序从 1 编号，控制器另计。

文件还没到时，`read details` 在知道进度时给出 `percent`（0 到 100）。一个片段缺好几份文件时，`percent_by_recording` 按录音编号给出各自的进度。

`read details` 的 `hidden_left` 和 `hidden_right` 分别给出两边裁掉的音符数和控制器事件数。`read region` 给 `hidden:true` 会一并列出这些事件。

隐藏事件末尾附有 `hidden`（`left` 或 `right`）和离源开头的 `source_ticks`，不占可见音符的编号。`initial_controllers` 列出开头继承的控制器值。

力度为 0 的音自己不出声。它是松手晚了一点留下的尾巴，只延长前一个片段里的那个音。`quantize`、`legato`、`remove_overlaps` 不改它，也不会让别的音停在它前面。

`rings_in` 列出在左边缘之前开始、延续进来的音，格式同 `events`，位置是真正的起点。这些音没有编号，要到露出起点的片段里改。只选到这种音时，报错会写出是哪个片段。

## 自动化和旋钮

用户恢复中断的录音后，用 `read` 传入 `{"kind":"automation","track":"t1"}` 检查恢复的插件旋钮动作。轨道编号取自 `look`。这些点和这条轨道的音符同属一个“录音”（`Record`）步骤。

`look`、`read project` 和 `read strip` 里，跟着曲线走的控件记在通道条的 `automated` 里，如 `["volume","pan",{"send":"b1"}]`。

没有这样的控件时省略 `automated`。自动化默认开着，关掉时只写 `"automation":false`。

Drums 的 `group` 与 [`add_notes` 和 `set_pad`](editing.md#drums) 用同一套鼓垫名，例如 `hat` 指 Closed Hat。

`read knobs` 给 `track` 或 `slots` 时，每个效果一项，有侧链时用 `side_chain` 列出来源。`knobs` 写成 `{"Threshold":"−30 dB"}`。

`knobs` 只列与默认值不同的旋钮。有 `preset` 时，列的是与这个预置不同的旋钮。Arpeggiator 的 `pattern` 也一样，只列不同的行：载入预置后交给 `set_midi_pattern`。有自动化曲线的旋钮只在 `automated` 里列名字。

项目记住每个插槽最后载入的预置名称，写在 `preset` 里。0.2.14 及以前的 Moss 换预置时不改这个名称，所以旋钮和某个自带预置完全一样时，以那个预置为准。`edited:true` 表示和本机这个名称的预置有不同，`knobs` 列出不同的旋钮。别人可能有另一个同名的声音，所以在共享项目里，这不一定表示有人改过。本机没有这个预置或读不了它时，`preset_note` 会说明，`knobs` 列出与默认值不同的旋钮。插槽没有预置名称时，Moss 给出要改的旋钮最少的自带预置，而且至少要比默认设置少改两个，因为只差一个旋钮时，它的数值更说明问题。Arpeggiator 里画好的一行也算一个旋钮。

Wave Synth（[目前还不提供](editing.md#wave-synth)）另有 `modulations`，每个调制一行，如 `"LFO 1 to Filter Cutoff: 40 %, both ways, via Mod Wheel"`。调制量有曲线时写 `follows a curve`。有人给宏起过名字时，名字在 `macro_names` 里。手绘 LFO 里关着的点不列出。

自带乐器和效果器的 `preset` 和 `knobs` 可以原样交给 `set_effect`。有 `preset_note` 时不要带 `preset`，因为这里没有那个预置，`knobs` 是和默认值比较的。数值按显示的精度取整。外部插件用 `set_parameter` 改参数。AU、VST3 和 CLAP 每个插槽最多列 100 个旋钮，余数在 `more_knobs`。没有在本机运行时，`unknown` 写明原因。Wave Synth 因为被更新版本的 Moss 改过而不发声时，也是这样。属于别人时 `owner` 是所有者。

## read check

`read check` 一次查完机械的错误，不用再把整首歌读一遍。例如 `{"kind":"check","from":"9","to":"17"}`。它按实际弹出的音来查：算上循环、共用音符的片段和修剪，拆分的片段里延续的音不算截断。

每张表有 `columns` 和 `rows`，按位置排序（`not_heard` 和 `effects_not_heard` 按混音器里的轨道顺序），最多 50 行，余数在 `more`。按位置排列的表可把 `from` 设为最后一行的位置再查，同一位置的行可能重复，超过 50 行时不一定能看全。没有问题的表不出现。

- `empty_regions`、`empty_muted_regions`：没有音符的 MIDI 片段。`controllers` 大于零时里面还有控制器或自动化，不要随手删掉。
- `overlaps`：同一轨上叠在一起的片段。静音的片段不算。录音把听得到的那一个写在前面，和实际播放用同一条规则。
- `out_of_step`：量化锁定的轨道上，同一遍录音不再一致的两个片段。`what` 是 `take`（选的分段不同）、`markers`（Flex 标记不同）、`flex`（Flex 模式不同）、`timing`（位置、伸展、循环或跟随速度不同，按量化时的容差判断）或 `crossfade`（交叉渐变不同）。

  `at` 是出问题的那一截的开头或交叉渐变的接缝。`apart_ms` 是相差的毫秒数，越走越远时取这一截里最大的差，交叉渐变比长度，只有类型或曲线不同时是 0。长度只差不到 50 毫秒、类型和曲线又相同时不列。

  一支话筒和其余几支都错开时，每处只列一行，对的是其余里的一支。`set_tempo`、`write_tempo`、`edit_change`、`move_regions`、`trim_region`、`split_regions` 和 `set_region`（包括 `stretch_percent`）也在自己的答复里列出新出现或距离变了的行。
- `cut_by_sections`：段落边界切过的片段。弱起的片段也会列出，不一定是错。
- `unavailable_audio`：范围内还没到或读不出的声音。同一轨上的同一份文件只列一行，给出轨道、录音编号、名字、种类、状态、已到的百分数（不详时为 `null`）和用到它的片段编号。

  种类有 `recording`、`sample`（只算实际触发的采样区域）和 `plug-in sound`（别人的插件渲染好的声音，有旧版本顶着时不列）。`downloading` 表示还在传，`loading` 表示正从本机读取，`missing` 表示眼下没人能传，`damaged` 表示文件损坏，`unsupported` 表示 Moss 在这个系统上还不能读取音频文件。
- `not_heard`：有片段却听不到的轨道和原因：静音、全程静音自动化、推子到底、`No Output` 又没有打开的发送、后面的总线静音、没有乐器、乐器旁通、Sampler 没有采样、录音还在下载或缺失、插件缺失或出错。只影响一部分片段时另列片段。独奏写在 `remarks` 里，只影响本机。
- `effects_not_heard`：本机听不到的效果器和原因。`read strip` 在这个插件的 `not_heard` 里写同一句。如果打开的文件太多导致插件无法启动，请移除不用的插件，正在导出混音时也可以等它结束，再在插槽中选择“重启”。旁通插件不会关闭它的进程。
- `unmapped_notes`：自带 Drums 没有对应鼓垫或 Sampler 没有匹配音高和力度的采样区域。按轨列出第一次的位置、次数和音名，算上循环和 MIDI 效果。已列在 `not_heard` 里的片段不算。
- `cut_notes`：超出片段末尾而被截断的音。`note` 是 `read region` 里的序号，片段左边界之前开始的音没有序号。
- `struck_again`：同一条轨道上，前一个音还没停就又弹了同一个音高。后一个音会截断前一个。同一片段里的用 `remove_overlaps` 修，同时起音的选出来用 `join_notes` 接合。
- `semitones`：相差半音、小九度或再加几个八度的两个音，同时响至少三分之一拍且不少于 200 毫秒。只查听得到的 MIDI 轨道，不含鼓。这只是提示，不一定是错，要听了再决定。

`cut_notes`、`cut_by_sections` 和 `struck_again` 忽略短于 1/64 音符的越界或重叠。同一个音在循环和共用音符的片段里反复出现时只列第一处，次数在 `times`。

`semitones` 算上 MIDI 效果，`cut_notes` 和 `struck_again` 不算，`remarks` 会写出是哪些轨道。延音踏板和音色的余音都不考虑。
