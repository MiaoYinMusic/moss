//! With which algorithm Moss plays one of its effects now. It is a part of each recipe.

use crate::{Project, Slot};

/// What the hash of an effect says about its algorithm.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Algorithms {
    Numbered,
    /// As all versions up to 0.2.13 have hashed it. What they have made is another sound, but
    /// it is still the nearest to somebody's plug-in behind such an effect.
    LeftOut,
}

/// Goes up whenever the same knobs sound different, or two people would take each other's
/// files for their own sound. `None` as long as an effect plays what 0.2.13 has played with
/// these settings: then no recipe changes. `knob` gives what is stored, `curved` says whether a
/// curve moves it.
fn algorithm_of(
    effect: u16,
    knob: impl Fn(u16) -> Option<f64>,
    curved: impl Fn(u16) -> bool,
) -> Option<u8> {
    match effect {
        // Gain: Channel, Mid Level, Side Level, Bass Mono and DC Filter are new, and at 0 they do
        // nothing.
        0 => (7..=11)
            .any(|id| knob(id).is_some_and(|value| value != 0.) || curved(id))
            .then_some(2),
        // Compressor, Limiter, Gate.
        2 | 5 | 6 => Some(2),
        _ => None,
    }
}

impl Project {
    /// `None` for everything that is no effect of Moss.
    pub(super) fn algorithm(&self, slot: &Slot) -> Option<u8> {
        let effect = slot.device.built_in()?.effect;
        let curved = |knob| {
            let of = crate::Automated::Knob(slot.id, knob);
            self.heard_curve(of).is_some()
        };
        algorithm_of(effect, |knob| slot.knobs.get(&knob).copied(), curved)
    }
}
