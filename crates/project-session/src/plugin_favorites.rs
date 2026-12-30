//! Plug-ins with a star, and the groups that somebody has made of plug-ins. They belong
//! to this Mac, whatever project is open.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use moss_project_model::{Device, project_file};

use crate::{SessionError, SystemPlugins};

/// Next to `profile.txt`. Moss before 0.2.11 never opens it.
pub(crate) const FILE: &str = "plug-in-favorites.txt";
/// The last line, without which a part of the file is missing.
const END: &str = "end";
const MAX_GROUPS: usize = 64;
/// In characters.
const MAX_NAME: usize = 60;

/// What the slot menu, the recent plug-ins and the favorites call a plug-in. The VST3, the
/// Audio Unit and the CLAP of one plug-in are three.
pub fn catalog_key(device: &Device) -> Option<String> {
    match device {
        Device::Plugin(_) => SystemPlugins::id(device).map(|id| id.to_string()),
        Device::BuiltIn(built_in) => Some(format!("moss:{}", built_in.effect)),
        Device::Instrument { number, .. } => Some(format!("instrument:{number}")),
        // As in a project, its place in the list. Its name can change.
        Device::MidiFx(effect) => Some(format!("midi:{}", *effect as u8)),
        Device::Unknown => None,
    }
}

/// Plug-ins go by their [`catalog_key`]. One that is not installed now keeps its place.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginFavorites {
    starred: BTreeSet<String>,
    groups: Vec<PluginGroup>,
    /// Lines of a newer version of Moss.
    unknown: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginGroup {
    name: String,
    plugins: BTreeSet<String>,
    unknown: Vec<String>,
}

impl PluginGroup {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn contains(&self, key: &str) -> bool {
        self.plugins.contains(key)
    }

    pub fn plugins(&self) -> impl ExactSizeIterator<Item = &str> {
        self.plugins.iter().map(String::as_str)
    }

    fn is_called(&self, name: &str) -> bool {
        self.name.to_lowercase() == name.trim().to_lowercase()
    }
}

/// Groups go by their names, which differ in more than upper and lower case.
impl PluginFavorites {
    pub fn is_starred(&self, key: &str) -> bool {
        self.starred.contains(key)
    }

    pub fn starred(&self) -> impl ExactSizeIterator<Item = &str> {
        self.starred.iter().map(String::as_str)
    }

    pub fn set_starred(&mut self, key: &str, on: bool) {
        set(&mut self.starred, key, on);
    }

    /// In the order of their owner.
    pub fn groups(&self) -> &[PluginGroup] {
        &self.groups
    }

    pub fn group(&self, name: &str) -> Result<&PluginGroup, SessionError> {
        Ok(&self.groups[self.index(name)?])
    }

    /// Behind the others.
    pub fn add_group(&mut self, name: &str) -> Result<(), SessionError> {
        let name = self.free_name(name, None)?;
        if self.groups.len() >= MAX_GROUPS {
            return Err(SessionError::say(format!(
                "Delete a plug-in group first. Moss can keep up to {MAX_GROUPS}."
            )));
        }
        self.groups.push(PluginGroup {
            name,
            plugins: BTreeSet::new(),
            unknown: Vec::new(),
        });
        Ok(())
    }

    pub fn rename_group(&mut self, group: &str, name: &str) -> Result<(), SessionError> {
        let index = self.index(group)?;
        self.groups[index].name = self.free_name(name, Some(index))?;
        Ok(())
    }

    /// `position` counts from 0, and what is behind the last one is the last one.
    pub fn move_group(&mut self, group: &str, position: usize) -> Result<(), SessionError> {
        let group = self.groups.remove(self.index(group)?);
        let position = position.min(self.groups.len());
        self.groups.insert(position, group);
        Ok(())
    }

    /// The plug-ins stay, and so do their stars.
    pub fn delete_group(&mut self, group: &str) -> Result<(), SessionError> {
        self.groups.remove(self.index(group)?);
        Ok(())
    }

