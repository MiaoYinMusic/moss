//! The effects that Moss brings along: what their knobs mean in a project.

use moss_effects::Effect;
use moss_model::{
    Automated, BuiltIn, Device, EditError, Editor, Project, Slot, SlotId, TrackId, TrackKind,
};

use crate::{Session, SessionError};

/// `None` if a newer Moss has put it there.
pub(crate) fn effect_of(device: &BuiltIn) -> Option<Effect> {
    Effect::from_number(device.effect)
}

/// As a project remembers it.
pub(crate) fn device_of(effect: Effect) -> Device {
    Device::BuiltIn(BuiltIn {
        effect: effect.number(),
        name: effect.name().to_owned(),
    })
}

/// The knobs of a new effect that should not stand where they usually do. On a bus
/// that only gets sends, a reverb or a delay gives nothing but its own sound: the
/// tracks are heard already.
fn fitting(project: &Project, track: TrackId, effect: Effect) -> Vec<(u16, Option<f64>)> {
    let is_bus = (project.track(track)).is_some_and(|track| track.kind == TrackKind::Bus);
    let strips = project.strips_in_order().into_iter();
    let has_tracks = strips.map(|strip| strip.output).any(|to| to == Some(track));
    if !is_bus || has_tracks {
        return Vec::new();
    }
    let knobs = effect.parameters().iter();
    let knobs = knobs.filter_map(|knob| match knob.name {
        "Dry" => Some((knob.id, Some(0.0))),
        "Wet" => Some((knob.id, Some(100.0))),
        _ => None,
    });
    knobs.collect()
}

/// Where the knobs stand that have been turned, in their own units.
pub(crate) fn knobs_of(slot: &Slot) -> Vec<(u16, f64)> {
    slot.knobs.iter().map(|(id, value)| (*id, *value)).collect()
}

/// Where a fader, a knob or a switch stands while no curve moves it, in the units
/// of [`Automated`]. `None` for what is not there.
pub(crate) fn standing_at(project: &Project, of: Automated) -> Option<f64> {
    let Automated::Knob(slot, id) = of else {
        return project.fixed_value(of);
    };
    let slot = project.slot(slot)?;
    let parameter = effect_of(slot.device.built_in()?)?.parameter(id)?;
    let value = slot.knobs.get(&id).copied();
    Some(parameter.to_unit(value.unwrap_or(parameter.default)))
}

/// Puts it there for everybody.
pub(crate) fn set(editor: &mut Editor, of: Automated, value: f64) -> Result<(), EditError> {
    match of {
        Automated::Tempo => editor.set_bpm(moss_model::Bpm::new(value).ok_or(
            EditError::OutOfRange("choose a tempo between 20 and 400 BPM"),
        )?),
        Automated::Volume(track) => editor.set_volume(track, value),
        Automated::Pan(track) => editor.set_pan(track, value),
        Automated::Mute(track) => editor.mute_tracks(&[track], value >= 0.5),
        Automated::Level(send) => editor.set_send_level(send, value),
        Automated::Parameter(..) => Err(EditError::WrongKind("turn this parameter in the plug-in")),
        Automated::Knob(slot, id) => {
            let parameter = (editor.project().slot(slot))
                .and_then(|slot| effect_of(slot.device.built_in()?)?.parameter(id));
            let parameter = parameter.ok_or(EditError::NoSuchSlot(slot))?;
            editor.turn_knobs(slot, &[(id, Some(parameter.from_unit(value)))])
        }
    }
}

impl Session {
    /// Initial knob settings for the routing in this snapshot.
    pub fn effect_defaults(
        project: &Project,
        track: TrackId,
        effect: Effect,
    ) -> Vec<(u16, Option<f64>)> {
        fitting(project, track, effect)
    }

    /// Puts one of Moss's own effects into a strip. `index` counts the effects
    /// there, and `None` is behind the last one.
    pub fn insert_effect(
        &mut self,
        track: TrackId,
        effect: Effect,
        index: Option<usize>,
    ) -> Result<SlotId, SessionError> {
        let label = format!("Add {}", effect.name());
        let new = self.core.editor.group_for_plugins(&label, |editor| {
            let slot = editor.add_slot(track, device_of(effect), index, None)?;
            editor.turn_knobs(slot, &fitting(editor.project(), track, effect))?;
            Ok(slot)
        });
        Ok(new?)
    }

