# 虚拟声卡

[English](../../en/development/virtual-interface.md)

改动 Moss 打开、测试或录制输入的方式时，看这一页。`scripts/virtual-interface/` 里有一个小的 Core Audio 驱动，它给虚拟 Mac 一块声卡，通道怎么排列都行。每个输入通道放一个自己的音，检查时就知道哪个通道到了哪里，谁也不必真有那块声卡。

**这个驱动只装在测试用的虚拟 Mac 上。** 在别的电脑上，`install.sh` 会拒绝，由脚本操作的 Moss 也会拒绝。它只有临时（ad hoc）签名。我们看到 macOS 15.7 在关闭了系统完整性保护的虚拟 Mac 里加载了它，保护开着时没有人试过。不要为了它去关保护。

## 排列方式

声卡可以把通道分在几个 Core Audio 流里，采样率高的时候通道还可能变少。`shapes.h` 列出了这些排列：

| 名称 | 44.1 和 48 kHz 的流 | 88.2 和 96 kHz | 176.4 和 192 kHz |
| --- | --- | --- | --- |
| `stereo` | 2 | 2 | 2 |
| `six-pairs` | 2 2 2 2 2 2 | 相同 | 相同 |
| `eight-and-ten` | 8 10 | 相同 | 相同 |
| `four-mono` | 1 1 1 1 | 相同 | 相同 |
| `fewer-pairs` | 2 2 2 2 2 2 | 2 2 2 2 | 2 2 2 |
| `fewer-channels` | 12 | 8 | 6 |

`stereo` 用 32 位浮点，其余用 24 位整数。每块都有一个立体声输出，送进去的声音直接丢掉。输入 1 放 400 Hz，后一个通道比前一个高 50 Hz，峰值都是 0.25。音只取决于设备的时间，所以少了一段声音，波形上就会有一个跳变。

要加一种排列，在 `shapes.h` 里加一行就行。驱动、命令和检查都读它。

## 安装、使用、卸载

在 Mac 上构建，其余的在虚拟 Mac 里运行。那里的 `sudo` 不能要密码。

```sh
scripts/virtual-interface/build.sh target/virtual-interface
scripts/virtual-interface/install.sh target/virtual-interface
target/virtual-interface/interface add six-pairs
target/virtual-interface/interface rate six-pairs 96000
target/virtual-interface/interface list
target/virtual-interface/interface remove all
scripts/virtual-interface/install.sh --remove
```

`build.sh` 每次都要一个新文件夹。`add` 插上一块声卡，`remove` 拔掉它，有程序正在录音时也可以拔。`check` 在每个采样率下比较 Core Audio 报告的内容和表格。音频服务重启之后，一块声卡都不在。macOS 会记住声卡的采样率，`add` 之后又设回去。

程序要听输入，macOS 会先问可不可以，在有人回答之前，打开输入的调用一直等着。程序沿用启动它的那个程序的权限。在我们的虚拟 Mac 里，用来启动命令的代理程序已经有这个权限。不要用脚本回答这个问题。

## 检查

```sh
cargo build --release --example hear_inputs -p moss-audio-engine
python3 -I scripts/virtual-interface/check.py --tools target/virtual-interface \
    --hear target/release/examples/hear_inputs --table inputs.md
```

`check.py` 依次插上每种排列，用 Moss 的方式打开，采样率是 44.1、48、96 和 192 kHz，缓冲区是 32、64、256 和 1024 帧。所有通道都显示出来、都打开了、放的都是自己的音，才算通过。驱动没有加载时，它以状态 3 结束。

电脑忙的时候可能漏掉一个缓冲区，音就断一下。macOS 会把这件事写进日志。检查会读日志，这样的一轮最多试三次，并写出漏了几个缓冲区。macOS 没有解释的断点，算检查失败。

## 整个 app

```sh
cargo build --release -p moss --features drive
python3 -I scripts/virtual-interface/app.py --tools target/virtual-interface \
    --moss target/release/moss --out target/virtual-interface-app
```

`app.py` 启动一个可见、静音、有自己配置的 Moss，像人一样操作它：在设置里选声卡，测试输入，从最后一个通道录音，在测试中和录音中拔掉声卡，改采样率和缓冲区大小。每段录音并轨之后，它都会听一遍。输出文件夹里的截图也要看。`--only record-last` 只运行其中一部分。

`--only buffer-size-while-open` 不在整轮里，因为 Moss 在那里仍可能停止响应。

除此之外，由脚本操作的 Moss 从不打开真的输入。`app.py` 为此设置了 `MOSS_DRIVE_REAL_INPUT=1`，见[界面测试](ui-tests.md#单独跑一个)。

## 测不到什么

- 它能说明 Moss 怎样处理通道、流、采样率和拔插，说明不了真声卡的驱动、时钟和延迟。
- 虚拟 Mac 里测出的时间没有多大意义。可以在里面比较两个版本，不要拿一个版本去比某个上限。
