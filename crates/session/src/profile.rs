//! What belongs to one person on this computer, whatever project is open.

use std::cell::{Cell, Ref, RefCell};
use std::collections::BTreeMap;
use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use moss_model::{Person, PersonId};

use crate::SessionError;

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
    data: RefCell<Data>,
    server_save_failed: Cell<bool>,
    tls: RefCell<moss_sync::TlsOptions>,
    /// Released by the system even if Moss crashes.
    _lock: File,
}

#[derive(Clone, PartialEq)]
struct Data {
    me: Person,
    server_port: Option<u16>,
    server_address: String,
    server_key: String,
    server_incomplete: bool,
    connections: BTreeMap<(u128, String), bool>,
    /// Lines of a newer version of Moss.
    unknown: Vec<String>,
}

impl Profile {
    /// Opens the folder, or makes a new profile with an id of its own. The string
    /// says what was repaired, for the user.
    pub fn open(folder: &Path) -> Result<(Self, Option<String>), SessionError> {
        let error = |error| SessionError::Io(UNUSABLE, error);
        fs::create_dir_all(folder).map_err(error)?;
        let lock = File::create(folder.join(LOCK)).map_err(error)?;
        match lock.try_lock() {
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
            tls: RefCell::default(),
            server_save_failed: Cell::new(false),
            data: RefCell::new(parsed.unwrap_or_else(Data::new)),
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

    /// Who works here. The id never changes; it is in all shared projects.
    pub fn me(&self) -> Ref<'_, Person> {
        Ref::map(self.data.borrow(), |data| &data.me)
    }

    /// Takes over the name and the colour (0xRRGGBB) from the settings. An open
    /// session needs [`Session::set_me`](crate::Session::set_me) instead.
    pub fn set_me(&self, name: &str, colour: Option<u32>) -> Result<(), SessionError> {
        self.change(|data| {
            // One line of the file, and what `moss-sync` accepts.
            let name: String = name.chars().filter(|c| !c.is_control()).collect();
            let end = name.floor_char_boundary(moss_sync::MAX_NAME);
            data.me.name = name[..end].trim().to_owned();
            data.me.colour = colour.map(|colour| colour & 0xff_ff_ff);
        })
    }
}

impl Profile {
    /// An empty address means this Mac only if the settings are saved.
    pub fn server_address(&self) -> String {
        if self.server_unsaved() {
            return String::new();
        }
        self.data.borrow().server_address.clone()
    }

    pub fn server_key(&self) -> String {
        if self.server_unsaved() {
            return String::new();
        }
        self.data.borrow().server_key.clone()
    }

    pub fn server_unsaved(&self) -> bool {
        self.server_save_failed.get() || self.data.borrow().server_incomplete
    }

    /// An empty address here explicitly selects This Mac.
    pub fn set_server(&self, address: &str, key: &str) -> Result<(), SessionError> {
        let (address, key) = (address.trim(), key.trim());
        self.server_save_failed.set(true);
        if address.is_empty() {
            return self.save_server("", "", false);
        }
        validate_server(address, key)?;
        self.save_server(address, key, false)
    }

    /// While editing A server, even an empty field is a remote choice.
    /// Forget the previous destination on disk without storing partial keys.
    pub fn edit_server(&self, address: &str, key: &str) -> Result<(), SessionError> {
        let (address, key) = (address.trim(), key.trim());
        if let Err(error) = validate_server(address, key) {
            self.save_server("", "", true)?;
            return Err(error);
        }
        self.save_server(address, key, false)
    }

    fn save_server(&self, address: &str, key: &str, incomplete: bool) -> Result<(), SessionError> {
        self.server_save_failed.set(true);
        self.change(|data| {
            data.server_address = address.to_owned();
            data.server_key = key.to_owned();
            data.server_incomplete = incomplete;
        })?;
        self.server_save_failed.set(false);
        Ok(())
    }

