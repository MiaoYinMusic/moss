//! What the parts of a session share, and the small public types.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;

use moss_engine::{Engine, TrackKey};
use moss_host::KeyPress;
use moss_media::Store;
use moss_model::{Dirty, Editor, FileHash, InputChannels, SlotId, Ticks, TrackId, TrackKind};

use crate::{Keyboards, PluginHost, Profile, SessionError, Transport};

/// What a session needs that lives longer than one project.
pub struct Setup {
    pub profile: Rc<Profile>,
    /// [`SystemPlugins`](crate::SystemPlugins), or a fake one in tests.
    pub plugins: Rc<dyn PluginHost>,
    /// Opened when Moss starts, before any plugin is loaded.
    pub keyboards: Rc<Keyboards>,
    pub preferences: Preferences,
    pub output: Output,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// The sound card, as in [`Preferences::output`].
    Device { muted: bool },
    /// No device: time only moves in [`Session::advance`](crate::Session::advance).
    Offline,
}

/// The part of the settings that concerns an open project. They belong to this
/// computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Preferences {
    /// The id of a device. `None` follows the system setting.
    pub output: Option<String>,
    /// 32 to 1024.
    pub buffer_frames: u32,
    pub input: Option<String>,
    /// For audio tracks without an input of their own.
    pub default_input: InputChannels,
    /// 0 switches it off.
    pub count_in_bars: u32,
    /// Besides the switch for the metronome, which also counts while playing.
    pub metronome_while_recording: bool,
    /// In samples, as Logic's Recording Delay: positive moves recordings later.
    pub recording_delay: i32,
    /// Recorded notes snap to this grid. `None` keeps them as they were played.
    pub input_quantize: Option<Ticks>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            output: None,
            buffer_frames: 128,
            input: None,
            default_input: InputChannels::default(),
            count_in_bars: 1,
            metronome_while_recording: true,
            recording_delay: 0,
            input_quantize: None,
        }
    }
}

/// What is different since the last [`Session::tick`](crate::Session::tick). The
/// playhead and the levels are not in here: ask for them in every frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changed {
    /// Parts of the project, by anybody's edit.
    pub project: Dirty,
    /// Playing, recording, cycle, metronome.
    pub transport: bool,
    /// The selected track, solo, arm, the master volume.
    pub tracks: bool,
    /// The growing region has grown, has begun or is gone.
    pub recording: bool,
    /// Their peaks or their state.
    pub files: BTreeSet<FileHash>,
    /// The status or the window of their plugins.
    pub slots: BTreeSet<SlotId>,
    /// What [`Session::jobs`](crate::Session::jobs) returns.
    pub jobs: bool,
    /// The connection, the people, or who leads when listening together.
    pub sharing: bool,
    /// The output or the input, after a device was lost or came back.
    pub devices: bool,
    /// Sentences for the user, about things that nobody asked for just now.
    pub notices: Vec<String>,
    /// Keys that plugin windows have passed on. Carry out only allowed commands.
    pub keys: Vec<KeyPress>,
    /// Cmd-Q in a plugin window.
    pub wants_to_quit: bool,
}

impl Changed {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// How a track is set on this computer only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrackState {
    pub selected: bool,
    pub soloed: bool,
    /// Only audio tracks are armed. The selected instrument track always is.
    pub armed: bool,
    /// Another track is soloed and this one is not.
    pub silenced_by_solo: bool,
}

/// Something that takes time, for a progress display.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub kind: JobKind,
    /// Of the region or the file.
    pub name: String,
    /// `None` while it waits or cannot say.
    pub fraction: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    /// From the disk into memory.
    Loading,
    Importing,
    /// Turning notes into a file for the others.
    Rendering,
    Bouncing,
    Sending,
    Receiving,
}

/// What all parts may use. The functions here are those that more than one needs.
pub(crate) struct Core {
    pub editor: Editor,
    pub engine: Engine,
    /// There is no device, and no test may open one.
    pub is_offline: bool,
    /// The files of the project. Clone it for a thread.
    pub store: Store,
    pub profile: Rc<Profile>,
    pub plugins: Rc<dyn PluginHost>,
    pub keyboards: Rc<Keyboards>,
    pub preferences: Preferences,
    pub transport: Transport,
    pub mix: Mix,
    /// Parts say here what is different; the next `tick` returns it.
    pub changed: Changed,
}

