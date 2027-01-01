//! A room, a chamber, a hall, a plate and two spaces that do not exist.
//!
//! A sound first waits for Pre-Delay. Then it goes two ways: as single reflections, which make
//! the first sound, and through a diffusion into the tank, whose lines ring as the tail.
//! Schroeder, "Natural sounding artificial reverberation" (1962); Jot and Chaigne, "Digital
//! delay networks for designing artificial reverberators" (1991).

mod curves;
mod diffusion;
mod ducker;
mod early;
mod presets;
mod shimmer;
mod spaces;
mod tank;

use crate::cells::{CELL, Glide, Ring, STEPS};
use crate::parameter::beats;
use crate::{Dsp, Frame, Seen, Settings};
pub use curves::{Echoes, reverb_cuts, reverb_decay, reverb_echoes, reverb_wash};
use diffusion::Diffusion;
use ducker::Ducker;
use early::Early;
pub use presets::PRESETS;
use spaces::{SPACES, Shape, Space};
use std::array::from_fn;
use std::f64::consts::{FRAC_PI_2, LN_10, PI, SQRT_2};
use tank::{Loss, NO_LOSS, Tank, WIDEST};

const LINES: usize = 16;
/// The part of a cell that is worked out in one go, for both channels and for all lines.
type Stereo = [[f32; CELL]; 2];
type Block = [[f32; CELL]; LINES];

/// How long a change of the space takes. While a knob moves, one follows the other, and in less
/// time than this one hears them as a rattle.
const MOVE: f64 = 0.100;
/// How long a change of everything else but Modulation takes.
const FADE: f64 = 0.020;
const SLOW_FADE: f64 = 0.200;
const LONGEST_PRE_DELAY: f64 = 1.;
const LARGEST: f64 = 1.75;
/// −120 dB
const SILENCE: f32 = 1e-6;

/// The order of the knobs.
mod knob {
    pub const TYPE: usize = 0;
    pub const SIZE: usize = 1;
    pub const DECAY: usize = 2;
    pub const PRE_DELAY: usize = 3;
    pub const DAMPING: usize = 4;
    pub const LOW_CUT: usize = 5;
    pub const HIGH_CUT: usize = 6;
    pub const MODULATION: usize = 7;
    pub const DIFFUSION: usize = 8;
    pub const WIDTH: usize = 9;
    pub const DRY: usize = 10;
    pub const WET: usize = 11;
    pub const DISTANCE: usize = 12;
    pub const LOW_DECAY: usize = 13;
    pub const LOW_DECAY_HZ: usize = 14;
    pub const DAMPING_HZ: usize = 15;
    pub const SYNC: usize = 16;
    pub const NOTE: usize = 17;
    pub const DUCKING: usize = 18;
    pub const DUCKING_RELEASE: usize = 19;
    pub const FREEZE: usize = 20;
    pub const SHIMMER: usize = 21;
    pub const COUNT: usize = 22;
}

/// Where in a cell the callback is, and what is read there.
struct Part<'a> {
    clock: usize,
    /// The index of the first frame in its cell.
    at: usize,
    frames: usize,
    /// How many frames before this part are not out of date.
    age: usize,
    now: &'a Shape,
    next: &'a Shape,
    is_fading: bool,
    fade_from: f32,
    fade_step: f32,
}

impl Part<'_> {
    /// How much of `next` is heard at a step of the cell.
    #[inline(always)]
    fn faded(&self, step: f32) -> f32 {
        self.fade_from + self.fade_step * step
    }

    #[inline(always)]
    fn fade(&self, now: &mut [f32], next: &[f32]) {
        for ((a, b), step) in now.iter_mut().zip(next).zip(&STEPS[self.at..]) {
            *a += self.faded(*step) * (b - *a);
        }
    }
}

/// How fast the bands of a space die away.
struct Bands {
    /// Nepers in each second: below the low corner, in the middle, above the high corner.
    rates: [f64; 3],
    /// Of the corners, warped for the sample rate.
    corners: [f64; 2],
}

