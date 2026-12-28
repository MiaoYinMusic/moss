//! One oscillator of one voice: up to 16 unison voices that read a wave table at twice the
//! rate of the song.

use super::{
    step::{Lane, Ramp, STEP},
    tables::{FRAMES, LEVELS, Table, harmonics, size},
};
use moss_sound_kit::octaves;
use std::{
    f32::consts::{FRAC_1_PI, FRAC_PI_2, PI, TAU},
    ops::Range,
    ptr,
};

pub const UNISON: usize = 16;

/// How the way through a cycle is bent before the table is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warp {
    Off,
    Bend,
    Sync,
    Mirror,
    Fold,
    PulseWidth,
    Fm,
}

impl Warp {
    pub const ALL: [Self; 7] = [
        Self::Off,
        Self::Bend,
        Self::Sync,
        Self::Mirror,
        Self::Fold,
        Self::PulseWidth,
        Self::Fm,
    ];
    /// Songs hold the places in this list, so it only grows at its end.
    pub const NAMES: [&str; 7] = ["Off", "Bend", "Sync", "Mirror", "Fold", "Pulse Width", "FM"];
}

/// What an oscillator does in a step. Positions, amount and gains are where it arrives at the
/// end, in a straight line. An increment counts from the start of the step, and a new table or
/// warp fades in.
///
/// A phase has 2^32 parts, and an increment is how many of them pass in a sample at twice the
/// rate.
#[derive(Clone, Copy)]
pub struct Aim {
    pub table: &'static Table,
    pub warp: Warp,
    /// In frames, from 0 to 63.
    pub position: f32,
    /// From -1 to 1.
    pub amount: f32,
    /// For each unison voice.
    pub increment: [u32; UNISON],
    /// How much of each unison voice goes to a side. Level and Pan are not in it: they need a
    /// ramp, and the voice has it.
    pub left: [f32; UNISON],
    pub right: [f32; UNISON],
    /// The other oscillator, which FM hears before its warp and also when it is off. It begins
    /// in the same phases.
    pub other_table: &'static Table,
    pub other_position: f32,
    pub other_increment: [u32; UNISON],
}

/// Room to work in. One is enough for all voices, because they take turns.
pub struct Room {
    /// Where each unison voice is, sample by sample, and the same after the warp.
    plain: Phases,
    warped: Phases,
}
type Phases = [[u32; STEP]; UNISON];

impl Default for Room {
    fn default() -> Self {
        Self {
            plain: [[0; STEP]; UNISON],
            warped: [[0; STEP]; UNISON],
        }
    }
}

impl Room {
    /// Moves the phases of so many unison voices.
    #[inline(always)]
    fn warp(&mut self, count: usize, amounts: &[f32], warp: impl Fn(u32, f32) -> u32) {
        for (plain, warped) in self.plain[..count].iter().zip(&mut self.warped) {
            for ((warped, phase), amount) in warped.iter_mut().zip(plain).zip(amounts) {
                *warped = warp(*phase, *amount);
            }
        }
    }
}

/// What folds back from above this many cycles in a sample stays above the song, where the
/// half-band filter takes it.
const LIMIT: f32 = 0.75;
/// How many steps a new table or warp takes to come in: 5 ms.
const FADE: usize = 8;
const CYCLE: f32 = 1. / 4294967296.;

pub struct Oscillator {
    count: usize,
    phase: [u32; UNISON],
    other_phase: [u32; UNISON],
    aim: Aim,
    position: Ramp,
    amount: Ramp,
    other_position: Ramp,
    left: [Ramp; UNISON],
    right: [Ramp; UNISON],
    look: Look,
    /// It goes while `look` comes, for so many more steps out of so many.
    old: Look,
    fading: usize,
    fade: usize,
}

