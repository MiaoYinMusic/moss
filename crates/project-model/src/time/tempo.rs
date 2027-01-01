//! Musical time in samples. Only preparing a map walks its changes.

use std::ops::Range;
use std::sync::Arc;

use crate::{Bpm, MAX_TIME, SAMPLE_RATE, TICKS_PER_QUARTER, Ticks};

#[derive(Clone, Debug, Default)]
pub struct TempoMap {
    first: Bpm,
    // A constant map can also be made on the audio thread.
    changes: Option<Arc<[Step]>>,
}

#[derive(Clone, Debug, PartialEq)]
struct Step {
    tick: Ticks,
    frame: f64,
    bpm: Bpm,
}

impl PartialEq for TempoMap {
    fn eq(&self, other: &Self) -> bool {
        self.first == other.first
            && match (&self.changes, &other.changes) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
                _ => false,
            }
    }
}

impl From<Bpm> for TempoMap {
    fn from(first: Bpm) -> Self {
        Self {
            first,
            changes: None,
        }
    }
}

impl TempoMap {
    /// The tick on which a recording ends on its own clock.
    pub fn recording_end(&self, frames: u64, beat_zero: i64) -> f64 {
        let zero = beat_zero as f64;
        match self.constant() {
            Some(bpm) => self.tick_at(-zero) + frames as f64 / bpm.samples_per_tick(SAMPLE_RATE),
            None => self.tick_at(frames as f64 - zero),
        }
    }

    /// Import first rounds down on the recording clock, then places that
    /// source edge on the project clock, including any changes of tempo.
    /// `played` are the frames of the file from the start of the region on.
    pub fn imported_length(&self, at: Ticks, played: Range<u64>) -> Ticks {
        let source: Self = self.bpm_at(at as f64).into();
        // Exactly as the region reckons it, or they could differ by a tick.
        let end = source.recording_end(played.end, played.start as i64);
        let time = ClipTime {
            song: self.clone(),
            source,
            ..Default::default()
        };
        time.edge(at, 0, (end as Ticks).clamp(1, MAX_TIME))
            .saturating_sub(at)
            .clamp(1, MAX_TIME)
    }

    /// At equal times the last point wins. A bend leads to the next point.
    pub fn new(first: Bpm, points: impl IntoIterator<Item = (Ticks, Bpm, Option<f64>)>) -> Self {
        Self::with_ramp(first, None, points)
    }

    /// The same, where the first tempo can lead to the next one too.
    pub fn with_ramp(
        first: Bpm,
        bend: Option<f64>,
        points: impl IntoIterator<Item = (Ticks, Bpm, Option<f64>)>,
    ) -> Self {
        Self::build(first, bend, points, 1)
    }

    fn build(
        first: Bpm,
        bend: Option<f64>,
        points: impl IntoIterator<Item = (Ticks, Bpm, Option<f64>)>,
        earliest: Ticks,
    ) -> Self {
        let mut points: Vec<_> = points
            .into_iter()
            .filter(|p| (earliest..=MAX_TIME).contains(&p.0))
            .collect();
        points.sort_by_key(|p| p.0);
        points.dedup_by(|a, b| {
            if a.0 != b.0 {
                return false;
            }
            *b = *a;
            true
        });
        let mut steps = Vec::new();
        let (mut tick, mut frame, mut bpm) = (0_i64, 0., first);
        let mut push = |at: Ticks, next| {
            if next != bpm {
                frame += (at.max(0) - tick.max(0)) as f64 * bpm.samples_per_tick(SAMPLE_RATE);
                tick = at;
                bpm = next;
                steps.push(Step { tick, frame, bpm });
            }
        };
        let start = std::iter::once((0, first, bend));
        let mut points = start.chain(points).peekable();
        while let Some((start, from, bend)) = points.next() {
            push(start, from);
            if let (Some(bend), Some(&(end, to, _))) = (bend, points.peek()) {
                let sixteenth = TICKS_PER_QUARTER / 4;
                let mut at = start + sixteenth;
                while at < end {
                    let x = (at - start) as f64 / (end - start) as f64;
                    let y = x + bend.clamp(-1., 1.) * x * (1. - x);
                    if let Some(value) = Bpm::new(from.get() + (to.get() - from.get()) * y) {
                        push(at, value);
                    }
                    at += sixteenth;
                }
            }
        }
        // A take may start before its folder's beat zero. Count back from
        // there so the pickup does not move zero by a rounding error.
        if steps.first().is_some_and(|s| s.tick < 0) {
            let split = steps.partition_point(|s| s.tick <= 0);
            let (mut tick, mut frame) = (0, 0.);
            for step in steps[..split].iter_mut().rev() {
                frame -= (tick - step.tick) as f64 * step.bpm.samples_per_tick(SAMPLE_RATE);
                step.frame = frame;
                tick = step.tick;
            }
        }
        Self {
            first,
            changes: (!steps.is_empty()).then(|| steps.into()),
        }
    }

