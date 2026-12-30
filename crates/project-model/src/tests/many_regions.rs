//! Regions by track and time, and how often a large song is gone through.

use std::collections::BTreeSet;

use super::{BAR, BEAT, Band, check, editor, two_bars};
use crate::project::{CLIP_VISITS, LOOP_REFRESHES};
use crate::{ClipTarget, EditError, Field, Loop, Placed, Project, TrackKind, UndoScope, Value};

fn check_placement(project: &Project) {
    let mut tracks_with_clips = BTreeSet::new();
    for track in project.strips_in_order() {
        let mut clips: Vec<_> = project
            .clips()
            .filter(|clip| clip.track == track.id)
            .collect();
        clips.sort_by_key(|clip| (clip.start, clip.id));
        if !clips.is_empty() {
            tracks_with_clips.insert(track.id);
        }
        let mut through = 0;
        let expected: Vec<_> = clips
            .into_iter()
            .map(|clip| {
                through = through.max(clip.repeats_until);
                Placed {
                    id: clip.id,
                    start: clip.start,
                    end: clip.repeats_until,
                    through,
                }
            })
            .collect();
        assert_eq!(
            project.placed_on(track.id),
            expected.as_slice(),
            "track {:?}",
            track.id
        );
    }
    assert!(project.tracks_with_clips().eq(tracks_with_clips));
}

#[test]
fn regions_of_a_track_are_listed_in_time() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let [from, to] =
        ["From", "To"].map(|name| e.add_track(TrackKind::Instrument, name, None).unwrap());
    let moved = e.add_midi_clip(from, 0, 2 * BAR, "").unwrap();
    let before = e.add_midi_clip(to, 0, 2 * BAR, "").unwrap();
    e.add_midi_clip(to, 0, BAR, "").unwrap();
    let audio = e.audio_track();
    e.add_recording(audio, two_bars(1), 7 * BAR, 0, "").unwrap();
    let song_end = e.project().end();

    let check_both = |band: &mut Band| {
        check_placement(band.editors[0].project());
        band.sync_all();
        check_placement(band.editors[1].project());
    };
    check_both(&mut band);

    band.editors[0]
        .move_clips(&[ClipTarget {
            clip: moved,
            track: to,
            start: 4 * BAR,
        }])
        .unwrap();
    check_both(&mut band);

    band.editors[0].trim_left(&[(moved, 5 * BAR)]).unwrap();
    check_both(&mut band);

    band.editors[0]
        .loop_clips(&[before], Loop::UntilNext)
        .unwrap();
    check_both(&mut band);
    let loop_end = |band: &Band| {
        band.editors[0]
            .project()
            .clip(before)
            .unwrap()
            .repeats_until
    };
    assert_eq!(loop_end(&band), 5 * BAR);

    band.editors[0].delete_clips(&[moved]).unwrap();
    check_both(&mut band);
    assert_eq!(loop_end(&band), song_end);

    band.editors[0].undo(UndoScope::Edits).unwrap();
    check_both(&mut band);
    assert_eq!(loop_end(&band), 5 * BAR);

    band.editors[0].redo(UndoScope::Edits).unwrap();
    check_both(&mut band);
    assert_eq!(loop_end(&band), song_end);
}

#[test]
fn partners_are_found_without_the_other_regions() {
    let mut e = editor(0);
    let mut tracks = ["One", "Two", "Three", "Four"]
        .map(|name| e.add_track(TrackKind::Instrument, name, None).unwrap());
    tracks.sort_unstable();
    let [_, doubled, short_a, short_b] = tracks;
    e.add_group("Kit", 1, &tracks).unwrap();
    // Put a muted region on top of another, and make two tracks start with shorter regions.
    for track in tracks {
        for bar in 0..64 {
            let muted = track == doubled && bar == 1;
            let start = if muted { 0 } else { bar * BAR };
            let length = if start == 0 && [short_a, short_b].contains(&track) {
                BEAT
            } else {
                BAR
            };
            let clip = e.add_midi_clip(track, start, length, "").unwrap();
            if muted {
                e.mute_clips(&[clip], true).unwrap();
            }
        }
    }

    let project = e.project();
    let mut looks = 0;
    for clip in project.clips() {
        let expected: Vec<_> = tracks
            .into_iter()
            .filter(|&track| track != clip.track)
            .flat_map(|track| project.clips().filter(move |other| other.track == track))
            .filter(|other| (other.start, other.length) == (clip.start, clip.length))
            .map(|other| other.id)
            .collect();
        CLIP_VISITS.set(0);
        let found: Vec<_> = project.partners(clip).collect();
        looks += CLIP_VISITS.get();
        assert_eq!(found, expected, "partners of {:?}", clip.id);
    }
    assert_eq!(looks, 256 * 3);
}

