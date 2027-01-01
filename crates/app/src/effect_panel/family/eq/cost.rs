//! Eight bands, each on one side, that all follow the sound.

use super::*;

const FREQUENCIES: [f64; 8] = [70., 150., 320., 670., 1400., 3000., 6500., 12000.];

pub(super) fn bands() -> BTreeMap<u16, f64> {
    BANDS
        .into_iter()
        .enumerate()
        .flat_map(|(i, band)| {
            [
                (band.on, 1.),
                (band.kind, 0.),
                (band.frequency, FREQUENCIES[i]),
                (band.gain, 2.),
                (band.channels, if i.is_multiple_of(2) { 1. } else { 2. }),
                (band.range, -12.),
                (band.threshold, -32.),
            ]
        })
        .collect()
}

#[cfg(all(feature = "offscreen", feature = "capture"))]
pub(in crate::effect_panel) mod measure {
    use super::*;
    use crate::effect_panel::dynamics::bench::{Bench, RATE};
    use family::cost::{Case, Heard, PACE, Setup};
    use std::f64::consts::TAU;

    pub(in crate::effect_panel) fn case() -> Case {
        Case {
            face: Face::Fx(Effect::Eq),
            open: Open::default(),
            sound: Sound {
                knobs: bands(),
                ..Sound::default()
            },
            setup: Setup::Number((BANDS[4].gain, 2., 4.), |sound| {
                Box::new(Playing(Bench::new(Effect::Eq, &sound.knobs)))
            }),
        }
    }

    struct Playing(Bench);

    impl Heard for Playing {
        fn play(&mut self) {
            let sound = |frame: i64| {
                let time = frame as f64 / RATE;
                let mut sides = [0.; 2];
                for (i, frequency) in FREQUENCIES.into_iter().enumerate() {
                    let peak = 0.14 + 0.07 * (TAU * (0.4 * time + i as f64 / 8.)).sin();
                    sides[i % 2] += (peak * (TAU * frequency * time).sin()) as f32;
                }
                sides
            };
            self.0.play(RATE as usize / PACE, &sound, None);
        }

        fn pull(&mut self, id: u16, value: f64) {
            self.0.pull(id, value);
        }

        fn tell(&self, hear: &mut dyn FnMut(&News)) {
            self.0.tell(hear);
        }
    }
}
