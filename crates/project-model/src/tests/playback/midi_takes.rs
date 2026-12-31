//! Take folders of notes: every pass of a recording is a take, and one of them plays.

use super::*;
use crate::project::takes::folder_of;
use crate::{
    Choice, EditError, Field, NewMidiTake, SourceId, TICKS_PER_SHOWN_TICK, TakeFolder, UndoScope,
    Value,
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
        ..Default::default()
    }
}

/// A bar for each key.
fn passes(start: Ticks, keys: &[u8]) -> Vec<NewMidiTake> {
    let keys = keys.iter();
    keys.map(|&key| pass(start, start + BAR, &[(start, key)]))
        .collect()
}

fn control(tick: Ticks, kind: ControlKind, amount: f32) -> NewControl {
    NewControl::new(tick, kind, amount)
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

    pub(super) fn choose(&mut self, clip: ClipId, index: usize) -> Result<(), EditError> {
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

#[test]
fn a_take_holds_its_notes_and_the_region_names_the_source_it_plays() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.play_in(track, None, &passes(0, &[60, 62]));
    let folder = e.takes_in(clip);
    for take in &folder.takes {
        let record = e.document().record(take.id.0).unwrap();
        assert_eq!(record.object(Field::SOURCE), None);
        assert_eq!(record.object(Field::NOTES), Some(take.source.0));
    }
    for index in [0, 1] {
        e.choose(clip, index).unwrap();
        let written = e.document().record(clip.0).unwrap().object(Field::SOURCE);
        assert_eq!(written, Some(folder.takes[index].source.0));
        let edges = [Field::LEFT, Field::RIGHT].map(|f| e.document().value(clip.0, f).clone());
        assert_eq!(edges, [Value::Integer(0), Value::Integer(BAR)]);
    }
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

fn settle_pair(band: &mut Band, first: usize) -> Vec<crate::Outcome> {
    let mut told = Vec::new();
    for _ in 0..4 {
        for i in [first, 1 - first] {
            band.sync(i);
            let met = band.editors[i].settle_crossings().unwrap();
            if i == 1 {
                told.extend(met.into_iter().map(|m| m.outcome));
            }
        }
    }
    band.sync_all();
    told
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
    assert!(matches!(
        e.stretch_regions(&[clip], 0.5),
        Err(EditError::Impossible(_))
    ));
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
    for step in changes
        .iter()
        .filter(|c| c.kind == crate::ChangeKind::Automatic)
    {
        assert!(step.writes.iter().all(|w| w.field != Field::NOTES));
        assert_eq!(step.to_bytes()[0], 4);
    }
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
            for flatten in [false, true] {
                let mut band = Band::new(2);
                band.editors[late].set_clock_correction(60_000);
                let track = band.editors[0].keys_track();
                let clip = band.editors[0].play_in(track, None, &passes(0, &[50]));
                band.sync_all();
                let anna = &mut band.editors[0];
                anna.play_in(track, Some(clip), &passes(0, &[70, 71]));
                if flatten {
                    anna.flatten_takes(&[clip]).unwrap();
                }
                band.editors[1].make_independent(&[clip]).unwrap();
                settle_pair(&mut band, first);
                let heard = keys(&band.editors[0], track);
                let new: Vec<_> = heard.iter().filter(|key| **key >= 70).collect();
                assert_eq!(new, [&71], "{late} {first} {flatten} {heard:?}");
                let there = visible_keys(&band.editors[0]);
                assert!(flatten || there.contains(&70), "{late} {first} {there:?}");
            }
        }
    }
}

