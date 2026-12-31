//! The Compressor. The reduction of a steady tone is the one of the drawn curve, whatever the
//! times are, and the characters differ in how they get there and back.

use super::lookahead::{self, Lookahead};
use super::matching::{Listener, Pieces};
use super::side_filter::{Shape, SideFilter};
use super::{LOOKAHEAD_MS, PERIOD_MS, speed};
use crate::{Dsp, Effect, Frame, Ramp, Seen, Settings, db, millis};
use moss_sound_kit::level::{Quadrature, SlidingMax, db_gain, power_db};
use std::f64::consts::LN_10;
use std::sync::Arc;

/// The places of the numbers in the table, which only grows at its end.
mod at {
    pub const THRESHOLD: usize = 0;
    pub const RATIO: usize = 1;
    pub const KNEE: usize = 2;
    pub const ATTACK: usize = 3;
    pub const RELEASE: usize = 4;
    pub const AUTO_RELEASE: usize = 5;
    pub const MAKEUP: usize = 6;
    pub const AUTO_GAIN: usize = 7;
    pub const MIX: usize = 8;
    pub const DETECTOR: usize = 9;
    pub const LINK: usize = 10;
    pub const LOW_CUT: usize = 11;
    pub const CHARACTER: usize = 12;
    pub const FILTER: usize = 13;
    pub const FREQUENCY: usize = 14;
    pub const LISTEN: usize = 15;
    pub const RANGE: usize = 16;
    pub const HOLD: usize = 17;
    pub const LOOKAHEAD: usize = 18;
    pub const DELTA: usize = 19;
    pub const ALL: usize = 20;
}

fn reduction(level: f64, threshold: f64, slope: f64, knee: f64) -> f64 {
    let over = level - threshold;
    let half = knee * 0.5;
    if over <= -half {
        0.
    } else if over >= half {
        slope * over
    } else {
        slope * (over + half).powi(2) / (2. * knee)
    }
}

/// Auto Gain gives back half of what the loudest steady tone would lose.
fn makeup(v: &[f64]) -> f64 {
    let slope = 1. - 1. / v[at::RATIO];
    let most = reduction(0., v[at::THRESHOLD], slope, v[at::KNEE]).min(v[at::RANGE]);
    v[at::MAKEUP] + v[at::AUTO_GAIN] * most * 0.5
}

fn numbers(values: &dyn Fn(u16) -> f64) -> [f64; at::ALL] {
    let params = Effect::Compressor.parameters();
    std::array::from_fn(|i| params[i].clamp(values(params[i].id)))
}

/// Steady-state transfer in dB for a constant detector level, including makeup and mix.
pub fn compressor_curve(values: &dyn Fn(u16) -> f64, input: f64) -> f64 {
    let v = numbers(values);
    let slope = 1. - 1. / v[at::RATIO];
    let reduction = reduction(input, v[at::THRESHOLD], slope, Character::of(&v).knee(&v));
    let gain = makeup(&v) - reduction.min(v[at::RANGE]);
    input + 20. * (1. + v[at::MIX] * 0.01 * (db(gain) - 1.)).log10()
}

/// Over how many dB that curve bends, with the threshold in the middle. An Opto has a knee of its
/// own if Knee is smaller.
pub fn compressor_knee(values: &dyn Fn(u16) -> f64) -> f64 {
    let v = numbers(values);
    Character::of(&v).knee(&v)
}

#[derive(Clone, Copy, PartialEq)]
enum Character {
    Digital,
    Opto,
    /// Smooths the level and not the reduction. So the louder, the faster it grips, and it
    /// lets go on a straight line in dB.
    Vca,
}

impl Character {
    fn of(v: &[f64]) -> Self {
        [Self::Digital, Self::Opto, Self::Vca][v[at::CHARACTER] as usize]
    }

    fn knee(self, v: &[f64]) -> f64 {
        let least = if self == Self::Opto { 10. } else { 0. };
        v[at::KNEE].max(least)
    }

    fn rms(self, v: &[f64]) -> f64 {
        let least = if self == Self::Opto { 0.65 } else { 0. };
        v[at::DETECTOR].max(least)
    }
}

/// What the reduction does in time. The steps of one frame, see [`speed`].
#[derive(Clone, Copy)]
struct Law {
    is_vca: bool,
    /// Of the level, only for a VCA.
    rise: f64,
    fall: f64,
    /// Of the reduction, for the others.
    attack: f64,
    release: f64,
    /// A part of the reduction that lasts lets go slowly, 0 for none.
    memory: f64,
    charge: f64,
    discharge: f64,
    /// Back to a Range that has become smaller.
    trim: f64,
}

