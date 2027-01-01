//! From the project to what the engine plays.
//!
//! Computing a track takes longer than everything else here, so it is done only
//! when something about it has changed, and the result is shared between plans.
//! Faders, their curves and the ways between strips are cheap and come from the
//! project each time.

mod track_renders;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use moss_audio_engine::{
    Fade, NoteKind, Plan, PlanAutomation, PlanClip, PlanControl, PlanNote, PlanParameter,
    PlanPrints, PlanSend, PlanTake, PlanTrack, Tap,
};
use moss_project_model::{
    AudioSpan, Automated, Bars, Clip, ClipId, ControlKind, Dirty, FileHash, Fit, FlexMap, FlexMode,
    MAX_TIME, NewControl, NewMidiTake, Performance, Project, SlotId, SourceId, SourceKind, Ticks,
    TrackId, TrackKind, Version, VersionId, begins_behind, gain_of,
};

pub(crate) use track_renders::{Behind, PrintPlan};

use track_renders::Prints;

use crate::SAMPLE_RATE;
use crate::recording::control_of;
use crate::sounds::FileState;
use crate::state::{Mix, key_of};

/// What the sounds of a project are made of. [`Sounds`](crate::sounds::Sounds) has
/// it.
pub(crate) trait Material {
    /// What the instrument of a track plays for these regions of it.
    fn performance(&self, project: &Project, clips: &[&Clip]) -> Performance {
        project.performance_of(clips.iter().copied())
    }
    fn includes_track(&self, _: TrackId) -> bool {
        true
    }
    fn includes_clip(&self, _: ClipId) -> bool {
        true
    }
    fn audio_spans(&self, project: &Project, track: TrackId) -> Vec<AudioSpan> {
        project.audio_spans_of(track, |clip| self.includes_clip(clip.id))
    }
    /// What is played.
    fn range(&self) -> std::ops::Range<Ticks> {
        Ticks::MIN..Ticks::MAX
    }
    fn bypass_effects(&self) -> bool {
        false
    }

    /// The samples of a file in this shape, or in the nearest one that is there.
    /// `None` while the file is not there.
    fn samples(&self, file: FileHash, shape: &Shape) -> Option<Samples>;

    /// Whether the instrument of this track runs here and is ready to play.
    fn plays_live(&self, track: TrackId) -> bool;

    /// What a frozen track plays instead of everything in front of its fader, from the start
    /// of the song. Empty if it has to be silent.
    fn frozen(&self, _: TrackId) -> Option<Arc<[f32]>> {
        None
    }

    fn file_state(&self, file: FileHash) -> FileState;

    /// Whether the file is on this computer, though perhaps not in memory.
    fn is_here(&self, file: FileHash) -> bool;

    /// Where in the engine the effect of a slot is, if it runs.
    fn place_of(&self, slot: SlotId) -> Option<usize>;

    /// Whether an effect on this track hears its notes. Then the files of the instrument
    /// are no substitute for it: they bring no notes for an effect behind them, and up to
    /// Moss 0.2.8 an effect in them did not hear any either.
    fn has_note_effect(&self, _: TrackId) -> bool {
        false
    }

    /// Whether the user has its window open, or has changed it and it is not saved
    /// yet. Then only the plug-in itself sounds right.
    fn is_in_hand(&self, slot: SlotId) -> bool;
}

#[derive(Clone)]
pub(crate) struct Samples {
    pub map: Option<FlexMap>,
    /// Interleaved stereo at [`SAMPLE_RATE`].
    pub data: Arc<[f32]>,
    /// Where the first pair comes from, on the file clock before changing speed.
    pub start: usize,
    /// How much faster than the file it is. 1 if it could not be stretched, so
    /// that it runs at its own speed.
    pub speed: f64,
}

impl Samples {
    fn first_frame(&self, frame: f64) -> u64 {
        // Round both absolute positions on the output clock. Subtracting
        // before rounding can lose a frame at a fractional tempo.
        let output = |frame: f64| (frame / self.speed).round() as u64;
        let start = self.start as f64;
        let (frame, start) = match &self.map {
            Some(map) if map.changes_tempo() => (map.output_frame(frame), map.output_frame(start)),
            _ => (frame, start),
        };
        output(frame)
            .saturating_sub(output(start))
            .min((self.data.len() / 2) as u64)
    }
}

/// Clips with the slots whose sound is in their files already.
type Group = (Vec<SlotId>, Arc<[PlanClip]>);

/// What is made of a file before it plays.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shape {
    pub pitch: moss_project_model::RegionPitch,
    /// How much faster it runs, without a change of pitch.
    pub speed: f64,
    /// How its flex markers move what is in it. That comes before `speed`.
    pub flex: Option<(FlexMode, FlexMap)>,
    /// File frames, deliberately left out of the key. A split must use the
    /// same vocoder run on both sides of the cut.
    pub part: Part,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Part {
    pub start: usize,
    pub end: usize,
}

impl Part {
    pub const WHOLE: Self = Self {
        start: 0,
        end: usize::MAX,
    };

    pub fn include(&mut self, other: Self) {
        self.start = self.start.min(other.start);
        self.end = self.end.max(other.end);
    }

    pub fn covers(self, other: Self) -> bool {
        self.start <= other.start && self.end >= other.end
    }

    /// What is kept of a file with this many frames. Both clocks are at the project
    /// rate, including for imported files. In steps, so that not every pixel by
    /// which somebody trims a region needs a new one, and with a little more than
    /// is played, for what is rounded later.
    pub fn padded(self, frames: usize) -> Self {
        const STEP: usize = SAMPLE_RATE as usize / 4;
        const SPARE: usize = SAMPLE_RATE as usize / 100;
        let start = self.start.min(frames).saturating_sub(SPARE) / STEP * STEP;
        let end = (self.end.min(frames) + SPARE).next_multiple_of(STEP);
        Self {
            start,
            end: end.min(frames),
        }
    }

    /// What has to be looked at for that: where a hit rings on into this part, it
    /// must be found, too.
    pub fn surroundings(self, frames: usize) -> Self {
        let second = SAMPLE_RATE as usize;
        Self {
            start: self.start.saturating_sub(second),
            end: self.end.saturating_add(second).min(frames),
        }
    }
}

/// A part of the timeline needs this file.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Need {
    pub file: FileHash,
    pub shape: Shape,
    pub start: Ticks,
    pub end: Ticks,
}

impl Shape {
    pub fn faster(speed: f64) -> Self {
        Self {
            pitch: Default::default(),
            speed,
            flex: None,
            part: Part::WHOLE,
        }
    }

    /// A change of trim can reuse a render of the same key.
    pub fn key(&self, file: FileHash) -> ShapeKey {
        ShapeKey {
            pitch: self.pitch.clone(),
            file,
            flex: self.flex.clone(),
            speed: self.speed.to_bits(),
        }
    }
}

/// Keep all speeds of a map together for lookup during a tempo change.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ShapeKey {
    pub file: FileHash,
    pub pitch: moss_project_model::RegionPitch,
    pub flex: Option<(FlexMode, FlexMap)>,
    pub speed: u64,
}

/// Notes that are heard already, but are not in the project yet: those of the
/// earlier passes of a recording with the cycle on.
#[derive(Clone, Debug, Default)]
pub(crate) struct Overlay {
    pub notes: Arc<[PlanNote]>,
    pub controls: Arc<[PlanControl]>,
    /// Between these times nothing else of the track is heard, because a new take is
    /// recorded there.
    pub silences: Option<(Ticks, Ticks)>,
}

