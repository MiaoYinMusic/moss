//! The body of a drum: a skin that rings in eight modes, or a single tone that falls.
//!
//! The ratios of a skin are those of a circular membrane, see Fletcher and Rossing, The Physics
//! of Musical Instruments.

use super::step::{FRAMES, Fall, Lane, Slope, highest, sine};
use crate::wave::settle;
use moss_sound_kit::{log2, octaves};

pub const MODES: usize = 8;

/// A tone that begins higher.
#[derive(Clone, Copy, Debug)]
pub struct Sweep {
    pub semitones: f64,
    /// Before it falls, in seconds.
    pub waits: f64,
    /// Until one e-th is left, in seconds.
    pub time: f64,
}

#[derive(Debug)]
pub struct Skin {
    pub hertz: f64,
    /// Of each mode against the lowest.
    pub ratios: [f64; MODES],
    pub gains: [f64; MODES],
    /// To -60 dB.
    pub seconds: [f64; MODES],
    pub sweep: Sweep,
    /// How much louder it is at the start, and the time constant of that.
    pub strikes: [f64; 2],
    /// The highest sample without all that, so that it can become 1.
    pub peak: f64,
}

#[derive(Debug)]
pub struct Tone {
    pub hertz: f64,
    pub waits: f64,
    /// To -60 dB.
    pub seconds: f64,
    pub sweep: Sweep,
    /// Another one that no knob moves.
    pub sinks: Sweep,
}

#[derive(Debug)]
pub enum Body {
    None,
    Skin(Skin),
    Tone(Tone),
}

/// What knobs and the hit make of a body in this step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyAim {
    /// Times the frequency.
    pub pitch: f64,
    /// Times the seconds.
    pub decay: f64,
    /// How much louder each mode of a skin is than the one below it, in decibels.
    pub tilt: f64,
    /// How much softer a mode of a skin is for each octave over the lowest, in decibels: a soft
    /// hit wakes what is high less.
    pub soft: f64,
}

/// More does not end within what a bounce waits for.
pub const LONGEST: f64 = 10.;

pub struct Modes {
    skin: &'static Skin,
    /// A point that turns for each mode.
    x: [f32; MODES],
    y: [f32; MODES],
    /// How it turns and shrinks in a frame.
    turn: [[f32; MODES]; 2],
    falls: [Slope; MODES],
    /// In cycles for each frame, without the sweep.
    speeds: [f32; MODES],
    gains: [f32; MODES],
    /// Where they are at the end of the next step.
    targets: [f32; MODES],
    is_new: bool,
    waits: u32,
    /// How much higher it is now, as a part of the pitch.
    depth: f32,
    depth_slope: f32,
    strike: Fall,
    strike_slope: Slope,
    most: f32,
}

/// How often a sweep looks where it is.
const PART: usize = 8;

impl Modes {
    /// `depth` is how much higher it begins, as a part of the pitch.
    pub fn new(skin: &'static Skin, depth: f64, sweep_time: f64, waits: u32, rate: f64) -> Self {
        Self {
            skin,
            x: [0.; MODES],
            y: [-1.; MODES],
            turn: [[0.; MODES]; 2],
            falls: Default::default(),
            speeds: [0.; MODES],
            gains: [0.; MODES],
            targets: [0.; MODES],
            is_new: true,
            waits,
            depth: depth as f32,
            depth_slope: Slope::of_time_constant(sweep_time / PART as f64, rate).per_frame,
            strike: Fall::new(0),
            strike_slope: Slope::of_time_constant(skin.strikes[1], rate),
            most: 1.,
        }
    }

    pub fn aim(&mut self, aim: &BodyAim, rate: f64) {
        let skin = self.skin;
        let mut gains = skin.gains;
        for (mode, gain) in gains.iter_mut().enumerate() {
            let over = log2(skin.ratios[mode].max(1.));
            *gain *= crate::db(aim.tilt * mode as f64 - aim.soft * over);
        }
        // What is brighter must not be louder.
        let energy = |gains: &[f64; MODES]| -> f64 {
            let modes = gains.iter().zip(&skin.seconds);
            modes.map(|(gain, seconds)| gain * gain * seconds).sum()
        };
        let keep = (energy(&skin.gains) / energy(&gains)).sqrt() / skin.peak;
        for mode in 0..MODES {
            let hertz = skin.hertz * aim.pitch * skin.ratios[mode];
            let is_heard = hertz < highest(rate);
            self.targets[mode] = if is_heard { gains[mode] * keep } else { 0. } as f32;
            self.speeds[mode] = (hertz.min(highest(rate)) / rate) as f32;
            let seconds = (skin.seconds[mode].max(1e-3) * aim.decay).min(LONGEST);
            self.falls[mode] = Slope::new(seconds, rate);
        }
        if std::mem::take(&mut self.is_new) {
            self.gains = self.targets;
        }
        self.turn();
    }

