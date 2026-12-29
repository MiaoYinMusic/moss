# moss-effects

[English](README.md)

用内置效果器调整音色、动态、空间感和响度。

- [lib.rs](src/lib.rs) 处理音频块和电平表，[parameter.rs](src/parameter.rs) 定义旋钮的范围和单位。
- [eq](src/eq/mod.rs) 处理均衡：[shapes.rs](src/eq/shapes.rs) 把旋钮变成滤波器，[band.rs](src/eq/band.rs) 负责频段的移动和切换，[ear.rs](src/eq/ear.rs) 让频段跟随声音。
- [presets.rs](src/presets.rs) 按用途取出预置，每个效果器自己保存，例如 [EQ](src/eq/presets.rs)。它们用 [music.rs](src/tests/music.rs) 里的音乐测量过。
- [dynamics.rs](src/dynamics.rs) 处理压缩、门限和限幅。
- [delay.rs](src/delay.rs) 和 [reverb.rs](src/reverb.rs) 产生回声和混响。
- [tests.rs](src/tests.rs) 检查效果和侧链，[examples/listen.rs](examples/listen.rs) 提供试听示例。
