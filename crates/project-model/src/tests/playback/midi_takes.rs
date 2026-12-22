//! Take folders of notes: every pass of a recording is a take, and one of them plays.

use super::*;
use crate::project::takes::folder_of;
use crate::{
    Choice, EditError, Field, NewMidiTake, ObjectId, SourceId, TICKS_PER_SHOWN_TICK, TakeFolder,
    UndoScope, Value,
};

const PEDAL: ControlKind = ControlKind::Controller(64);
const CUTOFF: ControlKind = ControlKind::Controller(74);

/// One pass from bar to bar, with these notes of a beat at these times of the project.
fn pass(start: Ticks, end: Ticks, notes: &[(Ticks, u8)]) -> NewMidiTake {
    let notes = notes.iter().map(|&(start, key)| note(start, BEAT, key));
    NewMidiTake {
        start,
        end,
        notes: notes.collect(),
        controls: Vec::new(),
    }
}

/// A bar for each key.
fn passes(start: Ticks, keys: &[u8]) -> Vec<NewMidiTake> {
    let keys = keys.iter();
    keys.map(|&key| pass(start, start + BAR, &[(start, key)]))
        .collect()
}

fn control(tick: Ticks, kind: ControlKind, amount: f32) -> NewControl {
    NewControl { tick, kind, amount }
}

impl Editor {
    fn keys_track(&mut self) -> TrackId {
        self.add_track(TrackKind::Instrument, "Keys", None).unwrap()
    }

    /// Plays the last one.
    fn play_in(&mut self, track: TrackId, into: Option<ClipId>, takes: &[NewMidiTake]) -> ClipId {
        self.record_midi_takes(track, into, takes, Some(takes.len() - 1))
            .unwrap()
    }

    fn takes_in(&self, clip: ClipId) -> TakeFolder {
        let clip = self.project().clip(clip).unwrap();
        self.project().takes_of(clip).unwrap().clone()
    }

    fn chosen_name(&self, clip: ClipId) -> String {
        let chosen = self.project().clip(clip).unwrap().chosen.unwrap();
        self.takes_in(clip).name_of(chosen.choice).to_owned()
    }

    fn choose(&mut self, clip: ClipId, index: usize) -> Result<(), EditError> {
        let take = self.takes_in(clip).takes[index].id;
        self.choose_take(clip, Choice::Take(take))
    }

    fn source_of(&self, clip: ClipId) -> SourceId {
        self.project().clip(clip).unwrap().source
    }
}

fn names(folder: &TakeFolder) -> Vec<&str> {
    folder.takes.iter().map(|take| &*take.name).collect()
}

fn keys(e: &Editor, track: TrackId) -> Vec<u8> {
    played(e, track).iter().map(|note| note.2).collect()
}

#[test]
fn every_pass_of_notes_is_a_take_and_the_chosen_one_plays() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.play_in(track, None, &passes(BAR, &[60, 62, 64]));
    assert_eq!(e.project().clips().count(), 1);
    assert_eq!(e.span(clip), (BAR, 2 * BAR));
    let folder = e.takes_in(clip);
    assert_eq!(folder.kind, TrackKind::Instrument);
    assert_eq!(names(&folder), ["Take 1", "Take 2", "Take 3"]);
    assert!(folder.takes.iter().all(|take| take.author == e.me()));
    assert_eq!(e.chosen_name(clip), "Take 3");
    assert_eq!(played(&e, track), [(BAR, BAR + BEAT, 64)]);

    e.choose(clip, 0).unwrap();
    assert_eq!(keys(&e, track), [60]);
    // The Piano Roll changes the take that plays, and no other one.
    e.add_notes(e.source_of(clip), &[note(BEAT, BEAT, 72)])
        .unwrap();
    assert_eq!(keys(&e, track), [60, 72]);
    e.choose(clip, 1).unwrap();
    assert_eq!(keys(&e, track), [62]);
    e.choose(clip, 0).unwrap();
    assert_eq!(keys(&e, track), [60, 72]);
    for _ in 0..4 {
        e.undo(UndoScope::Edits).unwrap();
    }
    assert_eq!(keys(&e, track), [64]);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project().clips().count(), 0);
    e.redo(UndoScope::Edits).unwrap();
    assert_eq!(e.takes_in(clip), folder);
    assert_eq!(keys(&e, track), [64]);
    check(&e);
}

#[test]
fn a_region_with_notes_becomes_the_first_take_and_undo_brings_it_back() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.chords(track, 0, BAR);
    let (before, notes) = (e.project().clip(clip).cloned(), keys(&e, track));
    // It grows for a longer recording.
    let long = [pass(0, 2 * BAR, &[(0, 72), (BAR, 74)])];
    e.play_in(track, Some(clip), &long);
    assert_eq!(names(&e.takes_in(clip)), ["Take 1", "Take 2"]);
    assert_eq!(e.span(clip), (0, 2 * BAR));
    assert_eq!(keys(&e, track), [72, 74]);
    e.play_in(track, Some(clip), &passes(0, &[80, 81]));
    assert_eq!(e.takes_in(clip).takes.len(), 4);
    assert_eq!(keys(&e, track), [81, 74], "what lies behind it stays");
    e.choose(clip, 0).unwrap();
    assert_eq!(keys(&e, track), notes);
    for _ in 0..3 {
        e.undo(UndoScope::Edits).unwrap();
    }
    assert_eq!(e.project().clip(clip).cloned(), before);
    check(&e);

    // Somebody else may be drawing into the empty one.
    let empty = e.add_midi_clip(track, 4 * BAR, BAR, "").unwrap();
    e.play_in(track, Some(empty), &passes(4 * BAR, &[60]));
    assert_eq!(names(&e.takes_in(empty)), ["Take 1", "Take 2"]);
    let empty = e.add_midi_clip(track, 6 * BAR, BAR, "").unwrap();
    let new = passes(6 * BAR, &[60, 62]);
    e.record_midi_takes(track, Some(empty), &new, Some(0))
        .unwrap();
    assert_eq!(names(&e.takes_in(empty)), ["Take 1", "Take 2", "Take 3"]);
    assert_eq!(e.chosen_name(empty), "Take 2");
}

#[test]
fn a_take_keeps_what_the_region_plays_around_it() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.add_midi_clip(track, 0, 4 * BAR, "").unwrap();
    let source = e.source_of(clip);
    let old = [
        note(0, BEAT, 40),
        note(BAR - BEAT, 2 * BEAT, 41), // sounds into the new part
        note(BAR - 10, BEAT, 42),       // means its first beat
        note(BAR + BEAT, BEAT, 43),     // in it
        note(2 * BAR - 10, BEAT, 44),   // means what comes behind it
        note(3 * BAR, BEAT, 45),
    ];
    e.add_notes(source, &old).unwrap();
    let old = [
        control(0, CUTOFF, 0.2),
        control(BAR - BEAT, PEDAL, 1.0),
        control(BAR + BEAT, CUTOFF, 0.4),
        control(3 * BAR, PEDAL, 0.0),
    ];
    e.add_controls(source, &old).unwrap();

    let mut new = pass(BAR, 2 * BAR, &[(BAR, 60)]);
    new.controls = vec![control(BAR + 2 * BEAT, CUTOFF, 0.9)];
    e.play_in(track, Some(clip), &[new]);
    let expected = [
        (0, BEAT, 40),
        (BAR - BEAT, BAR, 41),
        (BAR, BAR + BEAT, 60),
        (2 * BAR - 10, 2 * BAR - 10 + BEAT, 44),
        (3 * BAR, 3 * BAR + BEAT, 45),
    ];
    assert_eq!(played(&e, track), expected);
    let controls = e.project().controls(e.source_of(clip));
    let controls: Vec<_> = controls
        .iter()
        .map(|c| (c.tick, c.kind, c.amount))
        .collect();
    let expected = [
        (0, CUTOFF, 0.2),
        (BAR - BEAT, PEDAL, 1.0),
        // The pedal goes up for the new part, and is down again behind it.
        (BAR, PEDAL, 0.0),
        (BAR + 2 * BEAT, CUTOFF, 0.9),
        (2 * BAR, PEDAL, 1.0),
        (2 * BAR, CUTOFF, 0.4),
        (3 * BAR, PEDAL, 0.0),
    ];
    assert_eq!(controls, expected);
}

