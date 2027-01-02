//! Test undo and redo across changes.

use super::project_folder::Scratch;
use super::*;
use crate::demo::SplitMix64;
use crate::{
    Agent, Automated, Bpm, ChangeKind, ClipTarget, EditError, MidiEffect, ObjectId, SlotId,
    UndoScope, Zone,
};

fn to(clip: ClipId, track: TrackId, start: Ticks) -> ClipTarget {
    ClipTarget { clip, track, start }
}

fn undo(editor: &mut Editor) -> Result<String, EditError> {
    let result = editor.undo(UndoScope::Edits);
    check(editor);
    result
}

fn redo(editor: &mut Editor) -> Result<String, EditError> {
    let result = editor.redo(UndoScope::Edits);
    check(editor);
    result
}

/// Every edit can be undone and done again, through its whole history.
#[test]
fn undo_and_redo_walk_through_all_states() {
    let mut e = editor(0);
    let mut states = vec![heard(&e)];
    let mut step = |e: &mut Editor| {
        check(e);
        let project = heard(e);
        assert_ne!(states.last(), Some(&project));
        states.push(project);
    };
    let synth = e.add_track(TrackKind::Instrument, "", None).unwrap();
    step(&mut e);
    let clip = e.add_midi_clip(synth, 0, 4 * BAR, "A").unwrap();
    step(&mut e);
    let source = e.project().clip(clip).unwrap().source;
    let notes = e
        .add_notes(source, &[note(0, BEAT, 60), note(BAR, BEAT, 62)])
        .unwrap();
    step(&mut e);
    e.move_notes(source, &notes[..1], BEAT, 2).unwrap();
    step(&mut e);
    e.move_notes(source, &notes, BEAT, 0).unwrap();
    step(&mut e);
    let right = e.split_clips(&[clip], BAR).unwrap()[0];
    step(&mut e);
    e.move_clips(&[to(right, synth, 5 * BAR)]).unwrap();
    step(&mut e);
    let copies = e.copy_clips(&[to(clip, synth, 9 * BAR)], false).unwrap();
    step(&mut e);
    e.delete_clips(&[clip, copies[0]]).unwrap();
    step(&mut e);
    e.delete_notes(source, &notes).unwrap();
    step(&mut e);
    e.set_bpm(Bpm::new(93.0).unwrap()).unwrap();
    step(&mut e);
    let audio = e.add_track(TrackKind::Audio, "", Some(synth)).unwrap();
    step(&mut e);
    e.add_recording(audio, two_bars(1), BAR, BAR, "").unwrap();
    step(&mut e);
    e.delete_tracks(&[synth]).unwrap();
    step(&mut e);

    for _ in 0..2 {
        for state in states[..states.len() - 1].iter().rev() {
            undo(&mut e).unwrap();
            assert_eq!(heard(&e), *state);
        }
        assert!(matches!(undo(&mut e), Err(EditError::NothingToUndo)));
        for state in &states[1..] {
            redo(&mut e).unwrap();
            assert_eq!(heard(&e), *state);
        }
        assert!(matches!(redo(&mut e), Err(EditError::NothingToRedo)));
    }
}

#[test]
fn a_new_edit_ends_redo_but_the_mixer_does_not() {
    let mut e = editor(0);
    let track = e.audio_track();
    e.rename_track(track, "A").unwrap();
    undo(&mut e).unwrap();
    e.set_volume(track, -6.0).unwrap();
    assert_eq!(e.redo_label(UndoScope::Edits), Some("Rename Track"));
    redo(&mut e).unwrap();
    undo(&mut e).unwrap();
    e.rename_track(track, "B").unwrap();
    assert!(redo(&mut e).is_err());

    // Cmd-Z leaves the mixer alone unless asked.
    e.set_volume(track, -9.0).unwrap();
    assert_eq!(undo(&mut e).unwrap(), "Rename Track");
    assert_eq!(e.undo(UndoScope::Everything).unwrap(), "Change Volume");
    assert_eq!(e.project().track(track).unwrap().volume_db, -6.0);
}

fn pair() -> (Band, TrackId, ClipId) {
    let mut band = Band::new(2);
    let track = band.editors[0]
        .add_track(TrackKind::Instrument, "Lead", None)
        .unwrap();
    let clip = band.editors[0].chords(track, 0, 4 * BAR);
    band.sync_all();
    (band, track, clip)
}

/// Undo by Anna must fail, name Ben, and change nothing.
fn assert_blocked(band: &mut Band) {
    band.sync_all();
    let before = band.editors[0].document().clone();
    let error = undo(&mut band.editors[0]).unwrap_err();
    assert!(
        matches!(&error, EditError::UndoBlocked { who, .. } if who == "Ben"),
        "{error}"
    );
    assert_eq!(*band.editors[0].document(), before);
}

#[test]
fn undoing_a_split_that_somebody_works_with_would_lose_sound() {
    // From docs/en/development/project-model.md, “Undo and history”: one person trims the first half, the other undoes.
    let (mut band, track, clip) = pair();
    let right = band.editors[0].split_clips(&[clip], 2 * BAR).unwrap()[0];
    band.sync_all();
    band.editors[1].trim_right(&[(clip, BAR)]).unwrap();
    assert_blocked(&mut band);
    // Moving a half counts as well, although the split did not write that.
    undo(&mut band.editors[1]).unwrap();
    band.editors[1]
        .move_clips(&[to(clip, track, 8 * BAR)])
        .unwrap();
    assert_blocked(&mut band);
    undo(&mut band.editors[1]).unwrap();
    band.editors[1].rename_clips(&[right], "Ben's").unwrap();
    assert_blocked(&mut band);
    // Once Ben has taken everything back, it works.
    undo(&mut band.editors[1]).unwrap();
    band.sync_all();
    undo(&mut band.editors[0]).unwrap();
    assert_eq!(band.editors[0].project().clips().len(), 1);
}

#[test]
fn the_step_that_is_blocked_can_be_skipped() {
    let (mut band, track, clip) = pair();
    band.editors[0].move_clips(&[to(clip, track, BAR)]).unwrap();
    band.editors[0].rename_clips(&[clip], "Verse").unwrap();
    band.sync_all();
    band.editors[1].rename_clips(&[clip], "Chorus").unwrap();
    assert_blocked(&mut band);
    band.editors[0].skip_undo(UndoScope::Edits).unwrap();
    assert_eq!(undo(&mut band.editors[0]).unwrap(), "Move Region");
    let shown = band.editors[0].project().clip(clip).unwrap();
    assert_eq!((shown.start, shown.name.as_str()), (0, "Chorus"));
}

#[test]
fn undo_offers_the_same_step_after_reopening() {
    let scratch = Scratch::new("skip-undo");
    let mut band = super::alternatives::band(&scratch, 2);
    let scope = UndoScope::Edits;
    let anna = &mut band.editors[0];
    let track = anna.add_track(TrackKind::Instrument, "Lead", None).unwrap();
    let clip = anna.chords(track, 0, BAR);
    anna.move_clips(&[to(clip, track, BAR)]).unwrap();
    let moved = anna.next_undo(scope).unwrap();
    anna.rename_clips(&[clip], "Verse").unwrap();
    anna.set_volume(track, -6.0).unwrap();
    let mixer = anna.next_undo(UndoScope::Everything).unwrap();
    band.sync_all();
    band.editors[1].rename_clips(&[clip], "Chorus").unwrap();
    assert_blocked(&mut band);

    let anna = &mut band.editors[0];
    let path = anna.folder().unwrap().path().to_owned();
    let history = anna.history();
    anna.skip_undo(scope).unwrap();
    assert_eq!(anna.next_undo(scope), Some(moved));
    assert_eq!(anna.history(), history);
    assert!(anna.outgoing().is_empty() && anna.unsent().next().is_none());

    // Ben's undo makes Anna's rename undoable again, but she already left it alone.
    undo(&mut band.editors[1]).unwrap();
    band.sync_all();
    drop(band);
    let (mut anna, repaired) = Editor::open(&path, person(0)).unwrap();
    assert_eq!(repaired, None);
    assert_eq!(anna.next_undo(scope), Some(moved));
    assert_eq!(anna.next_undo(UndoScope::Everything), Some(mixer));
    assert_eq!(undo(&mut anna).unwrap(), "Move Region");
    let shown = anna.project().clip(clip).unwrap();
    assert_eq!((shown.start, shown.name.as_str()), (0, "Verse"));
}

#[test]
fn a_skip_the_disk_refuses_leaves_undo_where_it_was() {
    let scratch = Scratch::new("skip-undo-full");
    let mut e = Editor::create(&scratch.project(), person(0)).unwrap();
    let scope = UndoScope::Edits;
    let track = e.audio_track();
    let added = e.next_undo(scope).unwrap();
    e.rename_track(track, "Lead").unwrap();
    let renamed = e.next_undo(scope).unwrap();

    e.folder_mut().unwrap().break_log();
    assert!(matches!(e.skip_undo(scope), Err(EditError::Disk(_))));
    assert_eq!(e.next_undo(scope), Some(renamed));
    e.folder_mut().unwrap().mend_log();
    e.skip_undo(scope).unwrap();
    assert_eq!(e.next_undo(scope), Some(added));
}

#[test]
fn a_preview_cannot_skip_an_undo_step() {
    let scratch = Scratch::new("skip-undo-preview");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    let scope = UndoScope::Edits;
    e.audio_track();
    let next = e.next_undo(scope).unwrap();
    let preview = e.preview(|e| e.skip_undo(scope));
    assert!(matches!(preview, Err(EditError::Impossible(_))));
    assert_eq!(e.next_undo(scope), Some(next));
    drop(e);
    let (e, repaired) = Editor::open(&path, person(0)).unwrap();
    assert_eq!(repaired, None);
    assert_eq!(e.next_undo(scope), Some(next));
}

#[test]
fn what_others_have_built_on_stays() {
    // A track that Anna made and Ben put something on.
    let mut band = Band::new(2);
    let track = band.editors[0].audio_track();
    band.sync_all();
    let clip = band.editors[1]
        .add_recording(track, two_bars(1), 0, 0, "Take")
        .unwrap();
    assert_blocked(&mut band);
    band.editors[1].delete_clips(&[clip]).unwrap();
    band.editors[1]
        .add_slot(track, plugin("EQ", false), None, None)
        .unwrap();
    assert_blocked(&mut band);

    // Notes that Ben shows elsewhere with an alias, and then notes of his own.
    let (mut band, track, clip) = pair();
    let anna = &mut band.editors[0];
    anna.skip_undo(UndoScope::Edits).unwrap(); // The notes, so that the region is next.
    let alias = band.editors[1]
        .copy_clips(&[to(clip, track, 8 * BAR)], true)
        .unwrap()[0];
    assert_blocked(&mut band);
    band.editors[1].delete_clips(&[alias]).unwrap();
    let source = band.editors[1].project().clip(clip).unwrap().source;
    band.editors[1]
        .add_notes(source, &[note(0, BEAT, 90)])
        .unwrap();
    assert_blocked(&mut band);
}

#[test]
fn notes_stay_for_an_alias_on_a_track_that_may_come_back() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.add_track(TrackKind::Instrument, "", None).unwrap();
    let other = anna.add_track(TrackKind::Instrument, "", None).unwrap();
    let notes = [note(0, BEAT, 60)];
    let clip = anna.record_midi(track, None, 0, BAR, &notes, &[]).unwrap()[0];
    band.sync_all();
    let ben = &mut band.editors[1];
    ben.copy_clips(&[to(clip, other, 0)], true).unwrap();
    ben.delete_tracks(&[other]).unwrap();
    assert_blocked(&mut band);
    undo(&mut band.editors[1]).unwrap();
    assert_eq!(band.editors[1].project().performance(other).notes.len(), 1);
}

#[test]
fn undo_is_not_a_part_of_another_edit() {
    let mut e = editor(0);
    let track = e.audio_track();
    for name in ["A", "B"] {
        e.rename_track(track, name).unwrap();
    }
    let (project, id) = (e.project().clone(), e.history()[0].id);
    let mut refused = |edit: fn(&mut Editor, crate::ChangeId) -> Result<(), EditError>| {
        let result = e.group("Group", |e| edit(e, id));
        assert!(
            matches!(result, Err(EditError::Impossible(_))),
            "{result:?}"
        );
    };
    refused(|e, _| e.undo(UndoScope::Edits).map(drop));
    refused(|e, id| e.go_back_to(id));
    refused(|e, _| e.save());
    assert_eq!(*e.project(), project);
    // Nothing of my history is lost.
    assert_eq!(undo(&mut e).unwrap(), "Rename Track");
    assert_eq!(e.project().track(track).unwrap().name, "A");
}

#[test]
fn a_track_does_not_go_away_with_what_is_on_it_now() {
    // Ben uses the track that Anna had deleted.
    let mut band = Band::new(2);
    let track = band.editors[0].audio_track();
    band.editors[0].delete_tracks(&[track]).unwrap();
    undo(&mut band.editors[0]).unwrap();
    band.sync_all();
    let clip = band.editors[1]
        .add_recording(track, two_bars(1), 0, 0, "Take")
        .unwrap();
    band.sync_all();
    let before = band.editors[0].project().clone();
    let error = redo(&mut band.editors[0]).unwrap_err().to_string();
    assert_eq!(
        error,
        "“Redo Delete Track” is not possible: Ben has put the region “Take” on that track"
    );
    assert_eq!(*band.editors[0].project(), before);
    assert!(before.clip(clip).is_some());

    // My own region is not lost either when I pick the step from the history.
    let mut e = editor(0);
    let track = e.audio_track();
    let created = e.history().last().unwrap().id;
    e.add_recording(track, two_bars(1), 0, 0, "Take").unwrap();
    let error = e.undo_changes(&[created]).unwrap_err().to_string();
    assert!(
        error.ends_with("You have put the region “Take” on that track"),
        "{error}"
    );
    check(&e);
}

#[test]
fn a_region_does_not_go_back_to_a_deleted_track() {
    let (mut band, track, clip) = pair();
    let anna = &mut band.editors[0];
    let other = anna.add_track(TrackKind::Instrument, "B", None).unwrap();
    anna.move_clips(&[to(clip, other, 0)]).unwrap();
    band.sync_all();
    band.editors[1].delete_tracks(&[track]).unwrap();
    assert_blocked(&mut band);
    assert!(band.editors[0].project().clip(clip).is_some());

    let (mut band, track, clip) = pair();
    band.editors[0].delete_clips(&[clip]).unwrap();
    band.sync_all();
    band.editors[1].delete_tracks(&[track]).unwrap();
    assert_blocked(&mut band);
}

#[test]
fn undoing_a_single_step_takes_along_what_i_did_on_top() {
    let mut e = editor(0);
    let track = e.audio_track();
    for name in ["A", "B"] {
        e.rename_track(track, name).unwrap();
    }
    let a = e.history()[2].id;
    e.undo_changes(&[a]).unwrap();
    assert_eq!(e.project().track(track).unwrap().name, "Audio 1");
    // Nothing is left of the second name, and undo does not bring back the first.
    assert_eq!(undo(&mut e).unwrap(), "New Audio Track");
    assert!(e.project().tracks_in_order().is_empty());
}

#[test]
fn undoing_an_older_gain_from_history_cannot_cross_a_collaborators_gain() {
    for redone in [false, true] {
        let (mut band, _, clip) = pair();
        band.editors[0].set_clip_gain(&[clip], -3.0).unwrap();
        let first = band.editors[0].history().last().unwrap().id;
        band.sync_all();
        band.editors[1].set_clip_gain(&[clip], -6.0).unwrap();
        let bens_gain = band.editors[1].history().last().unwrap().id;
        band.sync_all();
        if redone {
            undo(&mut band.editors[1]).unwrap();
            band.sync_all();
            redo(&mut band.editors[1]).unwrap();
            band.sync_all();
        }
        band.editors[0].set_clip_gain(&[clip], -9.0).unwrap();
        band.sync_all();

        let before = band.editors[0].document().clone();
        let history: Vec<_> = band.editors.iter().map(Editor::history).collect();
        let result = band.editors[0].undo_changes(&[first]);
        assert!(
            matches!(&result, Err(EditError::UndoBlocked { who, blocking: Some(id), .. })
                if who == "Ben" && *id == bens_gain),
            "{result:?}"
        );
        assert_eq!(band.editors[0].unsent().count(), 0);
        band.sync_all();
        for (editor, rows) in band.editors.iter().zip(history) {
            assert_eq!(*editor.document(), before);
            assert_eq!(editor.history(), rows);
            assert_eq!(editor.project().clip(clip).unwrap().gain_db, -9.0);
        }
    }
}

#[test]
fn undoing_an_older_gain_from_history_takes_along_my_later_gain() {
    let (mut band, _, clip) = pair();
    band.editors[0].set_clip_gain(&[clip], -3.0).unwrap();
    let first = band.editors[0].history().last().unwrap().id;
    band.sync_all();
    band.editors[0].set_clip_gain(&[clip], -9.0).unwrap();
    band.sync_all();

    band.editors[0].undo_changes(&[first]).unwrap();
    band.sync_all();
    assert_eq!(band.editors[1].project().clip(clip).unwrap().gain_db, 0.0);
}

#[test]
fn undoing_an_older_gain_from_history_can_cross_an_undone_gain() {
    let (mut band, _, clip) = pair();
    band.editors[0].set_clip_gain(&[clip], -3.0).unwrap();
    let first = band.editors[0].history().last().unwrap().id;
    band.sync_all();
    band.editors[1].set_clip_gain(&[clip], -6.0).unwrap();
    band.sync_all();
    undo(&mut band.editors[1]).unwrap();
    band.sync_all();
    band.editors[0].set_clip_gain(&[clip], -9.0).unwrap();
    band.sync_all();

    band.editors[0].undo_changes(&[first]).unwrap();
    band.sync_all();
    assert_eq!(band.editors[1].project().clip(clip).unwrap().gain_db, 0.0);
}

#[test]
fn undoing_an_older_gain_from_history_leaves_other_collaborator_writes_alone() {
    let (mut band, track, clip) = pair();
    let other = band.editors[0].chords(track, 4 * BAR, BAR);
    band.sync_all();
    band.editors[1].set_clip_gain(&[clip], -6.0).unwrap();
    band.sync_all();
    band.editors[0].set_clip_gain(&[clip], -3.0).unwrap();
    let first = band.editors[0].history().last().unwrap().id;
    band.sync_all();
    band.editors[1].rename_clips(&[clip], "Verse").unwrap();
    band.sync_all();
    band.editors[1].set_clip_gain(&[other], -12.0).unwrap();
    band.sync_all();
    band.editors[0].set_clip_gain(&[clip], -9.0).unwrap();
    band.sync_all();

    band.editors[0].undo_changes(&[first]).unwrap();
    band.sync_all();
    let project = band.editors[1].project();
    let edited = project.clip(clip).unwrap();
    assert_eq!((edited.gain_db, edited.name.as_str()), (-6.0, "Verse"));
    assert_eq!(project.clip(other).unwrap().gain_db, -12.0);
}

