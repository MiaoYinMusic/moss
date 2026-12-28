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
/// 5 Hz in cycles in a sample, when the song has 48 kHz.
const SLOW: f32 = 5. / 96000.;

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
    /// The constant part that a warp leaves on each side, and how much this step moves it from
    /// one sample to the next. `None` while only the samples tell.
    constant: [f32; 2],
    slope: Option<[f32; 2]>,
}

impl Oscillator {
    /// A new note with a unison voice for each of these phases. It stands still at `aim` until
    /// the next step, also when it begins in the middle of one.
    pub fn new(phases: &[u32], aim: Aim) -> Self {
        let mut phase = [0; UNISON];
        phase[..phases.len()].copy_from_slice(phases);
        let count = phases.len();
        let amount = Ramp::still(held(&aim, count));
        let [position, other_position] = [aim.position, aim.other_position].map(Ramp::still);
        let look = Look::new(&aim, count, position, amount, other_position);
        let mut new = Self {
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
            constant: [0.; 2],
            slope: None,
        };
        // So a note does not begin with a push.
        new.constant = new.next_constant().unwrap_or_default();
        new
    }

    /// What it does now.
    pub fn aim(&self) -> Aim {
        self.aim
    }

    /// Before each further step.
    pub fn next(&mut self, aim: Aim) {
        self.position = self.position.to(aim.position);
        self.amount = self.amount.to(held(&aim, self.count));
        self.other_position = self.other_position.to(aim.other_position);
        for u in 0..self.count {
            self.left[u] = self.left[u].to(aim.left[u]);
            self.right[u] = self.right[u].to(aim.right[u]);
        }
        let is_turned = aim.position != self.aim.position
            || aim.amount != self.aim.amount
            || aim.warp == Warp::Fm && aim.other_position != self.aim.other_position
            || (aim.left, aim.right) != (self.aim.left, self.aim.right);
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
        let is_new = look != self.look;
        let goal = if is_new { self.look } else { look };
        self.look = self.look.on_to(&goal);
        if self.fading == 0 && is_new {
            let is_new_table = !ptr::eq(look.table, self.look.table);
            let is_new_warp =
                look.warp != self.look.warp || !ptr::eq(look.second.0, self.look.second.0);
            // A new level begins where it sounds like the one before, and at 0 a warp sounds
            // like none.
            let is_heard = is_new_table || is_new_warp && self.amount.from != 0.;
            self.fade = if is_heard { FADE } else { 1 };
            self.fading = self.fade;
            self.old = self.look;
            self.look = look;
        }
        self.slope = None;
        if (is_turned || self.fading > 0)
            && let Some(goal) = self.next_constant()
        {
            // A new look comes in for some more steps, and its constant part with it.
            let samples = (self.fading.max(1) * STEP) as f32;
            self.slope = Some([0, 1].map(|side| (goal[side] - self.constant[side]) / samples));
        }
    }

    /// The same for one that nobody hears. It keeps its pitch and runs on with [`pass`], so it
    /// comes back where it would be, and costs next to nothing.
    ///
    /// [`pass`]: Self::pass
    pub fn tune(&mut self, aim: &Aim) {
        self.aim.increment = aim.increment;
        self.aim.other_increment = aim.other_increment;
    }

    /// So many samples go by.
    pub fn pass(&mut self, n: usize) {
        for u in 0..self.count {
            self.phase[u] = moved_on(self.phase[u], self.aim.increment[u], n);
            self.other_phase[u] = moved_on(self.other_phase[u], self.aim.other_increment[u], n);
        }
    }

    /// Writes the next `n` samples of a step, of which `done` are over. A step may come in
    /// any number of pieces.
    ///
    /// A warp gives most waves a constant part. It would take room from the sound, move with
    /// Amount and Position, and thump when it comes and when the envelope ends it. So it is
    /// taken out while it moves, and at other times what is under 5 Hz goes.
    pub fn render(
        &mut self,
        done: usize,
        n: usize,
        room: &mut Room,
        left: &mut Lane,
        right: &mut Lane,
    ) {
        const PART: f32 = SLOW * TAU;
        self.play(done, n, room, left, right);
        for (side, lane) in [left, right].into_iter().enumerate() {
            let mut constant = self.constant[side];
            if let Some(slope) = self.slope {
                for sample in &mut lane[..n] {
                    *sample -= constant;
                    constant += slope[side];
                }
            } else if self.look.warp != Warp::Off || constant != 0. {
                for sample in &mut lane[..n] {
                    let part = *sample * PART;
                    *sample -= constant;
                    constant = constant * (1. - PART) + part;
                }
            }
            self.constant[side] = constant;
        }
    }