#[test]
fn a_drag_of_many_loops_is_one_edit() {
    let mut e = editor(0);
    let audio = e.audio_track();
    let midi = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let mut looped = Vec::new();
    for n in 0..32 {
        let start = i64::from(n) * 4 * BAR;
        let recording = e
            .add_recording(audio, two_bars(n), start, start, "")
            .unwrap();
        let notes = e.add_midi_clip(midi, start, BAR, "").unwrap();
        let until = Loop::Until(start + 3 * BAR);
        looped.extend([(recording, until), (notes, until)]);
    }
    let first = looped[0].0;
    e.loop_clips(&[first], Loop::Until(3 * BAR)).unwrap();
    looped[0].1 = Loop::Off;
    let before = e.project().clone();

    let label = "Loop Region";
    LOOP_REFRESHES.set(0);
    e.group(label, |e| {
        looped
            .iter()
            .try_for_each(|&(id, mode)| e.loop_clips(&[id], mode))
    })
    .unwrap();
    assert_eq!(LOOP_REFRESHES.get(), 64);
    let one_by_one = e.outgoing().last().unwrap().writes.clone();
    assert!(one_by_one.iter().any(|write| write.field == Field::RIGHT));
    assert!(
        one_by_one
            .iter()
            .any(|write| write.field == Field::LOOP && write.value == Value::Unset)
    );
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(*e.project(), before);

    LOOP_REFRESHES.set(0);
    e.loop_each(label, &looped).unwrap();
    assert_eq!(LOOP_REFRESHES.get(), 1);
    assert_eq!(e.outgoing().last().unwrap().writes, one_by_one);
    check(&e);
    assert_eq!(e.undo(UndoScope::Edits).unwrap(), label);
    assert_eq!(*e.project(), before);
    check(&e);
}

#[test]
fn a_loop_behind_the_end_of_the_song_is_no_edit_of_a_frozen_track() {
    let song = || {
        let mut e = editor(0);
        let frozen = e.audio_track();
        let other = e.audio_track();
        let muted = e.add_recording(frozen, two_bars(1), 0, 0, "Muted").unwrap();
        let audible = e
            .add_recording(frozen, two_bars(2), 2 * BAR, 2 * BAR, "Audible")
            .unwrap();
        let last = e
            .add_recording(other, two_bars(3), 6 * BAR, 6 * BAR, "Last")
            .unwrap();
        e.mute_clips(&[muted], true).unwrap();
        e.loop_clips(&[audible], Loop::UntilNext).unwrap();
        assert_eq!(e.project().clip(audible).unwrap().repeats_until, 8 * BAR);
        assert!(e.project().freeze_key(frozen).is_some());
        e.set_frozen([frozen].into());
        (
            e,
            [(last, Loop::Until(12 * BAR)), (muted, Loop::Until(5 * BAR))],
        )
    };

    for other_first in [true, false] {
        let (mut one_by_one, mut loops) = song();
        let (mut together, _) = song();
        if !other_first {
            loops.reverse();
        }
        let label = "Loop Region";
        let expected = one_by_one.group(label, |e| {
            loops
                .iter()
                .try_for_each(|&(id, mode)| e.loop_clips(&[id], mode))
        });
        let actual = together.loop_each(label, &loops);
        match (expected, actual) {
            (Ok(()), Ok(())) => assert!(other_first),
            (Err(EditError::Frozen(expected)), Err(EditError::Frozen(actual))) => {
                assert!(!other_first);
                assert_eq!(actual, expected);
            }
            results => panic!("different results for the same loops: {results:?}"),
        }
        assert_eq!(together.project(), one_by_one.project());
        check(&together);
    }
}
