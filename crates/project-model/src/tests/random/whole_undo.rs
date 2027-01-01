//! Undo all that one person has done, and look after each step what has become of the work of
//! the others.

use super::*;
use crate::change_table::Entry;
use crate::project::value::Birth;
use crate::{Document, Field, ObjectId, Placement, SongSection, SongSectionId, Value};

/// A section and the distance from its start, or from the end of the last one.
type Home = (Option<SongSectionId>, Ticks);

fn end(sections: &[SongSection]) -> Ticks {
    sections.last().map_or(0, |s| s.start + s.length)
}

fn home_of(tick: Ticks, sections: &[SongSection]) -> Home {
    let home = sections.iter().rfind(|s| s.start <= tick);
    match home.filter(|_| tick < end(sections)) {
        Some(section) => (Some(section.id), tick - section.start),
        None => (None, tick - end(sections)),
    }
}

fn tick_of((home, distance): Home, sections: &[SongSection]) -> Option<Ticks> {
    let start = match home {
        Some(home) => sections.iter().find(|s| s.id == home)?.start,
        None => end(sections),
    };
    Some(start + distance)
}

/// Where the sections have taken what was at `ticks` when step `away` took it out of the song, or
/// where step `put` has put it since without knowing that. “Undo and history” in
/// docs/en/development/project-model.md promises it. Only the sections of each song come from
/// the code that is tested, not how something goes along with them.
///
/// Three answers pass for each: with the steps that were undone right away, without them, and by
/// its first section alone. They differ where somebody has dragged a border or added a section
/// in between, and the documents do not say which is right. None if somebody went back in
/// between, because then all sections can be others. In these songs that is so for most.
fn places_by_hand(e: &Editor, away: usize, put: usize, ticks: &[Ticks]) -> Option<Vec<[Ticks; 3]>> {
    let steps = &e.history.steps;
    let edits = |change: &Change| match &change.kind {
        ChangeKind::Undo(ids) => ids.clone(),
        ChangeKind::Redo(undo) => e.history.undone_by(*undo).to_vec(),
        _ => Vec::new(),
    };
    let gone = steps[away].change.id;
    let by = &steps[put].change;
    let is_known = |place: usize| {
        let step = &steps[place];
        let is_own = step.change.author.person == by.author.person && step.change.id <= by.id;
        match put > away {
            true => is_own || step.number.is_some_and(|number| number <= by.seen),
            false => place <= away,
        }
    };
    let has_sections = |c: &Change| c.writes.iter().any(|w| e.is_section(w.object));
    let steps = steps.iter().map(|step| &step.change).enumerate();
    let steps = steps.filter(|(_, c)| has_sections(c));
    let steps = steps.filter(|(_, c)| c.id != gone && !edits(c).contains(&gone));
    let (known, later): (Vec<_>, Vec<_>) = steps.partition(|(place, _)| is_known(*place));
    let later: Vec<_> = later.into_iter().map(|(_, change)| change).collect();
    let is_back = |c: &Change| matches!(c.kind, ChangeKind::GoBack(_));
    let edit = |id: &ChangeId| e.history.step(*id).map(|step| &step.change);
    let went_back = |c: &&Change| is_back(c) || edits(c).iter().filter_map(edit).any(is_back);
    if later.iter().any(went_back) {
        return None;
    }

    let mut effective: Vec<&Change> = Vec::new();
    for change in &later {
        let of = match &change.kind {
            ChangeKind::Undo(ids) => ids.clone(),
            ChangeKind::Redo(undo) => vec![*undo],
            _ => Vec::new(),
        };
        let first = effective.len().saturating_sub(of.len());
        let last = &effective[first..];
        if !last.is_empty() && last.iter().all(|c| of.contains(&c.id)) {
            effective.truncate(first);
        } else {
            effective.push(change);
        }
    }

    let known: Vec<_> = known.into_iter().map(|(_, change)| change).collect();
    let before = e.sections_of(known.iter().copied());
    let now = e.project().song_sections();
    let follow = |later: &[&Change]| {
        let mut homes: Vec<_> = ticks.iter().map(|it| home_of(*it, &before)).collect();
        let (mut song, mut old) = (known.clone(), before.clone());
        for change in later {
            song.push(change);
            let new = e.sections_of(song.iter().copied());
            let label = &edits(change).iter().find_map(edit).unwrap_or(change).label;
            let is_border = matches!(label.as_str(), "Split Section" | "Resize Section");
            let is_behind = |home: &Home| home.0.is_none_or(|id| new.iter().all(|s| s.id != id));
            let start_of = |s: &SongSection| old.iter().find(|o| o.id == s.id).map(|o| o.start);
            let is_pushing = new
                .iter()
                .any(|s| start_of(s).is_some_and(|it| it != s.start));
            for home in &mut homes {
                // To drag or split a border leaves the music where it is. A new section at the
                // end comes over what was behind the last one, and its undo leaves it there.
                if (is_border || label == "New Section" && !is_pushing && is_behind(home))
                    && let Some(tick) = tick_of(*home, &old)
                {
                    *home = home_of(tick, &new);
                }
            }
            old = new;
        }
        homes
    };
    let ways = [follow(&later), follow(&effective), follow(&[])];
    let places = ticks.iter().enumerate();
    let places = places.map(|(i, tick)| {
        // Without its section it returns to its old time.
        let place = |homes: &Vec<Home>| tick_of(homes[i], now).unwrap_or(*tick);
        ways.each_ref().map(place)
    });
    Some(places.collect())
}

