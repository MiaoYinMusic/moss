//! Where the walls of a Delay stand: the times, the levels and the corners of its echoes, and how
//! loud an echo is whose wall a hand has pulled to a height.

use super::*;
use moss_effects::{Echo, delay_echoes, delay_times};

/// Where the sound itself stands, and 0 on the ruler.
pub(super) const START: f64 = 218.;
/// The ruler goes up to here when the hand lets go.
pub(super) const REST: f64 = 750.;
/// Behind it nothing is drawn.
pub(super) const EDGE: f64 = 785.;
/// The ground of the only lane, and of the right one.
const GROUND: f64 = 181.;

/// So many rounds of a held loop are drawn at most. Of a shorter one only each second or third.
const MOST_ROUNDS: usize = 48;

/// What the walls are made of, without what does not move them.
const MADE_OF: [u16; 16] = [
    SYNC, NOTE, TIME, FEEDBACK, PING_PONG, OFFSET, LOW_CUT, HIGH_CUT, WET, CHARACTER, DIFFUSION,
    DUAL, RIGHT_NOTE, RIGHT_TIME, WIDTH, INPUT,
];

pub(super) fn decibels(level: f64) -> f64 {
    20. * level.log10()
}

/// An echo that a side has of its own, and not because Width lets it across.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Own {
    pub ms: f64,
    /// So often it has come through Feedback.
    pub passes: usize,
    pub gain_db: f64,
    pub low_hz: f64,
    pub high_hz: f64,
}

pub(super) struct Walls {
    /// All numbers that they are made of.
    pub of: Vec<f64>,
    values: BTreeMap<u16, f64>,
    bpm: f64,
    /// Of both sides, in milliseconds.
    pub times: [f64; 2],
    /// One if both sides are the same.
    pub lanes: u8,
    /// The length of the ruler.
    pub span_ms: f64,
    pub echoes: Vec<Echo>,
    /// The falling line of each side goes over these.
    pub own: [Vec<Own>; 2],
    /// What the engine makes of the sound with each pass, apart from how loud it is.
    passes: Vec<Echo>,
    /// Freeze holds both loops, and nothing of them gets lost any more.
    pub is_held: bool,
}

impl Walls {
    /// What [`Self::new`] makes the same walls of.
    pub fn of(values: &BTreeMap<u16, f64>, bpm: f64) -> Vec<f64> {
        let tempo = if values[&SYNC] != 0. { bpm } else { 0. };
        (MADE_OF.iter().map(|id| values[id]))
            .chain([tempo])
            .collect()
    }

    pub fn new(values: &BTreeMap<u16, f64>, bpm: f64) -> Self {
        let value = |id| values[&id];
        let times = delay_times(&value, bpm);
        let echoes = delay_echoes(&value, bpm);
        // From side to side and always as loud, the engine names each pass once.
        let passes = |id| match id {
            PING_PONG => 1.,
            FEEDBACK | WET | WIDTH | INPUT => 100.,
            _ => value(id),
        };
        let passes = delay_echoes(&passes, bpm);
        let mut walls = Self {
            of: Self::of(values, bpm),
            values: values.clone(),
            bpm,
            times,
            lanes: 1,
            span_ms: 0.,
            echoes,
            own: [Vec::new(), Vec::new()],
            passes,
            is_held: false,
        };
        if walls.has_two_sides() && value(WIDTH) != 0. {
            walls.lanes = 2;
        }
        walls.own = [0, 1].map(|side| walls.own_of(side));
        walls.span_ms = walls.span();
        walls
    }

    /// The same numbers while Freeze holds the sound: it goes around, always as loud as its first
    /// echo, up to the end of the stage.
    pub fn held(values: &BTreeMap<u16, f64>, bpm: f64) -> Self {
        let mut walls = Self::new(values, bpm);
        walls.is_held = true;
        walls.own = [0, 1].map(|side| walls.rounds_of(side));
        walls.echoes = walls.loops();
        walls
    }

    pub fn value(&self, id: u16) -> f64 {
        self.values[&id]
    }

    /// The same with another number.
    #[cfg(test)]
    pub fn with(&self, id: u16, value: f64) -> Self {
        let mut values = self.values.clone();
        values.insert(id, value);
        Self::new(&values, self.bpm)
    }

    /// The times that [`Self::with`] gives, without the echoes.
    pub fn times_with(&self, id: u16, value: f64) -> [f64; 2] {
        delay_times(
            &|other| {
                if other == id {
                    value
                } else {
                    self.value(other)
                }
            },
            self.bpm,
        )
    }

