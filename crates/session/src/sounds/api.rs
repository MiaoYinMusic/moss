//! What the window can ask about sounds.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use moss_media::{Format, Peaks};
use moss_model::{ClipId, Device, FileHash, Plugin, SlotId, Ticks, TrackId};

use super::Analysis;
use crate::plan::{self, Material, RegionSound, Shape};
use crate::{Job, Session, SessionError};

/// A plugin slot, as a channel strip shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlotState {
    pub status: SlotStatus,
    pub window_is_open: bool,
    /// In samples.
    pub latency: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum SlotStatus {
    #[default]
    Loading,
    Ready,
    /// It works, but has not kept up with playing during the last seconds.
    Late,
    /// It did not start, has crashed or does not respond. An instrument is silent
    /// then, an effect lets the sound pass, until [`Session::restart_plugin`]. A
    /// sentence for the user that says why.
    Crashed(String),
    /// Mine, but not installed on this Mac.
    NotInstalled,
    /// Another person's plugin, so that its sound comes as a file. The name.
    SomebodyElses(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum FileState {
    /// In memory.
    Ready,
    /// On the way from the disk, with the share that is done.
    Loading(f32),
    /// On the way from the others.
    Downloading(f32),
    /// Neither on this computer nor, so far, on the server.
    #[default]
    Missing,
    /// Moss cannot read it.
    Damaged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BounceRange {
    /// From the first bar to the end of the last region, and the tail.
    Song,
    Cycle,
    Ticks(Ticks, Ticks),
}

pub(crate) struct Import {
    pub path: PathBuf,
    /// `None` makes a new audio track.
    pub track: Option<TrackId>,
    pub at: Ticks,
}

pub(crate) struct Bounce {
    pub path: PathBuf,
    /// Not empty.
    pub range: (Ticks, Ticks),
    pub format: Format,
}

impl Session {
    // ---- plugins ----------------------------------------------------------

    /// Puts a plugin of mine into a track. `index` counts effects only, and `None`
    /// is behind the last one. An instrument takes the place of the old one.
    pub fn insert_plugin(
        &mut self,
        track: TrackId,
        plugin: Plugin,
        index: Option<usize>,
    ) -> Result<SlotId, SessionError> {
        let device = Device::Vst3(plugin);
        let old = (self.project().instrument(track)).filter(|_| device.is_instrument());
        let old = old.map(|slot| slot.id);
        let editor = &mut self.core.editor;
        Ok(match old {
            Some(old) => editor.replace_slot(old, device, None)?,
            None => editor.add_slot(track, device, index, None)?,
        })
    }

    /// The new plugin has a slot of its own at the same place.
    pub fn replace_plugin(&mut self, slot: SlotId, plugin: Plugin) -> Result<SlotId, SessionError> {
        Ok((self.core.editor).replace_slot(slot, Device::Vst3(plugin), None)?)
    }

    pub fn remove_plugin(&mut self, slot: SlotId) -> Result<(), SessionError> {
        Ok(self.core.editor.remove_slot(slot)?)
    }

    pub fn bypass_plugin(&mut self, slot: SlotId, bypassed: bool) -> Result<(), SessionError> {
        Ok(self.core.editor.bypass_slot(slot, bypassed)?)
    }

    /// `index` counts the effects of `track`, without the moved one.
    pub fn move_plugin(
        &mut self,
        slot: SlotId,
        track: TrackId,
        index: usize,
    ) -> Result<(), SessionError> {
        Ok(self.core.editor.move_slot(slot, track, index)?)
    }

    pub fn slot_state(&self, slot: SlotId) -> SlotState {
        self.sounds.slot_state(&self.core, slot)
    }

    /// Opens the window of a plugin, or brings it to the front.
    pub fn open_plugin_window(&mut self, slot: SlotId) -> Result<(), SessionError> {
        self.sounds.open_window(&mut self.core, slot)
    }

    pub fn close_plugin_window(&mut self, slot: SlotId) {
        self.sounds.close_window(slot);
    }

    /// After a crash: starts it again with the settings that it had.
    pub fn restart_plugin(&mut self, slot: SlotId) -> Result<(), SessionError> {
        self.sounds.restart(&mut self.core, slot)
    }

    // ---- files ------------------------------------------------------------

    /// The waveform of a file, once it is there. The same `Arc` each time.
    pub fn peaks(&self, file: FileHash) -> Option<Arc<Peaks>> {
        self.sounds.peaks(file)
    }

    /// A file as it is, in interleaved stereo at [`SAMPLE_RATE`](crate::SAMPLE_RATE),
    /// for a waveform that shows single frames.
    pub fn frames(&self, file: FileHash) -> Option<Arc<[f32]>> {
        let samples = self.sounds.samples(file, &Shape::faster(1.0))?;
        Some(samples.data)
    }

    /// Where something is struck in a file. Shortly after the waveform.
    pub fn analysis(&self, file: FileHash) -> Option<Arc<Analysis>> {
        self.sounds.analysis(file)
    }

    pub fn file_state(&self, file: FileHash) -> FileState {
        match self.sounds.file_state(file) {
            FileState::Missing => (self.sharing.progress(file)).unwrap_or_default(),
            state => state,
        }
    }

    /// How a region is heard here, for a mark on it. It reads all notes of the
    /// region: ask after a change, not in every frame.
    pub fn region_sound(&self, clip: ClipId) -> Option<RegionSound> {
        let clip = self.project().clip(clip)?;
        let behind = self.planner.behind(clip);
        Some(plan::region_sound(
            self.project(),
            &self.sounds,
            clip,
            behind,
        ))
    }

    /// Effects of other people that are missing in what is heard of a region, until
    /// their computer has sent a file with them.
    pub fn missing_effects(&self, clip: ClipId) -> &[SlotId] {
        let clip = self.project().clip(clip);
        let behind = clip.and_then(|clip| self.planner.behind(clip));
        behind.map_or(&[], |behind| &behind.missing)
    }

    /// Makes a file of the regions of this track now. Happens by itself in shared
    /// projects.
    pub fn render_track(&mut self, track: TrackId) -> Result<(), SessionError> {
        self.sounds.render(&mut self.core, track)
    }

    /// Copies an audio file into the project, in the background, and then puts it
    /// on `track` at `at`; on a new audio track with `None`.
    pub fn import_audio(
        &mut self,
        path: &Path,
        track: Option<TrackId>,
        at: Ticks,
    ) -> Result<(), SessionError> {
        let import = Import {
            path: path.to_owned(),
            track,
            at: at.max(0),
        };
        self.sounds.import(&mut self.core, import)
    }

    /// Starts to write a mix to `path`. [`Session::jobs`] has the progress, and a
    /// notice says when it is done and whether it was too loud for 24 bits.
    pub fn bounce(
        &mut self,
        path: &Path,
        range: BounceRange,
        format: Format,
    ) -> Result<(), SessionError> {
        let range = match range {
            BounceRange::Song => (0, self.project().end()),
            BounceRange::Cycle => self.core.transport.cycle.ok_or_else(|| {
                SessionError::say("There is no cycle range. Drag one in the ruler first.")
            })?,
            BounceRange::Ticks(start, end) => (start, end),
        };
        if range.0 >= range.1 {
            return Err(SessionError::say(
                "There is nothing to bounce. Add a region, or choose a longer range.",
            ));
        }
        let bounce = Bounce {
            path: path.to_owned(),
            range,
            format,
        };
        self.sounds.bounce(&mut self.core, bounce)
    }

    pub fn cancel_bounce(&mut self) {
        self.sounds.cancel_bounce();
    }

    /// Everything that takes time now: loading, importing, rendering, bouncing,
    /// sending, receiving.
    pub fn jobs(&self) -> Vec<Job> {
        let mut jobs = self.sounds.jobs(self.project());
        jobs.extend(self.sharing.jobs());
        jobs
    }
}
