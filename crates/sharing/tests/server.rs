//! Verify the server check command.

use std::net::{SocketAddr, TcpListener};
use std::process::Command;
use std::{env, fs};

#[test]
fn check_requires_a_protocol_answer_and_prints_one_line() {
    let root = env::temp_dir().join(format!("moss-check-{}", std::process::id()));
    // An earlier process with the same number may have left one behind.
    let _ = fs::remove_dir_all(&root);
    fs::create_dir(&root).unwrap();
    let check = |address: SocketAddr, code| {
        let out = Command::new(env!("CARGO_BIN_EXE_moss-server"))
            .current_dir(&root)
            .arg("--check")
            .arg(address.to_string())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        assert_eq!(
            out.stdout
                .iter()
                .chain(&out.stderr)
                .filter(|&&b| b == b'\n')
                .count(),
            1
        );
    };
    let server = moss_sharing::Server::start(root.join("data"), 0).unwrap();
    check(server.address(), 0);
    assert_eq!(fs::read_dir(root.join("data")).unwrap().count(), 1);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    // A TCP listener alone is insufficient.
    let peer = std::thread::spawn(move || drop(listener.accept().unwrap()));
    check(addr, 1);
    peer.join().unwrap();
    drop(server);
    fs::remove_dir_all(root).unwrap();
}
