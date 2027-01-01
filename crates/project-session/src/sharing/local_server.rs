//! The server inside Moss. It only listens on this Mac.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::{self, JoinHandle};

use moss_project_model::FileHash;
use moss_sharing::{ClosedProject, HostedProject, Id, Server};

use crate::profile::server_folder;
use crate::{Profile, SessionError};

const UNUSABLE: &str = "The server inside Moss could not start";

/// All projects that are shared with one profile use the same server, also while
/// the window opens the next one before it closes the last one.
///
/// It stops when the last one closes. That can take a moment, so it happens on a
/// thread of its own.
pub(super) struct LocalServer {
    folder: PathBuf,
    address: SocketAddr,
    server: Option<Server>,
}

enum Entry {
    Running(Weak<LocalServer>),
    Stopping(JoinHandle<()>),
}

/// The servers of this process by their folder.
static SERVERS: Mutex<BTreeMap<PathBuf, Entry>> = Mutex::new(BTreeMap::new());

fn servers() -> MutexGuard<'static, BTreeMap<PathBuf, Entry>> {
    // Every change of the map is complete, so a panic elsewhere has not harmed it.
    SERVERS.lock().unwrap_or_else(PoisonError::into_inner)
}

impl LocalServer {
    /// Returns the server and whether this call started it. A new server takes the same
    /// port as the last time, unless another program uses that now.
    pub fn start(profile: &Profile) -> Result<(Arc<Self>, bool), SessionError> {
        let folder = profile.server_folder();
        let running = servers().remove(&folder);
        let running = match running {
            Some(Entry::Running(host)) => host.upgrade(),
            Some(Entry::Stopping(thread)) => {
                // It still has the port. A panic in there has released it, too.
                let _ = thread.join();
                None
            }
            None => None,
        };
        let (host, started) = match running {
            Some(host) => (host, false),
            None => {
                let server = start_server(&folder, profile.server_port())
                    .map_err(|error| SessionError::Io(UNUSABLE, error))?;
                let host = Arc::new(Self {
                    folder: folder.clone(),
                    address: server.address(),
                    server: Some(server),
                });
                (host, true)
            }
        };
        servers().insert(folder, Entry::Running(Arc::downgrade(&host)));
        profile.set_server_port(host.address.port())?;
        Ok((host, started))
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn host_project(self: Arc<Self>, project: Id) -> Result<Hosted, SessionError> {
        let server = self.server.as_ref().expect("running local server");
        let project = server
            .host_project(project)
            .map_err(|error| SessionError::Io(UNUSABLE, error))?;
        Ok(Hosted {
            _project: project,
            _server: self,
        })
    }

    /// How many changes the server has, if somebody works on the project.
    pub fn count_changes(&self, project: &Id) -> Option<u64> {
        self.server.as_ref()?.count_changes(*project)
    }

    /// Nobody can work on the project here until the result is dropped.
    pub fn close_project(self: Arc<Self>, project: &Id) -> io::Result<Closed> {
        let server = self.server.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        Ok(Closed {
            project: server.close_project(*project)?,
            _host: self,
        })
    }
}

/// Keeps a project open to guests and keeps its server running, in that drop order.
pub(super) struct Hosted {
    _project: HostedProject,
    _server: Arc<LocalServer>,
}

/// A project that is about to leave this Mac.
pub(super) struct Closed {
    // Before the server, which stops with its last project.
    project: ClosedProject,
    _host: Arc<LocalServer>,
}

impl Closed {
    /// How many changes the server here has.
    pub fn changes(&self) -> u64 {
        self.project.changes()
    }

    /// It is somewhere else now. From now on, the old invitation is refused.
    pub fn retire(self) -> io::Result<()> {
        self.project.retire()
    }
}

/// As [`Closed::retire`], for a project that has left already.
pub(super) fn retire(profile: &Profile, project: &Id) -> io::Result<()> {
    let folder = profile.server_folder();
    let running = match servers().get(&folder) {
        Some(Entry::Running(host)) => host.upgrade(),
        _ => None,
    };
    match running {
        Some(host) => host.close_project(project)?.retire(),
        None => moss_sharing::retire_project(&folder, *project),
    }
}

fn start_server(folder: &Path, port: Option<u16>) -> io::Result<Server> {
    if let Some(port) = port {
        match Server::start_local(folder, port) {
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {}
            result => return result,
        }
    }
    // Port 0 lets the system choose a free one.
    Server::start_local(folder, 0)
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        let server = self.server.take();
        let thread = thread::spawn(move || drop(server));
        servers().insert(self.folder.clone(), Entry::Stopping(thread));
    }
}

