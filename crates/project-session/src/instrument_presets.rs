//! The sounds of the Wave Synth by name: those that come with Moss, and those that people save.
//! These are files in the profile, which they can send each other.
//!
//! ```text
//!  <profile>/Presets/favorites.txt                      the stars
//!  <profile>/Presets/Wave Synth/My Growl.mosspreset     its name is that of the file
//! ```
//!
//! No file is replaced unless somebody has said so and Moss can read it.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub use moss_instruments::wave::preset::{CATEGORIES, values_of};
use moss_instruments::wave::preset::{Preset, Unreadable, factory};
use moss_project_model::project_file::{self, id_at};
use moss_project_model::{EditError, Editor, Slot, SlotId, file_name};

use crate::plugin_favorites::{FavoritesFile, write_safely};
use crate::templates::sorting_key;
use crate::{AgentEdit, Instrument, Session, SessionError, wave_synth};

const FOLDER: &str = "Presets";
const ENDING: &str = ".mosspreset";
const STARS: &str = "favorites.txt";
/// In bytes, as for templates, and in characters. A song keeps no more of a name.
const MAX_NAME: (usize, usize) = (200, 128);

/// Grows with each change that this Moss makes in the files.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// The list is still the same as long as this is, unless somebody has changed a file by hand.
pub fn changes() -> u64 {
    CHANGES.load(Ordering::Relaxed)
}

/// All that a preset sets in a slot.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sound {
    /// Of the preset that it had last.
    pub name: String,
    pub macros: [String; 4],
    pub knobs: BTreeMap<u16, f64>,
}

impl Sound {
    pub fn of(slot: &Slot) -> Self {
        Self {
            name: slot.preset.clone(),
            macros: slot.macro_names.clone(),
            knobs: slot.knobs.clone(),
        }
    }
}

/// One in the list. No two have the same name.
#[derive(Clone, Debug, PartialEq)]
pub struct InstrumentPreset {
    pub name: String,
    pub is_starred: bool,
    /// Those that come with Moss have none.
    file: Option<PathBuf>,
    sound: Result<Preset, Unreadable>,
}

impl InstrumentPreset {
    /// Whether it is a file on this computer. The others come with Moss.
    pub fn is_own(&self) -> bool {
        self.file.is_some()
    }

    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    /// One of [`CATEGORIES`].
    pub fn category(&self) -> &'static str {
        let written = self.sound.as_ref().map_or("", |sound| &sound.category);
        let known = CATEGORIES.iter().find(|it| **it == written);
        known.unwrap_or(&"Other")
    }

    /// The error says why it cannot be loaded.
    pub fn sound(&self) -> Result<&Preset, SessionError> {
        let name = &self.name;
        self.sound.as_ref().map_err(|why| {
            SessionError::say(match why {
                Unreadable::Newer => format!(
                    "“{name}” comes from a newer version of Moss. Update Moss and try again."
                ),
                Unreadable::Damaged if cfg!(windows) => {
                    format!("“{name}” is damaged. Move it to the Recycle Bin.")
                }
                Unreadable::Damaged => format!("“{name}” is damaged. Move it to the Trash."),
                Unreadable::Closed => {
                    format!("Moss couldn’t read “{name}”. Check the permissions of its file.")
                }
            })
        })
    }

    /// What a slot has once this is loaded.
    pub fn to_sound(&self) -> Result<Sound, SessionError> {
        let sound = self.sound()?;
        Ok(Sound {
            name: self.name.clone(),
            macros: sound.macros.clone(),
            knobs: sound.values.clone(),
        })
    }

    /// Whether each of these words is in the name or the category. `category` is what the window
    /// calls it in its language.
    pub fn is_found(&self, words: &str, category: &str) -> bool {
        let text = format!("{} {} {category}", self.name, self.category()).to_lowercase();
        let words = words.to_lowercase();
        words.split_whitespace().all(|word| text.contains(word))
    }

    /// Whether somebody has changed the sound since a slot got this one.
    pub fn differs_from(&self, now: &Sound) -> bool {
        let is_same = |sound: &Preset| {
            sound.macros == now.macros
                && values_of(&now.knobs).is_some_and(|values| values == sound.values)
        };
        !self.sound.as_ref().is_ok_and(is_same)
    }
}

