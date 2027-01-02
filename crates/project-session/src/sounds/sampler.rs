//! A drop or conversion only edits the document after the audio is in the store.
use super::{
    BounceResult, JobId, Preview, RenderOptions,
    controls::Import,
    export::{Piece, Purpose, Request},
};
use crate::sampler::room_for_fade;
use crate::{Instrument, LiveEvent, Session, SessionError, state::Core};
use moss_project_model::{
    ClipId, Device, EditError, Editor, NewNote, NewRecording, SliceEdit, SlotId, SourceId, TrackId,
    TrackKind, Zone, ZoneId,
};
use std::{path::Path, time::Instant};

/// Where a loop goes at its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopWay {
    /// There is none.
    Off,
    Forward,
    /// Back and forth. It needs no fade.
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleTarget {
    New,
    Track(TrackId),
    Slot(SlotId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliceAt {
    Hits,
    Flex,
}

impl Session {
    pub fn stop_sample(&mut self, slot: Option<SlotId>) {
        if let Preview::Zone { slot: playing, .. } = self.core.preview
            && slot.is_none_or(|s| s == playing)
        {
            self.core.end_preview();
        }
    }

    /// A hand presses Play of a sample or lets go of it. In Classic the sample ends with the hand,
    /// else it plays to its end. Another press while it sounds ends it in each mode.
    pub fn preview_zone(&mut self, id: ZoneId, down: bool) {
        let held = match &self.core.preview {
            Preview::Zone {
                id: playing,
                active,
                held,
                ..
            } if *playing == id && active.load(std::sync::atomic::Ordering::Acquire) => Some(*held),
            _ => None,
        };
        if !down {
            if held == Some(true) {
                self.stop_sample(None);
            }
            return;
        }
        if held.is_some() || !self.recording.can_audition() {
            self.stop_sample(None);
            return;
        }
        self.start_zone(id, false);
    }

    /// `follows` if a hand has pulled it while it was heard.
    pub(super) fn start_zone(&mut self, id: ZoneId, follows: bool) {
        let Some((slot, sound)) = self.zone_heard(id) else {
            return;
        };
        self.stop_file();
        let Some(data) = self.frames(sound.zone.file) else {
            self.stop_sample(None);
            return;
        };
        let values: Vec<_> = Instrument::Sampler
            .parameters()
            .iter()
            .filter_map(|p| Some((p.id, self.knob(slot, p.id)?)))
            .collect();
        let (player, active) = moss_instruments::preview((sound, data), &values);
        self.core.preview = Preview::Zone {
            id,
            slot,
            held: self.knob(slot, 2040).unwrap_or_default() == 0.,
            active,
            sound,
            since: Instant::now(),
            follows,
        };
        self.core.engine.preview(Some(player));
    }

    pub fn zones(&self, slot: SlotId) -> impl Iterator<Item = (ZoneId, &Zone)> {
        self.project().zones(slot)
    }
    pub fn add_zone(&mut self, slot: SlotId, zone: Zone) -> Result<ZoneId, SessionError> {
        Ok(self.core.editor.add_zone(slot, zone)?)
    }
    /// A hand that held it lets go, also if this fails.
    pub fn change_zone(&mut self, id: ZoneId, zone: Zone) -> Result<(), SessionError> {
        self.let_go_of_zones();
        let slicing = self.is_slicing(id);
        Ok(Self::change_zone_in(
            &mut self.core.editor,
            id,
            zone,
            slicing,
        )?)
    }

    /// How a zone loops, in one step. `release` says whether the loop goes on after the key is up,
    /// and `None` leaves that as it is.
    pub fn set_loop(
        &mut self,
        id: ZoneId,
        way: LoopWay,
        release: Option<bool>,
    ) -> Result<(), SessionError> {
        self.let_go_of_zones();
        let project = self.project();
        let (Some((_, &zone)), Some(sound)) = (project.zone(id), project.sound(id)) else {
            return Err(SessionError::say(
                "Choose a sample that is still in the project.",
            ));
        };
        let bounds = zone.sustain.unwrap_or((zone.start, zone.end));
        let mut next = Zone {
            sustain: (way != LoopWay::Off).then_some(bounds),
            ..zone
        };
        if way != LoopWay::Forward {
            next.crossfade = 0;
        } else if sound.release.is_none() && release.is_some() {
            // Its fade lay inside the loop so far, where there is always room.
            let frames = self.frames(zone.file).map(|data| data.len() as u64 / 2);
            let room = room_for_fade(frames.unwrap_or(zone.end), bounds);
            next.crossfade = zone.crossfade.min(room);
        }
        Ok(self.core.editor.group("Edit Loop", |e| {
            e.change_zone(id, next)?;
            if way != LoopWay::Off {
                e.set_loop_bounce(id, way == LoopWay::Both)?;
            }
            release.map_or(Ok(()), |on| e.set_loop_release(id, on))
        })?)
    }

    /// The same for the slices of a file.
    pub fn edit_slices(&mut self, id: ZoneId, edit: SliceEdit) -> Result<(), SessionError> {
        self.let_go_of_zones();
        Ok(self.edit(|e| e.edit_slices(id, edit)).map(drop)?)
    }

    pub(super) fn is_slicing(&self, id: ZoneId) -> bool {
        let slot = self.project().zone(id).map(|(slot, _)| slot);
        slot.and_then(|slot| self.knob(slot, 2040)) == Some(2.)
    }

    pub fn change_zone_in(
        editor: &mut Editor,
        id: ZoneId,
        zone: Zone,
        slicing: bool,
    ) -> Result<(), EditError> {
        let project = editor.project();
        let zones = project.pulled(id, zone, slicing)?;
        let label = match slicing && project.cuts(id, zone) {
            true => "Move Slice",
            false => "Edit Sample",
        };
        editor.group(label, |e| {
            zones
                .into_iter()
                .try_for_each(|(id, zone)| e.change_zone(id, zone))
        })
    }
    pub fn remove_zone(&mut self, id: ZoneId) -> Result<(), SessionError> {
        self.core.editor.remove_zone(id)?;
        if matches!(self.core.preview, Preview::Zone { id: playing, .. } if playing == id) {
            self.stop_sample(None);
        }
        Ok(())
    }
    pub fn add_zone_from_recording(
        &mut self,
        slot: SlotId,
        source: SourceId,
    ) -> Result<ZoneId, SessionError> {
        let r = self
            .project()
            .recording(source)
            .ok_or_else(|| SessionError::say("Choose an audio recording."))?;
        let zone = Zone::new(r.file, r.frames);
        let name = self
            .editor()
            .recording_file_name(source)
            .unwrap_or_default()
            .to_owned();
        Ok(self.core.editor.add_chromatic_zone(slot, zone, &name)?)
    }
    pub fn add_zone_from_file(
        &mut self,
        target: SampleTarget,
        path: &Path,
    ) -> Result<(), SessionError> {
        self.add_zones_from_files(target, &[path.to_owned()])
    }
    pub fn add_zones_from_files(
        &mut self,
        target: SampleTarget,
        paths: &[std::path::PathBuf],
    ) -> Result<(), SessionError> {
        let Some((path, rest)) = paths.split_first() else {
            return Ok(());
        };
        self.sounds.import(
            &mut self.core,
            Import {
                path: path.clone(),
                rest: rest.to_vec(),
                track: None,
                at: 0,
                sample: Some(target),
            },
        )
    }
    pub fn map_zones(&mut self, slot: SlotId, first: u8) -> Result<(), SessionError> {
        Ok(Self::map_zones_in(&mut self.core.editor, slot, first)?)
    }

    pub fn map_zones_in(editor: &mut Editor, slot: SlotId, first: u8) -> Result<(), EditError> {
        let mut zones: Vec<_> = editor
            .project()
            .zones(slot)
            .map(|(id, z)| (id, *z))
            .collect();
        if zones.is_empty() || zones.len() + usize::from(first) > 128 {
            return Err(EditError::Impossible(
                "Load samples and choose a starting key with room for all zones.",
            ));
        }
        zones.sort_by_key(|(_, z)| z.root);
        editor.group("Map Samples", |e| {
            for (key, (id, mut z)) in (first..=127).zip(zones) {
                z.keys = (key, key);
                z.root = key;
                e.change_zone(id, z)?;
            }
            Ok(())
        })
    }
    /// Strikes a key or a pad that is drawn in a window. It sounds until [`Self::release_pad`].
    /// Without a velocity, because nothing says how hard it was struck, it is fairly loud.
    pub fn play_pad(
        &mut self,
        slot: SlotId,
        key: u8,
        velocity: Option<u8>,
    ) -> Result<(), SessionError> {
        let track = self.project().slot(slot).map(|slot| slot.track);
        let track = track.ok_or_else(|| SessionError::say("Choose an instrument."))?;
        if self.audition(Some(track)) {
            let velocity = velocity.unwrap_or(110);
            self.play_live(LiveEvent::NoteOn { key, velocity });
        }
        Ok(())
    }

    pub fn release_pad(&mut self, slot: SlotId, key: u8) {
        let is_heard = match self.project().slot(slot).map(|slot| slot.track) {
            Some(track) => self.audition(Some(track)),
            // Somebody else has deleted it while the button was down.
            None => self.recording.can_audition(),
        };
        if is_heard {
            self.play_live(LiveEvent::NoteOff { key });
        }
        self.audition(None);
    }

    /// A whole file of the project, which is not copied.
    pub fn add_zone_from_project(
        &mut self,
        target: SampleTarget,
        file: moss_project_model::FileHash,
        frames: u64,
    ) -> Result<(), SessionError> {
        let files = self.core.editor.audio_files();
        let audio = files
            .iter()
            .find(|audio| audio.file == file)
            .ok_or_else(|| SessionError::say("Choose an audio file of this project."))?;
        let zone = Zone::new(file, frames);
        put(&mut self.core, target, audio.label(), &audio.name, zone)?;
        Ok(())
    }
    pub fn add_zone_from_region(
        &mut self,
        target: SampleTarget,
        clip: ClipId,
    ) -> Result<JobId, SessionError> {
        self.sample_region(clip, target, None, None)
    }
    pub fn slice_region(&mut self, clip: ClipId, at: SliceAt) -> Result<JobId, SessionError> {
        self.slice_region_for(clip, at, None)
    }
    pub fn slice_region_for(
        &mut self,
        clip: ClipId,
        at: SliceAt,
        by: Option<crate::AgentEdit>,
    ) -> Result<JobId, SessionError> {
        self.sample_region(clip, SampleTarget::New, Some(at), by)
    }
    /// What keeps [`Self::add_zone_from_region`] and [`Self::slice_region`] from rendering this
    /// region. They wait for a file that is being read from the disk.
    pub fn unavailable_for_sample(
        &self,
        id: ClipId,
    ) -> Result<Vec<(TrackId, crate::UnavailableAudio)>, SessionError> {
        let piece = self.sample_piece(id)?;
        let snapshot =
            super::export::bounce_plan::Snapshot::new(&self.core, &self.sounds, false, true);
        Ok(snapshot.unavailable_in(self, &piece, RenderOptions::default()))
    }

    fn sample_piece(&self, id: ClipId) -> Result<Piece, SessionError> {
        let c = self
            .project()
            .clip(id)
            .filter(|c| c.kind == TrackKind::Audio && !c.muted)
            .ok_or_else(|| SessionError::say("Select an unmuted audio region."))?;
        Ok(Piece {
            lead: Default::default(),
            name: c.name.clone(),
            range: (c.start, c.start + c.length),
            tracks: vec![c.track],
            clips: [id].into(),
            path: None,
        })
    }

    fn sample_region(
        &mut self,
        id: ClipId,
        target: SampleTarget,
        at: Option<SliceAt>,
        by: Option<crate::AgentEdit>,
    ) -> Result<JobId, SessionError> {
        let piece = self.sample_piece(id)?;
        // Slices take the place of the region, which is muted for them.
        let muted = at.is_some().then(|| piece.tracks[0]);
        let filled = match target {
            SampleTarget::New => None,
            SampleTarget::Track(track) => Some(track),
            SampleTarget::Slot(slot) => self.project().slot(slot).map(|slot| slot.track),
        };
        let tracks = muted.into_iter().chain(filled);
        self.core.editor.check_not_frozen(tracks)?;
        self.sounds.enqueue(
            &self.core,
            Request {
                pieces: vec![piece],
                render: RenderOptions::default(),
                format: moss_media_files::Format::Float32.into(),
                include_tempo: false,
                skipped_muted: false,
                purpose: Purpose::Sample(target, at, id, by),
            },
        )
    }
}

pub(super) fn destination(
    e: &mut Editor,
    target: SampleTarget,
    name: &str,
) -> Result<(TrackId, SlotId), EditError> {
    let track = match target {
        SampleTarget::New => e.add_track(TrackKind::Instrument, name, None)?,
        SampleTarget::Track(t) => t,
        SampleTarget::Slot(id) => {
            return e
                .project()
                .slot(id)
                .map(|s| (s.track, id))
                .ok_or(EditError::NoSuchSlot(id));
        }
    };
    if let Some(slot) = e.project().instrument(track) {
        if matches!(slot.device, Device::Instrument { number: 2, .. }) {
            return Ok((track, slot.id));
        }
        return Err(EditError::Impossible(
            "choose an empty instrument track or a Sampler",
        ));
    }
    let kind = Instrument::Sampler;
    let slot = e.add_slot(
        track,
        Device::Instrument {
            number: kind.number(),
            name: kind.name().into(),
        },
        None,
        None,
    )?;
    Ok((track, slot))
}

pub(super) fn put(
    core: &mut Core,
    target: SampleTarget,
    name: &str,
    file_name: &str,
    z: Zone,
) -> Result<(TrackId, SlotId), SessionError> {
    Ok(core.editor.group("Load Sample", |e| {
        let pair = destination(e, target, name)?;
        e.add_chromatic_zone(pair.1, z, file_name)?;
        Ok(pair)
    })?)
}

pub(super) fn finish(
    core: &mut Core,
    piece: &Piece,
    request: (
        SampleTarget,
        Option<SliceAt>,
        ClipId,
        Option<&crate::AgentEdit>,
    ),
    recording: &NewRecording,
    hits: &[u64],
    result: &mut BounceResult,
) -> Result<(), SessionError> {
    let (target, at, id, by) = request;
    let zone = Zone::new(recording.file, recording.frames);
    result.recordings.push(zone.file);
    let Some(at) = at else {
        let (track, _) = put(core, target, &piece.name, &piece.name, zone)?;
        result.tracks.push(track);
        return Ok(());
    };
    let p = core.editor.project();
    let c = p
        .clip(id)
        .ok_or_else(|| SessionError::say("This region was removed. Select another region."))?;
    result.remarks.push("The new Sampler strip starts at 0 dB, centered, with Stereo Out and no sends. It does not copy the original volume, pan, mute, output, sends or effects. The samples include the rendered effects.".into());
    let (start, end) = piece.range;
    let repeats_until = c.repeats_until;
    let mut cuts = match at {
        SliceAt::Hits => hits
            .iter()
            .map(|f| start + p.tempo().after_frames(start, *f as f64).round() as i64)
            .collect::<Vec<_>>(),
        SliceAt::Flex => {
            let r = p
                .recording(c.source)
                .ok_or_else(|| SessionError::say("Choose an audio recording."))?;
            p.flex(c.source)
                .points()
                .iter()
                .map(|f| c.tick_of_frame(r, f.heard_at as f64).round() as i64)
                .collect()
        }
    };
    cuts.retain(|t| *t > start && *t < end);
    // Slice plays to the end of its zone even after Note Off. Put a
    // boundary at the end of the last pass, also in the full passes.
    cuts.extend([start, start + (repeats_until - start) % (end - start), end]);
    cuts.sort_unstable();
    cuts.dedup();
    if cuts.len() > 93 {
        return Err(SessionError::say(
            "There are more than 92 slices. Split the region and try again.",
        ));
    }
    // Match the engine's Stretch::frame_of, including its tolerance for
    // tick conversion. Subtract absolute frames so both notes meet at the cut.
    let note_frame = |tick| (p.tempo().frames_at(tick as f64) + 1e-3).floor() as u64;
    let frame = |t| {
        if t == end {
            zone.end
        } else {
            note_frame(t) - note_frame(start)
        }
    };
    let cuts: Vec<_> = cuts.into_iter().map(|t| (t, frame(t))).collect();
    let (track, clip) =
        crate::session::job_edit(&mut core.editor, by, "Convert to New Sampler Track", |e| {
            let (track, slot) = destination(e, target, &piece.name)?;
            e.turn_knobs(slot, &[(2040, Some(2.))])?;
            let clip = e.add_midi_clip(track, start, end - start, &piece.name)?;
            let midi = e
                .project()
                .clip(clip)
                .ok_or(EditError::Impossible("choose a longer region"))?;
            let (source, offset) = (midi.source, midi.source_start);
            let mut notes = Vec::new();
            for (key, w) in (36..=127).zip(cuts.windows(2)) {
                let mut slice = zone;
                (slice.start, slice.end) = (w[0].1, w[1].1);
                slice.root = key;
                slice.keys = (key, key);
                e.add_named_zone(slot, slice, &piece.name)?;
                notes.push(NewNote {
                    hold: Default::default(),
                    start: offset + w[0].0 - start,
                    length: w[1].0 - w[0].0,
                    key,
                    velocity: 127,
                });
            }
            e.add_notes(source, &notes)?;
            if repeats_until > end {
                e.loop_clips(&[clip], moss_project_model::Loop::Until(repeats_until))?;
            }
            e.mute_clips(&[id], true)?;
            Ok((track, clip))
        })?;
    result.tracks.push(track);
    result.regions.push(clip);
    Ok(())
}

use moss_project_model::{MIN_SLICE, Project, SAMPLE_RATE};

/// The tempo of each file that a region plays, in one pass.
pub fn recorded_tempos(
    project: &Project,
) -> std::collections::HashMap<moss_project_model::FileHash, f64> {
    let mut tempos = std::collections::HashMap::new();
    for recording in project.clips().filter_map(|c| project.recording(c.source)) {
        tempos.entry(recording.file).or_insert(recording.bpm.get());
    }
    tempos
}

pub fn slice_tempo(
    project: &Project,
    file: moss_project_model::FileHash,
    playhead: f64,
) -> (f64, bool) {
    project
        .clips()
        .filter_map(|c| project.recording(c.source))
        .find(|r| r.file == file)
        .map_or_else(
            || (project.tempo().bpm_at(playhead).get(), false),
            |r| (r.bpm.get(), true),
        )
}

pub enum SliceBy<'a> {
    Equal(usize),
    Beats(&'a str, f64),
    Transients(&'a super::Analysis, u8),
    Frames(&'a [u64]),
}

impl SliceBy<'_> {
    pub const DIVISIONS: [&'static str; 6] = ["1/1", "1/2", "1/4", "1/8", "1/16", "1/8T"];

    /// Absolute source frames and whether weaker hits were left out.
    pub fn borders(
        self,
        start: u64,
        end: u64,
        capacity: usize,
    ) -> Result<(Vec<u64>, bool), EditError> {
        if capacity == 0 {
            return Err(EditError::SliceLimit(0));
        }
        let length = end.saturating_sub(start);
        let given = matches!(self, Self::Frames(_));
        let mut frames = match self {
            Self::Equal(count) => {
                if count < 2 {
                    return Err(EditError::OutOfRange("Choose at least two equal parts."));
                }
                if count > capacity {
                    return Err(EditError::SliceLimit(capacity));
                }
                if length < count as u64 * MIN_SLICE {
                    return Err(EditError::OutOfRange(
                        "Choose fewer parts. Each one needs at least 1 ms.",
                    ));
                }
                (1..count)
                    .map(|i| start + (length as f64 * i as f64 / count as f64).round() as u64)
                    .collect()
            }
            Self::Beats(division, bpm) => {
                let beats = match division {
                    "1/1" => 4.,
                    "1/2" => 2.,
                    "1/4" => 1.,
                    "1/8" => 0.5,
                    "1/16" => 0.25,
                    "1/8T" => 1. / 3.,
                    _ => {
                        return Err(EditError::OutOfRange(
                            "Use 1/1, 1/2, 1/4, 1/8, 1/16 or 1/8T.",
                        ));
                    }
                };
                if !(1.0..=1000.).contains(&bpm) {
                    return Err(EditError::OutOfRange("Enter a tempo from 1 to 1000 BPM."));
                }
                let step = SAMPLE_RATE * 60. * beats / bpm;
                (1..=capacity)
                    .map(|i| (step * i as f64).round() as u64)
                    .take_while(|&n| n < length)
                    .map(|n| start + n)
                    .collect()
            }
            Self::Frames(list) => {
                if list.iter().any(|&f| f <= start || f >= end) {
                    return Err(EditError::OutOfRange(
                        "Give absolute frame positions inside the sample range.",
                    ));
                }
                list.to_vec()
            }
            Self::Transients(analysis, sensitivity) => {
                if sensitivity > 100 {
                    return Err(EditError::OutOfRange("Choose sensitivity from 0 to 100."));
                }
                let hits = &analysis.transients;
                let peak = hits.iter().map(|h| h.strength).fold(0., f32::max);
                let threshold = peak * f32::from(100 - sensitivity) / 100.;
                let mut chosen = Vec::new();
                for hit in hits {
                    if hit.strength < threshold
                        || hit.frame < start + MIN_SLICE
                        || hit.frame > end.saturating_sub(MIN_SLICE)
                        || hit.loudest >= end
                    {
                        continue;
                    }
                    let index = chosen.partition_point(|&(_, s)| s >= hit.strength);
                    if index < capacity {
                        chosen.insert(index, (hit.frame, hit.strength));
                        chosen.truncate(capacity);
                    }
                }
                let limited = chosen.len() == capacity;
                let mut cuts: Vec<_> = chosen.into_iter().take(capacity - 1).map(|h| h.0).collect();
                cuts.sort_unstable();
                return Ok((cuts, limited));
            }
        };
        let valid = moss_project_model::clean_slice_frames(&mut frames, start, end);
        if given && !valid {
            return Err(EditError::OutOfRange(
                "Leave at least 1 ms between the cuts and before the ends.",
            ));
        }
        if frames.len() >= capacity {
            return Err(EditError::SliceLimit(capacity));
        }
        Ok((frames, false))
    }
}