impl Oscillator {
    /// A new note with a unison voice for each of these phases. It stands still at `aim` until
    /// the next step, also when it begins in the middle of one.
    pub fn new(phases: &[u32], aim: Aim) -> Self {
        let mut phase = [0; UNISON];
        phase[..phases.len()].copy_from_slice(phases);
        let count = phases.len();
        let [position, amount, other_position] =
            [aim.position, aim.amount, aim.other_position].map(Ramp::still);
        let look = Look::new(&aim, count, position, amount, other_position);
        Self {
            count,
            phase,
            other_phase: phase,
            aim,
            position,
            amount,
            other_position,
            left: aim.left.map(Ramp::still),
            right: aim.right.map(Ramp::still),
            look,
            old: look,
            fading: 0,
            fade: 1,
        }
    }

    /// Before each further step.
    pub fn next(&mut self, aim: Aim) {
        self.position = self.position.to(aim.position);
        self.amount = self.amount.to(aim.amount);
        self.other_position = self.other_position.to(aim.other_position);
        for u in 0..self.count {
            self.left[u] = self.left[u].to(aim.left[u]);
            self.right[u] = self.right[u].to(aim.right[u]);
        }
        self.aim = aim;
        self.fading = self.fading.saturating_sub(1);
        let look = Look::new(
            &aim,
            self.count,
            self.position,
            self.amount,
            self.other_position,
        );
        // Another one waits until this one is there.
        if self.fading == 0 && look != self.look {
            let is_new_table = !ptr::eq(look.table, self.look.table);
            let is_new_warp =
                look.warp != self.look.warp || !ptr::eq(look.second.0, self.look.second.0);
            // A new level changes only what nobody hears, and at 0 a warp sounds like none.
            let is_heard = is_new_table || is_new_warp && self.amount.from != 0.;
            self.fade = if is_heard { FADE } else { 1 };
            self.fading = self.fade;
            self.old = self.look;
            self.look = look;
        }
    }

    /// Writes the next `n` samples of a step, of which `done` are over. A step may come in
    /// any number of pieces.
    pub fn render(
        &mut self,
        done: usize,
        n: usize,
        room: &mut Room,
        left: &mut Lane,
        right: &mut Lane,
    ) {
        debug_assert!(done + n <= STEP);
        for (u, phases) in room.plain[..self.count].iter_mut().enumerate() {
            fill(&mut phases[..n], self.phase[u], self.aim.increment[u]);
        }
        self.sound(&self.look, done, n, room, left, right);
        if self.fading > 0 {
            let [mut old_left, mut old_right] = [[0.; STEP]; 2];
            self.sound(&self.old, done, n, room, &mut old_left, &mut old_right);
            let scale = 1. / (self.fade * STEP) as f32;
            let before = (self.fade - self.fading) * STEP + done;
            for s in 0..n {
                let way = (before + s) as f32 * scale;
                left[s] = old_left[s] + (left[s] - old_left[s]) * way;
                right[s] = old_right[s] + (right[s] - old_right[s]) * way;
            }
        }
        for u in 0..self.count {
            self.phase[u] = moved_on(self.phase[u], self.aim.increment[u], n);
            self.other_phase[u] = moved_on(self.other_phase[u], self.aim.other_increment[u], n);
        }
    }