#[test]
fn flattening_keeps_the_take_that_plays_while_somebody_records_another() {
    for late in 0..2 {
        for first in 0..2 {
            for unpack in [false, true] {
                let mut band = Band::new(2);
                let track = band.editors[0].keys_track();
                let clip = band.editors[0].play_in(track, None, &passes(0, &[60, 62]));
                settle_pair(&mut band, 0);
                band.editors[late].set_clock_correction(60_000);
                band.editors[0].play_in(track, Some(clip), &passes(0, &[70]));
                let ben = &mut band.editors[1];
                match unpack {
                    true => drop(ben.unpack_takes(clip, false).unwrap()),
                    false => drop(ben.flatten_takes(&[clip]).unwrap()),
                }
                settle_pair(&mut band, first);
                let keys = visible_keys(&band.editors[0]);
                let is_there = [62, 70].iter().all(|key| keys.contains(key));
                assert!(is_there, "{late} {first} {unpack} {keys:?}");
            }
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
    let mut changes = e.take_outgoing();
    assert!(changes.len() > 2);
    assert!(changes.iter().all(|step| step.to_bytes()[0] == 4));
    e.undo(UndoScope::Edits).unwrap();
    changes.extend(e.take_outgoing());
    let sizes: Vec<_> = changes.iter().map(|c| c.to_bytes().len()).collect();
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
fn going_back_leaves_a_recording_alone_that_is_still_on_its_way() {
    let mut e = editor(0);
    let mut other = editor(1);
    let track = e.keys_track();
    let sent: Vec<_> = (1..).zip(e.take_outgoing()).collect();
    let before = sent[sent.len() - 1].1.id;
    let first = sent.len() as u64 + 1;
    other.receive(sent).unwrap();
    let clip = e.play_in(track, None, &two_passes_with_controls(150_000));
    let mut changes = e.take_outgoing();
    for step in &mut changes {
        step.label = "Préparer".into();
    }
    let mut parts = (first..).zip(changes);
    let part = parts.next().unwrap();
    let between = part.1.id;
    other.receive([part, parts.next().unwrap()]).unwrap();
    other.go_back_to(between).unwrap();
    other.go_back_to(before).unwrap();
    other.receive(parts).unwrap();
    assert_eq!(keys(&other, track), [62]);
    let first = other.takes_in(clip).takes[0].source;
    assert_eq!(other.project().notes(first).len(), 1);
    assert_eq!(other.project().controls(first).len(), 150_000);
    // Going back over all of it takes it back.
    other.go_back_to(before).unwrap();
    assert_eq!(other.project().clips().count(), 0);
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
fn an_older_reader_stops_at_the_first_take_of_notes() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.play_in(track, None, &passes(0, &[60]));
    e.take_outgoing();
    e.record_midi(track, Some(clip), 0, BAR, &[note(0, BEAT, 62)], &[])
        .unwrap();
    e.play_in(track, Some(clip), &passes(0, &[64]));
    let changes = e.take_outgoing();
    let read = |bytes: &[u8]| match bytes[0] {
        1..=3 => crate::Change::from_bytes(bytes),
        _ => Err(crate::ChangeError::TooNew),
    };
    let [merge, take] = changes.as_slice() else {
        panic!()
    };
    assert_eq!(merge.to_bytes()[0], 1);
    assert_eq!(read(&merge.to_bytes()).as_ref(), Ok(merge));
    assert_eq!(take.to_bytes()[0], 4);
    assert_eq!(read(&take.to_bytes()), Err(crate::ChangeError::TooNew));
    assert_eq!(
        crate::Change::from_bytes(&take.to_bytes()).as_ref(),
        Ok(take)
    );
}

#[test]
fn a_blind_edit_of_a_region_cannot_hide_what_somebody_is_recording() {
    for late in 0..2 {
        for first in 0..2 {
            for edit in ["source", "join", "stretch"] {
                let mut band = Band::new(2);
                let anna = &mut band.editors[0];
                let track = anna.keys_track();
                let clip = anna.play_in(track, None, &passes(0, &[60]));
                let other = anna.play_in(track, None, &passes(BAR, &[62]));
                band.sync_all();
                band.editors[late].set_clock_correction(60_000);
                band.editors[0].play_in(track, Some(clip), &passes(0, &[70, 72]));
                let ben = &mut band.editors[1];
                match edit {
                    "source" => {
                        // An offline copy in 0.2.8 says nothing about TAKE.
                        let source = ben.source_of(other);
                        ben.group("Convert Alias to Region Copy", |e| {
                            e.put(clip, Field::SOURCE, Value::Object(source.0));
                            Ok(())
                        })
                        .unwrap();
                    }
                    "join" => {
                        ben.join_clips(&[clip, other]).unwrap();
                    }
                    _ => ben.stretch_regions(&[clip], 0.5).unwrap(),
                }
                settle_pair(&mut band, first);
                let keys = visible_keys(&band.editors[0]);
                assert!(
                    keys.contains(&70) && keys.contains(&72),
                    "{edit} {late} {first} {keys:?}"
                );
            }
        }
    }
}

#[test]
fn simultaneous_recordings_keep_both_originals_if_their_notes_differ() {
    for late in 0..2 {
        for first in 0..2 {
            let mut band = Band::new(2);
            let anna = &mut band.editors[0];
            let track = anna.keys_track();
            let clip = anna.play_in(track, None, &passes(0, &[60]));
            let to = ClipTarget {
                clip,
                track,
                start: 2 * BAR,
            };
            let alias = anna.copy_clips(&[to], true).unwrap()[0];
            band.sync_all();
            band.editors[late].set_clock_correction(60_000);
            let ben = &mut band.editors[1];
            ben.make_independent(&[alias]).unwrap();
            ben.add_notes(ben.source_of(alias), &[note(BEAT, BEAT, 90)])
                .unwrap();
            ben.play_in(track, Some(alias), &passes(to.start, &[91]));
            band.editors[0].play_in(track, Some(alias), &passes(to.start, &[70]));
            settle_pair(&mut band, first);
            let e = &band.editors[0];
            let folder = e.takes_in(alias);
            let keys = visible_keys(e);
            assert!(
                [60, 70, 90, 91].iter().all(|k| keys.contains(k)),
                "{keys:?}"
            );
            assert_eq!(folder.takes.len(), 4);
        }
    }
}

#[test]
fn a_longer_take_leaves_an_alias_of_the_original_as_long_as_it_was() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.play_in(track, None, &passes(0, &[60]));
    let to = ClipTarget {
        clip,
        track,
        start: 4 * BAR,
    };
    let alias = e.copy_clips(&[to], true).unwrap()[0];
    let before = e.project().clip(alias).cloned();
    e.play_in(track, Some(clip), &[pass(0, 2 * BAR, &[(0, 61)])]);
    assert_eq!(e.project().clip(clip).unwrap().length, 2 * BAR);
    assert_eq!(e.project().clip(alias).cloned(), before);
}

#[test]
fn a_note_drawn_in_an_independent_copy_is_kept_or_its_author_is_told() {
    // Recording takes gives a region other notes, as making it independent does. The recording
    // is always there.
    for late in 0..2 {
        for first in 0..2 {
            let mut band = Band::new(2);
            let anna = &mut band.editors[0];
            let track = anna.keys_track();
            let clip = anna.play_in(track, None, &passes(0, &[60, 62]));
            settle_pair(&mut band, 0);
            band.editors[late].set_clock_correction(60_000);
            band.editors[0].play_in(track, Some(clip), &passes(0, &[70]));
            let ben = &mut band.editors[1];
            ben.make_independent(&[clip]).unwrap();
            ben.add_notes(ben.source_of(clip), &[note(BEAT, BEAT, 95)])
                .unwrap();
            let told = settle_pair(&mut band, first);
            let keys = visible_keys(&band.editors[0]);
            assert!(keys.contains(&70), "{late} {first} {keys:?}");
            assert_eq!(keys.contains(&95), late == 1, "{late} {first} {keys:?}");
            let is_told = told.contains(&crate::Outcome::Lost);
            assert_eq!(is_told, late == 0, "{late} {first} {told:?}");
        }
    }
}

#[test]
fn a_split_and_a_conversion_cannot_hide_a_simultaneous_take() {
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut band = Band::new(3);
        let track = band.editors[0].keys_track();
        let clip = band.editors[0].play_in(track, None, &passes(0, &[60, 62]));
        band.sync_all();
        band.editors[0].play_in(track, Some(clip), &passes(0, &[70]));
        band.editors[1].split_clips(&[clip], BAR / 2).unwrap();
        band.editors[2].make_independent(&[clip]).unwrap();
        for _ in 0..4 {
            for i in order {
                band.sync(i);
                band.editors[i].settle_crossings().unwrap();
            }
        }
        band.sync_all();
        let keys = visible_keys(&band.editors[0]);
        assert!(keys.contains(&70), "{order:?} {keys:?}");
    }
}

#[test]
fn a_take_that_is_deleted_comes_back_for_a_recording_but_not_for_a_drawn_note() {
    for first in 0..2 {
        for what in ["draw", "record", "pedal"] {
            let mut band = Band::new(2);
            let anna = &mut band.editors[0];
            let track = anna.keys_track();
            let clip = anna.play_in(track, None, &passes(0, &[60, 62]));
            anna.choose(clip, 0).unwrap();
            let take = anna.takes_in(clip).takes[1].clone();
            settle_pair(&mut band, 0);
            band.editors[0].delete_take(Choice::Take(take.id)).unwrap();
            let ben = &mut band.editors[1];
            let new = [note(BEAT, BEAT, 90)];
            if what == "draw" {
                ben.add_notes(take.source, &new).unwrap();
            } else {
                let notes = if what == "record" { &new[..] } else { &[] };
                let pedal = control(BEAT, PEDAL, 1.);
                ben.choose(clip, 1).unwrap();
                ben.record_midi(track, Some(clip), 0, BAR, notes, &[pedal])
                    .unwrap();
                ben.choose(clip, 0).unwrap();
            }
            let told = settle_pair(&mut band, first);
            let e = &band.editors[0];
            let is_back = what != "draw";
            assert_eq!(e.project().clips().count(), 1);
            assert_eq!(e.takes_in(clip).take(take.id).is_some(), is_back, "{what}");
            let outcome = match is_back {
                true => crate::Outcome::Recovered,
                false => crate::Outcome::Lost,
            };
            assert_eq!(told, [outcome], "{what}");
        }
    }
}

#[test]
fn an_old_note_that_the_recording_cuts_does_not_come_back_after_a_trim() {
    for first in 0..2 {
        let mut band = Band::new(2);
        let anna = &mut band.editors[0];
        let track = anna.keys_track();
        let old = note(2 * BEAT, 4 * BEAT, 40);
        let clip = clip_with(anna, track, 0, &[old]);
        settle_pair(&mut band, 0);
        band.editors[1].set_clock_correction(60_000);
        let take = pass(BAR, 2 * BAR, &[(5 * BEAT, 60)]);
        band.editors[0].play_in(track, Some(clip), &[take]);
        band.editors[1].trim_left(&[(clip, BAR)]).unwrap();
        assert_eq!(settle_pair(&mut band, first), []);
        assert_eq!(keys(&band.editors[0], track), [60]);
    }
}

#[test]
fn a_merged_recording_that_only_an_alias_would_have_gets_a_region_of_its_own() {
    // No takes here. This is as it was without them.
    for late in 0..2 {
        for first in 0..2 {
            let mut band = Band::new(2);
            let anna = &mut band.editors[0];
            let track = anna.keys_track();
            let clip = clip_with(anna, track, 0, &[note(5 * BEAT, BEAT, 50)]);
            let to = ClipTarget {
                clip,
                track,
                start: 4 * BAR,
            };
            let alias = anna.copy_clips(&[to], true).unwrap()[0];
            anna.trim_right(&[(alias, 4 * BAR + BEAT)]).unwrap();
            band.sync_all();
            band.editors[late].set_clock_correction(60_000);
            let anna = &mut band.editors[0];
            let half = anna.split_clips(&[clip], BAR).unwrap()[0];
            let new = [note(5 * BEAT, BEAT, 70)];
            anna.record_midi(track, Some(half), 5 * BEAT, 6 * BEAT, &new, &[])
                .unwrap();
            band.editors[1].make_independent(&[clip]).unwrap();
            settle_pair(&mut band, first);
            let e = &band.editors[0];
            let at = |beat, key| (beat * BEAT, (beat + 1) * BEAT, key);
            assert_eq!(played(e, track), [at(5, 50), at(21, 50), at(21, 70)]);
        }
    }
}

#[test]
fn converting_an_alias_without_changing_its_notes_does_not_double_the_original() {
    let mut band = Band::new(2);
    let track = band.editors[0].keys_track();
    let clip = band.editors[0].play_in(track, None, &passes(0, &[60]));
    band.sync_all();
    band.editors[0].set_clock_correction(60_000);
    band.editors[1].make_independent(&[clip]).unwrap();
    band.editors[0].play_in(track, Some(clip), &passes(0, &[70]));
    settle_pair(&mut band, 0);
    assert_eq!(band.editors[0].takes_in(clip).takes.len(), 2);
}

#[test]
fn undo_of_delete_take_after_a_stretch_brings_back_a_take_that_fits() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.keys_track();
    let clip = anna.play_in(
        track,
        None,
        &[pass(0, BAR, &[(3 * BEAT, 60)]), pass(0, BAR, &[(0, 62)])],
    );
    let take = anna.takes_in(clip).takes[0].id;
    anna.delete_take(Choice::Take(take)).unwrap();
    band.sync_all();
    band.editors[1].stretch_regions(&[clip], 0.5).unwrap();
    band.sync_all();
    let anna = &mut band.editors[0];
    anna.undo(UndoScope::Edits).unwrap();
    anna.choose(clip, 0).unwrap();
    assert_eq!(played(anna, track), [(3 * BEAT / 2, BAR / 2, 60)]);
}

#[test]
fn a_stretch_too_large_to_share_or_redo_leaves_the_folder_alone() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.play_in(track, None, &two_passes_with_controls(150_000));
    e.take_outgoing();
    let before = e.document().clone();
    let result = e.stretch_regions(&[clip], 0.5);
    assert!(matches!(result, Err(EditError::Impossible(s)) if s.contains("Flatten")));
    assert_eq!(e.document(), &before);
    assert!(e.take_outgoing().is_empty());
    e.flatten_takes(&[clip]).unwrap();
    e.stretch_regions(&[clip], 0.5).unwrap();
}

