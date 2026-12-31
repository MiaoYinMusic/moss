//! Whether an effect does something with its side chain. If it does not, the other track is no
//! part of its recipe, of a freeze or of a job, and may go on changing.

use super::algorithms::{EQ_TYPES, Hashed};
use crate::{Automated, Project, Slot, TrackId};

impl Project {
    /// The track that a file with this effect depends on. An EQ of Moss listens only with a band
    /// that can move: one that is on and has a Range.
    ///
    /// What is played live gets the side chain in any case. Whoever turns up a Range there hears
    /// it before the knob is let go and the song knows of it.
    pub fn heard_side_chain(&self, slot: &Slot) -> Option<TrackId> {
        let source = slot.side_chain?;
        if slot.device.built_in().is_none_or(|it| it.effect != 1) {
            return Some(source);
        }
        let curved = |knob| self.heard_curve(Automated::Knob(slot.id, knob)).is_some();
        let stored = |knob, usual| slot.knobs.get(&knob).copied().unwrap_or(usual);
        // Amount scales each Range.
        if stored(2, 100.) == 0. && !curved(2) {
            return None;
        }
        let moves = |(band, usual_type): (u16, f64)| {
            let base = band * 100;
            // The first and the last band are off in a new EQ.
            let is_on = stored(base, f64::from(u8::from((2..=7).contains(&band)))).round() != 0.;
            // Bells and shelves.
            let can_move = stored(base + 5, usual_type).round() < 3.;
            let has_range = stored(base + 8, 0.) != 0.;
            (is_on || curved(base))
                && (can_move || curved(base + 5))
                && (has_range || curved(base + 8))
        };
        (1..).zip(EQ_TYPES).any(moves).then_some(source)
    }

    /// The one that is in a recipe. Up to 0.2.13, that was each of them. With one that nobody
    /// hears, each edit of the other track would make a new print.
    pub(super) fn hashed_side_chain(&self, slot: &Slot, hashed: Hashed) -> Option<TrackId> {
        match hashed {
            Hashed::Now | Hashed::Stored => self.heard_side_chain(slot),
            Hashed::Old => slot.side_chain,
        }
    }
}
