# 在 Windows 上使用 Moss

[English](../../en/guide/windows.md)

Windows 支持还在早期，还没有安装程序，需要从源码编译。Moss 能打开和保存歌曲，能播放内置乐器和效果，也能用鼠标或电脑键盘输入音符。可以用音乐键入录音符，也可以把歌曲或轨道并轨成 WAV 文件。

有些功能在 Windows 上还不能用：导入音频文件、录制音频、原位并轨、MIDI 键盘、语音通话、插件，以及把项目移到回收站。共享的自动测试在 Windows 上能通过，但还没有人在那里用两台电脑共享过歌曲。

Moss 在 Windows 上能写音频文件，但还不能读。来自 Mac 的歌曲里，录音和采样没有声音，Moss 会标出**还不能读取**。这不表示文件已损坏，不要替换它。

## 菜单、按键和鼠标

菜单排在窗口顶部。用鼠标点，或者按 Alt 或 F10，再用方向键、Enter 和 Esc。Alt 加带下划线的字母直接打开一个菜单，比如 Alt+F 打开“文件”。Mac 上子菜单里的命令在这里直接列在菜单里，前面带子菜单的名字，比如**分段 > 显示/隐藏分段**。

大多数键和 Mac 上一样，只是用 Ctrl 代替 Command，用 Alt 代替 Option。也有 Windows 上常用的键：Ctrl+Y 也能重做，F2 改名，F11 打开或关闭全屏，菜单键打开所选内容的右键菜单，Alt+F4 关闭窗口，Alt+Space 打开窗口的系统菜单。在文字框里，Ctrl+Left 和 Ctrl+Right 按词移动，Ctrl+Backspace 和 Ctrl+Del 删掉一个词。菜单里写着每条命令的键，[键盘命令和鼠标](key-commands.md)列出了所有的键和鼠标操作。

按了某个键没有反应时，可能是别的程序在整台电脑上占用了它，比如 AMD Software 占用 Ctrl+Shift+I 和 Ctrl+Shift+E。这些命令在菜单里也有。

文档里引用的“这台 Mac”，在 Windows 上的 Moss 里是“这台电脑”。

## 编译 Moss

你需要 Windows 11、64 位的 Intel 或 AMD 处理器，以及支持 Direct3D 11 的显卡。先安装 [Visual Studio 生成工具](https://visualstudio.microsoft.com/zh-hans/downloads/)，选上**使用 C++ 的桌面开发**，再安装 [rustup](https://rustup.rs/)。仓库里的[配置文件](../../../rust-toolchain.toml)指定了 Rust 版本，rustup 第一次使用时会自动安装它。不要改用别的版本。

然后在 PowerShell 里，在仓库根目录编译并运行 Moss。`MOSS_COMMIT` 会把提交号加进 `moss --version` 的输出。想更快地编译调试版，去掉 `--release`，运行 `target\debug\moss.exe`。

```powershell
$env:MOSS_COMMIT = git rev-parse --short HEAD
cargo build --release -p moss
target\release\moss.exe
```

从文件资源管理器启动 Moss 时，旁边会多出一个控制台窗口。关掉它，Moss 也会退出。想试用 Moss 又不动平时的设置，可以给它另一个配置文件夹，比如 `target\release\moss.exe --profile C:\moss-try`。

在 Git Bash 里，`scripts/test-all.sh clippy app` 会检查 app。第一次跑之前先运行 `cargo fetch --locked`。[linux-skips.txt](../../../scripts/linux-skips.txt) 和 [windows-skips.txt](../../../scripts/windows-skips.txt) 里列出的测试会跳过。

用不同版本编译的 Moss 可能无法一起工作。先问搭档用的是哪个版本，再[切换到同一个版本](linux.md#编译和搭档相同的版本)。

## 手动检查

下面这些是 Windows 上的自动测试覆盖不到的。每次编译新版本后检查一遍。

1. 窗口能打开、正常显示，并响应鼠标。
2. 新建项目，加一个音符，用 Alt+F4 关闭 Moss，再启动并重新打开这个项目。音符还在。
3. 播放一条软件乐器轨道，能从输出设备听到声音。
4. 单按一下 Alt，第一个菜单被标出，再按一下就关闭。按住 Alt 拖一个片段再松开：片段被拷贝，没有打开菜单。用 Alt+Tab 切到别的程序再切回来，也没有打开菜单。
5. 用 Ctrl+Z 撤销，用 Ctrl+Y 重做，用 F2 给片段改名，用 Del 删除它。
6. 输入一个名字，里面有你的键盘上要用 AltGr 打的符号，比如 @ 或 €。如果你用输入法，也用它打几个字。
7. 按两次 F11。窗口先占满屏幕，再回到原来的大小。
