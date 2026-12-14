use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{self, Seek, SeekFrom, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::log::{self, Log};
use crate::wire::{self, Hello, Reply, Request, SILENCE, invalid};
use crate::{Id, MAX_CHANGE, MAX_NAME, MAX_STATUS, Person, Room, files, hex};

const QUEUE: usize = 32;

/// Changes that are written together. Their acknowledgements have to fit into the
/// queue of the client.
const BATCH: usize = QUEUE / 2;

pub struct Server {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Pass a port (including 0) for loopback, or an explicit IP:port.
    pub fn start(folder: impl AsRef<Path>, address: impl ToString) -> io::Result<Self> {
        let address = address.to_string();
        let address = match address.parse::<u16>() {
            Ok(port) => SocketAddr::from(([127, 0, 0, 1], port)),
            Err(_) => address
                .parse()
                .map_err(|_| invalid("Use a port or an IP address and port."))?,
        };
        let listener = TcpListener::bind(address)?;
        let address = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let root = folder.as_ref().to_owned();
        fs::create_dir_all(&root)?;
        let guard = File::create(root.join("server.lock"))?;
        guard
            .try_lock()
            .map_err(|_| io::Error::other("Close the other Moss server using this folder."))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = thread::Builder::new()
            .name("Moss server".into())
            .spawn(move || {
                let _guard = guard;
                let projects = Projects {
                    root,
                    stop: stopping,
                    ..Projects::default()
                };
                accept(listener, &projects);
            })?;
        Ok(Self {
            address,
            stop,
            thread: Some(thread),
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

fn accept(listener: TcpListener, projects: &Projects) {
    thread::scope(|scope| {
        let mut clients: Vec<(Arc<TcpStream>, thread::ScopedJoinHandle<'_, ()>)> = Vec::new();
        while !projects.stop.load(Ordering::Acquire) {
            let Ok((socket, _)) = listener.accept() else {
                thread::park_timeout(Duration::from_millis(5));
                continue;
            };
            clients.retain(|(_, thread)| !thread.is_finished());
            if clients.len() >= wire::MAX_CLIENTS {
                continue;
            }
            let socket = Arc::new(socket);
            let connection = socket.clone();
            if let Ok(handle) = thread::Builder::new().spawn_scoped(scope, move || {
                let _ = serve(&connection, projects);
                let _ = connection.shutdown(Shutdown::Both);
            }) {
                clients.push((socket, handle));
            }
        }
        for (socket, _) in clients {
            let _ = socket.shutdown(Shutdown::Both);
        }
    });
}

type ProjectSlot = Arc<Mutex<Option<Arc<Project>>>>;

#[derive(Default)]
struct Projects {
    root: PathBuf,
    stop: Arc<AtomicBool>,
    entries: Mutex<HashMap<Id, ProjectSlot>>,
}

impl Projects {
    fn get(&self, hello: &Hello) -> io::Result<Option<Arc<Project>>> {
        // Opening a long history must not stall joins to other projects.
        let mut entries = self.entries.lock().expect("project registry");
        // Bound the number of idle log handles and indexes. Never evict a
        // slot that another thread is opening or a connected client uses.
        if entries.len() >= 64 && !entries.contains_key(&hello.project) {
            entries.retain(|_, slot| {
                Arc::strong_count(slot) > 1
                    || slot
                        .lock()
                        .expect("project slot")
                        .as_ref()
                        .is_some_and(|p| Arc::strong_count(p) > 1)
            });
        }
        let slot = entries.entry(hello.project).or_default().clone();
        drop(entries);
        let mut entry = slot.lock().expect("project slot");
        let key: [u8; 32] = Sha256::digest(hello.secret).into();
        if entry.is_none() {
            let folder = self.root.join(hex(&hello.project));

            let path = folder.join("key");
            let stored = match fs::read(&path) {
                Ok(bytes) => bytes
                    .try_into()
                    .map_err(|_| invalid("Damaged project key. Restore the server backup."))?,
                Err(e) if e.kind() == io::ErrorKind::NotFound && hello.seen == 0 => {
                    // A lost key must never let a new invite claim old files.
                    fs::create_dir_all(&folder)?;
                    if fs::read_dir(&folder)?
                        .any(|entry| !entry.is_ok_and(|e| e.file_name() == "key.tmp"))
                    {
                        return Ok(None);
                    }
                    let temp = folder.join("key.tmp");
                    let mut file = File::create(&temp)?;
                    file.write_all(&key)?;
                    file.sync_all()?;
                    fs::rename(temp, path)?;
                    key
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e),
            };
            if !same_key(&stored, &key) {
                return Ok(None);
            }
            let log = Log::open(&folder.join("changes"))?;
            *entry = Some(Arc::new(Project {
                key: stored,
                published: AtomicU64::new(log.count()),
                log: Mutex::new(log),
                files: files::Store::new(folder.clone(), self.stop.clone()),
                folder,
                live: Mutex::default(),
            }));
        }
        Ok(entry
            .as_ref()
            .filter(|project| same_key(&project.key, &key))
            .cloned())
    }
}

fn same_key(a: &[u8; 32], b: &[u8; 32]) -> bool {
    // Keep all 32 comparisons even when an earlier byte differs.
    let mut diff = 0;
    for i in 0..32 {
        diff |= std::hint::black_box(a[i] ^ b[i]);
    }
    std::hint::black_box(diff) == 0
}

struct Project {
    key: [u8; 32],
    folder: PathBuf,
    log: Mutex<Log>,
    published: AtomicU64,
    files: files::Store,
    live: Mutex<Live>,
}

#[derive(Default)]
struct Live {
    room: Option<Room>,
    peers: Vec<Peer>,
}

// Only one wake-up needs to be pending, even if the log grows by
// thousands of changes while this peer is catching up.
type Messages = Arc<Mutex<VecDeque<Arc<Reply>>>>;

#[derive(Clone)]
struct Outbox {
    messages: Messages,
    wake: mpsc::SyncSender<()>,
}

impl Outbox {
    fn push(&self, message: Arc<Reply>) -> io::Result<()> {
        let mut queue = self.messages.lock().expect("outbox");
        // A burst of cursor or transport updates must not evict a healthy
        // peer. Replace stale snapshots under pressure, never an ack.
        if queue.len() >= QUEUE / 2 {
            queue.retain(|old| {
                !matches!(
                    (&**old, &*message),
                    (Reply::People(_), Reply::People(_)) | (Reply::Room(_), Reply::Room(_))
                )
            });
        }
        if queue.len() >= QUEUE {
            return Err(invalid("Client stopped reading."));
        }
        queue.push_back(message);
        drop(queue);
        let _ = self.wake.try_send(());
        Ok(())
    }
}

struct Peer {
    person: Person,
    socket: Arc<TcpStream>,
    tx: Outbox,
}

impl Live {
    fn broadcast(&self, message: Reply) {
        let message = Arc::new(message);
        for peer in &self.peers {
            if peer.tx.push(message.clone()).is_err() {
                let _ = peer.socket.shutdown(Shutdown::Both);
            }
        }
    }

    fn presence(&self) {
        // One row per person. Keep every connection subscribed and fall
        // back to its previous status if the most active copy leaves.
        let mut people = BTreeMap::new();
        for peer in &self.peers {
            people.insert(peer.person.id, &peer.person);
        }
        self.broadcast(Reply::People(people.into_values().cloned().collect()));
    }
}

fn refuse(socket: &TcpStream, reason: &str) -> io::Result<()> {
    wire::write(socket, &Reply::Refused(reason.into()))
}

fn serve(socket: &Arc<TcpStream>, projects: &Projects) -> io::Result<()> {
    // Accepted sockets can inherit O_NONBLOCK on macOS.
    socket.set_nonblocking(false)?;
    socket.set_nodelay(true)?;
    socket.set_write_timeout(Some(SILENCE))?;
    let deadline = Instant::now() + SILENCE;
    let mut preface = [0; 6];
    wire::read_exact(socket, &mut preface, deadline)?;
    if &preface != wire::PREFACE {
        return refuse(
            socket,
            "Incompatible Moss protocol version. Update Moss on both computers.",
        );
    }
    let hello: Hello = wire::read(socket, MAX_NAME + MAX_STATUS + 128, deadline)?;
    if hello.person.name.len() > MAX_NAME || hello.person.status.len() > MAX_STATUS {
        return refuse(socket, "Shorten the name or status and reconnect.");
    }
    let Some(project) = projects.get(&hello)? else {
        return refuse(socket, "Cannot join. Check the invite and try again.");
    };
    let Some(offset) = project.log.lock().expect("change log").offset(hello.seen) else {
        return refuse(
            socket,
            "The server is missing changes. Check the project and server backup.",
        );
    };
    let mut file = File::open(project.folder.join("changes"))?;
    file.seek(SeekFrom::Start(offset))?;
    let (wake, rx) = mpsc::sync_channel(1);
    let messages = Messages::default();
    let tx = Outbox {
        messages: messages.clone(),
        wake,
    };
    wire::write(socket, &Reply::Welcome)?;
    let id = hello.person.id;
    {
        let mut live = project.live.lock().expect("room");
        if let Some(room) = live.room {
            enqueue(&tx, Reply::Room(room))?;
        }
        live.peers.push(Peer {
            person: hello.person,
            socket: socket.clone(),
            tx: tx.clone(),
        });
        live.presence();
    }
    thread::scope(|scope| {
        let writer = thread::Builder::new().spawn_scoped(scope, || {
            let _ = write_loop(socket, &project, file, hello.seen, messages, rx);
            let _ = socket.shutdown(Shutdown::Both);
        });
        if writer.is_ok() {
            let _ = read_loop(socket, id, &project, &tx);
        }
        let _ = socket.shutdown(Shutdown::Both);
        let mut live = project.live.lock().expect("room");
        live.peers.retain(|p| !Arc::ptr_eq(&p.socket, socket));
        live.presence();
        drop(tx);
    });
    Ok(())
}

fn enqueue(tx: &Outbox, reply: Reply) -> io::Result<()> {
    tx.push(Arc::new(reply))
}

fn write_loop(
    socket: &TcpStream,
    project: &Project,
    mut file: File,
    mut seen: u64,
    messages: Messages,
    rx: mpsc::Receiver<()>,
) -> io::Result<()> {
    loop {
        let message = messages.lock().expect("outbox").pop_front();
        if let Some(reply) = &message {
            wire::write(socket, reply.as_ref())?;
        }
        if seen < project.published.load(Ordering::Acquire) {
            seen += 1;
            wire::write(socket, &Reply::Change(seen, log::read(&mut file)?))?;
        } else if message.is_none() && rx.recv().is_err() {
            return Ok(());
        }
    }
}

fn read_loop(socket: &Arc<TcpStream>, id: Id, project: &Project, tx: &Outbox) -> io::Result<()> {
    let mut upload = None;
    let mut reader = wire::Reader::new(socket);
    let mut read_already = None;
    loop {
        let request = match read_already.take() {
            Some(request) => request,
            None => reader.read(wire::FRAME_LIMIT, Instant::now() + SILENCE)?,
        };
        match request {
            Request::Ping { t0 } => enqueue(
                tx,
                Reply::Pong {
                    t0,
                    time: wire::now(),
                },
            )?,
            Request::Send(change) if change.bytes.len() <= MAX_CHANGE => {
                let mut changes = vec![change];
                // Those that have arrived while the disk was busy go along. Otherwise
                // a project that has just been shared takes seconds.
                while changes.len() < BATCH
                    && let Some(request) = reader.next(wire::FRAME_LIMIT)?
                {
                    match request {
                        Request::Send(change) if change.bytes.len() <= MAX_CHANGE => {
                            changes.push(change);
                        }
                        other => {
                            read_already = Some(other);
                            break;
                        }
                    }
                }
                let numbers = {
                    let mut log = project.log.lock().expect("change log");
                    let numbers = log.append(&changes)?;
                    project.published.store(log.count(), Ordering::Release);
                    numbers
                };
                for peer in &project.live.lock().expect("room").peers {
                    let _ = peer.tx.wake.try_send(());
                }
                for (change, number) in changes.iter().zip(numbers) {
                    enqueue(tx, Reply::Ack(change.id, number))?;
                }
            }
            Request::Status(status) if status.len() <= MAX_STATUS => {
                let mut live = project.live.lock().expect("room");
                if let Some(index) = live
                    .peers
                    .iter()
                    .position(|p| Arc::ptr_eq(&p.socket, socket))
                {
                    let mut peer = live.peers.remove(index);
                    peer.person.status = status;
                    live.peers.push(peer);
                    live.presence();
                }
            }
            Request::Room(mut room) if room.valid() => {
                let mut live = project.live.lock().expect("room");
                room.number = live.room.map_or(1, |last| last.number + 1);
                room.controller = id;
                live.room = Some(room);
                live.broadcast(Reply::Room(room));
            }
            Request::Offer { hash, total } => {
                let reply = project.files.offer(hash, total)?;
                upload = match reply {
                    Reply::Resume(_, offset) => Some((hash, total, offset)),
                    _ => None,
                };
                enqueue(tx, reply)?;
            }
            Request::Put {
                hash,
                total,
                offset,
                bytes,
            } => {
                if upload.take() != Some((hash, total, offset)) {
                    return Err(invalid("Request the current upload offset first."));
                }
                let reply = project.files.put(hash, total, offset, bytes)?;
                if let Reply::Resume(_, next) = reply {
                    upload = Some((hash, total, next));
                }
                if matches!(reply, Reply::Uploaded(_)) {
                    project
                        .live
                        .lock()
                        .expect("room")
                        .broadcast(Reply::Available(hash));
                }
                enqueue(tx, reply)?;
            }
            Request::Get { hash, offset } => {
                let reply = project.files.get(hash, offset)?;
                let missing = matches!(reply, Reply::Missing(_));
                enqueue(tx, reply)?;
                // A rename and broadcast could have raced the Missing reply.
                if missing && project.files.exists(hash)? {
                    enqueue(tx, Reply::Available(hash))?;
                }
            }
            _ => return Err(invalid("Invalid room, status or change.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Change;

    #[test]
    fn what_arrives_together_waits_for_the_disk_once() {
        let root = std::env::temp_dir().join(format!("moss-batch-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let hello = Hello {
            project: [1; 16],
            secret: [2; 32],
            person: Person {
                id: [3; 16],
                name: "Guest".into(),
                colour: 1,
                status: Vec::new(),
            },
            seen: 0,
        };
        let change = |n: u8| Change {
            id: [n; 16],
            author: [3; 16],
            bytes: vec![n; 64],
        };
        socket.write_all(wire::PREFACE).unwrap();
        wire::write(&socket, &hello).unwrap();
        // The fifth is sent twice, as after a reconnect.
        let sent = [1, 2, 3, 4, 5, 5, 6, 7, 8];
        for n in sent {
            wire::write(&socket, &Request::Send(change(n))).unwrap();
        }
        wire::write(&socket, &Request::Ping { t0: 42 }).unwrap();
        wire::write(&socket, &Request::Send(change(9))).unwrap();

        // All of it is there before the server looks.
        let projects = Projects {
            root: root.clone(),
            ..Projects::default()
        };
        let (accepted, _) = listener.accept().unwrap();
        thread::scope(|scope| {
            scope.spawn(|| serve(&Arc::new(accepted), &projects));
            let (mut acks, mut history, mut pong_after) = (Vec::new(), Vec::new(), None);
            while acks.len() < 10 || history.len() < 9 {
                let deadline = Instant::now() + Duration::from_secs(3);
                match wire::read(&socket, wire::FRAME_LIMIT, deadline).unwrap() {
                    Reply::Ack(id, number) => acks.push((id[0], number)),
                    Reply::Change(number, change) => history.push((change.id[0], number)),
                    Reply::Pong { t0: 42, .. } => pong_after = Some(acks.len()),
                    _ => {}
                }
            }
            let expected = sent.map(|n| (n, u64::from(n)));
            assert_eq!(acks[..9], expected);
            assert_eq!((acks[9], pong_after), ((9, 9), Some(9)));
            assert_eq!(
                history,
                [1, 2, 3, 4, 5, 6, 7, 8, 9].map(|n| (n, u64::from(n)))
            );
            let _ = socket.shutdown(Shutdown::Both);
        });
        let project = projects.get(&hello).unwrap().unwrap();
        assert!(project.log.lock().unwrap().syncs <= 3);
        fs::remove_dir_all(root).unwrap();
    }
}
