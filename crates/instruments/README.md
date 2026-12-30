# moss-instruments

[中文](README.zh-CN.md)

Play MIDI notes with the built-in synths, drums and sampler.

- [lib.rs](src/lib.rs) routes notes to instruments. [parameters.rs](src/parameters.rs) defines sounds and controls.
- [synth.rs](src/synth.rs) generates waveforms. [drums.rs](src/drums.rs) synthesizes drums. [sample.rs](src/sample.rs) reads samples at different pitches.
- [wave](src/wave/mod.rs) is the Wave Synth, with its wavetables, modulations, effects and presets.
- [tests/sound.rs](tests/sound.rs) checks tone and release.
