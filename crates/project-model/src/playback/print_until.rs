//! How far a print follows the song. Behind that, the effects only die away.

use crate::{FlexMap, Passage, PassageSound, Print, Project, SAMPLE_RATE, Segment, Ticks, Version};

/// For so many frames a print follows the song behind the end of its passage, or of the file that
/// goes in if that ends later, because what is cut there rings on for a moment.
pub const PRINT_RINGS_ON: f64 = 0.05 * SAMPLE_RATE;

impl Project {
    /// Where a file of `segment` stops following the song, in ticks of the song. `input` is the
    /// print that goes in.
    ///
    /// Whoever renders it lets the song go on up to here, and then the effects only die away. The
    /// recipe takes the curves up to here.
    pub fn print_until(
        &self,
        passage: &Passage,
        segment: &Segment,
        input: Option<&Print>,
    ) -> Ticks {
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
        if !self.detector_tracks(segment).is_empty() {
            return input_end + song.after_frames(input_end, PRINT_RINGS_ON).ceil() as Ticks;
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
        anchor + print_end + clock.after_frames(print_end, PRINT_RINGS_ON).ceil() as Ticks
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