/// The next one of these, or the one before, that can be loaded. After the last comes the first.
pub fn next_to<'a>(
    shown: impl IntoIterator<Item = &'a InstrumentPreset>,
    name: &str,
    back: bool,
) -> Option<&'a InstrumentPreset> {
    let all: Vec<_> = shown.into_iter().filter(|it| it.sound.is_ok()).collect();
    let last = all.len().checked_sub(1)?;
    let at = match (all.iter().position(|it| it.name == name), back) {
        (Some(at), false) if at < last => at + 1,
        (_, false) => 0,
        (Some(at), true) if at > 0 => at - 1,
        (_, true) => last,
    };
    Some(all[at])
}

/// Puts a sound into a Wave Synth, in one step. All that was there goes, also what only a newer
/// Moss knows. Only the curves stay.
pub fn load(
    editor: &mut Editor,
    slot: SlotId,
    preset: &InstrumentPreset,
) -> Result<(), SessionError> {
    Ok(put(editor, slot, &preset.to_sound()?)?)
}

/// The same with a sound that a slot had.
pub fn put(editor: &mut Editor, slot: SlotId, sound: &Sound) -> Result<(), EditError> {
    let old = wave_synth::synth(editor.project(), slot)?;
    let mut knobs: BTreeMap<_, _> = old.knobs.keys().map(|id| (*id, None)).collect();
    knobs.extend(sound.knobs.iter().map(|(id, value)| (*id, Some(*value))));
    let knobs: Vec<_> = knobs.into_iter().collect();
    editor.group("Load Preset", |editor| {
        editor.turn_knobs(slot, &knobs)?;
        for (number, name) in sound.macros.iter().enumerate() {
            editor.name_macro(slot, number, name)?;
        }
        editor.name_preset(slot, &sound.name)
    })
}

/// Those of a profile. Each call reads or writes the disk.
#[derive(Clone, Debug)]
pub struct InstrumentPresets {
    folder: PathBuf,
}

impl InstrumentPresets {
    pub fn of(profile: &Path) -> Self {
        Self {
            folder: profile.join(FOLDER),
        }
    }

    /// Where people find their files, once they have saved one.
    pub fn files(&self) -> PathBuf {
        self.folder.join(Instrument::WaveSynth.name())
    }

    fn path(&self, name: &str) -> PathBuf {
        self.files().join(format!("{name}{ENDING}"))
    }

    fn stars(&self) -> FavoritesFile {
        FavoritesFile::open(self.folder.join(STARS))
    }

    /// In the order in which they are shown. One that somebody has saved hides one of ours with
    /// the same name.
    pub fn all(&self) -> Vec<InstrumentPreset> {
        let mut all = self.own();
        let names: BTreeSet<_> = all.iter().map(|it| it.name.to_lowercase()).collect();
        let ours = factory().iter();
        let ours = ours.filter(|it| !names.contains(&it.name.to_lowercase()));
        all.extend(ours.map(|sound| InstrumentPreset {
            name: sound.name.clone(),
            is_starred: false,
            file: None,
            sound: Ok(sound.clone()),
        }));
        let stars = self.stars().current();
        for preset in &mut all {
            preset.is_starred = stars.is_starred(&star_of(&preset.name));
        }
        all.sort_by_cached_key(|it| {
            let category = CATEGORIES.iter().position(|name| *name == it.category());
            (category, sorting_key(&it.name), it.name.clone())
        });
        all
    }

    /// Without their stars.
    fn own(&self) -> Vec<InstrumentPreset> {
        let files = fs::read_dir(self.files()).into_iter().flatten();
        let read = |file: std::io::Result<fs::DirEntry>| {
            let path = file.ok()?.path();
            let name = path.file_name()?.to_str()?;
            let (name, ending) = name.split_at_checked(name.len().checked_sub(ENDING.len())?)?;
            // As a song keeps it.
            let name = name.trim();
            let is_shown = ending.eq_ignore_ascii_case(ENDING)
                && !name.is_empty()
                && !name.starts_with('.')
                && !name.contains(char::is_control);
            is_shown.then(|| InstrumentPreset {
                name: name.to_owned(),
                is_starred: false,
                sound: fs::read(&path).map_or(Err(Unreadable::Closed), |it| Preset::read(&it)),
                file: Some(path.clone()),
            })
        };
        files.filter_map(read).collect()
    }

    /// In whatever upper and lower case.
    pub fn named(&self, name: &str) -> Result<InstrumentPreset, SessionError> {
        self.find(name).ok_or_else(|| is_missing(name))
    }

    fn find(&self, name: &str) -> Option<InstrumentPreset> {
        let mut all = self.all();
        let at = self.place(&all, name)?;
        Some(all.swap_remove(at))
    }

