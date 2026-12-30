//! The factory sounds of the Wave Synth, and what its presets keep.

use super::{Part, pair, parameter, unpair};
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// In the order in which they are shown.
pub const CATEGORIES: [&str; 10] = [
    "Bass", "Lead", "Pad", "Keys", "Pluck", "Strings", "Brass", "Bell", "FX", "Other",
];

/// The files with ours, in the same order.
const FILES: [&str; CATEGORIES.len()] = [
    include_str!("presets/bass.txt"),
    include_str!("presets/lead.txt"),
    include_str!("presets/pad.txt"),
    include_str!("presets/keys.txt"),
    include_str!("presets/pluck.txt"),
    include_str!("presets/strings.txt"),
    include_str!("presets/brass.txt"),
    include_str!("presets/bell.txt"),
    include_str!("presets/fx.txt"),
    include_str!("presets/other.txt"),
];

use crate::preset_text::{Format, read_one};
pub use crate::preset_text::{Preset, Unreadable};

const DEVICE: &str = "Wave Synth";
const FORMAT: Format<'_> = Format {
    device: DEVICE,
    known: &|_| false,
    parameter: &parameter,
    values_of: &values_of,
};

impl Preset {
    pub fn read(file: &[u8]) -> Result<Self, Unreadable> {
        Self::read_for(file, &FORMAT)
    }

    pub fn write(&self) -> String {
        self.write_for(DEVICE)
    }
}

/// What a preset holds of these knobs: those that are not where they are at first, and the amount
/// of each modulation, because one of 0 is assigned, too. `None` if only a newer Moss knows them.
pub fn values_of(knobs: &BTreeMap<u16, f64>) -> Option<BTreeMap<u16, f64>> {
    let mut values = BTreeMap::new();
    for (&id, &value) in knobs {
        let knob = parameter(id)?;
        let value = knob.clamp(value);
        if !knob.knows(value) {
            return None;
        }
        let differs = value != knob.default;
        let is_kept = match unpair(id) {
            None => differs,
            Some((_, _, Part::Amount)) => true,
            Some((source, target, _)) => {
                differs && knobs.contains_key(&pair(source, target, Part::Amount))
            }
        };
        if is_kept {
            values.insert(id, value);
        }
    }
    Some(values)
}

/// Those that come with Moss, by category.
pub fn factory() -> &'static [Preset] {
    static ALL: LazyLock<Vec<Preset>> = LazyLock::new(|| {
        let mut lines = FILES.into_iter().flat_map(str::lines).peekable();
        let mut all = Vec::new();
        while lines.peek().is_some() {
            all.push(read_one(&mut lines, &FORMAT).expect("a test reads them all"));
        }
        all
    });
    &ALL
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_factory_presets_write_the_same_bytes_as_their_files() {
        let written: String = factory().iter().map(Preset::write).collect();
        assert_eq!(written.as_bytes(), FILES.concat().as_bytes());
    }
}