    /// The constant part on each side at the end of this step, from a cycle of one unison
    /// voice, because the others have the same. `None` for FM where they have not, and where
    /// the two waves never meet again.
    fn next_constant(&self) -> Option<[f32; 2]> {
        let look = &self.look;
        let [amount, position] = [self.amount, self.position].map(|ramp| ramp.at(STEP));
        let [pitch, other_pitch] =
            [&self.aim.increment, &self.aim.other_increment].map(|x| x[0].max(1));
        // What is read at places that move with a knob must not have an edge, which would jump
        // from place to place.
        let smooth = || {
            let is_smooth = look.level.number >= SMOOTH;
            let level = if is_smooth {
                look.level
            } else {
                Level::alone(SMOOTH)
            };
            Places::of(look.table, level, position)
        };
        let constant = match look.warp {
            Warp::Off => 0.,
            Warp::Bend => smooth().moved(|phase| bent(phase, amount)).mean(),
            Warp::PulseWidth => smooth()
                .moved(|phase| shifted(phase, narrowed(phase, amount)))
                .mean(),
            Warp::Mirror => smooth().moved(mirrored).mean() * amount.abs(),
            Warp::Sync => {
                let wave = smooth();
                let ratio = (sync_ratio(amount) * 65536.) as u32;
                let width = seam(pitch as f32 * CYCLE);
                Places::new(|phase| {
                    let (now, next, way) = restarted(phase, ratio, width);
                    let [now, next] = [now, next].map(|phase| wave.read(phase));
                    now + (next - now) * way
                })
                .mean()
            }
            Warp::Fold => {
                let wave = Places::of(look.table, look.level, position);
                Places(wave.0.map(|sample| folded(sample, amount))).mean()
            }
            Warp::Fm => {
                let ratio = other_pitch as f32 / pitch as f32;
                // After so many cycles both waves are where they were, or nearly.
                let cycles = (1..=4).find(|n| {
                    let others = *n as f32 * ratio;
                    (others.round() - others).abs() * pitch as f32 * CYCLE < SLOW
                })?;
                let others = (cycles as f32 * ratio).round() as u32;
                if self.count > 1 && others != cycles {
                    return None;
                }
                let (table, level) = look.second;
                let other = Places::of(table, level, self.other_position.at(STEP))
                    .moved(|phase| self.other_phase[0].wrapping_add(phase.wrapping_mul(others)));
                let deviation = deviation(amount);
                let wave = smooth();
                Places::new(|phase| {
                    let of_other = other.0[(phase >> 24) as usize];
                    let phase = self.phase[0].wrapping_add(phase.wrapping_mul(cycles));
                    wave.read(shifted(phase, of_other * deviation))
                })
                .mean()
            }
        };
        Some([&self.aim.left, &self.aim.right].map(|gains| {
            let gain: f32 = gains[..self.count].iter().sum();
            constant * gain
        }))
    }

