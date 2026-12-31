<p align="center">
  <img src="docs/images/logo.png" width="112" alt="Moss 标志">
</p>
<h1 align="center">Moss</h1>
<p align="center">Moss 是一款数字音频工作站（DAW），支持 Mac，Linux 和 Windows 也有早期的源码构建版本。即使只有一个人装了插件，两个人也能同时做同一首歌。</p>
<p align="center">
  <img src="https://img.shields.io/badge/macOS%2014.4%2B-Apple%20silicon-40566b" alt="仅支持搭载 Apple 芯片、运行 macOS 14.4 或更高版本的 Mac">
  <img src="https://img.shields.io/badge/Rust-1.100.1-995331" alt="Rust 1.100.1">
  <img src="https://img.shields.io/badge/Audio%20Units%20%2B%20VST3%20%2B%20CLAP-Instruments%20%26%20effects-584d86" alt="支持音频单元（Audio Units）、VST3 和 CLAP 乐器和效果器">
  <img src="https://img.shields.io/badge/Sharing-Experimental-356658" alt="共享项目还在试验阶段">
</p>
<p align="center">
  <a href="#快速开始">快速开始</a> ·
  <a href="#主要功能">主要功能</a> ·
  <a href="#两个人怎么合作">两个人怎么合作</a> ·
  <a href="#现状和计划">现状和计划</a> ·
  <a href="#程序结构">程序结构</a> ·
  <a href="#开发">开发</a> ·
  <a href="docs/zh/README.md">中文文档</a> ·
  <a href="README.md">English</a>
</p>

![Moss 主窗口里的歌曲，轨道区的 MIDI 片段和音频片段沿标尺排列](docs/images/moss.png)

## 为什么用 Moss？

你用合成器写了一段和弦，搭档没装这个插件。你把和弦并轨成音频发过去，搭档刚剪好主歌，你又改了一个和弦。换上新文件，之前剪过的地方还得重新对齐。

在 Moss 的共享项目里，**你的 Mac 负责把合成器的声音做成音频，两个人都能剪**。搭档可以把片段拆分，挪一半到副歌。你再改和弦，声音会跟着更新，搭档剪好的地方都还在。

## 快速开始

Moss 还在开发早期。macOS 版需要**搭载 Apple 芯片、运行 macOS 14.4 或更高版本的 Mac**。Linux 和 Windows 有早期的源码构建版本。这里介绍仓库里的代码，发布版可能还没有全部功能。

### 安装

