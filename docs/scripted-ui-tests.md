# 用脚本操作 Moss

## 全部跑一遍

```sh
scripts/test-all.sh
```

依次跑代码格式、clippy、全部测试，以及 `scripts/ui-tests/` 里的每个 `*.py` 和 `*.txt`，每项一行 `PASS` 或 `FAIL`。有一项失败就返回 1，并显示失败的地方。新加的 `*.py`、`*.txt` 文件会自动算进去，所以它要能单独跑通，不能依赖别人的插件。加上名字只跑几项，例如 `scripts/test-all.sh prints song`，写错名字返回 2。日志在 `target/test-all/名字.log`，截图和并轨文件在旁边的 `target/test-all/名字/`，再跑同一项时会清空。设了 `CARGO_TARGET_DIR` 就放在那里面。

为了每次测的都一样，它不理会手动试验留下的 `MOSS_*` 环境变量，只认 `MOSS_DRIVE_TIMEOUT`（每个故事最多多少秒，默认 300）。故事用的是它先编译好的发布版，编译不过就不跑故事。中途停掉时，正在跑的那一项也会一起结束。`.txt` 脚本只检查每条命令是否成功，写出的状态和截图要自己看。

## 单独跑一个

在仓库根目录运行。普通构建没有这些命令。两个进程各用一份脚本、一个输出目录。

```sh
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
scripts/ui-tests/run-one-window.sh target/a a.txt --demo
```

第三个参数起是 Moss 自己的选项。没有选项时从启动窗口开始，`--demo` 直接打开演示工程，`某.moss` 打开一个工程。

脚本须已存在，可以是空文件。启动器离线编译 release，默认静音、隐藏、遇错退出。相对路径以输出目录为准，里面有 `stdout.log`、`stderr.log` 和独立的 `settings/`。默认 120 秒后只终止本次启动的 Moss，返回 124。可设 `MOSS_DRIVE_TIMEOUT=300`、`MOSS_DRIVE_VISIBLE=1`、`MOSS_DRIVE_STRICT=0`，或 `MOSS_DRIVE_BUILD=0`（不再编译，例如同时启动两个 Moss 时）。

也可直接运行 `target/release/moss --mute --drive a.txt --drive-hidden --drive-strict`。去掉 `--drive-hidden` 使用真实窗口。直接运行时配置文件夹在临时目录，可用 `--profile` 或 `MOSS_DRIVE_SETTINGS` 指定。新工程的默认位置是配置文件夹里的 `Projects/`，不会碰 `~/Music`。默认看不到任何插件，要用的插件文件夹写在 `MOSS_DRIVE_PLUGINS` 里，多个用冒号隔开。两种方式都用 GPUI 分发输入、绘制截图，无需辅助功能或录屏权限。

脚本里的 Moss 从不打开麦克风。它有 8 个输入，录音录到的是静音，`microphone 440` 之后是 440 Hz 的正弦波，后一个输入总比前一个轻一点，`microphone 0` 恢复静音，`microphone off` 则完全没有信号，如同设备没有开。隐藏时插件窗口也不出现，只在 `state` 里记为 `window open`。

在仓库根目录运行 `scripts/ui-tests/run-two-windows.sh target/chain scripts/ui-tests/chain.py`。两份隐藏静音的 Moss 导入合成的底鼓和贝斯，比较 No Output、侧链压缩、独奏和 Gate 的 WAV。面板菜单用 `click #side-chain`。状态里的 `side chain` 后面是源轨名。两个人的文件和截图在各自的子目录里。

`scripts/ui-tests/run-two-windows.sh target/flexpitch scripts/ui-tests/flexpitch.py` 用合成的单声部旋律测试两人同时改音高和增益、撤销、六个把手、移动、修剪、切开接合、校音、转 MIDI 和整段移调，最后逐采样比较两份 WAV。等 `here pitch notes 8` 后用 `#pitch-note-2` 和 `#pitch-2-Gain` 操作第 3 个音。各自目录下的 `editor.png` 显示选中的音和把手。Anna 的 `menu.png` 显示右键菜单，`tracks.png` 显示轨道拉高后的音符和片段检查器。

多路乐器的按钮是 `#add-output-bus` 和 `#remove-output-bus`。总线状态的 `input "Kit" pair 2` 表示乐器 Kit 的第二对输出。无需安装插件的双人测试可用 `cargo test --offline -p moss-project-session --test track_renders output_pairs`。

## 示例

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

UTF-8，每条命令以换行结束。跳过空行和以 `#` 开头的注释。写完一行即可等回复，再向**同一文件追加**。读到文件末尾会继续等。标准输出立即刷新，回复为 `ok 序号 原命令` 或 `failed 序号 原命令: 原因`，从 1 开始。严格模式首次失败返回 1，否则继续。

