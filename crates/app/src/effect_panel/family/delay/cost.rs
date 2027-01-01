//! Drums go through a Delay, also while a hand pulls Feedback: then the walls of the echoes are made
//! again and light up.

use super::*;
use dynamics::bench::{Bench, RATE, drums};
use family::cost::{Case, Heard, PACE, Setup};

pub(in crate::effect_panel::family) fn delay(preset: &str) -> Case {
    let face = Face::Fx(Effect::Delay);
    let preset = face.presets().iter().find(|it| it.name == preset);
    let mut sound = preset.expect("one of ours").to_sound().expect("a sound");
    for knob in face.parameters() {
        sound.knobs.entry(knob.id).or_insert(knob.default);
    }
    Case {
        face,
        open: Open::default(),
        setup: Setup::Number((FEEDBACK, sound.knobs[&FEEDBACK], 5.), |sound| {
            Box::new(Echoes(Bench::new(Effect::Delay, &sound.knobs)))
        }),
        sound,
    }
}

struct Echoes(Bench);

impl Heard for Echoes {
    fn play(&mut self) {
        self.0.play(RATE as usize / PACE, &drums, None);
    }

    fn pull(&mut self, id: u16, value: f64) {
        self.0.pull(id, value);
        self.play();
    }

    fn tell(&self, hear: &mut dyn FnMut(&News)) {
        self.0.tell(|news| hear(news));
    }
}
