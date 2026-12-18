# moss-midi-input

[English](README.md)

让外接键盘和控制器把音符、踏板和旋钮动作送进 Moss。

- [lib.rs](src/lib.rs) 列出输入源，决定接收哪些设备的消息。
- [core_midi.rs](src/core_midi.rs) 连接 macOS 的 MIDI 服务，[receive.rs](src/receive.rs) 在接收线程上处理数据。
- [message.rs](src/message.rs) 从数据包中读出音符和控制器事件。
- [tests.rs](src/tests.rs) 用模拟输入做测试，[examples/](examples) 提供监听器和虚拟键盘。
