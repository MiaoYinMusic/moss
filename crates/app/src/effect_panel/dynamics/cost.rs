//! A loud and a soft hit in turns, and a hand pulls Threshold.

use super::bench::{Bench, RATE};
use super::*;
use family::Open;
use family::cost::{Case, Heard, PACE};

pub(in crate::effect_panel) fn compressor() -> Case {
    Case {
        face: Face::Fx(Effect::Compressor),
        sound: Sound::default,
        open: Open::default(),
        pulled: (0, -24., 12.),
        heard: || Box::new(Bench::new(Effect::Compressor, &BTreeMap::new())),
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

    fn tell(&self, hear: &mut dyn FnMut(&News)) {
        self.tell(|news| hear(news));
    }
}