#[test]
fn ordinary_passes_in_the_same_recording_as_takes_are_prepared_too() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.add_midi_clip(track, 0, BAR, "").unwrap();
    let takes = two_passes_with_controls(150_000);
    e.take_outgoing();
    e.group("Record", |e| {
        e.record_midi_takes(track, None, &takes[..1], Some(0))?;
        e.record_midi_takes(track, Some(clip), &passes(0, &[70]), Some(0))
    })
    .unwrap();
    e.undo(UndoScope::Edits).unwrap();
    let sizes: Vec<_> = e
        .take_outgoing()
        .iter()
        .map(|c| c.to_bytes().len())
        .collect();
    assert!(sizes.iter().all(|&n| n <= 4_194_304), "{sizes:?}");
}

#[test]
fn deleting_the_pinned_take_lets_the_replacement_play() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = e.play_in(track, None, &passes(0, &[60, 62]));
    let version = e.render(clip).unwrap();
    e.pin_version(clip, Some(version)).unwrap();
    e.delete_take(Choice::Take(e.takes_in(clip).takes[1].id))
        .unwrap();
    assert_eq!(e.project().clip(clip).unwrap().pinned, None);
    assert_eq!(keys(&e, track), [60]);
}

#[test]
fn stopping_a_little_late_keeps_the_downbeat_unless_there_is_a_new_attack() {
    let old = pass(0, 2 * BAR, &[(BAR, 60)]);
    for attack in [false, true] {
        let mut new = pass(0, BAR + BEAT / 8, &[(0, 62)]);
        let expected = if attack {
            new.notes.push(note(BAR - BEAT / 4, BEAT, 60));
            BAR - BEAT / 4
        } else {
            BAR
        };
        let combined = new.clone().over(&old);
        let starts: Vec<_> = combined.notes.iter().map(|n| n.start).collect();
        assert_eq!(starts, [0, expected]);
        let mut e = editor(0);
        let track = e.keys_track();
        let clip = e.play_in(track, None, std::slice::from_ref(&old));
        e.play_in(track, Some(clip), &[new]);
        assert_eq!(
            played(&e, track),
            [(0, BEAT, 62), (expected, expected + BEAT, 60)]
        );
    }
}

#[test]
fn undo_cannot_restore_a_take_that_somebody_has_already_brought_back() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.keys_track();
    let clip = anna.play_in(track, None, &passes(0, &[60, 62]));
    let take = anna.takes_in(clip).takes[0].id;
    band.sync_all();
    band.editors[0].delete_take(Choice::Take(take)).unwrap();
    band.editors[1].choose(clip, 0).unwrap();
    settle_pair(&mut band, 0);
    band.editors[1].choose(clip, 1).unwrap();
    settle_pair(&mut band, 1);
    let anna = &mut band.editors[0];
    assert!(!anna.is_deleted(take.0));
    assert_eq!(anna.takes_in(clip).takes.len(), 2);
    assert!(matches!(
        anna.undo(UndoScope::Edits),
        Err(EditError::UndoBlocked { .. })
    ));
}

#[test]
fn a_chord_and_pedal_go_on_across_two_or_three_regions_of_a_recording() {
    for count in [2, 3] {
        let mut e = editor(0);
        let track = e.keys_track();
        let end = count * BAR - BEAT;
        let mut from = None;
        let mut clips = Vec::new();
        for start in (0..count).map(|i| i * BAR) {
            let clip = e.add_midi_clip(track, start, BAR, "").unwrap();
            let mut take = NewMidiTake {
                start,
                end: start + BAR,
                notes: [60, 64, 67]
                    .map(|key| note(start, end - start, key))
                    .to_vec(),
                controls: vec![control(start, PEDAL, 1.)],

                ..Default::default()
            };
            let to = (start + BAR < end).then(|| e.new_id());
            for note in &mut take.notes {
                note.hold = crate::Hold { from, to };
            }
            take.controls[0].hold = crate::Hold { from, to };
            from = to;
            e.play_in(track, Some(clip), &[take]);
            clips.push(clip);
        }
        let music = e.project().performance(track);
        let releases: Vec<_> = music
            .controls
            .iter()
            .filter(|c| c.amount == 0.)
            .map(|c| c.tick)
            .collect();
        assert_eq!(releases, [count * BAR]);
        let regions: Vec<_> = e.project().clips_on(track).collect();
        assert_eq!(e.project().performance_alone(&regions), music);
        assert_eq!(music.midi_ends(regions), [count * BAR]);
        let copy = e.keys_track();
        let mut copies = crate::NoteCopies::default();
        for id in &clips {
            let clip = e.project().clip(*id).unwrap().clone();
            let saved = e.project().saved_midi_takes(&clip);
            e.paste_midi_takes(&clip, &saved, &mut copies, copy, clip.start)
                .unwrap();
        }
        assert_eq!(e.project().performance(copy), music);
        let chord = [60, 64, 67].map(|key| (0, end, key));
        assert_eq!(played(&e, track), chord);
        e.insert_midi_effect(track, crate::MidiEffect::Transposer, None)
            .unwrap();
        assert_eq!(played(&e, track), chord);
        let parts = clips.iter().flat_map(|id| {
            let clip = e.project().clip(*id).unwrap();
            e.project().midi_part(clip, clip.start).unwrap()
        });
        let lengths = parts.map(|n| n.end - n.start);
        assert_eq!(lengths.sum::<Ticks>(), 3 * end);
        e.unpack_takes(clips[0], false).unwrap();
        assert_eq!(played(&e, track), chord);
        e.flatten_takes(&clips).unwrap();
        e.join_clips(&clips).unwrap();
        assert_eq!(played(&e, track), chord);
    }
}

#[test]
fn an_old_note_strikes_again_after_recording_in_one_half_of_a_split_and_copying_both() {
    for half in 0..2 {
        let mut e = editor(0);
        let track = e.keys_track();
        let clip = clip_with(&mut e, track, 0, &[note(BAR - BEAT, 2 * BEAT, 60)]);
        e.add_controls(
            e.source_of(clip),
            &[
                control(BAR - BEAT, PEDAL, 1.),
                control(BAR + BEAT, PEDAL, 0.),
            ],
        )
        .unwrap();
        let right = e.split_clips(&[clip], BAR).unwrap()[0];
        let clips = [clip, right];
        let start = [0, BAR + 2 * BEAT][half];
        e.play_in(
            track,
            Some(clips[half]),
            &[pass(start, start + BEAT, &[(start, 72)])],
        );
        let check = |e: &Editor| {
            let notes = played(e, track);
            assert_eq!(notes.len(), 3, "{notes:?}");
            assert!(notes.contains(&(BAR - BEAT, BAR, 60)));
            assert!(notes.contains(&(BAR, BAR + BEAT, 60)));
            let music = e.project().performance(track);
            let releases = music.controls.iter().filter(|c| c.amount == 0.);
            assert_eq!(
                releases.map(|c| c.tick).collect::<Vec<_>>(),
                [BAR, BAR + BEAT]
            );
        };
        check(&e);
        e.make_independent(&clips).unwrap();
        check(&e);
        e.flatten_takes(&clips).unwrap();
        e.make_independent(&clips).unwrap();
        check(&e);
    }
}

#[test]
fn a_loop_or_two_ordinary_regions_strike_the_key_again() {
    let mut e = editor(0);
    let track = e.keys_track();
    let left = clip_with(&mut e, track, 0, &[note(0, BAR + BEAT, 60)]);
    e.trim_right(&[(left, BAR)]).unwrap();
    clip_with(&mut e, track, BAR, &[note(0, BEAT, 60)]);
    assert_eq!(played(&e, track), [(0, BAR, 60), (BAR, BAR + BEAT, 60)]);
    let track = e.keys_track();
    let clip = e.add_midi_clip(track, 0, BAR, "").unwrap();
    let mut take = pass(0, BAR, &[]);
    take.notes = vec![note(0, BAR + BEAT, 60)];
    take.controls.push(control(0, PEDAL, 1.));
    take.notes[0].hold.to = Some(e.new_id());
    take.controls[0].hold.to = Some(e.new_id());
    e.play_in(track, Some(clip), &[take]);
    e.loop_clips(&[clip], Loop::Until(2 * BAR)).unwrap();
    assert_eq!(played(&e, track), [(0, BAR, 60), (BAR, 2 * BAR, 60)]);
    let music = e.project().performance(track);
    assert!(
        music
            .controls
            .iter()
            .any(|c| c.tick == BAR && c.amount == 0.)
    );
}

#[test]
fn a_stranger_at_the_edge_of_a_take_is_another_attack() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.add_midi_clip(track, 0, BAR, "").unwrap();
    let mut take = pass(0, BAR, &[]);
    take.notes = vec![note(0, BAR + BEAT, 60), note(0, BAR + BEAT, 62)];
    e.play_in(track, Some(clip), &[take]);
    let mut other = note(0, BEAT, 60);
    other.velocity -= 1;
    clip_with(&mut e, track, BAR, &[other, note(0, 2 * BEAT, 62)]);
    assert_eq!(keys(&e, track), [60, 62, 60, 62]);
}

