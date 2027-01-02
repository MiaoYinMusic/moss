# 修改项目

[English](../../en/agents/editing.md)

把相关编辑放进[一次请求](actions.md#一次请求)。下文注明单独发的操作各发一次。用[操作清单](action-list.md)查名称，先[读取项目](reading.md)确认编号和范围。

## 写入片段

`add_audio` 用 [read audio](reading.md#项目里的音频文件) 给出的 `recording` 和歌曲位置 `at`。例如，换掉 `{"do":"add_audio","recording":"0123456789ab","at":"5","track":"t2"}` 里的录音编号。Moss 按原速把文件播放到末尾。选的是其中一遍或修剪过的采样也一样。录音从音乐开始的地方，也就是预备拍之后开始，可以用 `trim_region` 露出预备拍。在用模板新建的歌曲里，随模板带来的录音从预备拍开始，因为歌曲不知道音乐从哪里开始。导入的文件从第一帧开始。

- 省略 `track` 就在最下面新建音频轨。指定的音频轨放得下就用这条轨，否则紧挨着在下面新建一条。子轨道下面的新轨仍在同一个堆栈里。静音片段和循环的每一遍都占位置，边缘可以相接。
- 结果给出片段 `region`、轨道 `track`、是否新建轨道 `new_track`（真或假）、起点 `start` 和终点 `end`。撤销一步，新轨也一起撤销。
- 要取回别人没用到的文件，也用 `add_audio`。已知长度时，文件还在路上就能加片段。否则 Moss 会先取文件、读长度。若提示重试，先用 `read audio` 看进度。录音时不能加文件，损坏的、在这个系统上还不能读取的或谁都没有的文件也不能加。需要分析声音的编辑等片段加好后再另发一次请求。

- `add_region` 按给定的 `length` 建立 MIDI 片段。音符可以长过片段，保留全长，播放到右边缘就截住。这时固定右边缘，片段至少要有 1 tick。结果的 `past_end` 按 `read region` 的顺序列出越过末尾的音符编号，从 1 开始。
- 没有越过末尾的音符时省略 `past_end`，片段仍可随以后追加的音符变长。`add_notes` 向已有的片段追加。
- 音符位置默认用歌曲位置。`relative:true` 把片段开头记作 `1`。按歌曲的小节线数小节，保留片段开头离小节线的时间差，再按目标小节的拍号数拍。用 `bars` 表示长度、复制间隔或鼓的 `step` 时，整小节按沿途实际的小节线数，余下的小数按到达的小节折算。
- `drums` 可用鼓垫名或 General MIDI 鼓名。内置 Drums 只接受能发声的键，`Low Tom` 用它的鼓垫键 41，其他乐器用 General MIDI 的 45。
- 鼓的 `step` 用拍时，每格按当时的拍号算。`repeat_bars` 从第一小节算起，重复后不能超过片段。音符都从第一小节起音，起音和片段起点在小节内的偏移都须放得进较短的小节，放不下时可把片段移到小节线上再重复。

下例把第一小节重复到四小节，鼓默认每格十六分音符，`X` 是重音。

```json
{"do":"add_notes","region":"r1","relative":true,"repeat_bars":4,
 "notes":[["1","1 beat",["C3","E3","G3"],90]],
 "drums":{"kick":"X...x...x...x...","snare":"....x.......x..."}}
```

## 音符与控制器

| 操作 | 用法 |
| --- | --- |
| `split_notes` | 选 `regions` 和可选的 `choose`。给歌曲位置列表 `at`，或用 `parts` 把每个音等分成 2 到 500 份。共用音符的片段合并切点，同一处只切一次。`added` 是新增音符数 |
| `join_notes` | 每个片段中，选中的同音高音符合成一个，保留第一个的力度，延到最晚的结尾。`removed` 是减少的音符数 |
| `remove_overlaps` | 选中的同音高音符有重叠时，把前一个缩短到下一个的起点。同时起音的不动 |
| `change_notes` | 用带正负号的长度 `by` 一起移动选中的音符，保留间距。不能同时给 `start` |
| `stretch_midi` | 把 `regions` 里的音符和控制器一起伸缩。给目标长度 `length` 或新旧长度之比 `ratio`。`left:true` 固定右端。`changes` 逐个给出新范围和是否分开了共享内容 |

- `change_notes` 改力度时三选一。用 `velocity` 统一设值，`scale_velocity` 按百分比缩放，`add_velocity` 加减整数（−126 到 126）。例如 `"add_velocity":-10` 让每个音轻 10，保留原来的力度差，碰到 1 或 127 时逐音截住。后两种都不改[力度为 0 的音](reading.md)。
- `split_notes`、`join_notes`、`remove_overlaps`、`change_notes`、`delete_notes`、`transpose`、`legato`、`change_speed`、`quantize`、`swing`、`align`、`apply_groove`、`humanize` 的 `choose` 可以只匹配部分片段。
- 没匹配的片段编号列在 `without_match`，全部匹配就省略这个字段。一个音都没选到才报错。点名了别人锁住的片段仍会失败。`choose` 的 `pitch` 可以是一个音高，也可以是最低和最高两个。
- 用 `numbers` 只选这些编号，`except` 排除这些编号，都只给一个片段。改音符或控制器时，`linked_regions` 列出因共享内容而跟着改变的片段，也包括列在 `without_match` 或 `left_out` 里的替身。
- 片段自动变长时，`grew` 按编号列出新的结束位置。一起选中的替身按共享的音符算一次，`split_notes` 用上每个替身里的切点。`legato` 和 `change_speed` 遇到共享音符的片段边缘不同、做法冲突时，先用 `make_independent` 分开。
- 录音时不能改动已有片段里的音符，请先停止录音。
- `transpose` 给 `semitones` 按半音移 MIDI 音符，`12` 或 `-12` 是一个八度。片段里选中的音有一个会超出 0 到 127，这个片段就不移。按编号或用 `selected` 指定片段时，整个请求都会失败。用 `all`、轨道或范围时，其他片段照样移，不移的列在 `left_out`。替身自己放得下时照样会移，它和 `left_out` 里的片段共用的音也跟着移。整段录音移调用 `set_region` 的 `transpose`。也能给 `steps` 和 `scale`，按音阶级数移 MIDI 或 Flex Pitch 音符。如 `{"do":"transpose","regions":"r5","steps":2,"scale":"C major"}` 把 E 移到 G，F 移到 A，F♯ 还是比 F 高半音，移到 A♯。
- 音阶同 `correct_pitch`，两者也接受 `set_key` 的写法，如 `Am`、`Bb`、`F#m`。保留颤音和偏离最近琴键的音分。`notes_moved` 是移动的音符数，`outside_scale` 列出原先在音阶外的音，`unisons` 列出原来不同、现在同时落在一个键上的两个音。各最多 50 行，其余的数目写在 `more_outside_scale` 和 `more_unisons`。
- 鼓的每个键是另一件鼓，用 `all` 或只给范围时跳过，列在 `left_out`。点名片段或轨道才会移，移过的列在 `changed_drums`。`take` 只用于录音。
- `write_controller` 和 `delete_controller` 接受控制器编号或读出的名称，如 `pressure`、`controller 74` 和 `pitch bend`。
- `write_controller` 的点要在 `to` 之前。若在 `to` 补写了原值，结果的 `restored` 给出这个值。弯音、压力、调制轮和踏板没有原值时回到 0，其他控制器没有原值就不补。
- 踏板值达到 0.5 就算踩下。删除松开事件时，若之前已踩下，就在删除范围的起点松开。

## 片段

`move_regions` 的 `"by":"-1 bar"` 往前数一小节，保留离小节线的距离。例如从第 1 小节起，拍号从第 2 小节改为 3/4，`1.5 bars` 就是第一小节加一拍半。

| 操作 | 用法 |
| --- | --- |
| `move_regions` | `track` 指最上面一行的目标轨，保留行距。默认 `overlap:"layer"` 叠放。`trim` 裁掉下面被盖住的部分，`crossfade` 还给相接的录音加交叉渐变。别人锁住音符的片段不裁，会报错。返回 `tracks`、`at`，修剪时另列 `trimmed`、`deleted`、`split_off`。只因后面的片段变了而多循环或少循环的不算。`at` 是要求的位置，交叉渐变从重叠的中点开始，变短的片段都在 `trimmed` 里。一起移动的片段保持原来的上下顺序 |
| `copy_regions` | `track` 和 `overlap` 同移动，另外可给这些片段所在的堆栈，复制回原来各轨。要盖住已有片段，给 `to` 指定落点。一次复制多份时，后一份按 `overlap` 盖住前一份，和分几次复制一样 |
| `move_regions` 和 `copy_regions` | 加上 `"automation":true`，就会一起移动或复制片段下方的轨道自动化，覆盖新位置上对应的曲线。默认（`false`）让轨道自动化留在原处。乐器参数曲线始终跟着片段走。`left_out` 列出没能跟过去的曲线和原因 |

- 单独发 `{"do":"capture_midi"}`，把最近一次播放时用 MIDI 键盘或音乐键入弹的内容留下来。停下后也能用。重新播放或在播放中挪动播放头，之前弹的就不再保留。`regions` 列出新建或改过的片段编号，把 `step` 交给 `undo` 就能一起撤销。这一步在历史记录里总是叫“录音”，智能体读到的是 `Record`。没有新弹的内容就会报错。
- `set_region` 的 `gain_db` 会存进 MIDI 片段。乐器实时演奏时听不到这项增益，答复的 `gain_not_heard.regions` 列出这些片段。可用 `set_strip` 的 `volume_db` 调整整轨音量，或用 `change_notes` 的 `velocity` 改音符力度。
- `set_region` 的 `loop_until` 可以给位置、`"next"` 或 `"off"`。给位置时只在执行当时检查同轨的下一个起点。只有 `"next"` 会跟随以后的改动。
- 给定位置超过下一个起点时，结果的 `loop_until` 按片段编号列出提前停下的位置。没有空间时，点名的报错，批量的列在 `left_out`。若要改变时长，先用一次 `set_region` 设置 `stretch_percent` 或 `follow_tempo`，再用一次设置循环。
- MIDI 片段一开循环就固定每遍的长度，关掉仍保留。改音符和控制器不改变每遍的长度，用 `trim_region` 改边缘。
- `copy_regions` 给了 `to` 就从那里复制。省略时从原片段后面找，每隔 `every` 看一次，整组在各自目标轨道上都有空位才放下。可以反复发，也可用 `times` 连续复制（1–500，默认 1）。
- 默认间隔是整组选区的跨度，循环到下一片段的只算一遍。每轮按原片段起点从早到晚排列。`at` 和返回的 `regions` 一一对应，`as` 指第一份。
- 用 `join_regions` 时每轨至少选两个片段，或者一个正在循环重复的片段，它的每一遍会接成一个关掉循环的片段。每轨接成一个片段，所有轨道一起撤销。中间还有别的片段发声时，选上它或移开。如果接合会改变拆分后另一半的声音，Moss 也可能请你选上它。已静音的片段先取消静音，或不选它。
- MIDI 片段和同一份录音里未经改动、前后相接的几段可以立即接合。结果只有一个片段时可以用 `as`。按范围选择时可能跳过整条轨道，比如只有一个循环片段的，原因见 `left_out`。
- 由插件演奏的 MIDI 片段，增益要一样才能接合，而且只有插件的所有者能接合。拆开的两半只要增益一样，谁都能接回去。
- 从拆开的另一半一直按过来的 MIDI 音符或踏板，会在拆分处重新开始，两半一起接合就不会。Note Repeater 和开了“闩锁”的 Arpeggiator 不再在循环的每一遍结尾停下。
- 只要有一轨需要新录音，就单独发 `join_regions`，省略 `as`。MIDI 与需要新录音的音频分开接合。选 `all` 或一个范围时，从 `left_out` 查看开始前被略过的轨道。进入任务的轨道一起修改。从[后台任务](actions.md#后台任务)的 `result.regions` 读取片段号。
- 新录音听起来和原来一样。片段增益、渐强、渐弱、交叉渐变、空白、Flex 和音高编辑、移调、倒转、伸展和循环的每一遍都录进文件。Moss 录下的是轨道处理前的声音。播放时轨道的插件、推子、发送和自动化继续生效。只要原来有一个片段开了跟随速度，新片段就会打开它。旧文件都保留。要再单独改各段和渐变，先撤销。
- `duplicate_part` 保留拆开的两半之间的联系。截取录音时，普通渐变只保留范围内原有的部分。复制交叉渐变时尽量框住整个渐变。
- 只框住接缝和两边的一部分，框内的混合比例不变，两条录音都不会伸出复制范围。用 Moss 0.2.3 打开同一个项目时，渐变按留下的长度缩短。只框一侧、不含接缝时，不会带上另一条录音。渐变只用于录音。只改一端的渐变不会改变另一端。
- `split_regions` 或 `slice_at_hits` 拆分循环片段后，只有最后一段继续循环。结果的 `repeats` 按原编号列出继续循环的片段编号。要把每一遍都拆分，先关循环，用 `copy_regions` 做出各遍，再拆分。
- 音频片段的 `set_region` 还接受 `gain_db`（−30 到 30 dB）、`transpose`（−24 到 24 半音）、`fine_tune`（−100 到 100 音分）、`fade_in_curve`、`fade_out_curve`（−99 到 99）、`fade_type`（`out`、`crossfade`、`equal_power`、`s_curve`，交叉渐变写在相接的前一段上，长度用 `fade_out_ms`，在渐变里拆开或用 `duplicate_part` 复制接缝两边的声音，保留原来的进度和长度，用 Moss 0.2.3 打开时按留下的长度缩短）、`reverse` 和 `stretch_percent`（25 到 400）。
- `read details` 还区分倒转开关和实际播放方向 `reversed`。打开切片或复音 Flex 后，倒转的片段会正放，`set_strip` 的 `plays_forward` 列出这些片段。
- 要倒转，移到没开 Flex 的轨道，或先用 `bounce_in_place` 并轨。

### 分段和合成

| 操作 | 用法 |
| --- | --- |
| `pack_takes` | 把同轨的录音 `regions` 装进同一个分段文件夹。给 `track` 可先把多轨录音移到这条轨道。分段的序号按片段新建或导入的先后排。返回 `region`、按这个序号排列的原片段号 `packed` 和分段数 `takes`。可用 `as` |
| `unpack_takes` | 解开 `regions`。当前播放的内容留在原轨，其余分段静音。给 `new_tracks:true` 把其余分段各放一轨。片段用各自分段的名字。`regions` 和 `tracks` 一一对应 |
| `edit_take` | 给 `region` 和 `read takes` 里的 `take` 或 `comp` 序号。用 `name` 改名，空串恢复原名。`delete:true` 删除一个分段时，`changed_comps` 列出用过这个分段的合成编号。删除后要重读序号。共用的文件夹一起改。只有录音的人能删那个分段 |

- MIDI 片段也可以有分段，`read takes` 用 `notes` 给出每个分段的音符数。可用 `choose_take`、`edit_take`、`flatten_takes` 和不带 `new_tracks` 的 `unpack_takes`。MIDI 分段整个播放。`comp` 和 `pack_takes` 只用于音频。`read region` 加 `take` 可以看另一个分段的音符，不切换播放。要改那个分段的音符，先选它。
- 想让用户听一个分段，又不改文件夹的选择，用 [`transport` 的 `audition_take`](mcp.md#本机走带)。
- `read takes` 只列片段露出的部分，可以原样写回 `comp`。完全没露出的分段标 `hidden:true`，序号不变。
- `choose_take` 和 `comp` 对量化锁定的同一遍录音一起生效，跟着换的片段列在 `moved_with`。有一支麦克风没有一起录的那个分段时，都不改并报错。
- `comp` 选的分段必须覆盖指定的整段。`new:true` 先把当前听到的内容另存为新合成，再按 `parts` 改。省略 `parts` 就只另存。返回片段号和合成序号。
- `flatten_takes` 默认把每一段展平成一个片段。循环的合成有空白或分成几段时，先关掉循环。展平后仍从接缝开始过渡 10 毫秒。用 Moss 0.2.3 打开时，按居中的交叉渐变播放。
- 要**展平并合并**，单独发 `{"do":"flatten_takes","regions":"r4","merge":true}`。MIDI 和音频文件夹可以一起处理，每个文件夹变成一个同名片段。选 `all` 或一个范围时，从 `left_out` 查看开始前被略过的文件夹。答复有 `job` 时，从任务的 `result.regions` 读取片段号。文件夹播放的都是完整分段时，无需新建文件，片段号直接在 `done[0].regions` 里返回。要再改各个分段，先撤销。
- 展平与选分段或改合成撞在一起时，先到服务器的整步留下，后到的整步收回，作者在 `yours` 里收到 `taken_back`，接着在同一个合成上改的几步也一起收回。
- 展平拆开的一半，与用 `join_regions` 接合两半撞在一起时也一样。`moved_with` 也包括点名的轨道上跟着变的其他片段。

## 自动化

- `write_automation` 用 `points`、`line` 或 `hold`，音量和发送用 dB，声像从 −100 到 100。自带效果器、MIDI 效果和乐器的旋钮都用各自的单位。
- 用 `read knobs` 读名称、范围和单位，`add_effect`、`set_effect` 的 `knobs` 和曲线用同一个名字（例如 Drums 的 `Kick Level`），插件用 0 到 1。
- 选项全是数字时，旋钮和自动化都只收文字，如 Octave B 的 `"+1"` 或 Unison 的 `"2"`。`read knobs` 的 `value` 和 `fixed` 是从 0 起的序号，写回时用选项文字。
- 复制时用 `read automation` 或 `returns_to` 的 `value`。有 `exact` 时，用它复制旋钮或声像的精确位置。
- 列表中的选项如果需要较新版本的 Moss，回复会给出 `unknown`，并用 `exact` 给出原始位置。原始位置超出最后一个已知选项时，整次写入会被拒绝。请用较新版本的 Moss 复制。
- 各点之间按控件行程连直线。要让通往下一点的线弯曲，在第三项给出 −1 到 1 的弯曲度，如 `["5", -60, 0.5]`。大于 0 时先快后慢，小于 0 时先慢后快。线弯曲的点在 `read automation` 里带 `bend`。静音在各点直接切换，不接受弯曲度。
- 同一位置的两个值表示跳变。静音从该点起用 4 毫秒渐弱，音量到 −96 dB 就无声。写在 `to` 的点落在它前面 1/16 tick。到 `to` 默认回到原曲线或固定设置，`keep_last:true` 则保持末值，直到后面已有的下一个点。若到 `to` 时的值不同于末值，答复的 `returns_to` 会说明回到什么值，并用 `at` 给出位置。
- 按范围删除保留范围外的曲线，不含 `to`。若只剩这次删除或原来写这一段时补的边界点且值相同，推子或旋钮改用该固定值，释放曲线。
- 删掉一条曲线用 `delete_automation`，只给 `target`，其余曲线继续走。返回剩余点数 `points_on_curve`。`thin_automation` 的 `tolerance` 是全程的百分比（0 到 100）。选项和开关用零容差。
- 乐器轨上的插件参数曲线随片段保存，归乐器所有者。循环的各遍共用曲线。要写入或按范围删除，先关循环，用 `copy_regions` 做出独立的各遍。删除自动化时被锁的点原样保留，`left_out` 列出片段和所有者。

## 同时改几条通道条

| 要改的 | 操作和参数 |
| --- | --- |
| 乐器 | `add_track` 给 `kind:"instrument"` 和 `instrument`，已有轨道用 `add_effect`。自带乐器可选 Synth、Drums、Sampler。Drums 的 `add_notes.drums` 用鼓名。读出的音符第五项也是鼓名 |
| Track Stack | 用 `create_track_stack` 创建堆栈，给 `tracks`、`kind`（`folder` 或 `summing`），还可以给 `name` 和 `colour`（`#RRGGBB`）。`flatten_track_stack` 展平，`convert_folder_stack` 把文件夹堆栈转换为总和堆栈，两个都给主轨道的 `track`。`move_tracks` 的 `stack` 指定放进哪个堆栈，`null` 是最外面一层。复制或删除主轨道时包含所有子轨道。`delete_track` 的 `tracks` 列出所有删除的轨道 |

- `set_strip`、`set_output`、`add_send`、`add_effect`、`delete_track`、`duplicate_track` 选 `track` 或 `tracks` 之一。
- 列表按给出的顺序，不能为空、不能重复。点名的轨道只要有一条不合适，整次请求就不做。原来的单数结果和 `as` 指第一项。复数结果 `tracks`、`sends`、`slots` 给出全部编号。
- 复制的轨道按给出的顺序一起放在最后一条原轨下面。插入效果器按第一条通道条决定初始干湿比。`duplicate_track` 会复制本机装了的插件，新轨道上的插件归你。⌘D 复制轨道设置时会略过别人的插件。
- 删除总线后，原来接到它而留下来的通道条改接所在的总和堆栈或 Stereo Out。`delete_track` 的 `outputs` 按通道条编号列出新去向。`lost_sends` 列出通道条、发送和原去向，`lost_side_chains` 列出通道条、插槽和原侧链来源。`delete_track` 的 `affected` 列出删掉的轨道和上面这些改接或断开的通道条。

```json
{"label":"整理鼓组","actions":[
  {"do":"set_strip","tracks":["Kick","Snare"],"colour":"#3A7BD5","flex":"slicing"},
  {"do":"set_output","tracks":["Kick","Snare"],"to":"Drums"},
  {"do":"add_send","tracks":["Kick","Snare"],"to":"Room","level_db":-12},
  {"do":"add_effect","tracks":["Kick","Snare"],"effect":"EQ"}
]}
```

- `set_strip` 的 `automation` 只开关点名通道条的自动化，双方共用这个设置。`name` 给多条轨道同一个名字，之后用短编号区分。`set_output` 的 `to` 和 `set_strip` 的 `output` 意思相同。
- 点名的每条都设为给出的值。相对调整用 `volume_by_db`、`pan_by` 或 `level_by_db`，各自到限即止，不能同时给对应的绝对值。未点名的联动成员跟着组内最先点名的那条移动相同距离，每条只动一次。
- 直接设为 −96 dB 时整组静音。从静音拉起来时，原来不静音的成员不动。涉及多条时，`volume_db`、`pan`、`mute` 和 `level_db` 按轨道或发送编号给出每条的结果，例如 `"volume_db":{"t1":-10,"t2":-10}`。只涉及一条时，这些字段直接给值。
- 发送按位置联动，和去哪个总线无关。`add_send` 给点名的每条通道条加一个发送，额外联动的只补同一位置的下一个空插槽。
- `set_send` 用 `send` 或 `sends` 指定发送，也可给 `send` 和 `tracks`，改这些轨道同一位置的发送。可改电平、总线、取样位置和旁通。`remove_send` 只给一个 `send`，联动的同一位置的发送一起移除。默认 `take_along:true`，给 `alone:true` 或 `take_along:false` 可以忽略组。
- `moved_with` 列出实际跟着动的其他轨道，自动化接管的电平在 `left_out` 中说明。
- `set_track_inputs`、`monitor_tracks` 和 `arm_tracks` 为录音做准备，只改这台 Mac 的设置，没有共享的历史记录或撤销编号。三者都给 `tracks`。`set_track_inputs` 的 `first` 从 1 起，按轨道顺序连续分配，`stereo:true` 时每轨两个声道。`monitor_tracks` 就是音频轨道上的 I 按钮，让本人听到输入。它和 `arm_tracks` 都要给 `on`。`arm_tracks` 同样可以关闭联动。
- 这三项可以单独发，也可以放在一次请求的最后，排在所有编辑后面。这样一次请求就能建好可以直接录音的轨道：

```json
{"label":"Two microphones","actions":[
  {"do":"add_track","kind":"audio","name":"Left","as":"left"},
  {"do":"add_track","kind":"audio","name":"Right","as":"right"},
  {"do":"set_track_inputs","tracks":["left","right"],"first":1},
  {"do":"monitor_tracks","tracks":["left","right"],"on":true},
  {"do":"arm_tracks","tracks":["left","right"],"on":true}
]}
```

- Moss 在提交编辑前检查轨道名称。如果找不到某条轨道，整次请求都会撤回。改好名称后，重新发送整次请求。
- 最后的三项在应用本机设置时失败，例如麦克风权限被拒绝，前面的编辑仍保留，照样给出 `step`。失败的那项在 `done` 里带 `error`，后面的都跳过。只把没做成的换新编号再发一次。单独发时，失败就是整次请求失败。
- 抢同一输入时，`arm_tracks` 按给出的顺序，每个输入都优先给先点名的轨道。保存输入失败时，输入和启用状态都不变。
- macOS 已拒绝麦克风权限时，`monitor_tracks` 不能打开监听，`arm_tracks` 若会启用实机音频输入也不能启用，包括组和堆栈带上的轨道。结果和 `read strip` 可查实际的输入、监听和录音启用状态，`moved_with` 也说明哪条轨道被取消启用。这几项操作只准备录音。
- `solo_tracks` 总是单独发，只改本机。给 `tracks` 和 `on`，默认跟组联动，`alone:true` 单改。只给 `on:false` 清除全部独奏。`tracks` 和 `moved_with` 分别列出点名和联动中实际改变的轨道及其 `soloed` 状态。

## 冻结轨道

```json
{"label":"冻结乐队","actions":[{"do":"freeze_track","tracks":["Bass","Keys"]}]}
```

- [冻结的轨道](../features/mixing.md#冻结轨道)播放一个文件，里面是它在推子之前的声音，只对这台 Mac 有效。给 `track` 或 `tracks`。给堆栈的主轨道时，冻结里面的轨道。`freeze_track` 单独发，再[查询任务](mcp.md#查询和取消任务)。`result.tracks` 列出冻结了的轨道，`remarks` 说明其他轨道为什么没有冻结。歌曲没有变，所以没有 `step`。
- 改动冻结轨道的片段、音符、插件或插件自动化时，整次请求失败。错误里写明是哪些轨道，`frozen` 列出它们的短编号。先单独发 `unfreeze_track`，再重发这次修改。它马上回答 `tracks`，没有解冻的写在 `remarks` 里。如果是用户冻结的，告诉用户你解冻了，或者改完再冻结。
- `set_strip` 的音量、声像和静音、发送以及它们的自动化照常可用。
- 别人的修改、撤销、新的速度，或者改了它的侧链听的轨道，都可能改变冻结轨道的声音。Moss 不拒绝这样的修改，但这条轨道又由插件播放，`read project` 里是 `"freeze":"changed"`。用 `freeze_track` 重新冻结。

## 混音组

`add_group`、`set_group` 的 `tracks` 给完整成员列表，`settings` 只给要改的开关。`set_strip` 默认 `take_along:true`，`moved_with` 是一起改变的其他通道。给 `alone:true` 或 `take_along:false` 单改。窗口的选中状态和本地组总开关不影响操作。

## 效果器和路由

- `add_effect` 的 `effect` 可给生产企业和格式，如 `"Acme Echo (AU)"`。同名会列出选项。`set_effect` 给 `slot` 或 `slots`。
- `add_effect` 和 `set_effect` 的结果 `knobs` 列出给定的旋钮，以及 EQ 频段换 Type 时一起改的 Q。给了 `preset` 时，还列出和默认值不同的，以及有曲线或正被拧动的。其他旋钮都在默认值。按插槽编号和旋钮名给出设定值 `fixed` 和显示文字 `text`。有自动化或正在拧动时，另给实际值 `heard`。同一旋钮只写一次。
- 自带的乐器和效果器都有[预置](#预置)。`read presets` 的 `good_for` 说明每个适合什么，只有 Synth 没有。`knobs` 在 `preset` 的基础上调整，例如 `{"do":"add_effect","track":"Voice","effect":"Reverb","preset":"Vocal Hall","knobs":{"Decay":"3 s"}}`。预置设定所有旋钮，在 Arpeggiator 里还会换掉画好的音型，所以先载入预置，再拧单个旋钮。侧链、曲线、样本和 Transposer 的 Root 不变。Chord 的逐键和弦也不变，除非预置是 `Per Key`，自带和弦。放在只收发送的总线上时，Dry 保持 0%，Wet 保持 100%。只有自身 Dry 为 0% 的预置才会带来自己的 Wet。在 `knobs` 里给 `Scale` 会关掉预置里的 `More Scales`。
- Compressor、Limiter、Gate、Gain 和 EQ 的预置适合峰值在 −6 dBFS 左右的声音。更轻或更响时，Compressor 和 Gate 的 `Threshold` 跟着移动同样的分贝数，Limiter 的 `Input Gain` 往相反方向移动，EQ 则对每个有 Range 的频段用 `set_threshold_from_sound`。Gain 没有阈值。这些预置需要 `side_chain`：Compressor 的 `Duck to Side Chain`，Gate 的 `Kick Ducks Bass`、`Kick Ducks Pads` 和 `Voice Ducks Music`，EQ 的 `Room for the Kick` 和 `Room for the Voice`。
- 只想让一个词有回声时，在 Delay 里载入 `Vocal Throw`，把 `Input` 设为 0，再用 `write_automation` 在那个词上写 100。Delay 和 Reverb 的 `Freeze` 只保持播放中从 Off 变成 On 那一刻的声音，所以那一刻也要写成曲线。
- `match_loudness` 听 Compressor 五秒钟的音乐，再设好 Makeup Gain 并关掉 Auto Gain，让轨道和不加它时一样响。先调好其他旋钮，从有代表性的地方开始播放，再单独发 `{"do":"match_loudness","slot":"s1"}`。`job` 返回 `makeup_db`。中途停止播放就用已经听到的部分。Compressor 关着、用户正在它上面试听预置，或者 Makeup Gain、Auto Gain 或 Mix 有曲线时拒绝。聆听期间有人转了 Compressor 的其他旋钮、给它们画了曲线、改了侧链、旁通了它、把它移到别的轨道或打开了另一个备选时也拒绝，这时重新发一次。旋钮本来就对时，`step` 是 `null`。
- 移动效果器时，目标要有空位。同轨换序或移除效果器，保留的曲线跟着各自的实例。带参数曲线的插件跨轨移动时，涉及乐器轨就拒绝。`replace_effect` 换到 Compressor、Gate、EQ 或第三方效果时保留侧链，换到没有侧链的自带效果时用 `lost_side_chains` 列出原连接。
- `set_effect` 的 `side_chain` 给轨道或总线编号，给 `null` 断开。`set_strip` 可给 `output:"No Output"`。多输出乐器的第 1 对留在原通道，`add_output_bus`、`remove_output_bus` 选 `pair` 或 `all:true`。要删的总线有子轨道时，先展平，整次请求都不删。
- `add_eq_band` 给 EQ 加一个滤波器，不用先查哪个频段空着，例如 `{"slot":"s1","knobs":{"Type":"Notch","Frequency":"50 Hz","Q":30}}`。旋钮名和 `read knobs` 里的一样，只是不写频段。没写的用平常的值。结果的 `band` 是频段编号，以后用 `set_effect` 和 `Band 3 Gain` 这样的名字修改。Moss 先用没人设过的频段，没有了才用不起作用或关着的。没有空的频段时，先关掉一个没有曲线的。只切一个声道的截频要用频段 3 到 6。
- EQ 的钟形或搁架有 `Range` 时跟着声音动。`set_threshold_from_sound` 替它找 `Threshold`，例如 `{"slot":"s1","band":3}`。先设好 Range，再从这个频段有事可做的地方开始播放。Moss 听歌曲的三秒钟，提前停止播放就用已经听到的，`job` 返回 `threshold_db`：最响的那一刻正好把频段推动整个 Range（按 Amount 缩放），比 Attack 还短的瞬间推动得少一些。频段没有听到声音时，什么也不改。EQ 或频段关着、频段不是钟形或搁架、Threshold 上有曲线、Amount 为 0%，或者用户正在这个 EQ 里试听预置时，Moss 立刻拒绝。如果在听的过程中变成这样，有人改了频段的 `On`、`Type`、`Frequency`、`Q`、`Channels`、`Range`、`Threshold`，或者改了 `Amount` 或侧链，或者你打开了另一个备选，任务会报错，什么也不改。
- MIDI 效果用同一组效果操作，位置从 1 单独计数。例：`{"do":"add_effect","track":"Bass","effect":"Arpeggiator","knobs":{"Rate":"1/8 D","Swing":"60%"}}`。`set_midi_chord` 给 Chord 的 `slot`、输入音名 `key` 和至多六个音名 `notes`。
- `set_midi_pattern` 画 Arpeggiator 的音型，例如 `{"do":"set_midi_pattern","slot":"s2","steps":"x.xxC-LH","velocity":[100,60,80,60]}`。`steps` 里一个字母是一步：`x` 下一个音，`.` 休止，`-` 延音，`C` 全部按键，`L` 最低的键，`H` 最高的键。`velocity`、`length`（步进长度）、`pitch`、`hits` 和 `chance`（步进几率）各给一串整数。给出的每一行都整行替换。`steps` 同时决定音型的长度。`velocity` 和 `pitch` 可以有别的长度，各自循环。带上从 1 数起的 `from` 时，只改给出的那几步。回答里的 `pattern` 是整个音型，没有画过的行不写。
- `apply_midi_effects` 写入指定的 `regions`，并旁通该轨上的 MIDI 效果。静音和发声的片段分开处理。重叠片段的音符各归原片段，跨拆分处的长音仍是一个音，录音时跨过两个片段边界按着的键也是。只指定其中一个片段时，琶音、回声和随机的音会被拒绝，请两个都指定。只有踏板跨过边界时也一样，否则回声到边界为止。琶音器一起处理和弦。

### Drums

- `set_pad` 给一个鼓垫换上另一种声音，连同它的 20 个旋钮：`{"do":"set_pad","slot":"s1","pad":"Snare","kit":"Long Low"}`。`kit` 填出厂预置的名称。`from` 指定取哪个鼓垫的声音，给了 `kit` 就取那套里的，没给就取本插槽的。Studio 里每个鼓垫都和新建的 Drums 一样。其他鼓垫和管整套鼓的旋钮不变。
- `add_notes.drums`、`set_pad.pad`、`set_pad.from` 和 `read knobs` 的 `group` 都用同一套鼓垫名。例如，`hat` 和 `Closed Hi-Hat` 都指 Closed Hat。
- 结果的 `knobs` 列出 Sound 和与默认值不同的旋钮。曲线继续有效，并且盖过新的值，`automated` 列出这个鼓垫上有曲线的旋钮。不再合适的曲线用 `delete_automation` 删除。
- 整套更换时给 `set_effect` 的 `preset`。
- 单个旋钮用 `set_effect`，例如 `{"Snare Sound":"Brush","Kick Sweep":"12 st","Room Decay":"0.8 s"}`。鼓垫的旋钮名以鼓垫名开头，管整套鼓的八个没有前缀。只改 Sound 时，这个鼓垫的其他旋钮不变。
- 要让一套鼓适合一首歌，先载入最接近的一套，再换个别鼓垫，最后只拧几个旋钮。动手前读 `{"kind":"knobs","slot":"s1","group":"Snare"}`，因为 Drums 的全部旋钮有四页。

### Wave Synth

Wave Synth 还没有做完。只有用 `MOSS_WAVE_SYNTH=1` 启动的 Moss 才提供它和下面的操作。“Synth”始终是原来那件乐器。

| 操作 | 作用 |
| --- | --- |
| `modulate` | 让 LFO 1 这样的来源 `source` 推动 Filter Cutoff 这样的目标 `target`。`amount` 是旋钮行程的 −100 到 100 百分比。`both` 就是窗口里的“双向”，表示往旋钮两边动。`via` 写第二个来源，由它把调制量开大。已经分配过的，没写的几项不变。`remove:true` 取消分配 |
| `draw_lfo` | 给 LFO 1 到 4（`lfo`）一个现成的形状 `shape`，或者用 1 到 16 个点 `points` 画一个周期，每个点有 `time`、`level` 和 `curve`。新的点取代原来的点 |
| `move_effect_inside` | 把乐器里七个效果中的一个放到第 1 到 7 位（`position`）。结果列出新的次序 |

- 预置也带来调制和宏的名字，同一个操作里的 `macro_names` 在它之后生效。一个预置设几百个旋钮，所以 `add_effect` 和 `set_effect` 的结果只列出你给的那些。
- 其他旋钮都用 `set_effect`，如 `{"Osc A Table":"Glass","Filter On":"On"}`。它的 `macro_names` 给四个宏命名，如 `{"Macro 1":"Wobble"}`。旋钮和调制在操作里仍叫 Macro 1 到 Macro 4。
- 给调制量写曲线时，`knob` 用调制的名字：`{"slot":"s1","knob":"LFO 1 to Filter Cutoff"}`。

### 预置

用 `read presets` 给出插槽编号或 Reverb 这样的自带设备名称。在 `add_track`、`add_effect`、`replace_effect` 或 `set_effect` 的 `preset` 里给列表中的 `name`，也可以用用户自己存的预置。预置换掉整个声音，同一个操作里的 `knobs` 在它之后生效。用 `set_effect` 时曲线留下，`replace_effect` 建一个没有曲线的新插槽。Sampler 的预置只有旋钮，没有采样，插槽里的区域也不变。名称拼错时，Moss 给出最接近的三个。

| 操作 | 作用 |
| --- | --- |
| `save_preset` | 将 `slot` 的声音以 `name` 存为该设备的预置。名称已经存在时会失败，除非写 `replace:true`。乐器的预置分类别时必须给 `category`。效果器不接受类别，自带预置有类别也一样。可以用 `good_for` 简单说明用途 |
| `edit_preset` | 给出 `preset` 和设备名称 `device`，例如 Reverb。可以换 `name`、改 `starred`，或用 `delete:true` 把用户自己的预置文件移到废纸篓（Windows 上还不行） |

`save_preset` 和 `edit_preset` 要单独发送。预置文件存在本机配置里，撤销不会改动这些文件。用 `replace:true` 取代文件或移到废纸篓前，先问用户。自带预置可以加星标，也可以换个名称存成自己的预置。

### 别人的插件

- 读、检查和测量都分清两种情况。声音还在路上时写“on its way”，过几秒再读。不会来的写“missing here”，例如总线和 Stereo Out 上别人的插件。所有者没有连线时写明声音要等谁。
- 改不了别人的插件和它弹的音符时，`owner` 是所有者，原因里写能做什么：调推子、写通道条的自动化、加自己的效果器、请所有者改，或者用 `copy_regions` 把片段复制到自己的乐器轨道，改那一份。
- `move_regions` 和 `copy_regions` 之后仍由别人的乐器弹时，`played_by` 列出乐器和所有者。
- 本机装了这个插件，可以用 `take_over` 接手，和窗口里的“接手”一样，单独发。必须在一起的几个插件一起换所有者，所有者从此不能改，先和所有者说好。历史记录里是一步，可以撤销。

### 插件的参数和撤销

- `set_parameter` 单独发。用 `parameter` 和 `value` 改一个，或用 `parameters` 一次改同一插件的最多 32 个，例如 `{"slot":"s3","parameters":{"Cutoff":0.7,"Resonance":0.2}}`，键是名字或编号，值从 0 到 1。
- 参数检查有一个不通过就一个都不改。它们挨个发给插件，在历史记录里各占一行，步骤号相同，一次撤销。名字拼错时列出最接近的三个。插件把所有旋钮存成一整份设置，不能把其中一个旋钮单独撤销。因此同一插槽一次只接受一个请求。
- 有人刚拧过旋钮时，先立即把那份设置写进本人的历史记录。前一份还在保存时，`ActionRunner::perform` 返回 `NotYet`，等下一次 tick 后重试原请求。窗口关闭也要保存，不能把前一个人的改动算给下一个人。
- 接受请求时返回 `pending_step`。每次实际改动分开保存，但 `read history` 对同一步只显示最后一行。发值时就排好这次的状态快照，回信晚也不按收到时的计数器猜作者。用 `read history` 的 `parameter_steps` 查同一人、同名智能体的请求，重新打开项目后只能查到已写进历史记录的步骤，按新到旧分页。
- 找到对应的 `pending_step`，等 `finished:true` 后看 `step`。成功时两者相同。插件拒绝、退出或没有写入单独的设置时，`step` 为 `null`，有原因提示。别人接管插件时还没轮到的旋钮也一样。
- 如果在插件真正取快照前又有人拧了旋钮，两次读到同一份合并的设置，Moss 把它留给本人，不能让智能体撤销。此时也返回 `step:null`，先检查历史记录和旋钮再决定是否重试。后面又改过同一插槽时，要先撤销后面的修改。智能体不能替人撤销。

## Sampler

- `add_zone` 给 `slot`，再给 `region` 或从 `zones`、`details` 读出的 `recording`（整份源录音），或单独发带 `path` 的文件导入任务。即使已有其他区域，`add_zone` 仍覆盖 C-2 到 G8（MIDI 0–127）。根音为 C3（60），导入的文件用听到的音高。`set_zone` 给 `zone` 和要改的字段，时间以秒计，`loop_seconds:null` 取消循环。`loop_in_release` 让循环在松键后继续，`back_and_forth` 让循环来回播放，这时没有渐变。`crossfade_seconds` 需要文件在循环以外有这么长。播放头处听到的是“切片”模式时，移动共享边缘也会修剪相邻采样区域。
- `add_round_robin` 给一个 `zone` 再加一份轮流播放的录音，来源给 `region`、`recording` 或 `path`。音分、增益和声像先和这个区域相同。`read zones` 里它排在这个区域后面，带 `round_robin_of`。用 `set_zone` 改它的修剪、循环、音分、增益和声像。根音、键位、力度、专用组和切片属于第一份录音，对它用 `remove_zone` 会一起移除，并列在 `round_robins` 里。
- 给 `path` 时，单独发 `add_zone` 或 `add_round_robin`，用 `job` 查询。文件不存在时，任务会报出路径，不添加采样。
- `find_loop` 听一个 `zone`，在平稳的部分设好循环和渐变。设好循环时会关闭来回播放。`map_by_pitch` 听一个 `slot` 的采样，设好根音和音分，键位分界放在正中间。轮流播放的录音用音分和它的区域对准音高。文件缺失或无法读取的采样保留原来的键位，和它轮流播放的录音也一样，`result.left_out` 逐个列出 `zone` 和原因 `reason`。没有稳定音高的采样也保留键位，但不列在里面。两个都单独发，用 `job` 查询。找不到时说明原因，不做任何更改。
- `slice_zone` 给 `zone` 和切法。用 `by:"equal"` 加 `count`，`by:"transients"` 加 `sensitivity`（0–100），`by:"beats"` 加 `division` 和可选的 `tempo`，或 `by:"frames"` 加 `frames` 列表。帧数从文件开头算，采样率 48 kHz。省略 `first` 时，Moss 从 C1 起找能放下所有切片的最低空闲位置。找不到就不做任何更改。若要共用琴键，请指定 `first`，否则请重新分配其他采样的琴键或移除其他采样。`mapping` 选 `chromatic`、`white` 或 `black`。返回每片的 ID、琴键和起止帧。键位与别的采样重叠时会有 `shares_keys_with_other_samples`。范围改变的区域会失去循环。
- 单独改一处用 `set_zone`，给 `key`、`insert_frame`、`border_frame` 或 `join_left:true`。移动或删除切口时指定右边的切片。键已占用时两片交换。
- `map_zones` 按当前根音从低到高，从 `first` 起逐键分配。`slice_region` 给未静音的音频片段 `region`，默认按起音切片并写出对应的 MIDI 音符。循环最后一遍只播一部分时，在结束处也切一刀。

## Flex Pitch

- `set_strip` 给 `flex:"pitch"`。各项操作都能加 `take` 改指定的分段。合成正在播放时要给分段号，所有用到这个分段的片段都听到修改，列在 `linked_regions`。
- `correct_pitch` 给 `region`、`scale:"A minor"`（省略就用歌曲在那里的调号）和百分数 `strength`。`set_pitch` 给 `numbers`，可改 `pitch` 或 `shift_cents`、`drift_in`、`drift_out`、`vibrato`、`gain_db`、`formant`。
- `move_pitch_notes` 给 `by` 或单音的 `at`、`length`。编号从 1 起。往前移小节与 `move_regions` 一样算。移动前先露出被裁掉的音符边缘。
- 拆分、接合后重读序号。要撤掉拆分，`reset_pitch` 选中两半。拆分还在时返回 `split_kept:true`。`notes_from_audio` 可给已有乐器轨 `track`，省略则新建。
- `correct_pitch` 不给 `scale` 时，每个音按它中间那一刻的调号来修，答复里 `scale` 写用了哪些调，`scale_from` 写 `key of the song`。片段移过调的，按听到的音高算。没定过调就拒绝，请给 `scale`。

## 速度、拍号和段落

`set_signature` 在小节中间变拍时返回 `shortened_bar`（`bar` 和 `length`）和 `later_bars_renumbered:true`。

| 操作 | 用法 |
| --- | --- |
| `edit_change` | `kind` 给 `tempo`、`signature` 或 `key`，`at` 指定已有变化。给 `to` 移动，或用 `delete:true` 删除。拍号的 `to` 按移好以后的小节数，和窗口里拖动一样。开头只能改值 |
| `set_tempo` | 在渐变里插入速度点时，省略 `bend` 就接着渐变。结果给出位置、速度和弯曲程度 |

`remove_sections` 按编号去重，同一段只删一次。`write_tempo` 的渐变从起点起每隔一个十六分音符变一次速度。长度不超过一个十六分音符时，直接在终点变速。

## 调号、和弦和颜色

- `set_key` 给位置 `at` 和调号 `key`，如 `"Am"`、`"Bb major"`，到下一个调号为止。答复写明到哪里，如 `{"at":"1","key":"Am","to":"9"}`。
- 调号不改变录音和音符。`"remove"` 删掉这次变化，歌曲开头的只能换，或者撤销定它的那一步。给 `transpose_chords:true` 时，这一段里开始的和弦从原来的调移到新调，答复里的 `chords_transposed` 是移了几个。
- 原来没定过调就不知道从哪里移，会拒绝。移动或删除调号也可以用 `edit_change`，`kind` 写 `key`。
- 没人定过调的歌不当作 C 大调，`look` 里没有 `keys`。窗口和 Logic 一样显示 C，直到有人选了调。

`write_chords` 换掉从 `from` 到 `to` 之前的和弦。每行写位置、和弦符号，还可以写长度。不写长度就到下一行，最后一个到 `to`，省略 `to` 就到小节末。`N.C.` 留空。

```json
{"do":"write_chords","from":"1","to":"5","chords":[["1","Am7"],["2","D7/F#"],["3","Gmaj7"],["4.3","N.C."]]}
```

- 单个和弦用 `add_chord`，`set_chord` 给短编号 `chord`，可以一起改 `symbol`、`at` 和 `length`。`copy_chords` 把 `from` 到 `to` 之前的和弦和空白一起复制到 `at`，`times` 是份数。
- `delete_chords` 给编号列表 `chords`，或给 `from` 和 `to`，只剪掉范围里的部分。
- `set_section` 和 `set_marker` 的 `colour` 可写 `#RRGGBB` 或轨道菜单里的 Red、Orange、Yellow、Green、Blue、Purple、Pink，用 `default` 恢复默认颜色。

## 量化、摇摆和对齐

| 操作 | 用法 |
| --- | --- |
| `flex_marker` | 给录音 `region` 和 `read flex` 里的起音号 `hit` 或源文件帧号 `frame`。用 `to` 移到歌曲位置，或用带正负号的长度 `by` 挪动，都省略就固定在原处。`delete:true` 删除标记。`held` 列出固定的相邻起音，`moved_with` 列出量化锁定的其他片段，它们用同样的标记。已打开的 Flex 模式不变 |

- 下面五项都接受 `choose`。给了它就只改起音在 `from` 起、`to` 之前的音，控制器不动。录音的编号按 `read flex` 的 `hit`，没选的起音固定在原位。一起锁定的麦克风各有各的起音，没在那一轨选中的也固定，相差不到 20 毫秒的算同一下。
- 如 `{"do":"quantize","regions":"r1","grid":"1/16","strength":80,"choose":{"except":[3,7,12]}}` 保留第 3、7、12 下，其余靠近格线 80%。`pitch` 和 `velocity` 只能筛 MIDI 音符。
- 音符和录音里的起音用同一套办法：先得到一串“起音”，算出每一个该去哪里，再一起挪。音符改开头，录音放 Flex 标记，音高不变。起音没动就不写标记，也不打开 Flex 或跟随速度。`flex_enabled` 列出新打开 Flex 的轨道，`follow_tempo_enabled` 列出新打开跟随速度的片段。
- 量化锁定的多支话筒中，用着 Flex Pitch 的保持校音，其他话筒也跟着用 Flex Pitch。都没用 Flex Pitch 时用“切片”，从别的模式换过来的轨道列在 `switched_to_slicing`。
- 移动 Flex Pitch 音符时只固定音尾的标记列在 `read flex` 的 `items`，不列在 `hits`，不占起音号，也不量化。音尾和下一个起音重合时只算一个起音。`hits_moved` 包括标记之间随之移动的起音。
- 轨道上有倒转的片段时跳过，避免改变播放方向。文件没到、损坏或在这个系统上还不能读取时也跳过，点名时立即报错。只有加载或分析中才等待。量化锁定的同一遍录音中，任一话筒的文件缺失，整组都不动。用 `"1 beat"` 作格子时跟着拍号变。
- 音符和控制器不能挪进静音的部分或越出可播放的边缘。移不动的计入 `could_not_move`，移动的控制器数记在 `controllers_moved`。

| 操作 | 做什么 |
| --- | --- |
| `quantize` | 和窗口共用格点和强度计算。`swing` 选每两格中第二格的位置（1–99%），`strength` 决定靠多少（0–100%），`range` 用显示 tick。加 `min_ms:15` 只动离格线至少 15 毫秒的音，按沿途速度算，到摇摆后的格线量距离，再应用强度。量化锁定时 `moved_with` 列出联动的录音片段 |
| `swing` | 不对齐，只把时间本身弯一下：每两格的中点从 50% 挪到指定的百分比。原来松一点紧一点的感觉还在 |
| `align` | 向另一条轨道的起音靠拢，比如贝斯跟着底鼓。参考片段即使在选区内也不动。其他片段与它共享音符时先用 `make_independent` 分开。没有对应的起音在两处匹配之间按比例移动。两头按原来的片段边缘算 |
| `apply_groove` | 读出一条轨道的律动（每一格早多少、晚多少、多重），再套到别的轨道上。和 `quantize` 一样，先把每个起音移到最近的一格，格子要细到能分开最密的音符。多小节的律动按小节分格，拍号变化时也不混在一起 |
| `humanize` | 给位置或力度加一点随机。`timing_ms` 和 `velocity` 至少一个要大于零。种子相同，结果相同。音符移到片段边缘就停，末尾必要时缩短，片段不会变长。原来就超出边缘的音长度不变 |

- **“整首歌变成 swing”**：用 `swing`，`regions` 给 `"all"`，`grid` 给成对摇摆的音符（`"1/8"` 或 `"1/16"`），`amount` 给百分比（25 到 75）。音符、踏板、弯音和录音里的起音一起弯，不对齐格子，录音的音高不变。一次请求在历史记录里是一行。以后要改强度，用同样的 `regions` 和 `grid`，把现在的百分比写在 `now`，新的写在 `amount`。
- **“鼓和贝斯没对齐”**：用 `align`，`regions` 给贝斯，`to` 给鼓，`strength` 由人说。离鼓的起音不超过 `within`（默认 `"1/32"`）的直接靠过去，夹在中间的按比例移动。
- 同一个声源在好几处出现时（替身、循环），只改一次。五项操作的结果用 `shared_or_looped` 列出与别的选中片段共用内容的片段，以及循环的片段，循环的录音也算。改动会在它们的每一处都听到。没选中的替身列在 `linked_regions`。
- 格点按点名或选中的片段算，钢琴卷帘按打开的片段算。选了多个位置时，同一音符按选中范围里最早的起音位置算。控制器和同一遍录音的起音也只动一次。
- 交叠的量化锁定组连成一组，沿着共用的麦克风一直找到最后一支，都跟第一条参考轨。用来对齐或提取律动的参考片段按每遍实际播放的时间取起音。音符从修剪后的左边缘响起也算，跨过拆分处接着响的不算。
- 合成作 `align` 或 `apply_groove` 的参考时，按每一截实际选中的分段取起音。这五项操作和 `flex_marker` 不能移动录音的合成本身，先选单独一个分段或用 `flatten_takes` 展平。量化锁定的组共用第一条录音的起音，没点名的麦克风也一起动，结果的 `moved_with` 列出它们。`reset_flex` 和移动 Flex Pitch 音符也这样联动。
- 锁定的轨道上同时发声、相差不到 50 毫秒的片段算同一遍，按文件的帧共用一份标记，所以麦克风之间的时间差保持不变。文件长短、修剪、拆分不同也一起动，循环的每一圈都算。一起录的被挪开 50 毫秒以上，或伸展、速度不同、两个循环错开，没法一起动时，整遍都不改，点名的报错并写出差多少，批量的列在 `left_out`。
- 先把它们改成一致，或关掉这个组的 `quantize_locked`。`set_strip` 的 `flex` 也对锁定的轨道一起设置。`flex_marker` 移动一下时，只起固定作用的相邻标记若在 20 毫秒以内就让开。

## 文件与测量

- 先看[后台任务](actions.md#后台任务)。切片或要静音、删除原片段的原位并轨，完成前会再核对声音来源。片段、速度、用到的效果器、侧链、送入的信号或录进文件的音量、声像和自动化有变，整次不做，请重新提交。
- 新 Sampler 轨用独立的通道条。效果已录进采样。原轨的音量、声像、静音、输出、发送和效果器都不复制，见 `remarks`。
- `export`（包括分轨导出）、`bounce_in_place` 和 `slice_region` 先检查成品里听得到的声音。还在下载、缺失、损坏或在这个系统上还不能读取时，报出一个文件名，不止一份时再给出总数，整批都不写。用 `read check` 看是哪些文件。`bounce_in_place` 在 Linux 和 Windows 上还不能用，请改用 `export`。
- 别人的插件或音符刚改过、这里还没有新的声音时也不写，说明谁的声音在路上，或者谁不在线。静音的、被别的片段盖住的不算，导出混音时进不了 Stereo Out 的轨道也不算。确定要略过这些声音时，在动作里加 `"without_missing":true`：有旧声音的用旧的，写进 `remarks`，这时 `original:"delete"` 只静音原片段，不删。即使加了这个选项，`slice_region` 开始渲染时也必须能读到片段用到的每一份录音。
- 窗口里的并轨照旧，允许缺声音并在完成后提醒，只是新声音在路上时先拒绝一次。测轨道和混音时看 `remarks`，单测录音片段时看 `error`。还在下载的会报进度，等传完再测。缺失的要请有文件的人上线或找回原件。
- `export` 的 `tracks` 给了几轨时，各文件跟混音一样长，给了 `from` 和 `to` 也算上尾音。混音结束后还响着的轨道（如静音的）更长。只给一轨时以它自己的尾音为止。
- 要把它们加回混音，选直接进 Stereo Out 的通道条，包括混响、延迟的返回，别再加送进总线的原轨。Stereo Out 自己的处理不在分轨里。点名静音的轨道会单独导出，`remarks` 说明它没进混音。因没插乐器而听不到的轨道另列一行，写明轨道名。
- `export` 写 48 kHz、32 位浮点的 WAV，音量与歌曲一致。可选 `bits`（16 或 24）、`sample_rate`（44100），或 `file:"m4a"`（AAC，256 kbit/s，不给 `bits`，只有 Mac 能写）。`normalize:"on"` 把真峰值调到 0 dBTP，M4A 是 -1。`"overload_protection"` 只调低超过它的。结果里的 `levels` 按 `files` 的顺序给出每个文件的 `loudness_lufs` 和 `true_peak_dbtp`，静音为 `null`。数值与 `measure` 相同，但混音和 `tracks` 的文件包含尾音，`measure` 不算；范围之前的余音，文件算 30 秒，`measure` 算 10 秒。所以有声音还在响时，两者可能不同。
- `export` 写整首歌，或 `from` 到 `to` 之间的一段。也可以不给它们，改用 `range`，选项与**文件 → 并轨 → 项目或部分…**里的相同：`"song"` 是整首歌，`"cycle"` 是循环范围，循环关着也能用，`"selected"` 是用户所选片段从最早的开头到最晚的结尾这段时间，文件仍是这段时间的完整混音。`regions:"selected"` 是另一回事，给每个所选片段各写一个文件。
- 给了 `tracks` 或 `regions` 时，`name` 决定 `export` 每个文件的名称，例如 `"{number} {name} Night Drive"`。`{name}` 是轨道或片段的名称，`{number}` 是轨道旁边显示的编号，至少两位。没有显示在那里的总线接着往后编。默认是 `{name}`。两个文件重名时，第二个加上 2。结果里的 `files` 有路径。混音总是叫 `Mix`。
- `export` 加上 `"include_tempo":true` 时，WAV 文件写入速度、四分音符的数量和拍号，放在 `acid` 块里，有些循环软件会读。带尾音或长度不是整拍的文件，标成不重复的。文件中的速度有变化时不写，`remarks` 会说明。M4A 没有地方放。
- 导出写入项目内新的 `Export N` 目录。取消后若目录为空就删掉。点名的轨道没有可导出的片段，或点名的片段在范围外，整次不做。成批选片段时，范围外的列在 `left_out`。
- 原位并轨要静音或删除原片段时，总线有组外输入请改用导出。子轨道有组外发送时请分别并轨，或用 `original:"leave"` 保留原声，新片段静音。原轨有打开的推子前发送时，用 `files:"track"` 每轨一个文件，不要给 `include_volume_pan`，推子和声像留在通道条上。也可以先旁通这个发送。

### 测量和正常化

- 可测混音或轨道。`Stereo Out` 就是混音，算上本机独奏。测一条轨道时忽略独奏，包含声像，不含发送返回。测量或导出混音时，`remarks` 提醒本机开着独奏。单测轨道时，若静音、堆栈或总线静音或断开输出使它不进混音，会说明原因。
- 导出、并轨和测量轨道或混音时，先播放范围前的内容，让还没停的声音接进来。导出和并轨算上之前 30 秒的尾音，测量算 10 秒。如果 Reverb 或 Delay 在这段时间里保持着声音，也算上保持之前这么长时间内的尾音。它保持的声音来自更早的一次保持时，再往前算。按住或踏板延长的音从起音开始。最多回退 60 秒，截掉起音时在 `remarks` 里说明。
- 预播不计入测量或成品。只处理拆分后的右半时，带上跨过拆分处的音，不带左半其他音的尾音。`bounce_in_place` 的 `remarks` 会指出失去侧链信号的轨道和插槽。长音跨过拆分处时，两半一起用 `files:"one"` 并轨，避免余音重叠。
- 测量文件夹堆栈时把里面的通道条合成一个声音，算上静音和自动化。测量在后台进行，渲染出的声音只留在内存里，不写文件，也不显示导出通知。结果里的 `remarks` 按轨道或行号合并同一条提示，说明静音、缺少乐器、缺失或过期的声音（包括音符用到但还没收到的采样）和没有运行的效果器。
- 给出峰值、RMS 和六段频谱（分界 60、120、500、2000、8000 Hz），单位 dBFS，静音用 `null`。`true_peak_dbtp` 是采样点之间的真峰值，按 ITU-R BS.1770 附录 2 用四倍过采样计算，单位 dBTP，`tracks` 和 `each` 的表里没有这一列。
- `loudness_lufs` 是综合响度，用与片段测量相同的表。太短（不足 400 毫秒）或低于门限时是 `null`。
- `tracks` 按列表顺序一次测多轨。`each` 可给长度（如 `"1 bar"`、`"1 beat"`）或 `"section"`，只测范围内的部分。给 `"hit"` 时选一个录音片段或一条音频轨。从每个起音测到下一个，最长 250 毫秒。给了 `tracks` 或 `each` 就返回 `columns` 和 `rows`，每行依次是 `track`、`from`、`to`、`peak_dbfs`、`rms_dbfs`、`loudness_lufs`、`bands_dbfs`。
- 每行的六段按表头 `band_edges_hz` 从低到高排列。起音另有从歌曲开头算起的秒数 `seconds` 和强度 `strength`。同一轨的响度滤波不中断。一次最多 500 行，超过时按轨道或时间分开测。
- `normalize_regions` 选 `true_peak_dbtp` 或 `loudness_lufs`，`group` 可用 `all`、`per_track`、`individually`。它替换片段原有的增益，默认的 `all` 给各片段相同增益。结果的 `gain_db` 按片段编号给出处理后的增益，另列受限的和跳过的片段。跳过的保留原增益。

### 模板

- `save_template` 把项目现在的样子存成[模板](../guide/key-commands.md#模板)。只给 `name`，不能给路径。项目不变。保存成功后，`result.template` 给出模板名。有插件没有交出最后的设置时，`remarks` 会写明是哪些。已有哪些模板，用 `{"kind":"templates"}` 读。
- 已有同名模板时会拒绝。先问过用户，再给 `"replace":true`。替换不能撤销。
- 轮到写入前，如果同一个 Moss 实例已接受这个模板的较新保存请求，较早的任务会以 `error` 结束。
- 录音时、别人的文件还在路上时，或这个模板正作为项目打开时，也会拒绝。
- 智能体只在打开的项目里工作，不能从模板开始新项目，要由人在**文件 → 从模板新建**里选。

### 导入

- `import_audio` 和 `import_midi` 给 `path` 和歌曲位置 `at`，音频还可给已有的 `track`。若导入期间该轨被删，`remarks` 说明录音现在在哪条新轨。
- 音频也可用 `paths` 代替 `path`，给 1 到 64 个文件，不给 `track`。按顺序各建一轨，同时起始。一次任务，一步撤销，有一个失败就全部不导入。`tracks` 和 `regions` 按文件顺序返回。
- 导入 MIDI 在 `remarks` 列出略过的内容，始终在最外层末尾新建轨道，窗口里选了哪条都一样。
- `do` 检查路径是不是绝对路径，有没有隐藏的部分。用 `job` 查询文件错误。文件不存在时，任务会报出路径，不做任何更改。
- 只用人提供的绝对路径，文件只读，拒绝目录，原路径和解析链接后的路径里都不能有点开头的文件名或目录名。注意导入文件也会共享。
