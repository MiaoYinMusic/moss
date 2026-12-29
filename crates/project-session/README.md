# moss-project-session

[中文](README.zh-CN.md)

Connect an open project to playback, recording, plug-ins, export and sharing.

- [lib.rs](src/lib.rs) shows the data flow. `Session` in [session/](src/session) edits the project and collects background results.
- [state.rs](src/state.rs) holds shared state. [transport.rs](src/transport.rs) handles play, stop and seeking.
- [playback_plan/](src/playback_plan) determines what the engine plays next. [recording/](src/recording) turns input into regions.
- [sounds/](src/sounds) prepares audio files. [sounds/plugins/](src/sounds/plugins) manages plug-in instances. [sounds/export/](src/sounds/export) handles bounces and exports.
- [session/alternatives.rs](src/session/alternatives.rs) goes from one alternative of the open song to another.
- [templates.rs](src/templates.rs) saves projects as templates and begins new ones from them.
- [sharing/](src/sharing) syncs projects and playback positions. [voice_chat/](src/voice_chat) handles calls.
- [tests/](tests) runs complete workflows without a sound card, including recording, sharing, calls and [older projects](tests/fixtures/).
