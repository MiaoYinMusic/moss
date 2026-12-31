//! What the effects other than the arpeggiator make of one note.
//!
//! A release is mapped again with the numbers of its strike. So whatever depends on time has to
//! ask for the strike, or a note would never end.

use super::{
    MidiChain, MidiEffect, STEPS, Stage, chord, chord_start,
    numbers::{Luck, bell, below, rounded},
    playback::{Edge, MidiPlayer, Voice},
    random, repeat, transpose, velocity,
};
use crate::{KeySignature, TICKS_PER_SHOWN_TICK, Ticks};
use std::cmp::Reverse;

/// So many edges can wait before a repeater leaves echoes out. The rest of the queue is for what
/// one step of an arpeggiator sends at most, and for the chords that a Chord makes of echoes.
const ROOM: usize = 1792;
/// A string of a strummed chord sounds for a 1/32 at least, also if its key is gone by then.
const STRING: Ticks = 1920;
/// Echoes that come closer than 5 ms at 120 BPM are no echoes any more.
const CLOSE: Ticks = 160;

/// Where a note goes and which strike it belongs to.
#[derive(Clone, Copy)]
struct Way {
    at: Ticks,
    stage: usize,
    owner: usize,
    token: u64,
    strike: bool,
    /// How long ago this was, as [`Edge::age`].
    age: Ticks,
}

impl Way {
    /// `copy` tells the notes of one strike apart. Overlapping echoes of the same key have
    /// separate releases. Of a key that is played again, what has come before comes at once.
    fn send(self, player: &mut MidiPlayer, copy: u64, pitch: i32, velocity: i32, delay: Ticks) {
        if !(0..128).contains(&pitch) {
            return;
        }
        let velocity = if self.strike {
            velocity.clamp(1, 127) as u8
        } else {
            0
        };
        let late = delay - self.age;
        player.push(Edge {
            age: Reverse((-late).max(0) as u32),
            velocity,
            token: self.token * 32 + copy,
            ..Edge::new(
                self.at + late.max(0),
                self.stage + 1,
                pitch as u8,
                self.owner,
            )
        });
    }
}

impl MidiPlayer {
    /// Sends the strike `v`, or its release at `e`, through the stage of `e`. Returns how many
    /// echoes the strike has taken.
    pub(super) fn map(&mut self, chain: &MidiChain, e: Edge, v: Voice, strike: bool) -> u8 {
        let s = &chain.stages[e.stage];
        let way = Way {
            at: e.at,
            stage: e.stage,
            owner: e.owner,
            token: v.output,
            strike,
            age: e.age.0.into(),
        };
        let (key, loud) = (i32::from(e.key), i32::from(v.velocity));
        if let Some(keys) = s.effect.keys()
            && !(s.value(keys, v.start)..=s.value(keys + 1, v.start)).contains(&key)
        {
            way.send(self, 0, key, loud, 0);
            return 0;
        }
        match s.effect {
            MidiEffect::Chord => self.chord(chain, way, e.key, v),
            MidiEffect::Transposer => {
                if let Some(pitch) = s.transposed(key, v) {
                    way.send(self, 0, pitch, loud, 0);
                }
            }
            MidiEffect::Velocity => {
                way.send(self, 0, key, s.touched(key, loud, v.start), 0);
            }
            MidiEffect::NoteRepeater => return self.echoes(s, way, e.key, v),
            MidiEffect::Randomizer => {
                if let Some((pitch, velocity, delay)) = s.shaken(chain, e.key, v) {
                    way.send(self, 0, pitch, velocity, delay);
                }
            }
            MidiEffect::Arpeggiator => {}
        }
        0
    }

    fn chord(&mut self, chain: &MidiChain, way: Way, key: u8, v: Voice) {
        let s = &chain.stages[way.stage];
        let p = |n| s.value(n, v.start);
        // The voices in the order in which they are set, and a bass behind them.
        let mut voices = [0; 7];
        let mut n = 0;
        let mut add = |pitch| {
            voices[n] = pitch;
            n += 1;
        };
        if p(chord::MODE) == 1 {
            let first = chord_start(key);
            for (_, pitch) in s.knobs.range(first..first + 6) {
                add(*pitch as i32);
            }
        } else {
            for voice in chord::VOICES {
                let shift = p(voice);
                if shift != 25 {
                    add(i32::from(key) + shift);
                }
            }
        }
        if n == 0 {
            return;
        }
        let (voicing, strum, tilt) = (p(chord::VOICING), p(chord::STRUM), p(chord::TILT));
        if voicing != 0 {
            // All of them into the octave from the lowest note on.
            let lowest = p(chord::LOWEST);
            let root = voices[0];
            for pitch in &mut voices[..n] {
                *pitch = lowest + (*pitch - lowest).rem_euclid(12);
            }
            if matches!(voicing, 2 | 4) {
                let set = set_of(&voices[..n]);
                for pitch in &mut voices[..n] {
                    *pitch += 12 * (rank(set, *pitch) % 2);
                }
            }
            if matches!(voicing, 3 | 4) {
                voices[n] = lowest - 12 + (root - lowest).rem_euclid(12);
                n += 1;
            }
        }
        let voices = &voices[..n];
        let loud = i32::from(v.velocity);
        if strum == 0 && tilt == 0 {
            for (copy, pitch) in voices.iter().enumerate() {
                way.send(self, copy as u64, *pitch, loud, 0);
            }
            return;
        }
        let held = Ticks::from(((way.at - way.age) as u32).wrapping_sub(v.struck));
        let set = set_of(voices);
        let last = set.count_ones() as i32 - 1;
        let is_down = strum != 0 && s.strums_down(chain, v.start);
        for (copy, &pitch) in voices.iter().enumerate() {
            if !(0..128).contains(&pitch) {
                continue;
            }
            let (mut loud, mut delay) = (loud, 0);
            if last > 0 {
                let rank = rank(set, pitch);
                let share = 100 * last + tilt * (2 * rank - last);
                loud = rounded((loud * share).into(), (100 * last).into()) as i32;
                let place = if is_down { last - rank } else { rank };
                delay = TICKS_PER_SHOWN_TICK * Ticks::from(strum * place) / Ticks::from(last);
            }
            if !way.strike {
                // The strings stop with their key.
                delay = (delay + held.min(STRING) - held).max(0);
            }
            way.send(self, copy as u64, pitch, loud, delay);
        }
    }