    pub fn is_synced(&self) -> bool {
        self.value(SYNC) != 0.
    }

    pub fn is_ping_pong(&self) -> bool {
        self.value(PING_PONG) != 0.
    }

    fn has_two_sides(&self) -> bool {
        self.is_ping_pong() || self.times[0] != self.times[1]
    }

    /// How much of its own echoes each side hears.
    pub fn share(&self) -> f64 {
        match self.has_two_sides() {
            true => 0.5 + 0.005 * self.value(WIDTH),
            false => 1.,
        }
    }

    /// Of the first echo of each side, in decibels.
    pub fn first_db(&self) -> f64 {
        decibels(self.value(INPUT) * self.value(WET) * 0.0001 * self.share())
    }

    /// From one echo of a side to its next one, in milliseconds and in passes.
    pub fn round(&self, side: usize) -> (f64, usize) {
        match self.is_ping_pong() {
            true => (self.times[0] + self.times[1], 2),
            false => (self.times[side], 1),
        }
    }

    /// When the first echo of each side comes.
    pub fn first(&self) -> [f64; 2] {
        let [left, right] = self.times;
        [
            left,
            if self.is_ping_pong() {
                left + right
            } else {
                right
            },
        ]
    }

    /// An echo that a side has of its own after so many passes, also one that is too quiet to be
    /// heard. In Ping-Pong the even passes are on the left.
    pub fn after(&self, side: usize, passes: usize) -> Own {
        let (ms, each) = self.round(side);
        let back = self.value(FEEDBACK) * 0.01;
        let ms = self.first()[side] + (passes / each) as f64 * ms;
        let lost = if self.is_held { 0 } else { passes };
        let pass = &self.passes[lost.min(self.passes.len() - 1)];
        Own {
            ms,
            passes,
            gain_db: self.first_db() + decibels(back.powi(lost as i32)),
            low_hz: pass.low_hz,
            high_hz: pass.high_hz,
        }
    }

    /// The first pass that comes on this side.
    fn first_pass(&self, side: usize) -> usize {
        if self.is_ping_pong() { side } else { 0 }
    }

    fn own_of(&self, side: usize) -> Vec<Own> {
        let heard = self.echoes.iter().rev().find(|echo| echo.side == side);
        let end = heard.map_or(0., |echo| echo.ms + 1e-6);
        (self.first_pass(side)..self.passes.len())
            .step_by(self.round(side).1)
            .map(|passes| self.after(side, passes))
            .take_while(|own| own.ms <= end && own.gain_db > -60.)
            .collect()
    }

    /// The last moment that the stage shows.
    pub fn end_ms(&self) -> f64 {
        self.span_ms * (EDGE - START) / (REST - START)
    }

    /// The echoes of a held loop on its own side, and one more behind the edge for the line.
    fn rounds_of(&self, side: usize) -> Vec<Own> {
        let (ms, each) = self.round(side);
        let count = ((self.end_ms() - self.first()[side]) / ms).ceil().max(0.) as usize;
        let step = count.div_ceil(MOST_ROUNDS).max(1);
        let rounds = (0..=count.next_multiple_of(step)).step_by(step);
        let own = rounds.map(|round| self.after(side, self.first_pass(side) + round * each));
        own.filter(|own| own.gain_db > -60.).collect()
    }

    /// Those, and what Width lets across of them.
    fn loops(&self) -> Vec<Echo> {
        let share = self.share();
        let across = decibels((1. - share) / share);
        let mut all = Vec::new();
        for (side, own) in self.own.iter().enumerate() {
            for own in own {
                let echo = Echo {
                    ms: own.ms,
                    side,
                    gain_db: own.gain_db,
                    ..self.passes[0]
                };
                let other = Echo {
                    side: 1 - side,
                    gain_db: own.gain_db + across,
                    ..echo
                };
                let is_seen = other.gain_db > -60. && !self.is_own(&other);
                all.extend([echo].into_iter().chain(is_seen.then_some(other)));
            }
        }
        all.sort_by(|a, b| a.ms.total_cmp(&b.ms));
        all
    }

    /// Whether the side has this echo of its own. The others are what Width lets across.
    pub fn is_own(&self, echo: &Echo) -> bool {
        let mut own = self.own[echo.side].iter();
        own.any(|own| (own.ms - echo.ms).abs() < 1e-6)
    }

