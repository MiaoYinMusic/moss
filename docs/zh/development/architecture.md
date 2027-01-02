# Moss 架构

[English](../../en/development/architecture.md)

这份导读写给第一次改 Moss 的开发者。从 [各包的入口](../../../crates/README.zh-CN.md) 出发，可以跟踪一次编辑怎样变成声音，又怎样同步到其他电脑。

技术选择：界面用 GPUI 0.3，不用 `gpui-component`（它依赖的 `gpui-pre` 和官方 `gpui` 类型不兼容）。插件支持 VST3、音频单元（Audio Units）和 CLAP。Metal 着色器在启动时编译（`runtime_shaders`），所以编译不需要完整的 Xcode。

- [项目模型](project-model.md) 记录对象、合并修改和撤销。
- [渲染](rendering.md) 从音符和录音算到混音、并轨和测量。
- [录音](recording.md) 处理输入、监听、分段和恢复。
- [共享](sharing.md) 连接服务器、传文件、同步播放和通话。
- [插件宿主](plug-in-hosting.md) 管理插件进程、处理器和设置。
- [更新](updates.md) 构建、签名、公证和安装。

## 各个包的依赖关系

下图只列主要依赖。表中的依赖限制针对工作区里的包。

```text
app ──► actions ──► project-session ──► project-model
 │                       ├──► audio-engine ──► project-model
 ├──► ui-kit → sound-kit │
 └──► project-session    ├──► plugin-host ──► audio-engine
                         ├──► effects ──► sound-kit、audio-engine
                         ├──► instruments ──► sound-kit、audio-engine、project-model、effects
                         ├──► media-files、midi-input、time-stretch
                         ├──► voice-chat
                         └──► sharing ──► sharing-network
```

| Crate | 职责 | 不允许依赖 |
| --- | --- | --- |
| `app` | 在窗口里编曲、录音、混音，也可以让智能体操作项目。 |  |
| `actions` | 让智能体查询项目、执行一组编辑，再把这一组一起撤销。 | GPUI、具体插件格式 |
| `midi-input` | 让外接键盘和控制器把音符、踏板和旋钮动作送进 Moss。 | 其他 crate |
| `project-session` | 把打开的项目和播放、录音、插件、导出及协作连起来。 | GPUI |
| `project-model` | 保存歌曲及其修改记录，让多人离线编辑后仍能合并和撤销。 | UI、音频 |
| `media-files` | 把录音存进项目，显示波形，并在 Moss 与其他软件之间交换音频和 MIDI 文件。 | 其他 crate |
| `time-stretch` | 让录音跟上项目速度，并能单独调整一个音的音高。 | 其他 crate |
| `audio-engine` | 把轨道混成听得到的声音，接收录音输入，也能离线渲染。 | UI、具体插件格式 |
| `sound-kit` | 定义参数，记录手动修改。包含合成器声部的包络和滤音器。控件库用这里的包络曲线绘制各个阶段。 | GPUI、其他 Moss 包 |
| `ui-kit` | 共用按钮、菜单、文本框、参数控件和包络图。用 sound-kit 的参数表和曲线。 | 除 sound-kit 外的 Moss 包 |
| `instruments` | 用内置合成器、鼓机和采样器演奏 MIDI 音符。 | UI |
| `effects` | 用内置效果器调整音色、动态、空间感和响度。 | UI、项目 |
| `plugin-host` | 让用户查找、加载和操作外部插件，单个插件崩溃后可以重新加载。 | GPUI |
| `voice-chat` | 在网络延迟不稳定时也能连续听到协作者说话。 | 其他 crate |
| `sharing` | 让多台电脑同步编辑、交换文件、一起播放和通话。 | 除 `sharing-network` 以外的 crate |
| `sharing-network` | 让不同网络里的 Moss 直接连到共享服务器，必要时通过中继连接。 | 其他 crate |

`audio-engine` 只认识 `AudioProcessor` 这个 trait。加 CLAP 时只在 `plugin-host` 里多了一个实现，`audio-engine` 没有改。

## 从编辑到声音

```text
Editor ── 一个手势 ──► Change ──► Document ──► Project ──► 界面、引擎
                          │       （合并的表）  （大家看到的）
                          └──► 磁盘、其他电脑
```

- `Editor` 是修改项目的唯一入口，每个手势一个函数。一次手势写出一个 `Change`，它既是磁盘上的记录，也是发给别人的内容。
- `Document` 合并修改。收到同一批修改的电脑得到同一份文档，跟到达顺序无关。`Project` 从文档算出来，所有人只读它。
- 撤销只针对自己的修改，并且也是一次新的修改。历史记录面板可以回到任何一个时刻。