    fn echoes(&mut self, s: &Stage, way: Way, key: u8, v: Voice) -> u8 {
        let p = |n| s.value(n, v.start);
        let mut loud = i32::from(v.velocity);
        way.send(self, 0, i32::from(key), loud, 0);
        let repeats = if way.strike {
            p(repeat::REPEATS)
        } else {
            self.keys.owed -= usize::from(v.copies);
            v.copies.into()
        };
        let (step, shift) = (p(repeat::VELOCITY), p(repeat::PITCH));
        let (ratio, spacing) = (p(repeat::RATIO), Ticks::from(p(repeat::SPACING)));
        let chance = p(repeat::CHANCE);
        // One draw for a whole chord, also if a hand plays it: the same within a 1/32.
        let luck = s.luck(repeat::SEED, v.start);
        let place = (v.start + repeat::HALF).div_euclid(2 * repeat::HALF);
        let (mut delay, mut gap) = (0, STEPS[p(repeat::INTERVAL) as usize]);
        let mut copies = 0;
        for n in 1..=repeats {
            loud = rounded((loud * ratio).into(), 100) as i32 + step;
            // Without a share, the row goes on at velocity 1 as in 0.2.13. The next effect can
            // make it loud again.
            if loud < 1 && ratio != 100 || gap < CLOSE {
                break;
            }
            if way.strike {
                // Room for this strike and its release, and for all releases to come.
                if self.waiting() + self.keys.owed + 2 > ROOM {
                    break;
                }
                self.keys.owed += 1;
            }
            delay += gap;
            gap = gap * spacing / 100;
            copies = n as u8;
            let draw = || luck.draw(place, 0, 4354, n as u16);
            if s.lets_all || chance == 100 || below(draw(), 100) < chance.into() {
                way.send(self, n as u64, i32::from(key) + n * shift, loud, delay);
            }
        }
        copies
    }
}

/// The pitches that a key can have, a bit for each.
fn set_of(pitches: &[i32]) -> u128 {
    let pitches = pitches.iter().filter(|pitch| (0..128).contains(*pitch));
    pitches.fold(0, |set, pitch| set | 1u128 << pitch)
}

/// How many of the set lie below this pitch.
fn rank(set: u128, pitch: i32) -> i32 {
    (set & ((1u128 << pitch) - 1)).count_ones() as i32
}

/// The tonic of a key, and 12 more if it is minor.
pub(super) fn song_key(key: KeySignature) -> u8 {
    key.tonic().pitch_class() + 12 * u8::from(key.is_minor())
}

impl Stage {
    /// From the highest note to the lowest one.
    fn strums_down(&self, chain: &MidiChain, strike: Ticks) -> bool {
        let unit = match self.value(chord::DIRECTION, strike) {
            0 => return false,
            1 => return true,
            2 => 7680,
            _ => 3840,
        };
        let stretch = chain.bars.stretch(strike);
        let in_bar = (strike - stretch.start).rem_euclid(stretch.bar);
        // A stroke just before the bar line belongs to the next bar, which begins with down.
        let stroke = rounded(in_bar, unit);
        stroke % 2 == 1 && stroke * unit < stretch.bar
    }

