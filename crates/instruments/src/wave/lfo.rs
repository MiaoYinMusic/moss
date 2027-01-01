//! LFOs: slow waves that move knobs. The window draws them with the same functions.

use super::parameters::Values;
use moss_audio_engine::Transport;
use moss_project_model::Bend;
use moss_sound_kit::sine;

/// A phase counts in these parts of a cycle, and behind them whole cycles. So nothing is lost
/// on a long way, and it does not matter where the way began.
pub const CYCLE: u128 = 1 << 64;

/// Beats are counted in these parts. Each length in the menu Note has a whole number of them.
const PARTS: f64 = (3 << 22) as f64;

fn parts(beats: f64) -> i128 {
    // The odd digits have the same reason as in `Player::place`.
    (beats * PARTS + 0.504_123_457).floor() as i128
}

/// How fast the song goes.
#[derive(Clone, Copy, Default)]
pub struct Tempo {
    pub beats_per_frame: f64,
    /// In [`PARTS`].
    bar: i128,
}

impl Tempo {
    pub fn new(transport: &Transport, rate: f64) -> Self {
        let (beats, note) = transport.time_signature;
        let bar = 4. * f64::from(beats.max(1)) / f64::from(note.max(1));
        Self::at(transport.bpm / (60. * rate), bar)
    }

    fn at(beats_per_frame: f64, bar: f64) -> Self {
        Self {
            beats_per_frame,
            bar: (bar * PARTS) as i128,
        }
    }

    fn cycles(&self, note: u32) -> f64 {
        self.beats_per_frame * PARTS / self.length(note) as f64
    }

    /// Of a place in the menu Note, in [`PARTS`].
    fn length(&self, note: u32) -> i128 {
        match note.checked_sub(BARS) {
            None => ([4, 6, 9][note as usize % 3] << 17) << (note / 3),
            Some(n) => self.bar.max(1) << (n + 1),
        }
    }
}

/// The tempo-synced frequency, in cycles per second.
pub fn note_rate(note: u32, bpm: f64, quarters_per_bar: f64) -> f64 {
    Tempo::at(bpm / 60., quarters_per_bar).cycles(note)
}

/// From this place on in the menu Note it is bars: 2, 4 and 8.
const BARS: u32 = 21;

/// The places in the menu Mode, behind Free.
const RETRIGGER: f64 = 1.;
const ONCE: f64 = 2.;

/// An LFO as its knobs set it. Rate and Phase are not here, because sources move them.
pub struct Lfo {
    pub shape: usize,
    pub mode: f64,
    /// A place in the menu Note. `None` without Sync.
    pub note: Option<u32>,
    pub points: Points,
}

impl Lfo {
    /// Number `n`, counted from 0.
    pub fn new(n: usize, knobs: &Values) -> Self {
        let knob = |number| knobs.of(4400 + 100 * n as u16 + number);
        Self {
            shape: knob(0) as usize,
            mode: knob(4),
            note: (knob(2) != 0.).then_some(knobs.known(4403 + 100 * n as u16) as u32),
            points: Points::new(n, |id| knobs.of(id)),
        }
    }

    /// Whether the song moves it and not each note its own.
    pub fn is_free(&self) -> bool {
        self.mode != RETRIGGER && !self.is_once()
    }

    pub(crate) fn is_once(&self) -> bool {
        self.mode == ONCE
    }

    /// How far it goes in a frame. `rate` is in cycles, and Sync does not listen to it.
    pub fn speed(&self, rate: f64, tempo: &Tempo) -> u64 {
        let cycles = match self.note {
            Some(note) => tempo.cycles(note),
            None => rate,
        };
        (cycles * CYCLE as f64) as u64
    }

    /// Where it is so many frames behind the beginning of a block, if the song says that.
    pub fn place(&self, transport: &Transport, tempo: &Tempo, frames: i64) -> Option<u128> {
        let note = self.note.filter(|_| transport.playing)?;
        let beats = transport.position_beats + frames as f64 * tempo.beats_per_frame;
        let mut way = parts(beats);
        if note >= BARS {
            // Bars may have had other lengths before.
            way += i128::from(transport.bar) * tempo.bar - parts(transport.bar_start_beats);
        }
        Some((way * CYCLE as i128).div_euclid(tempo.length(note)) as u128)
    }

    /// The number of a cycle, and how much of it is over, from 0 to 1.
    pub fn phase(&self, way: u128) -> (u32, f64) {
        if self.is_once() && way >= CYCLE {
            return (0, 1.);
        }
        ((way >> 64) as u32, way as u64 as f64 / CYCLE as f64)
    }

