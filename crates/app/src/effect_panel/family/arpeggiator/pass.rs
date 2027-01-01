//! What the effect makes of the keys on one page of its pattern, in numbers and without a window.

use super::*;
use crate::effect_panel::parts::strikes::Down;
use moss_project_model::{MidiChain, PlayNote, Ticks};
use std::collections::HashSet;

/// A note that goes out, or that Chance leaves out. Times are in steps without Swing, from the
/// left edge of the page on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Bar {
    pub from: f64,
    pub to: f64,
    pub key: u8,
    pub velocity: u8,
    pub is_left_out: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Pass {
    /// When each column begins, and when the last one ends.
    pub lines: Vec<f64>,
    pub bars: Vec<Bar>,
    /// Whether a note begins where the column begins. A later hit alone does not count.
    pub sounds: Vec<bool>,
    /// Which step each column plays, for each lane.
    steps: [Vec<usize>; StepLane::ALL.len()],
    pub swung: Option<Swung>,
}

impl Pass {
    /// Which step of this lane each column plays.
    pub fn steps(&self, lane: StepLane) -> &[usize] {
        &self.steps[lane as usize]
    }
}

/// Where Swing is seen: on the second line of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Swung {
    /// That line is late.
    Second,
    /// The first line is late, and with it the whole page, so the second one comes nearer.
    First,
}

impl Swung {
    fn of(numbers: &[i64]) -> Option<Self> {
        let &[first, second, ..] = numbers else {
            return None;
        };
        // The pattern can begin anew between the two.
        (second == first + 1).then_some(match first.rem_euclid(2) {
            0 => Self::Second,
            _ => Self::First,
        })
    }

    /// The place of the line with this Swing.
    pub fn x(self, swing: f64, width: f32) -> f32 {
        let late = swing as f32 / 50.;
        let steps = match self {
            Self::Second => late,
            Self::First => 2. - late,
        };
        LEFT + steps * width
    }

    pub fn swing(self, x: f32, width: f32) -> f64 {
        let steps = (x - LEFT) / width;
        let late = match self {
            Self::Second => steps,
            Self::First => 2. - steps,
        };
        parameter(SWING).clamp(f64::from(late) * 50.)
    }
}

/// What a [`Pass`] is made of.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Asked {
    pub chain: MidiChain,
    pub keys: Vec<Down>,
    pub page: MidiPage,
    /// The keys came at these times. Else they are all there as the page begins.
    pub is_chord: bool,
    pub count: usize,
    /// Chance can leave something out.
    pub is_chancy: bool,
}

impl Asked {
    /// The pass, and how many ticks a step has.
    pub fn answer(&self) -> Option<(Pass, Ticks)> {
        let lines = self.chain.lines_from(self.page.from, self.count + 1)?;
        let (until, begins) = lines.ticks.split_last()?;
        let held = self.keys.iter().map(|down| PlayNote {
            start: if self.is_chord {
                down.tick
            } else {
                self.page.from
            },
            end: *until,
            key: down.key,
            velocity: down.velocity,
            hold: Default::default(),
        });
        let held: Vec<_> = held.collect();
        let plays = |chain: MidiChain| {
            let mut notes = chain.plays(&held, *until);
            notes.retain(|note| note.start >= self.page.from);
            notes
        };
        let notes = plays(self.chain.clone());
        let starts: HashSet<_> = notes.iter().map(|note| note.start).collect();
        let others = self
            .is_chancy
            .then(|| plays(self.chain.clone().letting_all()));
        let others = others.into_iter().flatten();
        let others = others.filter(|note| !starts.contains(&note.start));

        let time = |tick: Ticks| (tick - self.page.from) as f64 / lines.step as f64;
        let bar = |note: PlayNote, is_left_out| Bar {
            from: time(note.start),
            to: time(note.end),
            key: note.key,
            velocity: note.velocity,
            is_left_out,
        };
        let mut steps = <[Vec<usize>; StepLane::ALL.len()]>::default();
        for lane in StepLane::ALL {
            steps[lane as usize] = self.chain.steps_of(lane, self.page, self.count)?;
        }
        let pass = Pass {
            lines: lines.ticks.iter().map(|tick| time(*tick)).collect(),
            bars: (notes.iter().map(|note| bar(*note, false)))
                .chain(others.map(|note| bar(note, true)))
                .collect(),
            sounds: begins.iter().map(|tick| starts.contains(tick)).collect(),
            steps,
            swung: Swung::of(&lines.numbers),
        };
        Some((pass, lines.step))
    }
}

/// The notes of the walk alone: eight steps without the lanes, without luck and without a place
/// where it begins anew.
pub(super) fn walk(values: &BTreeMap<u16, f64>, others: &[(u16, f64)]) -> Vec<u8> {
    let mut knobs = values.clone();
    knobs.retain(|id, _| StepLane::of(*id).is_none());
    knobs.extend([(CHANCE, 100.), (RESTART, SONG)]);
    knobs.extend(others.iter().copied());
    let chain = MidiChain::alone(MidiEffect::Arpeggiator, &knobs);
    let asked = Asked {
        chain,
        keys: example(),
        page: MidiPage::default(),
        is_chord: false,
        count: 8,
        is_chancy: false,
    };
    let bars = asked.answer().map(|(pass, _)| pass.bars);
    bars.unwrap_or_default().iter().map(|bar| bar.key).collect()
}
