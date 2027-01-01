//! A chord is struck on each beat, and a hand pulls one number of a MIDI effect.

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

pub(in crate::effect_panel::family) fn transposer() -> Case {
    Case {
        face: Face::Midi(MidiEffect::Transposer),
        open: Open::default(),
        sound: Sound::default(),
        setup: Setup::Number((transposer::BY, 0., 12.), |_| {
            Box::new(song(MidiEffect::Transposer, &[57, 60, 64]))
        }),
    }
}

pub(in crate::effect_panel::family) fn velocity() -> Case {
    Case {
        face: Face::Midi(MidiEffect::Velocity),
        open: Open::default(),
        sound: Sound::default(),
        setup: Setup::Number((velocity::CURVE, 0., 60.), |_| {
            Box::new(song(MidiEffect::Velocity, &[57, 60, 64]))
        }),
    }
}

pub(in crate::effect_panel::family) fn note_repeater() -> Case {
    const VELOCITY_RATIO: u16 = 4352;
    Case {
        face: Face::Midi(MidiEffect::NoteRepeater),
        open: Open::default(),
        sound: Sound::default(),
        setup: Setup::Number((VELOCITY_RATIO, 80., 20.), |_| {
            Box::new(song(MidiEffect::NoteRepeater, &[60]))
        }),
    }
}

pub(in crate::effect_panel::family) fn randomizer() -> Case {
    Case {
        face: Face::Midi(MidiEffect::Randomizer),
        open: Open::default(),
        sound: Sound::default(),
        setup: Setup::Number((randomizer::TIMING, 30., 30.), |_| {
            Box::new(song(MidiEffect::Randomizer, &[57, 60, 64]))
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
