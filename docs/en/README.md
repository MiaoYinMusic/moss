# Moss documentation in English

[中文](../zh/README.md)

Choose a topic by task. Settings and menu names are those of Moss in English. If your window is in Chinese, press `⌘,` on a Mac or `Ctrl+,` on Windows and Linux to open Settings. Choose **English** under **Language** in the first tab and click the button beside it. If there is no button, start Moss again. [More about languages](../../README.md#language).

## Use Moss

- [Key commands and mouse gestures](guide/key-commands.md) covers transport, recording, editing and mixing by area of the window.
- [Moss on Windows](guide/windows.md) covers what works there, the menus and keys, and building from source.
- [Moss on Linux](guide/linux.md) covers building from source, real-time audio priority, missing output devices and what is not available on Linux yet.

## Set up sharing

- [Set up a sharing server](guide/sharing-server.md) on your Mac, add it in Moss and invite a collaborator.
- [Share projects on Linux](guide/sharing-server-linux.md) explains how to install, check, update and stop an always-on server.

## Explore features

- [Logic Pro conventions](features/logic-pro.md) compares window layouts and terminology and explains where Moss differs by design.
- [Work on a song together](features/collaboration.md) covers plug-in ownership, simultaneous edits, undo, listening together and recording.
- [Global tracks](features/global-tracks.md) covers arrangement sections, markers, tempo, time and key signatures, and chords.
- [Track stacks](features/track-stacks.md) helps you choose between a Folder Stack and a Summing Stack.
- [Mixing](features/mixing.md) traces the signal through automation, sends, buses and bounces.
- [Flex Pitch](features/flex-pitch.md) explains how to adjust the pitch, timing and volume of individual notes in a recording.
- [Instruments and routing](features/instruments-and-routing.md) covers sampling, MIDI effects, side chains, multiple outputs and groups.

## Use an agent in Moss

- [Connect via MCP](agents/mcp.md) to manage permissions, call tools and handle disconnects and conflicts.
- [Read and write projects](agents/actions.md) explains how to specify objects and times, combine edits and track background jobs.
- [Read a project](agents/reading.md) to query regions, history and issues across the song.
- [Edit a project](agents/editing.md) lists parameters and examples by topic.
- [Action list](agents/action-list.md) groups action names by purpose.
- [Native plug-ins](agents/native-plug-ins.md) covers building, checking, installing and replacing plug-ins.
- [Extension design](agents/extensions.md) describes a proposal for extensions that travel with a project. Moss does not support them yet.

## Change the code

- [From an idea to main](development/how-we-work.md) covers plans, the first failing test, evidence, reviews and pull requests. The rules for every change are in [AGENTS.md](../../AGENTS.md).
- [Architecture](development/architecture.md) connects the project model to the audio thread, plug-in processes and network.
- [Project model](development/project-model.md) covers how Moss stores objects, merges changes and handles undo.
- [Rendering](development/rendering.md) follows notes and recordings through mixing, bouncing and metering.
- [Recording](development/recording.md) covers input, monitoring, takes and recovery.
- [Sharing](development/sharing.md) covers server connections, file transfers, synchronized playback and calls.
- [Plug-in hosting](development/plug-in-hosting.md) covers plug-in processes, processors and settings.
- [Updates](development/updates.md) covers building, signing, notarizing and installing Moss.
- [UI tests](development/ui-tests.md) explains how to run checks and write scripts for one or two people.
- [Virtual audio interface](development/virtual-interface.md) checks inputs with an interface that nobody has to own.
- [Motion](development/motion.md) says when something in the window may move, for how long and how to check it.
- [Prototype report](development/prototype.md) gives the first measurements for the timeline, audio and plug-ins.
