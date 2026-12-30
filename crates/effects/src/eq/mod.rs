//! Eight bands in f64 without latency. Each can be any filter, on any channel, and a bell or a
//! shelf can follow the sound.

mod auto_gain;
mod band;
mod curve;
mod ear;
mod presets;
mod section;
mod shapes;
mod shown;
mod solo;

pub use curve::EqCurve;
pub use presets::PRESETS;
pub use shapes::{EqChannels, EqType};
pub(crate) use shown::Shown;

use crate::{Dsp, Frame, Ramp, Settings, db, glide_frames};
use auto_gain::AutoGain;
use band::{Band, Knobs, Room};
use ear::Quadrature;
use shapes::Places;
use solo::Solo;
use std::sync::Arc;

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
    output: f64,
    auto_gain: AutoGain,
    has_auto_gain: bool,
    /// What it has last given, in dB.
    given: f64,
    /// The bands that have changed since then, and the frames since then.
    unmeasured: u8,
    waited: usize,
    shown: Arc<Shown>,
    /// Frames in which somebody still wants to know what a band hears.
    asked: [usize; 8],
    solo: Solo,
}

/// So long the gain waits for further changes: it glides for longer anyway.
const GAIN_STEP: usize = 256;

/// The bands of a mask, from the first to the last.
fn each(mut mask: u8) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let i = mask.trailing_zeros() as usize;
        mask &= mask.wrapping_sub(1);
        (i < 8).then_some(i)
    })
}

impl Eq {
    pub fn new(rate: f64, shown: Arc<Shown>) -> Self {
        Self {
            room: Room {
                rate,
                glide: glide_frames(rate),
                warm_up: (rate * 0.010) as usize,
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
            output: 0.,
            auto_gain: AutoGain::default(),
            has_auto_gain: false,
            given: 0.,
            unmeasured: 0,
            waited: 0,
            shown,
            asked: [0; 8],
            solo: Solo::default(),
        }
    }

    fn sort(&mut self) {
        let mask = |is_in: &dyn Fn(&Band) -> bool| {
            let bits = self.bands.iter().enumerate();
            bits.fold(0, |mask, (i, band)| mask | u8::from(is_in(band)) << i)
        };
        let ears = mask(&Band::hears);
        let [front, among] = [true, false].map(|is_front| mask(&|band| band.plays(is_front)));
        // Nobody goes on with what the last ear has heard, and it would keep the device awake.
        if ears == 0 && self.ears != 0 {
            self.quadrature.clear();
        }
        (self.front, self.among, self.ears) = (front, among, ears);
    }

    /// What does not have to happen in each frame.
    #[inline(never)]
    fn step(&mut self) {
        let gone = std::mem::take(&mut self.gone);
        self.left = self.room.step;
        if gone == 0 {
            return;
        }
        if self.front | self.among | self.ears != 0 || self.asked != [0; 8] {
            for (i, band) in self.bands.iter_mut().enumerate() {
                let is_asked = self.asked[i] != 0;
                band.step(&self.room, gone, is_asked);
                if is_asked && band.hears() {
                    self.shown.hear(i, band.level);
                }
            }
            self.quadrature.flush();
            self.sort();
        }
        if self.solo.is_on() {
            let band = self.solo.band.and_then(|i| self.bands[i].place(&self.room));
            self.solo.follow(band, self.room.step);
        }
        self.waited += gone;
        // While new filters still run unheard, their gain would be a dip.
        if self.has_auto_gain
            && self.unmeasured != 0
            && self.waited >= GAIN_STEP
            && !self.bands.iter().any(|band| band.is_warming_up(&self.room))
        {
            self.measure();
            self.set_volume(self.room.glide);
        }
    }

    fn measure(&mut self) {
        for i in each(std::mem::take(&mut self.unmeasured)) {
            self.auto_gain.set(i, self.bands[i].newest());
        }
        self.given = self.auto_gain.gain();
        self.waited = 0;
    }
    fn set_volume(&mut self, frames: usize) {
        let given = if self.has_auto_gain { self.given } else { 0. };
        self.volume.set([db(self.output + given)], frames);
    }

    /// Puts the steps on the song.
    fn align(&mut self, song: Option<i64>, at_rest: bool) {
        let step = self.room.step as i64;
        if at_rest {
            // As if it had heard the silence since the last step. So one that has slept plays
            // to the last bit as a new one.
            self.gone = song.map_or(0, |now| now.rem_euclid(step) as usize);
            self.bands.iter_mut().for_each(Band::forget);
        }
        if let Some(now) = song {
            self.left = (-now).rem_euclid(step) as usize;
        }
        self.song = song;
    }

    /// The bands listen to `key` instead of the sound if it is there.
    #[inline(always)]
    fn play(&mut self, input: Frame, key: Option<Frame>) -> Frame {
        if self.left == 0 {
            self.step();
        }
        self.left -= 1;
        self.gone += 1;
        if let Some(song) = &mut self.song {
            *song += 1;
        }
        let mut x = input;
        for i in each(self.front) {
            x = self.bands[i].play(x, true);
        }
        if self.ears != 0 {
            // Behind the cuts: what they remove moves no band. In front of the bands that
            // move, so that none of them moves another.
            let chains = self.quadrature.tick(key.unwrap_or(x));
            for i in each(self.ears) {
                self.bands[i].listen(&chains);
            }
        }
        for i in each(self.among) {
            x = self.bands[i].play(x, false);
        }
        let gain = self.volume.next()[0];
        let y = [x[0] * gain, x[1] * gain];
        if self.solo.is_on() {
            self.solo.play(input, y, 1. / self.room.glide as f64)
        } else {
            y
        }
    }
}

impl Dsp for Eq {
    fn at_rest(&self) -> bool {
        self.bands.iter().all(Band::is_silent)
            && self.quadrature.is_silent()
            && self.solo.is_silent()
    }
    fn reset(&mut self) {
        self.bands = Default::default();
        self.quadrature.clear();
        self.solo.clear();
        self.shown.clear();
        (self.front, self.among, self.ears) = (0, 0, 0);
        (self.left, self.gone, self.song) = (0, 0, None);
    }

