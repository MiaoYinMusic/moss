//! The arpeggiator: when it strikes, and which of the held keys.

use super::{
    MIDI_STEPS, MidiChain, MidiScore, STEPS, Stage, StepLane, arp,
    numbers::{below, rounded},
    playback::{LIVE, MidiPlayer, PLAN, latest},
    step,
};
use crate::{TICKS_PER_QUARTER, TICKS_PER_SHOWN_TICK, Ticks};
use std::collections::BTreeMap;

/// The keys that one hand puts down together come within a 1/120 of a second. A chord that is
/// not exactly on a line waits so long for the rest of its keys. These are the ticks for each
/// BPM. Songs depend on it.
const GATHER: f64 = TICKS_PER_QUARTER as f64 / 60. / 120.;
/// Where Shuffled Once draws its riff. Any other number would do, but with this one the first
/// seed gives no plain run of up to twelve notes. Songs depend on it.
const ONCE: Ticks = 22;

/// The most keys at once, in four octaves.
const PLACES: usize = 4 * 128;

/// In the token of a note that is tied over the next lines.
pub(super) const TIED: u64 = 1 << 63;

/// What somebody has drawn, for the audio thread.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Pattern {
    lanes: [[i16; MIDI_STEPS]; StepLane::ALL.len()],
    /// The steps of each lane that are not neutral, a bit for each.
    drawn: [u32; StepLane::ALL.len()],
    /// The steps that play the next note, a bit for each.
    notes: u32,
}

/// The first `n` bits.
fn first(n: i64) -> u32 {
    ((1u64 << n) - 1) as u32
}

impl Pattern {
    /// `None` as long as nothing is drawn. What a newer version may have drawn beyond the
    /// range counts as its end.
    pub fn new(knobs: &BTreeMap<u16, f64>) -> Option<Box<Self>> {
        let mut pattern = Self {
            lanes: StepLane::ALL.map(|lane| [lane.neutral() as i16; MIDI_STEPS]),
            drawn: [0; StepLane::ALL.len()],
            notes: u32::MAX,
        };
        let steps = StepLane::Kind.first()..=StepLane::Chance.id(MIDI_STEPS - 1);
        for (&id, value) in knobs.range(steps) {
            let (lane, step) = StepLane::of(id)?;
            let (least, most) = lane.range().into_inner();
            let value = (value.round() as i32).clamp(least, most);
            pattern.lanes[lane as usize][step] = value as i16;
            if value != lane.neutral() {
                pattern.drawn[lane as usize] |= 1 << step;
                if lane == StepLane::Kind {
                    pattern.notes &= !(1 << step);
                }
            }
        }
        (pattern.drawn != [0; StepLane::ALL.len()]).then(|| Box::new(pattern))
    }
}

impl Stage {
    fn lane_length(&self, lane: StepLane, now: Ticks) -> i64 {
        let own = match lane {
            StepLane::Velocity => self.value(arp::VELOCITY_STEPS, now),
            StepLane::Pitch => self.value(arp::PITCH_STEPS, now),
            _ => 0,
        };
        i64::from(match own {
            0 => self.value(arp::STEPS, now),
            own => own,
        })
    }

    /// Steps of the longest lane in which somebody has drawn something that is heard.
    fn longest_lane(&self, now: Ticks) -> i64 {
        let Some(pattern) = &self.pattern else {
            return 0;
        };
        let lengths = StepLane::ALL.iter().map(|lane| {
            let length = self.lane_length(*lane, now);
            let is_drawn = pattern.drawn[*lane as usize] & first(length) != 0;
            if is_drawn { length } else { 0 }
        });
        lengths.max().unwrap_or(0)
    }

    fn lane(&self, lane: StepLane, step: i64, now: Ticks) -> i64 {
        let Some(pattern) = &self.pattern else {
            return lane.neutral().into();
        };
        let step = step.rem_euclid(self.lane_length(lane, now));
        pattern.lanes[lane as usize][step as usize].into()
    }

    /// How many notes the pattern has played before this step. Only these use one up.
    fn notes_before(&self, step: i64, now: Ticks) -> i64 {
        let Some(pattern) = &self.pattern else {
            return step;
        };
        let length = self.lane_length(StepLane::Kind, now);
        let count = |steps| i64::from((pattern.notes & first(steps)).count_ones());
        step.div_euclid(length) * count(length) + count(step.rem_euclid(length))
    }
}

