# moss

[中文](README.zh-CN.md)

Arrange, record and mix in a project window, or give an agent access to the project.

- [main.rs](src/main.rs) selects the launch mode. [application.rs](src/application.rs) opens and closes projects.
- [project_window/](src/project_window) lays out the window and its panels. [commands/](src/commands) routes shortcuts and menu commands to the window.
- Arrange regions in [timeline/](src/timeline), edit notes in [piano_roll/](src/piano_roll) and adjust recordings in [audio_editor/](src/audio_editor).
- [mixer/](src/mixer) displays channel strips. [effect_panel/](src/effect_panel) edits effects and instruments.
- [presenters/](src/presenters) supplies data to views and turns gestures into edits.
- [agents/](src/agents) handles MCP requests and permissions. [agents/plugins/](src/agents/plugins) manages plug-ins written by agents.
- [drive/](src/drive) runs [UI test scripts](../../scripts/ui-tests/). [ui_tests/](src/ui_tests) tests windows with simulated input.
