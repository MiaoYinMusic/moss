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
    connection: u64,
    lists: BTreeMap<u64, Rc<Lists>>,
    initial: Rc<BTreeMap<Key, Rows>>,
    draft: DraftRows,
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
    /// The list in a history answer, and the id. Curves, tempo and signatures have none,
    /// because requests name them by their target and position.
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
            H::Curve(_) | H::Controller(..) => ("curves", None),
            H::Tempo(_) => ("tempo", None),
            H::Signature(_) => ("signatures", None),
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
        };
        present.then_some(self).ok_or_else(|| {
            Problem::new(format!(
                "{name} was deleted or undone. Look again and choose a current id."
            ))
        })
    }
}

use moss_model::{Clip, Editor, ObjectId, SourceId};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum List {
    Note,
    Take,
    Comp,
    Hit,
    Pitch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Row {
    Id(ObjectId),
    Frame(SourceId, u64),
}

type Key = (ClipId, List);
type Rows = BTreeMap<usize, Row>;

const LISTS: usize = 128;
const NUMBERS: usize = 16384;

#[derive(Clone, Debug)]
struct Page {
    key: Key,
    revision: usize,
    rows: Rows,
}

#[derive(Clone, Debug, Default)]
struct Lists {
    pages: VecDeque<Page>,
    size: usize,
    // Keep the earliest revision in each bucket. A collision can only cause
    // an extra read, never permission to reuse a stale position.
    dropped: BTreeMap<usize, usize>,
}

fn bucket((id, kind): Key) -> usize {
    let raw = id.raw();
    ((raw ^ (raw >> 64)) as usize % 1024) * 5 + kind as usize
}

impl Lists {
    fn show(
        &mut self,
        key: Key,
        revision: usize,
        reset: bool,
        rows: impl Iterator<Item = (usize, Row)>,
    ) {
        let old = self
            .pages
            .iter()
            .position(|p| p.key == key)
            .and_then(|i| self.pages.remove(i));
        let mut page = Page {
            key,
            revision,
            rows: Rows::new(),
        };
        if let Some(old) = old {
            self.size -= old.rows.len();
            if !reset {
                page = old;
                page.revision = page.revision.min(revision);
            }
        }
        for (n, row) in rows {
            page.rows.insert(n, row);
            if page.rows.len() > NUMBERS {
                break;
            }
        }
        self.size += page.rows.len();
        self.pages.push_back(page);
        while self.size > NUMBERS || self.pages.len() > LISTS {
            let Some(page) = self.pages.pop_front() else {
                break;
            };
            self.size -= page.rows.len();
            let stamp = self
                .dropped
                .entry(bucket(page.key))
                .or_insert(page.revision);
            *stamp = (*stamp).min(page.revision);
        }
    }
}

// Names are cloned for a transaction. A number returned by one action belongs
// to the next answer and cannot change what a later action in this draft means.
#[derive(Debug, Default)]
struct DraftRows(RefCell<BTreeMap<Key, Rows>>);
impl Clone for DraftRows {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl Names {
    pub fn show(
        &mut self,
        e: &Editor,
        c: &Clip,
        kind: List,
        reset: bool,
        rows: impl Iterator<Item = (usize, Row)>,
    ) {
        Rc::make_mut(self.lists.entry(self.connection).or_default()).show(
            (c.id, kind),
            e.history_len(),
            reset,
            rows,
        );
    }

    fn start_rows(&self, e: &Editor, key: Key, unread: impl FnOnce() -> Vec<Row>) -> Rows {
        if let Some(lists) = self.lists.get(&self.connection) {
            if let Some(page) = lists.pages.iter().find(|v| v.key == key) {
                return page.rows.clone();
            }
            if lists
                .dropped
                .get(&bucket(key))
                .is_some_and(|&v| v != e.history_len())
            {
                return Rows::new();
            }
        }
        (1..).zip(unread()).collect()
    }

    /// An echoed choice uses the numbering of the original list, even when
    /// another writer has moved it. Preserve that list for subsequent choices.
    pub fn show_choice(&mut self, e: &Editor, c: &Clip, kind: List) {
        let key = (c.id, kind);
        let draft = self.draft.0.borrow().get(&key).cloned();
        if let Some(rows) = draft {
            self.show(e, c, kind, false, rows.into_iter());
        }
    }

    pub fn resolve_numbers(
        &self,
        e: &Editor,
        c: &Clip,
        kind: List,
        wanted: impl IntoIterator<Item = usize>,
        current: &[Row],
    ) -> Result<Vec<usize>, Problem> {
        let key = (c.id, kind);
        let id = self
            .by_thing
            .get(&Thing::Region(c.id))
            .map_or("this region", String::as_str);
        let read = |n| {
            Problem::new(format!(
                "{kind:?} {n} of {id} is not in the last list. Read {id} again and choose a number from 1."
            ))
        };
        let mut draft = self.draft.0.borrow_mut();
        let rows = draft.entry(key).or_insert_with(|| {
            self.initial
                .get(&key)
                .cloned()
                .unwrap_or_else(|| self.start_rows(e, key, || current.to_vec()))
        });
        let positions: BTreeMap<_, _> = current.iter().enumerate().map(|(i, &v)| (v, i)).collect();
        wanted
            .into_iter()
            .map(|n| {
                let row = rows.get(&n).ok_or_else(|| read(n))?;
                positions.get(row).copied().ok_or_else(|| {
                    let by = match row {
                        Row::Id(id) => e
                            .deleted_by(*id)
                            .map(|a| format!(" by {}", e.name_of(a.person))),
                        _ => None,
                    };
                    let why = by.unwrap_or_else(|| " or is no longer visible".into());
                    Problem::new(format!(
                        "{kind:?} {n} of {id} was deleted{why}. Read {id} again."
                    ))
                })
            })
            .collect()
    }
}

pub(crate) fn notes(p: &Project, c: &Clip) -> Vec<Row> {
    p.notes(c.source)
        .iter()
        .filter(|n| (c.source_start..c.source_end).contains(&n.start))
        .map(|n| Row::Id(n.id.into()))
        .collect()
}

impl crate::Desk {
    /// Select the private numbering of a client sharing this project's short ids.
    pub fn use_connection(&mut self, id: u64) {
        self.names().connection = id;
    }
    pub fn forget_connection(&mut self, id: u64) {
        self.names().lists.remove(&id);
    }

    /// Freeze only the lists addressed by this request, before even an indirect
    /// change (for example a marker written on a second microphone) can move them.
    pub fn perform_numbered(
        &mut self,
        s: &mut moss_session::Session,
        p: &crate::Pointing,
        r: &crate::Request,
    ) -> Result<crate::Outcome, Problem> {
        let mut initial = BTreeMap::new();
        if r.actions.len() > 1 {
            let names = self.names();
            let project = s.project();
            for a in &r.actions {
                let kind = if a["choose"]["numbers"].is_array() {
                    List::Note
                } else if a["hit"].is_number() {
                    List::Hit
                } else if a["number"].is_number() || a["numbers"].is_array() {
                    List::Pitch
                } else if a["take"].is_number() || a["parts"].is_array() {
                    List::Take
                } else if a["comp"].is_number() {
                    List::Comp
                } else {
                    continue;
                };
                let region = &a["regions"];
                let name = a["region"]
                    .as_str()
                    .or(region.as_str())
                    .or(region[0].as_str());
                let id = match name {
                    Some("selected") if p.regions.len() == 1 => Some(p.regions[0]),
                    Some(name) => match names.find(name) {
                        Some(Thing::Region(id)) => Some(id),
                        _ => None,
                    },
                    _ => None,
                };
                let Some(c) = id.and_then(|id| project.clip(id)) else {
                    if kind == List::Note
                        && (region.is_object() || matches!(name, Some("all" | "selected")))
                    {
                        for c in project
                            .clips()
                            .filter(|c| c.kind == moss_model::TrackKind::Instrument)
                        {
                            let key = (c.id, kind);
                            initial.entry(key).or_insert_with(|| {
                                names.start_rows(s.editor(), key, || notes(project, c))
                            });
                        }
                    }
                    continue;
                };
                let key = (c.id, kind);
                if initial.contains_key(&key) {
                    continue;
                }
                let rows: Vec<_> = match kind {
                    List::Note => notes(project, c),
                    List::Hit => {
                        let Some(found) = project
                            .recording(c.source)
                            .and_then(|rec| s.analysis(rec.file))
                        else {
                            continue;
                        };
                        crate::actions::markers::hits(
                            project,
                            c,
                            found.transients.iter().map(|h| h.frame as i64),
                        )
                        .into_iter()
                        .map(|f| Row::Frame(c.source, f as u64))
                        .collect()
                    }
                    List::Pitch => {
                        let Some(pitches) = s.pitches_for(c.source) else {
                            continue;
                        };
                        crate::actions::pitch::visible(project, c, pitches)?
                            .iter()
                            .map(|n| Row::Frame(c.source, n.from))
                            .collect()
                    }
                    List::Take | List::Comp => {
                        let Some(f) = project.takes_of(c) else {
                            continue;
                        };
                        if kind == List::Take {
                            f.takes.iter().map(|t| Row::Id(t.id.into())).collect()
                        } else {
                            f.comps.iter().map(|t| Row::Id(t.id.into())).collect()
                        }
                    }
                };
                initial.insert(key, names.start_rows(s.editor(), key, || rows));
            }
        }
        self.names().initial = Rc::new(initial);
        let result = self.perform(s, p, r);
        let mut names = self.names();
        names.initial = Rc::default();
        names.draft = DraftRows::default();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_merge_and_an_eviction_never_retargets_a_number() {
        let person = moss_model::Person {
            id: moss_model::PersonId::from_raw(1),
            name: "Anna".into(),
            colour: None,
        };
        let mut editor = Editor::with_session(person, 1, moss_model::Clock::fixed(1000));
        let t = editor
            .add_track(moss_model::TrackKind::Instrument, "Bass", None)
            .unwrap();
        let clip = editor
            .add_midi_clip(t, 0, moss_model::TICKS_PER_WHOLE, "Bass")
            .unwrap();
        let mut c = editor.project().clip(clip).unwrap().clone();
        let mut names = Names::default();
        let [a, b] = [1, 2].map(|i| Row::Id(ObjectId::from_raw(i)));
        names.show(&editor, &c, List::Note, true, [(1, a)].into_iter());
        names.show(&editor, &c, List::Note, false, [(2, b)].into_iter());
        assert_eq!(
            names
                .resolve_numbers(&editor, &c, List::Note, [1, 2], &[b, a])
                .unwrap(),
            [1, 0]
        );
        for i in 0..LISTS {
            c.id = ClipId::from_raw(i as u128 + 100);
            names.show(&editor, &c, List::Note, true, [(1, a)].into_iter());
        }
        c.id = clip;
        let unchanged = names.clone();
        assert_eq!(
            unchanged
                .resolve_numbers(&editor, &c, List::Note, [1], &[a, b])
                .unwrap(),
            [0]
        );
        editor.rename_track(t, "Keys").unwrap();
        let changed = names.clone();
        assert!(
            changed
                .resolve_numbers(&editor, &c, List::Note, [1], &[b, a])
                .unwrap_err()
                .text
                .contains("again")
        );
        names.show(&editor, &c, List::Note, true, [(1, b)].into_iter());
        assert_eq!(
            names
                .clone()
                .resolve_numbers(&editor, &c, List::Note, [1], &[b, a])
                .unwrap(),
            [0]
        );
    }
}
