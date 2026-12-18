# moss-actions

[English](README.md)

让智能体查询工程、执行一组编辑，再把这一组一起撤销。

- [lib.rs](src/lib.rs) 介绍请求和响应，[actions/](src/actions) 按操作列出参数和执行方法。
- [action_runner.rs](src/action_runner.rs) 处理一个连接的请求，[action_context.rs](src/action_context.rs) 提供执行时需要的工程和报告。
- [short_ids.rs](src/short_ids.rs) 分配 t3、r12 这样的短编号，[list_numbers.rs](src/list_numbers.rs) 记录列表中每一项的序号。
- [queries/](src/queries) 读取工程内容，[jobs/](src/jobs) 跟踪需要等待的任务。
- [tests/](tests) 像智能体那样发送请求，检查编辑、查询、撤销和导出，以及多个智能体同时工作时的结果。