    pub fn set_in_group(&mut self, group: &str, key: &str, on: bool) -> Result<(), SessionError> {
        let index = self.index(group)?;
        set(&mut self.groups[index].plugins, key, on);
        Ok(())
    }

    fn index(&self, name: &str) -> Result<usize, SessionError> {
        let index = self.groups.iter().position(|group| group.is_called(name));
        index.ok_or_else(|| {
            SessionError::say(format!(
                "There is no plug-in group named “{}”.",
                name.trim()
            ))
        })
    }

    /// `own` is the group that gets the name.
    fn free_name(&self, name: &str, own: Option<usize>) -> Result<String, SessionError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(SessionError::say("Enter a name for the plug-in group."));
        }
        if name.chars().count() > MAX_NAME {
            return Err(SessionError::say(format!(
                "Enter a shorter name. A plug-in group can have up to {MAX_NAME} characters."
            )));
        }
        if name.chars().any(char::is_control) {
            return Err(SessionError::say(
                "Enter a name without line breaks or tabs.",
            ));
        }
        let taken = self.groups.iter().position(|group| group.is_called(name));
        if let Some(taken) = taken.filter(|taken| Some(*taken) != own) {
            return Err(SessionError::say(format!(
                "There is already a plug-in group named “{}”. Enter another name.",
                self.groups[taken].name
            )));
        }
        Ok(name.to_owned())
    }

    fn encode(&self) -> String {
        let stars = self.starred.iter().map(|key| format!("star = {key}"));
        let mut lines: Vec<_> = stars.chain(self.unknown.iter().cloned()).collect();
        // What follows a group is in it.
        for group in &self.groups {
            lines.push(format!("group = {}", group.name));
            lines.extend(group.plugins.iter().map(|key| format!("plug-in = {key}")));
            lines.extend_from_slice(&group.unknown);
        }
        lines.push(END.to_owned());
        lines.iter().map(|line| format!("{line}\n")).collect()
    }

    /// `None` if it is damaged.
    fn parse(text: &str) -> Option<Self> {
        let mut favorites = Self::default();
        let mut lines = text.lines().filter(|line| !line.trim().is_empty());
        if lines.next_back()?.trim() != END {
            return None;
        }
        for line in lines {
            let (key, value) = line.split_once('=')?;
            let value = value.trim();
            match (key.trim(), favorites.groups.last_mut()) {
                ("", _) => return None,
                ("star" | "plug-in" | "group", _) if value.is_empty() => return None,
                ("star", _) => set(&mut favorites.starred, value, true),
                ("group", _) => {
                    if favorites.index(value).is_ok() {
                        return None;
                    }
                    favorites.groups.push(PluginGroup {
                        name: value.to_owned(),
                        plugins: BTreeSet::new(),
                        unknown: Vec::new(),
                    });
                }
                ("plug-in", group) => set(&mut group?.plugins, value, true),
                (_, Some(group)) => group.unknown.push(line.to_owned()),
                (_, None) => favorites.unknown.push(line.to_owned()),
            }
        }
        Some(favorites)
    }
}

fn set(keys: &mut BTreeSet<String>, key: &str, on: bool) {
    if on {
        keys.insert(key.to_owned());
    } else {
        keys.remove(key);
    }
}

/// The favorites of a profile and where they are kept.
pub struct FavoritesFile {
    path: PathBuf,
    current: RefCell<Rc<PluginFavorites>>,
    problem: RefCell<Option<String>>,
}

impl FavoritesFile {
    /// Moss works without them if they cannot be read. See [`Self::problem`].
    pub(crate) fn open(path: PathBuf) -> Self {
        let (current, problem) = match read(&path) {
            Ok(favorites) => (favorites, None),
            Err(error) => (PluginFavorites::default(), Some(error.to_string())),
        };
        Self {
            path,
            current: RefCell::new(Rc::new(current)),
            problem: RefCell::new(problem),
        }
    }

    /// Another `Rc` after each change.
    pub fn current(&self) -> Rc<PluginFavorites> {
        self.current.borrow().clone()
    }

