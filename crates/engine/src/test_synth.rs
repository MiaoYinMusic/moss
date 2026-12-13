use std::time::Instant;

use crate::{AudioProcessor, NoteEvent, NoteKind, Transport};

const VOICES: usize = 16;
const ATTACK_SECONDS: f32 = 0.005;
const RELEASE_SECONDS: f32 = 0.08;

/// A tiny built-in sine synth. It stands in for the instrument plugin until
/// one is loaded, and exercises [`AudioProcessor`] in tests.
pub struct TestSynth {
    sample_rate: f32,
    voices: [Voice; VOICES],
}

#[derive(Clone, Copy, Default)]
struct Voice {
    key: u8,
    held: bool,
    level: f32,
    target: f32,
    phase: f32,
    step: f32,
}

impl TestSynth {
    pub fn new(sample_rate: f64) -> Self {
        Self {
            sample_rate: sample_rate as f32,
            voices: [Voice::default(); VOICES],
        }
    }

    fn handle(&mut self, note: &NoteEvent) {
        match note.kind {
            NoteKind::On { velocity } => {
                let hz = 440.0 * 2f32.powf((f32::from(note.key) - 69.0) / 12.0);
                let quietest = self
                    .voices
                    .iter_mut()
                    .min_by(|a, b| (a.held, a.level).partial_cmp(&(b.held, b.level)).unwrap());
                if let Some(voice) = quietest {
                    *voice = Voice {
                        key: note.key,
                        held: true,
                        level: 0.0,
                        target: velocity * 0.2,
                        phase: 0.0,
                        step: hz / self.sample_rate,
                    };
                }
            }
            NoteKind::Off => {
                for voice in &mut self.voices {
                    if voice.held && voice.key == note.key {
                        voice.held = false;
                    }
                }
            }
            NoteKind::Control { .. } | NoteKind::PitchBend(_) | NoteKind::Pressure(_) => {}
        }
    }
}

impl AudioProcessor for TestSynth {
    fn process(
        &mut self,
        _transport: &Transport,
        notes: &[NoteEvent],
        _deadline: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let attack = 1.0 / (ATTACK_SECONDS * self.sample_rate);
        let release = 1.0 / (RELEASE_SECONDS * self.sample_rate);
        let mut notes = notes.iter().peekable();
        for (i, (l, r)) in left.iter_mut().zip(right).enumerate() {
            while let Some(note) = notes.next_if(|n| n.offset as usize <= i) {
                self.handle(note);
            }
            let mut sum = 0.0;
            for v in &mut self.voices {
                v.level = if v.held {
                    (v.level + attack * v.target).min(v.target)
                } else {
                    (v.level - release * v.target).max(0.0)
                };
                if v.level > 0.0 {
                    sum += v.level * (v.phase * std::f32::consts::TAU).sin();
                    v.phase = (v.phase + v.step).fract();
                }
            }
            *l = sum;
            *r = sum;
        }
    }
}
