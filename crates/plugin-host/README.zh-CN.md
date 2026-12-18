# moss-plugin-host

[English](README.md)

让用户查找、加载和操作外部插件，单个插件崩溃后可以重新加载。

- [lib.rs](src/lib.rs) 说明插件进程的生命周期，[library/](src/library) 扫描并记录可用插件。
- [process/](src/process) 在主程序和插件进程之间传递音频及命令。
- [audio_units/](src/audio_units)、[clap/](src/clap) 和 [vst3/](src/vst3) 分别实现三种插件接口。
- [parameters/](src/parameters) 传递参数变化，[editor_window.rs](src/editor_window.rs) 管理编辑器窗口。
- [bin/plugin-probe.rs](src/bin/plugin-probe.rs) 用来检查插件，[tests/](tests) 用[示例插件](examples/)测试进程通信。