    /// Why they could not be read, with what to do about it.
    pub fn problem(&self) -> Option<String> {
        self.problem.borrow().clone()
    }

    /// Nothing changes if this fails. It never writes over a file that it cannot read.
    pub fn change<T>(
        &self,
        change: impl FnOnce(&mut PluginFavorites) -> Result<T, SessionError>,
    ) -> Result<T, SessionError> {
        // Somebody may have repaired or replaced the file.
        let before = read(&self.path)?;
        let mut after = before.clone();
        let result = change(&mut after)?;
        if after != before {
            write_safely(&self.path, &after.encode())
                .map_err(|error| SessionError::Io("Moss couldn’t save the favorites", error))?;
        }
        if after != **self.current.borrow() {
            *self.current.borrow_mut() = Rc::new(after);
        }
        *self.problem.borrow_mut() = None;
        Ok(result)
    }
}

fn read(path: &Path) -> Result<PluginFavorites, SessionError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => {
            return Err(SessionError::say(format!(
                "Moss couldn’t read {}. Check the folder permissions. {error}",
                path.display()
            )));
        }
    };
    let text = std::str::from_utf8(&bytes).ok();
    text.and_then(PluginFavorites::parse).ok_or_else(|| {
        let is_of_plugins = path.ends_with(FILE);
        let path = path.display();
        SessionError::say(match is_of_plugins {
            true => format!(
                "The list of favorite plug-ins is damaged. Move {path} aside to start a new list."
            ),
            // Those of the presets.
            false => {
                format!("The list of favorites is damaged. Move {path} aside to start a new list.")
            }
        })
    })
}

