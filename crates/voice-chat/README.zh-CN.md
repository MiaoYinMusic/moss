# moss-voice-chat

[English](README.md)

在网络延迟不稳定时也能连续听到协作者说话。

- [lib.rs](src/lib.rs) 列出通话音频接口，[gate/](src/gate) 判断何时有人说话。
- [opus/](src/opus) 编解码语音，[jitter_buffer/](src/jitter_buffer) 按播放时间整理收到的语音包。
- [remote_voice/](src/remote_voice) 为每位参与者单独解码和播放，[tests.rs](src/tests.rs) 提供测试声音。
