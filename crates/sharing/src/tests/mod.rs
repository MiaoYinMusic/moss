//! Exercise sharing protocol and failure cases.

#[cfg(unix)]
pub(crate) mod closed_folder;
#[path = "../../../test-support/timing.rs"]
pub(crate) mod timing;
#[path = "../../../test-support/changes.rs"]
mod valid_changes;

use self::valid_changes::{change_bytes, empty_change};
use super::*;
use crate::wire::{Hello, Reply, Request};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) const LIMIT: Duration = Duration::from_secs(60);

/// A connection that has not ended.
pub(crate) static OPEN: AtomicBool = AtomicBool::new(false);

pub(crate) struct Temp(pub PathBuf);
impl Temp {
    pub(crate) fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "moss-sync-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        // An earlier process with the same number may have left one behind.
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn server(&self) -> Server {
        Server::start(self.0.join("server"), 0).unwrap()
    }
    fn folder(&self) -> PathBuf {
        self.0.join("server").join(hex(&[1; 16]))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn config(address: SocketAddr, n: u8) -> ClientConfig {
    ClientConfig {
        address: address.into(),
        key: None,
        tls: TlsOptions::default(),
        project: [1; 16],
        secret: [2; 32],
        person: [n; 16],
        name: format!("Guest {n}"),
        colour: n.into(),
        seen: 0,
    }
}

pub(crate) fn change(n: u8) -> Change {
    change_of(n, 64)
}

pub(crate) fn change_of(n: u8, length: usize) -> Change {
    // Made at time 0, by session n.
    let id = u128::from(n).to_be_bytes();
    Change {
        id,
        author: [3; 16],
        bytes: change_bytes(id, n, length),
    }
}

fn room() -> PlaybackCommand {
    PlaybackCommand {
        controller: [0; 16],
        playing: true,
        beat: 5.5,
        server_time_us: wire::now() + 300000,
        bpm: 95.0,
        cycle: Some((4.0, 8.0)),
        number: 999,
    }
}

struct Guest {
    client: Client,
    changes: Vec<(u64, Change)>,
    events: Vec<Event>,
}

impl Guest {
    fn new(config: ClientConfig) -> Self {
        Self::with(Client::join(config))
    }
    fn with(client: Client) -> Self {
        Self {
            client,
            changes: vec![],
            events: vec![],
        }
    }
    fn join(address: SocketAddr, n: u8) -> Self {
        let mut guest = Self::with(Client::join(config(address, n)));
        guest.wait(|e| matches!(e, Event::Connected));
        guest
    }
    fn create(address: SocketAddr, n: u8) -> Self {
        let mut guest = Self::with(Client::create(config(address, n)));
        guest.wait(|e| matches!(e, Event::Connected));
        guest
    }
    fn collect(&mut self) {
        for event in self.client.poll() {
            match event {
                Event::Changes(changes) => self.changes.extend(changes),
                other => self.events.push(other),
            }
        }
    }
    fn until(&mut self, condition: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + LIMIT;
        loop {
            self.collect();
            if condition(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{} changes, events {:?}",
                self.changes.len(),
                self.events
            );
            thread::sleep(Duration::from_millis(2));
        }
    }
    fn wait(&mut self, condition: impl Fn(&Event) -> bool) -> Event {
        self.until(|g| g.events.iter().any(&condition));
        let i = self.events.iter().position(condition).unwrap();
        self.events.remove(i)
    }
    fn history(&mut self, n: usize) {
        self.until(|g| g.changes.len() >= n);
        assert_eq!(self.changes.len(), n);
    }
}

#[test]
fn invite_round_trip_and_reject_malformed_hex() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut invite = Invite::new(listener.local_addr().unwrap()).unwrap();
    invite.project = [171; 16];
    let s = invite.to_string();
    assert!(s.contains(&format!("/{}/", "ab".repeat(16))));
    assert_eq!(s.parse::<Invite>().unwrap(), invite);
    for bad in [
        s.replace("moss:", "https:"),
        s.replace("ab", "+a"),
        s.replace("ab", "é"),
        s[0..s.len() - 1].into(),
        format!("{s}/"),
    ] {
        assert!(bad.parse::<Invite>().is_err());
    }
}

#[test]
fn three_clients_agree_and_an_absent_client_gets_only_the_suffix() {
    let temp = Temp::new();
    let server = temp.server();
    let addr = server.address();
    assert!(addr.ip().is_loopback());
    let mut a = Guest::create(addr, 1);
    let mut b = Guest::join(addr, 2);
    let mut c = Guest::join(addr, 3);
    for n in 0..12 {
        a.client.send(change(n)).unwrap();
        b.client.send(change(100 + n)).unwrap();
    }
    for guest in [&mut a, &mut b, &mut c] {
        guest.history(24);
    }
    assert_eq!(a.changes, b.changes);
    assert_eq!(a.changes, c.changes);
    for (i, (n, _)) in a.changes.iter().enumerate() {
        assert_eq!(*n, i as u64 + 1);
    }
    drop(c);
    let original = a
        .changes
        .iter()
        .find(|(_, c)| c.id == change(2).id)
        .unwrap()
        .0;
    b.client
        .send(Change {
            bytes: vec![55],
            ..change(2)
        })
        .unwrap();
    b.wait(
        |e| matches!(e,Event::Acknowledged{id,number} if *id==change(2).id && *number==original),
    );
    a.client.send(change(222)).unwrap();
    b.history(25);
    let mut back = Guest::new(ClientConfig {
        seen: 24,
        ..config(addr, 3)
    });
    back.history(1);
    assert_eq!(back.changes, vec![(25, change(222))]);
    let mut other = Guest::with(Client::create(ClientConfig {
        project: [5; 16],
        ..config(addr, 5)
    }));
    other.client.send(change(222)).unwrap();
    other.history(1);
    assert_eq!(other.changes, vec![(1, change(222))]);
}

#[test]
fn restart_recovers_a_torn_tail_and_remembers_ids_and_secret() {
    let temp = Temp::new();
    let server = temp.server();
    let mut guest = Guest::create(server.address(), 1);
    guest.client.send(change(1)).unwrap();
    guest.wait(|e| matches!(e, Event::Acknowledged { number: 1, .. }));
    let path = temp.folder().join("changes");
    let size = fs::metadata(&path).unwrap().len();
    drop(guest);
    drop(server);
    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(&[0, 0, 0, 40, 4, 3, 2]).unwrap();
    drop(file);
    let server = temp.server();
    let mut wrong = Guest::new(ClientConfig {
        secret: [3; 32],
        ..config(server.address(), 3)
    });
    wrong.wait(|e| matches!(e,Event::Refused {reason} if reason.contains("invite")));
    let mut b = Guest::join(server.address(), 2);
    b.history(1);
    assert_eq!(fs::metadata(&path).unwrap().len(), size);
    b.client.send(change(1)).unwrap();
    b.client.send(change(2)).unwrap();
    b.wait(|e| matches!(e, Event::Acknowledged { number: 1, .. }));
    b.history(2);
    assert_eq!(b.changes, vec![(1, change(1)), (2, change(2))]);
}

#[test]
fn room_presence_waker_and_limits() {
    let temp = Temp::new();
    let server = temp.server();
    let addr = server.address();
    let mut a = Guest::create(addr, 1);
    let count = Arc::new(AtomicUsize::new(0));
    let wakes = count.clone();
    a.client.set_waker(move || {
        wakes.fetch_add(1, Ordering::Relaxed);
    });
    let mut b = Guest::join(addr, 2);
    b.client.set_status(vec![8; MAX_STATUS]).unwrap();
    a.wait(|e|matches!(e,Event::People(p) if p.len()==2 && p.iter().any(|p|p.status==vec![8;MAX_STATUS] && p.name=="Guest 2" && p.colour==2)));
    assert!(count.load(Ordering::Relaxed) > 1);
    assert!(b.client.set_status(vec![0; MAX_STATUS + 1]).is_err());
    assert!(
        a.client
            .set_room(PlaybackCommand {
                beat: f64::NAN,
                ..room()
            })
            .is_err()
    );
    let mut first = room();
    a.client.set_room(first).unwrap();
    first.number = 1;
    first.controller = [1; 16];
    b.wait(|e| e == &Event::Room(first));
    let second = PlaybackCommand {
        playing: false,
        controller: [2; 16],
        number: 2,
        ..first
    };
    b.client.set_room(second).unwrap();
    a.wait(|e| e == &Event::Room(second));
    a.events.clear();
    drop(b);
    a.wait(|e| matches!(e,Event::People(p) if p.len()==1 && p[0].id==[1;16]));
    let mut late = Guest::join(addr, 3);
    late.wait(|e| e == &Event::Room(second));
}

/// Whoever comes takes a command in front of the list of people for an old one, and waits for that.
#[test]
fn who_is_there_comes_right_behind_the_repeated_command() {
    let temp = Temp::new();
    let server = temp.server();
    let mut a = Guest::create(server.address(), 1);
    a.client.set_room(room()).unwrap();
    a.wait(|e| matches!(e, Event::Room(_)));
    let socket = raw(server.address());
    assert!(matches!(reply(&socket), Reply::Room(_)));
    assert!(matches!(reply(&socket), Reply::People(all) if all.len() == 2));
}

#[test]
fn two_players_restore_an_empty_room_only_once() {
    the_second_restore_keeps_the_first_command(false);
}

#[test]
fn restoring_play_keeps_a_newer_stop() {
    the_second_restore_keeps_the_first_command(true);
}

fn the_second_restore_keeps_the_first_command(stopped: bool) {
    let temp = Temp::new();
    let server = temp.server();
    let first = raw_as(server.address(), 1);
    let second = raw_as(server.address(), 2);
    // Both connections see an empty room before either sends a command.
    for socket in [&first, &second] {
        assert!(matches!(reply(socket), Reply::People(_)));
        wire::write(
            socket,
            &Request::Ping {
                t0: wire::RESTORE_ROOM_PING,
            },
        )
        .unwrap();
        loop {
            if let Reply::Pong { t0, .. } = reply(socket) {
                assert_eq!(t0, -wire::RESTORE_ROOM_PING);
                break;
            }
        }
    }

    let original = PlaybackCommand {
        controller: [3; 16],
        ..room()
    };
    let first_command = if stopped {
        PlaybackCommand {
            playing: false,
            number: 0,
            ..original
        }
    } else {
        PlaybackCommand {
            number: original.number | wire::RESTORE_ROOM,
            ..original
        }
    };
    wire::write(&first, &Request::Room(first_command)).unwrap();
    let accepted = loop {
        if let Reply::Room(room) = reply(&first) {
            break room;
        }
    };

    let competing = PlaybackCommand {
        beat: 12.0,
        server_time_us: original.server_time_us - 1_000_000,
        number: original.number | wire::RESTORE_ROOM,
        ..original
    };
    wire::write(&second, &Request::Room(competing)).unwrap();
    wire::write(&second, &Request::Ping { t0: 45 }).unwrap();
    // This answers only after the server has handled the competing restore.
    loop {
        match reply(&second) {
            Reply::Room(room) => assert_eq!(room, accepted),
            Reply::Pong { t0: 45, .. } => break,
            _ => (),
        }
    }
    let late = raw(server.address());
    assert!(matches!(reply(&late), Reply::Room(room) if room == accepted));
    let expected = if stopped {
        PlaybackCommand {
            controller: [1; 16],
            number: 1,
            ..first_command
        }
    } else {
        original
    };
    assert_eq!(accepted, expected);

    wire::write(&late, &Request::Room(original)).unwrap();
    loop {
        if let Reply::Room(room) = reply(&late) {
            assert_eq!(room.number, accepted.number + 1);
            break;
        }
    }
}

#[test]
fn only_a_numbered_play_can_restore_an_empty_room() {
    let temp = Temp::new();
    let server = temp.server();
    let socket = raw(server.address());
    assert!(matches!(reply(&socket), Reply::People(_)));
    let original = room();
    for invalid in [
        PlaybackCommand {
            playing: false,
            number: original.number | wire::RESTORE_ROOM,
            ..original
        },
        PlaybackCommand {
            number: wire::RESTORE_ROOM,
            ..original
        },
    ] {
        wire::write(&socket, &Request::Room(invalid)).unwrap();
        wire::write(&socket, &Request::Ping { t0: 45 }).unwrap();
        assert!(matches!(reply(&socket), Reply::Pong { t0: 45, .. }));
    }
}

#[test]
fn an_older_server_receives_only_new_playback_commands() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let (socket, _) = accept_hello(&listener);
    wire::write(&socket, &Reply::Welcome).unwrap();
    guest.wait(|event| matches!(event, Event::Connected));
    guest.client.probe_room();
    answer_room_probe(&socket, false);
    wire::write(&socket, &Reply::People(Vec::new())).unwrap();
    guest.wait(|event| matches!(event, Event::People(_)));
    assert!(
        !guest
            .events
            .iter()
            .any(|event| matches!(event, Event::RoomEmpty { .. }))
    );
    send_and_check_stop(&guest.client, &socket);
}

#[test]
fn a_room_answer_from_a_closed_connection_cannot_restore_on_the_next() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let connect = |guest: &mut Guest| {
        let (socket, _) = accept_hello(&listener);
        wire::write(&socket, &Reply::Welcome).unwrap();
        guest.wait(|event| matches!(event, Event::Connected));
        guest.client.probe_room();
        answer_room_probe(&socket, true);
        let answer = guest.wait(|event| matches!(event, Event::RoomEmpty { .. }));
        let Event::RoomEmpty { generation } = answer else {
            unreachable!();
        };
        (socket, generation)
    };
    let (old_socket, old_generation) = connect(&mut guest);
    drop(old_socket);
    guest.wait(|event| matches!(event, Event::Disconnected { .. }));
    let (socket, _) = connect(&mut guest);
    guest.client.restore_room(old_generation, room());
    send_and_check_stop(&guest.client, &socket);
}

fn answer_room_probe(socket: &TcpStream, empty: bool) {
    let until = Instant::now() + LIMIT;
    loop {
        let Request::Ping { t0 } = wire::read(socket, 8192, until).unwrap() else {
            panic!("expected a ping before the server can accept a restore");
        };
        let is_probe = t0 == wire::RESTORE_ROOM_PING;
        wire::write(
            socket,
            &Reply::Pong {
                t0: if is_probe && empty {
                    -t0
                } else {
                    t0.saturating_abs()
                },
                time: wire::now(),
            },
        )
        .unwrap();
        if is_probe {
            return;
        }
    }
}

fn send_and_check_stop(client: &Client, socket: &TcpStream) {
    let stop = PlaybackCommand {
        playing: false,
        number: 0,
        ..room()
    };
    client.set_room(stop).unwrap();
    let until = Instant::now() + LIMIT;
    loop {
        match wire::read(socket, 8192, until).unwrap() {
            Request::Room(room) => {
                assert_eq!(room, stop);
                break;
            }
            Request::Ping { .. } => (),
            _ => panic!("expected a ping or the new Stop"),
        }
    }
}

fn raw(addr: SocketAddr) -> TcpStream {
    raw_as(addr, 9)
}

fn raw_as(addr: SocketAddr, person: u8) -> TcpStream {
    let mut socket = TcpStream::connect(addr).unwrap();
    socket.set_write_timeout(Some(LIMIT)).unwrap();
    socket.write_all(wire::PREFACE).unwrap();
    assert!(matches!(reply(&socket), Reply::Ready));
    wire::write(
        &socket,
        &Hello {
            project: [1; 16],
            secret: [2; 32],
            key: None,
            create: true,
            person: Person {
                id: [person; 16],
                name: "Raw".into(),
                colour: 1,
                status: vec![],
            },
            seen: 0,
        },
    )
    .unwrap();
    assert!(matches!(reply(&socket), Reply::Welcome));
    socket
}

fn reply(socket: &TcpStream) -> Reply {
    said(socket)
}

// What the server says next. When a request comes more than a second after the one before and in
// two pieces, the server first says that it is alive. That depends on the clock, so no test
// may count on it or trip over it.
fn said<T: DeserializeOwned>(mut socket: &TcpStream) -> T {
    let alive = wire::encode(&Reply::Alive).unwrap();
    socket.set_read_timeout(Some(LIMIT)).unwrap();
    loop {
        let mut size = [0; 4];
        socket.read_exact(&mut size).unwrap();
        let mut bytes = vec![0; u32::from_be_bytes(size) as usize];
        socket.read_exact(&mut bytes).unwrap();
        if bytes != alive {
            return wire::decode(&bytes).unwrap();
        }
    }
}

#[test]
fn bad_version_garbage_and_oversized_input_are_isolated() {
    let temp = Temp::new();
    let server = temp.server();
    let addr = server.address();
    let mut a = Guest::create(addr, 1);
    let mut bad = TcpStream::connect(addr).unwrap();
    // Version 1 sent its Hello immediately, without waiting for Ready.
    let mut greeting = b"MOSS\0\x01".to_vec();
    let person = Person {
        id: [9; 16],
        name: "Guest".into(),
        colour: 1,
        status: vec![],
    };
    wire::write(&mut greeting, &([1u8; 16], [2u8; 32], person, 0u64)).unwrap();
    bad.write_all(&greeting).unwrap();
    let mut response = Vec::new();
    bad.set_read_timeout(Some(LIMIT)).unwrap();
    bad.read_to_end(&mut response).unwrap();
    assert_eq!(
        response.len(),
        4 + u32::from_be_bytes(response[..4].try_into().unwrap()) as usize
    );
    let refusal = wire::decode::<Reply>(&response[4..]).unwrap();
    assert!(matches!(refusal,Reply::Refused(s) if s == wire::VERSION_ERROR));
    for frame in [
        vec![0, 0, 0, 2, 255, 255],
        u32::MAX.to_be_bytes().to_vec(),
        {
            let bytes = wire::encode(&Request::Status(vec![1; MAX_STATUS + 1])).unwrap();
            [&(bytes.len() as u32).to_be_bytes()[..], &bytes].concat()
        },
    ] {
        let mut bad = raw(addr);
        bad.write_all(&frame).unwrap();
        bad.set_read_timeout(Some(LIMIT)).unwrap();
        let mut bytes = vec![];
        if let Err(e) = bad.read_to_end(&mut bytes) {
            assert_eq!(e.kind(), io::ErrorKind::ConnectionReset);
        }
    }
    a.client.send(change(9)).unwrap();
    a.history(1);
}

#[test]
fn missing_then_available_hash_checked_and_upload_deduplicated() {
    let temp = Temp::new();
    let server = temp.server();
    let mut a = Guest::create(server.address(), 1);
    let mut b = Guest::join(server.address(), 2);
    let src = temp.0.join("audio");
    let dest = temp.0.join("cache");
    let data = vec![9; CHUNK_SIZE + 3];
    let hash: Hash = Sha256::digest(&data).into();
    b.client.download(hash, &dest);
    b.wait(|e| e == &Event::FileMissing { hash });
    fs::write(&src, b"damaged").unwrap();
    a.client.upload(hash, &src);
    a.wait(|e| matches!(e, Event::FileError { .. }));
    assert!(!temp.folder().join(hex(&hash)).exists());
    fs::write(&src, &data).unwrap();
    a.client.upload(hash, &src);
    a.wait(|e| e == &Event::Uploaded { hash });
    let path = dest.join(hex(&hash));
    b.wait(|e| {
        e == &Event::FileReady {
            hash,
            path: path.clone(),
        }
    });
    assert_eq!(fs::read(&path).unwrap(), data);
    fs::write(&src, b"different").unwrap();
    a.events.clear();
    a.client.upload(hash, &src);
    a.wait(|e| e == &Event::Uploaded { hash });
    assert!(
        !a.events
            .iter()
            .any(|e| matches!(e, Event::FileProgress { .. }))
    );
    fs::write(temp.folder().join(hex(&hash)), b"corrupt").unwrap();
    b.client.download(hash, &dest);
    b.wait(|e| matches!(e, Event::FileError { .. }));
    assert_eq!(fs::read(&path).unwrap(), data);
}

#[test]
fn a_stalled_download_does_not_delay_changes_or_room_commands() {
    let temp = Temp::new();
    let server = temp.server();
    let addr = server.address();
    let mut a = Guest::create(addr, 1);
    let mut b = Guest::join(addr, 2);
    let data = vec![7; CHUNK_SIZE];
    let hash = Sha256::digest(&data).into();
    let path = temp.0.join("file");
    fs::write(&path, data).unwrap();
    a.client.upload(hash, path);
    a.wait(|e| e == &Event::Uploaded { hash });
    let stalled = raw(addr);
    for _ in 0..100 {
        if wire::write(&stalled, &Request::Get { hash, offset: 0 }).is_err() {
            break;
        }
    }
    a.client.send(change(8)).unwrap();
    a.client.set_room(room()).unwrap();
    b.history(1);
    b.wait(|e| matches!(e, Event::Room(_)));
}

// Cut a seeded byte within a reply, including the case where the change
// is already durable and the acknowledgement is lost.
enum Cut {
    Welcome,
    Ack,
    Listing(std::sync::mpsc::Receiver<()>),
    Upload,
    Download,
    None,
}