    /// The one that a new preset with this name would replace or hide. As with templates, the disk
    /// decides whether other upper and lower case is another name.
    pub fn in_the_way(&self, name: &str) -> Option<InstrumentPreset> {
        let is_same = |it: &InstrumentPreset| {
            !it.is_own() || it.name == name || self.path(name).symlink_metadata().is_ok()
        };
        self.find(name).filter(is_same)
    }

    /// Where it is among [`Self::all`].
    fn place(&self, all: &[InstrumentPreset], name: &str) -> Option<usize> {
        // First the file with this name. The disk decides which one that is: many take other
        // upper and lower case for the same, and accents that are written in another way.
        let id = id_at(&self.path(name)).ok();
        let is_there = |it: &InstrumentPreset| {
            let file = it.file.as_ref().filter(|_| id.is_some());
            file.is_some_and(|file| id_at(file).ok() == id)
        };
        let small = name.to_lowercase();
        (all.iter().position(is_there))
            .or_else(|| all.iter().position(|it| it.name == name))
            .or_else(|| all.iter().position(|it| it.name.to_lowercase() == small))
    }

    /// Writes the sound of a slot into a file, and the name into the song. Returns the name. One
    /// that is there already keeps its upper and lower case, and without `replace` all of it.
    pub fn save(
        &self,
        editor: &mut Editor,
        slot: SlotId,
        name: &str,
        category: &str,
        replace: bool,
    ) -> Result<String, SessionError> {
        let mut name = checked(name)?;
        if !CATEGORIES.contains(&category) {
            return Err(SessionError::say("Choose a category for the preset."));
        }
        let from = wave_synth::synth(editor.project(), slot)?;
        let mut path = self.path(&name);
        let mut unknown = Vec::new();
        if let Some(old) = self.in_the_way(&name) {
            // First, because nothing may take the place of what cannot be read.
            unknown.clone_from(&old.sound()?.unknown);
            if !replace {
                return Err(is_there(&old.name));
            }
            name = old.name;
            path = old.file.unwrap_or_else(|| self.path(&name));
        }
        let sound = Preset {
            name: name.clone(),
            category: category.to_owned(),
            macros: from.macro_names.clone(),
            values: values_of(&from.knobs).ok_or_else(|| {
                let name = Instrument::WaveSynth.name();
                SessionError::say(format!("Update Moss to use “{name}”."))
            })?,
            unknown,
        };
        fs::create_dir_all(self.files())
            .and_then(|()| write_safely(&path, &sound.write()))
            .map_err(|error| SessionError::Io("The preset could not be saved", error))?;
        changed();
        editor.name_preset(slot, &name)?;
        Ok(name)
    }

    /// Returns the new name. Songs that have the old one keep it.
    pub fn rename(&self, name: &str, new: &str) -> Result<String, SessionError> {
        self.rename_and_star(name, new, None)
    }

    /// The same with a star or without one, if `starred` says so. Both are done or neither.
    pub fn rename_and_star(
        &self,
        name: &str,
        new: &str,
        starred: Option<bool>,
    ) -> Result<String, SessionError> {
        let (old, file) = self.own_named(name)?;
        old.sound()?;
        let new = checked(new)?;
        // It can also get other upper and lower case.
        let other = self.in_the_way(&new);
        if let Some(other) = other.filter(|other| other.file != old.file) {
            return Err(is_there(&other.name));
        }
        // First, because nothing has changed yet if this fails.
        if let Some(on) = starred.or(old.is_starred.then_some(true)) {
            self.set_star(&new, on)?;
        }
        let renamed = project_file::replace(&file, &self.path(&new));
        if new != old.name {
            let gone = if renamed.is_ok() { &old.name } else { &new };
            self.forget_star(gone);
        }
        renamed.map_err(|error| SessionError::Io("The preset could not be renamed", error))?;
        changed();
        Ok(new)
    }