/// The lines of the grid between two places where the pattern begins anew.
struct Lines {
    origin: Ticks,
    end: Ticks,
    /// Two steps. Swing moves the line between them.
    pair: Ticks,
    second: Ticks,
}

impl Lines {
    /// Where the line with this number is.
    fn at(&self, number: i64) -> Ticks {
        let first = self.origin + number.div_euclid(2) * self.pair;
        first + number.rem_euclid(2) * self.second
    }

    /// How many there are until the pattern begins anew.
    fn count(&self) -> i64 {
        let length = self.end - self.origin;
        let rest = length % self.pair;
        2 * (length / self.pair) + i64::from(rest > 0) + i64::from(rest > self.second)
    }

    /// The number of the first line on the page around `place`, which has room for `count` lines.
    fn page_number(&self, place: Ticks, steps: i64, count: i64) -> i64 {
        if self.count() <= count {
            return 0;
        }
        let (_, number) = self.before(place);
        number - number.rem_euclid(page_size(steps, count))
    }

    /// The last line at or before `tick`, and its number.
    fn before(&self, tick: Ticks) -> (Ticks, i64) {
        let n = (tick - self.origin).div_euclid(self.pair);
        let first = self.origin + n * self.pair;
        if tick >= first + self.second {
            (first + self.second, 2 * n + 1)
        } else {
            (first, 2 * n)
        }
    }

    /// The line behind the one with this number.
    fn after(&self, number: i64) -> (Ticks, i64) {
        let first = self.origin + number.div_euclid(2) * self.pair;
        let line = match number.rem_euclid(2) {
            0 => first + self.second,
            _ => first + self.pair,
        };
        if line < self.end {
            (line, number + 1)
        } else {
            (self.end, 0)
        }
    }
}

/// Whole rounds of the pattern, as many as there is room for.
fn page_size(steps: i64, count: i64) -> i64 {
    (count / steps).max(1) * steps
}

impl MidiChain {
    /// The lines around `place`, with the numbers that the effect has at `now`.
    fn lines(&self, i: usize, place: Ticks, now: Ticks) -> Lines {
        self.lines_for(i, place, now, 0)
    }

    /// The same as if the longest lane that is drawn had at least so many steps.
    fn lines_for(&self, i: usize, place: Ticks, now: Ticks, least: i64) -> Lines {
        let s = &self.stages[i];
        let stretch = self.bars.stretch(place);
        let restart = s.value(arp::RESTART, now);
        let (origin, end) = if restart == arp::SONG {
            (stretch.start, stretch.end)
        } else {
            // A pattern that somebody has drawn is never cut short.
            let step = STEPS[s.value(arp::RATE, now) as usize];
            let longest = s.longest_lane(now).max(least);
            let drawn = (longest * step + stretch.bar - 1) / stretch.bar;
            let bars = if restart == arp::CHORD {
                1
            } else {
                drawn.max(1 << restart)
            };
            let length = bars * stretch.bar;
            let origin = stretch.start + (place - stretch.start).div_euclid(length) * length;
            (origin, stretch.end.min(origin + length))
        };
        let pair = 2 * STEPS[s.value(arp::RATE, now) as usize];
        Lines {
            origin,
            end,
            pair,
            second: pair * Ticks::from(s.value(arp::SWING, now)) / 100,
        }
    }
}

impl MidiChain {
    /// How long a chord waits for its other keys around `place`.
    fn gather(&self, place: Ticks) -> Ticks {
        (self.tempo.bpm_at(place as f64).get() * GATHER).round() as Ticks
    }

    /// The first line from `at` on, and its number. Where a curve moves the lines, it looks again
    /// at each place that it comes to, as [`MidiPlayer::step`] does.
    pub(super) fn line_from(&self, i: usize, mut at: Ticks) -> (Ticks, i64) {
        loop {
            let lines = self.lines(i, at, at);
            let (line, number) = lines.before(at);
            if line == at {
                return (at, number);
            }
            at = lines.after(number).0;
        }
    }