    /// The new effect has a slot of its own at the same place.
    pub fn replace_with_effect(
        &mut self,
        slot: SlotId,
        effect: Effect,
    ) -> Result<SlotId, SessionError> {
        let label = format!("Replace with {}", effect.name());
        let new = self.core.editor.group_for_plugins(&label, |editor| {
            let new = editor.replace_slot(slot, device_of(effect), None)?;
            let track = editor.project().slot(new).map(|slot| slot.track);
            if let Some(track) = track {
                editor.turn_knobs(new, &fitting(editor.project(), track, effect))?;
            }
            Ok(new)
        });
        Ok(new?)
    }

    /// What is in a slot, if it is one of Moss's own effects that this version
    /// knows.
    pub fn effect(&self, slot: SlotId) -> Option<Effect> {
        effect_of(self.project().slot(slot)?.device.built_in()?)
    }

    /// Where a knob of one of Moss's own effects is heard now, in its own unit.
    pub fn knob(&self, slot: SlotId, id: u16) -> Option<f64> {
        let parameter = self.effect(slot)?.parameter(id)?;
        if let Some(position) = self.moved_to(Automated::Knob(slot, id)) {
            return Some(parameter.from_unit(position));
        }
        // Not by way of its position, which would round it.
        let value = self.project().slot(slot)?.knobs.get(&id);
        Some(value.copied().unwrap_or(parameter.default))
    }

    /// Turns knobs of one of Moss's own effects, in their own units. `None` puts a
    /// knob back where it was at first. What is out of range stops at the end.
    pub fn turn_knobs(
        &mut self,
        slot: SlotId,
        knobs: &[(u16, Option<f64>)],
    ) -> Result<(), SessionError> {
        let Some(effect) = self.effect(slot) else {
            return Err(SessionError::say("This is none of Moss's own effects."));
        };
        let limited = knobs.iter().map(|(id, value)| {
            let parameter = effect.parameter(*id);
            let parameter = parameter.ok_or_else(|| SessionError::say("There is no such knob."))?;
            Ok((*id, value.map(|value| parameter.clamp(value))))
        });
        let limited = limited.collect::<Result<Vec<_>, SessionError>>()?;
        Ok(self.core.editor.turn_knobs(slot, &limited)?)
    }

    /// The same for what one gesture moves, until `finished`: as
    /// [`hold`](Self::hold) and [`release`](Self::release) do it, with the modes of
    /// automation. Knobs without a curve go together in one step of the history.
    pub fn turn_by_hand(
        &mut self,
        slot: SlotId,
        knobs: &[(u16, f64)],
        finished: bool,
    ) -> Result<(), SessionError> {
        let effect = self.effect(slot);
        let effect = effect.ok_or_else(|| SessionError::say("This effect has been removed."))?;
        let mut plain = Vec::new();
        for (id, value) in knobs {
            let parameter = effect.parameter(*id);
            let parameter = parameter.ok_or_else(|| SessionError::say("There is no such knob."))?;
            let (of, value) = (Automated::Knob(slot, *id), parameter.clamp(*value));
            let is_held = self.is_held(of);
            if is_held || !finished {
                self.hold(of, parameter.to_unit(value));
            }
            if !finished {
                continue;
            }
            let has_curve = self.project().heard_curve(of).is_some();
            let is_written =
                self.core.transport.playing && self.core.mix.writes(self.core.editor.project(), of);
            if !has_curve && !is_written {
                self.cancel_hold(of);
                plain.push((*id, Some(value)));
            } else if is_held {
                self.release(of)?;
            } else {
                self.set_value(of, parameter.to_unit(value))?;
            }
        }
        match plain.is_empty() {
            true => Ok(()),
            false => self.turn_knobs(slot, &plain),
        }
    }

    /// The levels at one of Moss's own effects, while it runs.
    pub fn effect_meters(&self, slot: SlotId) -> Option<moss_effects::Meters> {
        Some(self.sounds.controls(slot)?.meters())
    }

    /// What comes out of one of Moss's own effects, for a spectrum: the last frames,
    /// mono, the oldest first. Returns how many there are. The first call may find
    /// none, because nobody keeps them until somebody asks.
    pub fn effect_output(&self, slot: SlotId, into: &mut [f32]) -> usize {
        let controls = self.sounds.controls(slot);
        controls.map_or(0, |controls| controls.recent(into))
    }
}