impl Bands {
    fn new(space: &Space, v: &[f64], rate: f64) -> Self {
        let [at_40, at_100] = space.high;
        let damping = v[knob::DAMPING];
        let high = if damping <= 40. {
            at_40.powf(damping / 40.)
        } else {
            at_40 * (at_100 / at_40).powf((damping - 40.) / 60.)
        };
        let low = space.low * v[knob::LOW_DECAY] * 0.01;
        let nepers = |share: f64| 3. * LN_10 / (v[knob::DECAY] * share);
        Self {
            rates: [low, 1., high].map(nepers),
            corners: [knob::LOW_DECAY_HZ, knob::DAMPING_HZ].map(|i| warped(v[i], rate)),
        }
    }

    /// The loss of a way of this many seconds, and two first-order shelves that make it right
    /// for the lows and the highs. Each has half of its decibels at its corner.
    fn shelves(&self, seconds: f64) -> (f64, [f64; 3], [f64; 3]) {
        let [low, middle, high] = self.rates;
        let [low, high] = [low, high].map(|it| ((middle - it) * seconds).exp());
        // Much less, and what is left in the filter itself would not die away for minutes.
        let high = high.max(1e-4);
        let [k, root] = [self.corners[0], low.sqrt()];
        let unit = 1. + k / root;
        let low = [1. + root * k, root * k - 1., k / root - 1.].map(|x| x / unit);
        let [k, root] = [self.corners[1], high.sqrt()];
        let unit = 1. + root * k;
        let high = [high + root * k, root * k - high, root * k - 1.].map(|x| x / unit);
        ((-middle * seconds).exp(), low, high)
    }
}

/// What the knobs make of the lines.
struct Tail {
    /// Seconds.
    lines: [f64; LINES],
    /// The loss of each line, then its two shelves.
    shelves: [(f64, [f64; 3], [f64; 3]); LINES],
    /// How far Modulation moves the reading points, in samples.
    depth: [f64; LINES],
}

impl Tail {
    fn new(space: &Space, size: f64, bands: &Bands, v: &[f64], rate: f64) -> Self {
        let lines = space.lines(size, rate).map(|it| it as f64 / rate);
        // Up to 30 % only against ringing, above it a chorus. A long decay in a small space
        // needs more moving lines, because its resonances lie further apart.
        let amount = v[knob::MODULATION] * 0.01;
        let near = 0.00017 * rate * (amount / 0.3).min(1.);
        let more = (WIDEST * rate - near) * ((amount - 0.3) / 0.7).max(0.);
        let sparse = (v[knob::DECAY] * 0.15 / lines.iter().sum::<f64>() - 0.5).clamp(0., 1.);
        Self {
            shelves: lines.map(|seconds| bands.shelves(seconds)),
            depth: from_fn(|i| near * if i % 4 == 1 { 1. } else { sparse } + more),
            lines,
        }
    }

    /// For the tank. The matrix leaves a factor of 4.
    fn loss(&self) -> Loss {
        let mut loss: Loss = [0.; _];
        for (i, (middle, low, high)) in self.shelves.iter().enumerate() {
            let gain = middle * 0.25;
            for (k, x) in [low[0] * gain, low[1] * gain, low[2]]
                .iter()
                .chain(high)
                .enumerate()
            {
                loss[k * LINES + i] = *x as f32;
            }
        }
        loss
    }

    /// The gain in front of the tank. Size and Type do not change the level, and Decay only
    /// half as much as it would.
    fn input(&self, decay: f64) -> f64 {
        let mean = self.lines.iter().sum::<f64>() / LINES as f64;
        (half_energy(decay) / tail_energy(mean, decay)).sqrt()
    }
}

/// The energy of a tail whose lines take `mean` seconds, for the energy that goes in.
fn tail_energy(mean: f64, decay: f64) -> f64 {
    1. / -(-6. * LN_10 * mean / decay).exp_m1()
}

/// The energy of every tail. It is 1 at the default of Decay.
fn half_energy(decay: f64) -> f64 {
    let hall = 0.0757;
    (tail_energy(hall, decay) / tail_energy(hall, 2.4)).sqrt()
}

