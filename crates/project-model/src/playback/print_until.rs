//! How far a print follows the song. Behind that, the effects only die away.

use super::freeze_key::LONGEST_TAIL_SECONDS;
use crate::{FlexMap, Passage, PassageSound, Print, Project, SAMPLE_RATE, Segment, Ticks, Version};

/// For so many frames a print follows the song behind the end of its passage, or of the file that
/// goes in if that ends later, because what is cut there rings on for a moment.
pub const PRINT_RINGS_ON: f64 = 0.05 * SAMPLE_RATE;

/// How far a print follows the song, in ticks of the song.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PrintUntil {
    /// What begins before this is in the file: regions and notes, also on a strip that steers, and
    /// tempo and time signatures. The end of the passage, or [`Self::until`] during a hold.
    pub begins: Ticks,
    /// It is rendered up to here in any case.
    pub range: Ticks,
    /// Curves count up to here. That is the end of [`Self::range`], and then the effects only die
    /// away. But if one of them holds a sound there, the song plays on for as long as the file can
    /// get, or the hold would never end.
    pub until: Ticks,
}

impl PrintUntil {
    /// Whether an effect holds a sound behind the end.
    pub fn is_held(&self) -> bool {
        self.until > self.range
    }
}

impl Project {
    /// Where a file of `segment` stops following the song. `input` is the print that goes in.
    ///
    /// Whoever renders it lets the song go on up to here, and what a print is known by has
    /// everything up to here. So nobody else may say where that is.
    pub fn print_until(
        &self,
        passage: &Passage,
        segment: &Segment,
        input: Option<&Print>,
    ) -> PrintUntil {
        let song = self.tempo();
        let start = passage.start;
        let end = passage.end;
        let input_end = if let Some(print) = input {
            start + song.after_frames(start, print.frames as f64).ceil() as Ticks
        } else if let PassageSound::Notes {
            version,
            zero,
            rings,
            ..
        } = passage.sound
            && let Some(version) = self.version(version)
            && (rings || end - zero >= version.length)
        {
            self.version_end(version, zero, start)
        } else {
            end
        };
        let input_end = end.max(input_end);

        let range = input_end + song.after_frames(input_end, PRINT_RINGS_ON).ceil() as Ticks;
        let until = range + song.ticks_for_seconds(range, LONGEST_TAIL_SECONDS).ceil() as Ticks;
        let detectors = self.detector_tracks(segment);
        let own = segment.through[segment.before..].iter().copied();
        let steering = detectors.iter().filter(|id| self.can_hold(**id));
        let steering = steering.flat_map(|id| self.detector_effects(*id));
        let slots = own.chain(steering.map(|slot| slot.id));
        if self.holds_between(slots, input_end, until) {
            return PrintUntil {
                begins: until,
                range,
                until,
            };
        }
        let dies_away = |range| PrintUntil {
            begins: end,
            range,
            until: range,
        };
        if !detectors.is_empty() {
            return dies_away(range);
        }

        // Such a print has a clock of its own that knows no other tempo behind the passage. What
        // sounds there keeps its seconds.
        let first = if self.goes_with_the_song(passage) {
            0
        } else {
            start
        };
        let anchor = self.bars().at(first).start;
        let clock = song.from(anchor, end);
        let mut print_end = input_end - anchor;
        if input_end > end && song.constant().is_none() {
            let frames = song.frames_between(end, input_end);
            let edge = end - anchor;
            print_end = edge + clock.after_frames(edge, frames).ceil() as Ticks;
        }
        dies_away(
            anchor + print_end + clock.after_frames(print_end, PRINT_RINGS_ON).ceil() as Ticks,
        )
    }

    /// How a version is stretched if its first beat lies at `zero`: by one speed, or by a map if
    /// the tempo changes.
    pub fn version_stretch(&self, version: &Version, zero: Ticks) -> (f64, Option<FlexMap>) {
        let target = self.tempo().from(zero, zero + version.length);
        if let (Some(from), Some(to)) = (version.tempo.constant(), target.constant()) {
            return (to.get() / from.get(), None);
        }
        let flex = (target != version.tempo).then(|| {
            FlexMap::default().retimed(&version.tempo, &target, version.beat_zero, version.frames)
        });
        (1., flex)
    }

    fn version_end(&self, version: &Version, zero: Ticks, start: Ticks) -> Ticks {
        let song = self.tempo();
        let (speed, flex) = self.version_stretch(version, zero);
        if song.constant().is_some() && flex.is_none() {
            let frames = version.frames as f64 - version.beat_zero as f64;
            return zero + (frames / version.bpm.samples_per_tick(SAMPLE_RATE)).ceil() as Ticks;
        }

        // The file is stretched as a whole, and only then cut at a frame.
        let output = |frame| {
            let frame = flex.as_ref().map_or(frame, |map| map.output_frame(frame));
            (frame / speed).round() as u64
        };
        let first = version.beat_zero as f64 + version.tempo.frames_at((start - zero) as f64);
        let left = output(version.frames as f64).saturating_sub(output(first));
        start + song.after_frames(start, left as f64).ceil() as Ticks
    }
}
