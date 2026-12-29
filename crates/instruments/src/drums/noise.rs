//! Noise that goes through two filters: wires, a shell, a hand, and grains that fall on each
//! other.

use super::{
    body::LONGEST,
    chance::Chance,
    filter::{Filters, Pass, Shape, power},
    step::{FRAMES, Fall, Lane, Line, Slope, white},
};
use crate::db;
use moss_sound_kit::octaves;

#[derive(Clone, Copy, Debug)]
pub struct Band {
    pub pass: Pass,
    pub hertz: f64,
    pub quality: f64,
    pub gain: f64,
    /// To -60 dB.
    pub seconds: f64,
}

/// How loud it is before it falls.
#[derive(Clone, Copy, Debug)]
pub enum Course {
    /// At once.
    Falls,
    /// Comes within this time constant.
    Rises(f64),
    /// So many hands so many seconds apart. The first band is each of them, the last one with
    /// its full time, and the second begins with the last.
    Hands(usize, f64),
    /// Grains that hit each other: the time constants of their coming and of their energy.
    Grains(f64, f64),
}

#[derive(Debug)]
pub struct Hiss {
    pub bands: [Band; 2],
    pub course: Course,
    /// How wide it is, from 0 to 1.
    pub width: f64,
    /// How much of it moves with the body, from 0 to 1.
    pub follows: f64,
    /// How far the filters go with Tune, from 0 to 1.
    pub tunes: f64,
}

/// What knobs and the hit make of it in this step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HissAim {
    /// How many octaves the filters are higher.
    pub up: f64,
    /// The same from Tune.
    pub tune: f64,
    /// Times the seconds.
    pub decay: f64,
}

/// Hits of grains in a second. With fewer, two hits of a shaker would be too different. After
/// Perry Cook, Physically Informed Sonic Modeling (1997).
const COLLISIONS: f64 = 10_000.;
/// How long one of them sounds.
const COLLISION: f64 = 0.000_44;

/// A cloud of grains.
#[derive(Clone, Copy, Debug)]
pub struct Grains {
    state: u32,
    /// Between 0 and all numbers of a `u32`.
    chance: u32,
    level: f32,
    level_slope: f32,
    energy: Fall,
    energy_slope: Slope,
    rise: Rise,
}

impl Grains {
    pub fn new([rises, falls]: [f64; 2], waits: u32, state: u32, rate: f64) -> Self {
        let chance = COLLISIONS / rate;
        // On average as loud as one that stays at 1.
        let mean = chance * COLLISION * rate;
        Self {
            state,
            chance: (chance * 4_294_967_296.) as u32,
            level: 0.,
            level_slope: Slope::of_time_constant(COLLISION, rate).per_frame,
            energy: Fall {
                level: (1. / mean) as f32,
                waits,
            },
            energy_slope: Slope::of_time_constant(falls, rate),
            rise: Rise::new(0., rises, rate),
        }
    }

    pub fn aim(&mut self, falls: f64, decay: f64, rate: f64) {
        self.energy_slope = Slope::of_time_constant((falls * decay).min(LONGEST / 7.), rate);
    }

    pub fn render(&mut self) -> Lane {
        let (energy, rise) = (self.energy.next(self.energy_slope), self.rise.next());
        let mut out = [0.; FRAMES];
        for (i, out) in out.iter_mut().enumerate() {
            white(&mut self.state);
            let hits = if self.state < self.chance { 1. } else { 0. };
            self.level = self.level * self.level_slope + hits * energy.at(i) * rise.at(i);
            *out = self.level;
        }
        if self.level < 1e-20 {
            self.level = 0.;
        }
        out
    }

    pub fn most(&self) -> f32 {
        self.level.max(self.energy.level)
    }
}

/// Comes up to 1 with a time constant.
#[derive(Clone, Copy, Debug)]
pub struct Rise {
    missing: Fall,
    slope: Slope,
}

impl Rise {
    pub fn new(from: f64, time: f64, rate: f64) -> Self {
        let missing = if time > 0. { 1. - from } else { 0. };
        Self {
            missing: Fall {
                level: missing as f32,
                waits: 0,
            },
            slope: Slope::of_time_constant(time.max(1e-5), rate),
        }
    }

    pub fn next(&mut self) -> Line {
        let missing = self.missing.next(self.slope);
        if self.missing.level < 1e-20 {
            self.missing.level = 0.;
        }
        Line::new(1. - missing.at(0), 1. - missing.end())
    }
}

/// When a hand arrives, in frames, and how strong.
#[derive(Clone, Copy, Debug, Default)]
struct Hand {
    frame: u32,
    gain: f32,
}

pub struct Noise {
    hiss: &'static Hiss,
    states: [u32; 2],
    filters: Filters<4>,
    shape: Shape<4>,
    gains: [f32; 2],
    falls: [Fall; 2],
    slopes: [Slope; 2],
    rise: Rise,
    grains: Option<Grains>,
    /// Those that come, and the frame of the step.
    hands: [Hand; 4],
    frame: u32,
    quick: Slope,
}

