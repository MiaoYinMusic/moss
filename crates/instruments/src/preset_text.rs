//! A preset of one of Moss’s devices as text. Ours are in the program, and those of people are files
//! that they send each other. So a file that somebody has saved stays readable for ever.
//!
//! A newer Moss may add lines that an older one can do without. It keeps them. For anything that
//! an older Moss has to understand, the number in the first line goes up. The last line stays.
//!
//! A line that begins with a space belongs to the one before it, so only a line that a newer Moss
//! has added can have some. Empty lines mean nothing.

use std::collections::BTreeMap;

use moss_effects::Parameter;

const FIRST: &str = "moss preset ";
const END: &str = "end";

type Values = BTreeMap<u16, f64>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preset {
    pub name: String,
    /// A category of the device, or one that only a newer Moss has.
    pub category: String,
    pub good_for: String,
    /// Empty for a macro without a name.
    pub macros: [String; 4],
    /// Only the values the device keeps in a preset.
    pub values: Values,
    /// Lines that only a newer Moss understands.
    pub unknown: Vec<String>,
}

/// Why a file is no sound here. Never half a sound: that would be a wrong one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreadable {
    /// A newer Moss can read it.
    Newer,
    /// It belongs to another device of this Moss.
    Other,
    Damaged,
    /// The disk does not give it to Moss.
    Closed,
}
use Unreadable::{Damaged, Newer};

/// The rules of the device that owns a preset file.
pub struct Format<'a> {
    pub device: &'a str,
    pub known: &'a dyn Fn(&str) -> bool,
    pub parameter: &'a dyn Fn(u16) -> Option<&'static Parameter>,
    pub values_of: &'a dyn Fn(&Values) -> Option<Values>,
}

impl Preset {
    pub fn read_for(file: &[u8], format: &Format<'_>) -> Result<Self, Unreadable> {
        let text = std::str::from_utf8(file).map_err(|_| Damaged)?.trim_end();
        // First, because half a word at the end can look like one of a newer Moss.
        if text.lines().next_back() != Some(END) {
            return Err(Damaged);
        }
        let mut lines = text.lines();
        let preset = read_one(&mut lines, format)?;
        lines.next().is_none().then_some(preset).ok_or(Damaged)
    }

    pub fn write_for(&self, device: &str) -> String {
        let (name, category) = (one_line(&self.name), one_line(&self.category));
        let mut text = format!("{FIRST}1\ndevice {device}\nname {name}\ncategory {category}\n");
        let good_for = one_line(&self.good_for);
        if !good_for.is_empty() {
            text += &format!("good_for {good_for}\n");
        }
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
pub(crate) fn read_one<'a>(
    lines: &mut impl Iterator<Item = &'a str>,
    format: &Format<'_>,
) -> Result<Preset, Unreadable> {
    let number = lines.next().and_then(|line| line.strip_prefix(FIRST));
    match number.and_then(|number| number.parse::<u32>().ok()) {
        Some(1) => {}
        Some(2..) => return Err(Newer),
        _ => return Err(Damaged),
    }
    let device = lines
        .next()
        .and_then(|line| line.strip_prefix("device "))
        .filter(|device| !device.is_empty())
        .ok_or(Damaged)?;
    if !device.eq_ignore_ascii_case(format.device) {
        return Err(if (format.known)(device) {
            Unreadable::Other
        } else {
            Newer
        });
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
                preset.values = (format.values_of)(&knobs).ok_or(Newer)?;
                return Ok(preset);
            }
            "name" => preset.name = one_line(rest),
            "category" => preset.category = one_line(rest),
            "good_for" => preset.good_for = one_line(rest),
            _ if word.starts_with(|c: char| c.is_ascii_digit()) => {
                let (id, value) = read_value(word, rest, format).ok_or(Damaged)?;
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
fn read_value(id: &str, value: &str, format: &Format<'_>) -> Option<(u16, f64)> {
    let (id, value) = (id.parse().ok()?, value.parse::<f64>().ok()?);
    let is_possible = (format.parameter)(id).is_none_or(|knob| knob.clamp(value) == value);
    (value.is_finite() && is_possible).then_some((id, value))
}

fn read_macro(line: &str) -> Option<(usize, &str)> {
    let (number, name) = line.strip_prefix("macro ")?.split_once(' ')?;
    let place = ["1", "2", "3", "4"].iter().position(|it| *it == number)?;
    Some((place, name))
}
