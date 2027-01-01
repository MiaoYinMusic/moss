//! What one hears of a Delay: which echo sounds now, how loud all of them are, how far they step
//! back, and the loop that Freeze holds.

use super::super::space::{Last4s, Peak};
use super::walls::Walls;
use super::*;
use moss_project_session::EffectSlice;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// A quieter echo has no light. It is 40 dB below full.
const QUIET: f32 = 0.01;
/// From there so many decibels up to the full light.
const RISE: f32 = 36.;
/// A picture stands for no longer than this, also if the one before was long ago.
const LONGEST: Duration = Duration::from_millis(250);
/// As many samples as a device keeps.
const KEPT: usize = 16384;

/// These do nothing to a sound that Freeze holds.
pub(super) const QUIET_WHILE_HELD: [u16; 3] = [FEEDBACK, DRIVE, INPUT];

/// What a held loop is made of. It stays as it was when Freeze caught it, whatever is turned.
const OF_THE_LOOP: [u16; 10] = [
    SYNC, NOTE, TIME, FEEDBACK, OFFSET, CHARACTER, DUAL, RIGHT_NOTE, RIGHT_TIME, INPUT,
];

/// The numbers of the moment when Freeze caught the sound.
pub(super) struct Held {
    values: BTreeMap<u16, f64>,
    pub bpm: f64,
}

impl Held {
    /// The numbers that the held sound is heard with, if these are set.
    pub(super) fn with(&self, values: &BTreeMap<u16, f64>) -> BTreeMap<u16, f64> {
        let mut values = values.clone();
        values.extend(OF_THE_LOOP.map(|id| (id, self.values[&id])));
        values
    }
}

#[derive(Default)]
pub(super) struct Sounding {
    /// How far it has read, for the next question.
    seen: u64,
    /// The next answer is still about another song.
    skips: bool,
    /// The time of the picture before and of this one.
    times: Option<[Instant; 2]>,
    /// What came in, as far back as an echo on the stage can bring it. What could light none of
    /// them is left out.
    input: VecDeque<(Instant, f32)>,
    /// What is left of the input in each echo now, 1 for all of it.
    gain: f32,
    /// Both sides of the echoes since the last picture.
    sides: [Vec<f32>; 2],
    /// How loud they were.
    loud: [f32; 2],
    lights: Vec<f32>,
    /// The sound that comes in, and the echoes that go out.
    pub dry: Peak,
    pub level: Peak,
    pub ducked: Last4s,
    pub reduction: f32,
    /// How many turns Modulation has made.
    turns: f64,
    pub held: Option<Held>,
}

impl Sounding {
    pub(super) fn forget(&mut self) {
        *self = Self {
            seen: self.seen,
            skips: true,
            ..Self::default()
        };
    }

    /// Whether Freeze holds a sound. Returns true if that is new.
    pub(super) fn catch(&mut self, news: &News) -> bool {
        let was_held = self.held.is_some();
        if !news.meters.held {
            self.held = None;
        } else if !was_held {
            self.held = Some(Held {
                values: news.heard.clone(),
                bpm: tempo(news.song),
            });
            // All that is heard from now on is in the loop.
            self.input.clear();
        }
        was_held != news.meters.held
    }

    /// `walls` are those that one hears. Returns true if one sees something else now.
    pub(super) fn hear(&mut self, news: &News, walls: &Walls) -> bool {
        let now = news.now;
        let before = |ago| now.checked_sub(ago).unwrap_or(now);
        let last = self.times.map(|[_, last]| last);
        let then = last.map_or(now, |last| last.max(before(LONGEST)));
        self.times = Some([then, now]);

        let mut slices = news.ask.slices(&mut self.seen);
        if std::mem::take(&mut self.skips) {
            slices.clear();
        }
        let count = (slices.len() * EffectSlice::FRAMES).min(KEPT);
        self.sides
            .iter_mut()
            .for_each(|side| side.resize(count, 0.));
        let [left, right] = &mut self.sides;
        // Only as much as the device has made since. Behind that are old samples.
        let count = news.ask.pair(left, right);
        self.loud = self.sides.each_ref().map(|side| {
            let side = side[..count].iter();
            side.fold(0., |most, x| x.abs().max(most))
        });
        let loud = self.loud[0].max(self.loud[1]);

        self.reduction = news.meters.reduction;
        let level = walls.value(INPUT) * walls.value(WET) * 0.0001;
        self.gain = level as f32 * 10_f32.powf(-self.reduction / 20.);
        // A held sound goes into the line again, and after that it has echoes, too.
        let again = match walls.is_held && self.gain > 0. {
            true => loud / self.gain,
            false => 0.,
        };
        let mut dry = 0_f32;
        for ((_, slice), later) in slices.iter().zip((0..slices.len()).rev()) {
            let ago = later as f64 * EffectSlice::FRAMES as f64 / news.song.rate;
            let at = before(Duration::from_secs_f64(ago));
            if at >= then {
                dry = dry.max(slice.input);
            }
            // What comes late is still new to all echoes.
            let at = last.map_or(at, |last| at.max(last));
            let goes_in = if walls.is_held { again } else { slice.input };
            if goes_in >= QUIET {
                self.input.push_back((at, goes_in));
            }
        }
        let longest = Duration::from_secs_f64(walls.end_ms() / 1000.);
        while (self.input.front()).is_some_and(|(at, _)| *at + longest < then) {
            self.input.pop_front();
        }

        let mut is_seen = self.dry.hear(dry, now);
        is_seen |= self.level.hear(loud, now);
        is_seen |= self.ducked.hear(self.reduction, now);
        let lights = self.lights(walls);
        is_seen |= lights != self.lights;
        self.lights = lights;

        let rate = news.heard[&RATE];
        let passed = last.map_or(0., |last| (now - last).as_secs_f64());
        self.turns = match news.song.is_playing {
            true => rate * news.song.beat * 60. / tempo(news.song),
            false => self.turns + rate * passed,
        };
        is_seen || self.way(news.heard).is_some()
    }

    /// For each of the echoes of the walls, from 0 to 1.
    pub(super) fn lights(&self, walls: &Walls) -> Vec<f32> {
        let light = |echo: &moss_effects::Echo| {
            let loud = match walls.is_held {
                true => self.loud[echo.side],
                false => self.gain * self.came_in(echo.ms),
            };
            if loud < QUIET {
                return 0.;
            }
            (20. * (loud / QUIET).log10() / RISE).min(1.)
        };
        walls.echoes.iter().map(light).collect()
    }

    /// How loud the input was so many milliseconds ago, for as long as a picture stands.
    fn came_in(&self, ms: f64) -> f32 {
        let Some([then, now]) = self.times else {
            return 0.;
        };
        let late = Duration::from_secs_f64(ms / 1000.);
        let first = self.input.partition_point(|(at, _)| *at + late <= then);
        let all = self
            .input
            .range(first..)
            .map(|&(at, loud)| (at + late, loud));
        let all = all.take_while(|(at, _)| *at <= now);
        all.fold(0., |most, (_, loud)| loud.max(most))
    }

    /// How far Modulation is in its turn, from 0 to 1, while it moves something that one hears.
    pub(super) fn way(&self, heard: &BTreeMap<u16, f64>) -> Option<f32> {
        let moves = heard[&MODULATION] != 0. || heard[&CHARACTER] == TAPE;
        let is_heard = self.level.db().is_some();
        (moves && is_heard).then(|| self.turns.rem_euclid(1.) as f32)
    }
}