    /// The first length of the ruler in which all echoes have room, and the second one of the left
    /// side also if it is not heard, because the grip of Feedback stands there.
    fn span(&self) -> f64 {
        const NOTES: [f64; 21] = [
            0.03125, 0.0625, 0.125, 0.25, 0.5, 0.75, 1., 1.25, 1.5, 2., 2.5, 3., 4., 5., 6., 7.,
            8., 10., 12., 14., 16.,
        ];
        const MS: [f64; 28] = [
            5., 10., 20., 30., 40., 50., 75., 100., 150., 200., 250., 300., 400., 500., 750.,
            1000., 1500., 2000., 2500., 3000., 4000., 5000., 6000., 8000., 10_000., 12_000.,
            15_000., 20_000.,
        ];
        let [left, right] = self.first();
        let second = if self.is_ping_pong() {
            right
        } else {
            2. * left
        };
        let last = self.echoes.last().map_or(0., |echo| echo.ms);
        let needed = 1.075 * last.max(second).max(right);
        let fitting = |all: &[f64], unit: f64| {
            let fits = all.iter().map(|length| length * unit);
            let longest = fits.clone().next_back();
            fits.clone().find(|length| *length >= needed).or(longest)
        };
        let whole = 240_000. / self.bpm;
        let span = match self.is_synced() {
            true => fitting(&NOTES, whole),
            false => fitting(&MS, 1.),
        };
        span.expect("both lists have a length")
    }
}

/// How the stage shows them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct View {
    /// Points for a millisecond.
    pub speed: f64,
    /// 0 with one lane, 1 with two, and on the way from one to the other between them.
    pub split: f64,
}

impl View {
    pub fn new(span_ms: f64, lanes: f64) -> Self {
        Self {
            speed: (REST - START) / span_ms,
            split: lanes - 1.,
        }
    }

    pub fn x(&self, ms: f64) -> f64 {
        START + ms * self.speed
    }

    /// The ground of a side.
    pub fn floor(&self, side: usize) -> f64 {
        match side {
            0 => GROUND - 64. * self.split,
            _ => GROUND,
        }
    }

    /// The points from silence up to full.
    pub fn height(&self) -> f64 {
        88. - 40. * self.split
    }

    /// How much higher 20 kHz stand than 20 Hz, for an echo at full level.
    pub fn back(&self) -> f64 {
        26. - 12. * self.split
    }

    /// How far to the right of 20 Hz they stand.
    pub fn lean(&self, walls: &Walls) -> f64 {
        let [left, right] = walls.times;
        let between = if walls.is_ping_pong() {
            left + right
        } else {
            left.min(right)
        };
        (0.9 * between * self.speed)
            .max(5.)
            .min(34. - 6. * self.split)
    }

    /// The sides that have a floor of their own.
    pub fn floors(&self) -> &'static [usize] {
        if self.split == 0. { &[0] } else { &[0, 1] }
    }

    /// The sides whose echoes one sees. Where both sound the same, one lane says it, and where not,
    /// both are there also before the lanes begin to part.
    pub fn sides(&self, walls: &Walls) -> &'static [usize] {
        if walls.lanes == 2 {
            &[0, 1]
        } else {
            self.floors()
        }
    }

    pub fn outline(&self, lean: f64, [low_hz, high_hz]: [f64; 2]) -> Outline {
        let count = match lean {
            lean if lean > 24. => 24,
            lean if lean >= 12. => 12,
            _ => 6,
        };
        let point = |n: i32| {
            let depth = f64::from(n) / f64::from(count - 1);
            let hz = 20. * 1000_f64.powf(depth);
            let low = if low_hz > 20. {
                (low_hz / hz).powi(4)
            } else {
                0.
            };
            let high = if high_hz < 20_000. {
                (hz / high_hz).powi(4)
            } else {
                0.
            };
            (depth, 10. * ((1. + low) * (1. + high)).log10())
        };
        Outline {
            height: self.height(),
            back: self.back(),
            points: (0..count).map(point).collect(),
        }
    }
}

/// How high the wall of an echo stands above its ground at each frequency, for every level of it.
#[derive(Clone, Debug)]
pub(super) struct Outline {
    height: f64,
    back: f64,
    /// From 20 Hz in front to 20 kHz behind: how deep, from 0 to 1, and how many decibels the
    /// cuts and the machine have taken there.
    points: Vec<(f64, f64)>,
}

/// From silence, at −60 dB, to full.
fn unit(gain_db: f64) -> f64 {
    (1. + gain_db / 60.).clamp(0., 1.)
}

impl Outline {
    /// How deep each point is, where the ground is there, and how high the wall, both counted from
    /// the ground in front.
    pub fn of(&self, gain_db: f64) -> impl Iterator<Item = (f64, f64, f64)> {
        let back = self.back * unit(gain_db);
        self.points.iter().map(move |&(depth, lost)| {
            let wall = self.height * unit(gain_db - lost);
            (depth, back * depth, wall)
        })
    }

