//! Whether a recording is in the project already, for whoever finds its safety copy.

use std::fs;
use std::path::Path;

use super::project_folder::Scratch;
use super::*;
use crate::project::id::RecordingId;
use crate::{ControlKind, EditError, Landed, NewControl, NewMidiTake, ObjectId, UndoScope};

const WHEEL: ControlKind = ControlKind::Controller(1);
const NOTES: Option<Landed> = Some(Landed { file: None });

fn take(name: &str) -> &Path {
    Path::new(name)
}

fn reopen(e: Editor) -> Editor {
    let path = e.folder().unwrap().path().to_owned();
    drop(e);
    let (e, repaired) = Editor::open(&path, person(0)).unwrap();
    assert_eq!(repaired, None);
    e
}

#[test]
fn a_safety_copy_is_known_by_what_it_has_become() {
    let scratch = Scratch::new("landed");
    let mut e = Editor::create(&scratch.project(), person(0)).unwrap();
    let (keys, voice) = (e.synth_track("Serum"), e.audio_track());
    let clip = e
        .land(|e| {
            let clip = e.land_as(Some(take("1.notes")), |e| {
                let clip = e.add_midi_clip(keys, 0, BAR, "")?;
                e.add_notes(e.project().clip(clip).unwrap().source, &[note(0, BEAT, 60)])?;
                Ok(clip)
            })?;
            // A track on which nothing was played, and one without a safety copy.
            e.land_as(Some(take("2.notes")), |_| Ok(()))?;
            e.land_as(None, |e| e.add_midi_clip(keys, BAR, BAR, ""))?;
            e.land_as(Some(take("3.caf")), |e| {
                e.add_recording(voice, two_bars(7), 0, 0, "")
            })?;
            Ok(clip)
        })
        .unwrap();
    let record = e.outgoing().last().unwrap().id;
    let audio = Some(Landed {
        file: Some(hash(7)),
    });
    let expect = |e: &Editor, notes, audio| {
        let landed = ["1.notes", "2.notes", "3.caf", "4.caf"].map(|name| e.landed(take(name)));
        assert_eq!(landed, [notes, None, audio, None]);
    };
    expect(&e, NOTES, audio);
    // Another project keeps only the name of the file.
    assert_eq!(e.landed(take("elsewhere/1.notes")), NOTES);
    let mut e = reopen(e);
    expect(&e, NOTES, audio);

    // Somebody who deletes the region does not want the take back.
    e.delete_clips(&[clip]).unwrap();
    expect(&e, NOTES, audio);
    e.undo(UndoScope::Edits).unwrap();
    // But after an undo, only the history has it.
    e.undo(UndoScope::Edits).unwrap();
    expect(&e, None, None);
    let mut e = reopen(e);
    expect(&e, None, None);
    e.redo(UndoScope::Edits).unwrap();
    expect(&e, NOTES, audio);
    e.undo(UndoScope::Edits).unwrap();
    expect(&e, None, None);
    // Go Back to Here on the recording also brings it back.
    e.go_back_to(record).unwrap();
    assert!(e.project().clip(clip).is_some());
    expect(&e, NOTES, audio);
    let mut e = reopen(e);
    expect(&e, NOTES, audio);
    e.undo(UndoScope::Edits).unwrap();
    expect(&e, None, None);
}

