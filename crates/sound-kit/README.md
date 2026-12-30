# moss-sound-kit

[中文](README.zh-CN.md)

Built-in instruments and effects share [parameters and controls](src/lib.rs). The Synth has its two envelopes and stereo filter from here. The app draws the same envelope stages. The dynamics effects and the export share [level and loudness](src/level.rs).

Give each parameter a unique ID. Use finite numbers with min < mid < max. Keep the default in range, including the ends. A choice needs at least two items and a valid zero-based index as its default. Its items keep their stored numbers. If it gets new ones after a release, `grown`, `at` or `stored` says where a curve finds them. Use a list for a menu that may grow, and give it more room than it will ever need, because the room stays too.

Start with [Bell](examples/bell.rs). Make a fresh voice for each note and choose its envelope times, filter and gain in a patch. Feed one stereo frame at a time to the voice. On key up, keep ticking with release set until the voice finishes.

Keep the sound source, note handling and parameter table in the instrument. The kit has no UI or audio engine. Add a part only when at least two places use it.
