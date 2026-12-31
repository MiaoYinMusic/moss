//! Where the parts of a recorded file belong in the project, and the note about it
//! that lies next to the file until it is complete.

use std::fmt::Write;

use moss_audio_engine::Segment;
use moss_project_model::{
    Bars, Bpm, OverlappingAudio, SAMPLE_RATE, TICKS_PER_SHOWN_TICK, TempoMap, Ticks, TrackId,
};

use super::Punch;

/// Jumps shorter than this many seconds stay in one stretch.
const INAUDIBLE: f64 = 0.001;

/// The padding after a cycle jump has a positive slope so older readers keep going.
pub(super) const CYCLE_TAIL_RATE: f64 = 1e-9;

/// Everything about a take that its samples do not say. It is written next to the
/// file before the first sample, and again with every segment, so that a crash
/// loses neither.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Facts {
    pub track: TrackId,
    /// The track may be gone when the recording is complete.
    pub track_name: String,
    pub from: Ticks,
    /// The tempo at which it was recorded.
    pub tempo: TempoMap,
    pub cycle: Option<(Ticks, Ticks)>,
    pub punch: Option<Punch>,
    /// What was chosen when it began.
    pub overlapping: OverlappingAudio,
    /// How the engine counts the pass in which it began.
    pub first_pass: u32,
    /// Of the file.
    pub rate: f64,
    pub segments: Vec<Segment>,
    /// The position and the pass that were heard when it was stopped. `None` if it
    /// ended by itself.
    pub until: Option<(f64, u32)>,
}

/// A continuous part of the file, with its position in the song.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Stretch {
    /// On the timeline.
    pub start: Ticks,
    pub end: Ticks,
    /// The frame of the file that is heard at `start`, with a fraction. Below zero
    /// if the file begins a little later.
    pub frame: f64,
    /// The actual recorded samples, before rounding the edges to ticks.
    pub first_frame: u64,
    pub end_frame: u64,
    /// Counted from 0.
    pub pass: u32,
}

impl Stretch {
    pub fn has_music(&self) -> bool {
        self.end.saturating_sub(self.start) >= TICKS_PER_SHOWN_TICK
    }

    pub fn frame_offset(&self) -> f64 {
        self.first_frame as f64 - self.frame
    }
}

pub(super) fn passes(stretches: &[Stretch]) -> impl Iterator<Item = Stretch> + '_ {
    stretches.chunk_by(|a, b| a.pass == b.pass).map(|parts| {
        let (first, last) = (parts[0], parts[parts.len() - 1]);
        Stretch {
            end: last.end,
            end_frame: last.end_frame,
            ..first
        }
    })
}

