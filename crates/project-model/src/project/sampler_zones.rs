//! A zone moves as one value so concurrent trims cannot cross its loop boundaries.
//! Its identity and parent survive deletion and undo.
use crate::{
    ChangeKind, Device, EditError, Editor, Field, FileHash, Project, SlotId, Value, ZoneId,
    project::value::Birth,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Zone {
    pub file: FileHash,
    pub root: u8,
    /// Inclusive MIDI ranges.
    pub keys: (u8, u8),
    pub velocities: (u8, u8),
    /// Stereo frames at project rate. End points are exclusive.
    pub start: u64,
    pub end: u64,
    pub sustain: Option<(u64, u64)>,
    pub crossfade: u64,
    pub reverse: bool,
    pub gain_db: f64,
    pub pan: f64,
    pub cents: f64,
    /// Zero means independent.
    pub choke: u8,
}

impl Zone {
    pub fn new(file: FileHash, frames: u64) -> Self {
        Self {
            file,
            root: 60,
            keys: (0, 127),
            velocities: (1, 127),
            start: 0,
            end: frames,
            sustain: None,
            crossfade: 0,
            reverse: false,
            gain_db: 0.,
            pan: 0.,
            cents: 0.,
            choke: 0,
        }
    }
    pub fn valid(&self) -> bool {
        self.root <= 127
            && self.keys.0 <= self.keys.1
            && self.keys.1 <= 127
            && self.velocities.0 > 0
            && self.velocities.0 <= self.velocities.1
            && self.velocities.1 <= 127
            && self.start < self.end
            && self.end <= i64::MAX as u64
            && self.sustain.map_or(self.crossfade == 0, |(a, b)| {
                self.start <= a && a < b && b <= self.end && self.crossfade <= (b - a) / 2
            })
            && (-96.0..=24.).contains(&self.gain_db)
            && (-1.0..=1.).contains(&self.pan)
            && (-1200.0..=1200.).contains(&self.cents)
    }
}

/// A zone with all that a Sampler has to know to play it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sound {
    pub id: ZoneId,
    pub zone: Zone,
    /// Whether its loop runs back and forth.
    pub bounce: bool,
    /// Whether its loop goes on after the key is up. `None` is for a zone that was made with
    /// 0.2.13 or before. It plays to its end then, and its loop is shorter by its fade.
    pub release: Option<bool>,
}

impl Sound {
    pub fn new(id: ZoneId, zone: Zone) -> Self {
        Self {
            id,
            zone,
            bounce: false,
            release: None,
        }
    }
}

impl Project {
    pub fn zones(&self, slot: SlotId) -> impl Iterator<Item = (ZoneId, &Zone)> {
        self.zones.iter().filter_map(move |(&id, (parent, sound))| {
            (*parent == slot && self.slot(slot).is_some()).then_some((id, &sound.zone))
        })
    }
    pub fn zone(&self, id: ZoneId) -> Option<(SlotId, &Zone)> {
        let (slot, sound) = self.zones.get(&id)?;
        self.slot(*slot)?;
        Some((*slot, &sound.zone))
    }
    /// What the Sampler in this slot plays.
    pub fn sounds(&self, slot: SlotId) -> impl Iterator<Item = Sound> {
        let sounds = self
            .zones
            .values()
            .filter(move |(parent, _)| *parent == slot);
        sounds
            .filter(move |_| self.slot(slot).is_some())
            .map(|(_, sound)| *sound)
    }
    /// The same for one zone.
    pub fn sound(&self, id: ZoneId) -> Option<Sound> {
        self.zone(id)?;
        self.zones.get(&id).map(|(_, sound)| *sound)
    }
}

impl Editor {
    pub(crate) fn create_zone(&mut self, slot: SlotId, zone: Zone) -> ZoneId {
        let id = ZoneId(self.new_id());
        self.put(id, Field::BIRTH, Birth::Zone(slot));
        self.put(id, Field::ZONE, Value::Zone(Box::new(zone)));
        id
    }

    pub fn add_zone(&mut self, slot: SlotId, zone: Zone) -> Result<ZoneId, EditError> {
        self.add_named_zone(slot, zone, "")
    }

