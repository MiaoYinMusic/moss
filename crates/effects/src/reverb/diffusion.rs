//! Makes one sound dense: three times, sixteen copies of it wait for different times and are
//! mixed. On a sheet of steel, highs run ahead of the lows before that.

use super::spaces::STAGE_SIGNS;
use super::{Block, LINES, Part, Stereo};
use crate::cells::{CELL, Glide, Ring, STEPS};
use std::array::from_fn;
use std::f64::consts::FRAC_PI_4;

const CHIRPS: usize = 16;

pub(super) struct Diffusion {
    rings: [[Ring; LINES]; 3],
    /// The cosine and the sine of the angle by which pairs are mixed.
    pub angle: Glide<2>,
    /// Of the allpasses behind each other: the last input and output of both channels.
    chirp: [[[f32; 2]; 2]; CHIRPS],
    has_chirped: bool,
    chirp_factor: f32,
}

impl Diffusion {
    /// The longest time of each stage, in samples.
    pub fn new(longest: [f64; 3], rate: f64) -> Self {
        let corner = 25.67 * rate / 48000.;
        Self {
            rings: longest.map(|longest| from_fn(|_| Ring::new(longest))),
            angle: Default::default(),
            chirp: Default::default(),
            has_chirped: false,
            chirp_factor: ((1. - corner) / (1. + corner)) as f32,
        }
    }

    pub fn reset(&mut self) {
        self.angle.finish();
        self.has_chirped = false;
    }

    pub fn begin_cell(&mut self, needs_chirp: bool) {
        self.angle.begin_cell();
        if !(needs_chirp && self.has_chirped) {
            self.chirp = Default::default();
            self.has_chirped = needs_chirp;
        }
        for x in self.chirp.iter_mut().flatten().flatten() {
            *x = if x.abs() < 1e-15 { 0. } else { *x };
        }
    }

    #[inline(always)]
    fn chirp(&mut self, sound: &mut Stereo, frames: usize) {
        let a = self.chirp_factor;
        let [left, right] = sound;
        let (left, right) = (&mut left[..frames], &mut right[..frames]);
        for [last_x, last_y] in &mut self.chirp {
            let ([mut xl, mut xr], [mut yl, mut yr]) = (*last_x, *last_y);
            for (l, r) in left.iter_mut().zip(&mut *right) {
                yl = a * (*l - yl) + xl;
                yr = a * (*r - yr) + xr;
                (xl, xr) = (*l, *r);
                (*l, *r) = (yl, yr);
            }
            (*last_x, *last_y) = ([xl, xr], [yl, yr]);
        }
    }

    #[inline(always)]
    pub fn run(&mut self, sound: &Stereo, part: &Part) -> Block {
        let n = part.frames;
        let mut sound = *sound;
        if self.has_chirped {
            let mut other = sound;
            self.chirp(&mut other, n);
            match (part.now.has_chirp, part.next.has_chirp) {
                (true, true) => sound = other,
                (false, _) => {
                    for (a, b) in sound.iter_mut().zip(&other) {
                        part.fade(&mut a[..n], b);
                    }
                }
                (true, false) => {
                    for (a, b) in other.iter_mut().zip(&sound) {
                        part.fade(&mut a[..n], b);
                    }
                    sound = other;
                }
            }
        }
        let mut lines: Block = from_fn(|i| {
            let mut line = [0.; CELL];
            for (y, x) in line[..n].iter_mut().zip(&sound[i & 1]) {
                *y = x * 0.353_553_39;
            }
            line
        });
        let steps = &STEPS[part.at..part.at + n];
        for (stage, rings) in self.rings.iter_mut().enumerate() {
            let times = (&part.now.stages[stage], &part.next.stages[stage]);
            for (i, (ring, line)) in rings.iter_mut().zip(&mut lines).enumerate() {
                let line = &mut line[..n];
                ring.put(part.clock, line);
                ring.get(part.clock, times.0[i], part.age, line);
                if part.is_fading && times.0[i] != times.1[i] {
                    let mut other = [0.; CELL];
                    ring.get(part.clock, times.1[i], part.age, &mut other[..n]);
                    part.fade(line, &other);
                }
                if STAGE_SIGNS[stage][i] < 0. {
                    line.iter_mut().for_each(|x| *x = -*x);
                }
            }
            let [cos, sin] = self.angle.now;
            match self.angle.is_moving {
                false => mix(&mut lines, n, |_| (cos, sin)),
                true => mix(&mut lines, n, |t| {
                    (self.angle.at(0, steps[t]), self.angle.at(1, steps[t]))
                }),
            }
        }
        lines
    }
}

/// The cosine and the sine of the angle by which Diffusion, from 0 to 1, mixes pairs.
pub(super) fn mixes(diffusion: f64) -> [f64; 2] {
    let open = 1. - diffusion;
    let (sin, cos) = (FRAC_PI_4 * (1. - open * open)).sin_cos();
    [cos, sin]
}

/// What [`mix`] brings from one line to another one.
pub(super) fn crosses([cos, sin]: [f64; 2], from: usize, to: usize) -> f64 {
    let of = |d: usize| match (from & d == 0, to & d == 0) {
        (true, true) => cos,
        (false, false) => -cos,
        _ => sin,
    };
    of(8) * of(4) * of(2) * of(1)
}

#[inline(always)]
fn mix(lines: &mut Block, frames: usize, angle: impl Fn(usize) -> (f32, f32)) {
    for d in [8, 4, 2, 1] {
        for i in (0..LINES).filter(|i| i & d == 0) {
            let (a, b) = lines.split_at_mut(i + d);
            for (t, (a, b)) in a[i][..frames]
                .iter_mut()
                .zip(&mut b[0][..frames])
                .enumerate()
            {
                let (cos, sin) = angle(t);
                (*a, *b) = (cos * *a + sin * *b, sin * *a - cos * *b);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    #[test]
    fn highs_run_ahead_by_the_same_time_at_every_rate() {
        // How long a frequency takes: how fast its phase turns when the frequency goes up.
        let delay = |rate: f64, hz: f64| {
            let mut diffusion = Diffusion::new([64.; 3], rate);
            let mut phase = [(0., 0.); 2];
            for start in (0..rate as usize / 4).step_by(CELL) {
                let mut sound = [[0.; CELL]; 2];
                sound[0][0] = if start == 0 { 1. } else { 0. };
                diffusion.chirp(&mut sound, CELL);
                for (i, x) in sound[0].iter().enumerate() {
                    for (k, (re, im)) in phase.iter_mut().enumerate() {
                        let turn = TAU * (hz + k as f64) * (start + i) as f64 / rate;
                        *re += f64::from(*x) * turn.cos();
                        *im += f64::from(*x) * turn.sin();
                    }
                }
            }
            let [a, b] = phase.map(|(re, im)| im.atan2(re) / TAU);
            1000. * (b - a).rem_euclid(1.)
        };
        for hz in [250., 1000., 4000.] {
            let usual = delay(48000., hz);
            for rate in [44100., 96000., 192_000.] {
                let other = delay(rate, hz);
                assert!(
                    (other - usual).abs() < 0.05 * usual,
                    "{hz} {rate}: {other} {usual}"
                );
            }
        }
        assert!(delay(48000., 250.) > 3. * delay(48000., 4000.));
    }
}
