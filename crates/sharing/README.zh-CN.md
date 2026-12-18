# moss-sharing

[English](README.md)

让多台电脑同步编辑、交换文件、一起播放和通话。

- [lib.rs](src/lib.rs) 定义共享数据，[client.rs](src/client.rs) 连接和重连，[server.rs](src/server.rs) 把修改发给参与者。
- [wire.rs](src/wire.rs) 定义消息格式，[connection.rs](src/connection.rs) 通过直连、中继、TLS 或本机 TCP 连接服务器，并收发数据。
- [change_log.rs](src/change_log.rs) 保存修改，[files.rs](src/files.rs) 存放文件，[storage_limits.rs](src/storage_limits.rs) 控制磁盘用量。
- [transfers.rs](src/transfers.rs) 安排传输，[voice_chat.rs](src/voice_chat.rs) 单独传递语音。
- [bin/moss-server/main.rs](src/bin/moss-server/main.rs) 启动独立服务器，[tests/](tests) 检查启动和隔离。