/// What Distance makes of the first sound and of the tail: from near to far with the same
/// energy.
fn near_and_far(space: &Space, distance: f64) -> [f64; 2] {
    let (far, near) = (distance * FRAC_PI_2).sin_cos();
    let unit = 1.03 / (space.first_energy() * near * near + far * far).sqrt();
    [near * unit, far * unit]
}

/// In seconds. A note that does not fit is halved, so it stays on the beat.
fn pre_delay(v: &[f64], bpm: f64) -> f64 {
    if v[knob::SYNC] == 0. {
        return v[knob::PRE_DELAY] * 0.001;
    }
    let mut seconds = beats(v[knob::NOTE] as usize) * 60. / bpm;
    while seconds > LONGEST_PRE_DELAY {
        seconds /= 2.;
    }
    seconds
}

/// A trapezoidal state variable filter with 12 dB for each octave.
fn cut(hz: f64, rate: f64) -> [f32; 3] {
    let g = warped(hz, rate);
    let a = 1. / (1. + g * (g + SQRT_2));
    [a, a * g, a * g * g].map(|x| x as f32)
}

fn warped(hz: f64, rate: f64) -> f64 {
    (PI * (hz / rate).min(0.48)).tan()
}

pub(super) struct Reverb {
    rate: f64,
    /// Of the last settings. NaN before the first.
    values: [f64; knob::COUNT],
    pre: [Ring; 2],
    early: Early,
    diffusion: Diffusion,
    tank: Tank,
    ducker: Ducker,
    /// What Distance makes of the first sound and of the tail, then Width, Dry and Wet.
    levels: Glide<5>,
    cuts: Glide<6>,
    /// Two states of each channel for each cut.
    cut_states: [[[f32; 2]; 2]; 2],

    /// Type, Size and the samples of Pre-Delay that are wanted, and those of `next`.
    wanted: (usize, f64, usize),
    taken: (usize, f64, usize),
    now: Shape,
    next: Shape,
    /// Cells since the change began.
    fading: Option<usize>,
    fade_cells: usize,

    /// Whether Freeze holds the tail.
    is_held: bool,
    was_playing: bool,

    /// The cell that is being worked on. `None` after a reset.
    cell: Option<i64>,
    /// Everything before this frame is forgotten.
    origin: i64,
    /// The loudest sample that came in during this cell, and that rang.
    loudest: f32,
    ringing: f32,
    /// Cells in a row without a sound.
    still: usize,
    /// Cells since input above SILENCE, or `usize::MAX` if none has come in.
    since_input: usize,
    /// Both sides before Wet, for a window.
    wet: Stereo,
}

impl Reverb {
    pub fn new(rate: f64) -> Self {
        let longest = |of: &dyn Fn(&Shape) -> usize| {
            let shapes = SPACES
                .iter()
                .map(|space| of(&space.shape(LARGEST, 0, rate)));
            shapes.max().unwrap_or_default() as f64
        };
        let most = |of: &[usize]| of.iter().copied().max().unwrap_or_default();
        let shape = SPACES[0].shape(1., 0, rate);
        Self {
            rate,
            values: [f64::NAN; knob::COUNT],
            pre: from_fn(|_| Ring::new(LONGEST_PRE_DELAY * rate)),
            early: Early::new(
                longest(&|it| most(it.taps.as_flattened().as_flattened())),
                rate,
            ),
            diffusion: Diffusion::new(from_fn(|i| longest(&|it| most(&it.stages[i]))), rate),
            tank: Tank::new(longest(&|it| most(&it.lines)), rate),
            ducker: Default::default(),
            levels: Default::default(),
            cuts: Default::default(),
            cut_states: Default::default(),
            wanted: (0, 1., 0),
            taken: (0, 1., 0),
            now: shape,
            next: shape,
            fading: None,
            fade_cells: (MOVE * rate / CELL as f64).ceil() as usize,
            is_held: false,
            was_playing: false,
            cell: None,
            origin: 0,
            loudest: 0.,
            ringing: 0.,
            still: 0,
            since_input: usize::MAX,
            wet: [[0.; CELL]; 2],
        }
    }