/// How a region is heard on this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionSound {
    /// As its notes and plugins say now.
    UpToDate,
    /// The user has chosen this version of it.
    Pinned,
    /// An older version plays until the new one is there, or one in another tempo.
    Older,
    /// The right file is on its way, and there is no older one on this computer.
    /// Nothing is heard until then.
    Loading,
    /// A file needed to play the region could not be read.
    Damaged,
    /// Nobody has made a file of it yet, and its instrument does not run here.
    NoSound,
    /// It is heard without an effect that does not run here, until its owner's
    /// computer has made a file with it.
    WithoutEffects,
}

#[derive(Default)]
pub(crate) struct Planner {
    bouncing: bool,
    /// The current local plan, with held gains and a tried preset.
    tracks: HashMap<TrackId, Planned>,
    /// The same tracks with the take that somebody listens to.
    instead: TakePlan,
    /// Until its files are ready, `instead` is not played.
    pub hearing_take: bool,
    song: Song,
}

#[derive(Default)]
pub(crate) struct TakePlan(HashMap<TrackId, Planned>);

/// What stays the same during a recording, whatever others do.
#[derive(Clone, Default)]
struct Song {
    tempo: moss_project_model::TempoMap,
    bars: Bars,
    tracks: Vec<(TrackId, TrackKind)>,
}

#[derive(Default)]
struct Planned {
    performance: Arc<[PlanTake]>,
    midi_fx: Option<Arc<moss_project_model::MidiScore>>,
    ends: Arc<[Ticks]>,
    notes: Arc<[PlanNote]>,
    controls: Arc<[PlanControl]>,
    parameters: Arc<[(SlotId, u32, moss_project_model::Curve)]>,
    clips: Vec<Group>,
    outputs: HashMap<u8, Arc<[PlanClip]>>,
    /// Regions whose effects do not all run here.
    behind: HashMap<ClipId, Behind>,
    needs: Vec<Need>,
    /// Tracks whose instruments have made some of the sound.
    borrowed: Vec<TrackId>,
    needs_versions: bool,
}

impl Planner {
    /// `project` is how it would be with the take, and `dirty` what is different in it.
    pub fn prepare_take(project: &Project, dirty: &Dirty, material: &impl Material) -> TakePlan {
        let tracks = dirty.tracks.iter().filter_map(|id| project.track(*id));
        let plans = tracks.filter(|track| track.kind.has_clips()).map(|track| {
            let mut planned = Planned::new(project, material, track.id, track.kind, false);
            // Listening must not download anything.
            planned.needs.retain(|need| material.is_here(need.file));
            (track.id, planned)
        });
        TakePlan(plans.collect())
    }

    pub fn set_take_plan(&mut self, plan: TakePlan) {
        self.instead = plan;
    }

    pub fn end_audition(&mut self) {
        self.hearing_take = false;
        self.instead.0.clear();
    }

    pub fn audition_needs(
        &self,
        track: TrackId,
        (start, end): (Ticks, Ticks),
        candidate: Option<&TakePlan>,
    ) -> Vec<Need> {
        let instead = &candidate.unwrap_or(&self.instead).0;
        let real = self
            .tracks
            .get(&track)
            .filter(|_| !instead.contains_key(&track));
        let needs = instead.values().chain(real).flat_map(|t| &t.needs);
        let needs = needs.filter(|need| need.start < end && need.end > start);
        needs.cloned().collect()
    }

    pub fn for_bounce() -> Self {
        Self {
            bouncing: true,
            ..Self::default()
        }
    }

    /// Computes these again in the next plan: what an edit has changed, tracks
    /// that use `files`, and `tracks` whose instrument has come or gone.
    pub fn forget(&mut self, dirty: &Dirty, files: &[FileHash], tracks: &[TrackId]) {
        if dirty.time {
            self.tracks.clear();
        }
        let is_dirty = |track: &TrackId| dirty.tracks.contains(track) || tracks.contains(track);
        self.tracks.retain(|id, planned| {
            !is_dirty(id)
                && !planned.borrowed.iter().any(is_dirty)
                // A version may have come.
                && !(dirty.other && planned.needs_versions)
                && !planned.needs.iter().any(|need| files.contains(&need.file))
        });
    }

    /// `is_held` keeps the notes, regions and the tempo of the last plan. Mute, solo,
    /// the faders, their automation and all ways between the strips work all the
    /// same.
    pub fn plan(
        &mut self,
        project: &Project,
        material: &impl Material,
        mix: &Mix,
        overlay: Option<&BTreeMap<TrackId, Overlay>>,
        is_held: bool,
    ) -> Plan {
        if !is_held {
            let tracks = project.strips_in_order();
            self.song = Song {
                tempo: project.tempo().clone(),
                bars: project.bars().clone(),
                tracks: (tracks
                    .iter()
                    .filter(|track| track.kind.has_clips() && material.includes_track(track.id)))
                .map(|track| (track.id, track.kind))
                .collect(),
            };
            self.tracks.retain(|id, _| project.track(*id).is_some());
        }
        let buses = project.strips_in_order().into_iter();
        let buses = buses.filter(|strip| {
            matches!(strip.kind, TrackKind::Bus | TrackKind::Output)
                && material.includes_track(strip.id)
        });

        let take = |id| {
            let overlay = overlay.and_then(|takes| takes.get(&id));
            let punch = mix.punch.filter(|_| {
                mix.recorded.contains(&id) || overlay.is_some_and(|it| it.silences.is_some())
            });
            (overlay, punch)
        };
        let instead = self.hearing_take.then_some(&self.instead.0);
        let tracks = self.song.tracks.clone();
        let tracks = tracks.into_iter().map(|(id, kind)| {
            let real: &Planned = (self.tracks.entry(id))
                .or_insert_with(|| Planned::new(project, material, id, kind, self.bouncing));
            let planned = instead.and_then(|tracks| tracks.get(&id)).unwrap_or(real);
            let (overlay, punch) = take(id);
            let (notes, controls) = match overlay {
                Some(overlay) => overlay.onto(planned, punch.is_some()),
                None => (planned.notes.clone(), planned.controls.clone()),
            };
            let midi_fx = planned.midi_score(project, id, mix, overlay, &notes, &controls);
            let cut = overlay.filter(|it| punch.is_none() && it.silences.is_some());
            let (clips, prints) = if punch.is_none() && mix.recorded.contains(&id) {
                (Arc::from([]), Vec::new())
            } else if let Some(overlay) = cut {
                let groups = planned.clips.iter();
                let groups = groups.map(|(slots, clips)| (slots.clone(), overlay.outside(clips)));
                joined(&groups.collect::<Vec<_>>(), material)
            } else {
                joined(&planned.clips, material)
            };
            PlanTrack {
                is_instrument: kind == TrackKind::Instrument,
                performance: planned.performance.clone(),
                midi_fx,
                notes,
                controls,
                clips,
                prints,
                punch,
                is_silenced: cut.is_some(),
                // Also during an audition: a plug-in keeps and saves the last value it gets.
                ..mix.strip(project, material, id, &real.parameters)
            }
        });
        let mut tracks: Vec<_> = tracks.collect();
        tracks.extend(buses.map(|bus| {
            let mut strip = mix.strip(project, material, bus.id, &[]);
            if let Some((from, pair)) = bus.input
                && material.includes_track(from)
            {
                if material.plays_live(from) {
                    strip.input = Some((key_of(from), pair));
                }
                let source = instead
                    .and_then(|tracks| tracks.get(&from))
                    .or_else(|| self.tracks.get(&from));
                if let Some(clips) = source.and_then(|t| t.outputs.get(&pair)) {
                    let (overlay, punch) = take(from);
                    strip.punch = punch;
                    strip.clips = match overlay {
                        Some(overlay) if punch.is_none() => overlay.outside(clips),
                        _ => clips.clone(),
                    };
                }
            }
            strip
        }));
        Plan {
            tracks,
            tempo: self.song.tempo.clone(),
            bars: self.song.bars.clone(),
            master_gain: gain_of(mix.master_db),
        }
    }

