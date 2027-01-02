//! What the parts of a session share, and the small public types.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use moss_audio_engine::{Engine, TrackKey};
use moss_media_files::Store;
use moss_plugin_host::KeyPress;
use moss_project_model::{
    Automated, ChangeId, ClipId, Dirty, EditError, Editor, FileHash, InputChannels, LostValue,
    OverlappingAudio, OverlappingMidi, PersonId, Project, SlotId, Ticks, TrackId, TrackKind,
};

use crate::transport::Cycle;
use crate::{AutomationMode, Keyboards, PluginHost, Profile, SessionError, Transport};

/// Where a project keeps recordings until they are complete.
pub(crate) const UNFINISHED: &str = "unfinished";

/// The media of an untitled song stays until its last copy has finished reading it.
pub(crate) struct TemporaryMedia {
    pub path: PathBuf,
    keep: AtomicBool,
}

impl TemporaryMedia {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            keep: AtomicBool::new(false),
        }
    }

    pub fn keep(&self) {
        self.keep.store(true, Ordering::Relaxed);
    }
}

impl Drop for TemporaryMedia {
    fn drop(&mut self) {
        if !self.keep.load(Ordering::Relaxed) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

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
    pub software_monitoring: bool,
    pub auto_input_monitoring: bool,
    pub input: Option<String>,
    /// For audio tracks without an input of their own.
    pub default_input: InputChannels,
    /// What the others hear while the microphone of the call is on. `None` is the same as
    /// `default_input`.
    pub call_input: Option<InputChannels>,
    /// Whether this Mac takes part in the calls of shared projects at all.
    pub hears_call: bool,
    /// How loud the others are in calls, in dB. Minus infinity silences somebody.
    pub voice_volumes: BTreeMap<PersonId, f32>,
    /// 0 switches it off.
    pub count_in_bars: u32,
    /// Besides the switch for the metronome, which also counts while playing.
    pub metronome_while_recording: bool,
    /// In samples, as Logic's Recording Delay: positive moves recordings later.
    pub recording_delay: i32,
    /// Recorded notes snap to this grid. `None` keeps them as they were played.
    pub input_quantize: Option<Ticks>,
    /// What recorded audio does where regions are already. A recording keeps to what was
    /// chosen when it began.
    pub overlapping_audio: OverlappingAudio,
    /// The same for recorded notes.
    pub overlapping_midi: OverlappingMidi,
    /// Semitones between a key that is played and what sounds and is recorded, in
    /// [`KEYBOARD_TRANSPOSE`]. See [`transposed`].
    pub keyboard_transpose: i8,
}

/// What [`Preferences::keyboard_transpose`] can be.
pub const KEYBOARD_TRANSPOSE: RangeInclusive<i8> = -24..=24;

/// What sounds when `key` is played on a keyboard. `None` if there is no such note.
pub fn transposed(key: u8, semitones: i8) -> Option<u8> {
    key.checked_add_signed(semitones).filter(|key| *key < 128)
}

impl Preferences {
    pub(crate) fn check_ranges(&mut self) {
        let (least, most) = KEYBOARD_TRANSPOSE.into_inner();
        self.keyboard_transpose = self.keyboard_transpose.clamp(least, most);
        self.voice_volumes.retain(|_, db| {
            if db.is_nan() || *db == 0.0 {
                return false;
            }
            *db = db.min(crate::MOST_VOLUME_DB);
            true
        });
    }
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            output: None,
            buffer_frames: 128,
            software_monitoring: true,
            auto_input_monitoring: true,
            input: None,
            default_input: InputChannels::default(),
            call_input: None,
            hears_call: true,
            voice_volumes: BTreeMap::new(),
            count_in_bars: 1,
            metronome_while_recording: true,
            recording_delay: 0,
            input_quantize: None,
            overlapping_audio: OverlappingAudio::default(),
            overlapping_midi: OverlappingMidi::default(),
            keyboard_transpose: 0,
        }
    }
}

