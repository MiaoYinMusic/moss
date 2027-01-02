//! An agent takes back the part of a step on which nobody has built. Whatever people did
//! before and after, the music of each region and of each pass, the chords and the key
//! signatures are then as the agent had left them, or as if the agent had never been there.

use std::collections::BTreeSet;

use super::*;
use crate::project::value::Birth;
use crate::{Document, Field, HistoryObject, ObjectId, Value};

/// What is there of one object.
pub(super) fn state(document: &Document, id: ObjectId) -> BTreeMap<Field, Value> {
    // Without the insertion, a later automatic snapshot has no slot to describe.
    let record = document
        .record(id)
        .filter(|record| record.birth().is_some() && !record.is_deleted());
    let entries = record.into_iter().flat_map(|record| record.entries());
    (entries.filter(|(_, entry)| !matches!(entry.value, Value::Unset | Value::Flag(false))))
        .map(|(field, entry)| (field, entry.value.clone()))
        .collect()
}

/// Objects by the sources and take folders of which they are a part.
fn music(documents: &[&Document]) -> BTreeMap<ObjectId, HashSet<ObjectId>> {
    let mut music: BTreeMap<_, HashSet<_>> = BTreeMap::new();
    for document in documents {
        for (id, record) in document.objects() {
            let of = match record.birth() {
                Some(
                    Birth::Note { source, .. }
                    | Birth::Control { source, .. }
                    | Birth::FlexMarker { source, .. }
                    | Birth::PitchNote { source, .. },
                ) => Some(source.0),
                Some(Birth::CompPart { comp, .. }) => Some(comp.0),
                Some(Birth::Clip) => record.object(Field::SOURCE),
                _ => None,
            };
            if let Some(of) = of {
                music.entry(of).or_default().insert(id);
            }
        }
    }
    music
}

