//! Editing rights and guards for regions on the main track of a Summing Stack.

use super::*;
use crate::{Automated, CLIP_VISITS, Loop, MidiEffect, NewControl};

#[test]
fn an_alias_below_does_not_lock_the_main_region() {
    offer_stack_regions();
    for from_below in [false, true] {
        let mut band = Band::new(3);
        let (strings, slot) = owned_instrument(&mut band.editors[1], "Strings");
        band.sync_all();
        let main = summing_stack(&mut band.editors[0], &[strings]);
        band.sync_all();
        let (above, below) = if from_below {
            let ben = &mut band.editors[1];
            let below = ben.chords(strings, 0, BAR);
            let above = ben.copy_clips(&[target(below, main, 0)], true).unwrap()[0];
            (above, below)
        } else {
            let anna = &mut band.editors[0];
            let above = anna.chords(main, 0, BAR);
            let below = anna.copy_clips(&[target(above, strings, 0)], true).unwrap()[0];
            (above, below)
        };
        band.sync_all();

        let notes = source(&band.editors[0], above);
        for (i, e) in band.editors.iter_mut().enumerate() {
            assert_eq!(source(e, below), notes);
            assert_eq!(e.project().clip(below).unwrap().sound_from, strings);
            CLIP_VISITS.set(0);
            assert_eq!(e.instruments_locking(notes), []);
            assert!(CLIP_VISITS.get() <= e.project().clips().len());
            let ids = e
                .add_notes(notes, &[note(BEAT, BEAT, 80 + i as u8)])
                .unwrap();
            assert_eq!(ids.len(), 1);
        }
        let carla = &mut band.editors[2];
        let parameter = carla.project().parameter_kind(slot, 7).unwrap();
        carla
            .add_controls(notes, &[NewControl::new(0, parameter, 0.5)])
            .unwrap();
        band.sync_all();
        assert_eq!(added_keys(&band.editors[0], notes), [80, 81, 82]);
        let controls = band.editors[0].project().controls(notes);
        assert_eq!(controls.len(), 1);
        assert_eq!((controls[0].kind, controls[0].amount), (parameter, 0.5));

        band.editors[0].delete_clips(&[above]).unwrap();
        band.sync_all();
        for (i, e) in band.editors.iter_mut().enumerate() {
            let locked = if i == 1 { &[][..] } else { &[slot][..] };
            assert_eq!(e.instruments_locking(notes).as_slice(), locked);
            let result = e.add_notes(notes, &[note(2 * BEAT, BEAT, 90)]);
            if i == 1 {
                assert_eq!(result.unwrap().len(), 1);
            } else {
                assert!(matches!(
                    result, Err(EditError::Locked { owner_name, .. }) if owner_name == "Ben"
                ));
            }
        }
        band.sync_all();
        assert_eq!(added_keys(&band.editors[0], notes), [80, 81, 82, 90]);
    }
}

fn added_keys(e: &Editor, source: SourceId) -> Vec<u8> {
    let mut keys: Vec<_> = e
        .project()
        .notes(source)
        .iter()
        .map(|n| n.key)
        .filter(|key| *key >= 80)
        .collect();
    keys.sort_unstable();
    keys
}