    /// Remember the imported file even if a region using it is renamed.
    pub fn name_recording_file(&mut self, id: crate::ClipId, name: &str) -> Result<(), EditError> {
        let c = self.project().clip(id).ok_or(EditError::NoSuchClip(id))?;
        let source = c.source;
        if self.project().recording(source).is_none() {
            return Err(EditError::WrongKind("Choose an audio recording."));
        }
        self.edit(ChangeKind::Edit, "Name Recording", |e| {
            e.put(source, Field::NAME, name);
            Ok(())
        })
    }

    pub fn recording_file_name(&self, source: crate::SourceId) -> Option<&str> {
        let name = self.document().record(source.0)?.text(Field::NAME);
        (!name.is_empty()).then_some(name)
    }

    /// A manual drop. Explicit mappings and agent actions use add_named_zone.
    pub fn add_chromatic_zone(
        &mut self,
        slot: SlotId,
        mut zone: Zone,
        name: &str,
    ) -> Result<ZoneId, EditError> {
        self.group("Load Sample", |e| {
            // Usually one. An undo, or two people who each load a first sample,
            // can leave others beside zones that have their own keys.
            // Only where a zone lies counts, not its trim, loop or gain.
            let place = |z: &Zone| (z.root, z.keys, z.velocities);
            let (whole, placed): (Vec<_>, Vec<_>) = (e.project().zones(slot))
                .map(|(id, z)| (id, *z))
                .partition(|(_, z)| place(z) == place(&Zone::new(z.file, z.end)));
            if !(whole.is_empty() && placed.is_empty()) {
                let mut free = (48..=127).filter(|key| {
                    placed
                        .iter()
                        .all(|(_, z)| !(z.keys.0..=z.keys.1).contains(key))
                });
                let mut next = || {
                    free.next().ok_or(EditError::Impossible(
                        "No free key from C2 to G8. Narrow a zone or remove a sample.",
                    ))
                };
                for &(id, old) in &whole {
                    e.change_zone(id, old.keyed(next()?))?;
                }
                zone = zone.keyed(next()?);
            }
            e.add_named_zone(slot, zone, name)
        })
    }

    /// Keep just the file name with the zone, never a local path.
    pub fn add_named_zone(
        &mut self,
        slot: SlotId,
        zone: Zone,
        name: &str,
    ) -> Result<ZoneId, EditError> {
        if !matches!(
            self.project().slot(slot).map(|s| &s.device),
            Some(Device::Instrument { number: 2, .. })
        ) {
            return Err(EditError::WrongKind("choose a Sampler slot first"));
        }
        check(zone)?;
        self.edit(ChangeKind::Edit, "Add Sample", |e| {
            let id = e.create_zone(slot, zone);
            e.put(id, Field::LOOP_RELEASE, true);
            if !name.is_empty() {
                e.put(id, Field::NAME, name);
            }
            Ok(id)
        })
    }
    pub fn zone_name(&self, id: ZoneId) -> Option<&str> {
        self.project().zone(id)?;
        let name = self.document().record(id.0)?.text(Field::NAME);
        (!name.is_empty()).then_some(name)
    }

    pub fn change_zone(&mut self, id: ZoneId, zone: Zone) -> Result<(), EditError> {
        check(zone)?;
        self.write_zone(id, "Edit Sample", Field::ZONE, Value::Zone(Box::new(zone)))
    }
    pub fn set_loop_bounce(&mut self, id: ZoneId, on: bool) -> Result<(), EditError> {
        self.write_zone(id, "Edit Loop", Field::LOOP_BOUNCE, Value::Flag(on))
    }
    pub fn set_loop_release(&mut self, id: ZoneId, on: bool) -> Result<(), EditError> {
        self.write_zone(id, "Edit Loop", Field::LOOP_RELEASE, Value::Flag(on))
    }
    pub fn remove_zone(&mut self, id: ZoneId) -> Result<(), EditError> {
        self.write_zone(id, "Remove Sample", Field::DELETED, Value::Flag(true))
    }
    fn write_zone(
        &mut self,
        id: ZoneId,
        label: &str,
        field: Field,
        value: Value,
    ) -> Result<(), EditError> {
        self.project().zone(id).ok_or(EditError::Impossible(
            "this zone was removed. Select another sample",
        ))?;
        self.edit(ChangeKind::Edit, label, |e| {
            e.put(id, field, value);
            Ok(())
        })
    }
}

