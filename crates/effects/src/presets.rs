//! Settings of the effects for a purpose, each about as loud as the sound without them.

use crate::Effect;

/// The sounds that presets are for, as a list has them one below the other.
pub const CATEGORIES: [&str; 6] = ["Vocals", "Drums", "Bass", "Guitar", "Keys", "Mix"];

pub(crate) const VOCALS: Option<&str> = Some(CATEGORIES[0]);
pub(crate) const DRUMS: Option<&str> = Some(CATEGORIES[1]);
pub(crate) const BASS: Option<&str> = Some(CATEGORIES[2]);
pub(crate) const GUITAR: Option<&str> = Some(CATEGORIES[3]);
pub(crate) const KEYS: Option<&str> = Some(CATEGORIES[4]);
pub(crate) const WHOLE_MIX: Option<&str> = Some(CATEGORIES[5]);

pub struct Preset {
    pub name: &'static str,
    /// What it is good for, in a few words.
    pub good_for: &'static str,
    /// One of [`CATEGORIES`]. Those of a Gain are for any sound and have none.
    pub category: Option<&'static str>,
    /// What differs from the defaults: the ids and their numbers.
    pub knobs: &'static [(u16, f64)],
}

impl Effect {
    pub fn presets(self) -> &'static [Preset] {
        match self {
            Self::Gain => crate::gain::PRESETS,
            Self::Eq => crate::eq::PRESETS,
            Self::Compressor => crate::dynamics::presets::COMPRESSOR,
            Self::Reverb => crate::reverb::PRESETS,
            Self::Delay => crate::delay::PRESETS,
            Self::Limiter => crate::dynamics::presets::LIMITER,
            Self::Gate => crate::dynamics::presets::GATE,
        }
    }

    /// Where a preset puts each number, also those that it leaves at their default. Whoever loads
    /// it writes all of them, so that nothing stays from the sound before.
    pub fn preset(self, index: usize) -> Option<Vec<(u16, f64)>> {
        let preset = self.presets().get(index)?;
        let all = self.parameters().iter().map(|knob| {
            let own = preset.knobs.iter().find(|(id, _)| *id == knob.id);
            (knob.id, own.map_or(knob.default, |(_, value)| *value))
        });
        Some(all.collect())
    }
}
