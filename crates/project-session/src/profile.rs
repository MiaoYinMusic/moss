//! What belongs to one person on this computer, whatever project is open.

use std::cell::{Cell, Ref, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use moss_project_model::{ChangeId, Editor, FolderLock, Person, PersonId, SlotId, project_file};

use crate::{FavoritesFile, SessionError, file_sync, plugin_favorites};
use moss_sharing::{Address, ClockCorrection, ServerLink, TlsOptions};

const MAX_SERVERS: usize = 16;

/// The file of the changes, which a copy does not share, and the alternative.
type SongPlace = (project_file::FileId, ChangeId);

/// None if the song is on no disk.
fn song_place(editor: &Editor) -> Option<SongPlace> {
    Some((editor.folder()?.log_file_id(), editor.alternative()))
}

/// A checked address and a syntactically valid key, if supplied.
#[derive(Clone, PartialEq, Eq)]
pub struct SavedServer {
    address: Address,
    key: Option<[u8; 32]>,
}

impl std::fmt::Debug for SavedServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedServer")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

impl SavedServer {
    pub fn parse(text: &str, key: &str) -> Result<Self, SessionError> {
        let text = text.trim();
        if text.starts_with("moss+server://") {
            return text
                .parse::<ServerLink>()
                .map(Self::from)
                .map_err(SessionError::say);
        }
        let address = text.parse().map_err(SessionError::say)?;
        let key = (!key.trim().is_empty())
            .then(|| moss_sharing::parse_key(key))
            .transpose()
            .map_err(SessionError::say)?;
        Ok(Self { address, key })
    }

    fn stored(address: &str, key: &str) -> Option<Self> {
        // A server link may also point at a loopback listener.
        if key.is_empty() {
            Self::parse(address, "").ok()
        } else {
            Self::parse(&format!("moss+server://{address}/{key}"), "").ok()
        }
    }

    pub fn address(&self) -> &Address {
        &self.address
    }

    pub fn link(&self) -> Option<ServerLink> {
        Some(ServerLink {
            address: self.address.clone(),
            key: self.key?,
        })
    }

    fn key_text(&self) -> String {
        use std::fmt::Write;
        let mut text = String::new();
        if let Some(key) = self.key {
            for byte in key {
                // Writing to a String cannot fail.
                let _ = write!(text, "{byte:02x}");
            }
        }
        text
    }

    /// Blocks on the network. Run on a worker.
    pub fn check(&self, tls: &TlsOptions) -> io::Result<()> {
        match &self.key {
            Some(key) => moss_sharing::check_key(&self.address, key, tls),
            None => moss_sharing::check_server(&self.address, tls),
        }
    }
}

impl From<ServerLink> for SavedServer {
    fn from(link: ServerLink) -> Self {
        Self {
            address: link.address,
            key: Some(link.key),
        }
    }
}

const FILE: &str = "profile.txt";
const LOCK: &str = "profile.lock";
const UNUSABLE: &str = "Moss cannot use its folder for settings";

/// A folder with who works here and what sharing needs to remember. Two copies of
/// Moss on one Mac have a profile each.
///
/// Only one copy of Moss can have it open. The window puts its own files next to
/// it, such as its settings and the list of recent projects.
pub struct Profile {
    folder: PathBuf,
    /// Only for this launch. Never serialized with the profile.
    pub(crate) monitor_anyway: std::cell::Cell<bool>,
    /// The plug-ins that a close has already named since Moss was started, and in which song.
    warned_plugins: RefCell<BTreeSet<(SlotId, SongPlace)>>,
    data: RefCell<Data>,
    server_save_failed: Cell<bool>,
    tls: RefCell<moss_sharing::TlsOptions>,
    plugin_favorites: FavoritesFile,
    _lock: FolderLock,
}

#[derive(Clone, PartialEq)]
struct Data {
    me: Person,
    server_port: Option<u16>,
    servers: Vec<SavedServer>,
    chosen: Option<usize>,
    server_incomplete: bool,
    connections: BTreeMap<(u128, String), bool>,
    /// By the address of the server.
    clocks: BTreeMap<String, ClockCorrection>,
    /// Lines of a newer version of Moss.
    unknown: Vec<String>,
}

impl Profile {
    /// Opens the folder, or makes a new profile with an id of its own. The string
    /// says what was repaired, for the user.
    pub fn open(folder: &Path) -> Result<(Self, Option<String>), SessionError> {
        let error = |error| SessionError::Io(UNUSABLE, error);
        fs::create_dir_all(folder).map_err(error)?;
        let lock = FolderLock(File::create(folder.join(LOCK)).map_err(error)?);
        match lock.0.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(SessionError::Say(format!(
                    "Moss is running already with the profile in {}. Use that window, or \
                     start a second Moss with --profile and another folder.",
                    folder.display()
                )));
            }
            Err(TryLockError::Error(why)) => return Err(error(why)),
        }
        let path = folder.join(FILE);
        let stored = match fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(why) if why.kind() == io::ErrorKind::NotFound => None,
            Err(why) => return Err(error(why)),
        };
        let parsed = (stored.as_deref())
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(Data::parse);
        let mut repaired = None;
        if stored.is_some() && parsed.is_none() {
            let kept = unused_name(folder).map_err(error)?;
            fs::rename(&path, &kept).map_err(error)?;
            repaired = Some(format!(
                "The profile was damaged, and Moss has made a new one. In projects that you \
                 have shared, you are now another person. The old file is {}.",
                kept.display()
            ));
        }
        let is_new = parsed.is_none();
        let profile = Self {
            folder: folder.to_owned(),
            monitor_anyway: Default::default(),
            warned_plugins: RefCell::default(),
            tls: RefCell::default(),
            server_save_failed: Cell::new(false),
            data: RefCell::new(parsed.unwrap_or_else(Data::new)),
            plugin_favorites: FavoritesFile::open(folder.join(plugin_favorites::FILE)),
            _lock: lock,
        };
        if is_new {
            profile.save(&profile.data.borrow())?;
        }
        Ok((profile, repaired))
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn plugin_favorites(&self) -> &FavoritesFile {
        &self.plugin_favorites
    }

    /// Those of these plug-ins that no close has named yet. Now one has.
    pub(crate) fn not_yet_named<'a>(
        &self,
        editor: &Editor,
        unsaved: impl Iterator<Item = (SlotId, &'a str, &'a str)>,
    ) -> Vec<(String, String)> {
        let place = song_place(editor);
        let mut warned = self.warned_plugins.borrow_mut();
        unsaved
            .filter(|(slot, ..)| place.is_none_or(|place| warned.insert((*slot, place))))
            .map(|(_, plugin, track)| (plugin.to_owned(), track.to_owned()))
            .collect()
    }

    /// The next loss of its settings is news again.
    pub(crate) fn plugin_saved(&self, editor: &Editor, slot: SlotId) {
        let mut warned = self.warned_plugins.borrow_mut();
        if !warned.is_empty()
            && let Some(place) = song_place(editor)
        {
            warned.remove(&(slot, place));
        }
    }

    /// Who works here. The id never changes; it is in all shared projects.
    pub fn me(&self) -> Ref<'_, Person> {
        Ref::map(self.data.borrow(), |data| &data.me)
    }

    /// Takes over the name and the colour (0xRRGGBB) from the settings. An open
    /// session needs [`Session::set_me`](crate::Session::set_me) instead.
    pub fn set_me(&self, name: &str, colour: Option<u32>) -> Result<(), SessionError> {
        self.change(|data| {
            // One line of the file, and what `moss-sharing` accepts.
            let name: String = name.chars().filter(|c| !c.is_control()).collect();
            let end = name.floor_char_boundary(moss_sharing::MAX_NAME);
            data.me.name = name[..end].trim().to_owned();
            data.me.colour = colour.map(|colour| colour & 0xff_ff_ff);
        })
    }
}

