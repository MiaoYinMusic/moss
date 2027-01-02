//! A chord is struck on each beat, and a hand pulls Swing or Strum.

use super::bench::{Bench, held};
use super::*;
use family::cost::{Case, Heard, PACE, Setup};
use live::News;

pub(in crate::effect_panel::family) fn arpeggiator() -> Case {
    Case {
        face: Face::Midi(MidiEffect::Arpeggiator),
        open: Open::default(),
        sound: Sound::default(),
        setup: Setup::Number((arpeggiator::SWING, 60., 10.), |_| {
            Box::new(song(MidiEffect::Arpeggiator, &[57, 60, 64]))
        }),
    }
}

pub(in crate::effect_panel::family) fn chord() -> Case {
    Case {
        face: Face::Midi(MidiEffect::Chord),
        open: Open::default(),
        sound: Sound::default(),
        setup: Setup::Number((chord::STRUM, 480., 400.), |_| {
            Box::new(song(MidiEffect::Chord, &[60]))
        }),
    }
}

fn song(effect: MidiEffect, keys: &[u8]) -> Bench {
    let mut bench = Bench::new(effect, &[]);
    let beats = (0..32).map(f64::from);
    let notes = beats.flat_map(|beat| keys.iter().map(move |&key| held(key, beat, beat + 0.9)));
    bench.notes = notes.collect();
    bench
}

impl Heard for Bench {
    fn play(&mut self) {
        // Two beats in a second.
        self.play_to(self.beat + 2. / PACE as f64);
    }

    fn pull(&mut self, id: u16, value: f64) {
        self.values.insert(id, value);
    }

    fn tell(&self, hear: &mut dyn FnMut(&News)) {
        hear(&self.news());
    }
}
