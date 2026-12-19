# moss-sharing-network

[中文](README.zh-CN.md)

Connect Moss directly to a sharing server across networks or use a relay when needed.

- [lib.rs](src/lib.rs) configures connections. [client.rs](src/client.rs) initiates them.
- [server/](src/server) accepts connections and forwards data to the sharing server. [http_handshake.rs](src/http_handshake.rs) negotiates the connection.
- [connection_tests.rs](src/connection_tests.rs) checks timeouts and disconnects locally. [test_relay.rs](src/test_relay.rs) stands in for the TLS endpoint in tests.
- [tests/](tests) checks handshakes and relay aliases.