    /// How a region is heard behind its effects, as of the last plan. `None` if all
    /// of them run here, or it has none.
    pub fn behind(&self, clip: &Clip) -> Option<&Behind> {
        self.tracks.get(&clip.track)?.behind.get(&clip.id)
    }

    /// The files of the last plan, also those that are there already. What is
    /// heard next comes first.
    pub fn needs(&self, playhead: Ticks) -> Vec<Need> {
        let tracks = self.tracks.values().chain(self.instead.0.values());
        let mut needs: Vec<_> = tracks.flat_map(|t| &t.needs).collect();
        // What lies behind the playhead is heard after the rest.
        needs.sort_by_key(|need| match need.end > playhead {
            true => (0, (need.start - playhead).max(0), need.file),
            false => (1, playhead - need.end, need.file),
        });
        Need::together(needs.into_iter().cloned())
    }
}

/// The files with which a track plays live, also while it is frozen.
pub(crate) fn needs_of(project: &Project, material: &impl Material, track: TrackId) -> Vec<Need> {
    let kind = project.track(track).map(|track| track.kind);
    kind.map_or(Vec::new(), |kind| {
        Planned::live(project, material, track, kind, false).needs
    })
}

/// Regions show a waveform, also those that are muted, covered or frozen.
fn waveforms(
    project: &Project,
    material: &impl Material,
    track: TrackId,
) -> impl Iterator<Item = Need> {
    let clips = project.clips_on(track);
    let clips = clips.filter(|clip| material.includes_clip(clip.id));
    clips.flat_map(|clip| {
        let files = project.files_of(clip).into_iter();
        files.map(|file| Need {
            file,
            shape: Shape::faster(1.0),
            start: clip.start,
            end: clip.repeats_until,
        })
    })
}

pub(crate) fn sample_needs(project: &Project, track: TrackId) -> Vec<Need> {
    let Some(slot) = project.instrument(track) else {
        return vec![];
    };
    project
        .sounds(slot.id)
        .map(|sound| Need {
            file: sound.zone.file,
            shape: Shape::faster(1.),
            start: 0,
            end: moss_project_model::MAX_TIME,
        })
        .collect()
}

impl Need {
    /// Keep the first use in play order and include the other tracks and copies.
    pub(crate) fn together(needs: impl Iterator<Item = Need>) -> Vec<Need> {
        let mut known = HashMap::new();
        let mut merged: Vec<Need> = Vec::new();
        for need in needs {
            let index = *known
                .entry(need.shape.key(need.file))
                .or_insert(merged.len());
            if let Some(first) = merged.get_mut(index) {
                first.shape.part.include(need.shape.part);
            } else {
                merged.push(need);
            }
        }
        merged
    }
}

impl Mix {
    /// Everything about a strip that is not on the timeline.
    fn strip(
        &self,
        project: &Project,
        material: &impl Material,
        id: TrackId,
        region: &[(SlotId, u32, moss_project_model::Curve)],
    ) -> PlanTrack {
        let key = key_of(id);
        // Deleted by somebody during a recording.
        let Some(track) = project.track(id) else {
            return PlanTrack {
                key,
                muted: true,
                ..PlanTrack::default()
            };
        };
        let held = |of: Automated| self.held.get(&of).copied();
        let curve = |of: Automated| match self.held.contains_key(&of) {
            true => None,
            false => project.heard_curve(of).cloned(),
        };
        let (volume, pan, mute) = (
            Automated::Volume(id),
            Automated::Pan(id),
            Automated::Mute(id),
        );
        let mute_curve = curve(mute);
        // The curve counts instead of the switch.
        let is_muted = held(mute).map_or(track.muted && mute_curve.is_none(), |on| on >= 0.5);
        let sends = project.sends(id).iter().map(|send| {
            let level = Automated::Level(send.id);
            PlanSend {
                to: key_of(send.to),
                gain: gain_of(held(level).unwrap_or(send.level_db)),
                curve: curve(level),
                tap: match send.tap {
                    moss_project_model::Tap::PostPan => Tap::PostPan,
                    moss_project_model::Tap::PostFader => Tap::PostFader,
                    moss_project_model::Tap::PreFader => Tap::PreFader,
                },
                is_off: send.bypassed || !self.solo.lets_through(id, send.to),
            }
        });
        let knobs = project.automated(id).into_iter().filter_map(|of| {
            let (slot, parameter) = match of {
                Automated::Knob(slot, knob) => (slot, u32::from(knob)),
                Automated::Parameter(slot, id)
                    if track.kind != TrackKind::Instrument
                        && !self.held_parameters.contains(&(slot, id)) =>
                {
                    (slot, id)
                }
                _ => return None,
            };
            Some(PlanParameter {
                slot: material.place_of(slot)?,
                parameter,
                curve: curve(of)?,
            })
        });
        let mut parameters: Vec<_> = knobs.collect();
        parameters.extend(region.iter().filter_map(|(slot, parameter, curve)| {
            if self.held_parameters.contains(&(*slot, *parameter)) {
                return None;
            }
            Some(PlanParameter {
                slot: material.place_of(*slot)?,
                parameter: *parameter,
                curve: curve.clone(),
            })
        }));
        parameters.sort_by_key(|knob| (knob.slot, knob.parameter));
        let mut side_chains = [None; moss_audio_engine::MAX_SLOTS];
        for slot in project.slots(id) {
            if let Some(source) = slot.side_chain
                && let Some(place) = material.place_of(slot.id)
                && let Some(key) = side_chains.get_mut(place)
            {
                *key = Some(key_of(source));
            }
        }
        PlanTrack {
            key,
            is_one_shot: project
                .instrument(id)
                .is_some_and(crate::effects::is_one_shot),
            side_chains,
            remotes: project
                .remote_faders(id)
                .filter_map(|folder| {
                    let t = project.track(folder)?;
                    let volume = Automated::Volume(folder);
                    let mute = Automated::Mute(folder);
                    let mute_curve = curve(mute);
                    let deferred = track
                        .output
                        .into_iter()
                        .chain(project.sends(id).iter().map(|s| s.to))
                        .filter(|&to| project.volume_downstream(Some(to), folder))
                        .map(key_of)
                        .collect();
                    Some(moss_audio_engine::RemoteFader {
                        deferred,
                        gain: gain_of(held(volume).unwrap_or(t.volume_db)),
                        volume: curve(volume),
                        muted: held(mute).map_or(t.muted && mute_curve.is_none(), |v| v >= 0.5),
                        mute: mute_curve,
                    })
                })
                .collect(),
            gain: gain_of(held(volume).unwrap_or(track.volume_db)),
            pan: held(pan).unwrap_or(track.pan) as f32,
            muted: is_muted
                || self.solo.can_skip(id)
                || (self.punch.is_none()
                    && self.recorded.contains(&id)
                    && !self.listening.contains(&id)),
            output: track.output.map(key_of),
            output_is_off: (track.output.is_none() && id != TrackId::OUTPUT)
                || track
                    .output
                    .is_some_and(|to| !self.solo.lets_through(id, to)),
            sends: sends.collect(),
            automation: PlanAutomation {
                volume: curve(volume),
                pan: curve(pan),
                mute: mute_curve,
                parameters: parameters.into(),
            },
            ..PlanTrack::default()
        }
    }
}

