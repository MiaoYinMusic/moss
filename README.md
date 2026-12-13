# Moss

macOS 上的 DAW，操作方式跟 Logic Pro 一样，两个人可以同时做一个工程。别人的插件不用安装：插件的主人把声音渲染成文件，发给其他人。

现在能用的：VST3 乐器和效果器，MIDI 键盘和电脑键盘录音，麦克风录音，钢琴卷帘，混音器，并轨成 WAV，音频跟随速度，同一台 Mac 上的两个 Moss 一起做一个工程。还没有的功能列在 [LOGIC.md](LOGIC.md)。

## 运行

需要 Apple 芯片的 Mac、macOS 14 和 Rust。

```sh
scripts/bundle.sh --open
```

它生成 `target/Moss.app` 并打开。只有这样启动，macOS 才会询问麦克风权限。每次重新生成以后，macOS 可能再问一次。

第一次启动时，Moss 会逐个启动装好的插件，看看它们是什么，有些插件会弹出授权窗口。结果会记住，以后只看新的。Settings → Plug-ins 里能看到哪些没有成功，可以重试。

## 两个人一起

现在只能在同一台 Mac 上试。另一个 Moss 有自己的设置，相当于另一个人：

```sh
scripts/second-moss.sh
```

1. 第一个 Moss 打开一个工程，点右上角的 Share，复制邀请。
2. 第二个 Moss 在启动窗口点 Join with Invite，粘贴邀请。

第二个 Moss 的名字是 Second，在 Settings 里可以改。

## 文档

- [LOGIC.md](LOGIC.md)：跟 Logic Pro 一样的操作，哪些有了，哪些还没有
- [COLLABORATION.md](COLLABORATION.md)：怎么一起做一个工程
- [ARCHITECTURE.md](ARCHITECTURE.md)：程序的结构
- [EXTENSIONS.md](EXTENSIONS.md)：让 agent 写扩展的设计，还没有做
- [docs/DRIVE.md](docs/DRIVE.md)：用脚本操作 Moss，用来测试

## 开发

```sh
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
cargo test --workspace --exclude moss-host --features moss/drive
```

`crates/host/tests/plugin_process.rs` 会打开插件窗口，单独运行：`MOSS_TEST_HIDDEN_EDITOR=1 cargo test -p moss-host`。