impl Profile {
    pub fn servers(&self) -> Vec<SavedServer> {
        self.data.borrow().servers.clone()
    }

    pub(crate) fn has_server_key(&self) -> bool {
        let data = self.data.borrow();
        !self.server_unsaved() && data.chosen.is_some_and(|i| data.servers[i].key.is_some())
    }

    /// Whether one of the servers in the settings has this address.
    pub(crate) fn has_server(&self, address: &Address) -> bool {
        let data = self.data.borrow();
        data.servers.iter().any(|server| server.address == *address)
    }

    pub fn chosen_server(&self) -> Option<SavedServer> {
        if self.server_unsaved() {
            return None;
        }
        let data = self.data.borrow();
        Some(data.servers[data.chosen?].clone())
    }

    pub fn server_address(&self) -> String {
        self.chosen_server()
            .map(|s| s.address.to_string())
            .unwrap_or_default()
    }

    pub fn server_key(&self) -> String {
        self.chosen_server()
            .map(|s| s.key_text())
            .unwrap_or_default()
    }

    pub fn server_unsaved(&self) -> bool {
        self.server_save_failed.get() || self.data.borrow().server_incomplete
    }

    /// The first server is the default. Adding another leaves the choice alone,
    /// including an explicit choice of This Mac.
    pub fn add_server(&self, server: SavedServer) -> Result<(), SessionError> {
        let first = self.data.borrow().servers.is_empty() && !self.server_unsaved();
        self.store_server(server, first)
    }

