//! An Arpeggiator with a player that nobody hears, for the tests and the pictures of its window.

use super::*;
use moss_project_model::{MidiLights, MidiPlayer, Performance, PlayNote, TICKS_PER_WHOLE};
use std::time::Instant;

const BPM: f64 = 120.;
/// The song ends here.
const END: Ticks = 64 * TICKS_PER_WHOLE;

/// The song of a track on which these keys are held.
pub(super) struct Bench {
    pub values: BTreeMap<u16, f64>,
    pub beat: f64,
    pub is_playing: bool,
    /// What the song plays into it.
    pub notes: Vec<PlayNote>,
    lights: MidiLights,
    player: MidiPlayer,
}

/// A key that is held from one beat to another.
pub(super) fn held(key: u8, from: f64, to: f64) -> PlayNote {
    let [start, end] = [from, to].map(|beat| (beat * TICKS_PER_QUARTER as f64) as Ticks);
    PlayNote {
        start,
        end,
        key,
        velocity: 100,
        hold: Default::default(),
    }
}

impl Ask for Bench {
    fn chain(&self) -> Option<MidiChain> {
        Some(MidiChain::alone(MidiEffect::Arpeggiator, &self.values))
    }

    fn lights(&self) -> Option<&MidiLights> {
        Some(&self.lights)
    }

    fn place(&self) -> Option<usize> {
        Some(0)
    }
}

impl Bench {
    /// These numbers, and else those of a new one.
    pub fn new(own: &[(u16, f64)]) -> Self {
        let all = Face::Midi(MidiEffect::Arpeggiator).parameters().iter();
        let mut values: BTreeMap<_, _> = all.map(|p| (p.id, p.default)).collect();
        values.extend(own.iter().copied());
        Self {
            values,
            beat: 0.,
            is_playing: false,
            notes: Vec::new(),
            lights: MidiLights::default(),
            player: MidiPlayer::default(),
        }
    }

    /// Plays until this beat.
    pub fn play_to(&mut self, beat: f64) {
        let score = self.score();
        let (until, lights) = (self.player_at(beat), Some(&self.lights));
        (self.player).run_lit(&score, until, true, &[], lights, |_, _, _| {});
        (self.beat, self.is_playing) = (beat, true);
    }

    /// The song stands at once where it is.
    #[cfg(test)]
    pub fn stop(&mut self) {
        let score = self.score();
        self.player.reset();
        let (until, lights) = (self.player_at(self.beat), Some(&self.lights));
        (self.player).run_lit(&score, until, false, &[], lights, |_, _, _| {});
        self.is_playing = false;
    }

    fn score(&self) -> moss_project_model::MidiScore {
        let music = Performance {
            notes: self.notes.clone(),
            ..Performance::default()
        };
        MidiChain::alone(MidiEffect::Arpeggiator, &self.values).score(&music, [END])
    }

    /// It is a little ahead of what is heard.
    fn player_at(&self, beat: f64) -> Ticks {
        ((beat + 0.05) * TICKS_PER_QUARTER as f64) as Ticks
    }

    pub fn news(&self) -> News<'_> {
        News {
            heard: &self.values,
            meters: Meters::default(),
            song: Song {
                beat: self.beat,
                bpm: BPM,
                rate: 48_000.,
                is_playing: self.is_playing,
            },
            now: Instant::now(),
            ask: self,
        }
    }
}

/// A lane from its first step on.
pub(super) fn drawn(lane: StepLane, values: &[i32]) -> Vec<(u16, f64)> {
    let steps = values.iter().enumerate();
    steps
        .map(|(n, value)| (lane.id(n), f64::from(*value)))
        .collect()
}

/// The same for kinds of steps, as letters.
pub(super) fn rhythm(steps: &str) -> Vec<(u16, f64)> {
    let kinds: Vec<_> = steps.chars().filter_map(StepLane::kind).collect();
    drawn(StepLane::Kind, &kinds)
}