/// Anything, but more often what makes one thing of several. The sessions begin with a
/// comp, with two locked microphones or with nothing.
pub(super) fn act(s: &mut Session, seed: u64, who: usize) {
    let often: &[usize] = match seed % 3 {
        _ if seed % 5 == 4 => &[100, 101, 102, 103, 104, 105, 106, 107, 108, 109],
        0 => &[17, 50, 51, 52, 53, 54, 57, 86, 87],
        1 => &[10, 42, 43, 44, 45, 46, 47],
        _ => &[15, 17, 18, 19, 24, 25, 33, 59, 60, 63],
    };
    let action = match s.below(2) {
        0 => s.pick(often).unwrap(),
        _ => s.below(110),
    };
    let _ = s.perform(who, action);
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Outcome {
    NothingDone,
    Refused,
    Part,
    Whole,
}

fn round(seed: u64) -> Outcome {
    let mut s = Session::with_people(seed, SplitMix64(seed), 2);
    for _ in 0..10 + s.below(30) {
        let who = s.below(2);
        act(&mut s, seed, who);
        s.exchange_now();
    }
    let agent = |task| Agent {
        name: "Band".into(),
        task,
    };
    let initial = s.editors[0].project().clone();
    let start = s.editors[0].history_len();
    s.editors[0].set_agent(Some(agent(1)));
    for _ in 0..1 + s.below(5) {
        act(&mut s, seed, 0);
    }
    s.editors[0].set_agent(None);
    let is_step = |change: &Change| change.author.agent == Some(agent(1));
    let e = &s.editors[0];
    let ids: Vec<_> = (e.changes_since(start).filter(|c| is_step(c)))
        .map(|c| c.id)
        .collect();
    if ids.is_empty() {
        return Outcome::NothingDone;
    }
    s.exchange_now();
    if seed % 3 == 1 && s.below(2) == 0 {
        // Somebody who unlocks the microphones can move one of them alone.
        let groups: Vec<_> = s.editors[1].project().groups().map(|g| g.id).collect();
        for group in groups {
            (s.editors[1].set_group_setting(group, Field::GROUP_QUANTIZE_LOCKED, false)).unwrap();
        }
        let _ = s.perform(1, 43);
        s.exchange_now();
    }
    for _ in 0..s.below(6) {
        let who = s.below(2);
        act(&mut s, seed, who);
        s.exchange_now();
    }

    let e = &mut s.editors[0];
    let before = e.document().clone();
    let project = e.project().clone();
    let mut without = Document::default();
    for step in &e.history.steps {
        if !ids.contains(&step.change.id) {
            without.merge(&step.change);
        }
    }
    // A raw replay has no placement writes for objects that were absent
    // during rearrangement. Predict their position from the surviving section.
    let replay = Project::of(&without);
    let mut unpredicted = Vec::new();
    let mut with_track = HashSet::new();
    let others = e.history.steps[start..].iter().map(|step| &step.change);
    let others = others.filter(|change| !ids.contains(&change.id));
    let framed: Vec<_> = (others.flat_map(|change| &change.writes))
        .filter(|w| e.is_section(w.object))
        .collect();
    let is_resized = (framed.iter()).any(|w| matches!(w.field, Field::LEFT | Field::RIGHT));
    let is_removed = framed.iter().any(|w| w.deletes());
    let has_new = framed.iter().any(|w| w.field == Field::BIRTH);
    // Of a section that the agent has split somebody has removed only a part.
    let by_agent = e.history.steps[start..].iter().map(|step| &step.change);
    let by_agent = by_agent.filter(|change| ids.contains(&change.id));
    let is_split = (by_agent.flat_map(|change| &change.writes)).any(|w| e.is_section(w.object));
    let hidden = (e.history.steps.iter()).filter(|step| ids.contains(&step.change.id));
    let hidden = hidden.flat_map(|step| &step.change.writes);
    let hidden = hidden.filter(|w| w.deletes()).map(|w| w.object);
    let mut hidden: BTreeSet<_> = hidden.collect();
    // With a track its regions are gone, too, also those that the agent had put there. One that
    // it had taken away from there before was in the song and has gone along by itself.
    let is_on_deleted = |c: &&Clip| {
        let place = before.value(c.id.0, Field::PLACEMENT);
        let is_hidden = |track| hidden.contains(track) && project.clip(c.id).is_none();
        matches!(place, Value::Placement(place) if is_hidden(&place.track.0))
    };
    let regions = replay.clips().filter(is_on_deleted);
    with_track.extend(regions.map(|clip| clip.id.0));
    hidden.extend(&with_track);
    // Dragging a section border only changes the frame. The music stays put.
    if is_removed
        || !initial
            .song_sections()
            .iter()
            .map(|s| s.id)
            .eq(replay.song_sections().iter().map(|s| s.id))
    {
        for &object in &hidden {
            let Some(record) = without.record(object) else {
                continue;
            };
            let written = match record.birth() {
                Some(
                    Birth::Marker { tick, .. }
                    | Birth::Point { tick, .. }
                    | Birth::Chord { start: tick, .. },
                ) => record.integer(Field::START).unwrap_or(*tick),
                Some(Birth::Clip) => {
                    let Some(clip) = replay.clip(ClipId(object)) else {
                        continue;
                    };
                    clip.start
                }
                _ => continue,
            };
            // A chord begins where its left edge is, and is seen only from the start of the song.
            let tick = match record.birth() {
                Some(Birth::Chord { .. }) => {
                    let left = record.integer(Field::LEFT).unwrap_or(0);
                    (written + left).max(0)
                }
                _ => written,
            };
            let old = initial.song_sections();
            let new = replay.song_sections();
            if is_resized {
                // What stands in a section now can have been in another one before.
                unpredicted.push(object);
                continue;
            }
            let delta = if let Some(s) = old
                .iter()
                .find(|s| (s.start..s.start + s.length).contains(&tick))
            {
                let Some(now) = new.iter().find(|now| now.id == s.id) else {
                    continue;
                };
                now.start - s.start
            } else if new.len() < old.len() && !has_new && !is_split {
                // Removing a section also shifts the unsectioned tail.
                new.iter().map(|s| s.length).sum::<Ticks>()
                    - old.iter().map(|s| s.length).sum::<Ticks>()
            } else {
                // A copy pushes the tail, and a new section at the end does not, unless it has
                // been removed again.
                unpredicted.push(object);
                continue;
            };
            if delta == 0 {
                continue;
            }
            let shift = |field, value| {
                let mut entry = without
                    .entry(object, field)
                    .or_else(|| without.entry(object, Field::BIRTH))
                    .unwrap()
                    .clone();
                entry.value = value;
                entry
            };
            let (field, value) = match without.value(object, Field::PLACEMENT) {
                Value::Placement(p) => (
                    Field::PLACEMENT,
                    Value::Placement(crate::Placement {
                        at: p.at + delta,
                        ..*p
                    }),
                ),
                _ => (Field::START, Value::Integer(written + delta)),
            };
            let entry = shift(field, value);
            let looped = match without.value(object, Field::LOOP) {
                Value::Loop(Loop::Until(t)) => {
                    Some(shift(Field::LOOP, Value::Loop(Loop::Until(t + delta))))
                }
                _ => None,
            };
            without.write(object, field, entry);
            if let Some(entry) = looped {
                without.write(object, Field::LOOP, entry);
            }
        }
    }
    let passes: Vec<_> = (project.clips())
        .filter(|clip| clip.kind == TrackKind::Audio)
        .flat_map(|clip| {
            let others = e.quantize_partners(clip.id).unwrap_or_default();
            let source = |id| project.clip(id).unwrap().source.0;
            others
                .into_iter()
                .map(move |id| [clip.source.0, source(id)])
        })
        .collect();
    let len = e.history_len();
    let left = match e.undo_agent_partly(&ids, agent(2), 1, |_| Ok(())) {
        Ok(left) => left,
        Err(EditError::UndoBlocked { .. }) => {
            assert_eq!(*e.document(), before);
            assert_eq!(*e.project(), project);
            assert_eq!(e.history_len(), len);
            return Outcome::Refused;
        }
        Err(error) => panic!("{error}"),
    };
    check(e);
    assert_eq!(e.history_len(), len + 1);
    let after = e.document();
    let mut elsewhere = HashSet::new();
    // A section that stays pushes what comes back behind it. The replay does not know it.
    let stays = |(things, _): &(BTreeSet<_>, _)| {
        let mut things = things.iter();
        things.any(|thing| matches!(thing, HistoryObject::Section(_)))
    };
    if left.iter().any(stays) {
        unpredicted.extend(hidden);
    }
    for object in unpredicted {
        if after.record(object).is_some_and(|r| r.is_deleted()) {
            elsewhere.insert(object);
        }
        for field in [Field::PLACEMENT, Field::START, Field::LOOP] {
            if let Some(entry) = after.entry(object, field) {
                let mut entry = entry.clone();
                // Only its time cannot be predicted. The track has to be the right one.
                if let Value::Placement(now) = &entry.value
                    && let Value::Placement(place) = without.value(object, field)
                {
                    let at = now.at;
                    entry.value = Value::Placement(crate::Placement { at, ..*place });
                }
                without.write(object, field, entry);
            }
        }
    }

    // What others wrote later is untouched.
    for step in e.history.steps[start..len].iter() {
        if ids.contains(&step.change.id) {
            continue;
        }
        for write in &step.change.writes {
            let now = before.value(write.object, write.field);
            // A snapshot can come between two requests of the same
            // task. Undoing a later knob turn must restore it.
            let restored = after.value(write.object, write.field);
            if step.change.kind == ChangeKind::Automatic && is_step(&step.change) && restored != now
            {
                assert_eq!(restored, without.value(write.object, write.field));
            } else {
                assert_eq!(restored, now);
            }
        }
    }
    let is = |other: &Document, id: ObjectId| state(after, id) == state(other, id);
    let time = [Field::PLACEMENT, Field::LOOP];
    let is_but_for_its_time = |other: &Document, id: ObjectId| {
        let [mut now, mut then] = [after, other].map(|document| state(document, id));
        for field in time {
            now.remove(&field);
            then.remove(&field);
        }
        now == then
    };
    for (of, parts) in music(&[&before, &without, after]) {
        // A track can come back and bring a region to its section while others stay. What else
        // the agent has done to that region can stay as well.
        let has_followed = |id| {
            let is_there = time
                .iter()
                .all(|f| after.value(id, *f) == without.value(id, *f));
            with_track.contains(&id) && is_there && is_but_for_its_time(&before, id)
        };
        let has_followed = |id| has_followed(id) || with_track.contains(&id) && is(&without, id);
        let stays = parts.iter().all(|id| is(&before, *id) || has_followed(*id));
        // While its track stays away, nothing takes it along.
        let is_hidden = |id| with_track.contains(&id) && e.project().clip(ClipId(id)).is_none();
        let goes = |id| is(&without, id) || is_hidden(id) && is_but_for_its_time(&without, id);
        let goes = parts.iter().all(|id| goes(*id));
        assert!(
            stays || goes,
            "{of:?} was cut in half at seed {seed}, {left:?}"
        );
    }
    let parts = music(&[&before, &without]);
    let is_marker = |id: &&ObjectId| {
        let birth = after.record(**id).and_then(|record| record.birth());
        matches!(birth, Some(Birth::FlexMarker { .. }))
    };
    let has = |other: &Document, of: &ObjectId| {
        let parts = parts.get(of).into_iter().flatten();
        parts.filter(is_marker).all(|id| is(other, *id))
    };
    for (id, _) in before
        .objects()
        .filter(|(id, _)| id.as_signature().is_some())
    {
        let is = |other: &Document| {
            let mut fields = [Field::SIGNATURE, Field::KEY_SIGNATURE].into_iter();
            fields.all(|field| after.value(id, field) == other.value(id, field))
        };
        assert!(is(&before) || is(&without), "{id:?} is neither old nor new");
    }
    // Where there is always a chord there is no hole, and no other chord comes there.
    let other = Project::of(&without);
    let songs = [&project, &other, e.project()];
    // Unless the agent has moved or resized it, and somebody else as well since. An edge goes
    // along with its chord, so the replay has it where it has never been.
    let [by_agent, by_others] = [true, false].map(|is_agent| -> HashSet<_> {
        let changes = e.history.steps[start..len].iter().map(|step| &step.change);
        let changes = changes.filter(|change| ids.contains(&change.id) == is_agent);
        let writes = changes.flat_map(|change| &change.writes);
        let places =
            writes.filter(|w| matches!(w.field, Field::START | Field::LEFT | Field::RIGHT));
        places.map(|w| w.object).collect()
    });
    elsewhere.extend(by_agent.intersection(&by_others));
    // One that comes back is longer if those that would end it stay away.
    let is_longer = |id, at| {
        let chords = other.chords();
        let start = chords.iter().find(|c| c.id == id).map(|c| c.start);
        let is_away = |id| e.project().chords().iter().all(|c| c.id != id);
        let mut later = chords
            .iter()
            .filter(|c| Some(c.start) > start && c.start <= at);
        start.is_some() && later.all(|c| is_away(c.id))
    };
    // Of two at the same place one sees the newer one, and the older one if that stays away.
    let is_uncovered = |id: crate::ChordId, goes: Option<crate::ChordId>| {
        let is_there = |id| e.project().chords().iter().any(|c| c.id == id);
        is(&without, id.0) && goes.is_some_and(|goes| !is_there(goes))
    };
    // One that comes back ends where one begins that stays, also if that one is over sooner.
    let is_shorter = |id, at| {
        let mut later = e.project().chords().iter().skip_while(|c| c.id != id);
        let next = later.nth(1).filter(|next| next.start <= at);
        next.is_some_and(|next| is(&before, next.id.0) && !is(&without, next.id.0))
    };
    for at in songs.iter().flat_map(|p| p.chords()).map(|c| c.start) {
        let [stays, goes, now] = songs.map(|p| p.chord_at(at).map(|c| c.id));
        if goes.is_some_and(|id| elsewhere.contains(&id.0)) {
            continue;
        }
        let is_known = match now {
            Some(id) => now == stays || now == goes || is_longer(id, at) || is_uncovered(id, goes),
            None => stays.is_none() || goes.is_none_or(|goes| is_shorter(goes, at)),
        };
        assert!(
            is_known,
            "a chord at {at}: {stays:?} or {goes:?}, not {now:?}, at seed {seed}"
        );
    }
    for pass in passes {
        let [stays, goes] = [&before, &without].map(|d| pass.iter().all(|of| has(d, of)));
        assert!(stays || goes, "a pass was cut in half {seed} {pass:?}");
    }
    // Nothing hangs on what has gone, and nothing is there together with what replaced it.
    let has = |document: &Document, id: ObjectId| {
        let record = document.record(id).filter(|r| !r.is_deleted());
        record.is_some_and(|r| r.birth().is_some())
    };
    let went = |id: ObjectId| has(&before, id) && !has(after, id);
    let by_agent = e
        .history
        .steps
        .iter()
        .filter(|s| ids.contains(&s.change.id));
    let by_agent: Vec<_> = by_agent.flat_map(|s| &s.change.writes).collect();
    let put_on = |id: ObjectId| {
        let writes = by_agent.iter().filter(move |w| w.object == id);
        writes.filter_map(|w| match w.value {
            Value::Placement(place) => Some(place.track),
            _ => None,
        })
    };
    let mut came = HashSet::new();
    let mut back = HashSet::new();
    for (id, record) in after.objects().filter(|(id, _)| has(after, *id)) {
        for (_, entry) in record.entries() {
            match entry.value {
                Value::Object(other) => assert!(!went(other), "{id:?} needs {other:?}"),
                Value::Strip(track, _) => assert!(!went(track.0), "{id:?} needs {track:?}"),
                Value::Placement(place) => {
                    assert!(!went(place.track.0), "{id:?} needs {:?}", place.track);
                    if ids.contains(&record.created()) {
                        // Somebody can have moved it to another track since.
                        came.extend(put_on(id));
                    } else if !has(&before, id) {
                        back.insert(place.track);
                    }
                }
                _ => {}
            }
        }
    }
    assert!(
        came.is_disjoint(&back),
        "a region is there twice at seed {seed}"
    );
    if left.is_empty() {
        for (id, _) in before.objects() {
            assert_eq!(
                state(after, id),
                state(&without, id),
                "{id:?} at seed {seed}"
            );
        }
    } else {
        for (things, why) in &left {
            assert!(!why.is_empty());
            for thing in things {
                if let HistoryObject::Region(clip) = thing {
                    assert!(before.record(clip.0).is_some());
                }
            }
        }
    }
    let outcome = match left.is_empty() {
        true => Outcome::Whole,
        false => Outcome::Part,
    };
    s.exchange_now();
    assert_eq!(s.editors[0].document(), s.editors[1].document());
    assert_eq!(s.editors[0].project(), s.editors[1].project());
    outcome
}

// Only one of the things added together has a later edit. Retry the part that
// stayed, sometimes after replaying the undo, with the blocker gone or still there.
fn retry(seed: u64) {
    let mut s = Session::empty(SplitMix64(seed), 2);
    s.exchange_now();
    let n = 2 + s.below(9);
    let chosen = s.below(n);
    let e = &mut s.editors[0];
    let track = e.add_track(TrackKind::Instrument, "Pad", None).unwrap();
    let clip = e.add_midi_clip(track, 0, BAR, "").unwrap();
    let source = e.project().clip(clip).unwrap().source;
    let agent = |task| Agent {
        name: "Band".into(),
        task,
    };
    let before = e.project().clone();
    e.set_agent(Some(agent(1)));
    let regions = seed.is_multiple_of(2);
    let mut clips = Vec::new();
    let mut notes = Vec::new();
    e.group("Phrase", |e| {
        for i in 0..n {
            if regions {
                clips.push(e.add_midi_clip(track, (i + 1) as Ticks * BAR, BAR, "Copy")?);
            } else {
                notes.extend(e.add_notes(source, &[note(0, BEAT, i as u8)])?);
            }
        }
        Ok(())
    })
    .unwrap();
    e.set_agent(None);
    let id = e.history().last().unwrap().id;
    s.exchange_now();
    let e = &mut s.editors[1];
    e.set_agent(Some(agent(897)));
    if regions {
        e.rename_clips(&[clips[chosen]], "Ben").unwrap();
    } else {
        e.set_velocity(source, &[notes[chosen]], 30).unwrap();
    }
    e.set_agent(None);
    let edit = e.history().last().unwrap().id;
    s.exchange_now();
    let e = &mut s.editors[0];
    let left = e.undo_agent_partly(&[id], agent(2), 1, |_| Ok(())).unwrap();
    assert_eq!(left.len(), 1);
    assert!(left[0].1.contains("Ben 897"), "{left:?}");
    assert_eq!(e.project().clips().len(), 1 + usize::from(regions));
    assert_eq!(e.project().notes(source).len(), usize::from(!regions));
    assert!(!e.history().iter().find(|h| h.id == id).unwrap().is_undone);
    let undo = e.history().last().unwrap().id;
    if seed.is_multiple_of(3) {
        e.undo_agent_changes(&[undo], agent(3), 2).unwrap();
    }
    s.exchange_now();
    s.editors[1]
        .undo_agent_changes(&[edit], agent(898), 897)
        .unwrap();
    s.exchange_now();
    let e = &mut s.editors[0];
    if seed % 3 == 1 {
        e.undo_agent_changes(&[undo], agent(3), 2).unwrap();
    }
    if seed & 2 == 0 {
        e.undo_agent_changes(&[id], agent(4), 1).unwrap();
    } else {
        assert!(
            e.undo_agent_partly(&[id], agent(4), 1, |_| Ok(()))
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(
        heard_on(e.project(), track),
        heard_on(&before, track),
        "seed {seed}"
    );
    assert!(e.history().iter().find(|h| h.id == id).unwrap().is_undone);
}

#[test]
fn an_agent_undoes_whole_things_or_leaves_them() {
    let seeds = std::env::var("MOSS_SEEDS")
        .ok()
        .and_then(|n| n.parse().ok());
    let seeds: u64 = seeds.unwrap_or(5) * 400;
    let mut outcomes = BTreeMap::new();
    for seed in seed_range(seeds) {
        if seed % 8 < 2 {
            retry(seed);
        }
        let outcome = std::panic::catch_unwind(|| round(seed));
        let outcome = outcome.unwrap_or_else(|_| panic!("seed {seed}"));
        *outcomes.entry(outcome).or_insert(0) += 1;
    }
    println!("{outcomes:?}");
    assert!(outcomes[&Outcome::Refused] > 50 && outcomes[&Outcome::Part] > 50);
}

#[test]
fn deleted_marker_moves_with_its_section() {
    round(472260);
    round(476621);
    round(485045);
    round(486927);
    round(498615);
}

#[test]
fn a_folder_and_rearrangement_undo_together() {
    round(1446);
    round(472008);
}

#[test]
fn a_replaced_region_stays_away() {
    for seed in [1078405, 1442602, 1628827, 2020159, 2101159, 2139862] {
        round(seed);
    }
}

#[test]
fn a_track_comes_back_behind_a_section_that_stays() {
    round(95010);
}

#[test]
fn looped_pass_stays_together() {
    round(116014);
    round(196723);
}

#[test]
fn locked_microphones_stay_in_phase() {
    round(123385);
    round(257392);
}

#[test]
fn original_take_keeps_its_recording() {
    round(183307);
}

#[test]
fn undo_restores_the_initial_plugin_snapshot_inside_a_task() {
    round(298159);
}