    /// The lines on which its first effect strikes, from the last one at or before `from` on.
    /// `None` if that is no arpeggiator. With Restart at Chord these are the lines that a chord
    /// waits for. Catch can strike a little behind a line.
    pub fn lines_from(&self, from: Ticks, count: usize) -> Option<MidiLines> {
        let stage = self.stages.first().filter(|stage| stage.is_arp())?;
        let first = self.lines(0, from, from).before(from);
        let after = |line: &(Ticks, i64)| Some(self.line_from(0, line.0 + 1));
        let lines = std::iter::successors(Some(first), after).take(count);
        let (ticks, numbers) = lines.unzip();
        Some(MidiLines {
            ticks,
            numbers,
            step: STEPS[stage.value(arp::RATE, from) as usize],
        })
    }
}

impl MidiChain {
    /// Where the page begins that has `place` on it, for a picture of `count` lines. The first
    /// page begins with the pattern and the next ones after whole rounds of Steps, so a step
    /// stays in its column. With Restart at Chord the pattern begins with the `chord` that came
    /// at this time, if there is one. `None` if its first effect is no arpeggiator.
    pub fn page_at(&self, place: Ticks, chord: Option<Ticks>, count: usize) -> Option<MidiPage> {
        let s = self.stages.first().filter(|stage| stage.is_arp())?;
        let steps = i64::from(s.value(arp::STEPS, place));
        let count = count as i64;
        let chord = chord.filter(|_| s.value(arp::RESTART, place) == arp::CHORD);
        let Some(chord) = chord else {
            let lines = self.lines(0, place, place);
            let number = lines.page_number(place, steps, count);
            let from = lines.at(number);
            // Without a chord, one sees the pattern as the next one would begin it.
            let is_waiting = s.value(arp::RESTART, place) == arp::CHORD;
            let number = if is_waiting { 0 } else { number };
            return Some(MidiPage { from, number });
        };

        let page = page_size(steps, count);
        let (begin, mut number) = self.first_strike(chord);
        let place = place.max(begin);
        let mut shown = MidiPage {
            from: begin,
            number: 0,
        };
        let (mut from, mut counted) = (begin, 0);
        // The player counts on behind a bar line, where the lines begin anew.
        loop {
            let lines = self.lines(0, from, from);
            let last = lines.before(place.min(lines.end - 1)).1;
            let first = (counted + last - number) / page * page;
            if first >= counted {
                shown = MidiPage {
                    from: lines.at(number + first - counted),
                    number: first,
                };
            }
            if place < lines.end {
                return Some(shown);
            }
            counted += last - number + 1;
            (from, number) = (lines.end, 0);
        }
    }

    /// The line that a chord strikes first, and its number. Catch lets it strike one that it has
    /// only just missed.
    pub fn first_strike(&self, chord: Ticks) -> (Ticks, i64) {
        let pair = self.lines(0, chord, chord).pair;
        let caught = Ticks::from(self.stages[0].value(arp::CATCH, chord)) * TICKS_PER_SHOWN_TICK;
        self.line_from(0, chord - caught.min(pair / 8))
    }

    /// Which step of this lane plays on each line of the page. It is as if somebody had drawn in
    /// this lane, because a long lane moves the place where the pattern begins anew. `None` as in
    /// [`Self::page_at`].
    pub fn steps_of(&self, lane: StepLane, page: MidiPage, count: usize) -> Option<Vec<usize>> {
        let s = self.stages.first().filter(|stage| stage.is_arp())?;
        let length = s.lane_length(lane, page.from);
        if s.value(arp::RESTART, page.from) == arp::CHORD {
            let step = |line: i64| (page.number + line).rem_euclid(length) as usize;
            return Some((0..count as i64).map(step).collect());
        }
        let lines = self.lines_for(0, page.from, page.from, length);
        let steps = i64::from(s.value(arp::STEPS, page.from));
        let number = lines.page_number(page.from, steps, count as i64);
        let whole = lines.count();
        let step = |line: i64| ((number + line).rem_euclid(whole) % length) as usize;
        Some((0..count as i64).map(step).collect())
    }
}

/// Where a page begins, and how many lines the player has counted there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MidiPage {
    pub from: Ticks,
    pub number: i64,
}

/// Where the steps of an arpeggiator begin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MidiLines {
    pub ticks: Vec<Ticks>,
    /// How many steps each of them is behind the place where the pattern begins anew, below 0 in
    /// front of the song. The step of a lane is the `rem_euclid` of this number by its length.
    /// With Restart at Chord the player counts from the chord instead.
    pub numbers: Vec<i64>,
    /// How long a step is without Swing.
    pub step: Ticks,
}