    fn sound(
        &self,
        look: &Look,
        done: usize,
        n: usize,
        room: &mut Room,
        left: &mut Lane,
        right: &mut Lane,
    ) {
        let reader = Reader {
            table: look.table,
            level: look.level,
            position: self.position,
            done,
            n,
            left: &self.left[..self.count],
            right: &self.right[..self.count],
        };
        let mut amounts = [0.; STEP];
        for (s, amount) in amounts[..n].iter_mut().enumerate() {
            *amount = self.amount.at(done + s);
        }
        let amounts = &amounts[..n];
        match look.warp {
            Warp::Off => reader.mix(&room.plain, left, right),
            Warp::Bend => {
                room.warp(self.count, amounts, |phase, amount| {
                    shifted(phase, amount * BEND * sine(phase))
                });
                reader.mix(&room.warped, left, right);
            }
            Warp::PulseWidth => {
                room.warp(self.count, amounts, |phase, amount| {
                    shifted(phase, narrowed(phase, amount))
                });
                reader.mix(&room.warped, left, right);
            }
            Warp::Mirror => {
                // There and back in a cycle, slowly where it turns.
                room.warp(self.count, amounts, |phase, _| {
                    shifted(0, 0.5 - 0.5 * cosine(phase))
                });
                reader.mix(&room.warped, left, right);
                let [mut plain_left, mut plain_right] = [[0.; STEP]; 2];
                let plain = Reader {
                    level: look.second.1,
                    ..reader
                };
                plain.mix(&room.plain, &mut plain_left, &mut plain_right);
                for (s, amount) in amounts.iter().enumerate() {
                    let way = amount.abs();
                    left[s] = plain_left[s] + (left[s] - plain_left[s]) * way;
                    right[s] = plain_right[s] + (right[s] - plain_right[s]) * way;
                }
            }
            Warp::Sync => self.sync(reader, room, left, right),
            Warp::Fold => {
                [*left, *right] = [[0.; STEP]; 2];
                for (u, phases) in room.plain[..self.count].iter().enumerate() {
                    let mut wave = [0.; STEP];
                    reader.read(phases, &mut wave);
                    for (sample, amount) in wave.iter_mut().zip(amounts) {
                        let amount = amount.abs();
                        let folded = sine(shifted(0, *sample * fold(amount) * 0.25));
                        *sample += (folded * 0.7 - *sample) * (4. * amount).min(1.);
                    }
                    reader.add(u, &wave, left, right);
                }
            }
            Warp::Fm => {
                let other = Reader {
                    table: look.second.0,
                    level: look.second.1,
                    position: self.other_position,
                    ..reader
                };
                for u in 0..self.count {
                    let mut phases = [0; STEP];
                    let mut wave = [0.; STEP];
                    fill(
                        &mut phases[..n],
                        self.other_phase[u],
                        self.aim.other_increment[u],
                    );
                    other.read(&phases, &mut wave);
                    let samples = room.plain[u].iter().zip(&wave).zip(amounts);
                    for (warped, ((phase, wave), amount)) in room.warped[u].iter_mut().zip(samples)
                    {
                        *warped = shifted(*phase, wave * deviation(*amount));
                    }
                }
                reader.mix(&room.warped, left, right);
            }
        }
    }

    /// The cycle runs faster and begins again with each cycle of the note. The jump of a hard
    /// sync would have wrong tones, so the new start fades in under the end of the old one,
    /// for as long as the pitch needs.
    fn sync(&self, reader: Reader, room: &Room, left: &mut Lane, right: &mut Lane) {
        let width = (self.aim.increment[0] as f32 * CYCLE * 24.).clamp(0.0625, 0.5);
        let line = Ramp::still(sync_ratio(self.amount.from)).to(sync_ratio(self.amount.at(STEP)));
        let mut ratios = [0; STEP];
        for (s, ratio) in ratios[..reader.n].iter_mut().enumerate() {
            *ratio = (line.at(reader.done + s) * 65536.) as u32;
        }
        [*left, *right] = [[0.; STEP]; 2];
        for (u, plain) in room.plain[..self.count].iter().enumerate() {
            let [mut now, mut next] = [[0; STEP]; 2];
            let mut weights = [0.; STEP];
            for s in 0..STEP {
                let (phase, ratio) = (plain[s], ratios[s]);
                now[s] = ((u64::from(phase) * u64::from(ratio)) >> 16) as u32;
                next[s] = now[s].wrapping_sub(ratio << 16);
                let way = (phase as f32 * CYCLE - (1. - width)) / width;
                weights[s] = ease(way.clamp(0., 1.));
            }
            let mut wave = [0.; STEP];
            reader.read(&now, &mut wave);
            if weights[..reader.n].iter().any(|weight| *weight > 0.) {
                let mut start = [0.; STEP];
                reader.read(&next, &mut start);
                for s in 0..STEP {
                    wave[s] += (start[s] - wave[s]) * weights[s];
                }
            }
            reader.add(u, &wave, left, right);
        }
    }
}