impl Overlay {
    fn onto(&self, planned: &Planned, exact: bool) -> (Arc<[PlanNote]>, Arc<[PlanControl]>) {
        let left = planned.notes.iter().copied().filter_map(|mut note| {
            let Some((from, until)) = self.silences else {
                return Some(note);
            };
            // Even an early attack for the next bar would sound before the jump. Only the
            // ends of a punch are exact, as in the finished take.
            let inside = note.start >= from || !exact && begins_behind(note.start, note.end, from);
            if note.start < until && inside {
                return None;
            }
            if note.start < from {
                note.end = note.end.min(from);
            }
            Some(note)
        });
        let (planned, new) = (&planned.controls, &self.controls);
        let mut controls: Vec<_> = match self.silences {
            None => planned.iter().chain(&**new).copied().collect(),
            // What was held before is let go, and comes back behind it.
            Some((start, end)) => {
                let before = NewMidiTake {
                    end: MAX_TIME,
                    controls: planned.iter().filter_map(new_control).collect(),
                    ..NewMidiTake::default()
                };
                let take = NewMidiTake {
                    start,
                    end,
                    controls: new.iter().filter_map(new_control).collect(),
                    ..NewMidiTake::default()
                };
                let controls = take.over(&before).controls;
                controls.iter().filter_map(plan_control).collect()
            }
        };
        controls.sort_by_key(|control| control.tick);
        let notes = left.chain(self.notes.iter().copied());
        (PlanNote::sorted(notes), controls.into())
    }

    /// The files of regions, up to where they are silent. What a longer file plays behind
    /// that is not heard during the recording either.
    fn outside(&self, clips: &Arc<[PlanClip]>) -> Arc<[PlanClip]> {
        let Some((from, until)) = self.silences else {
            return clips.clone();
        };
        let clips = clips.iter().filter(|clip| {
            let is_inside = from <= clip.start && clip.start < until;
            !is_inside
        });
        let clips = clips.map(|clip| match clip.start < from && from < clip.end {
            true => PlanClip {
                end: from,
                fade_out: Fade::default(),
                ..clip.clone()
            },
            false => clip.clone(),
        });
        clips.collect()
    }
}

impl Planned {
    // Reuse the prepared score unless a recording pass or a knob under the
    // mouse changes what is heard without changing the document.
    fn midi_score(
        &self,
        project: &Project,
        track: TrackId,
        mix: &Mix,
        overlay: Option<&Overlay>,
        notes: &[PlanNote],
        controls: &[PlanControl],
    ) -> Option<Arc<moss_project_model::MidiScore>> {
        let score = self.midi_fx.as_ref()?;
        let slots = mix.held.keys().filter_map(|of| match of {
            Automated::Knob(slot, _) => Some(*slot),
            _ => None,
        });
        let mut slots = slots.chain(mix.drawn.iter().map(|drawn| drawn.slot));
        let is_here = |slot| project.midi_slots(track).iter().any(|s| s.id == slot);
        if overlay.is_none() && !slots.any(is_here) {
            return Some(score.clone());
        }
        let chain =
            project.midi_chain_with(track, |of| mix.held.get(&of).copied(), mix.drawn.as_ref())?;
        let mut music = Performance::default();
        music
            .notes
            .extend(notes.iter().map(|n| moss_project_model::PlayNote {
                hold: Default::default(),
                start: n.start,
                end: n.end,
                key: n.key,
                velocity: (n.velocity * 127.).round() as u8,
            }));
        music
            .controls
            .extend(controls.iter().filter_map(|c| match c.kind {
                NoteKind::Control {
                    controller: 64,
                    value,
                } => Some(moss_project_model::PlayControl {
                    hold: Default::default(),
                    tick: c.tick,
                    kind: ControlKind::Controller(64),
                    amount: value,
                }),
                _ => None,
            }));
        let mut ends = self.ends.to_vec();
        if let Some(pass) = overlay {
            ends.retain(|&t| !pass.notes.iter().any(|n| n.start < t && n.end > t));
        }
        Some(Arc::new(chain.score(&music, ends)))
    }

    fn new(
        project: &Project,
        material: &impl Material,
        track: TrackId,
        kind: TrackKind,
        bouncing: bool,
    ) -> Self {
        match material.frozen(track) {
            Some(sound) => Self::of_frozen(project, material, track, sound, bouncing),
            None => Self::live(project, material, track, kind, bouncing),
        }
    }

    fn of_frozen(
        project: &Project,
        material: &impl Material,
        track: TrackId,
        samples: Arc<[f32]>,
        bouncing: bool,
    ) -> Self {
        let frames = (samples.len() / 2) as f64;
        let clip = (!samples.is_empty()).then(|| PlanClip {
            reversed: false,
            start: 0,
            end: project.tempo().after_frames(0, frames).ceil() as Ticks,
            first_frame: 0,
            samples,
            gain: 1.0,
            fade_in: Fade::default(),
            fade_out: Fade::default(),
        });
        // While they come back, it goes past all of them.
        let slots = project.slots(track).iter().map(|slot| slot.id);
        let is_shown = !bouncing
            && project
                .track(track)
                .is_some_and(|track| track.kind == TrackKind::Audio);
        Self {
            clips: vec![(slots.collect(), clip.into_iter().collect())],
            needs: match is_shown {
                true => waveforms(project, material, track).collect(),
                false => Vec::new(),
            },
            ..Self::default()
        }
    }

    fn live(
        project: &Project,
        material: &impl Material,
        track: TrackId,
        kind: TrackKind,
        bouncing: bool,
    ) -> Self {
        match kind {
            TrackKind::Instrument => Self::of_notes(project, material, track, bouncing),
            _ => Self::of_audio(project, material, track),
        }
    }

    fn of_audio(project: &Project, material: &impl Material, track: TrackId) -> Self {
        let prints = Prints::new(project, material, track);
        let spans = match &prints {
            Some(prints) => prints.unprinted_spans(),
            None => material.audio_spans(project, track),
        };
        let mut needs: Vec<_> = spans.iter().map(|span| need_of(project, span)).collect();
        needs.extend(waveforms(project, material, track));
        let clips = spans.iter().zip(&needs);
        let clips = clips.filter_map(|(span, need)| audio_clip(project, material, span, need));
        let clips = vec![(Vec::new(), clips.collect())];
        Self {
            clips,
            needs,
            ..Self::default()
        }
        .with(prints)
    }

