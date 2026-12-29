# moss-effects

[中文](README.zh-CN.md)

Shape tone, dynamics, space and loudness with built-in effects.

- [lib.rs](src/lib.rs) handles audio blocks and meters. [parameter.rs](src/parameter.rs) defines knob ranges and units.
- [eq.rs](src/eq.rs) handles equalization. [dynamics.rs](src/dynamics.rs) implements compression, gating and limiting.
- [delay.rs](src/delay.rs) produces echoes. [reverb](src/reverb/mod.rs) has six spaces, [cells.rs](src/cells.rs) moves their controls on a grid of 64 frames.
- [presets.rs](src/presets.rs) holds for all effects, and [reverb/presets.rs](src/reverb/presets.rs) are those of Reverb. A test measures each with music for its purpose.
- [tests.rs](src/tests.rs) checks effects and side chains. [examples/listen.rs](examples/listen.rs) provides a listening example.