#[test]
fn a_frozen_track_cannot_leave_with_its_folder() {
    offer_stack_regions();
    for with_regions in [false, true] {
        for nesting in [None, Some(StackKind::Folder), Some(StackKind::Summing)] {
            let mut e = editor(0);
            let (strings, slot) = owned_instrument(&mut e, "Strings");
            let keys = instruments(&mut e)[0];
            let clip = e.chords(strings, 0, BAR);
            let of = Automated::Parameter(slot, 7);
            e.add_points(of, &[(0, 0.2), (BEAT, 0.8)]).unwrap();
            let branch = nesting.map_or(strings, |kind| {
                e.create_track_stack(&[strings], kind, "Strings Section")
                    .unwrap()
            });
            let main = summing_stack(&mut e, &[keys, branch]);
            let other = e
                .create_track_stack(&[keys], StackKind::Folder, "Parts")
                .unwrap();
            e.chords(strings, 6 * BAR, BAR);
            if with_regions {
                e.move_clips(&[target(clip, main, 0)]).unwrap();
                assert!(e.project().curve(of).is_none());
            }
            e.set_frozen([strings].into());
            let key = e.project().freeze_key_of(strings).unwrap();

            e.rename_track(strings, "Strings 1").unwrap();
            e.set_track_colour(strings, Some(0x804020)).unwrap();
            e.move_tracks_to(&[branch], Some(main), Some(other))
                .unwrap();
            e.rename_track(strings, "Strings").unwrap();
            assert_eq!(e.project().freeze_key_of(strings), Some(key));

            if with_regions {
                frozen_edit(&mut e, |e| e.move_tracks_to(&[strings], None, None));
                frozen_edit(&mut e, |e| e.move_tracks_to(&[branch], None, None));
                frozen_edit(&mut e, |e| e.delete_tracks_exact(&[main]));
                let notes = source(&e, clip);
                frozen_edit(&mut e, |e| e.add_notes(notes, &[note(BEAT, BEAT, 90)]));
                frozen_edit(&mut e, |e| e.move_clips(&[target(clip, main, BAR)]));
                frozen_edit(&mut e, |e| e.delete_clips(&[clip]));
                frozen_edit(&mut e, |e| e.loop_clips(&[clip], Loop::Until(3 * BAR)));

                // MIDI gain is applied to rendered files and leaves live freeze playback alone.
                e.set_clip_gain(&[clip], -3.0).unwrap();
                assert_eq!(e.project().freeze_key_of(strings), Some(key));

                // A resting plug-in curve resumes once the region lies on the instrument.
                if nesting != Some(StackKind::Summing) {
                    frozen_edit(&mut e, |e| e.flatten_track_stack(main));
                } else {
                    assert_eq!(e.flatten_track_stack(main).unwrap(), [branch, other]);
                    assert_eq!(e.project().freeze_key_of(strings), Some(key));
                    e.undo(UndoScope::Edits).unwrap();
                }

                e.set_frozen(Default::default());
                e.move_tracks_to(&[branch], None, None).unwrap();
                e.set_frozen([strings].into());
                frozen_edit(&mut e, |e| e.move_tracks_to(&[branch], Some(main), None));
                frozen_edit(&mut e, |e| e.move_tracks_to(&[strings], Some(main), None));
            } else {
                let first = e.chords(keys, 8 * BAR, BAR);
                frozen_edit(&mut e, |e| e.move_clips(&[target(first, main, 3 * BAR)]));
                e.move_tracks_to(&[strings], Some(other), None).unwrap();
                let parent = nesting.map_or(main, |_| branch);
                e.move_tracks_to(&[strings], Some(parent), None).unwrap();
                e.move_tracks_to(&[branch], None, None).unwrap();
                e.move_tracks_to(&[branch], Some(main), None).unwrap();
                assert_eq!(e.project().freeze_key_of(strings), Some(key));
                e.flatten_track_stack(main).unwrap();
                assert_eq!(e.project().freeze_key_of(strings), Some(key));
            }
        }
    }
}

fn frozen_edit<R: std::fmt::Debug>(
    e: &mut Editor,
    edit: impl FnOnce(&mut Editor) -> Result<R, EditError>,
) {
    e.take_outgoing();
    let before = e.document().clone();
    let error = edit(e).unwrap_err();
    assert_eq!(error.to_string(), "“Strings” is frozen. Unfreeze it first.");
    assert_eq!(e.document(), &before);
    assert_eq!(e.take_outgoing(), []);
}

#[test]
fn a_loop_that_another_track_extends_can_keep_its_new_end_on_the_main_track() {
    offer_stack_regions();
    let mut e = editor(0);
    let (strings, _) = owned_instrument(&mut e, "Strings");
    let main = summing_stack(&mut e, &[strings]);
    let other = instruments(&mut e)[0];
    let above = e.chords(main, 0, BAR);
    let below = e.chords(other, BAR, BAR);
    e.loop_clips(&[above], Loop::UntilNext).unwrap();
    e.set_frozen([strings].into());

    assert_eq!(e.project().clip(above).unwrap().repeats_until, 2 * BAR);
    e.loop_each(
        "Loop Region",
        &[(below, Loop::Until(4 * BAR)), (above, Loop::Until(4 * BAR))],
    )
    .unwrap();
    let fixed = e.project().clip(above).unwrap();
    assert_eq!(
        (fixed.looped, fixed.repeats_until),
        (Loop::Until(4 * BAR), 4 * BAR)
    );
}

