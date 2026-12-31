//! Create and edit regions and recordings.

use std::collections::{BTreeMap, BTreeSet};

use super::midi_takes::NoteCopies;
use super::{Made, check_kind, check_range, finite, title};
use crate::conflicts::SPLIT;
use crate::playback::heard::{Heard, can_replace, same_sound};
use crate::project::takes::SEAM_MS;
use crate::project::value::{Birth, RecordingBirth};
use crate::{
    AudioSpan, Automated, Bend, Bpm, ChangeKind, Clip, ClipId, EditError, Editor, FadeType, Field,
    FileHash, Loop, MAX_CLIP_GAIN_DB, MAX_FADE_MS, MAX_TIME, NewControl, NewNote, NoteId, ObjectId,
    Placed, Placement, SourceId, SourceKind, Standing, TICKS_PER_QUARTER, TICKS_PER_SHOWN_TICK,
    Ticks, TrackId, TrackKind, Value, VersionId,
};

/// Where a clip should go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipTarget {
    pub clip: ClipId,
    pub track: TrackId,
    /// Of its left edge, on the timeline.
    pub start: Ticks,
}

/// A recorded or imported file that is in the `files` folder already.
#[derive(Clone, Debug, PartialEq)]
pub struct NewRecording {
    pub file: FileHash,
    /// Its length, counted at [`SAMPLE_RATE`](crate::SAMPLE_RATE).
    pub frames: u64,
    /// The frame that lies on beat zero of the source. It should be on a bar
    /// line, also if the recording began before or after it. It can lie outside
    /// of the file.
    pub beat_zero: i64,
    /// The tempo at which it was recorded; the tempo of the project if it is not
    /// known.
    pub bpm: Option<Bpm>,
    /// Whether it is stretched when the tempo changes.
    pub follow_tempo: bool,
}

const SELECT_TO_JOIN: &str =
    "Select at least two regions on each track, or one that repeats with Loop.";

/// No edit makes a clip shorter. Merging can.
pub(super) const SHORTEST: Ticks = TICKS_PER_SHOWN_TICK;

/// Whoever plays a note this much before a region means its beginning.
pub(crate) const A_LITTLE: Ticks = TICKS_PER_QUARTER / 4;

impl Editor {
    /// Adds an empty region. Its source begins on the bar line at or before
    /// `start`.
    pub fn add_midi_clip(
        &mut self,
        track: TrackId,
        start: Ticks,
        length: Ticks,
        name: &str,
    ) -> Result<ClipId, EditError> {
        self.edit(ChangeKind::Edit, "New MIDI Region", |editor| {
            editor.new_midi((track, track), start, length, name)
        })
    }

    /// On the first track, with the sound of the second.
    fn new_midi(
        &mut self,
        (track, sound_from): (TrackId, TrackId),
        start: Ticks,
        length: Ticks,
        name: &str,
    ) -> Result<ClipId, EditError> {
        check_range(start, length)?;
        let found = self.find_track(track)?;
        self.check_notes_track(found)?;
        if let Some(slot) = self.project.instrument(sound_from)
            && self.is_foreign(slot)
        {
            return Err(self.notes_locked(slot));
        }
        let name = match name {
            "" => found.name.clone(),
            name => name.to_owned(),
        };
        let bar = self.project.bars().at(start);
        let source = SourceId(self.new_id());
        let signature = (bar.signature.beats(), bar.signature.unit());
        let birth = Birth::Midi {
            copied_from: None,
            signature,
        };
        self.put(source, Field::BIRTH, birth);
        self.put(source, Field::LENGTH, start + length - bar.start);
        let placement = Placement {
            track,
            sound_from,
            source_tick: 0,
            at: bar.start,
            layer: self.layer_at(track, start, &[]),
        };
        let clip = self.new_clip(source, placement, &name);
        if start > bar.start {
            self.put(clip, Field::LEFT, start - bar.start);
        }
        Ok(clip)
    }

    pub(super) fn new_clip(
        &mut self,
        source: SourceId,
        placement: Placement,
        name: &str,
    ) -> ClipId {
        let clip = ClipId(self.new_id());
        self.put(clip, Field::BIRTH, Birth::Clip);
        self.put(clip, Field::SOURCE, Value::Object(source.0));
        self.put(clip, Field::PLACEMENT, placement);
        self.put(clip, Field::NAME, name);
        clip
    }

    /// What was dropped last lies on top, but only among clips that start
    /// together. Otherwise the one that starts later does.
    pub(super) fn layer_at(&self, track: TrackId, start: Ticks, moving: &[ClipId]) -> i64 {
        let others = (self.project.clips_on(track))
            .filter(|clip| clip.begins_at() == start && !moving.contains(&clip.id));
        others
            .map(|clip| clip.layer.saturating_add(1))
            .max()
            .unwrap_or(0)
    }

    /// The layer and [`Field::LAYER_OFFSET`] of regions that are put down in one edit. They
    /// lie on top of what is there already, and among themselves as they lay before.
    fn spots(&self, targets: &[ClipTarget], moving: bool) -> Result<Vec<(i64, Ticks)>, EditError> {
        let clips = targets.iter().map(|target| self.find_clip(target.clip));
        let clips = clips.collect::<Result<Vec<_>, _>>()?;
        let shift = |i: usize| targets[i].start - clips[i].start;
        let mut groups = BTreeMap::new();
        for (i, (clip, target)) in clips.iter().zip(targets).enumerate() {
            check_range(target.start, clip.length)?;
            let group = groups.entry((clip.track, target.track, shift(i)));
            group.or_insert_with(Vec::new).push(i);
        }
        // What was asked for first is put down first.
        let mut groups: Vec<_> = groups.into_values().collect();
        groups.sort_by_key(|group| group[0]);
        let mut spots = vec![(0, 0); clips.len()];
        // Find the top of every destination stack in one pass.
        let moved: BTreeSet<_> = targets.iter().filter(|_| moving).map(|t| t.clip).collect();
        let mut highest = BTreeMap::new();
        for clip in self.project.clips().filter(|c| !moved.contains(&c.id)) {
            let next = clip.layer.saturating_add(1);
            highest
                .entry((clip.track, clip.begins_at()))
                .and_modify(|layer: &mut i64| *layer = (*layer).max(next))
                .or_insert(next);
        }
        for mut group in groups {
            // Repeats behind a cut begin anew, unless what they lie under comes along.
            if group.iter().any(|&i| clips[i].layer_offset != 0) {
                group.sort_by_key(|&i| clips[i].start);
                let mut end = 0;
                for (n, &i) in group.iter().enumerate() {
                    let clip = &clips[i];
                    let next = group.get(n + 1).map(|&j| &clips[j]);
                    if clip.start < end || next.is_some_and(|c| c.start < clip.repeats_until) {
                        spots[i].1 = clip.layer_offset;
                    }
                    end = end.max(clip.repeats_until);
                }
            }
            group.sort_by_key(|&i| clips[i].height());
            for &i in &group {
                let offset = spots[i].1;
                let begins = targets[i].start - offset;
                let layer = highest.entry((targets[i].track, begins)).or_insert(0);
                spots[i] = (*layer, offset);
                *layer = layer.saturating_add(1);
            }
        }
        Ok(spots)
    }

    /// The layer of what lies behind a cut through an audio region. It begins there now,
    /// and so can others: what began there before was heard instead of it, and others of
    /// the stack may be cut at the same place. So it goes under them.
    pub(super) fn layer_behind(&self, clip: &Clip, cut: Ticks) -> i64 {
        if clip.kind != TrackKind::Audio {
            return clip.layer;
        }
        let (mut lowest, mut above, mut is_alone) = (None, 0, true);
        for other in self.project.clips_on(clip.track) {
            if other.id == clip.id || other.begins_at() > cut || other.repeats_until <= cut {
                continue;
            }
            is_alone = false;
            if other.begins_at() == cut {
                lowest = Some(lowest.map_or(other.layer, |layer: i64| layer.min(other.layer)));
            } else if other.height() > clip.height() {
                above += 1;
            }
        }
        match is_alone {
            true => clip.layer,
            false => lowest.map_or(0, |layer| layer.saturating_sub(1)) - above,
        }
    }

    /// The layer offset and the layer of that part. A layer only breaks ties: starting
    /// anew would bring the part above an uncut recording that already covers it.
    pub(super) fn height_behind(&self, clip: &Clip, cut: Ticks) -> (Option<Ticks>, i64) {
        let covered = clip.kind == TrackKind::Audio
            && self.project.clips_on(clip.track).any(|c| {
                c.begins_at() < cut && c.repeats_until > cut && c.height() > clip.height()
            });
        match covered {
            true => (Some(cut - clip.begins_at()), clip.layer),
            false => (None, self.layer_behind(clip, cut)),
        }
    }

