//! The effects that Moss brings along: what their knobs mean in a project.

use moss_effects::{Effect, Slice as EffectSlice};
use moss_project_model::{
    Automated, BuiltIn, Curve, Device, DrawnSteps, EditError, Editor, MidiLights, PlayNote,
    Project, Slot, SlotId, Ticks, TrackId, TrackKind,
};
use std::collections::BTreeMap;

use crate::presets::{preset_knobs, write_as_a_whole};
use crate::wave_synth::stored;
use crate::{Session, SessionError, eq_bands};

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
    let is_bus_without_input = project
        .track(track)
        .is_some_and(|strip| strip.kind == TrackKind::Bus && strip.input.is_none());
    let strips = project.strips_in_order().into_iter();
    let has_tracks = strips.map(|strip| strip.output).any(|to| to == Some(track));
    if !is_bus_without_input || has_tracks {
        return Vec::new();
    }
    let knobs = only_its_own_sound(effect).into_iter();
    knobs.map(|(id, value)| (id, Some(value))).collect()
}

/// Where the knobs of a reverb or a delay stand that gives nothing but its own sound.
pub(crate) fn only_its_own_sound(effect: Effect) -> Vec<(u16, f64)> {
    let knobs = effect.parameters().iter();
    let knobs = knobs.filter_map(|knob| match knob.name {
        "Dry" => Some((knob.id, 0.0)),
        "Wet" => Some((knob.id, 100.0)),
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
    if let Some(effect) = device.midi_effect() {
        return Some(midi_parameters(effect));
    }
    if let Some(kind) = instrument_of(device) {
        return Some(kind.parameters());
    }
    Some(effect_of(device.built_in()?)?.parameters())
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
    match instrument_of(&slot.device) {
        Some(kind) => kind.parameter(id),
        None => parameters(&slot.device)?.iter().find(|p| p.id == id),
    }
}

/// Whether curves can move it. A knob that changes the latency stands still.
pub(crate) fn can_move(project: &Project, of: Automated) -> bool {
    let Automated::Knob(slot, id) = of else {
        return true;
    };
    let parameter = project.slot(slot).and_then(|slot| parameter(slot, id));
    parameter.is_none_or(|parameter| !parameter.fixed)
}

/// The curve that moves it now. None moves a fixed knob, whatever somebody has written down.
pub(crate) fn moving_curve(project: &Project, of: Automated) -> Option<&Curve> {
    project.heard_curve(of).filter(|_| can_move(project, of))
}

/// Where the knobs stand that have been turned, in their own units.
pub(crate) fn knobs_of(slot: &Slot) -> Vec<(u16, f64)> {
    slot.knobs.iter().map(|(id, value)| (*id, *value)).collect()
}

/// Where the travel of a knob ends: at the last item of a list that this version knows.
pub(crate) fn knob_end(slot: &Slot, id: u16) -> f64 {
    let end = |it: &moss_effects::Parameter| match it.kind {
        moss_effects::Kind::List { items, .. } => it.to_unit(items.len() as f64 - 1.0),
        // The last item of a choice can stand anywhere, but always one of them at the end.
        _ => 1.0,
    };
    parameter(slot, id).map_or(1.0, end)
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
        let there = self.project().slot(slot);
        let knobs = there.and_then(|slot| preset_knobs(&slot.device, index));
        let has = |id| knobs.iter().flatten().any(|knob| knob.0 == id);
        let load = |editor: &mut Editor| Self::load_preset_in(editor, slot, index);
        Ok(self.load_over_rides(slot, has, load)?)
    }

    /// Also used inside a larger edit, before the new slot reaches the engine.
    pub fn load_preset_in(
        editor: &mut Editor,
        slot: SlotId,
        index: usize,
    ) -> Result<(), EditError> {
        Self::load_preset_with(editor, slot, index, &[])
    }

    /// A preset with knobs that somebody wants elsewhere than it has them. `None` is where a new
    /// device has it. All of it is written at once, or not at all if it stands already: a preset
    /// that is left out because it stands would let the knobs of somebody else come between.
    pub fn load_preset_with(
        editor: &mut Editor,
        slot: SlotId,
        index: usize,
        given: &[(u16, Option<f64>)],
    ) -> Result<(), EditError> {
        let there = editor.project().slot(slot);
        let Slot { device, track, .. } = there.ok_or(EditError::NoSuchSlot(slot))?;
        let effect = device.built_in().and_then(effect_of);
        let label = match (effect, instrument_of(device)) {
            (Some(_), _) => Some("Load Preset"),
            (None, Some(_)) => Some("Load Instrument Preset"),
            // The model writes those of a MIDI effect.
            (None, None) if device.midi_effect().is_some() => None,
            (None, None) => {
                return Err(EditError::WrongKind(
                    "choose an instrument or an effect of Moss",
                ));
            }
        };
        let none = EditError::OutOfRange("choose a preset in the list");
        let mut knobs = preset_knobs(device, index).ok_or(none)?;
        // A bus that only gets sends still gives nothing but the sound of the effect.
        let fitting = effect.map(|effect| fitting(editor.project(), *track, effect));
        for (id, value) in fitting.into_iter().flatten() {
            let knob = knobs.iter_mut().find(|knob| knob.0 == id);
            if let (Some(knob), Some(value)) = (knob, value) {
                knob.1 = value;
            }
        }
        knobs.retain(|(id, _)| given.iter().all(|knob| knob.0 != *id));
        let knobs = knobs.into_iter().map(|(id, value)| (id, Some(value)));
        let knobs: Vec<_> = knobs.chain(given.iter().copied()).collect();
        match label {
            Some(label) => write_as_a_whole(editor, label, slot, &knobs),
            None => editor.write_midi_preset(slot, &knobs),
        }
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
        Self::knob_in(
            self.project(),
            slot,
            id,
            self.moved_to(Automated::Knob(slot, id)),
        )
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
        let slot = project.slot(slot)?;
        let parameter = parameter(slot, id)?;
        if let Some(position) = position {
            let value = parameter.from_unit(position);
            return Some(if slot.device.midi_effect().is_some() {
                value.round()
            } else {
                value
            });
        }
        Self::standing_knob(slot, id)
    }

    /// Where a knob stands in the song, without its curve and the hands on it.
    pub fn standing_knob(slot: &Slot, id: u16) -> Option<f64> {
        let parameter = parameter(slot, id)?;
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
        let knobs = eq_bands::with_usual_q(there, knobs);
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
        Ok(eq_bands::write_knobs(
            &mut self.core.editor,
            slot,
            &limited,
        )?)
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
        let there = self.project().slot(slot);
        let with_type = knobs.iter().filter_map(|&(id, value)| {
            // Also when somebody has gone through other types and comes back to the first one.
            let with = eq_bands::q_of_type(there?, id, value)?;
            if knobs.iter().any(|knob| knob.0 == with.0) {
                return None;
            }
            let project = self.project();
            let of = Automated::Knob(slot, id);
            // In Read the curve keeps its type, and the Q would change alone.
            let is_kept = project.heard_curve(of).is_some() && !self.core.mix.writes(project, of);
            (!is_kept).then_some(with)
        });
        let knobs: Vec<_> = knobs.iter().copied().chain(with_type).collect();
        for (id, value) in knobs {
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
            let project = self.project();
            let has_curve = moving_curve(project, of).is_some();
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

    /// Where the notes of a Sampler are in their samples, and what moves them.
    pub fn sampler_shown(&self, slot: SlotId) -> Option<moss_instruments::sampler::View> {
        self.sounds.sampler_shown(slot)
    }

    /// The same for the Drums: which pads were hit, how loud they are, and what the kit does.
    pub fn drums_shown(&self, slot: SlotId) -> Option<moss_instruments::drums::View> {
        self.sounds.drums_shown(slot)
    }

    /// What comes out of one of Moss's own effects, for a spectrum: the last frames,
    /// mono, the oldest first. Of a Delay it is the echoes alone, and of a Reverb the space before
    /// Wet. Returns how many there are. The first call may find none, because nobody keeps them
    /// until somebody asks.
    pub fn effect_output(&self, slot: SlotId, into: &mut [f32]) -> usize {
        let controls = self.sounds.controls(slot);
        controls.map_or(0, |controls| controls.recent(into))
    }

    /// The same for what comes into an EQ. Ask for both one after the other.
    pub fn effect_input(&self, slot: SlotId, into: &mut [f32]) -> usize {
        let controls = self.sounds.controls(slot);
        controls.map_or(0, |controls| controls.recent_input(into))
    }

    /// What each band of an EQ hears and how far that moves its gain now, in dB. `None` while
    /// it does not run.
    pub fn eq_bands(&self, slot: SlotId) -> Option<[(f32, f32); 8]> {
        self.sounds.controls(slot).map(|controls| controls.bands())
    }

    /// The highest level that a band of an EQ, from 1 to 8, has heard since the last call. The
    /// first call makes it listen, for a second.
    pub fn loudest_in_band(&self, slot: SlotId, band: u16) -> Option<f32> {
        let band = usize::from(band.checked_sub(1)?);
        self.sounds.controls(slot)?.loudest(band)
    }

    /// Lets this person alone hear only what a band of an EQ, from 1 to 8, works on. It ends a
    /// second after the last call, so call it again while it should go on. `None` ends it now.
    pub fn listen_to_band(&self, slot: SlotId, band: Option<u16>) {
        let band = band.and_then(|band| band.checked_sub(1)).map(usize::from);
        if let Some(controls) = self.sounds.controls(slot) {
            controls.listen(band);
        }
    }

    /// The same for both sides of a Gain and of the echoes of a Delay.
    pub fn effect_output_pair(&self, slot: SlotId, left: &mut [f32], right: &mut [f32]) -> usize {
        let controls = self.sounds.controls(slot);
        controls.map_or(0, |controls| controls.recent_pair(left, right))
    }

    /// What a Compressor, a Gate or a Limiter has done since the `seen` slices that a window
    /// knows, for its picture over time. See [`moss_effects::Controls::since`].
    pub fn effect_history(&self, slot: SlotId, seen: u64, into: &mut [EffectSlice]) -> u64 {
        let controls = self.sounds.controls(slot);
        controls.map_or(0, |controls| controls.since(seen, into))
    }

    /// How loud a Limiter's sound has been since it was loaded, or since somebody has called
    /// [`Self::restart_effect_loudness`]. Stop, Play and jumps end nothing.
    pub fn effect_loudness(&self, slot: SlotId) -> Option<moss_effects::Loudness> {
        self.sounds.controls(slot)?.loudness()
    }

    pub fn restart_effect_loudness(&self, slot: SlotId) {
        if let Some(controls) = self.sounds.controls(slot) {
            controls.restart_loudness();
        }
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
                            3003 | 3004 | 3030 | 4003 | 4004 | 4258 | 4320 | 4321 => Unit::Percent,
                            4352..=4354 | 4384 => Unit::Percent,
                            3052 | 4002 | 4256 | 4385 => Unit::Ticks,
                            4260..=4262 | 4323 | 4324 | 4356 | 4357 => Unit::Key,
                            4388 | 4389 => Unit::Key,
                            3011..=3016 | 3020 | 3043 | 3050 => Unit::Semitones,
                            _ => Unit::Factor,
                        };
                        Kind::Range {
                            min: k.min.into(),
                            mid: f64::from(k.min + k.max) / 2.,
                            max: k.max.into(),
                            unit,
                        }
                    } else if k.choices == ["Off", "On"] {
                        Kind::Switch
                    } else {
                        Kind::Choice(k.choices)
                    };
                    Parameter::new(k.id, k.name, kind, k.default.into())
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
    /// Draws steps of an arpeggiator. Until `finished`, only this computer plays them.
    pub fn draw_midi_steps(
        &mut self,
        drawn: DrawnSteps,
        finished: bool,
    ) -> Result<(), SessionError> {
        self.core.mix.is_new = true;
        if !finished {
            self.core.mix.drawn = Some(drawn);
            return Ok(());
        }
        self.core.mix.drawn = None;
        Ok(self.core.editor.set_midi_steps(&drawn)?)
    }
    /// Lets go of the steps as if nobody had drawn them.
    pub fn cancel_midi_steps(&mut self) {
        self.core.mix.is_new |= self.core.mix.drawn.take().is_some();
    }
    /// What a MIDI effect has besides its knobs: the pitches of Chord for each key, and the
    /// drawn steps of an arpeggiator, also while somebody draws them.
    pub fn midi_fields(&self, slot: SlotId) -> BTreeMap<u16, f64> {
        let project = self.project();
        let drawn = self.core.mix.drawn.as_ref();
        project.midi_fields(slot, drawn).unwrap_or_default()
    }
    /// What one MIDI effect makes of these notes until this time, with the numbers that
    /// somebody here holds or draws just now. For the picture in its window.
    pub fn midi_preview(&self, slot: SlotId, notes: &[PlayNote], until: Ticks) -> Vec<PlayNote> {
        let mix = &self.core.mix;
        let held = |of| mix.held.get(&of).copied();
        let preview = self.project();
        let preview = preview.midi_preview(slot, held, mix.drawn.as_ref(), notes, until);
        preview.unwrap_or_default()
    }
    /// What the MIDI effects of a track do just now. See [`Project::midi_place`].
    pub fn midi_lights(&self, track: TrackId) -> Option<&MidiLights> {
        self.core.engine.midi_lights(crate::state::key_of(track))
    }
    pub fn apply_midi_effects(
        &mut self,
        regions: &[moss_project_model::ClipId],
    ) -> Result<(), SessionError> {
        Ok(self.core.editor.apply_midi_effects(regions)?)
    }
}