    // After a failed write the saved destination is no longer the user's
    // choice. Unrelated changes to the server list must not reset this guard.
    fn save_server(
        &self,
        destination: bool,
        change: impl FnOnce(&mut Data),
    ) -> Result<(), SessionError> {
        self.change(change).inspect_err(|_| {
            if destination {
                self.server_save_failed.set(true);
            }
        })
    }

    fn store_server(&self, server: SavedServer, choose: bool) -> Result<(), SessionError> {
        let address = server.address.to_string();
        let index = self.data.borrow().index(&address);
        if index.is_none() && self.data.borrow().servers.len() >= MAX_SERVERS {
            return Err(SessionError::say(
                "Remove a server first. Moss can remember up to 16 servers.",
            ));
        }
        let replacing = index.is_some() && index == self.data.borrow().chosen;
        self.save_server(choose || replacing, |data| {
            let i = index.unwrap_or(data.servers.len());
            if i == data.servers.len() {
                data.servers.push(server);
            } else {
                data.servers[i] = server;
            }
            if choose {
                data.chosen = Some(i);
                data.server_incomplete = false;
            }
        })?;
        if choose {
            self.server_save_failed.set(false);
        }
        Ok(())
    }

    pub fn remove_server(&self, address: &str) -> Result<(), SessionError> {
        let Some(i) = self.data.borrow().index(address) else {
            return Ok(());
        };
        let chosen = self.data.borrow().chosen == Some(i);
        self.save_server(chosen, |data| {
            data.servers.remove(i);
            data.chosen = data
                .chosen
                .filter(|&n| n != i)
                .map(|n| if n > i { n - 1 } else { n });
        })
    }

    /// An empty address selects This Mac.
    pub fn choose_server(&self, address: &str) -> Result<(), SessionError> {
        let index = self.data.borrow().index(address);
        if index.is_none() && !address.is_empty() {
            return Err(SessionError::say("Add this server first."));
        }
        self.save_server(true, |data| {
            data.chosen = index;
            data.server_incomplete = false;
        })?;
        self.server_save_failed.set(false);
        Ok(())
    }

    /// Add and choose in one write.
    pub fn set_server(&self, address: &str, key: &str) -> Result<(), SessionError> {
        self.server_save_failed.set(true);
        if address.trim().is_empty() {
            return self.choose_server("");
        }
        self.store_server(SavedServer::parse(address, key)?, true)
    }

    /// For callers editing the chosen server in place. A draft in Add Server
    /// doesn't change the destination until it is confirmed.
    pub fn edit_server(&self, address: &str, key: &str) -> Result<(), SessionError> {
        self.server_save_failed.set(true);
        match SavedServer::parse(address, key) {
            Ok(server) => self.store_server(server, true),
            Err(error) => {
                self.save_server(true, |data| {
                    if let Some(i) = data.chosen.take() {
                        data.servers.remove(i);
                    }
                    data.server_incomplete = true;
                })?;
                Err(error)
            }
        }
    }

    pub(crate) fn connection(&self, invite: &moss_sharing::Invite) -> Option<bool> {
        self.connection_to(&invite.address, invite.project)
    }

    /// Whether this project may connect to that server. `None` if nobody was asked yet.
    pub fn connection_to(&self, server: &Address, project: moss_sharing::Id) -> Option<bool> {
        if matches!(server, Address::Local(_)) {
            return Some(true);
        }
        let id = connection_id(server, project);
        self.data.borrow().connections.get(&id).copied()
    }

    pub(crate) fn remember_connection(
        &self,
        invite: &moss_sharing::Invite,
        allow: bool,
    ) -> Result<(), SessionError> {
        if matches!(invite.address, moss_sharing::Address::Tls { .. }) {
            self.change(|data| {
                let id = connection_id(&invite.address, invite.project);
                data.connections.insert(id, allow);
            })?;
        }
        Ok(())
    }

    /// From the last connection to that server, for edits without one.
    pub(crate) fn clock_correction(&self, server: &Address) -> Option<ClockCorrection> {
        self.data.borrow().clocks.get(&server_id(server)).copied()
    }

