# moss-project-model

[中文](README.zh-CN.md)

Keep the song and its history so collaborators can merge and undo offline edits.

- [lib.rs](src/lib.rs) follows an edit through to the project everyone sees.
- [editor.rs](src/editor.rs) accepts edits. [edit/](src/edit) implements gestures. [change.rs](src/change.rs) defines the data each change writes.
- [change_table.rs](src/change_table.rs) merges changes. [project/](src/project) builds tracks, regions and notes from the result.
- [conflicts/](src/conflicts) resolves conflicts by withdrawing a later edit or retrying it on the current content.
- [history/](src/history) tracks authorship and handles undo and redo.
- [alternatives.rs](src/alternatives.rs) decides which change belongs to which alternative of a song, and reads all of them at once to look at them. Moss 0.2.14 hides alternatives.
- [time/](src/time) calculates beats and tempo. [playback/](src/playback) determines what sounds.
- [project_folder.rs](src/project_folder.rs) reads and writes project folders. [template.rs](src/template.rs) writes what a project is now without its history. [tests/](src/tests) checks edits. [examples/speed.rs](examples/speed.rs) measures performance.
