//! The helper speaks MCP. Only this small, versioned protocol crosses the socket.
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(target_os = "macos")]
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::net::Shutdown;
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
#[cfg(unix)]
pub use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering::Relaxed},
};
use std::thread;
use std::time::Duration;

#[cfg(windows)]
#[path = "wire_windows.rs"]
mod system;
#[cfg(windows)]
pub use system::{UnixListener, UnixStream};
#[cfg(windows)]
use system::{check, create_private, inside, lock, peer};

pub const VERSION: u32 = 2;
const SOCKET: &str = "moss.sock";
pub const MAX: usize = 1024 * 1024;
pub const LOST: &str = "The connection to Moss closed. Open the project, check Settings → Agents and look again before editing. Check history before repeating an edit.";
pub const OLD: &str = "The helper and Moss use different versions. Copy the current command from Settings → Agents and restart the client.";

#[derive(Serialize, Deserialize)]
pub enum Request {
    Hello {
        version: u32,
        name: String,
    },
    Call {
        key: u64,
        tool: String,
        args: Value,
        received_ms: u64,
    },
    Cancel(u64),
}

#[derive(Serialize, Deserialize)]
pub enum Reply {
    Ready(u32),
    Progress(u64, u64, String),
    Answer(u64, Result<Value, Value>),
    Closed(String),
}

// Both processes run on this Mac. Convert this to an Instant on receipt.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn clean(name: &str) -> String {
    let plain: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || " ._-".contains(*c))
        .take(40)
        .collect();
    let trimmed = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.is_empty() {
        "Agent".into()
    } else {
        trimmed
    }
}

/// Even a line without a newline cannot grow the buffer past the limit.
pub fn line(reader: &mut impl BufRead, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    loop {
        let part = reader.fill_buf()?;
        if part.is_empty() {
            return Ok((!bytes.is_empty()).then_some(bytes));
        }
        let end = part.iter().position(|b| *b == b'\n');
        let n = end.unwrap_or(part.len());
        if bytes.len() + n > limit {
            reader.skip_until(b'\n')?;
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Message too large. Send smaller requests.",
            ));
        }
        bytes.extend_from_slice(&part[..n]);
        reader.consume(n + usize::from(end.is_some()));
        if end.is_some() {
            return Ok(Some(bytes));
        }
    }
}

pub fn send(writer: &mut impl Write, v: &impl Serialize) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(v)?;
    bytes.push(b'\n');
    writer.write_all(&bytes)?;
    writer.flush()
}

// An exceptionally large read must fail on its own, without losing the
// other calls. Edits check their reports before committing.
fn send_reply(writer: &mut impl Write, answer: &Reply) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(answer)?;
    #[cfg(feature = "drive")]
    crate::drive::marks::keep_out("An agent", &String::from_utf8_lossy(&bytes));
    if bytes.len() > moss_actions::MAX_ANSWER_BYTES {
        match answer {
            Reply::Answer(key, Ok(body) | Err(body)) => {
                let mut error = serde_json::json!({"error":"The answer is too large. Read one track or region at a time."});
                for field in ["offline", "unsent"] {
                    if let Some(value) = body.get(field) {
                        error[field] = value.clone();
                    }
                }
                if let Some(others) = body.get("others") {
                    error["others"] = others.clone();
                    error["names_are_data"] = Value::Bool(true);
                }
                return send(writer, &Reply::Answer(*key, Err(error)));
            }
            Reply::Progress(..) => return Ok(()),
            _ => {}
        }
    }
    bytes.push(b'\n');
    writer.write_all(&bytes)?;
    writer.flush()
}

#[cfg(unix)]
fn uid() -> u32 {
    // SAFETY: geteuid takes no arguments.
    unsafe { libc::geteuid() }
}

#[cfg(unix)]
fn owner(actual: u32) -> io::Result<()> {
    if actual == uid() {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

#[cfg(target_os = "linux")]
fn peer(socket: &UnixStream) -> io::Result<()> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
    };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the connected socket is live, cred is a writable ucred and len
    // holds its size.
    let rc = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    credentials(&cred, len)?;
    socket.set_write_timeout(Some(Duration::from_secs(3)))
}