- `windows` 在同一行列出窗口，`window 2` 按列表编号选窗口，也可用标题片段或 `main`、`settings`、`start`。只选已经打开的窗口。当前窗口关掉以后，例如从启动窗口打开了工程，会自动换到新的窗口，没有窗口时最多等 15 秒。
- `choose 路径或按钮` 回答 macOS 的下一个文件面板或提问，写在触发它的命令之前或之后都行。脚本看不到这些面板。
- `size 1120,620` 改变窗口内容的大小。
- `key cmd-t`、`keydown a`、`keyup a` 使用 GPUI 键名。先点文本框，`type 一段文字` 通过输入法接口一次插入。
- `click`、`double`、`right`、`move`、`down`、`up` 后接目标。拖动用 `drag 起点 终点 [修饰键] [毫秒]`，默认 160 毫秒。滚动用 `scroll 目标 dx dy`，单位为逻辑像素。修饰键如 `cmd-shift`、`alt`、`ctrl`。
- 目标可写窗口左上角起算的 `162,250`、`#play` 或 `"Browser"`。后两种取中心，可加偏移，如 `#play+3,-2`。用 `text 文件` 查看已登记的控件、文字和左、上、宽、高。自绘时间线等未登记部分用坐标。Retina 截图像素需除以缩放倍数。
- `wait 0.5` 等半秒。`wait-for "文字" [秒]` 和 `wait-gone "文字" [秒]` 等登记文字包含或不再包含指定内容，默认 5 秒。`wait-idle` 等按键处理完且连续两帧窗口和控件一致，最多 5 秒。后台任务另行检查。
- `shot 文件.png` 带鼠标箭头。`state 文件` 按固定格式逐行写出当前工程：前半部分是速度点、标记、段落、轨道（最后是总线和总输出）、去向、发送、自动化曲线、插件和自带效果器的旋钮、region、音符、弯音和踏板等控制器，`transport` 那行起是这台电脑自己的状态，包括不是 Read 的自动化模式（`mode`）、选中的东西、声卡、分享状态和邀请、通话（`call` 和 `caller`）、在线的人、正在做的事和最近的提示。两个人打开同一个工程时，前半部分只有以 `here` 标出的内容可以不同。`clock 文件` 写入本机单调时钟纳秒、播放头位置（tick）和播放状态。`quit` 直接退出。要看退出前的提问，用 `key cmd-q`。
- 单独检查窄面板可用 `target/release/moss --mute --show controls --capture controls.png 0`。

## 通过 MCP 编曲

```sh
scripts/ui-tests/agent.py target/agent
scripts/ui-tests/plugins.py target/plugins
```

复用下面的双人脚本。Python 扮演客户端，向 Anna 的 `moss mcp --profile …` 发请求，不启动外部 agent。检查超长和损坏的消息、默认关闭、拒绝和允许、取消、同名连接之间的撤销限制、编曲、测量、撤销、两份并轨和断开。声音来自临时生成的脉冲文件，不录麦克风。运行目录的 `anna/` 有 `agents.png`、`question.png`、`connected.png`、`working.png`、`clients.png`。也可以用 `scripts/ui-tests/run-two-windows.sh target/agent scripts/ui-tests/agent.py`。

`plugins.py` 用给 agent 的说明里的例子和命令编译一个 CLAP，走一遍同意、检查、插入、换新版和拒绝坏版本，并比较两个人导出的声音。头文件默认用 `scripts/ui-tests/clap`，里面只有例子用到的部分，例子用到新的名字时要补上。`MOSS_CLAP_INCLUDE=…/clap/include` 换成官方的头文件。

## 通道条编组

在仓库根目录运行 `scripts/ui-tests/run-two-windows.sh target/groups scripts/ui-tests/groups.py`。两份隐藏静音的 Moss 使用 1440×900 的工程窗口。Anna 连选通道条，建组并改名。Ben 拖推子时 Anna 加入另一条轨道。点一个片段时 Ben 选中两个，Anna 按 ⇧G 后只选中一个。最后逐采样比较两份 WAV。脚本只导入合成的测试音。

用 `text strips.txt` 查每个 `#group-slot` 的文字和位置。菜单里有 `#new-group`、`#group-settings` 和 `#groups-active`。设置面板中 `#group-member-0` 是第一条通道条，`#group-send-0` 是发送 1，`#close-groups` 关闭面板。图片在本次运行的 anna 和 ben 文件夹里。

## 虚拟 MIDI 键盘

```sh
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
cargo run --offline -p moss-midi-input --example virtual_keyboard -- "Keys A" --pattern 120 4
```

看到 `ready Keys A`，确认接收端已连接后按回车。上例演奏四小节，含力度变化和延音踏板。把 `--pattern 120 4` 换成文件名可播放事件表。省略文件名或用 `-` 时从标准输入读到 EOF 开始播放。

每行写从起点算起的毫秒数、状态字节、两个数据字节，按时间排序。可用十进制或 `0x` 十六进制。例子中间隔 500 毫秒。

```text
0 0x90 60 96
500 0x80 60 0
```

## 两个人

在仓库根目录运行，需有 Python 3，只用标准库。

```sh
scripts/ui-tests/run-two-windows.sh target/mix scripts/ui-tests/mixing.py
```

只编译一次，启动两个隐藏、静音的 Moss。Anna 把空的演示工程另存后分享，Ben 在本机加入。每次运行都会在输出目录中新建一个文件夹，路径印在第一行。里面的 `anna/` 和 `ben/` 各有自己的设置、命令、日志、截图和并轨文件。脚本结束或出错时两个进程都会退出。

