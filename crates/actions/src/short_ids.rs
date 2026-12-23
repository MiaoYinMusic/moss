//! Short names for what is in a project, such as `t3` and `r12`. Their ids have 26
//! letters, which agents mistype and pay for.

use std::collections::{BTreeMap, BTreeSet};

use crate::Problem;
use moss_project_model::{
    ChordId, ClipId, HistoryObject, MarkerId, Project, SendId, SlotId, SongSectionId, TrackId,
};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Thing {
    Group(moss_project_model::ObjectId),
    Zone(moss_project_model::ZoneId),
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
pub(crate) struct ShortIds {
    counts: BTreeMap<char, usize>,
    by_thing: BTreeMap<Thing, String>,
    by_name: BTreeMap<String, Thing>,
    conflicts: BTreeMap<Thing, Thing>,
}

impl ShortIds {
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

    /// A row with the ids of what a step wrote to. If nothing of it has one, "what" says
    /// what it is.
    pub fn row_of(&mut self, objects: &BTreeSet<HistoryObject>) -> Value {
        let mut kinds = BTreeSet::new();
        let mut ids = Vec::new();
        for &object in objects {
            match Thing::history_object(object) {
                (_, Some(thing)) => ids.push(self.of(thing)),
                (kind, None) => drop(kinds.insert(kind)),
            }
        }
        let mut row = json!({"ids":ids});
        if ids.is_empty() && !kinds.is_empty() {
            row["what"] = json!(kinds);
        }
        row
    }

    pub fn find(&self, name: &str) -> Option<Thing> {
        self.by_name.get(name.trim()).copied()
    }

    // A person can add a namesake between calls. Issue its id before a
    // request starts, so a refusal can name both even after rollback.
    pub fn name_conflicts(&mut self, p: &Project) {
        self.conflicts.clear();
        let mut register = |thing: Thing, name: &str| {
            if let Some(&id) = self.by_name.get(name)
                && id != thing
                && std::mem::discriminant(&id) == std::mem::discriminant(&thing)
            {
                self.of(thing);
                self.conflicts.insert(id, thing);
            }
        };
        for t in p.strips_in_order() {
            register(Thing::Track(t.id), &t.name);
        }
        for c in p.clips() {
            register(Thing::Region(c.id), &c.name);
        }
        for m in p.markers() {
            register(Thing::Marker(m.id), &m.name);
        }
        for s in p.song_sections() {
            register(Thing::Section(s.id), &s.name);
        }
        for g in p.groups() {
            register(Thing::Group(g.id), &g.name);
        }
    }

    pub fn resolve(&self, project: &Project, name: &str) -> Result<Option<Thing>, Problem> {
        if let Some(prefix) = name.trim().strip_suffix('…')
            && prefix.chars().count() == 199
            && names_in(project)
                .chain(project.clips().map(|c| c.name.as_str()))
                .any(|full| full.starts_with(prefix) && full.chars().nth(200).is_some())
        {
            return Err(Problem::new(
                "This name was shortened. Use its short id from look or read.",
            ));
        }
        let name = name.trim();
        let Some(id) = self.find(name) else {
            return Ok(None);
        };
        id.current(project, name)?;
        if let Some(other) = self.conflicts.get(&id) {
            let other = &self.by_thing[other];
            return Err(Problem::new(format!(
                "“{name}” is both an id and the name of {other}. Rename {other} before using {name}."
            )));
        }
        Ok(Some(id))
    }
}

/// What things are called that can be given by their name.
pub(crate) fn names_in(project: &Project) -> impl Iterator<Item = &str> {
    let tracks = project.strips_in_order().into_iter();
    (tracks.map(|t| t.name.as_str()))
        .chain(project.markers().iter().map(|m| m.name.as_str()))
        .chain(project.song_sections().iter().map(|s| s.name.as_str()))
        .chain(project.groups().map(|g| g.name.as_str()))
}

impl Thing {
    /// The list in a history answer, and the id. Curves, tempo, signatures and keys have none,
    /// because requests name them by their target and position.
    pub(crate) fn history_object(object: HistoryObject) -> (&'static str, Option<Self>) {
        use HistoryObject as H;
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
            H::Curve(_) | H::Controller(..) => ("curves", None),
            H::Tempo(_) => ("tempo", None),
            H::Signature(_) => ("signatures", None),
            H::Key(_) => ("keys", None),
            H::Chord(id) => ("chords", Some(Thing::Chord(id))),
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
            Self::Chord(id) => project.chords().iter().any(|c| c.id == id),
        };
        present.then_some(self).ok_or_else(|| {
            Problem::new(format!(
                "{name} was deleted or undone. Look again and choose a current id."
            ))
        })
    }
}
