//! The filter of a voice, and the soft clip in front of it.

use super::{
    parameters::Values,
    step::{Lane, Ramp, STEP, settle},
};
use crate::db;
use moss_sound_kit::{log2, octaves, sine};
use std::f32::consts::TAU;

/// Songs hold the places in the menu Type.
#[derive(Clone, Copy, PartialEq)]
enum Type {
    /// The sound passes as it is.
    Off,
    /// One or two filters in a row, each with 12 dB in an octave.
    Pass(Pass, usize),
    /// An echo so short that one hears a pitch. 1 or -1 times itself.
    Comb(f32),
    /// Three band passes, where a voice has its formants.
    Formant,
}

#[derive(Clone, Copy, PartialEq)]
enum Pass {
    Low,
    High,
    Band,
    Notch,
}

impl Type {
    const ALL: [Self; 11] = [
        Self::Pass(Pass::Low, 1),
        Self::Pass(Pass::Low, 2),
        Self::Pass(Pass::High, 1),
        Self::Pass(Pass::High, 2),
        Self::Pass(Pass::Band, 1),
        Self::Pass(Pass::Band, 2),
        Self::Pass(Pass::Notch, 1),
        Self::Pass(Pass::Notch, 2),
        Self::Comb(1.),
        Self::Comb(-1.),
        Self::Formant,
    ];

    /// What this type needs to know, at twice this rate:
    /// - a pass its frequency as [`warped`], and its damping,
    /// - a comb its delay in samples, and how much of it comes back,
    /// - a formant filter three frequencies, and the damping of all.
    fn shape(self, setting: &Setting, rate: f64) -> [f32; 4] {
        let Setting {
            cutoff,
            follow,
            resonance,
        } = *setting;
        let shape = match self {
            Self::Off => [0.; 4],
            Self::Pass(..) => [
                warped(cutoff * follow, rate),
                1.9 - 1.86 * resonance,
                0.,
                0.,
            ],
            Self::Comb(sign) => {
                // Against its own sign it swings after half of a period. The filter in its way
                // back takes two thirds of a sample.
                let periods = if sign > 0. { 1. } else { 0.5 };
                let delay = periods * 2. * rate / (cutoff * follow) - 2. / 3.;
                let most = (LINE - 2) as f64;
                [
                    delay.clamp(1., most),
                    f64::from(sign) * 0.98 * resonance,
                    0.,
                    0.,
                ]
            }
            Self::Formant => {
                let way = vowel(cutoff) * (VOWELS.len() - 1) as f64;
                let first = (way as usize).min(VOWELS.len() - 2);
                let hz = |i: usize| {
                    let [a, b] = [first, first + 1].map(|vowel| VOWELS[vowel][i]);
                    a + (b - a) * (way - first as f64)
                };
                let [a, b, c] = [0, 1, 2].map(|i| warped(hz(i) * follow, rate));
                [a, b, c, 0.3 - 0.25 * resonance]
            }
        };
        shape.map(|x| x as f32)
    }
}

/// The first three formants of A, E, I, O and U, in Hertz.
const VOWELS: [[f64; 3]; 5] = [
    [730., 1090., 2440.],
    [530., 1840., 2480.],
    [270., 2290., 3010.],
    [570., 840., 2410.],
    [300., 870., 2240.],
];
const LOUDNESS: [f32; 3] = [3., 2.2, 1.6];

/// Where Cutoff stands in its travel, from 0 to 1. That chooses the vowel.
fn vowel(cutoff: f64) -> f64 {
    (log2(1. + 255. * (cutoff - 20.) / 20060.) / 8.).clamp(0., 1.)
}

/// A filter in steps of time bends the spectrum by a tangent. This takes it back.
pub(crate) fn warped(hz: f64, rate: f64) -> f64 {
    let angle = (hz / (2. * rate)).clamp(1e-5, 0.46) * 0.5;
    sine(angle) / sine(0.25 + angle)
}

/// Two in a row are damped differently, so that only one of them resonates.
#[inline(always)]
pub(crate) fn damping(stage: usize, stages: usize, damping: f32) -> f32 {
    if stage + 1 < stages {
        1.1 + 0.4 * damping
    } else {
        damping
    }
}