    pub(crate) fn first(&self) -> Bpm {
        self.first
    }

    /// Keep pickup changes at and before beat zero on a recording clock.
    pub(crate) fn recording(&self, zero: Ticks, start: Ticks, end: Ticks) -> Self {
        if start >= zero || self.constant().is_some() {
            return self.from(zero, end);
        }
        Self::build(
            self.bpm_at(start as f64),
            None,
            self.changes_between(start, end)
                .map(|(tick, bpm)| (tick - zero, bpm, None)),
            -MAX_TIME,
        )
    }

    fn steps(&self) -> &[Step] {
        self.changes.as_deref().unwrap_or_default()
    }

    /// Append nothing for constant songs: all existing render keys stay valid.
    pub(crate) fn hash_changes(&self, hash: &mut sha2::Sha256) {
        use sha2::Digest;
        for (tick, bpm) in self.changes() {
            hash.update(tick.to_le_bytes());
            hash.update(bpm.get().to_le_bytes());
        }
    }

    pub fn constant(&self) -> Option<Bpm> {
        self.changes.is_none().then_some(self.first)
    }

    pub fn changes(&self) -> impl Iterator<Item = (Ticks, Bpm)> + '_ {
        self.steps().iter().map(|s| (s.tick, s.bpm))
    }

    pub(crate) fn changes_from(&self, start: Ticks) -> impl Iterator<Item = (Ticks, Bpm)> + '_ {
        let first = self.steps().partition_point(|s| s.tick < start);
        self.steps()[first..].iter().map(|s| (s.tick, s.bpm))
    }

    /// Keep the absolute clock and ignore changes at `end` and later.
    pub fn before(&self, end: Ticks) -> Self {
        let steps = self.steps();
        let end = steps.partition_point(|s| s.tick < end);
        if end == steps.len() {
            return self.clone();
        }
        Self {
            first: self.first,
            changes: (end > 0).then(|| Arc::from(&steps[..end])),
        }
    }

    fn index(&self, tick: f64) -> usize {
        self.steps().partition_point(|s| s.tick as f64 <= tick)
    }

    pub fn next_change(&self, tick: f64) -> Option<Ticks> {
        self.steps().get(self.index(tick)).map(|s| s.tick)
    }

    pub fn frames_between(&self, start: Ticks, end: Ticks) -> f64 {
        match self.constant() {
            Some(bpm) => (end as f64 - start as f64) * bpm.samples_per_tick(SAMPLE_RATE),
            None => self.frames_at(end as f64) - self.frames_at(start as f64),
        }
    }

    /// Signed duration in ticks, measured from start.
    pub fn ticks_for_seconds(&self, start: Ticks, seconds: f64) -> f64 {
        match self.constant() {
            Some(bpm) => seconds * bpm.get() / 60. * TICKS_PER_QUARTER as f64,
            None => self.after_frames(start, seconds * SAMPLE_RATE),
        }
    }

    /// Signed duration in ticks for frames at SAMPLE_RATE.
    pub fn after_frames(&self, start: Ticks, frames: f64) -> f64 {
        match self.constant() {
            Some(bpm) => frames / bpm.samples_per_tick(SAMPLE_RATE),
            None => self.tick_at(self.frames_at(start as f64) + frames) - start as f64,
        }
    }

    pub fn frames_at(&self, tick: f64) -> f64 {
        let Some(steps) = &self.changes else {
            return tick * self.first.samples_per_tick(SAMPLE_RATE);
        };
        match self.index(tick) {
            0 if steps[0].tick < 0 => {
                let s = &steps[0];
                s.frame + (tick - s.tick as f64) * self.first.samples_per_tick(SAMPLE_RATE)
            }
            0 => tick * self.first.samples_per_tick(SAMPLE_RATE),
            n => {
                let s = &steps[n - 1];
                s.frame + (tick - s.tick as f64) * s.bpm.samples_per_tick(SAMPLE_RATE)
            }
        }
    }

    pub fn tick_at(&self, frames: f64) -> f64 {
        let Some(steps) = &self.changes else {
            return frames / self.first.samples_per_tick(SAMPLE_RATE);
        };
        match steps.partition_point(|s| s.frame <= frames) {
            0 if steps[0].tick < 0 => {
                let s = &steps[0];
                s.tick as f64 + (frames - s.frame) / self.first.samples_per_tick(SAMPLE_RATE)
            }
            0 => frames / self.first.samples_per_tick(SAMPLE_RATE),
            n => {
                let s = &steps[n - 1];
                s.tick as f64 + (frames - s.frame) / s.bpm.samples_per_tick(SAMPLE_RATE)
            }
        }
    }

    pub fn bpm_at(&self, tick: f64) -> Bpm {
        match self.index(tick) {
            0 => self.first,
            n => self.steps()[n - 1].bpm,
        }
    }

    /// The right edge belongs to the next passage.
    pub fn steady(&self, start: Ticks, end: Ticks) -> Option<Bpm> {
        let start = start as f64;
        self.next_change(start)
            .is_none_or(|t| t >= end)
            .then(|| self.bpm_at(start))
    }

    pub(crate) fn changes_between(
        &self,
        start: Ticks,
        end: Ticks,
    ) -> impl ExactSizeIterator<Item = (Ticks, Bpm)> + '_ {
        let steps = &self.steps()[self.index(start as f64)..];
        let end = steps.partition_point(|s| s.tick < end);
        steps[..end].iter().map(|s| (s.tick, s.bpm))
    }

    /// Compare only the steps that can be heard, without building two maps.
    pub(crate) fn same_between(&self, other: &Self, start: Ticks, end: Ticks) -> bool {
        self == other
            || (self.bpm_at(start as f64) == other.bpm_at(start as f64)
                && self
                    .changes_between(start, end)
                    .eq(other.changes_between(start, end)))
    }

    pub fn from(&self, start: Ticks, end: Ticks) -> Self {
        let first = self.bpm_at(start as f64);
        let steps = &self.steps()[self.index(start as f64)..];
        if steps.first().is_none_or(|s| s.tick >= end) {
            return first.into();
        }
        let part = steps.iter().take_while(|s| s.tick < end);
        Self::new(
            first,
            part.map(|s| (s.tick.saturating_sub(start), s.bpm, None)),
        )
    }
}