    pub(crate) fn connection(&self, invite: &moss_sync::Invite) -> Option<bool> {
        if matches!(invite.address, moss_sync::Address::Local(_)) {
            return Some(true);
        }
        self.data
            .borrow()
            .connections
            .get(&connection_id(invite))
            .copied()
    }

    pub(crate) fn remember_connection(
        &self,
        invite: &moss_sync::Invite,
        allow: bool,
    ) -> Result<(), SessionError> {
        if matches!(invite.address, moss_sync::Address::Tls { .. }) {
            self.change(|data| {
                data.connections.insert(connection_id(invite), allow);
            })?;
        }
        Ok(())
    }

    /// Only for this launch. Trust anchors and name overrides never travel
    /// with an invitation or a project.
    pub fn set_tls_options(&self, options: moss_sync::TlsOptions) {
        self.tls.replace(options);
    }

    pub fn tls_options(&self) -> moss_sync::TlsOptions {
        self.tls.borrow().clone()
    }

    /// Where the server inside Moss keeps the projects that are shared from here.
    pub(crate) fn server_folder(&self) -> PathBuf {
        self.folder.join("server")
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
            use std::os::unix::fs::OpenOptionsExt;
            // A previous launch could have left a public file or a link here.
            match fs::remove_file(&new) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            let mut file = File::options()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&new)?;
            file.write_all(data.encode().as_bytes())?;
            file.sync_all()?;
            fs::rename(&new, self.folder.join(FILE))
        };
        write().map_err(|error| SessionError::Io("The profile could not be saved", error))
    }
}

fn validate_server(address: &str, key: &str) -> Result<(), SessionError> {
    address
        .parse::<moss_sync::Address>()
        .map_err(SessionError::say)?;
    if !key.is_empty() {
        moss_sync::parse_key(key).map_err(SessionError::say)?;
    }
    Ok(())
}

fn connection_id(invite: &moss_sync::Invite) -> (u128, String) {
    (
        u128::from_be_bytes(invite.project),
        invite.address.to_string().to_ascii_lowercase(),
    )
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
            server_address: String::new(),
            server_key: String::new(),
            server_incomplete: false,
            connections: BTreeMap::new(),
            unknown: Vec::new(),
        }
    }

    fn encode(&self) -> String {
        let mut lines = vec![
            format!("me.id = {:032x}", self.me.id.raw()),
            format!("me.name = {}", self.me.name),
        ];
        lines.extend(self.me.colour.map(|c| format!("me.colour = {c:06x}")));
        lines.extend(self.server_port.map(|port| format!("server.port = {port}")));
        lines.push(format!("server.address = {}", self.server_address));
        lines.push(format!("server.key = {}", self.server_key));
        if self.server_incomplete {
            lines.push("server.incomplete = true".into());
        }
        for ((project, server), allow) in &self.connections {
            lines.push(format!("server.connect = {project:032x} {server} {allow}"));
        }
        lines.extend_from_slice(&self.unknown);
        lines.join("\n") + "\n"
    }

    /// `None` if it is damaged. Without the id, nothing else is worth keeping.
    fn parse(text: &str) -> Option<Self> {
        let mut data = Self::new();
        let mut has_id = false;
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
                "server.address" => data.server_address = value.into(),
                "server.key" => data.server_key = value.into(),
                "server.incomplete" => data.server_incomplete = value.parse().ok()?,
                "server.connect" => {
                    let (project, rest) = value.split_once(' ')?;
                    let (server, allow) = rest.split_once(' ')?;
                    let project = u128::from_str_radix(project, 16).ok()?;
                    data.connections
                        .insert((project, server.into()), allow.parse().ok()?);
                }
                "server.port" => data.server_port = Some(value.parse().ok()?),
                _ => data.unknown.push(line.into()),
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
        let mut first = moss_sync::Invite::new(
            "relay.moss.test:8443"
                .parse::<moss_sync::Address>()
                .unwrap(),
        )
        .unwrap();
        let second = moss_sync::Invite::new(first.address.clone()).unwrap();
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
}
