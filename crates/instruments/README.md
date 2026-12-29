# moss-instruments

[中文](README.zh-CN.md)

Play MIDI notes with the built-in synth, drums and sampler.

- [lib.rs](src/lib.rs) routes notes to instruments. [parameters.rs](src/parameters.rs) defines sounds and controls.
- [synth.rs](src/synth.rs) generates waveforms. [drums](src/drums/mod.rs) synthesizes drums. [sample.rs](src/sample.rs) reads samples at different pitches.
- [tests/sound.rs](tests/sound.rs) checks tone and release.