fn proxy(address: SocketAddr, cuts: Vec<Cut>, test: impl FnOnce(SocketAddr)) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let local = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let handle = scope.spawn(|| {
            let mut seed = 0x356947ab_u32;
            let mut random = || {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                seed
            };
            for cut in cuts {
                let deadline = Instant::now() + LIMIT;
                let (mut downstream, _) = loop {
                    if let Ok(socket) = listener.accept() {
                        break socket;
                    }
                    assert!(
                        !done.load(Ordering::Acquire) && Instant::now() < deadline,
                        "client did not reconnect"
                    );
                    thread::sleep(Duration::from_millis(1));
                };
                let upstream = TcpStream::connect(address).unwrap();
                for socket in [&downstream, &upstream] {
                    socket.set_nonblocking(false).unwrap();
                    socket.set_nodelay(true).unwrap();
                    socket.set_write_timeout(Some(LIMIT)).unwrap();
                    socket.set_read_timeout(Some(LIMIT)).unwrap();
                }
                let mut from = downstream.try_clone().unwrap();
                let mut to = upstream.try_clone().unwrap();
                let relay = thread::spawn(move || {
                    let _ = io::copy(&mut from, &mut to);
                    let _ = to.shutdown(Shutdown::Both);
                });
                let mut skip = 1 + random() % 3;
                let deadline = Instant::now() + LIMIT;
                loop {
                    assert!(Instant::now() < deadline, "proxy did not finish");
                    let Ok(reply) = wire::read::<Reply>(&upstream, wire::FRAME_LIMIT, deadline)
                    else {
                        assert!(matches!(cut, Cut::None), "disconnected before planned cut");
                        break;
                    };
                    let candidate = match cut {
                        Cut::Welcome => matches!(reply, Reply::Welcome),
                        Cut::Ack => matches!(reply, Reply::Ack(..)),
                        Cut::Listing(_) => matches!(
                            reply,
                            Reply::Listed {
                                confirmed: true,
                                ..
                            }
                        ),
                        Cut::Upload => matches!(reply,Reply::Resume(_,n) if n>0),
                        Cut::Download => matches!(reply, Reply::Chunk { .. }),
                        Cut::None => false,
                    };
                    thread::sleep(Duration::from_micros((random() % 900) as u64));
                    if candidate && (skip == 0 || matches!(cut, Cut::Welcome | Cut::Listing(_))) {
                        let body = wire::encode(&reply).unwrap();
                        let count = random() as usize % body.len();
                        downstream
                            .write_all(&(body.len() as u32).to_be_bytes())
                            .unwrap();
                        downstream.write_all(&body[..count]).unwrap();
                        break;
                    }
                    if candidate {
                        skip -= 1;
                    }
                    if wire::write(&downstream, &reply).is_err() {
                        break;
                    }
                }
                let _ = upstream.shutdown(Shutdown::Both);
                let _ = downstream.shutdown(Shutdown::Both);
                relay.join().unwrap();
                if let Cut::Listing(resume) = cut {
                    resume.recv_timeout(LIMIT).unwrap();
                }
            }
        });
        test(local);
        done.store(true, Ordering::Release);
        handle.join().unwrap();
    });
}

#[test]
fn lost_acknowledgements_converge_through_three_seeded_cuts() {
    let temp = Temp::new();
    let server = temp.server();
    let mut b = Guest::create(server.address(), 2);
    proxy(
        server.address(),
        vec![Cut::Ack, Cut::Ack, Cut::Ack, Cut::None],
        |addr| {
            let mut a = Guest::join(addr, 1);
            for n in 0..32 {
                a.client.send(change(n)).unwrap();
            }
            a.wait(|e| matches!(e, Event::Disconnected { .. }));
            b.client.send(change(80)).unwrap();
            a.client.send(change(81)).unwrap();
            a.until(|g| {
                g.events
                    .iter()
                    .filter(|e| matches!(e, Event::Acknowledged { .. }))
                    .count()
                    == 33
            });
            a.history(34);
            b.history(34);
            assert_eq!(a.changes, b.changes);
            let mut ids: Vec<_> = b.changes.iter().map(|(_, c)| c.id[15]).collect();
            ids.sort();
            assert_eq!(ids, (0..32).chain([80, 81]).collect::<Vec<_>>());
        },
    );
}

#[test]
fn upload_and_download_resume_after_mid_frame_disconnects() {
    let temp = Temp::new();
    let server = temp.server();
    let src = temp.0.join("sound");
    let dest = temp.0.join("out");
    let data: Vec<_> = (0..CHUNK_SIZE * 9 + 123).map(|i| (i % 251) as u8).collect();
    let hash: Hash = Sha256::digest(&data).into();
    fs::write(&src, &data).unwrap();
    proxy(
        server.address(),
        vec![Cut::Upload, Cut::Download, Cut::None],
        |addr| {
            let mut a = Guest::create(addr, 1);
            a.client.upload(hash, &src);
            a.wait(|e| matches!(e, Event::Disconnected { .. }));
            a.wait(|e| e == &Event::Uploaded { hash });
            let path = dest.join(hex(&hash));
            a.client.download(hash, &dest);
            a.wait(|e| matches!(e, Event::Disconnected { .. }));
            assert!(!path.exists());
            a.wait(|e| {
                e == &Event::FileReady {
                    hash,
                    path: path.clone(),
                }
            });
            assert_eq!(fs::read(path).unwrap(), data);
            for uploading in [true, false] {
                let progress: Vec<_> = a
                    .events
                    .iter()
                    .filter_map(|e| match e {
                        Event::FileProgress {
                            done, uploading: u, ..
                        } if *u == uploading => Some(*done),
                        _ => None,
                    })
                    .collect();
                let chunk = CHUNK_SIZE as u64;
                if uploading {
                    // The server can have committed more than the last ack we
                    // saw. The new offer must resume there, never start over.
                    assert_eq!(progress[0], 0);
                    assert!(progress.len() >= 2);
                    assert!(progress.windows(2).all(|p| p[0] < p[1]));
                    assert!(progress.iter().all(|n| n % chunk == 0 && *n <= 9 * chunk));
                } else {
                    assert_eq!(progress, (1..=9).map(|n| n * chunk).collect::<Vec<_>>());
                }
            }
        },
    );
}

#[test]
fn clock_uses_the_fastest_ping_even_with_a_delayed_return_path() {
    timing::check(fastest_ping);
}

fn fastest_ping() -> bool {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let socket = accept(&listener);
    socket.set_nodelay(true).unwrap();
    let deadline = Instant::now() + LIMIT;
    wire::read_exact(&socket, &mut [0; 6], deadline).unwrap();
    wire::write(&socket, &Reply::Ready).unwrap();
    let _: Hello = wire::read(&socket, 8192, deadline).unwrap();
    wire::write(&socket, &Reply::Welcome).unwrap();
    let offset = 12_000_000;
    for delay in [0, 120] {
        let Request::Ping { t0 } = wire::read(&socket, 128, deadline).unwrap() else {
            panic!("expected ping")
        };
        let time = wire::now() + offset;
        thread::sleep(Duration::from_millis(delay));
        wire::write(&socket, &Reply::Pong { t0, time }).unwrap();
        wire::write(&socket, &Reply::Room(room())).unwrap();
        guest.wait(|e| matches!(e, Event::Room(_)));
        if (guest.client.server_time_us() - wire::now() - offset).abs() >= 30_000 {
            return false;
        }
    }
    true
}

#[test]
fn a_live_client_rejoins_after_restart_and_drains_offline_work() {
    let temp = Temp::new();
    let server = temp.server();
    let addr = server.address();
    let mut a = Guest::create(addr, 1);
    a.client.send(change(1)).unwrap();
    a.history(1);
    drop(server);
    a.wait(|e| matches!(e, Event::Disconnected { .. }));
    a.client.send(change(2)).unwrap();
    let server = Server::start(temp.0.join("server"), addr).unwrap();
    a.wait(|e| e == &Event::Connected);
    a.history(2);
    a.wait(|e| matches!(e, Event::Acknowledged { number: 2, .. }));
    let mut b = Guest::join(server.address(), 2);
    b.history(2);
    assert_eq!(a.changes, b.changes);
    assert_eq!(a.changes, vec![(1, change(1)), (2, change(2))]);
}

#[test]
fn a_burst_of_presence_preserves_other_clients_history() {
    let temp = Temp::new();
    let server = temp.server();
    let addr = server.address();
    let a = Guest::create(addr, 1);
    let mut b = Guest::join(addr, 2);
    for n in 0_u16..250 {
        a.client.set_status(n.to_be_bytes().to_vec()).unwrap();
    }
    a.client.send(change(3)).unwrap();
    b.wait(|e|matches!(e,Event::People(p) if p.iter().any(|person|person.status==249_u16.to_be_bytes())));
    b.history(1);
    assert!(
        !b.events
            .iter()
            .any(|e| matches!(e, Event::Disconnected { .. }))
    );
}

#[test]
fn a_silent_peer_cannot_hold_a_partial_frame_open() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let peer = accept(&listener);
    socket.write_all(&[0, 0, 0, 2, 1]).unwrap();
    let result = wire::read::<Reply>(&peer, 128, Instant::now() + Duration::from_millis(50));
    assert!(matches!(
        result.unwrap_err().kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ));
}

#[test]
fn a_new_uploader_resumes_a_partial_file_after_server_restart() {
    let temp = Temp::new();
    let server = temp.server();
    let data = vec![7; CHUNK_SIZE * 2 + 11];
    let total = data.len() as u64;
    let hash: Hash = Sha256::digest(&data).into();
    let socket = raw(server.address());
    assert!(matches!(reply(&socket), Reply::People(_)));
    wire::write(&socket, &Request::Offer { hash, total }).unwrap();
    assert!(matches!(reply(&socket), Reply::Resume(_, 0)));
    wire::write(
        &socket,
        &Request::Put {
            hash,
            total,
            offset: 0,
            bytes: data[..CHUNK_SIZE].to_vec(),
        },
    )
    .unwrap();
    assert!(matches!(reply(&socket),Reply::Resume(_,offset) if offset==CHUNK_SIZE as u64));
    drop(socket);
    drop(server);

    let server = temp.server();
    let src = temp.0.join("source");
    fs::write(&src, &data).unwrap();
    let mut a = Guest::join(server.address(), 1);
    a.client.upload(hash, &src);
    let first = a.wait(|e| matches!(e, Event::FileProgress { .. }));
    assert_eq!(
        first,
        Event::FileProgress {
            hash,
            done: CHUNK_SIZE as u64,
            total,
            uploading: true
        }
    );
    a.wait(|e| e == &Event::Uploaded { hash });
    assert_eq!(fs::read(temp.folder().join(hex(&hash))).unwrap(), data);
}

#[test]
fn one_person_can_edit_from_two_connections_without_duplicate_presence() {
    let temp = Temp::new();
    let server = temp.server();
    let mut a = Guest::create(server.address(), 1);
    let mut b = Guest::join(server.address(), 1);
    b.client.set_status(vec![42]).unwrap();
    let people = a.wait(|e| matches!(e,Event::People(p) if p.iter().any(|p|p.status == [42])));
    assert!(matches!(people, Event::People(p) if p.len()==1));
    a.client.set_status(vec![43]).unwrap();
    b.wait(|e| matches!(e,Event::People(p) if p.len()==1 && p[0].status == [43]));
    for c in [&a, &b] {
        c.client.send(change(1)).unwrap();
        c.client.send(change(1)).unwrap();
    }
    a.client.send(change(2)).unwrap();
    b.client.send(change(3)).unwrap();
    a.history(3);
    b.history(3);
    assert_eq!(a.changes, b.changes);
    b.events.clear();
    drop(a);
    b.wait(|e| matches!(e,Event::People(p) if p.len()==1 && p[0].status == [42]));
}

#[test]
fn cannot_queue_a_room_takeover_while_disconnected() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let client = Client::join(config(listener.local_addr().unwrap(), 1));
    let _socket = accept(&listener);
    assert!(client.set_room(room()).is_err());
}

// 0.2.2 reads six bytes, refuses an unknown version and closes.
fn refuse_http(listener: &TcpListener) {
    listener.set_nonblocking(false).unwrap();
    let socket = accept(listener);
    let mut preface = [0; 6];
    wire::read_exact(&socket, &mut preface, Instant::now() + LIMIT).unwrap();
    assert_eq!(&preface, b"GET /.");
    wire::write(&socket, &Reply::Refused(wire::VERSION_ERROR.into())).unwrap();
    // Closing with the rest of the request unread could reset the connection
    // before the refusal is out.
    let _ = socket.shutdown(Shutdown::Write);
    let _ = (&socket).read_to_end(&mut Vec::new());
}

fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + LIMIT;
    listener.set_nonblocking(true).unwrap();
    let socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(1))
            }
            Err(e) => panic!("Expected a Moss connection. {e}"),
        }
    };
    socket.set_nonblocking(false).unwrap();
    socket.set_read_timeout(Some(LIMIT)).unwrap();
    socket.set_write_timeout(Some(LIMIT)).unwrap();
    socket
}

pub(crate) fn accept_hello(listener: &TcpListener) -> (TcpStream, Hello) {
    let socket = accept(listener);
    let deadline = Instant::now() + LIMIT;
    // As the server does. Linux otherwise holds a reply back for 40 ms.
    socket.set_nodelay(true).unwrap();
    let mut preface = [0; 6];
    wire::read_exact(&socket, &mut preface, deadline).unwrap();
    assert_eq!(&preface, wire::PREFACE);
    wire::write(&socket, &Reply::Ready).unwrap();
    let hello = wire::read(&socket, 8192, deadline).unwrap();
    (socket, hello)
}

#[test]
fn listener_check_requires_checked_after_ready() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let check = thread::spawn(move || check_listener(address));
    let (socket, hello) = accept_hello(&listener);
    assert_eq!(hello.seen, wire::CHECK_SERVER);
    assert!(!hello.create && hello.key.is_none());
    wire::write(&socket, &Reply::Welcome).unwrap();
    assert!(check.join().unwrap().is_err());
}

#[test]
fn an_early_ack_waits_for_the_matching_history() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    guest.client.send(change(2)).unwrap();
    // Drop after the ack, then after replay of another person's change.
    // The final greeting must resume at 1 and still retry our change.
    for (attempt, seen) in [0, 0, 1].into_iter().enumerate() {
        let (socket, hello) = accept_hello(&listener);
        assert_eq!(hello.seen, seen);
        wire::write(&socket, &Reply::Welcome).unwrap();
        let deadline = Instant::now() + LIMIT;
        loop {
            match wire::read::<Request>(&socket, 8192, deadline).unwrap() {
                Request::Send(c) => {
                    assert_eq!(c, change(2));
                    break;
                }
                Request::Ping { .. } => {}
                _ => panic!("expected a pending change"),
            }
        }
        wire::write(&socket, &Reply::Ack(change(2).id, 2)).unwrap();
        if attempt == 2 {
            wire::write(&socket, &Reply::Change(2, change(2))).unwrap();
            guest.wait(|e| matches!(e, Event::Acknowledged { number: 2, .. }));
            break;
        }
        if attempt == 1 {
            wire::write(&socket, &Reply::Change(1, change(1))).unwrap();
            guest.history(1);
        }
        drop(socket);
        guest.wait(|e| matches!(e, Event::Disconnected { .. }));
        assert!(
            !guest
                .events
                .iter()
                .any(|e| matches!(e, Event::Acknowledged { .. }))
        );
    }
    assert_eq!(guest.changes, [(1, change(1)), (2, change(2))]);
}

#[test]
fn a_server_behind_seen_cannot_start_a_second_history() {
    let temp = Temp::new();
    let server = temp.server();
    for existing in [false, true] {
        let mut guest = Guest::new(ClientConfig {
            seen: if existing { 2 } else { u64::MAX },
            ..config(server.address(), 2)
        });
        guest.client.send(change(3)).unwrap();
        guest.wait(|e| matches!(e, Event::Refused { .. }));
        if !existing {
            assert!(!temp.folder().exists());
            let mut a = Guest::create(server.address(), 1);
            a.client.send(change(1)).unwrap();
            a.history(1);
        }
    }
    let mut a = Guest::join(server.address(), 1);
    a.client.send(change(2)).unwrap();
    a.history(2);
    assert_eq!(a.changes, [(1, change(1)), (2, change(2))]);
}

#[test]
fn a_good_upload_repairs_a_damaged_server_copy() {
    let temp = Temp::new();
    let server = temp.server();
    let mut a = Guest::create(server.address(), 1);
    let path = temp.0.join("source");
    fs::write(&path, b"good").unwrap();
    let hash: Hash = Sha256::digest(b"good").into();
    let published = temp.folder().join(hex(&hash));
    fs::write(&published, b"oops").unwrap();
    a.client.upload(hash, path);
    a.wait(|e| e == &Event::Uploaded { hash });
    assert_eq!(fs::read(published).unwrap(), b"good");
}

#[test]
fn a_bad_abandoned_prefix_does_not_poison_the_next_upload() {
    let temp = Temp::new();
    let server = temp.server();
    let mut a = Guest::create(server.address(), 1);
    let path = temp.0.join("source");
    fs::write(&path, b"good").unwrap();
    let hash: Hash = Sha256::digest(b"good").into();
    let published = temp.folder().join(hex(&hash));
    fs::write(published.with_extension("part"), b"ba").unwrap();
    a.client.upload(hash, path);
    let done = a.wait(|e| matches!(e, Event::Uploaded { .. } | Event::FileError { .. }));
    assert_eq!(done, Event::Uploaded { hash });
    assert_eq!(fs::read(published).unwrap(), b"good");
}

pub(crate) fn disk_event(t: &mut crate::transfers::Transfers) -> Event {
    let deadline = Instant::now() + LIMIT;
    loop {
        if let Some(event) = t.finished() {
            return event;
        }
        assert!(Instant::now() < deadline);
        thread::park_timeout(Duration::from_millis(10));
    }
}

#[test]
fn downloads_reject_a_changing_total_even_if_the_hash_matches() {
    use crate::transfers::{Job, Transfers};
    let temp = Temp::new();
    let bytes = vec![7; CHUNK_SIZE];
    let hash = Sha256::digest(&bytes).into();
    let mut t = Transfers::default();
    t.push(Job {
        hash,
        path: temp.0.clone(),
        upload: false,
    });
    assert!(matches!(
        t.request(),
        Some(Ok(Request::Get { offset: 0, .. }))
    ));
    let offset = CHUNK_SIZE as u64;
    t.receive(Reply::Chunk {
        hash,
        total: offset + 1,
        offset: 0,
        bytes,
    })
    .unwrap();
    assert!(matches!(disk_event(&mut t), Event::FileProgress { .. }));
    assert!(matches!(t.request(), Some(Ok(Request::Get { .. }))));
    let event = t
        .receive(Reply::Chunk {
            hash,
            total: offset,
            offset,
            bytes: vec![],
        })
        .unwrap();
    assert!(event.is_none());
    assert!(matches!(disk_event(&mut t), Event::FileError { .. }));
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);
}

#[test]
fn availability_is_remembered_while_a_missing_reply_waits_for_disk() {
    use crate::transfers::{Job, Transfers};
    let temp = Temp::new();
    let hash = [1; 32];
    let mut t = Transfers::default();
    t.push(Job {
        hash,
        path: temp.0.clone(),
        upload: false,
    });
    t.request().unwrap().unwrap();
    t.receive(Reply::Chunk {
        hash,
        offset: 0,
        total: CHUNK_SIZE as u64 + 1,
        bytes: vec![0; CHUNK_SIZE],
    })
    .unwrap();
    assert!(matches!(disk_event(&mut t), Event::FileProgress { .. }));
    t.request().unwrap().unwrap();
    t.receive(Reply::Missing(hash)).unwrap();
    t.receive(Reply::Available(hash)).unwrap();
    assert_eq!(disk_event(&mut t), Event::FileMissing { hash });
    assert!(matches!(t.request(), Some(Ok(Request::Get { hash: h, offset: 0 })) if h == hash));
}

#[test]
fn repeated_requests_for_a_missing_file_wait_only_once() {
    use crate::transfers::{Job, Transfers};
    let temp = Temp::new();
    let hash = [0; 32];
    let mut t = Transfers::default();
    for _ in 0..1000 {
        t.push(Job {
            hash,
            path: temp.0.clone(),
            upload: false,
        });
        if t.request().is_some() {
            t.receive(Reply::Missing(hash)).unwrap();
        }
    }
    t.receive(Reply::Available(hash)).unwrap();
    assert!(t.request().is_some());
    t.receive(Reply::Missing(hash)).unwrap();
    assert!(t.request().is_none());
}

#[test]
fn losing_the_key_file_cannot_give_away_existing_history() {
    let temp = Temp::new();
    let server = temp.server();
    let mut a = Guest::create(server.address(), 1);
    a.client.send(change(1)).unwrap();
    a.history(1);
    drop(a);
    drop(server);
    fs::remove_file(temp.folder().join("key")).unwrap();
    let server = temp.server();
    let mut b = Guest::with(Client::create(ClientConfig {
        secret: [9; 32],
        ..config(server.address(), 2)
    }));
    let result = b.wait(|e| {
        matches!(
            e,
            Event::Connected | Event::Refused { .. } | Event::Disconnected { .. }
        )
    });
    assert!(matches!(result, Event::Refused { .. }));
    assert!(!temp.folder().join("key").exists());
}

#[test]
fn an_upload_refuses_links_swapped_in_after_the_offer() {
    use crate::transfers::{Job, Transfers};
    for replace_folder in [false, true] {
        let temp = Temp::new();
        let folder = temp.0.join("files");
        fs::create_dir(&folder).unwrap();
        let path = folder.join("source");
        fs::write(&path, b"abc").unwrap();
        let hash = Sha256::digest(b"abc").into();
        let mut transfers = Transfers::default();
        transfers.push(Job {
            hash,
            path: path.clone(),
            upload: true,
        });
        assert!(matches!(
            transfers.request(),
            Some(Ok(Request::Offer { .. }))
        ));
        transfers.receive(Reply::Resume(hash, 0)).unwrap();

        // The size check alone cannot detect this replacement.
        let original = if replace_folder { &folder } else { &path };
        let moved = temp.0.join("moved");
        fs::rename(original, &moved).unwrap();
        if !crate::links::symlink(&moved, original) {
            return;
        }
        assert!(
            matches!(transfers.request(), Some(Err(Event::FileError { hash: h, .. })) if h == hash)
        );
        assert!(transfers.request().is_none());
    }
}