impl Law {
    /// With the time in ms during which nothing lets go. A part of Release is spent waiting, so
    /// that the gain does not follow the wave of a bass, and the whole still takes as long as
    /// the knob says.
    fn new(v: &[f64], rate: f64) -> (Self, f64) {
        let speed = |ms| speed(ms, rate);
        let character = Character::of(v);
        let is_auto = v[at::AUTO_RELEASE] > 0.5;
        let (attack, release) = (v[at::ATTACK], v[at::RELEASE]);
        // Part of Release, how much stays, and in what time it comes and goes.
        let (part, memory, charge, discharge) = match character {
            Character::Opto => (0.58, 0.5, 700., 10. * release),
            _ if is_auto => (2. / 3., 0.7, 400., 6.7 * release),
            _ => (1., 0., 400., release),
        };
        let whole = part * release;
        let wait = PERIOD_MS.min(whole / 2.);
        let fall = whole - wait;
        let law = Self {
            is_vca: character == Character::Vca,
            // At 10 dB over the threshold this takes the time of Attack.
            rise: speed(1.8 * attack),
            // The level falls by 10 dB in the time of Release, however far it has to go.
            fall: speed(fall / LN_10),
            attack: speed(attack),
            release: speed(fall),
            memory,
            charge: speed(charge),
            // Longer than this, a device would not sleep for minutes, and a print from the
            // middle of a song would differ from the song.
            discharge: speed(discharge.min(5000.)),
            trim: speed(5.),
        };
        (law, wait + v[at::HOLD])
    }

    /// Hold and Release keep what was, but not more than Range allows now. A hard limit would
    /// begin with a corner, which clicks.
    #[inline]
    fn within(&self, reduction: f64, range: f64) -> f64 {
        if reduction > range {
            reduction - self.trim * (reduction - range)
        } else {
            reduction
        }
    }
}

/// The curve with its numbers of now.
#[derive(Clone, Copy)]
struct Curve {
    threshold: f64,
    slope: f64,
    knee: f64,
    range: f64,
}

/// From the power that a channel's detector finds to its reduction.
struct Follower {
    /// The crests of 20 ms, for sounds down to 25 Hz.
    crest: SlidingMax,
    /// Holds a hit until it has left the lookahead.
    ahead: SlidingMax,
    /// What was before the wait: the power for a VCA, else the reduction.
    kept: SlidingMax,
    mean: f64,
    level: f64,
    reduction: f64,
    memory: f64,
    /// What the gain gets.
    y: f64,
    /// After a switch of the law the old reduction fades into the new one.
    offset: f64,
    left: usize,
    has_new_law: bool,
}

/// -120 dB.
const SILENCE: f64 = 1e-12;
/// Reductions below this are none.
const NOTHING: f64 = 1e-6;
/// 0.5 dB. After a jump the envelope of a wave rings that much above its crest at most.
const RINGING: f64 = 1.122;

impl Follower {
    fn new(rate: f64) -> Self {
        let longest = LOOKAHEAD_MS.into_iter().fold(0., f64::max);
        Self {
            crest: SlidingMax::new(millis(20., rate)),
            ahead: SlidingMax::new(millis(longest, rate)),
            kept: SlidingMax::new(millis(500. + PERIOD_MS, rate)),
            mean: 0.,
            level: 0.,
            reduction: 0.,
            memory: 0.,
            y: 0.,
            offset: 0.,
            left: 0,
            has_new_law: false,
        }
    }

    fn clear(&mut self) {
        self.crest.clear();
        self.ahead.clear();
        self.kept.clear();
        (self.mean, self.level, self.reduction) = (0., 0., 0.);
        (self.memory, self.y, self.offset) = (0., 0., 0.);
        (self.left, self.has_new_law) = (0, false);
    }

    fn copy_from(&mut self, other: &Self) {
        self.crest.copy_from(&other.crest);
        self.ahead.copy_from(&other.ahead);
        self.kept.copy_from(&other.kept);
        (self.mean, self.level, self.reduction) = (other.mean, other.level, other.reduction);
        (self.memory, self.y, self.offset) = (other.memory, other.y, other.offset);
        (self.left, self.has_new_law) = (other.left, other.has_new_law);
    }

    fn is_silent(&self) -> bool {
        let states = [self.mean, self.level, self.reduction, self.memory, self.y];
        let held = [&self.crest, &self.ahead, &self.kept].map(SlidingMax::largest);
        states.into_iter().chain(held).all(|v| v == 0.)
    }

    /// The power of a wave with this square and envelope.
    #[inline]
    fn sense(&mut self, square: f64, envelope: f64) -> f64 {
        let crest = RINGING * self.crest.push(square);
        square.max(if envelope < crest { envelope } else { crest })
    }

    #[inline]
    fn average(&mut self, envelope: f64, integration: f64) -> f64 {
        self.mean += integration * (0.5 * envelope - self.mean);
        if self.mean < SILENCE * SILENCE {
            self.mean = 0.;
        }
        self.mean
    }

