# moss-effects

[中文](README.zh-CN.md)

Shape tone, dynamics, space and loudness with built-in effects.

- [lib.rs](src/lib.rs) handles audio blocks and meters. [parameter.rs](src/parameter.rs) defines knob ranges and units.
- [eq](src/eq/mod.rs) handles equalization: [shapes.rs](src/eq/shapes.rs) turns knobs into filters, [band.rs](src/eq/band.rs) moves and switches a band, and [ear.rs](src/eq/ear.rs) lets it follow the sound.
- [presets.rs](src/presets.rs) finds the settings for a purpose. Each effect keeps its own, such as [the EQ](src/eq/presets.rs). They are measured with the music of [music.rs](src/tests/music.rs).
- [dynamics.rs](src/dynamics.rs) implements compression, gating and limiting.
- [delay.rs](src/delay.rs) and [reverb.rs](src/reverb.rs) produce echoes and reverb.
- [tests.rs](src/tests.rs) checks effects and side chains. [examples/listen.rs](examples/listen.rs) provides a listening example.
