# 用脚本操作 Moss

[English](../../en/development/ui-tests.md)

这份指南写给要改 Moss 或补测试的开发者。先按名字选检查，再用脚本重现窗口里的操作。

## 全部跑一遍

```sh
scripts/test-all.sh
```

依次跑代码格式、文档、clippy、全部测试，以及 `scripts/ui-tests/` 里的每个 `*.py` 和 `*.txt`，每项一行 `PASS` 或 `FAIL`。有一项失败就返回 1，并显示失败的地方。发现 Moss 可能开着时，会跳过虚拟 MIDI 键盘测试。

新加的 `*.py`、`*.txt` 文件会自动算进去，所以它要能单独跑通，不能依赖别人的插件。

在 Linux 上会跳过 `scripts/linux-skips.txt` 里写的测试和故事，每一组都注明了原因。Moss 在 Linux 上补齐某个功能后，删掉对应的那一组，看看能不能通过。跳过的故事仍然可以点名试跑。`menus` 只在 Linux 上跑。

只跑故事用 `scripts/test-all.sh stories`。也可以点名跑几项，例如 `scripts/test-all.sh prints song`。名字写错了就返回 2。

这些脚本叫作故事。文件名去掉后缀就是故事名，不能和 `format`、`docs`、`clippy`、`tests`、`host`、`build`、`stories` 重名，`*.py` 和 `*.txt` 之间也不能重名，否则返回 2。

日志在 `target/test-all/名字.log`，截图和并轨文件在旁边的 `target/test-all/名字/`，再跑同一项时会清空。设了 `CARGO_TARGET_DIR` 就放在那里面。