#[test]
fn undoing_a_redone_gain_from_history_can_restore_a_gain_that_arrived_late() {
    for redone in [false, true] {
        let mut band = Band::new(2);
        let track = band.editors[0].audio_track();
        let clip = band.editors[0]
            .add_recording(track, two_bars(1), 0, 0, "Take")
            .unwrap();
        band.sync_all();
        if redone {
            let ben = &mut band.editors[1];
            ben.set_clip_gain(&[clip], -12.0).unwrap();
            ben.set_clip_gain(&[clip], -6.0).unwrap();
            undo(ben).unwrap();
            undo(ben).unwrap();
            band.sync_all();
        }
        band.editors[0].set_clip_gain(&[clip], -3.0).unwrap();
        let first = band.editors[0].history().last().unwrap().id;
        band.sync_all();
        undo(&mut band.editors[0]).unwrap();
        band.sync_all();

        let ben = &mut band.editors[1];
        if redone {
            redo(ben).unwrap();
            redo(ben).unwrap();
        } else {
            ben.set_clip_gain(&[clip], -6.0).unwrap();
        }
        let bens_gain = ben.history().last().unwrap().id;
        band.editors[0].set_clock_correction(1000);
        redo(&mut band.editors[0]).unwrap();
        let annas_redo = band.editors[0].history().last().unwrap().id;
        assert!(first < bens_gain && bens_gain < annas_redo);
        band.sync_all();
        assert_eq!(band.editors[1].project().clip(clip).unwrap().gain_db, -3.0);
        band.editors[0].set_clip_gain(&[clip], -9.0).unwrap();
        band.sync_all();

        band.editors[0].undo_changes(&[first]).unwrap();
        band.sync_all();
        assert_eq!(band.editors[1].project().clip(clip).unwrap().gain_db, -6.0);
    }
}

#[test]
fn undoing_an_older_gain_from_history_cannot_cross_a_gain_hidden_by_redo() {
    let (mut band, _, clip) = pair();
    band.editors[0].set_clip_gain(&[clip], -3.0).unwrap();
    let first = band.editors[0].history().last().unwrap().id;
    band.sync_all();
    band.editors[0].set_clip_gain(&[clip], -9.0).unwrap();
    let later = band.editors[0].history().last().unwrap().id;
    band.sync_all();
    undo(&mut band.editors[0]).unwrap();
    band.sync_all();

    band.editors[1].set_clip_gain(&[clip], -6.0).unwrap();
    let bens_gain = band.editors[1].history().last().unwrap().id;
    band.editors[0].set_clock_correction(1000);
    redo(&mut band.editors[0]).unwrap();
    let redone = band.editors[0].history().last().unwrap().id;
    assert!(later < bens_gain && bens_gain < redone);
    band.sync_all();

    let result = band.editors[0].undo_changes(&[first]);
    assert!(
        matches!(&result, Err(EditError::UndoBlocked { blocking: Some(id), .. }) if *id == bens_gain),
        "{result:?}"
    );
    band.sync_all();
    assert_eq!(band.editors[1].project().clip(clip).unwrap().gain_db, -9.0);
}

#[test]
fn undoing_a_gain_from_history_checks_when_a_collaborator_redid_an_older_gain() {
    for undone_again in [false, true] {
        let (mut band, _, clip) = pair();
        band.editors[1].set_clip_gain(&[clip], -6.0).unwrap();
        let bens_gain = band.editors[1].history().last().unwrap().id;
        band.sync_all();
        undo(&mut band.editors[1]).unwrap();
        band.sync_all();

        band.editors[0].set_clip_gain(&[clip], -3.0).unwrap();
        let first = band.editors[0].history().last().unwrap().id;
        band.editors[1].set_clock_correction(1000);
        redo(&mut band.editors[1]).unwrap();
        let redone = band.editors[1].history().last().unwrap().id;
        assert!(bens_gain < first && first < redone);
        band.sync_all();
        assert_eq!(band.editors[0].project().clip(clip).unwrap().gain_db, -6.0);
        if undone_again {
            undo(&mut band.editors[1]).unwrap();
            band.sync_all();
            assert_eq!(band.editors[0].project().clip(clip).unwrap().gain_db, -3.0);
        }

        band.editors[0].set_clip_gain(&[clip], -9.0).unwrap();
        band.sync_all();
        let result = band.editors[0].undo_changes(&[first]);
        if undone_again {
            result.unwrap();
        } else {
            assert!(
                matches!(&result, Err(EditError::UndoBlocked { who, blocking: Some(id), .. })
                    if who == "Ben" && *id == bens_gain),
                "{result:?}"
            );
            assert_eq!(band.editors[0].unsent().count(), 0);
        }
        band.sync_all();
        let expected = if undone_again { 0.0 } else { -9.0 };
        for editor in &band.editors {
            assert_eq!(editor.project().clip(clip).unwrap().gain_db, expected);
        }
    }
}

#[test]
fn undoing_a_gain_from_history_cannot_cross_a_gain_hidden_by_undo() {
    let (mut band, _, clip) = pair();
    band.editors[0].set_clip_gain(&[clip], -3.0).unwrap();
    let first = band.editors[0].history().last().unwrap().id;
    band.sync_all();

    band.editors[1].set_clip_gain(&[clip], -6.0).unwrap();
    let bens_gain = band.editors[1].history().last().unwrap().id;
    band.editors[0].set_clock_correction(1000);
    band.editors[0].set_clip_gain(&[clip], -9.0).unwrap();
    let later = band.editors[0].history().last().unwrap().id;
    assert!(first < bens_gain && bens_gain < later);
    undo(&mut band.editors[0]).unwrap();
    band.sync_all();
    assert_eq!(band.editors[0].project().clip(clip).unwrap().gain_db, -3.0);

    let result = band.editors[0].undo_changes(&[first]);
    assert!(
        matches!(&result, Err(EditError::UndoBlocked { who, blocking: Some(id), .. })
            if who == "Ben" && *id == bens_gain),
        "{result:?}"
    );
    assert_eq!(band.editors[0].unsent().count(), 0);
    band.sync_all();
    for editor in &band.editors {
        assert_eq!(editor.project().clip(clip).unwrap().gain_db, -3.0);
    }
}

/// Go Back has taken that gain away, as an undo would have.
#[test]
fn undoing_an_older_gain_from_history_can_cross_a_gain_that_go_back_took_away() {
    for is_changed_again in [false, true] {
        let (mut band, _, clip) = pair();
        band.editors[0].set_clip_gain(&[clip], -3.0).unwrap();
        let first = band.editors[0].history().last().unwrap().id;
        band.sync_all();
        band.editors[1].set_clip_gain(&[clip], -6.0).unwrap();
        band.sync_all();
        let anna = &mut band.editors[0];
        anna.go_back_to(first).unwrap();
        assert_eq!(anna.project().clip(clip).unwrap().gain_db, -3.0);
        if is_changed_again {
            anna.set_clip_gain(&[clip], -9.0).unwrap();
        }

        anna.undo_changes(&[first]).unwrap();
        band.sync_all();
        for editor in &band.editors {
            assert_eq!(editor.project().clip(clip).unwrap().gain_db, 0.0);
        }
    }
}

#[test]
fn undoing_an_older_gain_from_history_cannot_cross_a_gain_that_go_back_left() {
    // Go Back to Ben's gain, an undone Go Back to the one before, and one that did not know it.
    for case in ["kept", "undone", "unknown"] {
        let (mut band, _, clip) = pair();
        band.editors[0].set_clip_gain(&[clip], -3.0).unwrap();
        let first = band.editors[0].history().last().unwrap().id;
        band.sync_all();
        band.editors[1].set_clip_gain(&[clip], -6.0).unwrap();
        let bens_gain = band.editors[1].history().last().unwrap().id;
        if case == "unknown" {
            band.editors[0].set_clock_correction(1000);
        } else {
            band.sync_all();
        }
        let anna = &mut band.editors[0];
        anna.set_clip_gain(&[clip], -9.0).unwrap();
        anna.go_back_to(if case == "kept" { bens_gain } else { first })
            .unwrap();
        if case == "undone" {
            undo(anna).unwrap();
        }
        // The gain of Ben gets its number first.
        band.sync(1);
        band.sync_all();
        let expected = match case {
            "kept" => -6.0,
            "undone" => -9.0,
            _ => -3.0,
        };
        assert_eq!(
            band.editors[0].project().clip(clip).unwrap().gain_db,
            expected
        );

        let result = band.editors[0].undo_changes(&[first]);
        assert!(
            matches!(&result, Err(EditError::UndoBlocked { who, blocking: Some(id), .. })
                if who == "Ben" && *id == bens_gain),
            "{case}: {result:?}"
        );
        band.sync_all();
        for editor in &band.editors {
            assert_eq!(editor.project().clip(clip).unwrap().gain_db, expected);
        }
    }
}

#[test]
fn undoing_twice_in_a_row_is_not_taken_for_somebody_else() {
    let (mut band, track, clip) = pair();
    for start in [BAR, 2 * BAR, 3 * BAR] {
        band.editors[0]
            .move_clips(&[to(clip, track, start)])
            .unwrap();
    }
    for start in [2 * BAR, BAR, 0] {
        undo(&mut band.editors[0]).unwrap();
        band.sync_all();
        assert_eq!(band.editors[1].span(clip).0, start);
    }
}

#[test]
fn work_at_the_same_time_survives_the_undo_of_the_other() {
    let (mut band, track, clip) = pair();
    band.editors[0].move_clips(&[to(clip, track, BAR)]).unwrap();
    band.editors[1].set_clip_gain(&[clip], -6.0).unwrap();
    band.sync_all();
    undo(&mut band.editors[0]).unwrap();
    band.sync_all();
    let shown = band.editors[1].project().clip(clip).unwrap();
    assert_eq!((shown.start, shown.gain_db), (0, -6.0));
    assert!(matches!(
        undo(&mut band.editors[1]),
        Ok(label) if label == "Change Region Gain"
    ));
}

/// The project without sources that nothing shows. They are never deleted.
fn heard(editor: &Editor) -> Project {
    let mut project = editor.project().clone();
    let shown: Vec<_> = project.clips().map(|clip| clip.source).collect();
    project.sources.retain(|id, _| shown.contains(id));
    project.events.retain(|id, _| shown.contains(id));
    project
}

#[test]
fn going_back_restores_what_everybody_did_and_can_be_undone() {
    let (mut band, track, clip) = pair();
    band.editors[1]
        .add_slot(track, plugin("Korg", true), None, Some(hash(1)))
        .unwrap();
    band.sync_all();
    let entry = band.editors[0].history().last().unwrap().clone();
    let past = heard(&band.editors[0]);

    let synth = past.instrument(track).unwrap().id;
    band.editors[1].set_slot_state(synth, hash(2)).unwrap();
    band.editors[1].set_bpm(Bpm::new(80.0).unwrap()).unwrap();
    band.editors[0].delete_clips(&[clip]).unwrap();
    let other = band.editors[0].audio_track();
    band.editors[0]
        .add_recording(other, two_bars(3), 0, 0, "")
        .unwrap();
    band.sync_all();
    let now = band.editors[0].project().clone();

    band.editors[0].go_back_to(entry.id).unwrap();
    assert_eq!(heard(&band.editors[0]), past);
    band.sync_all();
    // It overwrote what Ben did since, so his own undo must not undo that.
    assert!(undo(&mut band.editors[1]).is_err());
    undo(&mut band.editors[0]).unwrap();
    assert_eq!(*band.editors[0].project(), now);
    redo(&mut band.editors[0]).unwrap();
    assert_eq!(heard(&band.editors[0]), past);
    let history = band.editors[0].history();
    assert!(matches!(history.last().unwrap().kind, ChangeKind::Redo(_)));
    let unknown = crate::ChangeId::from_bytes([9; 16]);
    assert!(band.editors[0].go_back_to(unknown).is_err());
}

#[test]
fn the_history_has_one_order_for_everybody() {
    let (mut band, _, clip) = pair();
    // Ben is offline, and Anna's change gets to the server before his.
    band.editors[1].rename_clips(&[clip], "Ben's").unwrap();
    band.editors[0].rename_clips(&[clip], "Anna's").unwrap();
    let annas = band.editors[0].history().last().unwrap().id;
    let seen = band.editors[1].seen();
    assert!(band.editors[1].unsent().all(|change| change.seen == seen));
    band.sync_all();
    let ids = |e: &Editor| e.history().iter().map(|h| h.id).collect::<Vec<_>>();
    assert_eq!(ids(&band.editors[0]), ids(&band.editors[1]));
    for e in &mut band.editors {
        e.go_back_to(annas).unwrap();
        assert_eq!(e.project().clip(clip).unwrap().name, "Anna's");
    }
}

#[test]
fn the_redone_edit_looks_active_even_if_redo_arrives_first() {
    let (mut band, _, clip) = pair();
    let [anna, ben] = band.editors.as_mut_slice() else {
        unreachable!()
    };
    anna.rename_clips(&[clip], "Verse").unwrap();
    let id = anna.history().last().unwrap().id;
    undo(anna).unwrap();
    redo(anna).unwrap();

    let next = ben.seen() + 1;
    let changes = anna.take_outgoing().into_iter().enumerate().rev();
    ben.receive(changes.map(|(i, change)| (next + i as u64, change)))
        .unwrap();
    assert_eq!(ben.project(), anna.project());
    let entry = ben.history().into_iter().find(|h| h.id == id).unwrap();
    assert!(!entry.is_undone);
}

#[test]
fn the_history_marks_what_two_people_changed_at_once() {
    let (mut band, track, clip) = pair();
    let last = |e: &Editor| e.history().last().unwrap().id;
    let [anna, ben] = band.editors.as_mut_slice() else {
        unreachable!()
    };
    anna.rename_track(track, "Not a conflict").unwrap();
    anna.rename_clips(&[clip], "Verse").unwrap();
    let verse = last(anna);
    ben.mute_clips(&[clip], true).unwrap();
    ben.rename_clips(&[clip], "Chorus").unwrap();
    let chorus = last(ben);
    // Taking it back does not make it unseen.
    undo(ben).unwrap();
    let undone = last(ben);
    band.sync_all();
    let expected = [verse, chorus, undone].into();
    assert_eq!(band.editors[0].conflicts(), expected);
    assert_eq!(band.editors[1].conflicts(), expected);
    // Both got what they wanted.
    for editor in &mut band.editors {
        editor.rename_clips(&[clip], "Outro").unwrap();
    }
    band.sync_all();
    assert_eq!(band.editors[0].conflicts(), expected);
    // Now Ben knows what Anna did.
    band.editors[1].rename_clips(&[clip], "Bridge").unwrap();
    band.sync_all();
    assert_eq!(band.editors[0].conflicts(), expected);
}

#[test]
fn going_back_leaves_alone_what_has_not_arrived_yet() {
    let (mut band, track, _) = pair();
    let start = band.editors[0].history()[0].id;
    let clip = band.editors[0].chords(track, 8 * BAR, BAR);
    band.sync_all();
    band.editors[1]
        .move_clips(&[to(clip, track, 9 * BAR)])
        .unwrap();
    let moved = band.editors[1].take_outgoing().pop().unwrap();
    // Carla gets the move before the region.
    let mut carla = editor(2);
    let introduction = band.server[0].clone();
    carla.receive([(1, introduction), (2, moved)]).unwrap();
    carla.go_back_to(start).unwrap();
    carla.receive((3..).zip(band.server.clone())).unwrap();
    check(&carla);
    assert_eq!(carla.span(clip).0, 9 * BAR);
}

#[test]
fn the_history_says_who_did_what_and_what_was_undone() {
    let (mut band, _, clip) = pair();
    band.editors[1].rename_clips(&[clip], "Verse").unwrap();
    band.editors[0].save().unwrap();
    band.editors[0].mute_clips(&[clip], true).unwrap();
    band.sync_all();
    undo(&mut band.editors[0]).unwrap();
    let anna = &band.editors[0];
    let history = anna.history();
    let lines: Vec<_> = (history[history.len() - 4..].iter())
        .map(|h| {
            (
                anna.author_name(&h.author),
                h.label.as_str(),
                h.is_undone,
                h.kind == ChangeKind::Save,
            )
        })
        .collect();
    // In the order of the server, which got Anna's first.
    assert_eq!(
        lines,
        [
            ("You".into(), "Save", false, true),
            ("You".into(), "Mute Region", true, false),
            ("Ben".to_owned(), "Rename Region", false, false),
            ("You".into(), "Undo Mute Region", false, false),
        ]
    );
    assert_eq!(history.last().unwrap().unix_ms, 1_000_000);
}

#[test]
fn a_new_track_does_not_go_away_with_what_others_have_put_on_it() {
    type Work = fn(&mut Editor, TrackId);
    let works: [Work; 3] = [
        |ben, track| {
            ben.insert_midi_effect(track, MidiEffect::Arpeggiator, None)
                .unwrap();
        },
        |ben, track| {
            ben.add_group("Band", 1, &[track]).unwrap();
        },
        |ben, track| {
            let group = ben.add_group("Band", 1, &[]).unwrap();
            ben.set_group_membership(group, &[track], true).unwrap();
        },
    ];
    for work in works {
        let mut band = Band::new(2);
        let track = band.editors[0]
            .add_track(TrackKind::Instrument, "Keys", None)
            .unwrap();
        band.sync_all();
        work(&mut band.editors[1], track);
        assert_blocked(&mut band);
        // What somebody takes back does not stand in the way.
        while band.editors[1].undo(UndoScope::Everything).is_ok() {}
        band.sync_all();
        undo(&mut band.editors[0]).unwrap();
        assert!(band.editors[0].project().track(track).is_none());
    }
}

#[test]
fn zones_of_others_keep_the_track_of_their_sampler() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.add_track(TrackKind::Instrument, "", None).unwrap();
    let added = anna.history().last().unwrap().id;
    let sampler = Device::Instrument {
        number: 2,
        name: "Sampler".to_owned(),
    };
    let slot = anna.add_slot(track, sampler, None, None).unwrap();
    band.sync_all();
    let zone = Zone::new(hash(1), 48_000);
    band.editors[1].add_zone(slot, zone).unwrap();
    band.sync_all();
    let error = band.editors[0].undo_changes(&[added]);
    assert!(matches!(error, Err(EditError::UndoBlocked { .. })));
}

