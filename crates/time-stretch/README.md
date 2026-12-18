# moss-time-stretch

[中文](README.zh-CN.md)

Fit recordings to the project tempo and adjust the pitch of individual notes.

- [lib.rs](src/lib.rs) stretches recordings at a constant rate or transposes them. [time_mapping.rs](src/time_mapping.rs) stretches sections between flex markers.
- [transients.rs](src/transients.rs) finds transients. [pitch.rs](src/pitch.rs) detects pitch. [pitch_correction.rs](src/pitch_correction.rs) corrects it.
- [stretch.cpp](src/stretch.cpp) wraps [Signalsmith](vendor/). [build.rs](build.rs) builds the wrapper.
- [tests.rs](src/tests.rs) and [pitch_tests.rs](src/pitch_tests.rs) check sound quality and tuning. [examples/flex.rs](examples/flex.rs) makes comparison samples.
