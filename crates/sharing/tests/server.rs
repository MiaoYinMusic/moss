//! Verify the commands of the server program that end by themselves.

use std::net::{SocketAddr, TcpListener};
use std::process::Command;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use moss_sharing::{Change, Client, ClientConfig, Event, TlsOptions};

#[path = "../../test-support/changes.rs"]
mod valid_changes;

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

#[test]
fn the_owner_reads_a_history_and_cuts_it() {
    let root = env::temp_dir().join(format!("moss-history-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let server = moss_sharing::Server::start(&root, 0).unwrap();
    let client = Client::create(ClientConfig {
        address: server.address().into(),
        tls: TlsOptions::default(),
        key: None,
        project: [0xab; 16],
        secret: [2; 32],
        person: [1; 16],
        name: "Anna".into(),
        colour: 1,
        seen: 0,
    });
    for n in [1, 2, 3] {
        let id = u128::to_be_bytes(n);
        let bytes = match n {
            // One of a later Moss, which the server lets pass.
            2 => vec![99],
            _ => valid_changes::change_bytes(id, 0, 64),
        };
        let author = [1; 16];
        client.send(Change { id, author, bytes }).unwrap();
    }
    let until = Instant::now() + Duration::from_secs(60);
    let is_last = |event: &Event| matches!(event, Event::Acknowledged { number: 3, .. });
    while !client.poll().iter().any(is_last) {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(1));
    }
    drop(client);

    let history = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_moss-server"));
        let out = command.arg("--history").arg(&root).args(args).output();
        let out = out.unwrap();
        let said = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
        (out.status.success(), said.trim_end().to_owned())
    };
    let (done, why) = history(&["abab"]);
    assert!(!done && why.contains("Close the other"), "{why}");
    drop(server);
    for wrong in [
        &["abab", "--cut-before"][..],
        &["abab", "--cut-before", "two"],
    ] {
        let (done, why) = history(wrong);
        assert!(!done && why.contains("Usage"), "{why}");
    }
    let (done, said) = history(&["abab"]);
    assert!(done && said.contains("cannot read change 2 of 3"), "{said}");
    let kept = "Kept 1 of 3 changes. The others are in changes.cut-1.";
    assert_eq!(
        history(&["abab", "--cut-before", "2"]),
        (true, kept.to_owned())
    );
    let all = "This version can read the whole history. Changes: 1.";
    assert_eq!(history(&["abab"]), (true, all.to_owned()));
    fs::remove_dir_all(root).unwrap();
}
