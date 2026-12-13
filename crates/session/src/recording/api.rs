//! What the window can ask about playing live and recording.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use moss_engine::OfflineInput;
use moss_media::Peaks;
use moss_model::{NewNote, Ticks, TrackId, TrackKind};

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

/// The region that grows while recording.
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
    /// Selects the track that is played live and on which the key R records.
    pub fn select_track(&mut self, track: Option<TrackId>) {
        if self.core.mix.selected != track {
            self.core.mix.selected = track;
            self.core.changed.tracks = true;
            self.recording.track_changed(&mut self.core);
        }
    }

    pub fn selected_track(&self) -> Option<TrackId> {
        self.core.mix.selected
    }

    /// Arms an audio track for recording. Only one at a time; `None` disarms it.
    pub fn arm_track(&mut self, track: Option<TrackId>) {
        let is_audio = |track: &TrackId| self.core.track_kind(*track) == Some(TrackKind::Audio);
        let track = track.filter(is_audio);
        if self.core.mix.armed != track {
            self.core.mix.armed = track;
            self.core.changed.tracks = true;
            self.recording.track_changed(&mut self.core);
        }
    }

    /// Plays the selected track from the keyboard of the computer. Every key that
    /// goes down must come up, also when the window loses the focus.
    pub fn play_live(&mut self, event: LiveEvent) {
        self.recording.play_live(&mut self.core, event);
    }

    /// The region that is being recorded. It is there from the count-in until the
    /// real one is in the project.
    pub fn recording(&self) -> Option<&RecordingPreview> {
        self.recording.preview()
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

    /// Shows the level of the input in the settings. Recording opens it by itself.
    /// The first time, macOS asks for the permission to use the microphone.
    pub fn test_input(&mut self, on: bool) -> Result<(), SessionError> {
        self.recording.test_input(&mut self.core, on)
    }

    /// The highest level of the input since the last call, left and right.
    pub fn input_level(&self) -> [f32; 2] {
        self.recording.input_level()
    }

    /// For tests of a session with [`Output::Offline`](crate::Output::Offline).
    #[doc(hidden)]
    pub fn use_offline_input(&mut self, stereo: bool) -> OfflineInput {
        self.recording.use_offline_input(&mut self.core, stereo)
    }
}
