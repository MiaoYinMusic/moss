//! Short names for what is in a project, such as `t3` and `r12`. Their ids have 26
//! letters, which agents mistype and pay for.

use std::collections::BTreeMap;

use moss_model::{ChordId, ClipId, MarkerId, SendId, SlotId, SongSectionId, TrackId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Thing {
    Group(moss_model::ObjectId),
    Zone(moss_model::ZoneId),
    Track(TrackId),
    Region(ClipId),
    Slot(SlotId),
    Send(SendId),
    Marker(MarkerId),
    Section(SongSectionId),
    Chord(ChordId),
}

/// They are given out when something is first mentioned, and stay as long as the
/// project is open.
#[derive(Clone, Debug, Default)]
pub(crate) struct Names {
    counts: BTreeMap<char, usize>,
    by_thing: BTreeMap<Thing, String>,
    by_name: BTreeMap<String, Thing>,
}

impl Names {
    pub fn of(&mut self, thing: Thing) -> String {
        if let Some(name) = self.by_thing.get(&thing) {
            return name.clone();
        }
        let letter = match thing {
            Thing::Group(_) => 'g',
            Thing::Zone(_) => 'z',
            Thing::Track(_) => 't',
            Thing::Region(_) => 'r',
            Thing::Slot(_) => 's',
            Thing::Send(_) => 'b',
            Thing::Marker(_) => 'm',
            Thing::Section(_) => 'a',
            Thing::Chord(_) => 'h',
        };
        let count = self.counts.entry(letter).or_default();
        *count += 1;
        let name = format!("{letter}{count}");
        self.by_thing.insert(thing, name.clone());
        self.by_name.insert(name.clone(), thing);
        name
    }

    /// Keep IDs quoted in an error, even if the failed request also assigned
    /// temporary IDs to objects that have since been rolled back.
    pub fn keep_existing(&mut self, attempted: Self, project: &moss_model::Project) {
        for (thing, name) in attempted.by_thing {
            if self.by_thing.contains_key(&thing) {
                continue;
            }
            let letter = match thing {
                Thing::Track(id) if project.track(id).is_some() => 't',
                Thing::Region(id) if project.clip(id).is_some() => 'r',
                _ => continue,
            };
            self.counts.insert(letter, attempted.counts[&letter]);
            self.by_thing.insert(thing, name.clone());
            self.by_name.insert(name, thing);
        }
    }

    pub fn find(&self, name: &str) -> Option<Thing> {
        self.by_name.get(name.trim()).copied()
    }
}
