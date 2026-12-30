//! What all parts of a step share. A voice counts its steps from its hit and the kit from its
//! waking, so what they do depends neither on the blocks nor on where the song began.

use moss_sound_kit::octaves;

pub const FRAMES: usize = 32;

pub type Lane = [f32; FRAMES];

/// A straight way through a step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Line {
    from: f32,
    slope: f32,
    to: f32,
}

impl Line {
    pub fn new(from: f32, to: f32) -> Self {
        Self {
            from,
            slope: (to - from) * (1. / FRAMES as f32),
            to,
        }
    }

    pub fn still(at: f32) -> Self {
        Self::new(at, at)
    }

    /// That of the next step.
    pub fn then(self, to: f32) -> Self {
        Self::new(self.to, to)
    }

    #[inline(always)]
    pub fn at(self, frame: usize) -> f32 {
        self.from + self.slope * frame as f32
    }

    pub fn end(self) -> f32 {
        self.to
    }

    pub fn is_still_at(self, value: f32) -> bool {
        self.from == value && self.to == value
    }

    pub fn most(self) -> f32 {
        self.from.abs().max(self.to.abs())
    }
}

/// How fast something dies away.
#[derive(Clone, Copy, Debug, Default)]
pub struct Slope {
    /// In each frame.
    octaves: f64,
    pub per_frame: f32,
    per_step: f32,
}

impl Slope {
    /// By 60 dB in so many seconds.
    pub fn new(seconds: f64, rate: f64) -> Self {
        // Three times the binary logarithm of 10.
        Self::of_octaves(9.965_784_284_662_087 / (seconds * rate))
    }

    /// To one e-th in so many seconds.
    pub fn of_time_constant(seconds: f64, rate: f64) -> Self {
        Self::of_octaves(std::f64::consts::LOG2_E / (seconds * rate))
    }

    fn of_octaves(octaves: f64) -> Self {
        Self {
            octaves,
            per_frame: down(octaves),
            per_step: down(octaves * FRAMES as f64),
        }
    }

    pub fn over(self, frames: u32) -> f32 {
        down(self.octaves * f64::from(frames))
    }
}

fn down(by: f64) -> f32 {
    octaves(-by) as f32
}

/// A level that stays for a while and then falls.
#[derive(Clone, Copy, Debug, Default)]
pub struct Fall {
    pub level: f32,
    /// In frames.
    pub waits: u32,
}

impl Fall {
    pub fn new(waits: u32) -> Self {
        Self { level: 1., waits }
    }

    pub fn next(&mut self, slope: Slope) -> Line {
        let from = self.level;
        self.level *= match self.waits {
            0 => slope.per_step,
            waits if waits >= FRAMES as u32 => 1.,
            waits => slope.over(FRAMES as u32 - waits),
        };
        if self.level < 1e-20 {
            self.level = 0.;
        }
        self.waits = self.waits.saturating_sub(FRAMES as u32);
        Line::new(from, self.level)
    }
}

/// The sine of a place in a cycle, from 0 to 1. That of the system and that of the kit are too
/// slow for eight modes, and [`f32::round`] is a call on some processors.
#[inline(always)]
pub fn sine(place: f32) -> f32 {
    let t = 0.5 - place;
    let folded = 0.25 - (t.abs() - 0.25).abs();
    let a = std::f32::consts::TAU * folded.copysign(t);
    let b = a * a;
    const C: [f32; 5] = [
        -1. / 6.,
        1. / 120.,
        -1. / 5040.,
        1. / 362_880.,
        -1. / 39_916_800.,
    ];
    a * (1. + b * (C[0] + b * (C[1] + b * (C[2] + b * (C[3] + b * C[4])))))
}

/// Noise from -1 to 1. The state must not be 0.
#[inline(always)]
pub fn white(state: &mut u32) -> f32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state as i32 as f32 * (1. / 2_147_483_648.)
}

/// No filter goes higher, because above half of the rate it would swing up without end.
pub fn highest(rate: f64) -> f64 {
    0.45 * rate
}

pub fn decibels(value: f64) -> f32 {
    crate::db(value) as f32
}

/// The lowest place of a knob in decibels is silence.
pub fn knob_gain(value: f64) -> f32 {
    if value <= -60. { 0. } else { decibels(value) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fall_waits_and_then_has_60_decibels_in_its_time() {
        let slope = Slope::new(0.1, 48000.);
        let mut fall = Fall::new(100);
        let mut line = Line::still(0.);
        // 100 frames and then a tenth of a second.
        for _ in 0..154 {
            line = fall.next(slope);
        }
        assert!((line.at(4) / 0.001 - 1.).abs() < 0.02, "{}", line.at(4));
        assert!((slope.per_frame.powi(4800) / 0.001 - 1.).abs() < 0.01);
    }

    /// Only ARM flushes numbers that are too small. Others take long for each of them.
    #[test]
    fn a_fall_ends() {
        // That of an empty band. A band beside it can go on for seconds.
        let slope = Slope::new(0.01, 48000.);
        let mut fall = Fall::new(0);
        let tiny = (0..1000)
            .map(|_| fall.next(slope).end())
            .position(|level| level != 0. && level < f32::MIN_POSITIVE);
        assert_eq!((tiny, fall.level), (None, 0.));
    }

    #[test]
    fn the_sine_is_exact_enough_for_a_mode() {
        for i in 0..=1000 {
            let place = f64::from(i) / 1000.;
            let wanted = moss_sound_kit::sine(place) as f32;
            assert!((sine(place as f32) - wanted).abs() < 5e-7, "{place}");
        }
    }
}
