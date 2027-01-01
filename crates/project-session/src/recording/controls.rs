//! What the window can ask about playing live and recording.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use moss_audio_engine::OfflineInput;
use moss_media_files::Peaks;
use moss_project_model::{
    Field, InputChannels, NewNote, OverlappingAudio, OverlappingMidi, Ticks, TrackId, TrackKind,
};

use crate::{Session, SessionError};

/// Something played on the keyboard of the computer or on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LiveEvent {
    /// Velocity 1 to 127.
    NoteOn {
        key: u8,
        velocity: u8,
    },
    NoteOff {
        key: u8,
    },
    Sustain(bool),
    /// -1 to 1.
    Bend(f32),
    /// The modulation wheel, 0 to 1.
    Modulation(f32),
}

/// What has come from the input since it was opened.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TestedInput {
    /// Another one each time that an input is opened. 0 while there is none.
    pub stream: u64,
    /// Silence too.
    pub buffers: u64,
}

/// A region that grows while recording.
#[derive(Clone, Debug)]
pub struct RecordingPreview {
    pub track: TrackId,
    /// On the timeline. `start` is where the region will begin, `end` where it is
    /// now; equal during the count-in.
    pub start: Ticks,
    pub end: Ticks,
    /// On the timeline, also those whose key is still down.
    pub notes: Vec<NewNote>,
    /// Of the file so far, for audio. It is a moment behind what is heard.
    pub peaks: Option<Arc<Peaks>>,
    /// The part of the file that lies between `start` and `end`, counted as `peaks`
    /// counts. Its end may not be in `peaks` yet. Empty until something is there.
    pub first_frame: u64,
    pub frames: u64,
    /// Counts the passes of the cycle, from 0.
    pub pass: u32,
    /// The number to show while recording notes in Take Folder mode.
    pub midi_take: Option<usize>,
    /// Whether it becomes a region of its own, whatever lies underneath. Only for audio.
    pub new_region: bool,
    /// The pass before this one, which will be a take of its own. Only for audio.
    pub previous: Option<PreviousPass>,
    /// All passes until now, this one last, each from its start to its end. After a dropout, a pass
    /// is two of them. Only for audio.
    pub passes: Vec<(Ticks, Ticks)>,
    /// How far those through a punch range go that nobody has stopped, or its left edge if there
    /// is none. For [`Editor::take_numbers`](moss_project_model::Editor::take_numbers), like the
    /// passes.
    pub complete_until: Option<Ticks>,
}

/// Fields as in [`RecordingPreview`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviousPass {
    pub start: Ticks,
    pub end: Ticks,
    pub first_frame: u64,
    pub frames: u64,
}

/// A recording that a crash has cut off.
#[derive(Clone, Debug, PartialEq)]
pub struct InterruptedRecording {
    /// Names it for [`Session::recover_recording`].
    pub path: PathBuf,
    pub when: SystemTime,
    pub seconds: f64,
    /// The name that the track had.
    pub track: String,
}