    /// Adds what was played between `start` and `end`, in time of the project.
    /// The region `into` grows to fit unless it loops. Without one, a new
    /// region from bar line to bar line is made. What was played
    /// before the source of `into` begins gets a new region, too. Returns the regions
    /// that have it.
    pub fn record_midi(
        &mut self,
        track: TrackId,
        into: Option<ClipId>,
        start: Ticks,
        end: Ticks,
        notes: &[NewNote],
        controls: &[NewControl],
    ) -> Result<Vec<ClipId>, EditError> {
        self.edit(ChangeKind::Edit, "Record", |editor| {
            let Some(into) = into else {
                let clip = editor.new_bars((track, track), start, end)?;
                return Ok(vec![
                    editor.fill_clip(clip, end, notes, controls, SHORTEST)?,
                ]);
            };
            let mut clips = Vec::new();
            let clip = editor.find_clip(into)?;
            let zero = clip.to_timeline(0);
            let is_early = |note: &NewNote| zero > 0 && note.start < zero - A_LITTLE;
            let (early, notes): (Vec<_>, Vec<_>) = notes.iter().copied().partition(is_early);
            if let Some(first) = early.iter().map(|note| note.start).min() {
                let controls: Vec<_> = (controls.iter().copied())
                    .filter(|control| control.tick < zero)
                    .collect();
                let before = editor.new_bars((clip.track, clip.sound_from), first, zero)?;
                clips.push(editor.fill_clip(before, zero, &early, &controls, SHORTEST)?);
            }
            editor.fill_clip(into, end, &notes, controls, SHORTEST)?;
            if !(notes.is_empty() && controls.is_empty()) {
                clips.push(into);
            }
            Ok(clips)
        })
    }

    /// A new region over all bars between two times.
    pub(super) fn new_bars(
        &mut self,
        tracks: (TrackId, TrackId),
        start: Ticks,
        end: Ticks,
    ) -> Result<ClipId, EditError> {
        let bars = self.project.bars();
        let start = bars.at(start).start;
        let last = bars.at((end - 1).max(start));
        let clip = self.new_midi(tracks, start, last.end - start, "")?;
        self.settle();
        Ok(clip)
    }

    /// Adds notes and controllers with times of the project, up to `end`.
    pub(super) fn fill_clip(
        &mut self,
        clip: ClipId,
        end: Ticks,
        notes: &[NewNote],
        controls: &[NewControl],
        shortest: Ticks,
    ) -> Result<ClipId, EditError> {
        let first = notes.iter().map(|note| note.start);
        let first = first.chain(controls.iter().map(|control| control.tick));
        let clip = self.fit_edges(clip, first.min(), end)?;
        let (notes, controls) = in_source_time(&clip, notes, controls, shortest);
        for note in &notes {
            self.put_note(clip.source, note)?;
        }
        for control in &controls {
            self.put_control(clip.source, control)?;
        }
        Ok(clip.id)
    }

    /// Pulls out the edges of a region for what is recorded from `first` to `end`.
    pub(super) fn fit_edges(
        &mut self,
        clip: ClipId,
        first: Option<Ticks>,
        end: Ticks,
    ) -> Result<Clip, EditError> {
        let mut clip = self.find_clip(clip)?;
        self.check_notes_track(self.find_track(clip.track)?)?;
        self.check_notes(clip.source)?;
        if clip.looped == Loop::Off && end > clip.end() {
            check_range(clip.start, end - clip.start)?;
            let end = clip.to_source(end);
            match clip.is_open_ended {
                true => self.put(clip.source, Field::LENGTH, end),
                false => self.put(clip.id, Field::RIGHT, end),
            }
        }
        if let Some(first) = first
            && clip.looped == Loop::Off
            && first < clip.start
            && clip.source_start > 0
        {
            self.put(clip.id, Field::LEFT, clip.to_source(first).max(0));
            self.settle();
            clip = self.find_clip(clip.id)?;
        }
        Ok(clip)
    }

    /// Adds a recording, with its beat zero at `at` on the timeline. What lies
    /// before `from` is hidden and can be pulled out at the left edge.
    pub fn add_recording(
        &mut self,
        track: TrackId,
        recording: NewRecording,
        at: Ticks,
        from: Ticks,
        name: &str,
    ) -> Result<ClipId, EditError> {
        let bpm = recording
            .bpm
            .unwrap_or_else(|| self.project.tempo().bpm_at(at as f64));
        self.add_recording_with_tempo(track, recording, at, from, name, &bpm.into())
    }

    pub fn add_recording_with_tempo(
        &mut self,
        track: TrackId,
        recording: NewRecording,
        at: Ticks,
        from: Ticks,
        name: &str,
        tempo: &crate::TempoMap,
    ) -> Result<ClipId, EditError> {
        self.edit(ChangeKind::Edit, "Add Audio", |editor| {
            check_kind(editor.find_track(track)?, TrackKind::Audio)?;
            if recording.frames == 0 {
                return Err(EditError::OutOfRange("the recording is empty"));
            }
            if !(0..MAX_TIME).contains(&from) || !(-MAX_TIME..MAX_TIME).contains(&at) {
                return Err(EditError::OutOfRange(
                    "audio cannot lie outside of the project",
                ));
            }
            let source = editor.recording_source(&recording, tempo);
            let placement = Placement {
                track,
                sound_from: track,
                source_tick: 0,
                at,
                layer: editor.layer_at(track, from.max(at), &[]),
            };
            let clip = editor.new_clip(source, placement, name);
            editor.put(clip, Field::FOLLOW_TEMPO, recording.follow_tempo);
            if from == at && recording.beat_zero > 0 {
                // What lies before can have another tempo here, and to reckon through that
                // would round.
                editor.put(clip, Field::LEFT, placement.source_tick);
            }
            editor.settle();
            let shown = editor.find_clip(clip)?;
            if from >= shown.end() {
                return Err(EditError::OutOfRange(
                    "the recording ends before it can be heard",
                ));
            }
            editor.cut_left(&shown, shown.to_source(from.max(shown.start)));
            Ok(clip)
        })
    }

    fn recording_source(&mut self, recording: &NewRecording, tempo: &crate::TempoMap) -> SourceId {
        let source = SourceId(self.new_id());
        let birth = RecordingBirth {
            file: recording.file,
            frames: recording.frames,
            beat_zero: recording.beat_zero,
            bpm: tempo.first().get(),
            author: self.me,
        };
        self.put(source, Field::BIRTH, Birth::Recording(Box::new(birth)));
        self.put_tempo(source, tempo);
        source
    }

    // ---- moving and copying ----------------------------------------------

    /// Moves regions, also to other tracks. Notes take the sound of the new
    /// track when it has one, see [`Self::sound_after`].
    pub fn move_clips(&mut self, targets: &[ClipTarget]) -> Result<(), EditError> {
        let label = title(targets.len(), "Move Region", "Move {n} Regions");
        self.edit(ChangeKind::Edit, &label, |editor| {
            let mut targets = targets.to_vec();
            for target in &targets {
                editor.find_clip(target.clip)?;
            }
            targets.retain(|target| {
                let clip = editor.project.clip(target.clip);
                clip.is_some_and(|c| (c.track, c.start) != (target.track, target.start))
            });
            let spots = editor.spots(&targets, true)?;
            let (mut taken, mut given) = (Vec::new(), Vec::new());
            for (target, spot) in targets.iter().zip(spots) {
                let clip = editor.find_clip(target.clip)?;
                let sound = match target.track == clip.track {
                    true => clip.sound_from,
                    false => editor.sound_after(&clip, target.track, None),
                };
                if sound != clip.sound_from
                    && clip.kind == TrackKind::Instrument
                    && let Some(slot) = editor.project.instrument(sound)
                {
                    match editor.is_foreign(slot) {
                        true => given.push(clip.id),
                        false => taken.push(clip.id),
                    }
                }
                editor.place(&clip, clip.id, target, sound, spot)?;
            }
            editor.part_notes(&taken, true)?;
            editor.part_notes(&given, false)
        })
    }

    /// Whoever plays notes decides about them. So a region that another instrument
    /// plays now gets notes of its own if somebody else plays the same ones elsewhere,
    /// or, without `from_others`, if I do. Even an alias from an empty track can share
    /// them. Check all the placements after the move, once for the whole block.
    fn part_notes(&mut self, clips: &[ClipId], from_others: bool) -> Result<(), EditError> {
        if clips.is_empty() {
            return Ok(());
        }
        self.settle();
        // Regions with the same takes can play different ones, and choose others.
        let folder = |c: &Clip| c.chosen.map(|chosen| chosen.folder);
        let (mut played, mut folders) = (BTreeSet::new(), BTreeSet::new());
        for c in self.project.clips() {
            if self.plays_for_others(c.sound_from) == from_others {
                played.extend(self.project.sources_of(c));
                folders.extend(folder(c));
            }
        }
        let shared: Vec<_> = { self.find_clips(clips)?.into_iter() }
            .filter(|c| {
                self.project.sources_of(c).any(|s| played.contains(&s))
                    || folder(c).is_some_and(|f| folders.contains(&f))
            })
            .collect();
        self.detach(&shared)
    }

    /// Only a drag uses the local overlap preference. Pasting and recording
    /// have their own rules.
    pub fn drag_regions(
        &mut self,
        targets: &[ClipTarget],
        copy: bool,
        alias: bool,
        mode: crate::DragMode,
    ) -> Result<Vec<ClipId>, EditError> {
        self.drop_at(targets, copy, alias, mode, None)
            .map(|(ids, _)| ids)
    }

    /// Like [`Self::drag_regions`], taking the track automation along before
    /// the overlap preference cuts any regions.
    pub fn drag_regions_with_automation(
        &mut self,
        targets: &[ClipTarget],
        copy: bool,
        alias: bool,
        mode: crate::DragMode,
        standing: &Standing,
    ) -> Result<(Vec<ClipId>, Vec<Automated>), EditError> {
        self.drop_at(targets, copy, alias, mode, Some(standing))
    }

