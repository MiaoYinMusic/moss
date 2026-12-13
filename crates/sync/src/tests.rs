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
                        Cut::Ack => matches!(reply, Reply::Ack(..)),
                        Cut::Upload => matches!(reply,Reply::Resume(_,n) if n>0),
                        Cut::Download => matches!(reply, Reply::Chunk { .. }),
                        Cut::None => false,
                    };
                    thread::sleep(Duration::from_micros((random() % 900) as u64));
                    if candidate && skip == 0 {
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
