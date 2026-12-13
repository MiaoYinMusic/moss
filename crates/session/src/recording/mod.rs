//! Part B: what a person plays or sings becomes part of the project.
//!
//! * `api.rs`: what the window calls. The signatures are settled.
//! * `keyboards.rs`: MIDI input, for as long as Moss runs.
//! * The rest is up to this part: one file each for notes, audio takes and what a
//!   crash has left.

// Until part B is there. Remove it then.
#![allow(dead_code)]

mod api;
mod keyboards;

use std::path::Path;

use moss_engine::OfflineInput;
use moss_model::{Ticks, TrackId};

pub use api::{InterruptedRecording, LiveEvent, RecordingPreview};
pub use keyboards::Keyboards;

use crate::plan::Overlay;
use crate::state::Core;
use crate::{Preferences, SessionError};

#[derive(Default)]
pub(crate) struct Recording {}

impl Recording {
    /// Once, when the project is there: connects the MIDI keyboards to the engine,
    /// and looks for interrupted recordings.
    pub fn open(&mut self, _core: &mut Core) {}

    /// Takes what was played since the last tick, updates the preview, and puts
    /// recordings into the project whose files are complete.
    pub fn tick(&mut self, _core: &mut Core) {}

    /// Another track is selected, armed or gone: `core.mix` says which. Releases
    /// the keys that are held, and tells the engine the live track.
    pub fn track_changed(&mut self, _core: &mut Core) {}

    /// From the keyboard of the computer or one on the screen.
    pub fn play_live(&mut self, _core: &mut Core, _event: LiveEvent) {}

    /// Records from `from` on, with a count-in if nothing plays yet. Sets
    /// `core.transport` and tells the engine.
    pub fn start(&mut self, _core: &mut Core, _from: Ticks) -> Result<(), SessionError> {
        Ok(())
    }

    /// Ends the recording, but not the playing. Notes are in the project when this
    /// returns; audio follows in one of the next ticks.
    pub fn stop(&mut self, _core: &mut Core) {}

    /// Ends the recording and throws it away, also one whose file is being
    /// completed.
    pub fn cancel(&mut self, _core: &mut Core) {}

    /// Audio that was stopped is not in the project yet.
    pub fn is_finishing(&self) -> bool {
        false
    }

    /// What the plan must add to the project while recording with the cycle on.
    /// `None` unless it is different from the last time.
    pub fn take_overlay(&mut self) -> Option<Option<Overlay>> {
        None
    }

    pub fn preview(&self) -> Option<&RecordingPreview> {
        None
    }

    /// The input device, its channel or the delay are different.
    pub fn preferences_changed(
        &mut self,
        _core: &mut Core,
        _old: &Preferences,
    ) -> Result<(), SessionError> {
        Ok(())
    }

    /// Opens the input for its level only, or closes it unless it is needed.
    pub fn test_input(&mut self, _core: &mut Core, _on: bool) -> Result<(), SessionError> {
        Ok(())
    }

    /// 0 while no input is open.
    pub fn input_level(&self) -> [f32; 2] {
        [0.0; 2]
    }

    pub fn interrupted(&self) -> &[InterruptedRecording] {
        &[]
    }

    /// Puts an interrupted recording into the project where it was recorded, on
    /// its track or on a new one.
    pub fn recover(&mut self, _core: &mut Core, _path: &Path) -> Result<(), SessionError> {
        Ok(())
    }

    pub fn discard(&mut self, _core: &mut Core, _path: &Path) -> Result<(), SessionError> {
        Ok(())
    }

    /// For tests: from now on, recordings use an input that the test feeds.
    pub fn use_offline_input(&mut self, core: &mut Core, stereo: bool) -> OfflineInput {
        let rate = crate::SAMPLE_RATE;
        let (_input, feed) = (core.engine).open_offline_input(rate, stereo, Default::default());
        feed
    }

    /// The track that records now, so that the others can see it.
    pub fn track(&self) -> Option<TrackId> {
        self.preview().map(|preview| preview.track)
    }

    /// The project closes. Ends a recording and waits for its file, a second at
    /// most, so that it is in the project.
    pub fn close(&mut self, _core: &mut Core) {}
}
