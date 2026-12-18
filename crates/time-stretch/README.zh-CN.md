# moss-time-stretch

[English](README.md)

让录音跟上工程速度，并能单独调整一个音的音高。

- [lib.rs](src/lib.rs) 按固定速度拉伸录音或整体移调，[time_mapping.rs](src/time_mapping.rs) 按 Flex 标记分段拉伸录音。
- [transients.rs](src/transients.rs) 找到起音，[pitch.rs](src/pitch.rs) 分析音高，[pitch_correction.rs](src/pitch_correction.rs) 校音。
- [stretch.cpp](src/stretch.cpp) 封装 [Signalsmith](vendor/)，[build.rs](build.rs) 编译这层接口。
- [tests.rs](src/tests.rs) 和 [pitch_tests.rs](src/pitch_tests.rs) 检查音质和音准，[examples/flex.rs](examples/flex.rs) 生成比较样本。
