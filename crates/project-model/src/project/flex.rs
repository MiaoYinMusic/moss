//! Flex Time: markers that say when a place of a recording is heard. The file
//! never changes. Everything between two markers is stretched evenly.
//!
//! Both sides of a marker are frames, not ticks: what nobody has moved is then
//! heard exactly where it was recorded, and plays sample by sample as it is.

use std::sync::Arc;

use crate::{AudioSpan, Clip, FlexId, Project, Recording, SAMPLE_RATE, SourceId, Ticks, Track};

/// Two markers are never heard closer together than this: one millisecond.
pub(crate) const CLOSEST: i64 = SAMPLE_RATE as i64 / 1000;

/// A hit this close to a marker is the one that the marker holds. In another
/// microphone it is a little earlier or later. Slicing keeps that distance.
pub const SAME_HIT: i64 = 20 * CLOSEST;

/// How the sound between the markers is made to fit. A setting of the track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FlexMode {
    /// Cut at the transients. The pieces move and keep their sound.
    Slicing,
    /// Stretched without a change of pitch.
    Polyphonic,
    Pitch,
}

/// Inputs to the pitch stage, shared by the player and effect prints.
#[derive(Default, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RegionPitch {
    pub transpose: i8,
    pub fine_tune: i8,
    pub notes: Arc<[crate::PitchNote]>,
    pub version: u8,
}
impl RegionPitch {
    pub fn active(&self) -> bool {
        self.transpose != 0 || self.fine_tune != 0 || !self.notes.is_empty()
    }
    pub fn within(&self, from: u64, to: u64) -> Self {
        let mut first = self.notes.partition_point(|n| n.to <= from);
        let mut last = self.notes.partition_point(|n| n.from < to);
        // Touching edits share a pulse train. Both sides of a split need
        // the same start and end, even beyond the stretch window.
        if first < last {
            while first > 0 && self.notes[first - 1].to == self.notes[first].from {
                first -= 1;
            }
            while last < self.notes.len() && self.notes[last - 1].to == self.notes[last].from {
                last += 1;
            }
        }
        let mut out = self.clone();
        if first > 0 || last < self.notes.len() {
            out.notes = self.notes[first.min(last)..last].into();
        }
        out
    }
}

impl FlexMode {
    pub fn allows_reverse(mode: Option<Self>) -> bool {
        matches!(mode, None | Some(Self::Pitch))
    }

    /// As it is written in the file, which must never change. The negative number is
    /// a mode that is switched off.
    pub(crate) fn number(self) -> i64 {
        match self {
            Self::Slicing => 1,
            Self::Polyphonic => 2,
            Self::Pitch => 3,
        }
    }