/// Accepts only a complete credential record naming this effective user.
#[cfg(target_os = "linux")]
fn credentials(cred: &libc::ucred, len: libc::socklen_t) -> io::Result<()> {
    if len as usize != size_of::<libc::ucred>() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    owner(cred.uid)
}

#[cfg(target_os = "macos")]
fn peer(socket: &UnixStream) -> io::Result<()> {
    let (mut user, mut group) = (0, 0);
    // SAFETY: the connected socket is live and both outputs are writable.
    if unsafe { libc::getpeereid(socket.as_raw_fd(), &mut user, &mut group) } != 0 {
        return Err(io::Error::last_os_error());
    }
    owner(user)?;
    socket.set_write_timeout(Some(Duration::from_secs(3)))
}

#[cfg(unix)]
fn create_private(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(dir)
}

#[cfg(unix)]
fn lock(dir: &Path) -> io::Result<File> {
    let lock = File::open(dir)?;
    lock.try_lock()?;
    Ok(lock)
}

#[cfg(unix)]
fn check(path: &Path, socket: bool) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    owner(meta.uid())?;
    let ok = if socket {
        meta.file_type().is_socket() && meta.mode() & 0o777 == 0o600
    } else {
        meta.is_dir() && meta.mode() & 0o777 == 0o700
    };
    if !ok {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

// sun_path holds only 108 bytes. Reach the socket through an open descriptor
// of the verified folder, never by changing a working directory.
#[cfg(target_os = "linux")]
fn inside<T>(folder: &Path, f: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    use std::os::fd::OwnedFd;
    use std::os::unix::fs::OpenOptionsExt;
    let opened = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(folder)?;
    let meta = opened.metadata()?;
    let dir = OwnedFd::from(opened);
    owner(meta.uid())?;
    if !meta.is_dir() || meta.mode() & 0o777 != 0o700 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let path = PathBuf::from(format!("/proc/self/fd/{}/{SOCKET}", dir.as_raw_fd()));
    f(&path)
}

// Darwin's sun_path holds only 104 bytes. Change the calling thread's directory
// just for bind/connect, never the application's working directory.
#[cfg(target_os = "macos")]
fn inside<T>(folder: &Path, f: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    unsafe extern "C" {
        fn pthread_chdir_np(path: *const libc::c_char) -> libc::c_int;
        fn pthread_fchdir_np(fd: libc::c_int) -> libc::c_int;
    }
    let path = CString::new(folder.as_os_str().as_encoded_bytes())?;
    // SAFETY: path is NUL terminated and lives through the call.
    if unsafe { pthread_chdir_np(path.as_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let result = f(Path::new(SOCKET));
    // SAFETY: -1 restores use of the process directory on this thread.
    if unsafe { pthread_fchdir_np(-1) } != 0 {
        return Err(io::Error::last_os_error());
    }
    result
}

pub fn connect(profile: &Path) -> io::Result<UnixStream> {
    let dir = profile.join("Agents");
    check(&dir, false)?;
    check(&dir.join(SOCKET), true)?;
    let socket = inside(&dir, |p| UnixStream::connect(p))?;
    peer(&socket)?;
    Ok(socket)
}

pub struct Server {
    path: PathBuf,
    lock: File,
    listener: UnixListener,
    waiting: Vec<Peer>,
}

impl Drop for Server {
    fn drop(&mut self) {
        if check(&self.path, true).is_ok() {
            let _ = fs::remove_file(&self.path);
        }
        // To close the file is not enough: a program that is just being started has copies of
        // all open files, and with them the lock, until it runs.
        let _ = self.lock.unlock();
    }
}

impl Server {
    pub fn open(profile: &Path) -> io::Result<Self> {
        let dir = profile.join("Agents");
        match create_private(&dir) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        check(&dir, false)?;
        let lock = lock(&dir)?;
        let path = dir.join(SOCKET);
        if path.symlink_metadata().is_ok() {
            check(&path, true)?;
            fs::remove_file(&path)?;
        }
        let listener = inside(&dir, |p| UnixListener::bind(p))?;
        #[cfg(unix)]
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        check(&path, true)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            path,
            lock,
            listener,
            waiting: vec![],
        })
    }
    pub fn accept(&mut self) -> Option<(String, Peer)> {
        if self.waiting.len() < 16
            && let Ok((socket, _)) = self.listener.accept()
            && let Ok(p) = Peer::start(socket)
        {
            self.waiting.push(p);
        }
        self.waiting.retain(Peer::alive);
        for i in 0..self.waiting.len() {
            if let Ok(msg) = self.waiting[i].input.try_recv() {
                let peer = self.waiting.remove(i);
                if let Request::Hello {
                    version: VERSION,
                    name,
                } = msg
                {
                    peer.reply(Reply::Ready(VERSION));
                    return Some((clean(&name), peer));
                }
                peer.reply(Reply::Closed(OLD.into()));
                break;
            }
        }
        None
    }
}

/// Only bounded, nonblocking channel operations on the UI thread.
pub struct Peer {
    pub input: Receiver<Request>,
    output: SyncSender<Reply>,
    open: Arc<AtomicBool>,
    socket: UnixStream,
}
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(Shutdown::Read);
    }
}

