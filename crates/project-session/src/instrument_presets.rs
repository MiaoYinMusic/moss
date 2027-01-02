//! The presets of Moss’s own devices by name: those that come with Moss, and those that people save.
//! These are files in the profile, which they can send each other.
//!
//! ```text
//!  <profile>/Presets/favorites.txt                      the stars
//!  <profile>/Presets/Wave Synth/My Growl.mosspreset     its name is that of the file
//! ```
//!
//! No file is replaced unless somebody has said so and Moss can read it.

use std::borrow::Borrow;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use moss_instruments::preset_text::{Preset, Unreadable};
pub use moss_instruments::wave::preset::{CATEGORIES, values_of};
use moss_project_model::project_file::{self, id_at};
use moss_project_model::{Device, EditError, Editor, Project, Slot, SlotId, TrackKind, file_name};

use crate::device::GROUPS;
use crate::effects::{fitting, only_its_own_sound, write_as_a_whole};
use crate::plugin_favorites::{FavoritesFile, write_safely};
use crate::templates::sorting_key;
use crate::{AgentEdit, FactoryDevice, Instrument, MidiEffect, Session, SessionError};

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
    /// There a preset may have put Dry and Wet elsewhere. That is no edit, also if a track plays
    /// into the bus since.
    pub is_on_a_bus: bool,
}

