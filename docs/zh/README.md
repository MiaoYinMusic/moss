# Moss 中文文档

[English](../en/README.md)

按你想做的事选择一篇。文中的设置和菜单名称与 Moss 的中文界面一致。界面还是英文时，在 Mac 上按 `⌘,`，在 Windows 和 Linux 上按 `Ctrl+,` 打开设置。在第一个标签页的 **Language** 下面选**简体中文**，再点 **Restart**。没有这个按钮就重新打开 Moss。见[界面语言](../../README.zh-CN.md#界面语言)。

## 使用 Moss

- [键盘命令和鼠标](guide/key-commands.md) 按区域查走带、录音、编辑和混音操作。
- [在 Windows 上使用 Moss](guide/windows.md) 介绍那里能用的功能、菜单和按键，以及从源码编译。
- [在 Linux 上使用 Moss](guide/linux.md) 介绍从源码编译、实时音频优先级、没有输出设备时怎么办，以及 Linux 上还不能用的功能。

## 设置共享

- [设置共享服务器](guide/sharing-server.md) 让搭档连到自己的 Mac，添加服务器并发出邀请。
- [在 Linux 上共享](guide/sharing-server-linux.md) 安装、检查、更新和停用常开的服务器。

## 了解功能

- [Logic Pro 惯例](features/logic-pro.md) 对照窗口布局、用词和有意保留的差异。
- [两个人一起做一首歌](features/collaboration.md) 了解插件归属、同时编辑、撤销、一起听和录音。
- [全局轨道](features/global-tracks.md) 编排段落、标记、速度、拍号、调号和和弦。
- [Track Stack](features/track-stacks.md) 选择文件夹堆栈或总和堆栈。
- [混音](features/mixing.md) 追踪自动化、发送、总线和并轨的信号路径。
- [Flex Pitch](features/flex-pitch.md) 调整录音里单个音的音高、时间和音量。
- [乐器和路由](features/instruments-and-routing.md) 设置采样、MIDI 效果、侧链、多路输出和组。

## 让智能体在 Moss 里工作

- [连接 MCP](agents/mcp.md) 管理权限、调用工具、处理断线和冲突。
- [读写项目](agents/actions.md) 指定对象和时间，组合编辑，跟踪后台任务。
- [读取项目](agents/reading.md) 查询片段、历史记录和整首歌的问题。
- [修改项目](agents/editing.md) 按主题查参数和例子。
- [操作清单](agents/action-list.md) 按用途查操作名。
- [原生插件](agents/native-plug-ins.md) 了解构建、检查、安装和替换。
- [扩展设计](agents/extensions.md) 讨论随项目分发的扩展，尚未实现。

## 修改代码

- [从想法到 main](development/how-we-work.md) 写计划、先写失败的测试、拿出证据、请人看、写 pull request。每次修改都要守的规则在 [AGENTS.md](../../AGENTS.md)（英文）。
- [架构](development/architecture.md) 从项目模型追到音频线程、插件进程和网络。
- [项目模型](development/project-model.md) 记录对象、合并修改和撤销。
- [渲染](development/rendering.md) 从音符和录音算到混音、并轨和测量。
- [录音](development/recording.md) 处理输入、监听、分段和恢复。
- [共享](development/sharing.md) 连接服务器、传文件、同步播放和通话。
- [插件宿主](development/plug-in-hosting.md) 管理插件进程、处理器和设置。
- [更新](development/updates.md) 构建、签名、公证和安装。
- [界面测试](development/ui-tests.md) 运行检查，编写单人和双人脚本。
- [虚拟声卡](development/virtual-interface.md) 不必真有那块声卡，也能检查输入。
- [动效](development/motion.md) 规定窗口里什么可以动、动多久、怎样检查。
- [原型报告](development/prototype.md) 查阅最初的时间线、音频和插件测量。