    fn turn(&mut self) {
        for mode in 0..MODES {
            // A sweep up from below 0 is still a pitch, and one over the half of the rate stays
            // under it.
            let speed = (self.speeds[mode] * (1. + self.depth)).min(0.45);
            let keeps = if self.waits > 0 {
                1.
            } else {
                self.falls[mode].per_frame
            };
            self.turn[0][mode] = keeps * sine(speed + 0.25);
            self.turn[1][mode] = keeps * sine(speed);
        }
    }

    pub fn render(&mut self, out: &mut Lane) {
        let strike = self.strike.next(self.strike_slope);
        let (mut gains, mut moves) = (self.gains, [0.; MODES]);
        for m in 0..MODES {
            moves[m] = (self.targets[m] - gains[m]) * (1. / FRAMES as f32);
        }
        let more = self.skin.strikes[0] as f32;
        for (part, out) in out.chunks_mut(PART).enumerate() {
            if self.waits > 0 || self.depth != 0. {
                self.turn();
            }
            let [cosines, sines] = &self.turn;
            let (x, y) = (&mut self.x, &mut self.y);
            for (i, out) in out.iter_mut().enumerate() {
                let mut each = [0.; MODES];
                for m in 0..MODES {
                    let turned = x[m] * cosines[m] - y[m] * sines[m];
                    y[m] = x[m] * sines[m] + y[m] * cosines[m];
                    x[m] = turned;
                    each[m] = turned * gains[m];
                    gains[m] += moves[m];
                }
                let [a, b, c, d] = [0, 1, 2, 3].map(|m| each[m] + each[m + 4]);
                *out = ((a + c) + (b + d)) * (1. + more * strike.at(part * PART + i));
            }
            if self.waits > 0 {
                // To the frame would need a part of its own. Nobody hears seven frames.
                self.waits = self.waits.saturating_sub(PART as u32);
                if self.waits == 0 {
                    self.turn();
                }
            }
            if self.depth != 0. {
                self.depth *= self.depth_slope;
                if self.depth.abs() < 0.0003 {
                    self.depth = 0.;
                    self.turn();
                }
            }
        }
        settle(self.x.iter_mut().chain(&mut self.y));
        self.gains = self.targets;
        let gains = self.gains;
        let sizes = (0..MODES).map(|m| (self.x[m].abs() + self.y[m].abs()) * gains[m]);
        self.most = sizes.fold(0., f32::max);
    }

    /// The loudest that is still to come, about.
    pub fn most(&self) -> f32 {
        self.most
    }

    /// Of the lowest mode, in Hertz.
    pub fn pitch(&self, rate: f64) -> f32 {
        self.speeds[0] * (1. + self.depth) * rate as f32
    }
}

pub struct Falling {
    tone: &'static Tone,
    /// A whole cycle is all numbers of a `u32`.
    phase: u32,
    speed: f32,
    depths: [f32; 2],
    waits: [u32; 2],
    slopes: [f32; 2],
    level: Fall,
    slope: Slope,
}

impl Falling {
    pub fn new(tone: &'static Tone, depth: f64, sweep_time: f64, waits: u32, rate: f64) -> Self {
        let slope = |time| Slope::of_time_constant(time, rate).per_frame;
        let frames = |seconds: f64| (seconds * rate) as u32;
        Self {
            tone,
            phase: 0,
            speed: 0.,
            depths: [
                depth as f32,
                (octaves(tone.sinks.semitones / 12.) - 1.) as f32,
            ],
            waits: [frames(tone.sweep.waits), frames(tone.sinks.waits)],
            slopes: [slope(sweep_time), slope(tone.sinks.time)],
            level: Fall::new(waits + frames(tone.waits)),
            slope: Slope::default(),
        }
    }

    pub fn aim(&mut self, aim: &BodyAim, rate: f64) {
        self.speed = (self.tone.hertz * aim.pitch / rate * 4_294_967_296.) as f32;
        self.slope = Slope::new((self.tone.seconds * aim.decay).min(LONGEST), rate);
    }

    pub fn render(&mut self, out: &mut Lane) {
        let mut phases = [0_u32; FRAMES];
        for phase in &mut phases {
            *phase = self.phase;
            let speed = self.speed * (1. + self.depths[0] + self.depths[1]);
            // Under the half of the rate, as everything.
            self.phase = (self.phase).wrapping_add(speed.clamp(0., 1.9e9) as i32 as u32);
            for i in 0..2 {
                if self.waits[i] > 0 {
                    self.waits[i] -= 1;
                } else {
                    self.depths[i] *= self.slopes[i];
                }
            }
        }
        settle(&mut self.depths);
        let level = self.level.next(self.slope);
        for (i, (out, phase)) in out.iter_mut().zip(phases).enumerate() {
            let place = (phase >> 8) as i32 as f32 * (1. / 16_777_216.);
            *out = sine(place) * level.at(i);
        }
    }

    pub fn most(&self) -> f32 {
        self.level.level
    }

    /// In Hertz.
    pub fn pitch(&self, rate: f64) -> f32 {
        let cycles = f64::from(self.speed) / 4_294_967_296.;
        (cycles * rate) as f32 * (1. + self.depths[0] + self.depths[1])
    }
}