    /// Call it as often as you like. It only writes what makes a difference.
    pub(crate) fn remember_clock(&self, server: &Address, correction: ClockCorrection) {
        let known = self.clock_correction(server);
        let change = (correction.now()).saturating_sub(known.map_or(0, |known| known.now()));
        if change.saturating_abs() < ClockCorrection::TOLERANCE_MS {
            return;
        }
        let mut data = self.data.borrow_mut();
        data.clocks.insert(server_id(server), correction);
        // Nobody can do anything about an error here. The next change of the profile brings it
        // to the disk, too.
        let _ = self.save(&data);
    }

    /// Only for this launch. Trust anchors and name overrides never travel
    /// with an invitation or a project.
    pub fn set_tls_options(&self, options: moss_sharing::TlsOptions) {
        self.tls.replace(options);
    }

    pub fn tls_options(&self) -> moss_sharing::TlsOptions {
        self.tls.borrow().clone()
    }

    /// Where the server inside Moss keeps the projects that are shared from here.
    pub(crate) fn server_folder(&self) -> PathBuf {
        server_folder(&self.folder)
    }

    /// The port that the server had the last time. Invitations contain it, so it
    /// should stay the same.
    pub(crate) fn server_port(&self) -> Option<u16> {
        self.data.borrow().server_port
    }

    pub(crate) fn set_server_port(&self, port: u16) -> Result<(), SessionError> {
        self.change(|data| data.server_port = Some(port))
    }
}

impl Profile {
    fn change(&self, change: impl FnOnce(&mut Data)) -> Result<(), SessionError> {
        let mut data = self.data.borrow().clone();
        change(&mut data);
        if data != *self.data.borrow() {
            self.save(&data)?;
            *self.data.borrow_mut() = data;
        }
        Ok(())
    }

    fn save(&self, data: &Data) -> Result<(), SessionError> {
        // In two steps, so that a crash leaves the old file or the new one. The
        // lock makes this the only writer.
        let new = self.folder.join("profile.new");
        let write = || {
            // A previous launch could have left a public file or a link here.
            match fs::remove_file(&new) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            let mut file = project_file::create_new(&new)?;
            file.write_all(data.encode().as_bytes())?;
            file_sync::sync(&file)?;
            project_file::replace(&new, &self.folder.join(FILE))
        };
        write().map_err(|error| SessionError::Io("The profile could not be saved", error))
    }
}

/// The same of a profile that is only known by its folder.
pub(crate) fn server_folder(profile: &Path) -> PathBuf {
    profile.join("server")
}

fn connection_id(server: &Address, project: moss_sharing::Id) -> (u128, String) {
    (u128::from_be_bytes(project), server_id(server))
}

fn server_id(address: &Address) -> String {
    address.to_string().to_ascii_lowercase()
}

impl Data {
    fn new() -> Self {
        Self {
            me: Person {
                id: PersonId::generate(),
                name: "Musician".into(),
                colour: None,
            },
            server_port: None,
            servers: Vec::new(),
            chosen: None,
            server_incomplete: false,
            connections: BTreeMap::new(),
            clocks: BTreeMap::new(),
            unknown: Vec::new(),
        }
    }

    fn index(&self, address: &str) -> Option<usize> {
        self.servers
            .iter()
            .position(|s| s.address.to_string().eq_ignore_ascii_case(address.trim()))
    }

    fn encode(&self) -> String {
        let mut lines = vec![
            format!("me.id = {:032x}", self.me.id.raw()),
            format!("me.name = {}", self.me.name),
        ];
        lines.extend(self.me.colour.map(|c| format!("me.colour = {c:06x}")));
        lines.extend(self.server_port.map(|port| format!("server.port = {port}")));
        // 0.2.2 reads just this pair and preserves the other lines verbatim.
        let chosen = self.chosen.map(|i| &self.servers[i]);
        lines.push(format!(
            "server.address = {}",
            chosen.map(|s| s.address.to_string()).unwrap_or_default()
        ));
        lines.push(format!(
            "server.key = {}",
            chosen.map(SavedServer::key_text).unwrap_or_default()
        ));
        for (i, server) in self.servers.iter().enumerate() {
            if Some(i) != self.chosen {
                lines.push(
                    format!("server.other = {} {}", server.address, server.key_text())
                        .trim_end()
                        .to_owned(),
                );
            }
        }
        if self.server_incomplete {
            lines.push("server.incomplete = true".into());
        }
        for ((project, server), allow) in &self.connections {
            lines.push(format!("server.connect = {project:032x} {server} {allow}"));
        }
        for (server, clock) in &self.clocks {
            let (by, started) = (clock.milliseconds, clock.started_ms);
            lines.push(format!("server.clock = {server} {by} {started}"));
        }
        lines.extend_from_slice(&self.unknown);
        lines.join("\n") + "\n"
    }