impl MidiScore {
    /// Where the clock stands best when a chord comes while the song stands at `place`: just so
    /// long before the pattern begins that the hand can put down its other keys. `None`
    /// without an arpeggiator.
    pub fn free_start(&self, place: Ticks) -> Option<Ticks> {
        let chain = self.chain();
        let i = chain.stages.iter().position(Stage::is_arp)?;
        let start = if chain.stages[i].value(arp::RESTART, place) == arp::SONG {
            let stretch = chain.bars.stretch(place);
            place - (place - stretch.start).rem_euclid(stretch.bar)
        } else {
            chain.lines(i, place, place).origin
        };
        Some(start - chain.gather(place))
    }
}

impl MidiPlayer {
    /// The next tick from `at` on at which a line is struck: one that was not yet, at once if
    /// the chord has only just missed it.
    pub(super) fn strike(&self, chain: &MidiChain, i: usize, at: Ticks) -> Ticks {
        let lines = chain.lines(i, at, at);
        let caught = Ticks::from(chain.stages[i].value(arp::CATCH, at)) * TICKS_PER_SHOWN_TICK;
        let caught = caught.min(lines.pair / 8);
        let began = self.keys.began[i];
        let late = |line: Ticks| {
            let gather = chain.gather(self.stands.unwrap_or(line));
            let is_near = line - gather < began && began <= line + caught;
            if caught == 0 || began == line || !is_near {
                line
            } else {
                line.max((began + gather).min(line + caught))
            }
        };
        let (line, number) = lines.before(at);
        if line > self.keys.played[i] && late(line) >= at {
            late(line)
        } else {
            late(lines.after(number).0)
        }
    }

    /// When a chord strikes for the first time that still waits for its other keys.
    pub(super) fn waits(&self, chain: &MidiChain, i: usize, at: Ticks) -> Option<Ticks> {
        let is_on = self.stands.is_some() || chain.stages[i].value(arp::CATCH, at) != 0;
        let strike = self.keys.next[i].filter(|_| self.keys.count[i] == 0 && is_on)?;
        let last = self.keys.began[i] + chain.gather(self.stands.unwrap_or(strike));
        (at..=last).contains(&strike).then_some(strike)
    }