    /// Its highest point: how deep, and how high above the ground in front.
    pub fn top(&self, gain_db: f64) -> (f64, f64) {
        let points = self
            .of(gain_db)
            .map(|(depth, ground, wall)| (depth, ground + wall));
        points.fold(
            (0., 0.),
            |top, point| if point.1 > top.1 { point } else { top },
        )
    }

    /// The same height, and above full level it goes on, so that a hand can, too.
    pub fn rise(&self, gain_db: f64) -> f64 {
        let level = 1. + gain_db / 60.;
        let rise = |&(depth, lost): &(f64, f64)| {
            self.back * depth * level + self.height * (level - lost / 60.).max(0.)
        };
        self.points.iter().map(rise).fold(0., f64::max)
    }

    /// The level of an echo whose highest point is there: what [`Self::rise`] is the height of.
    /// As it gets louder, the first point that comes up to `rise` says it, and that can be
    /// another one than the highest at the press.
    pub fn level_at(&self, rise: f64) -> f64 {
        let level = |&(depth, lost): &(f64, f64)| {
            let ground = self.back * depth;
            let alone = if ground > 0. {
                rise / ground
            } else {
                f64::INFINITY
            };
            alone.min((rise + self.height * lost / 60.) / (self.height + ground))
        };
        60. * (self.points.iter().map(level).fold(f64::INFINITY, f64::min) - 1.)
    }
}

/// A mark on the ruler.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Mark {
    pub ms: f64,
    pub says: String,
    pub is_main: bool,
}

/// The marks of a ruler that is so long, from 0 on. `bar` is the length of a bar in quarters. Free
/// of the song it has round numbers of milliseconds.
pub(super) fn ruler(walls: &Walls, view: View, bar: f64) -> Vec<Mark> {
    const MS: [f64; 15] = [
        1., 2., 5., 10., 20., 25., 50., 100., 200., 250., 500., 1000., 2000., 2500., 5000.,
    ];
    let end = (REST - START) / view.speed + 1e-3;
    let marks = |step: f64, from: f64, to: f64| {
        let all = (0..).map(move |n| from + f64::from(n) * step);
        all.take_while(move |ms| *ms <= end && *ms < to - 1e-6)
    };
    if !walls.is_synced() {
        let step = MS.into_iter().find(|step| end / step <= 9.);
        let step = step.unwrap_or(MS[14]);
        let says = |ms: f64| match ms {
            0. => "0".into(),
            _ if end >= 1000. => t!("{length} s", length = (ms / 10.).round() / 100.),
            _ => t!("{length} ms", length = ms),
        };
        let marks = marks(step, 0., f64::INFINITY).enumerate();
        let mark = marks.map(|(n, ms)| Mark {
            ms,
            says: says(ms),
            is_main: n % 2 == 0,
        });
        return mark.collect();
    }
    let quarter = 60_000. / walls.bpm;
    let bar = bar * quarter;
    let bars = end / bar;
    // Lines that stand too close say nothing.
    let step = match end >= bar {
        true if quarter * view.speed < 12. => bar,
        true => quarter,
        false => {
            let steps = (-4..=0).map(|n| quarter * 2_f64.powi(n));
            let mut steps = steps.filter(|step| end / step <= 9.);
            steps.next().unwrap_or(quarter)
        }
    };
    let says = |n: u32, ms: f64| {
        if n == 0 && ms == 0. {
            return "0".into();
        }
        let is_bar = (ms - f64::from(n) * bar).abs() < 1e-6;
        match is_bar {
            true if bars > 8. && n % 2 == 1 => String::new(),
            true => t!(n, "{n} bar" | "{n} bars"),
            false if n > 0 || bars >= 3. => String::new(),
            // In parts of a whole note.
            false => {
                let parts = (ms / quarter * 16.).round() as u32;
                let whole = 1 << parts.trailing_zeros().min(6);
                format!("{}/{}", parts / whole, 64 / whole)
            }
        }
    };
    let mark = |n: u32| {
        let from = f64::from(n) * bar;
        marks(step, from, from + bar).map(move |ms| (n, ms))
    };
    let all = (0..)
        .take_while(|n| f64::from(*n) * bar <= end)
        .flat_map(mark);
    all.map(|(n, ms)| Mark {
        ms,
        says: says(n, ms),
        is_main: (ms - f64::from(n) * bar).abs() < 1e-6,
    })
    .collect()
}