#[test]
fn a_take_folder_of_notes_is_cut_moved_and_looped_like_every_region() {
    let mut e = editor(0);
    let track = e.keys_track();
    let new = [60, 62].map(|key| pass(0, 2 * BAR, &[(0, key), (BAR, key + 1)]));
    let clip = e.play_in(track, None, &new);
    let right = e.split_clips(&[clip], BAR).unwrap()[0];
    assert_eq!(keys(&e, track), [62, 63]);
    // Each half chooses for itself.
    e.choose(right, 0).unwrap();
    assert_eq!(keys(&e, track), [62, 61]);
    let move_to = |clip, start| ClipTarget { clip, track, start };
    e.move_clips(&[move_to(right, 4 * BAR)]).unwrap();
    e.loop_clips(&[right], Loop::Until(6 * BAR)).unwrap();
    e.trim_right(&[(clip, BEAT)]).unwrap();
    let expected = [
        (0, BEAT, 62),
        (4 * BAR, 4 * BAR + BEAT, 61),
        (5 * BAR, 5 * BAR + BEAT, 61),
    ];
    assert_eq!(played(&e, track), expected);
    // The other takes have the same length when somebody chooses them.
    e.trim_right(&[(clip, 2 * BAR)]).unwrap();
    e.stretch_regions(&[clip], 0.5).unwrap();
    assert_eq!(
        played(&e, track)[..2],
        [(0, BEAT / 2, 62), (BAR / 2, BAR / 2 + BEAT / 2, 63)]
    );
    e.choose(clip, 0).unwrap();
    assert_eq!(
        played(&e, track)[..2],
        [(0, BEAT / 2, 60), (BAR / 2, BAR / 2 + BEAT / 2, 61)]
    );
    // The other half has gone on with the old ones.
    e.choose(right, 1).unwrap();
    assert_eq!(played(&e, track)[2], (4 * BAR, 4 * BAR + BEAT, 63));
    check(&e);
}

#[test]
fn a_copy_has_takes_of_its_own_and_an_alias_shares_them() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.play_in(track, None, &passes(0, &[60, 62, 64]));
    let first = e.takes_in(clip).takes[0].id;
    e.rename_take(Choice::Take(first), "Rough").unwrap();
    e.delete_take(Choice::Take(e.takes_in(clip).takes[1].id))
        .unwrap();
    let at = |start| ClipTarget { clip, track, start };
    let copy = e.copy_clips(&[at(2 * BAR)], false).unwrap()[0];
    let alias = e.copy_clips(&[at(4 * BAR)], true).unwrap()[0];
    let (folder, own) = (e.takes_in(clip), e.takes_in(copy));
    assert_eq!(names(&own), ["Rough", "Take 3"]);
    assert_eq!(names(&own), names(&folder));
    assert_eq!(e.takes_in(alias), folder);
    assert!(own.id != folder.id && own.takes[0].source != folder.takes[0].source);

    // Changes of one take reach the alias, and not the copy.
    e.add_notes(e.source_of(clip), &[note(BEAT, BEAT, 70)])
        .unwrap();
    assert_eq!(keys(&e, track), [64, 70, 64, 64, 70]);
    e.choose(alias, 0).unwrap();
    e.choose(copy, 0).unwrap();
    assert_eq!(keys(&e, track), [64, 70, 60, 60]);
    e.make_independent(&[alias]).unwrap();
    assert_ne!(e.takes_in(alias).id, folder.id);
    let part = e.duplicate_part(&[track], 0, BEAT, 8 * BAR).unwrap()[0];
    assert_eq!(names(&e.takes_in(part)), ["Rough", "Take 3"]);
    assert_ne!(e.takes_in(part).id, folder.id);
    assert_eq!(e.source_of(clip), folder.takes[1].source);
    check(&e);
}

#[test]
fn takes_of_notes_become_ordinary_regions_again() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.play_in(track, None, &passes(0, &[60, 62, 64]));
    let regions = e.unpack_takes(clip, false).unwrap();
    assert_eq!(regions.len(), 3);
    let shown = |id: &ClipId| {
        let clip = e.project().clip(*id).unwrap();
        assert!(clip.chosen.is_none());
        let notes = e.project().notes(clip.source);
        (clip.name.clone(), clip.muted, notes[0].key)
    };
    let expected = [
        ("Take 3", false, 64),
        ("Take 2", true, 62),
        ("Take 1", true, 60),
    ];
    let expected = expected.map(|(name, muted, key)| (name.to_owned(), muted, key));
    assert_eq!(regions.iter().map(shown).collect::<Vec<_>>(), expected);
    assert_eq!(keys(&e, track), [64]);
    e.undo(UndoScope::Edits).unwrap();
    e.choose(clip, 1).unwrap();
    assert_eq!(e.flatten_takes(&[clip]).unwrap(), [clip]);
    assert!(e.project().clip(clip).unwrap().chosen.is_none());
    assert_eq!(keys(&e, track), [62]);
    // A new folder does not have the old takes.
    e.play_in(track, Some(clip), &passes(0, &[70]));
    assert_eq!(e.takes_in(clip).takes.len(), 2);
    check(&e);
}

#[test]
fn what_takes_of_notes_cannot_do_says_so() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.play_in(track, None, &passes(0, &[60, 62]));
    let other = e.chords(track, BAR, BAR);
    let before = e.project().clone();
    assert!(e.new_comp(clip).is_err());
    assert!(e.comp(clip, &[]).is_err());
    assert!(e.unpack_takes(clip, true).is_err());
    assert!(e.pack_takes(&[clip, other]).is_err());
    assert!(e.join_clips(&[clip, other]).is_err());
    assert!(e.record_midi_takes(track, None, &[], Some(0)).is_err());
    assert_eq!(*e.project(), before);
    // The halves of a split are one again.
    let right = e.split_clips(&[clip], 2 * BEAT).unwrap()[0];
    assert_eq!(e.join_clips(&[clip, right]).unwrap(), clip);
    assert_eq!(e.takes_in(clip).takes.len(), 2);
}

#[test]
fn a_deleted_take_leaves_the_newest_one_to_play() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.play_in(track, None, &passes(0, &[60, 62, 64]));
    let folder = e.takes_in(clip);
    e.delete_take(Choice::Take(folder.takes[2].id)).unwrap();
    assert_eq!(e.chosen_name(clip), "Take 2");
    assert_eq!(keys(&e, track), [62]);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(keys(&e, track), [64]);
}

#[test]
fn choosing_a_take_leaves_a_pinned_version() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.play_in(track, None, &passes(0, &[60, 62]));
    let version = e.render(clip);
    e.pin_version(clip, version).unwrap();
    e.choose(clip, 0).unwrap();
    assert_eq!(e.project().clip(clip).unwrap().pinned, None);
    assert_eq!(keys(&e, track), [60]);
}

// ---- together ------------------------------------------------------------

#[test]
fn takes_that_two_people_play_at_once_go_into_one_folder() {
    for late in 0..2 {
        let mut band = Band::new(2);
        let track = band.editors[0].keys_track();
        let clip = band.editors[0].chords(track, 0, BAR);
        band.sync_all();
        band.editors[late].set_clock_correction(60_000);
        for (e, keys) in band.editors.iter_mut().zip([[60, 62], [70, 72]]) {
            e.play_in(track, Some(clip), &passes(0, &keys));
        }
        for i in 0..2 {
            band.sync(i);
            assert!(band.editors[i].settle_crossings().unwrap().is_empty());
        }
        band.sync_all();
        let [anna, ben] = &mut band.editors[..] else {
            panic!()
        };
        let folder = anna.takes_in(clip);
        assert_eq!(folder.takes.len(), 5);
        assert_eq!(anna.project().clips().count(), 1, "no region of its own");
        assert_eq!(keys(anna, track), [[62], [72]][late]);
        let by_ben = |take: &&crate::Take| take.author == ben.me();
        assert_eq!(folder.takes.iter().filter(by_ben).count(), 2);

        // Only who has played a take can delete it. The region was Anna's.
        let [first, .., last] = &folder.takes[..] else {
            panic!()
        };
        let theirs = if last.author == ben.me() { ben } else { anna };
        theirs.delete_take(Choice::Take(last.id)).unwrap();
        let ben = &mut band.editors[1];
        let error = ben.delete_take(Choice::Take(first.id)).unwrap_err();
        assert!(matches!(error, EditError::Locked { .. }), "{error}");
        band.sync_all();
        assert_eq!(band.editors[0].takes_in(clip).takes.len(), 4);
    }
}

