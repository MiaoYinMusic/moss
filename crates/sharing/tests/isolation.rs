//! Check server isolation and child lifetime.

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, thread};

use moss_sharing::{
    CHUNK_SIZE, Change, Client, ClientConfig, Event, Hash, PlaybackCommand, ServerLink, TlsOptions,
    list_sessions,
};
use sha2::{Digest, Sha256};

#[cfg(unix)]
#[path = "../src/tests/closed_folder.rs"]
mod closed_folder;
#[path = "../src/bin/moss-server/isolation.rs"]
mod isolation;
#[path = "../../test-support/changes.rs"]
mod valid_changes;

const WAIT: Duration = Duration::from_secs(60);
const LOCAL: &str = "127.0.0.1:0";
const SERVER: &str = env!("CARGO_BIN_EXE_moss-server");

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let root = env::temp_dir().join(format!("moss-{name}-{}", std::process::id()));
        // An earlier process with the same number may have left one behind.
        let _ = fs::remove_dir_all(&root);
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
        let end = Instant::now() + WAIT;
        while child.0.try_wait().unwrap().is_none() {
            assert!(Instant::now() < end, "child did not exit");
            thread::sleep(Duration::from_millis(2));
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
    let change = edit(5);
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
        matches!(e, Event::FileError { hash, reason, uploading: true }
        if *hash == [9; 32] && reason.contains("checksum"))
    });
    assert!(!folder.join("09".repeat(32)).with_extension("part").exists());
    sender.send(edit(6)).unwrap();
    wait_for(
        &sender,
        |e| matches!(e, Event::ChangesPaused { reason } if reason.contains("change limit")),
    );

    check_call(&sender, &receiver);
    check_busy_room(address, &sender, &receiver, config(address, 3));
}

fn check_call(sender: &Client, receiver: &Client) {
    let voices = [sender, receiver].map(Client::join_voice);
    for voice in &voices {
        voice.set_microphone(true);
    }
    let deadline = Instant::now() + WAIT;
    let wait = || {
        assert!(Instant::now() < deadline, "no call");
        thread::sleep(Duration::from_millis(2));
    };
    while !voices
        .iter()
        .all(|v| v.others().iter().any(|t| t.microphone))
    {
        wait();
    }
    for (speaker, listener) in [(0, 1), (1, 0)] {
        voices[speaker].say(1, vec![7; 90]);
        let heard = loop {
            match voices[listener].hear() {
                Some(heard) => break heard,
                None => wait(),
            }
        };
        assert_eq!((heard.number, heard.packet), (1, vec![7; 90]));
    }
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
    let play = PlaybackCommand {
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
    let stop = PlaybackCommand {
        playing: false,
        controller: [2; 16],
        number: 2,
        ..play
    };
    receiver.set_room(stop).unwrap();
    wait_for(sender, |e| *e == Event::Room(stop));
}

#[cfg(target_os = "linux")]
#[test]
fn door_isolation_on_all_threads() {
    use std::net::{TcpListener, ToSocketAddrs, UdpSocket};
    use std::os::unix::net::{UnixListener, UnixStream};
    if let Some(root) = env::var_os("MOSS_DOOR_ISOLATION") {
        let root = PathBuf::from(root);
        let listener = TcpListener::bind(LOCAL).unwrap();
        let addr = listener.local_addr().unwrap();
        let relay = TcpListener::bind(LOCAL).unwrap();
        let other = TcpListener::bind(LOCAL).unwrap();
        let path = root.join("socket");
        let _unix = UnixListener::bind(&path).unwrap();
        let relay_addr = relay.local_addr().unwrap();
        let restricted = isolation::restrict_door(
            addr.port(),
            relay_addr.port(),
            moss_sharing_network::Lookup::Iroh,
        )
        .unwrap();
        let check = || {
            assert!(fs::read(root.join("song")).is_err());
            assert!(fs::read_dir(&root).is_err());
            assert!(fs::write(root.join("new"), b"x").is_err());
            assert!(fs::write(root.join("song"), b"x").is_err());
            assert!(fs::remove_file(root.join("song")).is_err());
            assert!(Command::new("/bin/true").spawn().is_err());
            // SAFETY: Signal zero only checks permission, and getpid has no arguments.
            assert_eq!(unsafe { libc::kill(libc::getpid(), 0) }, -1);
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::EPERM)
            );
            assert_eq!(
                UnixStream::connect(&path).unwrap_err().raw_os_error(),
                Some(libc::EPERM)
            );
            UnixStream::pair().unwrap();
            assert!(
                ("localhost", 0)
                    .to_socket_addrs()
                    .unwrap()
                    .any(|a| a.ip().is_loopback())
            );
            TcpStream::connect_timeout(&relay_addr, WAIT).unwrap();
            relay.accept().unwrap();
            let result = TcpStream::connect_timeout(&other.local_addr().unwrap(), WAIT);
            // SAFETY: The call takes plain integers and must not return a descriptor.
            let mptcp = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 262) };
            assert_eq!(mptcp, -1);
            if restricted {
                assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::EACCES));
                assert_eq!(
                    TcpListener::bind(LOCAL).unwrap_err().raw_os_error(),
                    Some(libc::EACCES)
                );
            } else {
                result.unwrap();
                other.accept().unwrap();
            }
            let udp = UdpSocket::bind(LOCAL).unwrap();
            udp.send_to(b"x", udp.local_addr().unwrap()).unwrap();
            let mut client = TcpStream::connect_timeout(&addr, WAIT).unwrap();
            client.write_all(b"x").unwrap();
            listener.accept().unwrap().0.read_exact(&mut [0]).unwrap();
        };
        check();
        thread::scope(|s| s.spawn(check).join().unwrap());
        return;
    }
    let temp = Temp::new("door-isolation");
    fs::write(temp.0.join("song"), b"song").unwrap();
    let status = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "door_isolation_on_all_threads",
            "--test-threads=1",
        ])
        .env("MOSS_DOOR_ISOLATION", &temp.0)
        .status()
        .unwrap();
    assert!(status.success());
}

