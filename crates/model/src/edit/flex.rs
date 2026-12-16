//! Flex Time: moving what is heard inside of a recording.

use std::collections::HashMap;

use super::clips::SHORTEST;
use super::title;
use crate::flex::CLOSEST;
use crate::table::Record;
use crate::takes::folder_of;
use crate::value::Birth;
use crate::{
    ChangeId, ChangeKind, Choice, Clip, ClipId, EditError, Editor, Field, FileHash, FlexId,
    FlexMap, FlexMode, FlexPoint, QuantizeOptions, Recording, SourceId, Ticks, TrackId, TrackKind,
    Value,
};

/// Quantizing stretches sound at most this much, and leaves out hits that would
/// need more.
const MOST_STRETCH: f64 = 4.0;

/// What an edit of the markers of one region needs to know.
pub(super) struct Flexing {
    clip: Clip,
    recording: Recording,
    map: FlexMap,
    edges: (FlexPoint, FlexPoint),
}

impl Editor {
    /// How audio on this track is stretched between flex markers. `None`
    /// switches Flex off: the markers stay and are not heard.
    pub fn set_track_flex(
        &mut self,
        track: TrackId,
        mode: Option<FlexMode>,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Flex Mode", |editor| {
            let now = editor.find_track(track)?;
            super::check_kind(now, TrackKind::Audio)?;
            // Switched off, it is written as a negative number.
            let before = || Some(-now.flex.or(now.flex_before)?.number());
            let number = mode.map(FlexMode::number).or_else(before);
            if FlexMode::allows_reverse(now.flex) != FlexMode::allows_reverse(mode) {
                let anchors: Vec<_> = editor
                    .project
                    .clips_on(track)
                    .filter(|c| c.reverse && c.chosen.is_none())
                    .map(|c| (c.id, c.placement_for(FlexMode::allows_reverse(mode))))
                    .collect();
                for (id, placement) in anchors {
                    editor.put(id, Field::PLACEMENT, placement);
                }
            }
            editor.put(track, Field::FLEX, number);
            Ok(())
        })
    }

    /// Quantize the recording and make the result audible in the same edit.
    pub fn quantize_recording(
        &mut self,
        clip: ClipId,
        transients: &[i64],
        grid: Ticks,
        mode: FlexMode,
    ) -> Result<(), EditError> {
        self.quantize_recording_with(clip, transients, grid, mode, QuantizeOptions::default())
            .map(drop)
    }

    pub fn quantize_recording_with(
        &mut self,
        clip: ClipId,
        transients: &[i64],
        grid: Ticks,
        mode: FlexMode,
        options: QuantizeOptions,
    ) -> Result<crate::Retimed, EditError> {
        self.quantize_recording_on(clip, transients, options.grid(grid)?, mode, options)
    }

    /// A grid may follow changes of beat length within this pass.
    pub fn quantize_recording_on(
        &mut self,
        clip: ClipId,
        transients: &[i64],
        grid: crate::SwingGrid,
        mode: FlexMode,
        options: QuantizeOptions,
    ) -> Result<crate::Retimed, EditError> {
        self.edit(ChangeKind::Edit, "Quantize Audio", |editor| {
            let track = editor.find_clip(clip)?.track;
            let done = editor.quantize_audio_with(clip, transients, grid, options)?;
            // A copy of a take on another track shares the markers that moved.
            let source = editor.find_clip(clip)?.source;
            let scope = editor.gesture.as_ref();
            if done.hits > 0 || scope.is_some_and(|s| s.changed.contains(&source)) {
                editor.enable_timing(track, mode)?;
            }
            Ok(done)
        })
    }

    pub(super) fn enable_timing(
        &mut self,
        track: TrackId,
        mode: FlexMode,
    ) -> Result<(), EditError> {
        if self.find_track(track)?.flex.is_none() {
            self.project.check_timing(track)?;
            self.set_track_flex(track, Some(mode))?;
        }
        Ok(())
    }

    /// Puts flex markers at these places of the file, or moves those that are
    /// there. What lies behind the next marker, and behind the edges of the
    /// region, stays where it is. The markers must not pass each other.
    pub fn flex(
        &mut self,
        clip: ClipId,
        points: &[FlexPoint],
        label: &str,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, label, |editor| {
            let flexing = editor.flexing(clip)?;
            let (first, last) = flexing.edges;
            for point in points {
                if !(first.frame..=last.frame).contains(&point.frame)
                    || !(first.heard_at..=last.heard_at).contains(&point.heard_at)
                {
                    return Err(EditError::OutOfRange(
                        "a flex marker must lie inside of its region",
                    ));
                }
            }
            let new = flexing.map.with(flexing.edges, points);
            let new = new.ok_or(EditError::OutOfRange("flex markers cannot pass each other"))?;
            editor.edit_markers(&flexing, new.points())
        })
    }

    /// Removes the markers at these frames. What they held moves back to where
    /// the markers around them want it.
    pub fn delete_flex_markers(&mut self, clip: ClipId, frames: &[i64]) -> Result<(), EditError> {
        let label = title("Delete", frames.len(), "Flex Marker");
        self.edit(ChangeKind::Edit, &label, |editor| {
            let flexing = editor.flexing(clip)?;
            let mut points = flexing.map.points().to_vec();
            points.retain(|point| !frames.contains(&point.frame));
            editor.edit_markers(&flexing, &points)
        })
    }

    /// Lets regions sound as they were recorded.
    pub fn reset_flex(&mut self, clips: &[ClipId]) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Reset Flex Edits", |editor| {
            for clip in clips {
                editor.settle();
                let flexing = editor.flexing(*clip)?;
                editor.edit_markers(&flexing, &[])?;
            }
            Ok(())
        })
    }

    /// Gives a region exactly these markers, as another one had them.
    pub fn restore_flex(&mut self, clip: ClipId, map: &FlexMap) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Flex Markers", |editor| {
            let flexing = editor.flexing(clip)?;
            editor.put_flex(&flexing, map.points())
        })
    }

    fn edit_markers(&mut self, first: &Flexing, points: &[FlexPoint]) -> Result<(), EditError> {
        let others = self.active_partners(first.clip.id)?;
        let mode = self.find_track(first.clip.track)?.flex;
        self.put_flex(first, points)?;
        for id in others {
            let other = self.flexing(id)?;
            self.put_flex(&other, points)?;
            if !points.is_empty()
                && let Some(mode) = mode
            {
                self.enable_timing(other.clip.track, mode)?;
            }
        }
        Ok(())
    }

    pub(super) fn active_partners(&self, id: ClipId) -> Result<Vec<ClipId>, EditError> {
        if self.gesture.as_ref().is_some_and(|g| !g.active) {
            return Ok(Vec::new());
        }
        self.quantize_partners(id)
    }

    /// The regions that other microphones of a Quantize Locked group have recorded
    /// in the same pass as this one. A separate performance at the same location
    /// must keep its own timing.
    pub fn quantize_partners(&self, id: ClipId) -> Result<Vec<ClipId>, EditError> {
        Ok(self
            .locked_recordings(id)?
            .into_iter()
            .filter_map(|(id, reason)| reason.is_none().then_some(id))
            .collect())
    }

    /// Overlapping microphones of this recording pass, including the reason
    /// a different loop, trim or playback clock prevents phase locking.
    pub fn locked_recordings(
        &self,
        id: ClipId,
    ) -> Result<Vec<(ClipId, Option<&'static str>)>, EditError> {
        let clip = self.find_clip(id)?;
        let project = self.project();
        if self.document.record(clip.source.0).is_none() {
            return Err(EditError::NoSuchSource(clip.source));
        }
        let Some(reference) = project.recording(clip.source) else {
            return Ok(Vec::new());
        };
        let mut others = Vec::new();
        for track in project.linked_tracks(clip.track, Field::GROUP_QUANTIZE_LOCKED) {
            if track == clip.track {
                continue;
            }
            for c in project.clips_on(track) {
                if c.start >= clip.end() || clip.start >= c.end() {
                    continue;
                }
                let Some(r) = project.recording(c.source) else {
                    continue;
                };
                let reason = if (r.frames, r.beat_zero, &r.tempo)
                    != (reference.frames, reference.beat_zero, &reference.tempo)
                {
                    Some("Match the recording length and tempo first.")
                } else if c.stretch != clip.stretch || c.follow_tempo != clip.follow_tempo {
                    Some("Match stretch_percent and follow_tempo first.")
                } else if (clip.start, clip.length, clip.source_start, clip.source_end)
                    != (c.start, c.length, c.source_start, c.source_end)
                {
                    Some("Match the region start and trim first.")
                } else if c.repeats_until != clip.repeats_until {
                    Some("Match loop_until first.")
                } else {
                    None
                };
                others.push((c.id, r.file, reason));
            }
        }
        if others.is_empty() {
            return Ok(Vec::new());
        }
        // One pass creates its sources in the same change. A region that became
        // different from its copies has a source of its own since then, so look
        // for the oldest one with the same file, also if nothing plays it now.
        let mut passes: HashMap<FileHash, ChangeId> = HashMap::new();
        for (_, record) in self.document.objects() {
            if let Some(Birth::Recording(birth)) = record.birth() {
                let pass = passes.entry(birth.file).or_insert(record.created());
                *pass = record.created().min(*pass);
            }
        }
        let pass = passes.get(&reference.file);
        others.retain(|(_, file, _)| passes.get(file) == pass);
        Ok(others
            .into_iter()
            .map(|(id, _, reason)| (id, reason))
            .collect())
    }

    /// Gives all these regions the markers of the first one, with the very same
    /// frames of the file. Moving the hits of each microphone by itself would
    /// change the delay between them.
    pub(super) fn put_flex_together(
        &mut self,
        regions: &[ClipId],
        points: &[FlexPoint],
    ) -> Result<(), EditError> {
        for &id in regions {
            let part = self.flexing(id)?;
            let track = part.clip.track;
            if FlexMode::allows_reverse(self.find_track(track)?.flex)
                && self.project.check_timing(track).is_err()
            {
                return Err(EditError::Impossible(
                    "Quantize Locked moves all tracks of this group. Turn off Reverse on each of \
                     them first.",
                ));
            }
            self.put_flex(&part, points)?;
            self.set_track_flex(track, Some(FlexMode::Slicing))?;
        }
        Ok(())
    }

    /// Moves hits towards the nearest multiple of `grid` on the timeline, counted
    /// from the bar line. Hits are the flex markers of the region and those of
    /// `transients`, frames of the file, that it shows. Those that cannot go to
    /// the grid without passing others move with them.
    pub fn quantize_audio(
        &mut self,
        clip: ClipId,
        transients: &[i64],
        grid: Ticks,
        strength: f64,
    ) -> Result<(), EditError> {
        let options = QuantizeOptions {
            strength,
            ..Default::default()
        };
        self.quantize_audio_with(clip, transients, options.grid(grid)?, options)
            .map(drop)
    }

    fn quantize_audio_with(
        &mut self,
        clip: ClipId,
        transients: &[i64],
        lines: crate::SwingGrid,
        options: QuantizeOptions,
    ) -> Result<crate::Retimed, EditError> {
        let mut done = crate::Retimed::default();
        self.edit(ChangeKind::Edit, "Quantize Audio", |editor| {
            let scope = editor.gesture.as_ref();
            if scope.is_some_and(|s| s.done.contains(&clip)) {
                return Ok(done);
            }
            let mut others = editor.active_partners(clip)?;
            if let Some(scope) = scope {
                others.retain(|id| !scope.done.contains(id));
            }
            let flexing = editor.audible_flexing(clip)?;
            if options.strength == 0.0 {
                return Ok(done);
            }
            let to_the_grid = |frame, at| {
                if scope.is_some_and(|s| s.hits.contains(&(flexing.clip.source, frame))) {
                    at
                } else {
                    options.place(lines, editor.project.bars(), at)
                }
            };
            let hits = flexing.targets(transients, &to_the_grid);
            if hits.is_empty() {
                return Err(EditError::Impossible(
                    "Moss has found no hits. Choose another recording or extend the region.",
                ));
            }
            editor.move_hits(&flexing, &hits, &others, &mut done)?;
            // Ordinary copies may have just acquired a source of their own.
            // A take stays shared. Remember only the frames this window showed.
            if editor.gesture.is_some() {
                editor.settle();
                // Its other microphones are done too, even if nothing had to move.
                for id in std::iter::once(clip).chain(others) {
                    let source = editor.find_clip(id)?.source;
                    if let Some(scope) = &mut editor.gesture {
                        scope.done.insert(id);
                        if done.hits > 0 {
                            scope.changed.insert(source);
                        }
                        scope
                            .hits
                            .extend(hits.iter().map(|(p, _)| (source, p.frame)));
                    }
                }
            }
            Ok(done)
        })
    }

    /// Splits a region at these frames of its file. Returns all parts.
    pub fn slice_clip(&mut self, clip: ClipId, frames: &[i64]) -> Result<Vec<ClipId>, EditError> {
        self.edit(ChangeKind::Edit, "Slice Region", |editor| {
            let clip = editor.find_clip(clip)?;
            check_one_recording(&clip)?;
            let recording = editor
                .project
                .recording(clip.source)
                .ok_or(EditError::WrongKind("only audio can be sliced at hits"))?;
            let map = match editor.find_track(clip.track)?.flex {
                Some(_) => editor.project.flex(clip.source),
                None => FlexMap::default(),
            };
            // Rounded down: a cut behind the beginning of a hit would be heard.
            let cut = |frame: &i64| recording.tick_of(map.heard_at(*frame as f64)).floor() as Ticks;
            let inside = |&&frame: &&i64| frame >= 0 && (frame as u64) < recording.frames;
            let mut cuts: Vec<_> = frames.iter().filter(inside).map(cut).collect();
            cuts.sort_unstable();
            let mut last = clip.source_start;
            cuts.retain(|&cut| {
                if cut < last + SHORTEST || cut > clip.source_end - SHORTEST {
                    return false;
                }
                last = cut;
                true
            });
            // Work back from the end so every cut uses the original clock.
            // Only the rightmost piece takes the loop and the fade-out.
            let mut parts = vec![clip.id];
            if clip.reversed {
                let mut left = clip;
                for cut in cuts {
                    parts.push(editor.cut_in_two(&left, cut));
                    left.source_start = cut;
                }
            } else {
                parts.extend(
                    cuts.into_iter()
                        .rev()
                        .map(|cut| editor.cut_in_two(&clip, cut)),
                );
            }
            parts[1..].reverse();
            match parts.len() {
                1 => Err(EditError::Impossible(
                    "Moss has found no hits in this region where it could be cut",
                )),
                _ => Ok(parts),
            }
        })
    }

    pub(super) fn flexing(&self, clip: ClipId) -> Result<Flexing, EditError> {
        let clip = self.find_clip(clip)?;
        check_one_recording(&clip)?;
        let (Some(recording), Some(edges)) = (
            self.project.recording(clip.source).cloned(),
            self.project.flex_edges(&clip),
        ) else {
            return Err(EditError::WrongKind("only audio has flex markers"));
        };
        Ok(Flexing {
            map: self.project.flex(clip.source),
            clip,
            recording,
            edges,
        })
    }

    pub(super) fn audible_flexing(&self, id: ClipId) -> Result<Flexing, EditError> {
        let mut f = self.flexing(id)?;
        if self.find_track(f.clip.track)?.flex.is_none() {
            f.map = FlexMap::default();
            let plain = |p: FlexPoint| FlexPoint::new(p.heard_at, p.heard_at);
            f.edges = (plain(f.edges.0), plain(f.edges.1));
        }
        Ok(f)
    }

    /// Replaces all markers of the recording that the region shows.
    pub(super) fn put_flex(
        &mut self,
        flexing: &Flexing,
        points: &[FlexPoint],
    ) -> Result<(), EditError> {
        let clip = &flexing.clip;
        let stored = self.project.flex(clip.source);
        if points == stored.points() {
            return Ok(());
        }
        let source = self.unique_recording(clip)?;
        if source == clip.source {
            self.change_markers(source, points);
        } else {
            for point in points {
                self.put_marker(source, point);
            }
        }
        // Who puts hits on the grid wants them to stay there.
        let is_first = stored.is_empty() && !points.is_empty();
        if is_first
            && !clip.follow_tempo
            && clip.time.song.from(clip.start, clip.end())
                == clip.time.source.from(clip.source_start, clip.source_end)
        {
            self.put(clip.id, Field::PLACEMENT, clip.placement());
            self.put(clip.id, Field::FOLLOW_TEMPO, true);
        }
        Ok(())
    }

    fn change_markers(&mut self, source: SourceId, points: &[FlexPoint]) {
        let events = self.project.events.get(&source);
        let old = events.map_or(Vec::new(), |events| events.flex.clone());
        let mut missing = points.to_vec();
        // Of two on one frame, the project shows the last one.
        for marker in old.iter().rev() {
            match missing.binary_search_by_key(&marker.frame, |point| point.frame) {
                Ok(index) => {
                    let heard_at = missing.remove(index).heard_at;
                    if heard_at != marker.heard_at {
                        self.put(marker.id, Field::START, heard_at);
                    }
                }
                // Also what the project has left out after a merge.
                Err(_) => self.put(marker.id, Field::DELETED, true),
            }
        }
        for point in &missing {
            self.put_marker(source, point);
        }
    }

    pub(super) fn put_marker(&mut self, source: SourceId, point: &FlexPoint) {
        let id = FlexId(self.new_id());
        let birth = Birth::FlexMarker {
            source,
            frame: point.frame,
            heard_at: point.heard_at,
        };
        self.put(id, Field::BIRTH, birth);
    }

    pub(super) fn copy_of_recording(&mut self, source: SourceId) -> Result<SourceId, EditError> {
        let birth = self.birth(source.0).cloned();
        let birth = birth.ok_or(EditError::NoSuchSource(source))?;
        let copy = SourceId(self.new_id());
        self.put(copy, Field::BIRTH, birth);
        self.copy_values(source.0, copy.0, &[Field::BIRTH]);
        self.copy_pitches(source, copy);
        Ok(copy)
    }

    /// Moves hits to their [targets](Flexing::targets). Changes nothing unless one
    /// of them gets there. Others that move along with it count too.
    pub(super) fn move_hits(
        &mut self,
        f: &Flexing,
        hits: &[(FlexPoint, f64)],
        others: &[ClipId],
        done: &mut crate::Retimed,
    ) -> Result<(), EditError> {
        let points = f.quantized(hits);
        let heard = |p: &FlexPoint| f.map.heard_at(p.frame as f64).round() as i64;
        let (mut moved, mut arrived) = (0, false);
        for (hit, distance) in hits {
            if FlexMap::heard_with(&points, hit.frame).round() as i64 != heard(hit) {
                moved += 1;
            }
            if *distance > 0. && hit.heard_at != heard(hit) {
                match points.binary_search(hit) {
                    Ok(_) => arrived = true,
                    Err(_) => done.stayed += 1,
                }
            }
        }
        if !arrived {
            return Ok(());
        }
        done.hits += moved;
        if others.is_empty() {
            return self.put_flex(f, &points);
        }
        let regions: Vec<_> = (std::iter::once(f.clip.id))
            .chain(others.iter().copied())
            .collect();
        self.put_flex_together(&regions, &points)?;
        done.together.extend(others);
        Ok(())
    }
}

