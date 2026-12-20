# moss-sound-kit

[中文](README.zh-CN.md)

Built-in instruments and effects share [parameter definitions, units, text and controls](src/lib.rs). The kit also checks sample rates and reads saved values. The audio thread can read manual edits without allocating.

Each device keeps its own sounds, parameter table, smoothing, dB math and filters. The kit has no UI or audio engine. Add a part only when at least two places use it.