impl Facts {
    /// One for each pass of the cycle, and more if there were dropouts. `frames` is
    /// the length of the file. Empty if nothing but the count-in was recorded.
    pub fn stretches(&self, frames: u64) -> Vec<Stretch> {
        let mut found: Vec<Stretch> = Vec::new();
        let Some(first) = self.first_segment() else {
            return found;
        };
        // What the last stretch goes by.
        let mut guide = self.segments[first];
        for (i, segment) in self.segments.iter().enumerate().skip(first) {
            let is_over = self.until.is_some_and(|(_, pass)| segment.pass > pass);
            if segment.ticks_per_frame <= 0.0 || is_over {
                break;
            }
            if segment.ticks_per_frame == CYCLE_TAIL_RATE {
                continue;
            }
            let next = self.segments.get(i + 1);
            let end_frame = next.map_or(frames, |next| next.frame).min(frames);
            if end_frame <= segment.frame {
                continue;
            }
            let frame_at = |tick| {
                segment
                    .frame_at(tick)
                    .map_or(segment.frame, |frame| frame.round() as u64)
                    .clamp(segment.frame, end_frame)
            };
            let edge = segment.tick_at(end_frame);
            let edge = match self.until {
                Some((tick, pass)) if pass == segment.pass => edge.min(tick),
                _ => edge,
            };
            let audio_end = self.punch.map_or(edge, |p| edge.min(p.right as f64));
            let end = self.snapped(edge, segment);
            let end = self.punch.map_or(end, |p| end.min(p.right));

            let pass = segment.pass.saturating_sub(self.first_pass);
            if let Some(last) = found.last_mut()
                && last.pass == pass
            {
                let shift = segment.tick - guide.tick_at(segment.frame);
                let seconds = shift.abs() / segment.ticks_per_frame / self.rate;
                if seconds < INAUDIBLE {
                    last.end = end;
                    last.end_frame = frame_at(audio_end);
                    if segment.ticks_per_frame != guide.ticks_per_frame {
                        guide = *segment;
                    }
                    continue;
                }
            }
            guide = *segment;
            let start = match found.is_empty() && pass == 0 {
                true => (self.from as f64).max(segment.tick),
                false => segment.tick,
            };
            let left = match self.punch {
                Some(_) if pass == 0 => self.from,
                Some(punch) => punch.left,
                None => Ticks::MIN,
            };
            let first_frame = frame_at(start.max(left as f64));
            let end_frame = frame_at(audio_end);
            let start = self.snapped(start, segment).max(left);
            if start <= end
                && first_frame < end_frame
                && let Some(frame) = segment.frame_at(start as f64)
            {
                found.push(Stretch {
                    start,
                    end,
                    frame,
                    first_frame,
                    end_frame,
                    pass,
                });
            }
        }
        // After a dropout, the same pass goes on, perhaps a little earlier. Of a stretch between
        // two of them, nothing can be left.
        for i in (1..found.len()).rev() {
            let next = found[i];
            let last = &mut found[i - 1];
            if last.pass == next.pass {
                let cut = next.start.min(next.end);
                let distance = self.recorded_frames_between(last.start, next.start);
                if cut < last.start || distance + next.frame_offset() <= last.frame_offset() {
                    last.end_frame = last.first_frame;
                }
                last.end = last.end.min(cut);
            }
        }
        found.retain(|stretch| {
            stretch.start <= stretch.end && stretch.first_frame < stretch.end_frame
        });
        found
    }

    /// Whether what was heard at this position, in this pass, belongs to the
    /// recording and not to the count-in.
    pub fn has_begun(&self, (tick, pass): (f64, u32)) -> bool {
        pass > self.first_pass || (pass == self.first_pass && tick > self.from as f64)
    }

    /// The segment in which the recording begins. In front of it can be what was
    /// heard before the engine began to count in, and dropouts during the count-in.
    fn first_segment(&self) -> Option<usize> {
        let is_first = |s: &Segment| s.pass == self.first_pass && s.ticks_per_frame > 0.0;
        // It may begin a frame late.
        let is_before = |s: &Segment| s.tick <= self.from as f64 + s.ticks_per_frame;
        let mut segments = self.segments.iter();
        let last = segments.rposition(|s| is_first(s) && is_before(s));
        last.or_else(|| self.late_segment())
    }

    /// The first buffer may come long after the music has begun, for example from a
    /// microphone that has to be woken up, or even after the cycle has jumped. What
    /// was heard before the recording is later in the song, or in a later pass.
    fn late_segment(&self) -> Option<usize> {
        let segments = self.segments.iter().enumerate();
        segments
            .filter(|(_, s)| s.ticks_per_frame > 0.0 && s.pass >= self.first_pass)
            .min_by(|(_, a), (_, b)| a.pass.cmp(&b.pass).then(a.tick.total_cmp(&b.tick)))
            .map(|(i, _)| i)
    }

    /// The same for a file of which nobody knows what was heard meanwhile, because
    /// nothing was playing. It begins where the recording should have begun. `None`
    /// if it is so short that somebody has only changed their mind.
    pub fn without_place(&self, frames: u64) -> Option<Self> {
        let has_moved = self.segments.iter().any(|s| s.ticks_per_frame > 0.0);
        if self.punch.is_some() || has_moved || (frames as f64) < self.rate {
            return None;
        }
        let beginning = Segment {
            frame: 0,
            tick: self.from as f64,
            ticks_per_frame: 1.0
                / self
                    .tempo
                    .bpm_at(self.from as f64)
                    .samples_per_tick(self.rate),
            pass: self.first_pass,
        };
        Some(Self {
            segments: vec![beginning],
            cycle: None,
            until: None,
            ..self.clone()
        })
    }