#[test]
fn a_later_punch_leaves_two_attacks_and_a_pedal_release_at_the_edge() {
    let mut e = editor(0);
    let t = e.keys_track();
    let a = clip_with(&mut e, t, 0, &[note(0, BAR + BEAT, 60)]);
    e.trim_right(&[(a, BAR)]).unwrap();
    e.add_controls(e.source_of(a), &[control(0, PEDAL, 1.)])
        .unwrap();
    let b = clip_with(&mut e, t, BAR, &[note(0, BEAT, 60)]);
    e.add_controls(
        e.source_of(b),
        &[control(0, PEDAL, 1.), control(BEAT, PEDAL, 0.)],
    )
    .unwrap();
    let read = |e: &Editor| {
        let mut notes = played(e, t);
        notes.retain(|n| n.2 == 60);
        let pedal: Vec<_> = e
            .project()
            .performance(t)
            .controls
            .iter()
            .map(|c| (c.tick, c.amount))
            .collect();
        (notes, pedal)
    };
    let before = read(&e);
    e.play_in(
        t,
        Some(b),
        &[pass(
            BAR + 2 * BEAT,
            BAR + 3 * BEAT,
            &[(BAR + 2 * BEAT, 70)],
        )],
    );
    assert_eq!(read(&e), before);
}

#[test]
fn each_region_renders_its_part_of_a_held_note_with_a_transposer() {
    let mut e = editor(0);
    let track = e.keys_track();
    let hold = e.new_id();
    for start in [0, BAR] {
        let clip = e.add_midi_clip(track, start, BAR, "").unwrap();
        let at = start.max(BAR - BEAT);
        let mut take = pass(start, start + BAR, &[]);
        take.notes.push(note(at, BAR + BEAT - at, 60));
        take.notes[0].hold = across(start, hold);
        e.play_in(track, Some(clip), &[take]);
    }
    e.insert_midi_effect(track, crate::MidiEffect::Transposer, None)
        .unwrap();
    assert_eq!(played(&e, track), [(BAR - BEAT, BAR + BEAT, 60)]);
    let p = e.project();
    let parts = p.clips_on(track).map(|c| {
        let notes = p.midi_part(c, c.start).unwrap();
        notes
            .iter()
            .map(|n| n.end.min(c.end()) - n.start.max(c.start))
            .sum::<Ticks>()
    });
    assert_eq!(parts.collect::<Vec<_>>(), [BEAT, BEAT]);
    // Shortening a sounding part keeps its attack when rendered alone.
    let right = p.clips_on(track).find(|c| c.start == BAR).unwrap().clone();
    let id = p.notes(right.source)[0].id;
    e.resize_notes(right.source, &[id], -3 * BEAT / 4).unwrap();
    assert_eq!(played(&e, track), [(BAR - BEAT, BAR + BEAT / 4, 60)]);
    let part = e.project().midi_part(&right, BAR).unwrap();
    assert_eq!(part.len(), 1);
    assert_eq!((part[0].start, part[0].end), (BAR, BAR + BEAT / 4));
}

fn shows(e: &Editor, track: TrackId, start: Ticks, key: u8) -> bool {
    let p = e.project();
    p.clips_on(track).any(|c| {
        p.sources_of(c).any(|s| {
            p.notes(s).iter().any(|n| {
                n.key == key
                    && c.to_timeline(n.start) == start
                    && c.source_start <= n.start
                    && n.end() <= c.source_end
            })
        })
    })
}

#[test]
fn shortening_a_region_cannot_hide_the_recorded_notes_of_a_concurrent_take() {
    let mut missing = Vec::new();
    for late in 0..2 {
        for first in 0..2 {
            for edit in ["trim", "stretch", "split and delete"] {
                let mut band = Band::new(2);
                let anna = &mut band.editors[0];
                let track = anna.keys_track();
                let clip = clip_with(anna, track, 0, &[note(BEAT, BEAT, 50)]);
                band.sync_all();
                band.editors[late].set_clock_correction(60_000);
                let at = BAR + BEAT;
                band.editors[0].play_in(track, Some(clip), &[pass(0, 2 * BAR, &[(at, 70)])]);
                let ben = &mut band.editors[1];
                match edit {
                    "stretch" => ben.stretch_regions(&[clip], 0.5).unwrap(),
                    "split and delete" => {
                        let right = ben.split_clips(&[clip], BAR).unwrap()[0];
                        ben.delete_clips(&[right]).unwrap();
                    }
                    _ => ben.trim_right(&[(clip, BAR)]).unwrap(),
                }
                settle_pair(&mut band, first);
                let e = &band.editors[0];
                if !shows(e, track, at, 70) {
                    missing.push((late, first, edit, played(e, track)));
                }
            }
        }
    }
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn a_trim_only_recovers_the_part_that_was_played_and_is_now_hidden() {
    for first in 0..2 {
        for hidden in [false, true] {
            let mut band = Band::new(2);
            let anna = &mut band.editors[0];
            let track = anna.keys_track();
            let clip = clip_with(anna, track, 0, &[note(7 * BEAT, BEAT, 50)]);
            band.sync_all();
            band.editors[1].set_clock_correction(60_000);
            let mut take = pass(0, 6 * BEAT, &[(BEAT, 60)]);
            if hidden {
                take.notes.push(note(5 * BEAT, BEAT, 70));
            }
            band.editors[0].play_in(track, Some(clip), &[take]);
            band.editors[1].trim_right(&[(clip, BAR)]).unwrap();
            settle_pair(&mut band, first);
            let e = &band.editors[0];
            assert_eq!(shows(e, track, 5 * BEAT, 70), hidden);
            assert!(shows(e, track, BEAT, 60));
            assert!(!shows(e, track, 7 * BEAT, 50));
            assert_eq!(e.project().clips().count(), 1 + usize::from(hidden));
        }
    }
}

#[test]
fn independent_trims_keep_both_attacks_after_recording_a_take() {
    let mut e = editor(0);
    let track = e.keys_track();
    let [left, right] = [(); 2].map(|()| {
        let id = clip_with(&mut e, track, 0, &[note(3 * BEAT, 2 * BEAT, 60)]);
        e.add_controls(
            e.source_of(id),
            &[control(3 * BEAT, PEDAL, 1.), control(5 * BEAT, PEDAL, 0.)],
        )
        .unwrap();
        id
    });
    e.trim_right(&[(left, BAR)]).unwrap();
    e.trim_left(&[(right, BAR)]).unwrap();
    let check = |e: &Editor| {
        let mut notes = played(e, track);
        notes.retain(|n| n.2 == 60);
        let controls = e.project().performance(track).controls;
        let pedal: Vec<_> = controls.iter().map(|c| (c.tick, c.amount)).collect();
        assert_eq!(
            (notes, pedal),
            (
                vec![(3 * BEAT, BAR, 60), (BAR, 5 * BEAT, 60)],
                vec![(3 * BEAT, 1.), (BAR, 0.), (BAR, 1.), (5 * BEAT, 0.)]
            )
        );
    };
    check(&e);
    e.play_in(track, Some(left), &[pass(0, BEAT, &[(0, 70)])]);
    check(&e);
    e.undo(UndoScope::Edits).unwrap();
    check(&e);
    e.redo(UndoScope::Edits).unwrap();
    check(&e);
}

fn across(start: Ticks, edge: crate::ObjectId) -> crate::Hold {
    crate::Hold {
        from: (start == BAR).then_some(edge),
        to: (start == 0).then_some(edge),
    }
}

fn held_pair(e: &mut Editor, track: TrackId, same: bool) -> [ClipId; 2] {
    let mut edge = e.new_id();
    [0, BAR].map(|start| {
        let clip = e.add_midi_clip(track, start, BAR, "").unwrap();
        let at = start.max(BEAT);
        let mut take = pass(start, start + BAR, &[]);
        let mut n = note(at, 5 * BEAT - at, 60);
        let mut down = control(at, PEDAL, 1.);
        if start == BAR {
            if same {
                n.velocity -= 10;
                down.amount = 0.8;
            } else {
                edge = e.new_id();
            }
            take.controls.push(control(6 * BEAT, PEDAL, 0.));
        }
        n.hold = across(start, edge);
        down.hold = n.hold;
        take.notes.push(n);
        take.controls.insert(0, down);
        e.play_in(track, Some(clip), &[take])
    })
}

#[test]
fn only_the_same_hold_meeting_on_the_edge_goes_on() {
    let mut e = editor(0);
    let other = e.keys_track();
    held_pair(&mut e, other, false);
    assert_eq!(played(&e, other), [(BEAT, BAR, 60), (BAR, 5 * BEAT, 60)]);
    let pedal = |track| {
        e.project()
            .performance(track)
            .controls
            .into_iter()
            .map(|c| (c.tick, c.amount))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        pedal(other),
        [(BEAT, 1.), (BAR, 0.), (BAR, 1.), (6 * BEAT, 0.)]
    );

    let track = e.keys_track();
    let [left, right] = held_pair(&mut e, track, true);
    let music = e.project().performance(track);
    assert_eq!(played(&e, track), [(BEAT, 5 * BEAT, 60)]);
    assert_eq!(
        music
            .controls
            .iter()
            .map(|c| (c.tick, c.amount))
            .collect::<Vec<_>>(),
        [(BEAT, 1.), (BAR, 0.8), (6 * BEAT, 0.)]
    );
    let (a, b) = (e.source_of(left), e.source_of(right));
    let first = e.project().notes(a)[0];
    let last = e.project().notes(b)[0];
    e.move_notes(b, &[last.id], 1, 0).unwrap();
    assert_eq!(
        played(&e, track),
        [(BEAT, BAR, 60), (BAR + 1, 5 * BEAT + 1, 60)]
    );
    e.move_notes(b, &[last.id], -1, 1).unwrap();
    assert_eq!(played(&e, track), [(BEAT, BAR, 60), (BAR, 5 * BEAT, 61)]);
    e.move_notes(b, &[last.id], 0, -1).unwrap();
    e.resize_notes(a, &[first.id], -BEAT - 1).unwrap();
    assert_eq!(
        played(&e, track),
        [(BEAT, BAR - 1, 60), (BAR, 5 * BEAT, 60)]
    );
    e.resize_notes(a, &[first.id], 1).unwrap();
    assert_eq!(played(&e, track), [(BEAT, 5 * BEAT, 60)]);
    e.delete_notes(b, &[last.id]).unwrap();
    e.add_notes(b, &[note(0, BEAT, 60)]).unwrap();
    assert_eq!(played(&e, track), [(BEAT, BAR, 60), (BAR, 5 * BEAT, 60)]);
}

#[test]
fn holds_survive_copying_stretching_splitting_and_sharing() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.keys_track();
    let clips = held_pair(e, track, true);
    let music = e.project().performance(track);
    for alias in [false, true] {
        let copy = e.keys_track();
        let targets = clips.map(|clip| ClipTarget {
            clip,
            track: copy,
            start: e.project().clip(clip).unwrap().start,
        });
        let copies = e.copy_clips(&targets, alias).unwrap();
        assert_eq!(e.project().performance(copy), music);
        if alias {
            e.make_independent(&copies).unwrap();
            assert_eq!(e.project().performance(copy), music);
        }
        for &id in &copies {
            e.unpack_takes(id, false).unwrap();
        }
        assert_eq!(e.project().performance(copy), music);
    }
    e.stretch_regions(&clips, 0.5).unwrap();
    e.move_clips(&[ClipTarget {
        clip: clips[1],
        track,
        start: BAR / 2,
    }])
    .unwrap();
    let stretched = e.project().performance(track);
    assert_eq!(played(e, track), [(BEAT / 2, 5 * BEAT / 2, 60)]);
    assert_eq!(stretched.notes[0].hold, music.notes[0].hold);
    assert_eq!(
        stretched
            .controls
            .iter()
            .filter(|c| c.amount == 0.)
            .map(|c| c.tick)
            .collect::<Vec<_>>(),
        [3 * BEAT]
    );
    e.flatten_takes(&clips).unwrap();
    assert_eq!(e.project().performance(track), stretched);
    e.split_clips(&[clips[0]], BEAT).unwrap();
    assert_eq!(e.project().performance(track), stretched);
    let source = e.source_of(clips[0]);
    let id = e.project().notes(source)[0].id;
    let at = 3 * BEAT / 2;
    e.split_notes(source, &[id], &[at], None).unwrap();
    let expected = [(BEAT / 2, at, 60), (at, 5 * BEAT / 2, 60)];
    assert_eq!(played(e, track), expected);
    band.sync_all();
    for e in &band.editors {
        assert_eq!(played(e, track), expected);
        assert_eq!(e.project().performance(track).controls, stretched.controls);
    }
}