impl Noise {
    pub fn new(hiss: &'static Hiss, chance: &Chance, waits: u32, rate: f64) -> Self {
        let rise = match hiss.course {
            Course::Rises(time) => time,
            _ => 0.,
        };
        let grains = match hiss.course {
            Course::Grains(rises, falls) => {
                Some(Grains::new([rises, falls], waits, chance.stream(3), rate))
            }
            _ => None,
        };
        let mut hands = [Hand::default(); 4];
        let mut falls = [Fall::new(waits); 2];
        if let Course::Hands(count, apart) = hiss.course {
            for (n, hand) in hands.iter_mut().enumerate().take(count) {
                let early = if n == 0 {
                    0.
                } else {
                    0.0015 * chance.swing(20 + n as u32)
                };
                *hand = Hand {
                    frame: ((n as f64 * apart + early) * rate) as u32,
                    gain: decibels_apart(2. * chance.swing(30 + n as u32)),
                };
            }
            let last = hands[count - 1].frame;
            falls = [Fall::new(last + waits), Fall::new(last + waits)];
            falls[0].level = 0.;
            falls[1].level = 0.;
        }
        Self {
            hiss,
            states: [1, 2].map(|n| chance.stream(n)),
            filters: Filters::default(),
            shape: Shape::default(),
            gains: [0.; 2],
            falls,
            slopes: Default::default(),
            rise: Rise::new(0., rise, rate),
            grains,
            hands,
            frame: 0,
            quick: Slope::new(0.03, rate),
        }
    }

    pub fn aim(&mut self, aim: &HissAim, rate: f64) {
        // As loud at each rate, where one hears it.
        let loud = (rate / 48000.).sqrt();
        let up = aim.up + aim.tune * self.hiss.tunes;
        for (n, band) in self.hiss.bands.iter().enumerate() {
            let hertz = band.hertz * octaves(up);
            for side in [0, 2] {
                self.shape
                    .set(side + n, band.pass, hertz, band.quality, rate);
            }
            // What is brighter must not be louder, and a band that goes up gets wider until it
            // comes to the end of the rate.
            let keep = match band.pass {
                Pass::High => 1.,
                pass => {
                    let through = |hertz| power(pass, hertz, band.quality, rate);
                    (through(band.hertz) / through(hertz)).sqrt()
                }
            };
            self.gains[n] = (band.gain * loud * keep) as f32;
            self.slopes[n] = Slope::new((band.seconds * aim.decay).min(LONGEST), rate);
        }
        if let (Some(grains), Course::Grains(_, falls)) = (&mut self.grains, self.hiss.course) {
            grains.aim(falls, aim.decay, rate);
        }
    }

    /// `body` is what moves the wires. Adds the middle and gives the side.
    pub fn render(&mut self, body: &Lane, gain: Line, middle: &mut Lane, side: &mut Lane) {
        let mut levels = [[0.; FRAMES]; 2];
        if let Course::Hands(count, _) = self.hiss.course {
            self.clap(count, &mut levels);
        } else if let Some(grains) = &mut self.grains {
            levels = [grains.render(); 2];
        } else {
            let rise = self.rise.next();
            for n in 0..2 {
                let fall = self.falls[n].next(self.slopes[n]);
                for (i, level) in levels[n].iter_mut().enumerate() {
                    *level = fall.at(i) * rise.at(i);
                }
            }
        }
        let [still, moves] = [1. - self.hiss.follows as f32, self.hiss.follows as f32];
        let ([a, b], wide) = (self.gains, self.hiss.width as f32);
        for i in 0..FRAMES {
            let [m, s] = [0, 1].map(|n| white(&mut self.states[n]));
            let s = s * wide;
            let y = self.filters.next(&self.shape, [m, m, s, s]);
            let moved = (still + moves * (2. * body[i].abs()).min(1.)) * gain.at(i);
            let (a, b) = (levels[0][i] * a * moved, levels[1][i] * b * moved);
            middle[i] += y[0] * a + y[1] * b;
            side[i] += y[2] * a + y[3] * b;
        }
        self.filters.settle();
        self.frame = self.frame.saturating_add(FRAMES as u32);
    }

    fn clap(&mut self, count: usize, levels: &mut [Lane; 2]) {
        let last = self.hands[count - 1];
        for i in 0..FRAMES {
            let now = self.frame + i as u32;
            for hand in &self.hands[..count] {
                if hand.frame == now {
                    self.falls[0].level = hand.gain;
                }
            }
            if last.frame == now {
                self.falls[1].level = last.gain;
            }
            levels[0][i] = self.falls[0].level;
            levels[1][i] = self.falls[1].level;
            if now < last.frame {
                self.falls[0].level *= self.quick.per_frame;
            } else {
                for n in 0..2 {
                    if self.falls[n].waits <= now {
                        self.falls[n].level *= self.slopes[n].per_frame;
                    }
                }
            }
        }
    }

    pub fn most(&self) -> f32 {
        if let Some(grains) = &self.grains {
            return grains.most() * self.gains[0].max(self.gains[1]);
        }
        let is_coming = matches!(self.hiss.course, Course::Hands(count, _)
            if self.frame <= self.hands[count - 1].frame);
        if is_coming {
            return 1.;
        }
        let levels = self.falls.iter().zip(self.gains);
        levels.fold(0., |most, (fall, gain)| most.max(fall.level * gain))
    }
}

fn decibels_apart(by: f64) -> f32 {
    db(by) as f32
}
