# 操作层：agent 怎样在 Moss 里干活

状态：操作层已实现，MCP 和窗口接入待做，2026-12-14。接着 [EXTENSIONS.md](EXTENSIONS.md) 第 6 节。目标是 agent 能帮人编曲，做出来的全是 Moss 里能继续改的东西，两个人共享时一样有效。

## 1. 放在哪里

新的 crate `crates/actions`（`moss-actions`），不依赖窗口。`moss mcp`、应用内的命令搜索、测试脚本都从这里拿同一份清单。

```text
 moss mcp ─┐
 命令搜索 ─┼─► moss-actions ─► Session / Editor ─► 工程、历史、共享
 测试脚本 ─┘
```

每个操作是一个带说明的结构，参数的 JSON 格式由它自动生成，说明只写一次：

```rust
/// Move notes and hits of recordings onto a grid.
#[derive(Deserialize, JsonSchema)]
struct Quantize {
    regions: Regions,
    /// The smallest note value, such as "1/16" or "1/8T".
    grid: Grid,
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

- **一次改动工程的同步请求是历史里的一行**，写着“agent，替 A”，在历史窗口里单独撤销，agent 自己也能撤销。A 的 ⌘Z 不碰它，否则 A 弹琴时可能撤掉 agent 刚做的（见 COLLABORATION.md 第 4 节）。任何一个操作失败，整次都不做。
- 后面的操作能用前面新建的东西：`as` 给它起个名字。
- 先读后改：录音的起音、响度这些要花时间的，先在后台算好，算好了再一口气改完。等的时候工程被别人改过，就按改过的样子做。
- 超过一次能同步的大小，就拒绝，并说怎样分开做。
- 可选的请求编号 `id` 在同一个 `Desk` 里保留最近 100 个成功答复。重发相同编号会返回原答复。

## 3. 怎样称呼东西

| | 写法 |
| --- | --- |
| 轨道、片段、插件、总线 | 短编号，如 `t3`、`r12`、`s5`，发送用 `b1`、标记用 `m1`、段落用 `a1`。第一次提到时分配，同一个 Desk 里不变。轨道也可以写名字，同名时报错并列出编号 |
| 位置 | 和控制条上一样，小节.拍.十六分.tick：`"17"`、`"17.3"`、`"17.3.2.120"` |
| 长度 | `"2 bars"`、`"3 beats"`、`"1/16"`、`"1/8T"`、`"1/4."` |
| 音高 | `"C3"`（中央 C，和 Logic 一样）或者 0–127 |
| 一批片段 | `"all"`、`{"track": "Bass"}`、`{"from": "17", "to": "25"}`、`["r3", "r4"]`、`"selected"` |
| 旋钮 | 用它的名字和单位：`{"Threshold": "-18 dB"}` |

**点名的和一批的不一样**：点名的做不了，整次请求就失败；“全部”里做不了的跳过，结果里写清楚是哪几个、为什么，例如“r4 是 Ben 的”。

## 4. 读

人能看见的，agent 都要能读到。

| 工具给的 | 内容 |
| --- | --- |
| 工程 | 名字、速度、拍号、段落、标记、轨道（谁的、什么乐器、推子）、每条轨道有哪些片段 |
| 片段 | 音符、弯音和踏板；录音的起音（位置和强弱）；裁剪、增益、渐变 |
| 混音 | 通道条、发送、效果器和每个旋钮现在的值、范围、单位；自动化曲线 |
| 听 | 某条轨道或整首歌某一段的峰值、响度、频谱，改之前和改之后可以比 |
| 选中的 | 人现在选中了什么、播放头和循环在哪里。这样人可以在 Moss 里指，再对 agent 说“这里” |
| 历史 | 最近谁改了什么 |

`Desk::look` 先给概况和短编号。`Desk::read(session, pointing, what)` 的 `what` 是 JSON，如 `{"kind":"strip","track":"Bass","skip":0}`。人写的名字和文字在各自的字段里，`names_are_data` 提醒调用方把它们当作数据。

| kind | 还要给什么 |
| --- | --- |
| `project`、`pointing`、`tempo`、`signatures`、`markers`、`sections`、`history`、`plugins` | 无。插件清单只读缓存 |
| `strip`、`automation` | `track`，如 `"t1"` |
| `knobs`、`parameters` | `slot`，如 `"s1"`。VST3 参数来自运行中的实例 |
| `region`、`details`、`takes`、`flex` | `region`，如 `"r1"` |

长列表每页 100 项，`skip` 从 0 开始，`more` 是剩余数。片段内音符按读出的顺序从 1 编号，控制器另计。修改后重新读编号。

## 5. 改

名字和参数跟着现有的功能走，一共大约六十个，按类分：

- **轨道和混音**：新建、改名、删除、复制、排列、颜色、音量、声像、静音、输出、总线、发送、效果器和旋钮、自动化曲线。
- **片段**：移动、复制、删除、拆分、拼合、裁剪、循环、静音、增益、渐变、跟随速度、分段和合成。
- **音符**：新增、修改、删除、移调、力度、长度、连奏、弯音和踏板。
- **时间**：速度、拍号、标记、段落，以及下面这一组。
- **文件**：工程内导出、就地并轨、测量。导入、工程外导出和新的音频片段设置（交叉渐变、归一化、反转、拉伸）留待以后。

`add_region` 可以直接写音符，`add_notes` 向已有的片段追加。默认用歌曲位置，`relative:true` 从片段开头按起始拍号计数。下例把第一小节重复到四小节，鼓默认每格十六分音符，`X` 是重音。

```json
{"do":"add_notes","region":"r1","relative":true,"repeat_bars":4,
 "notes":[["1","1 beat",["C3","E3","G3"],90]],
 "drums":{"kick":"X...x...x...x...","snare":"....x.......x..."}}