```text
 修改 ──► 项目文档（CRDT）──► 编排视图 ──► 播放计划 ──► 音频线程
          只存“谁放在哪里”     纯函数       纯函数 + 本地文件
                 ▲
                 │ 只写一条：“这个配方渲染好了，文件是 <哈希>”
        后台任务：渲染、录音 ──► 音频文件（不可变，按内容哈希命名）
```

## 线程

| 线程 | 做什么 | 限制 |
| --- | --- | --- |
| app 主线程 | GPUI。`Session`。向插件进程发请求。回收旧对象 | 不运行插件代码。请求通常异步处理。关闭项目或切换备选时，主线程可能等待插件交回最后的设置。每次等待在没有进展时最多两秒，总共最多十秒。只在启动和停止音频时等待音频线程（默认缓冲下约 10–70 ms） |
| app 音频线程（CoreAudio 回调） | 渲染音频轨道、把音频块交给插件进程并等结果、发布播放位置 | 分配或释放内存、加锁、写日志。等插件超过期限 |
| 插件进程的主线程 | 三种格式的插件的创建、激活、参数、状态、编辑器窗口 | |
| 插件进程的音频线程 | 调用插件的 `process`。在 Mac 上把活跃插件的期限告诉 macOS，这样它们能用上[性能核心](plug-in-hosting.md) | 同 app 音频线程，但只约束我们自己的代码 |
| app 通话线程（`moss call`） | 编码自己的声音，解码并混合别人的声音。有本机输入或正在处理来话时最多等 5 ms，空闲时最多等 0.5 秒 | 等待网络，碰项目 |
| 渲染文件的线程，比如并轨 | 一个线程像音频线程那样跑完整首歌。最多七个[帮手线程](rendering.md#并轨导出和测量)（`moss-helper-1` 等）同时计算几条轨道上我们自己的设备 | 帮手线程不分配或释放内存、不加锁、不写日志 |
| 扫描子进程 | 读取插件的类信息 | |

每个加载的插件有自己的进程。插件在自己的进程里做什么，宿主管不了，也不需要管：崩溃或卡死只损失这一个插件。

### 数据流

```text
            手势                       Plan、走带消息
  界面 ───────────────► Project ───────────────────────────► 音频线程
   ▲                                  rtrb（无锁环形队列）     │    ▲
   │                                                           │    │ 共享内存
   ├──────────── 播放位置、电平、负载（原子变量）◄─────────────┤    ▼
   └──────────── 用完的快照和处理器（rtrb，主线程释放）◄───────┘  插件进程的
                                                                  音频线程
  插件进程内部：
  插件编辑器 ── performEdit ──► 参数队列（rtrb）──► process() 的参数输入
```

- 音频线程不读 `Project`。每次修改后，`project-session` 的 `Planner` 把它编译成不可变的 `Plan`，通过环形队列送过去。没变的轨道直接共用上一份。
- 试听分段时，`Editor::preview` 让 `Session` 看到选中这个分段后的项目。`Planner::instead` 存放受影响轨道的临时计划，原计划随时可用。原来停着时，引擎只在本机放一遍，`transport.playing` 仍是 false，不会启动自动化写入或一起播放。插件参数始终取自原计划，因为插件会记住最后收到的值，并和设置一起保存。只有在插件不运行的地方播放这个分段渲染好的文件时，才会听到录下的旋钮变化。分段里的 MIDI 控制器照常发送。音量、表达式等没有固定复位值的控制器会留在插件里，和弹完键盘后一样。
- 音频线程换下来的旧对象走另一条队列送回主线程再释放，所以音频线程从不调用 `free`。
- 乐器发声前需要准备的东西由另一条线程做，例如曲线经过的那些 Wave Synth 波表。插槽等它做完，导出也等。音频线程只取用现成的。
- 循环跳回、自动插入的切换和节拍器都在音频线程里算到具体的采样。`Engine::offline` 不用声卡就能运行同一段代码，测试用它检查每一下节拍的位置。
- 界面上的播放头由音频时钟驱动：回调写入位置和时间戳，界面按时间戳插值，并扣除输出延迟。

试用预置也通过 `Editor::preview`。`Session::slot_heard` 把试用后的设置提供给本机播放和面板。播放时，手动调整和自动化仍然优先。保存乐曲、共享和智能体操作都使用乐曲中的插槽。用户打开并轨、音频导出或模板对话框，冻结轨道，或用重复的设置新建轨道时，窗口会先保留试用中的预置。关闭乐曲时也会保留，如果磁盘拒绝写入，会告诉用户。保留预置时，会以一次普通编辑载入它。

## 窗口

```text
application     整个 app：配置文件夹、键盘、插件列表、启动窗口、当前项目
   └ project_window     项目的窗口：布局、菜单命令、每 10 ms 的 tick
        ├ workspace     Session + 选择、按轨道和时间排好的索引、提示
        ├ timeline      轨道区
        ├ presenters/*      把 Session 的内容变成视图的数据，把视图的事件变成 Session 的调用
        └ 混音器、检查器、钢琴卷帘、音频编辑器、项目音频、成员、历史记录、共享……（只认识自己的数据）
```

- **`application`** 同时只运行一个项目会话。通过“文件 → 打开…”切换项目时，Moss 先加载并锁定选中的项目文件夹，再关闭当前会话。旧会话释放键盘和音频设备后，新会话才开始。启动时指定的项目、“文件”菜单、访达里双击都走 `application::perform`。启动时没有指定项目，就由 `projects::startup` 打开上次的项目或启动窗口。

  会失败的事先检查，免得白白关掉手上的项目。键盘要在任何插件之前打开，见 `midi-input`。退出 Moss 时不运行 Rust 的析构函数（`Drop`），收尾工作必须从 `on_app_quit` 里调用。
- **`ProjectWindow::tick`** 每 10 ms 调用 `Session::tick`，它返回的 `Changed` 说明什么变了，presenters 只更新受影响的视图。

  播放时每个屏幕帧重画一次，其余时间只在有变化时重画，亮块滑动的约 0.4 秒里也逐帧重画。混音器、检查器、钢琴卷帘和右侧面板有各自的缓存，没变就不重新布局。
- **命令**都在 `commands/mod.rs` 的一张表里，菜单、键盘命令、弹出菜单和插件窗口传回来的按键共用这张表。单个字符的键盘命令不用 GPUI 的 key binding，因为按住不放时它会重复触发，打字时也会触发。⇧⌘H 和 ⇧⌘G 也不用，这样按住多久都只创建一个 Track Stack。X11 不会说明按住的键正在重复，所以键盘命令和音乐键入都调用 `moss-ui-kit` 的 `is_held`。插件窗口可能会传回自己用过的键，因此只能触发一小部分命令。
- **音乐键入**在 macOS 上，如果 AppKit 在按下和松开时都提供了物理按键码，就用这个码匹配两次事件。即使 ⌘ 改变了松开时报告的字母，音符也会结束。
- **提示**：`workspace.complain` 和 `Session` 的通知显示成一条横幅，几秒后消失，并留在右侧的“消息”里。
- **本机设置**：窗口布局、缩放、循环范围、自动插入的范围和开关、主音量随项目保存在本机的项目设置里。音频设备、预备拍、名字、颜色、个人收藏和插件分组、模板、用户给自带设备存的预置和它们的星标都存在配置文件夹里（在 Mac 上默认 `~/Library/Application Support/Moss`，在 Windows 上默认 `%LOCALAPPDATA%\Moss`，在 Linux 上默认 `~/.local/share/Moss` 或 `$XDG_DATA_HOME` 里的 `Moss`，`--profile` 可以换，这样一台电脑上能开两个独立的 Moss）。
- **文件面板**都经过 `file_dialogs.rs`，脚本才能替用户选文件。用脚本操作 Moss 的方法见 [界面测试](ui-tests.md)。
- **图标**全部自己画，在 `ui-kit/src/icons.rs`。
- **颜色**在 `ui-kit/src/theme.rs`。
- **动画**都用同一个弹簧，即 `widgets/motion.rs` 里的 `glide`。目标中途改变时，它保持当时的位置和速度，停稳以后就不再要求重画。“单独/一起”的亮块和并轨范围的把手都用这个弹簧。亮块的两条边由走了多远和两半现在的宽度算出，所以布局一变，下一帧就对。Moss 每秒问 macOS 和 Windows 两次要不要减弱动态效果。开启“减弱动态效果”时，亮块在原处淡入淡出，把手直接到达最终位置。Linux 上还问不到。
- 设置里的**界面大小**只在一处放大整个界面。`interface_size/platform.rs` 夹在 GPUI 和窗口系统之间，把窗口报告的长度和鼠标位置除以倍数，把缩放比例乘上倍数，于是 GPUI 用更少的点画出同样多的像素。画界面的代码不必知道这件事。Moss 有几处不经过窗口、直接和系统打交道，要用 `interface_size::of(cx)` 换算：屏幕的大小、记住的窗口位置，还有 `TextField` 告诉输入法的位置。升级 GPUI 之后运行 `cargo clippy -p moss --bin moss -- -W clippy::missing_trait_methods`，因为新方法如果没有转交，不会报错，只会悄悄失效。在 Windows 上，不直接依赖 `windows` crate 就没法这样夹一层，所以那里没有这项设置。
- 窗口里的**文字**用 `t!` 标记，译文在 `ui-kit/languages`。`main` 在打开第一个窗口之前，按设置或电脑的语言选定一种，直到退出都不变。写进歌曲、文件、日志和给智能体的回答的一律是英文。要加第三种语言，在那个文件夹里再放一个 `.po` 文件，编译时会自动收进去。第一个条目写明它在设置里叫什么、哪些电脑默认用它，以及复数规则。怎样添加文字或语言，见那里的[说明](../../../crates/ui-kit/languages)（英文）。
- **参数面板**从[铃声示例](../../../crates/ui-kit/examples/bell.rs)开始。把参数表、当前值和自动化标记交给一个 `Parameters` 实体。用行、卡片和包络图排好控件，订阅 `Edit`。控件库负责拖动和输入。应用补上插槽，处理撤销，保留均衡器的频段规则、波形和切片。

### Moss 自带设备的窗口

可以参考这些内置设备的窗口。[混响](../../../crates/app/src/effect_panel/family/reverb.rs)有一个同时调节两个数值的手柄，[压缩器](../../../crates/app/src/effect_panel/dynamics/compressor.rs)有侧链和历史图，[Velocity](../../../crates/app/src/effect_panel/family/velocity.rs)有琴键范围卡片，[Randomizer](../../../crates/app/src/effect_panel/family/randomizer.rs)有骰子按钮，并显示正在演奏的音符。[鼓机](../../../crates/app/src/effect_panel/drums/mod.rs)有分页和功能块，窗口有两种尺寸。[Gain](../../../crates/app/src/effect_panel/dynamics/gain.rs)使用窄窗口。
给设备写一个 `Family`，把各页支持的尺寸从大到小列出来。
820 × 480 用 `EFFECT` 或 `PLAIN`，560 × 480 用 `NARROW` 或 `NARROW_PLAIN`。带 `PLAIN` 的尺寸有两行。
主显示区右侧有浏览器时，用 `LARGE`（900 × 672）和 `LOW`（900 × 480）。
返回标题栏控件及其范围，使按下时由控件接收。侧链用 `title_side_chain`，电平用 `title_level`。有标题栏控件时，窗口框架会在关闭按钮前画一条分隔线。`aside` 在通道条名称后面加一句灰色的说明，按住它可以移动窗口。
用 `Layout` 排好 `stage` 中的主显示区控件，以及 `cards` 中的旋钮行和卡片。
把 `Layout::preset_row` 留给预置浏览器，主显示区的选项放进 `stage_end`。两处共用布局里的预置行宽度。设备需要不同宽度时，用 `with_preset_width` 设置。
用 `knob_row` 排旋钮行，用 `parts/look.rs` 里的字段填卡片，它们都用面板的 `Parameters`。范围跨过零时，弧线从零开始。鼓的电平这类表示多少的数值用 `Slot::level`，弧线从左端填起。图上的手柄用 `grip_at` 加 `Pull`，整条线都能拖动时用 `line_grip`。`names` 把手柄的名称和数值放在有空位的地方，也可以用 `Side` 指定在哪一边。`Name::within` 让它们不超出一个范围。名称离手柄较远时，两者之间会画一条线。`name_to_pull` 是没有手柄的名称，可以直接上下拖它。
`named_knob_row` 把旋钮行最前面的 80 点留给名称。`shares` 在一个字段里放两个数值，中间的分隔线位置不变，`list_and_number` 放一个列表和一个数值，选中第一项时不显示数值。选项字段带一个三角形。不属于设备参数的列表用 `own_choice`。Listen 这类让所有人听到其他声音的开关用 `monitor`。打开期间，在预置行右端显示 `notice`，点按上面的叉号即可结束。
卡片里要再放一排旋钮，用 `knobs`。`parts/pages.rs` 里的 `pages` 是一排切换页面的按钮，按 Tab 时只停一次，当前页后面的亮块会滑动。`die` 给 Seed 换一个数。`parts/notes.rs` 里的 `range_card` 把 Low Key 和 High Key 放在包含所有琴键的长条上，`range_grips` 把同样两个把手放到你自己的键盘上。
`Parameters` 统一处理按键。Tab 移到下一个旋钮或字段，方向键、Page Up 和 Page Down 调节数值，Return 与点按相同，⌥⌫ 恢复默认值，空格键始终播放歌曲。只有用过键盘后才显示焦点环。自己的按钮用 `stop_button`。音乐键入打开时，Tab 是它的延音键。
在 `notes` 里写明控件此刻为什么不起作用、用什么文字代替数值，以及提示里还要补充什么。`name` 是画在窗口里的短名称，提示和屏幕朗读仍用全名。`also` 以灰色显示在数值后面。`lines` 为选项列表的每一行加上图示，或者把列表排成网格，音符时值就需要这样排。`ticks_note` 把以音位计的时间显示成毫秒，两种写法都能输入。
如果数值不是设备的旋钮，例如 Chord 某个琴键的各个声部，就写进 `Family` 的 `own`。它们同样可以拖动、用按键调节和直接输入，`turn` 说明改动对歌曲意味着什么。它也拿得到窗口所知道的整个设备，窗口没有显示的部分因此可以保持原样。`Shown::data` 里的 `fitted` 是设备所在位置对预置的要求，例如只接收发送的总线上不需要 Dry。
在 `Alive::pictures` 中固定每张图在列表中的顺序，给出它的位置和所依赖的数值。
单独画电平，这样电平变化时可以沿用主图。随声音变化的数字由 `Alive::words` 连同位置一起返回，打开的浏览器只隐藏被它遮住的内容。
图画在控件下面。要在卡片里放会动的图，就在 `Alive::grounds` 里列出这张卡片，并把它的控件放进 `open_card`。
控件显示设定值。`Alive::hear` 通过 `News` 收到听到的数值、电平、歌曲位置和这一帧的时间。它还知道打开了哪一页、哪一行，选中了什么。自动化曲线使听到的数值与设定不同时，旋钮环上有一个白点。
其余的内容由窗口通过 `News::ask` 询问：采样、效果在歌曲各处做了什么、响度、小节、Drums 的鼓垫、Sampler 的音符，或 MIDI 效果的 `MidiChain`。`Ask` 列出所有问题，没有窗口问的就不会计算。
只属于这个窗口的内容，例如缩放或打开的是哪一行，写成它的 `Alive` 的字段。用 `Panel::own` 读取，用 `Panel::tell` 修改。按 Esc 或关闭窗口后都会保留。
不调节数值的手势，例如画一笔或移动音区，在按下时调用 `Panel::take_hold`。写明手里拿的是什么，再给一个函数，每次移动调用一次，结束时调用一次。关闭窗口、换页或切到别的应用时保留结果。按 Esc、插槽或歌曲不在了、或者手里的内容被别人改动时放弃。
用手画 Arpeggiator 的步骤时，每次移动都发送 `PanelEvent::Draw`，`finished` 之前只有这台电脑会播放。放弃手势时发送 `Undraw`。
`parts/strikes.rs` 里的 `Strikes` 跟随听到的声音，记下 MIDI 效果的音符：哪些正按着，哪些正在响，以及播放器怎样处理最近 16 个音符中的每一个。它还说明图上显示的是不是示例。
`family/midi.rs` 放着各个 MIDI 效果窗口共用的内容：图的坐标、几种绿色，以及写出正在弹的键的文字。其中的 `bench` 不需要歌曲就能播放一个效果，供测试和截图使用，`desk` 在它上面或在一首歌里打开窗口。有人在 MIDI 键盘上按下一个键之后打开什么，由 `Alive::learns` 回答。
[Transposer](../../../crates/app/src/effect_panel/family/transposer.rs) 用共用的键盘画出从按下的键到发声的键的连线。[Velocity](../../../crates/app/src/effect_panel/family/velocity.rs) 用共用的键范围卡片，在曲线旁画出输入和输出的力度。
在 `Alive::scales` 里给图的刻度命名。手按着手柄时刻度不动，松手后平滑移到新的范围。拖动时就可以移动的刻度，例如 Delay 的左右两行，由 `Alive::waits` 说明。
旋钮多得放不下时，在 `Alive::tiles` 里列出声音的四个部分，在 `Alive::part` 里画每个部分的图，再把 `tiles::controls` 放进卡片区，每一行里用 `tiles::knobs` 排旋钮。点一块就打开这个部分的旋钮行，`Open::part` 记着打开的是哪一个。四块先消失，旋钮行再出现，一共 0.35 秒。按 Esc 或点叉号回到四块。`Alive::part_says` 在一块的图上写一个数值，别人正拿着里面的数值时，这一块会自动显示紫点。[Drums 的窗口](../../../crates/app/src/effect_panel/drums/mod.rs)是真正在用的一个，这些都用到了。

[Sampler 的窗口](../../../crates/app/src/effect_panel/sampler/mod.rs)的“采样”“映射”和“调制”页共用同一尺寸。后两页在主显示区下各放一行卡片，切换页面时窗口大小不变。
一帧之内画不完的图，用 `Alive::ahead` 交出一个 `Job`，结果送到 `Alive::arrive`。同一时间只跑一个，等着的只有最新的数值。预置或对象已经换了，结果就丢掉，所以在新结果到来之前一直画上一次的。
`Panel::toggle_card` 在主显示区右半边上方打开一张可供选择的 `Card`，关闭之前按键都归它。它可以有一个放按钮的 `foot`。设备的某个选项用 `Alive::lists` 就会打开卡片，而不是列表。关闭时它的 `end` 会得知一次最后的选择是否保留，所以连续试听多项只算历史记录中的一步。按 Escape 会放弃这个选择，设备或歌曲消失时也一样。`Panel::with_menu` 给图里的一个对象加上菜单，用右键或 Control-Return 打开（在 Windows 和 Linux 上是菜单键或 Shift-F10），对象不在了菜单就关闭。
打击垫（`parts::notes::pad`）和画出来的琴键（`Touch`）按敲击的位置决定力度。`Light` 是敲击后的亮光，0.28 秒熄灭。它没有定时器，亮度由消息里的时间算出。
`History` 保存八拍电平，只重画当前这一拍。`parts/reduction.rs` 画出压缩器减去的部分，`parts/notes.rs` 提供小键盘、浅色琴键的宽键盘和包含所有琴键的长条，`parts/arcs.rs` 在旋钮外圈画出推动它的调制，`parts/shapes.rs` 画 LFO 的波形。小键盘上的琴键可以是按下、发声、属于音阶或不发声。
使用共用的信号颜色处理旁通。
为预置列表提供小图 `sketch`，它读取已补齐默认值的参数。为每个 `Layout` 选定浏览器的位置。它收到小图的尺寸，返回最多三种颜色的线条和色块。只画一条波形时用 `Sketch::wave`。Moss 在后台制作小图，每张只做一次。
下方的浏览器从离窗口底边 216 点处开始。上方的主显示区仍可操作，遮住的部分会被裁去。右侧的浏览器与主显示区等高。
分类栏可以上下滚动。820 点宽的窗口用两列预置，其余尺寸用一列。每行显示预置名称、用途（如有）和小图，浏览器在下方时小图为 82 × 21 点，在右侧时为 40 × 21 点。
分类栏只显示出厂预置用到的分类。Wave Synth 的“保存为…”提供分类选项。
在共用的浏览器里选中预置后，先在本机试用。按 Esc 或执行撤销可结束试用，历史里不会新增一步。编辑声音会先保留试用中的预置。只打开“保存为…”不会保留它，保存时才会，而且要等文件写好。文件写不了时，试用继续，历史里不会新增一步。给试用中的预置改名只改它的文件：试用以新名字继续，在用户保留它之前，声音和名字都不会进入乐曲。浏览器关闭时，名称旁的箭头每按一次就载入一个预置。“复原”需要一个可读取且已改动的预置，“保存”还要求它是自己的预置。窗口把保存结果交给浏览器。保存失败时，浏览器会说明原因，保留表单和已输入的名称，方便重试。
每个窗口都用 `family/homes.rs` 里的 `every_number_has_one_home` 测试。把各个页面、各块，以及让两个数值换位置的设定交给它。它用中英文检查所有尺寸：每个数值都有控件，不会同时出现两次，看得到的都能用 Tab 选到。`own` 里的数值也算它所调节的旋钮的控件。
窗口做好后，在 `Family::of` 注册设备。
两个合成器没有 `Family`。Wave Synth 只在用 `MOSS_WAVE_SYNTH=1` 启动时才有，它有自己的页面和弧线，`wave/face.rs` 用 `parts/look.rs` 里的部件，在自己的位置上画旋钮和字段。旧的 Synth 和铃声示例一样，用 `moss-ui-kit` 的普通控件。
在 Mac 或没有屏幕的 Linux 上，用 `--mute --show effect-reverb --capture PATH 0` 截取混响窗口。加上 `MOSS_CAPTURE_SCALE=1`，可查看每点只有一个像素时的画面，细线可能会消失。截取中文界面需要支持中文的字体。各窗口的图片名称写在自己的 `captures::ROWS` 中，由 `capture.rs` 汇总。
用 `effect-reverb-presets` 查看主显示区下方的浏览器，用 `effect-drums-presets` 查看右侧的浏览器，用 `effect-gain-presets` 查看窄窗口的浏览器。`effect-compressor-listen` 显示所有人都听到检测信号时的提示。`effect-velocity` 和 `effect-randomizer` 分别显示这两个 MIDI 效果器。
`effect-drums` 和 `effect-drums-small` 显示鼓机的两种窗口尺寸。`effect-drums-shape`、`effect-drums-sounds`、`effect-drums-menu` 和 `effect-drums-mix` 分别显示打开的功能块、声音卡片、打击垫菜单和混音页。
`effect-reverb-pulled`、`effect-reverb-others`、`effect-reverb-bus` 和 `effect-reverb-off` 分别显示正在拖动手柄、别人正在调节、在总线上和旁通的状态。`effect-reverb-list` 和 `effect-reverb-notes` 显示带图示的列表和音符时值网格。

### 选择与联动

- 轨道头和混音器共用 `Session` 的本机选择，`selected_track()` 是焦点，`selected_tracks()` 按轨道区顺序列出所选轨道，隐藏的通道条排在后面。
- 窗口按手势所在视图的顺序计算范围，一次交给 `select_tracks`，再用 `Workspace::with_partners` 选片段，给智能体的 `Pointing` 把焦点列在最前面。
- 拖动记住轨道编号，项目变化时排除已删除或刚隐藏的轨道，松手时按当前顺序一次调用 `Session::move_tracks_to`，由它调用 `Editor::move_tracks_to`。

[组的关系](project-model.md#通道条的组)随项目保存。临时选择和下面的手势由本机处理。

- `Session::move_faders(of, value, take_along, finished)` 以第一次按下时直接同组的轨道、临时选择和各自听见的值为准。重叠的组只算一次。
- 如果正在拖动的控制项被移除，Session 会在最后拖到的位置松开其余联动的控制项。每个控制项按自己的自动化模式处理。如果控制项移除和播放头跳转发生在同一次更新前，松开时不会在跳转位置写入新的自动化点。如果联动控制项未写入这次拖动并恢复跟随原有曲线，Moss 会显示提示。
- 发送按插槽对应，改去向、取样位置、旁通和移除也一起做。新增时只补同一位置的下一个空插槽。新增发送或改变去向时，跳过会绕圈的联动通道条。如果所点的通道条会绕圈，就拒绝这次编辑。拖动时更新每个地址的手持值，松手时一起交给 Editor。每条轨道独立判断读写方式。只动固定音量、声像或静音的历史记录属于混音器。
- 独奏、录音启用、自动化模式和组的总开关留在 Session。抢同一输入时优先保留被点的轨道。

## 时间线渲染

- 时间线是一个自定义 GPUI `Element`，只绘制可见的片段。
- 波形先预计算多级 min/max 峰值表（mipmap）。绘制时选“每个像素至少对应一个峰值”的那一级。放大到极限时用最细的一级，这时一个峰值会跨几个像素。所以画波形的工作量由屏幕像素数决定，跟缩放比例和片段长度无关。
- `Project` 按时间顺序存着每条轨道的片段（`placed_on`），所以每帧只看可见的片段，收起的轨道堆栈也一样。`Workspace` 逐帧沿用收起的堆栈里的块，编辑、选择和多数命令（例如播放）之后才重新查找。拖动时，每帧还会过一遍正在拖动的片段。可见的 MIDI 片段仍会遍历它的全部音符。
- 缩放以光标为锚点：光标下的时间点在缩放前后保持在同一个像素，除非那样会滚出项目的开头或结尾。

## 测量

| 方式 | 包含 | 不包含 |
| --- | --- | --- |
| `--bench` | 真实窗口里的帧间隔和绘制时间 | 锁屏或窗口被遮住时 GPUI 不出帧，无法测量 |
| `--bench-offscreen`（需要 `--features offscreen`） | 同一个界面的布局、绘制、文字和 GPU 时间，按 120 Hz 节奏驱动 | 把画面交给系统窗口服务，等待屏幕刷新 |

两种都用 release 版测，测完打印结果并退出。`--clips` 是演示项目的片段数，默认 200。

```sh
cargo run --release -p moss -- --bench --clips 1000
cargo run --release -p moss --features offscreen -- --bench-offscreen --clips 1000
```

`scripts/bench-tracks.sh` 测一台 Mac 最多能播放多少条轨道而不断音。它在声卡上静音播放一首歌，插件照常在各自的进程里，然后不断加轨道，直到有一处来不及。各个数字的含义写在脚本开头。全程约一个半小时，其间这台 Mac 不要做别的事。`--quick` 只用来确认它能跑。

调试版会统计音频线程上的内存分配次数，退出时打印。结果见 [原型测量](prototype.md)。

## 操作层

每个连接在打开的项目里有自己的 `moss_actions::ActionRunner`，记着看过的序号和 `others` 说到哪里。短编号、任务和最近的答复在 `SharedRunnerState` 里，所有连接共用（`ActionRunner::with_shared`）。每发出一个答复，调用一次 `ActionRunner::others`。

`all` 与 `find` 从同一组 Rust 类型取说明、JSON 格式和可执行例子。

`ActionRunner::look` 先给概况和短编号。`ActionRunner::read(session, pointing, what)` 的 `what` 是 JSON，如 `{"kind":"strip","track":"Bass","skip":0}`。插件信息只来自清单缓存和已运行的实例。窗口用 `Pointing` 传入当前选择。

同步编辑经 `Session::edit_with_analysis` 和 `Editor::group_within` 写成一条带智能体名字的修改，受同步大小限制。录音起音或音高尚未算完就整组退出，等下次再试。

异步文件导入、采样切片和插件状态回存沿用发起操作的智能体和任务编号。并轨、导出和测量走 Session 的渲染队列。

音频线程不参与[测量分析](rendering.md#并轨导出和测量)。接口和已知限制见[操作说明](../agents/actions.md)。

`ActionRunner::perform` 返回 `NotYet` 时，等 Session 推进后重发原请求。重发要用 `perform_waiting`：它记住请求开始时的列表编号，重试不会改到别的音符。返回 `Done` 时，`done` 是各项结果，有实际编辑才给撤销编号 `step`。

并轨、导入、采样文件导入、切片到 Sampler、在采样里查找、正常化、导出和测量各自单独发。`flatten_takes` 带 `merge:true` 时和 `join_regions` 需要新录音时也单独发。接合有自己的队列。`Session::join_progress` 给出进度，`take_finished_job` 返回的结果类型与并轨相同。

拿到 `job` 后，在 `Session::tick` 之后、窗口调用 `take_finished` 之前用 `ActionRunner::job` 查询。没有连接在查的由 `SharedRunnerState::collect` 继续收取。用 `ActionRunner::cancel` 取消。

### 给 Moss 加操作时要满足什么

Moss 的每个功能都要能在两个人共享的项目里使用，还要有一个智能体能直接调用的操作。智能体不能做的几件事见[权限边界](../agents/mcp.md#权限边界)。

智能体编辑后，用户还能继续调整 Flex 标记、量化和自动化点。把音乐规则和计算写在窗口之外，让手势和 `actions` 共用。窗口直接调用 `Session` 和 `Editor` 的方法。例如，两边量化都用 `project-model` 的 `QuantizeOptions`。

| 要求 | 怎样检查 |
| --- | --- |
| 对象写清楚 | 操作收到的是哪几个片段、哪段时间，不看屏幕上选中了什么。“选中的”由窗口或智能体的界面翻译过来 |
| 单位是音乐上的 | 小节和拍、dB、Hz、百分比，不是像素，也不是内部的数 |
| 先看得见，才改得准 | 人能看见的，智能体都能读到：音符、录音里的起音、曲线、响度、频谱 |
| 有真实的结果 | 改了几个、哪些没改、为什么 |
| 一件事一步 | 十个操作可以合成历史记录里的一行，要么全做，要么都不做，能撤销 |
| 不用窗口 | 没有界面也能跑。每个操作至少有一个测试，用 JSON 发请求，不用 Rust 结构。`find_actions` 给出的例子要真的能跑，`crates/actions/tests/requests.rs` 会逐个执行，只有 `take_over` 需要两个人，另外测试 |
| 能共享 | 对方看到的是普通的修改，写着是谁让智能体做的 |

### 本机智能体

`main` 在创建 GPUI 或启动声音之前分出 `moss mcp`。辅助进程处理标准输入输出上的 MCP 和并发请求编号。`app/src/agents/wire.rs` 定义本机协议 v2。

在 macOS 和 Linux 上，`Agents/` 的权限是 0700，`moss.sock` 的权限是 0600。服务端在启动时检查所有者和权限，辅助进程在连接前检查。两端都检查对方的有效用户。在 Windows 上，Moss 通过 `Agents` 目录的访问控制列表限制访问。它检查路径类型，拒绝符号链接，并在连接上设置写入超时。

路径很长时，macOS 用线程自己的工作目录，Linux 用 `/proc/self/fd`。不开网络端口。

开关存在配置里，项目关闭时收回连接和授权。客户端名称来自客户端自己，只能供人辨认。读写线程通过有界队列交给 `Workspace`，等人允许后，每次 tick 轮到一个连接执行一次请求或重试。

窗口从钢琴卷帘和时间线上取选择。任务先保留 `AgentEdit`，提交时再设作者，避免等待期间把人的手势也记到智能体名下。窗口先取走每个 ActionRunner 自己的完成结果，再处理其余结果。