/// Both put the same track into the same group before they hear of each other.
#[test]
fn a_track_that_both_have_grouped_stays_when_one_takes_it_back() {
    for later in [0, 1] {
        let mut band = Band::new(2);
        let track = band.editors[0].audio_track();
        let group = band.editors[0].add_group("Kit", 1, &[]).unwrap();
        band.sync_all();
        // The later clock wins the row.
        band.editors[later].rename_track(track, "Room").unwrap();
        for editor in &mut band.editors {
            editor.set_group_membership(group, &[track], true).unwrap();
        }
        band.sync_all();
        let members = |band: &Band| band.editors[0].project().group_members(group).count();
        // What somebody else did later is in the way of the earlier one.
        assert!(undo(&mut band.editors[1 - later]).is_err());
        assert_eq!(members(&band), 1);
        undo(&mut band.editors[later]).unwrap();
        band.sync_all();
        assert_eq!(members(&band), 1, "later: {later}");
        undo(&mut band.editors[1 - later]).unwrap();
        band.sync_all();
        assert_eq!(members(&band), 0, "later: {later}");
        redo(&mut band.editors[1 - later]).unwrap();
        band.sync_all();
        assert_eq!(members(&band), 1, "later: {later}");
    }
}

#[test]
fn what_moss_writes_by_itself_does_not_stop_an_agent() {
    let mut anna = editor(0);
    let agent = Agent {
        task: 7,
        name: "Helper".to_owned(),
    };
    anna.set_agent(Some(agent.clone()));
    let track = anna.synth_track("Kontakt");
    anna.set_agent(None);
    let ids: Vec<_> = anna
        .history()
        .iter()
        .filter(|h| h.author.agent.is_some())
        .map(|h| h.id)
        .collect();
    let slot = anna.project().instrument(track).unwrap().id;
    let names = ["Main", "Drums"].map(str::to_owned);
    anna.set_output_names(slot, &names).unwrap();
    anna.undo_agent_changes(&ids, agent, 7).unwrap();
    assert!(anna.project().track(track).is_none());
}

/// Ben had deleted it as well. But he was the first, and Anna has brought it back since.
#[test]
fn undoing_a_deletion_never_deletes() {
    let scratch = Scratch::new("undo-empty-deletion");
    let mut band = super::alternatives::band(&scratch, 2);
    let e = &mut band.editors[0];
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    band.sync_all();
    let [anna, ben] = band.editors.as_mut_slice() else {
        unreachable!()
    };
    let before = anna.history().last().unwrap().id;
    ben.delete_clips(&[clip]).unwrap();
    anna.set_clock_correction(60_000);
    anna.delete_clips(&[clip]).unwrap();
    let deleted = anna.next_undo(UndoScope::Edits).unwrap();
    anna.go_back_to(before).unwrap();
    band.sync_all();
    assert!(band.editors[0].project().clip(clip).is_some());

    // Ben's work on it stands in the way of undoing Go Back, so Anna leaves that out.
    band.editors[1].set_clip_gain(&[clip], -3.0).unwrap();
    band.sync_all();
    let anna = &mut band.editors[0];
    let undone = anna.undo(UndoScope::Edits);
    assert!(matches!(undone, Err(EditError::UndoBlocked { .. })));
    anna.skip_undo(UndoScope::Edits).unwrap();
    assert_eq!(anna.next_undo(UndoScope::Edits), Some(deleted));
    // There is nothing left to undo of the deletion, so this is what was before it.
    assert_eq!(anna.undo(UndoScope::Edits).unwrap(), "Add 4 Notes");
    band.sync_all();
    assert!(band.editors[0].project().clip(clip).is_some());
    assert_eq!(band.editors[0].project().clip(clip).unwrap().gain_db, -3.0);
    let anna = &band.editors[0];
    let next = anna.next_undo(UndoScope::Edits);
    let path = anna.folder().unwrap().path().to_owned();
    drop(band);
    let (anna, repaired) = Editor::open(&path, person(0)).unwrap();
    assert_eq!(repaired, None);
    assert!(!anna.history.undo_and_redo()[0].contains(&deleted));
    assert_eq!(anna.next_undo(UndoScope::Edits), next);
}

/// Does something as the agent, and returns the changes and what it answers.
fn as_agent<R>(
    e: &mut Editor,
    gesture: impl FnOnce(&mut Editor) -> R,
) -> (Vec<crate::ChangeId>, R) {
    let start = e.history_len();
    e.set_agent(Some(agent(1)));
    let result = gesture(e);
    e.set_agent(None);
    let ids = e.changes_since(start).map(|change| change.id).collect();
    (ids, result)
}

fn agent(task: u64) -> Agent {
    Agent {
        task,
        name: "Helper".to_owned(),
    }
}

fn undo_partly(e: &mut Editor, ids: &[crate::ChangeId]) -> Result<crate::LeftOut, EditError> {
    let result = e.undo_agent_partly(ids, agent(2), 1, |_| Ok(()));
    check(e);
    result
}

#[test]
fn a_part_of_a_step_stays_where_somebody_goes_on() {
    let mut anna = editor(0);
    let track = anna.synth_track("Kontakt");
    let clips: [_; 9] = std::array::from_fn(|i| anna.chords(track, i as Ticks * BAR, BAR));
    let keys = |e: &Editor, clip| -> Vec<u8> {
        let source = e.project().clip(clip).unwrap().source;
        e.project().notes(source).iter().map(|n| n.key).collect()
    };
    let (ids, ()) = as_agent(&mut anna, |e| {
        let up = |e: &mut Editor| {
            clips.iter().try_for_each(|clip| {
                let source = e.project().clip(*clip).unwrap().source;
                let notes = e.project().notes(source);
                let ids: Vec<_> = notes.iter().map(|note| note.id).collect();
                e.move_notes(source, &ids, 0, 12)
            })
        };
        e.group("Up", up).unwrap();
    });
    let source = anna.project().clip(clips[4]).unwrap().source;
    let first = anna.project().notes(source)[0].id;
    anna.move_notes(source, &[first], 0, 1).unwrap();

    let before = anna.project().clone();
    assert!(matches!(
        anna.undo_agent_changes(&ids, agent(2), 1),
        Err(EditError::UndoBlocked { .. })
    ));
    assert_eq!(*anna.project(), before);
    let left = undo_partly(&mut anna, &ids).unwrap();
    let [(things, why)] = &left[..] else {
        panic!("{left:?}")
    };
    assert_eq!(*things, [crate::HistoryObject::Region(clips[4])].into());
    assert!(why.starts_with("Anna has changed the notes"), "{why}");
    for (i, clip) in clips.into_iter().enumerate() {
        let expected: &[u8] = match i {
            4 => &[73, 73, 74, 75],
            _ => &[60, 61, 62, 63],
        };
        assert_eq!(keys(&anna, clip), expected, "region {i}");
    }
    assert_eq!(anna.history().last().unwrap().label, "Undo Part of Up");
    // There is nothing more to take away.
    let before = anna.project().clone();
    assert!(undo_partly(&mut anna, &ids).is_err());
    assert!(*anna.project() == before);
}

/// The agent has put it on another track before it deleted it.
#[test]
fn a_region_does_not_come_back_next_to_the_one_that_replaced_it() {
    let mut anna = editor(0);
    let [from, other] = ["Kontakt", "Serum"].map(|name| anna.synth_track(name));
    let old = anna.chords(from, 0, BAR);
    let (ids, new) = as_agent(&mut anna, |e| {
        e.move_clips(&[to(old, other, 0)]).unwrap();
        e.delete_clips(&[old]).unwrap();
        e.chords(from, 0, BAR)
    });
    let source = anna.project().clip(new).unwrap().source;
    anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
    let _ = undo_partly(&mut anna, &ids);
    let clips: Vec<_> = anna.project().clips().map(|clip| clip.id).collect();
    assert_eq!(clips, [new]);
}

/// The chord was moved twice before the agent has put another one where it was at first.
#[test]
fn a_chord_stays_if_the_one_before_it_cannot_come_back() {
    let mut anna = editor(0);
    let chord = |symbol| crate::Chord::parse(symbol).unwrap();
    let old = anna.add_chord(0, Some(BAR), chord("C")).unwrap();
    let mut ids = Vec::new();
    for to in [3 * BAR, 2 * BAR] {
        ids.extend(as_agent(&mut anna, |e| e.move_chords(&[old], to).unwrap()).0);
    }
    let put = |e: &mut Editor| e.add_chord(0, Some(BAR), chord("Am")).unwrap();
    let (step, new) = as_agent(&mut anna, put);
    ids.extend(step);
    anna.set_chord(old, chord("F")).unwrap();
    let before = anna.project().clone();
    let left = undo_partly(&mut anna, &ids);
    assert!(
        matches!(left, Err(EditError::UndoBlocked { .. })),
        "{left:?}"
    );
    assert_eq!(*anna.project(), before);
    assert_eq!(anna.project().chord_at(0).unwrap().id, new);
}

#[test]
fn undoing_a_deletion_brings_back_a_chord_after_redoing_a_partial_undo() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let chord = crate::Chord::parse("C").unwrap();
    let (ids, (id, marker)) = as_agent(anna, |e| {
        e.group("Arrange", |e| {
            e.begin_action("add_chord");
            let id = e.add_chord(0, Some(BAR), chord)?;
            e.begin_action("delete_chord");
            e.delete_chords(&[id])?;
            e.begin_action("add_marker");
            let marker = e.add_marker(BAR, "Verse")?;
            e.begin_action("add_marker");
            e.add_marker(2 * BAR, "End")?;
            Ok((id, marker))
        })
        .unwrap()
    });
    let ok = |_: &_| Ok(());
    anna.undo_agent_actions(&ids, agent(2), &[1], &[4], ok)
        .unwrap();
    band.sync_all();
    band.editors[1].rename_marker(marker, "Bridge").unwrap();
    band.sync_all();

    let anna = &mut band.editors[0];
    let left = anna.undo_agent_partly(&ids, agent(3), 1, ok).unwrap();
    assert!(left.iter().any(|(_, why)| why.contains("Ben")), "{left:?}");
    let receipt = anna.history().last().unwrap().id;
    anna.undo_agent_changes(&[receipt], agent(4), 3).unwrap();
    assert!(anna.project().chords().is_empty());
    let undone: Vec<_> = anna
        .actions_of(ids[0])
        .iter()
        .map(|a| a.is_undone)
        .collect();
    assert_eq!(undone, [false, false, false, true]);
    anna.undo_agent_actions(&ids, agent(5), &[1], &[2], ok)
        .unwrap();
    assert_eq!(anna.project().chord_at(0).unwrap().id, id);
    band.sync_all();
    assert_eq!(band.editors[1].project().chord_at(0).unwrap().id, id);
}

#[test]
fn a_combined_undo_names_the_action_that_deleted_the_destination_track() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let [from, to_track] =
        ["Keys", "Bass"].map(|name| anna.add_track(TrackKind::Instrument, name, None).unwrap());
    let clip = anna.add_midi_clip(from, 0, BAR, "Verse").unwrap();
    band.sync_all();

    let (ids, ()) = as_agent(&mut band.editors[0], |e| {
        e.group("Delete", |e| {
            e.begin_action("delete_track");
            e.delete_tracks(&[to_track])?;
            e.begin_action("delete_regions");
            e.delete_clips(&[clip])
        })
        .unwrap();
    });
    band.editors[1]
        .move_clips(&[to(clip, to_track, 0)])
        .unwrap();
    band.sync_all();

    let anna = &mut band.editors[0];
    let before = (anna.document().clone(), anna.history_len());
    let why = anna
        .undo_agent_actions(&ids, agent(2), &[1], &[1, 2], |_| Ok(()))
        .unwrap_err();
    assert!(
        matches!(&why, EditError::UndoBlocked { who, what, blocking: Some(id), .. }
            if *id == ids[0] && who == "Step 1 (action 1)"
                && what.contains("has deleted the track of the region “Verse”")),
        "{why}"
    );
    assert_eq!((anna.document(), anna.history_len()), (&before.0, before.1));
}

#[test]
fn undo_advice_names_the_collaborator_who_blocks_the_combination() {
    let mut band = Band::new(2);
    let (ids, clip) = as_agent(&mut band.editors[0], |e| {
        e.group("Arrange", |e| {
            e.begin_action("add_track");
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            e.begin_action("add_region");
            e.add_midi_clip(track, 0, BAR, "Verse")
        })
        .unwrap()
    });
    band.sync_all();
    band.editors[1].rename_clips(&[clip], "Bridge").unwrap();
    let edit = band.editors[1].history().last().unwrap().id;
    band.sync_all();

    let anna = &mut band.editors[0];
    let before = (anna.document().clone(), anna.history_len());
    let mut why = anna
        .undo_agent_actions(&ids, agent(2), &[1], &[1], |_| Ok(()))
        .unwrap_err();
    if let EditError::UndoBlocked { what, .. } = &why
        && what.contains("Use actions:[1, 2]")
    {
        assert!(
            what.contains("Other edits may also block the undo."),
            "{why}"
        );
        why = anna
            .undo_agent_actions(&ids, agent(3), &[1], &[1, 2], |_| Ok(()))
            .unwrap_err();
    }
    assert!(
        matches!(&why, EditError::UndoBlocked { who, what, blocking: Some(id), .. }
            if *id == edit && who == "Ben" && what.contains("the region “Bridge”")),
        "{why}"
    );
    assert_eq!((anna.document(), anna.history_len()), (&before.0, before.1));
}

/// The old region would play together with the one that has replaced it, also if the agent
/// had put it somewhere else before deleting it.
#[test]
fn what_an_agent_has_replaced_does_not_come_back_under_what_stays() {
    let mut anna = editor(0);
    let (track, other) = (anna.synth_track("Kontakt"), anna.synth_track("Serum"));
    let old = anna.chords(track, 0, BAR);
    let (ids, (new, spare)) = as_agent(&mut anna, |e| {
        let target = ClipTarget {
            clip: old,
            track: other,
            start: 8 * BAR,
        };
        e.move_clips(&[target]).unwrap();
        let new = e.chords(track, 0, BAR);
        e.delete_clips(&[old]).unwrap();
        (new, e.add_track(TrackKind::Audio, "Spare", None).unwrap())
    });
    anna.set_clip_gain(&[new], -3.0).unwrap();
    let left = undo_partly(&mut anna, &ids).unwrap();
    assert_eq!(left.len(), 1);
    assert!(anna.project().track(spare).is_none());
    assert!(anna.project().clip(new).is_some());
    assert!(anna.project().clip(old).is_none());
}

#[test]
fn an_undone_step_protects_nothing_that_it_made_and_deleted_itself() {
    let mut anna = editor(0);
    let pan = Automated::Pan(anna.synth_track("Kontakt"));
    let (first, _) = as_agent(&mut anna, |e| {
        e.add_points(pan, &[(0, 0.1), (BAR, 0.2)]).unwrap()
    });
    let (second, _) = as_agent(&mut anna, |e| {
        e.group("Twice", |e| {
            let points = e.add_points(pan, &[(BAR / 2, 0.9)])?;
            e.delete_points(pan, &points)
        })
        .unwrap()
    });
    anna.undo_agent_changes(&second, agent(2), 1).unwrap();
    anna.undo_agent_changes(&first, agent(2), 1).unwrap();
    assert!(anna.project().points(pan).is_empty());
}

#[test]
fn printed_notes_stay_with_the_effect_that_was_switched_off() {
    let mut anna = editor(0);
    let track = anna.synth_track("Kontakt");
    let clip = anna.chords(track, 0, BAR);
    let slot = anna
        .insert_midi_effect(track, MidiEffect::Arpeggiator, None)
        .unwrap();
    let (ids, new) = as_agent(&mut anna, |e| {
        e.group("Print", |e| {
            e.apply_midi_effects(&[clip])?;
            e.add_track(TrackKind::Audio, "Room", None)
        })
        .unwrap()
    });
    let project = anna.project();
    let is_on = |e: &Editor| e.project().slot(slot).is_some_and(|slot| !slot.bypassed);
    assert!(!is_on(&anna));
    let source = project.clip(clip).unwrap().source;
    let last = project.notes(source).last().unwrap().id;
    anna.move_notes(source, &[last], 0, 1).unwrap();
    let notes = anna.project().notes(source);

    let left = undo_partly(&mut anna, &ids).unwrap();
    assert!(anna.project().track(new).is_none());
    assert_eq!(anna.project().notes(source), notes);
    assert!(!is_on(&anna), "the arpeggio would be played again");
    assert_eq!(left.len(), 1);
}

#[test]
fn a_moved_region_stays_with_its_edited_ride_but_the_other_track_goes_back() {
    use crate::HistoryObject::{Region, Track};
    let mut e = editor(0);
    let [a, b] = ["Keys", "Bass"].map(|name| e.synth_track(name));
    let [first, second] = [a, b].map(|track| {
        e.add_points(Automated::Pan(track), &[(10, 0.), (15, 1.), (20, 0.)])
            .unwrap();
        e.add_midi_clip(track, 10, 10, "").unwrap()
    });
    let original = e.project().points(Automated::Pan(b));
    let targets = [to(first, a, 30), to(second, b, 30)];
    let (ids, _) = as_agent(&mut e, |e| {
        let mode = crate::DragMode::Overlap;
        e.drag_regions_with_automation(&targets, false, false, mode, &|_, _| None)
            .unwrap()
    });
    let pan = Automated::Pan(a);
    let points = e.project().points(pan);
    let mut peak = *points.iter().find(|p| p.tick == 35).unwrap();
    peak.value = 0.5;
    e.change_points(pan, &[peak], "Change Point").unwrap();
    let edited = e.project().points(pan);

    let left = undo_partly(&mut e, &ids).unwrap();
    assert_eq!(e.span(first), (30, 40));
    assert_eq!(e.project().points(pan), edited);
    assert_eq!(e.span(second), (10, 20));
    assert_eq!(e.project().points(Automated::Pan(b)), original);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].0, [Region(first), Track(a)].into());
    assert!(left[0].1.contains("automation"), "{left:?}");
}

/// A region at 10 with a peak in the pan under it, which an agent moves to 30.
fn region_with_a_peak(e: &mut Editor) -> (ClipTarget, Automated) {
    let track = e.synth_track("Keys");
    let pan = Automated::Pan(track);
    e.add_points(pan, &[(10, 0.), (15, 1.), (20, 0.)]).unwrap();
    let clip = e.add_midi_clip(track, 10, 10, "").unwrap();
    (to(clip, track, 30), pan)
}