/// Whether somebody sees or hears it. A track takes its regions along without a word about them.
fn is_in_song(e: &Editor, id: ObjectId) -> bool {
    let record = e.document().record(id);
    record.is_some_and(|it| !it.is_deleted())
        && match e.birth(id) {
            Some(Birth::Clip) => e.project().clip(ClipId(id)).is_some(),
            _ => true,
        }
}

/// The value that says when something is in the song, and the tick in it.
fn time_of(document: &Document, id: ObjectId) -> Option<(Field, Ticks)> {
    let record = document.record(id)?;
    let born = match record.birth()? {
        Birth::Clip => {
            let Value::Placement(place) = record.raw(Field::PLACEMENT) else {
                return None;
            };
            return Some((Field::PLACEMENT, place.at));
        }
        Birth::Marker { tick, .. }
        | Birth::Point { tick, .. }
        | Birth::Chord { start: tick, .. } => *tick,
        _ => return None,
    };
    let start = record.integer(Field::START).unwrap_or(born);
    Some((Field::START, start))
}

/// Undoes all that this person has done, and looks after each step that
/// * what somebody else has written last is as it was, also if it was under something of this
///   person until now and no Go Back of theirs had brought it,
/// * what comes back into the song is where its section is now, and is otherwise as it was,
/// * what only this person has deleted comes back with the undo of that,
///
/// and in the end that everything of the others that was in the song still is.
pub(super) fn undo_all(e: &mut Editor) {
    let (me, history) = (e.me(), e.history());
    let is_other = |author: &crate::Author| author.person != me || author.agent.is_some();
    let of_others = |is_kind: fn(&ChangeKind) -> bool| -> HashSet<ChangeId> {
        let steps = history.iter().filter(|step| is_other(&step.author));
        steps
            .filter(|it| is_kind(&it.kind))
            .map(|it| it.id)
            .collect()
    };
    let edits = of_others(|kind| {
        matches!(
            kind,
            ChangeKind::Edit | ChangeKind::Mixer | ChangeKind::Plugin
        )
    });
    let redone = of_others(|kind| matches!(kind, ChangeKind::Redo(_)));
    let is_theirs = |it: &Entry| {
        edits.contains(&it.stamp) || redone.contains(&it.stamp) && edits.contains(&it.origin)
    };
    let steps = e.history.steps.iter().map(|step| &step.change);
    let steps = steps.filter(|change| is_other(&change.author));
    let deletions = steps.flat_map(|change| change.writes.iter().filter(|w| w.deletes()));
    let deleted_by_others: HashSet<_> = deletions.map(|w| w.object).collect();

    let objects: Vec<_> = e.document().objects().map(|(id, _)| id).collect();
    let in_song = |e: &Editor| -> HashSet<ObjectId> {
        let there = objects.iter().copied().filter(|id| is_in_song(e, *id));
        there.collect()
    };
    let times = |e: &Editor| -> HashMap<ObjectId, Ticks> {
        let time = |id: &ObjectId| Some((*id, time_of(e.document(), *id)?.1));
        objects.iter().filter_map(time).collect()
    };
    // What they have written last, and the step that has put something where it is.
    let (mut theirs, mut put, mut stay) = (BTreeMap::new(), HashMap::new(), Vec::new());
    for (object, record) in e.document().objects() {
        let entries = record.entries().filter(|(_, it)| is_theirs(it));
        theirs.extend(entries.map(|(field, it)| ((object, field), it.value.clone())));
        if let Some((field, _)) = time_of(e.document(), object) {
            let stamp = record.entry(field).map_or(record.created(), |it| it.stamp);
            if edits.contains(&stamp) {
                theirs.insert((object, field), record.raw(field).clone());
                put.insert(object, e.history.place(stamp).unwrap());
            }
        }
        let life = [Field::BIRTH, Field::DELETED].map(|field| record.entry(field));
        if is_in_song(e, object) && life.into_iter().flatten().all(is_theirs) {
            stay.push(object);
        }
    }
    let steps = e.history.steps.iter().map(|step| &step.change);
    let mine = steps.filter(|c| !is_other(&c.author) && matches!(c.kind, ChangeKind::GoBack(_)));
    let writes = mine.flat_map(|change| &change.writes);
    let brought: HashSet<_> = writes.map(|w| (w.object, w.field)).collect();

    let mut came_back = HashSet::new();
    while let Some(step) = e.next_undo(UndoScope::Everything) {
        let (there, old) = (in_song(e), times(e));
        let sections = e.project().song_sections().to_vec();
        let writes = &e.history.step(step).unwrap().change.writes;
        let deleted = writes.iter().filter(|w| w.deletes()).map(|w| w.object);
        let is_only_mine = |id: &ObjectId| {
            let record = e.document().record(*id).unwrap();
            let entry = record.entry(Field::DELETED).unwrap();
            entry.stamp == step
                && edits.contains(&record.created())
                && !deleted_by_others.contains(id)
        };
        let returns: Vec<_> = deleted.filter(is_only_mine).collect();
        match e.undo(UndoScope::Everything) {
            Ok(_) => {}
            Err(EditError::NothingToUndo) => break,
            Err(err @ EditError::UndoBlocked { .. }) => {
                song_sharing::explained(err);
                e.skip_undo(UndoScope::Everything).unwrap();
                continue;
            }
            Err(err) => panic!("{err}"),
        }

        let (new, now) = (times(e), e.project().song_sections());
        let back: HashSet<_> = in_song(e).difference(&there).copied().collect();
        for id in returns {
            let is_deleted = e.document().record(id).unwrap().is_deleted();
            assert!(
                !is_deleted,
                "{id:?} is still away after the undo of {step:?}"
            );
        }
        for ((object, field), kept) in &mut theirs {
            let value = e.document().value(*object, *field);
            let is_back = back.contains(object);
            // The end of a loop has to go along if only the sections have moved the region.
            let is_loop = matches!(value, Value::Loop(Loop::Until(_)));
            let has_moved = is_back && put.contains_key(object) && new[object] != old[object];
            if value == kept && !(is_loop && has_moved) {
                continue;
            }
            let has_only_moved = match (&*kept, value) {
                (Value::Placement(old), Value::Placement(new)) => {
                    Placement { at: new.at, ..*old } == *new
                }
                // The end of its loop goes along with a region.
                (Value::Loop(Loop::Until(from)), Value::Loop(Loop::Until(to))) => {
                    to - from == new[object] - old[object]
                }
                // A note stays where it is in its music.
                (_, Value::Integer(_)) => *field == Field::START && new.contains_key(object),
                _ => false,
            };
            // What has come back before goes on with its section.
            let is_in_same_section = || {
                came_back.contains(object)
                    && home_of(old[object], &sections) == home_of(new[object], now)
            };
            assert!(
                has_only_moved && (is_back || is_in_same_section()),
                "{object:?} {field:?}: {kept:?} is {value:?} after the undo of {step:?}"
            );
            *kept = value.clone();
        }
        let undo = e.history.steps.last().unwrap().change.id;
        for (object, record) in e.document().objects() {
            let entries = record.entries();
            for (field, it) in entries.filter(|(_, it)| it.stamp == undo) {
                if edits.contains(&it.origin) && !brought.contains(&(object, field)) {
                    let kept = theirs.entry((object, field));
                    kept.or_insert_with(|| it.value.clone());
                }
            }
        }

        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for object in &back {
            if let Some(put) = put.get(object) {
                // What was trimmed at the left begins later than its music.
                let clip = e.project().clip(ClipId(*object));
                let trimmed = clip.map_or(0, |clip| clip.start - new[object]);
                let [old, new] = [&old, &new].map(|times| times[object] + trimmed);
                groups.entry(*put).or_default().push((*object, old, new));
            }
        }
        let away = e.history.place(step).unwrap();
        for (put, things) in groups {
            let ticks: Vec<_> = things.iter().map(|(_, old, _)| *old).collect();
            let places = places_by_hand(e, away, put, &ticks);
            for ((object, old, new), places) in things.iter().zip(places.into_iter().flatten()) {
                assert!(
                    places.contains(new),
                    "{object:?} was at {old} and has come back at {new} and not at {places:?} \
                     with the undo of {step:?}"
                );
            }
        }
        came_back.extend(back);
    }

    for id in stay {
        assert!(is_in_song(e, id), "{id:?} of somebody else is gone");
    }
}
