# moss-effects

[English](README.md)

用内置效果器调整音色、动态、空间感和响度。

- [lib.rs](src/lib.rs) 处理音频块和电平表，[parameter.rs](src/parameter.rs) 定义旋钮的范围和单位。
- [eq.rs](src/eq.rs) 处理均衡，[dynamics.rs](src/dynamics.rs) 处理压缩、门限和限幅。
- [delay.rs](src/delay.rs) 产生回声。[reverb](src/reverb/mod.rs) 有六种空间，[cells.rs](src/cells.rs) 以 64 帧为一格更新它们的控制值。
- [presets.rs](src/presets.rs) 是所有效果器共用的预置，[reverb/presets.rs](src/reverb/presets.rs) 是 Reverb 的预置。测试用适合各自用途的音乐测量每一个。
- [tests.rs](src/tests.rs) 检查效果和侧链，[examples/listen.rs](examples/listen.rs) 提供试听示例。