/// What is different since the last [`Session::tick`](crate::Session::tick). The
/// playhead and the levels are not in here: ask for them in every frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changed {
    /// Parts of the open project, or a change to the list of alternatives.
    pub project: Dirty,
    /// Work in an alternative that is closed here.
    pub alternatives: bool,
    /// Playing, recording, cycle, metronome.
    pub transport: bool,
    /// The selected track, solo, arm, the master volume, and which tracks are frozen.
    pub tracks: bool,
    /// The region gains being previewed have changed or the preview has ended.
    pub region_gains: bool,
    /// The growing region has grown, has begun or is gone.
    pub recording: bool,
    /// What has just got into the project from a recording that was stopped.
    pub recorded: FinishedRecording,
    /// The set of keys held on local keyboards.
    pub held_keys: bool,
    /// Their peaks or their state.
    pub files: BTreeSet<FileHash>,
    /// The status or the window of their plugins.
    pub slots: BTreeSet<SlotId>,
    /// A parameter list, value, display string or gesture changed.
    pub parameters: BTreeSet<SlotId>,
    /// What [`Session::jobs`](crate::Session::jobs) returns.
    pub jobs: bool,
    /// The connection, the people, or who leads when listening together.
    pub sharing: bool,
    /// Whose press on Play Together has just brought me in. Never my own.
    pub brought_in: Option<PersonId>,
    /// The output or the input, after a device was lost or came back.
    pub devices: bool,
    /// For the user, about things that nobody asked for just now.
    pub notices: Vec<Notice>,
    /// Keys that plugin windows have passed on. Carry out only allowed commands.
    pub keys: Vec<KeyPress>,
    /// Cmd-Q in a plugin window.
    pub wants_to_quit: bool,
}

/// Something to tell the user.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    /// A whole sentence, or several.
    pub text: String,
    pub offer: Option<Offer>,
}

/// What a notice offers to do about it.
#[derive(Clone, Debug, PartialEq)]
pub enum Offer {
    /// See [`Session::monitor_anyway`](crate::Session::monitor_anyway).
    MonitorAnyway,
    /// These tracks are frozen, and that is in the way.
    Unfreeze(Vec<TrackId>),
    /// All tracks that have changed since they were frozen.
    FreezeAgain,
    /// Somebody else has deleted it.
    RestoreAlternative(ChangeId),
    /// Somebody else has replaced these at the same moment. See
    /// [`Editor::use_mine`](moss_project_model::Editor::use_mine).
    UseMine(Vec<LostValue>),
}

impl Notice {
    pub fn offering(text: impl Into<String>, offer: Offer) -> Self {
        Self {
            text: text.into(),
            offer: Some(offer),
        }
    }
}

impl From<SessionError> for Notice {
    fn from(error: SessionError) -> Self {
        let frozen = match &error {
            SessionError::Edit(EditError::Frozen(tracks)) => Some(tracks),
            _ => None,
        };
        Self {
            text: error.to_string(),
            offer: frozen.map(|tracks| Offer::Unfreeze(tracks.iter().map(|it| it.0).collect())),
        }
    }
}

impl From<EditError> for Notice {
    fn from(error: EditError) -> Self {
        SessionError::from(error).into()
    }
}

macro_rules! from {
    ($($text:ty),*) => { $(
        impl From<$text> for Notice {
            fn from(text: $text) -> Self {
                Self { text: text.into(), offer: None }
            }
        }
    )* };
}

from!(String, &String, &str);

/// A recording that has just got into the project, unless it was thrown away or undone
/// meanwhile, or comes from an earlier session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FinishedRecording {
    /// All that took part, also those on which nobody has played.
    pub tracks: Vec<TrackId>,
    /// Those that have it now, new ones and those that were there.
    pub regions: Vec<ClipId>,
}

impl Changed {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// Source at the strip input, before mute, solo and the fader.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputMonitoring {
    #[default]
    Off,
    SoftwareOff,
    Playback,
    Disconnected,
    MissingChannel,
    Speakers,
    Overload,
    Input,
}

/// How a track is set on this computer only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrackState {
    pub selected: bool,
    pub soloed: bool,
    /// Explicitly record-enabled. Selection alone never sets this flag.
    pub armed: bool,
    /// The I button, independently of automatic monitoring.
    pub monitoring: bool,
    pub input_monitoring: InputMonitoring,
    /// Another track is soloed, and this one has nothing to do with it.
    pub silenced_by_solo: bool,
}

/// Why nothing of a track is heard, however loud it is. If several are true, the first one counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Silence {
    /// Its own mute is on.
    Muted,
    /// The mute of this track stack around it is on.
    Stack(TrackId),
    /// Another track is soloed, and this one has nothing to do with it.
    Solo,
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
    /// A track into the file that it plays from then on.
    Freezing,
    Sending,
    Receiving,
}

