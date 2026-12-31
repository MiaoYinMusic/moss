//! The controls and presets of each device that comes with Moss.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::LazyLock;

use moss_effects::{Effect, Kind, Parameter, Unit};
use moss_instruments::preset_text::{Format, Preset, Unreadable};
use moss_instruments::wave::{Part, pair, preset, unpair};
use moss_project_model::{Device, MIDI_STEPS, MidiEffect, StepLane};

use crate::Instrument;
use crate::effects::{effect_of, instrument_of, midi_parameters};
use crate::instrument_presets::InstrumentPreset;

/// What a factory preset can be good for, in browser order.
pub use moss_effects::CATEGORIES as GROUPS;

/// Six for each of the 128 keys that a Chord hears.
pub(crate) const PITCHES: Range<u16> = 3100..3868;
/// What a file can say about each of them. No window shows it as a knob.
static PITCH: Parameter = whole(PITCHES.start, "", 0, 127, 0);
/// The same for a step of a pattern, by lane.
static STEPS: LazyLock<Vec<Parameter>> = LazyLock::new(|| {
    let lane = |lane: StepLane| {
        let range = lane.range();
        let (min, max) = (*range.start(), *range.end());
        whole(lane.id(0), lane.name(), min, max, lane.neutral())
    };
    StepLane::ALL.map(lane).to_vec()
});