#[test]
fn a_changed_upload_size_does_not_disconnect_the_project() {
    use crate::transfers::{Job, Transfers};
    let temp = Temp::new();
    let path = temp.0.join("source");
    fs::write(&path, b"abc").unwrap();
    let hash = [0; 32];
    let mut t = Transfers::default();
    t.push(Job {
        hash,
        path: path.clone(),
        upload: true,
    });
    assert!(matches!(
        t.request(),
        Some(Ok(Request::Offer { total: 3, .. }))
    ));
    t.receive(Reply::Resume(hash, 0)).unwrap();
    fs::write(path, b"abcd").unwrap();
    assert!(matches!(t.request(), Some(Err(Event::FileError { .. }))));
}

/// Returns where each record begins, and where the last one ends.
fn write_log(path: &std::path::Path, batches: &[&[Change]]) -> Vec<usize> {
    let mut log = change_log::Log::open(path).unwrap();
    for batch in batches {
        log.append(batch).unwrap();
    }
    (0..=log.count())
        .map(|n| log.offset(n).unwrap() as usize)
        .collect()
}

/// The server refuses the log as damaged, and leaves every byte of it.
fn is_refused_whole(path: &std::path::Path) -> bool {
    let bytes = fs::read(path).unwrap();
    let refused = matches!(change_log::Log::open(path), Err(e)
        if e.to_string().starts_with("The server is missing part"));
    refused && fs::read(path).unwrap() == bytes
}

#[test]
fn no_changed_bit_costs_a_confirmed_change() {
    let temp = Temp::new();
    let path = temp.0.join("record");
    let changes: Vec<_> = (1u8..)
        .zip([64, 300, 20, 64, 90])
        .map(|(n, length)| Change {
            // Behind a damaged length they can be taken for more of it.
            bytes: change_bytes(change(n).id, !n, length),
            ..change(n)
        })
        .collect();
    let starts = write_log(&path, &[&changes]);
    let bytes = fs::read(&path).unwrap();
    let mut lost = Vec::new();
    for at in 0..bytes.len() {
        for bit in 0..8 {
            let mut damaged = bytes.clone();
            damaged[at] ^= 1 << bit;
            fs::write(&path, &damaged).unwrap();
            if !is_refused_whole(&path) {
                let record = starts.partition_point(|start| *start <= at);
                lost.push((record, at - starts[record - 1], bit));
            }
        }
    }
    assert!(
        lost.is_empty(),
        "{} of {} bits cost a change, the first ones (record, byte, bit): {:?}",
        lost.len(),
        bytes.len() * 8,
        &lost[..lost.len().min(5)]
    );
}

/// A crash leaves the beginning of what was written last. Behind it can be zeros, if the file got
/// longer first.
#[test]
fn torn_record_prefix_recovers_the_same_sequence() {
    let temp = Temp::new();
    let path = temp.0.join("record");
    let batch = [(2, 300), (3, 20)].map(|(n, length)| change_of(n, length));
    let starts = write_log(&path, &[&[change(1)], &batch]);
    let bytes = fs::read(&path).unwrap();
    let (first, second, end) = (starts[1], starts[2], starts[3]);
    // Both ends of the long record and some of the rest. Each opening waits for the disk.
    let cuts = (first..first + 45)
        .chain([first + 64, first + 128, first + 256])
        .chain(second - 40..second + 12)
        .chain(second + 32..second + 46)
        .chain(end - 12..=end);
    for cut in cuts {
        let whole = starts.partition_point(|start| *start <= cut) - 1;
        for size in [cut, end, end + 4096] {
            let mut torn = bytes[..cut].to_vec();
            torn.resize(size, 0);
            fs::write(&path, &torn).unwrap();
            // A sum of which only a part is there looks like a damaged one if zeros follow.
            let in_a_sum = starts.get(whole + 1).is_some_and(|end| cut > end - 32);
            if size > cut && in_a_sum && is_refused_whole(&path) {
                continue;
            }
            fs::write(&path, &torn).unwrap();
            let mut log = change_log::Log::open(&path)
                .unwrap_or_else(|e| panic!("{cut} bytes and {} zeros: {e}", size - cut));
            assert_eq!(log.count(), whole as u64, "{cut} bytes");
            let (kept, rest) = torn.split_at(starts[whole]);
            assert!(fs::read(&path).unwrap() == kept);
            if !rest.is_empty() {
                let aside = path.with_extension("damaged-1");
                assert!(fs::read(&aside).unwrap() == rest, "{cut} bytes");
                fs::remove_file(aside).unwrap();
            }
            assert_eq!(log.append(&batch).unwrap(), [2, 3]);
            assert!(fs::read(&path).unwrap() == bytes);
        }
    }
    for cut in [first + 128, end] {
        let mut damaged = bytes[..cut].to_vec();
        damaged.resize(cut + 4096, 0);
        damaged.push(1);
        fs::write(&path, &damaged).unwrap();
        assert!(is_refused_whole(&path), "{cut} bytes");
    }
}

/// The sum of a confirmed change that the disk has lost looks like a crash.
#[test]
fn what_is_cut_off_a_log_stays_beside_it() {
    let temp = Temp::new();
    let path = temp.0.join("record");
    let starts = write_log(&path, &[&[change(1), change(2)]]);
    let mut damaged = fs::read(&path).unwrap();
    let sum = damaged.len() - 32;
    damaged[sum..].fill(0);
    fs::write(&path, &damaged).unwrap();
    let aside = |n| path.with_extension(format!("damaged-{n}"));

    let mut space = crate::storage_limits::StorageLimits::default();
    space.fail_sync = Some(temp.0.clone());
    assert!(change_log::Log::open_in(&path, space).is_err());
    assert!(fs::read(&path).unwrap() == damaged);
    assert!(!aside(1).exists(), "every try would leave one");

    for n in 1..=2 {
        fs::write(&path, &damaged).unwrap();
        let log = change_log::Log::open(&path).unwrap();
        assert_eq!(log.count(), 1);
        assert!(fs::read(aside(n)).unwrap() == damaged[starts[1]..]);
    }
}

/// Without a sync.
fn write_record(path: &std::path::Path, change: &Change) {
    let bytes = wire::encode(change).unwrap();
    let mut record = (bytes.len() as u32).to_be_bytes().to_vec();
    record.extend(&bytes);
    record.extend(Sha256::digest(&bytes));
    fs::write(path, record).unwrap();
}

#[test]
fn every_change_is_synced_before_anybody_is_told() {
    let temp = Temp::new();
    let path = temp.0.join("record");
    write_record(&path, &change(1));
    let mut log = change_log::Log::open(&path).unwrap();
    // Sent again by somebody who has no answer yet.
    assert_eq!(log.append(&[change(1)]).unwrap(), [1]);
    assert_eq!(log.syncs, 1, "syncs before the answer");
    assert_eq!(log.append(&[change(2)]).unwrap(), [2]);
    assert_eq!(log.syncs, 2, "syncs before a new change is confirmed");
}

#[cfg(target_os = "macos")]
#[test]
fn a_server_keeps_its_history_without_a_full_flush() {
    use crate::file_sync::with_full_sync_error;
    use io::ErrorKind::{StorageFull, Unsupported};

    let temp = Temp::new();
    let path = temp.0.join("record");
    let mut log = with_full_sync_error(Unsupported, || change_log::Log::open(&path)).unwrap();
    let batch = [change(1)];
    let failed = with_full_sync_error(StorageFull, || log.append(&batch));
    assert_eq!(failed.unwrap_err().kind(), StorageFull);
    assert_eq!(log.count(), 0);
    assert_eq!(
        with_full_sync_error(Unsupported, || log.append(&batch)).unwrap(),
        [1]
    );
    drop(log);

    let saved = fs::read(&path).unwrap();
    let tail = [0; 3];
    let mut damaged = saved.clone();
    damaged.extend(tail);
    fs::write(&path, damaged).unwrap();
    let reopened = with_full_sync_error(Unsupported, || change_log::Log::open(&path)).unwrap();
    assert_eq!(reopened.count(), 1);
    assert_eq!(fs::read(&path).unwrap(), saved);
    assert_eq!(fs::read(path.with_extension("damaged-1")).unwrap(), tail);
}

#[test]
fn repeated_greetings_and_shutdown_with_an_incomplete_hello() {
    let temp = Temp::new();
    let server = temp.server();
    for _ in 0..12 {
        let socket = raw(server.address());
        assert!(matches!(reply(&socket), Reply::People(_)));
    }
    let mut socket = TcpStream::connect(server.address()).unwrap();
    socket.write_all(b"M").unwrap();
    let ready = raw(server.address());
    let start = Instant::now();
    drop(server);
    assert!(start.elapsed() < Duration::from_secs(1));
    drop(ready);
}

#[test]
fn greeting_cut_twice_before_welcome_keeps_offline_changes() {
    let temp = Temp::new();
    let server = temp.server();
    let mut a = Guest::create(server.address(), 1);
    a.client.send(change(1)).unwrap();
    a.history(1);
    proxy(
        server.address(),
        vec![Cut::Welcome, Cut::Welcome, Cut::None],
        |addr| {
            let mut b = Guest::new(config(addr, 2));
            b.client.send(change(2)).unwrap();
            b.client.send(change(2)).unwrap();
            b.wait(|e| matches!(e, Event::Acknowledged { number: 2, .. }));
            b.history(2);
            assert_eq!(b.changes, [(1, change(1)), (2, change(2))]);
            assert_eq!(
                b.events
                    .iter()
                    .filter(|e| matches!(e, Event::Disconnected { .. }))
                    .count(),
                2
            );
        },
    );
}

#[test]
fn two_uploaders_can_restore_a_deleted_file_for_a_waiting_reader() {
    let temp = Temp::new();
    let server = temp.server();
    let mut a = Guest::create(server.address(), 1);
    let mut b = Guest::join(server.address(), 2);
    let mut c = Guest::join(server.address(), 3);
    let bytes = vec![51; CHUNK_SIZE * 3 + 47];
    let path = temp.0.join("take");
    fs::write(&path, &bytes).unwrap();
    let hash: Hash = Sha256::digest(&bytes).into();
    a.client.upload(hash, &path);
    a.wait(|e| e == &Event::Uploaded { hash });
    fs::remove_file(temp.folder().join(hex(&hash))).unwrap();
    c.client.download(hash, &temp.0);
    c.wait(|e| e == &Event::FileMissing { hash });
    a.client.upload(hash, &path);
    b.client.upload(hash, &path);
    for guest in [&mut a, &mut b] {
        guest.wait(|e| e == &Event::Uploaded { hash });
    }
    c.wait(|e| matches!(e, Event::FileReady { .. }));
    assert_eq!(fs::read(temp.0.join(hex(&hash))).unwrap(), bytes);
}

#[test]
fn shortened_history_leaves_a_partial_upload_alone() {
    let temp = Temp::new();
    let path = temp.0.join("changes");
    let mut log = change_log::Log::open(&path).unwrap();
    log.append(&[change(1)]).unwrap();
    let store = files::Store::new(temp.0.clone(), Arc::default());
    let audio = vec![7; CHUNK_SIZE + 1];
    let hash = Sha256::digest(&audio).into();
    let total = audio.len() as u64;
    let chunk = &audio[..CHUNK_SIZE];
    assert!(matches!(
        store.put(hash, total, 0, chunk.to_vec(), &OPEN).unwrap(),
        Reply::Resume(_, offset) if offset == CHUNK_SIZE as u64
    ));

    fs::write(&path, []).unwrap();
    let error = log.append(&[change(2)]).unwrap_err();
    assert_eq!(fs::metadata(path).unwrap().len(), 0);
    let part = temp.0.join(hex(&hash)).with_extension("part");
    assert_eq!(fs::read(part).unwrap(), chunk);
    assert_eq!(
        error.to_string(),
        "The server is missing part of the project history. Stop using the old invitation. \
         Compare everyone's edits and check for recordings that haven't arrived before sharing \
         a verified copy as a new project."
    );
}

#[test]
fn a_shortened_open_log_must_not_acknowledge_a_hole() {
    let temp = Temp::new();
    let path = temp.0.join("record");
    let mut log = change_log::Log::open(&path).unwrap();
    log.append(&[change(1)]).unwrap();
    fs::write(&path, []).unwrap();
    assert!(log.append(&[change(2)]).is_err());
    assert!(log.append(&[change(1)]).is_err());
    assert_eq!(fs::metadata(path).unwrap().len(), 0);
}

#[test]
fn offline_status_is_a_snapshot_in_the_next_greeting() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let (socket, _) = accept_hello(&listener);
    for n in 0..1000u32 {
        guest.client.set_status(n.to_le_bytes().to_vec()).unwrap();
    }
    drop(socket);
    guest.wait(|e| matches!(e, Event::Disconnected { .. }));
    let (_socket, hello) = accept_hello(&listener);
    assert_eq!(hello.person.status, 999u32.to_le_bytes());
}

#[test]
fn dropping_a_client_releases_a_blocked_writer() {
    timing::check(drop_blocked_writer);
}

fn drop_blocked_writer() -> bool {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let client = Client::join(config(listener.local_addr().unwrap(), 1));
    let (done, closed) = std::sync::mpsc::channel::<()>();
    client.set_waker(move || {
        let _ = &done;
    });
    let (socket, _) = accept_hello(&listener);
    let deadline = Instant::now() + LIMIT;
    wire::write(&socket, &Reply::Welcome).unwrap();
    assert!(matches!(
        wire::read::<Request>(&socket, 128, deadline).unwrap(),
        Request::Ping { .. }
    ));
    client.send(change_of(1, MAX_CHANGE)).unwrap();
    // Read the header and one byte so the writer is sending a large body.
    wire::read_exact(&socket, &mut [0; 5], deadline).unwrap();
    let start = Instant::now();
    drop(client);
    assert_eq!(
        closed.recv_timeout(LIMIT),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    );
    start.elapsed() < Duration::from_secs(1)
}

#[test]
fn malformed_messages_and_extreme_lengths_do_not_break_the_decoder() {
    assert!(files::chunk_len(0, files::MAX_FILE + 1).is_err());
    assert!(files::chunk_len(u64::MAX, 1).is_err());
    let mut seed = 0x724e2c12u32;
    let mut bytes = [0; 128];
    for i in 0..512 {
        for b in &mut bytes {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *b = (seed >> 24) as u8;
        }
        let bytes = &bytes[..i % bytes.len()];
        let _ = wire::decode::<Request>(bytes);
        let _ = wire::decode::<Reply>(bytes);
        let _ = wire::decode::<Hello>(bytes);
    }
    let mut bytes = wire::encode(&Request::Status(vec![])).unwrap();
    bytes.pop();
    bytes.extend(wire::encode(&usize::MAX).unwrap());
    assert!(wire::decode::<Request>(&bytes).is_err());
}

#[test]
fn cancelled_verification_leaves_the_partial_upload_for_restart() {
    let temp = Temp::new();
    let stop = Arc::new(AtomicBool::new(false));
    let store = files::Store::new(temp.0.clone(), stop.clone());
    let hash = Sha256::digest(b"audio").into();
    stop.store(true, Ordering::Release);
    let error = store.put(hash, 5, 0, b"audio".to_vec(), &OPEN).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert!(!store.exists(hash).unwrap());
    stop.store(false, Ordering::Release);
    assert!(matches!(
        store.offer(hash, 5, &OPEN).unwrap(),
        Reply::Resume(_, 5)
    ));
    assert!(matches!(
        store.put(hash, 5, 5, vec![], &OPEN).unwrap(),
        Reply::Uploaded(_)
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn an_upload_is_published_when_the_disk_needs_an_ordinary_flush() {
    use crate::file_sync::with_full_sync_error;
    use io::ErrorKind::{StorageFull, Unsupported};

    let temp = Temp::new();
    let store = files::Store::new(temp.0.clone(), Arc::new(AtomicBool::new(false)));
    let hash = Sha256::digest(b"audio").into();
    let failed = with_full_sync_error(StorageFull, || {
        store.put(hash, 5, 0, b"audio".to_vec(), &OPEN)
    });
    assert_eq!(failed.unwrap_err().kind(), StorageFull);
    assert!(!store.exists(hash).unwrap());
    let offered = store.offer(hash, 5, &OPEN).unwrap();
    assert!(matches!(offered, Reply::Resume(saved, 5) if saved == hash));
    let resumed = with_full_sync_error(Unsupported, || store.put(hash, 5, 5, Vec::new(), &OPEN));
    assert!(matches!(
        resumed.unwrap(),
        Reply::Uploaded(saved) if saved == hash
    ));
    assert_eq!(fs::read(temp.0.join(hex(&hash))).unwrap(), b"audio");
}

#[test]
fn a_truncated_server_file_during_resume_does_not_disconnect_the_project() {
    let temp = Temp::new();
    let server = temp.server();
    let socket = raw(server.address());
    assert!(matches!(reply(&socket), Reply::People(_)));
    let hash = [7; 32];
    let path = temp.folder().join(hex(&hash));
    fs::write(&path, vec![8; CHUNK_SIZE + 1]).unwrap();
    wire::write(&socket, &Request::Get { hash, offset: 0 }).unwrap();
    assert!(matches!(reply(&socket), Reply::Chunk { .. }));
    fs::write(&path, []).unwrap();
    wire::write(
        &socket,
        &Request::Get {
            hash,
            offset: CHUNK_SIZE as u64,
        },
    )
    .unwrap();
    assert!(matches!(reply(&socket), Reply::BadHash(_)));
    wire::write(&socket, &Request::Ping { t0: 42 }).unwrap();
    assert!(matches!(reply(&socket), Reply::Pong { t0: 42, .. }));
}

#[test]
fn an_upload_cannot_repeat_the_same_chunk_forever() {
    use crate::transfers::{Job, Transfers};
    let temp = Temp::new();
    let path = temp.0.join("data");
    fs::write(&path, b"data").unwrap();
    let hash = [4; 32];
    let mut t = Transfers::default();
    t.push(Job {
        hash,
        path,
        upload: true,
    });
    assert!(matches!(t.request(), Some(Ok(Request::Offer { .. }))));
    t.receive(Reply::Resume(hash, 0)).unwrap();
    assert!(matches!(t.request(), Some(Ok(Request::Put { .. }))));
    let event = t.receive(Reply::Resume(hash, 0)).unwrap();
    assert!(matches!(event, Some(Event::FileError { .. })));
    assert!(t.request().is_none());
}

#[test]
fn encrypted_invites_require_a_dns_name_and_plain_ones_stay_local() {
    let invite = Invite::new("relay.moss.test:8443".parse::<Address>().unwrap()).unwrap();
    let text = invite.to_string();
    assert!(text.starts_with("moss+tls://relay.moss.test:8443/"));
    assert_eq!(text.parse::<Invite>().unwrap(), invite);
    for bad in [
        "127.0.0.1:80",
        "[::1]:443",
        "bad name:8443",
        "name:0",
        "user@host:443",
        "-host:80",
        "host:65536",
        "host",
        "a..b:443",
    ] {
        assert!(
            text.replace("relay.moss.test:8443", bad)
                .parse::<Invite>()
                .is_err(),
            "{bad}"
        );
    }
    for address in [
        "relay.moss.test:8443",
        "192.0.2.1:8443",
        "[2001:db8::1]:8443",
    ] {
        assert_eq!(
            text.replace(
                "moss+tls://relay.moss.test:8443",
                &format!("moss://{address}")
            )
            .parse::<Invite>(),
            Err(UNENCRYPTED)
        );
    }
    assert!(Invite::new(SocketAddr::from(([192, 0, 2, 1], 8443))).is_err());
}

#[test]
fn tls_checks_name_trust_and_protocol_without_creating_a_project() {
    if !test_relay::available() {
        return;
    }
    let temp = Temp::new();
    let server = temp.server();
    let relay = test_relay::Relay::start(server.address(), false);
    check_server(&relay.address(), &relay.options()).unwrap();
    assert_eq!(fs::read_dir(temp.0.join("server")).unwrap().count(), 1);
    let mut wrong = relay.options();
    wrong.resolve.as_mut().unwrap().0 = "wrong.moss.test".into();
    let error = check_server(&"wrong.moss.test:8443".parse().unwrap(), &wrong).unwrap_err();
    assert!(
        error
            .to_string()
            .starts_with("The certificate of wrong.moss.test is not valid for that name.")
    );
    assert!(error.to_string().contains("local network"));
    assert!(connection::certificate_error(&error));
    let mut untrusted = relay.options();
    untrusted.extra_root_pem = None;
    let error = check_server(&relay.address(), &untrusted).unwrap_err();
    assert!(error.to_string().contains("could not verify"), "{error}");
    for start in [Client::create, Client::join] {
        let mut guest = Guest::with(start(ClientConfig {
            address: relay.address(),
            tls: untrusted.clone(),
            ..config(server.address(), 1)
        }));
        let first = guest.wait(|_| true);
        assert!(matches!(first, Event::Refused { reason } if reason.contains("local network")));
    }
}

#[test]
fn project_creation_needs_the_server_key_and_joining_does_not() {
    let temp = Temp::new();
    let key = parse_key(&format!("  {}\n", "ab".repeat(32))).unwrap();
    for bad in ["123", &"zz".repeat(32), &"a".repeat(65)] {
        assert!(parse_key(bad).is_err());
    }
    let server = Server::start_with_key(temp.0.join("server"), 0, Some(key)).unwrap();
    let addr = server.address();
    let mut wrong = key;
    wrong[31] ^= 1;
    for key in [None, Some(wrong)] {
        let mut guest = Guest::with(Client::create(ClientConfig {
            key,
            ..config(addr, 1)
        }));
        let refusal = guest.wait(|e| matches!(e, Event::Refused { .. }));
        assert_eq!(refusal, Event::Refused { reason: "This server needs its server key to share a new project. Enter it in Settings → Sharing.".into() });
        assert!(!temp.folder().exists());
    }
    let mut anna = Guest::with(Client::create(ClientConfig {
        key: Some(key),
        ..config(addr, 1)
    }));
    anna.client.send(change(1)).unwrap();
    anna.history(1);
    Guest::join(addr, 2).history(1);
    drop(anna);
    drop(server);
    let server = Server::start_with_key(temp.0.join("server"), 0, Some(wrong)).unwrap();
    Guest::join(server.address(), 2).history(1);
}

#[test]
fn adding_a_key_keeps_a_preexisting_folder_readable() {
    let temp = Temp::new();
    let folder = temp.folder();
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("key"), Sha256::digest([2; 32])).unwrap();
    write_record(&folder.join("changes"), &change(7));
    let server = Server::start_with_key(temp.0.join("server"), 0, Some(SERVER_KEY)).unwrap();
    assert!(sessions(&server).is_empty());
    let mut guest = Guest::join(server.address(), 4);
    guest.history(1);
    assert_eq!(guest.changes, [(1, change(7))]);
    assert_eq!(guest.listed(), None);
    guest.client.set_listed(Some("Old song".into())).unwrap();
    assert_eq!(guest.listed().as_deref(), Some("Old song"));
    assert_eq!(sessions(&server)[0].project, [1; 16]);
}

#[test]
fn both_transfer_directions_fill_and_bound_the_window() {
    use crate::transfers::{Job, Transfers};
    let temp = Temp::new();
    let path = temp.0.join("audio");
    let total = 12 * CHUNK_SIZE as u64;
    fs::write(&path, vec![0; total as usize]).unwrap();
    for upload in [true, false] {
        let mut t = Transfers::default();
        let hash = [5; 32];
        t.push(Job {
            hash,
            upload,
            path: if upload { path.clone() } else { temp.0.clone() },
        });
        t.request().unwrap().unwrap();
        assert!(t.request().is_none());
        let reply = if upload {
            Reply::Resume(hash, 0)
        } else {
            Reply::Chunk {
                hash,
                total,
                offset: 0,
                bytes: vec![0; CHUNK_SIZE],
            }
        };
        t.receive(reply).unwrap();
        if !upload {
            assert!(matches!(disk_event(&mut t), Event::FileProgress { .. }));
        }
        for i in 0..8 {
            let offset = match t.request().unwrap().unwrap() {
                Request::Get { offset, .. } | Request::Put { offset, .. } => offset,
                _ => panic!("expected a chunk"),
            };
            assert_eq!(offset, (i + u64::from(!upload)) * CHUNK_SIZE as u64);
        }
        assert!(t.request().is_none());
    }
}

#[test]
fn the_client_explains_a_version_one_refusal() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let socket = accept(&listener);
    let mut preface = [0; 6];
    wire::read_exact(&socket, &mut preface, Instant::now() + LIMIT).unwrap();
    assert_eq!(&preface, b"MOSS\0\x02");
    wire::write(
        &socket,
        &Reply::Refused(
            "Incompatible Moss protocol version. Update Moss on both computers.".into(),
        ),
    )
    .unwrap();
    drop(socket);
    let refusal = guest.wait(|e| matches!(e, Event::Refused { .. } | Event::Disconnected { .. }));
    assert_eq!(
        refusal,
        Event::Refused {
            reason: "The server runs a different version of Moss. Update Moss on both sides."
                .into()
        }
    );
}

#[test]
fn losing_the_welcome_does_not_repeat_creation() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _client = Client::create(ClientConfig {
        key: Some([1; 32]),
        ..config(listener.local_addr().unwrap(), 1)
    });
    let (first, hello) = accept_hello(&listener);
    assert!(hello.create && hello.key.is_some());
    drop(first);
    let (_second, hello) = accept_hello(&listener);
    assert!(!hello.create && hello.key.is_none());
}

