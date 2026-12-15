use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{Project, Ticks};

const LETTERS: &[u8; 7] = b"CDEFGAB";
const NATURAL: [i8; 7] = [0, 2, 4, 5, 7, 9, 11];

/// A written note, with at most one sharp or flat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NoteName {
    /// C through B, counted from zero.
    pub letter: u8,
    pub accidental: i8,
}

impl NoteName {
    pub fn parse(text: &str) -> Option<Self> {
        let (note, rest) = Self::prefix(text.trim())?;
        rest.is_empty().then_some(note)
    }

    pub(crate) fn prefix(text: &str) -> Option<(Self, &str)> {
        let first = text.as_bytes().first()?.to_ascii_uppercase();
        let letter = LETTERS.iter().position(|&l| l == first)? as u8;
        let rest = &text[1..];
        let (accidental, rest) = if let Some(rest) = rest.strip_prefix(['#', '♯']) {
            (1, rest)
        } else if let Some(rest) = rest.strip_prefix(['b', '♭']) {
            (-1, rest)
        } else {
            (0, rest)
        };
        Some((Self { letter, accidental }, rest))
    }

    pub(crate) fn repaired(self) -> Self {
        Self {
            letter: self.letter.min(6),
            accidental: self.accidental.clamp(-1, 1),
        }
    }

    pub fn pitch_class(self) -> u8 {
        let note = self.repaired();
        (NATURAL[note.letter as usize] + note.accidental).rem_euclid(12) as u8
    }
}

impl fmt::Display for NoteName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let note = self.repaired();
        let sign = match note.accidental {
            -1 => "b",
            1 => "#",
            _ => "",
        };
        write!(f, "{}{sign}", LETTERS[note.letter as usize] as char)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeySignature {
    fifths: i8,
    is_minor: bool,
}

impl KeySignature {
    pub fn new(fifths: i8, is_minor: bool) -> Option<Self> {
        (-7..=7)
            .contains(&fifths)
            .then_some(Self { fifths, is_minor })
    }

    pub fn fifths(self) -> i8 {
        self.fifths.clamp(-7, 7)
    }

    pub fn is_minor(self) -> bool {
        self.is_minor
    }

    pub fn all() -> impl Iterator<Item = Self> {
        [false, true]
            .into_iter()
            .flat_map(|is_minor| (-7..=7).map(move |fifths| Self { fifths, is_minor }))
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (note, mode) = NoteName::prefix(text.trim())?;
        let is_minor = match mode.trim().to_ascii_lowercase().as_str() {
            "" | "maj" | "major" => false,
            "m" | "min" | "minor" => true,
            _ => return None,
        };
        Self::all().find(|k| k.is_minor == is_minor && k.tonic() == note)
    }

    pub fn tonic(self) -> NoteName {
        let first = if self.is_minor { 5 } else { 0 };
        self.scale_note((first + 4 * self.fifths()).rem_euclid(7) as u8)
    }

    fn scale_note(self, letter: u8) -> NoteName {
        // F C G D A E B. Flats take the reverse order.
        let order = [1, 3, 5, 0, 2, 4, 6][letter as usize];
        let n = self.fifths();
        let accidental = if order < n {
            1
        } else if order >= 7 + n {
            -1
        } else {
            0
        };
        NoteName { letter, accidental }
    }

    pub fn spell(self, pitch_class: u8) -> NoteName {
        let pitch = pitch_class % 12;
        for letter in 0..7 {
            let note = self.scale_note(letter);
            if note.pitch_class() == pitch {
                return note;
            }
        }
        let sharp = [0, 0, 1, 1, 2, 3, 3, 4, 4, 5, 5, 6];
        let flat = [0, 1, 1, 2, 2, 3, 4, 4, 5, 5, 6, 6];
        let letter = if self.fifths < 0 { flat } else { sharp }[pitch as usize];
        NoteName {
            letter,
            accidental: pitch as i8 - NATURAL[letter as usize],
        }
    }

    pub fn distance_to(self, other: Self) -> i32 {
        if self.is_minor != other.is_minor && self.fifths == other.fifths {
            return 0;
        }
        let distance =
            i32::from(other.tonic().pitch_class()) - i32::from(self.tonic().pitch_class());
        (distance + 5).rem_euclid(12) - 5
    }
}

impl fmt::Display for KeySignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}{}",
            self.tonic(),
            if self.is_minor { "m" } else { "" }
        )
    }
}

/// Key changes in time order, starting at zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keys(Vec<(Ticks, KeySignature)>);

impl Default for Keys {
    fn default() -> Self {
        Self(vec![(0, KeySignature::default())])
    }
}

impl Keys {
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (Ticks, KeySignature)> {
        self.0.iter().copied()
    }

    pub fn at(&self, tick: Ticks) -> KeySignature {
        let next = self.0.partition_point(|&(t, _)| t <= tick);
        self.0[next.saturating_sub(1)].1
    }

    pub fn starting_at(&self, tick: Ticks) -> Option<KeySignature> {
        let i = self.0.binary_search_by_key(&tick, |&(t, _)| t).ok()?;
        Some(self.0[i].1)
    }

    pub fn next_after(&self, tick: Ticks) -> Option<Ticks> {
        let next = self.0.partition_point(|&(t, _)| t <= tick);
        self.0.get(next).map(|&(t, _)| t)
    }

    pub(crate) fn set(&mut self, tick: Ticks, key: Option<KeySignature>) {
        match (self.0.binary_search_by_key(&tick, |&(t, _)| t), key) {
            (Ok(i), Some(key)) => self.0[i].1 = key,
            (Err(i), Some(key)) => self.0.insert(i, (tick, key)),
            (Ok(0), None) => self.0[0].1 = KeySignature::default(),
            (Ok(i), None) => {
                self.0.remove(i);
            }
            (Err(_), None) => {}
        }
    }
}

impl Project {
    pub fn keys(&self) -> &Keys {
        &self.keys
    }
}
