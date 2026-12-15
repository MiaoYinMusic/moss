#![cfg(target_os = "linux")]

use std::ffi::CString;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, thread};

use moss_sync::{Change, Client, ClientConfig, Event, Hash, TlsOptions};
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
    fs::remove_dir_all(dir).unwrap();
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
        // Opening for writing would also test WRITE_FILE. Test TRUNCATE alone.
        let path = CString::new(existing.as_os_str().as_bytes()).unwrap();
        // SAFETY: The path is NUL-terminated and lives through the call.
        assert_eq!(unsafe { libc::truncate(path.as_ptr(), 0) }, -1);
        assert_eq!(
            io::Error::last_os_error().kind(),
            io::ErrorKind::PermissionDenied
        );
    }
    denied(TcpStream::connect(peer));
    denied(UdpSocket::bind(LOCAL));
    denied(UnixStream::connect(root.join("socket")));
    denied(Command::new("/bin/true").spawn());
    // SAFETY: Signal zero only checks permission. It sends no signal.
    assert_eq!(unsafe { libc::kill(libc::getppid(), 0) }, -1);
    assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EPERM));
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

fn restricted_child(root: &Path) {
    let peer = env::var("MOSS_PEER").unwrap().parse().unwrap();
    isolation::restrict_files(&root.join("data")).unwrap();
    let listener = TcpListener::bind(LOCAL).unwrap();
    thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        let check = |name| check_thread(root, peer, &listener, name);
        let before = scope.spawn(move || {
            rx.recv().unwrap();
            check("before");
        });
        isolation::restrict_calls().unwrap();
        println!("\nMoss listening on {}", listener.local_addr().unwrap());
        tx.send(()).unwrap();
        let after = scope.spawn(move || check("after"));
        check("main");
        before.join().unwrap();
        after.join().unwrap();
    });
}

#[test]
fn isolation_on_all_threads() {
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
    let (mut child, address) = start(
        Command::new(env::current_exe().unwrap())
            .args(["--exact", "isolation_on_all_threads", "--nocapture"])
            .env("MOSS_ISOLATION_CHILD", root)
            .env("MOSS_PEER", peer.local_addr().unwrap().to_string()),
    );
    for _ in 0..3 {
        let mut socket = TcpStream::connect_timeout(&address, WAIT).unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        socket.write_all(b"ping").unwrap();
        let mut reply = [0; 4];
        socket.read_exact(&mut reply).unwrap();
        assert_eq!(&reply, b"pong");
    }
    assert!(child.0.wait().unwrap().success());
}

fn wait_for(client: &Client, mut done: impl FnMut(Event) -> bool) {
    let deadline = Instant::now() + WAIT;
    loop {
        for event in client.poll() {
            match event {
                Event::Disconnected { .. }
                | Event::Refused { .. }
                | Event::ChangesPaused { .. }
                | Event::FileError { .. } => panic!("{event:?}"),
                _ => {}
            }
            if done(event) {
                return;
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
                .args(["--reserve-gb", "1"]),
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
        ack |= event
            == Event::Acknowledged {
                id: change.id,
                number: 1,
            };
        uploaded |= event == Event::Uploaded { hash };
        ack && uploaded
    });
    drop(sender);
    drop(server);

    // Also exercise reopening the lock, disk scan, project key and history.
    let (_server, address) = launch();
    let receiver = Client::join(config(address, 2));
    receiver.download(hash, root.join("cache"));
    let (mut history, mut downloaded) = (false, false);
    wait_for(&receiver, |event| {
        match event {
            Event::Changes(changes) => {
                assert_eq!(changes, vec![(1, change.clone())]);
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
}
