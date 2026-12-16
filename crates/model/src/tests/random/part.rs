//! An agent takes back the part of a step on which nobody has built. Whatever people did
//! before and after, the music of each region and of each pass, the chords and the key
//! signatures are then as the agent had left them, or as if the agent had never been there.

use super::*;
use crate::value::Birth;
use crate::{Document, Field, HistoryObject, ObjectId, Value};

/// What is there of one object.
fn state(document: &Document, id: ObjectId) -> BTreeMap<Field, Value> {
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
fn act(s: &mut Session, seed: u64, who: usize) {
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
    for (of, parts) in music(&[&before, &without, after]) {
        let stays = parts.iter().all(|id| is(&before, *id));
        let goes = parts.iter().all(|id| is(&without, *id));
        assert!(stays || goes, "{of:?} was cut in half");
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
    let mut other = editor(1);
    let steps = e.history.steps[..len].iter().map(|step| &step.change);
    let kept = steps.filter(|change| !ids.contains(&change.id)).cloned();
    other.receive((1..).zip(kept)).unwrap();
    let songs = [&project, other.project(), e.project()];
    for at in songs.iter().flat_map(|p| p.chords()).map(|c| c.start) {
        let [stays, goes, now] = songs.map(|p| p.chord_at(at).map(|c| c.id));
        assert!(now.is_some() || stays.is_none() || goes.is_none(), "a hole");
        assert!(
            now.is_none() || now == stays || now == goes,
            "another chord"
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
    assert!(came.is_disjoint(&back), "a region is there twice");
    if left.is_empty() {
        for (id, _) in before.objects() {
            assert!(is(&without, id), "{id:?} is still there");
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

#[test]
fn an_agent_undoes_whole_things_or_leaves_them() {
    let seeds = std::env::var("MOSS_SEEDS")
        .ok()
        .and_then(|n| n.parse().ok());
    let seeds: u64 = seeds.unwrap_or(5) * 400;
    let mut outcomes = BTreeMap::new();
    for seed in seed_range(seeds) {
        eprintln!("part seed {seed}");
        *outcomes.entry(round(seed)).or_insert(0) += 1;
    }
    println!("{outcomes:?}");
    assert!(outcomes[&Outcome::Refused] > 50 && outcomes[&Outcome::Part] > 50);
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