    #[inline]
    fn follow(
        &mut self,
        mut power: f64,
        looks: bool,
        law: &Law,
        curve: Curve,
        glide: usize,
    ) -> f64 {
        if looks {
            power = self.ahead.push(power);
        }
        if law.is_vca {
            let kept = self.kept.push(power);
            if power > self.level {
                self.level += law.rise * (power - self.level);
            } else if kept < self.level {
                self.level = (self.level - law.fall * self.level).max(kept);
                if self.level < SILENCE {
                    self.level = 0.;
                }
            }
        } else {
            self.level = power;
        }
        let wanted = if self.level <= SILENCE {
            0.
        } else {
            let Curve {
                threshold,
                slope,
                knee,
                range,
            } = curve;
            reduction(power_db(self.level), threshold, slope, knee).min(range)
        };
        if law.is_vca {
            self.reduction = wanted;
        } else {
            self.reduction = law.within(self.reduction, curve.range);
            let kept = self.kept.push(wanted);
            if wanted > self.reduction {
                self.reduction += law.attack * (wanted - self.reduction);
            } else if kept < self.reduction {
                self.reduction += law.release * (kept - self.reduction);
                if wanted == 0. && self.reduction < NOTHING {
                    self.reduction = 0.;
                }
            }
        }
        let mut y = self.reduction;
        if law.memory > 0. {
            self.memory = law.within(self.memory, curve.range);
            let step = if y > self.memory {
                law.charge
            } else {
                law.discharge
            };
            self.memory += step * (y - self.memory);
            if wanted == 0. && self.memory < NOTHING {
                self.memory = 0.;
            }
            y = y.max(law.memory * self.memory);
        }
        if self.has_new_law {
            self.has_new_law = false;
            self.left = glide;
            self.offset = (self.y - y) / glide as f64;
        }
        if self.left > 0 {
            self.left -= 1;
            y = (y + self.offset * self.left as f64).max(0.);
        }
        self.y = y;
        y
    }
}

pub struct Compressor {
    low_cut: SideFilter,
    filter: SideFilter,
    envelope: Quadrature,
    /// The second one only works while the channels are not fully linked.
    followers: [Follower; 2],
    is_split: bool,
    /// Threshold, slope, knee, Range, RMS, link, makeup, mix, Delta, Listen.
    params: Ramp<10>,
    /// In dB, and the factor for it.
    makeup: (f64, f64),
    law: Law,
    character: (Character, bool),
    integration: f64,
    looks: bool,
    lookahead: Lookahead,
    listener: Listener,
    glide: usize,
    most: f64,
    loudest: f64,
}

impl Compressor {
    pub fn new(rate: f64, pieces: Arc<Pieces>) -> Self {
        let mut defaults = [0.; at::ALL];
        for (v, p) in defaults.iter_mut().zip(Effect::Compressor.parameters()) {
            *v = p.default;
        }
        Self {
            low_cut: SideFilter::default(),
            filter: SideFilter::default(),
            envelope: Quadrature::new(rate),
            followers: [Follower::new(rate), Follower::new(rate)],
            is_split: false,
            params: Ramp::default(),
            makeup: (0., 1.),
            law: Law::new(&defaults, rate).0,
            character: (Character::Digital, false),
            integration: speed(10., rate),
            looks: false,
            lookahead: Lookahead::new(rate),
            listener: Listener::new(rate, pieces),
            glide: 1,
            most: 0.,
            loudest: 0.,
        }
    }

    /// The highest power that a curve sees, and the reduction for both channels.
    #[inline]
    fn listen(&mut self, key: Frame, rms: f64, link: f64, curve: Curve) -> (f64, Frame) {
        let envelope = self.envelope.push(key);
        let square = key.map(|v| v * v);
        let [first, second] = &mut self.followers;
        let (looks, law, glide) = (self.looks, &self.law, self.glide);
        if link == 1. && !self.is_split {
            let mut power = first.sense(square[0].max(square[1]), envelope[0].max(envelope[1]));
            if rms != 0. {
                let mean = first.average(envelope[0], self.integration);
                let mean = mean.max(second.average(envelope[1], self.integration));
                power += rms * (mean - power);
            }
            let y = first.follow(power, looks, law, curve, glide);
            return (first.level, [y; 2]);
        }
        if !self.is_split {
            let mean = second.mean;
            second.copy_from(first);
            second.mean = mean;
            self.is_split = true;
        }
        let mut power = [0.; 2];
        for (i, follower) in [&mut *first, &mut *second].into_iter().enumerate() {
            power[i] = follower.sense(square[i], envelope[i]);
            if rms != 0. {
                let mean = follower.average(envelope[i], self.integration);
                power[i] += rms * (mean - power[i]);
            }
        }
        let most = power[0].max(power[1]);
        let power = power.map(|own| own + link * (most - own));
        let y = [
            first.follow(power[0], looks, law, curve, glide),
            second.follow(power[1], looks, law, curve, glide),
        ];
        if link == 1. && (y[0] - y[1]).abs() < NOTHING && first.left == 0 {
            self.is_split = false;
        }
        (first.level.max(second.level), y)
    }
}

