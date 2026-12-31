# Moss crates

[中文](README.zh-CN.md)

Follow an edit through the project, audio and sharing code. Each crate links to its entry points and related files.

| Crate | Purpose |
| --- | --- |
| [moss](app/README.md) | Arrange, record and mix in a project window, or give an agent access to the project. |
| [moss-actions](actions/README.md) | Let agents inspect a project and make a group of edits they can undo together. |
| [moss-midi-input](midi-input/README.md) | Receive notes, pedal moves and knob changes from MIDI keyboards and controllers. |
| [moss-project-session](project-session/README.md) | Connect an open project to playback, recording, plug-ins, export and sharing. |
| [moss-project-model](project-model/README.md) | Keep the song and its history so collaborators can merge and undo offline edits. |
| [moss-media-files](media-files/README.md) | Store recordings in the project, prepare waveforms and exchange audio and MIDI files with other software. |
| [moss-time-stretch](time-stretch/README.md) | Fit recordings to the project tempo and adjust the pitch of individual notes. |
| [moss-audio-engine](audio-engine/README.md) | Mix tracks for playback, capture input and render offline. |
| [moss-sound-kit](sound-kit/README.md) | Define parameters and track manual edits for instruments and effects. |
| [moss-ui-kit](ui-kit/README.md) | Share buttons, menus, text fields and drawing tools across Moss windows. |
| [moss-instruments](instruments/README.md) | Play MIDI notes with the built-in synth, drums and sampler. |
| [moss-effects](effects/README.md) | Shape tone, dynamics, space and loudness with built-in effects. |
| [moss-plugin-host](plugin-host/README.md) | Find, load and control external plug-ins and restart individual instances after a crash. |
| [moss-voice-chat](voice-chat/README.md) | Keep collaborators’ voices audible through variations in network delay. |
| [moss-sharing](sharing/README.md) | Sync edits, exchange files, play together and make calls across computers. |
| [moss-sharing-network](sharing-network/README.md) | Connect Moss directly to a sharing server across networks or use a relay when needed. |
| [Test support](test-support/README.md) | Share code between the tests of several crates. Not part of Moss. |

On Linux and Windows, some modules use a sibling file in place of the macOS one, such as `name_linux.rs` instead of `name.rs`. A `#[cfg_attr(…, path = "…")]` line in the parent module selects it. With `not(target_os = "macos")` in that line, Windows uses the Linux file, too. In voice-chat, `opus/linux.rs` replaces the `opus` module. Find them with `rg 'cfg_attr\(.*path' crates -g '*.rs'`. Two app modules exist only on Windows and Linux, with no macOS counterpart: `app/src/menus/app_menu.rs` draws the menu bar inside the window, and `app/src/commands/keys_pc.rs` turns the Mac shortcuts into the keys of a PC.
