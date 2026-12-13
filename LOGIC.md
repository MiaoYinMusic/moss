# 以 Logic Pro 为准

状态：设计稿，2026-12-13。标 **已有** 的在 app 里能用，其余还没做。

## 1. 准则

1. **会用 Logic 的人不看说明就会用 Moss。** 快捷键、鼠标操作、窗口布局和用词都以 Logic Pro 13 的默认设置为准，键位用美式（U.S.）那一套。
2. **只在一处不同：两个人一起用的时候。** Logic 在 Mac 上没有共同编辑，这部分由 [COLLABORATION.md](COLLABORATION.md) 决定。所有不同的地方列在第 5 节，没列出的不同就是错误。
3. **没做到的键空着。** 一个键在 Logic 里有意思，Moss 就不拿它做别的。
4. **学用法，不抄东西。** 不用 Apple 的名称、图标、图片、声音和说明书文字，也不拆解 Logic 的程序。依据只有 Apple 公开的[用户手册](https://support.apple.com/guide/logicpro/welcome/mac)和它的默认键位表。

## 2. 快捷键

写法：⌃ Control，⌥ Option，⇧ Shift，⌘ Command。英文是 Apple 键位表里的名字，用来核对。

### 已有

| 键 | 作用 | Apple 的名字 |
| --- | --- | --- |
| 空格 | 播放或停止 | Play or Stop |
| 回车 | 跳到开头 | Go to Beginning |
| C | 开关循环 | Toggle Cycle Mode |
| ⌘→ / ⌘← | 横向放大 / 缩小 | Zoom Horizontal In / Out |
| ⌘Z / ⇧⌘Z | 撤销 / 重做 | Undo / Redo |
| ⌫ | 删除 | Delete |

鼠标：拖动片段，点标尺移动播放头，按住 ⇧ 点空白处也移动播放头，单独点空白处只取消选择，⌃⌥ 加滚动或捏合来缩放。

### M4 走带和窗口

| 键 | 作用 | Apple 的名字 |
| --- | --- | --- |
| , / . | 后退 / 前进一小节 | Rewind / Forward |
| / | 跳到指定位置 | Go to Position |
| ⇧空格 | 从选中的地方播放 | Play from Selection |
| ⌥回车 | 跳到最后一个片段的结尾 | Go to End of Last Region |
| U / ⌘U | 按选中的片段设循环，U 取整到小节 | Set Rounded Locators… / Set Locators… |
| K | 节拍器 | Toggle Metronome Click |
| ⌘G | 吸附 | Toggle Snap to Grid |
| ` | 跟随播放头 | Catch Playhead Position |
| Z | 缩放到选中的内容 | Toggle Zoom to Fit Selection or All Contents |
| ⌘↓ / ⌘↑ | 纵向放大 / 缩小 | Zoom Vertical In / Out |
| G | 全局轨道 | Show/Hide Global Tracks |
| B | 浏览器 | Show/Hide Browser |

### M5 工程和 MIDI

| 键 | 作用 | Apple 的名字 |
| --- | --- | --- |
| I | 检查器 | Show Inspector |
| ⌘O / ⌘S | 打开 / 存储 | Open / Save |
| ⌃⌥⌘Z | 撤销历史 | Undo History |
| ⌥⌘N | 新轨道 | New Tracks |
| ⌥⌘A / ⌥⌘S | 新音频轨道 / 新软件乐器轨道 | New Audio Track / New Software Instrument Track |
| ⌘D | 用同样的设置新建轨道 | New Track with Duplicate Settings |
| ⌘⌫ | 删除轨道 | Delete Track |
| M / S | 轨道静音 / 独奏 | Toggle Channel Strip Mute / Solo |
| ⌃M / ⌃L | 片段静音 / 循环 | Mute… On/Off / Loop… On/Off |
| ⌘R | 重复片段 | Repeat Regions/Cells/Events |
| ⌘A, ⌘C, ⌘X, ⌘V | 全选、拷贝、剪切、粘贴 | Select All, Copy, Cut, Paste |
| ⌘T / ⌘J | 在播放头处拆分 / 接合 | Split… at Playhead Position / Join Regions/Notes |
| ⌃A | 替身变成独立的一份 | Convert Alias to a Region Copy |
| ; | 移到播放头 | Move Region/Event to Playhead Position |
| ⌥← / ⌥→ | 微移 | Nudge… Position Left / Right |
| ⌥↑ / ⌥↓ | 移调一个半音 | Transpose… +1 / -1 Semitone |
| Q | 量化 | Quantize Selected Regions/Cells/Events |
| P / E / X | 钢琴卷帘 / 编辑器 / 混音器 | Show/Hide Piano Roll / Editor / Mixer |
| T | 工具菜单 | Show Tool Menu |
| V | 所有插件窗口 | Show/Hide All Plug-in Windows |
| ⌃⌘P | 搜索并添加插件 | Search and Add Plug-in |
| ⌘K | 用电脑键盘弹奏 | Show/Hide Play Surface |

鼠标：⇧ 点选多个，从空白处拖是框选，拖片段的下角是修剪，⌥ 拖移是拷贝，⌥⇧ 拖移是做替身。

### M6 录音

| 键 | 作用 | Apple 的名字 |
| --- | --- | --- |
| R | 录音 | Record |
| ⇧R | 没按录音，也把刚才弹的留下来 | Flashback Capture as Recording |
| ⌘. | 不要这次录音，回到刚才的位置 | Discard Recording… |
| ⇧K | 预备拍 | Toggle Count-in |
| ⌃R | 录音启用 | Toggle Track Record Enable |
| ⇧⌘I | 导入音频文件 | Import Audio File |
| ⌥F | 展开或收起分段文件夹 | Un/disclose Take Folder |
| ⇧⌘↑ / ⇧⌘↓ | 上一个 / 下一个分段 | Select Previous / Next Take or Comp |
| ⌥Q | 快速扫动合成 | Toggle Take Folder Quick Swipe Comping Mode |

鼠标：⌃⇧ 拖片段的边是渐强、渐弱和交叉渐变。

### M7 渲染

| 键 | 作用 | Apple 的名字 |
| --- | --- | --- |
| ⌘B | 并轨整首歌 | Bounce |
| ⌃B | 原位并轨 | Bounce Regions/Cells in Place |
| ⌃F | 跟随速度，Logic 叫 Flex | Flex On/Off |
| ⌘E / ⇧⌘E | 导出选中的轨道 / 所有轨道 | Export Track as Audio File / Export All Tracks as Audio Files |

鼠标：⌥ 拖片段的边是拉伸。

**先空着：** A 自动化，F Flex 视图，⌃I 输入监听，⌃⌥⌘P 自动穿插录音，D 列表编辑器，O 项目文件，Y 智能控制，N 乐谱，W 音频文件编辑器，L 实时循环，数字键。

**输入法：** 中文键盘打出的是“，。；·”，它们和“, . ; `”当成同一个键。在文字框里打字时，所有单字母的键都不起作用；搜索框已经这样。

## 3. 窗口

```text
┌──────────────────────────────────────────────────────────────┐
│ 浏览器 检查器 混音器 │ ■ ▶ ● 循环 │  LCD  │ 预备拍 节拍器 │ 音量 │  控制条
├──────────┬───────────────────────────────────────┬───────────┤
│          │ 编辑  功能  显示        吸附  缩放     │           │
│ 检查器   │ 标尺：上半部循环，下半部播放头         │ 历史      │
│          ├──────────┬────────────────────────────┤ 成员      │
│ 片段     │ 轨道头   │ 片段                       │ 项目文件  │
│ 轨道     │ M S R    │                            │           │
│ 通道条   ├──────────┴────────────────────────────┤           │
│          │ 钢琴卷帘、音频编辑器或混音器           │           │
└──────────┴───────────────────────────────────────┴───────────┘
```

- **插件放在轨道的通道条里**，不再是整个工程共用一个乐器和一个效果器。从上到下：MIDI 效果、乐器、音频效果、输出、声像、音量。永远多留一个空槽。
- **插件槽有三块**：左边开关，中间打开窗口，右边换插件或者清空。插件崩溃时，槽变红，右边的菜单里有“重新启动”。
- **现在左边的插件列表**拆成三处：槽的菜单、⌃⌘P 的搜索、浏览器。扫描放进插件管理器。
- **菜单栏**和 Logic 一样分成 File、Edit、Track、Record、Mix、Functions、View、Window，每条命令旁边写着它的键。找不到键的人会去那里找。
- **键盘焦点**：编辑键只对有蓝框的那个区域起作用，Tab 切换区域。播放、录音、循环和打开面板的键在哪里都有效。
- **插件窗口在另一个进程里**，插件没有用掉的键要由它转给 Moss，M5 至少包括空格、回车、V 和 ⌘S。现在只转 ⌘Q。
- **锁看槽，不看轨道**：别人的 VST3 槽变灰，带一把锁。扩展的槽、空槽、音量、声像和静音照常能用，所以可以在别人的插件后面加自己的效果器。
- **右边的面板**放 Logic 没有的东西：历史、成员、上传状态。
- **界面先做英文**，用 Logic 的英文词；中文界面用下一节的词。

## 4. 用词

| 用 | 不用 |
| --- | --- |
| 轨道、片段、通道条 | 音轨、clip、插件机架 |
| 循环 | loop（那是片段的循环） |
| 拆分、修剪、接合 | 切开、裁剪、合并 |
| 并轨、原位并轨 | 导出整首歌、渲染 |
| 分段、分段文件夹、合成 | take、comp |
| 替身 | 引用、联动副本 |
| 渐强、渐弱、交叉渐变 | 淡入、淡出、crossfade |
| 预备拍、节拍器、吸附、等份 | 倒数、click、网格 |

## 5. 故意和 Logic 不同

| Moss | Logic | 为什么 |
| --- | --- | --- |
| 编辑完，MIDI 自动变成音频文件 | 乐器一直实时运行 | 别人没有这个插件，只能听文件 |
| 改 MIDI 后片段上有“新版本”标记 | 没有版本 | 别人要知道声音变了，还能换回去 |
| ⌘Z 只撤销自己的操作，别人改过就不撤销 | 撤销最近一步 | 不能悄悄撤掉别人的工作 |
| 别人的 MIDI 和插件只能看，不能改 | 没有“别人” | 只有拥有者的电脑能重新生成声音 |
| 别人来挪 MIDI 片段，乐器不变 | 声音总是由轨道决定 | 挪过去的人不一定有那个插件 |
| 拆分不改音符，也不提问，跨过刀口的音在右边接着响 | 问保持、缩短还是拆分 | 两段是同一个声源的窗口，共用音符 |
| 效果器和跟随速度的 LFO 在每个声源开头重新开始 | 整条轨道连续经过效果器 | 一个声源一个文件，挪动时不用重新渲染 |
| MIDI 剪在中间，第一版在刀口做短淡出 | 放完尾音 | 同上，以后补 |
| 第一版整首歌一个 BPM，一次录一条音频轨道 | 没有限制 | 先做小 |
| 第一版没有软件监听，用声卡的直接监听 | 有 | 输入和输出要共用一个回调，另外做 |
| 每次修改都立刻存盘，⌘S 是在历史里做标记 | ⌘S 才存盘 | 共享的工程没有“没存”的状态 |
| 第一版没有总线、发送和总输出上的效果器 | 都有 | 第三方插件混着两个人的声音时，没有人能重新渲染。以后用自带效果器补上 |
| 插件是 VST3，崩溃后能单独重启 | Audio Unit | Moss 从一开始就是 VST3 |

**不打算做：** 杜比全景声、音色库、虚拟乐手、分轨拆分、AI 助理、Logic Remote。

## 6. 要在 Logic 里亲手试的

手册里没有写清楚，我也没有启动你的 Logic。做到那一步时，请你试一下告诉我：

1. 音频轨道上两个片段重叠，靠右的那个先结束，左边那个会不会接着响？
2. 向右拖 MIDI 片段的右下角，超过原来的长度时，是变长还是开始循环？
3. 新工程默认的吸附是哪一种，重叠录音的默认设置是什么？