fn change_peak(e: &mut Editor, pan: Automated, tick: Ticks) {
    let points = e.project().points(pan);
    let mut peak = *points.iter().find(|p| p.tick == tick).unwrap();
    peak.value = 0.5;
    e.change_points(pan, &[peak], "Change Point").unwrap();
}

#[test]
fn a_ride_written_elsewhere_in_the_same_request_does_not_hold_a_region() {
    let mut e = editor(0);
    let (target, pan) = region_with_a_peak(&mut e);
    let (ids, _) = as_agent(&mut e, |e| {
        e.group("Two things", |e| {
            e.begin_action("move_regions");
            e.move_clips(&[target])?;
            e.begin_action("write_automation");
            e.write_automation(pan, 100..110, &[(100, 1.), (109, 1.)], 0.)
        })
        .unwrap();
    });
    change_peak(&mut e, pan, 100);
    let left = undo_partly(&mut e, &ids).unwrap();
    assert_eq!(e.span(target.clip), (10, 20));
    assert_eq!(e.project().curve(pan).unwrap().at(100.), 0.5);
    assert_eq!(left.len(), 1);
}

#[test]
fn a_region_stays_with_its_ride_after_another_action_was_undone() {
    let mut e = editor(0);
    let (target, pan) = region_with_a_peak(&mut e);
    let (ids, _) = as_agent(&mut e, |e| {
        e.group("Two things", |e| {
            e.begin_action("move_regions");
            let mode = crate::DragMode::Overlap;
            e.drag_regions_with_automation(&[target], false, false, mode, &|_, _| None)?;
            e.begin_action("add_marker");
            e.add_marker(0, "Start")
        })
        .unwrap();
    });
    e.undo_agent_actions(&ids, agent(2), &[1], &[2], |_| Ok(()))
        .unwrap();
    assert!(e.project().markers().is_empty());
    change_peak(&mut e, pan, 35);
    let edited = e.project().points(pan);
    assert!(undo_partly(&mut e, &ids).is_err());
    assert_eq!(e.span(target.clip), (30, 40));
    assert_eq!(e.project().points(pan), edited);
}

#[test]
fn a_region_that_moved_twice_stays_with_the_ride_of_the_second_time() {
    let mut e = editor(0);
    let (target, _) = region_with_a_peak(&mut e);
    let [b, c] = ["Bass", "Pad"].map(|name| e.synth_track(name));
    let pan = Automated::Pan(b);
    e.add_points(pan, &[(10, 0.), (15, 1.), (20, 0.)]).unwrap();
    let (ids, _) = as_agent(&mut e, |e| {
        e.group("Two moves", |e| {
            e.begin_action("move_regions");
            e.move_clips(&[to(target.clip, b, 10)])?;
            e.begin_action("move_regions");
            let second = [to(target.clip, c, 30)];
            let mode = crate::DragMode::Overlap;
            e.drag_regions_with_automation(&second, false, false, mode, &|_, _| None)
        })
        .unwrap();
    });
    change_peak(&mut e, Automated::Pan(c), 35);
    let after = e.project().clone();
    assert!(undo_partly(&mut e, &ids).is_err());
    assert_eq!(e.project(), &after);
}

#[test]
fn a_region_stays_with_its_ride_after_undo_and_redo() {
    let mut e = editor(0);
    let (target, pan) = region_with_a_peak(&mut e);
    // With these no point comes or goes, which alone would hold everything back.
    e.add_points(pan, &[(0, 0.), (40, 0.)]).unwrap();
    let (ids, _) = as_agent(&mut e, |e| {
        let mode = crate::DragMode::Overlap;
        e.drag_regions_with_automation(&[target], false, false, mode, &|_, _| None)
            .unwrap()
    });
    let last = |e: &Editor| e.history().last().unwrap().id;
    e.undo_agent_changes(&ids, agent(2), 1).unwrap();
    let undo = last(&e);
    e.undo_agent_changes(&[undo], agent(3), 2).unwrap();
    let redo = last(&e);
    change_peak(&mut e, pan, 35);
    let after = e.project().clone();
    let result = e.undo_agent_partly(&[redo], agent(4), 3, |_| Ok(()));
    assert!(result.is_err());
    assert_eq!(e.project(), &after);
}

#[test]
fn a_new_ride_stays_with_its_region_after_undo_and_redo() {
    let mut e = editor(0);
    let (target, _) = region_with_a_peak(&mut e);
    let [b, c] = ["Bass", "Pad"].map(|name| e.synth_track(name));
    let name = e.project().track(c).unwrap().name.clone();
    let (ids, _) = as_agent(&mut e, |e| {
        e.group("Two things", |e| {
            e.rename_track(c, "Strings")?;
            let mode = crate::DragMode::Overlap;
            let there = [to(target.clip, b, 30)];
            e.drag_regions_with_automation(&there, false, false, mode, &|_, _| None)
        })
        .unwrap();
    });
    let last = |e: &Editor| e.history().last().unwrap().id;
    e.undo_agent_changes(&ids, agent(2), 1).unwrap();
    let undo = last(&e);
    e.undo_agent_changes(&[undo], agent(3), 2).unwrap();
    let redo = last(&e);
    e.move_clips(&[to(target.clip, b, 31)]).unwrap();
    let points = e.project().points.clone();
    e.undo_agent_partly(&[redo], agent(4), 3, |_| Ok(()))
        .unwrap();
    assert_eq!(e.project().track(c).unwrap().name, name);
    assert_eq!(e.span(target.clip), (31, 41));
    assert_eq!(e.project().points, points);
}

#[test]
fn moved_sections_go_back_with_all_that_is_in_them_or_not_at_all() {
    let mut anna = editor(0);
    let track = anna.synth_track("Kontakt");
    let [a, b] = ["Verse", "Chorus"].map(|name| anna.add_song_section(name, BAR).unwrap());
    let clips = [0, BAR].map(|start| anna.chords(track, start, BAR));
    let (ids, ()) = as_agent(&mut anna, |e| e.move_song_sections(&[b], Some(a)).unwrap());
    assert_eq!(anna.span(clips[1]).0, 0);
    anna.move_clips(&[to(clips[0], track, 3 * BAR)]).unwrap();
    let before = anna.project().clone();
    assert!(undo_partly(&mut anna, &ids).is_err());
    assert_eq!(*anna.project(), before);
}

#[test]
fn microphones_stay_in_phase_also_if_their_group_was_unlocked_since() {
    let mut anna = editor(0);
    let tracks = [0, 1].map(|_| anna.audio_track());
    let clips = [0, 1].map(|i| {
        let new = two_bars(i);
        (anna.add_recording(tracks[usize::from(i)], new, 0, 0, "Kit")).unwrap()
    });
    let group = anna.add_group("Kit", 1, &tracks).unwrap();
    let locked = crate::Field::GROUP_QUANTIZE_LOCKED;
    anna.set_group_setting(group, locked, true).unwrap();
    let pin = |heard_at| crate::FlexPoint {
        frame: 24_000,
        heard_at,
    };
    let (ids, new) = as_agent(&mut anna, |e| {
        e.group("Pin", |e| {
            e.flex(clips[0], &[pin(25_000)], "Move")?;
            e.add_track(TrackKind::Audio, "Room", None)
        })
        .unwrap()
    });
    anna.set_group_setting(group, locked, false).unwrap();
    anna.flex(clips[1], &[pin(26_000)], "Move").unwrap();
    let before = anna.project().clone();
    let left = undo_partly(&mut anna, &ids).unwrap();
    assert!(anna.project().track(new).is_none());
    for clip in clips {
        let source = before.clip(clip).unwrap().source;
        assert_eq!(anna.project().flex(source), before.flex(source));
    }
    let regions = clips.map(crate::HistoryObject::Region);
    assert!(regions.iter().all(|region| left[0].0.contains(region)));
}

/// A recording that another region shows as well gets a new source with the markers that
/// stay, while the other microphone loses one of its own.
#[test]
fn microphones_stay_in_phase_if_only_one_of_them_got_a_new_source() {
    let mut anna = editor(0);
    let tracks = [0, 1].map(|_| anna.audio_track());
    let clips = [0, 1].map(|i| {
        let new = two_bars(i);
        (anna.add_recording(tracks[usize::from(i)], new, 0, 0, "Kit")).unwrap()
    });
    let group = anna.add_group("Kit", 1, &tracks).unwrap();
    let locked = crate::Field::GROUP_QUANTIZE_LOCKED;
    anna.set_group_setting(group, locked, true).unwrap();
    let pins = [(24_000, 25_000), (72_000, 73_000)].map(|(a, b)| crate::FlexPoint::new(a, b));
    anna.flex(clips[0], &pins, "Move").unwrap();
    anna.copy_clips(&[to(clips[1], tracks[1], 4 * BAR)], true)
        .unwrap();
    let (ids, new) = as_agent(&mut anna, |e| {
        e.group("Unpin", |e| {
            e.delete_flex_markers(clips[0], &[72_000])?;
            e.add_track(TrackKind::Audio, "Room", None)
        })
        .unwrap()
    });
    anna.set_group_setting(group, locked, false).unwrap();
    let moved = crate::FlexPoint::new(24_000, 26_000);
    anna.flex(clips[1], &[moved], "Move").unwrap();
    let before = anna.project().clone();
    let left = undo_partly(&mut anna, &ids).unwrap();
    assert!(anna.project().track(new).is_none());
    for clip in clips {
        let source = before.clip(clip).unwrap().source;
        assert_eq!(anna.project().flex(source), before.flex(source));
    }
    let regions = clips.map(crate::HistoryObject::Region);
    assert!(regions.iter().all(|region| left[0].0.contains(region)));
}

#[test]
fn the_move_onto_my_track_is_mine_even_if_the_region_is_bens() {
    let mut band = Band::new(2);
    let their_track = band.editors[1]
        .add_track(TrackKind::Instrument, "Old", None)
        .unwrap();
    let clip = band.editors[1].chords(their_track, 0, BAR);
    band.sync_all();
    let anna = &mut band.editors[0];
    let (add, mine) = as_agent(anna, |e| {
        e.add_track(TrackKind::Instrument, "New", None).unwrap()
    });
    anna.set_agent(Some(agent(2)));
    anna.move_clips(&[to(clip, mine, 0)]).unwrap();
    anna.set_agent(None);
    let moved = anna.history().last().unwrap().id;
    let why = anna.undo_agent_changes(&add, agent(3), 1).unwrap_err();
    assert!(
        matches!(why,EditError::UndoBlocked{blocking:Some(id),..} if id==moved),
        "{why}"
    );
    anna.undo_agent_changes(&[moved], agent(4), 2).unwrap();
    anna.undo_agent_changes(&add, agent(5), 1).unwrap();
    assert_eq!(anna.project().clip(clip).unwrap().track, their_track);
}

#[test]
fn another_persons_notes_keep_the_instrument() {
    let (mut band, track, clip) = pair();
    let (ids, _) = as_agent(&mut band.editors[0], |e| {
        e.add_slot(
            track,
            crate::Device::Instrument {
                number: 0,
                name: "Synth".into(),
            },
            None,
            None,
        )
        .unwrap()
    });
    band.sync_all();
    let ben = &mut band.editors[1];
    let source = ben.project().clip(clip).unwrap().source;
    ben.add_notes(source, &[note(BEAT, BEAT, 70)]).unwrap();
    band.sync_all();
    let error = band.editors[0]
        .undo_agent_changes(&ids, agent(2), 1)
        .unwrap_err();
    assert!(
        error.to_string().contains("Ben") && error.to_string().contains("instrument"),
        "{error}"
    );
}

#[test]
fn the_instrument_of_a_region_can_be_on_another_track() {
    let (mut band, track, clip) = pair();
    let organ = crate::Device::Plugin(crate::Plugin {
        format: crate::PluginFormat::Vst3,
        id: String::new(),
        class_id: [5; 16],
        name: "Organ".into(),
        vendor: String::new(),
        version: "1".into(),
        is_instrument: true,
    });
    band.editors[0].add_slot(track, organ, None, None).unwrap();
    band.sync_all();
    // Anna's plug-in goes on playing it there.
    let ben = &mut band.editors[1];
    let other = ben.add_track(TrackKind::Instrument, "Ben", None).unwrap();
    ben.move_clips(&[to(clip, other, 0)]).unwrap();
    band.sync_all();
    let (ids, _) = as_agent(&mut band.editors[0], |e| {
        let synth = crate::Device::Instrument {
            number: 0,
            name: "Synth".into(),
        };
        e.add_slot(other, synth, None, None).unwrap()
    });
    band.sync_all();
    let ben = &mut band.editors[1];
    let region = ben.project().clip(clip).unwrap().clone();
    assert_eq!((region.track, region.sound_from), (other, track));
    let anna = &mut band.editors[0];
    anna.add_notes(region.source, &[note(BEAT, BEAT, 70)])
        .unwrap();
    // They are not heard through the synth.
    anna.undo_agent_changes(&ids, agent(2), 1).unwrap();
}

/// What others do between two changes of a step is no work of that step.
#[test]
fn a_step_is_compared_without_what_others_did_meanwhile() {
    let (mut anna, mut ben) = (editor(0), editor(1));
    let track = anna.add_track(TrackKind::Instrument, "", None).unwrap();
    let clip = anna.add_midi_clip(track, 0, BAR, "").unwrap();
    let source = anna.project().clip(clip).unwrap().source;
    let mut number = 0;
    let mut send = |from: &mut Editor, to: &mut Editor| {
        let changes = from.take_outgoing();
        to.receive(changes.into_iter().map(|change| {
            number += 1;
            (number, change)
        }))
        .unwrap();
    };
    send(&mut anna, &mut ben);
    let mut ids = Vec::new();
    for (key, theirs) in [(60, 72), (64, 76)] {
        anna.add_notes(source, &[note(0, BEAT, key)]).unwrap();
        ids.push(anna.history().last().unwrap().id);
        send(&mut anna, &mut ben);
        ben.add_notes(source, &[note(BEAT, BEAT, theirs)]).unwrap();
        send(&mut ben, &mut anna);
    }
    let (before, after) = anna.projects_around(&ids).unwrap();
    let keys = |p: &Project| p.notes(source).iter().map(|n| n.key).collect::<Vec<_>>();
    assert_eq!(keys(&before), [72]);
    assert_eq!(keys(&after), [60, 64, 72]);
}

#[test]
fn remove_then_clear_cannot_hide_half_a_recording() {
    let mut e = editor(0);
    let track = e.audio_track();
    let [verse, chorus] = ["Verse", "Chorus"].map(|name| e.add_song_section(name, BAR).unwrap());
    let clip = e.add_recording(track, two_bars(1), 0, 0, "Voice").unwrap();
    let (ids, ()) = as_agent(&mut e, |e| e.remove_song_sections(&[verse]).unwrap());
    e.set_agent(Some(agent(3205)));
    e.clear_song_sections(&[chorus]).unwrap();
    e.set_agent(None);
    let clear = e.history().last().unwrap().id;
    let error = e.undo_agent_changes(&ids, agent(2), 1).unwrap_err();
    assert!(error.to_string().contains("3205"), "{error}");
    e.undo_agent_changes(&[clear], agent(3), 3205).unwrap();
    e.undo_agent_changes(&ids, agent(4), 1).unwrap();
    assert_eq!(e.span(clip), (0, 2 * BAR));
}

#[test]
fn undo_of_redo_after_the_other_person_took_their_edit_back() {
    for first in [0, 1] {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let clip = e.chords(track, 0, BAR);
        let source = e.project().clip(clip).unwrap().source;
        let n = e.project().notes(source)[0].id;
        let (ids, ()) = as_agent(e, |e| e.move_notes(source, &[n], 0, 2).unwrap());
        e.undo_agent_changes(&ids, agent(2), 1).unwrap();
        let undo = e.history().last().unwrap().id;
        band.sync_all();
        let before = band.editors[0].project().clone();
        band.editors[first].set_clock_correction(1000);
        let (ben, ()) = as_agent(&mut band.editors[1], |e| {
            e.move_notes(source, &[n], 0, 12).unwrap()
        });
        band.editors[0]
            .undo_agent_changes(&[undo], agent(3), 2)
            .unwrap();
        band.sync_all();
        band.editors[1]
            .undo_agent_changes(&ben, agent(2), 1)
            .unwrap();
        band.sync_all();
        band.editors[0]
            .undo_agent_changes(&ids, agent(4), 1)
            .unwrap();
        band.sync_all();
        assert_eq!(band.editors[0].project(), &before);
    }
}

#[test]
fn a_region_hidden_by_undo_is_reported_once_and_comes_back() {
    for first in [0, 1] {
        let mut band = Band::new(2);
        let (ids, track) = as_agent(&mut band.editors[0], |e| {
            e.add_track(TrackKind::Instrument, "Keys", None).unwrap()
        });
        band.sync_all();
        for e in &mut band.editors {
            e.settle_crossings().unwrap();
        }
        band.editors[first].set_clock_correction(1000);
        let anna = &mut band.editors[0];
        anna.undo_agent_changes(&ids, agent(2), 1).unwrap();
        let undo = anna.history().last().unwrap().id;
        let (ben, clip) = as_agent(&mut band.editors[1], |e| {
            e.add_midi_clip(track, BAR, BAR, "Solo").unwrap()
        });
        band.sync(first);
        band.sync_all();
        let e = &mut band.editors[1];
        let news = e.settle_crossings().unwrap();
        assert!(
            news.iter()
                .any(|c| c.outcome == crate::Outcome::Lost && c.changes == ben),
            "{news:?}"
        );
        assert!(e.settle_crossings().unwrap().is_empty());
        band.editors[0]
            .undo_agent_changes(&[undo], agent(3), 2)
            .unwrap();
        band.sync_all();
        assert!(band.editors[1].project().clip(clip).is_some());
    }
}