#[cfg(unix)]
#[test]
fn direct_requires_loopback_and_a_valid_identity() {
    let temp = Temp::new("bad-door");
    fs::write(temp.0.join("door.key"), b"short").unwrap();
    for (address, reason) in [("0.0.0.0:0", "loopback"), (LOCAL, "door.key")] {
        let output = Command::new(SERVER)
            .arg(&temp.0)
            .args([address, "--direct", "--direct-lookup", "none"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(reason));
    }
    assert_eq!(fs::read(temp.0.join("door.key")).unwrap(), b"short");
}

#[cfg(unix)]
fn child_pid(parent: u32) -> i32 {
    #[cfg(target_os = "linux")]
    let children = fs::read_to_string(format!("/proc/{parent}/task/{parent}/children")).unwrap();
    #[cfg(not(target_os = "linux"))]
    let children = String::from_utf8(
        Command::new("pgrep")
            .args(["-P", &parent.to_string()])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    children.trim().parse().unwrap()
}

#[cfg(unix)]
fn process_details(pid: i32) -> Vec<u8> {
    #[cfg(target_os = "linux")]
    {
        let mut data = fs::read(format!("/proc/{pid}/cmdline")).unwrap();
        data.extend(fs::read(format!("/proc/{pid}/environ")).unwrap());
        data
    }
    #[cfg(not(target_os = "linux"))]
    {
        let result = Command::new("ps")
            .args(["eww", "-p", &pid.to_string(), "-o", "command="])
            .output()
            .unwrap();
        assert!(result.status.success());
        result.stdout
    }
}

#[cfg(unix)]
#[test]
fn direct_peers_die_together_and_keep_their_keys_private() {
    use moss_sharing_network::{Auth, Welcome, request, response};
    use std::os::unix::fs::PermissionsExt;
    let temp = Temp::new("door-pair");
    let key = temp.0.join("key");
    let folder = temp.0.join("songs");
    fs::write(&key, "ab".repeat(32)).unwrap();
    let mut previous = None;
    for kill_parent in [false, true] {
        let (mut parent, addr) = start(
            Command::new(SERVER)
                .arg(&folder)
                .args([LOCAL, "--direct", "--direct-lookup", "none", "--key-file"])
                .arg(&key)
                .stderr(Stdio::piped()),
        );
        let pid = child_pid(parent.0.id());
        let path = folder.join("door.key");
        let bytes = fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 32);
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        if let Some(old) = previous.replace(bytes.clone()) {
            assert!(bytes == old);
        }
        let private = |data: &[u8]| {
            let text = String::from_utf8_lossy(data).to_lowercase();
            assert!(!text.contains(&"ab".repeat(32)));
            assert!(!text.contains(&"ba".repeat(32)));
            let mut hex = String::new();
            for b in &bytes {
                write!(hex, "{b:02x}").unwrap();
            }
            assert!(!text.contains(&hex));
            assert!(!data.windows(32).any(|part| part == bytes));
        };
        private(&process_details(parent.0.id() as i32));
        let child = process_details(pid);
        assert!(String::from_utf8_lossy(&child).contains("--moss-door"));
        private(&child);
        let probe = |auth| {
            let mut client = TcpStream::connect_timeout(&addr, WAIT).unwrap();
            client.set_read_timeout(Some(WAIT)).unwrap();
            client
                .write_all(&request(Some(&auth), "relay.moss.test"))
                .unwrap();
            let mut reply = vec![];
            client.read_to_end(&mut reply).unwrap();
            response(&reply).unwrap()
        };
        assert!(matches!(probe(Auth::Key([0xab; 32])), Welcome::Offer(_)));
        assert!(
            matches!(probe(Auth::Key([0xba;32])), Welcome::Refused(reason) if reason.contains("server key"))
        );
        let project = Auth::Project {
            id: [0; 16],
            secret: [0; 32],
        };
        assert!(matches!(probe(project), Welcome::Refused(reason) if reason.contains("invite")));
        assert!(
            Command::new(SERVER)
                .arg("--check")
                .arg(addr.to_string())
                .output()
                .unwrap()
                .status
                .success()
        );
        // Both share stderr. EOF proves that even an orphaned child has exited.
        let mut log = parent.0.stderr.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut bytes = vec![];
            log.read_to_end(&mut bytes).unwrap();
            tx.send(bytes).unwrap();
        });
        let until = Instant::now() + WAIT;
        if kill_parent {
            parent.0.kill().unwrap();
        } else {
            // SAFETY: This is the sole verified child of our test server.
            assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
        }
        private(
            &rx.recv_timeout(until.saturating_duration_since(Instant::now()))
                .unwrap(),
        );
        loop {
            if let Some(status) = parent.0.try_wait().unwrap() {
                assert!(!status.success());
                break;
            }
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(TcpStream::connect(addr).is_err());
    }
}