fn check(zone: Zone) -> Result<(), EditError> {
    zone.valid().then_some(()).ok_or(EditError::OutOfRange("check the key, velocity and sample ranges. Keep the loop inside the sample and its crossfade within half the loop"))
}

pub const MIN_SLICE: u64 = (crate::SAMPLE_RATE / 1000.) as u64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SliceMapping {
    #[default]
    Chromatic,
    White,
    Black,
}

impl SliceMapping {
    pub fn keys(self, first: u8) -> Vec<u8> {
        (first..=127)
            .filter(|k| {
                let black = matches!(k % 12, 1 | 3 | 6 | 8 | 10);
                match self {
                    Self::Chromatic => true,
                    Self::White => !black,
                    Self::Black => black,
                }
            })
            .collect()
    }
}

type Slice = (ZoneId, Zone);

/// A few slices can fit several mappings, for example E and F. Then `wanted` decides.
pub fn slice_mapping(set: &[Slice], wanted: SliceMapping) -> Option<SliceMapping> {
    let first = set.first()?.1.root;
    [
        wanted,
        SliceMapping::Chromatic,
        SliceMapping::White,
        SliceMapping::Black,
    ]
    .into_iter()
    .find(|m| {
        m.keys(first)
            .into_iter()
            .take(set.len())
            .eq(set.iter().map(|(_, z)| z.root))
            && set.iter().all(|(_, z)| z.keys == (z.root, z.root))
    })
}

/// Follow ranges of one file that touch. A layer over them stays independent.
pub fn slice_set(id: ZoneId, zones: impl Iterator<Item = Slice>) -> Vec<Slice> {
    let mut all: Vec<_> = zones.collect();
    let Some(&chosen) = all.iter().find(|s| s.0 == id) else {
        return vec![];
    };
    all.retain(|s| s.1.file == chosen.1.file);
    all.sort_by_key(|(id, z)| (z.start, z.end, *id));
    // Among several, the one with the same velocities, then the widest.
    let best = |near: &Slice, touches: &dyn Fn(&Zone) -> bool| {
        let found = all.iter().filter(|s| touches(&s.1));
        let other = |z: &Zone| z.velocities != near.1.velocities;
        found
            .min_by_key(|(id, z)| (other(z), std::cmp::Reverse(z.end - z.start), *id))
            .copied()
    };
    let before = |s: &Slice| best(s, &|z| z.end == s.1.start);
    let after = |s: &Slice| best(s, &|z| z.start == s.1.end);
    // Both must mean each other, so that every slice of a set finds the same set.
    let mut set = vec![chosen];
    while let Some(next) = before(&set[0]).filter(|n| after(n).is_some_and(|s| s.0 == set[0].0)) {
        set.insert(0, next);
    }
    let mut last = chosen;
    while let Some(next) = after(&last).filter(|n| before(n).is_some_and(|s| s.0 == last.0)) {
        set.push(next);
        last = next;
    }
    set
}

/// Sort and deduplicate cuts. Return false if any distinct cut was too close to an edge or another cut.
pub fn clean_slice_frames(frames: &mut Vec<u64>, start: u64, end: u64) -> bool {
    frames.sort_unstable();
    frames.dedup();
    let count = frames.len();
    let mut prev = start;
    frames.retain(|&f| {
        if f.saturating_sub(prev) < MIN_SLICE || end.saturating_sub(f) < MIN_SLICE {
            return false;
        }
        prev = f;
        true
    });
    frames.len() == count
}

fn is_free(others: &[Zone], key: u8) -> bool {
    others.iter().all(|z| !(z.keys.0..=z.keys.1).contains(&key))
}