    fn drop_at(
        &mut self,
        targets: &[ClipTarget],
        copy: bool,
        alias: bool,
        mode: crate::DragMode,
        standing: Option<&Standing>,
    ) -> Result<(Vec<ClipId>, Vec<Automated>), EditError> {
        let label = match copy {
            true => title(targets.len(), "Copy Region", "Copy {n} Regions"),
            false => title(targets.len(), "Move Region", "Move {n} Regions"),
        };
        self.group(&label, |e| {
            e.settle();
            let saved = standing.map(|standing| {
                let clips = targets.iter().map(|t| t.clip).collect::<Vec<_>>();
                (e.project.region_automation(&clips), standing)
            });
            // Moving the incoming region can break a crossing before the
            // outgoing region is cut. Remember what actually played.
            let crossings = if mode == crate::DragMode::Overlap {
                BTreeMap::new()
            } else {
                let tracks = targets.iter().map(|t| t.track);
                e.project.crossing_lengths(tracks, |_| true)
            };
            let ids = if copy {
                e.copy_clips(targets, alias)?
            } else {
                e.move_clips(targets)?;
                targets.iter().map(|t| t.clip).collect()
            };
            let skipped = if let Some((saved, standing)) = saved {
                let placed = targets
                    .iter()
                    .zip(&ids)
                    .map(|(t, &id)| (t.clip, id))
                    .collect::<Vec<_>>();
                e.carry_automation(&saved, &placed, !copy, standing)?
            } else {
                Vec::new()
            };
            e.drop_regions(&ids, &BTreeSet::new(), mode, &crossings)?;
            Ok((ids, skipped))
        })
    }

    /// Cuts what lies under copies that were made in several rounds, as if each round
    /// had been put there after the one before. All copies are there already, because a
    /// round can cut its own original.
    pub fn drop_rounds(
        &mut self,
        rounds: &[Vec<ClipId>],
        mode: crate::DragMode,
    ) -> Result<(), EditError> {
        self.group("Copy Regions", |e| {
            let mut waiting: BTreeSet<_> = rounds.iter().flatten().copied().collect();
            for round in rounds {
                let tracks: Vec<_> = e.find_clips(round)?.iter().map(|c| c.track).collect();
                let crossings =
                    (e.project).crossing_lengths(tracks.into_iter(), |c| !waiting.contains(&c.id));
                for id in round {
                    waiting.remove(id);
                }
                e.drop_regions(round, &waiting, mode, &crossings)?;
            }
            Ok(())
        })
    }

    /// What lies under these regions gives way, except for those that are `waiting`.
    fn drop_regions(
        &mut self,
        ids: &[ClipId],
        waiting: &BTreeSet<ClipId>,
        mode: crate::DragMode,
        crossings: &BTreeMap<ClipId, f64>,
    ) -> Result<(), EditError> {
        if mode == crate::DragMode::Overlap {
            return Ok(());
        }
        let mut moved = self.find_clips(ids)?;
        moved.sort_by_key(|c| (c.start, c.id));
        let moved_ids: BTreeSet<_> = ids.iter().copied().collect();
        let mut by_track: BTreeMap<_, Vec<_>> = BTreeMap::new();
        if mode == crate::DragMode::XFade {
            for clip in moved.iter().filter(|c| !c.muted) {
                by_track.entry(clip.track).or_default().push(clip);
            }
        }
        // Inner edges are decided by the drop, even after a crossfade moves one.
        let audible: BTreeMap<_, _> = by_track
            .into_iter()
            .map(|(track, clips)| (track, Placed::in_time(clips)))
            .collect();
        let gives_way = |c: &&Placed| !moved_ids.contains(&c.id) && !waiting.contains(&c.id);
        // A stack of dropped regions would otherwise turn up in every search.
        let mut before_cut = (moved.len() > 1).then(BTreeMap::new);
        for clip in &moved {
            let lane = self.project.placed_on(clip.track);
            let lane = match &mut before_cut {
                Some(lanes) => lanes
                    .entry(clip.track)
                    .or_insert_with(|| {
                        let mut through = 0;
                        Placed::between(lane, 0, MAX_TIME)
                            .filter(gives_way)
                            .map(|placed| {
                                through = through.max(placed.end);
                                Placed { through, ..*placed }
                            })
                            .collect::<Vec<_>>()
                    })
                    .as_slice(),
                None => lane,
            };
            let others = Placed::between(lane, clip.start, clip.repeats_until)
                .filter(gives_way)
                .map(|c| self.find_clip(c.id))
                .collect::<Result<Vec<_>, _>>()?;
            if others.is_empty() {
                continue;
            }
            // A cut can leave new pieces or change where loops end, even on another track.
            before_cut = None;
            let moving = audible.get(&clip.track).map_or(&[][..], Vec::as_slice);
            self.trim_overlaps(clip, moving, others, mode, crossings)?;
        }
        Ok(())
    }

    fn trim_overlaps(
        &mut self,
        moved: &Clip,
        moving: &[Placed],
        mut others: Vec<Clip>,
        mode: crate::DragMode,
        crossings: &BTreeMap<ClipId, f64>,
    ) -> Result<(), EditError> {
        // Only the outer edges of the dropped block can meet another
        // recording. Choose both partners before cutting either edge.
        let partner = |tick| {
            let covers = |c: &Clip| !c.muted && c.start <= tick && tick < c.repeats_until;
            if Placed::between(moving, tick, tick + 1).next().is_some() {
                return None;
            }
            others
                .iter()
                .filter(|c| covers(c))
                .max_by_key(|c| c.height())
        };
        if mode == crate::DragMode::XFade
            && moved.kind == TrackKind::Audio
            && !moved.muted
            && moved.looped == Loop::Off
        {
            if let Some(a) = partner(moved.start - 1)
                && a.looped == Loop::Off
                && a.end() < moved.end()
                && a.end() - moved.start >= 2
            {
                self.cross_overlap(a, moved)?;
            }
            if let Some(b) = partner(moved.end())
                && b.looped == Loop::Off
                && moved.end() - b.start >= 2
            {
                let a = self.find_clip(moved.id)?;
                if a.start < b.start {
                    self.cross_overlap(&a, b)?;
                }
            }
        }
        let moved = self.find_clip(moved.id)?;
        // What is cut at the same place goes under what is there already.
        others.sort_by_key(|c| std::cmp::Reverse(c.height()));
        for other in others {
            let c = self.find_clip(other.id)?;
            let from = c.start.max(moved.start);
            let to = c.repeats_until.min(moved.repeats_until);
            if from < to {
                self.uncover(&c, from, to, crossings.contains_key(&c.id))?;
            }
        }
        Ok(())
    }

    fn cross_overlap(&mut self, a: &Clip, b: &Clip) -> Result<(), EditError> {
        let (from, to) = (b.start, a.end());
        // A tempo change can put half the milliseconds far from half the beats.
        let tempo = self.project.tempo();
        let frames = tempo.frames_between(from, to);
        let offset = tempo.after_frames(from, frames * 0.5).round() as Ticks;
        let mid = (from + offset).clamp(from + 1, to - 1);
        self.uncover(a, mid, to, false)?;
        self.uncover(b, from, mid, false)?;
        let join = self.find_clip(a.id)?.end();
        if join != self.find_clip(b.id)?.start {
            self.move_clips(&[ClipTarget {
                clip: b.id,
                track: b.track,
                start: join,
            }])?;
        }
        self.set_fade_length(&[a.id], false, frames * 1000. / crate::SAMPLE_RATE)?;
        self.set_fade_curve(&[a.id], false, 0)?;
        self.set_fade_type(&[a.id], crate::FadeType::EqP)
    }

    /// Puts the clip `to`, which looks like `clip`, at `target`.
    fn place(
        &mut self,
        clip: &Clip,
        to: ClipId,
        target: &ClipTarget,
        sound_from: TrackId,
        (layer, layer_offset): (i64, Ticks),
    ) -> Result<(), EditError> {
        let destination = self.find_track(target.track)?;
        match clip.kind {
            TrackKind::Instrument => self.check_notes_track(destination)?,
            kind => check_kind(destination, kind)?,
        }
        let reversed = clip.reverse
            && clip.chosen.is_none()
            && crate::FlexMode::allows_reverse(destination.flex);
        let placement = Placement {
            track: target.track,
            sound_from,
            at: target.start,
            layer,
            ..clip.placement_for(reversed)
        };
        self.put(to, Field::PLACEMENT, placement);
        let changes_instrument = clip.pinned.is_some()
            && sound_from != clip.sound_from
            && self.project.instrument(sound_from).is_some();
        // A main track has no version, and does not show one that a friend has chosen meanwhile.
        // It must not come back on another instrument.
        let is_on_main = self.is_main_track(target.track) || self.is_main_track(clip.track);
        let is_kept = || self.document.value(to.0, Field::VERSION) != &Value::Unset;
        if changes_instrument || is_on_main && is_kept() {
            self.put(to, Field::VERSION, Value::Unset);
        }
        let layer_offset = (layer_offset != 0).then_some(layer_offset);
        self.put(to, Field::LAYER_OFFSET, layer_offset);
        // What lay before the start of the project must not come out now.
        if clip.reversed {
            let right = self
                .document
                .record(to.0)
                .and_then(|record| record.integer(Field::RIGHT))
                .or_else(|| self.project.limits(clip).map(|(_, end)| end));
            if right != Some(clip.source_end) {
                self.put(to, Field::RIGHT, clip.source_end);
            }
        } else if self.written_left(clip, to) != clip.source_start {
            self.put(to, Field::LEFT, clip.source_start);
        }
        self.keep_loop_edge(clip, to, clip.looped);
        if let Loop::Until(until) = clip.looped {
            let until = until.saturating_add(target.start - clip.start);
            self.put(to, Field::LOOP, Value::Loop(Loop::Until(until)));
        }
        Ok(())
    }