#[test]
fn a_tls_client_reconnects_without_the_creation_key() {
    if !test_relay::available() {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let relay = test_relay::Relay::start(addr, false);
    let mut guest = Guest::with(Client::create(ClientConfig {
        address: relay.address(),
        tls: relay.options(),
        key: Some([1; 32]),
        ..config(addr, 1)
    }));
    refuse_http(&listener);
    let (first, hello) = accept_hello(&listener);
    assert!(hello.create && hello.key.is_some());
    wire::write(&first, &Reply::Welcome).unwrap();
    guest.wait(|e| matches!(e, Event::Connected));
    drop(first);
    refuse_http(&listener);
    let (second, hello) = accept_hello(&listener);
    assert!(!hello.create && hello.key.is_none());
    wire::write(&second, &Reply::Welcome).unwrap();
    guest.wait(|e| matches!(e, Event::Connected));
}

pub(crate) fn closed(mut socket: &TcpStream, timeout: Duration) {
    socket.set_read_timeout(Some(timeout)).unwrap();
    match socket.read(&mut [0]) {
        Ok(0) => (),
        Err(e) if e.kind() == io::ErrorKind::ConnectionReset => (),
        result => panic!("expected closed socket, got {result:?}"),
    }
}

#[test]
fn oldest_incomplete_hello_yields_to_a_real_client() {
    let temp = Temp::new();
    let server = temp.server();
    let addr = server.address();
    let mut first = Guest::create(addr, 1);
    let mut pending = vec![];
    for i in 0..80 {
        let mut socket = TcpStream::connect(addr).unwrap();
        let _ = socket.write_all(&b"MOSS\0\x02\0\0\0\x40\x01"[..i % 12]);
        pending.push(socket);
    }
    let mut second = Guest::join(addr, 2);
    closed(&pending[0], Duration::from_secs(1));
    first.client.send(change(1)).unwrap();
    second.history(1);
    first.history(1);
    assert!(
        !first
            .events
            .iter()
            .any(|e| matches!(e, Event::Disconnected { .. }))
    );
}

#[test]
fn hello_has_one_short_deadline_and_a_small_size_limit() {
    let temp = Temp::new();
    let server = temp.server();
    let mut slow = TcpStream::connect(server.address()).unwrap();
    slow.write_all(b"M").unwrap();
    let mut large = TcpStream::connect(server.address()).unwrap();
    large.write_all(wire::PREFACE).unwrap();
    assert!(matches!(reply(&large), Reply::Ready));
    large.write_all(&8192u32.to_be_bytes()).unwrap();
    closed(&large, Duration::from_secs(1));
    thread::sleep(Duration::from_millis(1500));
    slow.write_all(b"OSS\0\x02\0\0\0\x40\x01").unwrap();
    assert!(matches!(reply(&slow), Reply::Ready));
    closed(&slow, Duration::from_millis(2400));
    assert!(!temp.folder().exists());
}

#[test]
fn a_maximum_change_crosses_the_slow_tls_relay_once_in_both_directions() {
    if !test_relay::available() {
        return;
    }
    let temp = Temp::new();
    let server = temp.server();
    let relay = test_relay::Relay::start(server.address(), true);
    let mut guest = Guest::with(Client::create(ClientConfig {
        address: relay.address(),
        tls: relay.options(),
        ..config(server.address(), 1)
    }));
    guest.wait(|e| matches!(e, Event::Connected));
    let big = change_of(1, MAX_CHANGE);
    guest.client.send(big.clone()).unwrap();
    guest.client.send(change(2)).unwrap();
    let until = Instant::now() + Duration::from_secs(48);
    loop {
        guest.collect();
        assert!(
            !guest
                .events
                .iter()
                .any(|e| matches!(e, Event::Disconnected { .. })),
            "{:?}",
            guest.events
        );
        if guest
            .events
            .iter()
            .any(|e| matches!(e, Event::Acknowledged { number: 2, .. }))
        {
            break;
        }
        assert!(
            Instant::now() < until,
            "stuck after {} changes",
            guest.changes.len()
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(guest.changes, [(1, big), (2, change(2))]);
}

#[test]
fn wrong_and_missing_projects_have_the_same_refusal() {
    let temp = Temp::new();
    let key = [4; 32];
    let server = Server::start_with_key(temp.0.join("server"), 0, Some(key)).unwrap();
    let addr = server.address();
    let mut owner = Guest::with(Client::create(ClientConfig {
        key: Some(key),
        ..config(addr, 1)
    }));
    owner.wait(|e| matches!(e, Event::Connected));
    for start in [Client::join, Client::create] {
        let refusal = |project, key| {
            let mut guest = Guest::with(start(ClientConfig {
                project,
                secret: [8; 32],
                key,
                ..config(addr, 2)
            }));
            guest.wait(|e| matches!(e, Event::Refused { .. }))
        };
        for key in [None, Some([9; 32])] {
            assert_eq!(refusal([1; 16], key), refusal([3; 16], key));
        }
    }
}

#[test]
fn checking_an_upload_twice_skips_verified_bytes_only() {
    let temp = Temp::new();
    let stop = Arc::new(AtomicBool::new(false));
    let store = files::Store::new(temp.0.clone(), stop.clone());
    let hash: Hash = Sha256::digest(b"one").into();
    let path = temp.0.join(hex(&hash));
    fs::write(&path, b"one").unwrap();
    assert!(matches!(
        store.offer(hash, 3, &OPEN).unwrap(),
        Reply::Uploaded(_)
    ));
    // Any attempt to read the body now fails.
    stop.store(true, Ordering::Release);
    assert!(matches!(
        store.offer(hash, 3, &OPEN).unwrap(),
        Reply::Uploaded(_)
    ));
    stop.store(false, Ordering::Release);
    fs::write(&path, b"not one").unwrap();
    assert!(matches!(
        store.offer(hash, 3, &OPEN).unwrap(),
        Reply::Resume(_, 0)
    ));
}

#[test]
fn reader_eof_interrupts_a_blocked_writer() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let (socket, _) = accept_hello(&listener);
    wire::write(&socket, &Reply::Welcome).unwrap();
    let deadline = Instant::now() + LIMIT;
    let _: Request = wire::read(&socket, 128, deadline).unwrap();
    for n in 0..3 {
        guest.client.send(change_of(n, MAX_CHANGE)).unwrap();
    }
    wire::read_exact(&socket, &mut [0; 5], deadline).unwrap();
    socket.shutdown(Shutdown::Write).unwrap();
    guest.wait(|e| matches!(e, Event::Disconnected { .. }));
    let (_next, _) = accept_hello(&listener);
}

#[test]
fn startup_reclaims_only_abandoned_parts() {
    let temp = Temp::new();
    fs::create_dir_all(temp.folder()).unwrap();
    let old = temp.folder().join(hex(&[1; 32])).with_extension("part");
    let young = temp.folder().join(hex(&[2; 32])).with_extension("part");
    let published = temp.folder().join(hex(&[3; 32]));
    for path in [&old, &young, &published] {
        let file = fs::File::create(path).unwrap();
        if path != &young {
            file.set_modified(std::time::SystemTime::now() - Duration::from_secs(25 * 3600))
                .unwrap();
        }
    }
    drop(temp.server());
    assert!(old.exists(), "local shares must keep resumable uploads");
    let _server = Server::start_with_key(temp.0.join("server"), 0, None).unwrap();
    assert!(!old.exists());
    assert!(young.exists() && published.exists());
}

#[test]
fn folder_limit_and_free_reserve_refuse_both_kinds_of_growth() {
    for (max, reserve) in [(128, 0), (u64::MAX, u64::MAX)] {
        let temp = Temp::new();
        let root = temp.0.join("server");
        drop(Guest::create(temp.server().address(), 1));
        let server = Server::start_with_limits(&root, 0, None, max, reserve).unwrap();
        let mut guest = Guest::join(server.address(), 1);
        let reason = "The sharing server is full. Ask its owner to make room.";
        let src = temp.0.join("audio");
        let hash = Sha256::digest([1; 128]).into();
        fs::write(&src, [1; 128]).unwrap();
        guest.client.upload(hash, src);
        let result = guest.wait(|e| {
            matches!(
                e,
                Event::FileError { .. } | Event::Uploaded { .. } | Event::ChangesPaused { .. }
            )
        });
        assert_eq!(
            result,
            Event::FileError {
                hash,
                uploading: true,
                reason: reason.into()
            }
        );
        guest.client.send(change(1)).unwrap();
        let result =
            guest.wait(|e| matches!(e, Event::ChangesPaused { .. } | Event::Acknowledged { .. }));
        assert_eq!(
            result,
            Event::ChangesPaused {
                reason: reason.into()
            }
        );
        assert_eq!(
            fs::metadata(temp.folder().join("changes")).unwrap().len(),
            0
        );
        // They read it themselves, and Moss tries again and again.
        assert_eq!(server.reasons_in_log(), [""; 0]);
    }
}

#[test]
fn joining_with_a_fresh_invitation_does_not_send_the_server_key() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let invite = Invite::new(addr).unwrap();
    let _client = Client::join(ClientConfig {
        project: invite.project,
        secret: invite.secret,
        key: Some([1; 32]),
        ..config(addr, 1)
    });
    let (_socket, hello) = accept_hello(&listener);
    assert!(!hello.create && hello.key.is_none());
}

#[test]
fn joining_never_creates_even_without_a_key() {
    let temp = Temp::new();
    let server = temp.server();
    let config = config(server.address(), 1);
    let mut guest = Guest::with(Client::join(config.clone()));
    guest.wait(|e| matches!(e, Event::Refused { .. }));
    assert!(!temp.folder().exists());
    let mut owner = Guest::with(Client::create(config));
    owner.wait(|e| matches!(e, Event::Connected));
}

#[test]
fn a_full_connection_slot_retries_with_growing_pauses() {
    let temp = Temp::new();
    let server = Server::start_configured(&temp.0, 0, None, 5000, 0, 4000, 1).unwrap();
    let owner = Guest::create(server.address(), 1);
    let start = Instant::now();
    let mut guest = Guest::new(config(server.address(), 2));
    for minimum in [0, 190] {
        let event = guest.wait(|e| matches!(e, Event::Disconnected { .. } | Event::Refused { .. }));
        assert!(
            matches!(event, Event::Disconnected { reason } if reason.contains("too many open connections"))
        );
        assert!(start.elapsed() >= Duration::from_millis(minimum));
    }
    drop(owner);
    guest.wait(|e| matches!(e, Event::Connected));
    assert!(start.elapsed() >= Duration::from_millis(580));
}

#[test]
fn dns_changes_and_short_connections_back_off() {
    if !test_relay::available() {
        return;
    }
    let first = TcpListener::bind("127.0.0.1:0").unwrap();
    let second = TcpListener::bind("127.0.0.1:0").unwrap();
    let a = test_relay::Relay::start(first.local_addr().unwrap(), false);
    let b = test_relay::Relay::start(second.local_addr().unwrap(), false);
    let mut tls = a.options();
    let addresses = [
        tls.resolve.take().unwrap().1,
        b.options().resolve.unwrap().1,
    ];
    let calls = AtomicUsize::new(0);
    let resolver = connection::Resolver::with_lookup(move || {
        vec![addresses[calls.fetch_add(1, Ordering::SeqCst).min(1)]]
    });
    let mut guest = Guest::with(Client::start(
        ClientConfig {
            address: a.address(),
            tls,
            ..config(addresses[0], 1)
        },
        None,
        resolver,
    ));
    let mut start = Instant::now();
    for (listener, minimum) in [(&first, 0), (&second, 190), (&second, 390)] {
        refuse_http(listener);
        let (socket, _) = accept_hello(listener);
        assert!(start.elapsed() >= Duration::from_millis(minimum));
        wire::write(&socket, &Reply::Welcome).unwrap();
        guest.wait(|e| matches!(e, Event::Connected));
        start = Instant::now();
        drop(socket);
    }
}

#[test]
fn fragmented_tls_and_close_notify_interrupt_a_blocked_upload() {
    if !test_relay::available() {
        return;
    }
    use rustls::{ServerConnection, StreamOwned};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let mut guest = Guest::new(ClientConfig {
        address: "relay.moss.test:443".parse().unwrap(),
        tls: TlsOptions {
            resolve: Some(("relay.moss.test".into(), addr)),
            extra_root_pem: Some(test_relay::certificate().to_vec()),
        },
        ..config(addr, 1)
    });
    {
        let socket = accept(&listener);
        socket.set_read_timeout(Some(LIMIT)).unwrap();
        let mut tls = StreamOwned::new(
            ServerConnection::new(test_relay::server_config()).unwrap(),
            socket,
        );
        let mut prefix = [0; 4];
        tls.read_exact(&mut prefix).unwrap();
        assert_eq!(&prefix, b"GET ");
    }
    let socket = accept(&listener);
    socket.set_read_timeout(Some(LIMIT)).unwrap();
    socket.set_write_timeout(Some(LIMIT)).unwrap();
    socket.set_nodelay(true).unwrap();
    let mut tls = StreamOwned::new(
        ServerConnection::new(test_relay::server_config()).unwrap(),
        socket,
    );
    let mut preface = [0; 6];
    tls.read_exact(&mut preface).unwrap();
    assert_eq!(&preface, wire::PREFACE);
    wire::write(&mut tls, &Reply::Ready).unwrap();
    fn frame(stream: &mut impl Read) -> Vec<u8> {
        let mut len = [0; 4];
        stream.read_exact(&mut len).unwrap();
        let mut body = vec![0; u32::from_be_bytes(len) as usize];
        stream.read_exact(&mut body).unwrap();
        body
    }
    let _: Hello = wire::decode(&frame(&mut tls)).unwrap();
    let mut bytes = vec![];
    wire::write(&mut bytes, &Reply::Welcome).unwrap();
    wire::write(&mut bytes, &Reply::Change(1, change(9))).unwrap();
    tls.conn.writer().write_all(&bytes).unwrap();
    let mut encrypted = vec![];
    while tls.conn.wants_write() {
        tls.conn.write_tls(&mut encrypted).unwrap();
    }
    for part in encrypted.chunks(3) {
        tls.sock.write_all(part).unwrap();
        thread::sleep(Duration::from_millis(1));
    }
    guest.history(1);
    assert_eq!(guest.changes[0], (1, change(9)));
    assert!(matches!(
        wire::decode::<Request>(&frame(&mut tls)).unwrap(),
        Request::Ping { .. }
    ));
    guest.client.send(change_of(1, MAX_CHANGE)).unwrap();
    tls.read_exact(&mut [0; 5]).unwrap();
    tls.conn.send_close_notify();
    while tls.conn.wants_write() {
        tls.conn.write_tls(&mut tls.sock).unwrap();
    }
    // Keep TCP open, without consuming the rest of the large request.
    guest.wait(|e| matches!(e, Event::Disconnected { .. }));
}

#[test]
fn local_disk_failure_drains_the_window_before_the_next_job() {
    use crate::transfers::{Job, Transfers};
    let temp = Temp::new();
    let src = temp.0.join("audio");
    let total = (9 * CHUNK_SIZE) as u64;
    fs::write(&src, vec![1; total as usize]).unwrap();
    let hash = [1; 32];
    let mut jobs = Transfers::default();
    for h in [hash, [2; 32]] {
        jobs.push(Job {
            hash: h,
            path: src.clone(),
            upload: true,
        });
    }
    jobs.request().unwrap().unwrap();
    jobs.receive(Reply::Resume(hash, 0)).unwrap();
    for _ in 0..7 {
        jobs.request().unwrap().unwrap();
    }
    fs::remove_file(&src).unwrap();
    assert!(matches!(jobs.request(), Some(Err(Event::FileError { .. }))));
    fs::write(&src, b"next").unwrap();
    for n in 1..=7 {
        assert!(jobs.request().is_none());
        assert_eq!(
            jobs.receive(Reply::Resume(hash, n * CHUNK_SIZE as u64))
                .unwrap(),
            None
        );
    }
    assert!(matches!(jobs.request(),Some(Ok(Request::Offer{hash:h,total:4})) if h==[2;32]));
}

/// A limit up to which files can use so many bytes.
fn with_room_for_edits(files: u64) -> u64 {
    files * 20 / 19 + 1
}

#[test]
fn two_projects_cannot_spend_the_same_remaining_space() {
    let temp = Temp::new();
    let root = temp.0.join("server");
    let amount = CHUNK_SIZE * 2;
    let max = with_room_for_edits(64 + amount as u64);
    let server = Server::start_with_limits(&root, 0, None, max, 0).unwrap();
    let addr = server.address();
    let a = raw(addr);
    assert!(matches!(reply(&a), Reply::People(_)));
    let mut b = Guest::with(Client::create(ClientConfig {
        project: [7; 16],
        ..config(addr, 2)
    }));
    b.wait(|e| matches!(e, Event::Connected));
    let data = vec![2; amount];
    let hash = Sha256::digest(&data).into();
    wire::write(
        &a,
        &Request::Offer {
            hash,
            total: amount as u64,
        },
    )
    .unwrap();
    assert!(matches!(reply(&a), Reply::Resume(_, 0)));
    let path = temp.0.join("take");
    fs::write(&path, &data).unwrap();
    b.client.upload(hash, &path);
    b.wait(|e| matches!(e, Event::Uploaded { .. }));
    // The other project consumed the space after the offer. Both
    // pipelined chunks must get an answer and neither may grow a part.
    for offset in [0, CHUNK_SIZE as u64] {
        wire::write(
            &a,
            &Request::Put {
                hash,
                total: amount as u64,
                offset,
                bytes: vec![2; CHUNK_SIZE],
            },
        )
        .unwrap();
    }
    for _ in 0..2 {
        assert!(matches!(reply(&a),Reply::UploadFull(h) if h==hash));
    }
    assert!(
        !temp
            .folder()
            .join(hex(&hash))
            .with_extension("part")
            .exists()
    );
    wire::write(&a, &Request::Ping { t0: 9 }).unwrap();
    assert!(matches!(reply(&a), Reply::Pong { t0: 9, .. }));
    // A verified file already present consumes no additional space.
    b.client.upload(hash, path);
    b.wait(|e| matches!(e, Event::Uploaded { .. }));
}

#[test]
fn an_unread_body_times_out_after_ten_seconds_without_progress() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _peer = accept(&listener);
    socket.set_write_timeout(Some(wire::WRITE_WAIT)).unwrap();
    let closed = AtomicBool::new(false);
    let mut output = wire::Output(&socket, &closed);
    // The kernel can keep accepting data for a while after the peer
    // stops reading. Only the gap after the final positive send counts.
    let mut last = Instant::now();
    let body = [0; 64 * 1024];
    for _ in 0..1024 {
        match wire::TimedWrite::write_until(
            &mut output,
            &body,
            Instant::now() + LIMIT + wire::SILENCE,
        ) {
            Ok(0) => panic!("zero write"),
            Ok(_) => last = Instant::now(),
            Err(error) => {
                let idle = last.elapsed();
                assert_eq!(error.kind(), io::ErrorKind::TimedOut);
                assert!(
                    (wire::SILENCE..wire::SILENCE + LIMIT).contains(&idle),
                    "{idle:?}"
                );
                return;
            }
        }
    }
    panic!("the peer never stopped accepting data");
}

