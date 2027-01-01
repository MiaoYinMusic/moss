//! Sample Rate and Bits: a sample as a machine with little memory plays it. It takes values from
//! the file at a rate of its own and holds each until the next. So the grain moves with the key.

use super::{
    banks::{Bank, bank},
    parameters::Knobs,
    read::{Reader, Take},
};
use moss_sound_kit::octaves;

/// How the knobs stand in a step.
pub struct Wear {
    /// How many values it takes for each frame of the file, from 1/8 to 1.
    part: f64,
    /// For the values, which would fold back into what they can hold.
    bank: &'static Bank,
    /// How far two numbers lie apart, unless Bits is off.
    unit: Option<f32>,
}

impl Wear {
    pub fn new(knobs: &Knobs) -> Self {
        Self::at(knobs.now(2052), knobs.now(2053))
    }

    /// With Sample Rate in Hertz.
    pub fn at(rate: f64, bits: f64) -> Self {
        let part = rate / 48000.;
        Self {
            part,
            bank: bank(1. / part),
            unit: (bits < 16.).then(|| octaves(1. - bits) as f32),
        }
    }

    /// How many frames of the file a value lasts.
    pub fn length(&self) -> f64 {
        1. / self.part
    }

    /// How much of the held values is heard at this speed. The higher the note, the shorter
    /// they last. From one frame of the song on, a value could not be told from the next.
    pub fn share(&self, speed: f64) -> f32 {
        let longer = 4. * (self.length() / speed - 1.);
        // The last 8 kHz of the knob lead there from the plain sound.
        let far = 6. * (1. - self.part);
        (longer.clamp(0., 1.) * far.clamp(0., 1.)) as f32
    }

    #[inline(always)]
    pub fn round(&self, frame: [f32; 2]) -> [f32; 2] {
        match self.unit {
            Some(unit) => frame.map(|x| (x / unit).round() * unit),
            None => frame,
        }
    }

    /// The value that begins this far behind a note, which is negative when it began before.
    /// It is what the file has in the middle of its time.
    fn value(&self, reader: &Reader, take: &Take, far: f64) -> [f32; 2] {
        let mut there = *reader;
        there.go(take, far + 0.5 * self.length());
        self.round(there.sound(take, self.bank, false))
    }
}

/// The value that a voice holds.
#[derive(Clone, Copy)]
pub struct Held {
    /// How much of its time is over.
    way: f64,
    value: [f32; 2],
    /// The next one, if it begins between this frame and the next, and how much of a frame it
    /// is before that one.
    next: Option<([f32; 2], f32)>,
}

impl Held {
    pub fn new(reader: &Reader, take: &Take, wear: &Wear) -> Self {
        Self {
            way: 0.,
            value: wear.value(reader, take, 0.),
            next: None,
        }
    }

    /// The sound of a frame. The reader is already at the next one, `speed` behind. A step
    /// between two frames is rounded on both sides, or it would fold.
    #[inline(always)]
    pub fn frame(&mut self, reader: &Reader, take: &Take, wear: &Wear, speed: f64) -> [f32; 2] {
        let mut out = self.value;
        if let Some((value, early)) = self.next.take() {
            let late = 1. - early;
            out = [0, 1].map(|c| value[c] - (value[c] - self.value[c]) * late * late * 0.5);
            self.value = value;
        }
        let part = speed * wear.part;
        self.way += part;
        if self.way >= 1. {
            self.way -= self.way.floor();
            let early = self.way / part;
            let value = wear.value(reader, take, -early * speed);
            let early = early as f32;
            for c in 0..2 {
                out[c] += (value[c] - self.value[c]) * early * early * 0.5;
            }
            self.next = Some((value, early));
        }
        out
    }
}