从本仓库的 [Releases 页面](https://github.com/MiaoYinMusic/moss/releases)下载最新版的 `Moss-…-arm64.zip`，解压后把 `Moss.app` 移到“应用程序”文件夹。

从 0.2.5 开始，Moss 用 Developer ID 签名，并经过 Apple 公证。第一次打开用浏览器下载的副本时，macOS 只会问一次是否打开从互联网下载的 app。

0.2.4 和更早的版本没有公证，第一次打开会被 macOS 阻止。如果你信任下载的文件，请前往**系统设置 → 隐私与安全性 → 仍要打开**，确认打开 Moss。

开启自动更新后，Moss 每小时到 GitHub 检查一次新版本，下载并校验后，等你退出时安装，不需要 GitHub 账号。0.2.8 和更早的版本要装好 [GitHub CLI](https://cli.github.com)（`gh`）并登录才能自动更新；没有的话，手动下载一次最新版即可。想立即检查，选 **Moss → 检查更新…**。可以在**设置 → 通用**里关闭自动更新。

### 自己编译

需要 Xcode 命令行工具和 rustup。仓库里的[配置文件](rust-toolchain.toml)指定了 Rust 版本。打包脚本离线编译。首次编译前，在仓库根目录运行 `cargo fetch --locked --target aarch64-apple-darwin` 缓存依赖。然后运行下面的命令，生成并打开 `target/Moss.app`。自己编译的 Moss 不会自动更新。

```sh
scripts/bundle.sh --open
```

### 在 Linux 上编译

Linux 支持还在早期。Moss 能编译和打开，但在 Linux 上还不能导入音频文件、用 MIDI 键盘、语音通话或使用插件。[Linux 指南](docs/zh/guide/linux.md)里有更多说明，比如在 Linux 上还有哪些功能不能用，以及 Moss 怎样获得实时音频优先级。

Moss 通过 PipeWire 发声，用 Vulkan 绘制界面，所以需要正在运行的 PipeWire 和支持 Vulkan 的显卡驱动。在 Debian 或 Ubuntu 上安装编译需要的软件包：

```sh
sudo apt install libasound2-dev libpipewire-0.3-dev libclang-dev libdbus-1-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libfontconfig-dev libx11-xcb-dev
```

安装 rustup。仓库里的[配置文件](rust-toolchain.toml)指定了 Rust 版本，rustup 第一次使用时会自动安装它。不要改用别的版本。然后在仓库根目录编译并运行 Moss。`MOSS_COMMIT` 会把提交号加进 `moss --version` 的输出。想更快地编译调试版，去掉 `--release`，运行 `target/debug/moss`。

```sh
MOSS_COMMIT=$(git rev-parse --short HEAD) cargo build --release -p moss
target/release/moss
```

`scripts/test-all.sh` 在 Linux 上也能跑。[linux-skips.txt](scripts/linux-skips.txt) 里列出的检查会跳过，因为它们要用到 Moss 在 Linux 上还没有的功能。第一次跑之前先运行 `cargo fetch --locked`。它会打开窗口，没有屏幕时先装 `xvfb`、`xauth` 和 `mesa-vulkan-drivers`，再运行 `xvfb-run -a scripts/test-all.sh`。

### 在 Windows 上编译

装好 rustup，在仓库根目录运行 `cargo build --locked -p moss`。在 PowerShell 中用 `.\target\debug\moss.exe --version` 检查生成的程序。默认配置文件夹是 `%LOCALAPPDATA%\Moss`。Windows 目前还不能读取音频文件或录制音频。

### 第一次打开

- 在 Mac 上，Moss 从系统登记的清单里列出音频单元（Audio Units），不加载插件。Moss 也会扫描已安装的 VST3 和 CLAP 插件。**有些插件会弹出授权窗口。** Moss 会记住扫描结果，以后只检查新增或有变化的插件。扫描失败时，在**设置 → 插件**里选中插件，点**重新扫描**重试。
- **用麦克风录音时，请打开 Moss.app，不要直接运行里面的程序。** 这样 macOS 才会询问是否允许 Moss 使用麦克风。从 0.2.4 或更早的版本更新后，系统会再问一次。自己编译的 Moss 每次重新打包后也可能再问。如果之前拒绝了，可以在**系统设置 → 隐私与安全性 → 麦克风**里打开权限。

### 界面大小

觉得字和按钮太小，例如用 4K 屏幕时，打开**设置 → 通用**，在**界面大小**下面选，最大 200%。文字、按钮、轨道和线条一起变大，依然清晰，所有窗口立刻生效。Moss 只列出你的屏幕放得下的大小。这个选择只留在这台电脑上，一起做歌的人看不到。插件自己的窗口和系统的对话框大小不变。Windows 版还没有这项设置。

### 界面语言

Moss 的界面有英文和简体中文两种，默认跟随电脑：首选语言里排第一的是中文，不论简体还是繁体，就用简体中文，否则用英文。想自己选，打开**设置 → 通用**，在**语言 (Language)** 下面选好，再点**重启**。没有这个按钮的话，下次启动 Moss 时生效。**界面还是英文时**，在 Mac 上按 `⌘,`，在 Linux 上按 `Ctrl+,` 打开设置。在第一个标签页的 **Language** 下面选**简体中文**，再点 **Restart**。没有这个按钮就重新打开 Moss。

有些文字在两种语言里都是英文：

- **歌曲里的名字**，比如 Audio 1 和 Stereo Out。它们属于项目，一起做歌的人看到的都一样。
- **效果器和乐器的名字**，比如 Compressor 和 Sampler。两个人的界面语言不同，说的也还是同一样东西。Track Stack、Flex Time 这几个 Logic Pro 的叫法也不翻译。
- **给智能体的回答和命令行的输出。** 不管你的界面用哪种语言，智能体读到的都一样。

### 录一段试试

在启动窗口的**新建项目**下面填好项目名，点**创建**。

- **录键盘**时，按 `⌥⌘S` 新建软件乐器轨道。如果看不到检查器，按 `I` 打开。点通道条上的**乐器**，选 **Synth**、**Drums**、**Sampler**，或一个音频单元、VST3、CLAP 乐器。几种格式同名时，菜单会在名字后面标出格式。可以用 MIDI 键盘弹，也可以按 `⌘K` 用电脑键盘弹。跟着歌弹了一段，没按 `R`，按 `⇧R` 就能把这段留下来。
- **录人声**时，按 `⌥⌘A` 新建音频轨道。在**设置 → 音频**里选好声卡，再在轨道通道条最上面的插槽里选它录哪个输入，按 `⌃R` 为所选轨道启用录音。几条轨道各选不同的输入，可以一起录。按 `⌃I` 或点轨道头、通道条的 **I**，播放时也能听到自己加了效果的声音。建议戴耳机，避免啸叫。默认情况下，启用录音的轨道在停止和录音时也会监听输入。

按 `R` 开始录音，按空格键停止并保留这次录音。Moss 每改一步就存一次。按 `⌘S` 可以在历史记录里做个标记。

**一句要唱好几遍时**，在标尺上半部拖出循环范围再录音。每圈录成一个分段。从第二圈起，最后一圈没录完又不足一小节就不列入。停下后片段展开，最新的分段在最上面。在各个分段里拖过唱得最好的地方，Moss 就把它们拼成一条。点片段标题右边的小箭头看完整列表。录在已有的音频上，也会多出一个分段。想让每次录音单独成为片段，就右键点录音键，选**新片段**。同一个菜单里还可以选循环录 MIDI 时每一圈留成一个分段，默认是合在一起。

### 在一台 Mac 上开两个 Moss

要在两台 Mac 之间共享，先[设置共享服务器](docs/zh/guide/sharing-server.md)，放在自己的 Mac 上就行。只有一台 Mac 时，可以这样试。

<details>
<summary>启动第二个 Moss 并加入项目</summary>

1. 在项目窗口右上角点**共享**。还没有共享服务器时，Moss 会打开设置，把它关掉，再点对话框里的**在这台 Mac 上共享**。等邀请出现后点**拷贝**。
2. 先用 `scripts/bundle.sh` 生成 `target/Moss.app`。保持项目打开，在仓库根目录运行下面的命令。第二个 Moss 有自己的一套设置。

   ```sh
   scripts/second-moss.sh
   ```

3. 在第二个启动窗口点**加入**，粘贴邀请，点**继续**。给本地副本起个名字，点**加入**。
4. 在第二个窗口里挪一个片段，看看第一个窗口里它是不是也跟着动了。想一起听，点右上角的**一起**。之后谁按空格键，两边就一起播放。

第二个 Moss 里的用户名默认是 **Second**，可以在**设置 → 通用**里改。

</details>

## 连接 Claude Code 或 Codex

打开项目，在**设置 → 智能体**勾选**允许这台 Mac 上的智能体在 Moss 中工作**。拷贝对应客户端的命令，在终端运行，再重启客户端。命令里有这份 Moss 的实际路径和配置文件夹。从任意目录启动 Claude Code 都能连接。

只给自己刚启动的客户端点**允许**。它能读取项目、编曲和导入文件，导入的文件会共享给合作者。可以在钢琴卷帘里选几个音符，让它把这几个音弹轻些。也可以让它把整首歌的鼓改成 56% 的摇摆，把一段吉他的起音对齐到拍子，给副歌加琶音，或者把各轨调到差不多响。它用的是 Moss 自己的功能，改完的音符、标记和曲线你都能接着改。要断开连接，请到**设置 → 智能体**点**断开连接**。右上角的 **AI** 标记可以打开智能体设置。共享项目窗口较窄时，如果 **AI** 占满了共享按钮，点它会打开“共享”。这时请直接打开**设置 → 智能体**。用**历史记录**撤销它的修改，⌘Z 仍只撤销自己的操作。智能体撤销时不能覆盖你后来手动做的修改，也不会占用你的重做。见[操作清单](docs/zh/agents/action-list.md)。

## 报告问题

选 **Moss → 报告问题…**，浏览器会打开一个新的 [issue](https://github.com/MiaoYinMusic/moss/issues)，Moss 和系统的版本已经填好。不只是崩溃，用着不顺手的地方也可以写。

也可以让智能体在终端里提交。请写清楚发生了什么、本来应该怎样、怎么重现，并附上第一条命令的输出。

```sh
/Applications/Moss.app/Contents/MacOS/moss --version
gh issue create -R MiaoYinMusic/moss --label bug --title "…" --body "…"
```

issue 是公开的。不要贴邀请（`moss://…`、`moss+tls://…`）或服务器链接（`moss+server://…`）。拿到邀请的人能加入对应项目，拿到服务器链接的人能创建项目、查看列表并加入列出的项目。

## 主要功能

### 一起编曲

你改主歌的时候，搭档可以同时录副歌。两个人可以各听各的，也可以点**一起**，让播放头和循环范围保持同步。按 `⌘Z` 只会撤销自己的操作。如果撤销会覆盖搭档后来的修改，Moss 就保留原样。

![同一台 Mac 上的两个 Moss 窗口，显示同一个项目的编排](docs/images/together.png)

### 写音符，编排歌曲

Moss 的窗口布局和键盘命令沿用 Logic Pro 的习惯。双击 MIDI 片段打开钢琴卷帘。拖动音符可以改音高和位置，拖动下方的力度杆可以改力度。选中音符后按 `Q` 量化。回到轨道区，按 `⌘T` 在播放头处拆分片段。

按 `G` 显示全局轨道，编辑段落、标记、速度、拍号、调号和和弦。输入和弦时按 `Tab` 接着写下一个，改调号时勾选**移调和弦**让和弦跟着移调。

<details>
<summary>MIDI 效果和量化</summary>

点乐器上方的 **MIDI 效果**添加 Arpeggiator、Chord、Transposer、Velocity、Note Repeater 或 Randomizer。最多八个，从上到下处理。键盘和片段一起经过同一条链，录音保留原来的弹法。要手改生成的音符，选中片段，在检查器点**将 MIDI 效果应用到片段**。整条轨道的 MIDI 效果都会旁通，撤销一步即可同时恢复音符和效果。

在片段检查器的**更多**或钢琴卷帘工具栏里设置 **Q-摇摆**、**Q-强度**和 **Q-范围**，再量化。范围以音位为单位。正数只移动离网格不超过这个距离的音符，负数只移动更远的音符，零表示全部。

</details>

![钢琴卷帘里的 MIDI 音符和下方对应的力度杆](docs/images/piano-roll.png)

### 混音和并轨

按 `⇧⌘I` 导入音频。拖片段上角调整渐强、渐弱，选**拖移 → 交叉渐变**让重叠的片段交叉渐变。按 `⌃⌥G` 正常化片段增益，在检查器里选**更多 → 倒转**让声音倒着放。按住 ⌥ 拖右下角可变速不变调。

<details>
<summary>速度、Flex Time 和 Flex Pitch</summary>

打开**跟随速度**，变速时音频仍对齐拍子。空项目导入 MIDI 文件时读入全部速度变化，导出时渐变每十六分音符写一级。

录音的节奏不准时，选中它，按 `E`。Moss 会在波形上标出它听到的每一下。按 `⌃F` 打开 Flex，把某一下拖到该在的地方，或者按 `Q` 让它们全部对齐网格。**功能**菜单里的**在瞬变标记处切片**把一段循环乐段按每一下切开。录音文件始终不变，和你共享项目的人听到的也是同样的结果。

编辑独唱或独奏时，按 `E`，选 **Flex Pitch**。上下拖音符改音高，左右拖改时间。六个把手分别调开头和结尾的漂移、微调音高、增益、颤音和共振峰。选根音和音阶后用**音高修正**校音，或右键把旋律转到新乐器轨道。整段移调用片段检查器的**移调**和**微调**，和弦也可以，不用打开 Flex。

</details>

按 `X` 打开混音器，调音量和声像，在**音频效果**插槽里加效果器。Moss 自带 EQ、压缩、噪声门、混响、延迟、限制器和增益，也能用你的音频单元、VST3 和 CLAP 插件。几条轨道可以送到同一条总线，**Stereo Out** 上也能加效果器。自带效果器不用安装，搭档听到的和你一样。

<details>
<summary>组、选择轨道和 Track Stack</summary>

按住 ⇧ 点通道条名称选一排，按住 ⌘ 点名称逐条加选或取消。选中的通道条临时联动。要保留下来，点输出下方的**组**，选**新建组**，输入名字后按回车。**组设置…** 里可以改颜色、成员和联动的控制项。默认联动音量、静音和片段选择。按 `⇧G` 暂停或恢复所有组，只对自己有效。

在轨道头上按住 ⇧ 或 ⌘ 点，选几条轨道，静音、音量、颜色、输出这些就一起改。几条乐器轨道都按亮 **R**，键盘会同时弹它们，录音时各录各的片段。

选几条轨道按 `⇧⌘D`，收进一个 Track Stack。**总和堆栈**让它们经过同一条总线，可以一起加效果。**文件夹堆栈**用一个推子和一对静音、独奏按钮控制里面的所有轨道，路由不变。点左边的三角收起来，搭档那边展开还是收起由搭档自己决定。

</details>

按 `A` 显示自动化，在轨道上画音量、声像、发送量或插件参数的变化，或者把轨道设成 **Touch**，播放时直接动推子。点可以随时再改。按 `⌘B` 把循环范围或整首歌并轨成 WAV 或 M4A 文件，并显示它有多响。

按 `⌘E` 导出所选轨道，按 `⇧⌘E` 导出所有有片段的轨道。每条轨道一个 WAV，起点相同，不经过发送、总线和 Stereo Out。选**文件 → 导出 → 片段为音频文件…** 可按片段导出。要在项目里把片段变成可编辑的音频，按 `⌃B`，整条轨道用 `⌃⌘B`。一次撤销就能还原。

<details>
<summary>多路输出和侧链</summary>

乐器有多路输出时，点乐器插槽旁的 **+**，把下一对输出接到新总线。点 **−** 去掉最后一条输出总线。第一对留在乐器轨。共享项目时，搭档收到的一个版本包含所有接通的输出对。

要让贝斯给底鼓让位，在贝斯上加 **Compressor**，从**侧链**里选底鼓。独奏贝斯也能听到压缩。底鼓只用来触发时，输出选**没有输出**。用 **Gate** 可以在底鼓响时才打开声音。用**监听**听滤波后的触发信号。

</details>

![混音器通道条上的插件插槽、声像旋钮和音量推子，上方是带音量自动化曲线的轨道](docs/images/mixer.png)

## 两个人怎么合作

三件自带乐器在各自的 Mac 上发声。两个人都能改音符、预置、自动化和采样区域。可以把文件或音频片段直接拖到 Sampler 上。右键点音频片段，选**转换成新的 Sampler 轨道 · 瞬变**或**转换成新的 Sampler 轨道 · Flex 标记**，就能从 C1 开始弹切片。切片保留原起点和循环。原片段保留并静音，撤销一步即可恢复。导出和测量会列出缺少采样的片段，原位并轨时保留这些源片段。

下图是插件乐器的声音怎样到另一台 Mac。

```mermaid
flowchart LR
    A["我的 Mac 上的 MIDI 音符"] --> B["我的插件乐器"]
    B -->|生成| C["音频文件"]
    C -->|同步| D["搭档的 Mac 上可编辑的音频"]
```

Moss 把编排和声音分开同步。拆分片段不会拆开音符。你改了音符或音色，Moss 就在后台生成新音频。紧接在乐器后面、同属一人的插件效果器通常一起渲染。自带效果器通常在两台 Mac 上各自运行，夹在这些插件之间的也可能一起渲染。轨道上的其他插件效果器由各自的所有者渲染，对方不用安装。接手插件要装同一种格式。总线和主输出上的插件要两个人都装了才都能听到。见[渲染](docs/zh/development/rendering.md)。

插件乐器轨道上的 MIDI 片段默认用最新的声音。如果只想让某个片段保留以前的声音，选中它，在检查器的**版本**里选一个旧版本。想重新生成音频，可以选**轨道 → 为其他人渲染轨道**。

谁加的插件，那个插件插槽就归谁。音符两个人都看得见。

| 要改什么 | 谁能改 |
| --- | --- |
| 移动、拆分、修剪片段 | 两个人都能改 |
| 调整音频片段的增益、渐变、倒转和伸展 | 两个人都能改 |
| 轨道的音量、声像和静音，以及它们的自动化 | 两个人都能改 |
| 组、总线、发送、自带效果器 | 两个人都能改 |
| 自带乐器、它的音符和采样区域 | 两个人都能改 |
| 插件乐器的音符、量化和移调 | 乐器的所有者，或者接手的人 |
| 调整插件的设置或更换它 | 这个插件插槽的所有者 |
| 旁通或移除当前版本支持的音频效果器 | 两个人都能改。乐器前的 MIDI 效果跟随乐器的编辑权限 |
| 独奏和录音启用 | 各自设置，互不影响 |

装了同一个插件就可以**接手**乐器。右键点轨道，选以**接手**开头的命令，或点钢琴卷帘里的**接手**。之后由你的 Mac 生成声音，音符也由你来改。紧接在乐器后面、属于同一个人的插件效果器会一起交接。你也要装这些插件，已旁通且没装的可以留给原来的所有者。对方在这条轨道上录音时要等录完。Moss 会通知原来的所有者，历史记录里也有，按 `⌘Z` 就能还回去。

### 边做边说话

项目通过服务器共享以后，点**单独**和**一起**旁边的麦克风，打开项目并收听通话的人就能听到你。不点它，通话麦克风一直是关的。关闭项目、检测到电脑睡眠、断线超过 10 秒或麦克风不可用超过 2 秒，它会自己关掉。智能体只能关，不能开。

- **请戴耳机。** 不然对方会从你的麦克风里听到自己的声音和你放的歌。
- **成员**里绿色的圈表示谁正在说话。每个人的音量在那里调，也可以让某个人静音，或者关掉**收听通话**不听通话。
- 线路不好时，例如对方在很远的国家，声音会晚，也会断断续续，可能没法正常对话。
- 通话不会进录音、电平表和并轨。服务器只转发，不保存，但服务器的所有者有办法听到。项目里的其他内容也是这样。
- 说话用的是**设置 → 音频**里的**默认输入**。想换成同一个设备上的另一个输入，在它下面的**通话输入**里选。

通话双方和服务器都要支持通话协议。用正式发布版时，请用 0.2.7 或更高的版本。Moss 提示服务器太旧时，请[更新服务器](docs/zh/guide/sharing-server.md#其他)。

## 现状和计划

| 进度 | 功能 |
| --- | --- |
| 现在能用 | MIDI 文件导入和导出、MIDI 和麦克风录音、录音时经过轨道效果器监听输入、音频单元、VST3、CLAP、编排、速度变化、标记、段落、拍号、调号和和弦、Flex Time 和 Flex Pitch、自动化、总线、发送和侧链、组和 Track Stack、自带乐器、效果器和 MIDI 效果、智能体通过 MCP 编辑项目和写插件、听到搭档的插件效果、并轨成 WAV 或 M4A、分轨和片段导出、原位并轨、共享项目（同一台 Mac 上的两个 Moss，或者几台 Mac 通过[自己的服务器](docs/zh/guide/sharing-server.md)，还可以语音通话） |
| 接下来 | 在不同网络的 Mac 之间多测试共享 |
| 只有设计 | 跟着项目走的插件，见 [扩展设计](docs/zh/agents/extensions.md) |
| 不打算做 | 隔着网络实时合奏、杜比全景声、音色库、分轨拆分 |

## 程序结构

Moss 用 Rust 编写，界面用 GPUI。每个插件实例都在独立的进程里运行。插件崩溃时可以单独重启，项目不用关。音频通过共享内存传递，到了期限，音频线程就不再等插件。

<details>
<summary>各个 crate 的职责</summary>

| Crate | 职责 |
| --- | --- |
| `moss`（位于 `crates/app`） | GPUI 窗口、编辑器和键盘命令 |
| `moss-project-session` | 把打开的项目和播放、录音、协作连起来 |
| `moss-project-model` | 项目数据、合并修改、撤销和存盘格式 |
| `moss-audio-engine` | 音频处理、走带、混音和录音 |
| `moss-plugin-host` | 音频单元登记清单、VST3 和 CLAP 扫描、插件进程、编辑器窗口和设置的保存 |
| `moss-media-files` | 读写音频文件、生成波形数据、按内容哈希保存文件 |
| `moss-midi-input` | 通过 CoreMIDI 接收键盘和控制器输入 |
| `moss-time-stretch` | 变速不变调，Flex 标记，找瞬变，音高分析和校音 |
| `moss-effects` | 自带的 EQ、压缩、噪声门、混响、延迟、限制器和增益 |
| `moss-instruments` | 自带的 Synth、Drums 和 Sampler |
| `moss-sound-kit` | 自带乐器和效果器共用的参数，以及 Synth 的包络和滤音器 |
| `moss-ui-kit` | 窗口的控件、图标、绘图工具和界面语言 |
| `moss-actions` | 智能体能做的操作，和窗口用同一套功能 |
| `moss-sharing` | 共享服务器和到它的连接：项目修改、文件、在线状态、一起播放和通话 |
| `moss-sharing-network` | 让 Moss 和共享服务器直接连接 |
| `moss-voice-chat` | 通话的声音：编码、判断有没有人说话、应付不稳定线路的缓冲 |

</details>

按用途查找[中文文档](docs/zh/README.md)。

## 开发

动手修改之前，先读 [AGENTS.md](AGENTS.md)（英文，写给智能体，也适用于每个人）和[从想法到 main](docs/zh/development/how-we-work.md)。[代码导览](crates/README.zh-CN.md)介绍各个 crate 的用途和阅读入口。

如果用 Homebrew 装了 rustup，先运行 `export PATH="$(brew --prefix rustup)/bin:$PATH"`。一条命令跑完所有能自动跑的检查：代码格式、文档、clippy、全部 crate 的测试，以及用脚本操作一到两个隐藏、静音的 Moss 的故事。

```sh
scripts/test-all.sh
```

<details>
<summary>单独运行检查或 crate 测试</summary>

每项输出一行，日志和截图在 `target/test-all`。加上名字只跑其中几项，例如 `scripts/test-all.sh tests` 或 `scripts/test-all.sh prints song`。只想手动跑 crate 的测试时：

```sh
cargo test --workspace --exclude moss-plugin-host --features moss/drive
MOSS_TEST_HIDDEN_EDITOR=1 cargo test -p moss-plugin-host
```

其中一个测试会弹奏虚拟 MIDI 键盘，开着的 Moss 会收到。手动跑测试前先退出 Moss，或者加上 `-- --skip virtual_keyboard`。`scripts/test-all.sh` 发现 Moss 开着时会跳过它。

[插件进程测试](crates/plugin-host/tests/plugin_process.rs)会打开测试插件的编辑器。测试本身也会设置 `MOSS_TEST_HIDDEN_EDITOR=1`，让窗口保持隐藏。

这些故事是什么、怎样自己写一个，见[脚本测试指南](docs/zh/development/ui-tests.md)。

</details>

修改文档时请同时更新中英文。运行 `scripts/test-all.sh docs`，检查两种语言的文件和结构、链接和锚点、英文正文、操作清单和代码里的文档路径，也检查窗口里的文字和它们的中文翻译。

<details>
<summary>更新许可声明和发布版本</summary>

更改依赖后，运行 `python3 scripts/notices.py` 更新[第三方许可声明](THIRD_PARTY_NOTICES.md)。

发布新版本时，先调高 `Cargo.toml` 里的 `version`，提交并推送，再把更新内容写进仓库外的文件。GitHub 按 Markdown 格式显示更新说明。Moss 在可滚动的窗口里显示完整的更新说明，支持标题（`#` 到 `###` 或单独一行粗体）、段落、无序列表（`-`、`*`、`+`）、有序列表（`1.`）、一层嵌套列表、围栏代码块、粗体、斜体、行内代码和 HTTP 或 HTTPS 链接。Moss 会隐藏 HTML 标签和注释。

运行 `scripts/release.sh NOTES.md` 时把 `NOTES.md` 换成文件路径。脚本会编译并签名 Moss，送 Apple 公证，检查结果并发布。这台 Mac 需要 Developer ID 证书和公证服务的密码，脚本开头写了怎样保存密码。**从 0.2.5 开始，Moss 只安装用这个证书所属团队签名的更新**。0.2.4 和更早的版本不检查是谁签的，所以有权发布新版本的人仍然能更换那些 Mac 上的 Moss。

发布前，脚本把两个程序的 dSYM 和 UUID 保存在 `~/Library/Application Support/Moss Releases/<版本号>-<短提交号>/`。这些文件可能含有本机路径，只留在构建用的 Mac 上，不会上传。在这台 Mac 上运行 `scripts/symbolicate.sh REPORT`，把 `REPORT` 换成 macOS 的 `.ips` 或文本崩溃报告路径，就能看到 Moss 和 moss-server 对应的源码行。要改用仓库外的其他目录，请为两个脚本设置相同的 `MOSS_SYMBOLS_DIR`。

</details>

## 致谢

感谢 GPUI、CPAL、rtrb、vst3 和 Signalsmith Stretch。Moss 分别用它们来绘制界面、处理音频输入和输出、在线程间传递数据、调用插件和实现变速不变调。

[第三方许可声明](THIRD_PARTY_NOTICES.md)

VST 是 Steinberg Media Technologies GmbH 的注册商标。

Logic Pro 是 Apple Inc. 的商标。Moss 与 Apple 没有关联。
