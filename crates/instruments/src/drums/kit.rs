//! What turns 16 pads into one kit: a room, a coarser sound, a compressor and a drive.

use super::{
    curve::{self, Drive, Push},
    filter::{Filters, Pass, Shape},
    parameters::{All, Knobs},
    room::Room,
    step::{FRAMES, Lane, Line, Slope, knob_gain},
    voice::Glides,
};
use crate::wave::settle;
use moss_sound_kit::{log2, octaves};

const MOVING: [All; 6] = [
    All::RoomDecay,
    All::RoomLevel,
    All::Glue,
    All::Drive,
    All::LoFi,
    All::Level,
];

/// Where a knob is, as it moves: a level as a gain, as in a voice.
fn place(knobs: &Knobs, of: All) -> f64 {
    let value = knobs.kit(of);
    match of {
        All::RoomLevel | All::Level => knob_gain(value).into(),
        _ => value,
    }
}

/// A stage that is not there at 0. When it comes or goes, the way with it and that without it
/// change over within a moment, because the one with it is a little late.
#[derive(Clone, Copy, Default)]
struct Present {
    share: Line,
    step: f32,
}

impl Present {
    fn new(is_on: bool, rate: f64) -> Self {
        Self {
            share: Line::still(if is_on { 1. } else { 0. }),
            step: (FRAMES as f64 / (0.005 * rate)) as f32,
        }
    }

    fn next(&mut self, is_on: bool) {
        let now = self.share.end();
        self.share = self.share.then(if is_on {
            (now + self.step).min(1.)
        } else {
            (now - self.step).max(0.)
        });
    }

    fn is_away(&self) -> bool {
        self.share.is_still_at(0.)
    }
}

pub struct Kit {
    rate: f64,
    glides: Glides<{ MOVING.len() }>,
    room: Room,
    room_level: Line,
    crush: Crush,
    has_crush: Present,
    glue: Glue,
    drive: Drive<4>,
    push: Push,
    has_drive: Present,
    level: Line,
    /// How much of the step is over.
    done: usize,
    lift: f32,
    is_asleep: bool,
}

impl Kit {
    pub fn new(knobs: &Knobs, rate: f64) -> Self {
        let mut kit = Self {
            rate,
            glides: Glides::new(MOVING.map(|of| place(knobs, of)), rate),
            room: Room::new(rate),
            room_level: Line::default(),
            crush: Crush::default(),
            has_crush: Present::default(),
            glue: Glue::new(rate),
            drive: Drive::default(),
            push: Push::default(),
            has_drive: Present::default(),
            level: Line::default(),
            done: 0,
            lift: 1.,
            is_asleep: true,
        };
        kit.wake(knobs);
        kit.is_asleep = true;
        kit
    }

    pub fn is_asleep(&self) -> bool {
        self.is_asleep
    }

    /// Nothing of before counts.
    pub fn sleep(&mut self) {
        self.is_asleep = true;
    }

    /// Before the first hit after silence.
    pub fn wake(&mut self, knobs: &Knobs) {
        self.glides = Glides::new(MOVING.map(|of| place(knobs, of)), self.rate);
        let [_, room, _, drive, crush, level] = self.glides.now();
        self.room.silence();
        self.room_level = Line::still(room as f32);
        self.crush = Crush::default();
        self.has_crush = Present::new(crush > 0., self.rate);
        self.glue = Glue::new(self.rate);
        self.drive = Drive::default();
        self.push = Push::still(drive);
        self.has_drive = Present::new(drive > 0., self.rate);
        self.level = Line::still(level as f32);
        self.aim();
        self.done = 0;
        self.is_asleep = false;
    }

    /// How much louder something quiet gets on its way out.
    pub fn lift(&self) -> f32 {
        self.lift
    }

    /// How many frames of the step are to come.
    pub fn left(&self) -> usize {
        FRAMES - self.done
    }

    /// By how many decibels Glue makes it softer now.
    pub fn reduction(&self) -> f32 {
        self.glue.reduction as f32
    }

    pub fn room(&mut self) -> &mut Room {
        &mut self.room
    }

    fn aim(&mut self) {
        let [decay, _, glue, drive, crush, level] = self.glides.now();
        self.room.aim(decay);
        self.crush.aim(crush * 0.01, self.rate);
        self.glue.aim(glue * 0.01);
        let more = curve::lift(drive) * octaves(self.glue.makeup / 6.020_599_913_279_624);
        self.lift = (more * level.max(1.)) as f32;
    }

    /// Before the first frame of a step. `sounds` says whether a pad still does.
    pub fn next(&mut self, knobs: &Knobs, sounds: bool, sends: bool) {
        self.done = 0;
        self.room.next(sends);
        if !sounds && self.room.is_silent() {
            self.is_asleep = true;
            return;
        }
        self.glides.go_to(MOVING.map(|of| place(knobs, of)));
        let [.., drive, crush, level] = {
            if self.glides.next() {
                self.aim();
            }
            self.glides.now()
        };
        let room = self.glides.now()[1];
        self.room_level = self.room_level.then(room as f32);
        self.has_crush.next(crush > 0.);
        self.push = self.push.then(drive);
        self.has_drive.next(drive > 0.);
        self.level = self.level.then(level as f32);
    }

