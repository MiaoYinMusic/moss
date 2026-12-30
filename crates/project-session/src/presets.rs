//! The presets of all devices that come with Moss: one list, and one way to write one.

use moss_instruments::{drums, sampler, wave::unpair};
use moss_project_model::{Device, EditError, Editor, SlotId};

use crate::Instrument;
use crate::effects::{effect_of, instrument_of, parameter};

/// A preset as a list shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    pub name: &'static str,
    /// What it is good for, in a few words, where Moss says it.
    pub good_for: Option<&'static str>,
}

/// Those of a device, in the order of [`Session::load_preset`](crate::Session::load_preset).
pub fn presets(device: &Device) -> Vec<Preset> {
    if let Some(effect) = device.midi_effect() {
        let presets = effect.presets().iter().map(|preset| Preset {
            name: preset.name,
            good_for: Some(preset.good_for),
        });
        return presets.collect();
    }
    if let Some(instrument) = instrument_of(device) {
        let presets = instrument.presets().into_iter().enumerate();
        let presets = presets.map(|(index, name)| Preset {
            name,
            good_for: match instrument {
                Instrument::Drums => drums::kit_purpose(index),
                Instrument::Sampler => sampler::preset_purpose(index),
                _ => None,
            },
        });
        return presets.collect();
    }
    let effect = device.built_in().and_then(effect_of);
    let presets = effect.into_iter().flat_map(|effect| effect.presets());
    let presets = presets.map(|preset| Preset {
        name: preset.name,
        good_for: Some(preset.good_for),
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

/// Writes knobs as a whole: a preset, a kit or the sound of a pad. A value that is there already
/// is written, too: of two people who load two of them at the same time, all hear one of the two
/// and nobody a mixture. A knob that is where a new device has it goes from the song, but not the
/// amount of a modulation: at 0 it is still assigned. What already is as it shall be is no step
/// for Cmd-Z.
pub(crate) fn write_as_a_whole(
    editor: &mut Editor,
    label: &str,
    slot: SlotId,
    knobs: &[(u16, f64)],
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
    if knobs.iter().all(|(id, value)| stands(*id) == Some(*value)) {
        return Ok(());
    }
    let stored = |&(id, value): &(u16, f64)| (id, (usual(id) != Some(value)).then_some(value));
    let stored: Vec<_> = knobs.iter().map(stored).collect();
    editor.group(label, |e| e.set_knobs(slot, &stored))
}