/// How the way back of a comb gets darker: this much of each sample, and the rest of the one
/// before.
const DARK: f32 = 0.6;

/// Where the knobs are.
#[derive(Clone, Copy)]
struct Setting {
    /// In Hertz.
    cutoff: f64,
    /// How much higher everything is because of the key.
    follow: f64,
    /// From 0 to 1.
    resonance: f64,
}

/// What a window knows about the filter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Response {
    /// The place in the menu Type.
    pub kind: usize,
    /// In Hertz. The others are in percent, as their knobs.
    pub cutoff: f64,
    pub resonance: f64,
    pub key_track: f64,
    pub mix: f64,
    /// How many semitones the note is above C3.
    pub up: f64,
}

impl Response {
    fn setting(&self) -> (Type, Setting) {
        let kind = *Type::ALL.get(self.kind).unwrap_or(&Type::Off);
        let setting = Setting {
            cutoff: self.cutoff,
            follow: follow(self.up, self.key_track),
            resonance: self.resonance * 0.01,
        };
        (kind, setting)
    }

    /// Where the key puts Cutoff. In a Formant it chooses the vowel, and that stays.
    pub fn heard_cutoff(&self) -> f64 {
        match self.setting() {
            (Type::Formant, _) => self.cutoff,
            (_, setting) => setting.cutoff * setting.follow,
        }
    }

    /// How loud a tone comes out, in decibels, in a song at 48 kHz.
    pub fn at(&self, hertz: f64) -> f64 {
        let (kind, setting) = self.setting();
        let [x, y] = passed(kind, &setting, hertz);
        // Mix goes from the sound in front of the filter to the one behind it.
        let mix = self.mix * 0.01;
        10. * size([1. + (x - 1.) * mix, y * mix]).max(1e-20).log10()
    }
}

/// The size of a complex number, squared.
fn size([x, y]: [f64; 2]) -> f64 {
    x * x + y * y
}

fn product([a, b]: [f64; 2], [x, y]: [f64; 2]) -> [f64; 2] {
    [a * x - b * y, a * y + b * x]
}

fn quotient(a: [f64; 2], [x, y]: [f64; 2]) -> [f64; 2] {
    product(a, [x, -y]).map(|part| part / size([x, y]))
}

/// What becomes of a tone in the filter, as a complex number: how strong it is, and how late.
fn passed(kind: Type, setting: &Setting, hertz: f64) -> [f64; 2] {
    const RATE: f64 = 48000.;
    let shape = kind.shape(setting, RATE).map(f64::from);
    let angle = std::f64::consts::PI * hertz / RATE;
    match kind {
        Type::Off => [1., 0.],
        Type::Pass(pass, stages) => {
            let w = (angle * 0.5).tan() / shape[0];
            let through = match pass {
                Pass::Low => [1., 0.],
                Pass::High => [-w * w, 0.],
                Pass::Band => [0., w],
                Pass::Notch => [1. - w * w, 0.],
            };
            (0..stages).fold([1., 0.], |tone, stage| {
                let damping = f64::from(damping(stage, stages, shape[1] as f32));
                quotient(product(tone, through), [1. - w * w, w * damping])
            })
        }
        Type::Comb(_) => {
            let [delay, back, ..] = shape;
            let (dark, between) = (f64::from(DARK), delay.fract());
            let turned = |samples: f64| [(angle * samples).cos(), -(angle * samples).sin()];
            let [near, far] = [delay.floor(), delay.floor() + 1.].map(turned);
            let [x, y] = [0, 1].map(|i| back * dark * (near[i] + (far[i] - near[i]) * between));
            // 1 - back × dark × echo / (1 - (1 - dark) × the sample before)
            let [a, b] = turned(1.).map(|x| -(1. - dark) * x);
            let below = [1. + a, b];
            let gain = 1. - dark * back.abs();
            quotient(below.map(|part| gain * part), [below[0] - x, below[1] - y])
        }
        Type::Formant => {
            let mut sum = [0.; 2];
            for (g, loudness) in shape.iter().zip(LOUDNESS) {
                let w = (angle * 0.5).tan() / g;
                let [x, y] = [1. - w * w, w * shape[3]];
                let part = quotient([0., f64::from(loudness) * y], [x, y]);
                sum = [sum[0] + part[0], sum[1] + part[1]];
            }
            sum
        }
    }
}

