# Test support

[中文](README.zh-CN.md)

Share code between the tests of several crates. This folder is not a crate. Tests include a file with `#[path]`, so Moss itself never contains it.

- [timing.rs](timing.rs) provides `timing::check` for real-time measurements. A missed timing target gets another attempt only if the monitor thread saw a gap of at least 5 ms somewhere during that attempt. There are at most five attempts in all.
- [links.rs](links.rs) provides `symlink`, which returns `false` on Windows if the tests may not make links.
- [changes.rs](changes.rs) provides `change_bytes`, the bytes of a change that the sharing server accepts, as long as a test needs them.
