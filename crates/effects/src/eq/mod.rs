//! Eight bands in f64, without latency.

mod band;
mod curve;
mod ear;
mod section;
mod shapes;

pub use curve::EqCurve;
pub use shapes::{EqChannels, EqType};

use crate::{Dsp, Frame, Ramp, Settings, db};
use band::{Band, Knobs, Room};
use ear::Quadrature;
use shapes::{Places, Shape};

pub(super) struct Eq {
    room: Room,
    bands: [Band; 8],
    /// The bands that play in front of the others, those that play among them, and those that
    /// listen. A bit for each.
    front: u8,
    among: u8,
    ears: u8,
    quadrature: Quadrature,
    /// Frames until the next step, and since the last one.
    left: usize,
    gone: usize,
    /// Where the song is while it plays, in frames.
    song: Option<i64>,
    volume: Ramp<1>,
}

/// The bands of a mask, from the first to the last.
fn each(mut mask: u8) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let i = mask.trailing_zeros() as usize;
        mask &= mask.wrapping_sub(1);
        (i < 8).then_some(i)
    })
}

impl Eq {
    pub fn new(rate: f64) -> Self {
        Self {
            room: Room {
                rate,
                glide: 0,
                step: 16 * (rate / 48000.).round().max(1.) as usize,
                places: Places::default(),
            },
            bands: Default::default(),
            front: 0,
            among: 0,
            ears: 0,
            quadrature: Quadrature::new(rate),
            left: 0,
            gone: 0,
            song: None,
            volume: Ramp::default(),
        }
    }

    fn sort(&mut self) {
        let mask = |is_in: &dyn Fn(&Band) -> bool| {
            let bits = self.bands.iter().enumerate();
            bits.fold(0, |mask, (i, band)| mask | u8::from(is_in(band)) << i)
        };
        let ears = mask(&Band::hears);
        (self.front, self.among) = (mask(&|b| b.plays(true)), mask(&|b| b.plays(false)));
        if self.ears == 0 && ears != 0 {
            self.quadrature.clear();
        }
        self.ears = ears;
    }

    fn step(&mut self) {
        let gone = std::mem::take(&mut self.gone);
        self.left = self.room.step;
        if gone != 0 && self.front | self.among | self.ears != 0 {
            for band in &mut self.bands {
                band.step(&self.room, gone, false);
            }
            if self.ears != 0 {
                self.quadrature.flush();
            }
            self.sort();
        }
    }

    /// The bands listen to `key` instead of the sound if it is there.
    #[inline(always)]
    fn play(&mut self, mut x: Frame, key: Option<Frame>) -> Frame {
        if self.left == 0 {
            self.step();
        }
        self.left -= 1;
        self.gone += 1;
        if let Some(song) = &mut self.song {
            *song += 1;
        }
        for i in each(self.front) {
            x = self.bands[i].play(x, true);
        }
        if self.ears != 0 {
            // Behind the cuts: what they remove moves no band. In front of the bands that
            // move, so that none moves another.
            let chains = self.quadrature.tick(key.unwrap_or(x));
            for i in each(self.ears) {
                self.bands[i].listen(&chains);
            }
        }
        for i in each(self.among) {
            x = self.bands[i].play(x, false);
        }
        let gain = self.volume.next()[0];
        [x[0] * gain, x[1] * gain]
    }
}

impl Dsp for Eq {
    fn at_rest(&self) -> bool {
        self.bands.iter().all(Band::is_silent) && self.quadrature.is_silent()
    }
    fn reset(&mut self) {
        self.bands = Default::default();
        self.quadrature.clear();
        (self.front, self.among, self.ears) = (0, 0, 0);
        (self.left, self.gone, self.song) = (0, 0, None);
    }
    fn configure(&mut self, v: &[f64], s: Settings) {
        for (i, (band, v)) in self.bands.iter_mut().zip(v.as_chunks().0).enumerate() {
            let knobs = Knobs::of(i, v);
            if s.glide == 0 {
                band.start(&self.room, knobs);
            } else {
                self.room.glide = s.glide;
                band.follow(&self.room, knobs);
            }
        }
        self.sort();
        self.volume.set([db(v[32])], s.glide);
    }
    fn tick(&mut self, x: Frame) -> Frame {
        self.play(x, None)
    }
}

impl Knobs {
    /// The four numbers of band `i`.
    fn of(i: usize, &[on, hz, number, q]: &[f64; 4]) -> Self {
        let kind = match i {
            0 => EqType::LowCut,
            1 => EqType::LowShelf,
            6 => EqType::HighShelf,
            7 => EqType::HighCut,
            _ => EqType::Bell,
        };
        let shape = Shape {
            kind,
            poles: if kind.is_cut() {
                2 << number as usize
            } else {
                0
            },
            channels: EqChannels::Stereo,
        };
        Self {
            shape: (on != 0.).then_some(shape),
            hz,
            q,
            gain: if kind.has_gain() { number } else { 0. },
            ..Self::default()
        }
    }
}

/// Single shapes for tests, in dB.
#[cfg(test)]
pub(crate) mod testing {
    use super::shapes::{EqChannels, EqType, Places, Shape, angle, filters, power};
    use std::f64::consts::PI;

    fn shape(kind: EqType, poles: usize) -> Shape {
        Shape {
            kind,
            poles,
            channels: EqChannels::Stereo,
        }
    }
    pub fn analogue(kind: EqType, poles: usize, own: f64, q: f64, gain: f64, hz: f64) -> f64 {
        10. * power(shape(kind, poles), own, q, gain, hz).log10()
    }
    pub fn digital(
        rate: f64,
        kind: EqType,
        poles: usize,
        own: f64,
        q: f64,
        gain: f64,
        hz: f64,
    ) -> f64 {
        let x = (PI * hz / rate).sin().powi(2);
        let places = Places::default();
        let filters = filters(&places, shape(kind, poles), angle(own, rate), q, gain);
        10. * filters.map(|it| it.power(x)).product::<f64>().log10()
    }
}
