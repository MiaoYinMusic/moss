use super::*;
use crate::wire::{Hello, Reply, Request};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(3);

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "moss-sync-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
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

fn config(address: SocketAddr, n: u8) -> ClientConfig {
    ClientConfig {
        address,
        project: [1; 16],
        secret: [2; 32],
        person: [n; 16],
        name: format!("Guest {n}"),
        colour: n.into(),
        seen: 0,
    }
}

fn change(n: u8) -> Change {
    Change {
        id: [n; 16],
        author: [3; 16],
        bytes: vec![n; 64],
    }
}
fn room() -> Room {
    Room {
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
        Self {
            client: Client::connect(config),
            changes: vec![],
            events: vec![],
        }
    }
    fn join(address: SocketAddr, n: u8) -> Self {
        let mut guest = Self::new(config(address, n));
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
    let mut a = Guest::join(addr, 1);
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
    let original = a.changes.iter().find(|(_, c)| c.id == [2; 16]).unwrap().0;
    b.client
        .send(Change {
            bytes: vec![55],
            ..change(2)
        })
        .unwrap();
    b.wait(|e| matches!(e,Event::Acknowledged{id,number} if *id==[2;16] && *number==original));
    a.client.send(change(222)).unwrap();
    b.history(25);
    let mut back = Guest::new(ClientConfig {
        seen: 24,
        ..config(addr, 3)
    });
    back.history(1);
    assert_eq!(back.changes, vec![(25, change(222))]);
    let mut other = Guest::new(ClientConfig {
        project: [5; 16],
        ..config(addr, 5)
    });
    other.client.send(change(222)).unwrap();
    other.history(1);
    assert_eq!(other.changes, vec![(1, change(222))]);
}

#[test]
fn restart_recovers_a_torn_tail_and_remembers_ids_and_secret() {
    let temp = Temp::new();
    let server = temp.server();
    let mut guest = Guest::join(server.address(), 1);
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
    let mut a = Guest::join(addr, 1);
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
            .set_room(Room {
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
    let second = Room {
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

fn raw(addr: SocketAddr) -> TcpStream {
    let mut socket = TcpStream::connect(addr).unwrap();
    socket.set_write_timeout(Some(LIMIT)).unwrap();
    socket.write_all(wire::PREFACE).unwrap();
    wire::write(
        &socket,
        &Hello {
            project: [1; 16],
            secret: [2; 32],
            person: Person {
                id: [9; 16],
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
    wire::read(socket, wire::FRAME_LIMIT, Instant::now() + LIMIT).unwrap()
}

#[test]
fn bad_version_garbage_and_oversized_input_are_isolated() {
    let temp = Temp::new();
    let server = temp.server();
    let addr = server.address();
    let mut a = Guest::join(addr, 1);
    let mut bad = TcpStream::connect(addr).unwrap();
    bad.write_all(b"MOSS\0\x02").unwrap();
    assert!(matches!(reply(&bad),Reply::Refused(s) if s.contains("version")));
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
    let mut a = Guest::join(server.address(), 1);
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
    let mut a = Guest::join(addr, 1);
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
                loop {
                    let Ok(reply) =
                        wire::read::<Reply>(&upstream, wire::FRAME_LIMIT, Instant::now() + LIMIT)
                    else {
                        assert!(matches!(cut, Cut::None), "disconnected before planned cut");
                        break;
                    };
                    let candidate = match cut {
                        Cut::Welcome => matches!(reply, Reply::Welcome),
                        Cut::Ack => matches!(reply, Reply::Ack(..)),
                        Cut::Upload => matches!(reply,Reply::Resume(_,n) if n>0),
                        Cut::Download => matches!(reply, Reply::Chunk { .. }),
                        Cut::None => false,
                    };
                    thread::sleep(Duration::from_micros((random() % 900) as u64));
                    if candidate && (skip == 0 || matches!(cut, Cut::Welcome)) {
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
    let mut b = Guest::join(server.address(), 2);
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
            let mut ids: Vec<_> = b.changes.iter().map(|(_, c)| c.id[0]).collect();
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
            let mut a = Guest::join(addr, 1);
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
                let first = if uploading { 0 } else { 1 };
                assert_eq!(
                    progress,
                    (first..=9)
                        .map(|n| n * CHUNK_SIZE as u64)
                        .collect::<Vec<_>>()
                );
            }
        },
    );
}

#[test]
fn clock_uses_the_fastest_ping_even_with_a_delayed_return_path() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut guest = Guest::new(config(listener.local_addr().unwrap(), 1));
    let (socket, _) = listener.accept().unwrap();
    socket.set_nodelay(true).unwrap();
    let deadline = Instant::now() + LIMIT;
    wire::read_exact(&socket, &mut [0; 6], deadline).unwrap();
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
        assert!((guest.client.server_time_us() - wire::now() - offset).abs() < 30_000);
    }
}

#[test]
fn a_live_client_rejoins_after_restart_and_drains_offline_work() {
    let temp = Temp::new();
    let server = temp.server();
    let addr = server.address();
    let mut a = Guest::join(addr, 1);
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
    let a = Guest::join(addr, 1);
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
    let (peer, _) = listener.accept().unwrap();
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
    let mut a = Guest::join(server.address(), 1);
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
    let client = Client::connect(config(listener.local_addr().unwrap(), 1));
    let (_socket, _) = listener.accept().unwrap();
    assert!(client.set_room(room()).is_err());
}

fn accept_hello(listener: &TcpListener) -> (TcpStream, Hello) {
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
    let mut preface = [0; 6];
    wire::read_exact(&socket, &mut preface, deadline).unwrap();
    assert_eq!(&preface, wire::PREFACE);
    let hello = wire::read(&socket, 8192, deadline).unwrap();
    (socket, hello)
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
            let mut a = Guest::join(server.address(), 1);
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
    let mut a = Guest::join(server.address(), 1);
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
    let mut a = Guest::join(server.address(), 1);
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
    assert!(matches!(t.request(), Some(Ok(Request::Get { .. }))));
    let event = t
        .receive(Reply::Chunk {
            hash,
            total: offset,
            offset,
            bytes: vec![],
        })
        .unwrap();
    assert!(matches!(event, Some(Event::FileError { .. })));
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);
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
    let mut a = Guest::join(server.address(), 1);
    a.client.send(change(1)).unwrap();
    a.history(1);
    drop(a);
    drop(server);
    fs::remove_file(temp.folder().join("key")).unwrap();
    let server = temp.server();
    let mut b = Guest::new(ClientConfig {
        secret: [9; 32],
        ..config(server.address(), 2)
    });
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

#[test]
fn torn_record_prefix_recovers_the_same_sequence() {
    let temp = Temp::new();
    let path = temp.0.join("record");
    let mut log = log::Log::open(&path).unwrap();
    log.append(&[change(1)]).unwrap();
    let n = log.offset(1).unwrap() as usize;
    log.append(&[change(2)]).unwrap();
    drop(log);
    let bytes = fs::read(&path).unwrap();
    for end in [
        n,
        n + 1,
        n + 3,
        n + 4,
        n + 5,
        bytes.len() - 33,
        bytes.len() - 32,
        bytes.len() - 1,
    ] {
        fs::write(&path, &bytes[..end]).unwrap();
        let mut log = log::Log::open(&path).unwrap();
        assert_eq!(log.count(), 1);
        assert_eq!(log.append(&[change(2)]).unwrap(), [2]);
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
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
    let mut a = Guest::join(server.address(), 1);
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
    let mut a = Guest::join(server.address(), 1);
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
fn a_shortened_open_log_must_not_acknowledge_a_hole() {
    let temp = Temp::new();
    let path = temp.0.join("record");
    let mut log = log::Log::open(&path).unwrap();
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
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let client = Client::connect(config(listener.local_addr().unwrap(), 1));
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
    client
        .send(Change {
            bytes: vec![1; MAX_CHANGE],
            ..change(1)
        })
        .unwrap();
    // Read the header and one byte so the writer is sending a large body.
    wire::read_exact(&socket, &mut [0; 5], deadline).unwrap();
    drop(client);
    assert_eq!(
        closed.recv_timeout(Duration::from_secs(1)),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    );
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
    let error = store.put(hash, 5, 0, b"audio".to_vec()).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert!(!store.exists(hash).unwrap());
    stop.store(false, Ordering::Release);
    assert!(matches!(store.offer(hash, 5).unwrap(), Reply::Resume(_, 5)));
    assert!(matches!(
        store.put(hash, 5, 5, vec![]).unwrap(),
        Reply::Uploaded(_)
    ));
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