    /// A destination instrument plays the notes whoever made the edit.
    /// Aliases keep the instrument that locks their shared notes.
    fn sound_after(
        &self,
        clip: &Clip,
        track: TrackId,
        aliases: Option<&BTreeMap<SourceId, TrackId>>,
    ) -> TrackId {
        // No instrument goes with a region to a main track or from there, whoever plays another
        // alias of its notes.
        let is_on_main = self.is_main_track(track) || self.is_main_track(clip.track);
        if clip.kind != TrackKind::Instrument || is_on_main {
            return track;
        }
        let instrument = self.project.instrument(track);
        let is_foreign = instrument.is_some_and(|slot| self.is_foreign(slot));
        if let Some(&player) = aliases.and_then(|map| map.get(&clip.source))
            && instrument.is_some()
            && !self.project.has_rendered_instrument(clip.sound_from)
            && (is_foreign || self.plays_for_others(player))
        {
            return player;
        }
        if aliases.is_none() && instrument.is_some() {
            return track;
        }
        let keeps = match is_foreign {
            true => self.project.has_rendered_instrument(clip.sound_from),
            false => self.plays_for_others(clip.sound_from),
        };
        if keeps { clip.sound_from } else { track }
    }

    /// Whether the instrument of this track is somebody else's.
    fn plays_for_others(&self, track: TrackId) -> bool {
        let instrument = self.project.instrument(track);
        instrument.is_some_and(|slot| self.is_foreign(slot))
    }

    /// Copies regions. A copy has notes of its own. An alias, made with Option
    /// and Shift, shows the same notes and changes with them. Returns the new
    /// clips in the same order.
    pub fn copy_clips(
        &mut self,
        targets: &[ClipTarget],
        alias: bool,
    ) -> Result<Vec<ClipId>, EditError> {
        let label = match alias {
            true => title(
                targets.len(),
                "Make Alias of Region",
                "Make Alias of {n} Regions",
            ),
            false => title(targets.len(), "Copy Region", "Copy {n} Regions"),
        };
        self.edit(ChangeKind::Edit, &label, |editor| {
            // Two halves of one source stay halves of one source.
            let mut notes = NoteCopies::default();
            let mut comps = BTreeMap::new();
            let mut copies = Vec::new();
            let spots = editor.spots(targets, false)?;
            // An alias can be on an empty track. Its notes still belong to the
            // plug-in that plays the original, whichever person makes this copy.
            let mut players = BTreeMap::new();
            if alias {
                for c in editor.project.clips() {
                    if editor.project.has_rendered_instrument(c.sound_from) {
                        players.entry(c.source).or_insert(c.sound_from);
                    }
                }
            }
            for (target, spot) in targets.iter().zip(spots) {
                let clip = editor.find_clip(target.clip)?;
                // Give both collaborators the same source for their first
                // concurrent edits of a copied melody.
                let melody = clip.kind == TrackKind::Instrument
                    || clip.chosen.is_none()
                        && editor.find_track(target.track)?.flex == Some(crate::FlexMode::Pitch);
                let source = if !alias && melody {
                    editor.copy_of_source(clip.source, &mut notes.sources)?
                } else {
                    clip.source
                };
                let copy = ClipId(editor.new_id());
                editor.put(copy, Field::BIRTH, Birth::Clip);
                editor.put(copy, Field::SOURCE, Value::Object(source.0));
                let skipped = [Field::BIRTH, Field::SOURCE, Field::PLACEMENT];
                editor.copy_values(clip.id.0, copy.0, &skipped);
                if !alias && clip.kind == TrackKind::Instrument {
                    editor.own_notes(&clip, copy, &mut notes)?;
                } else if !alias {
                    editor.own_comp(&clip, copy, &mut comps);
                }
                let sound = match alias && target.track == clip.track {
                    true => clip.sound_from,
                    false => editor.sound_after(&clip, target.track, alias.then_some(&players)),
                };
                editor.place(&clip, copy, target, sound, spot)?;
                copies.push(copy);
            }
            Ok(copies)
        })
    }

    pub(super) fn copy_of_source(
        &mut self,
        source: SourceId,
        copies: &mut BTreeMap<SourceId, SourceId>,
    ) -> Result<SourceId, EditError> {
        if let Some(copy) = copies.get(&source) {
            return Ok(*copy);
        }
        let SourceKind::Midi { signature, .. } = self.find_source(source)?.kind else {
            let copy = self.copy_of_recording(source)?;
            self.copy_markers(copy, &self.project.flex(source));
            copies.insert(source, copy);
            return Ok(copy);
        };
        let copy = SourceId(self.new_id());
        let birth = Birth::Midi {
            copied_from: Some(source),
            signature: (signature.beats(), signature.unit()),
        };
        self.put(copy, Field::BIRTH, birth);
        self.copy_values(source.0, copy.0, &[Field::BIRTH]);
        let notes = self.project.notes(source);
        let controls = self.project.controls(source);
        self.copy_events(copy, &notes, &controls)?;
        copies.insert(source, copy);
        Ok(copy)
    }

