# moss-audio-engine

[中文](README.zh-CN.md)

Mix tracks for playback, capture input and render offline.

- [lib.rs](src/lib.rs) lists engine interfaces. [engine/](src/engine) controls the playhead and audio thread.
- [engine/playback_plan.rs](src/engine/playback_plan.rs) describes what to play. [renderer/](src/renderer) processes notes, audio and mixes in blocks.
- [processor.rs](src/processor.rs) defines the processing interface for instruments and effects.
- [devices/](src/devices) opens input and output devices and handles latency. [voice_chat/](src/voice_chat) mixes in calls.
- [bounce.rs](src/bounce.rs) renders offline. [renderer/tests/](src/renderer/tests) checks the output.
