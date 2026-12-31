//! The effects that the synth has from the mixer. They sound the same here as there.

use super::{super::step::FRAMES, Effect, Moment};
use moss_audio_engine::{AudioProcessor, Transport};
use moss_effects::{Controls, Effect as Kind, create};
use std::time::Instant;

pub struct Borrowed {
    processor: Box<dyn AudioProcessor>,
    controls: Controls,
    /// The knobs of the synth, each with the one that it turns.
    knobs: &'static [(u16, u16)],
    /// Whether the next step takes the knobs. Each second one does, and always the same ones of
    /// a song. They glide for 20 ms anyway.
    is_due: bool,
    /// They have no use for the time.
    deadline: Instant,
}

/// The Mix of the synth is outside, so that an effect can go away by it.
const ONLY_WET: [(u16, f64); 2] = [(10, 0.), (11, 100.)];

impl Borrowed {
    fn new(kind: Kind, rate: f64, values: &[(u16, f64)], knobs: &'static [(u16, u16)]) -> Self {
        let (processor, controls) = create(kind, rate, values);
        controls.only_move();
        Self {
            processor,
            controls,
            knobs,
            is_due: true,
            deadline: Instant::now(),
        }
    }

    pub fn delay(rate: f64) -> Self {
        let knobs = &[
            (6302, 0),
            (6303, 1),
            (6304, 2),
            (6305, 3),
            (6306, 4),
            (6307, 6),
            (6308, 7),
        ];
        Self::new(Kind::Delay, rate, &ONLY_WET, knobs)
    }

    pub fn reverb(rate: f64) -> Self {
        let knobs = &[
            (6402, 0),
            (6403, 1),
            (6404, 2),
            (6405, 3),
            (6406, 4),
            (6407, 5),
        ];
        Self::new(Kind::Reverb, rate, &ONLY_WET, knobs)
    }

    /// The low and the high shelf, and one of the bands between them.
    pub fn eq(rate: f64) -> Self {
        let knobs = &[
            (6502, 201),
            (6503, 202),
            (6504, 401),
            (6505, 402),
            (6506, 701),
            (6507, 702),
        ];
        Self::new(Kind::Eq, rate, &[], knobs)
    }

    pub fn compressor(rate: f64) -> Self {
        let knobs = &[(6602, 0), (6603, 1), (6604, 3), (6605, 4), (6606, 6)];
        Self::new(Kind::Compressor, rate, &[], knobs)
    }
}

impl Effect for Borrowed {
    fn next(&mut self, now: &Moment, _: bool) {
        if self.is_due {
            for (own, twin) in self.knobs {
                let value = now.knobs.known(*own);
                // Each turn begins a new glide.
                if value != self.controls.get(*twin) {
                    self.controls.set(*twin, value);
                }
            }
        }
        self.is_due = match now.song {
            Some(frame) => frame.div_euclid(FRAMES as i64) % 2 != 0,
            None => !self.is_due,
        };
    }

    fn run(&mut self, transport: &Transport, done: usize, left: &mut [f32], right: &mut [f32]) {
        // The echoes move with the place of the song.
        let here = Transport {
            position_samples: transport.position_samples + done as i64,
            ..*transport
        };
        (self.processor).process(&here, &[], self.deadline, left, right);
    }

    fn silence(&mut self) {
        self.processor.silence();
        self.is_due = true;
    }

    fn has_pending_echo(&self) -> bool {
        self.processor.has_pending_echo()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wave::parameters::parameter;

    /// A knob of the synth has the range of the one that it turns, so its value means the same.
    /// Its menus have the same items, and room for more.
    #[test]
    fn knobs_have_twins_and_nothing_is_late() {
        for (kind, effect, count) in [
            (Kind::Delay, Borrowed::delay(48000.), 7),
            (Kind::Reverb, Borrowed::reverb(48000.), 6),
            (Kind::Eq, Borrowed::eq(48000.), 6),
            (Kind::Compressor, Borrowed::compressor(48000.), 5),
        ] {
            assert_eq!(effect.processor.latency(), 0);
            assert_eq!(effect.knobs.len(), count);
            for (own, twin) in effect.knobs {
                let [own, twin] = [parameter(*own), kind.parameter(*twin)].map(Option::unwrap);
                let menus = [own.items(), twin.items()];
                assert_eq!(menus[0], menus[1], "{} {}", own.group, own.name);
                if menus[0].is_none() {
                    assert_eq!(own.kind, twin.kind, "{} {}", own.group, own.name);
                }
                // The others are where the mixer has them.
                if kind != Kind::Eq {
                    assert_eq!((own.name, own.default), (twin.name, twin.default));
                }
            }
        }
    }
}
