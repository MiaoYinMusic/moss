//! Chords are part of the file format. Only append variants and extension
//! bits. Leave bits from a newer Moss alone, even when editing a chord.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::change_table::Record;
use crate::project::value::Birth;
use crate::{ChordId, Field, KeySignature, NoteName, PersonId, Project, Ticks};
use ChordKind::*;
use Extension::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChordSpan {
    pub id: ChordId,
    pub start: Ticks,
    pub length: Ticks,
    pub chord: Chord,
    pub author: PersonId,
}

impl Project {
    pub fn chords(&self) -> &[crate::ChordSpan] {
        &self.chords
    }

    pub fn chord_at(&self, tick: Ticks) -> Option<&crate::ChordSpan> {
        let next = self.chords.partition_point(|c| c.start <= tick);
        self.chords
            .get(next.checked_sub(1)?)
            .filter(|c| tick < c.end())
    }
}

/// Where a chord begins before its neighbours cut it, and what moves with its section.
pub(crate) fn chord_start(record: &Record) -> Option<Ticks> {
    let Some(&Birth::Chord { start, .. }) = record.birth() else {
        return None;
    };
    Some(record.integer(Field::START).unwrap_or(start))
}

impl ChordSpan {
    pub fn end(self) -> Ticks {
        self.start + self.length
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chord {
    pub root: NoteName,
    pub kind: ChordKind,
    pub extensions: Extensions,
    pub bass: Option<NoteName>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChordKind {
    Major,
    Minor,
    Augmented,
    Diminished,
    Sus4,
    Sus2,
    Power,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extension {
    Sixth,
    Seventh,
    MajorSeventh,
    FlatFifth,
    SharpFifth,
    FlatNinth,
    Ninth,
    SharpNinth,
    Eleventh,
    SharpEleventh,
    FlatThirteenth,
    Thirteenth,
}

impl Extension {
    pub const ALL: [Self; 12] = [
        Sixth,
        Seventh,
        MajorSeventh,
        FlatFifth,
        SharpFifth,
        FlatNinth,
        Ninth,
        SharpNinth,
        Eleventh,
        SharpEleventh,
        FlatThirteenth,
        Thirteenth,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Sixth => "6",
            Seventh => "7",
            MajorSeventh => "maj7",
            FlatFifth => "b5",
            SharpFifth => "#5",
            FlatNinth => "b9",
            Ninth => "9",
            SharpNinth => "#9",
            Eleventh => "11",
            SharpEleventh => "#11",
            FlatThirteenth => "b13",
            Thirteenth => "13",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extensions(u16);

impl Extensions {
    pub const ALL: [Extension; 12] = Extension::ALL;

    pub fn has(self, extension: Extension) -> bool {
        self.0 & (1 << extension as u16) != 0
    }

    pub fn with(self, extension: Extension) -> Self {
        let rest = match extension {
            Seventh => self.without(MajorSeventh),
            MajorSeventh => self.without(Seventh),
            FlatFifth => self.without(SharpFifth),
            SharpFifth => self.without(FlatFifth),
            _ => self,
        };
        Self(rest.0 | (1 << extension as u16))
    }

    pub fn without(self, extension: Extension) -> Self {
        Self(self.0 & !(1 << extension as u16))
    }

    fn insert(&mut self, extension: Extension) -> Option<()> {
        let next = self.with(extension);
        // A repeated or contradictory alteration is probably a typing error.
        if next.0.count_ones() <= self.0.count_ones() {
            return None;
        }
        *self = next;
        Some(())
    }
}

/// The chords that get a name from their pitches, each kind with what usually comes with it.
const USUAL: &[(ChordKind, &[&[Extension]])] = &[
    (
        Major,
        &[
            &[],
            &[Sixth],
            &[Sixth, Ninth],
            &[Ninth],
            &[Eleventh],
            &[Seventh],
            &[Seventh, Ninth],
            &[Seventh, Eleventh],
            &[Seventh, Ninth, Eleventh],
            &[Seventh, Thirteenth],
            &[Seventh, Ninth, Thirteenth],
            &[Seventh, FlatFifth],
            &[Seventh, SharpFifth],
            &[Seventh, FlatNinth],
            &[Seventh, SharpNinth],
            &[Seventh, SharpEleventh],
            &[Seventh, Ninth, SharpEleventh],
            &[Seventh, FlatThirteenth],
            &[MajorSeventh],
            &[MajorSeventh, Ninth],
            &[MajorSeventh, Thirteenth],
            &[MajorSeventh, Ninth, Thirteenth],
            &[MajorSeventh, SharpFifth],
            &[MajorSeventh, SharpEleventh],
            &[MajorSeventh, Ninth, SharpEleventh],
        ],
    ),
    (
        Minor,
        &[
            &[],
            &[Sixth],
            &[Sixth, Ninth],
            &[Ninth],
            &[Eleventh],
            &[Seventh],
            &[Seventh, FlatFifth],
            &[Seventh, Ninth],
            &[Seventh, Eleventh],
            &[Seventh, Ninth, Eleventh],
            &[Seventh, Thirteenth],
            &[Seventh, Ninth, Thirteenth],
            &[MajorSeventh],
            &[MajorSeventh, Ninth],
        ],
    ),
    (Augmented, &[&[]]),
    (Diminished, &[&[], &[Seventh]]),
    (
        Sus4,
        &[
            &[],
            &[Seventh],
            &[Seventh, Ninth],
            &[Seventh, Thirteenth],
            &[Seventh, Ninth, Thirteenth],
        ],
    ),
    (Sus2, &[&[], &[Seventh], &[MajorSeventh]]),
    (Power, &[&[]]),
];

/// As the menus of Moss write a tone that belongs to no key.
fn spelled(pitch_class: u8) -> NoteName {
    let is_flat = matches!(pitch_class, 3 | 8 | 10);
    let key = KeySignature::new(if is_flat { -3 } else { 0 }, false);
    key.unwrap_or_default().spell(pitch_class)
}

impl Chord {
    pub(crate) fn with_unknown_bits_from(mut self, other: Self) -> Self {
        let known = (1 << Extension::ALL.len()) - 1;
        self.extensions.0 = (self.extensions.0 & known) | (other.extensions.0 & !known);
        self
    }

    pub(crate) fn repaired(self) -> Self {
        let mut extensions = self.extensions;
        for e in [Seventh, FlatFifth] {
            if extensions.has(e) {
                extensions = extensions.with(e);
            }
        }
        Self {
            root: self.root.repaired(),
            kind: self.kind,
            extensions,
            bass: self.bass.map(NoteName::repaired),
        }
    }

    pub fn of_key(key: KeySignature) -> Self {
        Self {
            root: key.tonic(),
            kind: if key.is_minor() { Minor } else { Major },
            extensions: Extensions::default(),
            bass: None,
        }
    }

    pub fn transposed(self, semitones: i32, key: KeySignature) -> Self {
        let shift = |note: NoteName| key.spell(note.pitch_class() + semitones.rem_euclid(12) as u8);
        Self {
            root: shift(self.root),
            bass: self.bass.map(shift),
            ..self
        }
    }

    /// The bass first, then the tones of the chord from its root.
    pub fn pitch_classes(self) -> Vec<u8> {
        let mut pitches = Vec::new();
        if let Some(bass) = self.bass {
            pitches.push(bass.pitch_class());
        }
        let mut add = |interval| {
            let pitch = (self.root.pitch_class() + interval) % 12;
            if !pitches.contains(&pitch) {
                pitches.push(pitch);
            }
        };
        add(0);
        match self.kind {
            Major | Augmented => add(4),
            Minor | Diminished => add(3),
            Sus4 => add(5),
            Sus2 => add(2),
            Power => {}
        }
        let ex = self.extensions;
        add(if ex.has(FlatFifth) {
            6
        } else if ex.has(SharpFifth) {
            8
        } else {
            match self.kind {
                Diminished => 6,
                Augmented => 8,
                _ => 7,
            }
        });
        for extension in Extension::ALL {
            if ex.has(extension) {
                match extension {
                    FlatFifth | SharpFifth => {}
                    Sixth | Thirteenth => add(9),
                    Seventh if self.kind == Diminished => add(9),
                    Seventh => add(10),
                    MajorSeventh => add(11),
                    FlatNinth => add(1),
                    Ninth => add(2),
                    SharpNinth => add(3),
                    Eleventh => add(5),
                    SharpEleventh => add(6),
                    FlatThirteenth => add(8),
                }
            }
        }
        pitches
    }

    /// The name of these pitches, in any order and any octave. `None` if no usual chord has
    /// exactly these tones; its fifth has to be there, too. The lowest pitch is the root if it can
    /// be, or else the bass. For the names in a key see [`Self::transposed`].
    pub fn of_pitches(pitches: &[u8]) -> Option<Self> {
        let mut pitches = pitches.to_vec();
        pitches.sort_unstable();
        let set = |classes: &[u8]| {
            classes
                .iter()
                .fold(0u16, |set, class| set | 1 << (class % 12))
        };
        let (lowest, all) = (*pitches.first()? % 12, set(&pitches));
        pitches.iter().find_map(|root| {
            let root = root % 12;
            let bass = (root != lowest).then(|| spelled(lowest));
            let chords = USUAL.iter().flat_map(|(kind, extensions)| {
                extensions.iter().map(|extensions| Self {
                    root: spelled(root),
                    kind: *kind,
                    extensions: { extensions.iter() }
                        .fold(Extensions::default(), |all, extension| all.with(*extension)),
                    bass,
                })
            });
            let fitting = chords.filter(|chord| set(&chord.pitch_classes()) == all);
            fitting.min_by_key(|chord| chord.symbol().chars().count())
        })
    }

    /// Close voicing above a low bass, for preview.
    pub fn notes(self) -> Vec<u8> {
        let mut notes = self.pitch_classes();
        let root = self.root.pitch_class();
        for (i, note) in notes.iter_mut().enumerate() {
            if i == 0 && self.bass.is_some() {
                *note += 36;
            } else {
                *note += if *note < root { 60 } else { 48 };
            }
        }
        notes.sort_unstable();
        notes
    }

    pub fn symbol(self) -> String {
        self.to_string().replace('#', "♯").replace('b', "♭")
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.root)?;
        f.write_str(match self.kind {
            Major | Sus4 | Sus2 => "",
            Minor => "m",
            Augmented => "aug",
            Diminished => "dim",
            Power => "5",
        })?;
        let mut rest = self.extensions;
        let seventh = [Seventh, MajorSeventh].into_iter().find(|&e| rest.has(e));
        let high = [Thirteenth, Eleventh, Ninth]
            .into_iter()
            .find(|&e| rest.has(e));
        if self.kind != Power {
            if let Some(seventh) = seventh {
                rest = rest.without(seventh);
                let number = high.map_or("7", Extension::name);
                match (self.kind, seventh) {
                    (Minor, MajorSeventh) => write!(f, "(maj{number})")?,
                    (_, MajorSeventh) => write!(f, "maj{number}")?,
                    _ => f.write_str(number)?,
                }
                if let Some(high) = high {
                    rest = rest.without(high);
                }
            } else if rest.has(Sixth) {
                f.write_str("6")?;
                rest = rest.without(Sixth);
                if rest.has(Ninth) {
                    f.write_str("/9")?;
                    rest = rest.without(Ninth);
                }
            } else if let Some(high) = high {
                write!(f, "add{}", high.name())?;
                rest = rest.without(high);
            }
        }
        match self.kind {
            Sus4 => f.write_str("sus4")?,
            Sus2 => f.write_str("sus2")?,
            _ => {}
        }
        let mut extra = Extension::ALL
            .into_iter()
            .filter(|&e| rest.has(e))
            .peekable();
        if let Some(first) = extra.next() {
            // Cb5 is a power chord on C flat. C(b5) alters the fifth of C.
            let bare = self.kind == Major && self.extensions == rest;
            let brackets = bare
                || self.kind == Power
                || extra.peek().is_some()
                || matches!(first, Sixth | Ninth | Eleventh | Thirteenth);
            if brackets {
                f.write_str("(")?;
            }
            f.write_str(first.name())?;
            for e in extra {
                write!(f, ",{}", e.name())?;
            }
            if brackets {
                f.write_str(")")?;
            }
        }
        if let Some(bass) = self.bass {
            write!(f, "/{bass}")?;
        }
        Ok(())
    }
}

impl Chord {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().replace('♯', "#").replace('♭', "b");
        let (root, rest) = NoteName::prefix(&text)?;
        let (mut kind, mut extensions, rest) = quality(rest);
        let mut rest = if matches!(kind, Power | Sus2 | Sus4) || extensions.has(Seventh) {
            rest
        } else {
            extensions.degree(rest)?
        };
        if kind == Major
            && let Some(after) = rest.strip_prefix("sus")
        {
            if let Some(after) = after.strip_prefix('2') {
                kind = Sus2;
                rest = after;
            } else {
                kind = Sus4;
                rest = after.strip_prefix('4').unwrap_or(after);
            }
        }
        let rest = extensions.alterations(rest)?;
        let bass = if rest.is_empty() {
            None
        } else {
            Some(NoteName::parse(rest.strip_prefix('/')?)?)
        };
        Some(Self {
            root,
            kind,
            extensions,
            bass,
        })
    }
}

fn quality(text: &str) -> (ChordKind, Extensions, &str) {
    let plain = Extensions::default();
    if let Some(rest) = text.strip_prefix('ø') {
        let half = plain.with(Seventh).with(FlatFifth);
        return (Minor, half, rest.strip_prefix('7').unwrap_or(rest));
    }
    // The m in madd9 belongs to the triad. In maj9 it belongs to the seventh.
    if text.starts_with("ma") && !text.starts_with("madd") {
        return (Major, plain, text);
    }
    for (prefix, kind) in [
        ("min", Minor),
        ("mi", Minor),
        ("m", Minor),
        ("-", Minor),
        ("dim", Diminished),
        ("°", Diminished),
        ("o", Diminished),
        ("aug", Augmented),
        ("+", Augmented),
        ("5", Power),
        ("2", Sus2),
        ("4", Sus4),
    ] {
        if let Some(rest) = text.strip_prefix(prefix) {
            return (kind, plain, rest);
        }
    }
    (Major, plain, text)
}

impl Extensions {
    /// The main number implies a seventh, never intermediate ninths or elevenths.
    fn degree<'a>(&mut self, text: &'a str) -> Option<&'a str> {
        if let Some(rest) = text.strip_prefix('6') {
            self.insert(Sixth)?;
            if let Some(rest) = rest.strip_prefix("/9").or(rest.strip_prefix('9')) {
                self.insert(Ninth)?;
                return Some(rest);
            }
            return Some(rest);
        }
        if let Some(rest) = text.strip_prefix("add") {
            for (name, e) in [
                ("2", Ninth),
                ("9", Ninth),
                ("11", Eleventh),
                ("13", Thirteenth),
            ] {
                if let Some(rest) = rest.strip_prefix(name) {
                    self.insert(e)?;
                    return Some(rest);
                }
            }
            return None;
        }
        let major = ["(maj", "maj", "ma", "M", "Δ"]
            .into_iter()
            .find(|p| text.starts_with(p));
        let rest = major.map_or(text, |p| &text[p.len()..]);
        for (name, high) in [
            ("7", None),
            ("9", Some(Ninth)),
            ("11", Some(Eleventh)),
            ("13", Some(Thirteenth)),
        ] {
            if let Some(mut rest) = rest.strip_prefix(name) {
                if major == Some("(maj") {
                    let Some(after) = rest.strip_prefix(')') else {
                        // A list like (maj7,b5) belongs to alterations.
                        return Some(text);
                    };
                    rest = after;
                }
                self.insert(if major.is_some() {
                    MajorSeventh
                } else {
                    Seventh
                })?;
                if let Some(high) = high {
                    self.insert(high)?;
                }
                return Some(rest);
            }
        }
        match major {
            Some("Δ") => self.insert(MajorSeventh)?,
            Some("(maj") => return None,
            _ => {}
        }
        Some(rest)
    }

    fn alterations<'a>(&mut self, mut rest: &'a str) -> Option<&'a str> {
        if let Some(inside) = rest.strip_prefix('(') {
            let (list, after) = inside.split_once(')')?;
            for group in list.split(',') {
                if group.trim().is_empty() {
                    return None;
                }
                for name in group.split_whitespace() {
                    let e = Self::ALL.into_iter().find(|e| e.name() == name)?;
                    self.insert(e)?;
                }
            }
            return Some(after);
        }
        while rest.starts_with(['b', '#']) {
            let e = Self::ALL.into_iter().find(|e| rest.starts_with(e.name()))?;
            self.insert(e)?;
            rest = &rest[e.name().len()..];
        }
        Some(rest)
    }
}
