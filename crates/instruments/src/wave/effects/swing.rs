//! What moves Chorus and Phaser.

use super::{super::step::FRAMES, Moment};
use moss_sound_kit::sine;

/// A slow sine. As long as nothing rings it is where it would be if it had run since the first
/// bar, so a song sounds the same each time. While something rings it goes on, also when the
/// song jumps: nobody could hear it jump without a click.
pub struct Swing {
    /// How long a frame is.
    seconds: f64,
    hz: f64,
    /// In cycles, at the first frame of the step.
    phase: f64,
}

impl Swing {
    pub fn new(rate: f64) -> Self {
        Self {
            seconds: 1. / rate,
            hz: 0.,
            phase: 0.,
        }
    }

    /// Before each step.
    pub fn next(&mut self, now: &Moment, hz: f64, is_silent: bool) {
        self.phase += self.hz * self.seconds * FRAMES as f64;
        self.hz = hz;
        if is_silent && let Some(frame) = now.song {
            self.phase = hz * self.seconds * frame as f64;
        }
        self.phase -= self.phase.floor();
    }

    /// From -1 to 1 for the left and the right side, which is a quarter ahead.
    #[inline(always)]
    pub fn at(&self, frame: usize) -> [f64; 2] {
        let phase = self.phase + self.hz * self.seconds * frame as f64;
        [sine(phase), sine(phase + 0.25)]
    }
}