    /// The next frames of a step: both sides, and what goes to the room.
    pub fn render(&mut self, mix: &mut [Lane; 3], left: &mut [f32], right: &mut [f32]) {
        let (first, frames) = (self.done, left.len());
        let [l, r, send] = mix;
        let (l, r) = (&mut l[..frames], &mut r[..frames]);
        (self.room).render(&send[..frames], [&mut *l, &mut *r], self.room_level, first);
        if !self.has_crush.is_away() {
            let share = self.has_crush.share;
            for (i, (l, r)) in l.iter_mut().zip(r.iter_mut()).enumerate() {
                let [x, y] = self.crush.next([*l, *r]);
                let share = share.at(first + i);
                *l += (x - *l) * share;
                *r += (y - *r) * share;
            }
        }
        self.glue.render(l, r, first);
        if self.has_drive.share.is_still_at(1.) {
            self.drive.stereo(l, r, &self.push, first);
        } else if !self.has_drive.is_away() {
            let (mut x, mut y) = ([0.; FRAMES], [0.; FRAMES]);
            let (x, y) = (&mut x[..frames], &mut y[..frames]);
            x.copy_from_slice(l);
            y.copy_from_slice(r);
            self.drive.stereo(x, y, &self.push, first);
            for i in 0..frames {
                let share = self.has_drive.share.at(first + i);
                l[i] += (x[i] - l[i]) * share;
                r[i] += (y[i] - r[i]) * share;
            }
        }
        for i in 0..frames {
            let level = self.level.at(first + i);
            left[i] = l[i] * level;
            right[i] = r[i] * level;
        }
        self.done += frames;
    }
}

/// Holds each sample for a while and knows only some levels, as the first samplers did.
#[derive(Clone, Copy, Default)]
struct Crush {
    /// Of a held sample in each frame.
    speed: f32,
    place: f32,
    /// How many levels there are up to 1.
    levels: f32,
    before: [f32; 2],
    held: [f32; 2],
    out: [f32; 2],
}

impl Crush {
    fn aim(&mut self, amount: f64, rate: f64) {
        self.speed = (40000. * octaves(-2.3 * amount) / rate).min(1.) as f32;
        self.levels = octaves(13. - 7.4 * amount) as f32;
    }

    /// The step from one held sample to the next has its true moment between two frames. Both of
    /// them get what a step at that moment leaves in them, so that its images do not fold. So the
    /// way is one frame late.
    #[inline(always)]
    fn next(&mut self, x: [f32; 2]) -> [f32; 2] {
        self.place += self.speed;
        let (mut now, mut early) = (self.held, [0.; 2]);
        if self.place >= 1. {
            self.place -= 1.;
            // So many frames ago.
            let ago = self.place / self.speed;
            for side in 0..2 {
                let there = x[side] + (self.before[side] - x[side]) * ago;
                // Rounds, because there is no room for a fraction so far up.
                const FAR: f32 = 12_582_912.;
                let level = ((there * self.levels + FAR) - FAR) / self.levels;
                let step = level - self.held[side];
                self.held[side] = level;
                now[side] = level - step * (1. - ago) * (1. - ago) * 0.5;
                early[side] = step * ago * ago * 0.5;
            }
        }
        self.before = x;
        let out = [self.out[0] + early[0], self.out[1] + early[1]];
        self.out = now;
        out
    }
}

/// A compressor for the whole kit, with one ear for both sides.
struct Glue {
    ear: Filters<2>,
    ear_shape: Shape<2>,
    power: f32,
    /// How much it holds back in decibels: at once, and as the attack lets it.
    peak: f64,
    reduction: f64,
    gain: Line,
    amount: f64,
    makeup: f64,
    attack: f64,
    release: f64,
    rate: f64,
}

impl Glue {
    fn new(rate: f64) -> Self {
        let mut ear_shape = Shape::default();
        for side in 0..2 {
            ear_shape.set(side, Pass::High, 90., std::f64::consts::FRAC_1_SQRT_2, rate);
        }
        Self {
            ear: Filters::default(),
            ear_shape,
            power: 0.,
            peak: 0.,
            reduction: 0.,
            gain: Line::still(1.),
            amount: 0.,
            makeup: 0.,
            attack: 0.,
            release: f64::from(Slope::of_time_constant(0.12, rate).over(FRAMES as u32)),
            rate,
        }
    }

    fn aim(&mut self, amount: f64) {
        if amount == 0. && self.amount != 0. && self.gain.is_still_at(1.) {
            self.forget();
        }
        self.amount = amount;
        self.makeup = 10. * amount;
        let attack = Slope::of_time_constant(0.02 - 0.015 * amount, self.rate);
        self.attack = attack.over(FRAMES as u32).into();
    }