/// The number of a new session is random, so its upper bits can be those of an old one, and the
/// lower ones come from the name. Two takes with the same ids would be one.
#[test]
fn a_take_that_is_recovered_never_gets_the_ids_of_before() {
    #[derive(Clone, Copy, Debug)]
    enum Before {
        Undone,
        RedoneAndUndone,
        InAnotherAlternative,
    }
    use Before::*;
    let open = |path: &Path, session| {
        let (e, _) = Editor::open_with(path, person(0), session, Clock::system()).unwrap();
        e
    };
    let land = |e: &mut Editor, track| {
        let notes: Vec<_> = (0..6).map(|i| note(i * BEAT, BEAT, 60 + i as u8)).collect();
        e.land(|e| {
            e.land_as(Some(take("1.notes")), |e| {
                let clip = e.add_midi_clip(track, 0, 2 * BAR, "")?;
                e.add_notes(e.project().clip(clip).unwrap().source, &notes)?;
                Ok(clip)
            })
        })
        .unwrap()
    };
    for (before, more) in [Undone, RedoneAndUndone, InAnotherAlternative]
        .into_iter()
        .flat_map(|before| (0..4).map(move |more| (before, more)))
    {
        let case = format!("{before:?} {more}");
        let scratch = Scratch::new("landed-again");
        let path = scratch.project();
        let mut e = Editor::create_with(&path, person(0), 1 << 62, Clock::system()).unwrap();
        let keys = e.synth_track("Serum");
        let main = e.alternative();
        drop(e);

        // The numbers of the objects begin again with each start.
        let mut e = open(&path, 0x5000 << 48 | 7);
        if let InAnotherAlternative = before {
            e.new_alternative("Slow").unwrap();
        }
        for _ in 0..more {
            e.audio_track();
        }
        let old = land(&mut e, keys);
        e.undo(UndoScope::Edits).unwrap();
        match before {
            Undone => {}
            RedoneAndUndone => {
                e.redo(UndoScope::Edits).unwrap();
                e.undo(UndoScope::Edits).unwrap();
            }
            InAnotherAlternative => e.open_alternative(main).unwrap(),
        }
        drop(e);

        let mut e = open(&path, 0x5000 << 48 | 8);
        assert_eq!(e.landed(take("1.notes")), None, "{case}");
        let new = land(&mut e, keys);
        assert_ne!(
            ObjectId::from(new).session,
            ObjectId::from(old).session,
            "{case}"
        );
        let clip = e
            .project()
            .clip(new)
            .unwrap_or_else(|| panic!("{case}: it is gone"));
        assert_eq!(e.project().notes(clip.source).len(), 6, "{case}");
        assert_eq!(e.landed(take("1.notes")), NOTES, "{case}");
    }
}

/// Nobody records so much between two starts. But if somebody did, the next take would only be
/// like any other edit: it is in the song, and its safety copy could be offered once more.
#[test]
fn a_take_lands_even_when_no_number_is_left_for_it() {
    let mut e = editor(0);
    let keys = e.synth_track("Serum");
    e.objects = 0xfff0 << 48;
    let land =
        |e: &mut Editor| e.land_as(Some(take("1.notes")), |e| e.add_midi_clip(keys, 0, BAR, ""));
    while RecordingId::of(take("1.notes"))
        .sessions(e.objects, |_| false)
        .is_some()
    {
        e.land(land).unwrap();
    }
    let count = e.project().clips().count();
    let last = e.objects;
    for more in 1..=2 {
        e.land(land).unwrap();
        assert_eq!(e.project().clips().count(), count + more);
    }
    assert_eq!(e.objects, last);
}

#[test]
fn a_take_in_another_alternative_has_landed_too() {
    let scratch = Scratch::new("landed-elsewhere");
    let mut e = Editor::create(&scratch.project(), person(0)).unwrap();
    let keys = e.synth_track("Serum");
    let main = e.alternative();
    e.new_alternative("Slow").unwrap();
    let land = |e: &mut Editor| {
        let land = |e: &mut Editor| {
            e.land_as(Some(take("1.notes")), |e| e.add_midi_clip(keys, 0, BAR, ""))
        };
        e.land(land).unwrap();
    };
    land(&mut e);
    e.open_alternative(main).unwrap();
    assert_eq!(e.project().clips().count(), 0);
    let mut e = reopen(e);
    assert_eq!(e.landed(take("1.notes")), NOTES);
    // Whoever wants it here as well gets objects of its own.
    land(&mut e);
    assert_eq!(e.project().clips().count(), 1);
}

#[test]
fn a_take_that_was_undone_in_one_alternative_is_still_in_the_other() {
    let scratch = Scratch::new("landed-undone");
    let mut e = Editor::create(&scratch.project(), person(0)).unwrap();
    let keys = e.synth_track("Serum");
    let main = e.alternative();
    e.land(|e| e.land_as(Some(take("1.notes")), |e| e.add_midi_clip(keys, 0, BAR, "")))
        .unwrap();
    e.new_alternative("Slow").unwrap();
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project().clips().count(), 0);
    assert_eq!(e.landed(take("1.notes")), NOTES);
    e.open_alternative(main).unwrap();
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.landed(take("1.notes")), None);
}