    fn begin_cell(&mut self, clock: i64) {
        let cell = clock / CELL as i64;
        if self.cell.is_none() {
            // Nothing sounds yet, so everything can be where it is wanted at once.
            self.origin = clock;
            self.taken = self.wanted;
            self.next = self.wanted_shape();
            self.now = self.next;
            self.fading = None;
            self.early.reset();
            self.diffusion.reset();
            self.tank.reset();
            self.levels.finish();
            self.cuts.finish();
            self.ducker = Default::default();
        }
        self.cell = Some(cell);
        if let Some(done) = &mut self.fading {
            *done += 1;
            if *done == self.fade_cells {
                self.now = self.next;
                self.fading = None;
            }
        }
        if self.fading.is_none() && self.taken != self.wanted {
            self.taken = self.wanted;
            self.next = self.wanted_shape();
            self.fading = (self.next != self.now).then_some(0);
        }
        self.early.begin_cell();
        self.diffusion
            .begin_cell(self.now.has_chirp || self.next.has_chirp);
        self.tank.begin_cell(clock as usize, self.rate);
        let [most, release] = [knob::DUCKING, knob::DUCKING_RELEASE].map(|i| self.values[i]);
        self.ducker
            .begin_cell(self.loudest, most, release * 0.001, self.rate);
        self.levels.begin_cell();
        self.cuts.begin_cell();
        for x in self.cut_states.as_flattened_mut().as_flattened_mut() {
            *x = if x.abs() < 1e-15 { 0. } else { *x };
        }
        (self.loudest, self.ringing) = (0., 0.);
    }

    fn wanted_shape(&self) -> Shape {
        let (space, size, pre_delay) = self.wanted;
        SPACES[space].shape(size, pre_delay, self.rate)
    }

    /// Whether something is in the tank that can be heard. Only between two cells.
    fn rings(&self) -> bool {
        self.cell.is_some_and(|cell| {
            let clock = (cell + 1) * CELL as i64;
            let age = clock - self.origin;
            self.tank.rings(
                clock as usize,
                age as usize,
                &self.now.lines,
                &self.next.lines,
            )
        })
    }

    /// The longest way through the device, in frames.
    fn longest_way(&self) -> usize {
        let longest = |now: &[usize], next: &[usize]| {
            let next = if self.fading.is_some() { next } else { &[] };
            now.iter().chain(next).copied().max().unwrap_or_default()
        };
        let stages: usize = self
            .now
            .stages
            .iter()
            .zip(&self.next.stages)
            .map(|(now, next)| longest(now, next))
            .sum();
        let taps = longest(
            self.now.taps.as_flattened().as_flattened(),
            self.next.taps.as_flattened().as_flattened(),
        );
        let pre = self
            .now
            .pre_delay
            .max(self.next.pre_delay)
            .max(self.wanted.2);
        pre + taps.max(stages + longest(&self.now.lines, &self.next.lines)) + 4 * CELL
    }

    /// The first sound and the tail in place of the dry one.
    #[inline(always)]
    fn mix(&mut self, early: &Stereo, late: &Stereo, at: usize, l: &mut [f32], r: &mut [f32]) {
        let n = l.len();
        let steps = &STEPS[at..at + n];
        let [mut low, mut high] = self.cut_states;
        let (first, tail) = (self.ducker.first, self.ducker.tail);
        for t in 0..n {
            let [near, far, width, dry, wet] = from_fn(|k| self.levels.at(k, steps[t]));
            let k: [f32; 6] = from_fn(|k| self.cuts.at(k, steps[t]));
            let (near, far) = (near * first.at(steps[t]), far * tail.at(steps[t]));
            let mut y: [f32; 2] = from_fn(|c| near * early[c][t] + far * late[c][t]);
            for (y, state) in y.iter_mut().zip(&mut low) {
                let (band, below) = turn(state, *y, &k[..3]);
                *y -= SQRT_2 as f32 * band + below;
            }
            for (y, state) in y.iter_mut().zip(&mut high) {
                *y = turn(state, *y, &k[3..]).1;
            }
            let middle = 0.5 * (y[0] + y[1]);
            let side = 0.5 * (y[0] - y[1]) * width;
            let space = [middle + side, middle - side];
            [self.wet[0][t], self.wet[1][t]] = space;
            l[t] = dry * l[t] + wet * space[0];
            r[t] = dry * r[t] + wet * space[1];
        }
        self.cut_states = [low, high];
    }
}

