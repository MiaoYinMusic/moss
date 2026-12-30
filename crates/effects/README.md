# moss-effects

[中文](README.zh-CN.md)

Shape tone, dynamics, space and loudness with built-in effects.

- [lib.rs](src/lib.rs) handles audio blocks and meters. [parameter.rs](src/parameter.rs) defines knob ranges and units.
- [eq.rs](src/eq.rs) handles equalization. [dynamics.rs](src/dynamics.rs) implements compression, gating and limiting.
- [delay](src/delay/mod.rs) and [reverb.rs](src/reverb.rs) produce echoes and reverb.
- [presets.rs](src/presets.rs) finds the settings for a purpose. Each effect keeps its own, such as [the Delay](src/delay/presets.rs). They are measured with the music of [music.rs](src/tests/music.rs).
- [tests.rs](src/tests.rs) checks effects and side chains. [examples/listen.rs](examples/listen.rs) provides a listening example.