#[test]
fn only_the_owner_of_the_instrument_says_which_take_it_plays() {
    let mut band = Band::new(2);
    let track = band.editors[0].synth_track("Serum");
    let clip = band.editors[0].play_in(track, None, &passes(0, &[60, 62]));
    band.sync_all();
    let ben = &mut band.editors[1];
    let error = ben.choose(clip, 0).unwrap_err();
    assert!(matches!(error, EditError::Locked { .. }), "{error}");
    let new = passes(0, &[64]);
    assert!(
        ben.record_midi_takes(track, Some(clip), &new, Some(0))
            .is_err()
    );
    assert_eq!(keys(ben, track), [62]);
    // On an instrument of his own, he has takes of his own.
    let own = ben.synth_track("Diva");
    let to = ClipTarget {
        clip,
        track: own,
        start: 0,
    };
    let copy = ben.copy_clips(&[to], false).unwrap()[0];
    ben.choose(copy, 0).unwrap();
    assert_eq!(keys(ben, own), [60]);
    assert_eq!(keys(ben, track), [62]);
}

#[test]
fn takes_are_chosen_deleted_and_played_at_the_same_time() {
    // What Ben does while Anna records.
    type Edit = fn(&mut Editor, TrackId, ClipId);
    let edits: [(&str, Edit); 9] = [
        ("choose", |e, _, clip| e.choose(clip, 0).unwrap()),
        ("delete the take", |e, _, clip| {
            let take = e.takes_in(clip).takes[1].id;
            e.delete_take(Choice::Take(take)).unwrap();
        }),
        ("rename", |e, _, clip| {
            let take = e.takes_in(clip).takes[1].id;
            e.rename_take(Choice::Take(take), "Good").unwrap();
        }),
        ("flatten", |e, _, clip| {
            drop(e.flatten_takes(&[clip]).unwrap())
        }),
        ("unpack", |e, _, clip| {
            drop(e.unpack_takes(clip, false).unwrap())
        }),
        ("split", |e, _, clip| {
            drop(e.split_clips(&[clip], 2 * BEAT).unwrap())
        }),
        ("delete the region", |e, _, clip| {
            e.delete_clips(&[clip]).unwrap()
        }),
        ("edit notes", |e, _, clip| {
            let source = e.source_of(clip);
            e.add_notes(source, &[note(BEAT, BEAT, 90)]).unwrap();
        }),
        ("make independent", |e, _, clip| {
            e.make_independent(&[clip]).unwrap()
        }),
    ];
    for (name, edit) in edits {
        for late in 0..2 {
            for first in 0..2 {
                let case = format!("{name}, late {late}, first {first}");
                let mut band = Band::new(2);
                let track = band.editors[1].keys_track();
                let clip = band.editors[1].play_in(track, None, &passes(0, &[60, 62]));
                band.sync_all();
                band.editors[late].set_clock_correction(60_000);
                band.editors[0].play_in(track, Some(clip), &passes(0, &[70, 72]));
                edit(&mut band.editors[1], track, clip);
                for _ in 0..4 {
                    for i in [first, 1 - first] {
                        band.sync(i);
                        band.editors[i].settle_crossings().unwrap();
                    }
                }
                band.sync_all();
                let e = &band.editors[0];
                // Everything that Anna has played can still be found.
                let regions: Vec<_> = e.project().clips().collect();
                let sources = regions.iter().flat_map(|clip| {
                    let folder = e.project().takes_of(clip);
                    let takes = folder.into_iter().flat_map(|folder| &folder.takes);
                    takes.map(|take| take.source).chain([clip.source])
                });
                let there: Vec<_> = sources
                    .flat_map(|source| e.project().notes(source).to_vec())
                    .map(|note| note.key)
                    .collect();
                assert!(there.contains(&72), "{case}: {there:?}");
                assert!(!keys(e, track).is_empty(), "{case}");
                // And nothing plays twice.
                let mut heard = played(e, track);
                let count = heard.len();
                heard.dedup();
                assert_eq!(heard.len(), count, "{case}: {heard:?}");
            }
        }
    }
}

// ---- Moss 0.2.8 ------------------------------------------------------------

#[test]
fn an_older_moss_finds_no_recording_in_a_take_of_notes() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.play_in(track, None, &passes(0, &[60, 62]));
    let folder = e.takes_in(clip);
    for take in &folder.takes {
        let record = e.document().record(take.id.0).unwrap();
        // It looks here, and shows an ordinary region if there is nothing.
        assert_eq!(record.object(Field::SOURCE), None);
        assert_eq!(record.object(Field::NOTES), Some(take.source.0));
    }
    // What that region plays there is what it plays here.
    for index in [0, 1] {
        e.choose(clip, index).unwrap();
        let written = e.document().record(clip.0).unwrap().object(Field::SOURCE);
        assert_eq!(written, Some(folder.takes[index].source.0));
        let edges = [Field::LEFT, Field::RIGHT].map(|f| e.document().value(clip.0, f).clone());
        assert_eq!(edges, [Value::Integer(0), Value::Integer(BAR)]);
    }
}

