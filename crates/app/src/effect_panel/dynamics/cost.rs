//! A loud and a soft hit in turns, and a hand pulls Threshold.

use super::bench::{Bench, RATE};
use super::*;
use family::Open;
use family::cost::{Case, Heard, PACE, Setup};

pub(in crate::effect_panel) fn compressor() -> Case {
    Case {
        face: Face::Fx(Effect::Compressor),
        open: Open::default(),
        sound: Sound::default(),
        setup: Setup::Number((0, -24., 12.), |sound| {
            Box::new(Bench::new(Effect::Compressor, &sound.knobs))
        }),
    }
}

impl Heard for Bench {
    fn play(&mut self) {
        let hits = |n: i64| {
            let ago = n as f64 / RATE % 0.5;
            let tone = (n as f64 * 0.03).sin() * (-8. * ago).exp();
            [tone as f32; 2]
        };
        self.play(RATE as usize / PACE, &hits, None);
    }

    fn pull(&mut self, id: u16, value: f64) {
        self.controls.set(id, value);
    }

    fn tell(&self, hear: &mut dyn FnMut(&News)) {
        self.tell(|news| hear(news));
    }
}
