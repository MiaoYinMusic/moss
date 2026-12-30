//! Effects that hold what rings while one of their knobs is on. The song then plays on behind the
//! end of a file, or the hold would last there for as long as the file can get.

use super::freeze_key::LONGEST_TAIL_SECONDS;
use super::track_renders::{Passage, Segment};
use crate::{Automated, Curve, Project, Slot, SlotId, Ticks};

/// The knob with which one of Moss's effects does that.
fn hold_knob(effect: u16) -> Option<u16> {
    match effect {
        // Freeze of Reverb.
        3 => Some(20),
        _ => None,
    }
}

impl Project {
    fn hold_curve(&self, slot: &Slot) -> Option<&Curve> {
        let effect = slot.device.built_in().filter(|_| !slot.bypassed)?;
        self.heard_curve(Automated::Knob(slot.id, hold_knob(effect.effect)?))
    }

    /// The earliest last off point of the holds that are on now. A switch that has
    /// been on from the beginning has had nothing to hold.
    pub fn hold_started_after(
        &self,
        slots: impl IntoIterator<Item = SlotId>,
        tick: Ticks,
    ) -> Option<Ticks> {
        slots
            .into_iter()
            .filter_map(|id| self.hold_curve(self.slot(id)?))
            .filter(|curve| curve.at(tick as f64) >= 0.5)
            .filter_map(|curve| {
                let points = curve.points();
                let before = points.partition_point(|(at, _, _)| *at <= tick);
                let (at, _, _) = points[..before]
                    .iter()
                    .rfind(|(_, value, _)| *value < 0.5)?;
                Some(*at)
            })
            .min()
    }

    /// Up to where a file that ends at `end` can depend on the song, because a curve makes one of
    /// these effects hold a sound behind it. `None` if none does.
    pub fn held_until(&self, slots: impl IntoIterator<Item = SlotId>, end: Ticks) -> Option<Ticks> {
        let tail = self.tempo.ticks_for_seconds(end, LONGEST_TAIL_SECONDS);
        let until = end + tail.ceil() as Ticks;
        let holds = |slot: &Slot| {
            let part = self.hold_curve(slot)?.cut(end, until);
            Some(part.iter().any(|(_, value, _)| *value >= 0.5))
        };
        let mut slots = slots.into_iter().filter_map(|id| self.slot(id));
        slots.any(|slot| holds(slot) == Some(true)).then_some(until)
    }

    /// Up to where the print of a passage behind `segment` depends on the song.
    pub fn print_end(&self, passage: &Passage, segment: &Segment) -> Ticks {
        let slots = segment.through.iter().copied();
        let held = self.held_until(slots.clone(), passage.end).or_else(|| {
            // The recipe also hears the detectors of earlier inserts in the strip.
            let mut sources = slots.filter_map(|id| self.slot(id)?.side_chain).peekable();
            sources.peek()?;
            let effects = self.upstream(sources).into_iter();
            let effects = effects.flat_map(|id| self.detector_effects(id));
            self.held_until(effects.map(|slot| slot.id), passage.end)
        });
        held.unwrap_or(passage.end)
    }
}
