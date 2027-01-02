//! All pads are struck twice in a second, and a hand pulls the Decay of the Crash.

use super::*;
use family::cost::{Case, Heard, PACE, Setup};
use family::live::{Ask, News};
use moss_project_session::drums::View;

pub(in crate::effect_panel) fn drums() -> Case {
    let crash = PADS.iter().position(|pad| pad.1 == "Crash");
    let crash = crash.expect("a pad of the kit");
    Case {
        face: Face::Instrument(Instrument::Drums),
        open: Open {
            chosen: Some(crash as u128),
            ..Open::default()
        },
        sound: Sound::default(),
        setup: Setup::Number((knobs_of_pad(crash)[Of::Decay as usize], 100., 50.), |_| {
            Box::new(Played::default())
        }),
    }
}

#[derive(Default)]
struct Played {
    view: View,
    /// How many pictures the song has played.
    count: usize,
}

impl Ask for Played {
    fn drums(&self) -> Option<View> {
        Some(self.view)
    }
}

impl Heard for Played {
    fn play(&mut self) {
        let view = &mut self.view;
        if self.count.is_multiple_of(PACE / 2) {
            for pad in 0..PADS.len() {
                view.hits[pad] += 1;
                view.velocities[pad] = 100;
                view.levels[pad] = 0.5;
                view.ages[pad] = 0.;
            }
        }
        self.count += 1;
        (view.ages.iter_mut()).for_each(|age| *age += 1. / PACE as f32);
        view.levels.iter_mut().for_each(|level| *level *= 0.9);
    }

    fn tell(&self, hear: &mut dyn FnMut(&News)) {
        hear(&News {
            ask: self,
            ..News::quiet(&BTreeMap::new())
        });
    }
}