#[test]
fn a_deleted_marker_follows_its_section_or_reports_the_old_place() {
    for remove in [false, true] {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let [a, b] = ["A", "B"].map(|name| e.add_song_section(name, BAR).unwrap());
        let marker = e.add_marker(BAR + BEAT, "Inside B").unwrap();
        e.delete_markers(&[marker]).unwrap();
        band.sync_all();
        let other = &mut band.editors[1];
        if remove {
            other.remove_song_sections(&[b]).unwrap();
        } else {
            other.move_song_sections(&[b], Some(a)).unwrap();
        }
        band.sync_all();
        let e = &mut band.editors[0];
        let why = undo(e).unwrap();
        let expected = if remove { BAR + BEAT } else { BEAT };
        assert_eq!(e.project().markers()[0].tick, expected);
        assert_eq!(why.contains("old position"), remove, "{why}");
        redo(e).unwrap();
        undo(e).unwrap();
        assert_eq!(e.project().markers()[0].tick, expected);
        band.sync_all();
        let other = &mut band.editors[1];
        undo(other).unwrap();
        assert_eq!(other.project().markers()[0].tick, BAR + BEAT);
        redo(other).unwrap();
        assert_eq!(other.project().markers()[0].tick, expected);
    }
}

/// Also while the server has not told yet what came before the other person's step.
#[test]
fn undo_after_a_redo_does_not_follow_the_section_twice() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let [a, b] = ["A", "B"].map(|name| e.add_song_section(name, BAR).unwrap());
    let marker = e.add_marker(0, "Inside A").unwrap();
    e.delete_markers(&[marker]).unwrap();
    let deleted = e.history().last().unwrap().id;
    undo(e).unwrap();
    e.move_markers(&[marker], BEAT).unwrap();
    e.go_back_to(deleted).unwrap();
    assert!(e.project().markers().is_empty());
    band.sync_all();
    let [e, other] = &mut band.editors[..] else {
        unreachable!()
    };
    other.move_song_sections(&[b], Some(a)).unwrap();
    let seen = e.seen();
    e.receive((seen + 2..).zip(other.take_outgoing())).unwrap();
    assert_eq!(e.seen(), seen);
    for _ in 0..3 {
        undo(e).unwrap();
        assert_eq!(e.project().markers()[0].tick, BAR + BEAT);
        redo(e).unwrap();
    }
}

/// An agent adds a section at the end and something else. Nobody has copied a section there, so
/// nothing moves, also if the two are undone together and redone. `in_part` is the undo of one
/// action, which looks at the others in a copy of the history.
#[test]
fn a_section_that_is_added_beside_other_music_moves_nothing() {
    for n in 0..12 {
        let (together, in_part, taken_back) = (n % 2 == 0, n / 2 % 2 == 0, n / 4);
        let mut e = editor(0);
        let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
        e.add_song_section("A", 8 * BAR).unwrap();
        let region = e.add_midi_clip(track, 10 * BAR, BAR, "R").unwrap();
        let last = |e: &Editor| e.history().last().unwrap().id;
        e.set_agent(Some(agent(9)));
        let delete = |e: &mut Editor| {
            e.begin_action("delete");
            e.delete_clips(&[region])?;
            e.begin_action("add_marker");
            e.add_marker(0, "Start").map(drop)
        };
        e.group("Delete", delete).unwrap();
        let deletion = [last(&e)];

        let section = |e: &mut Editor| e.add_song_section("B", 4 * BAR).map(drop);
        let marker = |e: &mut Editor| e.add_marker(BAR, "Here").map(drop);
        let mut ids = Vec::new();
        e.set_agent(Some(agent(1)));
        if together {
            let both = |e: &mut Editor| {
                e.begin_action("add_section");
                section(e)?;
                e.begin_action("add_marker");
                marker(e)
            };
            e.group("Both", both).unwrap();
        } else {
            section(&mut e).unwrap();
            ids.push(last(&e));
            marker(&mut e).unwrap();
        }
        ids.push(last(&e));
        e.set_agent(None);
        for task in 1..=taken_back {
            e.undo_agent_changes(&ids, agent(task + 1), task).unwrap();
            ids = vec![last(&e)];
        }

        let ok = |_: &_| Ok(());
        let told = match in_part {
            true => e.undo_agent_actions(&deletion, agent(10), &[9], &[1], ok),
            false => e.undo_agent_changes_checked(&deletion, agent(10), &[9], ok),
        };
        check(&e);
        let at = e.project().clip(region).unwrap().start / BAR;
        let case = format!("{together} {in_part} {taken_back} {told:?}");
        assert_eq!((at, told.unwrap().len()), (10, 0), "{case}");
    }
}

/// It had been deleted once, and the sections have moved since.
#[test]
fn undo_of_a_copied_section_leaves_everything_where_it_was() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let a = e.add_song_section("A", 4 * BAR).unwrap();
    let track = e.synth_track("Serum");
    let clip = e.chords(track, BAR, 4 * BAR);
    let marker = e.add_marker(5 * BAR, "After A").unwrap();
    e.group("Delete", |e| {
        e.delete_clips(&[clip])?;
        e.delete_markers(&[marker])
    })
    .unwrap();
    undo(e).unwrap();
    band.sync_all();
    let [e, other] = &mut band.editors[..] else {
        unreachable!()
    };
    // The two new sections have the same place, so one pushes the other, but not the music.
    e.add_song_section("B", BAR).unwrap();
    other.add_song_section("C", BAR).unwrap();
    band.sync_all();
    for e in &mut band.editors {
        let before = heard(e);
        e.copy_song_sections(&[a], None).unwrap();
        let copied = heard(e);
        for _ in 0..2 {
            undo(e).unwrap();
            assert_eq!(heard(e), before);
            redo(e).unwrap();
            assert_eq!(heard(e), copied);
        }
        undo(e).unwrap();
    }
}

/// It was moved out of the section first, and the section has gone elsewhere since.
#[test]
fn what_was_moved_and_then_deleted_comes_back_in_its_section() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let [a, b] = ["A", "B"].map(|name| e.add_song_section(name, BAR).unwrap());
    let track = e.synth_track("Serum");
    let clip = e.chords(track, BAR + BEAT, BEAT);
    let marker = e.add_marker(BAR + BEAT, "Inside B").unwrap();
    let (ids, ()) = as_agent(e, |e| {
        e.move_clips(&[to(clip, track, 5 * BAR)]).unwrap();
        e.move_markers(&[marker], 5 * BAR).unwrap();
        e.delete_clips(&[clip]).unwrap();
        e.delete_markers(&[marker]).unwrap();
    });
    band.sync_all();
    band.editors[1].move_song_sections(&[b], Some(a)).unwrap();
    band.sync_all();
    let e = &mut band.editors[0];
    undo_partly(e, &ids).unwrap();
    assert_eq!(e.project().clip(clip).unwrap().start, BEAT);
    assert_eq!(e.project().markers()[0].tick, BEAT);
}

#[test]
fn a_pan_change_keeps_only_the_pan_on_a_strip() {
    let mut e = editor(0);
    let t = e.audio_track();
    let old = e.project().track(t).unwrap().clone();
    let (ids, ()) = as_agent(&mut e, |e| {
        e.group("Mix", |e| {
            e.rename_track(t, "New")?;
            e.set_pan(t, 0.2)?;
            e.set_volume(t, -5.0)
        })
        .unwrap()
    });
    e.set_pan(t, -0.1).unwrap();
    let left = undo_partly(&mut e, &ids).unwrap();
    assert_eq!(left.len(), 1);
    let mut expected = old.clone();
    expected.pan = -0.1;
    assert_eq!(*e.project().track(t).unwrap(), expected);
    e.undo(UndoScope::Everything).unwrap();
    e.undo_agent_changes(&ids, agent(3), 1).unwrap();
    assert_eq!(*e.project().track(t).unwrap(), old);
}

/// Compares with a song in which nothing was deleted.
#[test]
fn what_comes_back_stands_where_it_would_if_it_had_stayed() {
    let mut compared = 0;
    for seed in 0..400 {
        let mut rng = SplitMix64(seed);
        // Also behind the last section.
        let at = rng.below(20) as Ticks * BEAT + BEAT / 4;
        let song = |people| {
            let mut band = Band::new(people);
            let e = &mut band.editors[0];
            for name in ["A", "B", "C", "D"] {
                e.add_song_section(name, BAR).unwrap();
            }
            let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
            for bar in 0..6 {
                e.add_midi_clip(track, bar * BAR, BEAT / 8, "").unwrap();
            }
            let clip = e.add_midi_clip(track, at, BEAT / 4, "Solo").unwrap();
            let marker = e.add_marker(at, "Solo").unwrap();
            (band, clip, marker)
        };
        let ((mut band, clip, marker), (mut stays, ..)) = (song(2), song(1));
        band.editors[0]
            .group("Delete", |e| {
                e.delete_clips(&[clip])?;
                e.delete_markers(&[marker])
            })
            .unwrap();
        band.sync_all();
        for _ in 0..1 + rng.below(4) {
            let kind = rng.below(6);
            let [a, b, length] = [8, 8, 5].map(|n| rng.below(n) as usize);
            let length = (1 + length as Ticks) * BEAT;
            for e in [&mut band.editors[1], &mut stays.editors[0]] {
                let sections = e.project().song_sections().to_vec();
                if sections.is_empty() {
                    continue;
                }
                let of = &sections[a % sections.len()];
                let before = sections.get(b % (sections.len() + 1)).map(|s| s.id);
                // Not everything is possible.
                let _ = match kind {
                    0 => e.move_song_sections(&[of.id], before),
                    1 => e.copy_song_sections(&[of.id], before).map(drop),
                    2 => e.remove_song_sections(&[of.id]),
                    3 => e.resize_song_section(of.id, length),
                    4 => e.split_song_section(of.id, of.start + length).map(drop),
                    _ => e.add_song_section("", length).map(drop),
                };
            }
        }
        band.sync_all();
        undo(&mut band.editors[0]).unwrap();
        band.sync_all();
        let places = |e: &Editor| {
            let markers = e.project().markers();
            let marker = markers.iter().find(|m| m.id == marker)?;
            Some((e.project().clip(clip)?.start, marker.tick))
        };
        // Its section can have been removed.
        if let Some(expected) = places(&stays.editors[0]) {
            assert_eq!(places(&band.editors[0]), Some(expected), "seed {seed}");
            compared += 1;
        }
    }
    assert!(compared > 300);
}

#[test]
fn a_region_that_was_moved_while_somebody_deleted_it_moves_once() {
    for [first, late] in [[0, 0], [0, 1], [1, 0], [1, 1]] {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let [a, b] = ["A", "B"].map(|name| e.add_song_section(name, BAR).unwrap());
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let clip = e.add_midi_clip(track, BAR + BEAT, BEAT, "").unwrap();
        band.sync_all();
        band.editors[late].set_clock_correction(1000);
        band.editors[0].delete_clips(&[clip]).unwrap();
        band.editors[1].move_song_sections(&[b], Some(a)).unwrap();
        band.sync(first);
        band.sync_all();
        undo(&mut band.editors[0]).unwrap();
        band.sync_all();
        let start = band.editors[1].project().clip(clip).unwrap().start;
        assert_eq!(start, BEAT, "{first} {late}");
    }
}

#[test]
fn a_section_comes_back_with_its_music_where_it_is_now() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let a = e.add_song_section("A", BAR).unwrap();
    let b = e.add_song_section("B", BAR).unwrap();
    let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let clip = e.add_midi_clip(track, BEAT, BEAT, "").unwrap();
    e.remove_song_sections(&[a]).unwrap();
    band.sync_all();
    let other = &mut band.editors[1];
    for _ in 0..3 {
        let new = other.add_song_section("C", 2 * BAR).unwrap();
        let first = other.project().song_sections()[0].id;
        other.move_song_sections(&[new], Some(first)).unwrap();
    }
    assert_eq!(other.project().song_sections()[3].id, b);
    band.sync_all();
    let e = &mut band.editors[0];
    undo(e).unwrap();
    let of = e.project().song_sections().iter().find(|s| s.id == a);
    let start = of.unwrap().start;
    assert!(start > 0, "others are before it now");
    assert_eq!(e.project().clip(clip).unwrap().start, start + BEAT);
}

#[test]
fn a_signature_that_cannot_follow_its_section_says_so() {
    for key in [false, true] {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let [a, b] = ["A", "B"].map(|name| e.add_song_section(name, 2 * BAR).unwrap());
        let set = |e: &mut Editor, is_there: bool| match key {
            true => {
                let flats = crate::KeySignature::parse("Eb").unwrap();
                e.set_key(3 * BAR, is_there.then_some(flats), false)
                    .unwrap();
            }
            false => {
                let waltz = crate::TimeSignature::new(3, 4).unwrap();
                let signature = is_there.then_some(waltz);
                e.set_signature(3 * BAR, signature).unwrap();
            }
        };
        set(e, true);
        let before = e.project().clone();
        set(e, false);
        // Nothing has moved yet.
        assert!(!undo(e).unwrap().contains("old position"));
        assert_eq!(e.project(), &before);
        redo(e).unwrap();
        band.sync_all();
        band.editors[1].move_song_sections(&[b], Some(a)).unwrap();
        band.sync_all();
        let why = undo(&mut band.editors[0]).unwrap();
        assert!(why.contains("old position"), "{why}");
    }
}

#[test]
fn two_deletions_of_anything_need_two_undos() {
    let gain = || {
        crate::Device::BuiltIn(crate::BuiltIn {
            effect: 2,
            name: "Gain".to_owned(),
        })
    };
    for [first, late, who] in (0..8).map(|n| [n & 1, n >> 1 & 1, n >> 2]) {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let track = e.audio_track();
        let slot = e.add_slot(track, gain(), None, None).unwrap();
        band.sync_all();
        band.editors[late].set_clock_correction(1000);
        for e in &mut band.editors {
            e.remove_slot(slot).unwrap();
        }
        band.sync(first);
        band.sync_all();
        for (who, is_there) in [(who, false), (1 - who, true)] {
            let label = band.editors[who].undo(UndoScope::Everything).unwrap();
            assert!(label.starts_with("Remove Gain"), "{label}");
            band.sync_all();
            let slot = band.editors[0].project().slot(slot);
            assert_eq!(slot.is_some(), is_there, "{first} {late} {who}");
        }
    }
}

/// To bring a section back behind the others is no more than a new border, also with Go Back.
#[test]
fn go_back_to_another_end_of_the_song_moves_no_music() {
    let mut e = editor(0);
    let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    e.add_song_section("Verse", 4 * BAR).unwrap();
    let last = |e: &Editor| e.history().last().unwrap().id;
    let start = last(&e);
    let clip = e.add_midi_clip(track, 9 * BAR, BAR, "").unwrap();
    let place = |e: &Editor| e.project().clip(clip).map(|clip| clip.start);
    e.delete_clips(&[clip]).unwrap();
    let delete = last(&e);
    e.add_song_section("Outro", 2 * BAR).unwrap();
    let outro = last(&e);
    undo(&mut e).unwrap();
    e.go_back_to(outro).unwrap();
    e.undo_changes(&[delete]).unwrap();
    assert_eq!(place(&e), Some(9 * BAR));

    // As often as she likes.
    e.go_back_to(start).unwrap();
    for _ in 0..3 {
        assert_eq!(place(&e), None);
        undo(&mut e).unwrap();
        assert_eq!(place(&e), Some(9 * BAR));
        redo(&mut e).unwrap();
    }
}

/// Each leaves the deletion of the other one in place. One computer puts that right, once.
#[test]
fn two_undos_of_the_same_deletion_do_not_correct_each_other() {
    for [first, late] in [[0, 0], [0, 1], [1, 0], [1, 1]] {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let clip = e.add_midi_clip(track, 0, BAR, "").unwrap();
        band.sync_all();
        band.editors[late].set_clock_correction(1000);
        for e in &mut band.editors {
            e.delete_clips(&[clip]).unwrap();
        }
        band.sync_all();
        for e in &mut band.editors {
            undo(e).unwrap();
        }
        band.sync(first);
        for _ in 0..5 {
            band.sync_all();
            for e in &mut band.editors {
                e.settle_crossings().unwrap();
            }
        }
        band.sync_all();
        for e in &band.editors {
            assert!(e.project().clip(clip).is_some(), "{first} {late}");
            let steps = e.history.steps.iter().map(|step| &step.change);
            let repairs = steps.filter(|change| change.label == "Restore Shared Deletions");
            assert_eq!(repairs.count(), 1, "{first} {late}");
        }
    }
}

#[test]
fn what_its_maker_took_back_does_not_return_with_the_undo_of_a_deletion() {
    for [first, late] in [[0, 0], [0, 1], [1, 0], [1, 1]] {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let clip = e.add_midi_clip(track, 0, BAR, "").unwrap();
        band.sync_all();
        band.editors[late].set_clock_correction(1000);
        undo(&mut band.editors[0]).unwrap();
        band.editors[1].delete_clips(&[clip]).unwrap();
        band.sync(first);
        band.sync_all();
        let why = undo(&mut band.editors[1]).unwrap();
        assert!(why.contains("also deleted it"), "{why}");
        band.sync_all();
        for e in &mut band.editors {
            e.settle_crossings().unwrap();
        }
        band.sync_all();
        assert!(band.editors[0].project().clip(clip).is_none());
        redo(&mut band.editors[0]).unwrap();
        band.sync_all();
        assert!(band.editors[1].project().clip(clip).is_some());
    }
}

/// Ben deletes a region after Carla has gone back to the song that still had it, but his step is
/// with the others before hers. The song goes by the time, so it stays deleted, and the undo of
/// Anna's older deletion must go by the time, too.
#[test]
fn a_deletion_counts_by_its_time_and_not_by_when_it_arrives() {
    for is_later in [true, false] {
        let mut band = Band::new(3);
        let track = band.editors[0].audio_track();
        let take = band.editors[0].add_recording(track, two_bars(1), 0, 0, "Take");
        let clip = take.unwrap();
        band.sync_all();
        let is_there = |band: &Band| band.editors[0].project().clip(clip).is_some();
        let with_it = band.editors[0].history().last().unwrap().id;
        band.editors[0].delete_clips(&[clip]).unwrap();
        band.sync(0);
        band.sync(2);
        // Ben knows of neither.
        let (ben, carla) = (1, 2);
        band.editors[if is_later { ben } else { carla }].set_clock_correction(1000);
        band.editors[carla].go_back_to(with_it).unwrap();
        band.editors[ben].delete_clips(&[clip]).unwrap();
        let [first, second] = if is_later { [ben, carla] } else { [carla, ben] };
        band.sync(first);
        band.sync(second);
        band.sync_all();
        assert_eq!(is_there(&band), !is_later);
        if !is_later {
            // Carla has brought it back after both, so this deletion is Anna's alone.
            band.editors[0].set_clock_correction(2000);
            band.editors[0].delete_clips(&[clip]).unwrap();
            undo(&mut band.editors[0]).unwrap();
            band.sync_all();
            assert!(is_there(&band));
            continue;
        }
        let why = undo(&mut band.editors[0]).unwrap();
        band.sync_all();
        assert!(!is_there(&band), "Ben's deletion is gone");
        assert!(why.contains("Ben has also deleted it"), "{why}");
        undo(&mut band.editors[ben]).unwrap();
        band.sync_all();
        assert!(is_there(&band));
    }
}