#[cfg(unix)]
#[test]
fn unlimited_server_skips_unrelated_folders() {
    use std::os::unix::fs::PermissionsExt;
    let temp = Temp::new();
    let path = temp.0.join("server/unrelated");
    fs::create_dir_all(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    let server = Server::start(temp.0.join("server"), 0);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    drop(Guest::create(server.unwrap().address(), 1));
}

#[test]
fn project_space_includes_stored_changes_and_partials_but_is_independent() {
    let temp = Temp::new();
    let root = temp.0.join("server");
    {
        let server = temp.server();
        let mut a = Guest::create(server.address(), 1);
        a.client.send(change(1)).unwrap();
        a.history(1);
    }
    let part = temp.folder().join(hex(&[8; 32])).with_extension("part");
    fs::write(&part, [7; 128]).unwrap();
    let history = fs::metadata(temp.folder().join("changes")).unwrap().len();
    let server =
        Server::start_with_project_limit(&root, 0, None, 5000, 0, history + 128 + 32).unwrap();
    let mut a = Guest::join(server.address(), 1);
    a.history(1);
    let reason =
        "This project has reached its space on the sharing server. Ask the server's owner.";
    let audio = temp.0.join("audio");
    fs::write(&audio, b"x").unwrap();
    let hash = Sha256::digest(b"x").into();
    a.client.upload(hash, &audio);
    assert_eq!(
        a.wait(|e| matches!(e, Event::FileError { .. } | Event::Uploaded { .. })),
        Event::FileError {
            hash,
            uploading: true,
            reason: reason.into()
        }
    );
    a.client.send(change(2)).unwrap();
    assert_eq!(
        a.wait(|e| matches!(e, Event::ChangesPaused { .. } | Event::Acknowledged { .. })),
        Event::ChangesPaused {
            reason: reason.into()
        }
    );
    let mut b = Guest::with(Client::create(ClientConfig {
        project: [3; 16],
        ..config(server.address(), 2)
    }));
    b.client.send(change(1)).unwrap();
    b.history(1);
    b.client.upload(hash, &audio);
    b.wait(|e| matches!(e, Event::Uploaded { .. }));
}

#[test]
fn project_counts_survive_recount_and_allow_retries() {
    let temp = Temp::new();
    let folder = temp.folder();
    fs::create_dir_all(&folder).unwrap();
    let mut space = storage_limits::StorageLimits::open(folder.parent().unwrap(), 5000, 0, 4000)
        .unwrap()
        .project([1; 16]);
    space.max_changes = 2;
    space.max_files = 1;
    let path = folder.join("changes");
    let mut log = change_log::Log::open_in(&path, space.clone()).unwrap();
    log.append(&[change(1)]).unwrap();
    assert!(log.append(&[change(2), change(3)]).is_err());
    assert_eq!(log.count(), 1);
    assert_eq!(log.append(&[change(2), change(2)]).unwrap(), [2, 2]);
    drop(log);
    let mut log = change_log::Log::open_in(&path, space.clone()).unwrap();
    assert_eq!(log.append(&[change(2)]).unwrap(), [2]);
    assert_eq!(
        log.append(&[change(3)]).unwrap_err().to_string(),
        "This project has reached its change limit on the sharing server. Ask the server’s owner to raise it."
    );
    let store = files::Store::open(folder, Arc::default(), space.clone());
    let hash = Sha256::digest(b"x").into();
    let other = Sha256::digest(b"").into();
    store.offer(other, 0, &OPEN).unwrap();
    store.put(hash, 1, 0, b"x".to_vec(), &OPEN).unwrap();
    assert_eq!(
        store
            .put(other, 0, 0, vec![], &OPEN)
            .unwrap_err()
            .to_string(),
        storage_limits::PROJECT_FULL
    );
    space.refresh().unwrap();
    assert!(matches!(
        store.offer(hash, 1, &OPEN).unwrap(),
        Reply::Uploaded(_)
    ));
    assert!(store.offer(other, 0, &OPEN).is_err());
}

#[test]
fn cleanup_returns_both_the_file_slot_and_the_bytes() {
    let temp = Temp::new();
    fs::create_dir_all(temp.folder()).unwrap();
    let mut space = storage_limits::StorageLimits::open(
        &temp.0.join("server"),
        1_000_000,
        0,
        CHUNK_SIZE as u64,
    )
    .unwrap()
    .project([1; 16]);
    space.max_files = 1;
    let store = files::Store::open(temp.folder(), Arc::default(), space.clone());
    let old = [2; 32];
    let other = Sha256::digest(b"x").into();
    let path = temp.folder().join(hex(&old)).with_extension("part");
    fs::write(&path, vec![1; CHUNK_SIZE]).unwrap();
    space.refresh().unwrap();
    assert!(store.offer(other, 1, &OPEN).is_err());
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(25 * 3600))
        .unwrap();
    space.refresh().unwrap();
    assert!(matches!(
        store.put(other, 1, 0, vec![b'x'], &OPEN).unwrap(),
        Reply::Uploaded(_)
    ));
}

#[test]
fn many_files_are_checked_only_once() {
    let temp = Temp::new();
    let stop = Arc::new(AtomicBool::new(false));
    let store = files::Store::new(temp.0.clone(), stop.clone());
    let hash = |n: u16| Hash::from(Sha256::digest(n.to_be_bytes()));
    for n in 0u16..=256 {
        fs::write(temp.0.join(hex(&hash(n))), n.to_be_bytes()).unwrap();
        store.offer(hash(n), 2, &OPEN).unwrap();
    }
    // From here on, whoever reads a file completely gets an error.
    stop.store(true, Ordering::Release);
    let again = (0u16..=256).filter(|n| store.offer(hash(*n), 2, &OPEN).is_err());
    assert_eq!(again.collect::<Vec<_>>(), [0u16; 0], "read once more");
}

#[test]
fn repeated_id_cannot_retry_a_refused_batch_before_its_turn() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    for n in [1, 2, 1, 3] {
        guest.client.send(change(n)).unwrap();
    }
    let (socket, _) = accept_hello(&listener);
    wire::write(&socket, &Reply::Welcome).unwrap();
    let until = Instant::now() + LIMIT;
    let next = || loop {
        match wire::read(&socket, 8192, until).unwrap() {
            Request::Ping { .. } => continue,
            Request::Send(c) => break c,
            _ => panic!("expected change"),
        }
    };
    assert_eq!(next(), change(1));
    assert_eq!(next(), change(2));
    // The server refuses A+B. Only C may already be behind that batch.
    assert_eq!(next(), change(3));
    wire::write(
        &socket,
        &Reply::Refused(storage_limits::PROJECT_FULL.into()),
    )
    .unwrap();
    guest.wait(|e| matches!(e, Event::ChangesPaused { .. }));
    for n in 1..=3 {
        assert_eq!(next(), change(n));
        wire::write(&socket, &Reply::Ack(change(n).id, n.into())).unwrap();
        wire::write(&socket, &Reply::Change(n.into(), change(n))).unwrap();
    }
    guest.wait(|e| matches!(e, Event::Acknowledged { number: 3, .. }));
    assert_eq!(
        guest.changes,
        [(1, change(1)), (2, change(2)), (3, change(3))]
    );
}

#[test]
fn invite_check_retries_only_capacity_with_growing_pauses() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let invite = Invite::new(listener.local_addr().unwrap()).unwrap();
    let check = thread::spawn(move || invite.check(&TlsOptions::default()));
    let mut start = Instant::now();
    for ms in [0, 190, 390] {
        let (socket, hello) = accept_hello(&listener);
        assert_eq!(hello.seen, wire::CHECK_INVITE);
        assert!(start.elapsed() >= Duration::from_millis(ms));
        start = Instant::now();
        let reply = if ms == 390 {
            Reply::Checked
        } else {
            Reply::Refused(wire::TOO_MANY_CONNECTIONS.into())
        };
        wire::write(&socket, &reply).unwrap();
    }
    check.join().unwrap().unwrap();
}

#[test]
fn tls_interruption_after_welcome_retries_without_losing_edits() {
    if !test_relay::available() {
        return;
    }
    let temp = Temp::new();
    let server = temp.server();
    let relay = test_relay::Relay::start(server.address(), false);
    let portal = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut tls = relay.options();
    let good = tls.resolve.take().unwrap().1;
    let bad = portal.local_addr().unwrap();
    let calls = AtomicUsize::new(0);
    let resolver = connection::Resolver::with_lookup(move || {
        vec![match calls.fetch_add(1, Ordering::SeqCst) {
            1 | 2 => bad,
            _ => good,
        }]
    });
    let mut guest = Guest::with(Client::start(
        ClientConfig {
            address: relay.address(),
            tls,
            ..config(good, 1)
        },
        Some(Instant::now() + LIMIT),
        resolver,
    ));
    guest.wait(|e| matches!(e, Event::Connected));
    let addr = server.address();
    drop(server);
    guest.wait(|e| matches!(e, Event::Disconnected { .. }));
    guest.client.send(change(1)).unwrap();
    let _server = Server::start(temp.0.join("server"), addr).unwrap();
    portal.set_nonblocking(true).unwrap();
    let accept = || {
        let until = Instant::now() + LIMIT;
        loop {
            if let Ok((socket, _)) = portal.accept() {
                socket.set_nonblocking(false).unwrap();
                socket.set_read_timeout(Some(LIMIT)).unwrap();
                return socket;
            }
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(2));
        }
    };
    let failure = |guest: &mut Guest| {
        let event = guest.wait(|e| matches!(e, Event::Disconnected { .. } | Event::Refused { .. }));
        let Event::Disconnected { reason } = event else {
            panic!("{event:?}")
        };
        assert!(reason.contains("local network"), "{reason}");
        reason
    };
    let mut socket = accept();
    socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
    assert!(failure(&mut guest).contains("TLS"));
    let start = Instant::now();
    let mut socket = accept();
    assert!(start.elapsed() >= Duration::from_millis(370));
    let mut tls = rustls::ServerConnection::new(test_relay::invalid_certificate()).unwrap();
    assert!(tls.complete_io(&mut socket).is_err());
    assert!(failure(&mut guest).contains("certificate"));
    let start = Instant::now();
    guest.wait(|e| matches!(e, Event::Acknowledged { number: 1, .. }));
    assert!(start.elapsed() >= Duration::from_millis(1900));
    assert_eq!(guest.changes, [(1, change(1))]);
}

#[test]
fn an_ack_opens_the_window_before_replay_catches_up() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    for n in 1..=65 {
        guest.client.send(change(n)).unwrap();
    }
    let (socket, _) = accept_hello(&listener);
    wire::write(&socket, &Reply::Welcome).unwrap();
    let until = Instant::now() + LIMIT;
    let next = || wire::read::<Request>(&socket, 8192, until).unwrap();
    assert!(matches!(next(), Request::Ping { .. }));
    for n in 1..=64 {
        assert!(
            matches!(next(), Request::Send(c) if c == change(n)),
            "stalled at {n}"
        );
    }
    assert!(matches!(next(), Request::Ping { .. }));
    wire::write(&socket, &Reply::Ack(change(1).id, 1)).unwrap();
    assert!(matches!(next(), Request::Send(c) if c == change(65)));
    guest.collect();
    assert!(
        !guest
            .events
            .iter()
            .any(|e| matches!(e, Event::Acknowledged { .. }))
    );
}

#[test]
fn a_download_cannot_move_the_clock_even_when_the_last_chunk_precedes_the_pong() {
    timing::check(clock_during_download);
}

fn clock_during_download() -> bool {
    let temp = Temp::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let (socket, _) = accept_hello(&listener);
    wire::write(&socket, &Reply::Welcome).unwrap();
    let until = Instant::now() + LIMIT;
    let next = || wire::read::<Request>(&socket, 8192, until).unwrap();
    let Request::Ping { t0 } = next() else {
        panic!()
    };
    let asked = wire::now();
    thread::sleep(Duration::from_millis(80));
    wire::write(
        &socket,
        &Reply::Pong {
            t0,
            // Half way, so that both clocks agree however long the sleep was.
            time: asked + (wire::now() - asked) / 2,
        },
    )
    .unwrap();
    guest.until(|g| g.client.rtt_us().is_some());
    let clean = guest.client.rtt_us();
    let hash = Sha256::digest(b"x").into();
    guest.client.download(hash, temp.0.clone());
    assert!(matches!(next(), Request::Get { .. }));
    let Request::Ping { t0 } = next() else {
        panic!()
    };
    wire::write(
        &socket,
        &Reply::Chunk {
            hash,
            offset: 0,
            total: 1,
            bytes: vec![b'x'],
        },
    )
    .unwrap();
    guest.wait(|e| matches!(e, Event::FileReady { .. }));
    thread::sleep(Duration::from_millis(50));
    wire::write(
        &socket,
        &Reply::Pong {
            t0,
            // Plausible, but asymmetric. The prior offset is still possible.
            time: t0 + 10_000,
        },
    )
    .unwrap();
    wire::write(&socket, &Reply::Room(room())).unwrap();
    guest.wait(|e| matches!(e, Event::Room(_)));

    guest.client.rtt_us() == clean && (guest.client.server_time_us() - wire::now()).abs() < 20_000
}