/// One step of a state variable filter: what is around its corner, and what is below.
#[inline(always)]
fn turn([a, b]: &mut [f32; 2], x: f32, k: &[f32]) -> (f32, f32) {
    let rest = x - *b;
    let band = k[0] * *a + k[1] * rest;
    let below = *b + k[1] * *a + k[2] * rest;
    (*a, *b) = (2. * band - *a, 2. * below - *b);
    (band, below)
}

impl Dsp for Reverb {
    const CELL: usize = CELL;

    fn configure(&mut self, v: &[f64], s: Settings) {
        let cells = |seconds: f64| match s.glide {
            0 => 0,
            _ => (seconds * s.rate / CELL as f64).ceil() as usize,
        };
        let (quick, slow) = (cells(FADE), cells(SLOW_FADE));
        let old = std::mem::replace(&mut self.values, from_fn(|i| v[i]));
        let has_changed = |knobs: &[usize]| s.glide == 0 || knobs.iter().any(|i| old[*i] != v[*i]);
        let share = |i: usize| v[i] * 0.01;

        // Only turning the switch on begins a hold, and only of something that rings: an empty
        // tank would stay empty, and the song would have no tail.
        let was_held = self.is_held;
        let has_stopped = self.was_playing && !s.playing;
        self.is_held &= v[knob::FREEZE] != 0. && !has_stopped;
        self.is_held |= v[knob::FREEZE] != 0. && old[knob::FREEZE] == 0. && self.rings();
        self.was_playing = s.playing;
        // To move the lines would cost a part of the tail that never comes back.
        let (kind, size) = match self.is_held {
            true => (self.wanted.0, self.wanted.1),
            false => (v[knob::TYPE] as usize, share(knob::SIZE)),
        };
        let space = &SPACES[kind];
        self.wanted = (kind, size, (pre_delay(v, s.bpm) * s.rate) as usize);

        let space_knobs = [knob::TYPE, knob::SIZE];
        let tail_knobs = [
            knob::DECAY,
            knob::DAMPING,
            knob::MODULATION,
            knob::LOW_DECAY,
            knob::LOW_DECAY_HZ,
            knob::DAMPING_HZ,
        ];
        if was_held != self.is_held || has_changed(&space_knobs) || has_changed(&tail_knobs) {
            let bands = Bands::new(space, v, s.rate);
            let tail = Tail::new(space, size, &bands, v, s.rate);
            let (_, low, high) = bands.shelves(space.arrives * size / 1000.);
            let shelves = from_fn(|k| if k < 3 { low[k] } else { high[k - 3] } as f32);
            self.early.shelves.set(shelves, quick);
            let (loss, input, depth, turning) = match self.is_held {
                true => (NO_LOSS, 0., [0.; LINES], 1.),
                false => (tail.loss(), tail.input(v[knob::DECAY]), tail.depth, 0.),
            };
            self.tank.loss.set(loss, quick);
            self.tank.input.set([input as f32], quick);
            self.tank.depth.set(depth.map(|x| x as f32), slow);
            self.tank.turning.set([turning], slow);
        }
        let climbs = if self.is_held {
            0.
        } else {
            share(knob::SHIMMER)
        };
        self.tank.shimmer.share.set([climbs as f32], quick);

        let [cos, sin] = diffusion::mixes(share(knob::DIFFUSION));
        self.diffusion.angle.set([cos as f32, sin as f32], quick);
        let smear = 0.5 * share(knob::DIFFUSION);
        self.early.smear_factor.set([smear as f32], quick);

        let [near, far] = near_and_far(space, share(knob::DISTANCE));
        let [width, dry, wet] = [knob::WIDTH, knob::DRY, knob::WET].map(share);
        let levels = [near, far, width, dry, wet];
        self.levels.set(levels.map(|x| x as f32), quick);
        if has_changed(&[knob::LOW_CUT, knob::HIGH_CUT]) {
            let [low, high] = [knob::LOW_CUT, knob::HIGH_CUT].map(|i| cut(v[i], s.rate));
            let cuts = from_fn(|k| if k < 3 { low[k] } else { high[k - 3] });
            self.cuts.set(cuts, quick);
        }
    }

