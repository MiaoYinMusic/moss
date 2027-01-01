//! Serve projects and distribute changes.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::change_log::{self, Log};
use crate::storage_limits::{self, Purpose, StorageLimits};
use crate::voice_chat;
use crate::wire::{self, BAD_INVITE, Hello, Reply, Request, invalid};
use crate::{
    Id, ListedSession, MAX_CHANGE, MAX_NAME, MAX_STATUS, Person, PlaybackCommand, file_sync, files,
    hex, valid_listing,
};

const QUEUE: usize = 128;
// Two full download windows. Small control replies have their own count limit.
const OUTBOX_BYTES: usize = 4 * 1024 * 1024;
const PLAYING_FOR: Duration = Duration::from_secs(2);

/// Changes that are written together. Their acknowledgements have to fit into the
/// queue of the client.
const BATCH: usize = QUEUE / 2;

pub struct ProjectLimits {
    pub bytes: u64,
    pub connections: usize,
    pub changes: u64,
}

impl ProjectLimits {
    fn validate(&self) -> io::Result<()> {
        if !(1..wire::MAX_CLIENTS).contains(&self.connections) {
            return Err(invalid(format!(
                "Choose between 1 and {} connections per project.",
                wire::MAX_CLIENTS - 1
            )));
        }
        Ok(())
    }

    fn open(&self, root: &Path, max: u64, reserve: u64) -> io::Result<StorageLimits> {
        let mut space = StorageLimits::open(root, max, reserve, self.bytes)?;
        space.max_changes = self.changes;
        Ok(space)
    }
}

/// Nobody else can serve the folder until this is dropped.
pub struct FolderLock(File);

impl Drop for FolderLock {
    fn drop(&mut self) {
        // To close the file is not enough: a program that is just being started has copies of
        // all open files, and with them the lock, until it runs.
        let _ = self.0.unlock();
    }
}

