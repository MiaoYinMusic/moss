//! The Gate: opens for what is loud, or in the mode Duck closes for it.

use super::lookahead::{self, Lookahead};
use super::side_filter::{Shape, SideFilter};
use super::{PERIOD_MS, speed};
use crate::{Dsp, Frame, Ramp, Seen, Settings, db, millis};

pub struct Gate {
    low_cut: SideFilter,
    filter: SideFilter,
    /// Level to open, level to close, what is left of the sound, Duck, Listen.
    params: Ramp<5>,
    attack: f64,
    release: f64,
    hold: usize,
    open: bool,
    /// How long it stays open without a level.
    left: usize,
    /// Two poles in a row begin without a corner, which would click.
    way: [f64; 2],
    lookahead: Lookahead,
    lowest: f64,
    gain: f64,
    loudest: f64,
}

impl Gate {
    pub fn new(rate: f64) -> Self {
        Self {
            low_cut: SideFilter::default(),
            filter: SideFilter::default(),
            params: Ramp::default(),
            attack: 1.,
            release: 1.,
            hold: 0,
            open: false,
            left: 0,
            way: [0.; 2],
            lookahead: Lookahead::new(rate),
            lowest: 1.,
            gain: 1.,
            loudest: 0.,
        }
    }
}

impl Dsp for Gate {
    fn configure(&mut self, v: &[f64], s: Settings) {
        let &[
            threshold,
            hysteresis,
            attack,
            hold,
            release,
            range,
            filter,
            frequency,
            listen,
            low_cut,
            duck,
            lookahead,
        ] = v
        else {
            unreachable!("the table of the Gate has twelve numbers");
        };
        let shape = |choice| [Shape::Off, Shape::LowCut, Shape::HighCut][choice as usize];
        let has_low_cut = low_cut > 0.;
        self.low_cut.set(shape(f64::from(has_low_cut)), low_cut, s);
        self.filter.set(shape(filter), frequency, s);
        self.attack = speed(attack * 0.5, s.rate);
        self.release = speed(release * 0.5, s.rate);
        // A shorter hold would close between two crests of a low note.
        let ahead = lookahead::frames(lookahead, s.rate);
        self.hold = millis(hold.max(PERIOD_MS), s.rate) + ahead;
        self.lookahead.set(ahead, s.glide);
        self.params.set(
            [
                db(threshold),
                db(threshold - hysteresis),
                db(-range),
                duck,
                listen,
            ],
            s.glide,
        );
    }

    fn tick(&mut self, x: Frame) -> Frame {
        self.keyed(x, x)
    }

    fn keyed(&mut self, x: Frame, key: Frame) -> Frame {
        let &[high, low, floor, duck, listen] = self.params.next();
        let key = self.filter.push(self.low_cut.push(key));
        let peak = key[0].abs().max(key[1].abs());
        self.loudest = self.loudest.max(peak);
        if peak >= if self.open { low } else { high } {
            self.open = true;
            self.left = self.hold;
        } else if self.left > 0 {
            self.left -= 1;
        } else {
            self.open = false;
        }
        let (target, step) = if self.open {
            (1., self.attack)
        } else {
            (0., self.release)
        };
        self.way[0] += step * (target - self.way[0]);
        self.way[1] += step * (self.way[0] - self.way[1]);
        if !self.open && self.way[0] < 1e-7 && self.way[1] < 1e-7 {
            self.way = [0.; 2];
        }
        let way = self.way[1] * (1. - floor);
        let mut gain = floor + way;
        if duck > 0. {
            gain += duck * (1. - way - gain);
        }
        self.gain = gain;
        self.lowest = self.lowest.min(gain);
        let [x, key] = self.lookahead.push(x, key);
        let mut out = x.map(|v| v * gain);
        if listen > 0. {
            for i in 0..2 {
                out[i] += listen * (key[i] - out[i]);
            }
        }
        out
    }

    fn reset(&mut self) {
        self.low_cut.clear();
        self.filter.clear();
        (self.open, self.left, self.way) = (false, 0, [0.; 2]);
        self.lookahead.clear();
        (self.lowest, self.gain, self.loudest) = (1., 1., 0.);
    }

    fn at_rest(&self) -> bool {
        !self.open && self.way == [0.; 2] && self.low_cut.is_silent() && self.filter.is_silent()
    }

    fn seen(&mut self) -> Seen {
        let lowest = std::mem::replace(&mut self.lowest, self.gain);
        Seen {
            level: std::mem::take(&mut self.loudest) as f32,
            reduction: (-20. * lowest.log10()).max(0.) as f32,
        }
    }
}