/// What is read from the tables. When it changes, the old one fades out.
#[derive(Clone, Copy)]
struct Look {
    table: &'static Table,
    warp: Warp,
    level: usize,
    /// For FM the other oscillator, for Mirror the wave without it.
    second: (&'static Table, usize),
}

impl PartialEq for Look {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.table, other.table)
            && ptr::eq(self.second.0, other.second.0)
            && (self.warp, self.level, self.second.1) == (other.warp, other.level, other.second.1)
    }
}

impl Look {
    /// The level with the most harmonics whose highest partial, after the warp, stays under
    /// the limit during the whole step.
    fn new(aim: &Aim, count: usize, position: Ramp, amount: Ramp, other_position: Ramp) -> Self {
        let highest = |increment: &[u32; UNISON]| {
            increment[..count].iter().fold(0, |a, b| a.max(*b)) as f32 * CYCLE
        };
        let pitch = highest(&aim.increment);
        let amount = amount.from.abs().max(amount.at(STEP).abs());
        let level = |fits: &dyn Fn(usize, f32) -> bool| {
            let mut levels = 0..LEVELS;
            let level = levels.find(|level| fits(*level, harmonics(*level) as f32));
            level.unwrap_or(LEVELS - 1)
        };
        // Where the cycle runs `slope` times as fast, so do its harmonics. A few partials more
        // come from the change of speed.
        let slope = |slope: f32, more: f32| {
            level(&|_, harmonics| (harmonics * slope + more) * pitch <= LIMIT)
        };
        let table = aim.table;
        // At 0 nothing is lost to a warp.
        let warp = if amount == 0. { Warp::Off } else { aim.warp };
        let mut second = (table, 0);
        let level = match warp {
            Warp::Off => slope(1., 0.),
            Warp::Bend => slope(1. + 0.9 * amount, 2. * amount),
            Warp::Mirror => {
                second.1 = slope(1., 0.);
                slope(PI, 2.)
            }
            Warp::Sync => slope(sync_ratio(amount), 4. * amount),
            Warp::PulseWidth => {
                let q = 0.75 * amount;
                slope(1. + 2. * q * (1. + q * (1. + q * (1. + q))), 8. * q)
            }
            // As a sine that hears the wave in its phase: its highest speed, and what is left
            // beyond that. With 1.7 harmonics a bell at 1 kHz had a wrong tone at -56 dB.
            Warp::Fold => level(&|level, harmonics| {
                let speed = FRAC_PI_2 * fold(amount) * steep(table, level, position);
                (speed + 2.4 * harmonics + 6. * amount) * pitch <= LIMIT
            }),
            Warp::Fm => {
                let other = highest(&aim.other_increment);
                let steep = |level| TAU * steep(aim.other_table, level, other_position) * other;
                // It depends on the pitch alone, so a moving amount does not change it. A sine
                // is never too steep, and all the harmonics of its level, which it does not
                // even have, would leave no room for this wave. So it gets as many as a saw.
                second = (
                    aim.other_table,
                    level(&|level, harmonics| {
                        2. * (pitch + steep(level)) + harmonics * other <= LIMIT
                            && 8. * harmonics * other <= LIMIT
                    }),
                );
                let fastest = pitch + deviation(amount) * steep(second.1);
                let sidebands = (2. * harmonics(second.1) as f32 + 4.) * other;
                // Two harmonics more, because a loud wave sends sidebands beyond its speed.
                level(&|_, harmonics| (harmonics + 2.) * fastest + sidebands <= LIMIT)
            }
        };
        Self {
            table,
            warp,
            level,
            second,
        }
    }
}

/// The steepest place of what sounds in a step, where 1 is a sine with the peak 1.
fn steep(table: &Table, level: usize, position: Ramp) -> f32 {
    let at = |position: f32| {
        let frame = (position as usize).min(FRAMES - 2);
        let [a, b] = [frame, frame + 1].map(|frame| table.steep(level, frame));
        a + (b - a) * (position - frame as f32)
    };
    at(position.from).max(at(position.at(STEP)))
}

/// From here on, sample by sample.
#[inline(always)]
fn fill(phases: &mut [u32], start: u32, increment: u32) {
    for (s, phase) in phases.iter_mut().enumerate() {
        *phase = moved_on(start, increment, s);
    }
}