/// The longest echo of a comb in samples.
const LINE: usize = 8192;
/// Each voice has room for two combs, because a new one begins while the old one goes.
pub const ECHOES: usize = 2 * LINE;

/// How many samples a sound takes to get into an empty comb: 1 ms, as a note with the usual
/// Attack. An edge would come back one echo later, when no envelope covers it. In 5 ms no edge
/// is left at all, but a string that is plucked for 5 ms would be 15 dB softer.
const RISE: f32 = 96.;

/// How many steps a new type takes to come in: 5 ms.
const FADE: usize = 8;

/// A filter of one type, from its beginning.
#[derive(Clone, Copy)]
struct Core {
    kind: Type,
    shape: [Ramp; 4],
    state: [[f32; 2]; 6],
    /// Which half of the room for echoes a comb has, and how many samples it has written.
    half: usize,
    written: usize,
}

impl Core {
    fn new(kind: Type, shape: [f32; 4], half: usize) -> Self {
        Self {
            kind,
            shape: shape.map(Ramp::still),
            state: [[0.; 2]; 6],
            half,
            written: 0,
        }
    }

    fn next(&mut self, setting: &Setting, rate: f64) {
        for (ramp, to) in self.shape.iter_mut().zip(self.kind.shape(setting, rate)) {
            *ramp = ramp.to(to);
        }
        settle(self.state.iter_mut().flatten());
    }

    fn run(&mut self, done: usize, n: usize, lanes: &mut [Lane; 2], echoes: &mut [[f32; 2]]) {
        match self.kind {
            Type::Off => {}
            Type::Pass(pass, stages) => {
                for s in 0..n {
                    let [g, k] = [0, 1].map(|i| self.shape[i].at(done + s));
                    let mut x = [lanes[0][s], lanes[1][s]];
                    for (stage, state) in self.state.chunks_mut(2).take(stages).enumerate() {
                        let k = damping(stage, stages, k);
                        let [band, low] = resonate(state, x, g, k);
                        for c in 0..2 {
                            x[c] = match pass {
                                Pass::Low => low[c],
                                Pass::High => x[c] - k * band[c] - low[c],
                                Pass::Band => band[c],
                                Pass::Notch => x[c] - k * band[c],
                            };
                        }
                    }
                    [lanes[0][s], lanes[1][s]] = x;
                }
            }
            Type::Comb(_) => {
                let line = &mut echoes[self.half * LINE..][..LINE];
                if self.written == 0 {
                    line.fill([0.; 2]);
                }
                for s in 0..n {
                    let [delay, back] = [0, 1].map(|i| self.shape[i].at(done + s));
                    let whole = delay as usize;
                    let between = delay - whole as f32;
                    let before = |samples: usize| line[(self.written + LINE - samples) % LINE];
                    let [near, far] = [before(whole), before(whole + 1)];
                    let level = 1. - DARK * back.abs();
                    let way = (self.written as f32 / RISE).min(1.);
                    for (c, lane) in lanes.iter_mut().enumerate() {
                        let echo = near[c] + (far[c] - near[c]) * between;
                        self.state[0][c] += DARK * (echo - self.state[0][c]);
                        let echo = back * self.state[0][c];
                        let into = lane[s] * way + echo;
                        line[self.written % LINE][c] = if into.abs() < 1e-20 { 0. } else { into };
                        lane[s] = (lane[s] + echo) * level;
                    }
                    self.written += 1;
                }
            }
            Type::Formant => {
                for s in 0..n {
                    let k = self.shape[3].at(done + s);
                    let x = [lanes[0][s], lanes[1][s]];
                    let mut sum = [0.; 2];
                    for (i, state) in self.state.chunks_mut(2).enumerate() {
                        let [band, _] = resonate(state, x, self.shape[i].at(done + s), k);
                        for c in 0..2 {
                            sum[c] += band[c] * k * LOUDNESS[i];
                        }
                    }
                    [lanes[0][s], lanes[1][s]] = sum;
                }
            }
        }
    }
}