    /// Strikes the line at `at`, if there is one. Returns which step of the pattern it is.
    pub(super) fn step(&mut self, chain: &MidiChain, i: usize, at: Ticks) -> Option<usize> {
        let s = &chain.stages[i];
        let p = |n| s.value(n, at);
        self.keys.next[i] = None;
        if p(arp::LATCH) == 0 {
            for owner in [PLAN, LIVE] {
                if !self.keys.pedal[owner] {
                    self.lift(i, owner);
                }
            }
        }
        let mut keys = [0u8; 128];
        let voices = &self.voices[i * 128..(i + 1) * 128];
        let mut n = 0;
        for (k, v) in voices.iter().enumerate() {
            if latest(v).velocity > 0 {
                keys[n] = k as u8;
                n += 1;
            }
        }
        // A note that is tied over the next lines ends with its key, also with the last one.
        if n == 0 && (s.pattern.is_none() || !self.sounds(i + 1)) {
            return None;
        }
        let strike = self.strike(chain, i, at);
        if strike != at {
            self.keys.next[i] = Some(strike);
            return None;
        }
        let lines = chain.lines(i, at, at);
        let (line, number) = lines.before(at);
        let by_chord = p(arp::RESTART) == arp::CHORD;
        let step = if by_chord { self.keys.count[i] } else { number };
        if n != 0 {
            // A line that has passed without a key can still be caught.
            self.keys.played[i] = line;
        }
        self.keys.count[i] += 1;
        self.keys.next[i] = Some(self.strike(chain, i, at + 1));
        let shown = Some(step.rem_euclid(p(arp::STEPS).into()) as usize);

        let kind = s.lane(StepLane::Kind, step, at) as i32;
        if kind == step::TIE {
            self.end_tied(i, at, false);
            return shown;
        }
        if by_chord && step == 0 {
            // The pattern begins anew, so the ties of the chord before lead nowhere.
            self.end_tied(i, at, true);
        }
        let loudness = s.lane(StepLane::Velocity, step, at);
        if n == 0 || kind == step::REST || loudness == 0 {
            return shown;
        }
        let luck = s.luck(arp::SEED, at);
        let chance = s.lane(StepLane::Chance, step, at) * i64::from(p(arp::CHANCE));
        let number_of_chance = StepLane::Chance.first();
        if !s.lets_all && below(luck.draw(line, 0, number_of_chance, 0), 10_000) >= chance {
            return shown;
        }

        let (low, high) = (keys[0], keys[n - 1]);
        let keys = &mut keys[..n];
        if p(arp::ORDER) == 4 {
            let voices = &self.voices[i * 128..(i + 1) * 128];
            keys.sort_unstable_by_key(|k| {
                let v = latest(&voices[*k as usize]);
                (v.start, v.output)
            });
        }
        let place_of = |key| keys.iter().position(|k| *k == key).unwrap_or(0);
        let lowest = place_of(low);
        let highest = place_of(high) + n * (p(arp::OCTAVES) as usize - 1);
        let places = match kind {
            step::CHORD => 0..n,
            step::LOW => lowest..lowest + 1,
            step::HIGH => highest..highest + 1,
            _ => {
                let places = Places {
                    stage: s,
                    at,
                    count: n as i64 * i64::from(p(arp::OCTAVES)),
                    line,
                    origin: if by_chord {
                        self.keys.began[i]
                    } else {
                        lines.origin
                    },
                    low,
                    lowest: lowest as i64,
                    highest: highest as i64,
                };
                let place = places.of(s.notes_before(step, at)) as usize;
                place..place + 1
            }
        };

        // With the numbers behind the strike, as they decide when the next one comes.
        let mut ahead = chain.lines(i, line, at + 1);
        let (_, mut number) = ahead.before(line);
        let next = ahead.after(number).0;
        let gate = |from: Ticks, to: Ticks, step| {
            let length = s.lane(StepLane::Length, step, at) * i64::from(p(arp::LENGTH));
            ((to - from) * (length + 100 * i64::from(p(arp::LEGATO))) / 10_000).max(1)
        };
        // The end of the last step that is tied to this one, also behind the bar line.
        let mut tied = None;
        let mut last = step;
        for _ in 1..p(arp::STEPS) {
            let (line, following) = ahead.after(number);
            last = if by_chord { last + 1 } else { following };
            if s.lane(StepLane::Kind, last, at) as i32 != step::TIE {
                break;
            }
            if line == ahead.end {
                ahead = chain.lines(i, line, at + 1);
            }
            number = following;
            tied = Some(line + gate(line, ahead.after(number).0, last));
        }

        let transposed = s.lane(StepLane::Pitch, step, at) as i32;
        // A step makes at most 128 strikes, so there is always room for them.
        let hits = s
            .lane(StepLane::Hits, step, at)
            .min(128 / places.len() as i64);
        for hit in 0..hits {
            let from = line + hit * (next - line) / hits;
            let to = line + (hit + 1) * (next - line) / hits;
            // The chord came too late for this one.
            if 2 * (at - from) > to - from {
                continue;
            }
            let strike = from.max(at);
            let gate = gate(from, to, step);
            // Struck late, it ends on time, but it is not shorter if there is room.
            let end = (from + gate).max((strike + gate).min(to));
            let tie = tied.filter(|_| hit == hits - 1);
            let end = tie.unwrap_or(end);
            for place in places.clone() {
                let key = keys[place % n];
                let pair = self.voices[i * 128 + usize::from(key)];
                let velocity = rounded(i64::from(latest(&pair).velocity) * loudness, 100);
                let owner = if pair[LIVE].velocity != 0 { LIVE } else { PLAN };
                let mut pitch = i32::from(key) + 12 * (place / n) as i32 + transposed;
                while pitch > 127 {
                    pitch -= 12;
                }
                while pitch < 0 {
                    pitch += 12;
                }
                self.keys.serial += 1;
                let token = self.keys.serial * 128 + u64::from(key);
                let token = if tie.is_some() { token | TIED } else { token };
                let velocity = velocity.clamp(1, 127) as u8;
                self.schedule(strike, i + 1, pitch as u8, velocity, token, owner);
                self.schedule(end, i + 1, pitch as u8, 0, token, owner);
            }
        }
        shown
    }

