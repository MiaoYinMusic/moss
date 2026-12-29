# 在 Linux 上使用 Moss

[English](../../en/guide/linux.md)

Linux 支持还在早期，需要从源码编译。Moss 能打开和保存歌曲，能播放内置乐器和效果，也能用鼠标或电脑键盘输入音符。

有些功能在 Linux 上还不能用：导入音频文件、录制音频、原位并轨、MIDI 键盘、语音通话、插件、把项目和模板移到废纸篓，以及和 Mac 共享项目。要删除项目或模板，选**在“文件”中显示**，在那里删掉它的文件夹。可以用音乐键入录音符。

Moss 在 Linux 上能写音频文件，但还不能读。来自 Mac 的歌曲里，录音和采样没有声音，“项目音频”里显示**还不能读取**。这不表示文件已损坏，不要替换它。歌曲或轨道可以并轨成文件，但原位并轨得到的新片段没有声音，原来的内容还会被静音。冻结的轨道只在关闭歌曲之前保持冻结。

GNOME 在 Wayland 上让每个程序自己画标题栏，而 Moss 还没有画。所以在那里，Moss 的窗口没有用来移动或关闭窗口的标题栏。

## 编译 Moss

Moss 通过 PipeWire 发声，用 Vulkan 绘制界面。你需要 Wayland 或 X11 桌面、正在运行的 PipeWire，以及显卡的 Vulkan 驱动。在 Debian 或 Ubuntu 上安装编译需要的软件包：

```sh
sudo apt install libasound2-dev libpipewire-0.3-dev libclang-dev libdbus-1-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libfontconfig-dev libx11-xcb-dev
```

安装 rustup。仓库里的[配置文件](../../../rust-toolchain.toml)指定了 Rust 版本，rustup 第一次使用时会自动安装它。不要改用别的版本。然后在仓库根目录编译并运行 Moss。`MOSS_COMMIT` 会把提交号加进 `moss --version` 的输出。想更快地编译调试版，去掉 `--release`，运行 `target/debug/moss`。

```sh
MOSS_COMMIT=$(git rev-parse --short HEAD) cargo build --release -p moss
target/release/moss
```

想试用 Moss 又不动平时的设置，可以给它另一个配置文件夹，比如 `target/release/moss --profile /tmp/moss-try`。如果找不到 Wayland 或 X11 桌面，或者只有用 CPU 模拟绘制的 Vulkan 驱动，Moss 会给出提示并退出。

