# moss-instruments

[中文](README.zh-CN.md)

Play MIDI notes with the built-in synths, drums and sampler.

- [lib.rs](src/lib.rs) routes notes to instruments. [parameters.rs](src/parameters.rs) defines sounds and controls.
- [synth.rs](src/synth.rs) generates waveforms. [drums](src/drums/mod.rs) synthesizes drums. [sampler](src/sampler/mod.rs) plays samples and has its own voices, filter and presets.
- [wave](src/wave/mod.rs) is the Wave Synth, with its wavetables, modulations, effects and presets.
- [tests/sound.rs](tests/sound.rs) checks tone and release, and [tests/sampler](tests/sampler/main.rs) the Sampler. `cargo test -p moss-instruments --test sampler clips -- --ignored` writes short pieces with its presets into `target/instruments/clips`.
