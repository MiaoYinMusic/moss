//! Flex Time: moving what is heard inside of a recording.

use super::clips::SHORTEST;
use super::title;
use crate::change_table::Record;
use crate::project::flex::CLOSEST;
use crate::project::mixing::Passes;
use crate::project::takes::folder_of;
use crate::project::value::Birth;
use crate::{
    ChangeKind, Choice, Clip, ClipId, EditError, Editor, Field, FlexId, FlexMap, FlexMode,
    FlexPoint, QuantizeOptions, Recording, SourceId, TakeId, Ticks, TrackId, TrackKind, Value,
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
    pub(super) fn moved(
        &self,
        edges: (FlexPoint, FlexPoint),
        points: &[FlexPoint],
    ) -> Result<Self, EditError> {
        let (first, last) = edges;
        for point in points {
            if !(first.frame..=last.frame).contains(&point.frame)
                || !(first.heard_at..=last.heard_at).contains(&point.heard_at)
            {
                return Err(EditError::OutOfRange(
                    "a flex marker must lie inside of its region",
                ));
            }
        }
        self.with(edges, points)
            .ok_or(EditError::OutOfRange("flex markers cannot pass each other"))
    }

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
        let stays = |p: &&FlexPoint| !p.gives_way_to(frame);
        let mut markers = self.points().iter().filter(stays);
        let mut before = (markers.clone().rev())
            .find(|p| first.frame < p.frame && p.frame < frame)
            .copied()
            .unwrap_or(first);
        let mut after = markers
            .find(|p| frame < p.frame && p.frame < last.frame)
            .copied()
            .unwrap_or(last);
        let limits = [before, after];
        let gives_way = |hit: &i64| {
            let marker = self.points().binary_search_by_key(hit, |p| p.frame);
            marker.is_ok_and(|i| self.points()[i].gives_way_to(frame))
        };
        let hits = hits.filter(|hit| !gives_way(hit));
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
    /// switches Flex off: the markers stay and are not heard. Microphones that are
    /// Quantize Locked only stay together in the same mode.
    pub fn set_track_flex(
        &mut self,
        track: TrackId,
        mode: Option<FlexMode>,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Flex Mode", |editor| {
            super::check_kind(editor.find_track(track)?, TrackKind::Audio)?;
            for id in editor.locked_tracks(track) {
                if editor.find_track(id)?.kind != TrackKind::Audio {
                    continue;
                }
                if id != track && !FlexMode::allows_reverse(mode) {
                    editor.check_locked_reverse(id)?;
                }
                editor.put_flex_mode(id, mode)?;
            }
            Ok(())
        })
    }

    /// Nobody expects that regions on another track turn round.
    fn check_locked_reverse(&self, track: TrackId) -> Result<(), EditError> {
        if FlexMode::allows_reverse(self.find_track(track)?.flex)
            && self.project.check_timing(track).is_err()
        {
            return Err(EditError::Impossible(
                "Quantize Locked moves all tracks of this group. Turn off Reverse on each of \
                 them first.",
            ));
        }
        Ok(())
    }

    fn put_flex_mode(&mut self, track: TrackId, mode: Option<FlexMode>) -> Result<(), EditError> {
        let now = self.find_track(track)?;
        // Switched off, it is written as a negative number.
        let before = || Some(-now.flex.or(now.flex_before)?.number());
        let number = mode.map(FlexMode::number).or_else(before);
        if FlexMode::allows_reverse(now.flex) != FlexMode::allows_reverse(mode) {
            let anchors: Vec<_> = self
                .project
                .clips_on(track)
                .filter(|c| c.reverse && c.chosen.is_none())
                .map(|c| (c.id, c.placement_for(FlexMode::allows_reverse(mode))))
                .collect();
            for (id, placement) in anchors {
                self.put(id, Field::PLACEMENT, placement);
            }
        }
        self.put(track, Field::FLEX, number);
        Ok(())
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

    /// Never silence corrections on another region or a linked track.
    pub fn enable_timing(&mut self, track: TrackId, mode: FlexMode) -> Result<(), EditError> {
        if self.find_track(track)?.flex.is_none() {
            self.project.check_timing(track)?;
            self.set_track_flex(track, Some(self.timing_mode(track, mode)))?;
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
            let new = flexing.map.moved(flexing.edges, points)?;
            editor.edit_markers(clip, &new)
        })
    }

    /// Removes the markers at these frames. What they held moves back to where
    /// the markers around them want it.
    pub fn delete_flex_markers(&mut self, clip: ClipId, frames: &[i64]) -> Result<(), EditError> {
        let label = title(
            frames.len(),
            "Delete Flex Marker",
            "Delete {n} Flex Markers",
        );
        self.edit(ChangeKind::Edit, &label, |editor| {
            let flexing = editor.flexing(clip)?;
            let mut points = flexing.map.points().to_vec();
            points.retain(|point| !frames.contains(&point.frame));
            editor.edit_markers(
                clip,
                &FlexMap::of(&points).marking(|f| flexing.map.is_release(f)),
            )
        })
    }

    /// Lets regions sound as they were recorded.
    pub fn reset_flex(&mut self, clips: &[ClipId]) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Reset Flex Edits", |editor| {
            for clip in clips {
                editor.settle();
                editor.edit_markers(*clip, &FlexMap::default())?;
            }
            Ok(())
        })
    }

    /// Gives a region exactly these markers, as another one had them.
    pub fn restore_flex(&mut self, clip: ClipId, map: &FlexMap) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Flex Markers", |editor| {
            editor.put_flex(&[clip], map)
        })
    }

    pub(super) fn edit_markers(
        &mut self,
        first: ClipId,
        points: &FlexMap,
    ) -> Result<(), EditError> {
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

    /// The other microphones may also be playing comps. Resolve the same
    /// performance on each, without writing any playback choices.
    pub(super) fn flex_take(
        &mut self,
        c: &Clip,
        take: TakeId,
        map: &FlexMap,
    ) -> Result<(), EditError> {
        self.group("Move Pitch Notes", |e| {
            let original = e.find_clip(c.id)?;
            let folder = e
                .project
                .takes_of(&original)
                .ok_or(EditError::Impossible("choose a take folder"))?;
            let parts = folder.parts(Choice::Take(take));
            let partners = e.partners_in_choice(&original, None, &parts)?;
            let mut pass = vec![(c.id, Some(take))];
            for partner in partners {
                if let Some((_, other)) = partner.takes.iter().find(|(id, _)| *id == take) {
                    pass.push((partner.clip.id, *other));
                }
            }
            e.put_pass(&pass, map)
        })
    }

    fn active_partners(&self, id: ClipId) -> Result<Vec<ClipId>, EditError> {
        if self.gesture.as_ref().is_some_and(|g| !g.active) {
            return Ok(Vec::new());
        }
        self.quantize_partners(id)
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
            let to_the_grid = |_, at| Some(options.place(lines, &bars, at));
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
    fn put_flex(&mut self, pass: &[ClipId], points: &FlexMap) -> Result<(), EditError> {
        let members: Vec<_> = pass.iter().map(|&id| (id, None)).collect();
        self.put_pass(&members, points)
    }

    fn put_pass(
        &mut self,
        pass: &[(ClipId, Option<TakeId>)],
        points: &FlexMap,
    ) -> Result<(), EditError> {
        // Who puts hits on the grid wants them to stay there.
        let mut follows = !points.is_empty();
        let mut length = None;
        let mut maps = Vec::new();
        for &(id, take) in pass {
            let clip = self.member(id, take)?;
            check_one_recording(&clip)?;
            let frames = self
                .project
                .recording(clip.source)
                .ok_or(EditError::WrongKind("choose audio"))?
                .frames;
            let map = if self.find_track(clip.track)?.flex.is_some() {
                self.project.flex(clip.source)
            } else {
                FlexMap::default()
            };
            let frames = frames.min(i64::MAX as u64) as i64;
            let length = *length.get_or_insert(frames);
            maps.push((id, take, fit(points, length, &map, frames)));
            follows &= self.project.flex(clip.source).is_empty()
                && !clip.follow_tempo
                && clip.is_at_its_tempo();
        }
        for (id, take, points) in maps {
            // Regions can share a take.
            self.settle();
            let clip = self.member(id, take)?;
            if points != self.project.flex(clip.source) {
                self.put_markers(&clip, &points)?;
            }
            if follows {
                self.put(id, Field::PLACEMENT, clip.placement());
                self.put(id, Field::FOLLOW_TEMPO, true);
            }
        }
        Ok(())
    }

    fn member(&self, id: ClipId, take: Option<TakeId>) -> Result<Clip, EditError> {
        let mut clip = self.find_clip(id)?;
        if let Some(id) = take {
            let take = self
                .project
                .takes_of(&clip)
                .and_then(|f| f.take(id))
                .ok_or(EditError::Impossible("choose a current take"))?;
            if let Some(chosen) = &mut clip.chosen {
                chosen.choice = Choice::Take(id);
            }
            clip.source = take.source;
        }
        Ok(clip)
    }

    /// Gives these recordings the markers of the first of them that has any. A recording is
    /// a region, or a take of its folder. Returns the regions of those that have changed.
    pub(super) fn share_markers_of(
        &mut self,
        members: &[(ClipId, Option<TakeId>)],
    ) -> Result<Vec<ClipId>, EditError> {
        let mut recordings = Vec::new();
        for &(id, take) in members {
            let clip = self.member(id, take)?;
            let frames = self.project.recording(clip.source).map_or(0, |r| r.frames);
            recordings.push((clip, frames.min(i64::MAX as u64) as i64));
        }
        let maps = recordings.iter();
        let mut maps = maps.map(|(clip, frames)| (self.project.flex(clip.source), *frames));
        let Some((lead, length)) = maps.find(|(map, _)| !map.is_empty()) else {
            return Ok(Vec::new());
        };
        drop(maps);
        let mut changed = Vec::new();
        for (clip, frames) in recordings {
            let own = self.project.flex(clip.source);
            let points = fit(&lead, length, &own, frames);
            if points == own {
                continue;
            }
            self.put_markers(&clip, &points)?;
            if !clip.follow_tempo && clip.is_at_its_tempo() {
                self.put(clip.id, Field::PLACEMENT, clip.placement());
                self.put(clip.id, Field::FOLLOW_TEMPO, true);
            }
            self.settle();
            self.put_fallback(clip.id)?;
            self.settle();
            changed.push(clip.id);
        }
        Ok(changed)
    }

    fn put_markers(&mut self, clip: &Clip, points: &FlexMap) -> Result<(), EditError> {
        let source = self.unique_recording(clip)?;
        if source == clip.source {
            self.change_markers(source, points);
        } else {
            self.copy_markers(source, points);
        }
        Ok(())
    }

    pub(super) fn copy_markers(&mut self, source: SourceId, map: &FlexMap) {
        for point in map.points() {
            self.put_marker(source, point, map.is_release(point.frame));
        }
    }

    fn change_markers(&mut self, source: SourceId, map: &FlexMap) {
        let events = self.project.events.get(&source);
        let old = events.map_or(Vec::new(), |events| events.flex.clone());
        let mut missing = map.points().to_vec();
        // Of two on one frame, the project shows the last one.
        for marker in old.iter().rev() {
            match missing.binary_search_by_key(&marker.frame, |point| point.frame) {
                Ok(index) => {
                    let heard_at = missing.remove(index).heard_at;
                    let release = map.is_release(marker.frame);
                    if release != marker.pitch_end {
                        self.put(marker.id, Field::PITCH_END, release);
                    }
                    if heard_at != marker.heard_at {
                        self.put(marker.id, Field::START, heard_at);
                    }
                }
                // Also what the project has left out after a merge.
                Err(_) => self.put(marker.id, Field::DELETED, true),
            }
        }
        for point in &missing {
            self.put_marker(source, point, map.is_release(point.frame));
        }
    }

    fn put_marker(&mut self, source: SourceId, point: &FlexPoint, release: bool) {
        let id = FlexId(self.new_id());
        let birth = Birth::FlexMarker {
            source,
            frame: point.frame,
            heard_at: point.heard_at,
        };
        self.put(id, Field::BIRTH, birth);
        if release {
            self.put(id, Field::PITCH_END, true);
        }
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
        to: &dyn Fn(i64, f64) -> Option<f64>,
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
            // Omitting a hit would stretch it between its neighbours. A held
            // point wins even if a selected hit wants exactly the same place.
            if is_free(&frame)
                && let Some(wanted) = to(frame, tick)
            {
                let heard_at = f.clip.frame_of_tick(&f.recording, wanted).round() as i64;
                (FlexPoint::new(frame, heard_at), (wanted - tick).abs())
            } else {
                (
                    FlexPoint::new(frame, f.map.heard_at(frame as f64).round() as i64),
                    HELD,
                )
            }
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
                if *distance == HELD {
                    return Err(EditError::Impossible(
                        "Choose hits further apart so unselected hits stay in place.",
                    ));
                }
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
            let new = f.with_releases(points, &hits);
            self.put_flex(&pass, &new)?;
            if pass.len() > 1 {
                let track = f.clip.track;
                let mode = self.timing_mode(track, FlexMode::Slicing);
                if mode != FlexMode::Pitch {
                    self.check_locked_reverse(track)?;
                }
                self.set_track_flex(track, Some(mode))?;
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

    fn timing_mode(&self, track: TrackId, fallback: FlexMode) -> FlexMode {
        let pitch = self.locked_tracks(track).into_iter().any(|id| {
            self.project
                .track(id)
                .is_some_and(|t| t.flex == Some(FlexMode::Pitch))
        });
        if pitch { FlexMode::Pitch } else { fallback }
    }
}

/// The markers of a file with `length` frames for another one of the same pass. A file
/// cannot have markers behind its end, so a shorter one gets its last one there. A
/// longer one keeps its own for the rest.
fn fit(map: &FlexMap, length: i64, own: &FlexMap, frames: i64) -> FlexMap {
    let points = map.points();
    if points.is_empty() || length == frames {
        return map.clone();
    }
    let end = length.min(frames);
    let mut new = points.to_vec();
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
        return map.clone();
    }
    new.retain(|p| edge.follows(p));
    new.push(edge);
    new.extend(rest);
    FlexMap::of(&new).marking(|f| {
        if f > length {
            own.is_release(f)
        } else {
            map.is_release(f)
        }
    })
}

impl Clip {
    /// Whether it makes no difference yet if it follows the tempo.
    fn is_at_its_tempo(&self) -> bool {
        self.time.song.from(self.start, self.end())
            == self.time.source.from(self.source_start, self.source_end)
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
    fn tick_of(&self, frame: i64) -> f64 {
        let heard_at = self.map.heard_at(frame as f64);
        self.clip.tick_of_frame(&self.recording, heard_at)
    }

    /// A release keeps its position between the adjacent attacks. Only
    /// after both attacks have settled do we know whether it still fits.
    fn with_releases(&self, mut points: Vec<FlexPoint>, hits: &[(FlexPoint, f64)]) -> FlexMap {
        let (first, last) = self.edges;
        let mut releases = Vec::new();
        for p in self.map.points() {
            if !self.map.is_release(p.frame) || p.frame <= first.frame || p.frame >= last.frame {
                continue;
            }
            let i = points.partition_point(|q| q.frame < p.frame);
            if i == 0 || i == points.len() {
                continue;
            }
            let (a, b) = (points[i - 1], points[i]);
            let start = self.map.heard_at(a.frame as f64);
            let end = self.map.heard_at(b.frame as f64);
            let fraction = (p.heard_at as f64 - start) / (end - start);
            let at = a.heard_at + ((b.heard_at - a.heard_at) as f64 * fraction).round() as i64;
            let release = FlexPoint::new(p.frame, at);
            if release.follows(&a)
                && b.follows(&release)
                && releases.last().is_none_or(|last| release.follows(last))
            {
                releases.push(release);
            }
        }
        if !releases.is_empty() {
            points.extend(releases);
            points.sort_unstable();
        }
        FlexMap::of(&points).marking(|frame| {
            self.map.is_release(frame)
                && hits.binary_search_by_key(&frame, |(p, _)| p.frame).is_err()
        })
    }

    /// The markers of the recording once its hits are there, without those that
    /// would stretch the sound too much.
    fn quantized(&self, hits: &[(FlexPoint, f64)]) -> Vec<FlexPoint> {
        let (first, last) = self.edges;
        let mut reachable: Vec<(FlexPoint, f64)> = Vec::new();
        for &hit in hits {
            // A hit does not leave its region. What was right before the end stays.
            if hit.1 != HELD
                && !(first.heard_at..=last.heard_at - CLOSEST).contains(&hit.0.heard_at)
            {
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
            if let Some(take) = take {
                self.put(take, Field::SOURCE, Value::Object(source.0));
                self.settle();
                self.put_fallback(clip.id)?;
            } else {
                self.put(clip.id, Field::SOURCE, Value::Object(source.0));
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
    use crate::{
        Clock, FileHash, Loop, Moves, Onset, Person, PersonId, Retiming, TICKS_PER_QUARTER as BEAT,
    };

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
        assert_eq!(map(&e, a), map(&e, c));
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
        let edits: [fn(&mut Editor, ClipId, ClipId); 5] = [
            |e, x, y| {
                e.trim_right(&[(x, 3 * BEAT)]).unwrap();
                e.loop_clips(&[x, y], Loop::Until(8 * BEAT)).unwrap();
            },
            |e, _, y| place(e, y, BEAT / 8),
            |e, _, y| place(e, y, BEAT),
            |e, _, y| {
                e.set_follow_tempo(&[y], false).unwrap();
                e.set_bpm(crate::Bpm::new(119.).unwrap()).unwrap();
            },
            |e, _, y| e.set_region_stretch(&[y], 150.).unwrap(),
        ];
        for (edit, reason) in
            edits
                .into_iter()
                .zip(["loops", "62 ms", "500 ms", "tempo", "stretched"])
        {
            let (mut e, [x, y, _]) = kit();
            let marker = FlexPoint::new(22000, 23000);
            e.flex(x, &[marker], "Move").unwrap();
            edit(&mut e, x, y);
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
        assert_eq!(e.quantize_partners(halves[1]).unwrap().len(), 3);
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
        assert_eq!(map(&e, x), map(&e, z));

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
        let (mut e, [x, y, z]) = kit();
        e.set_follow_tempo(&[x, y, z], false).unwrap();
        e.set_bpm(crate::Bpm::new(97.3).unwrap()).unwrap();
        e.trim_left(&[(x, BEAT / 3 + 1)]).unwrap();
        assert_eq!(e.quantize_partners(x).unwrap().len(), 2);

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
        let found = e.quantize_partners(x).unwrap();
        assert!(found.contains(&y) && found.contains(&later) && found.len() == 3);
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
        assert_eq!(map(&e, x), map(&e, z));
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