/// Gives a region other notes, as Moss 0.2.8 does: it knows nothing of its takes.
fn give_notes(e: &mut Editor, clip: ClipId, key: u8) {
    e.group("Convert Alias to Region Copy", |e| {
        let source = SourceId(e.new_id());
        let birth = crate::project::value::Birth::Midi {
            copied_from: None,
            signature: (4, 4),
        };
        e.put(source, Field::BIRTH, birth);
        e.put(source, Field::LENGTH, BAR);
        e.put_note(source, &note(0, BEAT, key))?;
        e.put(clip, Field::SOURCE, Value::Object(source.0));
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_region_that_an_older_moss_gave_other_notes_plays_them() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.play_in(track, None, &passes(0, &[60, 62]));
    let start = 2 * BAR;
    let alias = e.copy_clips(&[ClipTarget { clip, track, start }], true);
    let alias = alias.unwrap()[0];
    give_notes(&mut e, alias, 80);
    assert_eq!(keys(&e, track), [62, 80]);
    assert!(e.project().clip(alias).unwrap().chosen.is_none());
    assert_eq!(e.takes_in(clip).takes.len(), 2);
    // A copy of it is an ordinary region, too, and new takes do not go to the old ones.
    let start = 4 * BAR;
    let copy = e.copy_clips(
        &[ClipTarget {
            clip: alias,
            track,
            start,
        }],
        false,
    );
    let copy = copy.unwrap()[0];
    let written: Option<ObjectId> = e.document().record(copy.0).unwrap().object(Field::TAKE);
    assert_eq!(written, None);
    e.play_in(track, Some(alias), &passes(2 * BAR, &[90]));
    assert_eq!(names(&e.takes_in(alias)), ["Take 1", "Take 2"]);
    assert_ne!(e.takes_in(alias).id, e.takes_in(clip).id);
    assert_eq!(keys(&e, track), [62, 90, 80]);
    check(&e);
}

#[test]
fn a_shown_tick_is_not_lost_at_the_edge_of_a_take() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.chords(track, 0, BAR);
    let mut new = pass(0, BAR, &[]);
    new.notes = vec![note(BAR - TICKS_PER_SHOWN_TICK, TICKS_PER_SHOWN_TICK, 72)];
    e.play_in(track, Some(clip), &[new]);
    assert_eq!(keys(&e, track), [72]);
    let take = e.takes_in(clip).takes[1].id;
    assert_eq!(folder_of(take.0, e.document()), Some(e.takes_in(clip).id));
}

#[test]
fn takes_that_an_older_moss_has_pushed_aside_come_back() {
    // Ben has Moss 0.2.8. He has seen the takes or not when he gives the region other notes.
    for has_seen in [true, false] {
        let mut band = Band::new(3);
        let track = band.editors[0].keys_track();
        let clip = band.editors[0].chords(track, 0, BAR);
        band.sync_all();
        band.editors[1].set_clock_correction(60_000);
        let new = passes(0, &[70, 72]);
        band.editors[0].play_in(track, Some(clip), &new);
        if has_seen {
            band.sync_all();
        }
        give_notes(&mut band.editors[1], clip, 80);
        if has_seen {
            let ben = &mut band.editors[1];
            ben.rename_clips(&[clip], "Copy").unwrap();
            ben.move_clips(&[ClipTarget {
                clip,
                track,
                start: 2 * BAR,
            }])
            .unwrap();
        }
        let mut told = Vec::new();
        for _ in 0..3 {
            for i in [0, 1, 2] {
                band.sync(i);
                told.extend(band.editors[i].settle_crossings().unwrap());
            }
        }
        band.sync_all();
        let e = &band.editors[2];
        assert!(e.project().clip(clip).unwrap().chosen.is_none());
        let mut others = e.project().clips().filter(|c| c.id != clip);
        let kept = others.next().unwrap();
        assert!(
            others.next().is_none(),
            "only the one who has played them does it"
        );
        assert_eq!(names(&e.takes_in(kept.id)), ["Take 1", "Take 2", "Take 3"]);
        assert_eq!(e.chosen_name(kept.id), "Take 3");
        // What somebody has heard since is not doubled.
        assert_eq!(kept.muted, has_seen);
        if has_seen {
            assert_eq!((kept.start, kept.name.as_str()), (0, "Chords"));
        }
        assert!(keys(e, track).contains(&80));
        let [told] = &told[..] else {
            panic!("{told:?}")
        };
        assert_eq!(told.outcome, crate::Outcome::Recovered);
    }
}

fn visible_keys(e: &Editor) -> Vec<u8> {
    let p = e.project();
    p.clips()
        .flat_map(|c| {
            p.takes_of(c)
                .into_iter()
                .flat_map(|f| f.takes.iter().map(|t| t.source))
                .chain([c.source])
        })
        .flat_map(|s| p.notes(s).iter().map(|n| n.key).collect::<Vec<_>>())
        .collect()
}

fn settle_pair(band: &mut Band, first: usize) {
    for _ in 0..4 {
        for i in [first, 1 - first] {
            band.sync(i);
            band.editors[i].settle_crossings().unwrap();
        }
    }
    band.sync_all();
}

#[test]
fn notes_added_to_a_take_while_it_is_deleted_come_back() {
    let mut missing = Vec::new();
    for late in 0..2 {
        for first in 0..2 {
            for case in ["choose", "piano roll", "alias", "undo alias"] {
                let mut band = Band::new(2);
                let anna = &mut band.editors[0];
                let track = anna.keys_track();
                let clip = anna.play_in(track, None, &passes(0, &[60, 62]));
                let id = anna.takes_in(clip).takes[1].id;
                let to = ClipTarget {
                    clip,
                    track,
                    start: 2 * BAR,
                };
                if case == "undo alias" {
                    anna.copy_clips(&[to], true).unwrap();
                }
                if case == "choose" || case == "piano roll" {
                    anna.choose(clip, 0).unwrap();
                }
                band.sync_all();
                band.editors[late].set_clock_correction(60_000);
                let anna = &mut band.editors[0];
                if case == "undo alias" {
                    anna.undo(UndoScope::Edits).unwrap();
                }
                anna.delete_take(Choice::Take(id)).unwrap();
                let ben = &mut band.editors[1];
                if case == "choose" || case == "piano roll" {
                    ben.choose(clip, 1).unwrap();
                }
                let alias = (case == "alias").then(|| ben.copy_clips(&[to], true).unwrap()[0]);
                if case == "piano roll" {
                    ben.add_notes(ben.source_of(clip), &[note(BEAT, BEAT, 90)])
                        .unwrap();
                } else {
                    ben.record_midi(track, Some(clip), 0, BAR, &[note(BEAT, BEAT, 90)], &[])
                        .unwrap();
                }
                settle_pair(&mut band, first);
                if let Some(alias) = alias {
                    let e = &band.editors[0];
                    assert_eq!(
                        e.source_of(alias).0,
                        e.document()
                            .record(alias.0)
                            .unwrap()
                            .object(Field::SOURCE)
                            .unwrap()
                    );
                    assert!(keys(e, track).contains(&90));
                }
                if !visible_keys(&band.editors[0]).contains(&90) {
                    missing.push((late, first, case));
                }
            }
        }
    }
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn the_first_pass_in_somebody_elses_empty_region_belongs_to_the_player() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.keys_track();
    let clip = anna.add_midi_clip(track, 0, BAR, "").unwrap();
    band.sync_all();
    let ben = &mut band.editors[1];
    ben.play_in(track, Some(clip), &passes(0, &[60, 62]));
    let folder = ben.takes_in(clip);
    assert!(folder.takes[1..].iter().all(|take| take.author == ben.me()));
    let first = folder.takes[1].id;
    band.sync_all();
    assert!(band.editors[0].delete_take(Choice::Take(first)).is_err());
    band.editors[1].delete_take(Choice::Take(first)).unwrap();
}

#[test]
fn an_empty_take_is_not_filled_by_the_next_recording() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.play_in(track, None, &passes(0, &[60, 62]));
    let source = e.source_of(clip);
    e.delete_notes(source, &[e.project().notes(source)[0].id])
        .unwrap();
    e.play_in(track, Some(clip), &passes(0, &[70]));
    assert!(e.project().notes(source).is_empty());
    assert_eq!(e.takes_in(clip).takes.len(), 3);
}

#[test]
fn moving_removing_or_replacing_an_effect_updates_every_take() {
    for edit in ["move", "remove", "replace"] {
        let mut e = editor(0);
        let track = e.synth_track("Keys");
        let [a, _] = [0, 1].map(|_| {
            e.add_slot(track, plugin("Echo", false), None, None)
                .unwrap()
        });
        let clip = e.chords(track, 0, BAR);
        let kind = e.project().parameter_kind(a, 7).unwrap();
        e.add_controls(e.source_of(clip), &[control(BEAT, kind, 0.7)])
            .unwrap();
        e.play_in(track, Some(clip), &passes(0, &[60]));
        match edit {
            "move" => e.move_slot(a, track, 1).unwrap(),
            "remove" => e.remove_slot(a).unwrap(),
            _ => {
                e.replace_slot(a, plugin("Delay", false), None).unwrap();
            }
        }
        for take in e.takes_in(clip).takes {
            let controls = e.project().controls(take.source);
            if edit == "move" {
                assert_eq!(
                    e.project().resolve_parameter(track, controls[0].kind),
                    Some((a, 7))
                );
            } else {
                assert!(controls.is_empty());
            }
        }
    }
}

#[test]
fn a_split_and_stretch_cannot_hide_takes_recorded_before_another_split() {
    for late in 0..2 {
        for first in 0..2 {
            let mut band = Band::new(2);
            band.editors[late].set_clock_correction(60_000);
            let track = band.editors[0].keys_track();
            let clip = band.editors[0].play_in(track, None, &passes(0, &[50]));
            band.sync_all();
            band.editors[0].play_in(track, Some(clip), &passes(0, &[60]));
            band.sync_all();
            band.editors[0].play_in(track, Some(clip), &passes(0, &[70, 71]));
            for editor in &mut band.editors {
                editor.split_clips(&[clip], 2 * BEAT).unwrap();
            }
            band.editors[1].stretch_regions(&[clip], 0.5).unwrap();
            settle_pair(&mut band, first);
            let keys = visible_keys(&band.editors[0]);
            assert!(
                keys.contains(&70) && keys.contains(&71),
                "{late} {first} {keys:?}"
            );
        }
    }
}

#[test]
fn two_macs_keep_only_one_copy_of_the_folder_an_older_moss_replaced() {
    let mut band = Band::new(3);
    band.editors[2] = Editor::with_session(person(0), 102 << 40, Clock::fixed(1_000_000));
    let track = band.editors[0].keys_track();
    let clip = band.editors[0].play_in(track, None, &passes(0, &[60, 62]));
    band.sync_all();
    give_notes(&mut band.editors[1], clip, 80);
    band.sync_all();
    for i in [0, 2] {
        band.editors[i].settle_crossings().unwrap();
    }
    band.sync_all();
    assert_eq!(
        band.editors[0]
            .project()
            .clips()
            .filter(|c| c.muted)
            .count(),
        1
    );
}

#[test]
fn an_older_copy_left_after_deleting_the_original_does_not_recover_the_folder() {
    let mut band = Band::new(2);
    let track = band.editors[0].keys_track();
    let clip = band.editors[0].play_in(track, None, &passes(0, &[60, 62]));
    band.sync_all();
    let ben = &mut band.editors[1];
    let alias = ben
        .copy_clips(
            &[ClipTarget {
                clip,
                track,
                start: 2 * BAR,
            }],
            true,
        )
        .unwrap()[0];
    give_notes(ben, alias, 62);
    band.sync_all();
    band.editors[0].settle_crossings().unwrap();
    band.editors[1].delete_clips(&[clip]).unwrap();
    settle_pair(&mut band, 1);
    assert!(!visible_keys(&band.editors[0]).contains(&60));
}

