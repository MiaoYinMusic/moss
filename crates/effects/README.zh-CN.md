# moss-effects

[English](README.md)

用内置效果器调整音色、动态、空间感和响度。

- [lib.rs](src/lib.rs) 处理音频块和电平表，[parameter.rs](src/parameter.rs) 定义旋钮的范围和单位。
- [eq.rs](src/eq.rs) 处理均衡，[dynamics](src/dynamics/mod.rs) 处理压缩、门限和限幅，[gain.rs](src/gain.rs) 调整电平并修正立体声。
- [delay.rs](src/delay.rs) 和 [reverb.rs](src/reverb.rs) 产生回声和混响。
- [presets.rs](src/presets.rs) 查找按用途调好的设定。每个效果器的预置和它放在一起，例如 [Compressor](src/dynamics/presets.rs)。它们用 [music.rs](src/tests/music.rs) 里的音乐测量。
- [tests.rs](src/tests.rs) 检查效果和侧链，[examples/listen.rs](examples/listen.rs) 提供试听示例。
