# 测试共用代码

[English](README.md)

几个 crate 的测试共用这里的代码。这个文件夹本身不是 crate，测试用 `#[path]` 引入文件，所以 Moss 里不会有它。

- [timing.rs](timing.rs) 重复那些只能量真实时间的测试，而且只在电脑自己卡住时才重复。