#[test]
fn tls_records_that_arrive_back_to_back_are_read_in_order() {
    if !test_relay::available() {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let sent: Vec<u8> = (0..4_000_000u32).map(|i| (i / 7) as u8).collect();
    let bytes = sent.clone();
    // A real TLS endpoint sends what it has without a pause. So a full record
    // and a short one arrive together, which is more than TLS wants to hold.
    let sender = thread::spawn(move || {
        let socket = accept(&listener);
        let tls = rustls::ServerConnection::new(test_relay::server_config()).unwrap();
        let mut stream = rustls::StreamOwned::new(tls, socket);
        for part in bytes.chunks(17_000) {
            stream.write_all(part).unwrap();
        }
        stream.flush().unwrap();
    });
    let tls = TlsOptions {
        extra_root_pem: Some(test_relay::certificate().to_vec()),
        resolve: Some(("relay.moss.test".into(), addr)),
    };
    let until = Instant::now() + LIMIT;
    let connection = connection::Connection::tls(
        TcpStream::connect(addr).unwrap(),
        "relay.moss.test",
        &tls,
        until,
    )
    .unwrap();
    let mut received = Vec::new();
    let mut buffer = [0; 5000];
    while received.len() < sent.len() {
        let n = wire::Input::read_until(connection.as_ref(), &mut buffer, until, LIMIT).unwrap();
        assert!(n > 0, "closed after {} bytes", received.len());
        received.extend_from_slice(&buffer[..n]);
    }
    assert!(received == sent);
    sender.join().unwrap();
}

#[test]
fn five_thousand_changes_cross_the_relay_in_order_once() {
    if test_relay::available() {
        timing::check(relay_changes);
    }
}

fn relay_changes() -> bool {
    let temp = Temp::new();
    let server = temp.server();
    let relay = test_relay::Relay::start(server.address(), true);
    let mut guest = Guest::with(Client::create(ClientConfig {
        address: relay.address(),
        tls: relay.options(),
        ..config(server.address(), 1)
    }));
    guest.wait(|e| matches!(e, Event::Connected));
    let start = Instant::now();
    let edit = |n: u64| {
        let id = u128::from(n).to_be_bytes();
        Change {
            id,
            bytes: change_bytes(id, 1, 64),
            ..change(1)
        }
    };
    for n in 1..=5000 {
        guest.client.send(edit(n)).unwrap();
    }
    let mut acked = 0;
    let mut on_time = true;
    while acked < 5000 {
        let early = acked <= 128;
        guest.collect();
        for event in guest.events.drain(..) {
            match event {
                Event::Acknowledged { id, number } => {
                    acked += 1;
                    assert_eq!(number, acked);
                    assert_eq!(id, edit(number).id);
                }
                Event::People(_) | Event::Listed(None) => {}
                e => panic!("{e:?}"),
            }
        }
        let elapsed = start.elapsed();
        assert!(elapsed < LIMIT, "only {acked}");
        on_time &= elapsed < Duration::from_secs(32);
        if early {
            on_time &= elapsed < Duration::from_secs(3);
        }
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(guest.changes.len(), 5000);
    for (i, record) in guest.changes.into_iter().enumerate() {
        let n = i as u64 + 1;
        assert_eq!(record, (n, edit(n)));
    }
    on_time
}

#[test]
fn both_clocks_stay_within_twenty_ms_during_a_relay_download() {
    if !test_relay::available() {
        return;
    }
    timing::check(relay_clocks);
}

fn relay_clocks() -> bool {
    let temp = Temp::new();
    let server = temp.server();
    let relay = test_relay::Relay::start(server.address(), true);
    let config = |person| ClientConfig {
        address: relay.address(),
        tls: relay.options(),
        ..config(server.address(), person)
    };
    let mut a = Guest::with(Client::create(config(1)));
    a.wait(|e| matches!(e, Event::Connected));
    let mut b = Guest::new(config(2));
    let bytes = vec![5; CHUNK_SIZE + 1];
    let hash: Hash = Sha256::digest(&bytes).into();
    fs::write(temp.folder().join(hex(&hash)), &bytes).unwrap();
    for guest in [&mut a, &mut b] {
        guest.client.set_in_room(true);
        guest.until(|g| g.client.rtt_us().is_some());
        let rtt = guest.client.rtt_us().unwrap();
        if !(300_000..360_000).contains(&rtt) {
            return false;
        }
    }
    b.client.download(hash, &temp.0);
    let start = Instant::now();
    let mut done = 0;
    loop {
        for client in [&a.client, &b.client] {
            let error = client.server_time_us() - wire::now();
            if error.abs() >= 20_000 {
                return false;
            }
        }
        for event in b.client.poll() {
            match event {
                Event::FileProgress { done: offset, .. } => {
                    done += files::SHORT_CHUNK as u64;
                    assert_eq!(offset, done);
                    if done == files::SHORT_CHUNK as u64 {
                        b.client.set_room(room()).unwrap();
                    }
                }
                Event::FileReady { path, .. } => {
                    assert_eq!(fs::read(path).unwrap(), bytes);
                    assert_eq!(done, CHUNK_SIZE as u64);
                    a.wait(|e| matches!(e, Event::Room(_)));
                    return true;
                }
                Event::People(_) | Event::Room(_) | Event::Listed(None) => {}
                other => panic!("{other:?}"),
            }
        }
        assert!(start.elapsed() < LIMIT);
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn mixed_uploaders_share_only_the_missing_bytes() {
    let temp = Temp::new();
    let bytes: Vec<_> = (0..CHUNK_SIZE + files::SHORT_CHUNK + 7)
        .map(|i| (i % 251) as u8)
        .collect();
    let total = bytes.len() as u64;
    let hash = Sha256::digest(&bytes).into();
    // Just enough for the project key and one copy of the file.
    let max = with_room_for_edits(total + 32);
    let server = Server::start_with_limits(temp.0.join("server"), 0, None, max, 0).unwrap();
    let short = raw(server.address());
    let full = raw(server.address());
    let end = Instant::now() + LIMIT;
    let answer = |socket: &TcpStream| loop {
        assert!(Instant::now() < end);
        match reply(socket) {
            Reply::People(_) | Reply::Available(_) => continue,
            other => break other,
        }
    };
    for socket in [&short, &full] {
        wire::write(socket, &Request::Offer { hash, total }).unwrap();
        assert!(matches!(answer(socket), Reply::Resume(_, 0)));
    }
    let put = |socket: &TcpStream, start: usize, stride: usize| {
        let end = (start + stride).min(bytes.len());
        wire::write(
            socket,
            &Request::Put {
                hash,
                total,
                offset: start as u64,
                bytes: bytes[start..end].to_vec(),
            },
        )
        .unwrap();
        let reply = answer(socket);
        if end < bytes.len() {
            assert!(
                matches!(reply, Reply::Resume(h, n) if h == hash && n == end as u64),
                "{reply:?}"
            );
        } else {
            assert!(
                matches!(reply, Reply::Uploaded(h) if h == hash),
                "{reply:?}"
            );
        }
    };
    put(&short, 0, files::SHORT_CHUNK);
    put(&full, 0, CHUNK_SIZE);
    for offset in (files::SHORT_CHUNK..=CHUNK_SIZE).step_by(files::SHORT_CHUNK) {
        put(&short, offset, files::SHORT_CHUNK);
    }
    put(&full, CHUNK_SIZE, CHUNK_SIZE);
    put(&short, CHUNK_SIZE + files::SHORT_CHUNK, files::SHORT_CHUNK);
    assert_eq!(fs::read(temp.folder().join(hex(&hash))).unwrap(), bytes);
}

#[test]
fn room_throttle_ends_with_a_newer_command() {
    room_without_echo(true);
}

#[test]
fn room_throttle_expires_without_an_echo() {
    room_without_echo(false);
}

fn room_without_echo(superseded: bool) {
    let temp = Temp::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let (socket, _) = accept_hello(&listener);
    wire::write(&socket, &Reply::Welcome).unwrap();
    let next = || wire::read::<Request>(&socket, 8192, Instant::now() + LIMIT).unwrap();
    assert!(matches!(next(), Request::Ping { .. }));
    guest.wait(|e| matches!(e, Event::Connected));
    guest.client.set_room(room()).unwrap();
    assert!(matches!(next(), Request::Room(_)));
    if superseded {
        wire::write(
            &socket,
            &Reply::Room(PlaybackCommand {
                playing: false,
                number: 1,
                ..room()
            }),
        )
        .unwrap();
        guest.wait(|e| matches!(e, Event::Room(_)));
    } else {
        for _ in 0..2 {
            assert!(matches!(next(), Request::Ping { .. }));
        }
        thread::sleep(Duration::from_millis(30));
    }
    let hash = [1; 32];
    guest.client.download(hash, &temp.0);
    assert!(matches!(next(), Request::Get { offset: 0, .. }));
    wire::write(
        &socket,
        &Reply::Chunk {
            hash,
            offset: 0,
            total: CHUNK_SIZE as u64 * 3,
            bytes: vec![1; CHUNK_SIZE],
        },
    )
    .unwrap();
    for n in 1..=2 {
        assert!(
            matches!(next(), Request::Get { offset, .. } if offset == n * CHUNK_SIZE as u64),
            "an unanswered room command still blocks the second request"
        );
    }
}

#[test]
fn a_large_pending_change_does_not_skew_the_first_ping_on_reconnect() {
    if !test_relay::available() {
        return;
    }
    timing::check(first_ping_after_reconnect);
}

fn first_ping_after_reconnect() -> bool {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let relay = test_relay::Relay::broadband(addr);
    let mut guest = Guest::new(ClientConfig {
        address: relay.address(),
        tls: relay.options(),
        ..config(addr, 1)
    });
    refuse_http(&listener);
    let (first, _) = accept_hello(&listener);
    wire::write(&first, &Reply::Welcome).unwrap();
    guest.wait(|e| matches!(e, Event::Connected));
    drop(first);
    guest.wait(|e| matches!(e, Event::Disconnected { .. }));
    guest.client.send(change_of(1, MAX_CHANGE)).unwrap();

    refuse_http(&listener);
    let (socket, _) = accept_hello(&listener);
    wire::write(&socket, &Reply::Welcome).unwrap();
    // Answer only the first ping so later samples cannot hide a bad one.
    let next = || wire::read(&socket, wire::FRAME_LIMIT, Instant::now() + LIMIT).unwrap();
    let Request::Ping { t0 } = next() else {
        panic!("expected an initial ping")
    };
    wire::write(
        &socket,
        &Reply::Pong {
            t0: t0.abs(),
            time: wire::now(),
        },
    )
    .unwrap();
    assert!(matches!(next(), Request::Send(c) if c.bytes.len() == MAX_CHANGE));
    guest.until(|g| g.client.rtt_us().is_some());
    let error = guest.client.server_time_us() - wire::now();
    let rtt = guest.client.rtt_us().unwrap();
    // The link takes 12 ms each way, but the change takes over half a second.

    error.abs() < 20_000 && (24_000..85_000).contains(&rtt)
}

#[test]
fn a_join_measures_the_link_before_bulk_history() {
    if !test_relay::available() {
        return;
    }
    timing::check(first_ping_before_history);
}

fn first_ping_before_history() -> bool {
    let temp = Temp::new();
    let server = temp.server();
    let mut owner = Guest::create(server.address(), 1);
    owner.client.send(change_of(1, CHUNK_SIZE)).unwrap();
    owner.history(1);
    let relay = test_relay::Relay::delayed(server.address(), Duration::from_millis(75));
    let mut guest = Guest::new(ClientConfig {
        address: relay.address(),
        tls: relay.options(),
        ..config(server.address(), 2)
    });
    let bytes = vec![5; 4 * CHUNK_SIZE];
    let hash: Hash = Sha256::digest(&bytes).into();
    fs::write(temp.folder().join(hex(&hash)), &bytes).unwrap();
    guest.client.download(hash, &temp.0);
    guest.history(1);
    guest.wait(|e| matches!(e, Event::FileProgress { .. }));
    let error = guest.client.server_time_us() - wire::now();

    let rtt = guest.client.rtt_us().expect("a ping before replay");

    assert!(
        guest
            .events
            .iter()
            .all(|event| !matches!(event, Event::Disconnected { .. }))
    );
    error.abs() < 20_000 && (150_000..210_000).contains(&rtt)
}

#[test]
fn replay_on_an_older_relay_does_not_promote_chunks_or_freeze_the_clock() {
    if !test_relay::available() {
        return;
    }
    timing::check(chunks_during_replay);
}

fn chunks_during_replay() -> bool {
    let temp = Temp::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let relay =
        test_relay::Relay::delayed(listener.local_addr().unwrap(), Duration::from_millis(75));
    let mut guest = Guest::new(ClientConfig {
        address: relay.address(),
        tls: relay.options(),
        ..config(listener.local_addr().unwrap(), 2)
    });
    let hash = [2; 32];
    guest.client.download(hash, &temp.0);
    refuse_http(&listener);
    let (socket, _) = accept_hello(&listener);
    wire::write(&socket, &Reply::Welcome).unwrap();
    wire::write(&socket, &Reply::Change(1, change_of(1, CHUNK_SIZE / 2))).unwrap();
    let hours = 8 * 3600 * 1_000_000_i64;
    let start = Instant::now();
    let mut chunks = 0;
    loop {
        assert!(start.elapsed() < LIMIT, "clock did not recover");
        let request = wire::read(&socket, 8192, Instant::now() + LIMIT).unwrap();
        match request {
            Request::Ping { t0 } => wire::write(
                &socket,
                &Reply::Pong {
                    t0: t0.abs(),
                    time: wire::now() + hours,
                },
            )
            .unwrap(),
            Request::GetShort { offset, .. } => {
                chunks += 1;
                wire::write(
                    &socket,
                    &Reply::Chunk {
                        hash,
                        offset,
                        total: 4 * CHUNK_SIZE as u64,
                        bytes: vec![2; files::SHORT_CHUNK],
                    },
                )
                .unwrap();
                if chunks >= 4
                    && (guest.client.server_time_us() - wire::now() - hours).abs() < 20_000
                {
                    return true;
                }
            }
            // The replay made a 2 Mbit/s link look fast. So does a stall, after
            // which everything that has waited arrives at once.
            Request::Get { .. } => return false,
            _ => panic!(),
        }
        guest.collect();
    }
}

const SERVER_KEY: [u8; 32] = [0xab; 32];

fn link(server: &Server) -> ServerLink {
    ServerLink {
        address: server.address().into(),
        key: SERVER_KEY,
    }
}

fn sessions(server: &Server) -> Vec<ListedSession> {
    list_sessions(&link(server), &TlsOptions::default()).unwrap()
}

impl Guest {
    fn owner(server: &Server) -> Self {
        let mut guest = Self::with(Client::create(ClientConfig {
            key: Some(SERVER_KEY),
            ..config(server.address(), 1)
        }));
        guest.wait(|e| matches!(e, Event::Connected));
        guest
    }

    fn listed(&mut self) -> Option<String> {
        let event = self.wait(|e| matches!(e, Event::Listed(_) | Event::ListingFailed { .. }));
        let Event::Listed(name) = event else {
            panic!("{event:?}")
        };
        assert!(self.client.can_list());
        name
    }
}

#[test]
fn server_links_are_local_or_tls_and_debug_hides_both_secrets() {
    for host in ["127.0.0.1:8443", "[::1]:8443", "relay.moss.test:8443"] {
        let text = format!("moss+server://{host}/{}", hex(&SERVER_KEY));
        let link: ServerLink = text.parse().unwrap();
        assert_eq!(link.to_string(), text);
        assert_eq!(link, text.parse().unwrap());
        assert_eq!(
            matches!(link.address, Address::Local(_)),
            host != "relay.moss.test:8443"
        );
        assert!(!format!("{link:?}").contains("abab"));
        assert!(!format!("{link:?}").contains("171"));
        let mut wrong = link.clone();
        wrong.key[31] ^= 1;
        assert_ne!(wrong, link);
        for bad in [
            text.replace("moss+server", "moss+tls"),
            text.replace(host, "192.0.2.1:8443"),
            text.replace(host, "host:0"),
            text.replace("ab", "ø"),
            text[..text.len() - 1].into(),
            format!("{text}/"),
        ] {
            assert!(bad.parse::<ServerLink>().is_err());
        }
    }
    let session = ListedSession {
        project: [1; 16],
        secret: [0xee; 32],
        name: "Song".into(),
        people: vec![],
        changed: 1,
    };
    let debug = format!("{:?}", Reply::Sessions(vec![session]));
    assert!(!debug.contains("eeee") && !debug.contains("238"));
}

#[test]
fn listing_probes_check_only_the_server_key() {
    let temp = Temp::new();
    let tls = TlsOptions::default();
    let server = temp.server();
    let open = link(&server);
    check_key(&open.address, &SERVER_KEY, &tls).unwrap();
    assert!(
        list_sessions(&open, &tls)
            .unwrap_err()
            .to_string()
            .starts_with("This server has no server key, so it cannot list its sessions.")
    );
    drop(server);

    let root = temp.0.join("server");
    let server = Server::start_with_limits(&root, 0, Some(SERVER_KEY), u64::MAX, 0).unwrap();
    let link = link(&server);
    check_key(&link.address, &link.key, &tls).unwrap();
    assert!(sessions(&server).is_empty());
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    let mut owner = Guest::owner(&server);
    owner.client.set_listed(Some("Song".into())).unwrap();
    assert_eq!(owner.listed(), None);
    assert_eq!(owner.listed().as_deref(), Some("Song"));
    let wrong = ServerLink {
        key: [3; 32],
        ..link
    };
    let error = check_key(&wrong.address, &wrong.key, &tls)
        .unwrap_err()
        .to_string();
    assert!(error.contains("server key"));
    assert_eq!(list_sessions(&wrong, &tls).unwrap_err().to_string(), error);
    for seen in [wire::LIST_SESSIONS, wire::CHECK_KEY] {
        for project in [[1; 16], [9; 16]] {
            for key in [None, Some(wrong.key)] {
                let socket = TcpStream::connect(server.address()).unwrap();
                let hello = Hello {
                    project,
                    secret: [2; 32],
                    key,
                    create: false,
                    seen,
                    person: Person {
                        id: [4; 16],
                        name: String::new(),
                        colour: 1,
                        status: vec![],
                    },
                };
                assert!(
                    matches!(wire::greet(&socket, &hello, Instant::now()+LIMIT).unwrap(),
                    Reply::Refused(reason) if reason == error)
                );
            }
        }
    }
}

#[test]
fn listing_is_opt_in_and_includes_only_online_people_without_status() {
    let temp = Temp::new();
    let server =
        Server::start_with_limits(temp.0.join("server"), 0, Some(SERVER_KEY), u64::MAX, 0).unwrap();
    let mut owner = Guest::owner(&server);
    assert_eq!(owner.listed(), None);
    assert!(sessions(&server).is_empty());
    for bad in [
        String::new(),
        "x\ny".into(),
        "bad\u{85}".into(),
        "é".repeat(MAX_NAME / 2 + 1),
    ] {
        assert!(owner.client.set_listed(Some(bad)).is_err());
    }
    let name = "é".repeat(MAX_NAME / 2);
    owner.client.set_listed(Some(name.clone())).unwrap();
    assert_eq!(owner.listed(), Some(name.clone()));
    let mut copy = Guest::join(server.address(), 1);
    assert_eq!(copy.listed(), Some(name.clone()));
    copy.client.set_status(vec![7; MAX_STATUS]).unwrap();
    owner.wait(|e| matches!(e,Event::People(p) if p[0].status.len() == MAX_STATUS));
    let listed = sessions(&server);
    assert_eq!(listed.len(), 1);
    let song = &listed[0];
    assert_eq!(song.name, name);
    assert_eq!(
        song.people,
        [Person {
            id: [1; 16],
            name: "Guest 1".into(),
            colour: 1,
            status: vec![]
        }]
    );
    let invite = Invite {
        address: link(&server).address,
        project: song.project,
        secret: song.secret,
    };
    invite.check(&TlsOptions::default()).unwrap();
    let mut guest = Guest::new(ClientConfig {
        address: invite.address,
        project: invite.project,
        secret: invite.secret,
        ..config(server.address(), 2)
    });
    assert_eq!(guest.listed(), Some(name));
    assert_eq!(sessions(&server)[0].people.len(), 2);
    guest.client.set_listed(Some("Renamed".into())).unwrap();
    for peer in [&mut owner, &mut copy, &mut guest] {
        assert_eq!(peer.listed().as_deref(), Some("Renamed"));
    }
    assert_eq!(sessions(&server)[0].name, "Renamed");
    guest.client.set_listed(None).unwrap();
    assert_eq!(owner.listed(), None);
    assert_eq!(guest.listed(), None);
    assert!(!temp.folder().join("listing").exists());
    assert!(sessions(&server).is_empty());
    assert_eq!(Guest::join(server.address(), 3).listed(), None);
}

#[test]
fn concurrent_listing_changes_have_one_order_even_after_restart() {
    let temp = Temp::new();
    let root = temp.0.join("server");
    let server = Server::start_with_limits(&root, 0, Some(SERVER_KEY), u64::MAX, 0).unwrap();
    let mut a = Guest::owner(&server);
    let mut b = Guest::join(server.address(), 2);
    assert_eq!(a.listed(), None);
    assert_eq!(b.listed(), None);
    a.client.set_listed(Some("A".into())).unwrap();
    b.client.set_listed(Some("B".into())).unwrap();
    let order = [a.listed().unwrap(), a.listed().unwrap()];
    assert_ne!(order[0], order[1]);
    assert_eq!([b.listed().unwrap(), b.listed().unwrap()], order);
    assert_eq!(sessions(&server)[0].name, order[1]);
    drop(b);
    let address = server.address();
    drop(server);
    a.wait(|e| matches!(e, Event::Disconnected { .. }));
    assert!(!a.client.can_list());
    let server = Server::start_with_limits(&root, address, Some(SERVER_KEY), u64::MAX, 0).unwrap();
    assert_eq!(a.listed().unwrap(), order[1]);
    assert_eq!(sessions(&server)[0].name, order[1]);
    a.client.set_listed(None).unwrap();
    assert_eq!(a.listed(), None);
}

#[test]
fn listing_replacement_releases_bytes_and_disk_failure_leaves_edits_alone() {
    let temp = Temp::new();
    // Key and two single-letter listings, including the temporary file.
    let max = 32 + 2 * 34;
    let server =
        Server::start_with_project_limit(temp.0.join("server"), 0, Some(SERVER_KEY), max, 0, max)
            .unwrap();
    let mut owner = Guest::owner(&server);
    assert_eq!(owner.listed(), None);
    for n in ["a", "b", "c"] {
        owner.client.set_listed(Some(n.into())).unwrap();
        assert_eq!(owner.listed().as_deref(), Some(n));
    }
    owner.client.set_listed(Some("too big".into())).unwrap();
    assert_eq!(
        owner.wait(|e| matches!(e, Event::ListingFailed { .. })),
        Event::ListingFailed {
            reason: storage_limits::PROJECT_FULL.into()
        }
    );
    assert_eq!(sessions(&server)[0].name, "c");
    assert!(!temp.folder().join("listing.tmp").exists());
    owner.client.set_listed(None).unwrap();
    assert_eq!(owner.listed(), None);
    owner.client.set_listed(Some("now fits".into())).unwrap();
    assert_eq!(owner.listed().as_deref(), Some("now fits"));
    assert!(
        !owner
            .events
            .iter()
            .any(|e| matches!(e, Event::Disconnected { .. } | Event::ChangesPaused { .. }))
    );
}

#[test]
fn listing_five_hundred_closed_projects_skips_damage_and_never_repairs_logs() {
    let temp = Temp::new();
    let root = temp.0.join("server");
    let folder = |n: u128| root.join(hex(&n.to_be_bytes()));
    let name = "s".repeat(MAX_NAME);
    let listing = wire::encode(&([2u8; 32], &name)).unwrap();
    let add = |n: u128| {
        let folder = folder(n);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("key"), Sha256::digest([2; 32])).unwrap();
        let mut history = fs::File::create(folder.join("changes")).unwrap();
        history.write_all(&[0]).unwrap();
        history
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(n as u64))
            .unwrap();
        fs::write(folder.join("listing"), &listing).unwrap();
    };
    for n in 1..=500 {
        add(n);
    }
    let server = Server::start_with_limits(&root, 0, Some(SERVER_KEY), u64::MAX, 0).unwrap();
    let start = Instant::now();
    let songs = sessions(&server);
    let elapsed = start.elapsed();
    eprintln!("500 closed projects over loopback in {elapsed:?}");
    assert!(elapsed < LIMIT, "{elapsed:?}");
    assert_eq!(songs.len(), 500);
    for (song, n) in songs.iter().zip((1..=500u128).rev()) {
        assert_eq!(song.project, n.to_be_bytes());
        assert_eq!(song.changed, n as u64);
        assert_eq!(song.name, name);
        assert!(song.people.is_empty());
        assert_eq!(fs::metadata(folder(n).join("changes")).unwrap().len(), 1);
    }

    for n in 501..=505 {
        add(n);
    }
    fs::write(folder(502).join("listing"), b"damaged").unwrap();
    fs::File::create(folder(503).join("listing"))
        .unwrap()
        .set_len(1 << 30)
        .unwrap();
    fs::write(
        folder(504).join("listing"),
        wire::encode(&([3u8; 32], "Wrong secret")).unwrap(),
    )
    .unwrap();
    fs::write(
        folder(505).join("listing"),
        wire::encode(&([2u8; 32], "Bad\rname")).unwrap(),
    )
    .unwrap();
    let songs = sessions(&server);
    assert_eq!(songs.len(), 500);
    assert_eq!(songs.first().unwrap().changed, 501);
    assert_eq!(songs.last().unwrap().changed, 2);
}

#[test]
fn losing_a_listing_confirmation_cannot_undo_another_members_unlisting() {
    let temp = Temp::new();
    let server = Server::start_with_key(temp.0.join("server"), 0, Some(SERVER_KEY)).unwrap();
    let mut b = Guest::owner(&server);
    assert_eq!(b.listed(), None);
    let (resume, wait) = std::sync::mpsc::channel();
    proxy(
        server.address(),
        vec![Cut::Listing(wait), Cut::None],
        |addr| {
            let mut a = Guest::join(addr, 2);
            assert_eq!(a.listed(), None);
            a.client.set_listed(Some("Duet".into())).unwrap();
            assert_eq!(b.listed().as_deref(), Some("Duet"));
            a.wait(|e| matches!(e, Event::Disconnected { .. }));
            b.client.set_listed(None).unwrap();
            assert_eq!(b.listed(), None);
            resume.send(()).unwrap();
            a.wait(|e| matches!(e, Event::Connected));
            a.wait(|e| matches!(e, Event::Listed(None)));
            // The worker sends any queued listing before this edit.
            a.client.send(change(5)).unwrap();
            b.history(1);
            assert!(sessions(&server).is_empty());
            assert!(
                a.events
                    .iter()
                    .any(|e| matches!(e, Event::ListingFailed { reason }
            if reason.contains("connection was lost")))
            );
        },
    );
}

fn listing_connection(listener: &TcpListener) -> TcpStream {
    let (socket, _) = accept_hello(listener);
    wire::write(&socket, &Reply::Welcome).unwrap();
    let ping = wire::read(&socket, 1024, Instant::now() + LIMIT).unwrap();
    assert!(matches!(
        ping,
        Request::Ping {
            t0: wire::LIST_PING
        }
    ));
    wire::write(
        &socket,
        &Reply::Listed {
            name: None,
            confirmed: false,
        },
    )
    .unwrap();
    socket
}

#[test]
fn listing_resends_only_the_last_unconfirmed_wish() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let connect = || listing_connection(&listener);
    let next = |s: &TcpStream| wire::read::<Request>(s, 1024, Instant::now() + LIMIT).unwrap();
    let socket = connect();
    assert_eq!(guest.listed(), None);
    guest.client.set_listed(Some("First".into())).unwrap();
    assert!(matches!(next(&socket), Request::SetListed(Some(n)) if n == "First"));
    guest.client.set_listed(Some("Second".into())).unwrap();
    guest.client.set_listed(None).unwrap();
    // The first confirmation must not clear the newer wish.
    wire::write(
        &socket,
        &Reply::Listed {
            name: Some("First".into()),
            confirmed: true,
        },
    )
    .unwrap();
    assert!(matches!(next(&socket), Request::SetListed(None)));
    // A matching broadcast from someone else is not our confirmation.
    wire::write(
        &socket,
        &Reply::Listed {
            name: None,
            confirmed: false,
        },
    )
    .unwrap();
    assert_eq!(guest.listed().as_deref(), Some("First"));
    assert_eq!(guest.listed(), None);
    drop(socket);
    guest.wait(|e| matches!(e, Event::Disconnected { .. }));
    let socket = connect();
    assert_eq!(guest.listed(), None);
    assert!(matches!(next(&socket), Request::SetListed(None)));
    wire::write(&socket, &Reply::ListingFailed("Disk error".into())).unwrap();
    guest.wait(|e| matches!(e, Event::ListingFailed { .. }));
    guest.client.set_status(vec![1]).unwrap();
    assert!(matches!(next(&socket), Request::Status(_)));
    drop(socket);
    guest.wait(|e| matches!(e, Event::Disconnected { .. }));
    let socket = connect();
    assert_eq!(guest.listed(), None);
    assert!(matches!(next(&socket), Request::SetListed(None)));
    wire::write(
        &socket,
        &Reply::Listed {
            name: None,
            confirmed: true,
        },
    )
    .unwrap();
    assert_eq!(guest.listed(), None);
    drop(socket);
    guest.wait(|e| matches!(e, Event::Disconnected { .. }));
    let socket = connect();
    assert_eq!(guest.listed(), None);
    guest.client.set_status(vec![1]).unwrap();
    assert!(matches!(next(&socket), Request::Status(_)));
}

#[test]
fn removal_queued_before_the_snapshot_survives_a_failed_reconnect() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    guest.client.set_listed(None).unwrap();
    let next = |s: &TcpStream| wire::read::<Request>(s, 1024, Instant::now() + LIMIT).unwrap();
    let socket = listing_connection(&listener);
    assert_eq!(guest.listed(), None);
    assert!(matches!(next(&socket), Request::SetListed(None)));
    drop(socket);
    guest.wait(|e| matches!(e, Event::Disconnected { .. }));
    drop(accept_hello(&listener));
    guest.wait(|e| matches!(e, Event::Disconnected { .. }));
    let socket = listing_connection(&listener);
    assert_eq!(guest.listed(), None);
    assert!(matches!(next(&socket), Request::SetListed(None)));
}