    fn of_notes(
        project: &Project,
        material: &impl Material,
        track: TrackId,
        bouncing: bool,
    ) -> Self {
        let is_live = material.plays_live(track);
        // At a fractional pass boundary the live instrument and a render
        // rounded from beat zero can differ by one sample. Share the exact
        // files for the bounce when they are all there. Regions in one tempo
        // stay together with their neighbours in the instrument.
        let range = material.range();
        let changes_tempo = |clip: &Clip| {
            let from = clip.start.max(range.start);
            let to = clip.repeats_until.min(range.end);
            from < to && project.tempo().steady(from, to).is_none()
        };
        let has_exact_files = |clip: &&Clip| {
            project.render_passes(clip).into_iter().all(|pass| {
                project.version_at(clip, pass).is_some_and(|(v, fit)| {
                    fit == Fit::Exact && v.files().all(|f| material.is_here(f))
                })
            })
        };
        let instrument = project.first_segment(track);
        let mut from_exact = HashSet::new();
        if bouncing
            && is_live
            && !project
                .instrument(track)
                .is_some_and(|s| s.device.has_knobs())
            && instrument.iter().all(|s| !material.is_in_hand(s.id))
            && !material.has_note_effect(track)
        {
            let clips = project.clips_on(track).filter(|c| {
                !c.muted
                    && plays_here(c)
                    && material.includes_clip(c.id)
                    && (project.has_midi_fx(track) || changes_tempo(c))
            });
            let clips: Vec<_> = clips.collect();
            if clips.iter().all(has_exact_files) {
                from_exact.extend(clips.iter().map(|c| c.id));
            }
        }
        let is_from_file = |c: &Clip| !is_live || !plays_here(c) || from_exact.contains(&c.id);
        let prints = Prints::new(project, material, track);
        let is_printed = |clip: &Clip| {
            let prints = prints.as_ref();
            prints.is_some_and(|prints| prints.have(clip.id))
        };
        let takes = project.clips_on(track).filter(|clip| !clip.muted);
        let takes = takes.filter_map(|clip| {
            Some(PlanTake {
                choice: clip.chosen?.choice,
                is_live: !is_from_file(clip) && !is_printed(clip),
                start: clip.start,
                end: clip.repeats_until,
            })
        });
        let mut ends: Arc<[Ticks]> = Arc::from([]);
        let performance = if is_live {
            let clips = project.clips_on(track).filter(|c| {
                material.includes_clip(c.id) && !c.muted && !is_from_file(c) && !is_printed(c)
            });
            let clips: Vec<_> = clips.collect();
            let music = material.performance(project, &clips);
            if project.has_midi_fx(track) {
                ends = music.midi_ends(clips.iter().copied()).into();
            }
            music
        } else {
            Performance::default()
        };
        let has_outputs = project.output_mask(track) != 0;
        let from_files = project.clips_on(track).filter(|clip| {
            material.includes_clip(clip.id)
                && !clip.muted
                && if is_printed(clip) {
                    // A print replaces only the main pair.
                    has_outputs
                } else {
                    is_from_file(clip)
                }
        });
        let (mut windows, mut needs) = (Vec::new(), Vec::new());
        let mut outputs: HashMap<u8, Vec<FileWindow>> = HashMap::new();
        for clip in from_files {
            let has_one_clock = project.has_one_clock(clip);
            let mut known = HashMap::new();
            for pass in clip.passes() {
                let zero = pass.0 - clip.source_start;
                // The clock of the song tells the other passes apart.
                let key = (
                    project.cut(clip, pass.0),
                    (!has_one_clock).then_some(pass.0),
                );
                let found = known.entry(key);
                let found = found.or_insert_with(|| project.version_at(clip, pass.0));
                let Some((right, fit)) = *found else {
                    continue;
                };
                let window = |v: &Version| {
                    let rings = v.id == right.id && project.rings(clip, pass.0, fit);
                    FileWindow::new(project, v, zero, pass, clip.gain_db, rings)
                };
                let chosen = stand_in(project, material, clip, right, zero).unwrap_or(right);
                for v in [right, chosen] {
                    let current = window(v);
                    needs.extend(v.files().map(|file| Need {
                        file,
                        ..current.need.clone()
                    }));
                    if v.id == chosen.id {
                        break;
                    }
                }
                if !chosen.outputs.is_empty() {
                    let shape = version_shape(project, chosen, zero);
                    if !chosen
                        .files()
                        .all(|f| material.samples(f, &shape).is_some())
                    {
                        continue;
                    }
                }
                for (&pair, &file) in &chosen.outputs {
                    let mut output = window(chosen);
                    output.need.file = file;
                    outputs.entry(pair).or_default().push(output);
                }
                if !is_printed(clip) {
                    windows.push(window(chosen));
                }
            }
        }
        needs.extend(sample_needs(project, track));
        merge(&mut windows);
        needs.extend(windows.iter().map(|window| window.need.clone()));
        let clips = windows.iter().filter_map(|window| window.clip(material));
        let mut clips: Vec<_> = clips.collect();
        clips.sort_by_key(|clip| clip.start);
        let in_files = project.first_segment(track);
        let in_files = in_files.iter().map(|slot| slot.id).collect();
        Self {
            performance: takes.collect(),
            midi_fx: project
                .midi_chain(track)
                .map(|chain| Arc::new(chain.score(&performance, ends.iter().copied()))),
            ends,
            notes: plan_notes(&performance),
            controls: plan_controls(&performance),
            parameters: parameters_on(project, track),
            clips: vec![(in_files, clips.into())],
            outputs: outputs
                .into_iter()
                .map(|(pair, mut windows)| {
                    merge(&mut windows);
                    let mut clips: Vec<_> =
                        windows.iter().filter_map(|w| w.clip(material)).collect();
                    clips.sort_by_key(|c| c.start);
                    (pair, clips.into())
                })
                .collect(),
            needs,
            borrowed: project.borrowed_instruments(track),
            behind: HashMap::new(),
            needs_versions: prints.is_some() || project.clips_on(track).any(is_from_file),
        }
        .with(prints)
    }

    fn with(mut self, prints: Option<Prints>) -> Self {
        if let Some(prints) = prints {
            self.needs.extend(prints.needs);
            self.clips.extend(prints.groups);
            self.behind = prints.behind;
        }
        self
    }
}

/// The clips that go through everything behind the instrument, and the others in the
/// order of the places where they join.
fn joined(groups: &[Group], material: &impl Material) -> (Arc<[PlanClip]>, Vec<PlanPrints>) {
    let mut places: BTreeMap<usize, Vec<&Arc<[PlanClip]>>> = BTreeMap::new();
    for (through, clips) in groups.iter().filter(|(_, clips)| !clips.is_empty()) {
        // Those that do not run here take no place.
        let last = through
            .iter()
            .filter_map(|slot| material.place_of(*slot))
            .max();
        let before = last.map_or(1, |last| last + 1);
        places.entry(before).or_default().push(clips);
    }
    let together = |groups: Vec<&Arc<[PlanClip]>>| match groups[..] {
        [group] => group.clone(),
        _ => {
            let mut clips: Vec<_> = groups.into_iter().flat_map(|g| g.iter().cloned()).collect();
            clips.sort_by_key(|clip| clip.start);
            clips.into()
        }
    };
    let clips = places.remove(&1).map(together).unwrap_or_default();
    let prints = places.into_iter().map(|(before, groups)| PlanPrints {
        before,
        clips: together(groups),
    });
    (clips, prints.collect())
}

pub(crate) fn need_of(project: &Project, span: &AudioSpan) -> Need {
    let (start, end) = project.span_range(span);
    Need {
        file: span.file,
        shape: shape_of(project, span),
        start,
        end,
    }
}

pub(crate) fn audio_clip(
    project: &Project,
    material: &impl Material,
    span: &AudioSpan,
    need: &Need,
) -> Option<PlanClip> {
    let samples = material.samples(span.file, &need.shape)?;
    let frame = if span.reversed || samples.speed == 1.0 {
        span.start_frame() as f64
    } else {
        // Scale before rounding.
        project.exact_frame(span)?
    };
    let first_frame = samples.first_frame(frame);
    Some(clip_of(span, samples.data, first_frame))
}

