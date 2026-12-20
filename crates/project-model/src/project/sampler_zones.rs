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

impl Project {
    pub fn zones(&self, slot: SlotId) -> impl Iterator<Item = (ZoneId, &Zone)> {
        self.zones.iter().filter_map(move |(&id, (parent, z))| {
            (*parent == slot && self.slot(slot).is_some()).then_some((id, z))
        })
    }
    pub fn zone(&self, id: ZoneId) -> Option<(SlotId, &Zone)> {
        let (slot, z) = self.zones.get(&id)?;
        self.slot(*slot)?;
        Some((*slot, z))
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
            let (first, only) = {
                let mut zones = e.project().zones(slot);
                (zones.next().map(|(id, z)| (id, *z)), zones.next().is_none())
            };
            if let Some((id, mut old)) = first {
                let origin = |field| e.document().entry(id.0, field).map(|entry| entry.origin);
                if only
                    && old == Zone::new(old.file, old.end)
                    && origin(Field::BIRTH) == origin(Field::ZONE)
                {
                    old.root = 48;
                    old.keys = (48, 48);
                    e.change_zone(id, old)?;
                }
                let key = (48..=127)
                    .find(|key| {
                        e.project()
                            .zones(slot)
                            .all(|(_, z)| !(z.keys.0..=z.keys.1).contains(key))
                    })
                    .ok_or(EditError::Impossible(
                        "No free key from C2 to G8. Narrow a zone or remove a sample.",
                    ))?;
                zone.root = key;
                zone.keys = (key, key);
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
