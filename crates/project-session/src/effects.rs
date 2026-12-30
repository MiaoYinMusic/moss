//! The effects that Moss brings along: what their knobs mean in a project.

use moss_effects::Effect;
use moss_project_model::{
    Automated, BuiltIn, Device, EditError, Editor, Project, Slot, SlotId, TrackId, TrackKind,
};

use crate::wave_synth::stored;
use crate::{FactoryDevice, Session, SessionError};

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
pub(crate) fn fitting(
    project: &Project,
    track: TrackId,
    effect: Effect,
) -> Vec<(u16, Option<f64>)> {
    let is_bus = (project.track(track)).is_some_and(|track| track.kind == TrackKind::Bus);
    let has_tracks = || {
        project
            .strips_in_order()
            .iter()
            .any(|strip| strip.output == Some(track))
    };
    if !is_bus || has_tracks() {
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

pub(crate) fn instrument_of(device: &Device) -> Option<crate::Instrument> {
    let Device::Instrument { number, .. } = device else {
        return None;
    };
    crate::Instrument::from_number(*number)
}

/// Drums, and the modes of Sampler that ignore the end of a note.
pub(crate) fn is_one_shot(slot: &Slot) -> bool {
    match instrument_of(&slot.device) {
        Some(crate::Instrument::Drums) => true,
        Some(crate::Instrument::Sampler) => slot.knobs.get(&2040).is_some_and(|mode| *mode >= 0.5),
        _ => false,
    }
}

/// The named controls of an effect or instrument built into this version of Moss. The amounts
/// of modulations are not among them.
pub fn parameters(device: &Device) -> Option<&'static [moss_effects::Parameter]> {
    Some(FactoryDevice::of(device)?.parameters())
}

/// The amounts of modulations that a device can have. A song stores only a few of them.
pub fn modulations(device: &Device) -> &'static [moss_effects::Parameter] {
    match instrument_of(device) {
        Some(crate::Instrument::WaveSynth) => moss_instruments::wave::pair_parameters(),
        _ => &[],
    }
}

/// A built-in control, shared by fixed settings and automation.
pub fn parameter(slot: &Slot, id: u16) -> Option<&'static moss_effects::Parameter> {
    FactoryDevice::of(&slot.device)?.parameter(id)
}

/// Where the knobs stand that have been turned, in their own units.
pub(crate) fn knobs_of(slot: &Slot) -> Vec<(u16, f64)> {
    slot.knobs.iter().map(|(id, value)| (*id, *value)).collect()
}

/// Where the travel of a knob ends: at the last item of a list that this version knows.
pub(crate) fn knob_end(slot: &Slot, id: u16) -> f64 {
    let last = |it: &moss_effects::Parameter| Some(it.to_unit(it.items()?.len() as f64 - 1.0));
    parameter(slot, id).and_then(last).unwrap_or(1.0)
}

/// Where a fader, a knob or a switch stands while no curve moves it, in the units
/// of [`Automated`]. `None` for what is not there.
pub fn standing_at(project: &Project, of: Automated) -> Option<f64> {
    let Automated::Knob(slot, id) = of else {
        return project.fixed_value(of);
    };
    let slot = project.slot(slot)?;
    let parameter = parameter(slot, id)?;
    let value = slot.knobs.get(&id).copied();
    Some(parameter.to_unit(value.unwrap_or(parameter.default)))
}

/// Puts it there for everybody.
pub(crate) fn set(editor: &mut Editor, of: Automated, value: f64) -> Result<(), EditError> {
    match of {
        Automated::Tempo => editor.set_bpm(moss_project_model::Bpm::new(value).ok_or(
            EditError::OutOfRange("choose a tempo between 20 and 400 BPM"),
        )?),
        Automated::Volume(track) => editor.set_volume(track, value),
        Automated::Pan(track) => editor.set_pan(track, value),
        Automated::Mute(track) => editor.mute_tracks(&[track], value >= 0.5),
        Automated::Level(send) => editor.set_send_level(send, value),
        Automated::Parameter(..) => Err(EditError::WrongKind("turn this parameter in the plug-in")),
        Automated::Knob(slot, id) => {
            let there = editor.project().slot(slot);
            let there = there.and_then(|slot| Some((slot, parameter(slot, id)?)));
            let (there, parameter) = there.ok_or(EditError::NoSuchSlot(slot))?;
            let value = stored(&there.device, id, parameter.from_unit(value));
            editor.turn_knobs(slot, &[(id, value)])
        }
    }
}

impl Session {
    pub fn instrument(&self, slot: SlotId) -> Option<crate::Instrument> {
        instrument_of(&self.project().slot(slot)?.device)
    }