const fn whole(id: u16, name: &'static str, min: i32, max: i32, usual: i32) -> Parameter {
    let kind = Kind::Range {
        min: min as f64,
        mid: (min + max) as f64 / 2.,
        max: max as f64,
        unit: Unit::Count,
    };
    Parameter::new(id, name, kind, usual as f64)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactoryDevice {
    Fx(Effect),
    Midi(MidiEffect),
    Instrument(Instrument),
}

const WAVE_SYNTH: FactoryDevice = FactoryDevice::Instrument(Instrument::WaveSynth);

impl FactoryDevice {
    /// Also those that Moss does not offer yet.
    pub fn all() -> impl Iterator<Item = Self> {
        Effect::ALL
            .iter()
            .copied()
            .map(Self::Fx)
            .chain(MidiEffect::ALL.into_iter().map(Self::Midi))
            .chain(Instrument::ALL.into_iter().map(Self::Instrument))
    }

    /// Those that menus and agents offer and that a song can play. See [`Instrument::known`].
    pub fn known() -> impl Iterator<Item = Self> {
        Self::all().filter(|device| match device {
            Self::Instrument(instrument) => Instrument::known().contains(instrument),
            _ => true,
        })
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
        Self::known().find(|device| device.name().eq_ignore_ascii_case(name))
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

    /// The same for all that a song can keep for it, also a pitch or a step, which is no knob.
    fn field(self, id: u16) -> Option<&'static Parameter> {
        if self.is_pitch(id) {
            return Some(&PITCH);
        }
        match StepLane::of(id) {
            Some((lane, _)) if self.is_step(id) => STEPS.get(lane as usize),
            _ => self.parameter(id),
        }
    }

    /// Where a field stands as long as the song does not say it. `None` for what a new device does
    /// not have: a modulation, and a pitch.
    pub(crate) fn usual(self, id: u16) -> Option<f64> {
        let is_added = self.is_pitch(id) || self == WAVE_SYNTH && unpair(id).is_some();
        let field = self.field(id).filter(|_| !is_added)?;
        Some(field.default)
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
            WAVE_SYNTH => &preset::CATEGORIES,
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

    /// Whether this is a step of the pattern that somebody draws for an Arpeggiator.
    fn is_step(self, id: u16) -> bool {
        self == Self::Midi(MidiEffect::Arpeggiator) && StepLane::of(id).is_some()
    }

    /// Whether a sound with these values needs its pitches: a Chord in the Mode Per Key.
    pub(crate) fn has_pitches(self, values: &BTreeMap<u16, f64>) -> bool {
        self == Self::Midi(MidiEffect::Chord) && values.get(&3010) == Some(&1.)
    }

    /// The fields that a preset with these values sets.
    pub(crate) fn fields(self, values: &BTreeMap<u16, f64>) -> Vec<u16> {
        let knobs = self.parameters().iter().map(|knob| knob.id);
        let mut fields: Vec<_> = knobs.filter(|id| !self.keeps(*id)).collect();
        if self == Self::Midi(MidiEffect::Arpeggiator) {
            let steps = StepLane::ALL.into_iter();
            fields.extend(steps.flat_map(|lane| (0..MIDI_STEPS).map(move |step| lane.id(step))));
        }
        if self.has_pitches(values) {
            // Also those that neither the slot nor the preset has. Somebody else can load one
            // with other keys at the same time.
            fields.extend(PITCHES);
        }
        if self == WAVE_SYNTH {
            // Each modulation as a whole, as when somebody turns one of its numbers.
            let pairs = values.keys().filter_map(|id| unpair(*id));
            let pairs: BTreeSet<_> = pairs.map(|(source, target, _)| (source, target)).collect();
            fields.extend(pairs.into_iter().flat_map(|(source, target)| {
                [Part::Amount, Part::BothWays, Part::Via].map(|part| pair(source, target, part))
            }));
        }
        fields
    }

    /// Those that come with Moss, in the order of the list. A song knows them by their names.
    pub fn presets(self) -> &'static [InstrumentPreset] {
        static ALL: LazyLock<Vec<(FactoryDevice, Vec<InstrumentPreset>)>> = LazyLock::new(|| {
            let all = FactoryDevice::all().map(|device| (device, device.table()));
            all.collect()
        });
        let all = ALL.iter().find(|(device, _)| *device == self);
        all.map_or(&[], |(_, presets)| presets)
    }

    fn table(self) -> Vec<InstrumentPreset> {
        let own = |knobs: Option<Vec<(u16, f64)>>| knobs.expect("each preset has its knobs");
        let presets: Vec<_> = match self {
            WAVE_SYNTH => preset::factory().to_vec(),
            Self::Fx(effect) => (effect.presets().iter().enumerate())
                .map(|(index, it)| {
                    let knobs = own(effect.preset(index));
                    self.of_table(it.name, it.good_for, it.category, knobs)
                })
                .collect(),
            Self::Midi(effect) => (effect.presets().iter().enumerate())
                .map(|(index, it)| {
                    let knobs = own(effect.preset(index));
                    self.of_table(it.name, it.good_for, None, knobs)
                })
                .collect(),
            Self::Instrument(instrument) => (instrument.presets().into_iter().enumerate())
                .map(|(index, name)| {
                    let good_for = instrument.good_for(index).unwrap_or_default();
                    self.of_table(name, good_for, None, own(instrument.preset(index)))
                })
                .collect(),
        };
        let presets = presets.into_iter();
        presets
            .map(|sound| InstrumentPreset::factory(self, sound))
            .collect()
    }

    fn of_table(
        self,
        name: &str,
        good_for: &str,
        category: Option<&str>,
        knobs: Vec<(u16, f64)>,
    ) -> Preset {
        let values = self.values_of(&knobs.into_iter().collect());
        Preset {
            name: name.to_owned(),
            category: category.unwrap_or_default().to_owned(),
            good_for: good_for.to_owned(),
            values: values.expect("a factory preset uses known knobs"),
            ..Preset::default()
        }
    }

    pub(crate) fn values_of(self, knobs: &BTreeMap<u16, f64>) -> Option<BTreeMap<u16, f64>> {
        if self == WAVE_SYNTH {
            return preset::values_of(knobs);
        }
        let mut values = BTreeMap::new();
        for (&id, &value) in knobs {
            if self.keeps(id) || self.is_pitch(id) && !self.has_pitches(knobs) {
                continue;
            }
            let field = self.field(id)?;
            let value = self.stored(field, value);
            if !field.knows(value) {
                return None;
            }
            if self.usual(id) != Some(value) {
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
                parameter: &|id| self.field(id),
                values_of: &|knobs| self.values_of(knobs),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_factory_preset_uses_its_group_when_the_table_names_one() {
        let device = FactoryDevice::Fx(Effect::Eq);
        let table = [
            ("Clear", Some("Vocals")),
            ("Soft", None),
            ("Wide", Some("Other")),
        ];
        let groups = table.map(|(name, category)| {
            let preset = device.of_table(name, "", category, Vec::new());
            InstrumentPreset::factory(device, preset).category()
        });
        assert_eq!(groups, ["Vocals", "", ""]);
        assert!(device.categories().is_empty());
    }
}