    fn listens_to_tempo(&self, v: &[f64]) -> bool {
        v[knob::SYNC] != 0.
    }

    fn listens_to_transport(&self, v: &[f64]) -> bool {
        v[knob::FREEZE] != 0.
    }

    fn tick(&mut self, _: Frame) -> Frame {
        unreachable!("it works in cells")
    }

    fn run(&mut self, clock: i64, l: &mut [f32], r: &mut [f32]) {
        if self.cell != Some(clock / CELL as i64) {
            self.begin_cell(clock);
        }
        let n = l.len();
        let at = (clock % CELL as i64) as usize;
        let cells = self.fade_cells as f32;
        let (now, next) = (self.now, self.next);
        let part = Part {
            clock: clock as usize,
            at,
            frames: n,
            age: (clock - self.origin) as usize,
            now: &now,
            next: &next,
            is_fading: self.fading.is_some(),
            fade_from: self.fading.unwrap_or_default() as f32 / cells,
            fade_step: 1. / (cells * CELL as f32),
        };
        self.loudest = self.loudest.max(crate::peak(l)).max(crate::peak(r));
        if self.loudest > SILENCE {
            self.since_input = 0;
        } else if at + n == CELL {
            self.since_input = self.since_input.saturating_add(1);
        }
        let mut sound: Stereo = [[0.; CELL]; 2];
        for ((ring, sound), dry) in self.pre.iter_mut().zip(&mut sound).zip([&*l, &*r]) {
            let sound = &mut sound[..n];
            ring.put(part.clock, dry);
            ring.get(part.clock, now.pre_delay, part.age, sound);
            if part.is_fading && now.pre_delay != next.pre_delay {
                let mut other = [0.; CELL];
                ring.get(part.clock, next.pre_delay, part.age, &mut other[..n]);
                part.fade(sound, &other);
            }
        }
        self.early.listen(&sound, &part);
        let lines = self.diffusion.run(&sound, &part);
        let wash = match now.wash + next.wash {
            0. => [[0.; CELL]; 2],
            _ => tank::sum(&lines, n),
        };
        let early = self.early.run(&wash, &part);
        let late = self.tank.run(&lines, &part);
        self.mix(&early, &late, at, l, r);

        if self.loudest == 0. {
            for sound in early.iter().chain(&late) {
                self.ringing = self.ringing.max(crate::peak(&sound[..n]));
            }
        }
        if at + n == CELL {
            let is_still = self.loudest == 0. && self.ringing < SILENCE;
            self.still = if is_still { self.still + 1 } else { 0 };
        }
    }

    fn picture(&self, i: usize, _: &[f32], _: &[f32]) -> [f32; 2] {
        self.wet.map(|side| side[i])
    }

    fn has_pending_echo(&self) -> bool {
        self.since_input != usize::MAX && self.since_input < self.longest_way().div_ceil(CELL)
    }

    /// Everything before is forgotten at once, without touching the memory.
    fn reset(&mut self) {
        self.cell = None;
        self.cut_states = Default::default();
        self.still = 0;
        self.since_input = usize::MAX;
        self.loudest = 0.;
        self.is_held = false;
    }

    fn seen(&mut self) -> Seen {
        Seen {
            reduction: self.ducker.reduction as f32,
            ..Seen::default()
        }
    }

    fn is_held(&self) -> bool {
        self.is_held
    }

    fn at_rest(&self) -> bool {
        !self.is_held
            && self.still * CELL > self.longest_way()
            && self.fading.is_none()
            && self.taken == self.wanted
            && self.tank.is_steady()
            && self.levels.is_done()
    }
}

#[cfg(test)]
mod tests;
