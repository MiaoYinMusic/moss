# moss-project-model

[English](README.md)

保存歌曲及其修改记录，让多人离线编辑后仍能合并和撤销。

- [lib.rs](src/lib.rs) 说明一次编辑如何变成所有人看到的工程。
- [editor.rs](src/editor.rs) 接受编辑，[edit/](src/edit) 实现手势，[change.rs](src/change.rs) 定义一次修改写入的数据。
- [change_table.rs](src/change_table.rs) 合并修改，[project/](src/project) 从结果生成轨道、片段和音符。
- [conflicts/](src/conflicts) 处理互相冲突的编辑：收回后到的一步，或在现在的内容上再做一次。
- [history/](src/history) 记录谁改了什么，执行撤销和重做。
- [alternatives.rs](src/alternatives.rs) 决定一次修改属于歌曲的哪个备选，也能一次读出所有备选，只看不改。Moss 0.2.14 不显示备选。
- [time/](src/time) 计算节拍和速度，[playback/](src/playback) 推算实际发声的内容。
- [project_folder.rs](src/project_folder.rs) 读写工程目录，[template.rs](src/template.rs) 写出工程现在的样子，不带历史，[tests/](src/tests) 检查编辑结果，[examples/speed.rs](examples/speed.rs) 测量处理速度。