/// Carla's Go Back is older than Ben's deletion, but her redo of it is newer and has brought the
/// region back. So a last deletion is Anna's alone, and her undo brings the region back.
#[test]
fn a_redo_counts_by_its_own_time() {
    let mut band = Band::new(3);
    let [anna, ben, carla] = [0, 1, 2];
    let track = band.editors[anna].audio_track();
    let take = band.editors[anna].add_recording(track, two_bars(1), 0, 0, "Take");
    let clip = take.unwrap();
    band.sync_all();
    let is_there = |band: &Band| band.editors[anna].project().clip(clip).is_some();
    let with_it = band.editors[anna].history().last().unwrap().id;
    band.editors[anna].delete_clips(&[clip]).unwrap();
    band.sync(anna);
    band.sync(carla);
    band.editors[carla].go_back_to(with_it).unwrap();
    band.editors[ben].set_clock_correction(1000);
    band.editors[ben].delete_clips(&[clip]).unwrap();
    undo(&mut band.editors[carla]).unwrap();
    band.editors[carla].set_clock_correction(2000);
    band.editors[carla].redo(UndoScope::Edits).unwrap();
    band.sync(ben);
    band.sync(carla);
    band.sync_all();
    assert!(is_there(&band));
    band.editors[anna].set_clock_correction(3000);
    band.editors[anna].delete_clips(&[clip]).unwrap();
    undo(&mut band.editors[anna]).unwrap();
    assert!(is_there(&band));
}

/// Anna redoes her deletion, and the song still goes by Ben's, which is newer. That does not make
/// his any newer: after Carla's Go Back only Anna's redo is left, and she can undo it.
#[test]
fn a_redo_makes_nothing_of_others_newer() {
    let mut band = Band::new(3);
    let [anna, ben, carla] = [0, 1, 2];
    let track = band.editors[anna].audio_track();
    let take = band.editors[anna].add_recording(track, two_bars(1), 0, 0, "Take");
    let clip = take.unwrap();
    band.sync_all();
    let is_there = |band: &Band| band.editors[anna].project().clip(clip).is_some();
    let with_it = band.editors[anna].history().last().unwrap().id;
    band.editors[anna].delete_clips(&[clip]).unwrap();
    band.editors[ben].set_clock_correction(1000);
    band.editors[ben].delete_clips(&[clip]).unwrap();
    band.sync(anna);
    band.sync(ben);
    band.sync_all();
    undo(&mut band.editors[anna]).unwrap();
    band.sync_all();
    assert!(!is_there(&band));
    band.editors[carla].set_clock_correction(2000);
    band.editors[carla].go_back_to(with_it).unwrap();
    band.editors[anna].set_clock_correction(3000);
    band.editors[anna].redo(UndoScope::Edits).unwrap();
    band.sync(carla);
    band.sync_all();
    undo(&mut band.editors[anna]).unwrap();
    assert!(is_there(&band));
}

/// Ben's agent has cut a region and deleted the half. He undoes the deletion alone, redoes it and
/// undoes it again, and the cut stays. So the redo is no deletion of the half any more, and Anna
/// gets it back when she undoes her own.
#[test]
fn a_redo_of_one_action_does_not_count_when_it_is_undone_again() {
    let mut band = Band::new(3);
    let [anna, ben, carla] = [0, 1, 2];
    let e = &mut band.editors[anna];
    let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let clip = e.chords(track, 0, 2 * BAR);
    band.sync_all();
    let ok = |_: &Project| Ok(());
    let e = &mut band.editors[ben];
    let (ids, half) = as_agent(e, |e| {
        e.group("Cut and delete", |e| {
            e.begin_action("split_regions");
            let half = e.split_clips(&[clip], BAR)?[0];
            e.begin_action("delete_regions");
            e.delete_clips(&[half])?;
            Ok(half)
        })
        .unwrap()
    });
    e.undo_agent_actions(&ids, agent(2), &[1], &[2], ok)
        .unwrap();
    let with_it = e.history().last().unwrap().id;
    band.sync_all();
    let is_there = |band: &Band| band.editors[anna].project().clip(half).is_some();
    assert!(is_there(&band));
    band.editors[anna].delete_clips(&[half]).unwrap();
    band.sync(anna);
    band.sync(carla);
    band.editors[carla].set_clock_correction(1000);
    band.editors[carla].go_back_to(with_it).unwrap();
    band.sync(carla);
    // Ben knows of neither.
    let e = &mut band.editors[ben];
    e.set_clock_correction(2000);
    e.undo_agent_changes(&[with_it], agent(3), 2).unwrap();
    e.undo_agent_actions(&ids, agent(4), &[1], &[2], ok)
        .unwrap();
    band.sync_all();
    assert!(is_there(&band));
    band.editors[anna].set_clock_correction(3000);
    band.editors[anna].delete_clips(&[half]).unwrap();
    undo(&mut band.editors[anna]).unwrap();
    band.sync_all();
    assert!(is_there(&band));
}

/// One action of a step was undone, then the rest that was still there, and then both were redone.
/// So the step is whole again, and what it has made and another one has deleted comes back with
/// the undo of that deletion.
#[test]
fn what_a_step_has_made_comes_back_after_its_actions_were_undone_and_redone() {
    let mut e = editor(0);
    let ok = |_: &Project| Ok(());
    let last = |e: &Editor| e.history().last().unwrap().id;
    let add = |e: &mut Editor, tick| {
        e.begin_action("add_marker");
        e.add_marker(tick, "Here")
    };
    let (made, marker) = as_agent(&mut e, |e| {
        e.group("Mark", |e| {
            add(e, 0)?;
            add(e, BAR)?;
            add(e, 2 * BAR)
        })
        .unwrap()
    });
    e.set_agent(Some(agent(2)));
    e.group("Arrange", |e| {
        add(e, 3 * BAR)?;
        e.begin_action("delete_marker");
        e.delete_markers(&[marker])
    })
    .unwrap();
    e.set_agent(None);
    let deletion = [e.history().last().unwrap().id];
    e.undo_agent_actions(&made, agent(3), &[1], &[1], ok)
        .unwrap();
    let first = last(&e);
    // The third one is not there any more, so this leaves it alone.
    let left = e.undo_agent_partly(&made, agent(4), 1, ok).unwrap();
    assert!(!left.is_empty());
    let rest = last(&e);
    assert!(e.project().markers().iter().all(|m| m.tick == 3 * BAR));
    e.undo_agent_changes(&[rest], agent(5), 4).unwrap();
    e.undo_agent_changes(&[first], agent(6), 3).unwrap();
    assert_eq!(e.project().markers().len(), 3);
    let left = e.undo_agent_actions(&deletion, agent(7), &[2], &[2], ok);
    assert!(left.unwrap().is_empty());
    assert!(e.project().markers().iter().any(|m| m.id == marker));
}

/// Ben's agent has moved a region twice in one step, and he undoes the second move. Carla deletes it
/// and undoes that. It is where the first move had put it and has followed no section, so it stays
/// there when Anna undoes her move of the sections.
#[test]
fn a_region_stays_where_one_action_has_put_it_when_the_sections_go_back() {
    let mut band = Band::new(3);
    let [anna, ben, carla] = [0, 1, 2];
    let e = &mut band.editors[anna];
    let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let intro = e.add_song_section("Intro", 4 * BAR).unwrap();
    let verse = e.add_song_section("Verse", 4 * BAR).unwrap();
    band.sync_all();
    let e = &mut band.editors[anna];
    e.move_song_sections(&[verse], Some(intro)).unwrap();
    // Ben does not know of that yet.
    let e = &mut band.editors[ben];
    e.set_clock_correction(1000);
    let clip = e.add_midi_clip(track, 0, BEAT, "Riff").unwrap();
    let (ids, ()) = as_agent(e, |e| {
        e.group("Two moves", |e| {
            e.begin_action("move_regions");
            e.move_clips(&[to(clip, track, BAR)])?;
            e.begin_action("move_regions");
            e.move_clips(&[to(clip, track, 2 * BAR)])
        })
        .unwrap();
    });
    band.sync_all();
    band.editors[ben]
        .undo_agent_actions(&ids, agent(2), &[1], &[2], |_| Ok(()))
        .unwrap();
    // And Carla not of his undo.
    let e = &mut band.editors[carla];
    e.set_clock_correction(2000);
    e.group("Move and delete", |e| {
        e.move_clips(&[to(clip, track, 3 * BAR)])?;
        e.delete_clips(&[clip])
    })
    .unwrap();
    band.sync(carla);
    band.sync(ben);
    band.sync_all();
    for who in [carla, anna] {
        undo(&mut band.editors[who]).unwrap();
        band.sync_all();
        assert_eq!(band.editors[anna].span(clip).0, BAR);
    }
}

/// One takes back what they have made while the other one uses it. The other one is told, and
/// a redo brings back all of both.
#[test]
fn redo_brings_back_what_somebody_used_meanwhile() {
    type Use = fn(&mut Editor, TrackId, ObjectId) -> Result<(), EditError>;
    let gain = || {
        crate::Device::BuiltIn(crate::BuiltIn {
            effect: 2,
            name: "Gain".to_owned(),
        })
    };
    let sampler = || Device::Instrument {
        number: 2,
        name: "Sampler".to_owned(),
    };
    let uses: [(usize, Use); 14] = [
        (0, |e, track, bus| e.add_send(track, TrackId(bus)).map(drop)),
        (0, |e, track, bus| e.set_output(&[track], TrackId(bus))),
        (0, |e, _, bus| e.set_volume(TrackId(bus), -6.0)),
        (0, |e, track, bus| {
            let slot = e.project().strips[&track][0].id;
            e.set_side_chain(&[slot], Some(TrackId(bus)))
        }),
        (0, |e, _, bus| {
            let point = [(0, -3.0)];
            let of = Automated::Volume(TrackId(bus));
            e.add_points(of, &point).map(drop)
        }),
        (1, |e, _, slot| {
            e.turn_knobs(SlotId(slot), &[(1, Some(0.5))])
        }),
        (1, |e, _, slot| e.bypass_slot(SlotId(slot), true)),
        (1, |e, track, slot| e.move_slot(SlotId(slot), track, 0)),
        (1, |e, _, slot| {
            let of = Automated::Knob(SlotId(slot), 1);
            e.add_points(of, &[(0, 0.5)]).map(drop)
        }),
        (2, |e, _, send| e.set_send_level(crate::SendId(send), -9.0)),
        (2, |e, _, send| {
            let of = Automated::Level(crate::SendId(send));
            e.add_points(of, &[(0, -3.0)]).map(drop)
        }),
        (2, |e, _, send| e.bypass_send(crate::SendId(send), true)),
        (3, |e, _, slot| {
            let zone = Zone::new(hash(2), 48_000);
            e.add_zone(SlotId(slot), zone).map(drop)
        }),
        (4, |e, _, zone| {
            let id = crate::ZoneId(zone);
            let zone = *e.project().zone(id).unwrap().1;
            e.change_zone(id, Zone { pan: 0.4, ..zone })
        }),
    ];
    for (i, (what, using)) in uses.into_iter().enumerate() {
        for first in [0, 1] {
            let mut band = Band::new(2);
            let e = &mut band.editors[0];
            let [a, b] = [(); 2].map(|()| e.audio_track());
            e.add_slot(a, gain(), None, None).unwrap();
            let keys = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
            let old = e.add_slot(keys, sampler(), None, None).unwrap();
            let delay = e.add_track(TrackKind::Bus, "Delay", None).unwrap();
            band.sync_all();
            for e in &mut band.editors {
                e.settle_crossings().unwrap();
            }
            let anna = &mut band.editors[0];
            let made = match what {
                0 => anna.add_track(TrackKind::Bus, "Reverb", None).unwrap().0,
                1 => anna.add_slot(b, gain(), None, None).unwrap().0,
                2 => anna.add_send(b, delay).unwrap().0,
                3 => anna.add_slot(keys, sampler(), None, None).unwrap().0,
                _ => anna.add_zone(old, Zone::new(hash(1), 48_000)).unwrap().0,
            };
            band.sync_all();
            let [anna, ben] = &mut band.editors[..] else {
                unreachable!()
            };
            using(ben, a, made).unwrap();
            let both = ben.project().clone();
            anna.undo(UndoScope::Everything).unwrap();
            band.sync(first);
            band.sync_all();
            let told = band.editors[1].settle_crossings().unwrap();
            let told: Vec<_> = told.iter().map(|c| c.outcome).collect();
            assert_eq!(told, [crate::Outcome::Lost], "use {i}");
            assert!(band.editors[0].settle_crossings().unwrap().is_empty());
            band.editors[0].redo(UndoScope::Everything).unwrap();
            band.sync_all();
            assert_eq!(band.editors[1].project(), &both, "use {i}");
        }
    }
}

#[test]
fn an_edit_of_notes_is_undone_where_they_are_still_played() {
    for (how, by) in [(0, 0), (0, 1), (1, 0), (1, 1), (2, 0), (2, 1)] {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let [a, b] = ["One", "Two"].map(|n| e.add_track(TrackKind::Instrument, n, None).unwrap());
        let clip = e.chords(a, 0, BAR);
        let copy = e.copy_clips(&[to(clip, b, BAR)], true).unwrap()[0];
        let source = e.project().clip(clip).unwrap().source;
        let before = e.project().notes(source);
        let notes: Vec<_> = before.iter().map(|n| n.id).collect();
        let (ids, ()) = as_agent(e, |e| e.move_notes(source, &notes, 0, 2).unwrap());
        band.sync_all();
        let other = &mut band.editors[by];
        match how {
            0 => other.delete_clips(&[copy]).unwrap(),
            1 => other.delete_tracks(&[b]).unwrap(),
            _ => other.make_independent(&[copy]).unwrap(),
        }
        band.sync_all();
        let e = &mut band.editors[0];
        let left = e
            .undo_agent_changes_checked(&ids, agent(2), &[1], |_| Ok(()))
            .unwrap();
        check(e);
        assert_eq!(e.project().notes(source), before);
        // The independent region keeps the new notes, and the answer says so.
        assert_eq!(left.len(), usize::from(how == 2), "{left:?}");
        let things = left.iter().flat_map(|(things, _)| things);
        assert!(things.eq((how == 2).then_some(&crate::HistoryObject::Region(copy))));
    }
}

/// Only the edit itself, made again in the copy, can go with it.
#[test]
fn a_later_edit_of_a_copy_does_not_hide_that_undo_changes_nothing() {
    let mut e = editor(0);
    let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let clip = e.add_midi_clip(track, 0, BAR, "").unwrap();
    let source = e.project().clip(clip).unwrap().source;
    let notes = [note(0, BEAT, 60), note(BEAT, BEAT, 62)];
    let notes = e.add_notes(source, &notes).unwrap();
    let mut ids = Vec::new();
    for task in 1..=3 {
        e.set_agent(Some(agent(task)));
        match task {
            1 => e.delete_notes(source, &notes[1..]).unwrap(),
            2 => e.make_independent(&[clip]).unwrap(),
            _ => {
                let own = e.project().clip(clip).unwrap().source;
                e.add_notes(own, &[note(2 * BEAT, BEAT, 67)]).unwrap();
            }
        }
        ids.push(e.history().last().unwrap().id);
    }
    e.set_agent(None);
    let error = e.undo_agent_changes_checked(&[ids[2], ids[0]], agent(4), &[3, 1], |_| Ok(()));
    assert!(
        matches!(error, Err(EditError::UndoBlocked { .. })),
        "{error:?}"
    );
    e.undo_agent_changes_checked(&[ids[2], ids[1], ids[0]], agent(4), &[3, 2, 1], |_| Ok(()))
        .unwrap();
    assert_eq!(e.project().clip(clip).unwrap().source, source);
    assert_eq!(e.project().notes(source).len(), 2);
}

#[test]
#[ignore = "measures a long history on demand"]
fn timings_in_a_long_history() {
    use std::time::{Duration, Instant};
    fn timed<R>(most: u64, what: &str, gesture: impl FnOnce() -> R) -> R {
        let start = Instant::now();
        let result = gesture();
        let time = start.elapsed();
        println!("{what:40} {time:>10.1?}");
        assert!(time < Duration::from_millis(most), "{what}: {time:?}");
        result
    }
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let names = ["A", "B", "C", "D"];
    let sections = names.map(|name| e.add_song_section(name, 32 * BAR).unwrap());
    let mut clips = Vec::new();
    for _ in 0..16 {
        let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
        for i in 0..63 {
            clips.push(e.chords(track, 4 * i * BAR, 4 * BAR));
        }
    }
    let of = Automated::Volume(TrackId::OUTPUT);
    let points: Vec<_> = (0..20_000).map(|i| (i * 300, -(i % 24) as f64)).collect();
    let points = e.add_points(of, &points).unwrap();
    // So that each of them has a place that was written later.
    (e.move_song_sections(&[sections[3]], Some(sections[1]))).unwrap();
    let mut rng = SplitMix64(5);
    while e.history_len() < 50_000 {
        let clip = clips[rng.below(clips.len() as u64) as usize];
        e.rename_clips(&[clip], &e.history_len().to_string())
            .unwrap();
        if rng.below(4) == 0 {
            e.undo(UndoScope::Edits).unwrap();
        }
    }
    band.sync_all();
    for e in &mut band.editors {
        e.settle_crossings().unwrap();
    }
    let e = &mut band.editors[0];
    timed(50, "rename a region", || {
        e.rename_clips(&clips[..1], "X").unwrap()
    });
    timed(50, "Cmd-Z", || e.undo(UndoScope::Edits).unwrap());
    timed(50, "redo", || e.redo(UndoScope::Edits).unwrap());
    timed(50, "delete all regions", || e.delete_clips(&clips).unwrap());
    timed(100, "Cmd-Z", || e.undo(UndoScope::Edits).unwrap());
    timed(100, "redo", || e.redo(UndoScope::Edits).unwrap());
    band.sync_all();
    let section = [sections[2]];
    (band.editors[1].move_song_sections(&section, Some(sections[0]))).unwrap();
    band.sync_all();
    let e = &mut band.editors[0];
    timed(200, "Cmd-Z after a section was moved", || {
        e.undo(UndoScope::Edits).unwrap()
    });
    e.delete_points(of, &points).unwrap();
    band.sync_all();
    (band.editors[1].move_song_sections(&section, None)).unwrap();
    band.sync_all();
    let e = &mut band.editors[0];
    timed(500, "Cmd-Z of a deleted curve", || {
        e.undo(UndoScope::Edits).unwrap()
    });
    band.sync_all();
    let e = &mut band.editors[1];
    timed(500, "Cmd-Z of the section", || {
        e.undo(UndoScope::Edits).unwrap()
    });
    band.sync_all();
    for e in &mut band.editors {
        e.delete_clips(&clips).unwrap();
    }
    band.sync_all();
    for e in &mut band.editors {
        timed(100, "settle two deletions", || {
            e.settle_crossings().unwrap()
        });
        timed(200, "Cmd-Z of one of them", || {
            e.undo(UndoScope::Edits).unwrap()
        });
    }
    band.sync_all();
    for e in &mut band.editors {
        timed(100, "settle two undos", || e.settle_crossings().unwrap());
    }
    band.sync_all();
    assert_eq!(band.editors[0].project().clips().len(), clips.len());
}