    /// `None` if it is damaged. Without the id, nothing else is worth keeping.
    fn parse(text: &str) -> Option<Self> {
        let mut data = Self::new();
        let mut has_id = false;
        let (mut address, mut secret) = ("", "");
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let (key, value) = line.split_once('=')?;
            let value = value.trim();
            match key.trim() {
                "me.id" => {
                    data.me.id = PersonId::from_raw(u128::from_str_radix(value, 16).ok()?);
                    has_id = true;
                }
                "me.name" => data.me.name = value.into(),
                "me.colour" => data.me.colour = Some(u32::from_str_radix(value, 16).ok()?),
                "server.address" => address = value,
                "server.key" => secret = value,
                "server.other" => {
                    let (host, key) = value.split_once(' ').unwrap_or((value, ""));
                    if data.index(host).is_none()
                        && let Some(server) = SavedServer::stored(host, key)
                    {
                        data.servers.push(server);
                    }
                }
                "server.incomplete" => data.server_incomplete = value.parse().ok()?,
                "server.connect" => {
                    let (project, rest) = value.split_once(' ')?;
                    let (server, allow) = rest.split_once(' ')?;
                    let project = u128::from_str_radix(project, 16).ok()?;
                    data.connections
                        .insert((project, server.into()), allow.parse().ok()?);
                }
                "server.clock" => {
                    // Not worth a new profile if it is damaged.
                    let mut parts = value.split(' ');
                    if let Some(server) = parts.next()
                        && let Some(Ok(milliseconds)) = parts.next().map(str::parse)
                        && let Some(Ok(started_ms)) = parts.next().map(str::parse)
                    {
                        let clock = ClockCorrection {
                            milliseconds,
                            started_ms,
                        };
                        data.clocks.insert(server.into(), clock);
                    }
                }
                "server.port" => data.server_port = Some(value.parse().ok()?),
                _ => data.unknown.push(line.into()),
            }
        }
        if !address.is_empty() {
            if let Some(chosen) = SavedServer::stored(address, secret) {
                // An older Moss may have chosen one of the preserved servers.
                if let Some(i) = data.index(address) {
                    data.servers.remove(i);
                }
                data.servers.insert(0, chosen);
                data.chosen = Some(0);
            } else {
                data.server_incomplete = true;
            }
        }
        has_id.then_some(data)
    }
}

