//! What one hears of a Reverb: how loud its space is, the crests of what comes into it, how far it
//! steps back, and the sound that Freeze holds.

use super::super::space::{Last4s, Peak, hertz};
use super::room::{Numbers, RIDGES, Room};
use super::*;
use spectrum::Spectrum;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// As many as a spectrum is made of.
const FRAMES: usize = 4096;
/// A quieter sound is not seen, in decibels.
const FLOOR: f32 = -90.;
/// Something new is so much louder than what still rings, in decibels. The tail itself goes up and
/// down by less.
const RISE: f32 = 3.;
/// Slower than a steady sound in a short space, in decibels for a second. It is new only once.
const FORGETS: f32 = 30.;
/// The spectrum sees a hit in several steps, because it is made of the last 85 ms.
const TOGETHER: Duration = Duration::from_millis(100);
/// So many for each frequency.
const CRESTS: usize = 5;

/// These do nothing to a sound that Freeze holds.
pub(super) const QUIET_WHILE_HELD: [u16; 9] = [
    TYPE,
    SIZE,
    DECAY,
    DAMPING,
    MODULATION,
    LOW_DECAY,
    LOW_DECAY_HZ,
    DAMPING_HZ,
    SHIMMER,
];

/// Something that has come into a frequency.
struct Arrival {
    began: Instant,
    /// When most of it came.
    at: Instant,
    power: f32,
}

/// A frequency of the landscape.
struct Band {
    /// The loudest that can still ring of what has come before, in decibels.
    before: Option<f32>,
    arrivals: VecDeque<Arrival>,
}

/// An arrival on its way along the tail.
#[derive(Clone, Copy, Debug)]
pub(super) struct Crest {
    /// Its place in [`Room::ridges`].
    pub ridge: usize,
    /// Seconds.
    pub age: f64,
    /// Before Wet.
    pub db: f32,
}

/// What Freeze has caught.
pub(super) struct Held {
    /// The others go on working.
    pub numbers: Numbers,
    /// How much louder each ridge is than its numbers alone say, in decibels.
    more: [f64; RIDGES],
}

impl Held {
    /// The decibels of each ridge, after what Distance, Wet and the cuts have done since.
    pub(super) fn levels(&self, room: &Room) -> [f64; RIDGES] {
        std::array::from_fn(|n| room.ridges[n].db + self.more[n])
    }
}

pub(super) struct Sounding {
    /// The newest samples of both sides before Wet, and those of the last time.
    sides: [Vec<f32>; 2],
    last: [Vec<f32>; 2],
    now: Option<Instant>,
    /// At the frequencies of [`Room::ridges`].
    pub spectrum: Spectrum,
    bands: [Band; RIDGES],
    /// Behind Wet.
    pub level: Peak,
    pub ducked: Last4s,
    pub reduction: f32,
    held_since: Option<Instant>,
    pub held: Option<Held>,
}

impl Default for Sounding {
    fn default() -> Self {
        let columns = (0..RIDGES).map(|n| hertz(n as f64 / (RIDGES - 1) as f64));
        let empty = || [vec![0.; FRAMES], vec![0.; FRAMES]];
        Self {
            sides: empty(),
            last: empty(),
            now: None,
            // As wide as from one ridge to the next.
            spectrum: Spectrum::new(columns.collect(), FLOOR, Some(320_f64.log2() / 23.)),
            bands: std::array::from_fn(|_| Band {
                before: None,
                arrivals: VecDeque::new(),
            }),
            level: Peak::default(),
            ducked: Last4s::default(),
            reduction: 0.,
            held_since: None,
            held: None,
        }
    }
}