    /// `trash` gets the file. It stays if that fails.
    pub fn delete(
        &self,
        name: &str,
        trash: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<(), SessionError> {
        let (old, file) = self.own_named(name)?;
        trash(&file).map_err(|error| {
            SessionError::say(format!("“{}” is still where it was. {error}", old.name))
        })?;
        changed();
        if old.is_starred {
            self.forget_star(&old.name);
        }
        Ok(())
    }

    /// With its file. Only the one that is written like this: if somebody has just renamed it, no
    /// other one may go in its place.
    fn own_named(&self, name: &str) -> Result<(InstrumentPreset, PathBuf), SessionError> {
        let mut all = self.all().into_iter();
        let preset = (all.find(|it| it.name == name)).ok_or_else(|| is_missing(name))?;
        let file = preset.file.clone().ok_or_else(|| {
            let name = &preset.name;
            SessionError::say(format!(
                "“{name}” comes with Moss. Save it under another name to change it."
            ))
        })?;
        Ok((preset, file))
    }

    pub fn star(&self, name: &str, on: bool) -> Result<(), SessionError> {
        self.set_star(&self.named(name)?.name, on)
    }

    fn set_star(&self, name: &str, on: bool) -> Result<(), SessionError> {
        fs::create_dir_all(&self.folder)
            .map_err(|error| SessionError::Io("Moss couldn’t save the favorites", error))?;
        self.stars().change(|stars| {
            stars.set_starred(&star_of(name), on);
            Ok(())
        })?;
        changed();
        Ok(())
    }

    /// Of a name that no preset has any more. If this fails, only a line is left that nobody sees.
    fn forget_star(&self, name: &str) {
        self.set_star(name, false).ok();
    }
}

fn changed() {
    CHANGES.fetch_add(1, Ordering::Relaxed);
}

/// Looks up the presets of many slots. It reads the disk once, and only if one of them has a preset.
pub struct PresetsOfSlots {
    presets: InstrumentPresets,
    all: OnceCell<Vec<InstrumentPreset>>,
}

impl PresetsOfSlots {
    pub fn new(presets: InstrumentPresets) -> Self {
        let all = OnceCell::new();
        Self { presets, all }
    }

    /// The one that this slot got last, unless only somebody else has it or nobody can read it.
    pub fn of(&self, slot: &Slot) -> Option<&InstrumentPreset> {
        if slot.preset.is_empty() {
            return None;
        }
        let all = self.all.get_or_init(|| self.presets.all());
        let preset = &all[self.presets.place(all, &slot.preset)?];
        preset.sound.is_ok().then_some(preset)
    }
}

/// Another instrument may get presets, too.
fn star_of(name: &str) -> String {
    format!("{}/{name}", Instrument::WaveSynth.name())
}

fn is_missing(name: &str) -> SessionError {
    SessionError::say(format!("There is no preset named “{name}”."))
}

fn is_there(name: &str) -> SessionError {
    SessionError::say(format!(
        "There is already a preset named “{name}”. Choose another name."
    ))
}

/// A name that a file can have, as for templates.
pub fn checked(name: &str) -> Result<String, SessionError> {
    let name = name.trim();
    let name = name.strip_suffix(ENDING).unwrap_or(name).trim();
    if name.is_empty() {
        return Err(SessionError::say("Enter a name for the preset."));
    }
    if let Some(why) = file_name::problem(name) {
        return Err(SessionError::say(why));
    }
    if name.starts_with('.') {
        return Err(SessionError::say(
            "Enter a preset name that does not begin with a period.",
        ));
    }
    if name.len() > MAX_NAME.0 || name.chars().count() > MAX_NAME.1 {
        return Err(SessionError::say("Enter a shorter preset name."));
    }
    Ok(name.to_owned())
}

impl Session {
    pub fn instrument_presets(&self) -> InstrumentPresets {
        InstrumentPresets::of(self.core.profile.folder())
    }

    /// See [`InstrumentPresets::save`].
    pub fn save_instrument_preset(
        &mut self,
        slot: SlotId,
        name: &str,
        category: &str,
        replace: bool,
    ) -> Result<String, SessionError> {
        let presets = self.instrument_presets();
        presets.save(&mut self.core.editor, slot, name, category, replace)
    }

    /// The same for an agent. The history names it.
    pub fn save_instrument_preset_for(
        &mut self,
        slot: SlotId,
        name: &str,
        category: &str,
        replace: bool,
        by: AgentEdit,
    ) -> Result<String, SessionError> {
        self.core.editor.set_agent(Some(by.agent));
        let saved = self.save_instrument_preset(slot, name, category, replace);
        self.core.editor.set_agent(None);
        saved
    }

    /// See [`load`].
    pub fn load_instrument_preset(
        &mut self,
        slot: SlotId,
        preset: &InstrumentPreset,
    ) -> Result<(), SessionError> {
        self.put_instrument_sound(slot, &preset.to_sound()?)
    }

    /// See [`put`].
    pub fn put_instrument_sound(
        &mut self,
        slot: SlotId,
        sound: &Sound,
    ) -> Result<(), SessionError> {
        Ok(self.load_over_rides(slot, |_| true, |editor| put(editor, slot, sound))?)
    }
}