#[inline(always)]
fn moved_on(phase: u32, increment: u32, samples: usize) -> u32 {
    phase.wrapping_add(increment.wrapping_mul(samples as u32))
}

/// Up to 16 cycles in either direction.
#[inline(always)]
fn shifted(phase: u32, cycles: f32) -> u32 {
    phase.wrapping_add(((cycles * 134217728.) as i32 as u32) << 5)
}

/// The sine of the kit in `f32`, short enough for each sample of each voice.
#[inline(always)]
fn sine(phase: u32) -> f32 {
    let x = phase as i32 as f32 * CYCLE;
    let a = TAU * (0.25 - (x.abs() - 0.25).abs());
    let b = a * a;
    let y =
        a * (1. + b * (-0.166_666_57 + b * (0.008_333_05 + b * (-0.000_198_09 + b * 2.605e-6))));
    if x < 0. { -y } else { y }
}

#[inline(always)]
fn cosine(phase: u32) -> f32 {
    sine(phase.wrapping_add(1 << 30))
}

/// At 100 % the cycle is read 1.9 times as fast at its start and a tenth as fast in its middle.
const BEND: f32 = 0.9 / TAU;

/// How far Pulse Width moves a phase: the middle of the cycle passes quickly, or slowly. These
/// are the first four terms of q sin x + q² sin 2x / 2 + q³ sin 3x / 3 ..., after Clenshaw.
#[inline(always)]
fn narrowed(phase: u32, amount: f32) -> f32 {
    let q = 0.75 * amount;
    let twice = 2. * cosine(phase);
    let d = q * q * q * q * 0.25;
    let c = q * q * q * (1. / 3.) + twice * d;
    let b = q * q * 0.5 + twice * c - d;
    let a = q + twice * b - c;
    a * sine(phase) * FRAC_1_PI
}

/// How many cycles fit into one at an amount of Sync: up to eight.
fn sync_ratio(amount: f32) -> f32 {
    octaves(3. * f64::from(amount.abs())) as f32
}

/// How much louder a wave goes into Fold.
#[inline(always)]
fn fold(amount: f32) -> f32 {
    1. + 5. * amount * amount
}

/// How many cycles FM moves the phase when the other wave is at 1.
#[inline(always)]
fn deviation(amount: f32) -> f32 {
    amount * amount.abs()
}

/// From 0 to 1, without a corner at either end.
#[inline(always)]
fn ease(x: f32) -> f32 {
    x * x * x * (x * (x * 6. - 15.) + 10.)
}

/// Reads a piece of a step from one level of a table. The inner loops are four lanes wide and
/// add in one fixed order, so a compiler can use the lanes of any processor and the samples
/// stay the same.
#[derive(Clone, Copy)]
struct Reader<'a> {
    table: &'a Table,
    level: usize,
    position: Ramp,
    done: usize,
    n: usize,
    left: &'a [Ramp],
    right: &'a [Ramp],
}

/// Two neighbouring frames, and how far it is from the first to the second.
#[derive(Clone, Copy)]
struct Wave<'a> {
    a: &'a [f32],
    b: &'a [f32],
    shift: u32,
    between: f32,
}

impl Wave<'_> {
    /// Four neighbours, each with its weight for the cubic through them.
    #[inline(always)]
    fn taps<const TWO: bool>(self, phase: u32) -> [f32; 4] {
        const A: [f32; 4] = [-0.5, 1.5, -1.5, 0.5];
        const B: [f32; 4] = [1., -2.5, 2., -0.5];
        const C: [f32; 4] = [-0.5, 0., 0.5, 0.];
        const D: [f32; 4] = [0., 1., 0., 0.];
        let i = (phase >> self.shift) as usize;
        let x = (phase << (32 - self.shift)) as f32 * CYCLE;
        let a: &[f32; 4] = self.a[i..i + 4].try_into().unwrap();
        let b: &[f32; 4] = if TWO {
            self.b[i..i + 4].try_into().unwrap()
        } else {
            a
        };
        let mut taps = [0.; 4];
        for k in 0..4 {
            let weight = ((A[k] * x + B[k]) * x + C[k]) * x + D[k];
            let sample = if TWO {
                a[k] + (b[k] - a[k]) * self.between
            } else {
                a[k]
            };
            taps[k] = sample * weight;
        }
        taps
    }
}

