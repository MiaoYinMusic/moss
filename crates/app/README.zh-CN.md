# moss

[English](README.md)

在窗口里编曲、录音、混音，也可以让智能体操作项目。

- [main.rs](src/main.rs) 选择启动方式，[application.rs](src/application.rs) 负责打开和关闭项目。
- [project_window/](src/project_window) 组织窗口和面板，[commands/](src/commands) 把键盘命令和菜单命令交给窗口。
- [timeline/](src/timeline) 编排片段，[piano_roll/](src/piano_roll) 编辑音符，[audio_editor/](src/audio_editor) 调整录音。
- [mixer/](src/mixer) 显示通道条，[effect_panel/](src/effect_panel) 编辑效果器和乐器。
- [presenters/](src/presenters) 把项目内容交给视图，再把手势转成编辑操作。
- [agents/](src/agents) 处理 MCP 请求和授权，[agents/plugins/](src/agents/plugins) 管理智能体写的插件。
- [drive/](src/drive) 执行[界面测试脚本](../../scripts/ui-tests/)，[ui_tests/](src/ui_tests) 用模拟输入测试窗口。