#[test]
fn stacked_copies_of_a_hold_reach_the_furthest_end() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clips = held_pair(&mut e, track, true);
    let targets = clips.map(|clip| ClipTarget {
        clip,
        track,
        start: e.project().clip(clip).unwrap().start,
    });
    let copies = e.copy_clips(&targets, false).unwrap();
    let source = e.source_of(copies[1]);
    let id = e.project().notes(source)[0].id;
    e.resize_notes(source, &[id], BEAT).unwrap();
    assert_eq!(played(&e, track), [(BEAT, 6 * BEAT, 60)]);
}

#[test]
fn a_join_under_the_region_that_goes_on_keeps_the_key_and_pedal_held() {
    let mut e = editor(0);
    let track = e.keys_track();
    let [left, right] = held_pair(&mut e, track, true);
    let below = e.add_midi_clip(track, BAR, BAR, "").unwrap();
    e.flatten_takes(&[left, right]).unwrap();
    let music = e.project().performance(track);
    e.join_clips(&[left, below]).unwrap();
    let heard = |c: &crate::PlayControl| (c.tick, c.amount);
    let joined = e.project().performance(track);
    assert_eq!(joined.notes, music.notes);
    assert!(
        joined
            .controls
            .iter()
            .map(heard)
            .eq(music.controls.iter().map(heard))
    );
}

#[test]
fn edits_reapplied_to_a_join_keep_the_key_and_pedal_held() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.keys_track();
    let clips = held_pair(e, track, true);
    e.flatten_takes(&clips).unwrap();
    let last = e.add_midi_clip(track, 2 * BAR, BAR, "").unwrap();
    settle_pair(&mut band, 0);
    let e = &mut band.editors[0];
    let source = e.source_of(clips[1]);
    let key = e.project().notes(source)[0].id;
    let pedal = e.project().controls(source)[0].id;
    e.resize_notes(source, &[key], BEAT).unwrap();
    e.move_controls(source, &[pedal], 0, -0.1).unwrap();
    let music = e.project().performance(track);
    band.editors[1].join_clips(&[clips[1], last]).unwrap();
    settle_pair(&mut band, 1);
    for e in &band.editors {
        assert_eq!(e.project().clips_on(track).count(), 2);
        assert_eq!(e.project().performance(track), music);
    }
}

#[test]
fn joining_notes_keeps_the_end_of_the_last_one() {
    let mut e = editor(0);
    let track = e.keys_track();
    let [left, _] = held_pair(&mut e, track, true);
    let s = e.source_of(left);
    let old = e.project().notes(s)[0].id;
    let new = e.add_notes(s, &[note(0, BEAT, 60)]).unwrap()[0];
    e.join_notes(s, &[new, old]).unwrap();
    assert_eq!(played(&e, track), [(0, 5 * BEAT, 60)]);
    let last = e.add_notes(s, &[note(3 * BEAT, 3 * BEAT, 60)]).unwrap()[0];
    e.join_notes(s, &[new, last]).unwrap();
    assert_eq!(e.project().notes(s)[0].hold.to, None);
}

#[test]
fn joining_a_shorter_unison_keeps_the_held_note() {
    let mut e = editor(0);
    let track = e.keys_track();
    let pair = held_pair(&mut e, track, true);
    e.flatten_takes(&pair).unwrap();
    let extra = clip_with(&mut e, track, 0, &[note(BEAT, BEAT, 60)]);
    let before = played(&e, track);
    e.join_clips(&[pair[0], extra]).unwrap();
    assert_eq!(played(&e, track), before);
}

#[test]
fn a_copy_of_a_take_without_a_player_is_an_ordinary_region() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.play_in(track, None, &passes(0, &[60, 62]));
    let take = e.takes_in(clip).takes[1].id;
    e.group("Missing player", |e| {
        e.put(take, Field::OWNER, Value::Unset);
        Ok(())
    })
    .unwrap();
    let at = ClipTarget {
        clip,
        track,
        start: BAR,
    };
    let copy = e.copy_clips(&[at], false).unwrap()[0];
    assert!(e.project().clip(copy).unwrap().chosen.is_none());
    assert_eq!(keys(&e, track), [62, 62]);
}

#[test]
fn every_adjustment_of_a_held_wheel_reaches_the_other_copy_in_small_steps() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.keys_track();
    let edge = 1024 * BEAT;
    let a = e.add_midi_clip(track, 0, edge, "").unwrap();
    let b = e.add_midi_clip(track, edge, BAR, "").unwrap();
    let id = e.new_id();
    let wheel = ControlKind::Controller(1);
    let mut left = pass(0, edge, &[(BEAT, 60)]);
    left.controls = (0..170_000)
        .map(|i| {
            let mut c = control(i * 90, wheel, 0.25 + (i % 2) as f32 / 4.);
            c.hold.to = Some(id);
            c
        })
        .collect();
    let mut right = pass(edge, edge + BAR, &[(edge, 62)]);
    let mut again = control(edge, wheel, 0.5);
    again.hold.from = Some(id);
    right.controls.push(again);
    e.group("Record", |e| {
        e.record_midi_takes(track, Some(a), &[left], Some(0))?;
        e.record_midi_takes(track, Some(b), &[right], Some(0))
    })
    .unwrap();
    band.sync(0);
    let sizes: Vec<_> = band.server.iter().map(|c| c.to_bytes().len()).collect();
    assert!(sizes.iter().all(|&n| n < 4 * 1024 * 1024), "{sizes:?}");
    assert!(*sizes.last().unwrap() < 4096);
    band.sync_all();
}

#[test]
fn joining_a_written_attack_to_a_shortened_unison_keeps_the_attack() {
    let mut e = editor(0);
    let track = e.keys_track();
    let [a, b] = held_pair(&mut e, track, true);
    let s = e.source_of(b);
    let id = e.project().notes(s)[0].id;
    e.resize_notes(s, &[id], -7 * BEAT / 8).unwrap();
    e.choose(a, 0).unwrap();
    e.flatten_takes(&[a, b]).unwrap();
    let extra = clip_with(&mut e, track, BAR, &[note(0, BEAT / 4, 60)]);
    let joined = e.join_clips(&[b, extra]).unwrap();
    assert_eq!(played(&e, track), [(BAR, BAR + BEAT / 4, 60)]);
    assert_eq!(e.project().notes(e.source_of(joined))[0].hold.from, None);
}