#[test]
fn a_long_region_with_twelve_takes_and_its_undo_can_be_shared() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.add_midi_clip(track, 0, 128 * BAR, "").unwrap();
    let controls: Vec<_> = (0..25000)
        .map(|i| {
            control(
                i * BEAT / 50,
                ControlKind::Controller(1),
                (i % 100) as f32 / 100.,
            )
        })
        .collect();
    for part in controls.chunks(12500) {
        e.add_controls(e.source_of(clip), part).unwrap();
    }
    e.take_outgoing();
    e.group("Record", |e| {
        e.record_midi_takes(track, Some(clip), &passes(0, &[60; 12]), Some(11))
    })
    .unwrap();
    assert_eq!(e.takes_in(clip).takes.len(), 13);
    e.undo(UndoScope::Edits).unwrap();
    assert!(e.project().clip(clip).unwrap().chosen.is_none());
    e.redo(UndoScope::Edits).unwrap();
    assert_eq!(e.takes_in(clip).takes.len(), 13);
    check(&e);
    // A copy has takes of its own.
    let start = 200 * BAR;
    let to = [ClipTarget { clip, track, start }];
    let copy = e.copy_clips(&to, false).unwrap()[0];
    assert_eq!(e.takes_in(copy).takes.len(), 13);
    assert_eq!(e.undo_label(UndoScope::Edits), Some("Copy Region"));
    e.undo(UndoScope::Edits).unwrap();
    assert!(e.project().clip(copy).is_none());
    check(&e);
    let changes = e.take_outgoing();
    let sizes = changes.iter().map(|change| change.to_bytes().len());
    assert!(sizes.max().unwrap() <= 3584 * 1024);
    // The others see nothing until the takes are complete.
    let mut other = editor(1);
    for (number, change) in (1..).zip(changes) {
        other.receive([(number, change)]).unwrap();
        let clips = other.project().clips_on(track);
        for clip in clips.filter(|clip| clip.chosen.is_some()) {
            assert_eq!(other.takes_in(clip.id).takes.len(), 13);
        }
    }
}

#[test]
fn an_older_join_keeps_the_takes_even_when_the_last_player_is_away() {
    let mut band = Band::new(3);
    let track = band.editors[0].keys_track();
    let clip = band.editors[0].play_in(track, None, &passes(0, &[60, 62]));
    let other = band.editors[0].play_in(track, None, &passes(BAR, &[70]));
    band.sync_all();
    band.editors[2].play_in(track, Some(clip), &passes(0, &[64]));
    band.sync_all();
    old_join(&mut band.editors[1], &[clip, other]);
    settle_pair(&mut band, 1);
    assert!(visible_keys(&band.editors[0]).contains(&60));
}

#[test]
fn both_halves_play_the_same_take_if_the_one_they_played_is_deleted_during_the_cut() {
    for late in 0..2 {
        for first in 0..2 {
            let mut band = Band::new(2);
            band.editors[late].set_clock_correction(60_000);
            let anna = &mut band.editors[0];
            let track = anna.keys_track();
            let clip = anna.play_in(track, None, &passes(0, &[60, 62]));
            let newest = anna.takes_in(clip).takes[1].id;
            band.sync_all();
            band.editors[0].delete_take(Choice::Take(newest)).unwrap();
            band.editors[1].split_clips(&[clip], BAR / 2).unwrap();
            settle_pair(&mut band, first);
            let e = &band.editors[0];
            let halves: Vec<_> = e.project().clips_on(track).collect();
            assert_eq!(halves.len(), 2);
            for half in halves {
                assert_eq!(e.takes_in(half.id).takes.len(), 1, "{late} {first}");
                assert_eq!(e.project().notes(half.source)[0].key, 60);
            }
        }
    }
}

#[test]
fn takes_are_kept_if_somebody_makes_the_region_independent_meanwhile() {
    for late in 0..2 {
        for first in 0..2 {
            let mut band = Band::new(2);
            band.editors[late].set_clock_correction(60_000);
            let track = band.editors[0].keys_track();
            let clip = band.editors[0].play_in(track, None, &passes(0, &[50]));
            band.sync_all();
            band.editors[0].play_in(track, Some(clip), &passes(0, &[70, 71]));
            for editor in &mut band.editors {
                editor.make_independent(&[clip]).unwrap();
            }
            settle_pair(&mut band, first);
            let keys = visible_keys(&band.editors[0]);
            let is_there = [70, 71].iter().all(|key| keys.contains(key));
            assert!(is_there, "{late} {first} {keys:?}");
        }
    }
}

#[test]
fn the_notes_of_a_region_stay_if_somebody_undoes_the_first_recording_over_them() {
    for late in 0..2 {
        for first in 0..2 {
            let mut band = Band::new(2);
            band.editors[late].set_clock_correction(60_000);
            let track = band.editors[0].keys_track();
            let clip = band.editors[0].play_in(track, None, &passes(0, &[50]));
            band.sync_all();
            band.editors[0].play_in(track, Some(clip), &passes(0, &[70, 71]));
            band.editors[0].undo(UndoScope::Edits).unwrap();
            band.editors[1].play_in(track, Some(clip), &passes(0, &[90, 91]));
            settle_pair(&mut band, first);
            let keys = visible_keys(&band.editors[0]);
            let is_there = [50, 90, 91].iter().all(|key| keys.contains(key));
            assert!(is_there, "{late} {first} {keys:?}");
        }
    }
}

#[test]
fn a_deleted_selection_still_plays_its_written_notes_and_keeps_its_place() {
    for late in 0..2 {
        for first in 0..2 {
            let mut band = Band::new(2);
            let anna = &mut band.editors[0];
            let track = anna.keys_track();
            let clip = anna.play_in(track, None, &passes(0, &[60, 62]));
            let take = Choice::Take(anna.takes_in(clip).takes[0].id);
            let target = |clip, start| ClipTarget { clip, track, start };
            let alias = anna.copy_clips(&[target(clip, BAR)], true).unwrap()[0];
            band.sync_all();
            band.editors[late].set_clock_correction(60_000);
            band.editors[0].delete_take(take).unwrap();
            band.editors[1].choose(clip, 0).unwrap();
            settle_pair(&mut band, first);
            for e in &band.editors {
                assert_eq!(keys(e, track), [60, 62]);
                assert_eq!(names(&e.takes_in(clip)), ["Take 1", "Take 2"]);
                assert_eq!(names(&e.takes_in(alias)), ["Take 2"]);
                check(e);
            }
            let e = &mut band.editors[0];
            e.rename_take(take, "First").unwrap();
            assert_eq!(e.chosen_name(clip), "First");
            let copies = e
                .copy_clips(&[target(alias, 2 * BAR), target(clip, 3 * BAR)], false)
                .unwrap();
            assert_eq!(e.chosen_name(copies[1]), "First");
            assert_ne!(e.takes_in(copies[1]).id, e.takes_in(clip).id);
            let right = e.split_clips(&[clip], BAR / 2).unwrap()[0];
            assert_eq!(e.takes_in(right), e.takes_in(clip));
            e.flatten_takes(&[right]).unwrap();
            assert_eq!(e.source_of(right), e.source_of(clip));
            e.undo(UndoScope::Edits).unwrap();
            assert_eq!(e.unpack_takes(right, false).unwrap().len(), 2);
            e.undo(UndoScope::Edits).unwrap();
            e.delete_take(take).unwrap();
            for id in [clip, right] {
                assert_eq!(e.chosen_name(id), "Take 2");
            }
            e.undo(UndoScope::Edits).unwrap();
            e.choose(clip, 1).unwrap();
            e.choose_take(clip, take).unwrap();
            assert_eq!(e.chosen_name(clip), "First");
            check(e);
        }
    }
}

#[test]
fn a_deleted_selection_in_a_new_or_restored_alias_survives_another_recording() {
    for restored in [false, true] {
        let mut band = Band::new(2);
        let anna = &mut band.editors[0];
        let track = anna.keys_track();
        let clip = anna.play_in(track, None, &passes(0, &[60, 62]));
        let take = Choice::Take(anna.takes_in(clip).takes[1].id);
        let copy = |e: &mut Editor| {
            e.copy_clips(
                &[ClipTarget {
                    clip,
                    track,
                    start: BAR,
                }],
                true,
            )
            .unwrap()[0]
        };
        band.sync_all();
        let alias = copy(&mut band.editors[1]);
        if restored {
            band.editors[1].delete_clips(&[alias]).unwrap();
            band.sync_all();
        }
        band.editors[0].delete_take(take).unwrap();
        settle_pair(&mut band, 0);
        if restored {
            band.editors[1].undo(UndoScope::Edits).unwrap();
            settle_pair(&mut band, 1);
        }
        let e = &mut band.editors[1];
        assert_eq!(e.chosen_name(alias), "Take 2");
        e.play_in(track, Some(alias), &passes(BAR, &[70]));
        assert_eq!(names(&e.takes_in(alias)), ["Take 1", "Take 2", "Take 3"]);
        e.choose_take(alias, take).unwrap();
        assert_eq!(keys(e, track), [60, 62]);
        band.sync_all();
    }
}