    /// The whole tick. The cycle jumps between two frames, so its edges are only
    /// nearly there.
    fn snapped(&self, tick: f64, segment: &Segment) -> Ticks {
        let is_near = |edge: &Ticks| (tick - *edge as f64).abs() < 1.5 * segment.ticks_per_frame;
        let cycle = self.cycle.map(|(start, end)| [start, end]);
        let punch = self.punch.map(|p| [p.left, p.right]);
        let edge = cycle.into_iter().chain(punch).flatten().find(is_near);
        edge.unwrap_or(tick.round() as Ticks)
    }

    /// Whether it ends where the range or the cycle did, and not where somebody stopped.
    pub fn is_complete(&self, stretch: &Stretch) -> bool {
        let ends = [self.cycle.map(|(_, end)| end), self.punch.map(|p| p.right)];
        // The cycle can have become shorter meanwhile.
        let first = self.first_segment().unwrap_or(0);
        ends.contains(&Some(stretch.end))
            || self.segments[first..].iter().any(|s| {
                s.pass > self.first_pass + stretch.pass
                    && self.until.is_none_or(|(_, pass)| s.pass <= pass)
            })
    }

    /// How far the passes through a punch range go that nobody has stopped, from the parts of the
    /// file and where each one ends in the song. The pass that goes on furthest can be stopped
    /// although an earlier one is complete. Without one, nothing is complete behind the left edge,
    /// and it is a punch all the same. A part that has become longer in a new tempo goes no further
    /// than it was sung.
    pub fn complete_until<'a>(
        &self,
        parts: impl Iterator<Item = (&'a Stretch, Ticks)>,
    ) -> Option<Ticks> {
        let punch = self.punch?;
        let complete = parts.filter(|(stretch, _)| self.is_complete(stretch));
        let ends = complete.map(|(stretch, end)| end.min(stretch.end));
        Some(ends.max().unwrap_or(punch.left))
    }

    /// Leaves out the last pass if it is so short that it was only played until
    /// somebody pressed stop.
    pub fn without_remains(&self, mut stretches: Vec<Stretch>, bars: &Bars) -> Vec<Stretch> {
        let (Some(first), Some(last)) = (stretches.first(), stretches.last()) else {
            return stretches;
        };
        let pass = last.pass;
        let is_behind = self.cycle.is_some_and(|(_, end)| last.end >= end);
        if pass == first.pass || is_behind || self.is_complete(last) {
            return stretches;
        }
        let start = (stretches.iter().find(|s| s.pass == pass)).map_or(last.start, |s| s.start);
        let bar = bars.at(start).signature.bar_length();
        if last.end - start < bar {
            stretches.retain(|stretch| stretch.pass != pass);
        }
        stretches
    }

    /// The length of the file, counted as the model does.
    pub fn model_frames(&self, frames: u64) -> u64 {
        (frames as f64 * SAMPLE_RATE / self.rate).round() as u64
    }

    pub fn recorded_frames_between(&self, start: Ticks, end: Ticks) -> f64 {
        self.tempo.frames_between(start, end) * self.rate / SAMPLE_RATE
    }

    // ---- on disk ----------------------------------------------------------

    pub fn encode(&self) -> String {
        let mut text = format!(
            "track = {:032x}\nfrom = {}\nbpm = {}\npass = {}\nrate = {}\n",
            self.track.raw(),
            self.from,
            self.tempo.bpm_at(0.).get(),
            self.first_pass,
            self.rate,
        );
        let name: String = (self.track_name.chars())
            .filter(|c| !c.is_control())
            .collect();
        // Writing to a string cannot fail.
        let _ = writeln!(text, "name = {name}");
        if let Some((start, end)) = self.cycle {
            let _ = writeln!(text, "cycle = {start} {end}");
        }
        if let Some(Punch { left, right }) = self.punch {
            let _ = writeln!(text, "punch = {left} {right}");
        }
        let _ = writeln!(text, "overlapping = {}", self.overlapping.name());
        for (tick, bpm) in self.tempo.changes() {
            let _ = writeln!(text, "tempo = {tick} {}", bpm.get());
        }
        for segment in &self.segments {
            let Segment {
                frame,
                tick,
                ticks_per_frame,
                pass,
            } = segment;
            let _ = writeln!(text, "segment = {frame} {tick} {ticks_per_frame} {pass}");
        }
        text
    }

