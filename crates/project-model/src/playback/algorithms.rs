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
        // EQ: free, dynamic bands.
        1 => is_new_eq(knob, curved).then_some(2),
        _ => None,
    }
}

/// An EQ is on nearly every track. With the knobs that 0.2.13 had, the new one sounds the same
/// as long as no band begins, ends or changes its slope on the way, which was a thump. So most
/// of their frozen tracks and prints stay right.
fn is_new_eq(knob: impl Fn(u16) -> Option<f64>, curved: impl Fn(u16) -> bool) -> bool {
    let is_at = |id, usual: f64| knob(id).is_none_or(|value| value == usual);
    // A shelf or a bell. Curves on its On and its Gain count anyway.
    let is_heard = |base| !is_at(base + 2, 0.) && knob(base).is_none_or(|on| on != 0.);
    // Auto Gain and Amount.
    let is_new = !is_at(1, 0.) || !is_at(2, 100.) || curved(1) || curved(2);
    let is_new_band = |band: u16| {
        let base = band * 100;
        // Low cut, low shelf, bells, high shelf and high cut among the types.
        let role = [3., 1., 0., 0., 0., 0., 2., 4.][usize::from(band) - 1];
        let is_cut = band == 1 || band == 8;
        let is_shelf = band == 2 || band == 7;
        !is_at(base + 5, role)
            || !is_at(base + 7, 0.)
            || !is_at(base + 8, 0.)
            || is_cut && knob(base + 2).is_some_and(|slope| slope.fract() != 0.)
            // Those had no correction near the top.
            || is_shelf && is_heard(base) && knob(base + 3).is_some_and(|q| q > 0.7072)
            || (0..12).any(|knob| {
                // These glide as before. A cut now plays in front of the other bands.
                let is_as_before = knob == 1 && !is_cut
                    || knob == 3 && !is_cut && (!is_shelf || !is_heard(base));
                !is_as_before && curved(base + knob)
            })
    };
    if is_new || (1..=8).any(is_new_band) {
        return true;
    }
    // The high cut has played behind the bands and now plays in front of them. That is the same
    // only as long as they stand still.
    !is_at(800, 0.)
        && (2..=7)
            .map(|band| band * 100)
            .any(|base| is_heard(base) && (curved(base + 1) || curved(base + 3)))
}

impl Project {
    /// `None` for everything that is no effect of Moss.
    pub(crate) fn algorithm(&self, slot: &Slot) -> Option<u8> {
        let effect = slot.device.built_in()?.effect;
        let curved = |knob| {
            let of = crate::Automated::Knob(slot.id, knob);
            self.heard_curve(of).is_some()
        };
        algorithm_of(effect, |knob| slot.knobs.get(&knob).copied(), curved)
    }
}