/// The mixer as far as it is not in the project.
#[derive(Clone, Debug, Default)]
pub(crate) struct Mix {
    pub selected: Option<TrackId>,
    pub soloed: BTreeSet<TrackId>,
    /// No two of them record from the same input, as in Logic.
    pub armed: BTreeSet<TrackId>,
    /// The audio tracks that are being recorded. Their old regions are silent, as in
    /// Logic, so that nobody sings along with themselves.
    pub recorded: BTreeSet<TrackId>,
    /// What the user has chosen. Ask [`Core::input_of`].
    pub inputs: BTreeMap<TrackId, InputChannels>,
    pub master_db: f64,
    /// Faders that are being dragged.
    pub dragged: HashMap<TrackId, Dragged>,
    /// The engine does not know the newest state yet.
    pub is_new: bool,
}

/// A fader under the mouse. Its value is heard, and not in the project yet.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Dragged {
    pub volume_db: Option<f64>,
    pub pan: Option<f64>,
    /// Volume and pan in the project when this began. When they are others, the new
    /// value has come, or somebody else has set one.
    pub before: (f64, f64),
}

impl Core {
    /// Tells the user something that they have not asked for. Once, if it is true of
    /// several tracks.
    pub fn notice(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !self.changed.notices.contains(&text) {
            self.changed.notices.push(text);
        }
    }

    /// Where recordings are until they are complete. What is in there when a
    /// project is opened was interrupted.
    pub fn unfinished_folder(&self) -> Option<PathBuf> {
        let folder = self.editor.folder()?;
        Some(folder.path().join("unfinished"))
    }

    /// What an audio track records from.
    pub fn input_of(&self, track: TrackId) -> InputChannels {
        let chosen = self.mix.inputs.get(&track).copied();
        chosen.unwrap_or(self.preferences.default_input)
    }

    /// Keeps the inputs of the tracks with the project, only on this computer.
    pub fn remember_inputs(&mut self) -> Result<(), SessionError> {
        let Some(folder) = self.editor.folder_mut() else {
            return Ok(());
        };
        if folder.local().inputs == self.mix.inputs {
            return Ok(());
        }
        let inputs = self.mix.inputs.clone();
        let saved = folder.update_local(|local| local.inputs = inputs);
        saved.map_err(|error| SessionError::Io("The input could not be remembered", error))
    }

    pub fn track_kind(&self, track: TrackId) -> Option<TrackKind> {
        Some(self.editor.project().track(track)?.kind)
    }
}

pub(crate) fn key_of(track: TrackId) -> TrackKey {
    track.raw()
}

/// The model and `moss-media` have a type each for the same bytes.
pub(crate) fn media_hash(file: FileHash) -> moss_media::Hash {
    moss_media::Hash(file.0)
}

pub(crate) fn file_hash(hash: moss_media::Hash) -> FileHash {
    FileHash(hash.0)
}

/// The extension under which the store keeps a file. The same content must have the
/// same one on every computer, also when it arrives without a name.
///
/// `start` is the first 12 bytes. What is no audio is the settings of a plugin.
pub(crate) fn extension_of(start: &[u8]) -> &'static str {
    match start {
        [b'R', b'I', b'F', b'F', ..] => "wav",
        [b'c', b'a', b'f', b'f', ..] => "caf",
        [b'F', b'O', b'R', b'M', ..] => "aif",
        [b'f', b'L', b'a', b'C', ..] => "flac",
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => "m4a",
        [b'I', b'D', b'3', ..] => "mp3",
        _ => "state",
    }
}

#[cfg(test)]
mod tests {
    use super::extension_of;

    #[test]
    fn files_say_what_they_are() {
        assert_eq!(extension_of(b"RIFF\x24\x00\x00\x00WAVE"), "wav");
        assert_eq!(extension_of(b"caff\x00\x01\x00\x00desc"), "caf");
        assert_eq!(extension_of(b"\x00\x00\x00\x20ftypM4A "), "m4a");
        assert_eq!(extension_of(b"\x01\x80\x01"), "state");
        assert_eq!(extension_of(b""), "state");
    }
}