/// In two steps, so that a crash leaves the old file or the new one.
pub(crate) fn write_safely(path: &Path, text: &str) -> io::Result<()> {
    let new = path.with_extension("new");
    let write = || {
        let mut file = File::create(&new)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        project_file::replace(&new, path)
    };
    // On a full disk only a part of it can be there.
    write().inspect_err(|_| drop(fs::remove_file(&new)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::TempFolder;
    use crate::{Effect, Instrument, Profile};
    use moss_project_model::{BuiltIn, MidiEffect};

    const EQ: &str = "moss:1";
    const AWAY: &str = "au:000102030405060708090a0b0c0d0e0f";

    fn names(favorites: &PluginFavorites) -> Vec<&str> {
        favorites.groups().iter().map(PluginGroup::name).collect()
    }

    #[test]
    fn stars_and_groups_survive_a_restart_even_without_the_plug_in() {
        let folder = TempFolder::new("favorites");
        let (profile, _) = Profile::open(folder.path()).unwrap();
        let file = profile.plugin_favorites();
        assert_eq!(*file.current(), PluginFavorites::default());
        file.change(|f| {
            f.set_starred(EQ, true);
            f.set_starred(AWAY, true);
            f.set_starred("moss:2", true);
            f.set_starred("moss:2", false);
            f.add_group("  人声 = Vocals ")?;
            f.add_group("Drums")?;
            f.set_in_group("人声 = vocals", AWAY, true)
        })
        .unwrap();
        let kept = file.current();
        drop(profile);

        let (profile, repaired) = Profile::open(folder.path()).unwrap();
        assert_eq!(repaired, None);
        let file = profile.plugin_favorites();
        assert_eq!((file.current(), file.problem()), (kept.clone(), None));
        assert_eq!(kept.starred().collect::<Vec<_>>(), [AWAY, EQ]);
        assert_eq!(names(&kept), ["人声 = Vocals", "Drums"]);
        assert!(kept.groups()[0].contains(AWAY) && !kept.groups()[0].contains(EQ));
        assert_eq!(kept.group("DRUMS").unwrap().plugins().len(), 0);
    }

    #[test]
    fn groups_are_ordered_renamed_and_deleted_without_their_plug_ins() {
        let mut favorites = PluginFavorites::default();
        favorites.set_starred(EQ, true);
        for name in ["A", "B", "C"] {
            favorites.add_group(name).unwrap();
        }
        favorites.set_in_group("c", EQ, true).unwrap();
        favorites.move_group("C", 0).unwrap();
        favorites.move_group("A", 99).unwrap();
        assert_eq!(names(&favorites), ["C", "B", "A"]);
        // Only the case of its own name.
        favorites.rename_group("C", "c").unwrap();
        assert!(favorites.group("C").unwrap().contains(EQ));
        favorites.delete_group("C").unwrap();
        assert_eq!(names(&favorites), ["B", "A"]);
        assert!(favorites.is_starred(EQ));
    }

    #[test]
    fn a_wrong_name_says_what_is_wrong() {
        let mut favorites = PluginFavorites::default();
        favorites.add_group("Äther").unwrap();
        favorites.add_group("Bass").unwrap();
        let mut say = |name: &str| favorites.add_group(name).unwrap_err().to_string();
        assert!(say(" \t ").contains("Enter a name"));
        assert!(say("two\nlines").contains("line breaks"));
        assert!(say(&"é".repeat(61)).contains("60 characters"));
        assert!(say(" äTHER ").contains("already a plug-in group named “Äther”"));
        let error = favorites.rename_group("Bass", "äther").unwrap_err();
        assert!(error.to_string().contains("already"), "{error}");
        let error = favorites.delete_group("Keys").unwrap_err();
        assert!(error.to_string().contains("no plug-in group named “Keys”"));
        assert_eq!(names(&favorites), ["Äther", "Bass"]);

        favorites.add_group(&"é".repeat(60)).unwrap();
        for number in favorites.groups().len()..MAX_GROUPS {
            favorites.add_group(&number.to_string()).unwrap();
        }
        let error = favorites.add_group("One more").unwrap_err();
        assert!(error.to_string().contains("Delete a plug-in group first"));
    }

    #[test]
    fn a_damaged_file_is_reported_and_stays_until_somebody_moves_it() {
        for damage in [
            "group = A\ngroup = a\nend\n",
            "plug-in = moss:1\nend\n",
            "star\nend\n",
            // Cut short.
            "star = moss:1\n",
            "",
        ] {
            let folder = TempFolder::new("damaged-favorites");
            let path = folder.path().join(FILE);
            fs::write(&path, damage).unwrap();
            let (profile, _) = Profile::open(folder.path()).unwrap();
            let file = profile.plugin_favorites();
            let problem = file.problem().unwrap();
            let what = "The list of favorite plug-ins is damaged.";
            assert!(problem.starts_with(what) && problem.contains(FILE));
            let star = |f: &mut PluginFavorites| {
                f.set_starred(EQ, true);
                Ok(())
            };
            assert_eq!(file.change(star).unwrap_err().to_string(), problem);
            assert_eq!(fs::read_to_string(&path).unwrap(), damage);
            assert_eq!(*file.current(), PluginFavorites::default());

            fs::rename(&path, folder.path().join("aside")).unwrap();
            file.change(star).unwrap();
            assert_eq!(file.problem(), None);
            assert!(file.current().is_starred(EQ));
        }
    }

    #[test]
    fn a_failed_write_changes_nothing() {
        let folder = TempFolder::new("full-favorites");
        let (profile, _) = Profile::open(folder.path()).unwrap();
        let file = profile.plugin_favorites();
        // No file can be made where a folder is.
        let blocked = folder.path().join("plug-in-favorites.new");
        fs::create_dir(&blocked).unwrap();
        let star = |f: &mut PluginFavorites| {
            f.set_starred(EQ, true);
            Ok(())
        };
        let error = file.change(star).unwrap_err().to_string();
        assert!(error.starts_with("Moss couldn’t save the favorites"));
        assert!(!file.current().is_starred(EQ));
        fs::remove_dir(&blocked).unwrap();
        file.change(star).unwrap();
        assert!(file.current().is_starred(EQ));
    }

    #[test]
    fn what_could_not_be_saved_leaves_no_half_file_behind() {
        let folder = TempFolder::new("full-disk");
        // Something is in the way that no file can replace.
        let path = folder.path().join(FILE);
        fs::create_dir(&path).unwrap();
        assert!(write_safely(&path, "end\n").is_err());
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_change_keeps_what_another_moss_has_written_meanwhile() {
        let folder = TempFolder::new("two-favorites");
        let (one, other) = (
            FavoritesFile::open(folder.path().join(FILE)),
            FavoritesFile::open(folder.path().join(FILE)),
        );
        one.change(|f| f.add_group("Vocals")).unwrap();
        other.change(|f| f.add_group("Drums")).unwrap();
        assert_eq!(names(&other.current()), ["Vocals", "Drums"]);
        // A change that does nothing still shows what is there now.
        one.change(|_| Ok(())).unwrap();
        assert_eq!(one.current(), other.current());
    }

    #[test]
    fn lines_of_a_newer_moss_stay_where_they_are() {
        let text = "\
star = moss:1
star.colour = red
group = A
plug-in = moss:1
group.icon = drum
group = B
group.icon = harp
end
";
        let mut favorites = PluginFavorites::parse(text).unwrap();
        assert_eq!(favorites.encode(), text);
        favorites.move_group("B", 0).unwrap();
        favorites.set_starred(EQ, false);
        assert_eq!(
            favorites.encode(),
            "star.colour = red\ngroup = B\ngroup.icon = harp\n\
             group = A\nplug-in = moss:1\ngroup.icon = drum\nend\n"
        );
    }

    #[test]
    fn a_file_that_was_cut_anywhere_is_damaged() {
        let mut favorites = PluginFavorites::default();
        favorites.set_starred(EQ, true);
        favorites.add_group("Weekend").unwrap();
        favorites.set_in_group("Weekend", AWAY, true).unwrap();
        let text = favorites.encode();
        let whole = text.trim_end().len();
        for length in 0..whole {
            assert_eq!(PluginFavorites::parse(&text[..length]), None, "{length}");
        }
        assert_eq!(PluginFavorites::parse(&text[..whole]), Some(favorites));
    }

    #[test]
    fn the_file_that_an_older_moss_reads_does_not_change() {
        let folder = TempFolder::new("old-favorites");
        let (profile, _) = Profile::open(folder.path()).unwrap();
        let old = fs::read(folder.path().join("profile.txt")).unwrap();
        let file = profile.plugin_favorites();
        file.change(|f| f.add_group("Vocals")).unwrap();
        assert_eq!(fs::read(folder.path().join("profile.txt")).unwrap(), old);
    }

    #[test]
    fn the_three_formats_of_a_plug_in_and_moss_have_keys_of_their_own() {
        use moss_plugin_host::{PluginId, PluginInfo};
        let class = [7; 16];
        let ids = [
            PluginId::vst3(class),
            PluginId::audio_unit(class),
            PluginId::clap("org.test.echo"),
        ];
        for id in ids {
            let device = SystemPlugins::describe(&PluginInfo {
                path: "Echo".into(),
                id,
                clap_id: "org.test.echo".into(),
                name: "Echo".into(),
                vendor: "Test".into(),
                version: "1".into(),
                categories: "Fx".into(),
            });
            assert_eq!(catalog_key(&device), Some(id.to_string()));
        }
        let eq = Device::BuiltIn(BuiltIn {
            effect: Effect::Eq.number(),
            name: "EQ".into(),
        });
        assert_eq!(catalog_key(&eq).unwrap(), "moss:1");
        let sampler = Instrument::ALL[0];
        let device = Device::Instrument {
            number: sampler.number(),
            name: sampler.name().into(),
        };
        let expected = format!("instrument:{}", sampler.number());
        assert_eq!(catalog_key(&device), Some(expected));
        for (number, effect) in MidiEffect::ALL.into_iter().enumerate() {
            let key = catalog_key(&Device::MidiFx(effect)).unwrap();
            assert_eq!(key, format!("midi:{number}"));
        }
        let repeater = Device::MidiFx(MidiEffect::NoteRepeater);
        assert_eq!(catalog_key(&repeater).unwrap(), "midi:4");
        assert_eq!(catalog_key(&Device::Unknown), None);
    }
}