impl Flexing {
    /// Where the flex markers and these transients of the region should go, with how
    /// far that is from where they are. `to` says it in ticks of the timeline.
    pub(super) fn targets(
        &self,
        transients: &[i64],
        to: &dyn Fn(i64, f64) -> f64,
    ) -> Vec<(FlexPoint, f64)> {
        let frames = (self.map).hit_frames(self.edges, transients.iter().copied());
        let target = |frame| {
            let tick = self.tick_of(frame);
            let wanted = to(frame, tick);
            let heard_at = self.clip.frame_of_tick(&self.recording, wanted).round() as i64;
            (FlexPoint::new(frame, heard_at), (wanted - tick).abs())
        };
        frames.into_iter().map(target).collect()
    }
}

/// A comp has parts of several.
fn check_one_recording(clip: &Clip) -> Result<(), EditError> {
    match clip.chosen.map(|chosen| chosen.choice) {
        Some(Choice::Comp(_)) => Err(EditError::Impossible(
            "a comp is made of several takes; select one take, or flatten the take folder, to \
             edit the audio",
        )),
        _ => Ok(()),
    }
}

impl Flexing {
    /// When this frame of the file is heard on the timeline, in the first pass.
    pub(super) fn tick_of(&self, frame: i64) -> f64 {
        let heard_at = self.map.heard_at(frame as f64);
        self.clip.tick_of_frame(&self.recording, heard_at)
    }