    /// `None` if something is missing or damaged.
    pub fn parse(text: &str) -> Option<Self> {
        let mut facts = Self::unknown();
        let mut changes = Vec::new();
        let mut missing = vec!["track", "from", "bpm", "pass", "rate", "name"];
        for line in text.lines() {
            let (key, value) = line.split_once(" = ")?;
            let mut numbers = value.split(' ');
            missing.retain(|name| *name != key);
            match key {
                "track" => {
                    facts.track = TrackId::from_raw(u128::from_str_radix(value, 16).ok()?);
                }
                "from" => facts.from = value.parse().ok()?,
                "bpm" => facts.tempo = Bpm::new(value.parse().ok()?)?.into(),
                "tempo" => changes.push((
                    numbers.next()?.parse().ok()?,
                    Bpm::new(numbers.next()?.parse().ok()?)?,
                    None,
                )),
                "pass" => facts.first_pass = value.parse().ok()?,
                "rate" => facts.rate = value.parse().ok()?,
                "name" => facts.track_name = value.into(),
                "cycle" => {
                    let mut next = || numbers.next()?.parse().ok();
                    facts.cycle = Some((next()?, next()?));
                }
                "punch" => {
                    facts.punch = Some(Punch {
                        left: numbers.next()?.parse().ok()?,
                        right: numbers.next()?.parse().ok()?,
                    });
                }
                "overlapping" => {
                    facts.overlapping = OverlappingAudio::named(value).unwrap_or_default();
                }
                "segment" => facts.segments.push(Segment {
                    frame: numbers.next()?.parse().ok()?,
                    tick: numbers.next()?.parse().ok()?,
                    ticks_per_frame: numbers.next()?.parse().ok()?,
                    pass: numbers.next()?.parse().ok()?,
                }),
                // Of a newer version.
                _ => {}
            }
        }
        facts.tempo = TempoMap::new(facts.tempo.bpm_at(0.), changes);
        let is_usable = missing.is_empty() && facts.rate >= 1.0 && facts.from >= 0;
        is_usable.then_some(facts)
    }

    /// For a file without a note: from the start of the project, at its tempo.
    pub fn of_lost_file(rate: f64, bpm: Bpm) -> Self {
        Self {
            rate,
            tempo: bpm.into(),
            segments: vec![Segment {
                frame: 0,
                tick: 0.0,
                ticks_per_frame: 1.0 / bpm.samples_per_tick(rate),
                pass: 0,
            }],
            ..Self::unknown()
        }
    }

