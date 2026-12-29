//! What a voice does with its sound at twice the rate of the song, so that nothing folds back
//! that one could hear: the filter.

use super::{
    parameters::Knobs,
    voice::{Frames, Twice},
};
use crate::{
    clock::FRAMES,
    wave::{
        filter::{resonate, warped},
        half::Half,
        step::{Ramp, STEP, settle},
    },
};
use moss_sound_kit::octaves;

/// The places in the menu Filter.
#[derive(Clone, Copy, PartialEq)]
enum Pass {
    Low,
    Band,
    High,
    Off,
}

impl Pass {
    fn of(knobs: &Knobs) -> Self {
        match knobs.goal(2000) as usize {
            0 => Self::Low,
            1 => Self::Band,
            2 => Self::High,
            _ => Self::Off,
        }
    }
}

/// A filter of one kind, from its beginning.
#[derive(Clone, Copy)]
struct Filter {
    pass: Pass,
    /// As [`warped`].
    frequency: Ramp,
    damping: Ramp,
    state: [[f32; 2]; 2],
}

impl Filter {
    fn new(pass: Pass, [frequency, damping]: [f32; 2]) -> Self {
        Self {
            pass,
            frequency: Ramp::still(frequency),
            damping: Ramp::still(damping),
            state: [[0.; 2]; 2],
        }
    }

    fn next(&mut self, [frequency, damping]: [f32; 2]) {
        self.frequency = self.frequency.to(frequency);
        self.damping = self.damping.to(damping);
        settle(self.state.iter_mut().flatten());
    }

    fn run(&mut self, done: usize, n: usize, lanes: &mut Twice) {
        if self.pass == Pass::Off {
            return;
        }
        for s in 0..n {
            let x = [lanes[0][s], lanes[1][s]];
            let [g, k] = [self.frequency, self.damping].map(|ramp| ramp.at(done + s));
            let [band, low] = resonate(&mut self.state, x, g, k);
            for c in 0..2 {
                lanes[c][s] = match self.pass {
                    Pass::Low => low[c],
                    Pass::Band => band[c],
                    Pass::High => x[c] - k * band[c] - low[c],
                    Pass::Off => x[c],
                };
            }
        }
    }
}

#[derive(Clone)]
pub struct Tone {
    up: [Half; 2],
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
        Pass::of(knobs) != Pass::Off
    }

    /// `up` is how many semitones the filter is above its knob.
    pub fn new(knobs: &Knobs, up: f64, rate: f64) -> Self {
        let now = Filter::new(Pass::of(knobs), shape(knobs, up, rate));
        Self {
            up: Default::default(),
            now,
            old: now,
            fading: 0,
            fade: (0.005 * rate / FRAMES as f64).ceil() as usize,
        }
    }

    /// Before each further step.
    pub fn next(&mut self, knobs: &Knobs, up: f64, rate: f64) {
        self.fading = self.fading.saturating_sub(1);
        let (pass, shape) = (Pass::of(knobs), shape(knobs, up, rate));
        // Another one waits until this one is there.
        if self.fading == 0 && pass != self.now.pass {
            self.old = self.now;
            self.now = Filter::new(pass, shape);
            self.fading = self.fade;
        }
        self.now.next(shape);
        if self.fading > 0 {
            self.old.next(shape);
        }
        self.up.iter_mut().for_each(Half::settle);
    }

    /// The next `n` frames of a step, of which `done` are over.
    pub fn run(&mut self, done: usize, n: usize, lanes: &Frames) -> Twice {
        let mut twice = [[0.; STEP]; 2];
        for ((half, lane), twice) in self.up.iter_mut().zip(lanes).zip(&mut twice) {
            for (x, pair) in lane[..n].iter().zip(twice.chunks_exact_mut(2)) {
                pair.copy_from_slice(&half.up(*x));
            }
        }
        let (done, n) = (2 * done, 2 * n);
        let mut old = twice;
        self.now.run(done, n, &mut twice);
        if self.fading > 0 {
            self.old.run(done, n, &mut old);
            let before = (self.fade - self.fading) * STEP + done;
            let part = 1. / (self.fade * STEP) as f32;
            for (now, old) in twice.iter_mut().zip(&old) {
                for s in 0..n {
                    now[s] = old[s] + (now[s] - old[s]) * ((before + s) as f32 * part);
                }
            }
        }
        twice
    }
}

/// The frequency and the damping of the filter.
fn shape(knobs: &Knobs, up: f64, rate: f64) -> [f32; 2] {
    let hertz = octaves(knobs.now(2001) + up / 12.);
    [warped(hertz, rate), 1.65 - 0.0155 * knobs.now(2002)].map(|x| x as f32)
}