    /// On a line that is tied to the one before, the notes end whose key nobody holds any more.
    fn end_tied(&mut self, i: usize, at: Ticks, only_tied: bool) {
        for pitch in 0..128 {
            for owner in [PLAN, LIVE] {
                let note = self.voices[(i + 1) * 128 + pitch][owner];
                let key = i * 128 + (note.token % 128) as usize;
                if note.velocity != 0
                    && (!only_tied || note.token & TIED != 0)
                    && latest(&self.voices[key]).velocity == 0
                {
                    self.schedule(at, i + 1, pitch as u8, 0, note.token, owner);
                }
            }
        }
    }
}

/// Finds the next note among the keys in all octaves.
struct Places<'a> {
    stage: &'a Stage,
    at: Ticks,
    /// Keys times octaves.
    count: i64,
    line: Ticks,
    /// Where the pattern has begun.
    origin: Ticks,
    /// The lowest key.
    low: u8,
    /// Where the lowest and the highest key stand, by pitch.
    lowest: i64,
    highest: i64,
}

impl Places<'_> {
    /// The place of the `m`th note since the pattern began.
    fn of(&self, m: i64) -> i64 {
        let n = self.count;
        let half = m.div_euclid(2);
        match self.stage.value(arp::VARIATION, self.at) {
            // There and Back. Up & Down does that itself.
            1 => {
                let x = m.rem_euclid(2 * n);
                let x = x.min(2 * n - 1 - x);
                match self.order() {
                    2 => x,
                    _ => self.walk(m.div_euclid(2 * n) * n + x, n),
                }
            }
            // Outside In
            2 => match self.walk(m, n) {
                x if x % 2 == 0 => x / 2,
                x => n - 1 - x / 2,
            },
            // Leapfrog
            3 => self.walk(half + 2 * m.rem_euclid(2), n),
            // Low Pedal, High Pedal
            pedal @ (4 | 5) => {
                let fixed = if pedal == 4 {
                    self.lowest
                } else {
                    self.highest
                };
                if m.rem_euclid(2) == 0 || n == 1 {
                    return fixed;
                }
                let x = self.walk(half, n - 1);
                x + i64::from(x >= fixed)
            }
            // Twice
            6 => self.walk(half, n),
            // Shuffled, Shuffled Once
            mixed @ (7 | 8) => self.shuffled(m, mixed == 8),
            _ if self.order() == 3 => {
                let luck = self.stage.luck(arp::SEED, self.at);
                (luck.old(self.line, self.low) % n as u64) as i64
            }
            _ => self.walk(m, n),
        }
    }

    fn order(&self) -> i32 {
        self.stage.value(arp::ORDER, self.at)
    }

    /// One after the other in the chosen order, among `n`.
    fn walk(&self, j: i64, n: i64) -> i64 {
        match self.order() {
            1 => n - 1 - j.rem_euclid(n),
            2 => {
                let x = j.rem_euclid((2 * n - 2).max(1));
                x.min(2 * n - 2 - x)
            }
            3 => {
                let luck = self.stage.luck(arp::SEED, self.at);
                below(luck.draw(self.origin, 0, 3000, j as u16), n)
            }
            _ => j.rem_euclid(n),
        }
    }

    /// Each note once before any comes again, and none twice in a row where a round ends.
    fn shuffled(&self, m: i64, once: bool) -> i64 {
        let n = self.count as usize;
        let round = m.div_euclid(self.count);
        let luck = self.stage.luck(arp::SEED, self.at);
        let place = if once { ONCE } else { self.origin + round };
        // The first draw of a round decides its last note.
        let draw = |place, i: usize| {
            let draw = luck.draw(place, 0, 4000, i as u16);
            below(draw, i as i64 + 1) as usize
        };
        let mut order = [0u16; PLACES];
        for (i, place) in order[..n].iter_mut().enumerate() {
            *place = i as u16;
        }
        for i in (1..n).rev() {
            order.swap(i, draw(place, i));
        }
        if !once && round > 0 && n > 2 && usize::from(order[0]) == draw(place - 1, n - 1) {
            order.swap(0, 1);
        }
        i64::from(order[m.rem_euclid(self.count) as usize])
    }
}
