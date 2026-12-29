//! The moment in which something meets the drum: a push, and noise that is gone at once.

use super::{
    chance::Chance,
    filter::{Filters, Pass, Shape},
    step::{Lane, Slope, sine, white},
};

#[derive(Debug)]
pub struct Strike {
    /// Half a cycle of a sine: how long, in milliseconds, and how high.
    pub push: [f64; 2],
    /// Noise: the middle in Hertz, the seconds to -60 dB, and the gain.
    pub noise: [f64; 3],
}

pub struct Contact {
    strike: &'static Strike,
    /// Of a cycle in each frame.
    speed: f32,
    place: f32,
    state: u32,
    filter: Filters<1>,
    shape: Shape<1>,
    level: f32,
    slope: f32,
    loud: f32,
}

impl Contact {
    pub fn new(strike: &'static Strike, chance: &Chance, rate: f64) -> Self {
        let [_, seconds, gain] = strike.noise;
        Self {
            strike,
            speed: (0.5 / (strike.push[0].max(0.02) * 0.001 * rate)) as f32,
            place: 0.,
            state: chance.stream(5),
            filter: Filters::default(),
            shape: Shape::default(),
            level: if gain > 0. { 1. } else { 0. },
            slope: Slope::new(seconds.max(1e-3), rate).per_frame,
            loud: (gain * (rate / 48000.).sqrt()) as f32,
        }
    }

    /// `up` is how many octaves the noise is higher.
    pub fn aim(&mut self, up: f64, rate: f64) {
        let hertz = self.strike.noise[0].max(20.) * moss_sound_kit::octaves(up);
        self.shape.set(0, Pass::Band, hertz, 0.9, rate);
    }

    pub fn render(&mut self, gain: f32, out: &mut Lane) {
        if self.place < 0.5 {
            let push = self.strike.push[1] as f32 * gain;
            for out in out.iter_mut() {
                if self.place < 0.5 {
                    *out += push * sine(self.place);
                    self.place += self.speed;
                }
            }
        }
        if self.level > 0. {
            let gain = gain * self.loud;
            for out in out {
                let [x] = self.filter.next(&self.shape, [white(&mut self.state)]);
                *out += x * self.level * gain;
                self.level *= self.slope;
            }
            self.filter.settle();
        }
    }

    pub fn most(&self) -> f32 {
        let push = if self.place < 0.5 { 1. } else { 0. };
        push + self.level * self.loud
    }
}