impl crate::change_table::Record {
    pub(crate) fn tempo(&self, first: f64) -> TempoMap {
        let first = Bpm::new(first).unwrap_or_default();
        match self.raw(crate::Field::TEMPO) {
            crate::Value::Tempo(list) => TempoMap::build(
                first,
                None,
                list.iter()
                    .filter_map(|&(t, b)| Some((t, Bpm::new(b)?, None))),
                -MAX_TIME,
            ),
            _ => first.into(),
        }
    }
}

impl crate::Editor {
    pub(crate) fn put_tempo(&mut self, id: impl Into<crate::ObjectId>, tempo: &TempoMap) {
        if tempo.constant().is_none() {
            let steps = tempo
                .changes()
                .map(|(tick, bpm)| (tick, bpm.get()))
                .collect();
            self.put(id.into(), crate::Field::TEMPO, crate::Value::Tempo(steps));
        }
    }
}

/// Only recordings that keep their seconds have two different clocks.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ClipTime {
    pub song: TempoMap,
    pub source: TempoMap,
    pub scale: Option<f64>,
    // A timeline tick can fall between two ticks of a slower recording.
    // Keep the fraction at both ends until the corresponding edge is trimmed.
    pub cuts: [Option<(Ticks, f64)>; 2],
}

impl ClipTime {
    pub fn fraction(&self, tick: Ticks) -> f64 {
        self.cuts
            .iter()
            .flatten()
            .find(|(edge, _)| *edge == tick)
            .map_or(0., |(_, frames)| *frames)
    }

    pub fn ratio(&self) -> Option<f64> {
        if self.cuts != [None, None] {
            return None;
        }
        Some(self.song.constant()?.get() / self.source.constant()?.get() * self.scale.unwrap_or(1.))
    }

