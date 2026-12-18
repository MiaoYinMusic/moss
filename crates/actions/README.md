# moss-actions

[中文](README.zh-CN.md)

Let agents inspect a project and make a group of edits they can undo together.

- [lib.rs](src/lib.rs) explains requests and responses. [actions/](src/actions) defines each action’s arguments and runs the action.
- [action_runner.rs](src/action_runner.rs) handles one connection. [action_context.rs](src/action_context.rs) supplies the project and reports for an action.
- [short_ids.rs](src/short_ids.rs) assigns short IDs such as `t3` and `r12`. [list_numbers.rs](src/list_numbers.rs) numbers entries in lists.
- [queries/](src/queries) reads the project. [jobs/](src/jobs) tracks background work.
- [tests/](tests) sends requests as agents would, covering edits, queries, undo, export and concurrent agents.