#[test]
fn a_concurrent_trim_recovers_a_repeated_note_but_never_a_copy_cut_at_punch_in() {
    let mut wrong = Vec::new();
    for first in 0..2 {
        for repeat in [false, true] {
            for edit in ["none", "velocity", "move", "transpose", "shorten"] {
                let mut band = Band::new(2);
                let e = &mut band.editors[0];
                let track = e.keys_track();
                let clip = clip_with(e, track, 0, &[note(2 * BEAT, BAR, 40)]);
                let s = e.source_of(clip);
                let id = e.project().notes(s)[0].id;
                band.sync_all();
                let mut take = pass(3 * BEAT, 2 * BAR, &[(5 * BEAT, 60)]);
                if repeat {
                    take.start = BEAT;
                    take.notes.insert(0, note(2 * BEAT, BEAT, 40));
                }
                band.editors[0].play_in(track, Some(clip), &[take]);
                let ben = &mut band.editors[1];
                ben.set_clock_correction(60_000);
                match edit {
                    "velocity" => ben.set_velocity(s, &[id], 80).unwrap(),
                    "move" => ben.move_notes(s, &[id], BEAT, 0).unwrap(),
                    "transpose" => ben.move_notes(s, &[id], 0, 1).unwrap(),
                    "shorten" => ben.resize_notes(s, &[id], -3 * BEAT - 1).unwrap(),
                    _ => {}
                }
                ben.trim_left(&[(clip, BAR)]).unwrap();
                settle_pair(&mut band, first);
                let music = played(&band.editors[0], track);
                if music.contains(&(2 * BEAT, 3 * BEAT, 40)) != repeat {
                    wrong.push((first, repeat, edit, music));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn playing_the_same_note_as_the_one_cut_at_punch_in_writes_a_different_recording() {
    let record = |repeat| {
        let mut e = editor(0);
        let track = e.keys_track();
        let clip = clip_with(&mut e, track, 0, &[note(2 * BEAT, BAR, 40)]);
        let mut take = pass(3 * BEAT, 2 * BAR, &[(5 * BEAT, 60)]);
        if repeat {
            take.start = BEAT;
            take.notes.insert(0, note(2 * BEAT, BEAT, 40));
        }
        e.play_in(track, Some(clip), &[take]);
        e.take_outgoing().pop().unwrap().to_bytes()
    };
    assert!(record(false) != record(true));
}

#[test]
fn the_played_range_in_source_time_follows_a_copy_a_paste_and_a_stretch_even_after_deletion() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = e.add_midi_clip(track, BAR, BAR, "").unwrap();
    let first = pass(5 * BEAT, 7 * BEAT, &[(5 * BEAT - 100, 60)]);
    let last = pass(6 * BEAT, 8 * BEAT, &[(6 * BEAT, 62)]);
    e.play_in(track, Some(clip), &[first, last]);
    let target = ClipTarget {
        clip,
        track,
        start: 2 * BAR,
    };
    let copy = e.copy_clips(&[target], false).unwrap()[0];
    let original = e.project().clip(clip).unwrap().clone();
    let saved = e.project().saved_midi_takes(&original);
    let pasted = e
        .paste_midi_takes(
            &original,
            &saved,
            &mut crate::NoteCopies::default(),
            track,
            3 * BAR,
        )
        .unwrap();
    let range = |e: &Editor, id: crate::TakeId| {
        let r = e.document().record(id.0).unwrap();
        r.integer(Field::LEFT).zip(r.integer(Field::RIGHT))
    };
    for c in [clip, copy, pasted] {
        let folder = e.takes_in(c);
        assert_eq!(folder.takes[0].played, None);
        assert_eq!(folder.takes[1].played, Some((BEAT - 100, 3 * BEAT)));
        assert_eq!(range(&e, folder.takes[1].id), Some((BEAT - 100, 3 * BEAT)));
        assert_eq!(range(&e, folder.takes[2].id), Some((2 * BEAT, BAR)));
    }
    let folder = e.takes_in(copy);
    let deleted = folder.takes[1].id;
    e.delete_take(Choice::Take(deleted)).unwrap();
    e.stretch_regions(&[copy], 0.5).unwrap();
    assert_eq!(range(&e, deleted), Some((BEAT / 2 - 50, 3 * BEAT / 2)));
    assert_eq!(range(&e, folder.takes[2].id), Some((BEAT, BAR / 2)));
    check(&e);
}

#[test]
fn joining_the_end_of_a_held_key_to_a_written_note_makes_one_that_sounds() {
    let mut e = editor(0);
    let track = e.keys_track();
    let [a, b] = held_pair(&mut e, track, true);
    let s = e.source_of(b);
    let tail = e.project().notes(s)[0];
    e.change_notes(
        s,
        &[crate::Note {
            velocity: 0,
            ..tail
        }],
        "Let Go",
    )
    .unwrap();
    let written = e.add_notes(s, &[note(2 * BEAT, BEAT, tail.key)]).unwrap()[0];
    e.join_notes(s, &[tail.id, written]).unwrap();
    e.choose(a, 0).unwrap();
    assert_eq!(played(&e, track), [(BAR, BAR + 3 * BEAT, tail.key)]);
}

#[test]
fn a_trim_after_a_late_stop_does_not_recover_the_old_downbeat() {
    for first in 0..2 {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let track = e.keys_track();
        let clip = clip_with(e, track, 0, &[note(BAR, BEAT, 60)]);
        band.sync_all();
        let take = pass(0, BAR + BEAT / 8, &[(BEAT, 64)]);
        band.editors[0].play_in(track, Some(clip), &[take]);
        let ben = &mut band.editors[1];
        ben.set_clock_correction(60_000);
        ben.trim_right(&[(clip, BAR)]).unwrap();
        settle_pair(&mut band, first);
        for e in &band.editors {
            assert_eq!(played(e, track), [(BEAT, 2 * BEAT, 64)]);
            assert_eq!(e.takes_in(clip).takes[1].played, Some((0, BAR)));
        }
    }
}

fn punch_with_pickup(repeat: bool) -> (Band, TrackId, ClipId) {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.keys_track();
    let hat = note(2 * BEAT + BEAT / 16, BEAT / 16, 42);
    let clip = clip_with(e, track, 0, &[hat]);
    band.sync_all();
    let mut take = pass(2 * BEAT + BEAT / 8, BAR, &[(2 * BEAT, 60)]);
    if repeat {
        take.start = 2 * BEAT;
        take.notes.push(hat);
    }
    band.editors[0].play_in(track, Some(clip), &[take]);
    (band, track, clip)
}

#[test]
fn a_trim_up_to_the_punch_only_recovers_a_hat_played_again_after_the_pickup() {
    for first in 0..2 {
        for repeat in [false, true] {
            let (mut band, track, clip) = punch_with_pickup(repeat);
            let ben = &mut band.editors[1];
            ben.set_clock_correction(60_000);
            ben.trim_left(&[(clip, 2 * BEAT + BEAT / 8)]).unwrap();
            settle_pair(&mut band, first);
            for e in &band.editors {
                let music = keys(e, track);
                assert!(music.contains(&60));
                assert_eq!(music.contains(&42), repeat, "{music:?}");
            }
        }
    }
}

#[test]
fn repeating_a_hat_after_a_pickup_writes_a_different_recording() {
    let record = |repeat| {
        punch_with_pickup(repeat).0.editors[0]
            .take_outgoing()
            .pop()
            .unwrap()
            .to_bytes()
    };
    assert!(record(false) != record(true));
}

#[test]
fn the_wheel_alone_at_a_late_stop_leaves_the_old_downbeat_outside_the_played_range() {
    for start in [0, BEAT / 32] {
        let mut e = editor(0);
        let track = e.keys_track();
        let clip = clip_with(&mut e, track, 0, &[note(0, BEAT, 60)]);
        let mut take = pass(start, BEAT / 8, &[]);
        take.controls
            .push(control(start, ControlKind::PitchBend, 0.5));
        e.play_in(track, Some(clip), &[take]);
        assert_eq!(keys(&e, track), [60]);
        let (left, right) = e.takes_in(clip).takes[1].played.unwrap();
        assert!(
            left <= right && !(left..right).contains(&0),
            "{left}..{right}"
        );
    }
}

#[test]
fn the_first_take_has_a_played_range_only_if_recorded_with_the_others() {
    let mut e = editor(0);
    let track = e.keys_track();
    let empty = e.add_midi_clip(track, 0, BAR, "").unwrap();
    let written = clip_with(&mut e, track, BAR, &[note(0, BEAT, 60)]);
    let single = e.play_in(track, None, &passes(3 * BAR, &[60]));
    for clip in [empty, written, single] {
        let at = e.project().clip(clip).unwrap().start;
        e.play_in(track, Some(clip), &passes(at, &[62, 64]));
        assert_eq!(e.takes_in(clip).takes[0].played, None);
    }
    let record = |start| {
        let mut e = editor(0);
        let track = e.keys_track();
        let first = pass(BAR + start, 2 * BAR, &[(BAR + BEAT, 60)]);
        let second = pass(BAR, 2 * BAR, &[(BAR + BEAT, 62)]);
        let clip = e.play_in(track, None, &[first, second]);
        let range = e.takes_in(clip).takes[0].played;
        (range, e.take_outgoing().pop().unwrap().to_bytes())
    };
    let [whole, part, early] = [0, BEAT, BEAT + 100].map(record);
    assert_eq!(whole.0, Some((0, BAR)));
    assert_eq!(part.0, Some((BEAT, BAR)));
    assert_eq!(early.0, part.0);
    assert!(whole.1 != part.1);
}

#[test]
fn copying_a_flattened_region_with_a_held_wheel_reaches_the_other_copy_in_small_steps() {
    const LIMIT: usize = 4 * 1024 * 1024;
    let mut e = editor(0);
    let mut peer = editor(1);
    let track = e.keys_track();
    let edge = e.new_id();
    let mut take = two_passes_with_controls(80_000).remove(0);
    for (i, c) in take.controls.iter_mut().enumerate() {
        c.kind = ControlKind::PitchBend;
        c.amount = 0.25 + (i % 2) as f32 / 4.;
        c.hold.to = Some(edge);
    }
    let length = take.end;
    let clip = e.add_midi_clip(track, 0, length, "").unwrap();
    let next = e.add_midi_clip(track, length, BAR, "").unwrap();
    let mut right = pass(length, length + BAR, &[(length + BEAT, 64)]);
    let mut wheel = control(length, ControlKind::PitchBend, 0.5);
    wheel.hold.from = Some(edge);
    right.controls.push(wheel);
    e.play_in(track, Some(clip), std::slice::from_ref(&take));
    e.play_in(track, Some(next), &[right]);
    e.flatten_takes(&[clip, next]).unwrap();
    let source = e.source_of(clip);
    peer.receive((1..).zip(e.take_outgoing())).unwrap();
    for (i, how) in ["copy", "alias", "paste"].into_iter().enumerate() {
        let start = (i as Ticks + 1) * length + BAR;
        let target = [ClipTarget { clip, track, start }];
        let copy = match how {
            "alias" => {
                let alias = e.copy_clips(&target, true).unwrap()[0];
                peer.receive((peer.seen() + 1..).zip(e.take_outgoing()))
                    .unwrap();
                e.make_independent(&[alias]).unwrap();
                alias
            }
            "paste" => e
                .group("Paste Regions", |e| {
                    let id = e.add_midi_clip(track, start, length, "")?;
                    e.add_notes(e.source_of(id), &take.notes)?;
                    e.add_controls(e.source_of(id), &take.controls)?;
                    Ok(id)
                })
                .unwrap(),
            _ => {
                assert!(
                    e.group_within(LIMIT, "Copy", |e| e.copy_clips(&target, false))
                        .is_err()
                );
                e.copy_clips(&target, false).unwrap()[0]
            }
        };
        for step in [how, "undo", "redo"] {
            match step {
                "undo" => {
                    e.undo(UndoScope::Edits).unwrap();
                }
                "redo" => {
                    e.redo(UndoScope::Edits).unwrap();
                }
                _ => {}
            }
            let changes = e.take_outgoing();
            let sizes: Vec<_> = changes.iter().map(|c| c.to_bytes().len()).collect();
            assert!(sizes.iter().all(|&n| n < LIMIT), "{how} {step}: {sizes:?}");
            let mut parts = (peer.seen() + 1..).zip(changes);
            if step == how {
                let first = parts.next().unwrap();
                let between = first.1.id;
                peer.receive([first, parts.next().unwrap()]).unwrap();
                peer.go_back_to(between).unwrap();
            }
            peer.receive(parts).unwrap();
            assert_eq!(peer.project().clip(copy), e.project().clip(copy));
            assert!(peer.project().performance(track) == e.project().performance(track));
            if step != "undo" {
                assert_ne!(peer.source_of(copy), source);
                assert_eq!(
                    peer.project().controls(peer.source_of(copy)).len(),
                    take.controls.len()
                );
            }
        }
    }
    let folder = crate::tests::project_folder::Scratch::new("wheel");
    peer.save_as(&folder.project()).unwrap();
    drop(peer);
    let (opened, warning) = Editor::open(&folder.project(), person(1)).unwrap();
    assert_eq!(warning, None);
    assert!(opened.project().performance(track) == e.project().performance(track));
}

#[test]
fn a_late_release_with_a_wheel_move_is_no_new_attack_on_the_old_downbeat() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = clip_with(&mut e, track, 0, &[note(0, BEAT, 60)]);
    let mut take = pass(0, BEAT / 8, &[]);
    let mut tail = note(0, BEAT / 16, 64);
    tail.hold.from = Some(e.new_id());
    tail.velocity = 0;
    take.notes.push(tail);
    take.controls.push(control(0, ControlKind::PitchBend, 0.5));
    e.play_in(track, Some(clip), &[take]);
    assert_eq!(keys(&e, track), [60]);
    assert_eq!(e.takes_in(clip).takes[1].played, Some((0, 0)));
}

#[test]
fn stretching_keeps_a_short_played_range_at_the_end_of_a_take_and_an_empty_one_empty() {
    for width in [1, 2, 3, 16, 32] {
        let mut e = editor(0);
        let track = e.keys_track();
        let clip = clip_with(&mut e, track, 0, &[note(0, BEAT, 48)]);
        e.trim_right(&[(clip, BAR)]).unwrap();
        let mut wheel = pass(0, BEAT / 8, &[]);
        wheel.controls.push(control(0, ControlKind::PitchBend, 0.5));
        let mut end = pass(BAR - width, BAR, &[]);
        end.notes.push(note(end.start, width, 60));
        e.play_in(track, Some(clip), &[wheel, end]);
        e.stretch_regions(&[clip], 0.25).unwrap();
        let folder = e.takes_in(clip);
        assert_eq!(folder.takes[1].played, Some((0, 0)));
        let (left, right) = folder.takes[2].played.unwrap();
        let notes = e.project().notes(folder.takes[2].source);
        assert_eq!(left, notes.last().unwrap().start);
        assert_eq!(right, (BAR / 4).max(left + 1));
    }
}

fn flattened_with_wheel(count: Ticks) -> (Band, TrackId, ClipId) {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    *e = Editor::with_session(person(0), 0xa001 << 40, Clock::fixed(1_800_000_000_000));
    let track = e.keys_track();
    let edge = e.new_id();
    let mut head = pass(0, BAR, &[(BAR - BEAT, 60)]);
    head.notes[0].hold.to = Some(edge);
    let mut tail = pass(BAR, 129 * BAR, &[(BAR, 60)]);
    tail.notes[0].hold.from = Some(edge);
    tail.controls = (0..count)
        .map(|i| {
            control(
                BAR + i * 20,
                ControlKind::PitchBend,
                0.25 + (i % 2) as f32 / 4.,
            )
        })
        .collect();
    let [first, second] = [head, tail].map(|take| {
        let clip = e
            .add_midi_clip(track, take.start, take.end - take.start, "")
            .unwrap();
        e.play_in(track, Some(clip), &[take])
    });
    e.flatten_takes(&[first, second]).unwrap();
    band.sync_all();
    (band, track, second)
}

#[test]
fn a_flattened_copy_that_fits_stays_one_change_and_undo_checks_bens_note() {
    let (mut band, track, clip) = flattened_with_wheel(110_000);
    let target = [ClipTarget {
        clip,
        track,
        start: 129 * BAR,
    }];
    let from = band.server.len();
    let copy = band.editors[0].copy_clips(&target, false).unwrap()[0];
    band.sync_all();
    let steps = &band.server[from..];
    let bytes = steps[0].to_bytes();
    assert_eq!((steps.len(), bytes[0]), (1, 1));
    assert!(
        (3584 * 1024..=4_194_304).contains(&bytes.len()),
        "{}",
        bytes.len()
    );
    let ben = &mut band.editors[1];
    ben.add_notes(ben.source_of(copy), &[note(BEAT, BEAT, 90)])
        .unwrap();
    band.sync_all();
    blocked_by_ben(band.editors[0].undo(UndoScope::Edits));
    assert!(keys(&band.editors[0], track).contains(&90));
}

#[test]
fn a_note_drawn_while_somebody_joins_two_of_three_regions_is_in_the_joined_one() {
    let (mut band, track, middle) = flattened_with_wheel(110_000);
    let last = band.editors[0]
        .add_midi_clip(track, 129 * BAR, BAR, "")
        .unwrap();
    band.sync_all();
    let joined = band.editors[0].join_clips(&[middle, last]).unwrap();
    let ben = &mut band.editors[1];
    ben.add_notes(ben.source_of(last), &[note(BEAT, BEAT, 90)])
        .unwrap();
    settle_pair(&mut band, 0);
    for e in &band.editors {
        assert!(
            e.project()
                .notes(e.source_of(joined))
                .iter()
                .any(|n| n.key == 90)
        );
        assert!(keys(e, track).contains(&90));
    }
}

#[test]
fn a_paste_of_short_notes_that_fits_but_its_undo_does_not_goes_out_in_parts() {
    let mut e = Editor::with_session(person(0), 0xa001 << 40, Clock::fixed(1_800_000_000_000));
    let track = e.keys_track();
    let mut notes: Vec<_> = (0..130_000).map(|i| note(i, 1, 60)).collect();
    notes[0].hold.from = Some(e.new_id());
    e.take_outgoing();
    e.group("Paste Regions", |e| {
        let clip = e.add_midi_clip(track, 0, 3 * BAR, "")?;
        e.add_notes(e.source_of(clip), &notes)
    })
    .unwrap();
    let changes = e.take_outgoing();
    let size: usize = changes.iter().map(|c| c.to_bytes().len()).sum();
    assert!(size < 4_194_304, "{size}");
    assert!(changes.len() > 1);
}

#[test]
fn undo_of_a_copy_sent_in_parts_checks_bens_note_but_undo_of_its_alias_does_not() {
    let (mut band, track, clip) = flattened_with_wheel(120_000);
    let target = [ClipTarget {
        clip,
        track,
        start: 129 * BAR,
    }];
    let from = band.server.len();
    let anna = &mut band.editors[0];
    let copy = anna.copy_clips(&target, false).unwrap()[0];
    let copied = anna.next_undo(UndoScope::Edits).unwrap();
    let target = [ClipTarget {
        clip: copy,
        track,
        start: 257 * BAR,
    }];
    let alias = anna.copy_clips(&target, true).unwrap()[0];
    let made_alias = anna.next_undo(UndoScope::Edits).unwrap();
    anna.undo_changes(&[copied]).unwrap();
    assert!(anna.project().clip(alias).is_some());
    assert!(anna.project().clip(copy).is_none());
    anna.redo(UndoScope::Edits).unwrap();
    band.sync_all();
    let changes = &band.server[from..];
    assert!(changes[0].prepares_takes());
    assert!(changes.iter().all(|c| c.to_bytes().len() <= 4_194_304));
    let ben = &mut band.editors[1];
    assert_eq!(ben.project().controls(ben.source_of(copy)).len(), 120_000);
    ben.add_notes(ben.source_of(copy), &[note(BEAT, BEAT, 90)])
        .unwrap();
    band.sync_all();
    let anna = &mut band.editors[0];
    anna.undo_changes(&[made_alias]).unwrap();
    assert!(anna.project().clip(alias).is_none());
    blocked_by_ben(anna.undo(UndoScope::Edits));
    band.sync_all();
    for e in &band.editors {
        assert!(keys(e, track).contains(&90));
    }
    let undo = band.server.last().unwrap().id;
    let anna = &mut band.editors[0];
    anna.undo_changes(&[undo]).unwrap();
    assert!(keys(anna, track).contains(&90));
}

#[test]
fn undo_of_one_preparation_step_keeps_a_silent_rest_silent() {
    let mut e = editor(0);
    let track = e.keys_track();
    let mut take = two_passes_with_controls(95_000).remove(0);
    let clip = e.add_midi_clip(track, 0, take.end, "").unwrap();
    // The birth of the rest is the last write that would fit in the first part.
    take.notes = (0..24_000).map(|i| note(i * 100, 100, 60)).collect();
    let rest = &mut take.notes[23_997];
    rest.key = 75;
    rest.velocity = 0;
    rest.hold.from = Some(e.new_id());
    e.take_outgoing();
    e.play_in(track, Some(clip), &[take]);
    let parts = e.take_outgoing();
    let mut seen = std::collections::HashMap::new();
    let split = parts.iter().any(|part| {
        part.writes
            .iter()
            .any(|w| *seen.entry(w.object).or_insert(part.id) != part.id)
    });
    e.undo_changes(&[parts[1].id]).unwrap();
    let notes = e.project().notes(e.source_of(clip));
    let rest = notes.iter().find(|n| n.key == 75);
    assert_eq!((split, rest.map(|n| n.velocity)), (false, None));
}

#[test]
fn undo_of_a_large_recording_checks_bens_later_note_in_the_new_region_after_the_takes() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.keys_track();
    let clip = anna.add_midi_clip(track, 0, BAR, "").unwrap();
    band.sync_all();
    let mut right = pass(BAR, 129 * BAR, &[(BAR, 62)]);
    right.controls = (0..115_000)
        .map(|i| control(BAR + i * 50, CUTOFF, (i % 100) as f32 / 100.))
        .collect();
    let anna = &mut band.editors[0];
    let new = anna
        .group("Record", |e| {
            e.record_midi_takes(track, Some(clip), &passes(0, &[60]), Some(0))?;
            e.record_midi_takes(track, None, &[right], Some(0))
        })
        .unwrap();
    let recorded = anna.next_undo(UndoScope::Edits).unwrap();
    let from = band.server.len();
    band.sync_all();
    assert!(band.server[from].prepares_takes());
    let ben = &mut band.editors[1];
    ben.add_notes(ben.source_of(new), &[note(BEAT, BEAT, 90)])
        .unwrap();
    band.sync_all();
    let anna = &mut band.editors[0];
    blocked_by_ben(anna.undo(UndoScope::Edits));
    assert_eq!(keys(anna, track), [60, 62, 90]);

    // Another session can send a step between the parts.
    let mut other = Editor::with_session(person(0), 200 << 40, Clock::fixed(1_000_000));
    band.server
        .insert(from + 1, editor(2).take_outgoing().pop().unwrap());
    other.receive((1..).zip(band.server)).unwrap();
    blocked_by_ben(other.undo_changes(&[recorded]).map(|_| String::new()));
    let folder = crate::tests::project_folder::Scratch::new("prepared");
    other.save_as(&folder.project()).unwrap();
    drop(other);
    let (mut opened, warning) = Editor::open(&folder.project(), person(0)).unwrap();
    assert_eq!(warning, None);
    blocked_by_ben(opened.undo(UndoScope::Edits));
    assert_eq!(keys(&opened, track), [60, 62, 90]);
}

#[test]
fn stretching_after_undo_leaves_the_played_range_with_the_notes_if_the_recording_returns() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.keys_track();
    let clip = clip_with(e, track, 0, &[note(0, BEAT, 48)]);
    e.play_in(track, Some(clip), &[pass(0, BAR, &[(BEAT, 50)])]);
    band.sync_all();
    let e = &mut band.editors[0];
    e.play_in(track, Some(clip), &[pass(2 * BEAT, BAR, &[(3 * BEAT, 60)])]);
    let take = e.takes_in(clip).takes[2].clone();
    let length = e.document().value(take.source.0, Field::LENGTH).clone();
    band.sync_all();
    let anna = &mut band.editors[0];
    anna.undo(UndoScope::Edits).unwrap();
    anna.stretch_regions(&[clip], 0.5).unwrap();
    band.editors[1].flatten_takes(&[clip]).unwrap();
    settle_pair(&mut band, 1);
    let e = &band.editors[0];
    let record = e.document().record(take.id.0).unwrap();
    let edge = |field| record.integer(field).unwrap();
    assert!(played(e, track).contains(&(3 * BEAT, BAR, 60)));
    assert_eq!(Some((edge(Field::LEFT), edge(Field::RIGHT))), take.played);
    assert_eq!(e.document().value(take.source.0, Field::LENGTH), &length);
}

#[test]
fn stretching_includes_a_note_ben_drew_after_anna_undid_the_recording() {
    for switch in [false, true] {
        let mut band = Band::new(2);
        let anna = &mut band.editors[0];
        let track = anna.keys_track();
        let clip = anna.play_in(track, None, &passes(0, &[48, 55]));
        anna.play_in(track, Some(clip), &[pass(BEAT, BAR, &[(BEAT, 60)])]);
        let recording = anna.next_undo(UndoScope::Edits).unwrap();
        anna.choose(clip, 0).unwrap();
        band.sync_all();
        band.editors[0].undo_changes(&[recording]).unwrap();
        band.editors[1].choose(clip, 2).unwrap();
        settle_pair(&mut band, 0);
        let ben = &mut band.editors[1];
        ben.add_notes(ben.source_of(clip), &[note(2 * BEAT, BEAT, 72)])
            .unwrap();
        if switch {
            ben.choose(clip, 0).unwrap();
        }
        ben.stretch_regions(&[clip], 0.5).unwrap();
        if switch {
            ben.choose(clip, 2).unwrap();
        }
        assert_eq!(played(ben, track), [(BEAT, 3 * BEAT / 2, 72)]);
        assert_eq!(
            ben.takes_in(clip).takes[2].played,
            Some((BEAT / 2, BAR / 2))
        );
    }
}

#[test]
fn stretching_a_pass_of_the_wheel_alone_keeps_the_old_note_outside_the_played_range() {
    let mut e = editor(0);
    let track = e.keys_track();
    let clip = clip_with(&mut e, track, 0, &[note(BAR + 1, BEAT, 60)]);
    let mut wheel = pass(BAR, BAR + 500, &[]);
    wheel
        .controls
        .push(control(BAR, ControlKind::PitchBend, 0.5));
    e.play_in(track, Some(clip), &[wheel]);
    assert_eq!(e.takes_in(clip).takes[1].played, Some((BAR, BAR + 1)));
    e.stretch_regions(&[clip], 0.25).unwrap();
    let folder = e.takes_in(clip);
    let take = &folder.takes[1];
    let start = e.project().notes(take.source)[0].start;
    assert_eq!(start, BAR / 4);
    assert_eq!(take.played, Some((start, start)));
}
