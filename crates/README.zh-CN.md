# Moss 的代码

[English](README.md)

从一次编辑开始，沿着项目、声音和协作的顺序阅读。每个包的说明都列出了入口和相关文件。

| 包 | 用途 |
| --- | --- |
| [moss](app/README.zh-CN.md) | 在窗口里编曲、录音、混音，也可以让智能体操作项目。 |
| [moss-actions](actions/README.zh-CN.md) | 让智能体查询项目、执行一组编辑，再把这一组一起撤销。 |
| [moss-midi-input](midi-input/README.zh-CN.md) | 让外接键盘和控制器把音符、踏板和旋钮动作送进 Moss。 |
| [moss-project-session](project-session/README.zh-CN.md) | 把打开的项目和播放、录音、插件、导出及协作连起来。 |
| [moss-project-model](project-model/README.zh-CN.md) | 保存歌曲及其修改记录，让多人离线编辑后仍能合并和撤销。 |
| [moss-media-files](media-files/README.zh-CN.md) | 把录音存进项目，生成波形数据，并在 Moss 与其他软件之间交换音频和 MIDI 文件。 |
| [moss-time-stretch](time-stretch/README.zh-CN.md) | 让录音跟上项目速度，并能单独调整一个音的音高。 |
| [moss-audio-engine](audio-engine/README.zh-CN.md) | 把轨道混成听得到的声音，接收录音输入，也能离线渲染。 |
| [moss-sound-kit](sound-kit/README.zh-CN.md) | 为乐器和效果器定义参数，记录手动修改。 |
| [moss-ui-kit](ui-kit/README.zh-CN.md) | 在 Moss 窗口里共用按钮、菜单、文本框和绘图工具。 |
| [moss-instruments](instruments/README.zh-CN.md) | 用内置合成器、鼓机和采样器演奏 MIDI 音符。 |
| [moss-effects](effects/README.zh-CN.md) | 用内置效果器调整音色、动态、空间感和响度。 |
| [moss-plugin-host](plugin-host/README.zh-CN.md) | 让用户查找、加载和操作外部插件，单个插件崩溃后可以重新加载。 |
| [moss-voice-chat](voice-chat/README.zh-CN.md) | 在网络延迟不稳定时也能连续听到协作者说话。 |
| [moss-sharing](sharing/README.zh-CN.md) | 让多台电脑同步编辑、交换文件、一起播放和通话。 |
| [moss-sharing-network](sharing-network/README.zh-CN.md) | 让不同网络里的 Moss 直接连到共享服务器，必要时通过中继连接。 |
| [测试共用代码](test-support/README.zh-CN.md) | 几个 crate 的测试共用的代码，不在 Moss 里。 |

在 Linux 和 Windows 上，有些模块用同目录下的另一个文件代替 macOS 的实现，例如用 `name_linux.rs` 代替 `name.rs`。上级模块里的 `#[cfg_attr(…, path = "…")]` 一行选定这个文件。这一行里写着 `not(target_os = "macos")` 时，Windows 也用 Linux 的文件。voice-chat 里由 `opus/linux.rs` 代替 `opus` 模块。用 `rg 'cfg_attr\(.*path' crates -g '*.rs'` 可以找到这些地方。app 里还有两个只在 Linux 上使用、没有对应 macOS 文件的模块：`app/src/menus/app_menu_linux.rs` 在窗口里画出菜单栏，`app/src/commands/keys_linux.rs` 把 Mac 的键盘命令换成 Linux 上的按键。