#[test]
fn a_large_take_has_landed_with_its_last_step() {
    let scratch = Scratch::new("landed-large");
    let mut e = Editor::create(&scratch.project(), person(0)).unwrap();
    let keys = e.synth_track("Serum");
    let old = e.chords(keys, 0, BAR);
    e.take_outgoing();
    let before = e.folder().unwrap().log_length();
    let controls = (0..115_000).map(|i| NewControl::new(i * 50, WHEEL, (i % 100) as f32 / 100.));
    let long = NewMidiTake {
        end: 129 * BAR,
        notes: vec![note(0, BEAT, 60)],
        controls: controls.collect(),
        ..Default::default()
    };
    e.land(|e| {
        e.land_as(Some(take("1.notes")), |e| {
            e.record_midi_takes(keys, Some(old), &[long], Some(0))
        })
    })
    .unwrap();
    assert_eq!(e.landed(take("1.notes")), NOTES);
    let steps = e.take_outgoing();
    let (last, ahead) = steps.split_last().unwrap();
    assert!(!ahead.is_empty() && ahead.iter().all(|it| it.prepares_takes()));
    assert!(!last.prepares_takes());

    // The power goes before the last step is on the disk.
    let path = scratch.project();
    drop(e);
    let log = path.join("changes.log");
    let whole = fs::metadata(&log).unwrap().len();
    let without_last = whole - last.to_bytes().len() as u64 - 9;
    assert!(without_last > before);
    let file = fs::File::options().write(true).open(&log).unwrap();
    file.set_len(without_last).unwrap();
    let (e, repaired) = Editor::open(&path, person(0)).unwrap();
    assert_eq!(repaired, None);
    assert_eq!(e.landed(take("1.notes")), None);
}

/// Of two moves of a controller at the same tick, the one with the greater id is heard.
#[test]
fn what_is_recorded_or_drawn_later_wins_at_the_same_tick() {
    // Whatever the names of the files are.
    for round in 0..20 {
        let mut e = editor(0);
        let keys = e.synth_track("Serum");
        let clip = e.add_midi_clip(keys, 0, BAR, "").unwrap();
        let source = e.project().clip(clip).unwrap().source;
        let wheel = |e: &mut Editor, amount| {
            e.add_controls(source, &[NewControl::new(BEAT, WHEEL, amount)])
                .map(|_| ())
        };
        let heard = |e: &Editor| e.project().controls(source).last().unwrap().amount;
        for pass in 0..5 {
            let name = format!("{round}-{pass}.notes");
            let amount = 0.1 + pass as f32 / 10.;
            e.land(|e| e.land_as(Some(take(&name)), |e| wheel(e, amount)))
                .unwrap();
            assert_eq!(heard(&e), amount, "{name}");
            wheel(&mut e, amount + 0.05).unwrap();
            assert_eq!(heard(&e), amount + 0.05, "{name}");
        }
    }
}

/// One of several can have no place, and a preview only tries it.
#[test]
fn a_take_that_does_not_land_uses_nothing_up() {
    let mut e = editor(0);
    let keys = e.synth_track("Serum");
    let session = e.objects;
    let land = |e: &mut Editor, is_refused: bool| {
        e.land_as(Some(take("1.notes")), |e| {
            e.add_midi_clip(keys, 0, BAR, "")?;
            match is_refused {
                true => Err(EditError::NothingToUndo),
                false => Ok(()),
            }
        })
    };
    e.preview(|e| land(e, false)).unwrap();
    assert!(e.land(|e| land(e, true)).is_err());
    assert_eq!(e.objects, session);
    e.land(|e| land(e, false)).unwrap();
    assert!(e.objects > session);
}

/// It refuses only when the edits are done, and Moss tries again every second for hours.
#[test]
fn a_take_that_the_disk_refuses_uses_nothing_up() {
    let scratch = Scratch::new("landed-refused");
    let mut e = Editor::create(&scratch.project(), person(0)).unwrap();
    let keys = e.synth_track("Serum");
    let session = e.objects;
    e.folder_mut().unwrap().break_log();
    for _ in 0..2 {
        let land = |e: &mut Editor| {
            e.land_as(Some(take("1.notes")), |e| e.add_midi_clip(keys, 0, BAR, ""))
        };
        assert!(matches!(e.land(land), Err(EditError::Disk(_))));
        assert_eq!(e.objects, session);
    }
}

/// Stop Sharing sends at once what is there. That says nothing about the next take.
#[test]
fn what_came_after_a_change_that_is_gone_still_waits() {
    let mut e = editor(0);
    let track = e.audio_track();
    let take = e.outgoing().last().unwrap().id;
    e.take_outgoing();
    e.rename_track(track, "A").unwrap();
    assert!(e.take_outgoing_before(take).is_empty());
    assert_eq!(e.take_outgoing().len(), 1);
}