/// With the level that playback gives to it.
pub(crate) fn clip_of(span: &AudioSpan, samples: Arc<[f32]>, first_frame: u64) -> PlanClip {
    let fade = |frames: u32, beyond, is_seam, curve, cross, incoming| {
        let half = if cross == moss_project_model::FadeType::Out {
            0
        } else if incoming {
            frames / 2
        } else {
            frames.div_ceil(2)
        };
        Fade {
            frames,
            beyond: fade_frames(beyond) + half,
            is_seam,
            curve,
            cross,
            hidden: half - half.min(span.handle_frames(incoming)),
        }
    };
    PlanClip {
        reversed: span.reversed,
        start: span.start,
        end: span.end,
        first_frame,
        samples,
        gain: 10f32.powf(span.gain_db as f32 / 20.0),
        fade_in: fade(
            span.fade_in_frames(),
            span.fade_in_before_ms,
            span.seam_before,
            span.fade_in_curve,
            span.cross_in,
            true,
        ),
        fade_out: fade(
            span.fade_out_frames(),
            span.fade_out_after_ms,
            span.seam_after,
            span.fade_out_curve,
            span.cross_out,
            false,
        ),
    }
}

fn fade_frames(ms: f64) -> u32 {
    (ms / 1000.0 * SAMPLE_RATE).round() as u32
}

/// Whether the live instrument of the track it lies on plays it.
fn plays_here(clip: &Clip) -> bool {
    clip.sound_from == clip.track && clip.pinned.is_none()
}

/// What is heard until the samples of the `right` version are here: the newest other
/// one that is. Without it, each edit of somebody else would silence the region until
/// the new file is here. `None` if the right one is here, or no other.
fn stand_in<'a>(
    project: &'a Project,
    material: &impl Material,
    clip: &Clip,
    right: &Version,
    zero: Ticks,
) -> Option<&'a Version> {
    let is_loaded = |version: &Version| {
        let shape = version_shape(project, version, zero);
        version
            .files()
            .all(|f| material.samples(f, &shape).is_some())
    };
    if is_loaded(right) {
        return None;
    }
    let original = |source: &SourceId| match project.source(*source)?.kind {
        SourceKind::Midi { copied_from, .. } => copied_from,
        _ => None,
    };
    let others = || {
        // Each source, and the one that it was copied from, as `version_for` does it.
        let sources = std::iter::successors(Some(clip.source), original).take(20);
        let versions = sources.flat_map(|source| project.versions_of(source).rev());
        versions.filter(|version| version.file != right.file || version.outputs != right.outputs)
    };
    others().find(|version| is_loaded(version)).or_else(|| {
        // Right after opening nothing is loaded yet. If the right one only has to be
        // read from the disk, that takes no longer than reading another one.
        let is_coming = right.files().all(|f| material.is_here(f));
        others().find(|version| !is_coming && version.files().all(|f| material.is_here(f)))
    })
}

pub(crate) fn shape_of(project: &Project, span: &AudioSpan) -> Shape {
    let identity = (FlexMode::Pitch, FlexMap::default());
    if span.flex.is_none() && span.pitch.notes.is_empty() {
        return Shape {
            pitch: span.pitch.clone(),
            ..Shape::faster(span.speed)
        };
    }
    let (mode, map) = span.flex.as_ref().unwrap_or(&identity);
    let edges = (project.clip(span.clip)).and_then(|clip| project.span_edges(clip, span));
    let part = edges.map_or(Part::WHOLE, |(first, last)| {
        // audio_spans can join several contiguous regions. Its clip is the
        // first one, so include the far edge of the joined span as well.
        let end = span.first_frame.saturating_add(span.frames);
        let mut part = Part {
            start: (first.frame.min(first.heard_at) as usize).min(span.first_frame as usize),
            end: last.frame.max(last.heard_at) as usize,
        };
        if end > last.heard_at as u64 {
            let frame = if map.changes_tempo() {
                project.flex(span.source).frame_at(end as f64)
            } else {
                map.frame_at(end as f64)
            };
            part.end = part.end.max(end as usize).max(frame.round() as usize);
        }
        // Include the handles behind both edges in the render.
        let extra = |ms| (f64::from(fade_frames(ms)) * span.speed * 0.5).ceil() as usize;
        if span.cross_in != moss_project_model::FadeType::Out
            || span.cross_out != moss_project_model::FadeType::Out
        {
            if map.changes_tempo() {
                return Part::WHOLE;
            }
            let margin = extra(span.fade_in_ms.max(span.fade_out_ms));
            part.start = part.start.saturating_sub(margin);
            part.end = part.end.saturating_add(margin);
        }
        part
    });
    let map = if map.changes_tempo()
        && let Some(recording) = project.recording(span.source)
    {
        let frames = recording.frames as usize;
        let range = part.padded(frames).surroundings(frames);
        map.for_render(range.start as i64, range.end as i64)
    } else {
        map.clone()
    };
    let range = part
        .padded(
            project
                .recording(span.source)
                .map_or(0, |r| r.frames as usize),
        )
        .surroundings(usize::MAX);
    let pitch = span.pitch.within(range.start as u64, range.end as u64);
    if !pitch.active() && span.flex.is_none() {
        return Shape::faster(span.speed);
    }
    Shape {
        pitch,
        speed: span.speed,
        flex: Some((*mode, map)),
        part,
    }
}

fn version_shape(project: &Project, version: &Version, zero: Ticks) -> Shape {
    let (speed, flex) = project.version_stretch(version, zero);
    let mut shape = Shape::faster(speed);
    shape.flex = flex.map(|map| (FlexMode::Polyphonic, map));
    shape
}

/// A part of the file that stands for some notes, on the timeline.
#[derive(Clone)]
struct FileWindow {
    need: Need,
    version: VersionId,
    /// Where beat zero of the source lies on the timeline.
    zero: Ticks,
    gain: f64,
    /// Frames of the file, at its own tempo.
    first_frame: f64,
    /// Frames of the file from beat zero to its end, and how many of them last a
    /// tick of the project. `None` if the window ends in the middle of the notes, and
    /// the sound with it.
    tail: Option<(f64, f64)>,
    tempo: moss_project_model::TempoMap,
}

impl FileWindow {
    /// `zero` is where beat zero of the source lies.
    fn new(
        project: &Project,
        version: &Version,
        zero: Ticks,
        (start, end): (Ticks, Ticks),
        gain_db: f64,
        rings: bool,
    ) -> Self {
        // Of the file. `samples_per_tick` counts at the rate of the model, as the
        // frames of a version do.
        let per_tick = version
            .bpm
            .samples_per_tick(moss_project_model::SAMPLE_RATE);
        let shape = version_shape(project, version, zero);
        let speed = shape.speed;
        let length = version.frames as f64 - version.beat_zero as f64;
        Self {
            need: Need {
                file: version.file,
                shape,
                start,
                end,
            },
            version: version.id,
            zero,
            gain: version.gain * 10f64.powf(gain_db / 20.0),
            tempo: project.tempo().clone(),
            first_frame: version.beat_zero as f64 + version.tempo.frames_at((start - zero) as f64),
            tail: (rings || end - zero >= version.length).then_some((length, per_tick / speed)),
        }
    }