/// One sample of a state-variable filter: its band pass and its low pass. It stays calm while
/// its frequency moves, because it adds up as a trapezoid.
#[inline(always)]
pub(crate) fn resonate(state: &mut [[f32; 2]], x: [f32; 2], g: f32, k: f32) -> [[f32; 2]; 2] {
    let a = 1. / (1. + g * (g + k));
    let [mut band, mut low] = [[0.; 2]; 2];
    for c in 0..2 {
        let [u, v] = [state[0][c], state[1][c]];
        band[c] = (u + g * (x[c] - v)) * a;
        low[c] = v + g * band[c];
        state[0][c] = 2. * band[c] - u;
        state[1][c] = 2. * low[c] - v;
    }
    [band, low]
}

pub struct Filter {
    now: Core,
    /// It goes while `now` comes, for so many more steps.
    old: Core,
    fading: usize,
    mix: Ramp,
    drive: Drive,
}

impl Filter {
    /// `up` is how many semitones the note is above C3.
    pub fn new(values: &Values, up: f64, rate: f64) -> Self {
        let kind = kind(values);
        let now = Core::new(kind, kind.shape(&setting(values, up), rate), 0);
        Self {
            now,
            old: now,
            fading: 0,
            mix: Ramp::still(values.of(4206) as f32 * 0.01),
            drive: Drive::new(values.of(4204), rate),
        }
    }

    /// Before each further step.
    pub fn next(&mut self, values: &Values, up: f64, rate: f64) {
        self.fading = self.fading.saturating_sub(1);
        let (kind, setting) = (kind(values), setting(values, up));
        // Another one waits until this one is there.
        if self.fading == 0 && kind != self.now.kind {
            self.old = self.now;
            self.now = Core::new(kind, kind.shape(&setting, rate), 1 - self.old.half);
            self.fading = FADE;
        }
        self.now.next(&setting, rate);
        if self.fading > 0 {
            self.old.next(&setting, rate);
        }
        self.mix = self.mix.to(values.of(4206) as f32 * 0.01);
        self.drive.next(values.of(4204));
    }

    /// Whether it leaves the sound as it is.
    pub fn is_off(&self) -> bool {
        self.now.kind == Type::Off && self.fading == 0
    }

    /// The next `n` samples of a step, of which `done` are over.
    pub fn run(&mut self, done: usize, n: usize, lanes: &mut [Lane; 2], echoes: &mut [[f32; 2]]) {
        if self.is_off() {
            return;
        }
        let dry = *lanes;
        let mut driven = dry;
        self.drive.run(done, n, &mut driven);
        let into = |core: &Core| if core.kind == Type::Off { dry } else { driven };
        let mut wet = into(&self.now);
        self.now.run(done, n, &mut wet, echoes);
        if self.fading > 0 {
            let mut old = into(&self.old);
            self.old.run(done, n, &mut old, echoes);
            let before = (FADE - self.fading) * STEP + done;
            for (wet, old) in wet.iter_mut().zip(&old) {
                for s in 0..n {
                    let way = (before + s) as f32 * (1. / (FADE * STEP) as f32);
                    wet[s] = old[s] + (wet[s] - old[s]) * way;
                }
            }
        }
        for ((lane, wet), dry) in lanes.iter_mut().zip(&wet).zip(&dry) {
            for s in 0..n {
                lane[s] = dry[s] + (wet[s] - dry[s]) * self.mix.at(done + s);
            }
        }
    }
}

fn kind(values: &Values) -> Type {
    let kind = Type::ALL.get(values.of(4201) as usize);
    match kind {
        Some(kind) if values.of(4200) != 0. => *kind,
        _ => Type::Off,
    }
}

fn setting(values: &Values, up: f64) -> Setting {
    Setting {
        cutoff: values.of(4202),
        follow: follow(up, values.of(4205)),
        resonance: values.of(4203) * 0.01,
    }
}

