//! Effects that hold what rings while one of their knobs is on. The song then plays on behind the
//! end of a file, or the hold would last there for as long as the file can get.

use super::freeze_key::LONGEST_TAIL_SECONDS;
use super::track_renders::{Passage, Segment};
use crate::{Automated, Project, Slot, SlotId, Ticks};

/// The knob with which one of Moss's effects does that.
fn hold_knob(effect: u16) -> Option<u16> {
    match effect {
        // Freeze of Reverb.
        3 => Some(20),
        _ => None,
    }
}

impl Project {
    /// Up to where a file that ends at `end` can depend on the song, because a curve makes one of
    /// these effects hold a sound behind it. `None` if none does.
    pub fn held_until(&self, slots: impl IntoIterator<Item = SlotId>, end: Ticks) -> Option<Ticks> {
        let tail = self.tempo.ticks_for_seconds(end, LONGEST_TAIL_SECONDS);
        let until = end + tail.ceil() as Ticks;
        let holds = |slot: &Slot| {
            let effect = slot.device.built_in().filter(|_| !slot.bypassed)?;
            let knob = Automated::Knob(slot.id, hold_knob(effect.effect)?);
            let part = self.heard_curve(knob)?.cut(end, until);
            Some(part.iter().any(|(_, value, _)| *value >= 0.5))
        };
        let mut slots = slots.into_iter().filter_map(|id| self.slot(id));
        slots.any(|slot| holds(slot) == Some(true)).then_some(until)
    }

    /// Up to where the print of a passage behind `segment` depends on the song.
    pub fn print_end(&self, passage: &Passage, segment: &Segment) -> Ticks {
        let held = self.held_until(segment.through.iter().copied(), passage.end);
        held.unwrap_or(passage.end)
    }
}