/// The lines that the server writes for its owner.
fn log_of(server: &mut Running) -> mpsc::Receiver<String> {
    let mut log = BufReader::new(server.0.stderr.take().unwrap());
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut line = String::new();
        while log.read_line(&mut line).unwrap() > 0 {
            let _ = tx.send(std::mem::take(&mut line));
        }
    });
    rx
}

/// What is broken in the project on the server, and what the reason in the log begins with, or
/// the whole line if nobody is refused.
struct Fault {
    reason: &'static str,
    /// Before the server starts.
    damage: fn(&Path),
    /// Once Ben is there. Nobody gets that far if the project does not open.
    then: Option<fn(&Client, &Path)>,
    /// Only Carl notices, who comes after that and needs the history.
    is_noticed_late: bool,
}

const SOUND: Hash = [0xcd; 32];

/// With the real program, because its owner has nothing but this log.
#[test]
fn the_log_says_why_somebody_is_refused_and_names_nobody() {
    let damaged = "The server is missing part of the project history.";
    // A folder in the place of a file cannot be read, also not by root.
    let folder_for_a_sound: fn(&Path) =
        |project| fs::create_dir(project.join("cd".repeat(32))).unwrap();
    let faults = [
        Fault {
            reason: damaged,
            damage: |project| {
                let path = project.join("changes");
                let mut bytes = fs::read(&path).unwrap();
                bytes[20] ^= 1;
                fs::write(path, bytes).unwrap();
            },
            then: None,
            is_noticed_late: false,
        },
        Fault {
            reason: "The key of this project on the sharing server is damaged.",
            damage: |project| fs::write(project.join("key"), [1; 5]).unwrap(),
            then: None,
            is_noticed_late: false,
        },
        Fault {
            reason: "put 7 bytes of an unfinished change into changes.damaged-1",
            damage: |project| {
                let path = project.join("changes");
                let mut log = fs::OpenOptions::new().append(true).open(path).unwrap();
                log.write_all(&[0, 0, 0, 40, 4, 3, 2]).unwrap();
            },
            then: None,
            is_noticed_late: false,
        },
        Fault {
            reason: "",
            damage: folder_for_a_sound,
            then: Some(|ben, project| ben.download(SOUND, project.join("../../in"))),
            is_noticed_late: false,
        },
        Fault {
            reason: "",
            damage: folder_for_a_sound,
            then: Some(|ben, project| ben.upload(SOUND, project.join("../../sound"))),
            is_noticed_late: false,
        },
        Fault {
            reason: damaged,
            damage: |_| (),
            then: Some(|ben, project| {
                fs::write(project.join("changes"), []).unwrap();
                ben.send(edit(2)).unwrap();
            }),
            is_noticed_late: false,
        },
        Fault {
            reason: damaged,
            damage: |_| (),
            then: Some(|_, project| fs::write(project.join("changes"), []).unwrap()),
            is_noticed_late: true,
        },
        Fault {
            reason: "",
            damage: |_| (),
            then: Some(|_, project| fs::remove_file(project.join("changes")).unwrap()),
            is_noticed_late: true,
        },
    ];
    for (n, fault) in faults.iter().enumerate() {
        let temp = Temp::new(&format!("log-{n}"));
        let data = temp.0.join("data");
        fs::write(temp.0.join("sound"), b"sound").unwrap();
        let guest = |address: SocketAddr, name: &str| ClientConfig {
            address: address.into(),
            tls: TlsOptions::default(),
            key: None,
            project: [3; 16],
            secret: [0xab; 32],
            person: [name.len() as u8; 16],
            name: name.into(),
            colour: 1,
            seen: 0,
        };
        let server = moss_sharing::Server::start(&data, 0).unwrap();
        let anna = Client::create(guest(server.address(), "Anna"));
        anna.send(edit(1)).unwrap();
        wait_for(&anna, |e| matches!(e, Event::Acknowledged { .. }));
        drop((anna, server));
        let project = data.join("03".repeat(16));
        (fault.damage)(&project);

        let (mut server, address) = start(
            Command::new(SERVER)
                .arg(&data)
                .args([LOCAL, "--reserve-gb", "1"])
                .stderr(Stdio::piped()),
        );
        let rx = log_of(&mut server);
        let ben = Client::join(guest(address, "Ben"));
        if let Some(then) = fault.then {
            wait_for(&ben, |e| *e == Event::Connected);
            then(&ben, &project);
        }
        let carl = fault
            .is_noticed_late
            .then(|| Client::join(guest(address, "Carl")));
        let mut lines = Vec::new();
        let is_told = |line: &str| line.contains("refused") || line.contains(" put ");
        while !lines.iter().any(|line: &String| is_told(line)) {
            lines.push(rx.recv_timeout(WAIT).expect("no line in the log"));
        }
        drop((ben, carl, server));
        lines.extend(rx);
        let all = lines.concat();
        // At most one a minute, however often he tries again.
        let told: Vec<_> = all.lines().filter(|line| is_told(line)).collect();
        let [line] = told[..] else {
            panic!("{n}: {all}");
        };
        let reason = line
            .strip_prefix("03030303 refused: ")
            .and_then(|line| line.strip_suffix(" (0 similar refusals omitted)"));
        assert!(
            reason.is_some_and(|reason| match fault.reason {
                // Only what the system says.
                "" => reason.contains(" (os error "),
                expected => reason.starts_with(expected),
            }) || line.strip_prefix("03030303 ") == Some(fault.reason),
            "{n}: {all}"
        );
        let private = [
            &"ab".repeat(32),
            &"cd".repeat(32),
            &"03".repeat(16),
            "Anna",
            "Ben",
            "Carl",
            LOCAL.strip_suffix('0').unwrap(),
            &temp.0.to_string_lossy(),
        ];
        assert!(!private.iter().any(|it| all.contains(it)), "{n}: {all}");
    }
}