#[test]
fn a_chosen_version_does_not_come_back_on_another_instrument() {
    offer_stack_regions();
    let mut e = editor(0);
    let (keys, _) = owned_instrument(&mut e, "Keys");
    let (pad, _) = owned_instrument(&mut e, "Pad");
    let main = summing_stack(&mut e, &[keys, pad]);
    let clip = e.chords(keys, 0, BAR);
    let version = e.render(clip).unwrap();
    e.pin_version(clip, Some(version)).unwrap();
    assert_eq!(e.project().clip(clip).unwrap().pinned, Some(version));

    let copy = e.copy_clips(&[target(clip, main, BAR)], false).unwrap()[0];
    placed_on(&e, copy, main, BAR);
    unpinned(&e, copy);
    assert_eq!(e.project().clip(clip).unwrap().pinned, Some(version));
    e.move_clips(&[target(clip, main, 0)]).unwrap();
    placed_on(&e, clip, main, 0);
    unpinned(&e, clip);
    assert_eq!(
        e.pin_version(clip, Some(version)).unwrap_err().to_string(),
        "move the region to an instrument track before choosing a version"
    );
    e.move_clips(&[target(clip, pad, 0)]).unwrap();
    placed_on(&e, clip, pad, 0);
    unpinned(&e, clip);

    let mut band = Band::new(2);
    let ben = &mut band.editors[1];
    let (keys, _) = owned_instrument(ben, "Keys");
    let (pad, _) = owned_instrument(ben, "Pad");
    let main = summing_stack(ben, &[keys, pad]);
    let clip = ben.chords(keys, 0, BAR);
    let version = ben.render(clip).unwrap();
    band.sync_all();
    band.editors[0]
        .move_clips(&[target(clip, main, 0)])
        .unwrap();
    band.editors[1].pin_version(clip, Some(version)).unwrap();
    band.sync_all();

    let anna = &mut band.editors[0];
    assert_eq!(anna.project().clip(clip).unwrap().pinned, None);
    assert_eq!(
        anna.document().value(clip.0, Field::VERSION),
        &Value::Object(version.0)
    );
    let copy = anna.copy_clips(&[target(clip, pad, BAR)], true).unwrap()[0];
    unpinned(anna, copy);
    anna.move_clips(&[target(clip, pad, 0)]).unwrap();
    band.sync_all();
    for e in &band.editors {
        placed_on(e, clip, pad, 0);
        unpinned(e, clip);
    }
}

fn unpinned(e: &Editor, clip: ClipId) {
    assert_eq!(e.project().clip(clip).unwrap().pinned, None);
    assert_eq!(e.document().value(clip.0, Field::VERSION), &Value::Unset);
}

#[test]
fn midi_effects_are_not_applied_while_notes_come_from_above() {
    offer_stack_regions();
    for muted in [false, true] {
        let mut e = editor(0);
        let [keys, pad] = instruments(&mut e);
        let main = summing_stack(&mut e, &[keys, pad]);
        let above = e.chords(main, 2 * BAR, BAR);
        e.mute_clips(&[above], muted).unwrap();
        let local = e.chords(keys, 0, BAR);
        let fx = e
            .insert_midi_effect(keys, MidiEffect::Transposer, None)
            .unwrap();
        e.turn_knobs(fx, &[(3020, Some(12.))]).unwrap();
        e.take_outgoing();
        let before = e.document().clone();

        let err = e.apply_midi_effects(&[local]).unwrap_err();
        assert_eq!(
            err.to_string(),
            concat!(
                "“Keys” also plays regions of “Band”, ",
                "and this would switch its MIDI effects off for them. Drag them down first."
            )
        );
        assert_eq!(e.document(), &before);
        assert_eq!(e.take_outgoing(), []);

        e.move_clips(&[target(above, pad, 2 * BAR)]).unwrap();
        e.apply_midi_effects(&[local]).unwrap();
        assert!(e.project().slot(fx).unwrap().bypassed);
        let notes = e.project().notes(source(&e, local));
        assert_eq!(
            notes.iter().map(|n| n.key).collect::<Vec<_>>(),
            [72, 73, 74, 75]
        );
    }
}