`scripts/test-all.sh` 会运行测试，在 Linux 上也一样。它需要什么、会跳过什么，见 [README](../../../README.zh-CN.md#在-linux-上编译)。

## 编译和搭档相同的版本

用不同版本编译的 Moss 可能无法一起工作。先问搭档用的是哪个版本：Moss 在 **设置 → 通用** 里显示版本，比如“当前版本是 Moss 0.2.14”。`moss --version` 会打印版本和提交号。编译前先切换到那个版本，比如 `git checkout v0.2.14`。

0.2.6 及更早的版本都不能在 Linux 上编译。窗口里的菜单和 Linux 的键盘命令从 0.2.14 开始才有。在 Linux 上和 Mac 共享项目目前还不能用。

## 实时音频优先级

Moss 会请系统以实时优先级运行它的音频线程，让这个线程比其他程序先用到处理器。系统拒绝时，Moss 照样能播放，但电脑忙的时候，比如桌面上开了很多程序或者歌曲很大，声音可能会断续或出现爆音。**设置 → 音频** 里会显示一条提示，链接到这里。

在桌面 Linux 上，Moss 通过 RealtimeKit（`rtkit`）这个小型系统服务获得实时优先级。它会给在这台电脑的登录会话里运行的程序实时优先级。请确认它已安装并在运行：

```sh
sudo apt install rtkit
systemctl status rtkit-daemon
```

请在桌面会话里启动 Moss，用桌面上的终端或启动器都可以。不在登录会话里启动的程序，比如由系统服务启动的，可能会被拒绝。Moss 开始播放后，`journalctl -u rtkit-daemon` 会显示类似 “Successfully made thread ... RT at priority 10.” 的一行。

PipeWire 本身也需要实时优先级才能跟上。它用自己的实时模块，这个模块同样会向 RealtimeKit 申请，或者使用 `/etc/security/limits.d/25-pw-rlimits.conf` 里的限制。这个文件给 `pipewire` 组的成员实时优先级。要用它，把自己加进这个组，然后注销再重新登录。这样帮到的是 PipeWire，不是 Moss 自己的音频线程。

```sh
sudo usermod -aG pipewire "$USER"
```

## 没有输出设备

没有输出设备时，Moss 照样打开歌曲。控制条和 **设置 → 音频** 里会显示“没有音频输出。连接后，Moss 会自动使用它。”Moss 每秒重新检查一次。接上设备，或在 **设置 → 音频** 里选另一个，声音就会恢复。

PipeWire 只有麦克风、没有输出时，或者正在用的输出设备消失时，Moss 也会这样提示。

有些系统里，WirePlumber 在没有真实输出时会建一个叫 **Dummy Output** 的占位输出。它接收声音，然后丢掉。Moss 分不出它和真实输出，所以会照常播放，但听不到声音。如果什么都听不到，运行 `wpctl status`，看 **Sinks** 下面。如果只列出 **Dummy Output**，请接上设备，或在桌面的声音设置里选另一个输出。

## 菜单

菜单排在窗口顶部。用鼠标点，或者按 F10，再用方向键、Enter 和 Esc。Mac 上子菜单里的命令在这里直接列在菜单里，前面带子菜单的名字，比如**分段 > 显示/隐藏分段**。其他的键见[键盘命令和鼠标](key-commands.md)。

文档里引用的“这台 Mac”，在 Linux 上的 Moss 里是“这台电脑”。

## Command 点按变成 Super 点按

在 Mac 上要按住 Command 的鼠标操作，在 Linux 上改用 Super 键（Windows 键或徽标键）。Moss 没有把它们改成 Ctrl，因为 Ctrl 点按在 Moss 里已经有别的用途。

- 按住 Super 点轨道头或通道条名称，把它加入选择或移出选择。
- 在钢琴卷帘里，按住 Super 点空白处画一个音符。按住 Super 可以在铅笔和指针之间切换。

很多桌面会把 Super 留给自己的快捷键，这些操作可能到不了 Moss。可以用 Shift 点按选择一个范围，在钢琴卷帘工具栏里选铅笔来画音符。

## 在 X11 上按住按键

X11 不会告诉 Moss 按住的键正在重复。能打出字符的键，比如录音的 R、播放的空格，按住时会一再起作用，所以按一下就松开。在 Wayland 上只起一次作用。Ctrl+Shift+H 和 Ctrl+Shift+G 在两者上都只创建一个 Track Stack。

## 手动检查

下面这些是 Linux 上的自动测试覆盖不到的。每次编译新版本后检查一遍。

1. 窗口能打开、正常显示，并响应鼠标。
2. 新建项目，加一个音符，退出 Moss，再启动并重新打开这个项目。音符还在。
3. 播放一条软件乐器轨道，能从输出设备听到声音。
4. 只留一个输出：`wpctl status` 的 **Sinks** 下面没有别的输出，也没有 **Dummy Output**。Moss 播放时拔掉这个输出，Moss 提示没有输出。重新插上，或在 **设置 → 音频** 里选另一个，再播放能听到声音。如果还剩别的输出，PipeWire 会把声音转到那里，Moss 不会提示。
5. 不接输出设备启动 Moss。歌曲能打开，并显示没有输出的提示。
6. Shift 加标点键的键盘命令能用。比如选中一个标记，按 Shift+' 给它改名。
