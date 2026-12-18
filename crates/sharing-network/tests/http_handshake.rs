//! Verify handshake parsing and secret redaction.

use moss_sharing_network::{Auth, Welcome, request, response};
use std::io::ErrorKind;

fn reply(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[test]
fn strict_http_and_json() {
    let hello = reply(r#"{"moss":1}"#);
    assert!(matches!(response(hello.as_bytes()), Ok(Welcome::Hello)));
    let id = "ff".repeat(32);
    for bad in [
        hello.replace("200", "403"),
        hello.replace("1.1", "2"),
        hello.replace("10", "11"),
        hello.replace("10", "10\r\nContent-Length: 10"),
        hello.replace("close", "close\r\nTransfer-Encoding: chunked"),
        hello.replace("application/json", "text/plain"),
        hello.replace("Connection: close\r\n", ""),
        hello.replace("\r\n", "\n"),
        format!("{hello}trailing"),
        reply(&" ".repeat(8192)),
        reply("[1]"),
        reply(r#"{"moss":1,"moss":1}"#),
        reply(r#"{"moss":2}"#),
        reply(r#"{"moss":1,"endpoint":null}"#),
        reply(r#"{"moss":1,"refused":"x"}"#),
        reply(&format!(
            r#"{{"moss":1,"endpoint":"{id}","token":"{id}0"}}"#
        )),
        reply(&format!(
            r#"{{"moss":1,"endpoint":"{}","token":"{id}"}}"#,
            "zz".repeat(32)
        )),
    ] {
        let e = response(bad.as_bytes()).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidData);
        assert!(!e.to_string().contains(&id));
    }
}

#[test]
fn authorization_bytes_and_redaction() {
    let key = Auth::Key([0xa3; 32]);
    let request = String::from_utf8(request(Some(&key), "door.test:8443")).unwrap();
    let secret = "a3".repeat(32);
    assert_eq!(
        request,
        format!(
            "GET /.well-known/moss HTTP/1.1\r\nHost: door.test:8443\r\nAuthorization: Moss key {secret}\r\nConnection: close\r\n\r\n"
        )
    );
    assert!(!format!("{key:?}").contains("163"));
}