    fn play(&mut self, done: usize, n: usize, room: &mut Room, left: &mut Lane, right: &mut Lane) {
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
        self.pass(n);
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
                room.warp(self.count, amounts, bent);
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
                room.warp(self.count, amounts, |phase, _| mirrored(phase));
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
                        *sample = folded(*sample, *amount);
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
        let width = seam(self.aim.increment[0] as f32 * CYCLE);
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
                (now[s], next[s], weights[s]) = restarted(plain[s], ratios[s], width);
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

/// A level of a table, and how much of it is heard. The rest comes from the next level, which
/// has half as many harmonics. So nothing jumps when a note needs that one.
#[derive(Clone, Copy)]
struct Level {
    number: usize,
    way: Ramp,
}

impl Level {
    /// The one with the most harmonics that stays under the limit.
    fn new(reach: impl Fn(usize) -> f32) -> Self {
        let number = (0..LEVELS).find(|level| reach(*level) <= LIMIT);
        Self::alone(number.unwrap_or(LEVELS - 1))
    }

    fn alone(number: usize) -> Self {
        Self {
            number,
            way: Ramp::still(1.),
        }
    }

    /// The same, and the closer it is to the limit, the less of it. Where a warp slows a phase
    /// down, or adds to it, the highest harmonics of a level are heard too.
    fn blended(reach: impl Fn(usize) -> f32) -> Self {
        let mut level = Self::new(&reach);
        if level.number < LEVELS - 1 {
            let this = reach(level.number);
            let before = match level.number {
                0 => 2. * this,
                number => reach(number - 1),
            };
            // The upper half of the way is free, because a second level costs time.
            let way = 2. * (LIMIT - this) / (before - this);
            level.way = Ramp::still(way.min(1.));
        }
        level
    }

    /// The same level in the next step, on the way to `goal`.
    fn on_to(self, goal: Self) -> Self {
        Self {
            way: self.way.to(goal.way.at(STEP)),
            ..self
        }
    }

    fn is_alone(self) -> bool {
        self.way == Ramp::still(1.)
    }

    /// Something that each level has, at the end of the step.
    fn mean(self, of: impl Fn(usize) -> f32) -> f32 {
        let this = of(self.number);
        if self.is_alone() {
            return this;
        }
        let next = of(self.number + 1);
        next + (this - next) * self.way.at(STEP)
    }
}

/// What is read from the tables. When it changes, the old one fades out.
#[derive(Clone, Copy)]
struct Look {
    table: &'static Table,
    warp: Warp,
    level: Level,
    /// For FM the other oscillator, for Mirror the wave without it.
    second: (&'static Table, Level),
}

impl PartialEq for Look {
    fn eq(&self, other: &Self) -> bool {
        let all = |look: &Self| (look.warp, look.level.number, look.second.1.number);
        ptr::eq(self.table, other.table)
            && ptr::eq(self.second.0, other.second.0)
            && all(self) == all(other)
    }
}

impl Look {
    /// The level with the most harmonics whose highest partial, after the warp, stays under
    /// the limit during the whole step.
    fn new(aim: &Aim, count: usize, position: Ramp, amount: Ramp, other_position: Ramp) -> Self {
        let amount = amount.from.abs().max(amount.at(STEP).abs());
        let reach = Reach::new(aim, count, position, other_position);
        // At 0 nothing is lost to a warp.
        let warp = if amount == 0. { Warp::Off } else { aim.warp };
        let plain = Level::new(|level| harmonics(level) as f32 * reach.pitch);
        let second = match warp {
            Warp::Mirror => (aim.table, plain),
            // The two waves share the room: the other one gets as many harmonics as leave this
            // one the same height, and at least its fundamental.
            Warp::Fm => {
                let level = Level::blended(|level| {
                    let finest = harmonics(level) as f32 * reach.other;
                    let h = (finest / reach.pitch).max(1.);
                    reach.of_fm(h, amount, reach.swing(level), finest)
                });
                (aim.other_table, level)
            }
            _ => (aim.table, Level::alone(0)),
        };
        let level = match warp {
            Warp::Off => plain,
            // All of it runs at one speed, so only harmonics that nobody hears come and go.
            Warp::Sync => Level::new(|level| reach.of(warp, amount, level, second.1)),
            _ => Level::blended(|level| reach.of(warp, amount, level, second.1)),
        };
        Self {
            table: aim.table,
            warp,
            level,
            second,
        }
    }

    /// The same in the next step, on the way to the levels of `goal`.
    fn on_to(self, goal: &Self) -> Self {
        Self {
            level: self.level.on_to(goal.level),
            second: (self.second.0, self.second.1.on_to(goal.second.1)),
            ..self
        }
    }
}

/// Where even the fundamental alone would go beyond the limit, the amount stays behind its
/// knob, as far as the pitch needs.
fn held(aim: &Aim, count: usize) -> f32 {
    let [position, other_position] = [aim.position, aim.other_position].map(Ramp::still);
    let reach = Reach::new(aim, count, position, other_position);
    let last = Level::alone(LEVELS - 1);
    let fits = |amount: f32| reach.of(aim.warp, amount.abs(), last.number, last) <= LIMIT;
    if fits(aim.amount) {
        return aim.amount;
    }
    let [mut from, mut to] = [0., aim.amount];
    for _ in 0..12 {
        let middle = (from + to) * 0.5;
        if fits(middle) {
            from = middle;
        } else {
            to = middle;
        }
    }
    from
}

/// How high the partials of an oscillator go in a step.
struct Reach<'a> {
    aim: &'a Aim,
    /// Of the highest unison voice, and of the one that FM hears.
    pitch: f32,
    other: f32,
    position: Ramp,
    other_position: Ramp,
}

impl<'a> Reach<'a> {
    fn new(aim: &'a Aim, count: usize, position: Ramp, other_position: Ramp) -> Self {
        let [pitch, other] = [&aim.increment, &aim.other_increment]
            .map(|increment| increment[..count].iter().fold(0, |a, b| a.max(*b)) as f32 * CYCLE);
        Self {
            aim,
            pitch,
            other,
            position,
            other_position,
        }
    }

    /// The highest partial of this level after the warp, in cycles per sample. `second` is the
    /// level of the oscillator that FM hears. Where a warp lets the phase run faster, the
    /// harmonics do so too, and go a little beyond.
    fn of(&self, warp: Warp, amount: f32, level: usize, second: Level) -> f32 {
        let h = harmonics(level) as f32;
        let of_note = match warp {
            Warp::Off => h,
            Warp::Bend => h * (1. + 0.9 * amount) + beyond(h * 0.9 * amount),
            Warp::Mirror => h * PI + beyond(h * PI),
            Warp::Sync => h * sync_ratio(amount) + beyond(amount) / seam(self.pitch),
            Warp::PulseWidth => {
                let q = 0.75 * amount;
                let speed = 1. + 2. * q * (1. + q * (1. + q * (1. + q)));
                let swing = 2. * q * (1. + q * (4. + q * (9. + q * 16.)));
                h * speed + beyond(h * swing)
            }
            // A sine that hears the wave in its phase, and at first only a little of it.
            Warp::Fold => {
                let speed = FRAC_PI_2 * fold(amount) * steep(self.aim.table, level, self.position);
                h + (speed + h * beyond(speed / h) - h) * root(amount)
            }
            Warp::Fm => {
                let swing = second.mean(|level| self.swing(level));
                let finest = second.mean(|level| harmonics(level) as f32) * self.other;
                return self.of_fm(h, amount, swing, finest);
            }
        };
        of_note * self.pitch
    }

    /// So many harmonics, moved by a wave with this swing and with partials up to `finest`.
    fn of_fm(&self, h: f32, amount: f32, swing: f32, finest: f32) -> f32 {
        let more = h * deviation(amount) * swing;
        h * self.pitch + more + finest * beyond(more / finest)
    }

    /// How much faster a phase becomes when this level of the other oscillator moves it by a
    /// cycle.
    fn swing(&self, level: usize) -> f32 {
        TAU * steep(self.aim.other_table, level, self.other_position) * self.other
    }
}

/// A phase that swings by so many radians has partials beyond its highest speed. This many
/// times the swing further, the Bessel functions are under -65 dB.
fn beyond(radians: f32) -> f32 {
    4. * root(radians)
}

/// The fourth root.
fn root(x: f32) -> f32 {
    x.sqrt().sqrt()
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

#[inline(always)]
fn bent(phase: u32, amount: f32) -> u32 {
    shifted(phase, amount * BEND * sine(phase))
}

/// There and back in a cycle.
#[inline(always)]
fn mirrored(phase: u32) -> u32 {
    shifted(0, 0.5 - 0.5 * cosine(phase))
}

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

/// Where Sync is in its cycle and in the next one, and how much of that is heard.
#[inline(always)]
fn restarted(phase: u32, ratio: u32, width: f32) -> (u32, u32, f32) {
    let now = ((u64::from(phase) * u64::from(ratio)) >> 16) as u32;
    let way = (phase as f32 * CYCLE - (1. - width)) / width;
    (now, now.wrapping_sub(ratio << 16), ease(way.clamp(0., 1.)))
}

/// How much of a cycle Sync takes to go over to the next one.
fn seam(pitch: f32) -> f32 {
    (24. * pitch).clamp(0.0625, 0.5)
}

/// How much louder a wave goes into Fold.
#[inline(always)]
fn fold(amount: f32) -> f32 {
    1. + 5. * amount * amount
}

#[inline(always)]
fn folded(sample: f32, amount: f32) -> f32 {
    let amount = amount.abs();
    let folded = sine(shifted(0, sample * fold(amount) * 0.25));
    sample + (folded * 0.7 - sample) * (4. * amount).min(1.)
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

/// The first level with 256 samples in a cycle: one for each place.
const SMOOTH: usize = 4;
const PLACES: usize = 256;

/// One cycle at so many places, to tell its constant part.
struct Places([f32; PLACES]);

impl Places {
    #[inline(always)]
    fn new(at: impl Fn(u32) -> f32) -> Self {
        let mut places = [0.; PLACES];
        for (place, i) in places.iter_mut().zip(0..) {
            *place = at(i << 24);
        }
        Self(places)
    }

    /// What is read from a table at the end of the step.
    fn of(table: &Table, level: Level, position: f32) -> Self {
        let mut places = Self::of_level(table, level.number, position);
        if !level.is_alone() {
            let next = Self::of_level(table, level.number + 1, position);
            let way = level.way.at(STEP);
            for (place, next) in places.0.iter_mut().zip(next.0) {
                *place = next + (*place - next) * way;
            }
        }
        places
    }

    fn of_level(table: &Table, level: usize, position: f32) -> Self {
        let frame = (position as usize).min(FRAMES - 2);
        let between = position - frame as f32;
        let apart = size(level) / PLACES;
        let [a, b] = [frame, frame + 1].map(|frame| {
            let cycle = &table.cycle(level, frame)[1..];
            let mut places = [0.; PLACES];
            if apart == 1 {
                places.copy_from_slice(&cycle[..PLACES]);
            } else {
                for (place, sample) in places.iter_mut().zip(cycle.iter().step_by(apart)) {
                    *place = *sample;
                }
            }
            places
        });
        let mut places = a;
        for (place, b) in places.iter_mut().zip(b) {
            *place += (b - *place) * between;
        }
        Self(places)
    }

    /// On the line between two places.
    #[inline(always)]
    fn read(&self, phase: u32) -> f32 {
        let i = (phase >> 24) as usize;
        let [a, b] = [self.0[i], self.0[(i + 1) % PLACES]];
        a + (b - a) * ((phase << 8) as f32 * CYCLE)
    }

    /// The same cycle, read where `to` leads.
    #[inline(always)]
    fn moved(&self, to: impl Fn(u32) -> u32) -> Self {
        let mut phases = [0; PLACES];
        for (phase, i) in phases.iter_mut().zip(0..) {
            *phase = to(i << 24);
        }
        Self(phases.map(|phase| self.read(phase)))
    }

    /// In lanes with one fixed order, as everything else.
    fn mean(&self) -> f32 {
        let mut lanes = [0.; 4];
        for places in self.0.as_chunks::<4>().0 {
            for (lane, place) in lanes.iter_mut().zip(places) {
                *lane += place;
            }
        }
        sum(lanes) / PLACES as f32
    }
}

/// Reads a piece of a step from one level of a table. The inner loops are four lanes wide and
/// add in one fixed order, so a compiler can use the lanes of any processor and the samples
/// stay the same.
#[derive(Clone, Copy)]
struct Reader<'a> {
    table: &'a Table,
    level: Level,
    position: Ramp,
    done: usize,
    n: usize,
    left: &'a [Ramp],
    right: &'a [Ramp],
}

/// Two neighbouring frames, and how far it is from the first to the second. The same two of the
/// next level, and how much of this one is heard.
#[derive(Clone, Copy)]
struct Wave<'a> {
    frames: [&'a [f32]; 2],
    next: [&'a [f32]; 2],
    shift: u32,
    between: f32,
    way: f32,
}

impl Wave<'_> {
    /// Four neighbours, each with its weight for the cubic through them.
    #[inline(always)]
    fn taps<const TWO: bool, const NEXT: bool>(self, phase: u32) -> [f32; 4] {
        const A: [f32; 4] = [-0.5, 1.5, -1.5, 0.5];
        const B: [f32; 4] = [1., -2.5, 2., -0.5];
        const C: [f32; 4] = [-0.5, 0., 0.5, 0.];
        const D: [f32; 4] = [0., 1., 0., 0.];
        let i = (phase >> self.shift) as usize;
        let x = (phase << (32 - self.shift)) as f32 * CYCLE;
        let of_level = |[a, b]: [&[f32]; 2]| {
            let mut samples: [f32; 4] = a[i..i + 4].try_into().unwrap();
            if TWO {
                let b: &[f32; 4] = b[i..i + 4].try_into().unwrap();
                for k in 0..4 {
                    samples[k] += (b[k] - samples[k]) * self.between;
                }
            }
            samples
        };
        let mut taps = of_level(self.frames);
        if NEXT {
            let next = of_level(self.next);
            for k in 0..4 {
                taps[k] = next[k] + (taps[k] - next[k]) * self.way;
            }
        }
        for k in 0..4 {
            taps[k] *= ((A[k] * x + B[k]) * x + C[k]) * x + D[k];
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
    fn mix(&self, phases: &Phases, left: &mut Lane, right: &mut Lane) {
        if self.level.is_alone() {
            return self.mix_level::<false>(phases, left, right);
        }
        if self.is_next_as_long() {
            return self.mix_level::<true>(phases, left, right);
        }
        self.mix_level::<false>(phases, left, right);
        let [mut next_left, mut next_right] = [[0.; STEP]; 2];
        (self.next_level()).mix_level::<false>(phases, &mut next_left, &mut next_right);
        self.blend(left, &next_left);
        self.blend(right, &next_right);
    }

    /// One unison voice by itself.
    fn read(&self, phases: &[u32; STEP], out: &mut Lane) {
        if self.level.is_alone() {
            return self.read_level::<false>(phases, out);
        }
        if self.is_next_as_long() {
            return self.read_level::<true>(phases, out);
        }
        self.read_level::<false>(phases, out);
        let mut next = [0.; STEP];
        self.next_level().read_level::<false>(phases, &mut next);
        self.blend(out, &next);
    }

    /// Then one pass reads both levels, in half of the time.
    fn is_next_as_long(&self) -> bool {
        size(self.level.number) == size(self.level.number + 1)
    }

    fn next_level(&self) -> Self {
        let mut next = *self;
        next.level.number += 1;
        next
    }

    fn blend(&self, this: &mut Lane, next: &Lane) {
        for s in 0..STEP {
            this[s] = next[s] + (this[s] - next[s]) * self.level.way.at(self.done + s);
        }
    }

    #[inline(never)]
    fn mix_level<const NEXT: bool>(&self, phases: &Phases, left: &mut Lane, right: &mut Lane) {
        self.runs(|samples, frame, is_between| {
            if is_between {
                self.mix_run::<true, NEXT>(samples, frame, phases, left, right);
            } else {
                self.mix_run::<false, NEXT>(samples, frame, phases, left, right);
            }
        });
    }

    #[inline(always)]
    fn mix_run<const TWO: bool, const NEXT: bool>(
        &self,
        samples: Range<usize>,
        frame: usize,
        phases: &Phases,
        left: &mut Lane,
        right: &mut Lane,
    ) {
        let wave = self.wave(frame, TWO, NEXT);
        for s in samples {
            let wave = self.at(wave, frame, TWO, s);
            let [mut l, mut r] = [[0.; 4]; 2];
            for (u, (to_left, to_right)) in self.left.iter().zip(self.right).enumerate() {
                let taps = wave.taps::<TWO, NEXT>(phases[u][s]);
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

    #[inline(never)]
    fn read_level<const NEXT: bool>(&self, phases: &[u32; STEP], out: &mut Lane) {
        self.runs(|samples, frame, is_between| {
            if is_between {
                self.read_run::<true, NEXT>(samples, frame, phases, out);
            } else {
                self.read_run::<false, NEXT>(samples, frame, phases, out);
            }
        });
    }

    #[inline(always)]
    fn read_run<const TWO: bool, const NEXT: bool>(
        &self,
        samples: Range<usize>,
        frame: usize,
        phases: &[u32; STEP],
        out: &mut Lane,
    ) {
        let wave = self.wave(frame, TWO, NEXT);
        for s in samples {
            let wave = self.at(wave, frame, TWO, s);
            out[s] = sum(wave.taps::<TWO, NEXT>(phases[s]));
        }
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
    fn wave(&self, frame: usize, is_between: bool, has_next: bool) -> Wave<'a> {
        let level = self.level.number;
        let frames = |level| {
            [frame, frame + usize::from(is_between)].map(|frame| self.table.cycle(level, frame))
        };
        Wave {
            frames: frames(level),
            next: frames(level + usize::from(has_next)),
            shift: 32 - size(level).trailing_zeros(),
            between: 0.,
            way: 1.,
        }
    }

    #[inline(always)]
    fn at(&self, wave: Wave<'a>, frame: usize, is_between: bool, sample: usize) -> Wave<'a> {
        let between = if is_between {
            self.position.at(self.done + sample) - frame as f32
        } else {
            0.
        };
        let way = self.level.way.at(self.done + sample);
        Wave {
            between,
            way,
            ..wave
        }
    }
}

#[cfg(test)]
mod tests;