impl Sounding {
    /// `room` is that of the numbers that one hears.
    pub(super) fn hear(&mut self, news: &News, room: &Room) -> Wants {
        let now = news.now;
        let then = self.now.replace(now);
        let passed = then.map_or(Duration::ZERO, |then| now.saturating_duration_since(then));
        std::mem::swap(&mut self.sides, &mut self.last);
        let [left, right] = &mut self.sides;
        let count = news.ask.pair(left, right);
        // Where nobody writes new samples, the old ones come again. That is no sound.
        let is_new = count == FRAMES && self.sides != self.last;
        if count == 0 {
            std::mem::swap(&mut self.sides, &mut self.last);
        }

        let wet = (room.numbers.value()(WET) / 100.) as f32;
        let loudest = |side: &Vec<f32>| side.iter().fold(0_f32, |most, x| most.max(x.abs()));
        let peak = match is_new {
            true => self
                .sides
                .each_ref()
                .map(loudest)
                .into_iter()
                .fold(0., f32::max),
            false => 0.,
        };
        let mut is_seen = self.level.hear(peak * wet, now);

        let is_over = self.spectrum.db().iter().all(|db| *db <= FLOOR);
        if is_new || !is_over {
            let middle = |(left, right): (&f32, &f32)| 0.5 * (left + right);
            let sound: Vec<_> = match is_new {
                true => self.sides[0]
                    .iter()
                    .zip(&self.sides[1])
                    .map(middle)
                    .collect(),
                false => Vec::new(),
            };
            is_seen |= self.spectrum.update(&sound, room.numbers.rate, now);
        }
        let levels = self.spectrum.now().iter().zip(&room.ridges);
        for (band, (&db, ridge)) in self.bands.iter_mut().zip(levels) {
            is_seen |= band.hear(db, ridge.end.seconds, passed, now);
        }
        // The device keeps its sound only while somebody asks, so this is a new beginning. What
        // rings already does not come in now, and is heard only when there is enough of it.
        if then.is_none() || (1..FRAMES).contains(&count) {
            self.bands.iter_mut().for_each(|band| band.before = None);
        }

        self.reduction = news.meters.reduction;
        is_seen |= self.ducked.hear(self.reduction, now);

        let was_held = self.held.is_some();
        if news.meters.held {
            // First the spectrum has to forget the sound before.
            let since = *self.held_since.get_or_insert(now);
            let is_alone = now.saturating_duration_since(since) > TOGETHER;
            if is_new && is_alone && !was_held {
                self.held = Some(self.catch(room));
            }
        } else {
            (self.held_since, self.held) = (None, None);
        }
        let is_caught = self.held.is_some() != was_held;
        Wants {
            pictures: is_seen || is_caught,
            controls: is_caught,
        }
    }

    /// Between two partials there is less than one hears, so each ridge has some of its neighbors.
    fn catch(&self, room: &Room) -> Held {
        let power = self
            .spectrum
            .now()
            .iter()
            .map(|db| 10_f64.powf(f64::from(*db) / 10.));
        let power: Vec<_> = power.collect();
        let more = std::array::from_fn(|n| {
            let near = |other: usize| (-0.5 * ((n as f64 - other as f64) / 3.6).powi(2)).exp();
            let sum: f64 = power
                .iter()
                .zip(0..)
                .map(|(power, other)| power * near(other))
                .sum();
            let level = 10. * (sum / (0..RIDGES).map(near).sum::<f64>()).log10();
            level - (room.ridges[n].db - room.wet_db)
        });
        Held {
            numbers: room.numbers.clone(),
            more,
        }
    }

    pub(super) fn crests(&self) -> Vec<Crest> {
        let Some(now) = self.now else {
            return Vec::new();
        };
        let of = |(ridge, band): (usize, &Band)| {
            let crest = |arrival: &Arrival| Crest {
                ridge,
                age: now.saturating_duration_since(arrival.at).as_secs_f64(),
                db: 10. * arrival.power.log10(),
            };
            band.arrivals.iter().map(crest).collect::<Vec<_>>()
        };
        self.bands.iter().enumerate().flat_map(of).collect()
    }
}

impl Band {
    /// `db` is its level now, and `seconds` the time in which it loses 60 dB. Returns true while
    /// something runs along the tail, and once more when that has gone.
    fn hear(&mut self, db: f32, seconds: f64, passed: Duration, now: Instant) -> bool {
        let was_seen = !self.arrivals.is_empty();
        let lives = |it: &Arrival| now.saturating_duration_since(it.at).as_secs_f64() < seconds;
        self.arrivals.retain(lives);
        let falls = (60. / seconds as f32).min(FORGETS) * passed.as_secs_f32();
        let Some(before) = self.before.map(|before| (before - falls).max(FLOOR)) else {
            self.before = Some(db);
            return was_seen;
        };
        self.before = Some(before.max(db));
        let power = |db: f32| 10_f32.powf(db / 10.);
        let more = power(db) - power(before);
        let last = self.arrivals.back_mut();
        let last = last.filter(|last| now.saturating_duration_since(last.began) < TOGETHER);
        match last {
            Some(last) if more > 0. => {
                last.power += more;
                let way = now.saturating_duration_since(last.at);
                last.at += way.mul_f32(more / last.power);
            }
            None if db > before + RISE => {
                if self.arrivals.len() == CRESTS {
                    self.arrivals.pop_front();
                }
                self.arrivals.push_back(Arrival {
                    began: now,
                    at: now,
                    power: more,
                });
            }
            _ => {}
        }
        was_seen || !self.arrivals.is_empty()
    }
}