#[test]
#[ignore = "measures a long history on demand"]
fn timings_of_tracks_that_come_back() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let names = ["A", "B", "C", "D"];
    let sections = names.map(|name| e.add_song_section(name, 32 * BAR).unwrap());
    let (mut tracks, mut clips) = (Vec::new(), Vec::new());
    for _ in 0..32 {
        let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
        tracks.push(track);
        for i in 0..63 {
            clips.push(e.chords(track, 4 * i * BAR, 4 * BAR));
        }
    }
    let (send, _) = e.add_send_to_new_bus(tracks[0], "Room").unwrap();
    let points: Vec<_> = (0..20_000).map(|i| (i * 300, -(i % 24) as f64)).collect();
    e.add_points(Automated::Level(send), &points).unwrap();
    let mut rng = SplitMix64(5);
    while e.history_len() < 50_000 {
        let clip = clips[rng.below(clips.len() as u64) as usize];
        let name = e.history_len().to_string();
        e.rename_clips(&[clip], &name).unwrap();
    }
    for is_agent in [false, true] {
        let places = |e: &Editor| -> Vec<_> {
            let clips = clips
                .iter()
                .map(|clip| e.project().clip(*clip).unwrap().start);
            clips.collect()
        };
        let before = places(&band.editors[0]);
        let anna = &mut band.editors[0];
        let (deleted, ()) = as_agent(anna, |e| e.delete_tracks(&tracks).unwrap());
        band.sync_all();
        let ben = &mut band.editors[1];
        ben.move_song_sections(&[sections[2]], Some(sections[0]))
            .unwrap();
        band.sync_all();
        for who in [0, 1] {
            let e = &mut band.editors[who];
            let start = std::time::Instant::now();
            match (who, is_agent) {
                (0, false) => drop(e.undo_changes(&deleted).unwrap()),
                (0, true) => e.undo_agent_changes(&deleted, agent(2), 1).unwrap(),
                _ => drop(e.undo(UndoScope::Edits).unwrap()),
            }
            let time = start.elapsed();
            println!(
                "{} {is_agent} {time:.1?}",
                ["the tracks", "the section"][who]
            );
            assert!(time < std::time::Duration::from_secs(1), "{time:?}");
            band.sync_all();
        }
        assert_eq!(places(&band.editors[0]), before);
    }
}

#[test]
fn clap_births_and_restored_addresses_require_format_three() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = e.chords(track, 0, BAR);
    let source = e.project().clip(clip).unwrap().source;
    let Device::Plugin(mut p) = plugin("Echo", false) else {
        panic!()
    };
    p.format = crate::PluginFormat::Clap;
    p.id = "test.echo".into();
    let slot = e.add_slot(track, p.into(), None, None).unwrap();
    let version = |e: &Editor| {
        let c = e.changes_since(0).next_back().unwrap();
        let bytes = c.to_bytes();
        assert_eq!(Change::from_bytes(&bytes).unwrap().to_bytes(), bytes);
        bytes[0]
    };
    assert_eq!(version(&e), 3);
    let before = e.changes_since(0).next_back().unwrap().id;
    e.remove_slot(slot).unwrap();
    assert_ne!(version(&e), 3);
    e.undo(UndoScope::Everything).unwrap();
    assert_eq!(version(&e), 3);
    e.redo(UndoScope::Everything).unwrap();
    e.go_back_to(before).unwrap();
    assert_eq!(version(&e), 3);
    e.bypass_slot(slot, true).unwrap();
    assert_ne!(version(&e), 3);
    let copy = e.duplicate_track(track, |_| true).unwrap();
    assert_eq!(version(&e), 3);
    let kind = e.project().parameter_kind(slot, 7).unwrap();
    assert_eq!(
        e.project().resolve_parameter(copy, kind),
        Some((e.project().slots(copy)[1].id, 7))
    );
    e.add_points(Automated::Parameter(slot, 7), &[(0, 0.5)])
        .unwrap();
    assert_eq!(version(&e), 3);
    let control = e.project().controls(source)[0];
    assert_eq!(control.kind, kind);
    e.undo(UndoScope::Everything).unwrap();
    e.redo(UndoScope::Everything).unwrap();
    assert_eq!(version(&e), 3);
    e.delete_controls(source, &[control.id]).unwrap();
    e.undo(UndoScope::Everything).unwrap();
    assert_eq!(version(&e), 3);
}

/// Go Back brings a section back that is then removed and put back.
#[test]
fn what_was_undone_meanwhile_moves_nothing() {
    let mut e = editor(0);
    e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let last = |e: &Editor| e.history().last().unwrap().id;
    let start = last(&e);
    let verse = e.add_song_section("Verse", 4 * BAR).unwrap();
    let with_verse = last(&e);
    e.go_back_to(start).unwrap();
    let marker = e.add_marker(9 * BAR, "Here").unwrap();
    let place = |e: &Editor| {
        let mut markers = e.project().markers().iter();
        markers.find(|it| it.id == marker).map(|it| it.tick)
    };
    e.go_back_to(with_verse).unwrap();
    assert_eq!(place(&e), None);
    e.remove_song_sections(&[verse]).unwrap();
    undo(&mut e).unwrap();
    undo(&mut e).unwrap();
    assert_eq!(place(&e), Some(9 * BAR));
}

/// All undone, all redone and undone again.
#[test]
fn twice_through_go_back() {
    let mut e = editor(0);
    e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let last = |e: &Editor| e.history().last().unwrap().id;
    let start = last(&e);
    e.add_song_section("Verse", 4 * BAR).unwrap();
    e.add_song_section("Chorus", 4 * BAR).unwrap();
    let with_both = last(&e);
    let marker = e.add_marker(9 * BAR, "Here").unwrap();
    let place = |e: &Editor| {
        let mut markers = e.project().markers().iter();
        markers.find(|it| it.id == marker).map(|it| it.tick)
    };
    e.go_back_to(start).unwrap();
    e.add_song_section("Intro", 2 * BAR).unwrap();
    e.go_back_to(with_both).unwrap();
    let mut seen = Vec::new();
    for _ in 0..3 {
        for i in 0..5 {
            undo(&mut e).unwrap();
            if i == 2 {
                seen.push(place(&e));
            }
        }
        for _ in 0..5 {
            redo(&mut e).unwrap();
        }
    }
    assert_eq!(seen, [Some(9 * BAR); 3]);
}

/// The place where the first undo puts the region is one where it had been before.
#[test]
fn a_region_follows_its_section_only_once() {
    let mut e = editor(0);
    let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    e.add_song_section("Verse", 4 * BAR).unwrap();
    let chorus = e.add_song_section("Chorus", 4 * BAR).unwrap();
    e.add_song_section("Outro", 12 * BAR).unwrap();
    let clip = e.add_midi_clip(track, 12 * BAR, BAR, "").unwrap();
    let place = |e: &Editor| e.project().clip(clip).map(|clip| clip.start);
    let last = |e: &Editor| e.history().last().unwrap().id;
    e.delete_clips(&[clip]).unwrap();
    let without = last(&e);
    undo(&mut e).unwrap();
    e.move_clips(&[to(clip, track, 16 * BAR)]).unwrap();
    e.go_back_to(without).unwrap();
    let back = last(&e);
    e.remove_song_sections(&[chorus]).unwrap();
    let mut seen = Vec::new();
    for _ in 0..3 {
        assert_eq!(place(&e), None);
        e.undo_changes(&[back]).unwrap();
        seen.push(place(&e));
        redo(&mut e).unwrap();
    }
    assert_eq!(seen, [Some(12 * BAR); 3]);
}

/// Carla does not know that Anna has moved the marker and gone back to before it. In her song
/// it comes by chance to the tick where the undo of that puts it, but in another section.
#[test]
fn the_same_tick_by_chance_is_no_reason() {
    let mut band = Band::new(3);
    let e = &mut band.editors[0];
    let intro = e.add_song_section("Intro", 2 * BAR).unwrap();
    let verse = e.add_song_section("Verse", 4 * BAR).unwrap();
    e.add_song_section("Chorus", 4 * BAR).unwrap();
    let bridge = e.add_song_section("Bridge", 4 * BAR).unwrap();
    let marker = e.add_marker(7 * BAR, "Here").unwrap();
    e.delete_markers(&[marker]).unwrap();
    let without = e.history().last().unwrap().id;
    undo(e).unwrap();
    band.sync_all();
    let place = |e: &Editor| e.project().markers().first().map(|it| it.tick);
    band.editors[2].remove_song_sections(&[intro]).unwrap();
    assert_eq!(place(&band.editors[2]), Some(5 * BAR));
    let e = &mut band.editors[0];
    // Twice, so that hers is the later place.
    e.move_markers(&[marker], -3 * BAR).unwrap();
    e.move_markers(&[marker], -BAR).unwrap();
    e.go_back_to(without).unwrap();
    band.sync_all();
    band.editors[1]
        .move_song_sections(&[bridge], Some(verse))
        .unwrap();
    band.sync_all();
    let e = &mut band.editors[0];
    let mut seen = Vec::new();
    for _ in 0..3 {
        assert_eq!(place(e), None);
        undo(e).unwrap();
        seen.push(place(e));
        redo(e).unwrap();
    }
    assert_eq!(seen, [Some(5 * BAR); 3]);
}

/// Ben moves a marker that Anna has deleted, and does not know her section.
#[test]
fn undo_and_redo_in_between_move_nothing() {
    let mut band = Band::new(2);
    let marker = band.editors[1].add_marker(7 * BAR, "Here").unwrap();
    band.sync_all();
    let [anna, ben] = band.editors.as_mut_slice() else {
        unreachable!()
    };
    anna.add_song_section("Verse", 4 * BAR).unwrap();
    anna.delete_markers(&[marker]).unwrap();
    ben.move_markers(&[marker], 2 * BAR).unwrap();
    band.sync_all();
    let e = &mut band.editors[0];
    let place = |e: &Editor| {
        let mut markers = e.project().markers().iter();
        markers.find(|it| it.id == marker).map(|it| it.tick)
    };
    let mut seen = Vec::new();
    for _ in 0..3 {
        undo(e).unwrap();
        seen.push(place(e));
        undo(e).unwrap();
        redo(e).unwrap();
        redo(e).unwrap();
        assert_eq!(place(e), None);
    }
    assert_eq!(seen, [Some(9 * BAR); 3]);
    band.sync_all();
}

/// Go Back also takes away what a deleted track had hidden before. Nobody has done anything
/// since that could be in the way of its undo.
#[test]
fn go_back_after_a_track_was_deleted_can_be_undone() {
    let mut e = editor(0);
    e.add_track(TrackKind::Instrument, "Bass", None).unwrap();
    let start = e.history().last().unwrap().id;
    let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let clip = e.add_midi_clip(track, 0, BAR, "Riff").unwrap();
    e.delete_tracks(&[track]).unwrap();
    let deleted = e.history().last().unwrap().id;
    e.go_back_to(start).unwrap();
    // The other way round this one brings the hidden region back.
    e.go_back_to(deleted).unwrap();
    for _ in 0..2 {
        assert_eq!(undo(&mut e).unwrap(), "Go Back");
        assert_eq!(undo(&mut e).unwrap(), "Go Back");
        undo(&mut e).unwrap();
        assert_eq!(e.project().clip(clip).unwrap().track, track);
        for _ in 0..3 {
            redo(&mut e).unwrap();
        }
        assert!(e.project().clip(clip).is_none());
    }
}

fn loop_of(e: &Editor, clip: ClipId) -> (crate::Ticks, crate::Loop) {
    let clip = e.project().clip(clip).unwrap();
    (clip.start, clip.looped)
}

/// Anna does not know yet that Ben has put a section in front. Each time the region comes back, it
/// is two bars later, and so is the end of its loop.
#[test]
fn a_loop_moves_only_once_with_its_region_when_go_back_is_undone_again() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.synth_track("Keys");
    let verse = e.add_song_section("Verse", 2 * BAR).unwrap();
    band.sync_all();
    band.editors[1]
        .copy_song_sections(&[verse], Some(verse))
        .unwrap();
    let e = &mut band.editors[0];
    let clip = e.add_midi_clip(track, 4 * BAR, BAR, "Riff").unwrap();
    e.delete_clips(&[clip]).unwrap();
    let without = e.history().last().unwrap().id;
    undo(e).unwrap();
    e.loop_clips(&[clip], crate::Loop::Until(8 * BAR)).unwrap();
    e.go_back_to(without).unwrap();
    band.sync_all();
    let e = &mut band.editors[0];
    for _ in 0..3 {
        undo(e).unwrap();
        let place = loop_of(e, clip);
        assert_eq!(place, (6 * BAR, crate::Loop::Until(10 * BAR)));
        redo(e).unwrap();
        assert!(e.project().clip(clip).is_none());
    }
}

/// The agent has moved the region and deleted the track on which it was then. To undo both brings
/// it back with the track first, two bars later with its section, and then to its old place.
#[test]
fn a_loop_moves_only_once_with_its_region_when_two_steps_are_undone() {
    let mut e = editor(0);
    let [bass, keys] = ["Bass", "Keys"].map(|name| e.synth_track(name));
    let verse = e.add_song_section("Verse", 2 * BAR).unwrap();
    let clip = e.add_midi_clip(bass, 4 * BAR, BAR, "Riff").unwrap();
    e.loop_clips(&[clip], crate::Loop::Until(8 * BAR)).unwrap();
    let (ids, ()) = as_agent(&mut e, |e| {
        e.move_clips(&[to(clip, keys, 4 * BAR)]).unwrap();
        e.delete_tracks(&[keys]).unwrap();
    });
    e.copy_song_sections(&[verse], Some(verse)).unwrap();
    e.undo_agent_changes(&ids, agent(2), 1).unwrap();
    assert_eq!(e.project().clip(clip).unwrap().track, bass);
    let place = loop_of(&e, clip);
    assert_eq!(place, (6 * BAR, crate::Loop::Until(10 * BAR)));
}

/// Go Back puts the region back on a track that was gone in the song then and is gone now, so the
/// region is gone, too. That is the same when it is done again.
#[test]
fn go_back_can_be_redone_if_it_has_put_a_region_on_a_deleted_track() {
    let mut e = editor(0);
    let [bass, keys] = ["Bass", "Keys"].map(|name| e.synth_track(name));
    let clip = e.add_midi_clip(bass, 0, BAR, "Riff").unwrap();
    e.delete_tracks(&[bass]).unwrap();
    let deleted = e.history().last().unwrap().id;
    undo(&mut e).unwrap();
    e.move_clips(&[to(clip, keys, 0)]).unwrap();
    e.delete_tracks(&[bass]).unwrap();
    e.go_back_to(deleted).unwrap();
    assert!(e.project().clip(clip).is_none());
    for _ in 0..2 {
        undo(&mut e).unwrap();
        assert_eq!(e.project().clip(clip).unwrap().track, keys);
        assert_eq!(redo(&mut e).unwrap(), "Go Back");
        assert!(e.project().clip(clip).is_none());
    }
}

/// Go Back takes a border back as well, and then the border is dragged again. Whoever undoes Go
/// Back in the History window and redoes it finds the same places each time.
#[test]
fn go_back_can_be_undone_from_the_history_again_and_again() {
    let last = |e: &Editor| e.history().last().unwrap().id;
    for is_region in [false, true] {
        let mut e = editor(0);
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let verse = e.add_song_section("Verse", 4 * BAR).unwrap();
        let marker = e.add_marker(9 * BAR, "Here").unwrap();
        let clip = e.add_midi_clip(track, 9 * BAR, BAR, "Riff").unwrap();
        let delete = |e: &mut Editor| match is_region {
            true => e.delete_clips(&[clip]).unwrap(),
            false => e.delete_markers(&[marker]).unwrap(),
        };
        delete(&mut e);
        let without = last(&e);
        undo(&mut e).unwrap();
        match is_region {
            true => e.move_clips(&[to(clip, track, 10 * BAR)]).unwrap(),
            false => e.move_markers(&[marker], BAR).unwrap(),
        }
        e.resize_song_section(verse, 3 * BAR).unwrap();
        e.go_back_to(without).unwrap();
        let back = last(&e);
        e.resize_song_section(verse, 2 * BAR).unwrap();
        e.copy_song_sections(&[verse], Some(verse)).unwrap();
        for _ in 0..4 {
            e.undo_changes(&[back]).unwrap();
            let start = match is_region {
                true => e.project().clip(clip).unwrap().start,
                false => e.project().markers()[0].tick,
            };
            // The copy has pushed it by its two bars.
            assert_eq!(start, 12 * BAR);
            redo(&mut e).unwrap();
        }
    }
}

/// The chorus is gone with its marker, came back with Go Back, and is gone again after that is
/// undone. So the undo of Go Back says that the chorus is gone, but only because of the step that
/// is undone last.
#[test]
fn a_section_comes_back_with_its_music_after_go_back_was_undone() {
    let last = |e: &Editor| e.history().last().unwrap().id;
    let mut e = editor(0);
    let verse = e.add_song_section("Verse", 4 * BAR).unwrap();
    let chorus = e.add_song_section("Chorus", 4 * BAR).unwrap();
    e.add_song_section("Outro", 4 * BAR).unwrap();
    e.add_marker(5 * BAR, "Here").unwrap();
    let with_it = last(&e);
    e.remove_song_sections(&[chorus]).unwrap();
    let removal = last(&e);
    assert!(e.project().markers().is_empty());
    e.go_back_to(with_it).unwrap();
    let back = last(&e);
    e.copy_song_sections(&[verse], Some(verse)).unwrap();
    e.undo_changes(&[back]).unwrap();
    assert!(e.project().markers().is_empty());
    // The music stays where it is.
    e.resize_song_section(verse, 3 * BAR).unwrap();
    assert_eq!(e.undo_changes(&[removal]).unwrap(), [""; 0]);
    assert_eq!(e.project().markers()[0].tick, 9 * BAR);
}

