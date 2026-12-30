//! What a voice does with its sound at twice the rate of the song, so that nothing folds back
//! that one could hear: a drive, and the filter behind it.

use super::{
    parameters::Knobs,
    voice::{Frames, Twice},
};
use crate::{
    clock::FRAMES,
    wave::{
        filter::{damping, resonate, warped},
        half::Half,
        step::{Ramp, STEP, settle},
    },
};
use moss_sound_kit::{log2, octaves};
use std::f64::consts::TAU;

/// The places in the menu Filter.
#[derive(Clone, Copy, PartialEq)]
enum Pass {
    Low,
    Band,
    High,
    Off,
}

impl Pass {
    fn new(place: usize) -> Self {
        match place {
            0 => Self::Low,
            1 => Self::Band,
            2 => Self::High,
            _ => Self::Off,
        }
    }
}

/// What it is, and how many of it stand in a row: 12 dB in an octave each.
type Kind = (Pass, usize);

fn kind(knobs: &Knobs) -> Kind {
    let pass = Pass::new(knobs.goal(2000) as usize);
    (pass, 1 + usize::from(knobs.goal(2050) != 0.))
}

/// A filter of one kind, from its beginning.
#[derive(Clone, Copy)]
struct Filter {
    kind: Kind,
    /// As [`warped`].
    frequency: Ramp,
    damping: Ramp,
    state: [[[f32; 2]; 2]; 2],
}

impl Filter {
    fn new(kind: Kind, [frequency, damping]: [f32; 2]) -> Self {
        Self {
            kind,
            frequency: Ramp::still(frequency),
            damping: Ramp::still(damping),
            state: Default::default(),
        }
    }

    fn next(&mut self, [frequency, damping]: [f32; 2]) {
        self.frequency = self.frequency.to(frequency);
        self.damping = self.damping.to(damping);
        settle(self.state.iter_mut().flatten().flatten());
    }

    fn run(&mut self, done: usize, n: usize, lanes: &mut Twice) {
        let (pass, stages) = self.kind;
        if pass == Pass::Off {
            return;
        }
        for s in 0..n {
            let mut x = [lanes[0][s], lanes[1][s]];
            let [g, k] = [self.frequency, self.damping].map(|ramp| ramp.at(done + s));
            for (stage, state) in self.state[..stages].iter_mut().enumerate() {
                let k = damping(stage, stages, k);
                let [band, low] = resonate(state, x, g, k);
                for c in 0..2 {
                    x[c] = match pass {
                        Pass::Low => low[c],
                        Pass::Band => band[c],
                        Pass::High => x[c] - k * band[c] - low[c],
                        Pass::Off => x[c],
                    };
                }
            }
            [lanes[0][s], lanes[1][s]] = x;
        }
    }
}

/// How loud the filter plays a tone in a song at 48 kHz, in decibels. `pass` is the place in
/// the menu Filter, `slope` that in the menu Slope, and Resonance is in percent.
pub fn filter_response(pass: usize, slope: usize, cutoff: f64, resonance: f64, hz: f64) -> f64 {
    let pass = Pass::new(pass);
    if pass == Pass::Off {
        return 0.;
    }
    let rate = moss_project_model::SAMPLE_RATE;
    // The frequency of the tone against that of the filter.
    let way = warped(hz, rate) / warped(cutoff, rate);
    let stages = 1 + slope.min(1);
    let last = damped(resonance) as f32;
    let power = (0..stages).map(|stage| {
        let k = f64::from(damping(stage, stages, last));
        let up: f64 = match pass {
            Pass::Low | Pass::Off => 1.,
            Pass::Band => way,
            Pass::High => way * way,
        };
        up * up / ((1. - way * way).powi(2) + (k * way).powi(2))
    });
    10. * power.product::<f64>().max(1e-30).log10()
}