/// Where this many slices share no key with the `others`. `first` if they fit
/// there, else the lowest place from C1.
pub fn free_slice_keys(
    others: &[Zone],
    count: usize,
    first: u8,
    mapping: SliceMapping,
) -> Option<u8> {
    let is_free = |key: &u8| is_free(others, *key);
    std::iter::once(first).chain(36..=127).find(|&first| {
        let keys = mapping.keys(first);
        keys.len() >= count && keys[..count].iter().all(is_free)
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum SliceEdit {
    Cut(Vec<u64>, u8, SliceMapping),
    /// The mapping decides only if the slices fit several.
    Insert(u64, SliceMapping),
    /// The zone on the right identifies the border.
    Move(u64),
    Join,
    Key(u8),
    Shift(i64),
}

impl Zone {
    fn keyed(mut self, key: u8) -> Self {
        self.root = key;
        self.keys = (key, key);
        self
    }
    fn piece(mut self, start: u64, end: u64) -> Self {
        self.start = start;
        self.end = end;
        self.sustain = None;
        self.crossfade = 0;
        self
    }
}

impl Editor {
    pub fn slice_set(&self, id: ZoneId) -> Result<Vec<Slice>, EditError> {
        let (slot, _) = self
            .project()
            .zone(id)
            .ok_or(EditError::Impossible("Select an existing sample first."))?;
        Ok(slice_set(
            id,
            self.project().zones(slot).map(|(id, z)| (id, *z)),
        ))
    }

    pub fn edit_slices(&mut self, id: ZoneId, edit: SliceEdit) -> Result<Vec<Slice>, EditError> {
        use SliceEdit::*;
        let mut set = self.slice_set(id)?;
        let i = set.iter().position(|s| s.0 == id).unwrap();
        let slot = self.project().zone(id).unwrap().0;
        let wanted = match edit {
            Insert(_, wanted) => wanted,
            _ => SliceMapping::default(),
        };
        let mapping = slice_mapping(&set, wanted);
        let first = set[0].1.root;
        let label = match edit {
            Cut(..) | Insert(..) => "Slice Sample",
            Move(_) | Shift(_) => "Move Slice",
            Join => "Join Slices",
            Key(_) => "Assign Slice Key",
        };
        self.group(label, |e| {
            match edit {
                Cut(mut frames, key, map) => {
                    let start = set[0].1.start;
                    let end = set.last().unwrap().1.end;
                    clean_slice_frames(&mut frames, start, end);
                    frames.push(end);
                    let keys = map.keys(key);
                    if frames.len() > keys.len() {
                        return Err(EditError::SliceLimit(keys.len()));
                    }
                    let mut next = Vec::new();
                    let mut a = start;
                    for (b, key) in frames.into_iter().zip(keys) {
                        // File coordinates stay ascending even when each piece plays backwards.
                        let (source, z) = set[set.partition_point(|s| s.1.end <= a)];
                        let (new, zone) = if (a, b) == (z.start, z.end) {
                            (source, z.keyed(key))
                        } else {
                            let piece = z.piece(a, b).keyed(key);
                            let name = e.zone_name(source).unwrap_or_default().to_owned();
                            (e.add_named_zone(slot, piece, &name)?, piece)
                        };
                        next.push((new, zone));
                        a = b;
                    }
                    for (old, _) in set {
                        if !next.iter().any(|s| s.0 == old) {
                            e.remove_zone(old)?
                        }
                    }
                    set = next;
                    e.turn_knobs(slot, &[(2040, Some(2.))])?;
                }
                Insert(at, _) => {
                    let z = set[i].1;
                    if at < z.start + MIN_SLICE || at > z.end.saturating_sub(MIN_SLICE) {
                        return Err(EditError::OutOfRange(
                            "Leave at least 1 ms on each side of the cut.",
                        ));
                    }
                    let others: Vec<_> = (e.project().zones(slot))
                        .filter(|(id, _)| set.iter().all(|s| s.0 != *id))
                        .map(|(_, z)| *z)
                        .collect();
                    let count = set.len() + 1;
                    let free = |key: &u8| is_free(&others, *key);
                    let map = mapping.unwrap_or(wanted);
                    let single_key = set.len() == 1 && mapping.is_some();
                    let key = if set.len() == 1 && mapping.is_none() {
                        free_slice_keys(&others, count, 36, map).unwrap_or(36)
                    } else {
                        first
                    };
                    let run = map.keys(key);
                    if set.len() > 1 && mapping.is_some() && run.len() < count {
                        return Err(EditError::SliceLimit(run.len()));
                    }
                    // Next to another sample the others keep their keys. Who layers
                    // samples on purpose shares keys already.
                    let is_layered = !set.iter().all(|s| free(&s.1.root));
                    let custom = single_key
                        || (set.len() > 1 && mapping.is_none())
                        || (!is_layered && !run.iter().take(count).all(free));
                    let right = if single_key {
                        (first + 1..=127)
                            .chain(0..first)
                            .find(|key| is_layered || free(key))
                            .ok_or(EditError::SliceLimit(1))?
                    } else if custom {
                        let taken = |key: &u8| set.iter().any(|s| s.1.root == *key);
                        let high = set.iter().map(|s| s.1.root).max().unwrap();
                        (high + 1..=127)
                            .chain(36..high)
                            .chain(0..36)
                            .find(|key| free(key) && !taken(key))
                            .ok_or(EditError::SliceLimit(set.len()))?
                    } else {
                        key
                    };
                    let piece = z.piece(at, z.end).keyed(right);
                    let name = e.zone_name(id).unwrap_or_default().to_owned();
                    let new = e.add_named_zone(slot, piece, &name)?;
                    set[i].1 = z.piece(z.start, at);
                    if custom && set.len() == 1 {
                        set[i].1 = set[i].1.keyed(z.root);
                    }
                    set.insert(i + 1, (new, piece));
                    if !custom {
                        remap(&mut set, key, map)?
                    }
                    e.turn_knobs(slot, &[(2040, Some(2.))])?;
                }
                Move(_) | Join if i == 0 => {
                    return Err(EditError::Impossible(
                        "Choose the slice to the right of an internal border.",
                    ));
                }
                Move(at) => {
                    let left = set[i - 1].1;
                    let right = set[i].1;
                    let low = left.start + MIN_SLICE;
                    let high = right.end.saturating_sub(MIN_SLICE);
                    if low > high {
                        return Err(EditError::Impossible(
                            "Extend these slices to at least 1 ms each.",
                        ));
                    }
                    let at = at.clamp(low, high);
                    set[i - 1].1 = left.piece(left.start, at);
                    set[i].1 = right.piece(at, right.end);
                }
                Join => {
                    let left = set[i - 1].1;
                    set[i - 1].1 = left.piece(left.start, set[i].1.end);
                    set.remove(i);
                    e.remove_zone(id)?;
                    if let Some(map) = mapping {
                        remap(&mut set, first, map)?
                    }
                }
                Key(key) => {
                    let old = set[i].1.root;
                    if let Some(other) = set.iter_mut().find(|s| s.1.root == key) {
                        other.1 = other.1.keyed(old);
                    }
                    set[i].1 = set[i].1.keyed(key);
                }
                Shift(delta) => {
                    if set[0].1.start.checked_add_signed(delta).is_none() {
                        return Err(EditError::OutOfRange("Keep the slices inside the file."));
                    }
                    for (_, z) in &mut set {
                        z.start = z.start.saturating_add_signed(delta);
                        z.end = z.end.saturating_add_signed(delta);
                        z.sustain = z.sustain.map(|(a, b)| {
                            (
                                a.saturating_add_signed(delta),
                                b.saturating_add_signed(delta),
                            )
                        });
                    }
                }
            }
            for &(zone, z) in &set {
                if e.project().zone(zone).is_none_or(|(_, old)| *old != z) {
                    e.change_zone(zone, z)?
                }
            }
            Ok(set)
        })
    }
}

fn remap(set: &mut [Slice], first: u8, map: SliceMapping) -> Result<(), EditError> {
    let keys = map.keys(first);
    if keys.len() < set.len() {
        return Err(EditError::SliceLimit(keys.len()));
    }
    for ((_, z), key) in set.iter_mut().zip(keys) {
        *z = z.keyed(key)
    }
    Ok(())
}
