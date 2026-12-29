//! The Gain: the level of a strip, and what repairs a stereo recording.

use crate::{Dsp, Frame, Ramp, Settings, db, flush, pole};

#[derive(Default)]
pub struct Gain {
    /// All but the two filters, from both sides to both sides.
    matrix: Ramp<4>,
    /// How much of Bass Mono and of DC Filter.
    weights: Ramp<2>,
    /// The sides as both inputs give them, where they go, and the frequency of Bass Mono.
    sides: Ramp<5>,
    bass: f64,
    offset: Frame,
    /// Below 5 Hz.
    slow: f64,
}

/// The gain of a level, with silence at the lower end.
fn level(db_value: f64) -> f64 {
    if db_value <= -96. { 0. } else { db(db_value) }
}

impl Gain {
    fn has_filters(&self) -> bool {
        self.weights.left > 0 || self.weights.value != [0.; 2]
    }

    /// Bass Mono is a low cut of the sides alone, of the first order: nothing turns the phase
    /// of the middle, and the sum of both sides stays what it was.
    fn filter(&mut self, x: Frame) -> Frame {
        let &[mono, steady] = self.weights.next();
        let &[from_left, from_right, to_left, to_right, step] = self.sides.next();
        let mut x = x;
        for i in 0..2 {
            self.offset[i] = flush(self.offset[i] + self.slow * (x[i] - self.offset[i]));
            x[i] -= steady * self.offset[i];
        }
        let sides = from_left * x[0] + from_right * x[1];
        self.bass = flush(self.bass + step * (sides - self.bass));
        let bass = mono * self.bass;
        if !self.has_filters() {
            self.reset();
        }
        let [l, r] = self.mix(x);
        [l - to_left * bass, r + to_right * bass]
    }

    #[inline]
    fn mix(&mut self, [l, r]: Frame) -> Frame {
        let &[a, b, c, d] = self.matrix.next();
        [a * l + b * r, c * l + d * r]
    }
}

impl Dsp for Gain {
    fn reset(&mut self) {
        (self.bass, self.offset) = (0., [0.; 2]);
    }

    fn at_rest(&self) -> bool {
        self.bass == 0. && self.offset == [0.; 2]
    }

    fn configure(&mut self, v: &[f64], s: Settings) {
        let &[
            gain,
            balance,
            width,
            mono,
            invert_left,
            invert_right,
            swap,
            channel,
            mid,
            side,
            bass_mono,
            dc_filter,
        ] = v
        else {
            unreachable!("the table of the Gain has twelve numbers");
        };
        let gain = level(gain);
        let balance = balance * 0.01;
        let mid = level(mid);
        let width = level(side) * width * 0.01 * (1. - mono) * (1. - 2. * swap);
        let l = gain * (1. - balance.max(0.)) * (1. - 2. * invert_left) * 0.5;
        let r = gain * (1. + balance.min(0.)) * (1. - 2. * invert_right) * 0.5;
        // From the channels that count to both sides.
        let whole = [
            l * (mid + width),
            l * (mid - width),
            r * (mid - width),
            r * (mid + width),
        ];
        let (matrix, difference) = match channel as u8 {
            0 => (whole, [0.5 * width, -0.5 * width]),
            1 => ([whole[0] + whole[1], 0., whole[2] + whole[3], 0.], [0.; 2]),
            _ => ([0., whole[0] + whole[1], 0., whole[2] + whole[3]], [0.; 2]),
        };
        self.matrix.set(matrix, s.glide);

        self.slow = pole(5., s.rate);
        let is_on = bass_mono > 0.;
        // Without a sound to change, the numbers of the filter need no glide.
        let glide = if self.has_filters() { s.glide } else { 0 };
        let step = if is_on {
            pole(bass_mono, s.rate)
        } else {
            self.sides.target[4]
        };
        self.sides
            .set([difference[0], difference[1], 2. * l, 2. * r, step], glide);
        self.weights
            .set([f64::from(u8::from(is_on)), dc_filter], s.glide);
    }

    fn tick(&mut self, x: Frame) -> Frame {
        if self.has_filters() {
            self.filter(x)
        } else {
            self.mix(x)
        }
    }
}