/// From a gentle corner to one that rings, without the point at which it rings for ever.
fn damped(resonance: f64) -> f64 {
    1.65 - 0.0155 * resonance
}

/// The low pass of [`Drive`] is at most so many samples late, in a song at 384 kHz.
const LATEST: usize = 20;

/// A soft clip: x / √(1 + k²x²) with one number k, which is 0 at 0 dB, so a knob can leave it
/// without a step. It is averaged between two samples, which takes away most of what would
/// fold. A full tone at 24 dB still folds: 48 dB under it at 3 kHz, 41 at 6 and 37 at 9.
///
/// What it changes is added to the sound, so the treble that the clip does not get stays. The
/// clip is late by its low pass, and so is the sound beside it, or they would cancel each other
/// up there.
#[derive(Clone)]
struct Drive {
    hardness: Ramp,
    /// So that a sound of usual strength stays as loud.
    level: Ramp,
    /// How much of the clip is heard. All of it from 1.3 dB on.
    way: Ramp,
    /// Of the low pass in front of the clip. What nobody hears up there would mix with the rest.
    top: f32,
    state: [[[f32; 2]; 2]; 2],
    /// The last samples, as many as the low pass is late, and where the oldest of them is.
    late: [[f32; 2]; LATEST],
    count: usize,
    at: usize,
    /// For each side the last sample, and its root in the clip.
    before: [[f32; 2]; 2],
    /// The constant part that it adds to a wave that is not the same upside down. That would
    /// thump at both ends of a note, so what is under 5 Hz goes.
    constant: [f32; 2],
    part: f32,
}

/// The damping of the two halves of the low pass in front of the clip, which together are flat.
const LOW: [f64; 2] = [1.848, 0.765];

impl Drive {
    /// `gain` is the knob as a gain.
    fn new(gain: f64, rate: f64) -> Self {
        let [hardness, level, way] = Self::shape(gain).map(Ramp::still);
        let top = warped(18000., rate);
        // Its two halves at low frequencies, half a sample for the average in the clip, and
        // another half because high ones are later.
        let count = LOW.iter().sum::<f64>() / (2. * top) + 1.;
        Self {
            hardness,
            level,
            way,
            top: top as f32,
            state: Default::default(),
            late: Default::default(),
            count: (count.round() as usize).clamp(1, LATEST),
            at: 0,
            before: [[0., 1.]; 2],
            constant: [0.; 2],
            part: (5. * TAU / (2. * rate)) as f32,
        }
    }

    /// The level lies between what a quiet sound would need, which the clip does not touch, and
    /// a sample close to full scale: at 12 dB noise at -18 LUFS is 2.6 LU louder, and a drum loop
    /// 2.2 quieter.
    fn shape(gain: f64) -> [f32; 3] {
        let gain = gain.max(1.);
        let hardness = gain - 1. / gain;
        let level = octaves(log2(1. + 0.2 * hardness * hardness) / 3.);
        let way = (4. * (1. - 1. / (gain * gain))).min(1.);
        [hardness, level, way].map(|x| x as f32)
    }

    fn next(&mut self, gain: f64) {
        let ramps = [&mut self.hardness, &mut self.level, &mut self.way];
        for (ramp, to) in ramps.into_iter().zip(Self::shape(gain)) {
            *ramp = ramp.to(to);
        }
        settle(self.state.iter_mut().flatten().flatten());
        settle(self.late.iter_mut().flatten());
        settle(&mut self.constant);
    }

