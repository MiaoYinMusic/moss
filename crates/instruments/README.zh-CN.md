# moss-instruments

[English](README.md)

用内置合成器、鼓机和采样器演奏 MIDI 音符。

- [lib.rs](src/lib.rs) 把音符交给乐器，[parameters.rs](src/parameters.rs) 定义音色和可调参数。
- [synth.rs](src/synth.rs) 生成波形，[drums](src/drums/mod.rs) 合成鼓声，[sampler](src/sampler/mod.rs) 播放采样，有自己的声部、滤音器和预置。
- [wave](src/wave/mod.rs) 是 Wave Synth，包括波表、调制、效果和预置。
- [tests/sound.rs](tests/sound.rs) 检查音色和松键后的声音，[tests/sampler](tests/sampler/main.rs) 检查采样器。`cargo test -p moss-instruments --test sampler clips -- --ignored` 用各个预置写出短曲，放在 `target/instruments/clips`。