impl Peer {
    pub fn alive(&self) -> bool {
        self.open.load(Relaxed)
    }
    pub fn reply(&self, r: Reply) {
        if self.output.try_send(r).is_err() {
            self.open.store(false, Relaxed);
        }
    }
    pub(super) fn start(socket: UnixStream) -> io::Result<Self> {
        // Accepted sockets inherit O_NONBLOCK from the listener on macOS.
        socket.set_nonblocking(false)?;
        peer(&socket)?;
        // A cancellation may follow each of the 16 outstanding calls.
        let (post, input) = mpsc::sync_channel(32);
        let (output, answers) = mpsc::sync_channel(16);
        let open = Arc::new(AtomicBool::new(true));
        let mut reader = BufReader::new(socket.try_clone()?);
        let mut writer = socket.try_clone()?;
        let flag = open.clone();
        thread::Builder::new()
            .name("Agent replies".into())
            .spawn(move || {
                for answer in answers {
                    if send_reply(&mut writer, &answer).is_err() {
                        break;
                    }
                }
                flag.store(false, Relaxed);
                let _ = writer.shutdown(Shutdown::Both);
            })?;
        let flag = open.clone();
        thread::Builder::new()
            .name("Agent requests".into())
            .spawn(move || {
                let _ = reader
                    .get_ref()
                    .set_read_timeout(Some(Duration::from_secs(5)));
                while let Ok(Some(bytes)) = line(&mut reader, MAX + 4096) {
                    let Ok(msg) = serde_json::from_slice(&bytes) else {
                        break;
                    };
                    // Only this dedicated reader waits for space. Dropping the
                    // peer releases it even if the window never ticks again.
                    if post.send(msg).is_err() {
                        break;
                    }
                    let _ = reader.get_ref().set_read_timeout(None);
                }
                flag.store(false, Relaxed);
            })?;
        Ok(Self {
            input,
            output,
            open,
            socket,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::TempFolder;
    use std::io::Cursor;
    #[test]
    fn oversized_lines_do_not_swallow_the_next_call() {
        let mut data = vec![b' '; MAX + 1];
        data.extend_from_slice(b"\n{}\n");
        let mut input = BufReader::with_capacity(4096, Cursor::new(data));
        assert_eq!(
            line(&mut input, MAX).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(line(&mut input, MAX).unwrap().unwrap(), b"{}");
        assert!(line(&mut input, MAX).unwrap().is_none());
    }
    #[test]
    fn an_answer_that_is_too_large_still_tells_what_others_did() {
        let others = serde_json::json!({"rows":[["Ben","Cut",["r1"]]],"more":0});
        let body = serde_json::json!({"text":"x".repeat(moss_actions::MAX_ANSWER_BYTES),"others":others,"offline":true,"unsent":12});
        let mut sent = Vec::new();
        send_reply(&mut sent, &Reply::Answer(4, Ok(body))).unwrap();
        let Ok(Reply::Answer(4, Err(error))) = serde_json::from_slice(&sent) else {
            panic!()
        };
        assert_eq!(
            (&error["others"], &error["names_are_data"]),
            (&others, &true.into())
        );
        assert!(error["error"].as_str().unwrap().contains("too large"));
        assert_eq!(error["offline"], true);
        assert_eq!(error["unsent"], 12);
    }
    #[cfg(feature = "drive")]
    #[test]
    fn a_translation_in_an_answer_is_a_mistake() {
        use crate::drive::marks;
        marks::start(Some("test"));
        let body = serde_json::json!({"undone": "\u{2063}Move Region\u{2064}"});
        send_reply(&mut Vec::new(), &Reply::Answer(1, Ok(body))).unwrap();
        let mistakes = marks::mistakes().join("\n");
        assert!(mistakes.contains("Move Region"), "{mistakes}");
    }

    /// Such a program has a copy of the lock until it runs.
    #[cfg(unix)]
    #[test]
    fn a_closed_folder_can_be_opened_while_a_program_starts() {
        let folder = TempFolder::new("agent");
        let server = Server::open(folder.path()).unwrap();
        let _copy = server.lock.try_clone().unwrap();
        drop(server);
        let again = Server::open(folder.path());
        assert_eq!(again.err().map(|error| error.to_string()), None);
    }

    #[cfg(unix)]
    #[test]
    fn both_ends_check_the_user_and_private_modes() {
        assert!(owner(uid().wrapping_add(1)).is_err());
        let folder = TempFolder::new(&"long".repeat(30));
        let dir = folder.path().join("Agents");
        assert!(connect(folder.path()).is_err());
        let server = Server::open(folder.path()).unwrap();
        assert!(Server::open(folder.path()).is_err());
        let s = connect(folder.path()).unwrap();
        let t = server.listener.accept().unwrap().0;
        peer(&s).unwrap();
        peer(&t).unwrap();
        for (file, mode) in [(&server.path, 0o660), (&dir, 0o755)] {
            let old = file.metadata().unwrap().permissions();
            fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
            assert!(connect(folder.path()).is_err());
            fs::set_permissions(file, old).unwrap();
        }
        drop(server);
        assert!(connect(folder.path()).is_err());
    }

    #[cfg(target_os = "linux")]
    fn mine() -> libc::ucred {
        libc::ucred {
            pid: 1,
            uid: uid(),
            gid: 0,
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn credentials_of_the_wrong_length_are_refused() {
        let full = size_of::<libc::ucred>() as libc::socklen_t;
        assert!(credentials(&mine(), full).is_ok());
        for len in [0, full - 1, full + 1] {
            let refused = credentials(&mine(), len).unwrap_err();
            assert_eq!(
                refused.kind(),
                io::ErrorKind::PermissionDenied,
                "length {len}"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn credentials_of_another_user_are_refused() {
        let full = size_of::<libc::ucred>() as libc::socklen_t;
        assert!(credentials(&mine(), full).is_ok());
        let other = libc::ucred {
            uid: uid().wrapping_add(1),
            ..mine()
        };
        let refused = credentials(&other, full).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn old_helper_gets_a_reason_and_a_client_can_vanish_mid_call() {
        let folder = TempFolder::new("agent");
        let mut server = Server::open(folder.path()).unwrap();
        let mut old = connect(folder.path()).unwrap();
        // macOS refuses this once the other end has closed.
        old.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        send(
            &mut old,
            &Request::Hello {
                version: 0,
                name: "Old".into(),
            },
        )
        .unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            assert!(std::time::Instant::now() < end);
            assert!(server.accept().is_none());
            if server.waiting.is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        let bytes = line(&mut BufReader::new(old), MAX).unwrap().unwrap();
        assert!(matches!(serde_json::from_slice(&bytes),Ok(Reply::Closed(text)) if text==OLD));
        let (a, mut b) = UnixStream::pair().unwrap();
        let p = Peer::start(a).unwrap();
        b.write_all(b"{\"Call\":").unwrap();
        drop(b);
        assert!(p.input.recv_timeout(Duration::from_secs(30)).is_err());
        assert!(!p.alive());
    }
}
