use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, thread};

use moss_sync::{CHUNK_SIZE, Change, Client, ClientConfig, Event, Hash, Room, TlsOptions};
use sha2::{Digest, Sha256};

#[path = "../src/isolation.rs"]
mod isolation;

const WAIT: Duration = Duration::from_secs(5);
const LOCAL: &str = "127.0.0.1:0";
const SERVER: &str = env!("CARGO_BIN_EXE_moss-server");

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let root = env::temp_dir().join(format!("moss-{name}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(command: &mut Command) -> (Running, SocketAddr) {
    let mut child = Running(command.stdout(Stdio::piped()).spawn().unwrap());
    let stdout = child.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if let Some(address) = line.unwrap().strip_prefix("Moss listening on ") {
                let _ = tx.send(address.parse::<SocketAddr>().unwrap());
            }
        }
    });
    let address = rx.recv_timeout(WAIT).expect("child did not start");
    assert!(address.ip().is_loopback());
    (child, address)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::ffi::CString;
    use std::fs::Permissions;
    use std::io;
    use std::net::{TcpListener, UdpSocket};
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;

    fn denied<T>(result: io::Result<T>) {
        assert_eq!(
            result.err().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    fn check_thread(root: &Path, peer: SocketAddr, listener: &TcpListener, name: &str) {
        let data = root.join("data");
        let dir = data.join(name);
        let from = dir.join("from");
        let to = dir.join("to");
        fs::create_dir_all(&from).unwrap();
        fs::create_dir(&to).unwrap();
        let path = from.join("part");
        fs::write(&path, b"abc").unwrap();
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"de").unwrap();
        let published = to.join("file");
        fs::rename(path, &published).unwrap();
        file.set_len(4).unwrap();
        file.sync_all().unwrap();
        assert_eq!(fs::read(&published).unwrap(), b"abcd");
        assert_eq!(fs::read_dir(&to).unwrap().count(), 1);
        denied(symlink(&published, dir.join("alias")));
        fs::remove_file(published).unwrap();

        File::open("/dev/urandom")
            .unwrap()
            .read_exact(&mut [0; 16])
            .unwrap();

        for outside in [
            root.join("outside"),
            data.join("../outside"),
            data.join("link"),
        ] {
            let existing = outside.join("existing");
            denied(fs::read(&existing));
            denied(fs::write(outside.join(name), b""));
            denied(fs::read_dir(&outside));
            denied(fs::remove_file(&existing));
            denied(fs::set_permissions(
                &existing,
                Permissions::from_mode(0o600),
            ));
        }
        denied(TcpStream::connect(peer));
        denied(UdpSocket::bind(LOCAL));
        denied(UnixStream::connect(root.join("socket")));
        denied(Command::new("/bin/true").spawn());
        #[cfg(target_arch = "x86_64")]
        {
            // SAFETY: getpid takes no arguments, including in the x32 ABI.
            assert_eq!(unsafe { libc::syscall(libc::SYS_getpid | (1 << 30)) }, -1);
            assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EPERM));
        }

        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut request = [0; 4];
        stream.read_exact(&mut request).unwrap();
        assert_eq!(&request, b"ping");
        stream.write_all(b"pong").unwrap();
    }

    #[track_caller]
    fn eperm(result: libc::c_long) {
        let error = io::Error::last_os_error();
        assert_eq!(result, -1);
        assert_eq!(error.raw_os_error(), Some(libc::EPERM));
    }

    fn check_calls(socket: &TcpListener, peer: SocketAddr, victim: libc::pid_t) {
        let SocketAddr::V4(peer) = peer else {
            panic!("expected IPv4 loopback")
        };
        let address = libc::sockaddr_in {
            sin_family: libc::AF_INET as _,
            sin_port: peer.port().to_be(),
            sin_addr: libc::in_addr {
                s_addr: u32::from_ne_bytes(peer.ip().octets()),
            },
            sin_zero: [0; 8],
        };
        let fd = socket.as_raw_fd();
        // SAFETY: The listener is live. The buffer and IPv4 address remain valid
        // through the call. An empty msghdr has no pointers to dereference.
        unsafe {
            assert_eq!(libc::shutdown(fd, libc::SHUT_RD), 0);
            eperm(libc::sendto(
                fd,
                b"x".as_ptr().cast(),
                1,
                libc::MSG_FASTOPEN,
                (&raw const address).cast(),
                size_of::<libc::sockaddr_in>() as _,
            ) as _);
            let message: libc::msghdr = std::mem::zeroed();
            eperm(libc::sendmsg(fd, &raw const message, 0) as _);
            for request in [0x8901, 0x8902] {
                // FIOSETOWN, SIOCSPGRP
                eperm(libc::ioctl(fd, request, &raw const victim) as _);
            }
        }
        // SAFETY: No sharing flags, child stack or TID pointers. In case of
        // regression a forked child must exit without running any Rust cleanup.
        unsafe {
            let pid = libc::syscall(
                libc::SYS_clone,
                libc::SIGCHLD,
                0usize,
                0usize,
                0usize,
                0usize,
            );
            if pid == 0 {
                libc::_exit(1);
            }
            eperm(pid);
        }
        // SAFETY: Signal zero is a permission check. No limit is changed, and
        // neither the mapping nor the other calls require writable buffers.
        unsafe {
            eperm(libc::kill(victim, 0) as _);
            eperm(libc::syscall(
                libc::SYS_prlimit64,
                victim,
                libc::RLIMIT_NOFILE,
                0usize,
                0usize,
            ));
            eperm(libc::syscall(
                libc::SYS_memfd_create,
                c"test".as_ptr(),
                0u32,
            ));
            eperm(libc::syscall(libc::SYS_inotify_init1, 0u32));
            eperm(libc::mmap(
                std::ptr::null_mut(),
                4096,
                libc::PROT_READ | libc::PROT_EXEC,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            ) as libc::c_long);
        }
    }

    fn restricted_child(root: &Path) {
        let peer = env::var("MOSS_PEER").unwrap().parse().unwrap();
        let victim: libc::pid_t = env::var("MOSS_VICTIM").unwrap().parse().unwrap();
        let listener = TcpListener::bind(LOCAL).unwrap();
        let spare = TcpListener::bind(LOCAL).unwrap();
        let (reader, mut writer) = io::pipe().unwrap();
        isolation::restrict_files(&root.join("data")).unwrap();
        // Check Landlock's TRUNCATE right before seccomp denies truncate too.
        let outside = root.join("outside/existing");
        let path = CString::new(outside.as_os_str().as_bytes()).unwrap();
        // SAFETY: The path is NUL-terminated and lives through the call.
        assert_eq!(unsafe { libc::truncate(path.as_ptr(), 0) }, -1);
        assert_eq!(
            io::Error::last_os_error().kind(),
            io::ErrorKind::PermissionDenied
        );
        isolation::restrict_calls().unwrap();
        check_calls(&spare, peer, victim);

        // SAFETY: The pipe stays open. The target is a disposable child held
        // by the parent, so its PID cannot be reused during the test.
        unsafe {
            let fd = reader.as_raw_fd();
            eperm(libc::fcntl(fd, libc::F_SETOWN, victim) as _);
            eperm(libc::fcntl(fd, 10, libc::SIGKILL) as _); // F_SETSIG
            eperm(libc::fcntl(fd, libc::F_SETFL, libc::O_ASYNC) as _);
        }
        writer.write_all(b"x").unwrap();

        println!("\nMoss listening on {}", listener.local_addr().unwrap());
        thread::scope(|scope| {
            scope.spawn(|| check_thread(root, peer, &listener, "worker"));
            check_thread(root, peer, &listener, "main");
        });
    }

    pub(super) fn check_isolation() {
        if let Some(root) = env::var_os("MOSS_ISOLATION_CHILD") {
            return restricted_child(Path::new(&root));
        }
        let temp = Temp::new("isolation");
        let root = &temp.0;
        fs::create_dir(root.join("data")).unwrap();
        fs::create_dir(root.join("outside")).unwrap();
        fs::write(root.join("outside/existing"), b"private").unwrap();
        symlink("../outside", root.join("data/link")).unwrap();
        let peer = TcpListener::bind(LOCAL).unwrap();
        let _unix = UnixListener::bind(root.join("socket")).unwrap();
        let mut victim = Running(
            Command::new("/bin/cat")
                .stdin(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let (mut child, address) = start(
            Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "isolation_on_all_threads",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env("MOSS_ISOLATION_CHILD", root)
                .env("MOSS_VICTIM", victim.0.id().to_string())
                .env("MOSS_PEER", peer.local_addr().unwrap().to_string()),
        );
        for _ in 0..2 {
            let mut socket = TcpStream::connect_timeout(&address, WAIT).unwrap();
            socket.set_read_timeout(Some(WAIT)).unwrap();
            socket.write_all(b"ping").unwrap();
            let mut reply = [0; 4];
            socket.read_exact(&mut reply).unwrap();
            assert_eq!(&reply, b"pong");
        }
        assert!(child.0.wait().unwrap().success());
        assert!(victim.0.try_wait().unwrap().is_none());
        peer.set_nonblocking(true).unwrap();
        assert_eq!(peer.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn isolation_on_all_threads() {
    linux::check_isolation();
}

fn wait_for(client: &Client, mut done: impl FnMut(&Event) -> bool) {
    let deadline = Instant::now() + WAIT;
    loop {
        for event in client.poll() {
            if done(&event) {
                return;
            }
            match event {
                Event::Disconnected { .. }
                | Event::Refused { .. }
                | Event::ChangesPaused { .. }
                | Event::FileError { .. } => panic!("{event:?}"),
                _ => {}
            }
        }
        assert!(Instant::now() < deadline, "missing server reply");
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn standalone_server_checks_and_syncs() {
    let temp = Temp::new("standalone");
    let root = &temp.0;
    let key = root.join("key");
    fs::write(&key, "12".repeat(32)).unwrap();
    let launch = || {
        start(
            Command::new(SERVER)
                .arg(root.join("data"))
                .args([LOCAL, "--key-file"])
                .arg(&key)
                .args([
                    "--reserve-gb",
                    "1",
                    "--project-changes",
                    "1",
                    "--project-connections",
                    "2",
                ]),
        )
    };
    let (server, address) = launch();
    assert!(
        Command::new(SERVER)
            .arg("--check")
            .arg(address.to_string())
            .status()
            .unwrap()
            .success()
    );

    let mut duplicate = Running(
        Command::new(SERVER)
            .arg(root.join("data"))
            .arg(LOCAL)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + WAIT;
    let status = loop {
        if let Some(status) = duplicate.0.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "second server did not exit");
        thread::sleep(Duration::from_millis(5));
    };
    assert!(!status.success());
    let error = std::io::read_to_string(duplicate.0.stderr.take().unwrap()).unwrap();
    assert!(
        error.contains("Close the other Moss server using this folder."),
        "{error}"
    );

    let config = |address: SocketAddr, n| ClientConfig {
        address: address.into(),
        tls: TlsOptions::default(),
        key: (n == 1).then_some([0x12; 32]),
        project: [3; 16],
        secret: [4; 32],
        person: [n; 16],
        name: format!("Guest {n}"),
        colour: n.into(),
        seen: 0,
    };
    let change = Change {
        id: [5; 16],
        author: [1; 16],
        bytes: vec![42],
    };
    let audio = b"recording";
    let hash: Hash = Sha256::digest(audio).into();
    let path = root.join("audio");
    fs::write(&path, audio).unwrap();
    let sender = Client::create(config(address, 1));
    sender.send(change.clone()).unwrap();
    sender.upload(hash, path);
    let (mut ack, mut uploaded) = (false, false);
    wait_for(&sender, |event| {
        ack |= *event
            == Event::Acknowledged {
                id: change.id,
                number: 1,
            };
        uploaded |= *event == Event::Uploaded { hash };
        ack && uploaded
    });
    drop(sender);
    drop(server);

    // Simulate a restart with an incomplete record and two partial uploads.
    let folder = root.join("data").join("03".repeat(16));
    let log = folder.join("changes");
    let committed = fs::read(&log).unwrap();
    OpenOptions::new()
        .append(true)
        .open(&log)
        .unwrap()
        .write_all(&[0, 0])
        .unwrap();
    let stale = folder.join("aa".repeat(32)).with_extension("part");
    File::create(&stale)
        .unwrap()
        .set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    let data = vec![7; 2 * CHUNK_SIZE + 11];
    let resumed: Hash = Sha256::digest(&data).into();
    let mut name = String::new();
    for byte in resumed {
        write!(name, "{byte:02x}").unwrap();
    }
    let media = folder.join(name);
    fs::write(media.with_extension("part"), &data[..CHUNK_SIZE]).unwrap();
    fs::write(&media, b"damaged").unwrap();
    let (_server, address) = launch();
    assert!(!stale.exists());
    let mut wrong = config(address, 3);
    wrong.secret = [0; 32];
    let refused = Client::join(wrong);
    wait_for(
        &refused,
        |e| matches!(e, Event::Refused { reason } if reason.contains("invite")),
    );
    let receiver = Client::join(config(address, 2));
    receiver.download(hash, root.join("cache"));
    let (mut history, mut downloaded) = (false, false);
    wait_for(&receiver, |event| {
        match event {
            Event::Changes(changes) => {
                assert_eq!(changes, &[(1, change.clone())]);
                history = true;
            }
            Event::FileReady { path, .. } => {
                assert_eq!(fs::read(path).unwrap(), audio);
                downloaded = true;
            }
            _ => {}
        }
        history && downloaded
    });
    assert_eq!(fs::read(log).unwrap(), committed);

    let sender = Client::join(config(address, 1));
    wait_for(
        &sender,
        |e| matches!(e, Event::People(people) if people.len() == 2),
    );
    let source = root.join("second");
    fs::write(&source, &data).unwrap();
    sender.upload(resumed, &source);
    let mut progress = None;
    wait_for(&sender, |e| {
        if let Event::FileProgress { done, .. } = e {
            progress.get_or_insert(*done);
        }
        *e == Event::Uploaded { hash: resumed }
    });
    assert_eq!(progress, Some(CHUNK_SIZE as u64));
    assert_eq!(fs::read(media).unwrap(), data);

    sender.upload([9; 32], source);
    wait_for(&sender, |e| {
        matches!(e, Event::FileError { hash, reason }
        if *hash == [9; 32] && reason.contains("checksum"))
    });
    assert!(!folder.join("09".repeat(32)).with_extension("part").exists());
    sender
        .send(Change {
            id: [6; 16],
            ..change
        })
        .unwrap();
    wait_for(
        &sender,
        |e| matches!(e, Event::ChangesPaused { reason } if reason.contains("change limit")),
    );

    check_busy_room(address, &sender, &receiver, config(address, 3));
}

fn check_busy_room(address: SocketAddr, sender: &Client, receiver: &Client, extra: ClientConfig) {
    // Exceed both the pending greeting limit and the project connection
    // limit. The two admitted clients must still be able to play together.
    let mut pending = Vec::new();
    for _ in 0..80 {
        pending.push(TcpStream::connect_timeout(&address, WAIT).unwrap());
    }
    let third = Client::join(extra);
    wait_for(
        &third,
        |e| matches!(e, Event::Disconnected {reason} if reason.contains("too many open connections")),
    );
    pending[0].set_read_timeout(Some(WAIT)).unwrap();
    match pending[0].read(&mut [0]) {
        Ok(0) => (),
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => (),
        other => panic!("expected the oldest greeting to be closed, got {other:?}"),
    }
    let play = Room {
        controller: [1; 16],
        playing: true,
        beat: 2.0,
        server_time_us: sender.server_time_us(),
        bpm: 120.0,
        cycle: Some((1.0, 5.0)),
        number: 1,
    };
    sender.set_room(play).unwrap();
    wait_for(receiver, |e| *e == Event::Room(play));
    let stop = Room {
        playing: false,
        controller: [2; 16],
        number: 2,
        ..play
    };
    receiver.set_room(stop).unwrap();
    wait_for(sender, |e| *e == Event::Room(stop));
}