    /// The markers of the recording once its hits are there, without those that
    /// would stretch the sound too much.
    pub(super) fn quantized(&self, hits: &[(FlexPoint, f64)]) -> Vec<FlexPoint> {
        let (first, last) = self.edges;
        let mut reachable: Vec<(FlexPoint, f64)> = Vec::new();
        for &hit in hits {
            // A hit does not leave its region. What was right before the end stays.
            if !(first.heard_at..=last.heard_at - CLOSEST).contains(&hit.0.heard_at) {
                continue;
            }
            match reachable.last_mut() {
                // At partial strength two hits aiming for one line can both move.
                Some(other) if other.0.heard_at == hit.0.heard_at => {
                    if hit.1 < other.1 {
                        *other = hit;
                    }
                }
                _ => reachable.push(hit),
            }
        }
        let held = [(first, f64::NEG_INFINITY)];
        let mut inside: Vec<(FlexPoint, f64)> = held.to_vec();
        for hit in reachable.iter().chain(&[(last, f64::NEG_INFINITY)]) {
            loop {
                let Some((before, way)) = inside.last() else {
                    inside.push(*hit);
                    break;
                };
                let recorded = (hit.0.frame - before.frame) as f64;
                let heard = (hit.0.heard_at - before.heard_at) as f64;
                let is_edge = inside.len() == 1 && *before == first;
                let is_squeezed = heard < (recorded / MOST_STRETCH).max(CLOSEST as f64);
                let is_stretched = heard > recorded * MOST_STRETCH && !is_edge;
                if recorded > 0.0 && !is_squeezed && !is_stretched {
                    inside.push(*hit);
                    break;
                }
                // What lies before the first hit may be cut off at the edge. Of two
                // hits, the one that is nearer to the grid stays.
                let edge_gives_way = is_edge && recorded > 0.0 && is_squeezed;
                if edge_gives_way || (*way > hit.1 && !is_edge) {
                    inside.pop();
                } else if hit.1 == f64::NEG_INFINITY {
                    // The right edge always stays.
                    inside.push(*hit);
                    break;
                } else {
                    break;
                }
            }
        }
        // Markers outside of the region belong to what could be pulled out again.
        let all = self.map.points().iter().copied();
        let outside = |p: &FlexPoint| p.frame < first.frame || p.frame > last.frame;
        let mut points: Vec<_> = all.filter(outside).collect();
        points.extend(inside.into_iter().map(|(point, _)| point));
        points.sort_unstable();
        points.dedup_by(|next, before| !next.follows(before));
        points
    }
}

