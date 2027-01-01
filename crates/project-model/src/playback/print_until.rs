//! How far a print follows the song. Behind that, the effects only die away.

use super::freeze_key::LONGEST_TAIL_SECONDS;
use crate::{
    FlexMap, Passage, PassageSound, Print, Project, SAMPLE_RATE, Segment, TempoMap, Ticks, Version,
};

/// For so many frames a print follows the song behind the end of its passage, or of the file that
/// goes in if that ends later, because what is cut there rings on for a moment.
pub const PRINT_RINGS_ON: f64 = 0.05 * SAMPLE_RATE;

/// How far a print follows the song, in ticks of the song.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PrintUntil {
    /// Regions and notes that begin before this are in the file, also on a strip that steers.
    /// The end of the passage, or [`Self::until`] during a hold.
    pub begins: Ticks,
    /// It is rendered up to here in any case.
    pub range: Ticks,
    /// Curves count up to here. That is the end of [`Self::range`], and then the effects only die
    /// away. But if one of them holds a sound there, the song plays on for as long as the file can
    /// get, or the hold would never end.
    pub until: Ticks,
    /// Tempo and time signatures before this count. Plug-ins on a print with a side chain keep
    /// getting the song clock while the effects die away, even when the notes have stopped.
    pub clock: Ticks,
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
        let detectors = self.detector_tracks(segment);
        let is_steered = !detectors.is_empty();
        let steady: TempoMap = song.first().into();
        let first_change = song.changes().next();
        let clock_for = |at: Ticks, ticks: f64| {
            // Keep the same rounding when the first tempo change is beyond this interval.
            if is_steered && first_change.is_none_or(|(next, _)| ticks <= (next - at) as f64) {
                &steady
            } else {
                song
            }
        };
        let after = |at, frames| {
            let clock = clock_for(at, steady.after_frames(at, frames));
            at + clock.after_frames(at, frames).ceil() as Ticks
        };
        let input_end = if let Some(print) = input {
            after(start, print.frames as f64)
        } else if let PassageSound::Notes {
            version,
            zero,
            rings,
            ..
        } = passage.sound
            && let Some(version) = self.version(version)
            && (rings || end - zero >= version.length)
        {
            self.version_end(version, zero, start, is_steered)
        } else {
            end
        };
        let input_end = end.max(input_end);

        let range = after(input_end, PRINT_RINGS_ON);
        let tail = steady.ticks_for_seconds(range, LONGEST_TAIL_SECONDS);
        let tail = clock_for(range, tail).ticks_for_seconds(range, LONGEST_TAIL_SECONDS);
        let until = range + tail.ceil() as Ticks;
        let own = segment.through[segment.before..].iter().copied();
        let steering = detectors.iter().filter(|id| self.can_hold(**id));
        let steering = steering.flat_map(|id| self.detector_effects(*id));
        let slots = own.chain(steering.map(|slot| slot.id));
        if self.holds_between(slots, input_end, until) {
            return PrintUntil {
                begins: until,
                range,
                until,
                clock: until,
            };
        }
        let dies_away = |range, clock| PrintUntil {
            begins: end,
            range,
            until: range,
            clock,
        };
        if is_steered {
            return dies_away(range, until);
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
            end,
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

    fn version_end(&self, version: &Version, zero: Ticks, start: Ticks, is_steered: bool) -> Ticks {
        let song = self.tempo();
        let (speed, flex) = self.version_stretch(version, zero);
        if flex.is_none() {
            let frames = version.frames as f64 - version.beat_zero as f64;
            let end = zero + (frames / version.bpm.samples_per_tick(SAMPLE_RATE)).ceil() as Ticks;
            if song.constant().is_some()
                || is_steered && song.changes().next().is_none_or(|(next, _)| next >= end)
            {
                return end;
            }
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
