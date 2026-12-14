//! Short names for what is in a project, such as `t3` and `r12`. Their ids have 26
//! letters, which agents mistype and pay for.

use std::collections::BTreeMap;

use moss_model::{ClipId, MarkerId, SendId, SlotId, SongSectionId, TrackId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Thing {
    Track(TrackId),
    Region(ClipId),
    Slot(SlotId),
    Send(SendId),
    Marker(MarkerId),
    Section(SongSectionId),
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
            Thing::Track(_) => 't',
            Thing::Region(_) => 'r',
            Thing::Slot(_) => 's',
            Thing::Send(_) => 'b',
            Thing::Marker(_) => 'm',
            Thing::Section(_) => 'a',
        };
        let count = self.counts.entry(letter).or_default();
        *count += 1;
        let name = format!("{letter}{count}");
        self.by_thing.insert(thing, name.clone());
        self.by_name.insert(name.clone(), thing);
        name
    }

    pub fn find(&self, name: &str) -> Option<Thing> {
        self.by_name.get(name.trim()).copied()
    }
}