#[test]
fn an_unsent_listing_also_expires_on_disconnect() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let connect = || listing_connection(&listener);
    let next = |s: &TcpStream| wire::read::<Request>(s, 1024, Instant::now() + LIMIT).unwrap();
    let socket = connect();
    assert_eq!(guest.listed(), None);
    // The second name is still queued behind the first request when we lose
    // the connection. Neither name belongs on the next connection.
    guest.client.set_listed(Some("First".into())).unwrap();
    assert!(matches!(next(&socket), Request::SetListed(Some(_))));
    guest.client.set_listed(Some("Queued".into())).unwrap();
    drop(socket);
    guest.wait(|e| matches!(e, Event::Disconnected { .. }));
    guest.wait(
        |e| matches!(e, Event::ListingFailed { reason } if reason.contains("connection was lost")),
    );
    let socket = connect();
    assert_eq!(guest.listed(), None);
    guest.client.set_status(vec![2]).unwrap();
    assert!(matches!(next(&socket), Request::Status(_)));
}

// Frozen 0.2.2 postcard layouts. Single-byte tags keep these peers independent
// of changes to the request and reply enums and of the new greeting code.
type OldPerson = (Id, String, u32, Vec<u8>);
type OldHello = (Id, [u8; 32], OldPerson, u64, bool, Option<[u8; 32]>);

fn old_server(listener: &TcpListener) -> (TcpStream, OldHello) {
    let mut socket = accept(listener);
    socket.set_nodelay(true).unwrap();
    let until = Instant::now() + LIMIT;
    let mut preface = [0; 6];
    wire::read_exact(&socket, &mut preface, until).unwrap();
    assert_eq!(&preface, b"MOSS\0\x02");
    socket.write_all(&[0, 0, 0, 1, 15]).unwrap(); // Ready
    let hello = wire::read(&socket, MAX_NAME + MAX_STATUS + 128, until).unwrap();
    (socket, hello)
}

#[test]
fn listing_on_a_0_2_2_server_explains_the_refusal_and_sends_no_new_request() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let link = ServerLink {
        address: addr.into(),
        key: SERVER_KEY,
    };
    let check = thread::spawn(move || list_sessions(&link, &TlsOptions::default()));
    let (socket, (_, _, _, seen, create, key)) = old_server(&listener);
    assert!(!create && key == Some(SERVER_KEY) && seen == wire::LIST_SESSIONS);
    wire::write(
        &socket,
        &(1u8, "Cannot join. Check the invite and try again."),
    )
    .unwrap();
    assert!(
        check
            .join()
            .unwrap()
            .unwrap_err()
            .to_string()
            .starts_with("This server runs an older version of Moss, without a list of sessions.")
    );
    let mut guest = Guest::new(config(addr, 1));
    guest.client.set_listed(Some("Wish".into())).unwrap();
    let (socket, (project, secret, person, seen, create, key)) = old_server(&listener);
    assert!(project == [1; 16] && secret == [2; 32] && seen == 0 && !create && key.is_none());
    wire::write(&socket, &0u8).unwrap(); // Welcome
    wire::write(&socket, &(5u8, vec![person])).unwrap(); // People
    let until = Instant::now() + LIMIT;
    let (tag, t0): (u8, i64) = wire::read(&socket, 128, until).unwrap();
    assert_eq!(tag, 3);
    wire::write(&socket, &(6u8, t0.saturating_abs(), wire::now())).unwrap();
    guest.until(|g| g.client.rtt_us().is_some());
    guest.client.set_listed(None).unwrap();
    guest.client.set_status(vec![42]).unwrap();
    let status: (u8, Vec<u8>) = wire::read(&socket, 1024, until).unwrap();
    assert_eq!(status, (2, vec![42]));
    let (tag, _): (u8, i64) = wire::read(&socket, 128, until).unwrap();
    assert_eq!(tag, 3);
    guest.collect();
    assert!(!guest.client.can_list());
    assert!(matches!(
        guest.events.as_slice(),
        [Event::Connected, Event::People(_)]
    ));
}

#[test]
fn upgrading_a_keyed_0_2_2_server_does_not_publish_an_existing_share() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let mut owner = Guest::with(Client::create(ClientConfig {
        key: Some(SERVER_KEY),
        ..config(addr, 1)
    }));
    let (socket, (_, _, _, _, create, key)) = old_server(&listener);
    assert!(create && key == Some(SERVER_KEY));
    wire::write(&socket, &0u8).unwrap(); // Welcome
    owner.wait(|e| matches!(e, Event::Connected));
    owner.client.set_listed(Some("Song".into())).unwrap();
    let (tag, _): (u8, i64) = wire::read(&socket, 128, Instant::now() + LIMIT).unwrap();
    assert_eq!(tag, 3);
    drop(socket);
    owner.wait(|e| matches!(e, Event::Disconnected { .. }));
    let (socket, hello) = accept_hello(&listener);
    assert!(!hello.create && hello.key.is_none());
    wire::write(&socket, &Reply::Welcome).unwrap();
    let next = || wire::read::<Request>(&socket, 1024, Instant::now() + LIMIT).unwrap();
    assert!(matches!(
        next(),
        Request::Ping {
            t0: wire::LIST_PING
        }
    ));
    wire::write(
        &socket,
        &Reply::Listed {
            name: None,
            confirmed: false,
        },
    )
    .unwrap();
    assert_eq!(owner.listed(), None);
    owner.client.set_status(vec![1]).unwrap();
    assert!(matches!(next(), Request::Status(_)));
}

#[test]
fn listing_updates_never_reach_a_0_2_2_client() {
    let temp = Temp::new();
    let server = temp.server();
    let mut owner = Guest::create(server.address(), 1);
    assert_eq!(owner.listed(), None);
    owner.wait(|e| matches!(e, Event::People(p) if p.len() == 1));
    for remote in [true, false] {
        let mut socket = TcpStream::connect(server.address()).unwrap();
        socket.write_all(b"MOSS\0\x02").unwrap();
        assert_eq!(said::<u8>(&socket), 15);
        let hello: OldHello = (
            [1; 16],
            [2; 32],
            ([2; 16], "Old".into(), 2, vec![]),
            0,
            false,
            None,
        );
        wire::write(&socket, &hello).unwrap();
        assert_eq!(said::<u8>(&socket), 0);
        let (tag, people): (u8, Vec<OldPerson>) = said(&socket);
        assert_eq!((tag, people.len()), (5, 2));
        let ping = |t0: i64| {
            wire::write(&socket, &(3u8, t0)).unwrap();
            let (tag, echo, _): (u8, i64, i64) = said(&socket);
            assert_eq!((tag, echo), (6, t0.abs()));
        };
        ping(if remote { -wire::now() } else { wire::now() });
        owner.client.set_listed(Some("Song".into())).unwrap();
        assert_eq!(owner.listed().as_deref(), Some("Song"));
        ping(wire::now());
        drop(socket);
        owner.wait(|e| matches!(e, Event::People(p) if p.len() == 2));
        owner.wait(|e| matches!(e, Event::People(p) if p.len() == 1));
    }
}

#[test]
fn listing_over_tls_checks_the_certificate_and_the_key() {
    if !test_relay::available() {
        return;
    }
    let temp = Temp::new();
    let server =
        Server::start_with_limits(temp.0.join("server"), 0, Some(SERVER_KEY), u64::MAX, 0).unwrap();
    let relay = test_relay::Relay::start(server.address(), false);
    let link = ServerLink {
        address: relay.address(),
        key: SERVER_KEY,
    };
    let mut tls = relay.options();
    check_key(&link.address, &link.key, &tls).unwrap();
    let mut owner = Guest::with(Client::create(ClientConfig {
        address: link.address.clone(),
        key: Some(link.key),
        tls: tls.clone(),
        ..config(server.address(), 1)
    }));
    owner.client.set_listed(Some("Song".into())).unwrap();
    assert_eq!(owner.listed(), None);
    assert_eq!(owner.listed().as_deref(), Some("Song"));
    assert_eq!(list_sessions(&link, &tls).unwrap()[0].name, "Song");
    tls.extra_root_pem = None;
    assert!(connection::certificate_error(
        &list_sessions(&link, &tls).unwrap_err()
    ));
}

#[test]
fn listing_rejects_invalid_wire_names_and_a_full_server_can_still_unlist() {
    let temp = Temp::new();
    let root = temp.0.join("server");
    let server = Server::start_with_limits(&root, 0, None, 32 + 34, 0).unwrap();
    let socket = raw(server.address());
    assert!(matches!(reply(&socket), Reply::People(_)));
    wire::write(
        &socket,
        &Request::Ping {
            t0: wire::LIST_PING,
        },
    )
    .unwrap();
    assert!(matches!(reply(&socket), Reply::Pong { .. }));
    assert!(matches!(
        reply(&socket),
        Reply::Listed {
            name: None,
            confirmed: false
        }
    ));
    for name in [String::new(), "x\0y".into(), "a".repeat(MAX_NAME + 1)] {
        wire::write(&socket, &Request::SetListed(Some(name))).unwrap();
        assert!(matches!(reply(&socket), Reply::ListingFailed(_)));
        assert!(!temp.folder().join("listing").exists());
    }
    wire::write(&socket, &Request::SetListed(Some("a".into()))).unwrap();
    assert!(matches!(
        reply(&socket),
        Reply::Listed {
            name: Some(_),
            confirmed: true
        }
    ));
    wire::write(&socket, &Request::SetListed(Some("b".into()))).unwrap();
    assert!(
        matches!(reply(&socket), Reply::ListingFailed(reason) if reason == storage_limits::FULL)
    );
    wire::write(&socket, &Request::SetListed(None)).unwrap();
    assert!(matches!(
        reply(&socket),
        Reply::Listed {
            name: None,
            confirmed: true
        }
    ));
    assert!(!temp.folder().join("listing").exists());
}

mod direct_connections;

mod voice_chat;

#[test]
fn a_closed_project_counts_everything_and_lets_nobody_in() {
    let temp = Temp::new();
    let server = temp.server();
    let address = server.address();
    let other_project = |n| ClientConfig {
        project: [5; 16],
        ..config(address, n)
    };
    let mut other = Guest::with(Client::create(other_project(5)));
    let mut a = Guest::create(address, 1);
    let mut b = Guest::join(address, 2);
    a.client.send(change(1)).unwrap();
    for guest in [&mut a, &mut b] {
        guest.history(1);
    }
    // In the middle of a stream of changes, the count says what has been kept.
    for n in 2..200 {
        b.client.send(change(n)).unwrap();
    }
    let closed = server.close_project([1; 16]).unwrap();
    assert!(closed.changes() >= 1);
    assert!(server.close_project([1; 16]).is_err(), "only once");
    for guest in [&mut a, &mut b] {
        guest.wait(|e| matches!(e, Event::Disconnected { .. }));
    }
    let mut c = Guest::new(config(address, 3));
    c.wait(|e| matches!(e, Event::Disconnected { .. }));
    other.client.send(change(7)).unwrap();
    other.history(1);
    assert!(a.events.iter().all(|e| !matches!(e, Event::Connected)));
    let log = fs::read(temp.folder().join("changes")).unwrap();
    let count = closed.changes();
    thread::sleep(Duration::from_millis(50));
    assert_eq!(fs::read(temp.folder().join("changes")).unwrap(), log);

    // They come back by themselves, and nothing is lost or there twice.
    drop(closed);
    // Ben has to read his answers to send the rest.
    for guest in [&mut b, &mut a, &mut c] {
        guest.until(|g| g.changes.len() == 199);
    }
    assert_eq!(a.changes, b.changes);
    let same = a.changes.iter().zip(1..);
    assert!(same.clone().all(|((number, _), n)| *number == n));
    assert!((1..=199).contains(&count));

    let closed = server.close_project([1; 16]).unwrap();
    assert_eq!(closed.changes(), 199);
    closed.retire().unwrap();
    for guest in [&mut a, &mut b] {
        guest.wait(|e| matches!(e, Event::Refused { reason } if reason.contains("invite")));
    }
    let mut late = Guest::with(Client::create(config(address, 4)));
    late.wait(|e| matches!(e, Event::Refused { .. }));
    assert!(temp.folder().join("changes").exists(), "the data stays");

    // Nobody has opened this one since the server has started.
    drop((other, server));
    let server = temp.server();
    let closed = server.close_project([5; 16]).unwrap();
    assert_eq!(closed.changes(), 1);
    assert_eq!(server.close_project([8; 16]).unwrap().changes(), 0);
    drop(closed);
    let address = server.address();
    let mut other = Guest::new(ClientConfig {
        project: [5; 16],
        ..config(address, 5)
    });
    other.history(1);
    drop((other, server));
    retire_project(&temp.0.join("server"), [5; 16]).unwrap();
    retire_project(&temp.0.join("server"), [8; 16]).unwrap();
    let server = temp.server();
    let mut other = Guest::new(ClientConfig {
        project: [5; 16],
        ..config(server.address(), 5)
    });
    other.wait(|e| matches!(e, Event::Refused { .. }));
}

fn is_end(event: &Event) -> bool {
    matches!(event, Event::Refused { .. } | Event::Disconnected { .. })
}

fn tells_the_damage(event: &Event) -> bool {
    matches!(event, Event::Refused { reason } if reason.starts_with("The server is missing part"))
}

/// Of a server that opens a project after this was done to its folder.
fn answer_after(damage: impl Fn(&std::path::Path)) -> io::Result<Reply> {
    let temp = Temp::new();
    let server = temp.server();
    let mut guest = Guest::create(server.address(), 1);
    guest.client.send(change(1)).unwrap();
    guest.wait(|e| matches!(e, Event::Acknowledged { number: 1, .. }));
    drop(guest);
    drop(server);
    damage(&temp.folder());
    let server = temp.server();
    greet(&TcpStream::connect(server.address()).unwrap())
}

/// Opens the project that is there.
fn greet(socket: &TcpStream) -> io::Result<Reply> {
    greet_at(socket, 0)
}

fn greet_at(socket: &TcpStream, seen: u64) -> io::Result<Reply> {
    let hello = Hello {
        project: [1; 16],
        secret: [2; 32],
        person: Person {
            id: [9; 16],
            name: "Ben".into(),
            colour: 1,
            status: vec![],
        },
        seen,
        create: false,
        key: None,
    };
    wire::greet(socket, &hello, Instant::now() + LIMIT)
}

#[test]
fn a_damaged_project_is_told() {
    for at in [20, 1] {
        let history = answer_after(|folder| damage_record(&folder.join("changes"), at));
        assert!(
            matches!(&history, Ok(Reply::Refused(reason)) if reason.starts_with("The server is missing part")),
            "byte {at}: {history:?}"
        );
    }
    let key = answer_after(|folder| fs::write(folder.join("key"), [1; 5]).unwrap());
    assert!(
        matches!(&key, Ok(Reply::Refused(reason)) if reason.starts_with("The key of this project")),
        "{key:?}"
    );
}

#[cfg(unix)]
const PERMISSION_REFUSAL: &str = "The sharing server does not have permission to open this project. Ask the server's owner to check its permissions.";

#[cfg(unix)]
#[test]
fn a_history_without_read_permission_is_refused() {
    use std::os::unix::fs::PermissionsExt;

    for cached in [false, true] {
        let temp = Temp::new();
        let mut server = temp.server();
        let mut guest = Guest::create(server.address(), 1);
        guest.client.send(change(1)).unwrap();
        guest.wait(|e| matches!(e, Event::Acknowledged { number: 1, .. }));
        drop(guest);
        if !cached {
            drop(server);
            server = temp.server();
        }

        let history = temp.folder().join("changes");
        let permissions = fs::metadata(&history).unwrap().permissions();
        fs::set_permissions(&history, fs::Permissions::from_mode(0o000)).unwrap();
        let Err(error) = fs::File::open(&history) else {
            fs::set_permissions(&history, permissions).unwrap();
            return;
        };
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        let mut guest = Guest::new(config(server.address(), 9));
        let event = guest.wait(is_end);
        fs::set_permissions(&history, permissions).unwrap();
        assert_eq!(
            event,
            Event::Refused {
                reason: PERMISSION_REFUSAL.into(),
            },
            "cached = {cached}"
        );
        drop(guest);
        let mut guest = Guest::join(server.address(), 9);
        guest.history(1);
        assert_eq!(guest.changes, [(1, change(1))]);
    }
}