    fn clip(&self, material: &impl Material) -> Option<PlanClip> {
        let samples = material.samples(self.need.file, &self.need.shape)?;
        // After the notes, the sound dies away.
        let tail = self.tail.map_or(0, |(frames, per_tick)| {
            if self.tempo.constant().is_some() && self.need.shape.flex.is_none() {
                return self.zero + (frames / samples.speed / per_tick).ceil() as Ticks;
            }
            let from = samples.first_frame(self.first_frame);
            let left = (samples.data.len() / 2).saturating_sub(from as usize);
            self.need.start + self.tempo.after_frames(self.need.start, left as f64).ceil() as Ticks
        });
        Some(PlanClip {
            reversed: false,
            start: self.need.start,
            end: self.need.end.max(tail),
            first_frame: samples.first_frame(self.first_frame),
            samples: samples.data,
            gain: self.gain as f32,
            fade_in: Fade::default(),
            fade_out: Fade::default(),
        })
    }
}

/// Two windows that show the same file at the same place are one. So the halves of
/// a split region play on, and nothing sounds twice after two people have split
/// the same region.
fn merge(windows: &mut Vec<FileWindow>) {
    let place = |w: &FileWindow| (w.version, w.zero, w.gain.to_bits());
    windows.sort_by_key(|window| (place(window), window.need.start));
    windows.dedup_by(|next, kept| {
        let joins = place(next) == place(kept) && next.need.start <= kept.need.end;
        if joins {
            kept.need.end = kept.need.end.max(next.need.end);
            kept.tail = kept.tail.or(next.tail);
        }
        joins
    });
}

/// How `clip` is heard, with [`Planner::behind`]. Reads all its notes, so do not ask in
/// every frame.
pub(crate) fn region_sound(
    project: &Project,
    material: &impl Material,
    clip: &Clip,
    behind: Option<&Behind>,
) -> RegionSound {
    if material.frozen(clip.track).is_some() {
        return RegionSound::UpToDate;
    }
    match behind {
        None => sound_before_effects(project, material, clip),
        Some(behind) if behind.is_printed => behind.state,
        Some(behind) => match sound_before_effects(project, material, clip) {
            RegionSound::UpToDate | RegionSound::Pinned => behind.state,
            other => other,
        },
    }
}

fn sound_before_effects(project: &Project, material: &impl Material, clip: &Clip) -> RegionSound {
    if clip.kind == TrackKind::Audio {
        if clip.chosen.is_none() {
            return recording_sound(project, material, clip.source);
        }
        let mut state = RegionSound::UpToDate;
        for section in project.sections(clip) {
            match recording_sound(project, material, section.source) {
                RegionSound::Damaged => return RegionSound::Damaged,
                other if state == RegionSound::UpToDate => state = other,
                _ => (),
            }
        }
        return state;
    }
    if needs_no_file(project, material, clip) {
        return RegionSound::UpToDate;
    }
    let mut state = RegionSound::UpToDate;
    for pass in passes_in(project, clip, &material.range()) {
        let sound = pass_sound(project, material, clip, pass);
        match sound {
            RegionSound::Damaged | RegionSound::Pinned => return sound,
            RegionSound::UpToDate => (),
            _ if matches!(state, RegionSound::UpToDate | RegionSound::Older) => state = sound,
            _ => (),
        }
    }
    state
}

fn recording_sound(project: &Project, material: &impl Material, source: SourceId) -> RegionSound {
    let Some(recording) = project.recording(source) else {
        return RegionSound::NoSound;
    };
    match material.file_state(recording.file) {
        FileState::Ready => RegionSound::UpToDate,
        FileState::Damaged => RegionSound::Damaged,
        _ => RegionSound::Loading,
    }
}

/// Whether its instrument plays its notes here, now or as soon as it has started.
pub(crate) fn needs_no_file(project: &Project, material: &impl Material, clip: &Clip) -> bool {
    plays_here(clip)
        && (material.plays_live(clip.track)
            || project
                .instrument(clip.track)
                .is_some_and(|s| s.device.has_knobs()))
}

/// The passes that are heard in `range`, of those that need a file each.
pub(crate) fn passes_in(
    project: &Project,
    clip: &Clip,
    range: &std::ops::Range<Ticks>,
) -> Vec<Ticks> {
    let passes = project.render_passes(clip);
    // Each stands for those that follow until the next one.
    let ends = passes.iter().skip(1).copied().chain([clip.repeats_until]);
    let heard = passes.iter().copied().zip(ends);
    { heard }
        .filter(|&(pass, end)| pass < range.end && end > range.start)
        .map(|(pass, _)| pass)
        .collect()
}

/// Unavailable versions in `range` where no older file stands in.
pub(crate) fn awaited<'a>(
    project: &'a Project,
    material: &impl Material,
    clip: &Clip,
    range: &std::ops::Range<Ticks>,
) -> Vec<&'a Version> {
    if needs_no_file(project, material, clip) {
        return Vec::new();
    }
    { passes_in(project, clip, range).into_iter() }
        .filter(|&pass| {
            matches!(
                pass_sound(project, material, clip, pass),
                RegionSound::Loading | RegionSound::Damaged
            )
        })
        .filter_map(|pass| Some(project.version_at(clip, pass)?.0))
        .collect()
}

fn pass_sound(
    project: &Project,
    material: &impl Material,
    clip: &Clip,
    pass: Ticks,
) -> RegionSound {
    match project.version_at(clip, pass) {
        None => RegionSound::NoSound,
        Some((right, _))
            if right
                .files()
                .any(|f| material.file_state(f) != FileState::Ready) =>
        {
            let older = stand_in(project, material, clip, right, pass - clip.source_start);
            match older.map(|v| {
                v.files()
                    .all(|f| material.file_state(f) == FileState::Ready)
            }) {
                Some(true) => RegionSound::Older,
                _ if right
                    .files()
                    .any(|file| material.file_state(file) == FileState::Damaged) =>
                {
                    RegionSound::Damaged
                }
                _ => RegionSound::Loading,
            }
        }
        Some((_, Fit::Exact)) => RegionSound::UpToDate,
        Some((_, Fit::Pinned)) => RegionSound::Pinned,
        Some((_, Fit::OtherTempo | Fit::Outdated | Fit::Uncut)) => RegionSound::Older,
    }
}

/// Everything in the regions of a track that moves parameters.
fn parameters_on(
    project: &Project,
    track: TrackId,
) -> Arc<[(SlotId, u32, moss_project_model::Curve)]> {
    let lanes = project.automated(track).into_iter().filter_map(|of| {
        let Automated::Parameter(slot, id) = of else {
            return None;
        };
        Some((slot, id, project.heard_curve(of)?.clone()))
    });
    lanes.collect()
}

/// Resolve against the complete strip before looking up the smaller set of
/// processors that play in a render.
pub(crate) fn region_parameters(
    project: &Project,
    track: TrackId,
    performance: Performance,
) -> impl Iterator<Item = (SlotId, u32, moss_project_model::Curve)> {
    let ignored = project.track(track).is_none_or(|t| t.ignores_automation);
    performance
        .parameters
        .into_iter()
        .filter_map(move |(kind, curve)| {
            let (slot, parameter) = project.resolve_parameter(track, kind)?;
            (!ignored).then_some((slot, parameter, curve))
        })
}

pub(crate) fn plan_notes(performance: &Performance) -> Arc<[PlanNote]> {
    PlanNote::sorted(performance.notes.iter().map(|note| PlanNote {
        start: note.start,
        end: note.end,
        key: note.key,
        velocity: f32::from(note.velocity.min(127)) / 127.0,
    }))
}

pub(crate) fn plan_controls(performance: &Performance) -> Arc<[PlanControl]> {
    let controls = performance.controls.iter().filter_map(|control| {
        Some(PlanControl {
            tick: control.tick,
            kind: note_kind(control.kind, control.amount)?,
        })
    });
    controls.collect()
}

