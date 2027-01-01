//! Effects that hold what rings while one of their knobs is on. The song then plays on behind the
//! end of a file, or the hold would last there for as long as the file can get.

use super::freeze_key::LONGEST_TAIL_SECONDS;
use crate::{Automated, Curve, Project, Slot, SlotId, Ticks, TrackId};
use std::ops::Range;

/// The knob with which one of Moss's effects does that.
fn hold_knob(effect: u16) -> Option<u16> {
    match effect {
        // Freeze of Reverb.
        3 => Some(20),
        // Freeze of Delay.
        4 => Some(22),
        _ => None,
    }
}

impl Project {
    fn hold_curve(&self, slot: &Slot) -> Option<&Curve> {
        let effect = slot.device.built_in().filter(|_| !slot.bypassed)?;
        self.heard_curve(Automated::Knob(slot.id, hold_knob(effect.effect)?))
    }

    /// The last point before the first hold that is on somewhere in this range: what rang there
    /// is what is held. One that has been on from the beginning has nothing to hold.
    pub fn hold_begins_after(
        &self,
        slots: impl IntoIterator<Item = SlotId>,
        range: Range<Ticks>,
    ) -> Option<Ticks> {
        let begins = |curve: &Curve| {
            let points = curve.points();
            let is_on = |value: f64| value >= 0.5;
            let mut next = points.partition_point(|point| point.0 <= range.start);
            if !is_on(curve.at(range.start as f64)) {
                let later = points[next..].iter().take_while(|it| it.0 <= range.end);
                next += later.take_while(|it| !is_on(it.1)).count();
                points.get(next).filter(|it| it.0 <= range.end)?;
            }
            let before = points[..next].iter().rfind(|it| !is_on(it.1));
            before.map(|point| point.0)
        };
        let slots = slots.into_iter().filter_map(|id| self.slot(id));
        let curves = slots.filter_map(|slot| self.hold_curve(slot));
        curves.filter_map(begins).min()
    }

    /// Up to where a file that ends at `end` can depend on the song, because a curve makes one of
    /// these effects hold a sound behind it. `None` if none does. For a print, see
    /// [`Self::print_until`].
    pub fn held_until(&self, slots: impl IntoIterator<Item = SlotId>, end: Ticks) -> Option<Ticks> {
        let tail = self.tempo.ticks_for_seconds(end, LONGEST_TAIL_SECONDS);
        let until = end + tail.ceil() as Ticks;
        self.holds_between(slots, end, until).then_some(until)
    }

    /// Whether a curve makes one of these effects hold a sound at some time from `start` to `end`.
    pub(super) fn holds_between(
        &self,
        slots: impl IntoIterator<Item = SlotId>,
        start: Ticks,
        end: Ticks,
    ) -> bool {
        let holds = |slot: &Slot| {
            let part = self.hold_curve(slot)?.cut(start, end);
            Some(part.iter().any(|(_, value, _)| *value >= 0.5))
        };
        let mut slots = slots.into_iter().filter_map(|id| self.slot(id));
        slots.any(|slot| holds(slot) == Some(true))
    }

    /// Whether a curve can make one of the effects of a strip hold a sound.
    pub(super) fn can_hold(&self, track: TrackId) -> bool {
        let mut slots = self.slots(track).iter();
        slots.any(|slot| self.hold_curve(slot).is_some())
    }
}