    pub fn insert_instrument(
        &mut self,
        track: TrackId,
        kind: crate::Instrument,
    ) -> Result<SlotId, SessionError> {
        let device = Device::Instrument {
            number: kind.number(),
            name: kind.name().into(),
        };
        if let Some(old) = self.project().instrument(track) {
            let owned = old.owner.is_some();
            let id = self.core.editor.replace_slot(old.id, device, None)?;
            if owned {
                self.core
                    .notice("Everyone can now edit this track’s notes and instrument settings.");
            }
            Ok(id)
        } else {
            Ok(self.core.editor.add_slot(track, device, None, None)?)
        }
    }

    pub fn load_preset(&mut self, slot: SlotId, index: usize) -> Result<(), SessionError> {
        Self::load_preset_in(&mut self.core.editor, slot, index)
    }

    /// Also used inside a larger edit, before the new slot reaches the engine.
    pub fn load_preset_in(
        editor: &mut Editor,
        slot: SlotId,
        index: usize,
    ) -> Result<(), SessionError> {
        let device = crate::instrument_presets::device_at(editor.project(), slot)?;
        let preset = device
            .presets()
            .into_iter()
            .nth(index)
            .ok_or(EditError::OutOfRange("choose a preset in the list"))?;
        let preset = crate::instrument_presets::InstrumentPreset::factory(device, preset);
        crate::instrument_presets::load(editor, slot, &preset)
    }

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
        Self::knob_of(
            self.slot_heard(slot)?,
            id,
            self.moved_to(Automated::Knob(slot, id)),
        )
    }

    /// The same without the preset that somebody tries here. Agents must not take it for the song.
    pub fn knob_of_song(&self, slot: SlotId, id: u16) -> Option<f64> {
        let position = self.moved_to(Automated::Knob(slot, id));
        Self::knob_in(self.project(), slot, id, position)
    }

    /// Where a knob is set, including a hand on it.
    pub fn setting(&self, slot: SlotId, id: u16) -> Option<f64> {
        let held = self.core.mix.held.get(&Automated::Knob(slot, id)).copied();
        Self::knob_of(self.slot_heard(slot)?, id, held)
    }

    /// Controls in a hand take precedence over the curve during an edit.
    pub fn held_knobs(&self) -> impl Iterator<Item = (Automated, f64)> + '_ {
        self.core
            .mix
            .held
            .iter()
            .filter_map(|(&of, &value)| matches!(of, Automated::Knob(..)).then_some((of, value)))
    }

    /// Resolve a normalized hand or curve position against the current edit.
    /// Without a position the fixed value need not make a rounding trip.
    pub fn knob_in(project: &Project, slot: SlotId, id: u16, position: Option<f64>) -> Option<f64> {
        Self::knob_of(project.slot(slot)?, id, position)
    }

    fn knob_of(slot: &Slot, id: u16, position: Option<f64>) -> Option<f64> {
        let parameter = parameter(slot, id)?;
        if let Some(position) = position {
            let value = parameter.from_unit(position);
            return Some(if slot.device.midi_effect().is_some() {
                value.round()
            } else {
                value
            });
        }
        Some(slot.knobs.get(&id).copied().unwrap_or(parameter.default))
    }

    /// Turns knobs of one of Moss's own effects, in their own units. `None` puts a
    /// knob back where it was at first. What is out of range stops at the end.
    pub fn turn_knobs(
        &mut self,
        slot: SlotId,
        knobs: &[(u16, Option<f64>)],
    ) -> Result<(), SessionError> {
        let Some(there) = self.project().slot(slot) else {
            return Err(SessionError::say("Choose a built-in instrument or effect."));
        };
        let limited = knobs.iter().map(|(id, value)| {
            let parameter = parameter(there, *id);
            let parameter = parameter.ok_or_else(|| SessionError::say("There is no such knob."))?;
            let value = value.map(|value| parameter.clamp(value));
            Ok((
                *id,
                value.and_then(|value| stored(&there.device, *id, value)),
            ))
        });
        let limited = limited.collect::<Result<Vec<_>, SessionError>>()?;
        Ok(self.core.editor.turn_knobs(slot, &limited)?)
    }

    /// The same for what one gesture moves, until `finished`: as
    /// [`hold`](Self::hold) and [`release`](Self::release) do it, with the modes of
    /// automation. All the knobs finish in one step of the history.
    pub fn turn_by_hand(
        &mut self,
        slot: SlotId,
        knobs: &[(u16, f64)],
        finished: bool,
    ) -> Result<(), SessionError> {
        let mut limited = Vec::with_capacity(knobs.len());
        for &(id, value) in knobs {
            let there = self.project().slot(slot);
            let (there, parameter) = there
                .and_then(|slot| Some((slot, parameter(slot, id)?)))
                .ok_or_else(|| SessionError::say("There is no such knob."))?;
            let value = parameter.clamp(value);
            let unit = parameter.to_unit(value);
            limited.push((id, stored(&there.device, id, value), unit));
        }
        let mut plain = Vec::new();
        let mut targets = Vec::new();
        for (id, value, unit) in limited {
            let of = Automated::Knob(slot, id);
            let is_held = self.is_held(of);
            if !finished {
                self.hold(of, unit);
                continue;
            }
            let has_curve = self.project().heard_curve(of).is_some();
            let is_written =
                self.core.transport.playing && self.core.mix.writes(self.core.editor.project(), of);
            if !has_curve && !is_written {
                self.cancel_hold(of);
                plain.push((id, value));
            } else if !is_held && is_written {
                // A click keeps writing until playback stops, even in Touch.
                self.set_value(of, unit)?;
            } else {
                self.hold(of, unit);
                targets.push(of);
            }
        }
        if !finished {
            return Ok(());
        }
        let knobs = (!plain.is_empty()).then_some((slot, plain.as_slice()));
        self.release_automation(&targets, false, knobs)
    }

    /// The levels at one of Moss's own effects, while it runs.
    pub fn effect_meters(&self, slot: SlotId) -> Option<moss_effects::Meters> {
        Some(self.sounds.controls(slot)?.meters())
    }

    /// What the newest note of a Wave Synth does, while it runs. The first call finds
    /// nothing, because nobody writes it down until somebody asks.
    pub fn instrument_shown(&self, slot: SlotId) -> Option<moss_instruments::wave::View> {
        self.sounds.instrument_shown(slot)
    }

    /// What comes out of one of Moss's own effects, for a spectrum: the last frames,
    /// mono, the oldest first. Returns how many there are. The first call may find
    /// none, because nobody keeps them until somebody asks.
    pub fn effect_output(&self, slot: SlotId, into: &mut [f32]) -> usize {
        let controls = self.sounds.controls(slot);
        controls.map_or(0, |controls| controls.recent(into))
    }
}

