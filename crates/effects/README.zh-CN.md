# moss-effects

[English](README.md)

用内置效果器调整音色、动态、空间感和响度。

- [lib.rs](src/lib.rs) 处理音频块和电平表，[parameter.rs](src/parameter.rs) 定义旋钮的范围和单位。
- [eq](src/eq/mod.rs) 处理均衡：[shapes.rs](src/eq/shapes.rs) 把旋钮变成滤波器，[band.rs](src/eq/band.rs) 负责频段的移动和切换，[ear.rs](src/eq/ear.rs) 让频段跟随声音。
- [dynamics](src/dynamics/mod.rs) 处理压缩、门限和限幅。[gain.rs](src/gain.rs) 调整电平并修正立体声。
- [delay](src/delay/mod.rs) 产生回声。[reverb](src/reverb/mod.rs) 有六种空间，[cells.rs](src/cells.rs) 以 64 帧为一格更新它们的控制值。
- [presets.rs](src/presets.rs) 按用途取出预置，每个效果器自己保存，例如 [Delay](src/delay/presets.rs)。测试用 [music.rs](src/tests/music.rs) 里适合各自用途的音乐测量每一个。
- [tests.rs](src/tests.rs) 检查效果和侧链，[examples/listen.rs](examples/listen.rs) 提供试听示例。