/// What all parts may use. The functions here are those that more than one needs.
pub(crate) struct Core {
    pub editor: Editor,
    pub engine: Engine,
    pub preview: crate::sounds::Preview,
    /// There is no device, and no test may open one.
    pub is_offline: bool,
    /// The files of the project. Clone it for a thread.
    pub store: Store,
    /// Where they are if the project is not on disk.
    pub temporary: Option<Arc<TemporaryMedia>>,
    pub profile: Rc<Profile>,
    pub plugins: Rc<dyn PluginHost>,
    pub keyboards: Rc<Keyboards>,
    pub preferences: Preferences,
    /// This person has Moss 0.2.14 or an older one. It stays in Main, says nothing of `elsewhere`,
    /// and takes back nothing in another alternative.
    #[cfg(test)]
    pub is_older: bool,
    pub note_rides: BTreeMap<TrackId, crate::sounds::RecordedAutomation>,
    /// Tracks that are not frozen any more, but play their file until their plug-ins run.
    /// The editor knows the frozen ones.
    pub thawing: BTreeSet<TrackId>,
    pub transport: Transport,
    /// The personal locators and switch while the transport uses the room's Cycle.
    pub own_cycle: Option<(Cycle, bool)>,
    pub audition: Option<crate::take_audition::TakeAudition>,
    /// The tracks that play another take for it.
    pub audition_tracks: BTreeSet<TrackId>,
    /// The preset that somebody tries here. See [`Core::slot_heard`].
    pub tried: Option<crate::tried_presets::Tried>,
    /// When takes were heard from rest. Plug-in moves can arrive late, even after the
    /// next one has begun.
    pub private: Vec<std::ops::Range<u64>>,
    pub mix: Mix,
    /// Goes up whenever the playhead starts, stops or goes somewhere else by a
    /// command. At the end of the cycle it does not.
    pub jumps: u64,
    /// Goes up whenever a playback begins somewhere by a command. A correction
    /// that keeps a shared playback in step is none, other than for `jumps`.
    pub starts: u64,
    /// Counts releases of live MIDI, including when stopping from rest.
    pub stops: u64,
    /// A key already down at Play begins here, even if the first tick comes late.
    pub started_at: Ticks,
    /// Parts say here what is different; the next `tick` returns it.
    pub changed: Changed,
}

/// The mixer as far as it is not in the project.
#[derive(Clone, Debug, Default)]
pub(crate) struct Mix {
    pub selected: Option<TrackId>,
    pub soloed: BTreeSet<TrackId>,
    /// What follows from that, and from where the tracks go.
    pub solo: Solo,
    /// The instruments chosen with R. Otherwise the keyboard follows selection.
    pub armed_instruments: BTreeSet<TrackId>,
    /// Armed audio tracks. No two record from the same input.
    pub armed: BTreeSet<TrackId>,
    /// The audio tracks that are being recorded. Their old regions are silent
    /// while the input takes their place.
    pub recorded: BTreeSet<TrackId>,
    /// Only while recording, also when recording instruments alone.
    pub punch: Option<(Ticks, Ticks)>,
    pub listening: BTreeSet<TrackId>,
    /// What the user has chosen. Ask [`Core::input_of`].
    pub inputs: BTreeMap<TrackId, InputChannels>,
    pub master_db: f64,
    /// Faders and knobs that are in a hand, or that go on with their last value
    /// while automation is written. Counts instead of their curve and of what is in
    /// the project.
    pub held: BTreeMap<Automated, f64>,
    pub held_parameters: BTreeSet<(SlotId, u32)>,
    /// Steps of an arpeggiator that somebody draws just now. They are not in `held`, because
    /// they never become automation.
    pub drawn: Option<moss_project_model::DrawnSteps>,
    /// Those that are not Read.
    pub modes: BTreeMap<TrackId, AutomationMode>,
    /// The engine does not know the newest state yet.
    pub is_new: bool,
}

/// Which ways are open while something is soloed.
///
/// Whoever solos a voice also wants to hear its reverb, and whoever solos the reverb
/// wants to hear what goes into it, but nothing else. So the sound takes a way if it
/// comes from a soloed strip or from one that lies behind it, or if it goes to a
/// soloed strip or to one that lies before it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Solo {
    is_on: bool,
    detectors: BTreeSet<TrackId>,
    behind: BTreeSet<TrackId>,
    before: BTreeSet<TrackId>,
}