impl Editor {
    pub(super) fn unique_recording(&mut self, clip: &Clip) -> Result<SourceId, EditError> {
        // From now on the region is different from its copies and from its other
        // halves, so it needs a recording of its own. The file stays the same.
        // A collaborator can bring a deleted region or its track back with Undo.
        // The regions of a take folder all play its take, so they change together.
        let take = match clip.chosen.map(|chosen| chosen.choice) {
            Some(Choice::Take(take)) => Some(take.0),
            _ => None,
        };
        let shares_takes = |record: &Record| {
            let plays = record.object(Field::TAKE);
            let folder = plays.and_then(|plays| folder_of(plays, &self.document));
            folder.is_some() && folder == clip.chosen.map(|chosen| chosen.folder)
        };
        let is_shared = self.document.objects().any(|(id, record)| {
            record.object(Field::SOURCE) == Some(clip.source.0)
                && id != clip.id.0
                && Some(id) != take
                && !shares_takes(record)
        });
        if is_shared {
            let source = self.copy_of_recording(clip.source)?;
            for owner in take.into_iter().chain([clip.id.0]) {
                self.put(owner, Field::SOURCE, Value::Object(source.0));
            }
            Ok(source)
        } else {
            Ok(clip.source)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clock, Loop, Moves, Onset, Person, PersonId, Retiming, TICKS_PER_QUARTER as BEAT};

    fn kit() -> (Editor, [ClipId; 3]) {
        let person = Person {
            id: PersonId::from_raw(1),
            name: "Anna".into(),
            colour: None,
        };
        let mut e = Editor::with_session(person, 1, Clock::fixed(1000));
        let tracks =
            ["Kick", "Room", "Snare"].map(|n| e.add_track(TrackKind::Audio, n, None).unwrap());
        let clips = e
            .group("Record", |e| {
                let mut mic = |i: usize| {
                    let recording = crate::NewRecording {
                        file: FileHash([i as u8; 32]),
                        frames: 96000,
                        beat_zero: 0,
                        bpm: None,
                        follow_tempo: true,
                    };
                    e.add_recording(tracks[i], recording, 0, 0, "")
                };
                Ok([mic(0)?, mic(1)?, mic(2)?])
            })
            .unwrap();
        for pair in tracks.windows(2) {
            let g = e.add_group("Pair", 1, pair).unwrap();
            e.set_group_setting(g, Field::GROUP_QUANTIZE_LOCKED, true)
                .unwrap();
        }
        (e, clips)
    }

    fn map(e: &Editor, c: ClipId) -> FlexMap {
        e.project().flex(e.project().clip(c).unwrap().source)
    }

    #[test]
    fn marker_edits_follow_the_active_lock() {
        let (mut e, [x, y, _]) = kit();
        let point = FlexPoint::new(22000, 24000);
        e.flex(x, &[point], "Move").unwrap();
        assert_eq!(map(&e, x), map(&e, y));
        let old = map(&e, x);
        let clip = e.project().clip(x).unwrap();
        assert_eq!(e.project().onsets(clip, &[]).len(), 2);
        assert!(e.project().audible_onsets(clip, &[]).is_empty());
        e.delete_flex_markers(x, &[point.frame]).unwrap();
        assert_eq!(map(&e, x), map(&e, y));
        // Pasting a region must not change those that are there.
        let there = map(&e, y);
        assert_ne!(there, old);
        e.restore_flex(x, &old).unwrap();
        assert_eq!(map(&e, x), old);
        assert_eq!(map(&e, y), there);
        e.restore_flex(y, &old).unwrap();
        e.with_groups(false, &Default::default(), |e| e.reset_flex(&[x]))
            .unwrap();
        assert!(map(&e, x).is_empty());
        assert_eq!(map(&e, y), old);
        e.reset_flex(&[x]).unwrap();
        assert!(map(&e, y).is_empty());
    }

    #[test]
    fn partners_must_cover_the_same_repeats_and_trims() {
        let (mut e, [x, y, _]) = kit();
        e.loop_clips(&[y], Loop::Until(8 * BEAT)).unwrap();
        assert!(e.quantize_partners(x).unwrap().is_empty());
        e.loop_clips(&[x], Loop::Until(8 * BEAT)).unwrap();
        assert_eq!(e.quantize_partners(x).unwrap(), [y]);
        e.trim_left(&[(x, BEAT)]).unwrap();
        assert!(e.quantize_partners(x).unwrap().is_empty());
    }

    #[test]
    fn copying_different_performances_together_does_not_make_them_one_pass() {
        let (mut e, [x, y, _]) = kit();
        let tracks = [x, y].map(|id| e.project().clip(id).unwrap().track);
        let recording = crate::NewRecording {
            file: FileHash([10; 32]),
            frames: 96000,
            beat_zero: 0,
            bpm: None,
            follow_tempo: true,
        };
        let later = e.add_recording(tracks[1], recording, 0, 0, "").unwrap();
        for track in tracks {
            e.set_track_flex(track, Some(FlexMode::Pitch)).unwrap();
        }
        let copies = [x, later].map(|clip| crate::ClipTarget {
            clip,
            track: e.project().clip(clip).unwrap().track,
            start: 8 * BEAT,
        });
        let copies = e.copy_clips(&copies, false).unwrap();
        assert!(e.quantize_partners(copies[0]).unwrap().is_empty());
    }

    #[test]
    fn a_shared_microphone_only_follows_the_first_reference() {
        let (mut e, [x, y, z]) = kit();
        e.with_groups(true, &Default::default(), |e| {
            e.group("Quantize", |e| {
                e.quantize_audio(x, &[22000], BEAT, 0.5)?;
                e.quantize_audio(z, &[22100], BEAT, 0.5)
            })
        })
        .unwrap();
        assert_eq!(map(&e, x), map(&e, y));
        assert_eq!(map(&e, x).heard_at(22000.), 23000.);
        assert_eq!(map(&e, z).heard_at(22100.), 23050.);
    }

    #[test]
    fn retiming_respects_groups_off() {
        let (mut e, [x, y, _]) = kit();
        let region = Retiming {
            clip: x,
            transients: vec![22000],
            mode: Some(FlexMode::Polyphonic),
        };
        e.with_groups(false, &Default::default(), |e| {
            e.retime(&[region], Moves::Time, "Move", &|onset| Onset {
                at: onset.at + 500.,
                ..onset
            })
        })
        .unwrap();
        assert!(!map(&e, x).is_empty());
        assert!(map(&e, y).is_empty());
    }

    #[test]
    fn boundary_does_not_compete_with_the_first_hit() {
        let (mut e, [x, _, _]) = kit();
        let mode = FlexMode::Slicing;
        e.quantize_recording_with(
            x,
            &[360, 25000],
            BEAT,
            mode,
            QuantizeOptions {
                strength: 0.5,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(map(&e, x).heard_at(360.), 180.);
        e.quantize_recording(x, &[360, 25000], BEAT, mode).unwrap();
        assert_eq!(map(&e, x).heard_at(360.), 0.);
    }

    #[test]
    fn another_grid_moves_the_same_markers_only_once() {
        let (mut e, [x, y, _]) = kit();
        let empty = e.document().clone();
        assert!(e.quantize_audio(x, &[], BEAT, 1.).is_err());
        let mode = FlexMode::Polyphonic;
        let zero = QuantizeOptions {
            strength: 0.,
            ..Default::default()
        };
        e.quantize_recording_with(x, &[11000], BEAT, mode, zero)
            .unwrap();
        assert_eq!(e.document(), &empty);
        for (step, strength, swing, wanted) in [
            (BEAT / 2, 0.5, 0.5, 11500.),
            (BEAT / 2, 1., 0.6, 14400.),
            (BEAT / 4, 0.5, 0.5, 13200.),
        ] {
            let options = QuantizeOptions {
                swing,
                strength,
                range: 0,
            };
            e.with_groups(true, &Default::default(), |e| {
                for (clip, hit) in [(x, 11000), (y, 11090)] {
                    e.quantize_recording_with(clip, &[hit], step, mode, options)
                        .unwrap();
                }
            });
            assert_eq!(map(&e, x), map(&e, y));
            assert_eq!(map(&e, y).heard_at(11000.), wanted);
        }
    }

    #[test]
    fn a_reference_on_the_grid_still_decides_for_its_pass() {
        let (mut e, [x, y, _]) = kit();
        e.with_groups(true, &Default::default(), |e| {
            for (mic, hits) in [(x, vec![24000]), (y, vec![24000, 45000])] {
                e.quantize_recording(mic, &hits, BEAT, FlexMode::Slicing)
                    .unwrap();
            }
        });
        assert_eq!(map(&e, x), map(&e, y));
    }

    #[test]
    fn quantize_keeps_markers_where_nothing_was_detected() {
        let (mut e, [x, y, z]) = kit();
        // Somebody has put a syllable on beat 3.5 that the analysis misses.
        let mode = FlexMode::Slicing;
        let track = e.project().clip(z).unwrap().track;
        e.set_track_flex(track, Some(mode)).unwrap();
        e.with_groups(false, &Default::default(), |e| {
            e.flex(z, &[FlexPoint::new(58000, 60000)], "Move")
        })
        .unwrap();
        e.quantize_recording(z, &[22000, 46000, 74000], BEAT / 2, mode)
            .unwrap();
        assert_eq!(map(&e, z).heard_at(22000.), 24000.);
        assert_eq!(map(&e, z).heard_at(58000.), 60000.);

        // The room microphone hears fewer hits than the one at the drum.
        e.quantize_recording(x, &[22000, 46000], BEAT, mode)
            .unwrap();
        e.quantize_recording(y, &[22000], BEAT, mode).unwrap();
        assert_eq!(map(&e, x).heard_at(46000.), 48000.);
        assert_eq!(map(&e, x), map(&e, y));
    }

    #[test]
    fn hits_that_cannot_leave_their_region_are_counted() {
        let (mut e, [_, _, z]) = kit();
        e.trim_left(&[(z, 25000 * BEAT / 24000)]).unwrap();
        let options = QuantizeOptions::default();
        let done = e
            .quantize_recording_with(z, &[26000], BEAT, FlexMode::Slicing, options)
            .unwrap();
        assert_eq!((done.hits, done.stayed), (0, 1));
        assert!(map(&e, z).is_empty());
    }
}