    fn run(&mut self, done: usize, n: usize, lanes: &mut Twice) {
        let is_off = self.way == Ramp::still(0.) && self.constant == [0.; 2];
        for s in 0..n {
            let mut low = [lanes[0][s], lanes[1][s]];
            let late = std::mem::replace(&mut self.late[self.at], low);
            self.at = if self.at + 1 < self.count {
                self.at + 1
            } else {
                0
            };
            if is_off {
                [lanes[0][s], lanes[1][s]] = late;
                continue;
            }
            let ramps = [self.hardness, self.level, self.way];
            let [hardness, level, way] = ramps.map(|ramp| ramp.at(done + s));
            for (state, damping) in self.state.iter_mut().zip(LOW) {
                [_, low] = resonate(state, low, self.top, damping as f32);
            }
            for c in 0..2 {
                let [before, root] = self.before[c];
                let bent = low[c] * hardness;
                let next = (1. + bent * bent).sqrt();
                self.before[c] = [low[c], next];
                let clipped = (low[c] + before) / (next + root) * level;
                let added = (clipped - 0.5 * (low[c] + before)) * way;
                self.constant[c] += (added - self.constant[c]) * self.part;
                lanes[c][s] = late[c] + added - self.constant[c];
            }
        }
    }
}

#[derive(Clone)]
pub struct Tone {
    up: [Half; 2],
    drive: Drive,
    now: Filter,
    /// It goes while `now` comes, for so many more steps.
    old: Filter,
    fading: usize,
    /// How many steps take 5 ms.
    fade: usize,
}

impl Tone {
    /// Whether a voice needs it. Without it, a sample stays as it is to the last bit.
    pub fn is_wanted(knobs: &Knobs) -> bool {
        kind(knobs).0 != Pass::Off || knobs.goal(2051) > 1.
    }

    /// `up` is how many semitones the filter is above its knob.
    pub fn new(knobs: &Knobs, up: f64, rate: f64) -> Self {
        let now = Filter::new(kind(knobs), shape(knobs, up, rate));
        Self {
            up: Default::default(),
            drive: Drive::new(knobs.now(2051), rate),
            now,
            old: now,
            fading: 0,
            fade: (0.005 * rate / FRAMES as f64).ceil() as usize,
        }
    }

    /// Before each further step.
    pub fn next(&mut self, knobs: &Knobs, up: f64, rate: f64) {
        self.fading = self.fading.saturating_sub(1);
        let (kind, shape) = (kind(knobs), shape(knobs, up, rate));
        // Another one waits until this one is there.
        if self.fading == 0 && kind != self.now.kind {
            self.old = self.now;
            self.now = Filter::new(kind, shape);
            self.fading = self.fade;
        }
        self.now.next(shape);
        if self.fading > 0 {
            self.old.next(shape);
        }
        self.drive.next(knobs.now(2051));
        self.up.iter_mut().for_each(Half::settle);
    }

    /// The next `n` frames of a step, of which `done` are over.
    pub fn run(&mut self, done: usize, n: usize, lanes: &Frames) -> Twice {
        let mut twice = [[0.; STEP]; 2];
        for ((half, lane), twice) in self.up.iter_mut().zip(lanes).zip(&mut twice) {
            for (x, pair) in lane[..n].iter().zip(twice.as_chunks_mut::<2>().0) {
                *pair = half.up(*x);
            }
        }
        let (done, n) = (2 * done, 2 * n);
        self.drive.run(done, n, &mut twice);
        let mut old = twice;
        self.now.run(done, n, &mut twice);
        if self.fading > 0 {
            self.old.run(done, n, &mut old);
            let before = (self.fade - self.fading) * STEP + done;
            let part = 1. / (self.fade * STEP) as f32;
            for (now, old) in twice.iter_mut().zip(&old) {
                for s in 0..n {
                    // Slowly at both ends, because the new one begins with silence.
                    let way = (before + s) as f32 * part;
                    let way = way * way * (3. - 2. * way);
                    now[s] = old[s] + (now[s] - old[s]) * way;
                }
            }
        }
        twice
    }
}

/// The frequency and the damping of the filter.
fn shape(knobs: &Knobs, up: f64, rate: f64) -> [f32; 2] {
    let hertz = octaves(knobs.now(2001) + up / 12.);
    [warped(hertz, rate), damped(knobs.now(2002))].map(|x| x as f32)
}