#[inline(always)]
fn sum(x: [f32; 4]) -> f32 {
    (x[0] + x[2]) + (x[1] + x[3])
}

impl<'a> Reader<'a> {
    /// The sum of the unison voices, which are at these phases.
    #[inline(never)]
    fn mix(&self, phases: &Phases, left: &mut Lane, right: &mut Lane) {
        self.runs(|samples, frame, is_between| {
            if is_between {
                self.mix_run::<true>(samples, frame, phases, left, right);
            } else {
                self.mix_run::<false>(samples, frame, phases, left, right);
            }
        });
    }

    #[inline(always)]
    fn mix_run<const TWO: bool>(
        &self,
        samples: Range<usize>,
        frame: usize,
        phases: &Phases,
        left: &mut Lane,
        right: &mut Lane,
    ) {
        let wave = self.wave(frame, TWO);
        for s in samples {
            let wave = self.at(wave, frame, TWO, s);
            let [mut l, mut r] = [[0.; 4]; 2];
            for (u, (to_left, to_right)) in self.left.iter().zip(self.right).enumerate() {
                let taps = wave.taps::<TWO>(phases[u][s]);
                let [to_left, to_right] = [to_left, to_right].map(|to| to.at(self.done + s));
                for k in 0..4 {
                    l[k] += taps[k] * to_left;
                    r[k] += taps[k] * to_right;
                }
            }
            left[s] = sum(l);
            right[s] = sum(r);
        }
    }

    /// One unison voice by itself.
    #[inline(never)]
    fn read(&self, phases: &[u32; STEP], out: &mut Lane) {
        self.runs(|samples, frame, is_between| {
            let wave = self.wave(frame, is_between);
            for s in samples {
                let wave = self.at(wave, frame, is_between, s);
                out[s] = sum(wave.taps::<true>(phases[s]));
            }
        });
    }

    /// Adds a unison voice to both sides.
    #[inline(always)]
    fn add(&self, u: usize, wave: &Lane, left: &mut Lane, right: &mut Lane) {
        let [to_left, to_right] = [self.left[u], self.right[u]];
        for s in 0..STEP {
            left[s] += wave[s] * to_left.at(self.done + s);
            right[s] += wave[s] * to_right.at(self.done + s);
        }
    }

    /// Calls `run` with all samples that are between the same two frames and the first of
    /// these. While Position stands on a frame, the second is not needed.
    #[inline(always)]
    fn runs(&self, mut run: impl FnMut(Range<usize>, usize, bool)) {
        let Ramp { from, slope } = self.position;
        if slope == 0. && from.fract() == 0. {
            return run(0..self.n, from as usize, false);
        }
        let frame = |s: usize| (self.position.at(self.done + s) as usize).min(FRAMES - 2);
        let mut start = 0;
        while start < self.n {
            let first = frame(start);
            // It is a straight line, so if the last sample is still there, all are.
            let end = if frame(self.n - 1) == first {
                self.n
            } else {
                let mut next = start + 1..self.n;
                next.find(|s| frame(*s) != first).unwrap_or(self.n)
            };
            run(start..end, first, true);
            start = end;
        }
    }

    #[inline(always)]
    fn wave(&self, frame: usize, is_between: bool) -> Wave<'a> {
        Wave {
            a: self.table.cycle(self.level, frame),
            b: (self.table).cycle(self.level, frame + usize::from(is_between)),
            shift: 32 - size(self.level).trailing_zeros(),
            between: 0.,
        }
    }

    #[inline(always)]
    fn at(&self, wave: Wave<'a>, frame: usize, is_between: bool, sample: usize) -> Wave<'a> {
        let between = if is_between {
            self.position.at(self.done + sample) - frame as f32
        } else {
            0.
        };
        Wave { between, ..wave }
    }
}

#[cfg(test)]
mod tests;