    /// `None` for a note that is left out.
    fn transposed(&self, key: i32, v: Voice) -> Option<i32> {
        let p = |n| self.value(n, v.start);
        let key = key + p(transpose::BY);
        if !(0..128).contains(&key) {
            return None;
        }
        let mut root = p(transpose::ROOT);
        let tones = match p(transpose::MORE) {
            // Chromatic is no scale, so there are no steps in it either.
            0 if p(transpose::SCALE) == 0 => return Some(key),
            0 => transpose::SCALES[p(transpose::SCALE) as usize],
            transpose::SONG_KEY => {
                root = (v.song % 12).into();
                transpose::SCALES[1 + usize::from(v.song / 12)]
            }
            transpose::OWN_NOTES => {
                root = 0;
                let tones = (0..12).filter(|tone| p(transpose::OWN + tone) != 0);
                tones.fold(0, |all, tone| all | 1 << tone)
            }
            more => transpose::MORE_SCALES[more as usize],
        };
        if tones == 0 {
            return Some(key);
        }
        let is_in = |key: i32| tones >> (key - root).rem_euclid(12) & 1 != 0;
        let key = if is_in(key) {
            key
        } else {
            let first = match p(transpose::OUTSIDE) {
                0 => -1,
                1 => 1,
                _ => return None,
            };
            let near = (1..12).flat_map(|d| [key + first * d, key - first * d]);
            near.into_iter().find(|key| is_in(*key))?
        };
        let steps = p(transpose::STEPS);
        if steps == 0 {
            return Some(key);
        }
        let tone = (key - root).rem_euclid(12);
        let below = (tones & ((1 << tone) - 1)).count_ones() as i32;
        let count = tones.count_ones() as i32;
        let (place, octaves) = (
            (below + steps).rem_euclid(count),
            (below + steps).div_euclid(count),
        );
        let to = (0..12).filter(|tone| tones >> tone & 1 != 0);
        let to = to.into_iter().nth(place as usize)?;
        Some(key - tone + 12 * octaves + to)
    }

    fn touched(&self, key: i32, loud: i32, strike: Ticks) -> i32 {
        let p = |n| i64::from(self.value(n, strike));
        let bend = 100 + rounded(99 * p(velocity::CURVE), 100);
        let above = i64::from(loud) - 1;
        let bent = 126 * above * bend;
        let bent = 1 + rounded(bent, (200 - 2 * bend) * (126 - above) + 126 * bend);
        let center = p(velocity::CENTER);
        let bent = center + rounded((bent - center) * p(velocity::DYNAMICS), 100);
        let scaled = match p(velocity::FIXED) {
            0 => (bent * p(velocity::SCALE) + 50).div_euclid(100),
            fixed => fixed,
        };
        // Towards zero, as it has always been.
        let tracked = scaled + i64::from(key - 60) * p(velocity::TRACK) / 64;
        let (least, most) = (p(velocity::LEAST), p(velocity::MOST));
        tracked.clamp(least, most.max(least)) as i32
    }

    /// Pitch, velocity and delay. `None` for a note that is left out.
    pub(super) fn shaken(&self, chain: &MidiChain, key: u8, v: Voice) -> Option<(i32, i32, Ticks)> {
        let p = |n| self.value(n, v.start);
        let luck = self.luck(random::SEED, v.start);
        let place = match p(random::EVERY) {
            0 => v.start,
            every => {
                // A chord that comes a little before the line belongs behind it.
                let ahead = v.start + random::HALF;
                let stretch = chain.bars.stretch(ahead);
                let bars = stretch.bar << (every - 1);
                v.start - (stretch.start + (ahead - stretch.start).div_euclid(bars) * bars)
            }
        };
        let chance = p(random::CHANCE);
        let is_out = || below(luck.draw(place, key, 4384, 0), 100) >= chance.into();
        if !self.lets_all && chance != 100 && is_out() {
            return None;
        }
        let r = luck.old(place, key);
        let shift = |n, bits: u64| ((r >> bits) % ((p(n) * 2 + 1) as u64)) as i32 - p(n);
        let mut delay = ((r >> 32) % (p(random::DELAY) as u64 + 1)) as i64;
        let mut loud = i32::from(v.velocity) + shift(random::VELOCITY, 16);
        let timing = p(random::TIMING);
        if timing != 0 {
            let late = 2 * timing + human(luck, place, key, 4385, timing);
            delay += i64::from(late.clamp(0, 4 * timing));
        }
        let touch = p(random::TOUCH);
        if touch != 0 {
            loud += human(luck, place, key, 4386, touch);
        }
        let pitch = i32::from(key) + shift(random::PITCH, 0);
        Some((pitch, loud, delay * TICKS_PER_SHOWN_TICK))
    }
}

/// An error as a person makes it: most of it drifts slowly, so notes that are close together
/// have nearly the same one, and a chord stays together. `amount` is its standard deviation.
fn human(luck: Luck, place: Ticks, key: u8, number: u16, amount: i32) -> i32 {
    let amount = i64::from(amount);
    let drift: i64 = (0..6u8)
        .map(|row| {
            // Each row holds its number twice as long as the one before. They change on odd
            // 1/32, away from the lines on which chords are played.
            let offset = if row == 0 { 0 } else { random::HALF << row };
            let place = (place + random::HALF + offset).div_euclid((2 * random::HALF) << row);
            bell(luck.draw(place, row, number, 0))
        })
        .sum();
    let own = bell(luck.draw(place, key, number, 1));
    // The deviation of a bell is 37837, and that of six of them 92681.
    (rounded(drift * amount, 92681) + rounded(own * amount, 4 * 37837)) as i32
}
