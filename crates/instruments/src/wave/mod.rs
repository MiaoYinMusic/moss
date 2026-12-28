//! The Wave Synth: two oscillators that read wave tables, and what moves them. It works at
//! twice the rate of the song, in steps of 32 frames that go on through the blocks.

// The voices of step 5 use the rest.
#[allow(dead_code)]
mod half;
#[allow(dead_code)]
mod osc;
mod parameters;
#[allow(dead_code)]
mod step;
#[allow(dead_code)]
mod tables;
#[allow(dead_code)]
mod transform;

pub(crate) use parameters::{KNOBS, parameter};
pub use parameters::{Part, SOURCES, TARGETS, pair, pair_parameters, unpair};

use crate::Controls;
use half::Half;
use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_sound_kit::{Manual, octaves, sample_rate_or_default};
use osc::{Aim, Oscillator, Room, UNISON, Warp};
use std::time::Instant;
use step::STEP;
use tables::Table;

pub(crate) fn create(rate: f64, values: &[(u16, f64)]) -> (Box<dyn AudioProcessor>, Controls) {
    let knobs = KNOBS.iter().map(|knob| Manual::new(knob, values));
    let player = Player {
        rate: sample_rate_or_default(rate),
        table: tables::build(0).expect("the first table is always there"),
        voices: Vec::with_capacity(VOICES),
        room: Box::default(),
        halves: Default::default(),
        done: STEP,
    };
    (Box::new(player), Controls(knobs.collect()))
}

const VOICES: usize = 16;

/// Until step 5 brings the voices, each key that is down is a plain tone, and no knob turns
/// anything.
struct Player {
    rate: f64,
    table: &'static Table,
    voices: Vec<(u8, Oscillator)>,
    room: Box<Room>,
    halves: [Half; 2],
    /// How much of the step is over.
    done: usize,
}

impl Player {
    fn aim(&self, key: u8) -> Aim {
        let hz = 440. * octaves((f64::from(key) - 69.) / 12.);
        let increment = [(hz / (2. * self.rate) * 4294967296.) as u32; UNISON];
        Aim {
            table: self.table,
            warp: Warp::Off,
            position: 0.,
            amount: 0.,
            increment,
            left: [0.1; UNISON],
            right: [0.1; UNISON],
            other_table: self.table,
            other_position: 0.,
            other_increment: increment,
        }
    }

    fn event(&mut self, event: &NoteEvent) {
        let key = event.key.min(127);
        match event.kind {
            NoteKind::On { velocity } if velocity > 0. => {
                if self.voices.len() == VOICES {
                    self.voices.remove(0);
                }
                let voice = Oscillator::new(&[0], self.aim(key));
                self.voices.push((key, voice));
            }
            NoteKind::On { .. } | NoteKind::Off => self.voices.retain(|voice| voice.0 != key),
            NoteKind::Control {
                controller: 120 | 123,
                ..
            } => self.voices.clear(),
            _ => {}
        }
    }
}

impl AudioProcessor for Player {
    fn silence(&mut self) {
        self.reset();
        self.halves = Default::default();
        self.done = STEP;
    }

    fn reset(&mut self) {
        self.voices.clear();
    }

    fn process(
        &mut self,
        _: &Transport,
        notes: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let mut notes = notes.iter().peekable();
        let mut at = 0;
        while at < left.len() {
            if self.done == STEP {
                self.done = 0;
                for i in 0..self.voices.len() {
                    let aim = self.aim(self.voices[i].0);
                    self.voices[i].1.next(aim);
                }
            }
            while let Some(note) = notes.next_if(|note| note.offset as usize <= at) {
                self.event(note);
            }
            let end = (notes.peek()).map_or(left.len(), |note| note.offset as usize);
            let frames = (end.min(left.len()) - at).min((STEP - self.done) / 2);
            let mut sum = [[0.; STEP]; 2];
            for (_, voice) in &mut self.voices {
                let [mut l, mut r] = [[0.; STEP]; 2];
                voice.render(self.done, 2 * frames, &mut self.room, &mut l, &mut r);
                for i in 0..2 * frames {
                    sum[0][i] += l[i];
                    sum[1][i] += r[i];
                }
            }
            for i in 0..frames {
                left[at + i] = self.halves[0].down(sum[0][2 * i], sum[0][2 * i + 1]);
                right[at + i] = self.halves[1].down(sum[1][2 * i], sum[1][2 * i + 1]);
            }
            self.done += 2 * frames;
            at += frames;
        }
    }
}
