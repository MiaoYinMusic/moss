# moss-midi-input

[中文](README.zh-CN.md)

Receive notes, pedal moves and knob changes from MIDI keyboards and controllers.

- [lib.rs](src/lib.rs) lists sources and selects which devices to listen to.
- [core_midi.rs](src/core_midi.rs) connects to Core MIDI. [receive.rs](src/receive.rs) handles incoming data on the receive thread.
- [message.rs](src/message.rs) extracts notes and controller events from packets.
- [tests.rs](src/tests.rs) simulates input. [examples/](examples) includes a listener and a virtual keyboard.