    pub fn timeline(&self, at: Ticks, zero: Ticks, tick: f64) -> f64 {
        if let Some(ratio) = self.ratio() {
            return at as f64 + (tick - zero as f64) * ratio;
        }
        let frames =
            self.source.frames_at(tick) - self.source.frames_at(zero as f64) - self.fraction(zero);
        self.song
            .tick_at(self.song.frames_at(at as f64) + frames * self.scale.unwrap_or(1.))
    }

    pub fn source(&self, at: Ticks, zero: Ticks, tick: f64) -> f64 {
        if let Some(ratio) = self.ratio() {
            return zero as f64 + (tick - at as f64) / ratio;
        }
        let frames = self.song.frames_at(tick) - self.song.frames_at(at as f64);
        self.source.tick_at(
            self.source.frames_at(zero as f64)
                + self.fraction(zero)
                + frames / self.scale.unwrap_or(1.),
        )
    }

    pub fn edge(&self, at: Ticks, zero: Ticks, tick: Ticks) -> Ticks {
        if let Some(ratio) = self.ratio() {
            let scale = |t: Ticks| (t as f64 * ratio).round() as Ticks;
            return at + scale(tick) - scale(zero);
        }
        if self.cuts != [None, None] {
            let frames =
                self.source.frames_between(zero, tick) + self.fraction(tick) - self.fraction(zero);
            return at
                + self
                    .song
                    .after_frames(at, frames * self.scale.unwrap_or(1.))
                    .round() as Ticks;
        }
        self.timeline(at, zero, tick as f64).round() as Ticks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const Q: Ticks = TICKS_PER_QUARTER;

    #[test]
    fn steps_and_bends_are_invertible_in_both_directions() {
        let slow = Bpm::new(60.).unwrap();
        let fast = Bpm::new(180.).unwrap();
        for bend in [None, Some(0.), Some(-1.), Some(1.)] {
            let map = TempoMap::new(
                Bpm::default(),
                [(0, fast, None), (Q, slow, bend), (2 * Q, fast, None)],
            );
            assert_eq!(map.frames_at(-Q as f64), -24000.);
            assert_eq!(map.frames_at(Q as f64), 24000.);
            assert_eq!(map.bpm_at(map.tick_at(24000.)), slow);
            assert_eq!(map.steady(-Q, Q), Some(Bpm::default()));
            assert_eq!(map.steady(0, Q + 1), None);
            assert_eq!(map.from(Q, 2 * Q).bpm_at(0.), slow);
            assert_eq!(map.from(2 * Q, 4 * Q).constant(), Some(fast));
            let mid = map.bpm_at(1.5 * Q as f64).get();
            assert_eq!(mid, bend.map_or(60., |b| 120. + 30. * b));
            for i in -500..1500 {
                let x = i as f64 * 101.73;
                assert!((map.tick_at(map.frames_at(x)) - x).abs() < 1e-9);
                assert!((map.frames_at(map.tick_at(x)) - x).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn a_slice_keeps_the_steps_of_a_bend_and_the_last_point_at_a_tie() {
        let slow = Bpm::new(60.).unwrap();
        let fast = Bpm::new(180.).unwrap();
        let map = TempoMap::new(
            Bpm::default(),
            [(2 * Q, fast, None), (Q, fast, None), (Q, slow, Some(0.))],
        );
        assert_eq!(map.bpm_at(Q as f64), slow);
        let start = Q + Q / 8;
        let part = map.from(start, 2 * Q);
        assert_eq!(part.next_change(0.), Some(Q / 8));
        assert_eq!(part.changes().count(), 3);
        assert!(
            (part.frames_at((2 * Q - start) as f64) - map.frames_between(start, 2 * Q)).abs()
                < 1e-8
        );
        assert_eq!(map.ticks_for_seconds(Q, -0.5), -Q as f64);
    }

    #[test]
    fn long_song_and_exact_boundaries() {
        let map = TempoMap::new(
            Bpm::default(),
            (1..10001).map(|i| (i * 24 * Q, Bpm::new(90.1 + (i % 111) as f64).unwrap(), None)),
        );
        for (tick, bpm) in map.changes() {
            let at = map.frames_at(tick as f64);
            assert_eq!(map.tick_at(at), tick as f64);
            assert_eq!(map.bpm_at(map.tick_at(at)), bpm);
            assert!((map.frames_at(map.tick_at(at - 0.1)) - (at - 0.1)).abs() < 0.00001);
        }
    }
}