pub fn lock_folder(root: &Path) -> io::Result<FolderLock> {
    let guard = FolderLock(File::create(root.join("server.lock"))?);
    // Another process with a server for this folder may just be ending.
    let mut tries = 0;
    while guard.0.try_lock().is_err() {
        tries += 1;
        if tries > 20 {
            let error = "Close the other Moss server using this folder.";
            return Err(io::Error::other(error));
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(guard)
}

pub struct Server {
    address: SocketAddr,
    projects: Weak<Projects>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Pass a port (including 0) for loopback, or an explicit IP:port.
    pub fn start(folder: impl AsRef<Path>, address: impl ToString) -> io::Result<Self> {
        Self::start_with_limits(folder, address, None, u64::MAX, 0)
    }

    /// The server inside Moss listens on loopback and serves only projects held open by Moss.
    pub fn start_local(folder: &Path, port: u16) -> io::Result<Self> {
        let address = Self::parse_address(port)?;
        let limits = ProjectLimits {
            bytes: u64::MAX,
            connections: Self::DEFAULT_PROJECT_CONNECTIONS,
            changes: Self::DEFAULT_PROJECT_CHANGES,
        };
        fs::create_dir_all(folder)?;
        Self::start_in(
            folder,
            || bind(address),
            None,
            limits.connections,
            Clients {
                hosted: Some(HashMap::new()),
                ..Clients::default()
            },
            |root| limits.open(root, u64::MAX, 0),
        )
    }

    /// A key restricts creation and enables listing. Each project keeps its own secret.
    pub fn start_with_key(
        folder: impl AsRef<Path>,
        address: impl ToString,
        key: Option<[u8; 32]>,
    ) -> io::Result<Self> {
        Self::start_with_limits(folder, address, key, 50_000_000_000, 5_000_000_000)
    }

    /// Maximum folder size and minimum remaining free space, both in bytes.
    /// Each project gets 10 GB. Passing (u64::MAX, 0) disables all limits and scans.
    pub fn start_with_limits(
        folder: impl AsRef<Path>,
        address: impl ToString,
        key: Option<[u8; 32]>,
        max: u64,
        reserve: u64,
    ) -> io::Result<Self> {
        let project = if max == u64::MAX && reserve == 0 {
            u64::MAX
        } else {
            10_000_000_000
        };
        Self::start_with_project_limit(folder, address, key, max, reserve, project)
    }

    /// Same folder limits, with an explicit per-project allowance in bytes.
    pub fn start_with_project_limit(
        folder: impl AsRef<Path>,
        address: impl ToString,
        key: Option<[u8; 32]>,
        max: u64,
        reserve: u64,
        project: u64,
    ) -> io::Result<Self> {
        Self::start_configured(
            folder,
            address,
            key,
            max,
            reserve,
            project,
            Self::DEFAULT_PROJECT_CONNECTIONS,
        )
    }

    pub const DEFAULT_PROJECT_CONNECTIONS: usize = 8;
    pub const DEFAULT_PROJECT_CHANGES: u64 = 1_000_000;

    /// On a limited server, leave at least one slot for another project.
    pub fn start_configured(
        folder: impl AsRef<Path>,
        address: impl ToString,
        key: Option<[u8; 32]>,
        max: u64,
        reserve: u64,
        project: u64,
        project_connections: usize,
    ) -> io::Result<Self> {
        Self::start_with_quotas(
            folder,
            address,
            key,
            max,
            reserve,
            ProjectLimits {
                bytes: project,
                connections: project_connections,
                changes: Self::DEFAULT_PROJECT_CHANGES,
            },
        )
    }

    /// Folder and free-space limits in bytes, plus per-project allowances.
    pub fn start_with_quotas(
        folder: impl AsRef<Path>,
        address: impl ToString,
        key: Option<[u8; 32]>,
        max: u64,
        reserve: u64,
        project: ProjectLimits,
    ) -> io::Result<Self> {
        project.validate()?;
        let address = Self::parse_address(address)?;
        fs::create_dir_all(&folder)?;
        Self::start_in(
            folder,
            || bind(address),
            key,
            project.connections,
            Clients::default(),
            |root| project.open(root, max, reserve),
        )
    }

    /// A bare port listens on loopback. Never resolve a host name.
    pub fn parse_address(address: impl ToString) -> io::Result<SocketAddr> {
        let address = address.to_string();
        match address.parse::<u16>() {
            Ok(port) => Ok(SocketAddr::from(([127, 0, 0, 1], port))),
            Err(_) => address
                .parse()
                .map_err(|_| invalid("Use a port or an IP address and port.")),
        }
    }

    /// Like start_with_quotas, with an existing folder and a bound listener.
    /// The standalone server can give up the right to bind before starting threads.
    pub fn serve(
        folder: impl AsRef<Path>,
        listener: TcpListener,
        key: Option<[u8; 32]>,
        max: u64,
        reserve: u64,
        project: ProjectLimits,
    ) -> io::Result<Self> {
        project.validate()?;
        Self::start_in(
            folder,
            || Ok(listener),
            key,
            project.connections,
            Clients::default(),
            |root| project.open(root, max, reserve),
        )
    }

    /// Exercise a full history in session tests without writing a million records.
    #[cfg(feature = "test-relay")]
    pub fn start_with_change_limit(
        folder: &Path,
        address: SocketAddr,
        changes: u64,
    ) -> io::Result<Self> {
        Self::start_with_quotas(
            folder,
            address,
            None,
            u64::MAX,
            0,
            ProjectLimits {
                bytes: 10_000_000_000,
                connections: Self::DEFAULT_PROJECT_CONNECTIONS,
                changes,
            },
        )
    }

    fn start_in(
        folder: impl AsRef<Path>,
        listen: impl FnOnce() -> io::Result<TcpListener>,
        key: Option<[u8; 32]>,
        project_connections: usize,
        clients: Clients,
        open_space: impl FnOnce(&Path) -> io::Result<StorageLimits>,
    ) -> io::Result<Self> {
        let root = folder.as_ref().to_owned();
        let guard = lock_folder(&root)?;
        let space = open_space(&root)?;
        space.notices().into_iter().for_each(report);
        let listener = listen()?;
        let address = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let projects = Arc::new(Projects {
            project_connections: space.limited().then_some(project_connections),
            space,
            clients: Mutex::new(clients),
            root,
            key,
            stop: stop.clone(),
            ..Projects::default()
        });
        let weak = Arc::downgrade(&projects);
        let thread = thread::Builder::new()
            .name("Moss server".into())
            .spawn(move || {
                accept(listener, &projects);
                drop(projects);
                drop(guard);
            })?;
        Ok(Self {
            address,
            projects: weak,
            stop,
            thread: Some(thread),
        })
    }

    /// Wait for the accept thread without asking it to stop.
    pub fn wait(mut self) -> thread::Result<()> {
        self.thread.take().expect("running server").join()
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    #[cfg(test)]
    pub fn reasons_in_log(&self) -> Vec<String> {
        let projects = self.projects.upgrade().expect("running server");
        let refusals = projects.refusals.lock().expect("refusals");
        refusals.0.keys().cloned().collect()
    }

    /// How many changes a project has at the moment, if somebody works on it.
    pub fn count_changes(&self, project: Id) -> Option<u64> {
        self.projects.upgrade()?.count_published(project)
    }

    /// Lets clients join this project on the embedded server until its last host drops it.
    pub fn host_project(&self, project: Id) -> io::Result<HostedProject> {
        let projects = self
            .projects
            .upgrade()
            .ok_or(io::ErrorKind::ConnectionAborted)?;
        let mut clients = projects.clients.lock().expect("clients");
        let hosted = clients.hosted.as_mut().ok_or(io::ErrorKind::Unsupported)?;
        *hosted.entry(project).or_default() += 1;
        Ok(HostedProject {
            projects: self.projects.clone(),
            project,
        })
    }

    /// Disconnects everybody from one project, and lets nobody in until the result is
    /// dropped. They try again by themselves. What they have sent is on the disk when this
    /// returns, so it can be compared with a copy that is to go on elsewhere.
    pub fn close_project(&self, project: Id) -> io::Result<ClosedProject> {
        let projects = (self.projects.upgrade()).ok_or(io::ErrorKind::ConnectionAborted)?;
        let mut clients = projects.clients.lock().expect("clients");
        if !clients.closed.insert(project) {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        // From here on, every return opens it again.
        let mut closed = ClosedProject {
            projects: self.projects.clone(),
            project,
            changes: 0,
        };
        clients.hang_up_project(project);
        // Each worker finishes what it is writing, and leaves the list.
        let until = Instant::now() + CLOSING;
        while clients.workers().any(|(_, id)| *id == project) {
            drop(clients);
            if Instant::now() >= until {
                return Err(io::ErrorKind::TimedOut.into());
            }
            thread::sleep(Duration::from_millis(1));
            clients = projects.clients.lock().expect("clients");
        }
        drop(clients);
        closed.changes = projects.count_changes(project)?;
        Ok(closed)
    }
}

/// See [`Server::host_project`].
pub struct HostedProject {
    projects: Weak<Projects>,
    project: Id,
}

impl Drop for HostedProject {
    fn drop(&mut self) {
        let Some(projects) = self.projects.upgrade() else {
            return;
        };
        let mut clients = projects.clients.lock().expect("clients");
        let hosted = clients.hosted.as_mut().expect("embedded server");
        let count = hosted.get_mut(&self.project).expect("hosted project");
        *count -= 1;
        if *count == 0 {
            hosted.remove(&self.project);
            clients.hang_up_project(self.project);
        }
    }
}

/// See [`Server::close_project`].
pub struct ClosedProject {
    projects: Weak<Projects>,
    project: Id,
    changes: u64,
}

impl ClosedProject {
    /// How many changes the server has.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// The project goes on elsewhere. From now on, its invitation is refused here. The
    /// data stays.
    pub fn retire(self) -> io::Result<()> {
        let projects = (self.projects.upgrade()).ok_or(io::ErrorKind::ConnectionAborted)?;
        retire_project(&projects.root, self.project)?;
        // It knows the key.
        let mut registry = projects.registry.lock().expect("project registry");
        registry.entries.remove(&self.project);
        registry.checking.remove(&self.project);
        Ok(())
    }
}

impl Drop for ClosedProject {
    fn drop(&mut self) {
        if let Some(projects) = self.projects.upgrade() {
            let mut clients = projects.clients.lock().expect("clients");
            clients.closed.remove(&self.project);
        }
    }
}

/// As [`ClosedProject::retire`], in the folder of a server that does not run.
pub fn retire_project(root: &Path, project: Id) -> io::Result<()> {
    let folder = root.join(hex(&project));
    let moved = folder.join("key.moved");
    // Without its key, nobody can join it or claim its files.
    match fs::rename(folder.join("key"), &moved) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // A previous attempt may have renamed the key before directory sync failed.
            if !moved.try_exists()? {
                return Ok(());
            }
        }
        Err(e) => return Err(e),
    }
    storage_limits::sync_folder(&folder)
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

/// A program that is just being started has copies of all open files, and with them the port of a
/// server that has stopped, until it runs. Without its port, a server needs new invitations.
fn bind(address: SocketAddr) -> io::Result<TcpListener> {
    let until = Instant::now() + Duration::from_secs(1);
    loop {
        match TcpListener::bind(address) {
            Err(e) if e.kind() == io::ErrorKind::AddrInUse && Instant::now() < until => {
                thread::sleep(Duration::from_millis(10));
            }
            result => return result,
        }
    }
}

const GREETING: Duration = Duration::from_secs(3);
/// How long the workers of a project have to finish what they are writing.
const CLOSING: Duration = Duration::from_secs(1);
const MAX_PENDING: usize = 64;
/// The next one keeps its place, so that there are never too many threads.
const MAX_LEAVING: usize = 8;

#[derive(Default)]
struct Clients {
    pending: VecDeque<Pending>,
    checking: Vec<Arc<TcpStream>>,
    active: Vec<(Arc<TcpStream>, Id)>,
    /// They take no place away from somebody who wants to open a project.
    voices: Vec<(Arc<TcpStream>, Id)>,
    /// Their line has ended, but a file that they have sent is still being checked. That can take
    /// minutes, and they come back at once.
    leaving: Vec<(Arc<TcpStream>, Id)>,
    /// The embedded server needs an open owner copy. Standalone servers serve from disk.
    hosted: Option<HashMap<Id, usize>>,
    /// See [`Server::close_project`].
    closed: HashSet<Id>,
}

struct Pending {
    socket: Arc<TcpStream>,
    ready: bool,
}

impl Clients {
    fn add(&mut self, socket: Arc<TcpStream>) {
        if self.pending.len() >= MAX_PENDING {
            // Preserve arrival order within each stage of the greeting.
            let index = self.pending.iter().position(|p| !p.ready).unwrap_or(0);
            if let Some(oldest) = self.pending.remove(index) {
                wire::hang_up(&oldest.socket);
            }
        }
        self.pending.push_back(Pending {
            socket,
            ready: false,
        });
    }

    fn ready(&mut self, socket: &Arc<TcpStream>) -> io::Result<()> {
        let pending = self
            .pending
            .iter_mut()
            .find(|p| Arc::ptr_eq(&p.socket, socket))
            .ok_or(io::ErrorKind::ConnectionAborted)?;
        pending.ready = true;
        Ok(())
    }

    fn complete(&mut self, socket: &Arc<TcpStream>) -> bool {
        let Some(pos) = self
            .pending
            .iter()
            .position(|p| Arc::ptr_eq(&p.socket, socket))
        else {
            return false;
        };
        self.pending.remove(pos);
        self.checking.push(socket.clone());
        true
    }

    fn admit(
        &mut self,
        socket: &Arc<TcpStream>,
        project: Id,
        limit: Option<usize>,
        voice: bool,
    ) -> io::Result<()> {
        // The text is for the log. A client gets one that it knows.
        let refused = |reason| io::Error::new(io::ErrorKind::ConnectionRefused, reason);
        let pos = self
            .checking
            .iter()
            .position(|s| Arc::ptr_eq(s, socket))
            .ok_or(io::ErrorKind::ConnectionAborted)?;
        if self.closed.contains(&project)
            || self
                .hosted
                .as_ref()
                .is_some_and(|hosted| !hosted.contains_key(&project))
        {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        if voice {
            // Track workers through shutdown. The hub limits calls by live project
            // connections, so both limits still hold during a replacement.
            self.voices.push((socket.clone(), project));
        } else {
            if limit.is_some_and(|max| {
                self.active.iter().filter(|(_, id)| *id == project).count() >= max
            }) {
                return Err(refused(wire::TOO_MANY_CONNECTIONS));
            }
            if self.active.len() >= wire::MAX_CLIENTS {
                return Err(refused(SERVER_BUSY));
            }
            self.active.push((socket.clone(), project));
        }
        self.checking.swap_remove(pos);
        Ok(())
    }

    /// Who is in a project, or can still write into it.
    fn workers(&self) -> impl Iterator<Item = &(Arc<TcpStream>, Id)> {
        (self.active.iter())
            .chain(&self.voices)
            .chain(&self.leaving)
    }

    fn hang_up_project(&self, project: Id) {
        for (socket, id) in self.workers() {
            if *id == project {
                wire::hang_up(socket);
            }
        }
    }

    /// Somebody else can have this place now.
    fn leave(&mut self, socket: &Arc<TcpStream>) {
        if self.leaving.len() < MAX_LEAVING
            && let Some(pos) = (self.active.iter()).position(|(s, _)| Arc::ptr_eq(s, socket))
        {
            let place = self.active.swap_remove(pos);
            self.leaving.push(place);
        }
    }

    fn remove(&mut self, socket: &Arc<TcpStream>) {
        self.pending.retain(|p| !Arc::ptr_eq(&p.socket, socket));
        self.checking.retain(|s| !Arc::ptr_eq(s, socket));
        self.active.retain(|(s, _)| !Arc::ptr_eq(s, socket));
        self.voices.retain(|(s, _)| !Arc::ptr_eq(s, socket));
        self.leaving.retain(|(s, _)| !Arc::ptr_eq(s, socket));
    }
}

fn accept(listener: TcpListener, projects: &Projects) {
    thread::scope(|scope| {
        let mut workers: Vec<thread::ScopedJoinHandle<'_, ()>> = Vec::new();
        let maintenance = projects.space.limited().then(|| {
            scope.spawn(|| {
                while !projects.stop.load(Ordering::Acquire) {
                    thread::park_timeout(Duration::from_secs(60));
                    if !projects.stop.load(Ordering::Acquire) && projects.space.refresh().is_err() {
                        report("Check the server folder and its permissions.".into());
                    }
                    projects.space.notices().into_iter().for_each(report);
                }
            })
        });
        while !projects.stop.load(Ordering::Acquire) {
            let Ok((socket, _)) = listener.accept() else {
                thread::park_timeout(Duration::from_millis(5));
                continue;
            };
            let deadline = Instant::now() + GREETING;
            let socket = Arc::new(socket);
            projects
                .clients
                .lock()
                .expect("clients")
                .add(socket.clone());
            // Eviction wakes a worker, but it may not have returned yet.
            // Bound the actual thread count even during rapid churn.
            workers.retain(|worker| !worker.is_finished());
            while workers.len() >= MAX_PENDING + 2 * wire::MAX_CLIENTS + MAX_LEAVING
                && !projects.stop.load(Ordering::Acquire)
            {
                thread::park_timeout(Duration::from_millis(1));
                workers.retain(|worker| !worker.is_finished());
            }
            let connection = socket.clone();
            match thread::Builder::new().spawn_scoped(scope, move || {
                let _ = serve(&connection, projects, deadline);
                wire::hang_up(&connection);
                projects
                    .clients
                    .lock()
                    .expect("clients")
                    .remove(&connection);
            }) {
                Ok(worker) => workers.push(worker),
                Err(_) => projects.clients.lock().expect("clients").remove(&socket),
            }
        }
        if let Some(maintenance) = maintenance {
            maintenance.thread().unpark();
        }
        let clients = projects.clients.lock().expect("clients");
        for socket in clients
            .pending
            .iter()
            .map(|p| &p.socket)
            .chain(&clients.checking)
            .chain(clients.workers().map(|(s, _)| s))
        {
            wire::hang_up(socket);
        }
    });
}

#[derive(Default)]
struct ProjectSlot {
    key: Mutex<Option<[u8; 32]>>,
    project: Mutex<Option<Arc<Project>>>,
    // Listing presence must not wait for history indexing.
    live: Arc<Mutex<Live>>,
}

#[derive(Default)]
struct Projects {
    project_connections: Option<usize>,
    space: StorageLimits,
    clients: Mutex<Clients>,
    refusals: Mutex<Refusals>,
    key: Option<[u8; 32]>,
    root: PathBuf,
    stop: Arc<AtomicBool>,
    registry: Mutex<Registry>,
    scanning: Mutex<Scan>,
    scan_finished: Condvar,
}

#[derive(Default)]
struct Scan {
    busy: bool,
    waiting: usize,
}

#[derive(Default)]
struct Registry {
    entries: HashMap<Id, Arc<ProjectSlot>>,
    // Concurrent attempts to create the same project must agree on its key.
    checking: HashMap<Id, Weak<ProjectSlot>>,
}

const DAMAGED_KEY: &str = "The key of this project on the sharing server is damaged. Ask the server's owner to restore it from a backup.";
const PROJECT_PERMISSIONS: &str = "The sharing server does not have permission to open this project. Ask the server's owner to check its permissions.";
const NEED_KEY: &str =
    "This server needs its server key to share a new project. Enter it in Settings → Sharing.";
const NO_KEY: &str = "This server has no server key, so it cannot list its sessions. Ask the owner to configure a server key or send a project invitation.";
const SERVER_BUSY: &str = "All connections of this server are in use.";
const LIST_BUSY: &str = "The sharing server is busy listing sessions. Try again in a moment.";
const LIST_ERROR: &str =
    "Cannot list sessions. Ask the owner to check the server folder and its permissions.";

// A lost key must never let a new invite claim old files.
fn unclaimed(folder: &Path) -> io::Result<bool> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(e),
    };
    for entry in entries {
        if entry?.file_name() != "key.tmp" {
            return Ok(false);
        }
    }
    Ok(true)
}

impl ProjectSlot {
    fn authorize(
        &self,
        folder: &Path,
        space: &StorageLimits,
        hello: &Hello,
        admit: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<bool> {
        let mut cached = self.key.lock().expect("project key");
        let path = folder.join("key");
        let key: [u8; 32] = Sha256::digest(hello.secret).into();
        if cached.is_none() {
            match fs::read(&path) {
                Ok(bytes) => {
                    *cached = Some(bytes.try_into().map_err(|_| invalid(DAMAGED_KEY))?);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound && hello.create => {
                    if !unclaimed(folder)? {
                        return Ok(false);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        if cached
            .as_ref()
            .is_some_and(|stored| !same_key(stored, &key))
        {
            return Ok(false);
        }
        // Reserve the connection before creating anything or opening history.
        admit()?;
        if cached.is_none() {
            space.check(key.len() as u64, Purpose::Edits)?;
            fs::create_dir_all(folder)?;
            let temp = folder.join("key.tmp");
            let mut file = File::create(&temp)?;
            space.grow(key.len() as u64, None, || file.write_all(&key))?;
            file_sync::sync(&file)?;
            space.publish(&temp, &path)?;
            *cached = Some(key);
        }
        Ok(true)
    }
}

impl Registry {
    fn candidate(&mut self, id: Id) -> Arc<ProjectSlot> {
        if let Some(slot) = self.entries.get(&id) {
            return slot.clone();
        }
        // Keep only in-flight checks. Failed greetings never occupy a log slot.
        self.checking.retain(|_, slot| slot.strong_count() > 0);
        if let Some(slot) = self.checking.get(&id).and_then(Weak::upgrade) {
            return slot;
        }
        let slot = Arc::new(ProjectSlot::default());
        self.checking.insert(id, Arc::downgrade(&slot));
        slot
    }

    fn admit(&mut self, id: Id, slot: &Arc<ProjectSlot>) {
        if self.checking.remove(&id).is_none() {
            return;
        }
        // Never evict a slot being opened or used by a connected client.
        if self.entries.len() >= 64 {
            self.entries.retain(|_, slot| {
                Arc::strong_count(slot) > 1
                    || slot
                        .project
                        .lock()
                        .expect("project slot")
                        .as_ref()
                        .is_some_and(|p| Arc::strong_count(p) > 1)
            });
        }
        self.entries.insert(id, slot.clone());
    }
}

impl Projects {
    fn accepts_key(&self, hello: &Hello) -> bool {
        self.key.as_ref().is_none_or(|expected| {
            hello
                .key
                .as_ref()
                .is_some_and(|given| same_key(expected, given))
        })
    }

    fn get(
        &self,
        hello: &Hello,
        admit: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<Result<Arc<Project>, &'static str>> {
        // Check creation authority before consulting the project registry.
        // Otherwise an invalid key becomes a project existence probe.
        if hello.create {
            if hello.seen != 0 {
                return Ok(Err(BAD_INVITE));
            }
            if !self.accepts_key(hello) {
                return Ok(Err(NEED_KEY));
            }
        }
        let registry = || self.registry.lock().expect("project registry");
        let slot = registry().candidate(hello.project);
        let space = self.space.project(hello.project);
        let folder = self.root.join(hex(&hello.project));
        if !slot.authorize(&folder, &space, hello, admit)? {
            return Ok(Err(BAD_INVITE));
        }
        registry().admit(hello.project, &slot);
        // Other authenticated joins can reserve their slots even while
        // the first connection is indexing a long history.
        let mut entry = slot.project.lock().expect("project slot");
        if let Some(project) = &*entry {
            return Ok(Ok(project.clone()));
        }
        let log = self.open_log(hello.project)?;
        // Welcome covers the project directory, its key and the new history.
        // Retry both syncs even if the names survived a previous failed attempt.
        space.sync_folder(&folder)?;
        space.sync_folder(&self.root)?;
        let project = Arc::new(Project {
            published: AtomicU64::new(log.count()),
            log: Mutex::new(log),
            listing: Mutex::new(space.clone()),
            files: files::Store::open(folder.clone(), self.stop.clone(), space),
            folder,
            live: slot.live.clone(),
            voice: voice_chat::Hub::default(),
        });
        *entry = Some(project.clone());
        Ok(Ok(project))
    }

    fn count_published(&self, project: Id) -> Option<u64> {
        let registry = self.registry.lock().expect("project registry");
        let slot = registry.entries.get(&project).cloned()?;
        drop(registry);
        let project = slot.project.lock().expect("project slot");
        Some(project.as_ref()?.published.load(Ordering::Acquire))
    }

    /// Only for a project that nobody can open at the moment.
    fn count_changes(&self, project: Id) -> io::Result<u64> {
        if let Some(count) = self.count_published(project) {
            return Ok(count);
        }
        let changes = self.root.join(hex(&project)).join("changes");
        match fs::metadata(&changes) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e),
            Ok(_) => Ok(self.open_log(project)?.count()),
        }
    }

    fn open_log(&self, project: Id) -> io::Result<Log> {
        let path = self.root.join(hex(&project)).join("changes");
        let log = Log::open_in(&path, self.space.project(project))?;
        if let Some(notice) = &log.notice {
            report(format!("{} {notice}", hex(&project[..4])));
        }
        Ok(log)
    }

    fn list(&self, wait: Duration) -> Result<Vec<ListedSession>, &'static str> {
        let mut scan = self.scanning.lock().expect("list sessions");
        // Leave workers free for greetings even during a slow disk scan.
        if scan.busy {
            if scan.waiting >= 8 {
                return Err(LIST_BUSY);
            }
            scan.waiting += 1;
            scan = self
                .scan_finished
                .wait_timeout_while(scan, wait, |scan| scan.busy)
                .expect("list sessions")
                .0;
            scan.waiting -= 1;
            if scan.busy {
                return Err(LIST_BUSY);
            }
        }
        scan.busy = true;
        drop(scan);
        let result = self.scan();
        self.scanning.lock().expect("list sessions").busy = false;
        self.scan_finished.notify_one();
        result.map_err(|_| LIST_ERROR)
    }

    fn scan(&self) -> io::Result<Vec<ListedSession>> {
        let mut newest = BTreeMap::new();
        for entry in fs::read_dir(&self.root)? {
            if self.stop.load(Ordering::Acquire) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let entry = entry?;
            let file_name = entry.file_name();
            let Some(id) = file_name.to_str().and_then(|s| crate::decode::<16>(s).ok()) else {
                continue;
            };
            if file_name != hex(&id).as_str() || !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let folder = entry.path();
            let Ok(Some((secret, name))) = read_listing(&folder) else {
                continue;
            };
            // Never open or repair a log just to find its last edit.
            let Ok(changed) = fs::metadata(folder.join("changes")).and_then(|m| m.modified())
            else {
                continue;
            };
            newest.insert(
                (changed, id),
                ListedSession {
                    project: id,
                    secret,
                    name,
                    people: Vec::new(),
                    changed: changed
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                },
            );
            if newest.len() > wire::MAX_SESSIONS {
                newest.pop_first();
            }
        }
        let mut sessions: Vec<_> = newest.into_values().rev().collect();
        self.add_people(&mut sessions);
        Ok(sessions)
    }

    fn add_people(&self, sessions: &mut [ListedSession]) {
        let rooms: HashMap<_, _> = self
            .registry
            .lock()
            .expect("project registry")
            .entries
            .iter()
            .map(|(id, slot)| (*id, slot.live.clone()))
            .collect();
        for session in sessions {
            if let Some(live) = rooms.get(&session.project) {
                session.people = live
                    .lock()
                    .expect("room")
                    .people()
                    .map(|p| Person {
                        id: p.id,
                        name: p.name.clone(),
                        colour: p.colour,
                        status: vec![],
                    })
                    .collect();
            }
        }
    }
}

// A damaged or stale listing must not disclose a different project's secret.
fn read_listing(folder: &Path) -> io::Result<Option<([u8; 32], String)>> {
    fn small_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_file() || meta.len() > limit {
            return Err(invalid(LIST_ERROR));
        }
        let mut bytes = Vec::new();
        File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(invalid(LIST_ERROR));
        }
        Ok(bytes)
    }
    let key = small_file(&folder.join("key"), 32)?
        .try_into()
        .map_err(|_| invalid(LIST_ERROR))?;
    let bytes = match small_file(&folder.join("listing"), (32 + 2 + MAX_NAME) as u64) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    let (secret, name): ([u8; 32], String) = wire::decode(&bytes)?;
    if !valid_listing(&name) || !same_key(&key, &Sha256::digest(secret).into()) {
        return Err(invalid(LIST_ERROR));
    }
    Ok(Some((secret, name)))
}

fn write_listing(
    folder: &Path,
    space: &StorageLimits,
    secret: &[u8; 32],
    name: Option<&str>,
) -> io::Result<()> {
    let path = folder.join("listing");
    let temp = folder.join("listing.tmp");
    space.replace_listing(&temp, None)?;
    let Some(name) = name else {
        space.replace_listing(&path, None)?;
        // A retry after a failed sync may already see the name gone.
        return space.sync_folder(folder);
    };
    let bytes = wire::encode(&(secret, name))?;
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp)?;
    let result = space
        .grow(bytes.len() as u64, None, || file.write_all(&bytes))
        .and_then(|_| file_sync::sync(&file))
        .and_then(|_| space.replace_listing(&path, Some(&temp)));
    if result.is_err() {
        let _ = space.replace_listing(&temp, None);
    }
    result?;
    space.sync_folder(folder)
}

fn same_key(a: &[u8; 32], b: &[u8; 32]) -> bool {
    bool::from(a.ct_eq(b))
}

struct Project {
    folder: PathBuf,
    // Serialize subscription snapshots, writes and broadcasts, without
    // holding the room lock over a disk operation.
    listing: Mutex<StorageLimits>,
    log: Mutex<Log>,
    published: AtomicU64,
    files: files::Store,
    live: Arc<Mutex<Live>>,
    voice: voice_chat::Hub,
}

impl Project {
    fn subscribe(&self, socket: &Arc<TcpStream>) -> io::Result<bool> {
        let _listing = self.listing.lock().expect("listing");
        let Ok(listing) = read_listing(&self.folder) else {
            // No snapshot is safer than claiming a public project is private.
            return Ok(false);
        };
        let name = listing.map(|(_, name)| name);
        let mut live = self.live.lock().expect("room");
        let peer = live
            .peers
            .iter_mut()
            .find(|p| Arc::ptr_eq(&p.socket, socket))
            .ok_or(io::ErrorKind::ConnectionAborted)?;
        peer.listing = true;
        enqueue(
            &peer.tx,
            Reply::Listed {
                name,
                confirmed: false,
            },
        )?;
        Ok(true)
    }

    fn set_listed(
        &self,
        socket: &Arc<TcpStream>,
        secret: &[u8; 32],
        name: Option<String>,
    ) -> Result<(), &'static str> {
        if name.as_deref().is_some_and(|n| !valid_listing(n)) {
            return Err(crate::INVALID_LISTING);
        }
        let space = self.listing.lock().expect("listing");
        if let Err(e) = write_listing(&self.folder, &space, secret, name.as_deref()) {
            return Err(if storage_limits::full(&e) {
                storage_limits::reason(&e)
            } else {
                "Cannot save the listing. Ask the owner to check the server folder and its permissions."
            });
        }
        for peer in &self.live.lock().expect("room").peers {
            if peer.listing {
                let reply = Reply::Listed {
                    name: name.clone(),
                    confirmed: Arc::ptr_eq(&peer.socket, socket),
                };
                if enqueue(&peer.tx, reply).is_err() {
                    wire::hang_up(&peer.socket);
                }
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Live {
    room: Option<PlaybackCommand>,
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
    fn payload(reply: &Reply) -> usize {
        match reply {
            Reply::Chunk { bytes, .. } => bytes.capacity(),
            Reply::People(people) => {
                people.capacity() * size_of::<Person>()
                    + people
                        .iter()
                        .map(|p| p.name.capacity() + p.status.capacity())
                        .sum::<usize>()
            }
            Reply::Refused(reason) | Reply::ListingFailed(reason) => reason.capacity(),
            Reply::Listed {
                name: Some(name), ..
            } => name.capacity(),
            Reply::Change(_, change) => change.bytes.capacity(),
            _ => 0,
        }
    }

    fn push(&self, message: Arc<Reply>) -> io::Result<()> {
        let mut queue = self.messages.lock().expect("outbox");
        // A burst of cursor or transport updates must not evict a healthy
        // peer. Replace stale snapshots under pressure, never an ack.
        if queue.len() >= QUEUE / 2 {
            queue.retain(|old| match (&**old, &*message) {
                (Reply::People(_), Reply::People(_))
                | (Reply::Room(_), Reply::Room(_))
                | (Reply::Alive, Reply::Alive) => false,
                (Reply::Pong { t0: old, .. }, Reply::Pong { t0: new, .. }) => {
                    (old.saturating_abs() == wire::RESTORE_ROOM_PING)
                        != (new.saturating_abs() == wire::RESTORE_ROOM_PING)
                }
                _ => true,
            });
        }
        // Counting the bounded queue here also accounts for replaced snapshots.
        let bytes = Self::payload(&message);
        if queue.len() >= QUEUE
            || (bytes > 0
                && bytes + queue.iter().map(|r| Self::payload(r)).sum::<usize>() > OUTBOX_BYTES)
        {
            return Err(invalid("Client stopped reading."));
        }
        // Preserve order among control replies (particularly refusals
        // and acks) and among file replies, even during a disk failure.
        if matches!(
            *message,
            Reply::Pong { .. } | Reply::Alive | Reply::Room(_) | Reply::Ack(..) | Reply::Refused(_)
        ) && let Some(index) = queue
            .iter()
            .position(|r| matches!(**r, Reply::Chunk { .. }))
        {
            queue.insert(index, message);
        } else {
            queue.push_back(message);
        }
        drop(queue);
        let _ = self.wake.try_send(());
        Ok(())
    }
}

struct Peer {
    listing: bool,
    person: Person,
    playing: Option<Instant>,
    socket: Arc<TcpStream>,
    tx: Outbox,
}

impl Peer {
    fn playing_until(status: &[u8], now: Instant) -> Option<Instant> {
        // The status starts with two optional TrackIds (session and number), then
        // playing, Together, playhead and call time. Leave the rest to the client.
        type TrackId = (u64, u64);
        let ((_, _, playing, together, playhead, _), _) =
            postcard::take_from_bytes::<(Option<TrackId>, Option<TrackId>, bool, bool, f64, i64)>(
                status,
            )
            .ok()?;
        (playing && together && playhead.is_finite()).then_some(now + PLAYING_FOR)
    }
}

impl Live {
    fn broadcast(&self, message: Reply) {
        let message = Arc::new(message);
        for peer in &self.peers {
            if peer.tx.push(message.clone()).is_err() {
                wire::hang_up(&peer.socket);
            }
        }
    }

    fn connections(&self, person: Id) -> usize {
        self.peers
            .iter()
            .filter(|peer| peer.person.id == person)
            .count()
    }

    fn people(&self) -> impl Iterator<Item = &Person> {
        // One row per person. Keep every connection subscribed and fall
        // back to its previous status if the most active copy leaves.
        let mut people = BTreeMap::new();
        for peer in &self.peers {
            people.insert(peer.person.id, &peer.person);
        }
        people.into_values()
    }

    fn expire_playback(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for peer in &mut self.peers {
            if peer.playing.is_some_and(|until| now >= until) {
                // An empty status means unknown, so a seek cannot mistake this for Stop.
                peer.person.status.clear();
                peer.playing = None;
                changed = true;
            }
        }
        changed
    }

    fn presence(&mut self, now: Instant) {
        self.expire_playback(now);
        self.broadcast_presence();
    }

    fn broadcast_presence(&self) {
        self.broadcast(Reply::People(self.people().cloned().collect()));
    }
}

/// When the log last named each reason, and how often it was left out since.
#[derive(Default)]
struct Refusals(HashMap<String, (Instant, u64)>);

impl Refusals {
    fn unknown_preface(&mut self, preface: &[u8; 6]) -> Reply {
        // TLS clients ask for /.well-known/moss first. A non-HTTP reply tells
        // them to use the ordinary greeting and cache that there is no direct link.
        if preface == b"GET /." {
            return Reply::Refused("Direct connections are unavailable.".into());
        }
        self.report("--------", wire::VERSION_ERROR);
        Reply::Refused(wire::VERSION_ERROR.into())
    }

    fn report(&mut self, prefix: &str, reason: &str) {
        self.report_as(reason, prefix, reason);
    }

    /// An error that ends a connection, or stops one file. Each damaged project has a line of its
    /// own, so that the owner finds them all. All others count together: they can come before
    /// anybody has shown an invitation, and a stranger with invented projects must not fill the
    /// log.
    fn failed(&mut self, prefix: &str, error: &io::Error) {
        let reason = error.to_string();
        match error.kind() {
            io::ErrorKind::InvalidData => {
                self.report_as(&format!("{prefix} {reason}"), prefix, &reason);
            }
            _ => self.report(prefix, &reason),
        }
    }

    fn report_as(&mut self, kind: &str, prefix: &str, reason: &str) {
        if let Some(skipped) = self.record(Instant::now(), kind) {
            report(format!(
                "{prefix} refused: {reason} ({skipped} similar refusals omitted)"
            ));
        }
    }

    fn record(&mut self, at: Instant, kind: &str) -> Option<u64> {
        if let Some((last, skipped)) = self.0.get_mut(kind) {
            if at.duration_since(*last) < Duration::from_secs(60) {
                *skipped += 1;
                return None;
            }
            *last = at;
            return Some(std::mem::take(skipped));
        }
        self.0.insert(kind.to_owned(), (at, 0));
        Some(0)
    }
}

// A full pipe or a closed stderr must never hold up a connection or
// server shutdown. One bounded queue serves the whole process.
fn report(line: String) {
    static LOG: std::sync::OnceLock<mpsc::SyncSender<String>> = std::sync::OnceLock::new();
    let tx = LOG.get_or_init(|| log_queue(io::stderr()));
    let _ = tx.try_send(line);
}

fn log_queue(mut output: impl Write + Send + 'static) -> mpsc::SyncSender<String> {
    let (tx, rx) = mpsc::sync_channel(128);
    let _ = thread::Builder::new()
        .name("Moss server log".into())
        .spawn(move || {
            for line in rx {
                let _ = writeln!(output, "{line}");
            }
        });
    tx
}

fn serve(socket: &Arc<TcpStream>, projects: &Projects, deadline: Instant) -> io::Result<()> {
    let refuse = |prefix: &str, reason: &'static str| {
        projects
            .refusals
            .lock()
            .expect("refusals")
            .report(prefix, reason);
        wire::write(socket.as_ref(), &Reply::Refused(reason.into()))
    };
    // Accepted sockets can inherit O_NONBLOCK on macOS.
    socket.set_nonblocking(false)?;
    socket.set_nodelay(true)?;
    socket.set_write_timeout(Some(wire::WRITE_WAIT))?;
    let mut preface = [0; 6];
    wire::read_exact(socket.as_ref(), &mut preface, deadline)?;
    if &preface != wire::PREFACE {
        let reply = projects
            .refusals
            .lock()
            .expect("refusals")
            .unknown_preface(&preface);
        wire::write(socket.as_ref(), &reply)?;
        if &preface == b"MOSS\0\x01" {
            // A v1 peer has already sent Hello. Drain that one frame so
            // closing with unread bytes cannot reset the refusal on Linux.
            socket.shutdown(Shutdown::Write)?;
            let mut length = [0; 4];
            wire::read_exact(socket.as_ref(), &mut length, deadline)?;
            let mut discard = [0; MAX_NAME + MAX_STATUS + 128];
            if let Some(body) = discard.get_mut(..u32::from_be_bytes(length) as usize) {
                wire::read_exact(socket.as_ref(), body, deadline)?;
            }
        }
        return Ok(());
    }
    projects.clients.lock().expect("clients").ready(socket)?;
    wire::write(socket.as_ref(), &Reply::Ready)?;
    let hello: Hello = wire::read(socket.as_ref(), MAX_NAME + MAX_STATUS + 128, deadline)?;
    if !projects.clients.lock().expect("clients").complete(socket) {
        return Err(io::ErrorKind::ConnectionAborted.into());
    }
    // Settings probes have no project and must leave the server folder untouched.
    if hello.seen == wire::CHECK_SERVER {
        return wire::write(socket.as_ref(), &Reply::Checked);
    }
    if matches!(hello.seen, wire::LIST_SESSIONS | wire::CHECK_KEY) {
        if !projects.accepts_key(&hello) {
            return refuse("--------", NEED_KEY);
        }
        if hello.seen == wire::CHECK_KEY {
            return wire::write(socket.as_ref(), &Reply::Checked);
        }
        if projects.key.is_none() {
            return refuse("--------", NO_KEY);
        }
        return match projects.list(Duration::from_secs(5)) {
            Ok(sessions) => wire::write(socket.as_ref(), &Reply::Sessions(sessions)),
            Err(reason) => refuse("--------", reason),
        };
    }
    let prefix = hex(&hello.project[..4]);
    let deny = |reason| refuse(&prefix, reason);
    let failed = |error: &io::Error| {
        let mut refusals = projects.refusals.lock().expect("refusals");
        refusals.failed(&prefix, error);
    };
    if hello.person.name.len() > MAX_NAME || hello.person.status.len() > MAX_STATUS {
        return deny("Shorten the name or status and reconnect.");
    }
    let project = match projects.get(&hello, || {
        projects.clients.lock().expect("clients").admit(
            socket,
            hello.project,
            projects.project_connections,
            hello.seen == wire::VOICE,
        )
    }) {
        Ok(Ok(project)) => project,
        Ok(Err(reason)) => return deny(reason),
        Err(e) if storage_limits::full(&e) => return deny(storage_limits::reason(&e)),
        // Clients keep trying when a local project closes or is about to move.
        Err(e) if e.kind() == io::ErrorKind::ConnectionAborted => return Err(e),
        Err(e) => {
            failed(&e);
            let reason = match e.kind() {
                // All versions of Moss try again after exactly this text, and after no other.
                io::ErrorKind::ConnectionRefused => wire::TOO_MANY_CONNECTIONS.into(),
                io::ErrorKind::InvalidData => e.to_string(),
                io::ErrorKind::PermissionDenied => PROJECT_PERMISSIONS.into(),
                // The disk may work again in a moment.
                _ => return Err(e),
            };
            return wire::write(socket.as_ref(), &Reply::Refused(reason));
        }
    };
    if hello.seen == wire::VOICE {
        return serve_voice(socket, &project, hello.person.id, &prefix);
    }
    let (offset, begins) = if hello.seen == wire::CHECK_INVITE {
        (None, false)
    } else {
        let (offset, is_empty) = {
            let log = project.log.lock().expect("change log");
            (log.offset(hello.seen), log.count() == 0)
        };
        let Some(offset) = offset else {
            return deny(wire::MISSING_CHANGES);
        };
        // Who shares a song brings all that is in it.
        (Some(offset), hello.create && is_empty)
    };
    let reader = File::open(project.folder.join("changes")).and_then(|mut file| {
        if let Some(offset) = offset {
            file.seek(SeekFrom::Start(offset))?;
        }
        Ok(file)
    });
    let file = match reader {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            failed(&e);
            return wire::write(socket.as_ref(), &Reply::Refused(PROJECT_PERMISSIONS.into()));
        }
        // Let a valid invitation through so the connection can retry a temporary disk error.
        _ if offset.is_none() => return wire::write(socket.as_ref(), &Reply::Checked),
        result => result.inspect_err(&failed)?,
    };
    let (wake, rx) = mpsc::sync_channel(1);
    let messages = Messages::default();
    let tx = Outbox {
        messages: messages.clone(),
        wake,
    };
    wire::write(socket.as_ref(), &Reply::Welcome)?;
    report(format!("{prefix} joined"));
    {
        let mut live = project.live.lock().expect("room");
        if let Some(room) = live.room {
            enqueue(&tx, Reply::Room(room))?;
        }
        let now = Instant::now();
        live.peers.push(Peer {
            listing: false,
            person: hello.person.clone(),
            playing: Peer::playing_until(&hello.person.status, now),
            socket: socket.clone(),
            tx: tx.clone(),
        });
        live.presence(now);
    }
    let closed = AtomicBool::new(false);
    thread::scope(|scope| {
        let writer = thread::Builder::new().spawn_scoped(scope, || {
            let _ = write_loop(
                wire::Output(socket, &closed),
                &project,
                file,
                hello.seen,
                messages,
                rx,
                &failed,
            );
            wire::hang_up(socket);
        });
        // A final chunk can take minutes to verify. Keep the reader free
        // for pings and bound queued work to the upload window.
        let (uploads, requests) = mpsc::sync_channel(8);
        let upload_tx = tx.clone();
        let upload_project = &project;
        let stopped = &closed;
        let failed = &failed;
        let uploader = thread::Builder::new().spawn_scoped(scope, move || {
            if upload_loop(upload_project, &upload_tx, requests, stopped, failed).is_err() {
                wire::hang_up(socket);
            }
        });
        if writer.is_ok() && uploader.is_ok() {
            let refusals = &projects.refusals;
            let _ = read_loop(socket, &hello, begins, &project, &tx, uploads, refusals);
        } else {
            drop(uploads);
        }
        closed.store(true, Ordering::Release);
        wire::hang_up(socket);
        let mut live = project.live.lock().expect("room");
        live.peers.retain(|p| !Arc::ptr_eq(&p.socket, socket));
        live.presence(Instant::now());
        let person = hello.person.id;
        project.voice.trim(person, live.connections(person));
        drop(live);
        projects.clients.lock().expect("clients").leave(socket);
        drop(tx);
    });
    report(format!("{prefix} left"));
    Ok(())
}

/// Count and update under the room lock, always before the voice lock.
fn serve_voice(
    socket: &Arc<TcpStream>,
    project: &Project,
    person: Id,
    prefix: &str,
) -> io::Result<()> {
    let line = {
        let live = project.live.lock().expect("room");
        let count = live.connections(person);
        (count > 0).then(|| project.voice.join(person, socket.clone(), count))
    };
    let Some(line) = line.transpose()? else {
        // The Welcome of the project can be out before the person is in the list.
        return wire::write(
            socket.as_ref(),
            &Reply::Refused(wire::NOT_IN_PROJECT.into()),
        );
    };
    report(format!("{prefix} joined the call"));
    let result = project.voice.serve(&line);
    report(format!("{prefix} left the call"));
    result
}

fn enqueue(tx: &Outbox, reply: Reply) -> io::Result<()> {
    tx.push(Arc::new(reply))
}

fn write_loop(
    socket: wire::Output<'_>,
    project: &Project,
    mut file: File,
    mut seen: u64,
    messages: Messages,
    rx: mpsc::Receiver<()>,
    failed: &(dyn Fn(&io::Error) + Sync),
) -> io::Result<()> {
    // Keep the first Pong ahead of history, even if Welcome takes a
    // round trip to answer. Passive readers still get replay after a bound.
    let until = Instant::now() + Duration::from_secs(2);
    let mut probing = seen < project.published.load(Ordering::Acquire);
    loop {
        let message = messages.lock().expect("outbox").pop_front();
        if let Some(reply) = &message {
            wire::write(socket, reply.as_ref())?;
            if matches!(**reply, Reply::Pong { .. }) {
                probing = false;
            }
        }
        if probing && Instant::now() < until {
            if message.is_none()
                && matches!(
                    rx.recv_timeout(until.saturating_duration_since(Instant::now())),
                    Err(mpsc::RecvTimeoutError::Disconnected)
                )
            {
                return Ok(());
            }
            continue;
        }
        if seen < project.published.load(Ordering::Acquire) {
            seen += 1;
            let reply = match change_log::read_published(&mut file) {
                Ok(change) => Reply::Change(seen, change),
                Err(e) => {
                    failed(&e);
                    if e.kind() != io::ErrorKind::InvalidData {
                        return Err(e);
                    }
                    // Nothing can follow. The client hangs up when it has read this. If the
                    // server did, a client that is sending could find the broken line first.
                    seen = u64::MAX;
                    Reply::Refused(e.to_string())
                }
            };
            wire::write(socket, &reply)?;
        } else if message.is_none() && rx.recv().is_err() {
            return Ok(());
        }
    }
}

fn read_loop(
    socket: &Arc<TcpStream>,
    hello: &Hello,
    begins: bool,
    project: &Project,
    tx: &Outbox,
    uploads: mpsc::SyncSender<Request>,
    refusals: &Mutex<Refusals>,
) -> io::Result<()> {
    let failed = |error: &io::Error| {
        let prefix = hex(&hello.project[..4]);
        refusals.lock().expect("refusals").failed(&prefix, error);
    };
    let mut reader = wire::Reader::new(socket);
    let mut read_already = None;
    let mut refused = None;
    let mut first_ping = true;
    let mut wants_listing = false;
    let mut subscribed = false;
    loop {
        let request = match read_already.take() {
            Some(request) => request,
            None => reader.read(wire::FRAME_LIMIT, || enqueue(tx, Reply::Alive))?,
        };
        match request {
            Request::Ping { t0 } => {
                {
                    let mut live = project.live.lock().expect("room");
                    let restores = t0 == wire::RESTORE_ROOM_PING && live.room.is_none();
                    enqueue(
                        tx,
                        Reply::Pong {
                            t0: if restores { -t0 } else { t0.saturating_abs() },
                            time: wire::server_time(),
                        },
                    )?;
                    if live.expire_playback(Instant::now()) {
                        live.broadcast_presence();
                    }
                }
                if first_ping {
                    wants_listing = t0 == wire::LIST_PING;
                    first_ping = false;
                }
                if wants_listing && !subscribed {
                    subscribed = project.subscribe(socket)?;
                }
            }
            Request::SetListed(name) if subscribed => {
                if let Err(reason) = project.set_listed(socket, &hello.secret, name) {
                    refusals
                        .lock()
                        .expect("refusals")
                        .report(&hex(&hello.project[..4]), reason);
                    enqueue(tx, Reply::ListingFailed(reason.into()))?;
                }
            }
            Request::Send(change) if change.bytes.len() <= MAX_CHANGE => {
                // Ignore only the edits already in flight behind a refused
                // batch. Reads and heartbeats must still get an answer.
                if refused.is_some_and(|first| first != change.id) {
                    continue;
                }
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
                    let checked = if begins {
                        Ok(())
                    } else {
                        log.check_new(&changes)
                    };
                    let numbers = match checked.and_then(|()| log.append(&changes)) {
                        Ok(numbers) => numbers,
                        Err(e) => {
                            let reason = if storage_limits::full(&e) {
                                storage_limits::reason(&e).into()
                            } else {
                                failed(&e);
                                if e.kind() != io::ErrorKind::InvalidData {
                                    return Err(e);
                                }
                                e.to_string()
                            };
                            enqueue(tx, Reply::Refused(reason))?;
                            refused = Some(changes[0].id);
                            continue;
                        }
                    };
                    refused = None;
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
                    let now = Instant::now();
                    peer.playing = Peer::playing_until(&status, now);
                    peer.person.status = status;
                    live.peers.push(peer);
                    live.presence(now);
                }
            }
            Request::Room(mut room) if room.valid() => {
                let mut live = project.live.lock().expect("room");
                if room.number & wire::RESTORE_ROOM != 0 {
                    room.number &= !wire::RESTORE_ROOM;
                    if live.room.is_some() || !room.playing || room.number == 0 {
                        continue;
                    }
                } else {
                    room.controller = hello.person.id;
                    room.number = live.room.map_or(1, |last| last.number + 1);
                }
                live.room = Some(room);
                live.broadcast(Reply::Room(room));
            }
            Request::Put { ref bytes, .. } if bytes.len() > crate::CHUNK_SIZE => {
                return Err(invalid("Upload chunk is too large."));
            }
            request @ (Request::Offer { .. } | Request::Put { .. }) => {
                uploads
                    .try_send(request)
                    .map_err(|_| invalid("Too many outstanding upload chunks."))?;
            }
            Request::Get { hash, offset } | Request::GetShort { hash, offset } => {
                let limit = if matches!(request, Request::GetShort { .. }) {
                    files::SHORT_CHUNK
                } else {
                    crate::CHUNK_SIZE
                };
                let reply = project.files.get(hash, offset, limit).unwrap_or_else(|e| {
                    failed(&e);
                    Reply::BadHash(hash)
                });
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

fn upload_refusal(hash: crate::Hash, error: &io::Error) -> Reply {
    if !storage_limits::full(error) {
        // All versions of Moss name the file and offer it again later.
        Reply::Missing(hash)
    } else if storage_limits::reason(error) == storage_limits::PROJECT_FULL {
        Reply::ProjectFull(hash)
    } else {
        Reply::UploadFull(hash)
    }
}

fn upload_loop(
    project: &Project,
    tx: &Outbox,
    requests: mpsc::Receiver<Request>,
    closed: &AtomicBool,
    failed: &(dyn Fn(&io::Error) + Sync),
) -> io::Result<()> {
    let mut upload = None;
    let mut refused = None;
    for request in requests {
        if closed.load(Ordering::Acquire) {
            break;
        }
        let (hash, result) = match request {
            Request::Offer { hash, total } => {
                refused = None;
                let reply = project.files.offer(hash, total, closed);
                upload = match reply {
                    Ok(Reply::Resume(_, offset)) => Some((hash, total, offset)),
                    _ => None,
                };
                (hash, reply)
            }
            Request::Put {
                hash,
                total,
                offset,
                bytes,
            } => {
                // Account for every request in a pipelined transfer, even
                // if the first chunk could not be written.
                if let Some((h, error)) = &refused
                    && *h == hash
                {
                    enqueue(tx, upload_refusal(hash, error))?;
                    continue;
                }
                if upload.take() != Some((hash, total, offset)) {
                    return Err(invalid("Request the current upload offset first."));
                }
                let reply = project.files.put(hash, total, offset, bytes, closed);
                if let Ok(Reply::Resume(_, next)) = reply {
                    upload = Some((hash, total, next));
                }
                if matches!(reply, Ok(Reply::Uploaded(_))) {
                    project
                        .live
                        .lock()
                        .expect("room")
                        .broadcast(Reply::Available(hash));
                }
                (hash, reply)
            }
            _ => return Err(invalid("Expected an upload request.")),
        };
        match result {
            // Only what the disk says, not that somebody has left or sent nonsense.
            Err(e) if storage_limits::full(&e) || e.raw_os_error().is_some() => {
                if !storage_limits::full(&e) {
                    failed(&e);
                }
                enqueue(tx, upload_refusal(hash, &e))?;
                refused = Some((hash, e));
            }
            result => enqueue(tx, result?)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_pass_queued_chunks_without_reordering_either() {
        let (wake, _rx) = mpsc::sync_channel(1);
        let tx = Outbox {
            messages: Messages::default(),
            wake,
        };
        for offset in [0, 1] {
            enqueue(
                &tx,
                Reply::Chunk {
                    hash: [0; 32],
                    total: 2,
                    offset,
                    bytes: vec![0],
                },
            )
            .unwrap();
            enqueue(&tx, Reply::Ack([0; 16], offset + 1)).unwrap();
        }
        enqueue(&tx, Reply::Pong { t0: 1, time: 2 }).unwrap();
        let mut messages = tx.messages.lock().unwrap();
        let mut pop = || messages.pop_front().unwrap();
        assert!(matches!(*pop(), Reply::Ack(_, 1)));
        assert!(matches!(*pop(), Reply::Ack(_, 2)));
        assert!(matches!(*pop(), Reply::Pong { .. }));
        assert!(matches!(*pop(), Reply::Chunk { offset: 0, .. }));
        assert!(matches!(*pop(), Reply::Chunk { offset: 1, .. }));
    }

    #[test]
    fn a_clock_reply_and_a_room_probe_reply_survive_a_busy_queue() {
        let (wake, _rx) = mpsc::sync_channel(1);
        let tx = Outbox {
            messages: Messages::default(),
            wake,
        };
        for number in 1..=QUEUE / 2 {
            enqueue(&tx, Reply::Ack([0; 16], number as u64)).unwrap();
        }
        let probe = -wire::RESTORE_ROOM_PING;
        for t0 in [1, probe, 2] {
            enqueue(&tx, Reply::Pong { t0, time: 3 }).unwrap();
        }
        let messages = tx.messages.lock().unwrap();
        let replies: Vec<_> = messages
            .iter()
            .filter_map(|reply| match **reply {
                Reply::Pong { t0, .. } => Some(t0),
                _ => None,
            })
            .collect();
        assert_eq!(replies, [probe, 2]);
    }

    #[test]
    fn blocked_or_broken_stderr_cannot_stop_workers() {
        struct Pipe(mpsc::Sender<()>, mpsc::Receiver<()>);
        impl Write for Pipe {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                let _ = self.0.send(());
                let _ = self.1.recv_timeout(GREETING);
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (started, next) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let log = log_queue(Pipe(started, wait));
        log.try_send("first".into()).unwrap();
        next.recv_timeout(GREETING).unwrap();
        for _ in 0..128 {
            log.try_send("waiting".into()).unwrap();
        }
        assert!(matches!(
            log.try_send(String::new()),
            Err(mpsc::TrySendError::Full(_))
        ));
        drop(release);
        // The failed write did not kill the logger.
        next.recv_timeout(GREETING).unwrap();
    }

    #[test]
    fn authenticated_slots_have_their_own_limit() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut clients = Clients::default();
        let mut active = Vec::new();
        for _ in 0..wire::MAX_CLIENTS {
            let s = Arc::new(socket.try_clone().unwrap());
            clients.add(s.clone());
            assert!(clients.complete(&s));
            clients.admit(&s, [0; 16], None, false).unwrap();
            active.push(s);
        }
        let next = Arc::new(socket);
        clients.add(next.clone());
        assert!(clients.complete(&next));
        assert!(clients.admit(&next, [0; 16], None, false).is_err());
        clients.remove(&active[0]);
        clients.admit(&next, [0; 16], None, false).unwrap();

        let voice = Arc::new(next.try_clone().unwrap());
        clients.add(voice.clone());
        assert!(clients.complete(&voice));
        clients.admit(&voice, [0; 16], Some(1), true).unwrap();
        assert_eq!(clients.voices.len(), 1);
        clients.remove(&voice);
        assert!(clients.voices.is_empty());
        assert_eq!(clients.active.len(), wire::MAX_CLIENTS);
    }

    #[test]
    fn refusal_counts_are_per_reason_per_minute() {
        let now = Instant::now();
        let mut log = Refusals::default();
        assert_eq!(log.record(now, BAD_INVITE), Some(0));
        for _ in 0..100 {
            assert_eq!(log.record(now + Duration::from_secs(59), BAD_INVITE), None);
        }
        assert_eq!(log.record(now + Duration::from_secs(59), NEED_KEY), Some(0));
        assert_eq!(
            log.record(now + Duration::from_secs(60), BAD_INVITE),
            Some(100)
        );
    }

    #[test]
    fn a_stranger_cannot_fill_the_log_and_each_damaged_project_has_a_line() {
        let mut refusals = Refusals::default();
        let disk = io::Error::from(io::ErrorKind::PermissionDenied);
        for n in 0..1000 {
            refusals.failed(&format!("{n:08x}"), &disk);
        }
        assert_eq!(refusals.0.len(), 1);
        for prefix in ["00000001", "00000002", "00000001"] {
            refusals.failed(prefix, &invalid(DAMAGED_KEY));
        }
        assert_eq!(refusals.0.len(), 3);
    }

    #[test]
    fn only_eight_list_requests_wait_for_the_scan() {
        crate::tests::timing::check(ninth_request_is_refused);
    }

    fn ninth_request_is_refused() -> bool {
        let temp = crate::tests::Temp::new();
        let projects = Projects {
            root: temp.0.clone(),
            ..Projects::default()
        };
        projects.scanning.lock().unwrap().busy = true;
        let elapsed = thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| assert!(projects.list(crate::tests::LIMIT).is_ok()));
            }
            let start = Instant::now();
            while projects.scanning.lock().unwrap().waiting < 8 {
                assert!(start.elapsed() < crate::tests::LIMIT);
                thread::sleep(Duration::from_millis(1));
            }
            let start = Instant::now();
            let ninth = projects.list(crate::tests::LIMIT);
            let elapsed = start.elapsed();
            projects.scanning.lock().unwrap().busy = false;
            projects.scan_finished.notify_one();
            assert_eq!(ninth, Err(LIST_BUSY));
            elapsed
        });
        assert_eq!(projects.scanning.lock().unwrap().waiting, 0);
        elapsed < Duration::from_millis(500)
    }

    #[test]
    fn listing_waits_for_one_scan_and_releases_the_slot_on_error() {
        let temp = crate::tests::Temp::new();
        let projects = Projects {
            root: temp.0.join("missing"),
            ..Projects::default()
        };
        let wait = Duration::from_millis(20);
        projects.scanning.lock().unwrap().busy = true;
        let start = Instant::now();
        assert_eq!(projects.list(wait), Err(LIST_BUSY));
        assert!(start.elapsed() >= wait);
        projects.scanning.lock().unwrap().busy = false;
        assert_eq!(projects.list(wait), Err(LIST_ERROR));
        fs::create_dir(&projects.root).unwrap();
        assert!(projects.list(wait).unwrap().is_empty());
    }

    fn hello() -> Hello {
        Hello {
            project: [1; 16],
            secret: [2; 32],
            key: None,
            create: true,
            person: Person {
                id: [3; 16],
                name: "Guest".into(),
                colour: 1,
                status: Vec::new(),
            },
            seen: 0,
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_server_saves_and_retires_an_invitation_without_a_full_flush() {
        use crate::file_sync::with_full_sync_error;
        use io::ErrorKind::{StorageFull, Unsupported};

        let temp = crate::tests::Temp::new();
        let hello = hello();
        let folder = temp.0.join(hex(&hello.project));
        let slot = ProjectSlot::default();
        let space = StorageLimits::default();
        let authorize = || slot.authorize(&folder, &space, &hello, || Ok(()));
        assert_eq!(
            with_full_sync_error(StorageFull, authorize)
                .unwrap_err()
                .kind(),
            StorageFull
        );
        assert!(!folder.join("key").exists());
        assert!(with_full_sync_error(Unsupported, authorize).unwrap());

        with_full_sync_error(Unsupported, || {
            write_listing(&folder, &space, &hello.secret, Some("Song"))
        })
        .unwrap();
        assert_eq!(read_listing(&folder).unwrap().unwrap().1, "Song");

        let retire = || retire_project(&temp.0, hello.project);
        for _ in 0..2 {
            assert_eq!(
                with_full_sync_error(StorageFull, retire)
                    .unwrap_err()
                    .kind(),
                StorageFull
            );
            assert!(folder.join("key.moved").exists());
        }
        with_full_sync_error(Unsupported, retire).unwrap();
        assert!(!folder.join("key").exists());
    }

    #[test]
    fn a_late_listener_sees_only_fresh_playback() {
        let temp = crate::tests::Temp::new();
        let server = Server::start(&temp.0, 0).unwrap();
        let deadline = Instant::now() + crate::tests::LIMIT;
        let next = |socket: &TcpStream| loop {
            let reply = wire::read::<Reply>(socket, wire::FRAME_LIMIT, deadline).unwrap();
            if !matches!(reply, Reply::Alive) {
                break reply;
            }
        };
        let join = |hello: &Hello| {
            let socket = TcpStream::connect(server.address()).unwrap();
            assert!(matches!(
                wire::greet(&socket, hello, deadline).unwrap(),
                Reply::Welcome
            ));
            socket
        };

        let mut anna = hello();
        anna.person.name = "Anna".into();
        // The fields through formats, as in 0.2.10 to 0.2.14.
        anna.person.status = postcard::to_stdvec(&(
            Some((129_u64, 7_u64)),
            Some((248_u64, 9_u64)),
            true,
            true,
            84_480.0_f64, // 5.5 beats
            1_i64,
            None::<(u64, u64)>,
            4_u8,
        ))
        .unwrap();
        let line = join(&anna);
        assert!(matches!(next(&line), Reply::People(people) if people == [anna.person.clone()]));
        let play = PlaybackCommand {
            controller: anna.person.id,
            playing: true,
            beat: 5.5,
            server_time_us: wire::server_time() - 4_000_000,
            bpm: 120.0,
            cycle: Some((4.0, 8.0)),
            number: 1,
        };
        wire::write(&line, &Request::Room(play)).unwrap();
        assert!(matches!(next(&line), Reply::Room(room) if room == play));

        let projects = server.projects.upgrade().unwrap();
        let live = projects.registry.lock().unwrap().entries[&anna.project]
            .live
            .clone();
        let silence = || {
            let mut live = live.lock().unwrap();
            let index = live
                .peers
                .iter()
                .position(|peer| peer.person.id == anna.person.id)
                .unwrap();
            let until = live.peers[index].playing.unwrap();
            assert!(!live.expire_playback(until - Duration::from_nanos(1)));
            live.peers[index].playing = Some(Instant::now());
        };
        silence();
        let mut cleo = Hello {
            create: false,
            ..hello()
        };
        cleo.person.id = [4; 16];
        cleo.person.name = "Cleo".into();
        let newcomer = join(&cleo);
        assert!(matches!(next(&newcomer), Reply::Room(room) if room == play));
        let mut quiet = anna.person.clone();
        quiet.status.clear();
        assert!(
            matches!(next(&newcomer), Reply::People(people) if people == [quiet.clone(), cleo.person.clone()])
        );

        wire::write(&line, &Request::Status(anna.person.status.clone())).unwrap();
        assert!(
            matches!(next(&newcomer), Reply::People(people) if people == [anna.person.clone(), cleo.person.clone()])
        );
        silence();
        wire::write(&newcomer, &Request::Ping { t0: 7 }).unwrap();
        assert!(matches!(next(&newcomer), Reply::Pong { t0: 7, .. }));
        assert!(matches!(next(&newcomer), Reply::People(people) if people == [quiet, cleo.person]));
        assert_eq!(live.lock().unwrap().room, Some(play));
    }

    #[test]
    fn only_playing_on_together_has_a_deadline() {
        let now = Instant::now();
        // Main with no selected or recording track, and no alternative.
        let mut status = [0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0];
        assert_eq!(
            Peer::playing_until(&status, now),
            Some(now + Duration::from_secs(2))
        );
        assert_eq!(Peer::playing_until(&status[..4], now), None);
        status[3] = 0;
        assert_eq!(Peer::playing_until(&status, now), None);
        status[3] = 1;
        status[2] = 0;
        assert_eq!(Peer::playing_until(&status, now), None);
    }

    #[test]
    fn directory_sync_errors_prevent_confirmation_even_on_retry() {
        let temp = crate::tests::Temp::new();
        let mut projects = Projects {
            root: temp.0.clone(),
            ..Projects::default()
        };
        let hello = hello();
        let folder = temp.0.join(hex(&hello.project));
        for path in [&temp.0, &folder] {
            projects.space.fail_sync = Some(path.clone());
            assert!(projects.get(&hello, || Ok(())).is_err());
        }
        projects.space.fail_sync = None;
        let project = projects.get(&hello, || Ok(())).unwrap().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = Arc::new(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
        let list = |name: Option<&str>| {
            project.set_listed(&socket, &hello.secret, name.map(str::to_owned))
        };
        list(Some("Song")).unwrap();
        project.listing.lock().unwrap().fail_sync = Some(folder.clone());
        assert!(list(Some("Renamed")).is_err());
        assert!(list(None).is_err());
        assert!(!folder.join("listing").exists());
        assert!(list(None).is_err());
        project.listing.lock().unwrap().fail_sync = None;
        list(None).unwrap();

        projects.space.fail_sync = Some(folder.clone());
        let store = files::Store::open(folder, projects.stop.clone(), projects.space);
        let hash = Sha256::digest(b"x").into();
        assert!(
            store
                .put(hash, 1, 0, b"x".to_vec(), &crate::tests::OPEN)
                .is_err()
        );
        assert!(matches!(
            store.offer(hash, 1, &crate::tests::OPEN).unwrap(),
            Reply::Resume(_, 1)
        ));
    }

    #[test]
    fn unreadable_listing_or_key_waits_for_another_ping_on_the_same_connection() {
        for file in ["listing", "key"] {
            let temp = crate::tests::Temp::new();
            let server = Server::start(&temp.0, 0).unwrap();
            let socket = TcpStream::connect(server.address()).unwrap();
            let deadline = Instant::now() + GREETING;
            let next = || wire::read::<Reply>(&socket, wire::FRAME_LIMIT, deadline).unwrap();
            let hello = hello();
            assert!(matches!(
                wire::greet(&socket, &hello, deadline).unwrap(),
                Reply::Welcome
            ));
            assert!(matches!(next(), Reply::People(_)));
            let folder = temp.0.join(hex(&hello.project));
            write_listing(
                &folder,
                &StorageLimits::default(),
                &hello.secret,
                Some("Song"),
            )
            .unwrap();
            let path = folder.join(file);
            let saved = folder.join("saved");
            fs::rename(&path, &saved).unwrap();
            fs::create_dir(&path).unwrap();
            wire::write(
                &socket,
                &Request::Ping {
                    t0: wire::LIST_PING,
                },
            )
            .unwrap();
            assert!(matches!(next(), Reply::Pong { .. }));
            // The status echo follows the snapshot attempt.
            wire::write(&socket, &Request::Status(vec![1])).unwrap();
            assert!(matches!(next(), Reply::People(_)));
            fs::remove_dir(&path).unwrap();
            fs::rename(saved, path).unwrap();
            wire::write(&socket, &Request::Ping { t0: 7 }).unwrap();
            assert!(matches!(next(), Reply::Pong { t0: 7, .. }));
            assert!(
                matches!(next(), Reply::Listed { name: Some(name), confirmed: false } if name == "Song")
            );
        }
    }

    #[test]
    fn unauthenticated_hellos_cannot_evict_an_idle_project() {
        let temp = crate::tests::Temp::new();
        let projects = Projects {
            root: temp.0.clone(),
            key: Some([7; 32]),
            ..Projects::default()
        };
        let owner = Hello {
            key: projects.key,
            ..hello()
        };
        let project = projects.get(&owner, || Ok(())).unwrap().unwrap();
        let idle = Arc::downgrade(&project);
        drop(project);
        for n in 0..1000_u128 {
            let guest = Hello {
                project: n.to_le_bytes(),
                create: false,
                ..hello()
            };
            assert!(matches!(
                projects.get(&guest, || panic!("admitted stranger")),
                Ok(Err(BAD_INVITE))
            ));
        }
        let reopened = projects.get(&owner, || Ok(())).unwrap().unwrap();
        assert!(
            idle.ptr_eq(&Arc::downgrade(&reopened)),
            "reindexed the history"
        );
        assert_eq!(projects.registry.lock().unwrap().entries.len(), 1);
    }

    #[test]
    fn oversized_put_never_reaches_the_upload_queue() {
        let temp = crate::tests::Temp::new();
        let projects = Projects {
            root: temp.0.clone(),
            ..Projects::default()
        };
        let project = projects.get(&hello(), || Ok(())).unwrap().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let socket = Arc::new(listener.accept().unwrap().0);
        let (uploads, requests) = mpsc::sync_channel(8);
        let (wake, _rx) = mpsc::sync_channel(1);
        let tx = Outbox {
            messages: Messages::default(),
            wake,
        };
        thread::scope(|scope| {
            scope.spawn(|| {
                for size in [crate::CHUNK_SIZE, crate::CHUNK_SIZE + 1] {
                    wire::write(
                        &client,
                        &Request::Put {
                            hash: [0; 32],
                            offset: 0,
                            total: size as u64,
                            bytes: vec![0; size],
                        },
                    )
                    .unwrap();
                }
                client.shutdown(Shutdown::Write).unwrap();
            });
            let error = read_loop(
                &socket,
                &hello(),
                false,
                &project,
                &tx,
                uploads,
                &projects.refusals,
            )
            .unwrap_err();
            assert!(
                matches!(requests.recv_timeout(crate::tests::LIMIT), Ok(Request::Put { bytes, .. }) if bytes.len() == crate::CHUNK_SIZE)
            );
            assert!(requests.try_recv().is_err(), "queued an oversized Put");
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        });
    }

    #[test]
    fn unread_chunks_are_limited_by_bytes_and_reading_frees_space() {
        let (wake, _rx) = mpsc::sync_channel(1);
        let tx = Outbox {
            messages: Messages::default(),
            wake,
        };
        let send = |size| {
            enqueue(
                &tx,
                Reply::Chunk {
                    hash: [0; 32],
                    offset: 0,
                    total: size as u64,
                    bytes: vec![0; size],
                },
            )
        };
        for _ in 0..16 {
            send(crate::CHUNK_SIZE).unwrap();
        }
        assert!(send(1).is_err(), "more than 4 MiB queued");
        enqueue(&tx, Reply::Alive).unwrap();
        let mut messages = tx.messages.lock().unwrap();
        assert!(matches!(*messages.pop_front().unwrap(), Reply::Alive));
        messages.pop_front().unwrap();
        drop(messages);
        for _ in 0..crate::CHUNK_SIZE / files::SHORT_CHUNK {
            send(files::SHORT_CHUNK).unwrap();
        }
        assert!(send(1).is_err());
    }

    #[test]
    fn no_project_key_is_created_without_an_authenticated_slot() {
        let temp = crate::tests::Temp::new();
        let projects = Projects {
            root: temp.0.clone(),
            ..Projects::default()
        };
        let greeting = hello();
        let result = projects.get(&greeting, || Err(io::ErrorKind::ConnectionAborted.into()));
        assert!(result.is_err());
        assert!(!temp.0.join(hex(&greeting.project)).join("key").exists());
    }

    #[test]
    fn direct_discovery_does_not_log_a_version_refusal() {
        let mut refusals = Refusals::default();
        let request = moss_sharing_network::request(None, "127.0.0.1");
        let reply = refusals.unknown_preface(request.first_chunk().unwrap());
        assert!(matches!(reply, Reply::Refused(why) if why.contains("Direct")));
        assert!(refusals.0.is_empty());
        let reply = refusals.unknown_preface(b"MOSS\0\x03");
        assert!(matches!(reply, Reply::Refused(why) if why == wire::VERSION_ERROR));
        assert!(refusals.0.contains_key(wire::VERSION_ERROR));
    }

    #[test]
    fn greeting_survives_idle_arrivals_between_ready_and_hello() {
        let temp = crate::tests::Temp::new();
        let server = Server::start(&temp.0, 0).unwrap();
        let addr = server.address();
        let mut guest = TcpStream::connect(addr).unwrap();
        let until = Instant::now() + GREETING;
        let next = |socket: &TcpStream| wire::read::<Reply>(socket, 1024, until).unwrap();
        guest.write_all(wire::PREFACE).unwrap();
        assert!(matches!(next(&guest), Reply::Ready));
        let mut frame = Vec::new();
        wire::write(&mut frame, &hello()).unwrap();
        let mut idle = Vec::new();
        for bytes in frame.chunks(frame.len().div_ceil(2)) {
            for _ in 0..MAX_PENDING {
                idle.push(TcpStream::connect(addr).unwrap());
            }
            // Wait for the server to accept the wave before continuing Hello.
            let mut last = idle.last().unwrap();
            last.write_all(wire::PREFACE).unwrap();
            assert!(matches!(next(last), Reply::Ready));
            guest.write_all(bytes).unwrap();
        }
        assert!(matches!(next(&guest), Reply::Welcome));
    }

    #[test]
    fn oldest_preface_yields_when_every_pending_client_is_ready() {
        let temp = crate::tests::Temp::new();
        let server = Server::start(&temp.0, 0).unwrap();
        let mut pending = Vec::new();
        let until = Instant::now() + GREETING;
        for _ in 0..=MAX_PENDING {
            let mut socket = TcpStream::connect(server.address()).unwrap();
            socket.write_all(wire::PREFACE).unwrap();
            assert!(matches!(
                wire::read(&socket, 1024, until).unwrap(),
                Reply::Ready
            ));
            pending.push(socket);
        }
        crate::tests::closed(&pending[0], Duration::from_secs(1));
        wire::write(&pending[1], &hello()).unwrap();
        assert!(matches!(
            wire::read(&pending[1], 1024, until).unwrap(),
            Reply::Welcome
        ));
    }

    #[test]
    fn folder_lock_and_scan_precede_binding() {
        let temp = crate::tests::Temp::new();
        let busy = TcpListener::bind("127.0.0.1:0").unwrap();
        let start = || Server::start_with_key(&temp.0, busy.local_addr().unwrap(), None);
        let owner = Server::start(&temp.0, 0).unwrap();
        assert!(
            start()
                .err()
                .unwrap()
                .to_string()
                .contains("other Moss server")
        );
        drop(owner);

        let old = temp.0.join(hex(&[1; 32])).with_extension("part");
        File::create(&old)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        assert_eq!(start().err().unwrap().kind(), io::ErrorKind::AddrInUse);
        assert!(!old.exists(), "the scan should finish even when bind fails");
    }

    #[test]
    fn over_limit_history_allows_join_replay_and_retries_only() {
        let temp = crate::tests::Temp::new();
        let mut greeting = hello();
        let folder = temp.0.join(hex(&greeting.project));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("key"), Sha256::digest(greeting.secret)).unwrap();
        let change = crate::tests::change;
        Log::open(&folder.join("changes"))
            .unwrap()
            .append(&[change(1), change(2)])
            .unwrap();
        let mut space = StorageLimits::open(&temp.0, 5000, 0, 4000).unwrap();
        space.max_changes = 1;
        let projects = Projects {
            space,
            root: temp.0.clone(),
            ..Projects::default()
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let accepted = Arc::new(listener.accept().unwrap().0);
        projects.clients.lock().unwrap().add(accepted.clone());
        greeting.create = false;
        thread::scope(|scope| {
            let deadline = Instant::now() + GREETING;
            scope.spawn(|| serve(&accepted, &projects, Instant::now() + GREETING));
            let next = || wire::read::<Reply>(&socket, 8192, deadline).unwrap();
            let reply = wire::greet(&socket, &greeting, deadline).unwrap();
            assert!(matches!(reply, Reply::Welcome), "{reply:?}");
            wire::write(&socket, &Request::Ping { t0: -1 }).unwrap();
            assert!(matches!(next(), Reply::People(_)));
            assert!(matches!(next(), Reply::Pong { t0: 1, .. }));
            for n in 1..=2 {
                assert!(matches!(next(), Reply::Change(i, c) if i == n && c == change(n as u8)));
            }
            wire::write(&socket, &Request::Send(change(2))).unwrap();
            assert!(matches!(next(), Reply::Ack(_, 2)));
            wire::write(&socket, &Request::Send(change(3))).unwrap();
            assert!(
                matches!(next(), Reply::Refused(reason) if reason == storage_limits::CHANGE_LIMIT)
            );
            wire::write(&socket, &Request::Ping { t0: 7 }).unwrap();
            assert!(matches!(next(), Reply::Pong { t0: 7, .. }));
            socket.shutdown(Shutdown::Both).unwrap();
        });
        assert_eq!(Log::open(&folder.join("changes")).unwrap().count(), 2);
    }

    #[test]
    fn a_server_that_has_slept_tells_the_real_time() {
        let temp = crate::tests::Temp::new();
        let projects = Projects {
            root: temp.0.clone(),
            ..Projects::default()
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let accepted = Arc::new(listener.accept().unwrap().0);
        projects.clients.lock().unwrap().add(accepted.clone());
        let deadline = Instant::now() + GREETING;
        let night = 9 * 3600 * 1_000_000;
        thread::scope(|scope| {
            scope.spawn(|| {
                wire::SLEPT.set(night);
                serve(&accepted, &projects, deadline)
            });
            let reply = wire::greet(&socket, &hello(), deadline).unwrap();
            assert!(matches!(reply, Reply::Welcome), "{reply:?}");
            let asked = wire::now();
            wire::write(&socket, &Request::Ping { t0: 1 }).unwrap();
            let time = loop {
                if let Reply::Pong { time, .. } = wire::read(&socket, 8192, deadline).unwrap() {
                    break time;
                }
            };
            socket.shutdown(Shutdown::Both).unwrap();
            // Both clocks were first looked at a moment apart.
            let real = asked + night - 100_000..=wire::now() + night + 100_000;
            assert!(
                real.contains(&time),
                "{} hours",
                (time - asked) / 3_600_000_000
            );
        });
    }

    #[test]
    fn a_busy_folder_stays_exclusive_until_the_server_releases_it() {
        let temp = crate::tests::Temp::new();
        let guard = File::create(temp.0.join("server.lock")).unwrap();
        guard.try_lock().unwrap();
        let start = || {
            Server::start_in(
                &temp.0,
                || unreachable!(),
                None,
                8,
                Clients::default(),
                |_| Err(io::Error::other("folder acquired")),
            )
            .err()
            .unwrap()
            .to_string()
        };
        assert!(start().contains("other Moss server"));
        drop(guard);
        assert_eq!(start(), "folder acquired");
    }

    /// Starts a program that has copies of all open files, until this is called.
    #[cfg(unix)]
    fn begin_program() -> impl FnOnce() {
        use std::os::unix::{net::UnixStream, process::CommandExt};
        let (mut here, there) = UnixStream::pair().unwrap();
        let mut program = std::process::Command::new("true");
        // SAFETY: before the program runs, this only writes and reads a socket.
        unsafe {
            program.pre_exec(move || {
                (&there).write_all(&[1])?;
                (&there).read_exact(&mut [0])
            });
        }
        let program = thread::spawn(move || program.status());
        here.read_exact(&mut [0]).unwrap();
        move || {
            here.write_all(&[1]).unwrap();
            assert!(program.join().unwrap().unwrap().success());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_stopped_server_leaves_its_folder_while_a_program_starts() {
        let temp = crate::tests::Temp::new();
        let server = Server::start(&temp.0, 0).unwrap();
        let go_on = begin_program();
        drop(server);
        let again = Server::start(&temp.0, 0).map(drop);
        go_on();
        again.unwrap();
    }

    /// If its port is taken, Moss starts it again at once, with another one.
    #[cfg(unix)]
    #[test]
    fn a_server_without_its_port_leaves_its_folder_while_a_program_starts() {
        let temp = crate::tests::Temp::new();
        let mut go_on = None;
        let taken = || {
            go_on = Some(begin_program());
            Err(io::ErrorKind::AddrInUse.into())
        };
        let space = |root: &Path| StorageLimits::open(root, u64::MAX, 0, u64::MAX);
        assert!(Server::start_in(&temp.0, taken, None, 8, Clients::default(), space).is_err());
        let again = Server::start(&temp.0, 0).map(drop);
        go_on.unwrap()();
        again.unwrap();
    }

    #[test]
    fn making_room_resumes_queued_edits_in_order_without_reconnecting() {
        use crate::{Client, Event, tests};
        let temp = tests::Temp::new();
        let extra = temp.0.join("extra");
        fs::write(&extra, [0; 4096]).unwrap();
        let space = StorageLimits::open(&temp.0, 4160, 0, 4160).unwrap();
        let server = Server::start_in(
            &temp.0,
            || TcpListener::bind("127.0.0.1:0"),
            None,
            8,
            Clients::default(),
            |_| Ok(space.clone()),
        )
        .unwrap();
        let client = Client::create(tests::config(server.address(), 1));
        let send = |n| client.send(crate::tests::change(n)).unwrap();
        let start = Instant::now();
        for n in 1..=8 {
            send(n);
        }
        let mut paused = false;
        let mut received = Vec::new();
        let deadline = Instant::now() + crate::tests::LIMIT;
        loop {
            for event in client.poll() {
                match event {
                    Event::ChangesPaused { .. } => {
                        assert!(!paused, "reported the same refusal twice");
                        paused = true;
                        send(9);
                        fs::remove_file(&extra).unwrap();
                        space.refresh().unwrap();
                    }
                    Event::Changes(changes) => {
                        received.extend(changes.into_iter().map(|(_, c)| c.id[15]))
                    }
                    Event::Acknowledged { number: 9, .. } => {
                        assert!(paused);
                        assert!(
                            start.elapsed() >= Duration::from_secs(1),
                            "retried immediately"
                        );
                        assert_eq!(received, (1..=9).collect::<Vec<_>>());
                        return;
                    }
                    Event::Disconnected { .. } | Event::Refused { .. } => panic!("{event:?}"),
                    _ => {}
                }
            }
            assert!(Instant::now() < deadline, "received {received:?}");
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn ninth_connection_is_refused_only_on_a_limited_project() {
        for (limited, count) in [(true, 8), (false, 8), (true, 2)] {
            let temp = crate::tests::Temp::new();
            let server = if !limited {
                Server::start(&temp.0, 0).unwrap()
            } else if count == 8 {
                Server::start_with_limits(&temp.0, 0, None, 5000, 0).unwrap()
            } else {
                Server::start_configured(&temp.0, 0, None, 5000, 0, 4000, count).unwrap()
            };
            let connect = |hello: &Hello| {
                let socket = TcpStream::connect(server.address()).unwrap();
                let reply = wire::greet(&socket, hello, Instant::now() + GREETING).unwrap();
                (socket, reply)
            };
            let mut guests = Vec::new();
            let mut greeting = hello();
            for _ in 0..count {
                let (socket, reply) = connect(&greeting);
                assert!(matches!(reply, Reply::Welcome));
                guests.push(socket);
                greeting.create = false;
            }
            let (_, reply) = connect(&greeting);
            if limited {
                assert!(
                    matches!(&reply, Reply::Refused(reason) if reason == "This project has too many open connections on the sharing server."),
                    "{reply:?}"
                );
                drop(guests.pop());
                let deadline = Instant::now() + GREETING;
                while !matches!(connect(&greeting).1, Reply::Welcome) {
                    assert!(
                        Instant::now() < deadline,
                        "a closed connection must free a slot"
                    );
                }
            } else {
                assert!(matches!(reply, Reply::Welcome));
            }
            greeting.secret = [0; 32];
            assert!(matches!(connect(&greeting).1, Reply::Refused(reason) if reason == BAD_INVITE));
            greeting.create = true;
            greeting.project = [4; 16];
            assert!(matches!(connect(&greeting).1, Reply::Welcome));
        }
    }

    #[test]
    fn authenticated_join_survives_new_idle_connections_while_history_is_busy() {
        let temp = crate::tests::Temp::new();
        let projects = Projects {
            root: temp.0.clone(),
            ..Projects::default()
        };
        let mut greeting = hello();
        let project = projects.get(&greeting, || Ok(())).unwrap().unwrap();
        greeting.create = false;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let mut guest = TcpStream::connect(addr).unwrap();
        guest.write_all(wire::PREFACE).unwrap();
        wire::write(&guest, &greeting).unwrap();
        thread::scope(|scope| {
            let history = project.log.lock().unwrap();
            let stop = projects.stop.clone();
            scope.spawn(|| accept(listener, &projects));
            struct Stop(Arc<AtomicBool>);
            impl Drop for Stop {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Release);
                }
            }
            let _stop = Stop(stop);
            let deadline = Instant::now() + GREETING;
            let next = |socket: &TcpStream| wire::read::<Reply>(socket, 1024, deadline).unwrap();
            assert!(matches!(next(&guest), Reply::Ready));
            // The registry, this test and now the joining worker own the project.
            while Arc::strong_count(&project) < 3 {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(1));
            }
            let mut idle = Vec::new();
            for _ in 0..2 {
                for _ in 0..MAX_PENDING {
                    idle.push(TcpStream::connect(addr).unwrap());
                }
                let mut last = idle.last().unwrap();
                last.write_all(wire::PREFACE).unwrap();
                assert!(matches!(next(last), Reply::Ready));
            }
            let admitted = projects.clients.lock().unwrap().active.len();
            drop(history);
            assert!(matches!(next(&guest), Reply::Welcome));
            assert_eq!(admitted, 1);
        });
    }

    #[test]
    fn pending_verification_does_not_block_pings_or_other_hashes() {
        let temp = crate::tests::Temp::new();
        let projects = Projects {
            root: temp.0.clone(),
            ..Projects::default()
        };
        let hello = hello();
        let project = projects.get(&hello, || Ok(())).unwrap().unwrap();
        let hash = [1; 32];
        let lock = project.files.upload(hash);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let accepted = Arc::new(listener.accept().unwrap().0);
        projects.clients.lock().unwrap().add(accepted.clone());
        thread::scope(|scope| {
            scope.spawn(|| serve(&accepted, &projects, Instant::now() + GREETING));
            let held = lock.lock().unwrap();
            let deadline = Instant::now() + GREETING;
            let next = || wire::read::<Reply>(&socket, wire::FRAME_LIMIT, deadline).unwrap();
            assert!(matches!(
                wire::greet(&socket, &hello, deadline).unwrap(),
                Reply::Welcome
            ));
            assert!(matches!(next(), Reply::People(_)));
            wire::write(&socket, &Request::Offer { hash, total: 1 }).unwrap();
            while Arc::strong_count(&lock) < 2 {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(1));
            }
            wire::write(&socket, &Request::Ping { t0: 77 }).unwrap();
            assert!(matches!(next(), Reply::Pong { t0: 77, .. }));
            let other = Sha256::digest(b"x").into();
            assert!(matches!(
                project
                    .files
                    .put(other, 1, 0, b"x".to_vec(), &crate::tests::OPEN)
                    .unwrap(),
                Reply::Uploaded(_)
            ));
            drop(held);
            assert!(matches!(next(), Reply::Resume(_, 0)));
            socket.shutdown(Shutdown::Both).unwrap();
        });
    }

    /// A server that lets one connection into each project, and somebody who has begun it.
    fn server_for_one() -> (crate::tests::Temp, Server, TcpStream, Arc<Project>) {
        let temp = crate::tests::Temp::new();
        let server =
            Server::start_configured(&temp.0, 0, None, 1_000_000, 0, 1_000_000, 1).unwrap();
        let socket = connect_to(&server, &hello()).expect("the first one");
        let projects = server.projects.upgrade().unwrap();
        let project = projects.get(&hello(), || Ok(())).unwrap().unwrap();
        (temp, server, socket, project)
    }

    fn connect_to(server: &Server, hello: &Hello) -> Option<TcpStream> {
        let socket = TcpStream::connect(server.address()).unwrap();
        let reply = wire::greet(&socket, hello, Instant::now() + GREETING).unwrap();
        matches!(reply, Reply::Welcome).then_some(socket)
    }

    /// Whether somebody gets in soon, who tries again and again as Moss does.
    fn gets_in(server: &Server) -> bool {
        let again = Hello {
            create: false,
            ..hello()
        };
        let until = Instant::now() + GREETING;
        while Instant::now() < until {
            if connect_to(server, &again).is_some() {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        false
    }

    /// The same file is checked for somebody else, or for the connection before.
    #[test]
    fn a_lost_line_gives_its_place_back_while_its_file_waits_for_another_check() {
        let (_temp, server, socket, project) = server_for_one();
        let hash = [1; 32];
        let lock = project.files.upload(hash);
        let held = lock.lock().unwrap();
        wire::write(&socket, &Request::Offer { hash, total: 1 }).unwrap();
        let until = Instant::now() + GREETING;
        while Arc::strong_count(&lock) < 2 {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(1));
        }
        drop(socket);
        let is_free = gets_in(&server);
        // It does not even wait any more, so the project can move elsewhere.
        let closed = server.close_project(hello().project);
        drop(held);
        assert!(is_free, "the place is still taken");
        closed.unwrap();
    }

    /// Otherwise somebody else could take it first, and the wait for them had no end.
    #[test]
    fn whoever_has_waited_for_a_file_keeps_it() {
        let (_temp, _server, _socket, project) = server_for_one();
        let hash = [1; 32];
        fs::write(project.folder.join(hex(&hash)), b"x").unwrap();
        let lock = project.files.upload(hash);
        let (requests, queue) = mpsc::sync_channel(1);
        requests.send(Request::Offer { hash, total: 1 }).unwrap();
        drop(requests);
        let (wake, _rx) = mpsc::sync_channel(1);
        let tx = Outbox {
            messages: Messages::default(),
            wake,
        };
        let closed = AtomicBool::new(false);
        let until = Instant::now() + GREETING;
        let wait = || {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(1));
        };
        thread::scope(|scope| {
            let held = lock.lock().unwrap();
            // It ends in the check, with the lock.
            let check = project.files.stop_checks();
            scope.spawn(|| upload_loop(&project, &tx, queue, &closed, &|_| ()));
            while Arc::strong_count(&lock) < 2 {
                wait();
            }
            let others = project.files.stop_uploads();
            drop(held);
            while Arc::strong_count(&lock) == 2 && lock.try_lock().is_ok() {
                wait();
            }
            let has_it = lock.try_lock().is_err();
            drop((others, check));
            assert!(has_it, "somebody else could take it");
        });
    }

    #[test]
    fn only_some_of_those_who_leave_give_their_place_back() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut clients = Clients::default();
        let mut people = Vec::new();
        for n in 0..=MAX_LEAVING {
            let s = Arc::new(socket.try_clone().unwrap());
            clients.add(s.clone());
            assert!(clients.complete(&s));
            clients.admit(&s, [n as u8; 16], None, false).unwrap();
            people.push(s);
        }
        people.iter().for_each(|s| clients.leave(s));
        assert_eq!(
            (clients.active.len(), clients.leaving.len()),
            (1, MAX_LEAVING)
        );
        assert_eq!(clients.workers().count(), MAX_LEAVING + 1);
        people.iter().for_each(|s| clients.remove(s));
        assert_eq!(clients.workers().count(), 0);
    }

    #[test]
    fn a_lost_line_gives_its_place_back_while_its_file_is_checked() {
        let (_temp, server, socket, project) = server_for_one();
        let hash = [1; 32];
        fs::write(project.folder.join(hex(&hash)), b"x").unwrap();
        let lock = project.files.upload(hash);
        let check = project.files.stop_checks();
        wire::write(&socket, &Request::Offer { hash, total: 1 }).unwrap();
        let until = Instant::now() + GREETING;
        while lock.try_lock().is_ok() {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(1));
        }
        drop(socket);
        let is_free = gets_in(&server);
        let closed = server.close_project(hello().project);
        drop(check);
        assert!(is_free, "the place is still taken");
        // What is checked can still get its name.
        assert_eq!(closed.err().unwrap().kind(), io::ErrorKind::TimedOut);
        server.close_project(hello().project).unwrap();
    }

    #[test]
    fn what_arrives_together_waits_for_the_disk_once() {
        let root = std::env::temp_dir().join(format!("moss-batch-{}", std::process::id()));
        // An earlier process with the same number may have left one behind.
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let hello = hello();
        let change = crate::tests::change;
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
            let accepted = Arc::new(accepted);
            projects.clients.lock().unwrap().add(accepted.clone());
            let projects = &projects;
            scope.spawn(move || serve(&accepted, projects, Instant::now() + GREETING));
            let (mut acks, mut history, mut pong_after) = (Vec::new(), Vec::new(), None);
            let deadline = Instant::now() + crate::tests::LIMIT;
            while acks.len() < 10 || history.len() < 9 {
                assert!(Instant::now() < deadline);
                match wire::read(&socket, wire::FRAME_LIMIT, deadline).unwrap() {
                    Reply::Ack(id, number) => acks.push((id[15], number)),
                    Reply::Change(number, change) => history.push((change.id[15], number)),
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
        let project = projects.get(&hello, || Ok(())).unwrap().unwrap();
        // One of them for the opening.
        assert!(project.log.lock().unwrap().syncs <= 4);
        fs::remove_dir_all(root).unwrap();
    }
}