    fn unknown() -> Self {
        Self {
            track: TrackId::from_raw(0),
            track_name: "Recovered".into(),
            from: 0,
            tempo: TempoMap::default(),
            cycle: None,
            punch: None,
            overlapping: OverlappingAudio::default(),
            first_pass: 0,
            rate: SAMPLE_RATE,
            segments: Vec::new(),
            until: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BAR: Ticks = 4 * moss_project_model::TICKS_PER_QUARTER;
    /// Frames of a bar at 120 bpm and 48 kHz.
    const BAR_FRAMES: u64 = 96_000;
    const PER_FRAME: f64 = BAR as f64 / BAR_FRAMES as f64;

    fn segment(frame: u64, tick: f64, pass: u32) -> Segment {
        Segment {
            frame,
            tick,
            ticks_per_frame: PER_FRAME,
            pass,
        }
    }

    fn silence(frame: u64, tick: f64) -> Segment {
        Segment {
            ticks_per_frame: 0.0,
            ..segment(frame, tick, 0)
        }
    }

    fn facts(segments: &[Segment]) -> Facts {
        Facts {
            track: TrackId::from_raw(7),
            track_name: "Lead = Voice".into(),
            from: 2 * BAR,
            segments: segments.to_vec(),
            ..Facts::unknown()
        }
    }

    fn places(facts: &Facts, frames: u64) -> Vec<(Ticks, Ticks, u64, u32)> {
        let stretches = facts.stretches(frames).into_iter();
        stretches
            .map(|s| (s.start, s.end, s.frame.round() as u64, s.pass))
            .collect()
    }

    #[test]
    fn the_count_in_is_left_out() {
        let bar = BAR as f64;
        // Silence, then a bar of count-in.
        let facts = facts(&[silence(0, 0.0), segment(1_000, bar, 0)]);
        assert_eq!(places(&facts, 50_000), []);
        assert_eq!(
            places(&facts, 1_000 + 2 * BAR_FRAMES),
            [(2 * BAR, 3 * BAR, 97_000, 0)]
        );
    }

    #[test]
    fn a_dropout_in_the_count_in_moves_the_beginning() {
        let bar = BAR as f64;
        // In the middle of the count-in, 4 800 frames are not heard.
        let late = segment(52_800, 1.5 * bar, 0);
        let facts = facts(&[silence(0, 0.0), segment(0, bar, 0), late]);
        let found = places(&facts, 3 * BAR_FRAMES);
        assert_eq!(found[0].2, 52_800 + 48_000);
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn what_was_playing_before_is_not_taken_for_the_beginning() {
        let bar = BAR as f64;
        // Somebody stops in the second pass at bar 2 and records at once.
        let old = segment(0, 2.1 * bar, 1);
        let old_first = segment(0, 0.5 * bar, 0);
        for old in [old, old_first] {
            let facts = facts(&[old, silence(900, bar), segment(1_000, bar, 0)]);
            assert_eq!(places(&facts, 2 * BAR_FRAMES)[0].2, 97_000);
        }
    }

    #[test]
    fn a_microphone_that_comes_late_loses_only_what_it_has_missed() {
        let bar = BAR as f64;
        for (tick, start) in [(2.6, 13), (9.0, 45)] {
            let facts = facts(&[segment(0, tick * bar, 0)]);
            let found = places(&facts, BAR_FRAMES);
            assert_eq!(found, [(start * BAR / 5, (start + 5) * BAR / 5, 0, 0)]);
        }
        // What was heard before the recording, later in the song.
        let old = segment(0, 20.0 * bar, 0);
        let late = facts(&[old, silence(900, bar), segment(1_000, 3.0 * bar, 0)]);
        let found = places(&late, 1_000 + BAR_FRAMES);
        assert_eq!(found, [(3 * BAR, 4 * BAR, 1_000, 0)]);
        // Not before the third pass, in the middle of the cycle.
        let mut late = facts(&[segment(0, 1.5 * bar, 2), segment(BAR_FRAMES / 2, bar, 3)]);
        late.cycle = Some((BAR, 2 * BAR));
        let found = places(&late, BAR_FRAMES * 3 / 2);
        let first = (3 * BAR / 2, 2 * BAR, 0, 2);
        assert_eq!(found, [first, (BAR, 2 * BAR, BAR_FRAMES / 2, 3)]);
    }

    #[test]
    fn a_file_of_a_song_that_stood_still_begins_where_it_should_have() {
        let facts = facts(&[silence(0, 0.0)]);
        assert_eq!(places(&facts, BAR_FRAMES), []);
        assert_eq!(facts.without_place(BAR_FRAMES / 4), None);
        let placed = facts.without_place(BAR_FRAMES).unwrap();
        assert_eq!(places(&placed, BAR_FRAMES), [(2 * BAR, 3 * BAR, 0, 0)]);
        // This one was only the count-in.
        let mut counted = facts.clone();
        counted.segments.push(segment(1_000, 0.0, 0));
        assert_eq!(counted.without_place(BAR_FRAMES), None);
    }

    #[test]
    fn a_dropout_in_the_music_begins_another_stretch() {
        let bar = BAR as f64;
        // After a bar, 4 800 frames are lost. Later, half a millisecond is.
        let shifted = segment(BAR_FRAMES + 4_800, 3.0 * bar, 0);
        let little = segment(
            BAR_FRAMES + 4_800 + 1_024,
            3.0 * bar + 1_000.0 * PER_FRAME,
            0,
        );
        let facts = facts(&[segment(0, 2.0 * bar, 0), shifted, little]);
        let found = places(&facts, 2 * BAR_FRAMES + 4_800);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0].0, 2 * BAR);
        assert_eq!((found[1].0, found[1].2), (3 * BAR, 100_800));
        assert!((found[1].1 - 4 * BAR).abs() < 20);
    }

    #[test]
    fn no_part_of_a_pass_is_there_twice_after_dropouts() {
        // From each of these frames on, everything is heard 30 ms later. The first one is at once,
        // and two in a row leave nothing of what is between them.
        let late = [&[480][..], &[BAR_FRAMES], &[BAR_FRAMES, BAR_FRAMES + 480]];
        for (frames, count) in late.into_iter().zip([1, 2, 2]) {
            let mut segments = vec![segment(0, 2.0 * BAR as f64, 0)];
            for (i, &frame) in frames.iter().enumerate() {
                let heard = frame as f64 - 1_440.0 * (i + 1) as f64;
                segments.push(segment(frame, 2.0 * BAR as f64 + heard * PER_FRAME, 0));
            }
            let found = places(&facts(&segments), 2 * BAR_FRAMES);
            assert_eq!(found.len(), count, "{found:?}");
            assert!(found.windows(2).all(|it| it[0].1 == it[1].0), "{found:?}");
        }
    }

    #[test]
    fn the_cycle_makes_a_stretch_of_each_pass() {
        let bar = BAR as f64;
        // The jump is heard a third of a frame before the frame that begins there.
        let start = 2.0 * bar - 0.3 * PER_FRAME;
        let mut facts = facts(&[
            segment(0, bar, 3),
            segment(2 * BAR_FRAMES, start, 4),
            segment(3 * BAR_FRAMES, start, 5),
        ]);
        facts.cycle = Some((2 * BAR, 3 * BAR));
        facts.first_pass = 3;
        let whole = |pass| (2 * BAR, 3 * BAR, u64::from(pass + 1) * BAR_FRAMES, pass);
        let found = places(&facts, 3 * BAR_FRAMES + BAR_FRAMES / 2);
        assert_eq!(found[..2], [whole(0), whole(1)]);
        assert_eq!((found[2].0, found[2].3), (2 * BAR, 2));

        let bars = Bars::default();
        let kept = |frames| {
            let stretches = facts.stretches(frames);
            facts.without_remains(stretches, &bars).len()
        };
        assert_eq!(kept(3 * BAR_FRAMES + BAR_FRAMES / 2), 2);
        assert_eq!(kept(4 * BAR_FRAMES), 3, "a whole bar");
        assert_eq!(kept(BAR_FRAMES + BAR_FRAMES / 2), 1, "the first one counts");

        // The cycle has become shorter since, and has jumped once more.
        let mut shorter = facts.clone();
        shorter.cycle = Some((0, 4 * BAR));
        shorter.segments.insert(0, segment(0, 0., 9));
        let stretches = shorter.stretches(3 * BAR_FRAMES + BAR_FRAMES / 2);
        let left = shorter.without_remains(stretches, &bars);
        assert_eq!(left.len(), 2, "the high pass was before the recording");
        let last = *shorter.segments.last().unwrap();
        shorter.segments.push(Segment {
            frame: 3 * BAR_FRAMES + BAR_FRAMES / 2,
            pass: last.pass + 1,
            ..last
        });
        let stretches = shorter.stretches(3 * BAR_FRAMES + BAR_FRAMES / 2);
        assert_eq!(shorter.without_remains(stretches, &bars).len(), 3);

        // Stopped shortly before the jump, but the take goes on a little longer.
        facts.until = Some((2.9 * bar, 4));
        let found = places(&facts, 4 * BAR_FRAMES);
        assert_eq!(found.len(), 2);
        assert_eq!(found[1].1, (2.9 * bar).round() as Ticks);
    }

    #[test]
    fn a_short_punch_can_straddle_a_tempo_change() {
        let left = 2 * BAR;
        let right = left + TICKS_PER_SHOWN_TICK;
        let mut facts = facts(&[
            segment(0, left as f64, 0),
            Segment {
                ticks_per_frame: 0.5,
                ..segment(12, left as f64 + 12.0 * PER_FRAME, 0)
            },
        ]);
        facts.punch = Some(Punch { left, right });
        assert!(!passes(&facts.stretches(20)).any(|pass| pass.has_music()));
        assert_eq!(places(&facts, 32), [(left, right, 0, 0)]);
    }

    #[test]
    fn the_fade_after_a_jump_makes_no_region_even_for_an_older_reader() {
        let left = 2 * BAR;
        let right = left + BAR / 4;
        let tail = Segment {
            ticks_per_frame: CYCLE_TAIL_RATE,
            ..segment(24_000, BAR as f64, 1)
        };
        let mut plain = facts(&[segment(0, left as f64, 0), segment(24_000, left as f64, 1)]);
        plain.cycle = Some((left, right));
        for punch in [Some(Punch { left, right }), None] {
            plain.punch = punch;
            let mut padded = plain.clone();
            padded.segments[1].frame += 960;
            padded.segments.insert(1, tail);
            assert_eq!(Facts::parse(&padded.encode()), Some(padded.clone()));
            let mut expected = plain.stretches(48_000);
            expected[1].frame += 960.;
            expected[1].first_frame += 960;
            expected[1].end_frame += 960;
            assert_eq!(padded.stretches(48_960), expected);
            assert_eq!(padded.stretches(24_500), expected[..1]);
        }
    }

    #[test]
    fn a_punch_keeps_whole_passes_even_when_the_cycle_cuts_it_short() {
        let left = 2 * BAR;
        let right = left + BAR / 2;
        let mut facts = facts(&[
            segment(0, left as f64 - 0.3 * PER_FRAME, 3),
            segment(24_000, left as f64 + 0.3 * PER_FRAME, 4),
        ]);
        facts.first_pass = 3;
        facts.cycle = Some((left, left + BAR / 4));
        facts.punch = Some(Punch { left: BAR, right });
        let end = left + BAR / 4;
        let kept = |facts: &Facts, frames| {
            let stretches = facts.stretches(frames);
            facts.without_remains(stretches, &Bars::default()).len()
        };
        assert_eq!(kept(&facts, 36_000), 1);
        assert_eq!(kept(&facts, 48_000), 2);
        let both = [(left, end, 0, 0), (left, end, 24_000, 1)];
        assert_eq!(places(&facts, 48_000), both);
        // This time it is the punch end that falls between two frames.
        facts.cycle = Some((BAR, 3 * BAR));
        facts.punch = Some(Punch { left, right: end });
        assert_eq!(places(&facts, 48_000), both);
        assert_eq!(kept(&facts, 48_000), 2);
        facts.segments.clear();
        assert_eq!(facts.without_place(BAR_FRAMES), None);
    }

    #[test]
    fn a_note_is_read_as_it_was_written() {
        let mut facts = facts(&[segment(12, -1.25e-7, 0), segment(99, 1.0 / 3.0, 1)]);
        facts.cycle = Some((BAR, 2 * BAR));
        facts.rate = 44_100.0;
        facts.overlapping = OverlappingAudio::NewRegion;
        facts.tempo = TempoMap::new(Bpm::new(123.456).unwrap(), [(BAR, Bpm::default(), None)]);
        let text = facts.encode();
        assert_eq!(Facts::parse(&text), Some(facts.clone()));
        facts.punch = Some(Punch {
            left: BAR,
            right: 3 * BAR,
        });
        assert_eq!(Facts::parse(&facts.encode()), Some(facts));
        // An older Moss has no such line, and a later one may know more.
        for line in ["", "overlapping = tracks\n"] {
            let other = Facts::parse(&text.replace("overlapping = new_region\n", line));
            assert_eq!(other.unwrap().overlapping, OverlappingAudio::TakeFolder);
        }
        assert!(Facts::parse(&format!("{text}mood = good\n")).is_some());
        for damaged in ["", "track", &text[40..], &text.replace("44100", "x")] {
            assert_eq!(Facts::parse(damaged), None, "{damaged}");
        }
    }
}
