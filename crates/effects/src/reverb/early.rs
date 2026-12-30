//! The first sound: single reflections that say how large a space is and where a source stands,
//! and a share of the diffusion.

use super::spaces::Shape;
use super::{Part, Stereo};
use crate::cells::{CELL, Glide, Ring, STEPS};
use std::array::from_fn;

/// Of the two allpasses that soften each reflection, in samples at 48 kHz. They feed back, so
/// they are no shorter than a cell.
const SMEAR: [f64; 2] = [71., 127.];

pub(super) struct Early {
    smear: [[Ring; 2]; 2],
    smear_times: [usize; 2],
    pub smear_factor: Glide<1>,
    ring: [Ring; 2],
    /// Two first-order shelves, as a line of the tail has them: b0, b1 and a1 of each.
    pub shelves: Glide<6>,
    low: [f32; 2],
    high: [f32; 2],
}

impl Early {
    pub fn new(longest: f64, rate: f64) -> Self {
        let smear_times = SMEAR.map(|time| ((time * rate / 48000.).round() as usize).max(CELL));
        Self {
            smear: from_fn(|_| smear_times.map(|time| Ring::new(time as f64))),
            smear_times,
            smear_factor: Default::default(),
            ring: from_fn(|_| Ring::new(longest)),
            shelves: Default::default(),
            low: [0.; 2],
            high: [0.; 2],
        }
    }

    pub fn reset(&mut self) {
        (self.low, self.high) = ([0.; 2], [0.; 2]);
        self.smear_factor.finish();
        self.shelves.finish();
    }

    pub fn begin_cell(&mut self) {
        self.smear_factor.begin_cell();
        self.shelves.begin_cell();
        for x in self.low.iter_mut().chain(&mut self.high) {
            *x = if x.abs() < 1e-15 { 0. } else { *x };
        }
    }

    /// Also runs in a space without reflections, or a change of the space would click.
    #[inline(always)]
    pub fn listen(&mut self, sound: &Stereo, part: &Part) {
        let n = part.frames;
        let steps = &STEPS[part.at..part.at + n];
        for ((sound, rings), ring) in sound.iter().zip(&mut self.smear).zip(&mut self.ring) {
            let mut sound = *sound;
            for (ring, time) in rings.iter_mut().zip(self.smear_times) {
                let (mut old, mut new) = ([0.; CELL], [0.; CELL]);
                ring.get(part.clock, time, part.age, &mut old[..n]);
                for t in 0..n {
                    let factor = self.smear_factor.at(0, steps[t]);
                    let y = old[t] - factor * sound[t];
                    let x = sound[t] + factor * y;
                    new[t] = if x.abs() < 1e-15 { 0. } else { x };
                    sound[t] = y;
                }
                ring.put(part.clock, &new[..n]);
            }
            ring.put(part.clock, &sound[..n]);
        }
    }

    #[inline(always)]
    fn reflections(&self, shape: &Shape, part: &Part) -> Stereo {
        let mut output = [[0.; CELL]; 2];
        if shape.has_reflections {
            for ((output, taps), gains) in output.iter_mut().zip(&shape.taps).zip(&shape.gains) {
                for ((ring, taps), gains) in self.ring.iter().zip(taps).zip(gains) {
                    for (time, gain) in taps.iter().zip(gains) {
                        let output = &mut output[..part.frames];
                        ring.add(part.clock, *time, part.age, *gain, output);
                    }
                }
            }
        }
        output
    }

    /// `wash` is the sum of the diffusion.
    #[inline(always)]
    pub fn run(&mut self, wash: &Stereo, part: &Part) -> Stereo {
        let n = part.frames;
        let steps = &STEPS[part.at..part.at + n];
        let mut output = self.reflections(part.now, part);
        if part.is_fading {
            let other = self.reflections(part.next, part);
            for (a, b) in output.iter_mut().zip(&other) {
                part.fade(&mut a[..n], b);
            }
        }
        let share = part.now.wash;
        let step = (part.next.wash - share) * if part.is_fading { 1. } else { 0. };
        for c in 0..2 {
            let (output, wash) = (&mut output[c][..n], &wash[c][..n]);
            let (mut low, mut high) = (self.low[c], self.high[c]);
            for t in 0..n {
                let k: [f32; 6] = from_fn(|k| self.shelves.at(k, steps[t]));
                let x = output[t] + (share + step * part.faded(steps[t])) * wash[t];
                let y = k[0] * x + low;
                low = k[1] * x - k[2] * y;
                let z = k[3] * y + high;
                high = k[4] * y - k[5] * z;
                output[t] = z;
            }
            (self.low[c], self.high[c]) = (low, high);
        }
        output
    }
}