    /// From 0 to 1. `random` is drawn for the cycle.
    pub fn value(&self, phase: f64, random: f64) -> f64 {
        lfo_value(self.shape, &self.points, phase, random)
    }
}

/// The points of a drawn shape that are on, in the order of their times.
#[derive(Clone, Copy, Default)]
pub struct Points {
    points: [Point; 16],
    count: usize,
}

#[derive(Clone, Copy, Default)]
struct Point {
    /// From 0 to 1, as the level.
    time: f64,
    level: f64,
    /// Of the line that leaves it, from -1 to 1.
    curve: f64,
}

impl Points {
    /// Those of LFO `n`, counted from 0. `knob` tells where a knob stands, in its own unit.
    pub fn new(n: usize, knob: impl Fn(u16) -> f64) -> Self {
        let mut all = Self::default();
        let first = 4410 + 100 * n as u16;
        for on in (first..first + 64).step_by(4).filter(|on| knob(*on) != 0.) {
            let [time, level, curve] = [1, 2, 3].map(|part| knob(on + part) * 0.01);
            // Of two at the same time, the one with the higher number comes behind the other,
            // so a line can jump.
            let at = all.points[..all.count].partition_point(|other| other.time <= time);
            all.points[at..=all.count].rotate_right(1);
            all.points[at] = Point { time, level, curve };
            all.count += 1;
        }
        all
    }

    /// The points are on a circle: the last one leads to the first. A line that is bent all
    /// the way holds its level and then jumps, so 16 points are 16 steps. The others have the
    /// shapes of automation.
    fn at(&self, phase: f64) -> f64 {
        let points = &self.points[..self.count];
        let (Some(first), Some(last)) = (points.first(), points.last()) else {
            return 0.5;
        };
        let next = points.partition_point(|point| point.time <= phase);
        let (from, start) = match next.checked_sub(1) {
            Some(before) => (&points[before], points[before].time),
            None => (last, last.time - 1.),
        };
        let (to, end) = match points.get(next) {
            Some(to) => (to, to.time),
            None => (first, first.time + 1.),
        };
        if from.curve.abs() == 1. || start == end {
            return from.level;
        }
        let bend = Bend::new(from.curve).unwrap_or_default();
        from.level + (to.level - from.level) * bend.way((phase - start) / (end - start))
    }
}

/// An LFO at a phase from 0 to 1, where 1 is the end of a cycle. `shape` is the place in the
/// menu. `random` is what the shape Random has drawn for the cycle.
pub fn lfo_value(shape: usize, points: &Points, phase: f64, random: f64) -> f64 {
    match shape {
        0 => 0.5 + 0.5 * sine(phase),
        1 => 1. - (2. * phase - 1.).abs(),
        2 => phase,
        3 => 1. - phase,
        4 => f64::from(u8::from(phase < 0.5)),
        5 => random,
        _ => points.at(phase),
    }
}

#[cfg(test)]
mod tests {
    use super::{super::parameters::KNOBS, *};

    /// Three bars of 4/4, and then 3/4.
    #[test]
    fn bars_count_also_when_they_get_shorter() {
        for (note, bars) in [(21, 2), (22, 4), (23, 8)] {
            let mut knobs = Values(KNOBS.each_ref().map(|knob| knob.default));
            for (id, value) in [(4402, 1.), (4403, f64::from(note))] {
                let at = KNOBS.binary_search_by_key(&id, |knob| knob.id);
                knobs.0[at.unwrap()] = value;
            }
            let lfo = Lfo::new(0, &knobs);
            for bar in 0..20 {
                let (beats, start) = match bar - 3 {
                    ..0 => (4, 4 * bar),
                    after => (3, 12 + 3 * after),
                };
                let transport = Transport {
                    playing: true,
                    bpm: 120.,
                    // In the middle of the bar.
                    position_beats: f64::from(start) + 0.5 * f64::from(beats),
                    time_signature: (beats, 4),
                    bar_start_beats: start.into(),
                    bar,
                    position_samples: 0,
                    continuous_samples: 0,
                    loop_beats: None,
                };
                let tempo = Tempo::new(&transport, 48000.);
                let (_, there) = lfo.phase(lfo.place(&transport, &tempo, 0).unwrap());
                let wanted = (f64::from(bar % bars) + 0.5) / f64::from(bars);
                assert!((there - wanted).abs() < 1e-6, "{bar} of {bars}: {there}");
            }
        }
    }
}
