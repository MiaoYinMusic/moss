//! Zones of a Sampler that somebody pulls in its window. This computer plays them as the hand has
//! them. They go into the song when it lets go, and until then nobody else has them: no bounce,
//! no frozen track and none of the others.

use std::sync::atomic::Ordering;
use std::time::Duration;

use moss_project_model::{Project, SliceEdit, SlotId, Sound, Zone, ZoneId};

use super::Preview;
use crate::{Session, SessionError};

/// There is one hand, so it holds zones of one Sampler.
#[derive(Default)]
pub(super) struct HeldZones {
    slot: Option<SlotId>,
    /// One pull can move several, such as both slices at a border.
    zones: Vec<(ZoneId, Zone)>,
    /// What the song had for them when the hand pulled last.
    from: Vec<(ZoneId, Zone)>,
    /// The Sampler does not know it yet.
    pub is_new: bool,
}

impl HeldZones {
    /// Those of this slot, for [`Project::sounds_with`].
    pub fn of(&self, slot: SlotId) -> &[(ZoneId, Zone)] {
        match self.slot == Some(slot) {
            true => &self.zones,
            false => &[],
        }
    }

    fn holds(&self, id: ZoneId) -> bool {
        self.zones.iter().any(|(held, _)| *held == id)
    }

    /// As this computer plays it.
    fn sound(&self, project: &Project, id: ZoneId) -> Option<(SlotId, Sound)> {
        let (slot, _) = project.zone(id)?;
        let mut sounds = project.sounds_with(slot, self.of(slot));
        Some((slot, sounds.find(|sound| sound.id == id)?))
    }
}

/// How often a zone that is listened to begins anew while a hand pulls it.
const BEGINS_ANEW: Duration = Duration::from_millis(100);

impl Session {
    /// Lets this computer hear a zone as a hand has it now. [`Self::change_zone`] with the same
    /// zone writes it, and [`Self::let_go_of_zones`] gives it up. What cannot be written is not
    /// heard either, and the sound stays as it was before this step.
    pub fn hold_zone(&mut self, id: ZoneId, zone: Zone) -> Result<(), SessionError> {
        let slicing = self.is_slicing(id);
        let zones = self.project().pulled(id, zone, slicing)?;
        self.hold_zones(id, zones);
        Ok(())
    }

    /// The same for [`SliceEdit::Move`] and [`SliceEdit::Shift`]. [`Self::edit_slices`] writes it.
    pub fn hold_slices(&mut self, id: ZoneId, edit: &SliceEdit) -> Result<(), SessionError> {
        let zones = self.project().slid(id, edit)?;
        self.hold_zones(id, zones);
        Ok(())
    }

    fn hold_zones(&mut self, id: ZoneId, zones: Vec<(ZoneId, Zone)>) {
        let project = self.project();
        let Some((slot, _)) = project.zone(id) else {
            return;
        };
        let from = |(id, _): &(ZoneId, Zone)| Some((*id, *project.zone(*id)?.1));
        let held = HeldZones {
            slot: Some(slot),
            from: zones.iter().filter_map(from).collect(),
            zones,
            is_new: true,
        };
        match self.can_hold(slot) {
            true => self.sounds.slots.held_zones = held,
            false => self.let_go_of_zones(),
        }
    }

    /// Nobody hears a zone in a hand from a device that is off or a track that is frozen.
    fn can_hold(&self, slot: SlotId) -> bool {
        let editor = &self.core.editor;
        let slot = editor.project().slot(slot);
        slot.is_some_and(|slot| !slot.bypassed && !editor.is_frozen(slot.track))
    }

    /// From now on this computer plays what the song has.
    pub fn let_go_of_zones(&mut self) {
        let held = &mut self.sounds.slots.held_zones;
        if held.slot.is_some() {
            *held = HeldZones {
                is_new: true,
                ..HeldZones::default()
            };
        }
    }

    /// Before each tick of the sounds: a hand does not hold on to what somebody else has changed
    /// or removed, nor to another song.
    pub(crate) fn check_held_zones(&mut self) {
        let held = &self.sounds.slots.held_zones;
        let Some(slot) = held.slot else {
            return;
        };
        let project = self.project();
        let is_there = |(id, zone): &(ZoneId, Zone)| project.zone(*id) == Some((slot, zone));
        if !(held.from.iter().all(is_there) && self.can_hold(slot)) {
            self.let_go_of_zones();
        }
    }

    /// What plays when somebody listens to this zone alone.
    pub(super) fn zone_heard(&self, id: ZoneId) -> Option<(SlotId, Sound)> {
        self.sounds.slots.held_zones.sound(self.project(), id)
    }

    /// A zone that somebody listens to alone follows the hand that pulls it. Its player knows
    /// one zone only, so it begins anew.
    pub(crate) fn follow_held_preview(&mut self) {
        let held = &self.sounds.slots.held_zones;
        let Preview::Zone {
            id,
            active,
            sound,
            since,
            follows,
            ..
        } = &mut self.core.preview
        else {
            return;
        };
        let id = *id;
        *follows |= held.holds(id);
        let is_due = since.elapsed() >= BEGINS_ANEW && active.load(Ordering::Acquire);
        let now = held.sound(self.core.editor.project(), id);
        if *follows && is_due && now.is_some_and(|(_, now)| now != *sound) {
            self.start_zone(id, true);
        }
    }
}
