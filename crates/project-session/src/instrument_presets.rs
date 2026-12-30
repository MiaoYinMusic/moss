//! The presets of Moss’s own devices by name: those that come with Moss, and those that people save.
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

use moss_instruments::preset_text::{Preset, Unreadable};
pub use moss_instruments::wave::preset::{CATEGORIES, values_of};
use moss_project_model::project_file::{self, id_at};
use moss_project_model::{EditError, Editor, Project, Slot, SlotId, file_name};

use crate::device::{GROUPS, PITCHES};
use crate::effects::fitting;
use crate::plugin_favorites::{FavoritesFile, write_safely};
use crate::templates::sorting_key;
use crate::{AgentEdit, FactoryDevice, Instrument, Session, SessionError};

const WAVE: FactoryDevice = FactoryDevice::Instrument(Instrument::WaveSynth);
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
    pub device: Option<FactoryDevice>,
    /// Of the preset that it had last.
    pub name: String,
    pub macros: [String; 4],
    pub knobs: BTreeMap<u16, f64>,
}

impl Sound {
    pub fn of(slot: &Slot) -> Self {
        Self {
            device: FactoryDevice::of(&slot.device),
            name: slot.preset.clone(),
            macros: slot.macro_names.clone(),
            knobs: slot.knobs.clone(),
        }
    }
}

/// One in the list. No two have the same name.
#[derive(Clone, Debug, PartialEq)]
pub struct InstrumentPreset {
    pub device: FactoryDevice,
    pub name: String,
    pub is_starred: bool,
    /// Those that come with Moss have none.
    file: Option<PathBuf>,
    sound: Result<Preset, Unreadable>,
}

impl InstrumentPreset {
    pub(crate) fn factory(device: FactoryDevice, sound: Preset) -> Self {
        Self {
            device,
            name: sound.name.clone(),
            is_starred: false,
            file: None,
            sound: Ok(sound),
        }
    }

