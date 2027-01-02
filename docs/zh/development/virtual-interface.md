# 虚拟声卡

[English](../../en/development/virtual-interface.md)

改动 Moss 打开、测试或录制输入的方式时，看这一页。`scripts/virtual-interface/` 里有一个小的 Core Audio 驱动，它给虚拟 Mac 一块声卡，通道的排列见下表，也可以自己加。每个输入通道放一个自己的音，检查时就知道哪个通道到了哪里，谁也不必真有那块声卡。

**这个驱动只装在测试用的虚拟 Mac 上。** 在别的电脑上，`install.sh` 会拒绝，驱动自己也不启动。它只有临时（ad hoc）签名。我们看到 macOS 15.7 在关闭了系统完整性保护的虚拟 Mac 里加载了它，保护开着时没有人试过。不要为了它去关保护。

## 排列方式

声卡可以把通道分在几个 Core Audio 流里，采样率高的时候通道还可能变少。`shapes.h` 列出了这些排列：

| 名称 | 44.1 和 48 kHz 的流 | 88.2 和 96 kHz | 176.4 和 192 kHz |
| --- | --- | --- | --- |
| `stereo` | 2 | 2 | 2 |
| `six-pairs` | 2 2 2 2 2 2 | 相同 | 相同 |
| `two-and-twelve` | 2 12 | 相同 | 相同 |
| `eight-and-ten` | 8 10 | 相同 | 相同 |
| `four-mono` | 1 1 1 1 | 相同 | 相同 |
| `fewer-pairs` | 2 2 2 2 2 2 | 2 2 2 2 | 2 2 2 |
| `fewer-channels` | 12 | 8 | 6 |

`stereo` 用 32 位浮点，其余用 24 位整数。每块都有一个立体声输出，送进去的声音直接丢掉。输入 1 放 401 Hz，后一个通道比前一个高 50 Hz，峰值都是 0.25。音只取决于设备的时间，所以少了一段声音，波形上就会有一个跳变。所有的音要过整整一秒才会一起重复。

要加一种排列，在 `shapes.h` 里加一行就行。驱动、命令和检查都读它。

## 安装、使用、卸载

在 Apple 芯片的 Mac 上构建，其余的在装有 macOS 14 或更新版本的虚拟 Mac 里运行。那里的 `sudo` 不能要密码。安装和卸载都会重启音频服务，虚拟 Mac 里的声音会断一下。

```sh
scripts/virtual-interface/build.sh target/virtual-interface
scripts/virtual-interface/install.sh target/virtual-interface
target/virtual-interface/interface add six-pairs
target/virtual-interface/interface rate six-pairs 96000
target/virtual-interface/interface list
target/virtual-interface/interface remove all
```

用完之后，用 `scripts/virtual-interface/install.sh --remove` 卸载驱动。macOS 会在 `/Library/Preferences/Audio` 里留着每块声卡上次的设置，空文件夹 `/Library/Audio/Plug-Ins/HAL` 也会留下。

`build.sh` 不覆盖已经构建好的驱动，所以每次给它一个新文件夹。`add` 插上一块声卡，`remove` 拔掉它，有程序正在录音时也可以拔。`check` 在每个采样率下比较 Core Audio 报告的内容和表格。`output stereo` 把一块声卡设为系统的输出，`output stereo six-pairs 5` 在 5 毫秒之后再换成第二块。音频服务重启之后，一块声卡都不在。一块都没插的时候，程序看到的音频设备和没有装驱动时一样。如果没有别的输入，macOS 会把插上的声卡设为默认输入。我们看到 macOS 在 `add` 之后又设回声卡上次的采样率，所以需要哪个采样率，就自己设一下。

程序要听输入，macOS 会先问可不可以，在有人回答之前，打开输入的调用可能一直等着。看到这个问题就停下检查，不要用脚本回答。

拔掉声卡时，macOS 也可能问能不能录制系统声音。原因是程序，或者程序里 macOS 自己的音频单元，从已经不在的设备上移除回调，这个调用要等到有人回答才返回。Moss 不去移除这种回调，所以看到这个问题就停下检查，找出是哪个调用在等。

## 检查

```sh
cargo build --locked --release --example hear_inputs -p moss-audio-engine
python3 -I scripts/virtual-interface/check.py --tools target/virtual-interface \
    --hear target/release/examples/hear_inputs --table target/inputs.md
```

`check.py` 依次插上每种排列，用 Moss 的方式打开，44.1、48、96 和 192 kHz 时缓冲区是 256 帧，48 kHz 时还试 32、64 和 1024 帧。所有通道都显示出来、都打开了，两秒里放的都是自己的音，和声卡放出的一样响，中间没有断，才算通过。驱动没有加载时，它以状态 3 结束。

电脑忙的时候可能漏掉一个缓冲区，音就断一下。macOS 会把这件事写进日志。检查会读日志，重做这样的一轮，总共最多十次，每次多等一会儿，次数写在表格的 Tries 一列。macOS 没有解释的断点，立刻算检查失败。

如果是 Moss 自己处理一个缓冲区太慢，macOS 也会漏掉缓冲区，日志里分不出这两种情况。要是很多轮都得试好几次，就紧接着用旧版本再检查一遍，比较一下。

## 检查 Moss 的界面

```sh
cargo build --locked --release -p moss --features drive
python3 -I scripts/virtual-interface/app.py --tools target/virtual-interface \
    --moss target/release/moss --out target/virtual-interface-app
```

`app.py` 启动一个可见、静音、有自己配置的 Moss，像人一样操作它：在设置里选声卡，测试输入，从最后一个通道录音，在测试中和录音中拔掉声卡（它同时是输出时也拔），在很短的时间里把系统的输出换两次，改采样率和缓冲区大小，输入开着的时候也改。每段录音并轨之后，它会检查里面是不是该有的那个音。这里不数单个的断点，那是 `check.py` 的事。输出文件夹里的截图也要看。`--only record-last` 只运行其中一部分。

在虚拟 Mac 里，Moss 录音时，它的定时器有时会停住几秒到几分钟：播放头照常走，录音区域却不再变长，脚本也等不到回答。原因是虚拟 Mac 的屏幕慢：每画一帧都要等它（`nextDrawable`），一帧刚画完，下一帧又到时间了。在 macOS 15 上，到时间的画面排在定时器前面。

等了三分钟还没有回答，这一步就以 “expected a reply” 失败。这时看 `sample.txt` 里的主线程：如果几乎一直在 `nextDrawable` 里，Moss 只是在等屏幕，等电脑不忙的时候把这一步再跑一次。如果停在别的地方，就是 Moss 卡在那里了。

由脚本操作的 Moss 只能打开这块声卡，别的输入都打不开。`app.py` 设置了 `MOSS_DRIVE_VIRTUAL_INTERFACE=1`，见[界面测试](ui-tests.md#单独跑一个)。

## 测不到什么

- 它能说明 Moss 怎样处理通道、流、采样率和拔插，说明不了真声卡的驱动、时钟和延迟。
- 虚拟 Mac 里测出的时间没有多大意义。可以在里面比较两个版本，不要拿一个版本去比某个上限。