impl Sound {
    /// `slot` is in this project, or a copy of one there that sounds otherwise.
    pub fn of(project: &Project, slot: &Slot) -> Self {
        let track = project.track(slot.track);
        Self {
            device: FactoryDevice::of(&slot.device),
            name: slot.preset.clone(),
            macros: slot.macro_names.clone(),
            knobs: slot.knobs.clone(),
            is_on_a_bus: track.is_some_and(|track| track.kind == TrackKind::Bus),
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

    /// The complete sound of a Wave Synth preset. Other devices also need the live slot.
    pub fn to_sound(&self) -> Result<Sound, SessionError> {
        let sound = self.sound()?;
        Ok(Sound {
            device: Some(self.device),
            name: self.name.clone(),
            macros: sound.macros.clone(),
            knobs: sound.values.clone(),
            is_on_a_bus: false,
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

    /// Where it puts each field that it sets, also those that it leaves where a new device has
    /// them. `None` only for a pitch that it does not have. Whoever loads it writes all of them,
    /// so that nothing stays from the sound before.
    fn fields(&self) -> Vec<(u16, Option<f64>)> {
        let Ok(sound) = &self.sound else {
            return Vec::new();
        };
        let value = |id| {
            let own = sound.values.get(&id).copied();
            own.or_else(|| self.device.usual(id))
        };
        let fields = self.device.fields(&sound.values).into_iter();
        fields.map(|id| (id, value(id))).collect()
    }

    /// The same as it fits to the strip of this slot.
    fn fields_in(&self, project: &Project, slot: &Slot) -> BTreeMap<u16, Option<f64>> {
        let own = self.fields();
        let is_wet = self.is_wet(&own);
        let mut fields: BTreeMap<_, _> = own.into_iter().collect();
        if !is_wet {
            fields.extend(Self::fitted(project, slot));
        }
        fields
    }

    /// Whether it has no dry sound. It comes from a bus that only gets sends then, so its own
    /// level fits there.
    fn is_wet(&self, fields: &[(u16, Option<f64>)]) -> bool {
        let FactoryDevice::Fx(effect) = self.device else {
            return false;
        };
        let mut knobs = only_its_own_sound(effect).into_iter();
        knobs.any(|(id, value)| value == 0. && fields.contains(&(id, Some(0.))))
    }

    /// Where loading it into this slot puts the knobs.
    pub fn knobs_in(&self, project: &Project, slot: &Slot) -> Vec<(u16, f64)> {
        let fields = self.fields_in(project, slot).into_iter();
        fields
            .filter_map(|(id, value)| Some((id, value?)))
            .collect()
    }

    /// The same without the pitches that it does not have.
    pub fn knobs(&self) -> Vec<(u16, f64)> {
        let fields = self.fields().into_iter();
        fields
            .filter_map(|(id, value)| Some((id, value?)))
            .collect()
    }

    /// Whether somebody has turned one of its knobs since. The caller resolves the name first.
    pub fn differs_from(&self, now: &Sound) -> bool {
        if now.device != Some(self.device) {
            return false;
        }
        match &self.sound {
            Ok(sound) if self.device == WAVE => {
                sound.macros != now.macros
                    || values_of(&now.knobs).is_none_or(|values| values != sound.values)
            }
            _ => self.turned(now, 1) > 0,
        }
    }

    /// How many of its fields stand elsewhere, up to `most`.
    fn turned(&self, now: &Sound, most: usize) -> usize {
        let fields = self.fields();
        let on_a_bus = match self.device {
            FactoryDevice::Fx(effect) if now.is_on_a_bus && !self.is_wet(&fields) => {
                only_its_own_sound(effect)
            }
            _ => Vec::new(),
        };
        let count = |on_a_bus: &[(u16, f64)]| {
            let is_turned = |&&(id, value): &&(u16, Option<f64>)| {
                let other = on_a_bus.iter().find(|knob| knob.0 == id);
                let wanted = other.map_or(value, |knob| Some(knob.1));
                let stands = now.knobs.get(&id).copied();
                match (stands.or_else(|| self.device.usual(id)), wanted) {
                    (Some(stands), Some(wanted)) => (stands - wanted).abs() > 1e-6,
                    (stands, wanted) => stands != wanted,
                }
            };
            fields.iter().filter(is_turned).take(most).count()
        };
        // Both values together are no edit, and one of them alone is.
        count(&[]).min(count(&on_a_bus))
    }
}

/// The preset that a slot has, as its place in `all`, and whether somebody has turned a knob since.
/// Every window asks here, and agents for a slot with a name, so they give one answer, also after an
/// undo and after an edit of somebody else.
///
/// The song has the name of the preset that was loaded last. A Moss up to 0.2.14 leaves it alone
/// when it loads one, so a factory preset whose knobs are there goes first. Without a name it is
/// the closest one, as long as no other one and no new device is as close: nobody has loaded that.
/// `None` also for a name that only somebody else has.
pub fn preset_there<P: Borrow<InstrumentPreset>>(all: &[P], now: &Sound) -> Option<(usize, bool)> {
    let all = || all.iter().map(P::borrow);
    let exact = all().position(|it| it.name == now.name);
    let named = exact.or_else(|| {
        let small = now.name.to_lowercase();
        all().position(|it| it.name.to_lowercase() == small)
    });
    if let Some(at) = named.filter(|at| all().nth(*at).is_some_and(|it| !it.differs_from(now))) {
        return Some((at, false));
    }
    let device = now.device.filter(|device| *device != WAVE);
    let mut fewest = device.map_or(0, |device| {
        InstrumentPreset::default_of(device).turned(now, usize::MAX)
    });
    let mut closest = None;
    let ours = all().enumerate().filter(|(_, it)| !it.is_own());
    for (at, preset) in ours.filter(|_| device.is_some()) {
        match preset.turned(now, fewest + 1) {
            0 => return Some((at, false)),
            less if less < fewest => (fewest, closest) = (less, Some((at, true))),
            same if same == fewest => closest = None,
            _ => {}
        }
    }
    if now.name.is_empty() {
        closest
    } else {
        named.map(|at| (at, true))
    }
}

/// The only preset of Moss that has all these knobs. Up to 0.2.14 a Moss writes no name when it
/// loads one, so the history of an older song can only be asked for what was written.
pub fn matching_preset(
    device: &Device,
    written: &BTreeMap<u16, f64>,
    on_bus: bool,
) -> Option<&'static str> {
    let device = FactoryDevice::of(device)?;
    let levels = match device {
        FactoryDevice::Fx(effect) if on_bus => only_its_own_sound(effect),
        _ => Vec::new(),
    };
    let is_there = |preset: &&InstrumentPreset| {
        let mut knobs: BTreeMap<_, _> = preset.knobs().into_iter().collect();
        let is_same = knobs == *written;
        knobs.extend(levels.iter().copied());
        is_same || knobs == *written
    };
    let mut there = device.presets().iter().filter(is_there);
    let name = there.next()?.name.as_str();
    there.next().is_none().then_some(name)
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

/// What loading a preset writes into a slot.
pub(crate) struct Loading {
    slot: SlotId,
    /// `None` is where a new device has it.
    knobs: BTreeMap<u16, Option<f64>>,
    /// Only of a Wave Synth.
    macros: Option<[String; 4]>,
    name: String,
}

impl Loading {
    /// `given` are knobs that somebody wants elsewhere than the preset has them.
    pub(crate) fn of(
        editor: &Editor,
        slot: SlotId,
        preset: &InstrumentPreset,
        given: &[(u16, Option<f64>)],
    ) -> Result<Self, SessionError> {
        let project = editor.project();
        let old = project.slot(slot).ok_or(EditError::NoSuchSlot(slot))?;
        if FactoryDevice::of(&old.device) != Some(preset.device) {
            return Err(SessionError::say("Choose a preset of this device."));
        }
        editor.check_preset_slot(slot)?;
        let sound = preset.sound()?;
        let is_wave = preset.device == WAVE;
        let mut knobs = BTreeMap::new();
        if is_wave {
            // Also what only a newer Moss knows, and the modulations of the sounds that somebody
            // else can load at the same time.
            let ours = preset.device.presets().iter().flat_map(|it| &it.sound);
            let ours = ours.flat_map(|sound| sound.values.keys());
            knobs.extend(old.knobs.keys().chain(ours).map(|id| (*id, None)));
        }
        knobs.extend(preset.fields_in(project, old));
        knobs.extend(given.iter().copied());
        let (scale, more) = MidiEffect::SCALES;
        let is_given = |id| given.iter().any(|(knob, _)| *knob == id);
        if preset.device == FactoryDevice::Midi(MidiEffect::Transposer)
            && is_given(scale)
            && !is_given(more)
        {
            // As when somebody chooses a Scale without a preset.
            knobs.insert(more, Some(0.));
        }
        Ok(Self {
            slot,
            knobs,
            macros: is_wave.then(|| sound.macros.clone()),
            name: preset.name.clone(),
        })
    }

    /// The sound of a Wave Synth takes the place of all that was there.
    fn sets(&self, knob: u16) -> bool {
        self.macros.is_some() || self.knobs.contains_key(&knob)
    }

    /// The knobs and the names together, or nothing if all of it stands already.
    fn write(&self, editor: &mut Editor) -> Result<(), EditError> {
        let knobs = self.knobs.iter().map(|(id, value)| (*id, *value));
        let knobs: Vec<_> = knobs.collect();
        let (name, macros) = (Some(self.name.as_str()), self.macros.as_ref());
        write_as_a_whole(editor, "Load Preset", self.slot, &knobs, name, macros)
    }
}

/// Loads the sound and the name together.
pub fn load(
    editor: &mut Editor,
    slot: SlotId,
    preset: &InstrumentPreset,
) -> Result<(), SessionError> {
    load_with(editor, slot, preset, &[])
}

/// A preset with knobs that somebody wants elsewhere than it has them. `None` is where a new
/// device has it. All of it is written at once: a preset that is left out because it stands would
/// let the knobs of somebody else come between.
pub fn load_with(
    editor: &mut Editor,
    slot: SlotId,
    preset: &InstrumentPreset,
    given: &[(u16, Option<f64>)],
) -> Result<(), SessionError> {
    Ok(Loading::of(editor, slot, preset, given)?.write(editor)?)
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
        let ours = device.presets().iter();
        let ours = ours.filter(|it| !names.contains(&it.name.to_lowercase()));
        let mut all: Vec<_> = ours.cloned().collect();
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
        self.find(device, name).ok_or_else(|| is_missing(name))
    }

    fn find(&self, device: FactoryDevice, name: &str) -> Option<InstrumentPreset> {
        let mut all = self.all(device);
        let at = self.place(device, &all, name)?;
        Some(all.swap_remove(at))
    }

    /// The one that a new preset with this name would replace or hide. As with templates, the disk
    /// decides whether other upper and lower case is another name.
    pub fn in_the_way(&self, device: FactoryDevice, name: &str) -> Option<InstrumentPreset> {
        let is_same = |it: &InstrumentPreset| {
            !it.is_own() || it.name == name || self.path(device, name).symlink_metadata().is_ok()
        };
        self.find(device, name).filter(is_same)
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
        let from = editor.project().slot(slot);
        let from = from.ok_or(EditError::NoSuchSlot(slot))?;
        let name = self.write(editor, from, name, category, good_for, replace)?;
        editor.name_preset(slot, &name).map_err(only_the_file)?;
        Ok(name)
    }

    /// Only the file. `from` need not be as in the song.
    fn write(
        &self,
        editor: &Editor,
        from: &Slot,
        name: &str,
        category: &str,
        good_for: Option<&str>,
        replace: bool,
    ) -> Result<String, SessionError> {
        let device = device_at(editor.project(), from.id)?;
        let (mut name, old) = match self.in_the_way(device, name.trim()) {
            // It has its name already, also if no new one could be called like that.
            Some(old) => (old.name.clone(), Some(old)),
            None => {
                let name = checked(name)?;
                let old = self.in_the_way(device, &name);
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
        editor.check_preset_slot(from.id)?;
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
        Ok(name)
    }

    /// Returns the new name. Songs that have the old one keep it.
    pub fn rename(
        &self,
        device: FactoryDevice,
        name: &str,
        new: &str,
    ) -> Result<String, SessionError> {
        self.rename_and_star(device, name, new, None)
    }

    /// The same with a star or without one, if `starred` says so. Both are done or neither.
    pub fn rename_and_star(
        &self,
        device: FactoryDevice,
        name: &str,
        new: &str,
        starred: Option<bool>,
    ) -> Result<String, SessionError> {
        let (old, file) = self.own_named(device, name)?;
        old.sound()?;
        let new = checked(new)?;
        // It can also get other upper and lower case.
        let other = self.in_the_way(device, &new);
        if let Some(other) = other.filter(|other| other.file != old.file) {
            return Err(is_there(&other.name));
        }
        // First, because nothing has changed yet if this fails.
        if let Some(on) = starred.or(old.is_starred.then_some(true)) {
            self.set_star(device, &new, on)?;
        }
        let renamed = project_file::replace(&file, &self.path(device, &new));
        if new != old.name {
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

    /// With its file. Only the one that is written like this: if somebody has just renamed it, no
    /// other one may go in its place.
    fn own_named(
        &self,
        device: FactoryDevice,
        name: &str,
    ) -> Result<(InstrumentPreset, PathBuf), SessionError> {
        let mut all = self.all(device).into_iter();
        let preset = (all.find(|it| it.name == name)).ok_or_else(|| is_missing(name))?;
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

    /// See [`preset_there`]. `None` also for a slot without a name and if nobody can read it.
    pub fn of(&self, project: &Project, slot: &Slot) -> Option<(&InstrumentPreset, bool)> {
        let now = Sound::of(project, slot);
        let all = self.all(now.device.filter(|_| !now.name.is_empty())?);
        let (at, is_edited) = preset_there(all, &now)?;
        all[at].sound.is_ok().then_some((&all[at], is_edited))
    }
}

fn star_of(device: FactoryDevice, name: &str) -> String {
    format!("{}/{name}", device.name())
}

fn is_missing(name: &str) -> SessionError {
    SessionError::say(format!("There is no preset named “{name}”."))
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

fn only_the_file(error: impl std::fmt::Display) -> SessionError {
    SessionError::say(format!(
        "The preset was saved. Moss couldn’t write its name to the song. {error}"
    ))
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

    /// The same with what is heard here. A preset that somebody tries is kept once its sound is in
    /// the file, so it goes on being tried if that fails.
    pub fn save_heard_preset(
        &mut self,
        slot: SlotId,
        name: &str,
        category: &str,
        replace: bool,
    ) -> Result<String, SessionError> {
        let presets = self.instrument_presets();
        let heard = self.core.slot_heard(slot);
        let heard = heard.ok_or(EditError::NoSuchSlot(slot))?;
        let name = presets.write(&self.core.editor, heard, name, category, None, replace)?;
        self.keep_tried().map_err(only_the_file)?;
        let named = self.core.editor.name_preset(slot, &name);
        named.map_err(only_the_file)?;
        Ok(name)
    }

    /// The same as [`Self::save_instrument_preset`] for an agent. The history names it.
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

    /// See [`load`]. A ride goes on only on the knobs that the preset leaves alone.
    pub fn load_instrument_preset(
        &mut self,
        slot: SlotId,
        preset: &InstrumentPreset,
    ) -> Result<(), SessionError> {
        let loading = Loading::of(&self.core.editor, slot, preset, &[])?;
        let sets = |knob| loading.sets(knob);
        Ok(self.load_over_rides("Load Preset", slot, sets, |editor| loading.write(editor))?)
    }
}