impl Session {
    /// Playback keeps its original plan until recording ends. A piano roll
    /// edit now would disagree with what the musician is playing along to.
    pub fn check_note_edit(&self) -> Result<(), &'static str> {
        if self.transport().recording {
            Err("Stop recording before editing notes or moving the playhead.")
        } else {
            Ok(())
        }
    }

    /// A synthetic input never requires microphone permission.
    pub fn has_offline_input(&self) -> bool {
        self.recording.input_is_fed || self.core.is_offline
    }

    /// Selects the live instrument unless one is explicitly armed.
    pub fn select_track(&mut self, track: Option<TrackId>) {
        if self.core.mix.selected != track {
            self.strip_selection.clear();
            self.core.mix.selected = track;
            self.core.changed.tracks = true;
            self.recording.track_changed(&mut self.core);
        }
    }

    pub fn selected_track(&self) -> Option<TrackId> {
        self.core.mix.selected
    }

    /// Arm or disarm this track and linked strips. Changes during a recording
    /// apply to the next one. The clicked track wins ties for an audio input.
    pub fn arm_track(&mut self, track: TrackId, on: bool) {
        if self.project().stack_kind(track).is_some() {
            let ids = self.selected_strips(track);
            let _ = self.arm_for_recording(&ids, track, on, false);
            return;
        }
        self.arm_linked(track, on, &[]);
    }

    pub(crate) fn recording_selection(
        &self,
        ids: &[TrackId],
        lead: TrackId,
        linked: bool,
    ) -> Result<(Vec<TrackId>, BTreeSet<TrackId>, TrackId), SessionError> {
        let mut members = ids.to_vec();
        if linked && self.project().stack_kind(lead).is_some() {
            members.extend(
                self.project()
                    .linked_tracks(lead, Field::GROUP_RECORD_ENABLE),
            );
        }
        let ids: BTreeSet<_> = self
            .project()
            .with_subtracks(&members)
            .into_iter()
            .filter(|&id| self.can_arm(id))
            .collect();
        let Some(lead) = ids.get(&lead).or_else(|| ids.first()).copied() else {
            let editor = &self.core.editor;
            editor.check_not_frozen(self.project().with_subtracks(&members))?;
            return Err(SessionError::say(
                "Choose an audio track or an instrument of your own to record.",
            ));
        };
        Ok((members, ids, lead))
    }

    /// Resolve the same lead and group as arm_for_recording before changing any arms.
    pub fn recording_inputs(
        &self,
        ids: &[TrackId],
        lead: TrackId,
        linked: bool,
    ) -> Result<Vec<TrackId>, SessionError> {
        let (priority, mut selected, lead) = self.recording_selection(ids, lead, linked)?;
        if linked {
            selected.extend(
                self.project()
                    .linked_tracks(lead, Field::GROUP_RECORD_ENABLE),
            );
        }
        let mut taken = BTreeSet::new();
        Ok(Self::arm_order(lead, &priority, selected)
            .rev()
            .filter(|&id| self.core.track_kind(id) == Some(TrackKind::Audio) && self.can_arm(id))
            .filter(|&id| {
                let input = self.track_input(id);
                taken.insert((input.first, input.stereo))
            })
            .collect())
    }

    fn arm_order(
        track: TrackId,
        priority: &[TrackId],
        mut tracks: BTreeSet<TrackId>,
    ) -> impl DoubleEndedIterator<Item = TrackId> {
        // Arming displaces the previous user of an input. Apply named
        // strips last, in reverse order, and finally the clicked strip.
        tracks.remove(&track);
        let named: Vec<_> = priority
            .iter()
            .copied()
            .filter(|id| tracks.remove(id))
            .collect();
        tracks
            .into_iter()
            .chain(named.into_iter().rev())
            .chain([track])
    }

    pub(crate) fn arm_linked(&mut self, track: TrackId, on: bool, priority: &[TrackId]) {
        if on {
            self.say_if_frozen(track);
        }
        let mut tracks = self.linked(track, Field::GROUP_RECORD_ENABLE);
        // A group must not send the keyboard to a track without an instrument.
        // Whoever has selected such a track means it.
        tracks.retain(|&other| {
            !on || self.core.track_kind(other) != Some(TrackKind::Instrument)
                || self.project().instrument(other).is_some()
                || self.strip_selection.contains(&other)
        });
        let mut changed = false;
        for other in Self::arm_order(track, priority, tracks) {
            changed |= self.arm_one(other, on);
        }
        if changed {
            self.core.changed.tracks = true;
            self.recording.track_changed(&mut self.core);
        }
    }

    /// Option-click bypasses both groups and the temporary strip selection.
    pub fn arm_track_exclusively(&mut self, track: TrackId, on: bool) {
        if self.project().stack_kind(track).is_some() {
            let _ = self.arm_for_recording(&[track], track, on, true);
            return;
        }
        if !self.can_arm(track) {
            self.say_if_frozen(track);
            return;
        }
        self.core.mix.armed_instruments.clear();
        self.core.mix.armed.clear();
        self.arm_one(track, on);
        self.core.changed.tracks = true;
        self.recording.track_changed(&mut self.core);
    }

    fn say_if_frozen(&mut self, track: TrackId) {
        if let Err(error) = self.core.editor.check_not_frozen([track]) {
            self.core.notice(error);
        }
    }

    pub(crate) fn can_arm(&self, track: TrackId) -> bool {
        self.core
            .track_kind(track)
            .is_some_and(TrackKind::has_clips)
            && !self.core.editor.is_frozen(track)
            && self
                .project()
                .instrument(track)
                .is_none_or(|s| self.core.editor.slot_locked_by(s.id).is_none())
    }

    pub(crate) fn arm_one(&mut self, track: TrackId, on: bool) -> bool {
        if (on && !self.can_arm(track)) || self.track_state(track).armed == on {
            return false;
        }
        self.recording.listen_again();
        match self.core.track_kind(track) {
            Some(TrackKind::Instrument) => {
                if on {
                    self.core.mix.armed_instruments.insert(track);
                } else {
                    self.core.mix.armed_instruments.remove(&track);
                }
            }
            Some(TrackKind::Audio) if on => {
                self.recording.remind_of_lost(&mut self.core);
                self.arm_alone(track);
            }
            Some(TrackKind::Audio) => {
                self.core.mix.armed.remove(&track);
            }
            _ => return false,
        }
        true
    }

    /// All keyboard destinations, in track ID order. While recording they
    /// stay on the takes that were started at punch-in.
    pub fn live_tracks(&self) -> &[TrackId] {
        &self.recording.live_tracks
    }

    /// The first keyboard destination, for callers that show just one.
    pub fn live_track(&self) -> Option<TrackId> {
        self.live_tracks().first().copied()
    }

    pub fn disarm_tracks(&mut self) {
        let mix = &mut self.core.mix;
        if !mix.armed_instruments.is_empty() || !mix.armed.is_empty() {
            mix.armed_instruments.clear();
            mix.armed.clear();
            self.core.changed.tracks = true;
            self.recording.track_changed(&mut self.core);
        }
    }

    /// Two recordings of the same input are of no use to anybody.
    fn arm_alone(&mut self, track: TrackId) {
        let input = self.core.input_of(track);
        let mut armed = std::mem::take(&mut self.core.mix.armed);
        armed.retain(|other| self.core.input_of(*other) != input);
        armed.insert(track);
        self.core.mix.armed = armed;
    }

    /// What an audio track records from: its own choice, or that of
    /// [`Preferences::default_input`](crate::Preferences::default_input).
    pub fn track_input(&self, track: TrackId) -> InputChannels {
        self.core.input_of(track)
    }

    /// Finds the name of the input device and how many channels it has, without opening
    /// it. macOS can take 200 ms to list all devices, so this is for the background.
    pub fn find_input_device(&self) -> impl FnOnce() -> Option<(String, u16)> + Send + use<> {
        self.recording.find_input_device(&self.core)
    }

    /// How many channels the input device has, and 0 if there is none. Does not open it.
    pub fn input_channels(&self) -> u16 {
        self.find_input_device()().map_or(0, |(_, channels)| channels)
    }

    /// Is kept with the project, and only on this computer: the others have other
    /// devices. If it cannot be written, it holds until the project is closed.
    pub fn set_track_input(
        &mut self,
        track: TrackId,
        input: InputChannels,
    ) -> Result<(), SessionError> {
        if self.core.track_kind(track) != Some(TrackKind::Audio) {
            return Err(SessionError::say("Only audio tracks have an input."));
        }
        if self.core.mix.recorded.contains(&track) {
            return Err(SessionError::say(
                "Stop recording first, and then choose another input.",
            ));
        }
        if self.core.input_of(track) != input {
            self.recording.levels.get_mut().remove(&track);
        }
        self.core.mix.inputs.insert(track, input);
        if self.core.mix.armed.contains(&track) {
            self.arm_alone(track);
        }
        self.core.changed.tracks = true;
        self.recording.track_changed(&mut self.core);
        self.core.remember_inputs()
    }

    /// Keys held on local keyboards, lowest first, regardless of track or sustain.
    pub fn held_keys(&self) -> impl Iterator<Item = u8> + use<> {
        let held = self.recording.held();
        (0..128).filter(move |key| held & (1 << key) != 0)
    }

    /// The MIDI keyboards of this computer. They stay when the project closes.
    pub fn keyboards(&self) -> &crate::Keyboards {
        &self.core.keyboards
    }

    /// Moves what MIDI keyboards play by semitones, for keys that go down from now on.
    /// Changes [`Preferences::keyboard_transpose`](crate::Preferences::keyboard_transpose),
    /// and is no step in the history.
    pub fn set_keyboard_transpose(&mut self, semitones: i8) {
        self.core.preferences.keyboard_transpose = semitones;
        self.core.preferences.check_ranges();
        let semitones = self.core.preferences.keyboard_transpose;
        self.core.keyboards.set_transpose(semitones);
        self.core.changed.devices = true;
    }

    /// Plays the live instruments from the keyboard of the computer, or from keys on the
    /// screen. These are the notes that sound, whatever the keyboard transpose is. Every
    /// key that goes down must come up, also when the window loses the focus.
    pub fn play_live(&mut self, event: LiveEvent) {
        self.recording.play_live(&mut self.core, event);
    }

    /// Notes that are clicked in an editor sound on `track`, whatever is armed or
    /// selected, until this is called with `None`. Returns `false` while notes are
    /// recorded: do not play any then, because they would get into the recording. Also for
    /// a frozen track, which does not hear them.
    pub fn audition(&mut self, track: Option<TrackId>) -> bool {
        self.recording.audition(&mut self.core, track)
    }

    /// What the next recording does where regions of audio are already, on all of its
    /// tracks. See [`Preferences::overlapping_audio`](crate::Preferences::overlapping_audio).
    pub fn set_overlapping_audio(&mut self, overlapping: OverlappingAudio) {
        self.core.preferences.overlapping_audio = overlapping;
        self.core.changed.transport = true;
    }

    /// The same for notes, see [`Preferences::overlapping_midi`](crate::Preferences::overlapping_midi).
    pub fn set_overlapping_midi(&mut self, overlapping: OverlappingMidi) {
        self.core.preferences.overlapping_midi = overlapping;
        self.core.changed.transport = true;
    }

    /// The regions that are being recorded, until the real ones are in the project.
    /// With Autopunch they appear when playback reaches the range.
    pub fn recording(&self) -> &[RecordingPreview] {
        self.recording.previews()
    }

    /// Closing can still commit a take after Stop or Recover.
    pub fn has_pending_recording(&self) -> bool {
        self.core.transport.recording
            || self.recording.is_finishing()
            || self.recording.is_recovering()
    }

    /// Undo hid the previews, but the files have not reached the edit history yet.
    pub fn can_redo_recording(&self) -> bool {
        self.recording.is_undone
    }

    /// Recordings that a crash has interrupted. Offer them after opening.
    pub fn interrupted_recordings(&self) -> &[InterruptedRecording] {
        self.recording.interrupted()
    }

    /// Puts one of them into the project, where it was recorded.
    pub fn recover_recording(&mut self, path: &Path) -> Result<(), SessionError> {
        self.recording.recover(&mut self.core, path)
    }

    /// Does not offer one of them again. Its file stays in the project's folder
    /// `unfinished/discarded`.
    pub fn discard_recording(&mut self, path: &Path) -> Result<(), SessionError> {
        self.recording.discard(&mut self.core, path)
    }

    /// Opens the input to show its levels in the settings. Recording opens it by itself.
    /// The first time, macOS asks for the permission to use the microphone.
    pub fn test_input(&mut self, on: bool) -> Result<(), SessionError> {
        self.recording.test_input(&mut self.core, on)
    }

    /// The highest level of each channel of the input since the last call. Empty
    /// while the input is closed.
    pub fn input_levels(&self) -> Vec<f32> {
        self.recording.input_levels()
    }

    /// What has come from the input, while it is tested. A device that sends nothing looks like a
    /// silent one in the levels.
    pub fn tested_input(&self) -> Option<TestedInput> {
        self.recording.tested_input()
    }

    /// The highest level that an armed track got from its input since the last call, left
    /// and right. `None` if it is not armed.
    pub fn take_input_level(&self, track: TrackId) -> Option<[f32; 2]> {
        self.recording.take_input_level(&self.core, track)
    }

    /// For tests. Also with a sound card, no microphone is opened after this.
    #[doc(hidden)]
    pub fn use_offline_input(&mut self, channels: u16) -> OfflineInput {
        self.recording.use_offline_input(&mut self.core, channels)
    }
}

#[test]
fn an_empty_group_member_is_not_armed_along() {
    let mut s = crate::support::Rig::new("Anna");
    let (keys, _) = s.add_instrument("Keys");
    let mic = s
        .edit(|e| e.add_track(TrackKind::Audio, "Mic", None))
        .unwrap();
    let empty = s
        .edit(|e| e.add_track(TrackKind::Instrument, "Empty", None))
        .unwrap();
    let group = s.edit(|e| e.add_group("Pair", 1, &[mic, empty])).unwrap();
    s.edit(|e| e.set_group_setting(group, moss_project_model::Field::GROUP_RECORD_ENABLE, true))
        .unwrap();
    s.arm_track(keys, true);
    s.arm_track(mic, true);
    assert!(s.track_state(mic).armed);
    assert!(s.track_state(keys).armed);
    assert!(!s.track_state(empty).armed);
}
