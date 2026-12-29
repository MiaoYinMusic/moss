//! A sound of the Wave Synth as a text. Ours are in the program, and those of people are files
//! that they send each other. So a file that somebody has saved stays readable for ever.
//!
//! A newer Moss may add lines that an older one can do without. It keeps them. For anything that
//! an older Moss has to understand, the number in the first line goes up. The last line stays.
//!
//! A line that begins with a space belongs to the one before it, so only a line that a newer Moss
//! has added can have some. Empty lines mean nothing.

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

const FIRST: &str = "moss preset ";
const DEVICE: &str = "device Wave Synth";
const END: &str = "end";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preset {
    pub name: String,
    /// One of [`CATEGORIES`], or one that only a newer Moss has.
    pub category: String,
    /// Empty for a macro without a name.
    pub macros: [String; 4],
    /// As [`values_of`] gives them.
    pub values: BTreeMap<u16, f64>,
    /// Lines that only a newer Moss understands.
    pub unknown: Vec<String>,
}

/// Why a file is no sound here. Never half a sound: that would be a wrong one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreadable {
    /// A newer Moss can read it.
    Newer,
    Damaged,
    /// The disk does not give it to Moss.
    Closed,
}
use Unreadable::{Damaged, Newer};

impl Preset {
    pub fn read(file: &[u8]) -> Result<Self, Unreadable> {
        let text = std::str::from_utf8(file).map_err(|_| Damaged)?.trim_end();
        // First, because half a word at the end can look like one of a newer Moss.
        if text.lines().next_back() != Some(END) {
            return Err(Damaged);
        }
        let mut lines = text.lines();
        let preset = read_one(&mut lines)?;
        lines.next().is_none().then_some(preset).ok_or(Damaged)
    }

    pub fn write(&self) -> String {
        let (name, category) = (one_line(&self.name), one_line(&self.category));
        let mut text = format!("{FIRST}1\n{DEVICE}\nname {name}\ncategory {category}\n");
        for (number, name) in (1..).zip(self.macros.each_ref().map(|name| one_line(name))) {
            if !name.is_empty() {
                text += &format!("macro {number} {name}\n");
            }
        }
        for (id, value) in &self.values {
            text += &format!("{id} {value}\n");
        }
        for line in &self.unknown {
            text += &format!("{line}\n");
        }
        text + END + "\n"
    }
}

/// In a shared song, a name can be anything.
fn one_line(name: &str) -> String {
    name.replace(char::is_control, " ").trim().to_owned()
}

/// Up to its line `end`. The next preset may follow.
fn read_one<'a>(lines: &mut impl Iterator<Item = &'a str>) -> Result<Preset, Unreadable> {
    let number = lines.next().and_then(|line| line.strip_prefix(FIRST));
    match number.and_then(|number| number.parse::<u32>().ok()) {
        Some(1) => {}
        Some(2..) => return Err(Newer),
        _ => return Err(Damaged),
    }
    match lines.next() {
        Some(DEVICE) => {}
        Some(other) if other.starts_with("device ") => return Err(Newer),
        _ => return Err(Damaged),
    }
    let mut preset = Preset::default();
    let mut knobs = BTreeMap::new();
    let mut is_unknown = false;
    for line in lines.filter(|line| !line.trim().is_empty()) {
        if line.starts_with(char::is_whitespace) {
            if !is_unknown {
                return Err(Damaged);
            }
            preset.unknown.push(line.into());
            continue;
        }
        is_unknown = false;
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            END => {
                preset.values = values_of(&knobs).ok_or(Newer)?;
                return Ok(preset);
            }
            "name" => preset.name = one_line(rest),
            "category" => preset.category = one_line(rest),
            _ if word.starts_with(|c: char| c.is_ascii_digit()) => {
                let (id, value) = read_value(word, rest).ok_or(Damaged)?;
                knobs.insert(id, value);
            }
            _ => match read_macro(line) {
                Some((number, name)) => preset.macros[number] = one_line(name),
                None => {
                    preset.unknown.push(line.into());
                    is_unknown = true;
                }
            },
        }
    }
    Err(Damaged)
}

/// One that this Moss does not know can have any number.
fn read_value(id: &str, value: &str) -> Option<(u16, f64)> {
    let (id, value) = (id.parse().ok()?, value.parse::<f64>().ok()?);
    let is_possible = parameter(id).is_none_or(|knob| knob.clamp(value) == value);
    (value.is_finite() && is_possible).then_some((id, value))
}

fn read_macro(line: &str) -> Option<(usize, &str)> {
    let (number, name) = line.strip_prefix("macro ")?.split_once(' ')?;
    let place = ["1", "2", "3", "4"].iter().position(|it| *it == number)?;
    Some((place, name))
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
            all.push(read_one(&mut lines).expect("a test reads them all"));
        }
        all
    });
    &ALL
}