/// In a song that nobody shares, no server has numbered the steps. All the same, whoever has made
/// one knew what they had done before, also if the song was closed in between.
#[test]
fn go_back_can_be_undone_after_opening_the_song_again() {
    let scratch = Scratch::new("undo-opened-again");
    let path = scratch.project();
    let open = || Editor::open(&path, person(0)).unwrap().0;
    let mut e = Editor::create(&path, person(0)).unwrap();
    let start = e.history().last().unwrap().id;
    let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    e.add_midi_clip(track, 0, BAR, "Riff").unwrap();
    e.delete_tracks(&[track]).unwrap();
    drop(e);
    let mut e = open();
    e.go_back_to(start).unwrap();
    drop(e);
    assert_eq!(undo(&mut open()).unwrap(), "Go Back");
}

/// Ben has deleted the track after Anna had deleted the region, or at the same time.
#[test]
fn a_region_without_a_track_does_not_come_back_unnoticed() {
    for knows in [true, false] {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let clip = e.add_midi_clip(track, 0, BAR, "Riff").unwrap();
        band.sync_all();
        if knows {
            band.editors[0].delete_clips(&[clip]).unwrap();
            band.sync_all();
            band.editors[1].delete_tracks(&[track]).unwrap();
        } else {
            band.editors[1].delete_tracks(&[track]).unwrap();
            band.editors[0].rename_track(track, "Piano").unwrap();
            band.editors[0].delete_clips(&[clip]).unwrap();
        }
        assert_blocked(&mut band);
    }
}

/// Ben has moved the region to a track that Anna has deleted, without knowing that. She sees it
/// elsewhere or not at all, because of what she has done since. Undoing that would show his move,
/// and the region would be gone without a word.
#[test]
fn a_region_does_not_vanish_on_a_track_that_was_deleted_before() {
    for deletes in [false, true] {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let [bass, keys] =
            ["Bass", "Keys"].map(|name| e.add_track(TrackKind::Instrument, name, None).unwrap());
        let clip = e.add_midi_clip(bass, 0, BAR, "Riff").unwrap();
        band.sync_all();
        band.editors[1].move_clips(&[to(clip, keys, 0)]).unwrap();
        let e = &mut band.editors[0];
        e.delete_tracks(&[keys]).unwrap();
        match deletes {
            true => e.delete_clips(&[clip]).unwrap(),
            false => e.move_clips(&[to(clip, bass, BAR)]).unwrap(),
        }
        band.sync_all();
        let e = &mut band.editors[0];
        let before = e.document().clone();
        let error = undo(e).unwrap_err().to_string();
        assert!(error.contains("deleted the track of"), "{error}");
        assert_eq!(*e.document(), before);
    }
}

/// The person has deleted the track to which an agent had moved the region. The agent takes its
/// move back, alone or with a later step, so the region is there again. To redo that would lose it.
#[test]
fn a_region_does_not_vanish_when_an_agent_redoes_its_move() {
    for with_later in [false, true] {
        let mut e = editor(0);
        let [bass, keys] =
            ["Bass", "Keys"].map(|name| e.add_track(TrackKind::Instrument, name, None).unwrap());
        let clip = e.add_midi_clip(bass, 0, BAR, "Riff").unwrap();
        let (mut ids, _) = as_agent(&mut e, |e| e.move_clips(&[to(clip, keys, BAR)]).unwrap());
        e.delete_tracks(&[keys]).unwrap();
        if with_later {
            ids.extend(as_agent(&mut e, |e| e.rename_track(bass, "Low").unwrap()).0);
        }
        e.undo_agent_changes(&ids, agent(2), 1).unwrap();
        let undo = e.history().last().unwrap().id;
        let before = e.document().clone();
        let error = e.undo_agent_changes(&[undo], agent(3), 2).unwrap_err();
        assert!(
            error.to_string().contains("deleted the track of"),
            "{error}"
        );
        assert_eq!(*e.document(), before);
        assert_eq!(e.project().clip(clip).unwrap().track, bass);
    }
}

/// Two steps in one undo: the older one had been there when the marker was deleted, so this
/// undo has moved the border since then.
#[test]
fn an_undo_of_an_older_step_still_counts() {
    let mut e = editor(0);
    let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let verse = e.add_song_section("Verse", 4 * BAR).unwrap();
    let chorus = e.add_song_section("Chorus", 4 * BAR).unwrap();
    let marker = e.add_marker(5 * BAR, "Here").unwrap();
    let (older, _) = as_agent(&mut e, |e| e.resize_song_section(verse, 6 * BAR).unwrap());
    e.delete_markers(&[marker]).unwrap();
    let (newer, _) = as_agent(&mut e, |e| e.rename_track(track, "Piano").unwrap());
    e.undo_agent_changes(&[older[0], newer[0]], agent(2), 1)
        .unwrap();
    e.set_agent(Some(agent(5)));
    e.move_song_sections(&[chorus], Some(verse)).unwrap();
    e.set_agent(None);
    undo(&mut e).unwrap();
    assert_eq!(e.project().markers()[0].tick, BAR);
}

/// Ben has moved the marker into a section that Carla then takes away again. He did not know
/// that Anna had deleted it.
#[test]
fn the_end_of_a_section_somebody_moved_it_into_still_counts() {
    let mut band = Band::new(3);
    let marker = band.editors[0].add_marker(BAR, "Here").unwrap();
    let verse = band.editors[0].add_song_section("Verse", 4 * BAR).unwrap();
    band.sync_all();
    band.editors[0].delete_markers(&[marker]).unwrap();
    band.editors[2].add_song_section("Bridge", 4 * BAR).unwrap();
    band.sync(2);
    band.sync(1);
    let by = 4 * BAR + BAR / 2;
    band.editors[1].move_markers(&[marker], by).unwrap();
    band.sync_all();
    band.editors[1]
        .copy_song_sections(&[verse], Some(verse))
        .unwrap();
    band.sync_all();
    band.editors[2].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    let (_, notices) = band.editors[0].undo_with_reasons(UndoScope::Edits).unwrap();
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(
        band.editors[0].project().markers()[0].tick,
        9 * BAR + BAR / 2
    );
}

/// Ben moves a border and takes that back, but in between Carla has moved the sections as they
/// were then.
#[test]
fn what_was_moved_between_a_step_and_its_undo_still_counts() {
    let mut band = Band::new(3);
    let e = &mut band.editors[0];
    let verse = e.add_song_section("Verse", 4 * BAR).unwrap();
    let chorus = e.add_song_section("Chorus", 4 * BAR).unwrap();
    let marker = e.add_marker(4 * BAR + BAR / 2, "Here").unwrap();
    band.sync_all();
    band.editors[0].delete_markers(&[marker]).unwrap();
    band.sync_all();
    band.editors[1].resize_song_section(verse, 5 * BAR).unwrap();
    band.sync_all();
    band.editors[2]
        .move_song_sections(&[chorus], Some(verse))
        .unwrap();
    band.sync_all();
    band.editors[1].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    undo(&mut band.editors[0]).unwrap();
    assert_eq!(
        band.editors[0].project().markers()[0].tick,
        7 * BAR + BAR / 2
    );
}

/// Ben was offline. What he had made before arrives on a track that Anna has deleted and brought
/// back meanwhile, and there both see it.
#[test]
fn what_arrives_on_a_track_that_came_back_does_not_go_with_it() {
    type Act = fn(&mut Editor, TrackId, crate::SourceId);
    let acts: [(&str, Act); 5] = [
        ("a region", |ben, track, _| {
            ben.add_midi_clip(track, 8 * BAR, BAR, "Ben's").unwrap();
        }),
        ("a note", |ben, _, source| {
            ben.add_notes(source, &[note(BAR, BEAT, 67)]).unwrap();
        }),
        ("a name", |ben, track, _| {
            ben.rename_track(track, "Ben's").unwrap();
        }),
        ("the fader", |ben, track, _| {
            ben.set_volume(track, -6.0).unwrap();
        }),
        ("a MIDI effect", |ben, track, _| {
            let effect = crate::MidiEffect::Transposer;
            ben.insert_midi_effect(track, effect, None).unwrap();
        }),
    ];
    let cases = |nth: usize| (acts[nth / 4], nth & 1 > 0, nth & 2 > 0);
    for ((what, act), goes_back, is_first) in (0..acts.len() * 4).map(cases) {
        let (mut band, track, clip) = pair();
        let source = band.editors[0].project().clip(clip).unwrap().source;
        let [anna, ben] = &mut band.editors[..] else {
            panic!("two people");
        };
        let before = anna.history().last().unwrap().id;
        act(ben, track, source);
        anna.delete_tracks(&[track]).unwrap();
        match goes_back {
            true => anna.go_back_to(before).unwrap(),
            false => drop(undo(anna).unwrap()),
        }
        // Whose edits reach the server first.
        band.sync(usize::from(is_first));
        band.sync_all();
        let song = band.editors[0].project().clone();
        let error = match goes_back {
            true => undo(&mut band.editors[0]),
            false => redo(&mut band.editors[0]),
        };
        let case = format!("{what}, goes back {goes_back}, first {is_first}");
        let error = error.expect_err(&case).to_string();
        assert!(error.contains(": Ben has "), "{case}: {error}");
        assert_eq!(*band.editors[0].project(), song, "{case}");
    }
}

#[test]
fn the_history_says_from_where_and_to_where_a_fader_went() {
    use crate::{Automated, MixerEdit};
    let mut band = Band::new(2);
    let track = band.editors[0].audio_track();
    band.sync_all();
    let volume = |e: &Editor| {
        let all = e.mixer_edits();
        let steps = e.history();
        let steps = steps.iter().filter_map(|step| all.get(&step.id));
        let edits = steps.flatten().inspect(|it| {
            assert_eq!(it.of, Automated::Volume(track));
        });
        edits.map(|it| (it.from, it.to)).collect::<Vec<_>>()
    };
    band.editors[0].set_volume(track, -3.0).unwrap();
    band.editors[0].set_volume(track, -6.0).unwrap();
    // Without a connection. Neither has seen what the other one does.
    band.editors[1].set_volume(track, -9.0).unwrap();
    band.editors[1].set_volume(track, -12.0).unwrap();
    let before = [(0.0, -3.0), (-3.0, -6.0)];
    assert_eq!(volume(&band.editors[0]), before);
    band.sync_all();
    let both = [before[0], before[1], (0.0, -9.0), (-9.0, -12.0)];
    for e in &band.editors {
        assert_eq!(volume(e), both);
    }
    // Now both know which one counts.
    let now = band.editors[0].project().track(track).unwrap().volume_db;
    band.editors[0].set_volume(track, 2.0).unwrap();
    band.editors[0].undo(UndoScope::Everything).unwrap();
    band.sync_all();
    for e in &band.editors {
        assert_eq!(volume(e)[4..], [(now, 2.0), (2.0, now)]);
    }

    // Neither a region nor a new track is a move of a control, not even a copy with a volume.
    let e = &mut band.editors[0];
    let midi = e.synth_track("Serum");
    let clip = e.chords(midi, 0, BAR);
    e.mute_clips(&[clip], true).unwrap();
    e.duplicate_track(track, |_| true).unwrap();
    assert_eq!(volume(e).len(), 6);
    e.mute_tracks(&[track, midi], true).unwrap();
    let last = e.history().last().unwrap().id;
    let mute = |track| MixerEdit {
        of: Automated::Mute(track),
        from: 0.0,
        to: 1.0,
        is_crossed: false,
        was_theirs: false,
    };
    assert_eq!(e.mixer_edits()[&last], [mute(track), mute(midi)]);
    e.rename_track(track, "Voice").unwrap();
    e.delete_tracks(&[track]).unwrap();
    assert_eq!(e.names_of_control(Automated::Mute(track)), ["Voice"]);
}

/// Anna has moved it on her laptop, which is not connected, and in the studio. The log does not say
/// which computer knew what, but the older move does not count.
#[test]
fn an_older_move_from_another_computer_is_crossed() {
    let mut band = Band::new(2);
    band.editors[1] = Editor::with_session(person(0), 107 << 40, crate::Clock::fixed(1_000_000));
    let track = band.editors[0].audio_track();
    band.sync_all();
    let [laptop, studio] = &mut band.editors[..] else {
        unreachable!()
    };
    laptop.set_volume(track, -3.0).unwrap();
    studio.set_volume(track, -9.0).unwrap();
    band.sync(1);
    band.sync(0);
    let e = &band.editors[0];
    assert_eq!(e.project().track(track).unwrap().volume_db, -9.0);
    let edits = e.mixer_edits();
    let moved: Vec<_> = (e.history().iter())
        .filter_map(|step| edits.get(&step.id))
        .map(|edits| (edits[0].to, edits[0].is_crossed))
        .collect();
    assert_eq!(moved, [(-9.0, false), (-3.0, true)]);
}

/// What Ben has brought back is still Anna's, and so is what his older move did not change.
#[test]
fn the_history_knows_whether_somebody_else_had_moved_it_last() {
    let mut band = Band::new(2);
    let track = band.editors[0].audio_track();
    band.editors[0].mute_tracks(&[track], true).unwrap();
    band.sync_all();
    let ben = &mut band.editors[1];
    ben.mute_tracks(&[track], false).unwrap();
    ben.undo(UndoScope::Everything).unwrap();
    for muted in [false, true] {
        ben.mute_tracks(&[track], muted).unwrap();
    }
    band.sync_all();
    let theirs = |e: &Editor| {
        let edits = e.mixer_edits();
        (e.history().iter())
            .filter(|step| !matches!(step.kind, ChangeKind::Undo(_)))
            .filter_map(|step| Some(edits.get(&step.id)?[0].was_theirs))
            .collect::<Vec<_>>()
    };
    assert_eq!(theirs(&band.editors[0]), [false, true, true, false]);

    // Ben is offline, and Anna goes on.
    band.editors[1].mute_tracks(&[track], false).unwrap();
    for muted in [false, true, false] {
        band.editors[0].mute_tracks(&[track], muted).unwrap();
    }
    band.sync(0);
    band.sync_all();
    band.editors[1].mute_tracks(&[track], true).unwrap();
    assert_eq!(
        theirs(&band.editors[1])[4..],
        [true, false, false, true, true]
    );
}

#[test]
fn undo_and_redo_never_cut_a_chord_that_somebody_added_since() {
    for redoing in [false, true] {
        for end in [BAR, 2 * BAR] {
            let mut band = Band::new(2);
            let chord = |symbol| crate::Chord::parse(symbol).unwrap();
            let old = band.editors[0]
                .add_chord(BAR, Some(BAR), chord("C"))
                .unwrap();
            band.sync_all();
            match redoing {
                true => drop(undo(&mut band.editors[0]).unwrap()),
                false => band.editors[0].delete_chords(&[old]).unwrap(),
            }
            band.sync_all();
            band.editors[1]
                .add_chord(0, Some(end), chord("Am"))
                .unwrap();
            band.sync_all();
            let played = band.editors[0].project().chords().to_vec();
            assert_eq!((played[0].start, played[0].end()), (0, end));

            let anna = &mut band.editors[0];
            let result = if redoing { redo(anna) } else { undo(anna) };
            band.sync_all();
            for e in &band.editors {
                assert_eq!(e.project().chord_at(0), Some(&played[0]));
                let comes_back = e.project().chords().iter().any(|it| it.id == old);
                assert_eq!(comes_back, end == BAR);
            }
            match result {
                Err(EditError::UndoBlocked { who, .. }) => {
                    assert_eq!((&*who, end), ("Ben", 2 * BAR))
                }
                result => assert_eq!((result.is_ok(), end), (true, BAR), "{result:?}"),
            }
        }
    }
}

#[test]
fn undo_gives_a_later_chord_its_own_shorter_edge_back() {
    let mut band = Band::new(2);
    let chord = |symbol| crate::Chord::parse(symbol).unwrap();
    let anna = &mut band.editors[0];
    let old = anna.add_chord(4 * BAR, Some(BAR), chord("C")).unwrap();
    anna.delete_chords(&[old]).unwrap();
    let deletion = anna.history().last().unwrap().id;
    band.sync_all();
    let new = band.editors[1]
        .add_chord(0, Some(BAR), chord("Am"))
        .unwrap();
    band.sync_all();
    let anna = &mut band.editors[0];
    anna.resize_chord(new, 0, 2 * BAR).unwrap();
    let longer = anna.history().last().unwrap().id;
    anna.undo_changes(&[deletion, longer]).unwrap();
    let ends: Vec<_> = anna.project().chords().iter().map(|it| it.end()).collect();
    assert_eq!(ends, [BAR, 5 * BAR]);
}

/// One person edits, undoes, redoes and goes back in any order. The name is always from the newest
/// step that counts.
#[test]
fn what_does_not_count_is_never_what_the_song_has() {
    for seed in 0..150 {
        let mut random = SplitMix64(seed);
        let mut e = editor(0);
        let track = e.add_track(TrackKind::Instrument, "0", None).unwrap();
        let start = e.history().last().unwrap().id;
        let (mut edits, mut done) = (vec![(start, "0".to_owned())], Vec::new());
        for n in 1..14 {
            match random.below(5) {
                0 | 1 => {
                    e.rename_track(track, &n.to_string()).unwrap();
                    edits.push((e.history().last().unwrap().id, n.to_string()));
                    done.push(n.to_string());
                }
                2 => done.push(format!("{:?}", e.undo(UndoScope::Edits))),
                3 => done.push(format!("{:?}", e.redo(UndoScope::Edits))),
                _ => {
                    let steps: Vec<_> = e.history().iter().map(|step| step.id).collect();
                    let first = steps.iter().position(|id| *id == start).unwrap();
                    let to = first + random.below((steps.len() - first) as u64) as usize;
                    done.push(format!("back to {to}: {:?}", e.go_back_to(steps[to])));
                }
            }
            let Some(now) = e.project().track(track).map(|track| track.name.clone()) else {
                break;
            };
            let gone = e.not_in_the_song(edits.iter().map(|(id, _)| *id).collect());
            let newest = edits.iter().rev().find(|(id, _)| !gone.contains(id));
            let newest = newest.map(|(_, name)| name.clone());
            assert_eq!(newest, Some(now), "{seed}: {done:#?}");
        }
    }
}
