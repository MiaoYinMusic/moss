# moss-voice-chat

[中文](README.zh-CN.md)

Keep collaborators’ voices audible through variations in network delay.

- [lib.rs](src/lib.rs) lists call audio interfaces. [gate/](src/gate) detects speech.
- [opus/](src/opus) encodes and decodes voice. [jitter_buffer/](src/jitter_buffer) orders packets for playout.
- [remote_voice/](src/remote_voice) decodes and plays each participant separately. [tests.rs](src/tests.rs) supplies test sounds.