#[cfg(unix)]
#[test]
fn an_invitation_check_tells_when_the_server_cannot_read_the_project() {
    for cached in [false, true] {
        let temp = Temp::new();
        let mut server = temp.server();
        drop(Guest::create(server.address(), 1));
        if !cached {
            drop(server);
            server = temp.server();
        }
        let Some(closed) = closed_folder::Closed::new(temp.folder()) else {
            return;
        };
        let invite = Invite {
            address: server.address().into(),
            project: [1; 16],
            secret: [2; 32],
        };
        let tls = TlsOptions::default();
        let error = invite.check(&tls).expect_err("the project cannot be read");
        assert_eq!(error.to_string(), PERMISSION_REFUSAL, "cached = {cached}");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        drop(closed);
        invite.check(&tls).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn a_temporary_failure_to_open_the_history_retries() {
    for cached in [false, true] {
        let temp = Temp::new();
        let mut server = temp.server();
        let mut guest = Guest::create(server.address(), 1);
        guest.client.send(change(1)).unwrap();
        guest.wait(|e| matches!(e, Event::Acknowledged { number: 1, .. }));
        drop(guest);

        let history = temp.folder().join("changes");
        let backup = history.with_extension("backup");
        fs::rename(&history, &backup).unwrap();
        if !cached {
            drop(server);
            // A fresh server would create an empty log if the path were simply missing.
            std::os::unix::fs::symlink(".", &history).unwrap();
            server = temp.server();
        } else {
            let answer = |seen| greet_at(&TcpStream::connect(server.address()).unwrap(), seen);
            let check = answer(wire::CHECK_INVITE);
            assert!(matches!(check, Ok(Reply::Checked)), "{check:?}");
            let behind = answer(2);
            assert!(
                matches!(&behind, Ok(Reply::Refused(reason)) if reason.as_str() == wire::MISSING_CHANGES),
                "{behind:?}"
            );
        }
        let mut guest = Guest::new(config(server.address(), 9));
        let event = guest.wait(is_end);
        assert!(
            matches!(event, Event::Disconnected { .. }),
            "cached = {cached}: {event:?}"
        );
        fs::rename(&backup, &history).unwrap();
        guest.history(1);
        assert_eq!(guest.changes, [(1, change(1))]);
    }
}

/// The guides promise that this helps, and that the server need not be started again. A wrong key
/// of the right length looks like a wrong invitation.
#[test]
fn a_key_from_a_backup_opens_the_project_again() {
    let temp = Temp::new();
    let server = temp.server();
    drop(Guest::create(server.address(), 1));
    drop(server);
    let path = temp.folder().join("key");
    let backup = fs::read(&path).unwrap();
    let server = temp.server();
    let answer = || greet(&TcpStream::connect(server.address()).unwrap()).unwrap();
    for (key, reason) in [
        (vec![1; 32], "Cannot join"),
        (vec![1; 5], "The key of this project"),
    ] {
        fs::write(&path, key).unwrap();
        let reply = answer();
        assert!(
            matches!(&reply, Reply::Refused(it) if it.starts_with(reason)),
            "{reply:?}"
        );
    }
    fs::write(&path, backup).unwrap();
    let reply = answer();
    assert!(matches!(reply, Reply::Welcome), "{reply:?}");
}

/// Changes one bit of the record of changes, so many bytes from its beginning.
fn damage_record(path: &std::path::Path, at: usize) {
    let mut bytes = fs::read(path).unwrap();
    bytes[at] ^= 1;
    fs::write(path, bytes).unwrap();
}

#[test]
fn the_33rd_person_reads_about_the_limit() {
    let temp = Temp::new();
    let server = temp.server();
    let _first = raw(server.address());
    let connect = || TcpStream::connect(server.address()).unwrap();
    let mut others: Vec<_> = (1..wire::MAX_CLIENTS).map(|_| connect()).collect();
    for socket in &others {
        let reply = greet(socket).unwrap();
        assert!(matches!(reply, Reply::Welcome), "{reply:?}");
    }
    let reply = greet(&connect());
    // Exactly this text. All versions try again after it.
    assert!(
        matches!(&reply, Ok(Reply::Refused(reason)) if reason == wire::TOO_MANY_CONNECTIONS),
        "{reply:?}"
    );
    others.pop();
    let deadline = Instant::now() + LIMIT;
    while !matches!(greet(&connect()), Ok(Reply::Welcome)) {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_history_that_gets_shorter_is_told() {
    let temp = Temp::new();
    let server = temp.server();
    let mut guest = Guest::create(server.address(), 1);
    guest.client.send(change(1)).unwrap();
    guest.wait(|e| matches!(e, Event::Acknowledged { number: 1, .. }));
    fs::write(temp.folder().join("changes"), []).unwrap();
    // Whoever joins needs what is gone.
    let last = Guest::join(server.address(), 2).wait(is_end);
    assert!(tells_the_damage(&last), "{last:?}");
    guest.client.send(change(2)).unwrap();
    let last = guest.wait(is_end);
    assert!(tells_the_damage(&last), "{last:?}");
}

/// Also while whoever joins sends a file and edits. If the server hung up first, they could meet
/// the broken line before they have read the reason.
#[test]
fn a_record_that_is_damaged_later_is_told() {
    let mut wrong = Vec::new();
    for round in 0..20 {
        let temp = Temp::new();
        let server = temp.server();
        let mut guest = Guest::create(server.address(), 1);
        for n in 1..=20 {
            guest.client.send(change(n)).unwrap();
        }
        guest.wait(|e| matches!(e, Event::Acknowledged { number: 20, .. }));
        let path = temp.folder().join("changes");
        damage_record(&path, fs::metadata(&path).unwrap().len() as usize - 40);
        let take = vec![round; 8_000_000];
        let path = temp.0.join("take");
        fs::write(&path, &take).unwrap();
        let mut other = Guest::with(Client::join(config(server.address(), 2)));
        other.client.upload(Sha256::digest(&take).into(), &path);
        for n in 21..60 {
            // The reason can be here before the last of them.
            let _ = other.client.send(change(n));
        }
        let last = other.wait(is_end);
        if !tells_the_damage(&last) {
            wrong.push((round, last));
        }
    }
    assert_eq!(wrong, []);
}

/// Anna on a line with 2 Mbit/s, where 1.5 MB take at least six seconds, and a server with files
/// of somebody else.
struct SlowLine {
    anna: Guest,
    _relay: test_relay::Relay,
    server: Server,
    temp: Temp,
}

impl SlowLine {
    fn new() -> Self {
        let temp = Temp::new();
        let server = temp.server();
        drop(Guest::create(server.address(), 2));
        let relay = test_relay::Relay::delayed(server.address(), Duration::from_millis(75));
        let mut anna = Guest::with(Client::join(ClientConfig {
            address: relay.address(),
            tls: relay.options(),
            ..config(server.address(), 1)
        }));
        anna.wait(|e| matches!(e, Event::Connected));
        Self {
            anna,
            _relay: relay,
            server,
            temp,
        }
    }

    fn file(&self, seed: u32, length: u32) -> (Hash, PathBuf) {
        let bytes: Vec<u8> = (0..length).map(|n| ((n + seed) % 251) as u8).collect();
        let hash: Hash = Sha256::digest(&bytes).into();
        let path = self.temp.0.join(hex(&hash));
        fs::write(&path, bytes).unwrap();
        (hash, path)
    }

    /// A file that somebody else has put on the server.
    fn file_of_ben(&self, seed: u32, length: u32) -> Hash {
        let (hash, path) = self.file(seed, length);
        let mut ben = Guest::join(self.server.address(), 2);
        ben.client.upload(hash, &path);
        ben.wait(|e| matches!(e, Event::Uploaded { .. }));
        hash
    }

    fn download(&self, hash: Hash) {
        self.anna.client.download(hash, self.temp.0.join("in"));
    }

    fn wait_for_progress(&mut self) {
        self.anna
            .wait(|e| matches!(e, Event::FileProgress { done, .. } if *done > 0));
    }

    /// The next file that has arrived somewhere, and whether it is there as it was.
    fn arrived(&mut self) -> Hash {
        use Event::{FileError, FileReady, Uploaded};
        let is_over =
            |e: &Event| matches!(e, Uploaded { .. } | FileReady { .. } | FileError { .. });
        let (hash, path) = match self.anna.wait(is_over) {
            Uploaded { hash } => (hash, self.temp.folder().join(hex(&hash))),
            FileReady { hash, path } => (hash, path),
            error => panic!("{error:?}"),
        };
        let same = fs::read(self.temp.0.join(hex(&hash))).unwrap();
        assert!(fs::read(path).unwrap() == same);
        hash
    }
}

#[test]
fn a_small_file_arrives_during_a_long_upload() {
    if !test_relay::available() {
        return;
    }
    let mut line = SlowLine::new();
    let small = line.file_of_ben(1, 50_000);
    let long = line.file_of_ben(2, 1_750_000);
    // Nothing waits for this one, so the upload after it has no right to a longer turn.
    line.download(long);
    assert_eq!(line.arrived(), long);
    line.anna.events.clear();
    let (take, path) = line.file(3, 1_500_000);
    line.anna.client.upload(take, &path);
    line.wait_for_progress();
    line.download(small);
    assert!(line.arrived() == small, "the upload came first");
    assert_eq!(line.arrived(), take);
}

#[test]
fn a_small_file_leaves_during_a_long_download() {
    if !test_relay::available() {
        return;
    }
    let mut line = SlowLine::new();
    let long = line.file_of_ben(2, 1_500_000);
    line.download(long);
    line.wait_for_progress();
    let (small, path) = line.file(1, 50_000);
    line.anna.client.upload(small, &path);
    assert!(line.arrived() == small, "the download came first");
    assert_eq!(line.arrived(), long);
}

#[test]
fn a_small_file_passes_a_recording_in_each_direction() {
    use crate::transfers::{Job, Transfers};

    let temp = Temp::new();
    let server = temp.server();
    let socket = raw(server.address());
    let mut transfers = Transfers::default();
    let take = vec![7; 3 * CHUNK_SIZE];
    let settings: &[u8] = b"small";
    let source = |bytes: &[u8]| {
        let hash = Hash::from(Sha256::digest(bytes));
        let path = temp.0.join(hex(&hash));
        fs::write(&path, bytes).unwrap();
        (hash, path)
    };
    let (long, take_path) = source(&take);
    let (small, settings_path) = source(settings);
    let exchange = |transfers: &mut Transfers| {
        let request = transfers.request().unwrap().unwrap();
        wire::write(&socket, &request).unwrap();
        loop {
            let answer = reply(&socket);
            match answer {
                Reply::People(_) => {}
                Reply::Available(_) => assert!(transfers.receive(answer).unwrap().is_none()),
                _ => return transfers.receive(answer).unwrap(),
            }
        }
    };
    let progressed = |event, expected, offset| {
        assert!(
            matches!(event, Event::FileProgress { hash, done, .. } if hash == expected && done == offset),
            "{event:?}"
        );
    };

    transfers.push(Job {
        hash: long,
        path: take_path,
        upload: true,
    });
    let chunk = CHUNK_SIZE as u64;
    progressed(exchange(&mut transfers).unwrap(), long, 0);
    progressed(exchange(&mut transfers).unwrap(), long, chunk);
    transfers.push(Job {
        hash: small,
        path: settings_path,
        upload: true,
    });
    progressed(exchange(&mut transfers).unwrap(), small, 0);
    assert_eq!(
        exchange(&mut transfers),
        Some(Event::Uploaded { hash: small })
    );
    progressed(exchange(&mut transfers).unwrap(), long, chunk);
    progressed(exchange(&mut transfers).unwrap(), long, 2 * chunk);
    assert_eq!(
        exchange(&mut transfers),
        Some(Event::Uploaded { hash: long })
    );
    assert_eq!(
        fs::read(temp.folder().join(hex(&small)))
            .unwrap()
            .as_slice(),
        settings
    );
    assert_eq!(fs::read(temp.folder().join(hex(&long))).unwrap(), take);

    let fetch = |transfers: &mut Transfers, hash| {
        transfers.push(Job {
            hash,
            path: temp.0.join("in"),
            upload: false,
        });
    };
    let get = |transfers: &mut Transfers| {
        assert!(exchange(transfers).is_none());
        disk_event(transfers)
    };
    let ready = |event, expected, bytes: &[u8]| {
        let Event::FileReady { hash, path } = event else {
            panic!("{event:?}");
        };
        assert_eq!(hash, expected);
        assert_eq!(fs::read(path).unwrap().as_slice(), bytes);
    };
    fetch(&mut transfers, long);
    progressed(get(&mut transfers), long, chunk);
    fetch(&mut transfers, small);
    ready(get(&mut transfers), small, settings);
    progressed(get(&mut transfers), long, 2 * chunk);
    ready(get(&mut transfers), long, &take);
}

#[test]
fn a_file_that_cannot_be_read_disconnects_nobody() {
    let temp = Temp::new();
    let server = temp.server();
    let mut anna = Guest::create(server.address(), 1);
    let mut ben = Guest::join(server.address(), 2);
    let file = |name: &str| {
        let path = temp.0.join(name);
        fs::write(&path, name).unwrap();
        (Hash::from(Sha256::digest(name)), path)
    };
    let ((bell, bell_path), (pad, pad_path)) = (file("bell"), file("pad"));
    // A folder in the place of a file cannot be read, also not by root.
    let in_the_way = temp.folder().join(hex(&bell));
    fs::create_dir(&in_the_way).unwrap();
    fs::write(in_the_way.join("something"), "").unwrap();
    let failed = |e: &Event| matches!(e, Event::FileError { .. }) || is_end(e);
    let is_the_bell = |e: &Event| matches!(e, Event::FileError { hash, .. } if *hash == bell);

    anna.client.upload(bell, &bell_path);
    anna.client.upload(pad, &pad_path);
    let told = anna.wait(failed);
    assert!(is_the_bell(&told), "Anna, who has it: {told:?}");
    anna.wait(|e| *e == Event::Uploaded { hash: pad });

    let folder = temp.0.join("in");
    ben.client.download(bell, &folder);
    ben.client.download(pad, &folder);
    let told = ben.wait(failed);
    assert!(is_the_bell(&told), "Ben, who needs it: {told:?}");
    ben.wait(|e| matches!(e, Event::FileReady { hash, .. } if *hash == pad));

    fs::remove_dir_all(&in_the_way).unwrap();
    anna.client.upload(bell, &bell_path);
    anna.wait(|e| *e == Event::Uploaded { hash: bell });
    ben.client.download(bell, &folder);
    ben.wait(|e| matches!(e, Event::FileReady { hash, .. } if *hash == bell));
    for guest in [&anna, &ben] {
        assert!(!guest.events.iter().any(failed), "{:?}", guest.events);
    }
}

/// Only what the disk says stops one file. An answer would hide a fault of Moss.
#[test]
fn an_upload_that_makes_no_sense_ends_the_connection() {
    let temp = Temp::new();
    let server = temp.server();
    let hash = [7; 32];
    let too_long = files::MAX_FILE + 1;
    for request in [
        Request::Offer {
            hash,
            total: too_long,
        },
        // Nobody has offered it.
        Request::Put {
            hash,
            total: 1,
            offset: 0,
            bytes: vec![1],
        },
    ] {
        let socket = raw(server.address());
        wire::write(&socket, &request).unwrap();
        let end = loop {
            match wire::read(&socket, wire::FRAME_LIMIT, Instant::now() + LIMIT) {
                Ok(Reply::People(_) | Reply::Alive) => {}
                Ok(answer) => panic!("{answer:?}"),
                Err(end) => break end.kind(),
            }
        };
        use io::ErrorKind::{ConnectionReset, InvalidInput, UnexpectedEof};
        // If the server has gone by the next read, macOS refuses the time limit that is set before it.
        let has_ended = matches!(end, ConnectionReset | UnexpectedEof)
            || cfg!(target_os = "macos") && end == InvalidInput;
        assert!(has_ended, "{end:?}");
    }
}

/// Several parts of it are on their way when the first one fails. If one of them got no answer,
/// or two, the file could not be sent again on the same connection.
#[test]
fn a_file_that_cannot_be_written_disconnects_nobody() {
    let temp = Temp::new();
    let server = temp.server();
    let mut anna = Guest::create(server.address(), 1);
    let take = vec![5; 6_000_000];
    let hash = Hash::from(Sha256::digest(&take));
    let path = temp.0.join("take");
    fs::write(&path, &take).unwrap();
    let there = temp.folder().join(hex(&hash));
    let in_the_way = there.with_extension("part");
    fs::create_dir(&in_the_way).unwrap();
    let failed = |e: &Event| matches!(e, Event::FileError { .. }) || is_end(e);

    anna.client.upload(hash, &path);
    let told = anna.wait(failed);
    assert!(
        matches!(&told, Event::FileError { hash: it, .. } if *it == hash),
        "{told:?}"
    );
    anna.client.send(change(1)).unwrap();
    anna.wait(|e| matches!(e, Event::Acknowledged { .. }));

    fs::remove_dir(&in_the_way).unwrap();
    anna.client.upload(hash, &path);
    anna.wait(|e| *e == Event::Uploaded { hash });
    assert!(!anna.events.iter().any(failed), "{:?}", anna.events);
    assert!(fs::read(there).unwrap() == take);
}

/// Nothing deletes a finished file. If files could take all the space, the edits of everybody
/// would wait for the owner of the server.
#[test]
fn files_that_fill_a_project_or_the_server_leave_room_for_edits() {
    // Who edits: somebody in the same project, or in another one on the same server.
    for (server, project, edited) in [(2_000_000, 1_000_000, 1), (1_000_000, 2_000_000, 2)] {
        let temp = Temp::new();
        let root = temp.0.join("server");
        let folder = |n: u8| root.join(hex(&[n; 16]));
        for n in [1, 2] {
            fs::create_dir_all(folder(n)).unwrap();
        }
        let space = storage_limits::StorageLimits::open(&root, server, 0, project).unwrap();
        let mut log =
            change_log::Log::open_in(&folder(edited).join("changes"), space.project([edited; 16]))
                .unwrap();
        log.append(&[change(1)]).unwrap();

        let store = files::Store::open(folder(1), Arc::default(), space.project([1; 16]));
        let (mut size, mut n) = (CHUNK_SIZE, 0);
        while size > 0 {
            n += 1;
            let bytes = vec![n; size];
            let hash = Sha256::digest(&bytes).into();
            if store.put(hash, size as u64, 0, bytes, &OPEN).is_err() {
                size /= 2;
            }
        }
        let result = log.append(&[change(2)]);
        assert_eq!(result.expect("an edit after the last file"), [2]);
    }
}

/// Nobody could read what comes behind such a change, now or later.
#[test]
fn what_is_no_change_gets_no_number() {
    let temp = Temp::new();
    let server = temp.server();
    let mut anna = Guest::create(server.address(), 1);
    let guest = raw(server.address());
    let answer = |change: Change| {
        wire::write(&guest, &Request::Send(change)).unwrap();
        loop {
            let reply = reply(&guest);
            if matches!(reply, Reply::Refused(_) | Reply::Ack(..)) {
                break reply;
            }
        }
    };
    let whole = change(1).bytes;
    let mut unknown = whole.clone();
    unknown[0] = 0;
    let another = change(2).bytes;
    for bytes in [vec![], vec![1], whole[..10].to_vec(), unknown, another] {
        let nothing = Change { bytes, ..change(1) };
        let answer = answer(nothing.clone());
        assert!(
            matches!(&answer, Reply::Refused(why) if why == change_check::UNREADABLE),
            "{answer:?} to {nothing:?}"
        );
    }
    anna.client.send(change(2)).unwrap();
    anna.history(1);
    assert_eq!(anna.changes, [(1, change(2))]);
    // It can go on, and so can a later Moss that writes changes in another way.
    assert!(matches!(answer(change(1)), Reply::Ack(_, 2)));
    let newer = Change {
        bytes: vec![5],
        ..change(3)
    };
    assert!(matches!(answer(newer.clone()), Reply::Ack(_, 3)));
    anna.history(3);
    assert_eq!(anna.changes[2], (3, newer));
}

/// A later Moss can write one that this server lets pass, and then its people go away.
#[test]
fn the_owner_cuts_a_history_before_what_nobody_can_read() {
    let temp = Temp::new();
    let server = temp.server();
    let mut anna = Guest::create(server.address(), 1);
    for n in [1, 2] {
        anna.client.send(change(n)).unwrap();
    }
    let newer = Change {
        bytes: vec![5],
        ..change(3)
    };
    anna.client.send(newer).unwrap();
    anna.client.send(change(4)).unwrap();
    anna.history(4);
    drop(anna);
    let root = temp.0.join("server");
    let name = hex(&[1; 16]);
    let why = |project: &str| History::open(&root, project).err().unwrap().to_string();
    assert!(why(&name).contains("Close the other"));
    drop(server);
    assert!(why("").contains("Several"));
    assert!(why("ff").contains("No project"));

    let mut history = History::open(&root, &name[..8]).unwrap();
    assert_eq!(history.count(), 4);
    assert_eq!(history.first_unreadable().unwrap(), Some(3));
    let before = fs::read(root.join(&name).join("changes")).unwrap();
    assert!(history.cut_before(5).is_err());
    let rest = History::open(&root, &name).unwrap().cut_before(3).unwrap();
    let kept = fs::read(root.join(&name).join("changes")).unwrap();
    let rest = fs::read(root.join(&name).join(rest)).unwrap();
    assert_eq!([kept, rest].concat(), before);
    let mut history = History::open(&root, &name).unwrap();
    assert_eq!(history.first_unreadable().unwrap(), None);
    drop(history);

    // Somebody who had the others stops, and everybody else goes on from there.
    let server = temp.server();
    let mut ben = Guest::new(config(server.address(), 2));
    ben.client.send(change(4)).unwrap();
    ben.history(3);
    assert_eq!(ben.changes[2], (3, change(4)));
    let mut carla = Guest::new(ClientConfig {
        seen: 4,
        ..config(server.address(), 3)
    });
    carla.wait(|e| matches!(e, Event::Refused { reason } if reason == wire::MISSING_CHANGES));
}

/// The later change wins, so there has to be a time for one, also with an older Moss.
#[test]
fn a_change_leaves_time_for_all_later_ones() {
    let at = |time: u64, n: u64| {
        let id = (u128::from(time) << 64 | u128::from(n)).to_be_bytes();
        Change {
            id,
            bytes: change_bytes(id, 0, 64),
            ..change(1)
        }
    };
    let (end, last) = (1 << 61, 1 << 62);
    let temp = Temp::new();
    let server = temp.server();
    let send = |socket: &TcpStream, change: Change| {
        wire::write(socket, &Request::Send(change)).unwrap();
        loop {
            match reply(socket) {
                Reply::Refused(why) => break Err(why),
                Reply::Ack(_, number) => break Ok(number),
                _ => (),
            }
        }
    };
    let late = Err(change_check::TOO_LATE.to_owned());
    // Whoever shares a song brings all of it. One that has got such a change once can be
    // edited again, so it can also be shared again.
    let host = raw(server.address());
    assert_eq!(send(&host, at(5, 1)), Ok(1));
    for time in [last, last - 1, end + (1 << 33)] {
        assert_eq!(send(&raw(server.address()), at(time, 2)), late);
    }
    let guest = raw(server.address());
    // The clock of a computer can be wrong, and people go on from there.
    assert_eq!(send(&guest, at(end, 2)), Ok(2));
    assert_eq!(send(&guest, at(end + 1000, 2)), Ok(3));
    assert_eq!(send(&host, at(last, 1)), Ok(4));
    // Again, as after a reconnect, and then what somebody has made who has followed it.
    assert_eq!(send(&guest, at(last, 1)), Ok(4));
    assert_eq!(send(&guest, at(last - 1, 2)), Ok(5));
    drop((guest, server));

    let server = temp.server();
    let guest = raw(server.address());
    assert_eq!(send(&guest, at(last - 1, 3)), Ok(6));
}

/// As Moss writes what somebody has done in an alternative: a change that does nothing, and the
/// real one behind it.
fn packed(outside: Change, made_in: u64, inside: &[u8]) -> Change {
    let mut bytes = empty_change(outside.id);
    bytes.extend([0, 5]);
    let bytes = postcard::to_extend(&((made_in, 1_u64), inside), bytes).unwrap();
    Change { bytes, ..outside }
}

/// Otherwise nobody could go on in that alternative.
#[test]
fn what_is_no_change_gets_no_number_in_an_alternative_either() {
    let temp = Temp::new();
    let server = temp.server();
    let send = |socket: &TcpStream, change: Change| {
        wire::write(socket, &Request::Send(change)).unwrap();
        loop {
            match reply(socket) {
                Reply::Refused(why) => break Err(why),
                Reply::Ack(_, number) => break Ok(number),
                _ => (),
            }
        }
    };
    let host = raw(server.address());
    let inside = |n: u8| change(n).bytes;
    assert_eq!(send(&host, packed(change(1), 7, &inside(1))), Ok(1));
    // Whoever shares a song that has one already can go on in all other alternatives.
    assert_eq!(send(&host, packed(change(2), 7, &[1])), Ok(2));

    let guest = raw(server.address());
    let refused = Err(change_check::UNREADABLE.to_owned());
    let mut unknown = inside(3);
    unknown[0] = 0;
    let half = inside(3)[..10].to_vec();
    for bytes in [vec![], vec![1], half, unknown, inside(4)] {
        let change = packed(change(3), 7, &bytes);
        assert_eq!(send(&guest, change), refused, "{bytes:?}");
    }
    assert_eq!(send(&guest, packed(change(3), 7, &inside(3))), Ok(3));
    // From a later Moss.
    assert_eq!(send(&guest, packed(change(4), 7, &[5])), Ok(4));
    // The same again, as after a reconnect.
    assert_eq!(send(&guest, packed(change(2), 7, &[1])), Ok(2));
}
