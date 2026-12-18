# moss-project-session

把打开的工程和播放、录音、插件、导出及协作连起来。

- [lib.rs](src/lib.rs) 画出数据流，[session/](src/session) 里的 Session 处理编辑并收集后台结果。
- [state.rs](src/state.rs) 保存各部分共用的状态，[transport.rs](src/transport.rs) 处理播放、停止和定位。
- [playback_plan/](src/playback_plan) 决定引擎接下来播放什么，[recording/](src/recording) 把输入变成片段。
- [sounds/](src/sounds) 准备音频文件，[sounds/plugins/](src/sounds/plugins) 管理插件实例，[sounds/export/](src/sounds/export) 负责并轨和导出。
- [sharing/](src/sharing) 同步工程和播放位置，[voice_chat/](src/voice_chat) 处理通话。
- [tests/](tests) 用离线工程测试完整操作，包含[旧版工程](tests/fixtures/)。