    /// A mode that only a newer Moss knows is stretched, which suits most.
    pub(crate) fn from_number(number: i64) -> Option<Self> {
        match number {
            i64::MIN..=0 => None,
            1 => Some(Self::Slicing),
            3 => Some(Self::Pitch),
            _ => Some(Self::Polyphonic),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FlexMarker {
    pub id: FlexId,
    pub pitch_end: bool,
    pub frame: i64,
    pub heard_at: i64,
}

/// A place in a file, and where it is heard. No two markers of a recording have
/// the same `frame`, so it also says which marker is meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FlexPoint {
    /// In the file, counted at [`SAMPLE_RATE`].
    pub frame: i64,
    /// The frame that would be heard at that time without Flex.
    pub heard_at: i64,
}

/// Which frame of a file is heard when, as its markers say. Straight lines lie
/// between them. Before the first and behind the last one the sound is only
/// shifted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FlexMap(Arc<[FlexPoint]>, Option<Arc<[FlexPoint]>>, Arc<[i64]>);

impl FlexPoint {
    pub fn new(frame: i64, heard_at: i64) -> Self {
        Self { frame, heard_at }
    }

    pub(crate) fn follows(&self, before: &Self) -> bool {
        self.frame > before.frame && self.heard_at.saturating_sub(before.heard_at) >= CLOSEST
    }

    /// A marker that only keeps a hit where it was recorded does not stand in the way of
    /// one that moves the same hit, as another microphone has heard it.
    pub(crate) fn gives_way_to(&self, frame: i64) -> bool {
        self.frame == self.heard_at
            && self.frame != frame
            && self.frame.abs_diff(frame) <= SAME_HIT as u64
    }
}

impl FlexMap {
    /// Leaves out what cannot be: after a merge, markers may lie on the same
    /// frame or have passed each other. `markers` are sorted by frame and id.
    pub(crate) fn new(frames: u64, markers: &[FlexMarker]) -> Self {
        let frames = i64::try_from(frames).unwrap_or(i64::MAX);
        let mut points: Vec<FlexPoint> = Vec::with_capacity(markers.len());
        let mut ends = Vec::new();
        for (i, marker) in markers.iter().enumerate() {
            // Of two on one frame, the one with the later id stays.
            let is_last = markers.get(i + 1).is_none_or(|m| m.frame != marker.frame);
            let inside = |frame| (0..=frames).contains(&frame);
            let fits = is_last && inside(marker.frame) && inside(marker.heard_at);
            let fits_behind = |p: &FlexPoint| marker.heard_at - p.heard_at >= CLOSEST;
            if fits && points.last().is_none_or(fits_behind) {
                points.push(FlexPoint::new(marker.frame, marker.heard_at));
                if marker.pitch_end {
                    ends.push(marker.frame);
                }
            }
        }
        Self(points.into(), None, ends.into())
    }

    // A pitch edit pins releases as well as attacks. Keep that distinction
    // through copies, trims and edits made from another microphone.
    pub(crate) fn is_release(&self, frame: i64) -> bool {
        self.2.binary_search(&frame).is_ok()
    }

    pub(crate) fn marking(mut self, release: impl Fn(i64) -> bool) -> Self {
        self.2 = self
            .0
            .iter()
            .map(|p| p.frame)
            .filter(|&f| release(f))
            .collect();
        self
    }

    /// This map after markers have been put on these places or moved there. What
    /// lies behind the next marker stays where it is, and what lies behind the
    /// `edges` of the region, too: they get markers if nothing else holds it.
    /// `None` if markers would pass each other.
    pub fn with(&self, edges: (FlexPoint, FlexPoint), points: &[FlexPoint]) -> Option<Self> {
        let (first, last) = edges;
        let mut all = self.0.to_vec();
        let moves =
            |point: &&FlexPoint| self.heard_at(point.frame as f64).round() as i64 != point.heard_at;
        let moved: Vec<_> = points.iter().filter(moves).map(|p| p.frame).collect();
        let is_inside = |p: &FlexPoint| first.frame < p.frame && p.frame < last.frame;
        all.retain(|p| !is_inside(p) || !moved.iter().any(|&frame| p.gives_way_to(frame)));
        for point in points {
            match all.binary_search_by_key(&point.frame, |p| p.frame) {
                Ok(index) => all[index] = *point,
                Err(index) => all.insert(index, *point),
            }
        }
        if let (Some(low), Some(high)) = (moved.iter().min(), moved.iter().max()) {
            let left = all.iter().any(|p| first.frame <= p.frame && p.frame < *low);
            let right = all.iter().any(|p| *high < p.frame && p.frame <= last.frame);
            let edges = [
                (first, first.frame < *low && !left),
                (last, last.frame > *high && !right),
            ];
            for (edge, _) in edges.iter().filter(|(_, is_missing)| *is_missing) {
                let index = all.partition_point(|p| p.frame < edge.frame);
                all.insert(index, *edge);
            }
        }
        let is_in_order = all.windows(2).all(|pair| pair[1].follows(&pair[0]));
        is_in_order.then(|| Self::of(&all).marking(|f| self.is_release(f)))
    }

    /// Apply tempo after the user's markers. Include the breakpoints of
    /// both clocks and the markers, so each remaining interval is linear.
    pub fn retimed(
        &self,
        source: &crate::TempoMap,
        target: &crate::TempoMap,
        zero: i64,
        frames: u64,
    ) -> Self {
        let zero = zero as f64;
        let end = frames.min(i64::MAX as u64) as i64;
        let origin = target.frames_at(source.tick_at(-zero));
        let output = |f: f64| target.frames_at(source.tick_at(f - zero)) - origin;
        let changes = source
            .changes()
            .chain(target.changes())
            .map(|(t, _)| t as f64);
        self.warp(source, zero, end, changes, output)
    }

    /// The vocoder always runs forward. For Reverse, mirror the song clock
    /// before stretching, then read the resulting samples backwards.
    pub(crate) fn for_region(
        &self,
        recording: &Recording,
        song: &crate::TempoMap,
        clip: &Clip,
        pass: Ticks,
    ) -> Self {
        let sign = if clip.reversed { -1. } else { 1. };
        let anchor = if clip.reversed {
            clip.source_end
        } else {
            clip.source_start
        } as f64;
        let at = |tick: f64| pass as f64 + sign * (tick - anchor) * clip.stretch;
        let origin = song.frames_at(at(recording.tick_of(0.)));
        let output = |f| sign * (song.frames_at(at(recording.tick_of(f))) - origin);
        let changes = recording.tempo.changes().map(|(t, _)| t as f64).chain(
            song.changes()
                .map(|(t, _)| anchor + sign * (t - pass) as f64 / clip.stretch),
        );
        self.warp(
            &recording.tempo,
            recording.beat_zero as f64,
            recording.frames.min(i64::MAX as u64) as i64,
            changes,
            output,
        )
    }

    fn warp(
        &self,
        source: &crate::TempoMap,
        zero: f64,
        end: i64,
        changes: impl Iterator<Item = f64>,
        output: impl Fn(f64) -> f64,
    ) -> Self {
        let mut times = vec![0, end];
        for t in changes {
            let frame = (zero + source.frames_at(t)).round() as i64;
            if frame > 0 && frame < end {
                times.push(frame);
            }
        }
        times.sort_unstable();
        times.dedup();
        let clock: Vec<_> = times
            .iter()
            .map(|&frame| FlexPoint::new(frame, output(frame as f64).round() as i64))
            .collect();
        let mut cuts = vec![0, end];
        cuts.extend(
            times
                .iter()
                .map(|&f| self.frame_at(f as f64).round() as i64),
        );
        cuts.extend(self.points().iter().map(|p| p.frame));
        cuts.sort_unstable();
        cuts.dedup();
        let mut points = Vec::new();
        for frame in cuts {
            let heard = output(self.heard_at(frame as f64)).round() as i64;
            if points.last().is_none_or(|p: &FlexPoint| p.heard_at < heard) {
                points.push(FlexPoint::new(frame, heard));
            }
        }
        Self(points.into(), Some(clock.into()), Default::default())
    }

    /// The tempo warp needed for a slice, including its rendering margins.
    /// Keep file coordinates, but remove any delay accumulated before the
    /// slice so passes over the same tempos can share a render.
    pub fn for_render(&self, start: i64, end: i64) -> Self {
        let Some(clock) = &self.1 else {
            return self.clone();
        };
        if start >= end || (start == 0 && clock.last().is_some_and(|p| p.frame == end)) {
            return self.clone();
        }
        let shift = self.output_frame(start as f64).round() as i64 - start;
        let slice = |points: &[FlexPoint]| {
            let edge = |frame: i64| {
                let heard = along(points, frame as f64, |p| (p.frame, p.heard_at));
                FlexPoint::new(frame, heard.round() as i64)
            };
            let first = points.partition_point(|p| p.frame <= start);
            let last = points.partition_point(|p| p.frame < end);
            let mut part = Vec::with_capacity(last - first + 2);
            for p in std::iter::once(edge(start))
                .chain(points[first..last].iter().copied())
                .chain([edge(end)])
            {
                let at = p.heard_at - shift;
                if part
                    .last()
                    .is_none_or(|prev: &FlexPoint| prev.heard_at < at)
                {
                    part.push(FlexPoint::new(p.frame, at));
                }
            }
            Arc::from(part)
        };
        Self(slice(&self.0), Some(slice(clock)), Default::default())
    }

    /// What is struck between these edges: the markers, and those of `transients`
    /// that no marker holds. Edge markers hold the cut, not nearby attacks. A
    /// detected attack exactly at the cut still belongs to this pass.
    pub fn hit_frames(
        &self,
        edges: (FlexPoint, FlexPoint),
        transients: impl Iterator<Item = i64>,
    ) -> Vec<i64> {
        let (first, last) = edges;
        let start = self.0.partition_point(|p| p.frame <= first.frame);
        let end = self.0.partition_point(|p| p.frame < last.frame);
        let markers: Vec<_> = self.0[start.min(end)..end]
            .iter()
            .filter(|p| !self.is_release(p.frame))
            .collect();
        let free = transients.filter(|&frame| {
            if !(first.frame..last.frame).contains(&frame) {
                return false;
            }
            let next = markers.partition_point(|p| p.frame < frame);
            // Another microphone of the same pass may be a little early or late.
            !markers[next.saturating_sub(1)..markers.len().min(next + 1)]
                .iter()
                .any(|p| (p.frame - frame).abs() <= SAME_HIT)
        });
        let mut frames: Vec<_> = markers.iter().map(|p| p.frame).chain(free).collect();
        frames.sort_unstable();
        frames.dedup();
        frames
    }

    /// `points` must grow in both values.
    pub(crate) fn of(points: &[FlexPoint]) -> Self {
        Self(points.into(), None, Default::default())
    }

    pub fn changes_tempo(&self) -> bool {
        self.1.is_some()
    }

    /// File offsets used by clips already include the user's Flex edits.
    pub fn output_frame(&self, frame: f64) -> f64 {
        self.1.as_ref().map_or(frame, |clock| {
            along(clock, frame, |p| (p.frame, p.heard_at))
        })
    }

    /// Growing in both values.
    pub fn points(&self) -> &[FlexPoint] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Where this frame of the file is heard.
    pub fn heard_at(&self, frame: f64) -> f64 {
        along(&self.0, frame, |point| (point.frame, point.heard_at))
    }

    /// The frame of the file that is heard there.
    pub fn frame_at(&self, heard_at: f64) -> f64 {
        along(&self.0, heard_at, |point| (point.heard_at, point.frame))
    }
}

/// Follows the lines from the first value of a pair to the second.
fn along(points: &[FlexPoint], x: f64, pair: impl Fn(&FlexPoint) -> (i64, i64)) -> f64 {
    let next = points.partition_point(|point| pair(point).0 as f64 <= x);
    let at = |index: usize| {
        let (x, y) = pair(&points[index]);
        (x as f64, y as f64)
    };
    let shifted = |(x0, y0): (f64, f64)| x - x0 + y0;
    match next {
        _ if points.is_empty() => x,
        0 => shifted(at(0)),
        end if end == points.len() => shifted(at(end - 1)),
        _ => {
            let ((x0, y0), (x1, y1)) = (at(next - 1), at(next));
            y0 + (x - x0) * (y1 - y0) / (x1 - x0)
        }
    }
}

/// From where to where a marker on `frame` can be dragged while these two stay.
/// Nothing is squeezed to less than an eighth. `None` if there is no room.
pub fn flex_room(frame: i64, before: FlexPoint, after: FlexPoint) -> Option<(i64, i64)> {
    let least = |frames: i64| (frames / 8).max(CLOSEST);
    let low = before
        .heard_at
        .checked_add(least(frame.checked_sub(before.frame)?))?;
    let high = after
        .heard_at
        .checked_sub(least(after.frame.checked_sub(frame)?))?;
    (low <= high).then_some((low, high))
}

impl Recording {
    /// The frame at this time of the source if nothing is flexed.
    pub fn frame_of(&self, tick: Ticks) -> f64 {
        self.beat_zero as f64 + self.tempo.frames_at(tick as f64)
    }

    /// The opposite of [`Self::frame_of`], with a fraction.
    pub fn tick_of(&self, frame: f64) -> f64 {
        self.tempo.tick_at(frame - self.beat_zero as f64)
    }
}

impl Clip {
    /// When a frame that is heard at `heard_at` in its recording is heard on the
    /// timeline, in the first pass of a loop.
    pub fn tick_of_frame(&self, recording: &Recording, heard_at: f64) -> f64 {
        self.when(self.start, recording.tick_of(heard_at))
    }

    /// The opposite of [`Self::tick_of_frame`].
    pub fn frame_of_tick(&self, recording: &Recording, tick: f64) -> f64 {
        self.frame_in_pass(recording, self.start, tick)
    }

    pub fn variable_time(&self) -> bool {
        self.time.ratio().is_none()
    }

    pub fn frame_in_pass(&self, recording: &Recording, pass: Ticks, tick: f64) -> f64 {
        if !self.reversed
            && let (Some(ratio), Some(bpm)) = (self.time.ratio(), recording.tempo.constant())
        {
            return recording.frame_of(self.source_start)
                + (tick - pass as f64) / ratio * bpm.samples_per_tick(SAMPLE_RATE);
        }
        recording.beat_zero as f64 + recording.tempo.frames_at(self.source_at(pass, tick))
    }
}

impl Track {
    /// How a recording with this map sounds on this track. `None`: as without
    /// Flex.
    pub(crate) fn bend(&self, map: &FlexMap, speed: f64) -> Option<(FlexMode, FlexMap)> {
        let mode = self.flex?;
        let is_natural = (speed - 1.0).abs() <= 1e-9;
        // Polyphonic is also what stretches a track without Flex.
        let does_nothing = if is_natural {
            map.points().iter().all(|p| p.frame == p.heard_at)
        } else {
            map.is_empty() && mode == FlexMode::Polyphonic
        };
        (!does_nothing).then(|| (mode, map.clone()))
    }
}

impl Project {
    /// Where a span begins in its file, before that is rounded to [`AudioSpan::first_frame`].
    /// A span can start midway through a repeat if another region covered the start of that
    /// pass.
    pub fn exact_frame(&self, span: &AudioSpan) -> Option<f64> {
        let clip = self.clip(span.clip)?;
        let recording = self.recording(span.source)?;
        let pass = span.start - (span.start - clip.start) % clip.length;
        Some(clip.frame_in_pass(recording, pass, span.start as f64))
    }

    /// The flex markers of a recording, also if the track has Flex switched off.
    pub fn flex(&self, source: SourceId) -> FlexMap {
        self.flexes.get(&source).cloned().unwrap_or_default()
    }

    /// Where a region of audio begins and ends in its file. Flex does not move
    /// these points.
    pub fn flex_edges(&self, clip: &Clip) -> Option<(FlexPoint, FlexPoint)> {
        self.edges(clip.source, (clip.source_start, clip.source_end))
    }

    /// The same for the take that a span plays. All of it that its region could
    /// play, so that choosing a little more needs no other render.
    pub fn span_edges(&self, clip: &Clip, span: &AudioSpan) -> Option<(FlexPoint, FlexPoint)> {
        let (mut start, mut end) = (clip.source_start, clip.source_end);
        let folder = self.takes_of(clip);
        let take = folder
            .zip(span.take)
            .and_then(|(folder, id)| folder.take(id));
        if let Some(take) = take {
            (start, end) = (start.max(take.start), end.min(take.end));
        }
        self.edges(span.source, (start, end))
    }

    fn edges(&self, source: SourceId, window: (Ticks, Ticks)) -> Option<(FlexPoint, FlexPoint)> {
        let recording = self.recording(source)?;
        let map = self.flex(source);
        let frames = recording.frames as f64;
        let edge = |tick| {
            let heard = recording.frame_of(tick).round().clamp(0.0, frames);
            let frame = map.frame_at(heard).round().clamp(0.0, frames);
            FlexPoint::new(frame as i64, heard as i64)
        };
        Some((edge(window.0), edge(window.1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_of_a_cut_keep_the_whole_tuned_phrase() {
        use crate::PitchNote;
        let mut notes: Vec<_> = (0..8)
            .map(|i| PitchNote {
                shift: 20,
                ..PitchNote::new(i * 24000, (i + 1) * 24000, 5000)
            })
            .collect();
        notes.push(PitchNote::new(200000, 220000, 6200));
        let pitch = RegionPitch {
            notes: notes.clone().into(),
            version: crate::PITCH_VERSION,
            ..Default::default()
        };
        for cut in [62400, 84000, 96000, 108000, 115200] {
            assert_eq!(&*pitch.within(0, cut + 48000).notes, &notes[..8]);
            assert_eq!(&*pitch.within(cut - 48000, 192000).notes, &notes[..8]);
        }
        assert!(pitch.within(192000, 200000).notes.is_empty());
        assert_eq!(&*pitch.within(200000, 210000).notes, &notes[8..]);
    }

    fn marker(id: u128, frame: i64, heard_at: i64) -> FlexMarker {
        FlexMarker {
            id: FlexId::from_raw(id),
            pitch_end: false,
            frame,
            heard_at,
        }
    }

    #[test]
    fn the_map_goes_both_ways() {
        let markers = [marker(1, 24_000, 24_000), marker(2, 48_000, 72_000)];
        let map = FlexMap::new(96_000, &markers);
        for (frame, heard) in [
            (-100.0, -100.0),
            (24_000.0, 24_000.0),
            (36_000.0, 48_000.0),
            (48_000.0, 72_000.0),
            (50_000.0, 74_000.0),
        ] {
            assert_eq!(map.heard_at(frame), heard);
            assert_eq!(map.frame_at(heard), frame);
        }
        assert_eq!(FlexMap::default().heard_at(5.5), 5.5);
    }

    #[test]
    fn markers_that_two_people_have_put_across_each_other_are_left_out() {
        let markers = [
            marker(9, -5, 500),
            marker(1, 1_000, 1_000),
            marker(2, 2_000, 1_047),
            marker(3, 3_000, 5_000),
            marker(4, 3_000, 6_000),
            marker(5, 4_000, 6_001),
            marker(6, 5_000, 99_000),
            marker(7, 99_000, 50_000),
        ];
        let map = FlexMap::new(96_000, &markers);
        let expected = [FlexPoint::new(1_000, 1_000), FlexPoint::new(3_000, 6_000)];
        assert_eq!(map.points(), expected);
    }

    #[test]
    fn marker_bounds_can_reach_the_largest_frame() {
        let start = FlexPoint::new(0, 0);
        let end = FlexPoint::new(i64::MAX, i64::MAX);
        let map = FlexMap::default()
            .with((start, end), &[FlexPoint::new(1000, 1050)])
            .unwrap();
        assert_eq!(map.points().last(), Some(&end));
        let near = FlexPoint::new(i64::MAX - 2, i64::MAX - 2);
        assert_eq!(flex_room(i64::MAX - 1, near, end), None);
    }
}