    /// The steps lie on the song. Otherwise a render from another place would steer the bands
    /// at other times than the live sound.
    fn begin(&mut self, song: Option<i64>) {
        let goes_on = match (self.song, song) {
            // While the tempo changes, the position can be one frame off.
            (Some(before), Some(now)) => before.abs_diff(now) <= 1,
            (before, now) => before == now,
        };
        if !goes_on {
            self.align(song, self.at_rest());
        }
    }

    fn wake(&mut self, song: Option<i64>) {
        self.align(song, true);
    }

    fn show(&mut self, frames: usize) {
        let second = self.room.rate as usize;
        let asked = self.shown.asked();
        for (i, band) in self.bands.iter().enumerate() {
            self.shown.show(i, band.level_now(), band.moved);
            let left = &mut self.asked[i];
            *left = left.saturating_sub(frames);
            if asked >> i & 1 != 0 {
                *left = second;
            }
        }
        self.solo.wait(frames);
        if let Some(band) = self.shown.solo() {
            self.solo.call(band, second);
        }
    }

    fn configure(&mut self, v: &[f64], s: Settings) {
        let (bands, all) = v.as_chunks::<11>();
        let &[output, has_auto_gain, amount] = all else {
            unreachable!("the table has three numbers for all bands");
        };
        for (i, (band, numbers)) in self.bands.iter_mut().zip(bands).enumerate() {
            let knobs = Knobs::of(numbers, amount * 0.01);
            if s.glide == 0 {
                band.start(&self.room, knobs);
            } else if *band.newest() != knobs {
                band.follow(&self.room, knobs);
            } else {
                continue;
            }
            self.unmeasured |= 1 << i;
        }
        self.sort();
        let is_new = has_auto_gain != 0. && (s.glide == 0 || !self.has_auto_gain);
        self.has_auto_gain = has_auto_gain != 0.;
        self.output = output;
        if is_new {
            self.measure();
        }
        self.set_volume(s.glide);
    }
    fn tick(&mut self, x: Frame) -> Frame {
        self.play(x, None)
    }
    fn keyed(&mut self, x: Frame, key: Frame) -> Frame {
        self.play(x, Some(key))
    }
    fn hears_key(&self) -> bool {
        self.ears != 0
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
        10. * power(shape(kind, poles), q, gain)(hz / own).log10()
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