#[cfg(unix)]
#[test]
fn a_folder_that_the_server_may_not_read_closes_only_its_own_song() {
    let temp = Temp::new("rights");
    let data = temp.0.join("data");
    fs::write(temp.0.join("key"), "ab".repeat(32)).unwrap();
    let guest = |address: SocketAddr, project| ClientConfig {
        address: address.into(),
        tls: TlsOptions::default(),
        key: Some([0xab; 32]),
        project: [project; 16],
        secret: [4; 32],
        person: [1; 16],
        name: "Anna".into(),
        colour: 1,
        seen: 0,
    };
    let server =
        moss_sharing::Server::start_with_limits(&data, 0, Some([0xab; 32]), u64::MAX, 0).unwrap();
    for project in [3, 4] {
        let anna = Client::create(guest(server.address(), project));
        wait_for(&anna, |e| matches!(e, Event::Listed(None)));
        anna.set_listed(Some(format!("Song {project}"))).unwrap();
        wait_for(&anna, |e| matches!(e, Event::Listed(Some(_))));
        anna.send(edit(project)).unwrap();
        wait_for(&anna, |e| matches!(e, Event::Acknowledged { .. }));
    }
    drop(server);
    let Some(closed) = closed_folder::Closed::new(data.join("03".repeat(16))) else {
        return;
    };

    let (mut server, address) = start(
        Command::new(SERVER)
            .arg(&data)
            .args([LOCAL, "--reserve-gb", "1", "--key-file"])
            .arg(temp.0.join("key"))
            .stderr(Stdio::piped()),
    );
    let log = log_of(&mut server);
    let link = ServerLink {
        address: address.into(),
        key: [0xab; 32],
    };
    let songs = list_sessions(&link, &TlsOptions::default()).unwrap();
    assert_eq!(songs.len(), 1);
    assert_eq!(songs[0].name, "Song 4");
    let ben = Client::join(guest(address, 4));
    wait_for(
        &ben,
        |e| matches!(e, Event::Changes(all) if all[0].1 == edit(4)),
    );

    let carl = Client::join(guest(address, 3));
    wait_for(
        &carl,
        |e| matches!(e, Event::Refused { reason } if reason.starts_with("The sharing server does not have permission")),
    );
    let mut lines = Vec::new();
    let is_told = |line: &String| line.starts_with("03030303 refused: Permission denied");
    while !lines.iter().any(is_told) {
        lines.push(log.recv_timeout(WAIT).expect("no line in the log"));
    }
    // Try Again opens a new connection to the same server.
    drop(closed);
    drop(carl);
    let carl = Client::join(guest(address, 3));
    wait_for(
        &carl,
        |e| matches!(e, Event::Changes(all) if all[0].1 == edit(3)),
    );
    drop((ben, carl, server));
    lines.extend(log);
    let told: Vec<_> = lines.iter().filter(|it| it.contains("space")).collect();
    assert_eq!(
        told,
        [
            "03030303 cannot be read, so its space cannot be counted: Permission denied (os error 13)\n"
        ],
        "{lines:?}"
    );
}

fn edit(n: u8) -> Change {
    let id = u128::from(n).to_be_bytes();
    Change {
        id,
        author: [1; 16],
        bytes: valid_changes::change_bytes(id, n, 64),
    }
}
