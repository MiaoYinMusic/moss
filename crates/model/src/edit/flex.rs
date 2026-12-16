//! Flex Time: moving what is heard inside of a recording.

use std::cell::LazyCell;
use std::collections::HashMap;

use super::clips::SHORTEST;
use super::title;
use crate::flex::CLOSEST;
use crate::mixing::Passes;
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

/// Why [`Editor::slice_clip`] has nothing to do.
pub const NO_CUT: &str = "Moss has found no hits in this region where it could be cut";

/// How far from its place a hit is that has to stay exactly there.
const HELD: f64 = f64::NEG_INFINITY;

/// What an edit of the markers of one region needs to know.
pub(super) struct Flexing {
    clip: Clip,
    recording: Recording,
    map: FlexMap,
    edges: (FlexPoint, FlexPoint),
}

impl FlexMap {
    /// Pin the nearest hits between this marker and its neighbours. With
    /// no hits, the next existing marker or region edge limits the drag.
    pub fn hold_marker(
        &self,
        edges: (FlexPoint, FlexPoint),
        frame: i64,
        hits: impl Iterator<Item = i64>,
    ) -> (Vec<FlexPoint>, [FlexPoint; 2]) {
        let point = |f: i64| FlexPoint::new(f, self.heard_at(f as f64).round() as i64);
        let (first, last) = edges;
        let mut before = self
            .points()
            .iter()
            .rev()
            .find(|p| first.frame < p.frame && p.frame < frame)
            .copied()
            .unwrap_or(first);
        let mut after = self
            .points()
            .iter()
            .find(|p| frame < p.frame && p.frame < last.frame)
            .copied()
            .unwrap_or(last);
        let limits = [before, after];
        for hit in hits {
            if before.frame < hit && hit < frame {
                before = point(hit);
            }
            if frame < hit {
                if hit < after.frame {
                    after = point(hit);
                }
                break;
            }
        }
        let mut points = vec![point(frame)];
        if before != limits[0] {
            points.insert(0, before);
        }
        if after != limits[1] {
            points.push(after);
        }
        (points, [before, after])
    }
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
            if done.hits > 0 || scope.is_some_and(|s| s.passes.changed.contains(&source)) {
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
            editor.edit_markers(clip, new.points())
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
            editor.edit_markers(clip, &points)
        })
    }

    /// Lets regions sound as they were recorded.
    pub fn reset_flex(&mut self, clips: &[ClipId]) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Reset Flex Edits", |editor| {
            for clip in clips {
                editor.settle();
                editor.edit_markers(*clip, &[])?;
            }
            Ok(())
        })
    }

    /// Gives a region exactly these markers, as another one had them.
    pub fn restore_flex(&mut self, clip: ClipId, map: &FlexMap) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Flex Markers", |editor| {
            editor.put_flex(&[clip], map.points())
        })
    }

    fn edit_markers(&mut self, first: ClipId, points: &[FlexPoint]) -> Result<(), EditError> {
        let mode = self.find_track(self.find_clip(first)?.track)?.flex;
        let others = self.active_partners(first)?;
        let pass: Vec<_> = [first].into_iter().chain(others).collect();
        self.put_flex(&pass, points)?;
        if !points.is_empty()
            && let Some(mode) = mode
        {
            for id in pass {
                self.enable_timing(self.find_clip(id)?.track, mode)?;
            }
        }
        Ok(())
    }

    fn active_partners(&self, id: ClipId) -> Result<Vec<ClipId>, EditError> {
        if self.gesture.as_ref().is_some_and(|g| !g.active) {
            return Ok(Vec::new());
        }
        self.quantize_partners(id)
    }

    /// The other regions of the recording pass of this one, on its track and those that
    /// are Quantize Locked with it, as far as they hang together on the timeline. They
    /// all get the same markers. Fails if one of them would not sound together with the
    /// others then.
    ///
    /// What lies at the same place belongs to a pass, whoever recorded or imported it,
    /// and however long its file is. What was recorded together belongs to it also after
    /// it was moved.
    pub fn quantize_partners(&self, id: ClipId) -> Result<Vec<ClipId>, EditError> {
        let clip = self.find_clip(id)?;
        let project = self.project();
        if self.document.record(clip.source.0).is_none() {
            return Err(EditError::NoSuchSource(clip.source));
        }
        let Some(recording) = project.recording(clip.source) else {
            return Ok(Vec::new());
        };
        let first = (&clip, recording);
        let mut rest: Vec<_> = project
            .linked_tracks(clip.track, Field::GROUP_QUANTIZE_LOCKED)
            .into_iter()
            .flat_map(|track| project.clips_on(track))
            .filter(|c| c.id != id)
            .filter_map(|c| Some((c, project.recording(c.source)?)))
            .collect();
        // One pass creates its sources in the same change. A region that became
        // different from its copies has a source of its own since then, so look
        // for the oldest one with the same file, also if nothing plays it now.
        let created = LazyCell::new(|| {
            let mut all: HashMap<FileHash, ChangeId> = HashMap::new();
            for (_, record) in self.document.objects() {
                if let Some(Birth::Recording(birth)) = record.birth() {
                    let first = all.entry(birth.file).or_insert(record.created());
                    *first = record.created().min(*first);
                }
            }
            all
        });
        let is_one_pass = |a: Audio, b: Audio| {
            let Some([start, end]) = heard_together(a, b) else {
                return false;
            };
            // Copies of other parts of a pass can meet where one track was cut later.
            let is_same_moment = || {
                start[0].min(end[0]) < start[1].max(end[1])
                    && start[1].min(end[1]) < start[0].max(end[0])
            };
            !is_apart(start)
                || !is_apart(end)
                || (is_same_moment() && created.get(&a.1.file) == created.get(&b.1.file))
        };
        let mut found = vec![first];
        let mut next = 0;
        while let Some(&one) = found.get(next) {
            for other in rest.extract_if(.., |other| is_one_pass(one, *other)) {
                if let Some(why) = difference(one, other) {
                    let name = |c: &Clip| {
                        let track = project.track(c.track);
                        track.map_or(String::new(), |t| format!("‘{}’", t.name))
                    };
                    return Err(EditError::NotTogether {
                        clips: [one.0.id, other.0.id],
                        names: [name(one.0), name(other.0)],
                        why,
                    });
                }
                found.push(other);
            }
            next += 1;
        }
        Ok(found[1..].iter().map(|(c, _)| c.id).collect())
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
            if options.strength == 0.0 {
                return editor.flexing(clip).map(|_| done);
            }
            let bars = editor.project.bars().clone();
            let to_the_grid = |at| options.place(lines, &bars, at);
            let scope = editor.gesture.as_mut();
            let mut passes = scope.map_or_else(Default::default, |s| std::mem::take(&mut s.passes));
            let found = editor.move_pass(clip, transients, &to_the_grid, &mut passes, &mut done);
            if let Some(scope) = &mut editor.gesture {
                scope.passes = passes;
            }
            match found? {
                true => Ok(done),
                false => Err(EditError::Impossible(
                    "Moss has found no hits. Choose another recording or extend the region.",
                )),
            }
        })
    }

    /// Splits a region at these frames of its file. Returns all parts. Fails with
    /// [`NO_CUT`] if there are none inside, such as after somebody else has sliced it.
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
                1 => Err(EditError::Impossible(NO_CUT)),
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

    fn audible_flexing(&self, id: ClipId) -> Result<Flexing, EditError> {
        let mut f = self.flexing(id)?;
        if self.find_track(f.clip.track)?.flex.is_none() {
            f.map = FlexMap::default();
            let plain = |p: FlexPoint| FlexPoint::new(p.heard_at, p.heard_at);
            f.edges = (plain(f.edges.0), plain(f.edges.1));
        }
        Ok(f)
    }

    /// Gives all these regions exactly these markers of the first one, with the very same
    /// frames of the file. Moving the hits of each microphone by itself would change the
    /// delay between them.
    fn put_flex(&mut self, pass: &[ClipId], points: &[FlexPoint]) -> Result<(), EditError> {
        // Who puts hits on the grid wants them to stay there.
        let mut follows = !points.is_empty();
        let mut length = None;
        let mut maps = Vec::new();
        for &id in pass {
            let Flexing {
                clip,
                recording: Recording { frames, .. },
                map,
                ..
            } = self.audible_flexing(id)?;
            let frames = frames.min(i64::MAX as u64) as i64;
            let length = *length.get_or_insert(frames);
            maps.push((id, fit(points, length, &map, frames)));
            follows &= self.project.flex(clip.source).is_empty()
                && !clip.follow_tempo
                && clip.time.song.from(clip.start, clip.end())
                    == clip.time.source.from(clip.source_start, clip.source_end);
        }
        for (id, points) in maps {
            // Regions can share a take.
            self.settle();
            let clip = self.find_clip(id)?;
            if points != self.project.flex(clip.source).points() {
                let source = self.unique_recording(&clip)?;
                if source == clip.source {
                    self.change_markers(source, &points);
                } else {
                    for point in &points {
                        self.put_marker(source, point);
                    }
                }
            }
            if follows {
                self.put(id, Field::PLACEMENT, clip.placement());
                self.put(id, Field::FOLLOW_TEMPO, true);
            }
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

    /// Moves the hits of a recording to where `to` says in ticks of the timeline, and its
    /// whole pass with them. Others that move along with a hit count too. Changes
    /// nothing unless one of them gets there. Returns whether there are any.
    pub(super) fn move_pass(
        &mut self,
        id: ClipId,
        transients: &[i64],
        to: &dyn Fn(f64) -> f64,
        passes: &mut Passes,
        done: &mut crate::Retimed,
    ) -> Result<bool, EditError> {
        let mut others = self.active_partners(id)?;
        let decided = passes.decided.get(&id).cloned().unwrap_or_default();
        // A microphone in two groups only follows the first reference.
        others.retain(|id| passes.decided.get(id).map_or(&[][..], |d| d) == decided);
        let f = self.audible_flexing(id)?;
        let is_free = |frame: &i64| {
            !decided.iter().any(|range| range.contains(frame))
                && !passes.hits.contains(&(f.clip.source, *frame))
        };
        let free = transients
            .iter()
            .copied()
            .filter(is_free)
            .collect::<Vec<_>>();
        let target = |frame| {
            let tick = f.tick_of(frame);
            let is_free = is_free(&frame);
            let wanted = if is_free { to(tick) } else { tick };
            let heard_at = f.clip.frame_of_tick(&f.recording, wanted).round() as i64;
            let distance = if is_free { (wanted - tick).abs() } else { HELD };
            (FlexPoint::new(frame, heard_at), distance)
        };
        let frames = f.map.hit_frames(f.edges, free.iter().copied());
        let hits: Vec<_> = frames.into_iter().map(target).collect();
        if hits.iter().all(|(_, distance)| *distance == HELD) {
            return Ok(!hits.is_empty() || !decided.is_empty() || free.len() < transients.len());
        }

        let points = f.quantized(&hits);
        let new = FlexMap::of(&points);
        let heard = |p: &FlexPoint| f.map.heard_at(p.frame as f64).round() as i64;
        let (mut moved, mut arrived) = (0, false);
        for (hit, distance) in &hits {
            if new.heard_at(hit.frame as f64).round() as i64 != heard(hit) {
                moved += 1;
            }
            if *distance > 0. && hit.heard_at != heard(hit) {
                match points.binary_search(hit) {
                    Ok(_) => arrived = true,
                    Err(_) => done.stayed += 1,
                }
            }
        }
        let pass: Vec<_> = [id].into_iter().chain(others).collect();
        if arrived {
            done.hits += moved;
            self.put_flex(&pass, &points)?;
            if pass.len() > 1 {
                self.slice_together(&pass)?;
            }
            self.settle();
        }
        for id in pass {
            let clip = self.find_clip(id)?;
            let range = f.edges.0.frame..=f.edges.1.frame;
            passes.decided.entry(id).or_default().push(range);
            if arrived {
                passes.changed.insert(clip.source);
            }
            // Other regions can show the same take. An ordinary copy has kept the old
            // source if this one has moved, and otherwise still has to decide for itself.
            if arrived || clip.chosen.is_some() {
                let frames = hits.iter().map(|(p, _)| (clip.source, p.frame));
                passes.hits.extend(frames);
            }
        }
        Ok(true)
    }

    fn slice_together(&mut self, pass: &[ClipId]) -> Result<(), EditError> {
        for &id in pass {
            let track = self.find_clip(id)?.track;
            if FlexMode::allows_reverse(self.find_track(track)?.flex)
                && self.project.check_timing(track).is_err()
            {
                return Err(EditError::Impossible(
                    "Quantize Locked moves all tracks of this group. Turn off Reverse on each of \
                     them first.",
                ));
            }
            self.set_track_flex(track, Some(FlexMode::Slicing))?;
        }
        Ok(())
    }
}

/// The markers of a file with `length` frames for another one of the same pass. A file
/// cannot have markers behind its end, so a shorter one gets its last one there. A
/// longer one keeps its own for the rest.
fn fit(points: &[FlexPoint], length: i64, own: &FlexMap, frames: i64) -> Vec<FlexPoint> {
    let mut new = points.to_vec();
    if points.is_empty() || length == frames {
        return new;
    }
    let end = length.min(frames);
    let map = FlexMap::of(points);
    let heard_at = map.heard_at(end as f64).round() as i64;
    let edge = match heard_at <= end {
        true => FlexPoint::new(end, heard_at),
        false => FlexPoint::new(map.frame_at(end as f64).round() as i64, end),
    };
    let rest = own
        .points()
        .iter()
        .filter(|p| p.frame > length && p.follows(&edge));
    let rest: Vec<_> = rest.copied().collect();
    if rest.is_empty() && points.iter().all(|p| p.frame <= end && p.heard_at <= end) {
        return new;
    }
    new.retain(|p| edge.follows(p));
    new.push(edge);
    new.extend(rest);
    new
}

type Audio<'a> = (&'a Clip, &'a Recording);

/// The frames that two regions on different tracks play where they begin and where they
/// end to sound at the same time.
fn heard_together((a, r): Audio, (b, s): Audio) -> Option<[[f64; 2]; 2]> {
    let (start, end) = (a.start.max(b.start), a.end().min(b.end()));
    let frames = |tick| [(a, r), (b, s)].map(|(c, r)| c.frame_of_tick(r, tick as f64));
    (a.track != b.track && start < end).then(|| [start, end].map(frames))
}

/// A trim of a recording that does not follow the tempo is rounded.
fn is_apart([a, b]: [f64; 2]) -> bool {
    (a - b).abs() > CLOSEST as f64
}

/// Why the same markers would not keep two such regions together.
fn difference(one: Audio, other: Audio) -> Option<&'static str> {
    let ((a, r), (b, s)) = (one, other);
    if heard_together(one, other)?.into_iter().any(is_apart) {
        let playback = |c: &Clip| (c.stretch, c.follow_tempo, c.reversed);
        return Some(if playback(a) != playback(b) {
            "they are stretched, reversed or follow the tempo differently"
        } else if r.tempo != s.tempo {
            "their recorded tempos differ"
        } else {
            "one has been moved against the other"
        });
    }
    let repeats = |c: &Clip| c.repeats_until > c.end();
    if (repeats(a) || repeats(b))
        && (a.start, a.length, a.repeats_until) != (b.start, b.length, b.repeats_until)
    {
        return Some("their loops differ in length or end");
    }
    None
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
    fn tick_of(&self, frame: i64) -> f64 {
        let heard_at = self.map.heard_at(frame as f64);
        self.clip.tick_of_frame(&self.recording, heard_at)
    }

    /// The markers of the recording once its hits are there, without those that
    /// would stretch the sound too much.
    fn quantized(&self, hits: &[(FlexPoint, f64)]) -> Vec<FlexPoint> {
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
        let held = [(first, HELD)];
        let mut inside: Vec<(FlexPoint, f64)> = held.to_vec();
        for hit in reachable.iter().chain(&[(last, HELD)]) {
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
                } else if hit.1 == HELD {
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
    fn manual_markers_follow_the_locked_pair() {
        let (mut e, [a, b, c]) = kit();
        let track = |e: &Editor, c| e.project().clip(c).unwrap().track;
        let (first, second) = (track(&e, a), track(&e, b));
        e.set_track_flex(first, Some(FlexMode::Polyphonic)).unwrap();
        e.flex(a, &[FlexPoint::new(24000, 30000)], "Move").unwrap();
        assert_eq!(map(&e, a), map(&e, b));
        assert!(map(&e, c).is_empty());
        e.delete_flex_markers(a, &[24000]).unwrap();
        assert_eq!(map(&e, a), map(&e, b));
        for track in [first, second] {
            let flex = e.project().track(track).unwrap().flex;
            assert_eq!(flex, Some(FlexMode::Polyphonic));
        }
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

    fn place(e: &mut Editor, clip: ClipId, start: Ticks) {
        let track = e.project().clip(clip).unwrap().track;
        let target = crate::ClipTarget { clip, track, start };
        e.move_clips(&[target]).unwrap();
    }

    #[test]
    fn a_pass_that_cannot_share_its_markers_stays_as_it_is() {
        let edits: [fn(&mut Editor, ClipId); 4] = [
            |e, y| e.loop_clips(&[y], Loop::Until(8 * BEAT)).unwrap(),
            |e, y| place(e, y, 100),
            |e, y| {
                e.set_follow_tempo(&[y], false).unwrap();
                e.set_bpm(crate::Bpm::new(119.).unwrap()).unwrap();
            },
            |e, y| e.set_region_stretch(&[y], 150.).unwrap(),
        ];
        for (edit, reason) in edits
            .into_iter()
            .zip(["loops", "moved", "tempo", "stretched"])
        {
            let (mut e, [x, y, _]) = kit();
            let marker = FlexPoint::new(22000, 23000);
            e.flex(x, &[marker], "Move").unwrap();
            edit(&mut e, y);
            let before = e.project().clone();
            let region = Retiming {
                clip: x,
                transients: vec![46000],
                mode: Some(FlexMode::Slicing),
            };
            let later = |o: Onset| Onset {
                at: o.at + 500.,
                ..o
            };
            let all = |e: &mut Editor| {
                [
                    e.quantize_recording(x, &[46000], BEAT, FlexMode::Slicing),
                    e.quantize_recording(y, &[46000], BEAT, FlexMode::Slicing),
                    e.retime(std::slice::from_ref(&region), Moves::Time, "", &later)
                        .map(drop),
                    e.flex(x, &[FlexPoint::new(46000, 47000)], "Move"),
                    e.delete_flex_markers(x, &[22000]),
                    e.reset_flex(&[x]),
                ]
            };
            for result in all(&mut e) {
                let text = result.unwrap_err().to_string();
                assert!(text.contains("‘Kick’") && text.contains("‘Room’"), "{text}");
                assert!(text.contains(reason), "{text}");
                assert!(e.project() == &before);
            }
            // Without the lock, each one is free.
            let free = e.with_groups(false, &Default::default(), all);
            assert!(free.iter().all(Result::is_ok), "{free:?}");
        }
    }

    #[test]
    fn different_trims_of_a_pass_share_one_map() {
        // The first microphone is cut in two. Each half decides about its own hits.
        let (mut e, [x, y, z]) = kit();
        let halves = e.split_clips(&[x], 2 * BEAT).unwrap();
        let halves = [x, *halves.last().unwrap()];
        assert_eq!(e.quantize_partners(halves[1]).unwrap().len(), 2);
        let hits = [22000, 46500, 50500, 73000];
        e.with_groups(true, &Default::default(), |e| {
            for (clip, late) in [(halves[0], 0), (halves[1], 0), (y, 90)] {
                let hits = hits.map(|hit| hit + late);
                e.quantize_recording(clip, &hits, BEAT / 2, FlexMode::Slicing)
                    .unwrap();
            }
        });
        for (hit, at) in [(22000., 24000.), (50500., 48000.), (73000., 72000.)] {
            assert_eq!(map(&e, y).heard_at(hit), at);
        }
        assert_eq!(map(&e, halves[0]), map(&e, y));
        assert_eq!(map(&e, halves[1]), map(&e, y));
        assert!(map(&e, z).is_empty());

        // The room was open before the drum. It decides about what it plays alone.
        let (mut e, [x, y, _]) = kit();
        e.trim_left(&[(x, BEAT + BEAT / 2)]).unwrap();
        e.with_groups(true, &Default::default(), |e| {
            for (clip, late) in [(x, 0), (y, 90)] {
                let hits = [22000, 46500, 73000].map(|hit| hit + late);
                e.quantize_recording(clip, &hits, BEAT, FlexMode::Slicing)
                    .unwrap();
            }
        });
        assert_eq!(map(&e, x), map(&e, y));
        for (hit, at) in [(22090., 24000.), (46500., 48000.), (73000., 72000.)] {
            assert_eq!(map(&e, y).heard_at(hit), at);
        }
        e.reset_flex(&[x]).unwrap();
        assert!(map(&e, y).is_empty());
    }

    #[test]
    fn trims_are_compared_by_what_is_heard() {
        let (mut e, [x, y, _]) = kit();
        e.set_follow_tempo(&[x, y], false).unwrap();
        e.set_bpm(crate::Bpm::new(97.3).unwrap()).unwrap();
        e.trim_left(&[(x, BEAT / 3 + 1)]).unwrap();
        assert_eq!(e.quantize_partners(x).unwrap(), [y]);

        // Two parts of the pass that only touch, as one track was cut later.
        let (mut e, [x, y, _]) = kit();
        let start = e.project().clip(y).unwrap().end() - 500;
        place(&mut e, x, start);
        assert!(e.quantize_partners(x).unwrap().is_empty());
    }

    fn import(e: &mut Editor, track: TrackId, file: u8, frames: u64, at: Ticks) -> ClipId {
        let recording = crate::NewRecording {
            file: FileHash([file; 32]),
            frames,
            beat_zero: 0,
            bpm: None,
            follow_tempo: false,
        };
        e.add_recording(track, recording, at, at, "").unwrap()
    }

    #[test]
    fn the_lock_holds_what_lies_at_the_same_place() {
        let (mut e, [x, y, _]) = kit();
        let track = e.project().clip(y).unwrap().track;
        let later = import(&mut e, track, 10, 96000, 0);
        let elsewhere = import(&mut e, track, 11, 96000, BEAT);
        assert_eq!(e.quantize_partners(x).unwrap(), [y, later]);
        assert!(e.quantize_partners(elsewhere).unwrap().is_empty());
        // What was recorded with it is missed when it was moved.
        place(&mut e, y, BEAT);
        assert!(e.quantize_partners(x).is_err());
    }

    #[test]
    fn stems_of_different_length_stay_together() {
        // Each file was imported by itself, as from the window.
        let person = Person {
            id: PersonId::from_raw(1),
            name: "Anna".into(),
            colour: None,
        };
        let mut e = Editor::with_session(person, 1, Clock::fixed(1000));
        let lengths = [120000, 96000, 75000];
        let stems: Vec<_> = lengths
            .iter()
            .enumerate()
            .map(|(i, &frames)| {
                let track = e.add_track(TrackKind::Audio, "", None).unwrap();
                import(&mut e, track, i as u8, frames, 0)
            })
            .collect();
        let tracks: Vec<_> = e.project().tracks.keys().copied().collect();
        let group = e.add_group("Stems", 1, &tracks).unwrap();
        e.set_group_setting(group, Field::GROUP_QUANTIZE_LOCKED, true)
            .unwrap();
        let together = |e: &Editor| {
            for (pair, frames) in stems.windows(2).zip([96000, 75000]) {
                for heard in (0..frames).step_by(500) {
                    let [a, b] = [0, 1].map(|i| map(e, pair[i]).frame_at(heard as f64));
                    assert!((a - b).abs() <= 1. || a.min(b) >= frames as f64, "{heard}");
                }
            }
        };
        let hits = [22000, 46500, 74000, 97500];
        // The shorter ones decide first, and then the rest of the longest.
        for first in [0, 2] {
            let mut order = stems.clone();
            order.rotate_left(first);
            e.with_groups(true, &Default::default(), |e| {
                for &stem in &order {
                    e.quantize_recording(stem, &hits, BEAT, FlexMode::Slicing)
                        .unwrap();
                }
            });
            together(&e);
            for (hit, at) in [(22000., 24000.), (46500., 48000.), (97500., 96000.)] {
                assert_eq!(map(&e, stems[0]).heard_at(hit), at);
            }
            // The end of the shortest keeps what the longest one plays later.
            e.flex(stems[2], &[FlexPoint::new(30000, 32000)], "Move")
                .unwrap();
            together(&e);
            assert_eq!(map(&e, stems[0]).heard_at(97500.), 96000.);
            e.reset_flex(&[stems[first]]).unwrap();
            assert!(stems.iter().all(|&stem| map(&e, stem).is_empty()));
        }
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
    fn a_copy_off_the_grid_moves_although_the_first_is_on_it() {
        let (mut e, [_, _, z]) = kit();
        let track = e.project().clip(z).unwrap().track;
        let copy = crate::ClipTarget {
            clip: z,
            track,
            start: 8 * BEAT + 500,
        };
        let copy = e.copy_clips(&[copy], false).unwrap()[0];
        e.with_groups(true, &Default::default(), |e| {
            for clip in [z, copy] {
                e.quantize_recording(clip, &[24000, 48000], BEAT, FlexMode::Slicing)
                    .unwrap();
            }
        });
        assert!(map(&e, z).is_empty());
        assert!(!map(&e, copy).is_empty());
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
