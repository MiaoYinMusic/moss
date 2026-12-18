# moss-audio-engine

[English](README.md)

把轨道混成听得到的声音，接收录音输入，也能离线渲染。

- [lib.rs](src/lib.rs) 列出引擎接口，[engine/](src/engine) 控制播放位置和音频线程。
- [engine/playback_plan.rs](src/engine/playback_plan.rs) 描述要播放的内容，[renderer/](src/renderer) 逐块处理音符、音频和混音。
- [processor.rs](src/processor.rs) 定义乐器和效果器处理音频的接口。
- [devices/](src/devices) 打开输入输出设备并处理延迟，[voice_chat/](src/voice_chat) 混入通话声音。
- [bounce.rs](src/bounce.rs) 离线渲染，[renderer/tests/](src/renderer/tests) 检查输出。