impl Dsp for Compressor {
    fn configure(&mut self, v: &[f64], s: Settings) {
        let (law, hold) = Law::new(v, s.rate);
        let character = (Character::of(v), v[at::AUTO_RELEASE] > 0.5);
        for follower in &mut self.followers {
            follower.kept.look(millis(hold, s.rate));
            if law.is_vca != self.law.is_vca {
                follower.kept.clear();
            }
            // Opto lets go by itself, so Auto Release changes nothing there.
            let is_new = character != self.character
                && [character.0, self.character.0] != [Character::Opto; 2];
            follower.has_new_law |= is_new && s.glide > 0;
            if law.memory == 0. {
                follower.memory = 0.;
            }
        }
        (self.law, self.character) = (law, character);
        self.glide = s.glide.max(1);

        let shape = |choice| [Shape::Off, Shape::LowCut, Shape::HighCut][choice as usize];
        let has_low_cut = v[at::LOW_CUT] > 0.;
        self.low_cut
            .set(shape(f64::from(has_low_cut)), v[at::LOW_CUT], s);
        self.filter.set(shape(v[at::FILTER]), v[at::FREQUENCY], s);

        let ahead = lookahead::frames(v[at::LOOKAHEAD], s.rate);
        self.looks = ahead > 0;
        for follower in &mut self.followers {
            follower.ahead.look(ahead);
            if !self.looks {
                follower.ahead.clear();
            }
        }
        self.lookahead.set(ahead, s.glide);
        self.params.set(
            [
                v[at::THRESHOLD],
                1. - 1. / v[at::RATIO],
                character.0.knee(v),
                v[at::RANGE],
                character.0.rms(v),
                v[at::LINK] * 0.01,
                makeup(v),
                v[at::MIX] * 0.01,
                v[at::DELTA],
                v[at::LISTEN],
            ],
            s.glide,
        );
    }

    fn tick(&mut self, x: Frame) -> Frame {
        self.keyed(x, x)
    }

    fn keyed(&mut self, x: Frame, key: Frame) -> Frame {
        let &[
            threshold,
            slope,
            knee,
            range,
            rms,
            link,
            makeup,
            mix,
            delta,
            listen,
        ] = self.params.next();
        let curve = Curve {
            threshold,
            slope,
            knee,
            range,
        };
        let key = self.filter.push(self.low_cut.push(key));
        if rms == 0. {
            (self.followers[0].mean, self.followers[1].mean) = (0., 0.);
        }
        let (level, y) = self.listen(key, rms, link, curve);
        self.loudest = self.loudest.max(level);
        self.most = self.most.max(y[0].max(y[1]));

        let [x, key] = self.lookahead.push(x, key);
        if self.listener.is_on() {
            self.listener.add(x, y.map(|y| db_gain(-y)));
        }
        if makeup != self.makeup.0 {
            self.makeup = (makeup, db_gain(makeup));
        }
        let gain = |y: f64| {
            let left = db_gain(-y);
            let gain = 1. + mix * (left * self.makeup.1 - 1.);
            if delta == 0. {
                return gain;
            }
            let taken = mix * (1. - left);
            gain + delta * (taken - gain)
        };
        let first = gain(y[0]);
        let second = if y[0] == y[1] { first } else { gain(y[1]) };
        let mut out = [x[0] * first, x[1] * second];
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
        self.envelope.clear();
        self.followers.iter_mut().for_each(Follower::clear);
        self.is_split = false;
        self.lookahead.clear();
        self.listener.clear();
        (self.most, self.loudest) = (0., 0.);
    }

    fn at_rest(&self) -> bool {
        let used = &self.followers[..1 + usize::from(self.is_split)];
        used.iter().all(Follower::is_silent)
            && self.followers[1].mean == 0.
            && self.envelope.is_silent()
            && self.low_cut.is_silent()
            && self.filter.is_silent()
    }

    fn seen(&mut self) -> Seen {
        self.listener.look();
        let level = std::mem::take(&mut self.loudest).sqrt();
        let first = self.followers[0].y;
        let now = if self.is_split {
            first.max(self.followers[1].y)
        } else {
            first
        };
        Seen {
            level: level as f32,
            reduction: std::mem::replace(&mut self.most, now) as f32,
        }
    }
}