    fn render(&mut self, left: &mut [f32], right: &mut [f32], first: usize) {
        if self.amount == 0. && self.gain.is_still_at(1.) {
            return;
        }
        for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
            let [x, y] = self.ear.next(&self.ear_shape, [*l, *r]);
            self.power += x * x + y * y;
            let gain = self.gain.at(first + i);
            *l *= gain;
            *r *= gain;
        }
        if first + left.len() == FRAMES {
            if self.amount == 0. && self.gain.end() == 1. {
                // The next step is dry. Nothing the compressor heard should survive it.
                self.gain = Line::still(1.);
                self.forget();
            } else {
                self.follow();
            }
        }
    }

    fn forget(&mut self) {
        self.ear = Filters::default();
        self.power = 0.;
        (self.peak, self.reduction) = (0., 0.);
    }

    /// At the end of a step.
    fn follow(&mut self) {
        let power = f64::from(self.power) / (2 * FRAMES) as f64;
        self.power = 0.;
        self.ear.settle();
        const KNEE: f64 = 6.;
        // Ten times the logarithm.
        let level = 3.010_299_956_639_812 * log2(power + 1e-12);
        let over = level - (-10. - 20. * self.amount);
        let slope = 1. - 1. / (2. + 2. * self.amount);
        let wanted = if 2. * over <= -KNEE {
            0.
        } else if 2. * over < KNEE {
            slope * (over + KNEE / 2.).powi(2) / (2. * KNEE)
        } else {
            slope * over
        };
        self.peak = wanted.max(self.release * self.peak + (1. - self.release) * wanted);
        self.reduction = self.attack * self.reduction + (1. - self.attack) * self.peak;
        // It comes and goes with the first hundredths of the knob.
        let share = (self.amount * 20.).min(1.);
        let gain = octaves((self.makeup - self.reduction * share) / 6.020_599_913_279_624);
        self.gain = self
            .gain
            .then(if self.amount == 0. { 1. } else { gain as f32 });
        let mut small = [self.peak as f32, self.reduction as f32];
        settle(&mut small);
        if small == [0.; 2] {
            (self.peak, self.reduction) = (0., 0.);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wave::transform;

    #[test]
    fn glue_starts_afresh_after_it_has_been_off() {
        let step = |glue: &mut Glue, peak: f32| {
            let mut wave: Lane = std::array::from_fn(|i| if i % 2 == 0 { peak } else { -peak });
            let mut right = wave;
            glue.render(&mut wave, &mut right, 0);
            wave
        };
        let mut used = Glue::new(48000.);
        used.aim(1.);
        for _ in 0..32 {
            step(&mut used, 1.);
        }
        assert!(used.reduction > 10.);
        used.aim(0.);
        for _ in 0..4 {
            step(&mut used, 0.);
        }
        assert_eq!(used.reduction, 0.);

        let mut fresh = Glue::new(48000.);
        for glue in [&mut fresh, &mut used] {
            glue.aim(1.);
        }
        for _ in 0..4 {
            assert_eq!(step(&mut used, 0.01), step(&mut fresh, 0.01));
            assert_eq!(used.reduction, fresh.reduction);
        }
    }

    /// A tone of 5 kHz that is held at 26 kHz has images at 21 kHz, at 31, 47 and so on. Those over
    /// 24 kHz would fold back to where no sampler had them. Up to 16 kHz they must be gone; that at
    /// 17 kHz is still at -31 dB, 15 dB under what it would be.
    #[test]
    fn a_held_tone_has_no_images_at_wrong_places() {
        const N: usize = 1 << 15;
        let amount = 0.27;
        let mut crush = Crush::default();
        crush.aim(amount, 48000.);
        let of = 40000. * octaves(-2.3 * amount);
        let tone = |i: usize| moss_sound_kit::sine((i as f64 * 5000. / 48000.) % 1.);
        let mut wave: Vec<_> = (0..2 * N)
            .map(|i| f64::from(crush.next([tone(i) as f32; 2])[0]))
            .skip(N)
            .enumerate()
            .map(|(i, x)| {
                let place = i as f64 / N as f64;
                let a = moss_sound_kit::sine((place + 0.25) % 1.);
                let b = moss_sound_kit::sine((2. * place + 0.25) % 1.);
                [x * (0.42 - 0.5 * a + 0.08 * b), 0.]
            })
            .collect();
        transform(&mut wave, -1.);
        let (mut good, mut bad) = (0_f64, 0_f64);
        for (k, [a, b]) in wave.iter().enumerate().take(16000 * N / 48000).skip(20) {
            let hertz = k as f64 * 48000. / N as f64;
            let power = a * a + b * b;
            let is_right = [5000., of - 5000., of + 5000.]
                .iter()
                .any(|f| (hertz - f).abs() < 10.);
            *(if is_right { &mut good } else { &mut bad }) += power;
        }
        let false_tones = 10. * (bad / good).log10();
        assert!(false_tones < -34., "{false_tones:.1} dB");
    }
}