/// Use the same linear knob travel as the tick processor in the model.
pub fn midi_parameters(fx: crate::MidiEffect) -> &'static [moss_effects::Parameter] {
    use moss_effects::{Kind, Parameter, Unit};
    static TABLE: std::sync::OnceLock<[Vec<Parameter>; 6]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        crate::MidiEffect::ALL.map(|fx| {
            fx.knobs()
                .iter()
                .map(|k| {
                    let kind = if k.choices.is_empty() {
                        let unit = match k.id {
                            3003 | 3004 | 3030 => Unit::Percent,
                            3011..=3016 | 3020 | 3043 | 3050 => Unit::Semitones,
                            _ => Unit::Factor,
                        };
                        Kind::Range {
                            min: k.min.into(),
                            mid: f64::from(k.min + k.max) / 2.,
                            max: k.max.into(),
                            unit,
                        }
                    } else if k.id == 3005 {
                        Kind::Switch
                    } else {
                        Kind::Choice(k.choices)
                    };
                    Parameter {
                        id: k.id,
                        name: k.name,
                        group: "",
                        kind,
                        default: k.default.into(),
                    }
                })
                .collect()
        })
    });
    &table[fx as usize]
}

impl Session {
    pub fn midi_effect(&self, slot: SlotId) -> Option<crate::MidiEffect> {
        self.project().slot(slot)?.device.midi_effect()
    }
    pub fn insert_midi_effect(
        &mut self,
        track: TrackId,
        effect: crate::MidiEffect,
        index: Option<usize>,
    ) -> Result<SlotId, SessionError> {
        Ok(self.core.editor.insert_midi_effect(track, effect, index)?)
    }
    pub fn set_midi_chord(
        &mut self,
        slot: SlotId,
        key: u8,
        notes: &[u8],
    ) -> Result<(), SessionError> {
        Ok(self.core.editor.set_midi_chord(slot, key, notes)?)
    }
    pub fn apply_midi_effects(
        &mut self,
        regions: &[moss_project_model::ClipId],
    ) -> Result<(), SessionError> {
        Ok(self.core.editor.apply_midi_effects(regions)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::Rig;

    #[test]
    fn a_curve_moves_the_heard_knob_and_a_hand_moves_both_readings() {
        let mut rig = Rig::untitled("Anna");
        let track = rig
            .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        let slot = rig.insert_effect(track, Effect::Reverb, None).unwrap();
        let id = 2;
        let knob = Automated::Knob(slot, id);
        let parameter = Effect::Reverb.parameter(id).unwrap();
        rig.turn_knobs(slot, &[(id, Some(1.5))]).unwrap();
        rig.edit(|e| e.add_points(knob, &[(0, 0.75)])).unwrap();

        let heard = parameter.from_unit(0.75);
        assert_ne!(heard, 1.5);
        assert_eq!(rig.knob(slot, id), Some(heard));
        assert_eq!(rig.setting(slot, id), Some(1.5));

        rig.hold(knob, 0.5);
        let held = Some(parameter.from_unit(0.5));
        assert_eq!(rig.knob(slot, id), held);
        assert_eq!(rig.setting(slot, id), held);

        rig.drop_hold(slot, &[id]);
        assert_eq!(rig.knob(slot, id), Some(heard));
        assert_eq!(rig.setting(slot, id), Some(1.5));
        rig.close();
    }
}
