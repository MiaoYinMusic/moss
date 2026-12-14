//! A drop or conversion only edits the document after the audio is in the store.
use super::{
    BounceResult, JobId, RenderOptions,
    api::Import,
    export::{Piece, Purpose, Request},
};
use crate::{Instrument, LiveEvent, Session, SessionError, state::Core};
use moss_model::{
    ClipId, Device, EditError, Editor, NewNote, NewRecording, SlotId, SourceId, TrackId, TrackKind,
    Zone, ZoneId,
};
use std::path::Path;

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
    pub fn zones(&self, slot: SlotId) -> impl Iterator<Item = (ZoneId, &Zone)> {
        self.project().zones(slot)
    }
    pub fn add_zone(&mut self, slot: SlotId, zone: Zone) -> Result<ZoneId, SessionError> {
        Ok(self.core.editor.add_zone(slot, zone)?)
    }
    pub fn change_zone(&mut self, id: ZoneId, zone: Zone) -> Result<(), SessionError> {
        let Some((slot, &old)) = self.project().zone(id) else {
            return Err(SessionError::say(
                "Choose a sample that is still in the project.",
            ));
        };
        // In Slice mode the two sides of a cut are one handle. Do not
        // inadvertently trim layers that happen to use the same file.
        let cut = self.knob(slot, 2040) == Some(2.)
            && old.file == zone.file
            && old.keys == (old.root, old.root)
            && zone.keys == old.keys;
        if cut && (old.start != zone.start || old.end != zone.end) {
            let neighbours: Vec<_> = self
                .zones(slot)
                .filter_map(|(other, &current)| {
                    let mut next = current;
                    if next.file != old.file
                        || next.keys != (next.root, next.root)
                        || next.velocities != old.velocities
                    {
                        return None;
                    }
                    if next.root.checked_add(1) == Some(old.root)
                        && next.end == old.start
                        && old.start != zone.start
                    {
                        next.end = zone.start;
                    } else if old.root.checked_add(1) == Some(next.root)
                        && next.start == old.end
                        && old.end != zone.end
                    {
                        next.start = zone.end;
                    } else {
                        return None;
                    }
                    Some((other, next))
                })
                .collect();
            return Ok(self.core.editor.group("Move Slice", |e| {
                for (other, next) in neighbours {
                    e.change_zone(other, next)?;
                }
                e.change_zone(id, zone)
            })?);
        }
        Ok(self.core.editor.change_zone(id, zone)?)
    }
    pub fn remove_zone(&mut self, id: ZoneId) -> Result<(), SessionError> {
        Ok(self.core.editor.remove_zone(id)?)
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
        self.add_zone(slot, Zone::new(r.file, r.frames))
    }
    pub fn add_zone_from_file(
        &mut self,
        target: SampleTarget,
        path: &Path,
    ) -> Result<(), SessionError> {
        self.sounds.import(
            &mut self.core,
            Import {
                path: path.into(),
                track: None,
                at: 0,
                sample: Some(target),
            },
        )
    }
    pub fn map_zones(&mut self, slot: SlotId, first: u8) -> Result<(), SessionError> {
        let zones: Vec<_> = self.zones(slot).map(|(id, z)| (id, *z)).collect();
        if zones.is_empty() || zones.len() + usize::from(first) > 128 {
            return Err(SessionError::say(
                "Load samples and choose a starting key with room for all zones.",
            ));
        }
        Ok(self.core.editor.group("Map Samples", |e| {
            for (key, (id, mut z)) in (first..=127).zip(zones) {
                z.keys = (key, key);
                z.root = key;
                e.change_zone(id, z)?;
            }
            Ok(())
        })?)
    }
    pub fn play_pad(&mut self, slot: SlotId, key: u8, down: bool) -> Result<(), SessionError> {
        let track = self
            .project()
            .slot(slot)
            .ok_or_else(|| SessionError::say("Choose an instrument."))?
            .track;
        if down {
            if self.audition(Some(track)) {
                self.play_live(LiveEvent::NoteOn { key, velocity: 110 });
            }
        } else if self.audition(Some(track)) {
            self.play_live(LiveEvent::NoteOff { key });
            self.audition(None);
        }
        Ok(())
    }
    pub fn add_zone_from_region(
        &mut self,
        target: SampleTarget,
        clip: ClipId,
    ) -> Result<JobId, SessionError> {
        self.sample_region(clip, target, None)
    }
    pub fn slice_region(&mut self, clip: ClipId, at: SliceAt) -> Result<JobId, SessionError> {
        self.sample_region(clip, SampleTarget::New, Some(at))
    }
    fn sample_region(
        &mut self,
        id: ClipId,
        target: SampleTarget,
        at: Option<SliceAt>,
    ) -> Result<JobId, SessionError> {
        let c = self
            .project()
            .clip(id)
            .filter(|c| c.kind == TrackKind::Audio && !c.muted)
            .ok_or_else(|| SessionError::say("Select an unmuted audio region."))?;
        let piece = Piece {
            name: c.name.clone(),
            range: (c.start, c.start + c.length),
            tracks: vec![c.track],
            clips: [id].into(),
            path: None,
        };
        self.sounds.enqueue(
            &self.core,
            Request {
                pieces: vec![piece],
                render: RenderOptions::default(),
                format: moss_media::Format::Float32,
                skipped_muted: false,
                purpose: Purpose::Sample(target, at, id),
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
    z: Zone,
) -> Result<(TrackId, SlotId), SessionError> {
    Ok(core.editor.group("Load Sample", |e| {
        let pair = destination(e, target, name)?;
        e.add_zone(pair.1, z)?;
        Ok(pair)
    })?)
}

pub(super) fn finish(
    core: &mut Core,
    piece: &Piece,
    request: (SampleTarget, Option<SliceAt>, ClipId),
    recording: &NewRecording,
    hits: &[u64],
    result: &mut BounceResult,
) -> Result<(), SessionError> {
    let (target, at, id) = request;
    let zone = Zone::new(recording.file, recording.frames);
    result.recordings.push(zone.file);
    let Some(at) = at else {
        let (track, _) = put(core, target, &piece.name, zone)?;
        result.tracks.push(track);
        return Ok(());
    };
    let p = core.editor.project();
    let c = p
        .clip(id)
        .ok_or_else(|| SessionError::say("This region was removed. Select another region."))?;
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
    cuts.extend([start, end]);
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
    let (track, clip) = core.editor.group("Convert to New Sampler Track", |e| {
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
            e.add_zone(slot, slice)?;
            notes.push(NewNote {
                start: offset + w[0].0 - start,
                length: w[1].0 - w[0].0,
                key,
                velocity: 127,
            });
        }
        e.add_notes(source, &notes)?;
        if repeats_until > end {
            e.loop_clips(&[clip], moss_model::Loop::Until(repeats_until))?;
        }
        e.mute_clips(&[id], true)?;
        Ok((track, clip))
    })?;
    result.tracks.push(track);
    result.regions.push(clip);
    Ok(())
}