    /// Gives regions notes of their own, so that they no longer change with
    /// their aliases: "Convert Alias to a Region Copy".
    pub fn make_independent(&mut self, clips: &[ClipId]) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Convert Alias to Region Copy", |editor| {
            let clips = editor.find_clips(clips)?;
            editor.detach(&clips)
        })
    }

    fn detach(&mut self, clips: &[Clip]) -> Result<(), EditError> {
        let mut copies = NoteCopies::default();
        for clip in clips {
            if clip.kind == TrackKind::Instrument {
                self.keep_loop_edge(clip, clip.id, clip.looped);
                self.own_notes(clip, clip.id, &mut copies)?;
            }
        }
        Ok(())
    }

    pub fn delete_clips(&mut self, clips: &[ClipId]) -> Result<(), EditError> {
        let label = title(clips.len(), "Delete Region", "Delete {n} Regions");
        self.group(&label, |editor| {
            let gone = editor.find_clips(clips)?;
            editor.change_clips(&label, clips, |_| (Field::DELETED, true.into()))?;
            editor.drop_copied_comps(&gone);
            Ok(())
        })
    }

    // ---- cutting and joining ---------------------------------------------

    /// Moves the left edges to these times of the timeline, as far as there is
    /// sound. The content stays where it is.
    pub fn trim_left(&mut self, edges: &[(ClipId, Ticks)]) -> Result<(), EditError> {
        let label = title(edges.len(), "Trim Region", "Trim {n} Regions");
        self.edit(ChangeKind::Edit, &label, |editor| {
            for (id, tick) in edges {
                let clip = editor.find_clip(*id)?;
                let wanted = clip.to_source((*tick).clamp(0, MAX_TIME));
                if clip.reversed {
                    let low = clip.source_start + SHORTEST;
                    let end = wanted.clamp(low, editor.find_limits(&clip)?.1.max(low));
                    if end != clip.source_end {
                        editor.put(clip.id, Field::RIGHT, end);
                        editor.begin_anew(&clip);
                    }
                    continue;
                }
                let first = match clip.kind {
                    TrackKind::Instrument => -MAX_TIME,
                    _ => editor.find_limits(&clip)?.0,
                };
                let latest = clip.source_end - SHORTEST;
                let cut = wanted.clamp(first.min(latest), latest);
                if cut != clip.source_start {
                    editor.cut_left(&clip, cut);
                }
            }
            Ok(())
        })
    }

    /// Makes the clip begin at this time of its source.
    pub(super) fn cut_left(&mut self, clip: &Clip, source_tick: Ticks) {
        if source_tick == self.written_left(clip, clip.id) {
            return;
        }
        self.put(clip.id, Field::LEFT, source_tick);
        self.begin_anew(clip);
        // Audio that does not follow the tempo would move away from the cut when
        // the tempo changes, so the cut becomes the point that stays.
        if clip.kind == TrackKind::Audio && (!clip.follow_tempo || clip.stretch != 1.) {
            self.pin(clip, clip.id, source_tick);
        }
    }

    /// Whoever pulls at the left edge says where the region begins, also if it was a part
    /// of something else before.
    fn begin_anew(&mut self, clip: &Clip) {
        if clip.layer_offset != 0 {
            self.put(clip.id, Field::LAYER_OFFSET, Value::Unset);
        }
    }

    /// The left edge of `to`, which looks like `clip`, as it is written. The
    /// project shows a later one where that lies before its start.
    pub(super) fn written_left(&self, clip: &Clip, to: ClipId) -> Ticks {
        let record = self.document.record(to.0);
        let written = record.and_then(|record| record.integer(Field::LEFT));
        let limits = || self.project.limits(clip);
        written.unwrap_or_else(|| limits().map_or(clip.source_start, |(start, _)| start))
    }

    /// Ties the clip `to` to the timeline at `source_tick`, where it is now.
    pub(crate) fn pin(&mut self, clip: &Clip, to: ClipId, source_tick: Ticks) {
        let placement = Placement {
            source_tick,
            at: clip.to_timeline(source_tick),
            ..clip.placement()
        };
        self.put(to, Field::PLACEMENT, placement);
    }

    /// Moves the right edges to these times of the timeline, as far as there is
    /// sound.
    pub fn trim_right(&mut self, edges: &[(ClipId, Ticks)]) -> Result<(), EditError> {
        let label = title(edges.len(), "Trim Region", "Trim {n} Regions");
        self.edit(ChangeKind::Edit, &label, |editor| {
            for (id, tick) in edges {
                let clip = editor.find_clip(*id)?;
                let wanted = clip.to_source((*tick).clamp(0, MAX_TIME));
                if clip.reversed {
                    let high = clip.source_end - SHORTEST;
                    let start = wanted.clamp(editor.find_limits(&clip)?.0.min(high), high);
                    if start != clip.source_start {
                        editor.put(clip.id, Field::LEFT, start);
                    }
                    continue;
                }
                let last = match clip.kind {
                    TrackKind::Instrument => MAX_TIME,
                    _ => editor.find_limits(&clip)?.1,
                };
                let earliest = clip.source_start + SHORTEST;
                let end = wanted.clamp(earliest, last.max(earliest));
                if end != clip.source_end {
                    editor.put(clip.id, Field::RIGHT, end);
                }
            }
            Ok(())
        })
    }

    /// Splits those of the regions that lie under `at`, in one step. Returns the
    /// right halves. Both halves show the same source, so no note is changed.
    pub fn split_clips(&mut self, clips: &[ClipId], at: Ticks) -> Result<Vec<ClipId>, EditError> {
        let clips = self.find_clips(clips)?.into_iter();
        let clips = clips.filter(|clip| clip.can_split_at(at));
        let cuts = clips.map(|clip| (clip.to_source(at), clip));
        self.split_in_source(cuts.map(|(cut, clip)| (clip, cut)).collect())
    }

    /// The same at a time of the source of each region.
    pub(crate) fn split_in_source(
        &mut self,
        cuts: Vec<(Clip, Ticks)>,
    ) -> Result<Vec<ClipId>, EditError> {
        self.edit(ChangeKind::Edit, SPLIT, |editor| {
            if cuts.is_empty() {
                return Err(EditError::Impossible(
                    "no selected region lies under the playhead",
                ));
            }
            let halves = cuts.iter().map(|(clip, cut)| editor.cut_in_two(clip, *cut));
            let halves: Vec<_> = halves.collect();
            editor.settle();
            for clip in cuts.iter().map(|(clip, _)| clip.id).chain(halves.clone()) {
                editor.put_fallback(clip)?;
            }
            Ok(halves)
        })
    }

    /// Splits a region at a time of its source. Returns the part on the right.
    pub(super) fn cut_in_two(&mut self, clip: &Clip, cut: Ticks) -> ClipId {
        let parents = [clip.id.0];
        let right = self.bear_once(Made::HalfOfRegion, &parents, cut as u64, Birth::Clip);
        let right = ClipId(right);
        let skipped = [
            Field::BIRTH,
            Field::DELETED,
            Field::LEFT,
            Field::FADE_IN,
            Field::FADE_IN_CURVE,
            Field::FADE_IN_BEFORE,
        ];
        self.copy_values(clip.id.0, right.0, &skipped);
        self.keep_loop_edge(clip, right, clip.looped);
        let at = clip.edge_at(cut);
        let (offset, layer) = self.height_behind(clip, at);
        self.put(right, Field::LAYER_OFFSET, offset);
        if clip.reversed {
            self.put(right, Field::LEFT, clip.source_start);
            self.put(right, Field::RIGHT, cut);
            self.put(
                right,
                Field::PLACEMENT,
                Placement {
                    at: clip.edge_at(cut),
                    source_tick: cut,
                    layer,
                    ..clip.placement()
                },
            );
            self.put(clip.id, Field::LEFT, cut);
        } else {
            self.put(right, Field::LEFT, cut);
            if clip.kind == TrackKind::Audio && (!clip.follow_tempo || clip.stretch != 1.) {
                let placement = Placement {
                    source_tick: cut,
                    at: clip.edge_at(cut),
                    layer,
                    ..clip.placement()
                };
                self.put(right, Field::PLACEMENT, placement);
            } else if layer != clip.layer {
                let placement = Placement {
                    layer,
                    ..clip.placement()
                };
                self.put(right, Field::PLACEMENT, placement);
            }
            self.put(clip.id, Field::RIGHT, cut);
        }
        for field in [
            Field::FADE_OUT,
            Field::FADE_OUT_CURVE,
            Field::FADE_TYPE,
            Field::COMP_SEAM,
            Field::CROSS_LENGTH,
            Field::FADE_OUT_AFTER,
        ] {
            self.put(clip.id, field, Value::Unset);
        }
        // What repeats is the second half, as in Logic Pro.
        self.put(clip.id, Field::LOOP, Value::Unset);
        right
    }

    /// At least two on one track, in the order of time, or one that repeats.
    fn clips_to_join(&self, ids: &[ClipId]) -> Result<Vec<Clip>, EditError> {
        let mut clips = self.find_clips(ids)?;
        clips.sort_by_key(|c| (c.start, c.id));
        clips.dedup_by_key(|c| c.id);
        let first = match clips.as_slice() {
            [first, _, ..] => first,
            [one] if one.repeats() => one,
            _ => return Err(EditError::Impossible(SELECT_TO_JOIN)),
        };
        if clips.iter().any(|c| c.track != first.track) {
            return Err(EditError::Impossible(
                "only regions on the same track can be joined",
            ));
        }
        if clips.iter().any(|c| c.muted != first.muted) {
            return Err(EditError::Impossible(UNMUTE));
        }
        Ok(clips)
    }

    /// Whether [`Self::join_clips`] can do it, or a new recording is needed. Nothing is
    /// changed.
    pub fn joins_at_once(&mut self, clips: &[ClipId]) -> Result<bool, EditError> {
        if self.clips_to_join(clips)?[0].kind == TrackKind::Instrument {
            return Ok(true);
        }
        match self.preview(|e| e.join_clips(clips).map(drop)) {
            Ok(_) => Ok(true),
            Err(EditError::NeedsRecording) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Makes an edit of these regions, which are on one track, if nobody hears it.
    fn unheard<R>(
        &mut self,
        clips: &[Clip],
        edit: impl FnOnce(&mut Self) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        let (track, muted) = (clips[0].track, clips[0].muted);
        // Muted ones are compared as they would be heard.
        let is_there = |c: &Clip| match muted {
            true => clips.iter().any(|it| it.id == c.id),
            false => !c.muted,
        };
        let before = self.project.heard(track, is_there, |_| true);
        let result = edit(self)?;
        self.settle();
        if same_sound(&before, &self.project.heard(track, is_there, |_| true)) {
            return Ok(result);
        }
        Err(needs_recording(muted))
    }

    /// Makes one region of several on the same track, or of one with its repetitions. Notes
    /// that were cut off at an edge stay cut off, and loops become real notes. Audio needs a
    /// new recording if one could hear the difference.
    pub fn join_clips(&mut self, clips: &[ClipId]) -> Result<ClipId, EditError> {
        self.edit(ChangeKind::Edit, "Join Regions", |editor| {
            let clips = editor.clips_to_join(clips)?;
            let (first, others) = (&clips[0], &clips[1..]);
            let mut pairs = clips.windows(2);
            if !others.is_empty() && pairs.all(|pair| continues(&pair[0], &pair[1])) {
                return editor.unheard(&clips, |e| Ok(e.reunite(&clips)));
            }
            if first.kind == TrackKind::Audio {
                return Err(needs_recording(first.muted));
            }
            if clips.iter().any(|clip| clip.chosen.is_some()) {
                return Err(EditError::Impossible(
                    "Flatten the take folders before joining these regions.",
                ));
            }
            if clips.iter().any(|clip| clip.pinned.is_some()) {
                return Err(EditError::Impossible(
                    "A region is pinned to a version. Set its Version to Automatic before joining.",
                ));
            }
            if others
                .iter()
                .any(|clip| clip.sound_from != first.sound_from)
            {
                return Err(EditError::Impossible(
                    "these regions are played by different instruments",
                ));
            }
            // The others hear nothing of the new region before its owner has rendered it.
            editor.check_player(first)?;
            // Its file for a region is heard with the gain of that region.
            if editor.project.has_rendered_instrument(first.sound_from)
                && others.iter().any(|clip| clip.gain_db != first.gain_db)
            {
                return Err(EditError::Impossible(
                    "Give these regions the same Gain before joining them.",
                ));
            }

            editor.join_midi_clips(&clips)
        })
    }

    /// Puts what was split before together again.
    fn reunite(&mut self, clips: &[Clip]) -> ClipId {
        let (first, last) = (&clips[0], &clips[clips.len() - 1]);
        if first.reversed {
            self.put(first.id, Field::LEFT, last.source_start);
        } else {
            self.put(
                first.id,
                Field::RIGHT,
                written_value(self, last.id, Field::RIGHT),
            );
        }
        for field in [
            Field::FADE_OUT,
            Field::FADE_OUT_CURVE,
            Field::FADE_TYPE,
            Field::COMP_SEAM,
            Field::CROSS_LENGTH,
            Field::FADE_OUT_AFTER,
        ] {
            self.put(first.id, field, written_value(self, last.id, field));
        }
        for clip in &clips[1..] {
            self.put(clip.id, Field::DELETED, true);
        }
        first.id
    }

    /// Makes one region of a take folder that plays one take from its beginning to its
    /// end. A comp needs a new recording.
    pub fn merge_takes(&mut self, clip: ClipId) -> Result<ClipId, EditError> {
        self.edit(ChangeKind::Edit, "Flatten and Merge", |editor| {
            let old = editor.find_clip(clip)?;
            editor.unheard(std::slice::from_ref(&old), |e| {
                let parts = e.flatten_takes(&[clip]);
                parts.map_err(|error| match error {
                    EditError::Impossible(_) if old.kind == TrackKind::Audio => {
                        needs_recording(old.muted)
                    }
                    error => error,
                })?;
                e.rename_clips(&[clip], &old.name)
            })?;
            let new = editor.find_clip(clip)?;
            // Of several parts, this is the first one.
            if (new.start, new.length) != (old.start, old.length) {
                return Err(needs_recording(old.muted));
            }
            Ok(clip)
        })
    }

    /// Puts one region in the place of these. `recording` has what
    /// [`sound_to_join`](crate::Project::sound_to_join) gives for them. It fails if one
    /// could hear a difference.
    pub fn replace_with_recording(
        &mut self,
        clips: &[ClipId],
        recording: NewRecording,
        end: Ticks,
        name: &str,
    ) -> Result<ClipId, EditError> {
        self.group("Join Regions", |e| {
            let ids: BTreeSet<_> = clips.iter().copied().collect();
            let old = ids.iter().map(|&id| e.find_clip(id));
            let old = old.collect::<Result<Vec<_>, _>>()?;
            let Some(first) = old.iter().min_by_key(|c| (c.start, c.id)) else {
                return Err(EditError::Impossible("Select audio regions to join."));
            };
            let (track, start) = (first.track, first.start);
            if first.kind != TrackKind::Audio || old.iter().any(|c| c.track != track) {
                return Err(EditError::Impossible("Select regions on one audio track."));
            }
            if recording.frames == 0 {
                return Err(EditError::OutOfRange("the recording is empty"));
            }
            check_range(start, end.saturating_sub(start))?;
            let before = (e.project).heard(track, |c| !c.muted, |c| ids.contains(&c.id));
            // It would hide a part of the new region, and the file has nothing there.
            if (before.iter()).any(|h| !h.is_selected && h.span.start < end && h.span.end > start) {
                return Err(EditError::Impossible(AMONG));
            }
            let joined = e.joined_recording(first, &recording, end, name);
            e.put(
                joined,
                Field::FOLLOW_TEMPO,
                old.iter().any(|c| c.follow_tempo),
            );
            if let Some(last) = before.iter().find(|h| h.is_selected && h.span.end == end) {
                let goes_on = |h: &Heard| h.span.start == end && h.span.seam_before;
                if last.span.seam_after && !before.iter().any(goes_on) {
                    return Err(EditError::Impossible(ON_SEAM));
                }
                e.keep_join_edge(joined, &last.span);
            }
            for clip in &old {
                e.note_bounce_source(clip.id);
                if clip.chosen.is_some() {
                    // What Flatten writes, so that a choice made meanwhile is a conflict.
                    e.put(clip.id, Field::TAKE, Value::Unset);
                }
                e.put(clip.id, Field::DELETED, true);
            }
            e.drop_copied_comps(&old);
            e.settle();
            let shown = e.find_clip(joined)?;
            if (shown.start, shown.end()) != (start, end) {
                return Err(EditError::Impossible(
                    "The recording does not fit. Check the region ends.",
                ));
            }
            let after = e.project.heard(track, |c| !c.muted, |c| c.id == joined);
            let [(gone, rest), (new, others)] =
                [&before, &after].map(|all| all.iter().partition::<Vec<_>, _>(|h| h.is_selected));
            if !same_sound(rest, others) || !can_replace(&new, &gone) {
                return Err(EditError::Impossible(NEXT));
            }
            Ok(joined)
        })
    }

    fn joined_recording(
        &mut self,
        first: &Clip,
        recording: &NewRecording,
        end: Ticks,
        name: &str,
    ) -> ClipId {
        let tempo = self.project.tempo().from(first.start, MAX_TIME);
        let source = self.recording_source(recording, &tempo);
        let placement = Placement {
            track: first.track,
            sound_from: first.track,
            source_tick: 0,
            at: first.start,
            layer: first.layer,
        };
        let id = self.new_clip(source, placement, name);
        for field in [Field::COLOUR, Field::LAYER_OFFSET] {
            self.put(id, field, written_value(self, first.id, field));
        }
        self.put(id, Field::LEFT, 0_i64);
        self.put(id, Field::RIGHT, end - first.start);
        id
    }

    fn keep_join_edge(&mut self, id: ClipId, span: &AudioSpan) {
        if span.seam_after {
            self.put(id, Field::COMP_SEAM, true);
            self.put(id, Field::FADE_TYPE, FadeType::X as i64);
            self.put(id, Field::FADE_OUT, SEAM_MS);
        } else if span.cross_out != FadeType::Out {
            self.put(id, Field::FADE_OUT, span.fade_out_ms);
            self.put(id, Field::FADE_OUT_CURVE, i64::from(span.fade_out_curve));
            self.put(id, Field::FADE_TYPE, span.cross_out as i64);
        }
    }

    /// Joins the notes of regions in timeline order.
    pub(crate) fn join_midi_clips(&mut self, clips: &[Clip]) -> Result<ClipId, EditError> {
        let first = &clips[0];
        let end = clips.iter().map(|clip| clip.repeats_until).max();
        let end = end.unwrap_or(first.end());
        let bar = self.project.bars().at(first.start);
        let source = SourceId(self.new_id());
        let birth = Birth::Midi {
            copied_from: Some(first.source),
            signature: (bar.signature.beats(), bar.signature.unit()),
        };
        let (notes, controls) = self.copies_of(clips, bar.start);
        self.put(source, Field::BIRTH, birth);
        self.put(source, Field::LENGTH, end - bar.start);
        for note in &notes {
            self.put_note(source, note)?;
        }
        for control in &controls {
            self.put_control(source, control)?;
        }
        // If somebody else joins the same regions, only one of the sources is shown.
        // The clips are already in timeline order. After moving a
        // section, joining B to A makes different music than A to B, and so do other
        // distances between them.
        let parents: Vec<_> = clips.iter().map(|clip| clip.id.0).collect();
        let places = clips.iter().flat_map(|c| [c.start, c.placement().zero()]);
        let mut places: Vec<_> = places.collect();
        if let [one] = clips {
            // Other ends make other music. Several regions must keep the numbers that they
            // have in older versions.
            places.extend([one.end(), one.repeats_until]);
        }
        let places = places.iter().map(|at| (at - first.start) as u64);
        let place = places.fold(0, |all: u64, it| all.wrapping_mul(0x0100_0000_01b3) ^ it);
        let joined = ClipId(self.bear_once(Made::Joined, &parents, place, Birth::Clip));
        self.put(joined, Field::SOURCE, Value::Object(source.0));
        let kept = [Field::NAME, Field::COLOUR, Field::MUTED, Field::GAIN];
        for field in kept {
            let value = written_value(self, first.id, field);
            self.put(joined, field, value);
        }
        self.put(joined, Field::LEFT, first.start - bar.start);
        let placement = Placement {
            source_tick: 0,
            at: bar.start,
            ..first.placement()
        };
        self.put(joined, Field::PLACEMENT, placement);
        for clip in clips {
            self.put(clip.id, Field::DELETED, true);
        }
        Ok(joined)
    }

    /// The notes and the controller events of regions, for a source that starts at `from`.
    pub(crate) fn copies_of(&self, clips: &[Clip], from: Ticks) -> (Vec<NewNote>, Vec<NewControl>) {
        let played = self.project.music_to_join(clips, &mut Vec::new());
        let notes = played.notes.iter().map(|note| NewNote {
            start: note.start - from,
            length: note.end - note.start,
            key: note.key,
            velocity: note.velocity,
            hold: note.hold,
        });
        let control = |tick, kind, amount, hold, bend| NewControl {
            hold,
            tick: tick - from,
            kind,
            amount,
            bend,
        };
        let controls = played.controls.iter();
        let controls = controls.map(|e| control(e.tick, e.kind, e.amount, e.hold, Bend::STRAIGHT));
        let parameters = played.parameters.iter().flat_map(|(kind, curve)| {
            let points = curve.points().iter();
            points.map(|(tick, value, bend)| {
                control(*tick, *kind, *value as f32, Default::default(), *bend)
            })
        });
        (notes.collect(), controls.chain(parameters).collect())
    }

    // ---- settings --------------------------------------------------------

    /// Writes one value for each of several clips.
    fn change_clips(
        &mut self,
        label: &str,
        clips: &[ClipId],
        value: impl Fn(&Clip) -> (Field, Value),
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, label, |editor| {
            for clip in editor.find_clips(clips)? {
                let (field, value) = value(&clip);
                editor.put(clip.id, field, value);
            }
            Ok(())
        })
    }

    pub fn loop_clips(&mut self, clips: &[ClipId], looped: Loop) -> Result<(), EditError> {
        let label = match looped {
            Loop::Off => "Turn Off Loop",
            _ => "Loop Region",
        };
        self.edit(ChangeKind::Edit, label, |editor| {
            for clip in editor.find_clips(clips)? {
                editor.write_loop(&clip, looped);
            }
            Ok(())
        })
    }

    /// Gives each region its own loop, as a drag of the loop edge does.
    pub fn loop_each(&mut self, label: &str, clips: &[(ClipId, Loop)]) -> Result<(), EditError> {
        self.set_clip_settings(
            label,
            clips.iter().map(|&(id, looped)| (id, Some(looped))),
            None,
            None,
            None,
        )
    }

    /// Applies simple settings together. Each region can have its own loop setting.
    pub fn set_clip_settings(
        &mut self,
        label: &str,
        clips: impl IntoIterator<Item = (ClipId, Option<Loop>)>,
        name: Option<&str>,
        muted: Option<bool>,
        gain_db: Option<f64>,
    ) -> Result<(), EditError> {
        if let Some(db) = gain_db {
            finite(db)?;
        }
        self.edit(ChangeKind::Edit, label, |editor| {
            for (id, looped) in clips {
                let clip = editor.find_clip(id)?;
                // Let earlier edits change the song end before taking the freeze key of this
                // track, or of an instrument that plays the region of a main track.
                if editor.is_to_note(clip.track) || editor.has_player_to_note(clip.track) {
                    editor.settle();
                }
                if let Some(name) = name {
                    editor.put(id, Field::NAME, name);
                }
                if let Some(muted) = muted {
                    editor.put(id, Field::MUTED, muted);
                }
                if let Some(looped) = looped {
                    editor.write_loop(&clip, looped);
                }
                if let Some(db) = gain_db {
                    editor.put(
                        id,
                        Field::GAIN,
                        db.clamp(-MAX_CLIP_GAIN_DB, MAX_CLIP_GAIN_DB),
                    );
                }
            }
            Ok(())
        })
    }

    fn write_loop(&mut self, clip: &Clip, looped: Loop) {
        // Send the edge with the loop. A concurrent note may already
        // have grown the source on the receiving computer.
        self.keep_loop_edge(clip, clip.id, looped);
        let value = match looped {
            Loop::Off => Value::Unset,
            looped => Value::Loop(looped),
        };
        self.put(clip.id, Field::LOOP, value);
    }

    pub(super) fn keep_loop_edge(&mut self, clip: &Clip, to: ClipId, looped: Loop) {
        if looped != Loop::Off && clip.kind == TrackKind::Instrument && clip.is_open_ended {
            self.put(to, Field::RIGHT, clip.source_end);
        }
    }

    pub fn mute_clips(&mut self, clips: &[ClipId], muted: bool) -> Result<(), EditError> {
        let label = match muted {
            true => title(clips.len(), "Mute Region", "Mute {n} Regions"),
            false => title(clips.len(), "Unmute Region", "Unmute {n} Regions"),
        };
        self.change_clips(&label, clips, |_| (Field::MUTED, muted.into()))
    }

    /// Up to [`MAX_CLIP_GAIN_DB`] in both directions. It is applied to audio,
    /// and to the versions of notes; a live instrument cannot follow it.
    pub fn set_clip_gain(&mut self, clips: &[ClipId], decibels: f64) -> Result<(), EditError> {
        self.set_clip_gains(&clips.iter().map(|&id| (id, decibels)).collect())
    }

    /// Each region has its own gain.
    pub fn set_clip_gains(&mut self, gains: &BTreeMap<ClipId, f64>) -> Result<(), EditError> {
        for &db in gains.values() {
            finite(db)?;
        }
        let clips: Vec<_> = gains.keys().copied().collect();
        self.change_clips("Change Region Gain", &clips, |c| {
            let db = gains[&c.id].clamp(-MAX_CLIP_GAIN_DB, MAX_CLIP_GAIN_DB);
            (Field::GAIN, db.into())
        })
    }

    pub fn set_fade_curve(
        &mut self,
        clips: &[ClipId],
        incoming: bool,
        curve: i8,
    ) -> Result<(), EditError> {
        let field = if incoming {
            Field::FADE_IN_CURVE
        } else {
            Field::FADE_OUT_CURVE
        };
        self.change_clips("Change Fade Curve", clips, |_| {
            (field, i64::from(curve.clamp(-99, 99)).into())
        })
    }

    pub fn set_fade_type(
        &mut self,
        clips: &[ClipId],
        kind: crate::FadeType,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Fade Type", |e| {
            for clip in e.find_clips(clips)? {
                e.put(clip.id, Field::FADE_TYPE, kind as i64);
                e.put(clip.id, Field::COMP_SEAM, Value::Unset);
            }
            Ok(())
        })
    }

    pub fn set_fade_length(
        &mut self,
        clips: &[ClipId],
        incoming: bool,
        ms: f64,
    ) -> Result<(), EditError> {
        let length = finite(ms)?.clamp(0., MAX_FADE_MS);
        let (field, offset) = if incoming {
            (Field::FADE_IN, Field::FADE_IN_BEFORE)
        } else {
            (Field::FADE_OUT, Field::FADE_OUT_AFTER)
        };
        self.group("Change Fade", |e| {
            for clip in e.find_clips(clips)? {
                if !incoming {
                    e.put(clip.id, Field::COMP_SEAM, Value::Unset);
                    e.put(clip.id, Field::CROSS_LENGTH, Value::Unset);
                }
                e.put(clip.id, field, length);
                e.put(clip.id, offset, Value::Unset);
            }
            Ok(())
        })
    }

    pub fn set_region_reverse(&mut self, clips: &[ClipId], reverse: bool) -> Result<(), EditError> {
        self.group("Reverse Region", |e| {
            for c in e.find_clips(clips)? {
                if c.kind != TrackKind::Audio || c.chosen.is_some() {
                    return Err(EditError::Impossible(
                        "flatten the takes before reversing a region",
                    ));
                }
                if !crate::FlexMode::allows_reverse(e.find_track(c.track)?.flex) {
                    return Err(EditError::Impossible(
                        "turn off Flex on this track before reversing audio",
                    ));
                }
                if reverse != c.reverse {
                    e.put(c.id, Field::PLACEMENT, c.placement_for(reverse));
                    e.put(c.id, Field::REVERSE, reverse);
                }
            }
            Ok(())
        })
    }

    /// Also restores dormant settings when pasting onto a Flex track.
    pub fn restore_audio_settings(&mut self, id: ClipId, c: &Clip) -> Result<(), EditError> {
        self.group("Paste Audio Settings", |e| {
            let shown = e.find_clip(id)?;
            if shown.kind != TrackKind::Audio || c.kind != TrackKind::Audio {
                return Err(EditError::WrongKind("select audio regions"));
            }
            e.set_clip_fades(&[id], c.fade_in_ms, c.fade_out_ms)?;
            e.put(id, Field::FADE_IN_BEFORE, c.fade_in_before_ms);
            e.put(id, Field::FADE_OUT_AFTER, c.fade_out_after_ms);
            e.put(id, Field::FADE_IN_CURVE, i64::from(c.fade_in_curve));
            e.put(id, Field::FADE_OUT_CURVE, i64::from(c.fade_out_curve));
            e.put(id, Field::FADE_TYPE, c.fade_type as i64);
            e.put(id, Field::COMP_SEAM, c.comp_seam.then_some(true));
            let crossing = (c.cross_length > 0.).then_some(c.cross_length);
            e.put(id, Field::CROSS_LENGTH, crossing);
            let reversed = c.reverse
                && shown.chosen.is_none()
                && crate::FlexMode::allows_reverse(e.find_track(shown.track)?.flex);
            e.put(id, Field::PLACEMENT, shown.placement_for(reversed));
            e.put(id, Field::PASS_LENGTH, Value::Unset);
            e.put(id, Field::REVERSE, c.reverse);
            e.put(id, Field::STRETCH, c.stretch);
            e.put(id, Field::TRANSPOSE, i64::from(c.transpose));
            e.put(id, Field::FINE_TUNE, i64::from(c.fine_tune));
            for (field, cut) in [Field::LEFT_FRACTION, Field::RIGHT_FRACTION]
                .into_iter()
                .zip(c.time.cuts)
            {
                if let Some((tick, frames)) = cut {
                    e.put(id, field, Value::Cut(tick, frames));
                }
            }
            Ok(())
        })
    }

    pub fn set_region_stretch(&mut self, clips: &[ClipId], percent: f64) -> Result<(), EditError> {
        let factor = finite(percent)? / 100.;
        self.group("Stretch Regions", |e| {
            for c in e.find_clips(clips)? {
                if c.kind != TrackKind::Audio {
                    return Err(EditError::WrongKind("select audio regions to set Stretch"));
                }
                e.stretch_audio(&c, factor)?;
            }
            Ok(())
        })
    }

    fn stretch_audio(&mut self, c: &Clip, factor: f64) -> Result<(), EditError> {
        // Multiplying a clamped drag ratio back by its original factor
        // can miss the boundary by one floating-point step.
        let limit = Clip::limit_stretch(factor);
        if (limit - factor).abs() > 1e-9 {
            return Err(EditError::OutOfRange(
                "set Stretch between 25 and 400 percent",
            ));
        }
        if c.stretch != limit {
            self.put(c.id, Field::PLACEMENT, c.placement());
            self.put(c.id, Field::PASS_LENGTH, Value::Unset);
            self.put(c.id, Field::STRETCH, limit);
        }
        Ok(())
    }

    pub fn stretch_regions(&mut self, clips: &[ClipId], ratio: f64) -> Result<(), EditError> {
        self.stretch_from_edge(clips, ratio, false)
    }

    pub fn stretch_from_edge(
        &mut self,
        clips: &[ClipId],
        ratio: f64,
        left: bool,
    ) -> Result<(), EditError> {
        if finite(ratio)? <= 0. {
            return Err(EditError::OutOfRange("choose a positive duration"));
        }
        if ratio == 1. {
            return Ok(());
        }
        self.group("Stretch Regions", |e| {
            let mut clips = e.find_clips(clips)?;
            clips.sort_by_key(|c| c.id);
            clips.dedup_by_key(|c| c.id);
            for c in clips {
                if c.kind == TrackKind::Audio {
                    if left {
                        return Err(EditError::Impossible(
                            "drag the right edge of audio regions to stretch them",
                        ));
                    }
                    e.stretch_audio(&c, c.stretch * ratio)?;
                } else {
                    e.stretch_notes(&c, ratio, left)?;
                }
            }
            Ok(())
        })
    }

    fn stretch_notes(&mut self, c: &Clip, ratio: f64, left: bool) -> Result<(), EditError> {
        self.check_notes(c.source)?;
        if c.pinned.is_some() {
            return Err(EditError::Impossible(
                "choose the latest version before stretching notes",
            ));
        }
        let scale = |t: Ticks| {
            (t as f64 * ratio)
                .round()
                .clamp(-MAX_TIME as f64, MAX_TIME as f64) as Ticks
        };
        let length = scale(c.length).max(1);
        let at = if left { c.end() - length } else { c.start };
        check_range(at, length)?;
        let mut sources = self.sources_to_stretch(c);
        if self.shares_notes(c, &sources) {
            self.own_notes(c, c.id, &mut NoteCopies::default())?;
            self.settle();
            sources = self.sources_to_stretch(&self.find_clip(c.id)?);
        }
        let start = scale(c.source_start);
        let position = |tick| start + scale(tick - c.source_start);
        // The other takes stay in step with the one that is heard.
        let c = &self.find_clip(c.id)?;
        if let Some(chosen) = c.chosen {
            self.require_one_change(
                "These takes are too large to stretch together. Flatten the take folder first.",
            );
            let takes = self.project.takes_of_notes(chosen.folder, &self.document);
            let ranges = takes.filter_map(|(id, source)| {
                let notes = self.project.notes(source);
                // An undone recording left nothing to stretch, if nobody has drawn into it since.
                if self.is_deleted(source.0)
                    && notes.is_empty()
                    && self.project.controls(source).is_empty()
                {
                    sources.remove(&source);
                    return None;
                }
                let r = self.document.record(id.0)?;
                let (a, b) = (r.integer(Field::LEFT)?, r.integer(Field::RIGHT)?);
                let left = position(a);
                let played = notes.iter().any(|n| (a..b).contains(&n.start));
                Some((id, left, position(b).max(left + Ticks::from(played))))
            });
            for (id, left, right) in ranges.collect::<Vec<_>>() {
                self.put(id, Field::LEFT, left);
                self.put(id, Field::RIGHT, right);
            }
        }
        for source in sources {
            for note in self.project.notes(source).iter() {
                let tick = position(note.start).max(0);
                let length = (position(note.end()) - tick).max(1);
                check_range(tick, length)?;
                self.put(note.id, Field::START, tick);
                self.put(note.id, Field::LENGTH, length);
            }
            for control in self.project.controls(source).iter() {
                self.put(
                    control.id,
                    Field::START,
                    position(control.tick).clamp(0, MAX_TIME),
                );
            }
            self.put(
                source,
                Field::LENGTH,
                position(self.find_source(source)?.end).max(1),
            );
        }
        self.put(c.id, Field::LEFT, start);
        self.put(c.id, Field::RIGHT, start + length);
        self.put(
            c.id,
            Field::PLACEMENT,
            Placement {
                at,
                source_tick: start,
                ..c.placement()
            },
        );
        Ok(())
    }

    /// The lengths of both fades in milliseconds.
    pub fn set_clip_fades(
        &mut self,
        clips: &[ClipId],
        fade_in_ms: f64,
        fade_out_ms: f64,
    ) -> Result<(), EditError> {
        let limit = |ms: f64| finite(ms).map(|ms| ms.clamp(0.0, MAX_FADE_MS));
        let (fade_in, fade_out) = (limit(fade_in_ms)?, limit(fade_out_ms)?);
        self.edit(ChangeKind::Edit, "Change Fades", |editor| {
            for clip in editor.find_clips(clips)? {
                editor.put(clip.id, Field::FADE_IN, fade_in);
                editor.put(clip.id, Field::FADE_OUT, fade_out);
                editor.put(clip.id, Field::COMP_SEAM, Value::Unset);
                editor.put(clip.id, Field::CROSS_LENGTH, Value::Unset);
                editor.put(clip.id, Field::FADE_IN_BEFORE, Value::Unset);
                editor.put(clip.id, Field::FADE_OUT_AFTER, Value::Unset);
            }
            Ok(())
        })
    }

    pub fn rename_clips(&mut self, clips: &[ClipId], name: &str) -> Result<(), EditError> {
        let label = title(clips.len(), "Rename Region", "Rename {n} Regions");
        self.change_clips(&label, clips, |_| (Field::NAME, name.into()))
    }

    pub fn set_clip_colour(
        &mut self,
        clips: &[ClipId],
        colour: Option<u32>,
    ) -> Result<(), EditError> {
        self.change_clips("Change Region Color", clips, |_| {
            (Field::COLOUR, colour.map(i64::from).into())
        })
    }

    /// Whether audio is stretched when the tempo changes. The left edge stays
    /// where it is.
    pub fn set_follow_tempo(
        &mut self,
        clips: &[ClipId],
        follow_tempo: bool,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Follow Tempo", |editor| {
            for clip in editor.find_clips(clips)? {
                if clip.kind == TrackKind::Audio && clip.follow_tempo != follow_tempo {
                    if !follow_tempo && editor.has_several_tempos(&clip) {
                        return Err(EditError::Impossible(
                            "these takes were recorded at different tempos, so they can only \
                             be used together while the region follows the tempo",
                        ));
                    }
                    editor.put(clip.id, Field::PLACEMENT, clip.placement());
                    editor.put(clip.id, Field::FOLLOW_TEMPO, follow_tempo);
                }
            }
            Ok(())
        })
    }

    /// Makes a region of notes stay with one version, or follow the newest.
    pub fn pin_version(
        &mut self,
        clip: ClipId,
        version: Option<VersionId>,
    ) -> Result<(), EditError> {
        if version.is_some_and(|version| self.project.version(version).is_none()) {
            return Err(EditError::Impossible("there is no such version"));
        }
        let value = Value::from(version.map(|version| Value::Object(version.0)));
        if version.is_some() && self.is_main_track(self.find_clip(clip)?.track) {
            return Err(EditError::WrongKind(
                "move the region to an instrument track before choosing a version",
            ));
        }
        self.change_clips("Change Version", &[clip], |_| {
            (Field::VERSION, value.clone())
        })
    }

    pub(crate) fn put_note(
        &mut self,
        source: SourceId,
        note: &NewNote,
    ) -> Result<NoteId, EditError> {
        note.check()?;
        let id = NoteId(self.new_id());
        self.put(id, Field::BIRTH, note.birth(source));
        self.put_hold(id.0, note.hold);
        Ok(id)
    }
}