impl Solo {
    fn new(project: &Project, soloed: &BTreeSet<TrackId>) -> Self {
        if soloed.is_empty() {
            return Self::default();
        }
        let strips = project.strips_in_order();
        let soloed: BTreeSet<_> = soloed
            .iter()
            .flat_map(|&id| project.controlled_strips(id))
            .collect();
        let ids = || strips.iter().map(|strip| strip.id);
        let reaches = |from, to| project.reaches(from, to);
        Self {
            is_on: true,
            detectors: project.upstream(
                ids()
                    .flat_map(|id| project.slots(id))
                    .filter_map(|s| s.side_chain),
            ),
            behind: ids()
                .filter(|to| soloed.iter().any(|from| reaches(*from, *to)))
                .collect(),
            before: ids()
                .filter(|from| soloed.iter().any(|to| reaches(*from, *to)))
                .collect(),
        }
    }

    /// Whether the sound of one strip goes into another.
    pub fn lets_through(&self, from: TrackId, to: TrackId) -> bool {
        !self.is_on
            || self.detectors.contains(&to)
            || self.behind.contains(&from)
            || self.before.contains(&to)
    }

    pub fn can_skip(&self, track: TrackId) -> bool {
        !self.detectors.contains(&track) && self.silences(track)
    }

    /// Whether nothing of it is heard.
    pub fn silences(&self, track: TrackId) -> bool {
        self.is_on && !self.behind.contains(&track) && !self.before.contains(&track)
    }
}

impl Mix {
    /// After a change of the solos or of the project.
    pub fn update_solo(&mut self, project: &Project) {
        let solo = Solo::new(project, &self.soloed);
        self.is_new |= solo != self.solo;
        self.solo = solo;
    }

    pub fn mode_of(&self, project: &Project, of: Automated) -> AutomationMode {
        let track = project.track_of(of);
        let mode = track.and_then(|track| self.modes.get(&track));
        mode.copied().unwrap_or_default()
    }

    /// Whether moves of it go into its curve.
    pub fn writes(&self, project: &Project, of: Automated) -> bool {
        let track = project.track_of(of).and_then(|track| project.track(track));
        let is_heard = track.is_some_and(|track| !track.ignores_automation);
        is_heard
            && self.mode_of(project, of) != AutomationMode::Read
            && crate::effects::can_move(project, of)
    }
}

impl Core {
    /// Tells the user something that they have not asked for. Once, if it is true of
    /// several tracks.
    pub fn notice(&mut self, notice: impl Into<Notice>) {
        let notice = notice.into();
        if !self.changed.notices.contains(&notice) {
            self.changed.notices.push(notice);
        }
    }

    /// Where recordings are until they are complete. What is in there when a
    /// project is opened was interrupted.
    pub fn unfinished_folder(&self) -> Option<PathBuf> {
        let folder = self.editor.folder()?;
        Some(folder.path().join(UNFINISHED))
    }

    /// Where the project is, also one that nobody has saved yet.
    pub fn place(&self) -> Option<&Path> {
        let folder = self.editor.folder().map(|folder| folder.path());
        folder.or_else(|| self.temporary.as_ref().map(|media| media.path.as_path()))
    }

    /// Also of one that is closed or deleted.
    pub fn alternative_name(&self, id: ChangeId) -> String {
        let mut all = self.editor.alternatives().into_iter();
        let it = all.find(|it| it.id == id);
        it.map_or_else(String::new, |it| it.name)
    }

    /// For the files of the tracks that are frozen in this alternative.
    pub fn freeze_folder(&self) -> Option<PathBuf> {
        let alternative = self.editor.alternative();
        Some(crate::sounds::freeze::folder_in(self.place()?, alternative))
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
        saved.map_err(|error| SessionError::Io("The input could not be remembered. Check that the project folder is writable and try again", error))
    }

    /// Whether none of these tracks still plays the file from when it was frozen.
    pub fn check_thawed(
        &self,
        tracks: impl IntoIterator<Item = TrackId>,
    ) -> Result<(), SessionError> {
        let mut tracks = tracks.into_iter().filter(|id| self.thawing.contains(id));
        match tracks.next().and_then(|id| self.editor.project().track(id)) {
            None => Ok(()),
            Some(track) => Err(SessionError::Say(format!(
                "“{}” is still being unfrozen. Try again in a moment.",
                track.name
            ))),
        }
    }

    pub fn track_kind(&self, track: TrackId) -> Option<TrackKind> {
        Some(self.editor.project().track(track)?.kind)
    }
}

pub(crate) fn key_of(track: TrackId) -> TrackKey {
    track.raw()
}

/// The model and `moss-media-files` have a type each for the same bytes.
pub(crate) fn media_hash(file: FileHash) -> moss_media_files::Hash {
    moss_media_files::Hash(file.0)
}

pub(crate) fn file_hash(hash: moss_media_files::Hash) -> FileHash {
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