pub(crate) fn plan_control(control: &NewControl) -> Option<PlanControl> {
    Some(PlanControl {
        tick: control.tick,
        kind: note_kind(control.kind, control.amount)?,
    })
}

fn new_control(control: &PlanControl) -> Option<NewControl> {
    let (kind, amount) = control_of(control.kind)?;
    Some(NewControl::new(control.tick, kind, amount))
}

/// As the engine and plugins get it.
fn note_kind(kind: ControlKind, value: f32) -> Option<NoteKind> {
    Some(match kind {
        ControlKind::Parameter { .. } => return None,
        ControlKind::Controller(controller) => NoteKind::Control { controller, value },
        ControlKind::PitchBend => NoteKind::PitchBend(value),
        ControlKind::Pressure => NoteKind::Pressure(value),
    })
}

/// The lowest volume of a fader is silence.
#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod tempo_tests {
    use super::*;
    use crate::support::{Rig, effect};
    use moss_project_model::{
        Bpm, ClipTarget, Device, Loop, NewPrint, NewRecording, NewTake, NewTakes, Stroke,
        TICKS_PER_QUARTER as Q,
    };

    struct Audio(usize);
    impl Material for Audio {
        fn samples(&self, _: FileHash, shape: &Shape) -> Option<Samples> {
            Some(Samples {
                map: None,
                data: vec![0.; 2 * self.0].into(),
                start: 0,
                speed: shape.speed,
            })
        }
        fn plays_live(&self, _: TrackId) -> bool {
            false
        }
        fn file_state(&self, _: FileHash) -> FileState {
            FileState::Ready
        }
        fn is_here(&self, _: FileHash) -> bool {
            true
        }
        fn place_of(&self, _: SlotId) -> Option<usize> {
            None
        }
        fn is_in_hand(&self, _: SlotId) -> bool {
            false
        }
    }

    #[test]
    fn a_short_loop_only_stretches_its_part_of_a_long_recording() {
        let mut rig = Rig::new("Mo");
        let e = &mut rig.core.editor;
        let track = e.add_track(TrackKind::Audio, "", None).unwrap();
        let recording = NewRecording {
            file: FileHash([1; 32]),
            frames: 11_520_000,
            beat_zero: 0,
            bpm: Some(Bpm::default()),
            follow_tempo: true,
        };
        let clip = e.add_recording(track, recording, 0, 0, "").unwrap();
        e.trim_right(&[(clip, 8 * Q)]).unwrap();
        e.trim_left(&[(clip, 4 * Q)]).unwrap();
        e.loop_clips(&[clip], Loop::Until(12 * Q)).unwrap();
        e.add_points(
            Automated::Tempo,
            &[(5 * Q, 60.), (8 * Q, 120.), (9 * Q, 90.)],
        )
        .unwrap();
        let p = e.project();
        let spans = p.audio_spans(track);
        assert_eq!(spans.len(), 2);
        for span in spans {
            let shape = shape_of(p, &span);
            assert_eq!(
                shape.part,
                Part {
                    start: 96_000,
                    end: 192_000
                }
            );
            let map = shape.flex.unwrap().1;
            let samples = Samples {
                map: Some(map),
                data: vec![0.; 2 * 192_000].into(),
                start: 96_000,
                speed: 1.,
            };
            assert_eq!(samples.first_frame(96_000.), 0);
            assert_eq!(samples.first_frame(120_000.), 24_000);
        }
        let first = |p: &Project| {
            let span = &p.audio_spans(track)[0];
            shape_of(p, span).key(span.file)
        };
        let key = first(p);
        e.add_points(Automated::Tempo, &[(236 * Q, 140.)]).unwrap();
        assert_eq!(key, first(e.project()), "same tempo throughout the stretch");
    }

    #[test]
    fn a_print_keeps_the_whole_release_of_notes_and_earlier_prints() {
        let mut rig = Rig::new("Mo");
        let e = &mut rig.core.editor;
        let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
        e.add_slot(track, Device::Plugin(effect()), None, None)
            .unwrap();
        let clip = e.add_midi_clip(track, 4 * Q, 16 * Q, "").unwrap();
        let frames = 384_000 + 6 * 48_000;
        let version = e
            .publish_version(moss_project_model::NewVersion {
                is_cut: false,
                source: e.project().clip(clip).unwrap().source,
                slots: vec![],
                recipe: moss_project_model::RenderFingerprint {
                    full: [1; 32],
                    without_tempo: [2; 32],
                },
                file: FileHash([1; 32]),
                gain: 1.,
                bpm: Bpm::default(),
                beat_zero: 0,
                frames,
                length: 16 * Q,
            })
            .unwrap();
        e.pin_version(clip, Some(version)).unwrap();
        e.add_points(Automated::Tempo, &[(20 * Q, 60.)]).unwrap();
        let mut job = e
            .project()
            .print_jobs(e.me(), |_| true, |_| true, |_, _| false)
            .remove(0);
        let input = e
            .publish_print(&NewPrint {
                job: job.clone(),
                file: FileHash([2; 32]),
                gain: 1.,
                bpm: Bpm::default(),
                frames,
            })
            .unwrap();
        for previous in [None, Some(input)] {
            job.input = previous;
            let print = PrintPlan::new(e.project(), &Audio(frames as usize), &job).unwrap();
            let clip = &print.plan.tracks[0].clips[0];
            assert_eq!(
                print.plan.tempo.frames_between(clip.start, clip.end),
                frames as f64
            );
            assert!(print.range.end > clip.end);
        }
    }

    #[test]
    fn a_stretched_take_starts_at_the_same_word_in_a_slower_repeat() {
        let mut rig = Rig::new("Mo");
        let e = &mut rig.core.editor;
        let track = e.add_track(TrackKind::Audio, "", None).unwrap();
        let takes = |file, start, bpm| NewTakes {
            file: FileHash([file; 32]),
            frames: 240_000,
            bpm: Bpm::new(bpm).unwrap(),
            takes: vec![NewTake {
                start,
                end: start + 8 * Q,
                frame: 0.,
            }],
        };
        let clip = e.record_takes(track, &takes(1, 0, 120.), "").unwrap()[0];
        e.record_takes(track, &takes(2, 0, 120.), "").unwrap();
        let copy = e
            .copy_clips(
                &[ClipTarget {
                    clip,
                    track,
                    start: 16 * Q,
                }],
                false,
            )
            .unwrap()[0];
        e.set_follow_tempo(&[copy], true).unwrap();
        e.add_points(Automated::Tempo, &[(8 * Q, 60.), (16 * Q, 100.)])
            .unwrap();
        e.record_takes(track, &takes(3, 16 * Q, 100.), "").unwrap();
        let p = e.project();
        let folder = p.takes_of(p.clip(clip).unwrap()).unwrap();
        let take = folder.takes.last().unwrap().id;
        e.comp(
            clip,
            &[Stroke {
                start: 4 * Q,
                end: 8 * Q,
                take: Some(take),
            }],
        )
        .unwrap();
        e.loop_clips(&[clip], Loop::Until(16 * Q)).unwrap();
        let p = e.project();
        let spans = p.audio_spans(track);
        let span = spans.iter().find(|s| s.start == 10 * Q).unwrap();
        assert_eq!((span.first_frame, span.speed), (115_200, 1.2));
        let clip = audio_clip(p, &Audio(192_000), span, &need_of(p, span)).unwrap();
        assert_eq!(clip.first_frame, 96_000);
    }
}
