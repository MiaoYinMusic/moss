//! The Gain: the level of a strip, and what repairs a stereo recording.

use crate::{Dsp, Frame, LOWEST_CUTOFF, Preset, Ramp, Settings, db, flush, pole};

/// What a strip or a recording needs now and then. They leave the loudness as it is, except where
/// the purpose says something else.
pub const PRESETS: &[Preset] = {
    const GAIN: u16 = 0;
    const MONO: u16 = 3;
    const INVERT_LEFT: u16 = 4;
    const INVERT_RIGHT: u16 = 5;
    const SWAP: u16 = 6;
    const CHANNEL: u16 = 7;
    const MID: u16 = 8;
    const SIDE: u16 = 9;
    const BASS_MONO: u16 = 10;
    const DC_FILTER: u16 = 11;
    &[
        Preset {
            name: "Headroom",
            good_for: "Room for the effects behind it",
            category: None,
            knobs: &[(GAIN, -6.)],
        },
        Preset {
            name: "Bass Mono",
            good_for: "Low notes of a stereo sound into the middle",
            category: None,
            knobs: &[(BASS_MONO, 120.)],
        },
        Preset {
            name: "Sub Mono",
            good_for: "The lowest octaves of a whole mix",
            category: None,
            knobs: &[(BASS_MONO, 80.)],
        },
        Preset {
            name: "Wider",
            good_for: "Guitars, keys and pads with more room",
            category: None,
            knobs: &[(SIDE, 3.)],
        },
        Preset {
            name: "Narrower",
            good_for: "Makes room beside it for others",
            category: None,
            knobs: &[(SIDE, -6.)],
        },
        Preset {
            name: "Voice Down",
            good_for: "Quieter middle, where the voice is",
            category: None,
            knobs: &[(GAIN, 3.), (MID, -6.)],
        },
        Preset {
            name: "Middle Only",
            good_for: "What is left of it in mono",
            category: None,
            knobs: &[(MONO, 1.)],
        },
        Preset {
            name: "Sides Only",
            good_for: "What mono would lose",
            category: None,
            knobs: &[(MID, -96.)],
        },
        Preset {
            name: "Left to Both",
            good_for: "Recording with sound only on the left",
            category: None,
            knobs: &[(CHANNEL, 1.)],
        },
        Preset {
            name: "Right to Both",
            good_for: "Recording with sound only on the right",
            category: None,
            knobs: &[(CHANNEL, 2.)],
        },
        Preset {
            name: "Swap Sides",
            good_for: "Left and right in the wrong place",
            category: None,
            knobs: &[(SWAP, 1.)],
        },
        Preset {
            name: "Flip Polarity",
            good_for: "Microphone that cancels out another one",
            category: None,
            knobs: &[(INVERT_LEFT, 1.), (INVERT_RIGHT, 1.)],
        },
        Preset {
            name: "Clean Up",
            good_for: "Recording that does not rest at zero",
            category: None,
            knobs: &[(DC_FILTER, 1.)],
        },
    ]
};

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
            pole(bass_mono.max(LOWEST_CUTOFF), s.rate)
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