fn unused_name(folder: &Path) -> io::Result<PathBuf> {
    let mut number = 1;
    loop {
        let path = folder.join(format!("profile-{number}.damaged"));
        if !path.try_exists()? {
            return Ok(path);
        }
        number += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::TempFolder;

    #[cfg(target_os = "macos")]
    #[test]
    fn the_profile_keeps_the_server_port_without_a_full_flush() {
        use crate::file_sync::with_full_sync_error;

        let folder = TempFolder::new("profile");
        let (profile, _) = Profile::open(folder.path()).unwrap();
        with_full_sync_error(io::ErrorKind::Unsupported, || profile.set_server_port(4777)).unwrap();
        drop(profile);

        let (profile, _) = Profile::open(folder.path()).unwrap();
        assert_eq!(profile.server_port(), Some(4777));
    }

    /// It has copies of all open files, until it runs.
    #[test]
    fn a_closed_profile_can_be_opened_while_a_program_starts() {
        let folder = TempFolder::new("profile");
        let (profile, _) = Profile::open(folder.path()).unwrap();
        let _copy = profile._lock.0.try_clone().unwrap();
        drop(profile);
        let again = Profile::open(folder.path());
        assert_eq!(again.err().map(|error| error.to_string()), None);
    }

    #[test]
    fn a_profile_remembers_who_works_here() {
        let folder = TempFolder::new("profile");
        let (profile, repaired) = Profile::open(folder.path()).unwrap();
        assert_eq!(repaired, None);
        let id = profile.me().id;
        profile.set_me(" 冬\n天 = Anna ", Some(0x12_34_56)).unwrap();
        profile.set_server_port(4777).unwrap();
        profile
            .set_server("relay.moss.test:8443", &"ab".repeat(32))
            .unwrap();
        assert!(profile.set_server("127.0.0.1:80", "").is_err());
        assert!(profile.set_server("other.test:81", "bad").is_err());
        let me = profile.me().clone();
        assert_eq!((me.id, &*me.name), (id, "冬天 = Anna"));
        drop(profile);

        let (profile, repaired) = Profile::open(folder.path()).unwrap();
        assert_eq!(repaired, None);
        assert_eq!(*profile.me(), me);
        assert_eq!(profile.server_port(), Some(4777));
        assert_eq!(profile.server_address(), "relay.moss.test:8443");
        assert_eq!(profile.server_key(), "ab".repeat(32));
    }

    #[test]
    fn an_empty_remote_choice_survives_reopening_without_the_old_key() {
        let folder = TempFolder::new("unfinished-server");
        let (profile, _) = Profile::open(folder.path()).unwrap();
        let key = "ab".repeat(32);
        profile.set_server("relay.moss.test:8443", &key).unwrap();
        assert!(profile.edit_server(" ", "").is_err());
        drop(profile);
        let text = fs::read_to_string(folder.path().join(FILE)).unwrap();
        assert!(!text.contains("relay.moss.test") && !text.contains(&key));
        let (profile, _) = Profile::open(folder.path()).unwrap();
        assert!(profile.server_unsaved());
        profile.set_server("", "").unwrap();
        assert!(!profile.server_unsaved());
    }

    #[cfg(unix)]
    #[test]
    fn a_leftover_profile_cannot_make_a_key_public() {
        use std::os::unix::fs::PermissionsExt;
        let folder = TempFolder::new("private");
        let (profile, _) = Profile::open(folder.path()).unwrap();
        let old = folder.path().join("profile.new");
        fs::write(&old, "").unwrap();
        fs::set_permissions(&old, fs::Permissions::from_mode(0o644)).unwrap();
        let alias = folder.path().join("alias");
        fs::hard_link(&old, &alias).unwrap();
        profile
            .set_server("relay.moss.test:8443", &"ab".repeat(32))
            .unwrap();
        let stored = fs::metadata(folder.path().join(FILE)).unwrap();
        assert_eq!(stored.permissions().mode() & 0o777, 0o600);
        assert!(fs::read(alias).unwrap().is_empty());
    }

    #[test]
    fn decisions_survive_restart_and_apply_only_to_that_project_and_server() {
        let folder = TempFolder::new("decisions");
        let (profile, _) = Profile::open(folder.path()).unwrap();
        let mut first = moss_sharing::Invite::new(
            "relay.moss.test:8443"
                .parse::<moss_sharing::Address>()
                .unwrap(),
        )
        .unwrap();
        let second = moss_sharing::Invite::new(first.address.clone()).unwrap();
        profile.remember_connection(&first, true).unwrap();
        assert_eq!(profile.connection(&second), None);
        profile.remember_connection(&second, false).unwrap();
        drop(profile);
        let (profile, _) = Profile::open(folder.path()).unwrap();
        assert_eq!(profile.connection(&first), Some(true));
        assert_eq!(profile.connection(&second), Some(false));
        first.address = "relay.moss.test:9443".parse().unwrap();
        assert_eq!(profile.connection(&first), None);
        first.address = "other.moss.test:8443".parse().unwrap();
        assert_eq!(profile.connection(&first), None);
    }

    #[test]
    fn the_clock_of_a_server_survives_restart_and_is_written_only_when_it_matters() {
        let folder = TempFolder::new("clock");
        let path = folder.path().join(FILE);
        let (profile, _) = Profile::open(folder.path()).unwrap();
        let server: Address = "Relay.moss.test:8443".parse().unwrap();
        let other: Address = "relay.moss.test:9443".parse().unwrap();
        // A clock that is right leaves no trace.
        profile.remember_clock(&server, ClockCorrection::new(400));
        assert_eq!(profile.clock_correction(&server), None);
        let fast = ClockCorrection::new(-180_000);
        profile.remember_clock(&server, fast);
        profile.remember_clock(&server, ClockCorrection::new(-180_400));
        assert_eq!(profile.clock_correction(&server), Some(fast));
        drop(profile);

        let (profile, repaired) = Profile::open(folder.path()).unwrap();
        assert_eq!(repaired, None);
        assert_eq!(profile.clock_correction(&server), Some(fast));
        assert_eq!(profile.clock_correction(&other), None);
        // The clock went forward ten minutes while Moss was running.
        let old = ClockCorrection {
            started_ms: fast.started_ms - 600_000,
            ..fast
        };
        profile.data.borrow_mut().clocks = BTreeMap::from([(server_id(&server), old)]);
        profile.save(&profile.data.borrow()).unwrap();
        drop(profile);

        let (profile, _) = Profile::open(folder.path()).unwrap();
        assert_eq!(profile.clock_correction(&server).unwrap().now(), 0);
        let moved = ClockCorrection::new(old.milliseconds - 600_000);
        profile.remember_clock(&server, moved);
        drop(profile);

        let (profile, _) = Profile::open(folder.path()).unwrap();
        assert_eq!(profile.clock_correction(&server), Some(moved));
        assert_eq!(moved.now(), -780_000);
        // The same correction counts again when somebody has set the clock since.
        profile.data.borrow_mut().clocks = BTreeMap::from([(server_id(&server), old)]);
        profile.remember_clock(&server, fast);
        assert_eq!(profile.clock_correction(&server), Some(fast));
        // The clock is right now.
        let right = ClockCorrection::new(0);
        profile.remember_clock(&server, right);
        assert_eq!(profile.clock_correction(&server), Some(right));
        drop(profile);

        let text = fs::read_to_string(&path).unwrap() + "server.clock = a.test:1 soon\n";
        fs::write(&path, text).unwrap();
        let (profile, repaired) = Profile::open(folder.path()).unwrap();
        assert_eq!(repaired, None);
        assert_eq!(profile.clock_correction(&server), Some(right));
    }

    #[test]
    fn two_folders_are_two_people() {
        let (a, b) = (TempFolder::new("a"), TempFolder::new("b"));
        let (a, _) = Profile::open(a.path()).unwrap();
        let (b, _) = Profile::open(b.path()).unwrap();
        assert_ne!(a.me().id, b.me().id);
        assert_ne!(a.server_folder(), b.server_folder());
    }

    #[test]
    fn only_one_moss_uses_a_profile() {
        let folder = TempFolder::new("lock");
        let first = Profile::open(folder.path()).unwrap();
        let Err(error) = Profile::open(folder.path()) else {
            panic!("opened twice");
        };
        assert!(error.to_string().contains("--profile"), "{error}");
        drop(first);
        Profile::open(folder.path()).unwrap();
    }

    #[test]
    fn a_damaged_profile_is_kept_and_replaced() {
        let folder = TempFolder::new("damaged");
        for (number, text) in ["me.id = xyz", "nonsense", "me.name = Anna", "\u{0}"]
            .iter()
            .enumerate()
        {
            fs::write(folder.path().join(FILE), text).unwrap();
            let (profile, repaired) = Profile::open(folder.path()).unwrap();
            assert!(repaired.unwrap().contains(".damaged"));
            let id = profile.me().id;
            drop(profile);
            let kept = folder
                .path()
                .join(format!("profile-{}.damaged", number + 1));
            assert_eq!(fs::read_to_string(kept).unwrap(), *text);
            let (profile, repaired) = Profile::open(folder.path()).unwrap();
            assert_eq!((profile.me().id, repaired), (id, None));
        }
    }

    #[test]
    fn lines_of_a_newer_moss_survive() {
        let folder = TempFolder::new("newer");
        drop(Profile::open(folder.path()).unwrap());
        let path = folder.path().join(FILE);
        let text = fs::read_to_string(&path).unwrap() + "new.thing = 1 = 2\n";
        fs::write(&path, text).unwrap();
        let (profile, _) = Profile::open(folder.path()).unwrap();
        profile.set_me("Ben", None).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("new.thing = 1 = 2\n"), "{text}");
        assert!(text.contains("me.name = Ben\n"), "{text}");
    }

    #[test]
    fn a_long_name_is_cut_between_characters() {
        let folder = TempFolder::new("long");
        let (profile, _) = Profile::open(folder.path()).unwrap();
        profile.set_me(&"冬".repeat(100), None).unwrap();
        assert_eq!(profile.me().name, "冬".repeat(42));
    }

    #[test]
    fn old_profiles_keep_the_chosen_pair_and_preserve_unknown_lines() {
        let folder = TempFolder::new("old-profile");
        let path = folder.path().join(FILE);
        let key = "ab".repeat(32);
        fs::write(&path, format!("me.id = 00000000000000000000000000000001\nme.name = Jo\nserver.address = Band.test:443\nserver.key = {key}\n")).unwrap();
        let (profile, repair) = Profile::open(folder.path()).unwrap();
        assert!(repair.is_none());
        assert_eq!(profile.servers().len(), 1);
        assert_eq!(profile.server_address(), "Band.test:443");
        let other = SavedServer::parse("studio.test:8443", "").unwrap();
        profile.add_server(other.clone()).unwrap();
        let replacement = "cd".repeat(32);
        profile
            .add_server(SavedServer::parse("band.TEST:443", &replacement).unwrap())
            .unwrap();
        assert!(!format!("{:?}", profile.servers()).contains(&replacement));
        assert_eq!(profile.servers().len(), 2);
        assert_eq!(profile.server_key(), replacement);
        drop(profile);
        let text = fs::read_to_string(&path).unwrap();
        // These are the lines the 0.2.2 reader accepts. It keeps unknown
        // key/value lines when the user changes a setting.
        for line in text.lines() {
            assert!(line.split_once('=').is_some());
        }
        assert!(text.contains(&format!(
            "server.address = band.TEST:443\nserver.key = {replacement}\n"
        )));
        assert!(text.contains("server.other = studio.test:8443\n"));
        assert!(!text.contains(&key));
        let (profile, _) = Profile::open(folder.path()).unwrap();
        profile.choose_server("STUDIO.TEST:8443").unwrap();
        assert_eq!(profile.chosen_server(), Some(other));
        profile.remove_server("BAND.test:443").unwrap();
        assert_eq!(profile.server_address(), "studio.test:8443");
        profile.remove_server("studio.test:8443").unwrap();
        assert!(profile.chosen_server().is_none());
        assert!(profile.servers().is_empty());
        assert!(profile.choose_server("missing.test:80").is_err());
    }

    #[test]
    fn replacing_the_saved_server_does_not_confirm_a_failed_choice() {
        let folder = TempFolder::new("failed-choice");
        let (profile, _) = Profile::open(folder.path()).unwrap();
        let a = SavedServer::parse("a.test:443", &"ab".repeat(32)).unwrap();
        profile.add_server(a.clone()).unwrap();
        profile
            .add_server(SavedServer::parse("b.test:443", "").unwrap())
            .unwrap();
        let blocked = folder.path().join("profile.new");
        fs::create_dir(&blocked).unwrap();
        assert!(profile.choose_server("b.test:443").is_err());
        profile.add_server(a).unwrap();
        assert!(profile.server_unsaved());
        fs::remove_dir(blocked).unwrap();
        profile
            .add_server(SavedServer::parse("a.test:443", &"cd".repeat(32)).unwrap())
            .unwrap();
        assert!(profile.chosen_server().is_none());
        profile.remove_server("a.test:443").unwrap();
        assert!(profile.server_unsaved());
        profile.choose_server("b.test:443").unwrap();
        assert_eq!(profile.server_address(), "b.test:443");
    }

    #[test]
    fn an_older_moss_can_choose_a_seventeenth_server_without_losing_keys() {
        let folder = TempFolder::new("seventeen");
        let server = |n| {
            SavedServer::parse(&format!("studio.test:{n}"), &format!("{n:02x}").repeat(32)).unwrap()
        };
        let mut text = format!(
            "me.id = 1\nserver.address = studio.test:17\nserver.key = {}\n",
            server(17).key_text()
        );
        for n in 1..=16 {
            text.push_str(&format!(
                "server.other = studio.test:{n} {}\n",
                server(n).key_text()
            ));
        }
        fs::write(folder.path().join(FILE), text).unwrap();
        let (profile, _) = Profile::open(folder.path()).unwrap();
        assert_eq!(profile.chosen_server(), Some(server(17)));
        assert_eq!(profile.servers().len(), 17);
        profile.choose_server("").unwrap();
        drop(profile);
        let (profile, _) = Profile::open(folder.path()).unwrap();
        assert_eq!(profile.servers().len(), 17);
        for n in 1..=17 {
            assert!(profile.servers().contains(&server(n)));
        }
        assert!(profile.add_server(server(18)).is_err());
        profile.add_server(server(16)).unwrap();
    }

    #[test]
    fn a_full_list_still_accepts_replacements_and_keeps_this_mac() {
        let folder = TempFolder::new("server-limit");
        let (profile, _) = Profile::open(folder.path()).unwrap();
        let server = |n| SavedServer::parse(&format!("studio.test:{n}"), "").unwrap();
        profile.add_server(server(1)).unwrap();
        assert_eq!(profile.chosen_server(), Some(server(1)));
        profile.choose_server("").unwrap();
        for n in 2..=16 {
            profile.add_server(server(n)).unwrap();
        }
        assert!(profile.add_server(server(17)).is_err());
        profile
            .add_server(SavedServer::parse("Studio.test:1", &"ab".repeat(32)).unwrap())
            .unwrap();
        drop(profile);
        let (profile, _) = Profile::open(folder.path()).unwrap();
        assert!(profile.chosen_server().is_none());
        assert_eq!(profile.servers().len(), 16);
        assert!(profile.servers()[0].link().is_some());
    }
}
