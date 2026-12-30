//! Regions by track and time, and how often a large song is gone through.

use std::collections::BTreeSet;

use super::{BAR, BEAT, Band, editor, two_bars};
use crate::project::CLIP_VISITS;
use crate::{ClipTarget, Loop, Placed, Project, TrackKind, UndoScope};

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
