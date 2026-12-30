//! The controls and presets of each device that comes with Moss.

use std::collections::BTreeMap;

use moss_effects::{Effect, Parameter};
use moss_instruments::preset_text::{Format, Preset, Unreadable};
use moss_instruments::wave::preset;
use moss_project_model::{Device, MidiEffect};

use crate::Instrument;
use crate::effects::{effect_of, instrument_of, midi_parameters};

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

    pub fn categories(self) -> &'static [&'static str] {
        match self {
            Self::Instrument(Instrument::WaveSynth) => &preset::CATEGORIES,
            _ => &[],
        }
    }

    /// Presets leave these settings with the song.
    pub fn keeps(self, id: u16) -> bool {
        match self {
            Self::Midi(MidiEffect::Chord) => (3100..3868).contains(&id),
            Self::Midi(MidiEffect::Transposer) => id == 3022,
            _ => false,
        }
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
        self.indexed_presets(instrument.presets(), |index| {
            instrument
                .preset(index)
                .expect("each named preset has settings")
                .into_iter()
                .collect()
        })
    }

    fn midi_presets(self, effect: MidiEffect) -> Vec<Preset> {
        self.indexed_presets(effect.presets(), |index| {
            effect
                .preset(index)
                .expect("each named preset has settings")
                .into_iter()
                .filter_map(|(id, value)| Some((id, value?)))
                .collect()
        })
    }

    fn indexed_presets(
        self,
        names: Vec<&str>,
        knobs: impl Fn(usize) -> BTreeMap<u16, f64>,
    ) -> Vec<Preset> {
        names
            .into_iter()
            .enumerate()
            .map(|(index, name)| Preset {
                name: name.to_owned(),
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
            if self.keeps(id) {
                continue;
            }
            let knob = self.parameter(id)?;
            let value = knob.clamp(value);
            let value = match self {
                Self::Midi(_) => value.round(),
                _ => value,
            };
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
                parameter: &|id| self.parameter(id),
                values_of: &|knobs| self.values_of(knobs),
            },
        )
    }
}
