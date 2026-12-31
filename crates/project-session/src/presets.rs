//! The presets of all devices that come with Moss: one list, and one way to write one.

use std::collections::BTreeMap;

use moss_instruments::wave::unpair;
use moss_project_model::{Device, EditError, Editor, Project, Slot, SlotId, TrackKind};

use crate::Instrument;
use crate::effects::{effect_of, instrument_of, only_its_own_sound, parameter};

/// A preset as a list shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    pub name: &'static str,
    /// What it is good for, in a few words, where Moss says it.
    pub good_for: Option<&'static str>,
    /// One of [`moss_effects::CATEGORIES`]. Only those of the effects have one, but not of a Gain.
    pub category: Option<&'static str>,
}

/// Those of a device, in the order of [`Session::load_preset`](crate::Session::load_preset).
pub fn presets(device: &Device) -> Vec<Preset> {
    if let Some(effect) = device.midi_effect() {
        let presets = effect.presets().iter().map(|preset| Preset {
            name: preset.name,
            good_for: Some(preset.good_for),
            category: None,
        });
        return presets.collect();
    }
    if let Some(instrument) = instrument_of(device) {
        let presets = instrument.presets().into_iter().enumerate();
        let presets = presets.map(|(index, name)| Preset {
            name,
            good_for: instrument.good_for(index),
            category: None,
        });
        return presets.collect();
    }
    let effect = device.built_in().and_then(effect_of);
    let presets = effect.into_iter().flat_map(|effect| effect.presets());
    let presets = presets.map(|preset| Preset {
        name: preset.name,
        good_for: Some(preset.good_for),
        category: preset.category,
    });
    presets.collect()
}

/// Where a preset puts the knobs of a device.
pub fn preset_knobs(device: &Device, index: usize) -> Option<Vec<(u16, f64)>> {
    if let Some(effect) = device.midi_effect() {
        return effect.preset(index);
    }
    match instrument_of(device) {
        Some(instrument) => instrument.preset(index),
        None => effect_of(device.built_in()?)?.preset(index),
    }
}

/// The only factory preset that matches the settings of a whole write.
pub fn matching_preset(
    device: &Device,
    written: &BTreeMap<u16, f64>,
    on_bus: bool,
) -> Option<&'static str> {
    let bus_settings = device
        .built_in()
        .filter(|_| on_bus)
        .and_then(effect_of)
        .map(only_its_own_sound);
    let all = presets(device);
    let mut matching = all.iter().enumerate().filter(|(i, _)| {
        let Some(knobs) = preset_knobs(device, *i) else {
            return false;
        };
        let matches = |fitting: &[(u16, f64)]| {
            knobs.len() == written.len()
                && knobs.iter().all(|&(id, value)| {
                    let value = fitting
                        .iter()
                        .find(|knob| knob.0 == id)
                        .map_or(value, |knob| knob.1);
                    written.get(&id) == Some(&value)
                })
        };
        matches(&[]) || bus_settings.as_deref().is_some_and(matches)
    });
    let name = matching.next()?.1.name;
    matching.next().is_none().then_some(name)
}

/// The preset that the stored knobs of a device are, and whether some of them have been turned
/// since. If none fits, it is the closest one, as long as no other one and no new device is as
/// close: nobody has loaded that.
/// Curves change nothing here. `None` for a Wave Synth, which stores the name of its preset.
pub fn preset_there(project: &Project, slot: &Slot) -> Option<(usize, bool)> {
    let device = &slot.device;
    let usual = |id| {
        let knob = parameter(slot, id).map(|knob| knob.default);
        knob.or_else(|| device.midi_effect()?.usual(id).map(f64::from))
    };
    // Each preset lists every knob.
    let new: Vec<(u16, f64)> = (preset_knobs(device, 0)?.into_iter())
        .filter_map(|(id, _)| Some((id, usual(id)?)))
        .collect();
    let stands = |&(id, new): &(u16, f64)| (id, slot.knobs.get(&id).copied().unwrap_or(new));
    let there: BTreeMap<_, _> = new.iter().map(stands).collect();
    // On a bus, a preset may have put Dry and Wet there. That is no edit, also if a track plays
    // into the bus since.
    let track = project.track(slot.track);
    let effect = device.built_in().and_then(effect_of);
    let effect = effect.filter(|_| track.is_some_and(|it| it.kind == TrackKind::Bus));
    let on_a_bus = effect.map(only_its_own_sound).unwrap_or_default();
    let turned = |from: &[(u16, f64)], most: usize| {
        let count = |on_a_bus: &[(u16, f64)]| {
            let is_turned = |&&(id, value): &&(u16, f64)| {
                let other = on_a_bus.iter().find(|knob| knob.0 == id);
                let value = other.map_or(value, |knob| knob.1);
                there
                    .get(&id)
                    .is_none_or(|stands| (stands - value).abs() > 1e-6)
            };
            from.iter().filter(is_turned).take(most).count()
        };
        count(&[]).min(count(&on_a_bus))
    };
    let mut fewest = turned(&new, usize::MAX);
    let mut closest = None;
    let all = (0..).map_while(|index| preset_knobs(device, index));
    for (index, knobs) in all.enumerate() {
        match turned(&knobs, fewest + 1) {
            0 => return Some((index, false)),
            less if less < fewest => (fewest, closest) = (less, Some((index, true))),
            same if same == fewest => closest = None,
            _ => {}
        }
    }
    closest
}

/// Writes knobs as a whole: a preset, a kit or the sound of a pad. A value that is there already
/// is written, too: of two people who load two of them at the same time, all hear one of the two
/// and nobody a mixture. A knob that is where a new device has it goes from the song, but not the
/// amount of a modulation: at 0 it is still assigned. `None` is where a new device has it. What
/// already is as it shall be is no step for Cmd-Z.
pub(crate) fn write_as_a_whole(
    editor: &mut Editor,
    label: &str,
    slot: SlotId,
    knobs: &[(u16, Option<f64>)],
) -> Result<(), EditError> {
    let there = editor.project().slot(slot);
    let there = there.ok_or(EditError::NoSuchSlot(slot))?;
    let is_wave_synth = instrument_of(&there.device) == Some(Instrument::WaveSynth);
    let usual = |id| {
        let has_usual = !(is_wave_synth && unpair(id).is_some());
        let knob = parameter(there, id).filter(|_| has_usual);
        knob.map(|knob| knob.default)
    };
    let stands = |id| there.knobs.get(&id).copied().or_else(|| usual(id));
    let is_there = |&(id, value): &(u16, Option<f64>)| {
        let wanted = value.or_else(|| usual(id));
        stands(id) == wanted
    };
    if knobs.iter().all(is_there) {
        return Ok(());
    }
    let stored =
        |&(id, value): &(u16, Option<f64>)| (id, value.filter(|value| usual(id) != Some(*value)));
    let stored: Vec<_> = knobs.iter().map(stored).collect();
    editor.group(label, |e| e.set_knobs(slot, &stored))
}
