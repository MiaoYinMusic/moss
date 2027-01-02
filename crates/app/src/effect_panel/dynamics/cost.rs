//! A loud and a soft hit in turns, a little later on the right, and a hand pulls the number of each
//! window that costs the most.

use super::bench::{Bench, RATE};
use super::*;
use family::Open;
use family::cost::{Case, Heard, PACE, Setup};

macro_rules! case {
    ($effect:expr, $pulled:expr) => {
        Case {
            face: Face::Fx($effect),
            open: Open::default(),
            sound: Sound::default(),
            setup: Setup::Number($pulled, |sound| Box::new(Bench::new($effect, &sound.knobs))),
        }
    };
}

/// Threshold.
pub(in crate::effect_panel) fn compressor() -> Case {
    case!(Effect::Compressor, (0, -24., 12.))
}

/// Input Gain, which moves the whole history.
pub(in crate::effect_panel) fn limiter() -> Case {
    case!(Effect::Limiter, (0, 6., 6.))
}

/// Release, for which the device plays the example again.
pub(in crate::effect_panel) fn gate() -> Case {
    case!(Effect::Gate, (4, 400., 300.))
}

/// Stereo Width.
pub(in crate::effect_panel) fn gain() -> Case {
    case!(Effect::Gain, (2, 100., 50.))
}

impl Heard for Bench {
    fn play(&mut self) {
        let hit = |n: i64| {
            let ago = n as f64 / RATE % 0.5;
            ((n as f64 * 0.03).sin() * (-8. * ago).exp()) as f32
        };
        let hits = move |n: i64| [hit(n), hit((n - 20).max(0))];
        self.play(RATE as usize / PACE, &hits, None);
    }

    fn pull(&mut self, id: u16, value: f64) {
        self.controls.set(id, value);
    }

    fn tell(&self, hear: &mut dyn FnMut(&News)) {
        self.tell(|news| hear(news));
    }
}