/// Notes and controllers with times of the project, as they go into the source of a region.
pub(super) fn in_source_time(
    clip: &Clip,
    notes: &[NewNote],
    controls: &[NewControl],
    shortest: Ticks,
) -> (Vec<NewNote>, Vec<NewControl>) {
    let notes = notes.iter().map(|note| {
        // Somebody who plays a little before the beginning means it.
        let start = clip.to_source(note.start).max(0);
        let end = clip.to_source(note.start.saturating_add(note.length));
        let length = (end - start).max(shortest);
        NewNote {
            start,
            length,
            ..*note
        }
    });
    // Of what was set before the beginning, only the last one counts.
    let (early, controls): (Vec<_>, Vec<_>) = controls
        .iter()
        .map(|c| NewControl {
            tick: clip.to_source(c.tick),
            ..*c
        })
        .partition(|c| c.tick < 0);
    let mut last = BTreeMap::new();
    for control in early {
        let was = last.entry(control.kind).or_insert(control);
        if control.tick >= was.tick {
            *was = control;
        }
    }
    let last = last.into_values().map(|c| NewControl { tick: 0, ..c });
    (notes.collect(), last.chain(controls).collect())
}

/// The value as it is written, which the project may show differently.
fn written_value(editor: &Editor, clip: ClipId, field: Field) -> Value {
    editor.document.value(ObjectId::from(clip), field).clone()
}

