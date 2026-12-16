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
    Curve(moss_model::Automated),
    Controller(ClipId, moss_model::ControlKind),
    Tempo(Option<moss_model::PointId>),
    Signature(moss_model::Ticks),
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
            Thing::Curve(_) | Thing::Controller(..) => 'c',
            Thing::Tempo(_) => 'p',
            Thing::Signature(_) => 'i',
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
        if let Some(prefix) = name.trim().strip_suffix('…')
            && prefix.chars().count() == 199
            && project
                .strips_in_order()
                .into_iter()
                .map(|t| &t.name)
                .chain(project.markers().iter().map(|m| &m.name))
                .chain(project.song_sections().iter().map(|s| &s.name))
                .chain(project.clips().map(|c| &c.name))
                .any(|full| full.starts_with(prefix) && full.chars().nth(200).is_some())
        {
            return Err(Problem::new(
                "This name was shortened. Use its short id from look or read.",
            ));
        }
        self.find(name)
            .map(|thing| thing.current(project, name))
            .transpose()
    }
}

impl Thing {
    pub(crate) fn history_object(
        object: moss_model::HistoryObject,
    ) -> (&'static str, Option<Self>) {
        use moss_model::HistoryObject as H;
        match object {
            H::Project => ("project", None),
            H::Track(id) => ("tracks", Some(Thing::Track(id))),
            H::Region(id) => ("regions", Some(Thing::Region(id))),
            H::Slot(id) => ("effects", Some(Thing::Slot(id))),
            H::Send(id) => ("sends", Some(Thing::Send(id))),
            H::Marker(id) => ("markers", Some(Thing::Marker(id))),
            H::Section(id) => ("sections", Some(Thing::Section(id))),
            H::Zone(id) => ("zones", Some(Thing::Zone(id))),
            H::Group(id) => ("groups", Some(Thing::Group(id))),
            H::Curve(of) => ("curves", Some(Thing::Curve(of))),
            H::Controller(id, k) => ("curves", Some(Thing::Controller(id, k))),
            H::Tempo(id) => ("tempo", Some(Thing::Tempo(id))),
            H::Signature(t) => ("signatures", Some(Thing::Signature(t))),
        }
    }

    pub fn current(self, project: &Project, name: &str) -> Result<Self, Problem> {
        let live_slot = |id| {
            project
                .slot(id)
                .is_some_and(|s| project.track(s.track).is_some())
        };
        let present = match self {
            Self::Group(id) => project.group(id).is_some(),
            Self::Zone(id) => project.zone(id).is_some_and(|(slot, _)| live_slot(slot)),
            Self::Track(id) => project.track(id).is_some(),
            Self::Region(id) => project.clip(id).is_some(),
            Self::Slot(id) => live_slot(id),
            Self::Marker(id) => project.markers().iter().any(|m| m.id == id),
            Self::Section(id) => project.song_sections().iter().any(|s| s.id == id),
            Self::Send(id) => project.send(id).is_some(),
            Self::Curve(of) => project.curve(of).is_some(),
            Self::Controller(id, kind) => project
                .clip(id)
                .is_some_and(|c| project.controls(c.source).iter().any(|v| v.kind == kind)),
            Self::Tempo(id) => project.tempo_point(id).is_some(),
            Self::Signature(at) => project.bars().signature_at(at).is_some(),
        };
        present.then_some(self).ok_or_else(|| {
            Problem::new(format!(
                "{name} was deleted or undone. Look again and choose a current id."
            ))
        })
    }
}
