//! What belongs to one person on this computer, whatever project is open.

use std::cell::{Ref, RefCell};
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
    /// Released by the system even if Moss crashes.
    _lock: File,
}

#[derive(Clone, Debug, PartialEq)]
struct Data {
    me: Person,
    server_port: Option<u16>,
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
            let mut file = File::create(&new)?;
            file.write_all(data.encode().as_bytes())?;
            file.sync_all()?;
            fs::rename(&new, self.folder.join(FILE))
        };
        write().map_err(|error| SessionError::Io("The profile could not be saved", error))
    }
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
        let me = profile.me().clone();
        assert_eq!((me.id, &*me.name), (id, "冬天 = Anna"));
        drop(profile);

        let (profile, repaired) = Profile::open(folder.path()).unwrap();
        assert_eq!(repaired, None);
        assert_eq!(*profile.me(), me);
        assert_eq!(profile.server_port(), Some(4777));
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
