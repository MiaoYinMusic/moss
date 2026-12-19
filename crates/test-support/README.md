# Test support

[中文](README.zh-CN.md)

Share code between the tests of several crates. This folder is not a crate. Tests include a file with `#[path]`, so Moss itself never contains it.

- [timing.rs](timing.rs) repeats a test that must measure real time, but only if the computer itself stalled.