    /// Whether it is a file on this computer. The others come with Moss.
    pub fn is_own(&self) -> bool {
        self.file.is_some()
    }

    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    pub fn category(&self) -> &'static str {
        let categories = self.device.categories();
        let written = self
            .sound
            .as_ref()
            .map_or("", |sound| sound.category.as_str());
        if categories.is_empty() {
            if self.is_own() {
                return "";
            }
            return GROUPS
                .into_iter()
                .find(|group| *group == written)
                .unwrap_or("");
        }
        categories
            .iter()
            .copied()
            .find(|it| *it == written)
            .unwrap_or("Other")
    }

    pub fn good_for(&self) -> &str {
        self.sound
            .as_ref()
            .map_or("", |sound| sound.good_for.as_str())
    }

    /// The error says why it cannot be loaded.
    pub fn sound(&self) -> Result<&Preset, SessionError> {
        let name = &self.name;
        self.sound.as_ref().map_err(|why| {
            SessionError::say(match why {
                Unreadable::Newer => format!(
                    "“{name}” comes from a newer version of Moss. Update Moss and try again."
                ),
                Unreadable::Other => format!(
                    "“{name}” belongs to another device. Move it to that device’s preset folder."
                ),
                Unreadable::Damaged => format!("“{name}” is damaged. Move it to the Trash."),
                Unreadable::Closed => {
                    format!("Moss couldn’t read “{name}”. Check the permissions of its file.")
                }
            })
        })
    }

    /// The sound the Wave Synth browser is trying. Other devices also need the live slot.
    pub fn to_sound(&self) -> Result<Sound, SessionError> {
        let sound = self.sound()?;
        Ok(Sound {
            device: Some(self.device),
            name: self.name.clone(),
            macros: sound.macros.clone(),
            knobs: sound.values.clone(),
        })
    }

    /// Whether each word is in the name, category or description. The window can also give
    /// what it says instead of them in its language.
    pub fn is_found(&self, words: &str, said: &str) -> bool {
        let text = format!(
            "{} {} {} {said}",
            self.name,
            self.category(),
            self.good_for()
        )
        .to_lowercase();
        let words = words.to_lowercase();
        words.split_whitespace().all(|word| text.contains(word))
    }

    pub fn default_of(device: FactoryDevice) -> Self {
        Self::factory(device, Preset::default())
    }

    /// The values a preset fits to the routing of its destination.
    pub fn fitted(project: &Project, slot: &Slot) -> Vec<(u16, Option<f64>)> {
        match FactoryDevice::of(&slot.device) {
            Some(FactoryDevice::Fx(effect)) => fitting(project, slot.track, effect),
            _ => Vec::new(),
        }
    }

    /// Whether reloading would change the sound. The caller resolves the name first.
    pub fn differs_from(&self, now: &Sound, fitted: &[(u16, Option<f64>)]) -> bool {
        now.device == Some(self.device)
            && self.sound.as_ref().is_ok_and(|sound| {
                if self.device == WAVE {
                    sound.macros != now.macros
                        || values_of(&now.knobs).is_none_or(|values| values != sound.values)
                } else {
                    differs(&now.knobs, &self.knobs_to_load(&now.knobs, fitted, sound))
                }
            })
    }

    /// The preset's base values in this slot. Kept knobs have no value here.
    pub fn knobs_to_load(
        &self,
        stored: &BTreeMap<u16, f64>,
        fitted: &[(u16, Option<f64>)],
        sound: &Preset,
    ) -> Vec<(u16, Option<f64>)> {
        // One without a dry sound comes from such a bus, so its own level fits there.
        let is_wet = |(id, value): &(u16, Option<f64>)| {
            *value == Some(0.) && sound.values.get(id) == Some(&0.)
        };
        let fitted = if fitted.iter().any(is_wet) {
            &[]
        } else {
            fitted
        };
        let mut knobs: Vec<_> = self
            .device
            .parameters()
            .iter()
            .filter(|knob| !self.device.keeps(knob.id))
            .map(|knob| {
                let id = knob.id;
                let wanted = fitted
                    .iter()
                    .find(|(of, _)| *of == id)
                    .map_or_else(|| sound.values.get(&id).copied(), |(_, value)| *value)
                    .unwrap_or(knob.default);
                // Keep the stored representation when the knob already sounds right.
                let now = stored.get(&id).copied();
                let value = if now.unwrap_or(knob.default) == wanted {
                    now
                } else {
                    Some(wanted)
                };
                (id, value)
            })
            .collect();
        if self.device.has_pitches(&sound.values) {
            // Also those that neither the slot nor the preset has. Somebody else can load one
            // with other keys at the same time.
            knobs.extend(PITCHES.map(|id| (id, sound.values.get(&id).copied())));
        }
        knobs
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
    let at = all.iter().position(|it| it.name == name).or_else(|| {
        let name = name.to_lowercase();
        all.iter().position(|it| it.name.to_lowercase() == name)
    });
    let at = match (at, back) {
        (Some(at), false) if at < last => at + 1,
        (_, false) => 0,
        (Some(at), true) if at > 0 => at - 1,
        (_, true) => last,
    };
    Some(all[at])
}

pub fn device_at(project: &Project, slot: SlotId) -> Result<FactoryDevice, EditError> {
    let slot = project.slot(slot).ok_or(EditError::NoSuchSlot(slot))?;
    FactoryDevice::of(&slot.device).ok_or(EditError::WrongKind(
        "choose an instrument or an effect of Moss",
    ))
}

fn differs(stored: &BTreeMap<u16, f64>, knobs: &[(u16, Option<f64>)]) -> bool {
    knobs
        .iter()
        .any(|(id, value)| stored.get(id).copied() != *value)
}

/// Loads the sound and the name together. Wave Synth uses its original restore path.
pub fn load(
    editor: &mut Editor,
    slot: SlotId,
    preset: &InstrumentPreset,
) -> Result<(), SessionError> {
    let project = editor.project();
    let old = project.slot(slot).ok_or(EditError::NoSuchSlot(slot))?;
    if FactoryDevice::of(&old.device) != Some(preset.device) {
        return Err(SessionError::say("Choose a preset of this device."));
    }
    editor.check_preset_slot(slot)?;
    if preset.device == WAVE {
        return put(editor, slot, &preset.to_sound()?);
    }
    let sound = preset.sound()?;
    let fitted = InstrumentPreset::fitted(project, old);
    let knobs = preset.knobs_to_load(&old.knobs, &fitted, sound);
    if old.preset != preset.name || differs(&old.knobs, &knobs) {
        editor.group("Load Preset", |editor| {
            editor.set_knobs(slot, &knobs)?;
            editor.set_preset_name(slot, &preset.name)
        })?;
    }
    Ok(())
}

