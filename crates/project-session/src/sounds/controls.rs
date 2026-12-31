//! What the window can ask about sounds.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use moss_media_files::Peaks;
use moss_project_model::{ClipId, Device, FileHash, Project, Slot, SlotId, Ticks, TrackId};

use super::Analysis;
use crate::playback_plan::{self, Material, RegionSound, Shape};
use crate::{Job, Session, SessionError};

/// A plugin slot, as a channel strip shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlotState {
    pub status: SlotStatus,
    pub window_is_open: bool,
    pub has_side_chain: bool,
    /// Whether it has an input and an output for notes. An effect with an input hears
    /// those of its track.
    pub takes_notes: bool,
    pub sends_notes: bool,
    /// In samples. Up to date after each tick, and 0 while it does not run. One that is bypassed
    /// keeps it, although the song does not wait for it then.
    pub latency: u32,
}

impl SlotState {
    pub fn latency_ms(&self) -> f64 {
        f64::from(self.latency) * 1000.0 / crate::SAMPLE_RATE
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum SlotStatus {
    #[default]
    Loading,
    Ready,
    /// It works, but has not kept up with playing during the last seconds.
    Late,
    /// Its track is frozen and plays a file. It starts again when that ends.
    Frozen,
    /// It did not start, has crashed or does not respond. An instrument is silent
    /// then, an effect lets the sound pass, until [`Session::restart_plugin`]. A
    /// sentence for the user that says why.
    Crashed(String),
    /// Mine, but not found on this computer so far. Moss is still looking.
    Searching,
    /// Mine, but not installed on this Mac.
    NotInstalled,
    NeedsUpdate,
    /// Another person's plugin, so that its sound comes as a file. The name.
    SomebodyElses(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum FileState {
    /// In memory.
    Ready,
    /// On this computer, but not in memory, because nothing in the song needs it.
    OnDisk,
    /// On the way from the disk, with the share that is done.
    Loading(f32),
    /// On the way from the others.
    Downloading(f32),
    /// Neither on this computer nor, so far, on the server.
    #[default]
    Missing,
    /// It is broken, so it needs a good copy.
    Damaged,
    /// Moss reads no audio files on this system yet, and this is the sentence that says so. The
    /// file may be fine, so nobody should replace it.
    Unsupported(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BounceRange {
    /// From the first bar to the end of the last region, and the tail.
    Song,
    Cycle,
    Ticks(Ticks, Ticks),
}

/// The ranges of a bounce that have a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamedRange {
    Song,
    /// Also while the cycle is off.
    Cycle,
    /// What is selected, from the first start to the last end.
    Regions,
}

/// Where they are now. One that is not there is `None`, and none of them is empty.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NamedRanges {
    song: Option<(Ticks, Ticks)>,
    cycle: Option<(Ticks, Ticks)>,
    regions: Option<(Ticks, Ticks)>,
}

impl NamedRanges {
    pub fn of(project: &Project, cycle: Option<(Ticks, Ticks)>, regions: &[ClipId]) -> Self {
        Self {
            song: Some((0, project.end())).filter(|(start, end)| start < end),
            cycle,
            regions: range_of_regions(project, regions),
        }
    }

    pub fn get(&self, name: NamedRange) -> Option<(Ticks, Ticks)> {
        match name {
            NamedRange::Song => self.song,
            NamedRange::Cycle => self.cycle,
            NamedRange::Regions => self.regions,
        }
    }
}

/// From the first start to the last end of these regions, with their loops.
pub fn range_of_regions(project: &Project, regions: &[ClipId]) -> Option<(Ticks, Ticks)> {
    let regions = regions.iter().filter_map(|&id| project.clip(id));
    regions
        .map(|clip| (clip.start, clip.repeats_until))
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

pub(crate) struct Import {
    pub rest: Vec<PathBuf>,
    pub sample: Option<super::SampleTarget>,
    pub path: PathBuf,
    /// `None` makes a new audio track.
    pub track: Option<TrackId>,
    pub at: Ticks,
}

impl Session {
    /// The local catalog, including installed devices known to the open project.
    pub fn installed_plugins(&self) -> Vec<Device> {
        let mut list = self.core.plugins.installed();
        list.retain(|d| !d.needs_update());
        for track in self.project().strips_in_order() {
            for slot in self.project().slots(track.id) {
                if !slot.device.needs_update()
                    && slot.device.plugin_key().is_some()
                    && !list
                        .iter()
                        .any(|known| known.plugin_key() == slot.device.plugin_key())
                    && self.core.plugins.is_installed(&slot.device)
                {
                    list.push(slot.device.clone());
                }
            }
        }
        list.sort_by_cached_key(|device| (device.name().to_owned(), device.plugin_key()));
        list
    }

    // ---- plugins ----------------------------------------------------------

    /// Puts a plugin of mine into a track. `index` counts effects only, and `None`
    /// is behind the last one. An instrument takes the place of the old one.
    pub fn insert_plugin(
        &mut self,
        track: TrackId,
        plugin: impl Into<Device>,
        index: Option<usize>,
    ) -> Result<SlotId, SessionError> {
        let device = plugin.into();
        if device.is_instrument()
            && let Some(slot) = self.project().instrument(track)
        {
            return self.replace_plugin(slot.id, device);
        }
        Ok((self.core.editor).add_slot(track, device, index, None)?)
    }

    /// The new plugin has a slot of its own at the same place.
    pub fn replace_plugin(
        &mut self,
        slot: SlotId,
        plugin: impl Into<Device>,
    ) -> Result<SlotId, SessionError> {
        let shared = self.instrument(slot).is_some();
        let new = (self.core.editor).replace_slot(slot, plugin.into(), None)?;
        if shared {
            self.core.notice(
                "Only you can edit this track’s notes now. Others hear your rendered instrument.",
            );
        }
        Ok(new)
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
        if self.midi_effect(slot).is_some() {
            return SlotState {
                status: SlotStatus::Ready,
                ..Default::default()
            };
        }
        self.sounds.slot_state(&self.core, slot)
    }

    /// How each device that runs has kept up since it was started. Moss's own devices have no
    /// process that could be late, so theirs stays zero.
    pub fn plugin_timings(&self) -> impl Iterator<Item = moss_plugin_host::Timing> {
        self.sounds.plugin_timings()
    }

    /// Playback deadlines missed since opening the session, and the track still in
    /// the project with the most misses across its plug-ins.
    pub fn plugin_dropouts(&self) -> (u64, Option<TrackId>) {
        self.sounds.plugin_dropouts(self.project())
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

    /// The waveforms of all files that are in memory now, also for other alternatives.
    pub fn all_peaks(&self) -> impl Iterator<Item = (FileHash, Arc<Peaks>)> {
        self.sounds.all_peaks()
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

    /// Request detection if necessary. Poll after Changed.files. When copies
    /// differ, prefer the first Flex Pitch region. Use pitches_for to disambiguate.
    pub fn pitches(&mut self, file: FileHash) -> Option<super::Pitches> {
        self.sounds.files.request_pitch(file);
        let p = self.project();
        let source = p
            .clips()
            .filter(|c| p.recording(c.source).is_some_and(|r| r.file == file))
            .min_by_key(|c| {
                (
                    p.track(c.track)
                        .is_none_or(|t| t.flex != Some(moss_project_model::FlexMode::Pitch)),
                    c.start,
                    c.id,
                )
            })
            .map(|c| c.source);
        self.sounds.files.pitches(p, file, source)
    }

    /// Resolve analysis against the current edit, including any changes made
    /// earlier in the same group. A retry may need pitch detection even if
    /// enabling Flex Pitch was itself part of the rolled-back edit.
    pub fn edit_with_analysis<R>(
        &mut self,
        gesture: impl FnOnce(
            &mut moss_project_model::Editor,
            &dyn Fn(FileHash) -> Result<Arc<Analysis>, FileState>,
            &dyn Fn(
                &moss_project_model::Project,
                moss_project_model::SourceId,
            ) -> Option<super::Pitches>,
            &dyn Fn(FileHash) -> Option<u64>,
        ) -> R,
    ) -> R {
        let sounds = &self.sounds;
        gesture(
            &mut self.core.editor,
            &|file| {
                sounds
                    .analysis(file)
                    .ok_or_else(|| sounds.with_progress(&self.sharing, file))
            },
            &|p, source| {
                sounds
                    .files
                    .pitches(p, p.recording(source)?.file, Some(source))
            },
            &|file| sounds.read_frames(file),
        )
    }

    pub fn pitches_for(&self, source: moss_project_model::SourceId) -> Option<super::Pitches> {
        let p = self.project();
        self.sounds
            .files
            .pitches(p, p.recording(source)?.file, Some(source))
    }

    pub fn file_state(&self, file: FileHash) -> FileState {
        self.sounds.with_progress(&self.sharing, file)
    }

    /// How a region is heard here, for a mark on it. It reads all notes of the
    /// region: ask after a change, not in every frame.
    pub fn region_sound(&self, clip: ClipId) -> Option<RegionSound> {
        let clip = self.project().clip(clip)?;
        let behind = self.planner.behind(clip);
        Some(playback_plan::region_sound(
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

    /// The effects of a strip that are missing in what is heard here, each with a
    /// sentence that says why and whether its sound will come.
    pub fn unheard_effects(&self, track: TrackId) -> Vec<(SlotId, String)> {
        let project = self.project();
        let clips = project.clips_on(track).filter(|clip| !clip.muted);
        let in_files: BTreeSet<_> = clips
            .flat_map(|clip| self.missing_effects(clip.id))
            .collect();
        let has_regions = project.track(track).is_some_and(|it| it.kind.has_clips());
        let is_unheard = |slot: &&Slot| match has_regions {
            true => in_files.contains(&slot.id),
            false => {
                !slot.bypassed
                    && matches!(
                        self.slot_state(slot.id).status,
                        SlotStatus::Crashed(_)
                            | SlotStatus::NeedsUpdate
                            | SlotStatus::Searching
                            | SlotStatus::NotInstalled
                            | SlotStatus::SomebodyElses(_)
                    )
            }
        };
        let slots = project.slots(track).iter().filter(is_unheard);
        slots
            .map(|slot| (slot.id, self.sounds.why_not_heard(&self.core, slot)))
            .collect()
    }

    /// Why the plug-in in this slot is not heard here, if it is not.
    pub fn why_not_heard(&self, slot: SlotId) -> Option<String> {
        let slot = self.project().slot(slot)?;
        Some(self.sounds.why_not_heard(&self.core, slot))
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
            rest: vec![],
            sample: None,
            path: path.to_owned(),
            track,
            at: at.max(0),
        };
        self.sounds.import(&mut self.core, import)
    }

    /// Everything that takes time now: loading, importing, rendering, bouncing,
    /// sending, receiving.
    pub fn jobs(&self) -> Vec<Job> {
        let mut jobs = self.sounds.jobs(self.project());
        jobs.extend(self.sharing.jobs());
        jobs
    }
}
