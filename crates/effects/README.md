# moss-effects

[中文](README.zh-CN.md)

Shape tone, dynamics, space and loudness with built-in effects.

- [lib.rs](src/lib.rs) handles audio blocks and meters. [parameter.rs](src/parameter.rs) defines knob ranges and units.
- [eq](src/eq/mod.rs) handles equalization: [shapes.rs](src/eq/shapes.rs) turns knobs into filters, [band.rs](src/eq/band.rs) moves and switches a band, and [ear.rs](src/eq/ear.rs) lets it follow the sound.
- [dynamics](src/dynamics/mod.rs) implements compression, gating and limiting. [gain.rs](src/gain.rs) sets the level and repairs stereo.
- [delay](src/delay/mod.rs) produces echoes. [reverb](src/reverb/mod.rs) has six spaces, [cells.rs](src/cells.rs) moves their controls on a grid of 64 frames.
- [presets.rs](src/presets.rs) finds the settings for a purpose. Each effect keeps its own, such as [the Delay](src/delay/presets.rs). A test measures each with the music of [music.rs](src/tests/music.rs) for its purpose.
- [tests.rs](src/tests.rs) checks effects and side chains. [examples/listen.rs](examples/listen.rs) provides a listening example.