#[test]
fn recording_into_an_empty_region_keeps_each_players_passes_apart() {
    for late in 0..2 {
        for first in 0..2 {
            for other in ["one", "two", "draw", "merge"] {
                let mut band = Band::new(2);
                let anna = &mut band.editors[0];
                let track = anna.keys_track();
                let clip = anna.add_midi_clip(track, 0, BAR, "").unwrap();
                let source = anna.source_of(clip);
                band.sync_all();
                band.editors[late].set_clock_correction(60_000);
                let count = if other == "two" { 2 } else { 1 };
                band.editors[0].play_in(track, Some(clip), &passes(0, &[60, 62][..count]));
                let ben = &mut band.editors[1];
                let notes = [note(0, BEAT, 70)];
                match other {
                    "draw" => {
                        ben.add_notes(source, &notes).unwrap();
                    }
                    "merge" => {
                        ben.record_midi(track, Some(clip), 0, BAR, &notes, &[])
                            .unwrap();
                    }
                    _ => {
                        ben.play_in(track, Some(clip), &passes(0, &[70, 72][..count]));
                    }
                }
                settle_pair(&mut band, first);
                for e in &band.editors {
                    let folder = e.takes_in(clip);
                    assert_eq!(folder.takes[0].source, source);
                    let keys = folder.takes.iter().map(|take| {
                        e.project()
                            .notes(take.source)
                            .iter()
                            .map(|n| n.key)
                            .collect::<Vec<_>>()
                    });
                    let mut keys: Vec<_> = keys.collect();
                    keys.sort();
                    let expected = match other {
                        "one" => vec![vec![], vec![60], vec![70]],
                        "two" => vec![vec![], vec![60], vec![62], vec![70], vec![72]],
                        _ => vec![vec![60], vec![70]],
                    };
                    assert_eq!(keys, expected);
                }
            }
        }
    }
}

fn two_passes_with_controls(count: Ticks) -> Vec<NewMidiTake> {
    let mut takes = passes(0, &[60, 62]);
    for take in &mut takes {
        take.end = 128 * BAR;
    }
    takes[0].controls = (0..count)
        .map(|i| control(i * 50, CUTOFF, (i % 100) as f32 / 100.))
        .collect();
    takes
}

#[test]
fn recording_into_an_empty_region_with_a_large_first_pass_and_its_undo_fit_on_the_server() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.add_midi_clip(track, 0, 128 * BAR, "").unwrap();
    let before = e.project().clip(clip).cloned();
    e.take_outgoing();
    e.play_in(track, Some(clip), &two_passes_with_controls(150_000));
    e.undo(UndoScope::Edits).unwrap();
    let sizes: Vec<_> = e
        .take_outgoing()
        .iter()
        .map(|c| c.to_bytes().len())
        .collect();
    assert!(sizes.iter().all(|size| *size < 4_194_304), "{sizes:?}");
    assert_eq!(e.project().clip(clip).cloned(), before);
    assert!(e.project().controls(e.source_of(clip)).is_empty());
}

#[test]
fn recording_takes_can_leave_the_region_playing_what_it_had_even_silence() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e
        .record_midi_takes(track, None, &passes(0, &[60]), None)
        .unwrap();
    assert!(keys(&e, track).is_empty());
    assert_eq!(e.chosen_name(clip), "Take 1");
    e.choose(clip, 1).unwrap();
    e.record_midi_takes(track, Some(clip), &passes(0, &[62]), None)
        .unwrap();
    assert_eq!(keys(&e, track), [60]);
    assert_eq!(names(&e.takes_in(clip)), ["Take 1", "Take 2", "Take 3"]);
}

#[test]
fn a_large_edit_that_would_still_be_too_large_gets_no_preparation_steps() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.add_midi_clip(track, 0, 128 * BAR, "").unwrap();
    e.take_outgoing();
    e.group("Record", |e| {
        e.add_controls(
            e.source_of(clip),
            &two_passes_with_controls(150_000)[0].controls,
        )?;
        e.record_midi_takes(track, Some(clip), &passes(0, &[60]), Some(0))
    })
    .unwrap();
    assert_eq!(e.take_outgoing().len(), 1);
}

fn blocked_by_ben(result: Result<String, EditError>) {
    assert!(
        matches!(&result, Err(EditError::UndoBlocked{who,..}) if who=="Ben"),
        "{result:?}"
    );
}

#[test]
fn undo_of_a_recording_checks_bens_later_notes_even_in_prepared_sources() {
    for (count, edited) in [(150_000, true), (3, true), (150_000, false), (3, false)] {
        let mut band = Band::new(2);
        let anna = &mut band.editors[0];
        let track = anna.keys_track();
        let clip = anna.play_in(track, None, &two_passes_with_controls(count));
        if !edited {
            let before = anna.project().clone();
            anna.undo(UndoScope::Edits).unwrap();
            anna.redo(UndoScope::Edits).unwrap();
            assert_eq!(*anna.project(), before);
            continue;
        }
        band.sync_all();
        let ben = &mut band.editors[1];
        ben.add_notes(ben.source_of(clip), &[note(BEAT, BEAT, 90)])
            .unwrap();
        band.sync_all();
        blocked_by_ben(band.editors[0].undo(UndoScope::Edits));
        assert_eq!(keys(&band.editors[0], track), [62, 90]);
    }
}

#[test]
fn undo_of_a_recording_can_leave_bens_notes_in_a_surviving_alias() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.keys_track();
    let clip = anna.play_in(track, None, &two_passes_with_controls(150_000));
    band.sync_all();
    let ben = &mut band.editors[1];
    let alias = ben
        .copy_clips(
            &[ClipTarget {
                clip,
                track,
                start: 128 * BAR,
            }],
            true,
        )
        .unwrap()[0];
    ben.flatten_takes(&[alias]).unwrap();
    ben.add_notes(ben.source_of(clip), &[note(BEAT, BEAT, 90)])
        .unwrap();
    band.sync_all();
    band.editors[0].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    assert_eq!(keys(&band.editors[1], track), [62, 90]);
}

fn redo_that_hides_a_take(flatten: bool) {
    for edit in ["none", "note", "control", "alias", "other half"] {
        let mut band = Band::new(2);
        let anna = &mut band.editors[0];
        let track = anna.keys_track();
        let clip = anna.play_in(track, None, &passes(0, &[60, 62]));
        let take = anna.takes_in(clip).takes[usize::from(!flatten)].clone();
        if flatten {
            anna.flatten_takes(&[clip]).unwrap();
        } else {
            anna.delete_take(Choice::Take(take.id)).unwrap();
        }
        anna.undo(UndoScope::Edits).unwrap();
        band.sync_all();
        let ben = &mut band.editors[1];
        if matches!(edit, "alias" | "other half") {
            let alias = ben
                .copy_clips(
                    &[ClipTarget {
                        clip,
                        track,
                        start: BAR,
                    }],
                    true,
                )
                .unwrap()[0];
            if !flatten {
                ben.flatten_takes(&[alias]).unwrap();
            }
            if edit == "other half" {
                ben.trim_left(&[(alias, BAR + 2 * BEAT)]).unwrap();
            }
        }
        match edit {
            "none" => {}
            "control" => {
                ben.add_controls(take.source, &[control(BEAT, PEDAL, 1.)])
                    .unwrap();
            }
            _ => {
                ben.add_notes(take.source, &[note(BEAT, BEAT, 90)]).unwrap();
            }
        }
        band.sync_all();
        let result = band.editors[0].redo(UndoScope::Edits);
        if matches!(edit, "none" | "alias") {
            result.unwrap();
        } else {
            blocked_by_ben(result);
        }
        band.sync_all();
    }
}

#[test]
fn redo_of_delete_take_checks_bens_later_notes_and_controls() {
    redo_that_hides_a_take(false);
}

#[test]
fn redo_of_flatten_checks_bens_later_notes_and_controls_in_the_other_take() {
    redo_that_hides_a_take(true);
}

fn old_join(e: &mut Editor, ids: &[ClipId]) -> ClipId {
    let clips: Vec<_> = ids
        .iter()
        .map(|id| e.project().clip(*id).unwrap().clone())
        .collect();
    e.group("Join Regions", |e| e.join_midi_clips(&clips))
        .unwrap()
}

