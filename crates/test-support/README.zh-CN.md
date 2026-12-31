# 测试共用代码

[English](README.md)

几个 crate 的测试共用这里的代码。这个文件夹本身不是 crate，测试用 `#[path]` 引入文件，所以 Moss 里不会有它。

- [timing.rs](timing.rs) 里的 `timing::check` 用来测实际耗时。只有没达到计时目标，而且监测线程在这次测试中有过至少 5 毫秒的停顿，才会重试。算上第一次，最多跑五次。
- [links.rs](links.rs) 里的 `symlink` 用来创建符号链接。在 Windows 上，如果测试没有创建链接的权限，它会返回 `false`。
- [changes.rs](changes.rs) 里的 `change_bytes` 给出共享服务器会接受的一项修改的字节，长度由测试决定。
