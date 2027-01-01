//! With which algorithm Moss plays a device or a recording now. It is a part of what a print
//! and a frozen track are known by.

use std::collections::BTreeSet;

use crate::{Automated, Device, Project, Slot};

/// For what a sound is hashed.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Hashed {
    /// For what is heard now. So it has the number of the algorithm.
    Now,
    /// For the recipe that is stored with a print. All versions up to 0.2.13 find it by that, too,
    /// and they know no numbers. But they would take one print for several that sound different
    /// only by what they do not know: a place in the song, or recordings that take turns. Such a
    /// thing is in it, so that they do not find the print.
    Stored,
    /// As those versions have hashed it. What they have made can be another sound, but it is
    /// still the nearest to somebody's plug-in behind such a device.
    Old,
}

/// The types of the bands of a new EQ: low cut, low shelf, bells, high shelf and high cut.
pub(super) const EQ_TYPES: [f64; 8] = [3., 1., 0., 0., 0., 0., 2., 4.];

/// Since 0.2.15, Slicing cuts at the start of an attack so the rise moves with the hit.
pub(super) const SLICING_ALGORITHM: &[u8] = b"moss slicing 2";

/// Goes up whenever the same knobs sound different, or two people would take each other's
/// files for their own sound. `None` as long as an effect plays what 0.2.13 has played with
/// these settings: then no recipe changes. `knob` gives what is stored, `curved` says whether a
/// curve moves it.
fn algorithm_of_effect(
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
        // EQ: free, dynamic bands.
        1 => is_new_eq(knob, curved).then_some(2),
        // Compressor, Reverb, Delay, Limiter, Gate.
        2..=6 => Some(2),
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
        let role = EQ_TYPES[usize::from(band) - 1];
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
    /// Built-in devices in use whose algorithms changed after Moss 0.2.14.
    pub fn devices_with_new_sound(&self) -> impl Iterator<Item = &str> {
        let changed = move |slot: &&Slot| !slot.bypassed && self.algorithm(slot).is_some();
        let mut deleted = self
            .strips
            .keys()
            .copied()
            .filter(move |&track| self.track(track).is_none())
            .flat_map(move |track| self.first_segment(track))
            .filter(changed)
            .peekable();
        // A region pinned to a file keeps that sound when the old strip changes.
        let borrowed: BTreeSet<_> = if deleted.peek().is_some() {
            self.clips()
                .filter(|clip| clip.pinned.and_then(|id| self.version(id)).is_none())
                .map(|clip| clip.sound_from)
                .collect()
        } else {
            BTreeSet::new()
        };
        self.strips
            .iter()
            .filter(move |(track, _)| self.track(**track).is_some())
            .flat_map(|(_, slots)| slots)
            .filter(changed)
            .chain(deleted.filter(move |slot| borrowed.contains(&slot.track)))
            .map(|slot| slot.device.name())
    }

    /// `None` for what sounds as in 0.2.13, and for all that is not of Moss. A new sound of the
    /// Wave Synth has its number in `freeze_key.rs`.
    pub(crate) fn algorithm(&self, slot: &Slot) -> Option<u8> {
        let effect = match slot.device {
            // Drums and Sampler.
            Device::Instrument { number: 1 | 2, .. } => return Some(2),
            _ => slot.device.built_in()?.effect,
        };
        let curved = |knob| self.heard_curve(Automated::Knob(slot.id, knob)).is_some();
        algorithm_of_effect(effect, |knob| slot.knobs.get(&knob).copied(), curved)
    }
}