#[test]
fn an_older_join_keeps_every_lost_region_in_its_own_place() {
    for folders in [vec![0], vec![1], vec![2], vec![0, 2]] {
        for first in 0..2 {
            let mut band = Band::new(2);
            let anna = &mut band.editors[0];
            let track = anna.keys_track();
            let ids = [0, 1, 2].map(|i| {
                let start = i * BAR;
                let keys = if folders.contains(&i) {
                    vec![60 + i as u8, 70 + i as u8]
                } else {
                    vec![50]
                };
                anna.play_in(track, None, &passes(start, &keys))
            });
            band.sync_all();
            let joined = old_join(&mut band.editors[1], &ids);
            settle_pair(&mut band, first);
            for e in &band.editors {
                assert!(e.project().clip(joined).is_some());
                let mut places: Vec<_> = e
                    .project()
                    .clips()
                    .filter(|c| c.muted)
                    .map(|c| {
                        assert_eq!(e.chosen_name(c.id), "Take 2");
                        assert_eq!(e.takes_in(c.id).takes.len(), 2);
                        c.start / BAR
                    })
                    .collect();
                places.sort();
                assert_eq!(places, folders);
            }
        }
    }
}

#[test]
fn an_older_join_of_two_halves_keeps_both_windows_of_the_folder() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.keys_track();
    let clip = anna.play_in(track, None, &passes(0, &[60, 62]));
    let right = anna.split_clips(&[clip], BAR / 2).unwrap()[0];
    anna.choose(right, 0).unwrap();
    band.sync_all();
    old_join(&mut band.editors[1], &[clip, right]);
    settle_pair(&mut band, 0);
    let e = &band.editors[0];
    let mut windows: Vec<_> = e
        .project()
        .clips()
        .filter(|c| c.muted)
        .map(|c| (c.source_start, c.source_end))
        .collect();
    windows.sort();
    assert_eq!(windows, [(0, BAR / 2), (BAR / 2, BAR)]);
}

fn two_macs_after_an_older_moss_replaces_the_notes() -> (Band, TrackId, ClipId) {
    let mut band = Band::new(3);
    band.editors[2] = Editor::with_session(person(0), 102 << 40, Clock::fixed(1_000_000));
    let track = band.editors[0].keys_track();
    let clip = band.editors[0].play_in(track, None, &passes(0, &[60, 62]));
    band.sync_all();
    give_notes(&mut band.editors[1], clip, 80);
    band.sync_all();
    (band, track, clip)
}

#[test]
fn a_delayed_rescue_cannot_undo_a_deletion_or_an_edit_on_another_mac() {
    for delete in [true, false] {
        for first in [0, 2] {
            let (mut band, track, clip) = two_macs_after_an_older_moss_replaces_the_notes();
            let a = &mut band.editors[0];
            assert_eq!(a.settle_crossings().unwrap().len(), 1);
            let kept = a.project().clips().find(|c| c.muted).unwrap().id;
            if delete {
                a.delete_clips(&[kept]).unwrap();
            } else {
                a.rename_clips(&[kept], "Solo").unwrap();
                a.move_clips(&[ClipTarget {
                    clip: kept,
                    track,
                    start: BAR,
                }])
                .unwrap();
                a.mute_clips(&[kept], false).unwrap();
            }
            if first == 0 {
                band.sync(0);
            }
            band.editors[2].set_clock_correction(60_000);
            assert_eq!(band.editors[2].settle_crossings().unwrap().len(), 1);
            band.sync(first);
            band.sync_all();
            for e in &mut band.editors {
                e.settle_crossings().unwrap();
                assert!(e.project().clip(clip).is_some());
                if delete {
                    assert!(e.project().clip(kept).is_none());
                } else {
                    let kept = e.project().clip(kept).unwrap();
                    assert_eq!(
                        (kept.start, kept.name.as_str(), kept.muted),
                        (BAR, "Solo", false)
                    );
                }
            }
            band.sync_all();
        }
    }
}

#[test]
fn an_older_copy_and_deletion_cannot_move_or_repeat_a_rescue() {
    for first in [0, 2] {
        let (mut band, track, clip) = two_macs_after_an_older_moss_replaces_the_notes();
        band.editors[0].settle_crossings().unwrap();
        let ben = &mut band.editors[1];
        ben.copy_clips(
            &[ClipTarget {
                clip,
                track,
                start: 2 * BAR,
            }],
            true,
        )
        .unwrap();
        ben.delete_clips(&[clip]).unwrap();
        band.sync(1);
        band.sync(2);
        band.editors[2].settle_crossings().unwrap();
        band.sync(first);
        band.sync_all();
        for e in &mut band.editors {
            e.settle_crossings().unwrap();
            let places: Vec<_> = e
                .project()
                .clips()
                .filter(|c| c.muted)
                .map(|c| c.start)
                .collect();
            assert_eq!(places, [0]);
        }
        band.sync_all();
    }
}
#[test]
fn deleting_the_last_alias_on_purpose_never_rescues_an_older_copy() {
    for batch in [true, false] {
        for copy in [true, false] {
            let mut band = Band::new(2);
            let anna = &mut band.editors[0];
            let track = anna.keys_track();
            let clip = anna.play_in(track, None, &passes(0, &[60, 62]));
            let target = ClipTarget {
                clip,
                track,
                start: BAR,
            };
            let alias = anna.copy_clips(&[target], true).unwrap()[0];
            band.sync_all();
            if copy {
                let ben = &mut band.editors[1];
                let other = ben
                    .copy_clips(
                        &[ClipTarget {
                            start: 2 * BAR,
                            ..target
                        }],
                        true,
                    )
                    .unwrap()[0];
                give_notes(ben, other, 62);
                band.sync_all();
                if !batch {
                    band.editors[0].settle_crossings().unwrap();
                }
            }
            band.editors[0].delete_clips(&[clip, alias]).unwrap();
            settle_pair(&mut band, 0);
            assert_eq!(band.editors[0].project().clips().count(), usize::from(copy));
        }
    }
}

#[test]
fn a_rescue_survives_reopening_and_does_not_take_back_the_edit() {
    let scratch = crate::tests::project_folder::Scratch::new("midi-takes");
    let path = scratch.project();
    let mut band = Band::new(2);
    band.editors[0] = Editor::create(&path, person(0)).unwrap();
    let track = band.editors[0].keys_track();
    let clip = band.editors[0].play_in(track, None, &passes(0, &[60, 62]));
    band.sync_all();
    give_notes(&mut band.editors[1], clip, 80);
    band.sync_all();
    let loss = band.server.last().unwrap().id;
    settle_pair(&mut band, 0);
    let kept = band.server.last().unwrap();
    assert_eq!(kept.kind, crate::ChangeKind::Automatic);
    assert!(kept.id.is_behind(loss));
    assert!(!kept.writes.iter().any(|w| w.field == Field::DELETED));
    let doc = band.editors[0].document().clone();
    drop(std::mem::replace(&mut band.editors[0], editor(0)));
    let (mut anna, repaired) = Editor::open(&path, person(0)).unwrap();
    assert!(repaired.is_none());
    assert_eq!(anna.document(), &doc);
    assert!(anna.settle_crossings().unwrap().is_empty());
    assert!(!anna.history.taken_back.contains_key(&loss));
    band.editors[0] = anna;
    band.editors[1].undo(UndoScope::Edits).unwrap();
    settle_pair(&mut band, 1);
    assert_eq!(keys(&band.editors[0], track), [62]);
}

#[test]
fn stretching_a_folder_leaves_an_ordinary_alias_of_either_take_alone() {
    for selected in [false, true] {
        let mut e = editor(0);
        let track = e.keys_track();
        let clip = e.play_in(track, None, &[pass(0, BAR, &[(BEAT, 60)])]);
        let alias = e
            .copy_clips(
                &[ClipTarget {
                    clip,
                    track,
                    start: BAR,
                }],
                true,
            )
            .unwrap()[0];
        e.play_in(track, Some(clip), &[pass(0, BAR, &[(BEAT, 62)])]);
        if selected {
            e.choose(clip, 0).unwrap();
        }
        let source = e.source_of(alias);
        e.stretch_regions(&[clip], 0.5).unwrap();
        assert_eq!(played(&e, track)[1], (BAR + BEAT, BAR + 2 * BEAT, 60));
        assert_eq!(e.source_of(alias), source);
        for take in e.takes_in(clip).takes {
            let notes = e.project().notes(take.source);
            assert_eq!((notes[0].start, notes[0].length), (BEAT / 2, BEAT / 2));
        }
        check(&e);
    }
}