const AMONG: &str = "Another region lies among these. Select it too, or move it away.";
const NEXT: &str = "Another region would sound different. Select it too, or move it away.";
/// The take before a seam goes on longer behind it than a region does behind its end.
const ON_SEAM: &str = "The loop ends where the comp changes takes. \
    Move the end of the loop a little, then try again.";
const UNMUTE: &str = "Unmute the muted regions or leave them out before joining.";

/// Nobody could hear what is in it if the regions are muted.
fn needs_recording(muted: bool) -> EditError {
    match muted {
        true => EditError::Impossible(UNMUTE),
        false => EditError::NeedsRecording,
    }
}

/// Whether they were one region before somebody split it.
fn continues(a: &Clip, b: &Clip) -> bool {
    (a.source, a.chosen) == (b.source, b.chosen)
        && (a.sound_from, a.pinned) == (b.sound_from, b.pinned)
        && a.looped == Loop::Off
        && b.looped == Loop::Off
        && a.follow_tempo == b.follow_tempo
        && a.reverse == b.reverse
        && a.stretch == b.stretch
        && a.gain_db == b.gain_db
        && (a.kind != TrackKind::Audio || (a.transpose, a.fine_tune) == (b.transpose, b.fine_tune))
        && (if a.reversed {
            a.source_start == b.source_end
        } else {
            a.source_end == b.source_start
        })
        && a.end() == b.start
}
