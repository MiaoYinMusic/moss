use moss_direct::{Auth, Door, DoorOptions, Lookup};
use moss_sync::{Address, Invite, TlsOptions, check_key};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

fn identity(folder: &Path) -> io::Result<[u8; 32]> {
    let path = folder.join("door.key");
    let mut key = [0; 32];
    if !path.try_exists()? {
        File::open("/dev/urandom")?.read_exact(&mut key)?;
        let tmp = folder.join(format!("door.key.{}.tmp", std::process::id()));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        // Publish only a complete key, without replacing another starter's key.
        let result = (|| {
            file.write_all(&key)?;
            file.sync_all()?;
            match fs::hard_link(&tmp, &path) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
                result => result,
            }
        })();
        fs::remove_file(tmp)?;
        result?;
        File::open(folder)?.sync_all()?;
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() != 32 {
        return Err(io::Error::other(
            "Restore the 32-byte door.key from backup.",
        ));
    }
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.read_exact(&mut key)?;
    Ok(key)
}

// One end of a private duplex pipe per process. After startup there is
// nothing to read until the peer exits, even if it dies by SIGKILL.
fn watch(mut pipe: File, ready: Option<mpsc::Sender<()>>) -> io::Result<()> {
    std::thread::Builder::new()
        .name("Moss peer".into())
        .spawn(move || {
            if let Some(ready) = ready {
                if pipe.read_exact(&mut [0]).is_err() {
                    lost_peer();
                }
                let _ = ready.send(());
            }
            let _ = pipe.read_exact(&mut [0]);
            lost_peer();
        })?;
    Ok(())
}

fn lost_peer() -> ! {
    // SAFETY: Exit the whole process without waiting on log or runtime locks.
    unsafe { libc::_exit(1) }
}

pub fn spawn(folder: &Path, listener: TcpListener, port: u16, lookup: Lookup) -> io::Result<File> {
    let key = identity(folder)?;
    let (mut pipe, child) = UnixStream::pair()?;
    // Use standard descriptors so no extra descriptor needs to survive exec.
    // The child uses stderr for diagnostics and never prints to stdout.
    Command::new(std::env::current_exe()?)
        .arg("--moss-door")
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::from(OwnedFd::from(child)))
        .stdout(Stdio::from(OwnedFd::from(listener)))
        .spawn()?;
    pipe.write_all(&port.to_be_bytes())?;
    pipe.write_all(&[u8::from(matches!(lookup, Lookup::Iroh))])?;
    pipe.write_all(&key)?;
    Ok(File::from(OwnedFd::from(pipe)))
}

pub fn monitor(pipe: File) -> io::Result<mpsc::Receiver<()>> {
    let (ready, rx) = mpsc::channel();
    watch(pipe, Some(ready))?;
    Ok(rx)
}

fn check(server: SocketAddr, auth: &Auth) -> Result<(), String> {
    let address = Address::Local(server);
    let tls = TlsOptions::default();
    match auth {
        Auth::Project { id, secret } => Invite {
            address,
            project: *id,
            secret: *secret,
        }
        .check(&tls),
        Auth::Key(key) => check_key(&address, key, &tls),
    }
    .map_err(|e| e.to_string())
}

pub fn run() -> io::Result<()> {
    let listener = TcpListener::from(io::stdout().as_fd().try_clone_to_owned()?);
    let mut pipe = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut header = [0; 3];
    pipe.read_exact(&mut header)?;
    let server = SocketAddr::from(([127, 0, 0, 1], u16::from_be_bytes([header[0], header[1]])));
    let lookup = if header[2] == 0 {
        Lookup::None
    } else {
        Lookup::Iroh
    };
    let mut key = [0; 32];
    pipe.read_exact(&mut key)?;
    let relay = TcpListener::bind("127.0.0.1:0")?;
    #[cfg(target_os = "linux")]
    super::isolation::restrict_door()
        .map_err(|e| io::Error::other(format!("Cannot isolate the sharing door. {e}")))?;
    watch(pipe.try_clone()?, None)?;
    let door = Door::start_with_relay(
        DoorOptions {
            listener,
            server,
            key,
            lookup,
            check: Box::new(move |auth| check(server, auth)),
        },
        relay,
    )?;
    pipe.write_all(&[1])?;
    Err(door.wait())
}

pub fn wait_ready(rx: mpsc::Receiver<()>) -> io::Result<()> {
    rx.recv_timeout(Duration::from_secs(16))
        .map_err(|_| io::Error::other("The door did not start. Check loopback access."))
}
