# moss-plugin-host

[中文](README.zh-CN.md)

Find, load and control external plug-ins and restart individual instances after a crash.

- [lib.rs](src/lib.rs) explains the process lifecycle. [library/](src/library) scans and catalogs plug-ins.
- [process/](src/process) carries audio and commands between processes.
- [audio_units/](src/audio_units), [clap/](src/clap) and [vst3/](src/vst3) implement the three plug-in formats.
- [parameters/](src/parameters) transfers parameter changes. [editor_window.rs](src/editor_window.rs) manages editor windows.
- [bin/plugin-probe.rs](src/bin/plugin-probe.rs) probes plug-ins. [tests/](tests) checks communication with [example plug-ins](examples/).