// ---- which projects are ours ------------------------------------------------

/// Where the server keeps a project. Its changes are in there, and its files.
pub(super) fn folder_of(profile: &Path, project: &Id) -> PathBuf {
    let name = format!("{:032x}", u128::from_be_bytes(*project));
    server_folder(profile).join(name)
}

/// Whether a project is shared from the profile in this folder. Otherwise somebody else's
/// server has it.
pub(super) fn is_host_of(profile: &Path, project: &Id) -> bool {
    folder_of(profile, project).is_dir()
}

/// The files that it has for that project. Not those that are still on their way.
pub(super) fn files_of(profile: &Profile, project: &Id) -> Vec<FileHash> {
    let entries = fs::read_dir(folder_of(profile.folder(), project));
    let names = entries.into_iter().flatten().flatten();
    names
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .collect()
}

/// Before the invitation is written: without this folder, Moss would look for the
/// server elsewhere after a crash.
pub(super) fn make_room_for(profile: &Profile, project: &Id) -> Result<(), SessionError> {
    fs::create_dir_all(folder_of(profile.folder(), project))
        .map_err(|error| SessionError::Io("The project could not be shared", error))
}

#[cfg(test)]
mod tests {
    use std::net::TcpStream;

    use super::*;
    use crate::support::TempFolder;

    fn profile() -> (TempFolder, Profile) {
        let folder = TempFolder::new("host");
        let (profile, _) = Profile::open(folder.path()).unwrap();
        (folder, profile)
    }

    #[test]
    fn it_runs_as_long_as_somebody_uses_it() {
        let (_folder, profile) = profile();
        let (first, started) = LocalServer::start(&profile).unwrap();
        assert!(started);
        let address = first.address();
        assert!(address.ip().is_loopback());
        assert_eq!(profile.server_port(), Some(address.port()));
        let (second, started) = LocalServer::start(&profile).unwrap();
        assert!(!started);
        assert_eq!(second.address(), address);
        drop(first);
        assert!(TcpStream::connect(address).is_ok());
        drop(second);
        // At once, while the old one is perhaps still there.
        for _ in 0..5 {
            let (host, started) = LocalServer::start(&profile).unwrap();
            assert!(started);
            assert_eq!(host.address(), address);
        }
        // Waits until the last one is gone.
        if let Some(Entry::Stopping(thread)) = servers().remove(&profile.server_folder()) {
            thread.join().unwrap();
        }
        assert!(TcpStream::connect(address).is_err());
    }

    #[test]
    fn the_server_finds_the_folder_that_was_made_for_it() {
        // The name of the folder is up to `moss-sharing`.
        let (_folder, profile) = profile();
        let (host, _) = LocalServer::start(&profile).unwrap();
        let invite = moss_sharing::Invite::new(host.address()).unwrap();
        assert!(!is_host_of(profile.folder(), &invite.project));
        make_room_for(&profile, &invite.project).unwrap();
        let _hosted = host.host_project(invite.project).unwrap();
        let client = moss_sharing::Client::create(moss_sharing::ClientConfig {
            address: invite.address,
            key: None,
            tls: Default::default(),
            project: invite.project,
            secret: invite.secret,
            person: [1; 16],
            name: String::new(),
            colour: 0,
            seen: 0,
        });
        let start = std::time::Instant::now();
        while !client.poll().contains(&moss_sharing::Event::Connected) {
            assert!(start.elapsed().as_secs() < 20);
            thread::sleep(std::time::Duration::from_millis(1));
        }
        let projects = fs::read_dir(profile.server_folder()).unwrap();
        let projects = projects.filter(|entry| entry.as_ref().unwrap().path().is_dir());
        assert_eq!(projects.count(), 1);
        assert!(
            folder_of(profile.folder(), &invite.project)
                .join("changes")
                .exists()
        );
    }
}
