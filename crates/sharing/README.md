# moss-sharing

[中文](README.zh-CN.md)

Sync edits, exchange files, play together and make calls across computers.

- [lib.rs](src/lib.rs) defines shared data. [client.rs](src/client.rs) connects and reconnects. [server.rs](src/server.rs) distributes changes.
- [wire.rs](src/wire.rs) defines messages. [connection.rs](src/connection.rs) exchanges them over direct, relayed, TLS or local TCP connections.
- [change_log.rs](src/change_log.rs) stores changes. [files.rs](src/files.rs) stores files. [storage_limits.rs](src/storage_limits.rs) limits disk use.
- [transfers.rs](src/transfers.rs) schedules transfers. [voice_chat.rs](src/voice_chat.rs) carries voice separately.
- [bin/moss-server/main.rs](src/bin/moss-server/main.rs) starts the standalone server. [tests/](tests) checks startup and isolation.