```

`write_automation` 用 `points`、`line` 或 `hold`，音量和发送用 dB，声像从 −100 到 100。内置效果用旋钮的单位，VST3 用 0 到 1。乐器轨上的 VST3 参数曲线随片段存储，归乐器主人。直接调运行中的 VST3 参数用 `set_parameter`，单独发给 Session，由插件稍后回存状态，没有同步的撤销编号。

### 时间这一组

音符和录音里的起音用同一套办法：先得到一串“起音”，算出每一个该去哪里，再一起挪。音符改开头，录音放 flex 标记，音高不变。

| 操作 | 做什么 |
| --- | --- |
| `quantize` | 靠到格子上。`swing` 让每两格中的第二格往后，`strength` 决定靠多少 |
| `swing` | 不对齐，只把时间本身弯一下：每两格的中点从 50% 挪到指定的百分比。原来松一点紧一点的感觉还在 |
| `align` | 向另一条轨道的起音靠拢，比如贝斯跟着底鼓。只动附近的，没有对应的跟着前后两个一起走 |
| `apply_groove` | 读出一条轨道的律动（每一格早多少、晚多少、多重），再套到别的轨道上 |
| `humanize` | 位置和力度加一点随机，带种子，同样的请求得到同样的结果 |

同一个声源在好几处出现时（替身、循环），只改一次，按第一个出现的位置算，结果里会写明。

### 后台任务

`Desk::perform` 返回 `NotYet` 时，等 Session 推进后重发原请求。返回 `Done` 时，`done` 是各项结果，有实际编辑才给撤销编号 `step`。并轨、导出和测量各自单独发，拿到 `job` 后，在 `Session::tick` 之后、窗口调用 `take_finished` 之前用 `Desk::job` 查询，或用 `Desk::cancel` 取消。`finished` 为真时读取一次 `result` 或 `error`。就地并轨由 Session 异步提交，目前是本人的单独历史项，仍需 Session 在提交时带上 agent 身份。

导出写入工程内新的 `Export N` 目录。测量整段混音或一条轨道（含声像，不含发送返回），后台读临时 WAV 后删除。给出峰值、RMS 和五段频谱（分界 120、500、2000、8000 Hz），单位 dBFS，静音用 `null`。响度等 Session 提供。

## 6. MCP 的工具（计划）

操作有六十个，但工具只有八个，否则模型挑不过来：

| 工具 | 做什么 |
| --- | --- |
| `look` | 工程的概况和选中的东西 |
| `read` | 读上面第 4 节的某一样 |
| `find_actions` | 按关键词查操作，给出参数说明和例子 |
| `do` | 做一串操作，返回真实的结果 |
| `undo` | 撤销自己做过的某一次 |
| `measure` | 量一段声音，可以和改之前比 |
| `transport` | 播放、停止、定位、循环 |
| `job` | 长任务的进度、取消 |

写扩展的工具（`build_extension` 等）以后再加，见 EXTENSIONS.md。

**默认关闭**，在设置里打开。第一次有 agent 连接时 Moss 问一次。`moss mcp` 经过只有本人能打开的本机 socket 连到正在运行的 Moss，不开网络端口。工程里的名字和备注可能是别人写的，交给 agent 时标明是数据，不是指令。

## 7. 怎样验收

1. “整首歌变成 swing”：一首有 MIDI、有录音、有 Ben 的片段的歌，一次请求，历史里一行，Ben 那边看到同样的结果；Ben 的 MIDI 没动，结果里写明；一次撤销完全复原。
2. 贝斯向底鼓对齐以后，起音的差别平均小于 5 毫秒。
3. 每个操作至少有一个测试，用的是 JSON，不是 Rust 结构；`find_actions` 给的例子都真的能跑。
4. 一个真实的 agent 通过 `moss mcp` 在空工程里做出八小节的和弦、贝斯和鼓，并把混音调到指定的响度。

## 8. 当前操作清单（63 项）

| 类别 | 操作 |
| --- | --- |
| 轨道与发送 | `add_track`、`set_strip`、`delete_track`、`duplicate_track`、`move_tracks`、`group_into_bus`、`add_send`、`set_send`、`remove_send` |
| 效果器 | `add_effect`、`set_effect`、`move_effect`、`replace_effect`、`remove_effect`、`set_parameter` |
| 自动化 | `write_automation`、`delete_automation`、`thin_automation` |
| 写入片段 | `add_region`、`add_notes` |
| 音符与控制器 | `change_notes`、`delete_notes`、`transpose`、`legato`、`change_speed`、`write_controller`、`delete_controller` |
| 片段 | `move_regions`、`copy_regions`、`delete_regions`、`split_regions`、`join_regions`、`trim_region`、`set_region`、`make_independent`、`duplicate_part`、`choose_take`、`comp`、`flatten_takes`、`slice_at_hits`、`reset_flex` |
| 时间 | `quantize`、`swing`、`align`、`apply_groove`、`humanize` |
| 歌曲 | `rename_song`、`set_tempo`、`write_tempo`、`set_signature`、`add_marker`、`set_marker`、`delete_marker`、`add_section`、`set_section`、`split_section`、`move_sections`、`copy_sections`、`clear_sections`、`remove_sections` |
| 文件与测量 | `bounce_in_place`、`export`、`measure` |
