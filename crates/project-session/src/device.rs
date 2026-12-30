//! The controls and presets of each device that comes with Moss.

use std::collections::BTreeMap;
use std::ops::Range;

use moss_effects::{Effect, Kind, Parameter, Unit};
use moss_instruments::preset_text::{Format, Preset, Unreadable};
use moss_instruments::wave::preset;
use moss_project_model::{Device, MidiEffect};

use crate::Instrument;
use crate::effects::{effect_of, instrument_of, midi_parameters};

/// What a factory preset can be good for, in browser order.
pub const GROUPS: [&str; 6] = ["Vocals", "Drums", "Bass", "Guitar", "Keys", "Mix"];

/// Six for each of the 128 keys that a Chord hears.
pub(crate) const PITCHES: Range<u16> = 3100..3868;
/// What a file can say about each of them. No window shows it as a knob.
static PITCH: Parameter = Parameter {
    id: PITCHES.start,
    name: "",
    group: "",
    kind: Kind::Range {
        min: 0.,
        mid: 63.5,
        max: 127.,
        unit: Unit::Semitones,
    },
    default: 0.,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactoryDevice {
    Fx(Effect),
    Midi(MidiEffect),
    Instrument(Instrument),
}

impl FactoryDevice {
    pub fn all() -> impl Iterator<Item = Self> {
        Effect::ALL
            .iter()
            .copied()
            .map(Self::Fx)
            .chain(MidiEffect::ALL.into_iter().map(Self::Midi))
            .chain(Instrument::ALL.into_iter().map(Self::Instrument))
    }

    pub fn of(device: &Device) -> Option<Self> {
        match device {
            Device::BuiltIn(effect) => effect_of(effect).map(Self::Fx),
            Device::MidiFx(effect) => Some(Self::Midi(*effect)),
            Device::Instrument { .. } => instrument_of(device).map(Self::Instrument),
            _ => None,
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::all().find(|device| device.name().eq_ignore_ascii_case(name))
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Fx(effect) => effect.name(),
            Self::Midi(effect) => effect.name(),
            Self::Instrument(instrument) => instrument.name(),
        }
    }

    pub fn parameters(self) -> &'static [Parameter] {
        match self {
            Self::Fx(effect) => effect.parameters(),
            Self::Midi(effect) => midi_parameters(effect),
            Self::Instrument(instrument) => instrument.parameters(),
        }
    }

    pub fn parameter(self, id: u16) -> Option<&'static Parameter> {
        match self {
            Self::Instrument(instrument) => instrument.parameter(id),
            _ => self.parameters().iter().find(|p| p.id == id),
        }
    }

    /// What a song keeps of a value of this knob.
    pub fn stored(self, knob: &Parameter, value: f64) -> f64 {
        let value = knob.clamp(value);
        match self {
            Self::Midi(_) => value.round(),
            _ => value,
        }
    }

    pub fn categories(self) -> &'static [&'static str] {
        match self {
            Self::Instrument(Instrument::WaveSynth) => &preset::CATEGORIES,
            _ => &[],
        }
    }

    /// Presets leave these settings with the song.
    pub(crate) fn keeps(self, id: u16) -> bool {
        self == Self::Midi(MidiEffect::Transposer) && id == 3022
    }

    /// Whether this is one of the pitches that a Chord has for each key.
    pub(crate) fn is_pitch(self, id: u16) -> bool {
        self == Self::Midi(MidiEffect::Chord) && PITCHES.contains(&id)
    }

    /// Whether a sound with these values needs its pitches: a Chord in the Mode Per Key.
    pub(crate) fn has_pitches(self, values: &BTreeMap<u16, f64>) -> bool {
        self == Self::Midi(MidiEffect::Chord) && values.get(&3010) == Some(&1.)
    }

    pub fn presets(self) -> Vec<Preset> {
        match self {
            Self::Instrument(Instrument::WaveSynth) => preset::factory().to_vec(),
            Self::Instrument(Instrument::Synth) => self.instrument_presets(Instrument::Synth),
            Self::Instrument(Instrument::Drums) => self.instrument_presets(Instrument::Drums),
            Self::Instrument(Instrument::Sampler) => self.instrument_presets(Instrument::Sampler),
            Self::Midi(MidiEffect::Arpeggiator) => self.midi_presets(MidiEffect::Arpeggiator),
            Self::Midi(MidiEffect::Chord) => self.midi_presets(MidiEffect::Chord),
            Self::Midi(MidiEffect::Transposer) => vec![],
            Self::Midi(MidiEffect::Velocity) => vec![],
            Self::Midi(MidiEffect::NoteRepeater) => vec![],
            Self::Midi(MidiEffect::Randomizer) => vec![],
            Self::Fx(Effect::Gain) => vec![],
            Self::Fx(Effect::Eq) => vec![],
            Self::Fx(Effect::Compressor) => vec![],
            Self::Fx(Effect::Reverb) => vec![],
            Self::Fx(Effect::Delay) => vec![],
            Self::Fx(Effect::Limiter) => vec![],
            Self::Fx(Effect::Gate) => vec![],
        }
    }

    fn instrument_presets(self, instrument: Instrument) -> Vec<Preset> {
        let names = instrument.presets();
        self.indexed_presets(names.into_iter().map(|name| (name, None)), |index| {
            instrument
                .preset(index)
                .expect("each named preset has settings")
                .into_iter()
                .collect()
        })
    }

    fn midi_presets(self, effect: MidiEffect) -> Vec<Preset> {
        let names = effect.presets();
        self.indexed_presets(names.into_iter().map(|name| (name, None)), |index| {
            effect
                .preset(index)
                .expect("each named preset has settings")
                .into_iter()
                .filter_map(|(id, value)| Some((id, value?)))
                .collect()
        })
    }

    fn indexed_presets<'a>(
        self,
        table: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
        knobs: impl Fn(usize) -> BTreeMap<u16, f64>,
    ) -> Vec<Preset> {
        table
            .into_iter()
            .enumerate()
            .map(|(index, (name, category))| Preset {
                name: name.to_owned(),
                category: category.unwrap_or_default().to_owned(),
                values: self
                    .values_of(&knobs(index))
                    .expect("a factory preset uses known knobs"),
                ..Preset::default()
            })
            .collect()
    }

    pub(crate) fn values_of(self, knobs: &BTreeMap<u16, f64>) -> Option<BTreeMap<u16, f64>> {
        if self == Self::Instrument(Instrument::WaveSynth) {
            return preset::values_of(knobs);
        }
        let mut values = BTreeMap::new();
        for (&id, &value) in knobs {
            if self.is_pitch(id) {
                if self.has_pitches(knobs) {
                    values.insert(id, value.round().clamp(0., 127.));
                }
                continue;
            }
            if self.keeps(id) {
                continue;
            }
            let knob = self.parameter(id)?;
            let value = self.stored(knob, value);
            if !knob.knows(value) {
                return None;
            }
            if value != knob.default {
                values.insert(id, value);
            }
        }
        Some(values)
    }

    pub(crate) fn read_preset(self, bytes: &[u8]) -> Result<Preset, Unreadable> {
        Preset::read_for(
            bytes,
            &Format {
                device: self.name(),
                known: &|name| Self::named(name).is_some(),
                parameter: &|id| match self.is_pitch(id) {
                    true => Some(&PITCH),
                    false => self.parameter(id),
                },
                values_of: &|knobs| self.values_of(knobs),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument_presets::InstrumentPreset;

    #[test]
    fn a_factory_preset_uses_its_group_when_the_table_names_one() {
        let device = FactoryDevice::Fx(Effect::Eq);
        let table = [
            ("Clear", Some("Vocals")),
            ("Soft", None),
            ("Wide", Some("Other")),
        ];
        let presets = device.indexed_presets(table, |_| BTreeMap::new());
        let groups = presets.into_iter().map(|preset| {
            let preset = InstrumentPreset::factory(device, preset);
            preset.category()
        });
        assert_eq!(groups.collect::<Vec<_>>(), ["Vocals", "", ""]);
        assert!(device.categories().is_empty());
    }
}