/// Restores the stored values, including which knobs were unset before trying a preset.
pub fn put(editor: &mut Editor, slot: SlotId, sound: &Sound) -> Result<(), SessionError> {
    let project = editor.project();
    let old = project.slot(slot).ok_or(EditError::NoSuchSlot(slot))?;
    let device = FactoryDevice::of(&old.device);
    if device.is_none() || device != sound.device {
        return Err(SessionError::say("Choose a sound of this device."));
    }
    editor.check_preset_slot(slot)?;
    let mut knobs: BTreeMap<_, _> = old.knobs.keys().map(|id| (*id, None)).collect();
    knobs.extend(sound.knobs.iter().map(|(id, value)| (*id, Some(*value))));
    let knobs: Vec<_> = knobs
        .into_iter()
        .filter(|(id, value)| old.knobs.get(id).copied() != *value)
        .collect();
    editor.group("Load Preset", |editor| {
        editor.turn_knobs(slot, &knobs)?;
        if device == Some(WAVE) {
            for (number, name) in sound.macros.iter().enumerate() {
                editor.name_macro(slot, number, name)?;
            }
        }
        editor.name_preset(slot, &sound.name)
    })?;
    Ok(())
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
    pub fn files(&self, device: FactoryDevice) -> PathBuf {
        self.folder.join(device.name())
    }

    fn path(&self, device: FactoryDevice, name: &str) -> PathBuf {
        self.files(device).join(format!("{name}{ENDING}"))
    }

    fn stars(&self) -> FavoritesFile {
        FavoritesFile::open(self.folder.join(STARS))
    }

    /// In the order in which they are shown. One that somebody has saved hides one of ours with
    /// the same name.
    pub fn all(&self, device: FactoryDevice) -> Vec<InstrumentPreset> {
        let mut own = self.own(device);
        let names: BTreeSet<_> = own.iter().map(|it| it.name.to_lowercase()).collect();
        let sort = |it: &InstrumentPreset| {
            let category = device
                .categories()
                .iter()
                .position(|name| *name == it.category());
            (category, sorting_key(&it.name), it.name.clone())
        };
        let mut all: Vec<_> = device
            .presets()
            .into_iter()
            .filter(|it| !names.contains(&it.name.to_lowercase()))
            .map(|sound| InstrumentPreset::factory(device, sound))
            .collect();
        if device != WAVE {
            own.sort_by_cached_key(sort);
        }
        all.extend(own);
        let stars = self.stars().current();
        for preset in &mut all {
            preset.is_starred = stars.is_starred(&star_of(device, &preset.name));
        }
        if device == WAVE {
            all.sort_by_cached_key(sort);
        }
        all
    }

    /// Without their stars.
    fn own(&self, device: FactoryDevice) -> Vec<InstrumentPreset> {
        let files = fs::read_dir(self.files(device)).into_iter().flatten();
        let read = |file: std::io::Result<fs::DirEntry>| {
            let path = file.ok()?.path();
            // As a song keeps it.
            let name = without_ending(path.file_name()?.to_str()?)?.trim();
            let is_shown =
                !name.is_empty() && !name.starts_with('.') && !name.contains(char::is_control);
            is_shown.then(|| InstrumentPreset {
                device,
                name: name.to_owned(),
                is_starred: false,
                sound: fs::read(&path)
                    .map_or(Err(Unreadable::Closed), |it| device.read_preset(&it)),
                file: Some(path.clone()),
            })
        };
        files.filter_map(read).collect()
    }

    /// In whatever upper and lower case.
    pub fn named(
        &self,
        device: FactoryDevice,
        name: &str,
    ) -> Result<InstrumentPreset, SessionError> {
        self.find(device, name)
            .ok_or_else(|| SessionError::say(format!("There is no preset named “{name}”.")))
    }

    fn find(&self, device: FactoryDevice, name: &str) -> Option<InstrumentPreset> {
        let mut all = self.all(device);
        let at = self.place(device, &all, name)?;
        Some(all.swap_remove(at))
    }

    /// Where it is among [`Self::all`].
    fn place(&self, device: FactoryDevice, all: &[InstrumentPreset], name: &str) -> Option<usize> {
        // First the file with this name. The disk decides which one that is: many take other
        // upper and lower case for the same, and accents that are written in another way.
        let id = id_at(&self.path(device, name)).ok();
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
        good_for: Option<&str>,
        replace: bool,
    ) -> Result<String, SessionError> {
        let device = device_at(editor.project(), slot)?;
        let (mut name, old) = match self.find(device, name.trim()) {
            // It has its name already, also if no new one could be called like that.
            Some(old) => (old.name.clone(), Some(old)),
            None => {
                let name = checked(name)?;
                let old = self.find(device, &name);
                (name, old)
            }
        };
        let categories = device.categories();
        if categories.is_empty() && !category.is_empty() {
            return Err(SessionError::say("These presets have no categories."));
        }
        if !categories.is_empty() && !categories.contains(&category) {
            return Err(SessionError::say("Choose a category for the preset."));
        }
        let from = editor
            .project()
            .slot(slot)
            .ok_or(EditError::NoSuchSlot(slot))?;
        editor.check_preset_slot(slot)?;
        let mut path = self.path(device, &name);
        let mut description = String::new();
        let mut unknown = Vec::new();
        if let Some(old) = old {
            // First, because nothing may take the place of what cannot be read.
            let old_sound = old.sound()?;
            unknown.clone_from(&old_sound.unknown);
            description.clone_from(&old_sound.good_for);
            if !replace {
                return Err(is_there(&old.name));
            }
            name = old.name;
            path = old.file.unwrap_or_else(|| self.path(device, &name));
        }
        let sound = Preset {
            name: name.clone(),
            category: category.to_owned(),
            good_for: good_for.map_or(description, str::to_owned),
            macros: from.macro_names.clone(),
            values: device.values_of(&from.knobs).ok_or_else(|| {
                let name = device.name();
                SessionError::say(format!("Update Moss to use “{name}”."))
            })?,
            unknown,
        };
        fs::create_dir_all(self.files(device))
            .and_then(|()| write_safely(&path, &sound.write_for(device.name())))
            .map_err(|error| SessionError::Io("The preset could not be saved", error))?;
        changed();
        editor.name_preset(slot, &name).map_err(|error| {
            SessionError::say(format!(
                "The preset was saved. Moss couldn’t write its name to the song. {error}"
            ))
        })?;
        Ok(name)
    }

    /// Returns the new name. Songs that have the old one keep it.
    pub fn rename(
        &self,
        device: FactoryDevice,
        name: &str,
        new: &str,
    ) -> Result<String, SessionError> {
        let (old, file) = self.own_named(device, name)?;
        old.sound()?;
        let new = checked(new)?;
        // It can also get other upper and lower case.
        if let Some(other) = self
            .find(device, &new)
            .filter(|other| other.file != old.file)
        {
            return Err(is_there(&other.name));
        }
        // First, because nothing has changed yet if this fails.
        if old.is_starred {
            self.set_star(device, &new, true)?;
        }
        let renamed = project_file::replace(&file, &self.path(device, &new));
        if old.is_starred && new != old.name {
            let gone = if renamed.is_ok() { &old.name } else { &new };
            self.forget_star(device, gone);
        }
        renamed.map_err(|error| SessionError::Io("The preset could not be renamed", error))?;
        changed();
        Ok(new)
    }

    /// `trash` gets the file. It stays if that fails.
    pub fn delete(
        &self,
        device: FactoryDevice,
        name: &str,
        trash: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<(), SessionError> {
        let (old, file) = self.own_named(device, name)?;
        trash(&file).map_err(|error| {
            SessionError::say(format!("“{}” is still where it was. {error}", old.name))
        })?;
        changed();
        if old.is_starred {
            self.forget_star(device, &old.name);
        }
        Ok(())
    }

    /// With its file.
    fn own_named(
        &self,
        device: FactoryDevice,
        name: &str,
    ) -> Result<(InstrumentPreset, PathBuf), SessionError> {
        let preset = self.named(device, name)?;
        let file = preset.file.clone().ok_or_else(|| {
            let name = &preset.name;
            SessionError::say(format!(
                "“{name}” comes with Moss. Save it under another name to change it."
            ))
        })?;
        Ok((preset, file))
    }

    pub fn star(&self, device: FactoryDevice, name: &str, on: bool) -> Result<(), SessionError> {
        self.set_star(device, &self.named(device, name)?.name, on)
    }

    fn set_star(&self, device: FactoryDevice, name: &str, on: bool) -> Result<(), SessionError> {
        fs::create_dir_all(&self.folder)
            .map_err(|error| SessionError::Io("Moss couldn’t save the favorites", error))?;
        self.stars().change(|stars| {
            stars.set_starred(&star_of(device, name), on);
            Ok(())
        })?;
        changed();
        Ok(())
    }

    /// Of a name that no preset has any more. If this fails, only a line is left that nobody sees.
    fn forget_star(&self, device: FactoryDevice, name: &str) {
        self.set_star(device, name, false).ok();
    }
}

fn changed() {
    CHANGES.fetch_add(1, Ordering::Relaxed);
}

/// Reads each device’s folder once, when the first slot with a name needs it.
pub struct PresetsOfSlots {
    presets: InstrumentPresets,
    all: Vec<(FactoryDevice, OnceCell<Vec<InstrumentPreset>>)>,
}

impl PresetsOfSlots {
    pub fn new(presets: InstrumentPresets) -> Self {
        let all = FactoryDevice::all()
            .map(|device| (device, OnceCell::new()))
            .collect();
        Self { presets, all }
    }

    /// As [`InstrumentPresets::all`] lists them.
    pub fn all(&self, device: FactoryDevice) -> &[InstrumentPreset] {
        let cached = self.all.iter().find(|(of, _)| *of == device);
        cached.map_or(&[], |(_, all)| all.get_or_init(|| self.presets.all(device)))
    }

    /// The one that this slot got last, unless only somebody else has it or nobody can read it.
    pub fn of(&self, slot: &Slot) -> Option<&InstrumentPreset> {
        if slot.preset.is_empty() {
            return None;
        }
        let device = FactoryDevice::of(&slot.device)?;
        let all = self.all(device);
        let preset = &all[self.presets.place(device, all, &slot.preset)?];
        preset.sound.is_ok().then_some(preset)
    }
}

fn star_of(device: FactoryDevice, name: &str) -> String {
    format!("{}/{name}", device.name())
}

fn is_there(name: &str) -> SessionError {
    SessionError::say(format!(
        "There is already a preset named “{name}”. Choose another name."
    ))
}

fn without_ending(name: &str) -> Option<&str> {
    let (name, ending) = name.split_at_checked(name.len().checked_sub(ENDING.len())?)?;
    ending.eq_ignore_ascii_case(ENDING).then_some(name)
}

/// A name that a file can have, as for templates.
pub fn checked(name: &str) -> Result<String, SessionError> {
    let mut name = name.trim();
    // All of them, so that asking again for the name that this returns finds the same file.
    while let Some(rest) = without_ending(name) {
        name = rest.trim_end();
    }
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
        good_for: Option<&str>,
        replace: bool,
    ) -> Result<String, SessionError> {
        let presets = self.instrument_presets();
        presets.save(
            &mut self.core.editor,
            slot,
            name,
            category,
            good_for,
            replace,
        )
    }

    /// The same for an agent. The history names it.
    pub fn save_instrument_preset_for(
        &mut self,
        slot: SlotId,
        name: &str,
        category: &str,
        good_for: Option<&str>,
        replace: bool,
        by: AgentEdit,
    ) -> Result<String, SessionError> {
        self.core.editor.set_agent(Some(by.agent));
        let saved = self.save_instrument_preset(slot, name, category, good_for, replace);
        self.core.editor.set_agent(None);
        saved
    }

    /// See [`load`].
    pub fn load_instrument_preset(
        &mut self,
        slot: SlotId,
        preset: &InstrumentPreset,
    ) -> Result<(), SessionError> {
        load(&mut self.core.editor, slot, preset)
    }

    /// See [`put`].
    pub fn put_instrument_sound(
        &mut self,
        slot: SlotId,
        sound: &Sound,
    ) -> Result<(), SessionError> {
        put(&mut self.core.editor, slot, sound)
    }
}