/// How much higher everything is for a note so many semitones above C3. Key Track in percent.
fn follow(up: f64, key_track: f64) -> f64 {
    octaves(up / 12. * key_track * 0.01)
}

/// A soft clip, from none to 24 dB.
struct Drive {
    gain: Ramp,
    /// How soon it gets round, from 0 to 1.
    hardness: Ramp,
    level: Ramp,
    /// How much louder it makes a wave of usual strength.
    linear: Ramp,
    /// Of the low pass in front of it, see [`warped`].
    top: f32,
    state: [[f32; 2]; 4],
    /// For each side the last sample, and its root in the clip.
    before: [[f32; 2]; 2],
    /// The constant part that it makes, from so many samples.
    constant: [f32; 2],
    heard: f32,
}

impl Drive {
    fn new(decibels: f64, rate: f64) -> Self {
        let [gain, hardness, level, linear] = Self::shape(decibels).map(Ramp::still);
        Self {
            gain,
            hardness,
            level,
            linear,
            top: warped(18000., rate) as f32,
            state: [[0.; 2]; 4],
            before: [[0., 1.]; 2],
            constant: [0.; 2],
            heard: 0.,
        }
    }

    /// At 0 dB nothing bends, so a knob can leave it without a step.
    fn shape(decibels: f64) -> [f32; 4] {
        let gain = db(decibels);
        let hardness = 1. - 1. / (gain * gain);
        let level = 1. / (0.3 + 0.7 * gain).sqrt();
        let bent = 0.35 * gain * hardness;
        let linear = gain * level / (1. + bent * bent).sqrt();
        [gain, hardness, level, linear].map(|x| x as f32)
    }

    fn next(&mut self, decibels: f64) {
        let ramps = [
            &mut self.gain,
            &mut self.hardness,
            &mut self.level,
            &mut self.linear,
        ];
        for (ramp, to) in ramps.into_iter().zip(Self::shape(decibels)) {
            *ramp = ramp.to(to);
        }
        let states = self.state.iter_mut().flatten();
        settle(states.chain(&mut self.constant));
    }

    /// Clips x to x / √(1 + x²), averaged from one sample to the next, which keeps wrong tones
    /// away. That average is a division of sums, without a difference that could be nothing.
    ///
    /// Above 24 kHz the oscillators have wrong tones, which nobody hears before the clip mixes
    /// them with the others. So a low pass takes them first.
    ///
    /// A wave that is not the same upside down gets a constant part, which would thump at both
    /// ends of the note. So what is under 5 Hz goes. In the first moments that is the mean of
    /// what the clip has added since the note began.
    fn run(&mut self, done: usize, n: usize, lanes: &mut [Lane; 2]) {
        /// In a sample, when the song has 48 kHz.
        const PART: f32 = 5. * TAU / 96000.;
        if self.gain == Ramp::still(1.) && self.heard == 0. {
            return;
        }
        for s in 0..n {
            let ramps = [self.gain, self.hardness, self.level, self.linear];
            let [gain, hardness, level, linear] = ramps.map(|ramp| ramp.at(done + s));
            let way = (4. * hardness).min(1.);
            self.heard = (self.heard + 1.).min(1. / PART);
            let part = 1. / self.heard;
            let mut low = [lanes[0][s], lanes[1][s]];
            for (state, damping) in self.state.chunks_mut(2).zip([1.848, 0.765]) {
                [_, low] = resonate(state, low, self.top, damping);
            }
            for c in 0..2 {
                let [before, root] = self.before[c];
                let x = low[c] * gain;
                let next = (1. + (x * hardness) * (x * hardness)).sqrt();
                self.before[c] = [x, next];
                let clipped = (x + before) / (next + root) * level;
                let plain = lanes[c][s];
                let added = (clipped - plain * linear) * way;
                self.constant[c] += (added - self.constant[c]) * part;
                lanes[c][s] = plain + (clipped - plain) * way - self.constant[c];
            }
        }
    }
}

#[cfg(test)]
mod tests;
