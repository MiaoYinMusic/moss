# moss-sharing-network

[English](README.md)

让不同网络里的 Moss 直接连到分享服务器，必要时通过中继连接。

- [lib.rs](src/lib.rs) 配置连接，[client.rs](src/client.rs) 从客户端发起连接。
- [server/](src/server) 接受连接并把数据转发给分享服务器，[http_handshake.rs](src/http_handshake.rs) 协商连接方式。
- [connection_tests.rs](src/connection_tests.rs) 用本机连接检查超时和断开，[test_relay.rs](src/test_relay.rs) 在测试中代替服务器前面的 TLS 入口。
- [tests/](tests) 检查握手和中继别名。
