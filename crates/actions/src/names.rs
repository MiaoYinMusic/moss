//! Short names for what is in a project, such as `t3` and `r12`. Their ids have 26
//! letters, which agents mistype and pay for.

use std::collections::BTreeMap;

use crate::Problem;
use moss_model::{ClipId, MarkerId, Project, SendId, SlotId, SongSectionId, TrackId};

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
        };
        let count = self.counts.entry(letter).or_default();
        *count += 1;
        let name = format!("{letter}{count}");
        self.by_thing.insert(thing, name.clone());
        self.by_name.insert(name.clone(), thing);
        name
    }

    pub fn find(&self, name: &str) -> Option<Thing> {
        self.by_name.get(&name.trim().to_ascii_lowercase()).copied()
    }

    pub fn resolve(&self, project: &Project, name: &str) -> Result<Option<Thing>, Problem> {
        self.find(name)
            .map(|thing| thing.current(project, name))
            .transpose()
    }
}

impl Thing {
    pub fn current(self, project: &Project, name: &str) -> Result<Self, Problem> {
        let present = match self {
            Self::Group(id) => project.group(id).is_some(),
            Self::Zone(id) => project.zone(id).is_some(),
            Self::Track(id) => project.track(id).is_some(),
            Self::Region(id) => project.clip(id).is_some(),
            Self::Slot(id) => project.slot(id).is_some(),
            Self::Marker(id) => project.markers().iter().any(|m| m.id == id),
            Self::Section(id) => project.song_sections().iter().any(|s| s.id == id),
            Self::Send(id) => project.send(id).is_some(),
        };
        present.then_some(self).ok_or_else(|| {
            Problem::new(format!(
                "{name} was deleted or undone. Look again and choose a current id."
            ))
        })
    }
}