为了每次测的都一样，它不理会手动试验留下的 `MOSS_*` 环境变量，只认 `MOSS_DRIVE_TIMEOUT`（每个故事最多多少秒，默认 300）、`MOSS_DRIVE_LANGUAGE`（见[下文](#其他语言的文字)）和 `MOSS_DRIVE_INTERFACE_SIZE`（见[下文](#更大的界面)）。故事用的是它先编译好的发布版，编译不过就不跑故事。

中途停掉时，正在跑的那一项也会一起结束。每项检查和每次编译最多跑一小时。截图和脚本没检查的状态要自己看。

## 单独跑一个

在仓库根目录运行。普通构建没有这些命令。两个进程各用一份脚本、一个输出目录。

```sh
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
scripts/ui-tests/run-one-window.sh target/a a.txt --demo
```

第三个参数起是 Moss 自己的选项。没有选项时从启动窗口开始，`--demo` 直接打开演示项目，`某.moss` 打开一个项目。

脚本须已存在，可以是空文件。启动器离线编译 release，默认静音、隐藏、遇错退出。相对路径以输出目录为准，里面有 `stdout.log`、`stderr.log` 和独立的 `settings/`。

两个启动器的默认超时时间都是 300 秒。超时后最多再给 30 秒收尾，然后强制结束还在运行的子进程，返回 124。时间从编译完以后算起。时限用 `MOSS_DRIVE_TIMEOUT=600` 改。设 `MOSS_DRIVE_BUILD=0` 就不再编译，例如同时启动两个 Moss 时。`run-one-window.sh` 还可设 `MOSS_DRIVE_VISIBLE=1` 和 `MOSS_DRIVE_STRICT=0`。

也可直接运行 `target/release/moss --mute --drive a.txt --drive-hidden --drive-strict`。去掉 `--drive-hidden` 使用真实窗口。用脚本操作的 Moss 总是英文，不管电脑和配置文件夹里选的是什么。`--language zh-Hans` 让它以中文启动，`--language settings` 让它用配置文件夹里选的语言。`--language test` 在每条查过译文的文字两端加上看不见的标记，`--language long` 把这些文字加长 40%。`--interface-size 150` 先把这个大小写进配置文件夹里的设置。正式发布的 Moss 没有这些选项。

直接运行时配置文件夹在临时目录，可用 `--profile` 或 `MOSS_DRIVE_SETTINGS` 指定。新项目的默认位置是配置文件夹里的 `Projects/`，不会碰 `~/Music`。

默认看不到任何插件，要用的插件文件夹写在 `MOSS_DRIVE_PLUGINS` 里，多个用冒号隔开。Apple 的音频单元要设 `MOSS_DRIVE_APPLE_AU=1` 才出现，故事 `au` 需要它。双人脚本里在这两个变量名后面加 `_ANNA` 或 `_BEN`。

用启动脚本或直接运行都用 GPUI 分发输入、绘制截图，无需辅助功能或录屏权限。

脚本里的 Moss 从不打开麦克风。它有 8 个输入，录音录到的是静音，`microphone 440` 之后是 440 Hz 的正弦波，后一个输入总比前一个轻一点，`microphone 0` 恢复静音，`microphone off` 则完全没有信号，如同设备没有开。

设了 `MOSS_DRIVE_VIRTUAL_INTERFACE=1`，Moss 就能像用真声卡一样打开[虚拟声卡](virtual-interface.md)，别的输入都打不开。窗口必须可见，这时 `microphone` 命令会失败。

隐藏时不用声卡，Moss 离线渲染。歌曲、麦克风、脚本里的等待和画面共用一个时钟。电脑慢的时候，Moss 先丢画面，最多连丢三帧，再慢就整个窗口一起变慢：`wait 3.6` 仍然正好是歌里的 3.6 秒，一遍录音也不会被切成几段。等待某样东西出现的命令，时限按真实时间算。设了 `MOSS_DRIVE_VISIBLE=1` 就用真实的声卡，这时卡顿可能打断录音。

隐藏时不创建插件窗口，`state` 里仍记为 `window open`。设了 `MOSS_TEST_HIDDEN_EDITOR=1` 时，音频单元会真的创建编辑器，但不显示在屏幕上。

## 其他语言的文字

```sh
MOSS_DRIVE_LANGUAGE=test scripts/test-all.sh stories
```

两个启动器都会用这个 `--language` 启动 Moss，只有 `languages` 和 `language-setting` 里的甲、`instruments` 和 `wave-synth` 里的乙例外。设为 `test` 时，故事照英文的写法跑，因为脚本看到的文字、ID、菜单和窗口标题都已去掉标记。隐藏的 Moss 退出时会做两件事：

- 标记进了必须保持英文的地方就算失败，包括 ID、文本框、项目、建议的新文件名、给智能体的回答，以及输出目录里的所有文件。`stderr.log` 写明每一处和它的文字。
- 窗口里没有标记的文字都列在 `unmarked.txt` 里，有标记的句子里填进去的英文也算。文件、插件和人的名字本来就该在里面，其余的是代码里还没标记或还没有译文的。光有这份清单不算失败。但如果其中某段文字已经有译文，就是忘了查，这次运行就算失败，`stderr.log` 会指出是哪段文字。Moss 自带效果器和乐器的名字（例如 Gain）也会列在那里，但不算失败。歌曲里的名字不算，轨道后来删掉了也不算；脚本自己输入的文字也不算。M、S 这样只有一个字母的标签不会列出来。

设为 `long` 时，看截图里有没有文字被截断。这时不查别的。

怎样添加文字或语言，见[窗口的语言](../../../crates/ui-kit/languages)（英文）。

## 更大的界面

```sh
MOSS_DRIVE_INTERFACE_SIZE=150 scripts/test-all.sh zoom gain templates
```

两个启动器都会用这个 `--interface-size` 启动 Moss，可以是 100、110、125、150、175 或 200。脚本里的坐标不用改，因为它们按 Moss 的点计算。这时隐藏的 Moss 有一块 3840 × 2160 点的屏幕，哪种大小都放得下，截图的像素也更多。`interface-size` 这个故事不要这样跑，它从 100% 开始，自己选择大小。

隐藏的 Moss 用的是 GPUI 自带的测试窗口系统，没法在外面再包一层，所以由驱动程序设成同样的比例和大小。包装层本身的换算由 `interface_size/tests.rs` 里的单元测试检查。用 `MOSS_DRIVE_VISIBLE=1` 时包装层会参与，但脚本的点击不经过它。

## 示例

钢琴卷帘的例子见 [notes.drive](../../../crates/app/src/piano_roll/notes.drive)，启动参数用 `--demo --clips 8`。

```text
# 用 --demo 启动，把 Drums 的第一个片段拖到 Guitar
windows
window main
text controls.txt
click #play
wait 0.5
clock playing.txt
key space
state before.txt
drag 521,250 581,418 120
state moved.txt
shot moved.png
key cmd-z
state after.txt
key cmd-,
wait-idle
window settings
wait-for "General"
click #text-field
key cmd-a
type 青苔工作室
shot name.png
quit
```

UTF-8，每条命令以换行结束。跳过空行和以 `#` 开头的注释。写完一行即可等回复，再向**同一文件追加**。读到文件末尾会继续等。标准输出立即刷新，回复为 `ok 序号 原命令` 或 `failed 序号 原命令: 原因`，从 1 开始。`type` 的回复不重复文字，只写 `type [private]`。严格模式首次失败返回 1，否则继续。

- `windows` 在同一行列出窗口，`window 2` 按列表编号选窗口，也可用标题片段或 `main`、`settings`、`start`、`notes`。窗口还没出现时，`window` 最多等 15 秒。当前窗口关掉以后，例如从启动窗口打开了项目，会自动换到新的窗口，没有窗口时最多等 15 秒。
- `choose 路径或按钮` 回答 macOS 的下一个文件面板或提问，写在触发它的命令之前或之后都行。脚本看不到这些面板。每个提问的文字都写在 `stderr.log` 里。
- `menu File > New from Template > Rock` 按名字选菜单栏里的一行。在 Mac 上，脚本看不到菜单栏。名字照菜单上的写。这一行是灰的时会失败。
- `offer 0.2.7 notes.md` 打开提示新版本的窗口，更新说明取自脚本旁边的这个文件。
- 脚本里没有动画，免得截到一半的画面：本来会滑动的亮块直接到位。`motion on` 打开动画，`motion reduced` 相当于系统设置里打开了“减弱动态效果”，`motion off` 再关掉。在隐藏的窗口里，截图不占动画的时间，所以轮流写 `shot` 和 `wait 0.016`，就能一帧一帧地看。
- `size 1120,620` 改变窗口内容的大小。`full-screen` 进入或退出全屏，只能用在看得见的窗口。
- `key cmd-t`、`keydown a`、`keyup a` 使用 GPUI 键名。脚本里写的总是 Mac 的键和修饰键，鼠标操作也一样。在 Windows 和 Linux 上，Moss 会换成那里对应的键。先点文本框，`type 一段文字` 通过输入法接口一次插入。只有隐藏运行时才能用 `paste-file 文件` 粘贴文件内容，脚本和回复里都不会出现这些内容。
- `drag-file 700,200 loop.wav` 把文件拖到某个位置上方停住，和从访达拖过来一样。`drop-file` 在那里松手，`exit-file` 把它拖出窗口。
- `pinch 目标 0.25` 像在触控板上张开两指一样放大，负数缩小。
- `midi 60 90` 用一台假想的 MIDI 键盘以力度 90 按下 60 号键，`midi 60 0` 松开。设置 → MIDI 里不会列出这台键盘。
- `project 文件` 写出完整的项目模型，包括 `state` 取整或省略的部分。
- `click`、`double`、`right`、`move`、`down`、`up` 后接目标。拖动用 `drag 起点 终点 [修饰键] [毫秒]`，默认 160 毫秒。滚动用 `scroll 目标 dx dy`，单位为逻辑像素。修饰键如 `cmd-shift`、`alt`、`ctrl`。
- 目标可写窗口左上角起算的 `162,250`、`#play` 或 `"General"`（设置窗口）。后两种取中心，可加偏移，如 `#play+3,-2`。用 `text 文件` 查看已登记的控件、文字和左、上、宽、高。自绘时间线等未登记部分用坐标。Retina 截图像素需除以缩放倍数。在 Windows 和 Linux 上，项目窗口和启动窗口最上面 24 点是菜单。坐标从菜单下面算起，`text` 列出的也一样，所以测试脚本里的位置和 Mac 上相同。截图包含菜单，从截图量出的纵坐标要减 24。Moss 等窗口画完下一帧才找目标，这时窗口已显示上一条命令的结果，`text` 也一样。编号或文字还没出现时，Moss 每一帧再找一次，3 秒后还没有才算失败。
- `wait 0.5` 等半秒。`wait-for` 和 `wait-gone` 等控件出现或消失，后面写 `"文字"`、`#编号` 或 `#编号 "文字"`，再写最多等几秒，默认 5 秒。文字只要是控件文字的一部分。写 `0` 就只看一次。`wait-state "文字" [秒]` 等 `state` 的输出里有这段文字，默认 15 秒。`wait-state 3 "文字"` 等它至少出现三次，`wait-state 0 "文字"` 等它完全消失。`wait-recorded` 等录音、收尾和恢复工作结束，最多等 15 秒。还要单独检查录下的片段有没有出现在项目里。`wait-idle` 等按键处理完且连续两帧窗口和控件一致。从看到第一帧算起，过了 5 秒还不是这样，就再看一帧，不管这一帧要等多久，还不行才算失败。后台任务另行检查。
- `shot 文件.png` 带鼠标箭头。`state 文件` 按固定格式逐行写出当前项目：前半部分是项目名、速度和拍号、调号、和弦、速度点、标记、段落、轨道（最后是总线和主输出）、去向、发送、自动化曲线、插件和自带效果器的旋钮、Wave Synth 的声音和宏的名称、片段、音符、弯音和踏板等控制器，`transport` 那行起是这台电脑自己的状态，包括不是 Read 的自动化模式（`mode`）、选中的东西、声卡、共享状态（仅在 `MOSS_DRIVE_INCLUDE_INVITE=1` 时包含邀请，双窗口脚本读完即移除）、通话（`call` 和 `caller`）、在线的人、正在做的事（插件列表还没列完、查找也没有暂停时有一行 `looking for plug-ins`）、最近的提示，以及窗口的大小和位置（`window`，大小和 `size` 用的一样）。

  两个人打开同一个项目时，前半部分只有以 `here` 标出的内容可以不同。
- `clock 文件` 写入本机单调时钟纳秒、播放头位置（tick）和播放状态。`quit` 直接退出。要看退出前的提问，用 `key cmd-q`。
- 要单独检查窄面板，先用 `--features capture` 或 `--features drive` 编译发布版，再运行 `target/release/moss --mute --show controls --capture controls.png 0`。`--show audio` 用虚构的文件画出项目音频的各种状态，例如正在接收或缺失。`audio-open`、`audio-unused` 和 `audio-small` 分别画出展开、筛选，以及最小窗口配很长的名字。
- 用 `--show effect-repeater` 或 `--show effect-randomizer` 查看这两个 MIDI 效果窗口。加上 `-playing`、`-pulled` 或 `-presets` 可查看对应状态。
- `cargo run --release -p moss --features offscreen,capture -- --mute --show wave-synth` 测量有音符发声时画一次 Wave Synth 的窗口要多久，分别打开一个和十个窗口。打开一个窗口并设有 40 条调制时，它还会在音色、振荡器 A、滤音器和效果四个页面上统计静止时请求重画的次数，并测量拖动一个旋钮时的 CPU 和 GPU 耗时。`--show drums`、`compressor`、`limiter`、`gate`、`gain`、`arpeggiator`、`chord`、`transposer`、`velocity`、`note-repeater`、`randomizer`、`delay` 和 `eq` 对这些窗口做同样的测量：静止时、歌曲播放时，以及拖动其中一个数值时。`delay-dense` 用回声最多的预置测量 Delay。测量在 `family/cost.rs` 里，播放什么、拖动什么由各窗口自己的 `cost.rs` 说明。`behind` 是在窗口后面计算轮廓的时间。
- `--show sampler`、`sampler-slices`、`sampler-many`、`sampler-long`、`sampler-close` 和 `sampler-closest` 测量一个采样器窗口，分别在静止时、八个音符发声时，以及拖动“循环结束”（切片模式下为切片分界线）时。六种情况依次为 4 秒、16 个切片、128 个区域、10 分钟，以及这段 10 分钟音频中的 15 秒和 20 毫秒。`sampler-moves` 在这六种情况下平移波形，整段音频都显示时会先放大。`sampler-mapping` 显示映射在琴键上的 128 个区域，每幅画面点亮其中十六个；`sampler-modulation` 显示两个 LFO 运行时的调制路由。这两项分别测量一个和十个窗口在静止时和音符发声时的开销。

## 两个人

在仓库根目录运行，需有 Python 3，只用标准库。

```sh
scripts/ui-tests/run-two-windows.sh target/mix scripts/ui-tests/mixing.py
```

脚本编译发布版，再启动两个隐藏、静音的 Moss，第一个有了窗口才启动第二个。跑 `regions.py` 时还会编译测试程序 `track_renders`。如果已用 `MOSS_REGION_OWNER` 指定它的路径，就省去这一步。除 `server.py` 自己安排连接外，甲（`anna`）把空的演示项目另存后共享，乙（`ben`）在本机加入。每次运行都会在输出目录中新建一个文件夹，路径印在第一行。里面的 `anna/` 和 `ben/` 各有自己的设置、命令、日志、截图和并轨文件。脚本结束或出错时两个进程都会退出。

自己写故事时，用 `anna.do("key x")` 操作窗口，`ben.state()` 读本机状态，`together(左边的命令, 右边的命令)` 同时操作。每步用 `agree()` 等两边项目一致，忽略 `here` 和从 `transport` 开始的本机状态（包括 `solo`），45 秒后仍不一致就列出差异。`player.plugins()` 等插件列表列完，因为 macOS 有时要将近一分钟才报出有哪些音频单元。如果一个窗口 45 秒没有回应命令，在 Mac 上脚本会试着印出它的每个线程当时在做什么。如果 `player.until(文字)` 或 `player.whole(文件名)` 没有等到，脚本会印出这个窗口的本机状态。

`expect(文字)` 还会检查两边的项目都含有这段文字。导入或录音后用 `player.files(2)` 等状态里至少有两条 `file` 记录且所有这些文件都已传到这台电脑，用 `player.sounds()` 等所有片段都按现在的样子发声。

只等 `here Ready` 这样的文字，第一个到达时就会往下走。`anna.slot(1, "output-slot")` 给出混音器第二条通道上这个控件的位置，通道条多一行少一行都不用改脚本。

`compare("mix.wav")` 比较两边同名的并轨文件，返回左右声道的采样、峰值和最大差别（dBFS）。Moss 说这次并轨少了什么时它会失败，因为两边少了同一条轨道时听起来仍然一样。故事里本来就该有的提示用 `remark=` 写明。

### 查找控件和状态

可用 `scripts/ui-tests/run-two-windows.sh target/chain scripts/ui-tests/chain.py` 试侧链，或用 `scripts/ui-tests/run-two-windows.sh target/flexpitch scripts/ui-tests/flexpitch.py` 试校音。

面板菜单用 `click #side-chain`。状态里的 `side chain` 后面是源轨名。

多路乐器的按钮是 `#add-output-bus` 和 `#remove-output-bus`。总线状态的 `input "Kit" pair 2` 表示乐器 Kit 的第二对输出。

无需安装插件的双人测试可用 `cargo test --offline --locked -p moss-project-session --test track_renders output_pairs`。

等 `here pitch notes 8` 后用 `#pitch-note-2` 和 `#pitch-2-Gain` 操作第 3 个音。

在仓库根目录运行 `scripts/ui-tests/run-two-windows.sh target/groups scripts/ui-tests/groups.py`。两份隐藏静音的 Moss 使用 1440×900 的项目窗口。

用 `text strips.txt` 查每个 `#group-slot` 的文字和位置。菜单里有 `#new-group`、`#group-settings` 和 `#groups-active`。设置面板中 `#group-member-0` 是第一条通道条，`#group-send-0` 是发送 1，`#close-groups` 关闭面板。

### 乐器和插件

检查自带乐器时，两边都留空插件目录。

```sh
scripts/ui-tests/run-two-windows.sh target/instruments/pair scripts/ui-tests/instruments.py
```

状态里 `slot` 的所有者是 `everybody`，`zone` 后面是文件散列、根音、帧区间和倒转开关。`here sample Ready` 表示这台电脑已经拿到文件。

- `#instrument-slot` 打开乐器窗口。Wave Synth 和带大图的窗口（如 Drums、Sampler 和所有效果器，包括 MIDI 效果）用 `#preset-name` 打开预置浏览器。Synth 的窗口用 `#instrument-presets` 打开预置列表。`#preset-0` 是第一项。
- Drums 的窗口里，`#pad-38` 选中并敲响小军鼓，`#strike-decay` 是这一下结尾处的把手，`#layer-2223` 是噪声的名字，`#part-1` 是“形状”，`#View-1` 是“混音”页，里面的横条例如 `#mix-level-1`，`#knob-2220` 打开声音列表，`#card-item-7` 是其中一项。拖 Synth 的 `#knob-2001` 改截频。
- Sampler 的 `#Page-0` 到 `#Page-2` 打开“采样”“映射”和“调制”页。在“采样”页，`#tab-2040-0` 到 `#tab-2040-2` 选择播放方式，`#tab-60101-1` 打开正向循环。`#grip-60105` 到 `#grip-60108` 依次为开始、结束、循环开始和循环结束。`#grip-60102` 是交叉渐变，渐变有长度后才出现。在此之前请在 `#knob-60102` 中输入。在“映射”页，`#mapping-zone-ID` 按 ID 选择区域，`#mapping-map` 打开“映射”菜单，`#add-turns` 为轮换采样添加录音。`#mapping-turn-ID` 打开其中一个录音，`#mapping-remove-ID` 移除它。

```sh
scripts/ui-tests/run-two-windows.sh target/midifx scripts/ui-tests/midifx.py
```

用 `#midi-fx-add` 插入效果，`#midi-fx-slot` 打开面板，`#knob-3001` 改速度，`#region-more` 看量化参数，`#apply-midi-fx` 写回。

两边默认都没有插件。只给一个人装插件，用 `MOSS_DRIVE_PLUGINS_ANNA` 或 `MOSS_DRIVE_PLUGINS_BEN` 指定文件夹。`prints.py` 和 `song.py` 默认也给甲启用 Apple 的音频单元。`server.py` 和 `everything.py` 禁用双方的外部插件和 Apple 的音频单元。

`scripts/ui-tests/prints.py` 检查乙没有装某个效果器时听到的是否和甲一样，默认用 Apple 自带的 `AUDelay`。换成别的效果器时写出名字。它每次的声音要相同，带随机调制的混响不行：

```sh
scripts/ui-tests/run-two-windows.sh target/prints scripts/ui-tests/prints.py
MOSS_EFFECT="效果器名" MOSS_DRIVE_PLUGINS_ANNA=插件文件夹 \
    scripts/ui-tests/run-two-windows.sh target/prints scripts/ui-tests/prints.py
```

`scripts/ui-tests/song.py` 检查 MIDI 文件、弯音和踏板，以及同时录乐器和人声。乐器只有甲有，默认是 Apple 自带的 `DLSMusicDevice`：

```sh
scripts/ui-tests/run-two-windows.sh target/song scripts/ui-tests/song.py
MOSS_INSTRUMENT="乐器名" MOSS_DRIVE_PLUGINS_ANNA=插件文件夹 \
    scripts/ui-tests/run-two-windows.sh target/song scripts/ui-tests/song.py
```

## 电脑慢也要能过

电脑随时可能卡住半秒，GitHub 上的虚拟 Mac 更常见。测试不能靠电脑够快才通过。

- 故事里要等什么就写什么，用 `wait-for`、`wait-state`、`wait-recorded`、`agree()` 或 `player.until(文字)`。`wait` 只用来表示演奏多长时间。
- 如果两个人必须在互不知情时操作，不要靠反复试来碰那一刻。在 `pending-take-back` 里，乙的连接经过运行脚本，`with way.held():` 期间两个方向都不放行。别的故事要用 `way`，先在运行脚本里加上它的名字。
- Rust 测试自己拨时钟。离线引擎用 `Session::advance`，几个人在同一个房间时用 `crates/sharing/src/test_relay.rs` 里的 `Clock`。测试如果用 `crates/project-session/tests/support.rs` 的 `until` 等待，会话工作时声卡是停住的。把那里的 `GOES_ON` 设成 `test_relay.rs` 的 `pass`，服务器的时钟就会和声卡一起等，做法见 `crates/project-session/tests/sharing.rs` 的 `agree`。
- 整个测试或故事至少要留 30 秒，Rust 测试等待某件事发生时也一样。性能指标另算。如果测的就是某个时限，就保持它的真实值。点击后，驱动只等几秒，让窗口来得及更新。需要多等一会儿，就在 `wait-for`、`wait-gone` 或 `wait-state` 后写上秒数，例如 `wait-for #play 30`。
- 测实际耗时用 `crates/test-support/timing.rs` 里的 `timing::check`。只有没达到计时目标，而且监测线程在这次测试中有过至少 5 毫秒的停顿，才会重试。算上第一次，最多跑五次。

## 在 GitHub 上

`.github/workflows` 里有三个工作流会跑 `scripts/test-all.sh`。只改文档时会跳过它们。`docs.yml` 每次都检查文档和窗口里的文字。

- `tests.yml` 在 Linux 上测试每个 pull request 和 `main` 上的每次修改，那里的故事带着 `MOSS_DRIVE_LANGUAGE=test` 跑。它还编译一次 Linux 版程序。改 `README.md` 时不跳过，因为它从那里读取要装的包。
- `windows.yml` 在三台 Windows 机器上分三份测试同样的修改。在那里，各个 crate 的测试分别叫 `app`、`songs`、`sharing` 和 `sound`，目前还没有故事。它跳过 `scripts/linux-skips.txt` 和 `scripts/windows-skips.txt` 里写的测试，每一份的摘要都会列出这些测试。
- `mac.yml` 在四台 Mac 上分四份测试贡献者的 pull request，并用 `scripts/bundle.sh` 打包一次 `Moss.app`。GitHub 没有空闲的 Mac 时，最多等一小时就会取消，这不说明修改有问题。

维护者自己的 pull request 不等 GitHub 的 Mac，而是在一台 Mac mini 上跑同样的检查，故事在虚拟 Mac 里跑。结果在 pull request 里显示为 **Mac mini**。每次都由维护者启动。Mac mini 不从 GitHub 接任务，因为在公开的仓库里，那样谁都能在它上面运行代码。

GitHub 上有一份失败时，在 pull request 里打开它，能看到同样的 `PASS` 和 `FAIL`。日志和截图在这次运行的页面下方 **Artifacts** 里，保留 7 天。**Mac mini** 失败时，pull request 里只写失败的检查和故事的名字，日志在维护者那里。谁都能开 pull request，所以这里没有任何密钥，权限也只有读取。

改过 `Cargo.lock` 以后第一次跑大约要 40 分钟，之后会用 `main` 上编译好的部分。在 macOS 上，`main` 只在改过 `Cargo.lock`、`rust-toolchain.toml` 或 `mac.yml` 之后才编译，或者由维护者在 **Actions** 页面上手动启动 `mac.yml`。

## 通过 MCP 编曲

```sh
scripts/ui-tests/agent.py target/agent
python3 scripts/ui-tests/plugins.py target/plugins
```

Python 通过甲的 `moss mcp --profile …` 模拟客户端，不启动外部智能体。`agent.py` 使用临时生成的脉冲和旋律文件。也可以用 `scripts/ui-tests/run-two-windows.sh target/agent scripts/ui-tests/agent.py`。

头文件默认用 `scripts/ui-tests/clap`，里面只有例子用到的部分，例子用到新的名字时要补上。`MOSS_CLAP_INCLUDE=…/clap/include` 换成官方的头文件。

## 虚拟 MIDI 键盘

```sh
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
cargo run --offline --locked -p moss-midi-input --example virtual_keyboard -- "Keys A" --pattern 120 4
```

只能在 Mac 上用，开着的 Moss 也会收到。看到 `ready Keys A`，确认接收端已连接后按回车。上例演奏四小节，含力度变化和延音踏板。把 `--pattern 120 4` 换成文件名可播放事件表。省略文件名或用 `-` 时从标准输入读到 EOF 开始播放。

每行写从起点算起的毫秒数、状态字节、两个数据字节，按时间排序。可用十进制或 `0x` 十六进制。例子中间隔 500 毫秒。

```text
0 0x90 60 96
500 0x80 60 0
```

## 同时维护两种语言

修改文档时同时更新中英文。`scripts/test-all.sh docs` 先跑 `python3 scripts/check-docs.py --self-test`，再跑 `python3 scripts/check-docs.py`。然后用 `scripts/check-words.py` 同样跑两遍，找出窗口里没有标记或没有译文的文字。

`check-docs.py` 核对两种语言的文件、标题层级、代码块语言、表格行数、列表项和图片数，也检查相对链接、锚点、跨语言链接、英文正文、操作清单和源码中的文档路径。还检查有没有坏掉的字符（U+FFFD）、段落内的粗体标记是否成对、标题和代码块前是否空行，以及每个故事在下面的表里有没有一行。

## 故事和截图

用 `scripts/test-all.sh 故事名` 单独跑。这个脚本会隐藏故事的窗口。双人故事的图片在各自目录里。

| 故事名 | 检查什么 | 看哪些图 |
| --- | --- | --- |
| `agent` | MCP 消息长度和错误、默认关闭、拒绝、允许、取消、同名连接撤销、编曲、测量、两份并轨和断开 | anna/agents.png、question.png、connected.png、working.png、clients.png |
| `alternatives` | 建两个备选，播放时切换，在各自里面撤销，在列表里改名、删除和恢复。停在标签上看卡片。用标签再做一遍，窄窗口里也试。最后按上次的样子打开项目 | new.png、slow.png、main.png、second.png、list.png、rename.png、deleted.png、card.png、tab-menu.png、tab-rename.png、tabs-narrow.png、tabs-more.png、start.png、again.png |
| `arrangement` | 甲录音、选分段，乙画速度渐变、设标记和移动段落，比较导出 | ramp.png、moved.png |
| `audition-takes` | 按住分段的扬声器试听，停着和播放时各一次。对比 before.txt 和 after.txt。再试静音的轨道和 MIDI 分段 | from-rest.png、released.png、while-playing.png、comp-again.png、muted.png、notes.png |
| `au` | DLSMusicDevice 的搜索、隐藏编辑器和播放，以及重新打开项目 | search.png、playing.png、reopened.png |
| `automation-bend` | 用小圆点和 ⌃⇧ 拖弯一段渐强和一段渐弱。在弯的线上加点、移动点，拷贝一条弯的线，再把一条变直。点和弯度由脚本自己核对。比较矮的和高的轨道 | dots.png、bending.png、bent.png、cut.png、copied.png、low.png、high.png |
| `automation-regions` | 拖动、粘贴、重复一个下面有音量曲线的片段。回答提问，记住回答，再移到没有这个发送的轨道。带走的点和片段的位置由脚本自己核对 | question.png、moved.png、pasted.png、remember.png、repeated.png、menu.png、left-behind.png、settings.png |
| `autopunch` | 用假的麦克风在一段音里自动插入，没到范围就停，从范围后面开始，录按住的键，把范围之前弹的也留下来，再重新打开这首歌。punched.wav 里只有第 2 到 6 秒是新的音 | strip.png、inside.png、punched.png、nothing.png、refused.png、notes.png、captured.png、reopened.png |
| `bounce-kinds` | 并轨成 CD 用的 WAV，在通知里看响度。下一次并轨又从平常的格式开始 | wav-24.png、wav-16.png、done.png、again.png |
| `bounce-m4a` | 在 Mac 上并轨成 M4A，在通知里看响度 | m4a.png、done.png |
| `bounce-range` | 选择并轨的范围：按名称、拖移两端和中间、用按键、输入位置。位置写错时不并轨。两端滑动过去，打开“减弱动态效果”时立刻到达 | whole.png、selected.png、cycle.png、dragging.png、dragged.png、wrong.png、typed.png、keys.png、motion-0.png 到 motion-4.png、reduced.png、lowest.png |
| `capture-midi` | 不录音弹几个音，再用 ⇧R 留下来，绕着循环时留成几个分段。没有人弹过时，有一条提示说明 | nothing.png、playing.png、menu.png、takes.png |
| `chain` | 导入合成底鼓和贝斯，在 Compressor 和 Gate 的窗口里接上底鼓，确认 Gate 有“阈值”手柄，比较“没有输出”、侧链压缩、独奏和 Gate 的并轨 | menu.png、compressor.png、solo.png、gate.png |
| `chords` | 共同写和弦，移动段落后核对位置 | chords.png |
| `delay` | 按音符拖动“时间”，拖动“反馈”，放弃一次拖动，再看“来回”的两行出现和消失。播放时墙会亮起来，“冻结”保持循环。最后是矮窗口。也可以用 `MOSS_DRIVE_LANGUAGE=zh-Hans` 运行 | time.png、pull.png、ping-1.png 到 ping-4.png、playing-1.png、held.png、low.png |
| `dynamics` | 给一条轨道加上 Limiter、Gate、Compressor 和 Gain。播放时拖动手柄（Compressor 除外），放弃一次拖动，用提示结束“差值”，再把 Gain 的扇形一次拖到合上又拉开。歌曲停着时，弹一个和弦，依次经过这四个效果器。最后是矮窗口。也可以用 `MOSS_DRIVE_LANGUAGE=zh-Hans` 运行 | limiter-playing.png、limiter-pull.png、limiter-delta.png、limiter-live.png、gate-playing.png、gate-live.png、compressor-live.png、gain-playing.png、gain-pull.png、gain-live.png、low.png |
| `drag-preview` | 拖进来的文件在松手之前只改变预览，按住 ⌃⇧ 时也一样 | anna/preview.png、exited.png、dropped.png |
| `drums` | 用鼠标敲鼓垫，拖衰减和一个层次，中途按 Esc，从鼓垫的菜单选声音再撤销，拷贝鼓垫，然后是“混音”、现场演奏和矮窗口。也可以用 `MOSS_DRIVE_LANGUAGE=zh-Hans` 跑 | loud.png、soft.png、pull.png、shape.png、menu.png、sounds.png、mix.png、playing.png、low.png |
| `eq` | 拖动频段 5 的点，再拖一次然后放弃，接着拖 Q 和“范围”。播放时频段跟着声音动，“独奏”只放这一段，“根据声音设定”找到它的阈值。最后按 Delete 关掉频段。也可以用 `MOSS_DRIVE_LANGUAGE=zh-Hans` 运行 | before.png、after.png、pulling.png、q.png、playing.png、solo.png、listening.png、threshold.png、off.png |
| `everything` | 只用自带乐器编曲、校音、选分段、混音和导出，对比宽窄窗口 | arp-1440.png、pitch-1120.png、comp-1120.png、mixer-1440.png、export-1120.png |
| `export` | 比较分轨文件，并轨中继续编辑，并轨前后声音相同 | dialog.png、bounced.png |
| `export-names` | 用轨道编号、名称和自己的文字组合文件名，也在较矮的窗口里试。向同一个文件夹导出两次：第二次先显示新的名称，然后才写入 | names.png, template.png, low.png, taken.png |
| `favorites` | 乙给一个插件加星标，把另一个放进新的分组。甲都看不到，歌曲也不变。乙重新启动后两样都在，设置里也有 | ben/star.png、menu.png、group.png、search.png、settings.png、groups.png、favorites.png |
| `flexpitch` | 合成单声部旋律，同时改音高和增益，撤销、六个把手、移动、修剪、拆分接合、校音、转 MIDI 和整段移调，逐采样比较 | 两边的 editor.png 看选中音和把手，anna/menu.png 看右键菜单，anna/tracks.png 看拉高的轨道和片段检查器 |
| `freeze` | 从菜单冻结轨道，拖动被拒绝，在提示里解冻，移动片段，撤销后重新冻结 | frozen.png、menu.png、refused.png、plug-in.png、moved.png、changed.png、again.png |
| `gain` | 拖片段的增益线：两个片段一起、微调、按 Esc、超过满刻度、循环里，以及矮的和高的轨道 | hover.png、holding.png、together.png、fine.png、pointer.png、loud.png、loop.png、low.png、tall.png |
| `groups` | 甲连选、建组、改名，在乙拖推子时加成员。核对片段联选和 ⇧G，再逐采样比较合成测试音 | settings.png、membership.png、drag.png、suspended.png |
| `instruments` | 甲导入 MIDI，打开三件乐器，拖长小军鼓的衰减、换它的声音、拖片段到轨道头，并在 Sampler 中拖动循环。两人都打开 Sampler 的三页。乙在中文界面改滤音器、加音符。两份 shared.wav 有声音且逐采样相等 | anna/Synth.png、anna/Drums.png、anna/Drums-sounds.png、ben/Drums.png、两人的 Sampler-Sample.png、Sampler-Mapping.png 和 Sampler-Modulation.png、ben/notes.png |
| `interface-size` | 开着一首歌，在设置里把界面改成 150%。在变大的窗口里打字、点击，再改回 100% | choices.png、settings.png、larger.png |
| `join` | 录几遍，拼合成，展平后接合，再用展平并合并。每次都得到一个用新文件的片段 Vocals，撤销后各段恢复。项目音频里新文件显示为已使用，原来的录音归入“未使用”，撤销后两者互换。最后循环这个片段，再从右键菜单把每一遍接成一个 | menu.png、flat.png、joined.png、merged.png、files.png、unused.png、files-small.png、undone.png、looped.png、loops-joined.png |
| `language-setting` | 甲在设置里选中文，重新打开，再用同样的办法换回英文。选好以后那一行提示下次启动时生效，由 Moss 写出的共享项目始终不变 | anna/chosen.png、chinese.png、song-chinese.png、chosen-back.png、ben/row.png |
| `languages` | 甲的窗口是中文，乙的是英文。两人轮流编辑、撤销和重做，也在断开时各自编辑。两边的项目完全相同，历史各用各的语言，甲的撤销被拒时用中文说明原因 | 两人的 history.png |
| `loops` | 拖片段边缘循环，搭档连续粘贴 | handle.png、looped.png、pasted.png |
| `menus` | 在 Linux 上按 F10 打开窗口里的“文件”菜单，走到“编辑”，再关上。之后空格仍能播放和停止歌曲 | closed.png、file.png、edit.png |
| `midi-light` | 歌曲停着时，LCD 里的圆点是暗的，MIDI 键盘按下和松开琴键时各亮一下，然后自己熄灭。鼠标停在上面会说明它的意思 | rest.png、lit.png、after.png、tip.png、narrow.png |
| `midi-takes` | 绕着循环录音符，展开分段，改选另一个，打开它的音符，再撤销 | menu.png、second-pass.png、open.png、take-menu.png、editor.png |
| `midifx` | 甲插琶音器并选预置，甲一笔画过五步，乙那边也有。乙改速度、加音符。从和弦中间播放查 middle.txt，逐采样比较并轨。写回后检查十六个音的时间、长度、键号、力度，比较 shared.wav 和 written.wav，再撤销。给一个键存和弦，再去掉其中一个音。选择“小调”，改一个音后撤销。选择“更轻的触键”，拖动“曲线”。选择 Dotted Echo，拖动“重复”。选择 Piano Hands，拖动“人性化时序”，点骰子。每次编辑后两边一致 | anna/Arpeggiator.png、drawn.png、harp.png、Chord.png、Transposer.png、Velocity.png、NoteRepeater.png、Randomizer.png、mixer.png、chain.png、inspector.png、ben/notes.png |
| `mixer-slots` | 在最小窗口中记录添加乐器轨道前后的插槽位置。两次都打开“发送”和“输出”，再打开乐器和立体声输出通道条上的“音频效果”，以及立体声输出通道条上的“组” | audio.png、instrument.png |
| `mixing` | 总线、发送、效果、独奏和自动化曲线 | eq.png、reverb.png、solo.png、curve.png |
| `monitor` | 模拟输入，核对轨道头、通道条和设置里的监听 | header.png、strip.png、settings.png |
| `new-track` | 搜索乐器并一次建几条轨道、撤销、只在一台电脑上开的麦克风、选好的输出被别人删除、两人同时面对空歌的卡片、拖入文件，以及智能体准备录音 | anna/search.png、details.png、microphones.png、no-output.png、empty.png、file.png |
| `pending-take-back` | 乙录音时，两人同时移动段落，乙的那一步还不能收回。甲只收到一次提示，“成员”里一直有一行字，乙退出以后、甲重新打开歌曲以后也在。乙回来以后就消失 | before.png、pending.png、offline.png、reopened.png、settled.png |
| `play-together` | 每个人都选一次“一起”把对方带进来，再两个人同时选。气泡或说明打开时，空格键仍为两个人播放。有人离开时说明会跟着变。谁在一起听由故事自己检查 | ben/alone.png、together.png、invited.png、help-alone.png、anna/brought-in.png、help-together.png、narrow-brought-in.png、narrow-help.png、people.png |
| `plugins` | 用指南的例子编译 CLAP，同意、检查、插入、换版、拒绝坏版本，比较双方导出 | agents.png、question.png、plugins.png |
| `prints` | 只有甲装了效果器时，比较乙收到新声音前后的播放和并轨 | older.png、printed.png |
| `project-audio` | 循环录音、统计使用次数、试听未使用的文件、添加和撤销、搜索、展开并拖入歌曲 | empty.png、files.png、takes.png、copies.png、unused.png、playing.png、added.png、undone.png、search.png、open.png、dragged.png、small.png |
| `project-menu` | 在启动窗口右键点项目和它的画面，移到废纸篓前先问，移走一个，再把一个共享过的从列表中移除 | menu.png、picture.png、forgotten.png |
| `regions` | 交叉渐变、曲线、倒转、伸展和正常化 | cross.png、curve.png、reverse.png、stretch.png、normalize.png |
| `release-notes` | 新版本的更新说明。窗口小的时候，右边的滑块表示下面还有内容，拖它能看到最后几条 | offer.png、small.png、end.png |
| `sampler` | Sampler 的窗口。甲把采样拖进去，键入循环的两端，按住一个音时拖动循环结束点。故事在输出端读电平：听到的就是手里的循环，松手前乙什么也收不到。然后甲试遍循环的几种方式，让 Moss 查找一个循环，再按瞬态切片，拖动一条分界线，用 MIDI 键盘和电脑键盘各弹一个键把它给一个切片。在“映射”页拖动一个区域，键入它的增益和根音，移除它再撤销，然后把全部采样从 C1 起映射。甲再添加一个轮换采样；甲拖动这个区域时，乙把它移除。在“调制”页，甲让 LFO 1 调制截频。乙的文件夹里有 1-received.png、4-ben.png、7-ben.png 和 10-ben.png | 1-drop.png、3-in-the-hand.png、4-let-go.png、5-way-0.png、5-way-1.png、5-way-2.png、5-found.png、6-slices.png、7-learns.png、8-low.png、8-off.png、9-again.png、10-before.png、10-in-the-hand.png、10-pulled.png、10-from-c1.png、11-round-robin.png、11-gone.png、12-modulation.png、12-arc.png |
| `server` | 本机服务器验证密钥、加入、通话、静音、重连和迁移 | settings-sharing.png、join.png、call.png、silenced.png、rejoin.png、moved.png |
| `song` | 只有甲有乐器，导入 MIDI，检查弯音、踏板和同时录乐器与人声 | imported.png、bend.png、playing.png、watching.png |
| `stack-dialog` | “创建 Track Stack”的两张卡片，名字里的字母，名字和颜色一步撤销，音乐键入打开时选十一条轨道，以及选择里有 Stereo Out | summing.png、folder.png、named.png、created.png、many.png、refused.png |
| `stacks` | 创建、嵌套、收起、展开、混音器和智能体操作 | dialog.png、nested.png、closed.png、expanded.png、mixer.png、agent.png |
| `takes` | 录音、分段菜单、文件夹遮挡、末圈波形和补录 | during.png、menu.png、overlap.png、loop.png、punched.png |
| `templates` | 把歌曲存成模板、替换模板、从启动窗口开始项目、在那里改名、移到废纸篓前先问 | dialog.png、begun.png、start.png、menu.png、rename.png |
| `tracks` | 多选、移动、推子联动、接线、录音启用和导出 | selected.png、moved.png、faders.png、routed.png、armed.png、export.png |
| `wave-synth` | 尚未完成的 Wave Synth 的窗口，运行器用 `MOSS_WAVE_SYNTH=1` 打开它。甲选波表、转动位置、设滤音器和包络、画一个 LFO、用 Escape 返回，再重新打开歌曲。乙用中文看每一页。然后甲把 LFO 1 拖到位置上，乙同时转动它；甲在播放时换十个预置，把 Reverb 移到 Drive 前面，其余都用键盘：矩阵里加一个调制、搜索、存一个自己的预置。文字都不能被截断，两边都要看到位置旋钮外的弧线 | anna/1-sound.png 到 11-save.png，ben/sound.png、每页一张、tables.png、macro.png、ring.png、small.png |
| `who-is-where` | A 去另一个备选。B 在“成员”里看到她在哪里，A 两次改变速度时，B 看到标签上的卡片跟着更新。点“前往”就打开那个备选，歌曲继续播放。“一起”在那里是灰色的，回到主版本又能用。A 删除 B 打开的备选。提示消失后，B 查看标签上的删除线和卡片说明，再在最窄的窗口里打开“编辑备选”恢复它 | one-song.png、main.png、away.png、ben/card.png、gray.png、help.png、deleted.png、deleted-card.png、deleted-list.png、narrow-deleted-list.png、restored.png、narrow.png |
| `window-size` | 关闭并重新打开一首歌十次，故事自己检查窗口每次都一样大。改了项目窗口以后，还要在 Mac 上检查可见窗口的标题栏。在 `scripts/ui-tests/window-size.txt` 开头的 `run-one-window.sh` 命令前加 `MOSS_DRIVE_VISIBLE=1` | first.png、last.png |
| `zoom` | 用 ⌘+、⌘−、在标尺里拖动，以及用缩放工具在轨道区和钢琴卷帘里缩放，再退回来。故事自己按点到了什么检查画面。拉高钢琴卷帘，拖动两个缩放滑块，再缩窄窗口，直到滑块消失 | hint.png、ruler.png、drag.png、zoomed.png、notes-drag.png、notes.png、roll-low.png、roll-high.png、roll-sliders.png、roll-narrow.png |