#[test]
fn stretching_a_folder_leaves_a_take_shared_with_another_folder_alone() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.play_in(track, None, &passes(0, &[60, 62]));
    let alias = e
        .copy_clips(
            &[ClipTarget {
                clip,
                track,
                start: BAR,
            }],
            true,
        )
        .unwrap()[0];
    e.flatten_takes(&[alias]).unwrap();
    e.play_in(track, Some(alias), &passes(BAR, &[70]));
    e.choose(clip, 0).unwrap();
    let source = e.takes_in(clip).takes[1].source;
    assert_eq!(e.takes_in(alias).takes[0].source, source);
    e.stretch_regions(&[alias], 0.5).unwrap();
    assert_eq!(e.project().notes(source)[0].length, BEAT);
    assert_eq!(
        e.project().notes(e.takes_in(alias).takes[0].source)[0].length,
        BEAT / 2
    );
    check(&e);
}

#[test]
fn pasted_halves_of_a_midi_folder_share_all_takes_but_choose_independently() {
    let mut e = editor(0);
    let track = e.keys_track();
    let left = e.play_in(track, None, &passes(0, &[60, 62]));
    let right = e.split_clips(&[left], BAR / 2).unwrap()[0];
    e.choose(right, 0).unwrap();
    let saved = [left, right].map(|id| {
        let clip = e.project().clip(id).unwrap();
        (clip.clone(), e.project().saved_midi_takes(clip))
    });
    e.delete_clips(&[left, right]).unwrap();
    let mut copies = crate::NoteCopies::default();
    let ids = saved.map(|(clip, takes)| {
        e.paste_midi_takes(&clip, &takes, &mut copies, track, clip.start + BAR)
            .unwrap()
    });
    assert_eq!(e.takes_in(ids[0]), e.takes_in(ids[1]));
    assert_eq!(e.chosen_name(ids[0]), "Take 2");
    assert_eq!(e.chosen_name(ids[1]), "Take 1");
    e.choose(ids[1], 1).unwrap();
    e.join_clips(&ids).unwrap();
    check(&e);
}

#[test]
fn undo_of_an_independent_copy_checks_later_notes_with_or_without_takes() {
    for keys in [&[60][..], &[60, 62][..]] {
        let mut band = Band::new(2);
        let anna = &mut band.editors[0];
        let track = anna.keys_track();
        let clip = anna.play_in(track, None, &passes(0, keys));
        anna.make_independent(&[clip]).unwrap();
        band.sync_all();
        let ben = &mut band.editors[1];
        ben.add_notes(ben.source_of(clip), &[note(BEAT, BEAT, 90)])
            .unwrap();
        band.sync_all();
        blocked_by_ben(band.editors[0].undo(UndoScope::Edits));
    }
}

#[test]
fn takes_that_were_shown_again_and_deleted_on_purpose_stay_away_on_a_new_mac() {
    let mut band = Band::new(3);
    let track = band.editors[0].keys_track();
    let clip = band.editors[0].play_in(track, None, &passes(0, &[60, 62]));
    band.sync_all();
    // Anna has just made an alias when an older Moss gives the region other notes.
    let start = BAR;
    let alias = ClipTarget { clip, track, start };
    let alias = band.editors[0].copy_clips(&[alias], true).unwrap()[0];
    give_notes(&mut band.editors[1], clip, 80);
    settle_pair(&mut band, 1);
    let count = |e: &Editor| e.project().clips().count();
    assert_eq!(count(&band.editors[0]), 2);
    band.editors[0].delete_clips(&[alias]).unwrap();
    settle_pair(&mut band, 0);
    assert_eq!(count(&band.editors[0]), 1);
    // Her other Mac gets everything at once.
    band.editors[2] = Editor::with_session(person(0), 102 << 40, Clock::fixed(1_000_000));
    band.sync(2);
    assert!(band.editors[2].settle_crossings().unwrap().is_empty());
    assert_eq!(count(&band.editors[2]), 1);
}

#[test]
fn a_copy_of_a_region_with_a_deleted_take_has_it_like_every_other_one() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.keys_track();
    let clip = anna.play_in(track, None, &passes(0, &[60, 62, 64]));
    let at = |clip, start| ClipTarget { clip, track, start };
    let alias = anna.copy_clips(&[at(clip, BAR)], true).unwrap()[0];
    let take = Choice::Take(anna.takes_in(clip).takes[0].id);
    band.sync_all();
    band.editors[0].delete_take(take).unwrap();
    band.editors[1].choose(clip, 0).unwrap();
    settle_pair(&mut band, 0);
    let e = &mut band.editors[1];
    assert_eq!(names(&e.takes_in(alias)), ["Take 2", "Take 3"]);
    let copied = [at(alias, 2 * BAR), at(clip, 3 * BAR)];
    let copies = e.copy_clips(&copied, false).unwrap();
    for (copy, name) in copies.iter().zip(["Take 3", "Take 1"]) {
        assert_eq!(e.chosen_name(*copy), name);
        let folder = e.takes_in(*copy);
        let mut names = names(&folder);
        names.sort_unstable();
        assert_eq!(names, ["Take 1", "Take 2", "Take 3"]);
    }
    check(e);
}

#[test]
fn undo_asks_only_for_notes_that_nobody_could_reach_afterwards() {
    // Ben writes into a region that Anna has recorded, and then its track goes for a while.
    let mut band = Band::new(2);
    let track = band.editors[0].keys_track();
    let clip = band.editors[0].play_in(track, None, &passes(0, &[60]));
    band.sync_all();
    let ben = &mut band.editors[1];
    ben.add_notes(ben.source_of(clip), &[note(BEAT, BEAT, 90)])
        .unwrap();
    band.sync_all();
    let anna = &mut band.editors[0];
    let recorded = anna.next_undo(UndoScope::Edits).unwrap();
    anna.delete_tracks(&[track]).unwrap();
    blocked_by_ben(anna.undo_changes(&[recorded]).map(|_| String::new()));
}

#[test]
fn two_people_bring_back_takes_of_theirs_at_the_same_time() {
    let mut band = Band::new(3);
    let track = band.editors[0].keys_track();
    let mut clips = Vec::new();
    for (i, start) in [(0, 0), (2, BAR)] {
        let clip = band.editors[i].play_in(track, None, &passes(start, &[60, 62]));
        clips.push(clip);
        band.sync_all();
    }
    old_join(&mut band.editors[1], &clips);
    band.sync_all();
    // Each of them has played one of the two folders.
    for i in [0, 2] {
        assert_eq!(band.editors[i].settle_crossings().unwrap().len(), 1);
    }
    band.sync_all();
    let kept = band.editors[0].project().clips().filter(|clip| clip.muted);
    let mut kept: Vec<_> = kept.map(|clip| clip.start).collect();
    kept.sort_unstable();
    assert_eq!(kept, [0, BAR]);
}

#[test]
fn takes_that_only_an_edit_on_its_way_shows_come_back_if_that_loses() {
    let mut band = Band::new(3);
    let anna = &mut band.editors[0];
    let track = anna.keys_track();
    let clip = anna.play_in(track, None, &passes(0, &[60, 62]));
    let start = BAR;
    let alias = ClipTarget { clip, track, start };
    let alias = anna.copy_clips(&[alias], true).unwrap()[0];
    band.sync_all();
    // Anna and Cleo both delete the alias, and an older Moss gives the region other notes.
    band.editors[2].set_clock_correction(120_000);
    band.editors[2].delete_clips(&[alias]).unwrap();
    band.editors[0].delete_clips(&[alias]).unwrap();
    band.sync(0);
    band.sync(1);
    give_notes(&mut band.editors[1], clip, 80);
    band.sync(1);
    band.sync(0);
    // Anna brings the alias back, but Cleo's deletion is the last word.
    let anna = &mut band.editors[0];
    anna.set_clock_correction(60_000);
    anna.undo(UndoScope::Edits).unwrap();
    assert!(anna.settle_crossings().unwrap().is_empty());
    assert_eq!(anna.chosen_name(alias), "Take 2");
    band.sync(2);
    settle_pair(&mut band, 0);
    let e = &band.editors[0];
    assert_eq!(keys(e, track), [80]);
    let kept = e.project().clips().find(|clip| clip.muted).unwrap();
    assert_eq!(names(&e.takes_in(kept.id)), ["Take 1", "Take 2"]);
}