自己写故事时，用 `anna.do("key x")` 操作窗口，`ben.state()` 读本机状态，`together(左边的命令, 右边的命令)` 同时操作。每步用 `agree()` 等两边工程一致，忽略 `here` 和从 `transport` 开始的本机状态（包括 `solo`），15 秒后仍不一致就列出差异。`expect(文字)` 还会检查两边的工程都含有这段文字。导入或录音后用 `player.files(2)` 等至少两个片段的录音都传到这台电脑，用 `player.sounds()` 等所有片段都按现在的样子发声。只等 `here Ready` 这样的文字，第一个到达时就会往下走。`anna.slot(1, "output-slot")` 给出调音台第二条通道上这个控件的位置，通道条多一行少一行都不用改脚本。`compare("mix.wav")` 比较两边同名的并轨文件，返回左右声道的采样、峰值和最大差别（dBFS）。Moss 说这次并轨少了什么时它会失败，因为两边少了同一条轨道时听起来仍然一样。故事里本来就该有的提示用 `remark=` 写明。

检查自带乐器时，两边都留空插件目录。

```sh
scripts/ui-tests/run-two-windows.sh target/instruments/pair scripts/ui-tests/instruments.py
```

Anna 导入 MIDI，依次打开 Synth、Drums 和 Sampler，再把一个音频片段拖到轨道头。Ben 改滤波器，在钢琴卷帘里加音符。脚本比较两边的 `shared.wav`，检查非静音和逐采样相等。面板截图在 `anna/Synth.png`、`anna/Drums.png`、`anna/Sampler.png`。状态里 `slot` 的主人是 `everybody`，`zone` 后面是文件散列、根音、帧区间和倒放开关。`here sample Ready` 表示这台电脑已经拿到文件。

- `#instrument-slot` 打开面板，`#instrument-presets` 弹出预设，`#preset-0` 是第一项。
- `#pad-38` 选军鼓并试听。拖 `#knob-2001` 改截止频率。
- `#zone-0` 选第一个分区，`#sample-0` 到 `#sample-4` 依次为头、尾、循环头、循环尾、交叉长度。后三项要先点 `#sampler-Loop`。上下拖 `#zone-field-0` 到 `#zone-field-8` 调整分区下方从左到右的各项。

检查 MIDI 效果和量化面板也用两个隐藏、静音的窗口。

```sh
scripts/ui-tests/run-two-windows.sh target/midifx scripts/ui-tests/midifx.py
```

Anna 用 `#midi-fx-add` 插入琶音器并选预设。Ben 点 `#midi-fx-slot` 打开面板，用 `#knob-3001` 改速度，在钢琴卷帘加音。两边从和弦中间播放，检查 `middle.txt` 的播放位置，再比较整首并轨的每个采样。Anna 点 `#region-more` 查看量化参数，用 `#apply-midi-fx` 写回。脚本检查十六个音符的时间、长度、键号和力度，对比写回前后的 `shared.wav` 和 `written.wav`，然后撤销。看 `anna/Arpeggiator.png`、`anna/Chord.png`、`anna/mixer.png`、`anna/chain.png`、`anna/inspector.png` 和 `ben/notes.png`。

两边默认都没有插件。只给一个人装插件，用 `MOSS_DRIVE_PLUGINS_ANNA` 或 `MOSS_DRIVE_PLUGINS_BEN` 指定文件夹。

`scripts/ui-tests/prints.py` 检查 Ben 没有装某个效果器时听到的是否和 Anna 一样，默认用苹果自带的 `AUDelay`。换成别的效果器时写出名字。它每次的声音要相同，带随机调制的混响不行：

```sh
scripts/ui-tests/run-two-windows.sh target/prints scripts/ui-tests/prints.py
MOSS_EFFECT="效果器名" MOSS_DRIVE_PLUGINS_ANNA=插件文件夹 \
    scripts/ui-tests/run-two-windows.sh target/prints scripts/ui-tests/prints.py
```

`scripts/ui-tests/song.py` 检查 MIDI 文件、弯音和踏板，以及同时录乐器和人声。乐器只有 Anna 有，默认是苹果自带的 `DLSMusicDevice`：

```sh
scripts/ui-tests/run-two-windows.sh target/song scripts/ui-tests/song.py
MOSS_INSTRUMENT="乐器名" MOSS_DRIVE_PLUGINS_ANNA=插件文件夹 \
    scripts/ui-tests/run-two-windows.sh target/song scripts/ui-tests/song.py
```

`scripts/ui-tests/arrangement.py` 检查速度变化、标记和段落：一个人录音、分段，另一个人画速度渐变、挪动段落，两边导出的声音相同：

```sh
scripts/ui-tests/run-two-windows.sh target/arrangement scripts/ui-tests/arrangement.py
```

`scripts/ui-tests/export.py` 检查分轨导出和原位并轨：两边导出的文件相同，一个人并轨时另一个人照样改工程，并轨前后听到的一样：

```sh
scripts/ui-tests/run-two-windows.sh target/export scripts/ui-tests/export.py
```
