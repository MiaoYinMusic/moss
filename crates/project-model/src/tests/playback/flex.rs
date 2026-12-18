//! Markers in recordings. At 120 BPM, a beat has 24,000 frames.

use crate::tests::*;
use crate::{Bpm, ClipTarget, EditError, FlexMode, FlexPoint, Loop, NewRecording, UndoScope};

const FRAMES: i64 = 24_000;

fn at(frame: i64, heard_at: i64) -> FlexPoint {
    FlexPoint::new(frame, heard_at)
}

/// Two bars of audio at the start of a track with Flex.
fn rig() -> (Editor, TrackId, ClipId) {
    let mut e = editor(0);
    let track = e.audio_track();
    e.set_track_flex(track, Some(FlexMode::Slicing)).unwrap();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "Beat").unwrap();
    (e, track, clip)
}

impl Editor {
    fn points(&self, clip: ClipId) -> Vec<FlexPoint> {
        let source = self.project().clip(clip).unwrap().source;
        self.project().flex(source).points().to_vec()
    }

    /// Drags one hit. The beats around it stay.
    fn drag(&mut self, clip: ClipId, beat: i64, by: i64) -> Result<(), EditError> {
        let here = beat * FRAMES;
        let stay = |frame| at(frame, frame);
        let points = [
            stay(here - FRAMES),
            at(here, here + by),
            stay(here + FRAMES),
        ];
        self.flex(clip, &points, "Move Flex Marker")
    }
}

#[test]
fn a_dragged_hit_moves_alone_and_undo_brings_it_back() {
    let (mut e, track, clip) = rig();
    e.drag(clip, 2, 1_000).unwrap();
    let expected = [at(24_000, 24_000), at(48_000, 49_000), at(72_000, 72_000)];
    assert_eq!(e.points(clip), expected);
    assert_eq!(e.span(clip), (0, 2 * BAR), "the region stays");
    let span = e.project().audio_spans(track).remove(0);
    let (mode, map) = span.flex.unwrap();
    assert_eq!((mode, map.points()), (FlexMode::Slicing, &expected[..]));
    assert_eq!((span.first_frame, span.frames), (0, 192_000));

    e.drag(clip, 2, -500).unwrap();
    assert_eq!(e.points(clip)[1], at(48_000, 47_500));
    e.undo(UndoScope::Edits).unwrap();
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.points(clip), []);
    assert_eq!(e.project().audio_spans(track)[0].flex, None);
    check(&e);
}

#[test]
fn a_single_marker_holds_on_to_the_edges_of_the_region() {
    let (mut e, _, clip) = rig();
    e.flex(clip, &[at(48_000, 48_000)], "Add Flex Marker")
        .unwrap();
    assert_eq!(e.points(clip), [at(48_000, 48_000)], "it moves nothing");
    e.flex(clip, &[at(48_000, 60_000)], "Move Flex Marker")
        .unwrap();
    let expected = [at(0, 0), at(48_000, 60_000), at(192_000, 192_000)];
    assert_eq!(e.points(clip), expected);
    // The right edge of a shorter region takes over.
    e.trim_right(&[(clip, BAR)]).unwrap();
    e.flex(clip, &[at(48_000, 50_000)], "Move Flex Marker")
        .unwrap();
    let points = e.points(clip);
    assert_eq!(points.len(), 4);
    let edge = points[2];
    assert_eq!(edge.heard_at, 96_000);
    assert_eq!(
        e.project()
            .flex(e.project().clip(clip).unwrap().source)
            .points()[3],
        expected[2]
    );
}

#[test]
fn markers_stay_in_order_and_inside() {
    let (mut e, _, clip) = rig();
    e.drag(clip, 2, 0).unwrap();
    let before = e.points(clip);
    assert!(e.drag(clip, 2, FRAMES).is_err(), "onto the next");
    assert!(e.drag(clip, 2, FRAMES + 5).is_err(), "behind the next");
    assert!(e.flex(clip, &[at(192_001, 5)], "").is_err());
    assert!(e.flex(clip, &[at(96_000, -5)], "").is_err());
    assert_eq!(e.points(clip), before);
    let track = e.synth_track("Serum");
    let notes = e.chords(track, 0, BAR);
    assert!(e.flex(notes, &[at(0, 0)], "").is_err());
    assert!(e.set_track_flex(track, Some(FlexMode::Slicing)).is_err());
}

#[test]
fn copies_and_halves_go_their_own_way_after_an_edit() {
    let (mut e, track, clip) = rig();
    e.drag(clip, 2, 1_000).unwrap();
    let target = ClipTarget {
        clip,
        track,
        start: 4 * BAR,
    };
    let copy = e.copy_clips(&[target], false).unwrap()[0];
    assert_eq!(e.points(copy), e.points(clip), "a copy sounds the same");
    e.drag(copy, 2, 2_000).unwrap();
    assert_eq!(e.points(clip)[1], at(48_000, 49_000));
    assert_eq!(e.points(copy)[1], at(48_000, 50_000));

    let right = e.split_clips(&[clip], BAR).unwrap()[0];
    e.drag(right, 6, 3_000).unwrap();
    assert_eq!(e.points(clip).len(), 3, "the left half has not changed");
    assert_eq!(e.points(right).len(), 6);
    let project = e.project();
    let file = |clip: ClipId| {
        project
            .recording(project.clip(clip).unwrap().source)
            .unwrap()
            .file
    };
    assert_eq!(file(right), file(clip), "nothing is recorded twice");
    e.reset_flex(&[clip, right]).unwrap();
    assert!(e.points(clip).is_empty() && e.points(right).is_empty());
    assert_eq!(e.points(copy).len(), 3);
    check(&e);
}

#[test]
fn flexed_audio_follows_the_tempo_if_that_changes_nothing_now() {
    let (mut e, track, clip) = rig();
    e.drag(clip, 2, 1_000).unwrap();
    assert!(e.project().clip(clip).unwrap().follow_tempo);
    e.set_bpm(Bpm::new(60.0).unwrap()).unwrap();
    assert_eq!(e.span(clip), (0, 2 * BAR));
    assert_eq!(e.project().audio_spans(track)[0].speed, 0.5);

    let other = NewRecording {
        bpm: Bpm::new(100.0),
        ..two_bars(2)
    };
    let other = e.add_recording(track, other, 4 * BAR, 4 * BAR, "").unwrap();
    let before = e.span(other);
    e.drag(other, 2, 1_000).unwrap();
    assert!(!e.project().clip(other).unwrap().follow_tempo);
    assert_eq!(e.span(other), before);
}

#[test]
fn quantizing_moves_hits_to_the_grid_of_the_song() {
    let (mut e, _, clip) = rig();
    // Late, early, a ghost note near the early one, on the grid, and at the end.
    let hits = [24_700, 47_000, 48_900, 72_000, 191_900];
    e.quantize_audio(clip, &hits, BEAT, 1.0).unwrap();
    let expected = [
        at(0, 0),
        at(24_700, 24_000),
        at(48_900, 48_000),
        at(72_000, 72_000),
        at(192_000, 192_000),
    ];
    assert_eq!(e.points(clip), expected);
    e.quantize_audio(clip, &hits, BEAT, 1.0).unwrap();
    assert_eq!(e.points(clip), expected, "again makes no difference");
    e.undo(UndoScope::Edits).unwrap();
    e.quantize_audio(clip, &[24_700], BEAT, 0.5).unwrap();
    assert_eq!(e.points(clip)[1], at(24_700, 24_350));
}

#[test]
fn quantizing_counts_from_the_timeline_also_at_another_tempo() {
    let (mut e, track, _) = rig();
    // Recorded at 100 BPM and does not follow: a beat of the project has 24,000
    // frames all the same. The region begins 4,000 frames before a beat.
    let recording = NewRecording {
        bpm: Bpm::new(100.0),
        ..two_bars(2)
    };
    let start = 4 * BAR - BEAT / 6;
    let clip = e.add_recording(track, recording, start, start, "").unwrap();
    e.quantize_audio(clip, &[4_500, 27_000], BEAT, 1.0).unwrap();
    let heard: Vec<_> = e.points(clip).iter().map(|p| p.heard_at).collect();
    assert_eq!(heard[0], 0);
    for (heard, wanted) in heard[1..3].iter().zip([4_000, 28_000]) {
        assert!((heard - wanted).abs() <= 2, "{heard} {wanted}");
    }
}

#[test]
fn a_late_first_hit_comes_to_the_start_of_the_region() {
    let (mut e, _, clip) = rig();
    e.quantize_audio(clip, &[400, 24_100], BEAT, 1.0).unwrap();
    let points = e.points(clip);
    assert_eq!(points[..2], [at(400, 0), at(24_100, 24_000)]);
    let project = e.project();
    let (first, _) = project.flex_edges(project.clip(clip).unwrap()).unwrap();
    assert_eq!(first, at(400, 0), "what was before it is cut off");
}

#[test]
fn slices_lie_where_the_region_was_and_join_again() {
    let (mut e, track, clip) = rig();
    let parts = e
        .slice_clip(clip, &[48_000, 24_000, 24_001, 191_999])
        .unwrap();
    let spans: Vec<_> = parts.iter().map(|part| e.span(*part)).collect();
    assert_eq!(spans, [(0, BEAT), (BEAT, 2 * BEAT), (2 * BEAT, 2 * BAR)]);
    assert_eq!(
        e.project().audio_spans(track).len(),
        1,
        "it sounds the same"
    );
    e.join_clips(&parts).unwrap();
    assert_eq!(e.span(clip), (0, 2 * BAR));
    assert!(e.slice_clip(clip, &[]).is_err());
    e.undo(UndoScope::Edits).unwrap();
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project().clips().count(), 1);
}

#[test]
fn slicing_cuts_where_the_hit_is_heard() {
    let (mut e, _, clip) = rig();
    e.drag(clip, 2, 4_000).unwrap();
    let parts = e.slice_clip(clip, &[48_000]).unwrap();
    assert_eq!(e.span(parts[0]).1, 2 * BEAT + BEAT / 6);
}

#[test]
fn two_people_move_different_hits() {
    let mut band = Band::new(2);
    let track = band.editors[0].audio_track();
    let clip = band.editors[0]
        .add_recording(track, two_bars(1), 0, 0, "")
        .unwrap();
    band.editors[0].drag(clip, 1, 0).unwrap();
    band.sync_all();
    band.editors[0].drag(clip, 2, 1_000).unwrap();
    band.editors[1].drag(clip, 6, -1_000).unwrap();
    band.sync_all();
    let points = band.editors[0].points(clip);
    assert!(points.contains(&at(48_000, 49_000)) && points.contains(&at(144_000, 143_000)));
    // Both go for the same place: one wins, and everybody sees the same.
    band.editors[0]
        .flex(clip, &[at(100_000, 101_000)], "")
        .unwrap();
    band.editors[1]
        .flex(clip, &[at(100_000, 99_000)], "")
        .unwrap();
    band.editors[1]
        .flex(clip, &[at(100_500, 100_500)], "")
        .unwrap();
    band.sync_all();
    let points = band.editors[1].points(clip);
    assert_eq!(points.iter().filter(|p| p.frame == 100_000).count(), 1);
}

/// Five seconds that do not follow the tempo of the project, 120 BPM.
fn recorded_at(bpm: f64) -> (Editor, TrackId, ClipId) {
    let mut e = editor(0);
    let track = e.audio_track();
    e.set_track_flex(track, Some(FlexMode::Slicing)).unwrap();
    let take = NewRecording {
        frames: 240_000,
        bpm: Bpm::new(bpm),
        follow_tempo: false,
        ..two_bars(1)
    };
    let clip = e.add_recording(track, take, 0, 0, "").unwrap();
    (e, track, clip)
}

#[test]
fn slicing_with_flex_off_cuts_at_the_recorded_hit() {
    let (mut e, track, clip) = recorded_at(120.);
    e.flex(clip, &[at(24_000, 30_000)], "Move").unwrap();
    e.set_track_flex(track, None).unwrap();
    let parts = e.slice_clip(clip, &[24_000]).unwrap();
    assert_eq!(e.project().clip(parts[1]).unwrap().start, BEAT);
}

#[test]
fn slicing_ignores_hits_outside_the_file() {
    let (mut e, _, clip) = recorded_at(400.);
    e.trim_left(&[(clip, BEAT)]).unwrap();
    let parts = e.slice_clip(clip, &[i64::MIN, 48_000, i64::MAX]).unwrap();
    assert_eq!(parts.len(), 2);
}

#[test]
fn many_slices_stay_on_the_original_clock() {
    let (mut e, track, clip) = recorded_at(100.);
    e.flex(clip, &[at(220_000, 221_000), at(210_000, 210_000)], "Move")
        .unwrap();
    let before = e.project().audio_spans(track);
    let hits: Vec<_> = (1..=2000).map(|i| i * 105).collect();
    let parts = e.slice_clip(clip, &hits).unwrap();
    assert_eq!(parts.len(), 2001);
    assert_eq!(e.project().clip(parts[2000]).unwrap().start, 134_400);
    let after = e.project().audio_spans(track);
    assert_eq!(after.len(), 1);
    assert_eq!(after, before);
    e.join_clips(&parts).unwrap();
    assert_eq!(e.project().audio_spans(track), before);
}

#[test]
fn zero_strength_leaves_the_recording_alone() {
    let (mut e, _, clip) = recorded_at(120.);
    let before = e.project().clone();
    e.quantize_audio(clip, &[23_000, 24_700], BEAT, 0.).unwrap();
    assert_eq!(*e.project(), before);
}

#[test]
fn two_hits_can_move_halfway_to_the_same_line() {
    let (mut e, _, clip) = recorded_at(120.);
    e.quantize_audio(clip, &[23_000, 24_700], BEAT, 0.5)
        .unwrap();
    let map = e.project().flex(e.project().clip(clip).unwrap().source);
    assert_eq!(map.heard_at(23_000.), 23_500.);
    assert_eq!(map.heard_at(24_700.), 24_350.);
}

#[test]
fn moved_copies_trimmed_beyond_the_markers_use_the_shifted_file() {
    let (mut e, track, clip) = recorded_at(120.);
    let points = [at(48_000, 48_000), at(72_000, 74_000), at(96_000, 96_000)];
    e.flex(clip, &points, "Move").unwrap();
    e.delete_flex_markers(clip, &[96_000]).unwrap();
    let other = e.duplicate_track(track, |_| true).unwrap();
    let target = ClipTarget {
        clip,
        track: other,
        start: 0,
    };
    let copy = e.copy_clips(&[target], false).unwrap()[0];
    e.trim_right(&[(clip, BEAT)]).unwrap();
    e.trim_left(&[(copy, 5 * BEAT)]).unwrap();
    e.move_clips(&[ClipTarget {
        clip: copy,
        start: BEAT,
        ..target
    }])
    .unwrap();
    let project = e.project();
    let span = project.audio_spans(other).remove(0);
    assert_eq!((span.start, span.first_frame), (BEAT, 120_000));
    let (_, map) = span.flex.unwrap();
    assert_eq!(map.frame_at(span.first_frame as f64), 118_000.);
    let edges = |id| project.flex_edges(project.clip(id).unwrap()).unwrap();
    assert_eq!(edges(copy).0, at(118_000, 120_000));
    assert_eq!(edges(clip).1, at(24_000, 24_000));
}

#[test]
fn stationary_markers_do_not_require_a_render() {
    let (mut e, track, clip) = recorded_at(120.);
    let points: Vec<_> = (1..=2000).map(|i| at(i * 100, i * 100)).collect();
    e.flex(clip, &points, "Hold").unwrap();
    assert!(e.project().audio_spans(track)[0].flex.is_none());
    let hits: Vec<_> = points.iter().map(|p| p.frame + 4).collect();
    e.quantize_audio(clip, &hits, 64, 1.).unwrap();
    let map = e.project().flex(e.project().clip(clip).unwrap().source);
    assert_eq!(map.points(), points, "no move adds no edge markers");
}

#[test]
fn each_pass_of_a_one_frame_loop_starts_over() {
    let mut e = editor(0);
    let track = e.audio_track();
    e.set_track_flex(track, Some(FlexMode::Slicing)).unwrap();
    let take = NewRecording {
        frames: 1,
        bpm: None,
        ..two_bars(1)
    };
    let clip = e.add_recording(track, take, 0, 0, "").unwrap();
    e.loop_clips(&[clip], Loop::Until(4)).unwrap();
    let spans = e.project().audio_spans(track);
    assert_eq!(spans.len(), 4);
    assert!(spans.iter().all(|s| s.first_frame == 0 && s.frames == 1));
}

/// A recording that both see, with Flex on its track.
fn band() -> (Band, TrackId, ClipId) {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.audio_track();
    anna.set_track_flex(track, Some(FlexMode::Slicing)).unwrap();
    let clip = anna.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    band.sync_all();
    (band, track, clip)
}

#[test]
fn undo_does_not_take_away_what_somebody_else_has_flexed_since() {
    let (mut band, _, clip) = band();
    // From the first marker on, each half of a split region has its own.
    band.editors[0].split_clips(&[clip], BAR).unwrap();
    band.editors[0].drag(clip, 1, 1_000).unwrap();
    band.sync_all();
    let theirs = at(72_000, 73_000);
    band.editors[1].flex(clip, &[theirs], "").unwrap();
    band.sync_all();
    let blocked = band.editors[0].undo(UndoScope::Edits).unwrap_err();
    assert!(blocked.to_string().contains("flex markers"), "{blocked}");
    assert!(band.editors[0].points(clip).contains(&theirs));
}

#[test]
fn a_deleted_copy_that_comes_back_has_its_own_markers() {
    let (mut band, track, clip) = band();
    let target = ClipTarget {
        clip,
        track,
        start: 3 * BAR,
    };
    let copy = band.editors[0].copy_clips(&[target], false).unwrap()[0];
    band.editors[0].delete_clips(&[copy]).unwrap();
    band.sync_all();
    band.editors[1].drag(clip, 1, 1_000).unwrap();
    band.sync_all();
    band.editors[0].undo(UndoScope::Edits).unwrap();
    assert_eq!(band.editors[0].points(copy), []);
    assert_ne!(band.editors[0].points(clip), []);
}

#[test]
fn hits_that_pass_each_other_after_a_merge_are_the_same_for_everybody() {
    for target in [35_000, 40_000] {
        let (mut band, track, clip) = band();
        // Else both switch it on, and neither can undo that alone.
        band.editors[0].set_follow_tempo(&[clip], true).unwrap();
        band.sync_all();
        band.editors[0]
            .flex(clip, &[at(24_000, 40_000)], "")
            .unwrap();
        band.editors[1]
            .flex(clip, &[at(48_000, target)], "")
            .unwrap();
        let theirs = band.editors[1].points(clip);
        band.sync_all();
        let [anna, ben] = &mut band.editors[..] else {
            unreachable!()
        };
        assert_eq!(
            anna.project().audio_spans(track),
            ben.project().audio_spans(track)
        );
        assert_eq!(anna.points(clip).len(), 3);
        anna.undo(UndoScope::Edits).unwrap();
        assert_eq!(anna.points(clip), theirs);
    }
}

#[test]
fn flex_remembers_how_it_was_while_it_is_off() {
    let mut e = editor(0);
    let track = e.audio_track();
    let modes = |e: &Editor| {
        let track = e.project().track(track).unwrap();
        (track.flex, track.flex_before)
    };
    assert_eq!(modes(&e), (None, None));
    // Off already, and nothing to remember.
    e.set_track_flex(track, None).unwrap();
    assert_eq!(modes(&e), (None, None));
    for mode in [FlexMode::Slicing, FlexMode::Polyphonic] {
        e.set_track_flex(track, Some(mode)).unwrap();
        assert_eq!(modes(&e), (Some(mode), None));
        e.set_track_flex(track, None).unwrap();
        e.set_track_flex(track, None).unwrap();
        assert_eq!(modes(&e), (None, Some(mode)));
    }
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(modes(&e), (Some(FlexMode::Polyphonic), None));
}

use crate::{PitchEdit, PitchNote, PitchScale};

fn voices() -> (Band, ClipId, PitchNote) {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let t = e.audio_track();
    e.set_track_flex(t, Some(FlexMode::Pitch)).unwrap();
    let c = e.add_recording(t, two_bars(7), 0, 0, "Voice").unwrap();
    band.sync_all();
    (band, c, PitchNote::new(24000, 48000, 6130))
}

fn changed(e: &Editor, c: ClipId) -> Vec<PitchNote> {
    let p = e.project();
    p.pitch_notes(p.clip(c).unwrap().source, &[])
}

#[test]
fn simultaneous_first_edits_and_personal_undo() {
    for (who, copy) in [(0, false), (1, false), (0, true), (1, true)] {
        let (mut b, original, n) = voices();
        let c = if copy {
            let track = b.editors[0].project().clip(original).unwrap().track;
            let copy = b.editors[0]
                .copy_clips(
                    &[ClipTarget {
                        clip: original,
                        track,
                        start: 3 * BAR,
                    }],
                    false,
                )
                .unwrap()[0];
            b.sync_all();
            copy
        } else {
            original
        };
        b.editors[0]
            .tune_notes(
                c,
                &[n],
                PitchEdit {
                    shift: Some(70),
                    ..Default::default()
                },
            )
            .unwrap();
        b.editors[1]
            .tune_notes(
                c,
                &[n],
                PitchEdit {
                    gain: Some(-30),
                    ..Default::default()
                },
            )
            .unwrap();
        b.sync_all();
        let both = PitchNote {
            shift: 70,
            gain: -30,
            ..n
        };
        assert_eq!(changed(&b.editors[0], c), [both]);
        if copy {
            assert!(changed(&b.editors[0], original).is_empty());
        }
        b.editors[who].undo(UndoScope::Edits).unwrap();
        b.sync_all();
        let left = changed(&b.editors[0], c)[0];
        assert_eq!(
            (left.shift, left.gain),
            if who == 0 { (0, -30) } else { (70, 0) }
        );
        b.editors[who].redo(UndoScope::Edits).unwrap();
        b.sync_all();
        assert_eq!(changed(&b.editors[0], c), [both]);
    }
}

#[test]
fn split_against_split_and_reset_against_tune() {
    let (mut b, c, n) = voices();
    b.editors[0].split_pitch_note(c, n, 32000).unwrap();
    b.editors[1].split_pitch_note(c, n, 40000).unwrap();
    b.sync_all();
    let parts = changed(&b.editors[0], c);
    assert_eq!(
        parts.iter().map(|n| (n.from, n.to)).collect::<Vec<_>>(),
        [(24000, 32000), (32000, 40000), (40000, 48000)]
    );
    b.editors[0].join_pitch_notes(c, &parts).unwrap();
    b.sync_all();
    assert_eq!(changed(&b.editors[1], c), [n]);
    b.editors[0].reset_pitch(c, &[n]).unwrap();
    b.editors[1]
        .tune_notes(
            c,
            &[n],
            PitchEdit {
                shift: Some(10),
                ..Default::default()
            },
        )
        .unwrap();
    b.sync_all();
    assert!(changed(&b.editors[0], c).is_empty());
    b.editors[0].undo(UndoScope::Edits).unwrap();
    b.sync_all();
    assert_eq!(changed(&b.editors[1], c)[0].shift, 10);
}

#[test]
fn pitch_edits_stay_in_their_recording_and_midi_follows_the_markers() {
    let (mut b, c, n) = voices();
    let e = &mut b.editors[0];
    let scale = PitchScale {
        root: 0,
        intervals: PitchScale::MAJOR,
    };
    assert!(e.correct_pitch(c, &[n], scale, f64::NAN).is_err());
    assert!(e.split_pitch_note(c, n, n.to).is_err());
    assert!(
        e.tune_notes(
            c,
            &[n],
            PitchEdit {
                gain: Some(121),
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(changed(e, c).is_empty());
    e.correct_pitch(c, &[n], scale, 0.5).unwrap();
    let note = changed(e, c)[0];
    assert_eq!(note.shift, 35);
    e.split_pitch_note(c, note, 36000).unwrap();
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(changed(e, c), [note]);
    let source = e.project().clip(c).unwrap().source;
    let underlying = PitchNote::new(12000, 72000, 6070);
    let displayed = e.project().pitch_notes(source, &[underlying]);
    assert_eq!(
        displayed,
        [
            PitchNote {
                to: n.from,
                ..underlying
            },
            note,
            PitchNote {
                from: n.to,
                ..underlying
            }
        ]
    );
    let track = e.project().clip(c).unwrap().track;
    let copy = e
        .copy_clips(
            &[ClipTarget {
                clip: c,
                track,
                start: 3 * BAR,
            }],
            false,
        )
        .unwrap()[0];
    e.move_pitch_notes(copy, &[note], &[note], 12000, 0)
        .unwrap();
    assert_eq!(changed(e, copy), [note]);
    assert!(e.points(c).is_empty());
    e.set_region_transpose(&[copy], 2).unwrap();
    e.set_region_fine_tune(&[copy], -40).unwrap();
    assert!(e.notes_from_audio(copy, &[note], Some(track)).is_err());
    let midi = e
        .notes_from_audio(
            copy,
            &[PitchNote {
                level: -150,
                ..note
            }],
            None,
        )
        .unwrap();
    let region = e.project().clip(midi).unwrap();
    let notes = e.project().notes(region.source);
    assert_eq!((notes[0].key, notes[0].velocity), (63, 97));
    assert_eq!((notes[0].start, notes[0].length), (BEAT * 3 / 2, BEAT / 2));
    e.undo(UndoScope::Edits).unwrap();
    assert!(e.project().clip(midi).is_none());
    e.set_track_flex(track, Some(FlexMode::Polyphonic)).unwrap();
    assert!(e.project().audio_spans(track)[0].pitch.notes.is_empty());
    assert_eq!(changed(e, c), [note]);
    check(e);
}

#[test]
fn join_and_pack_refuse_different_region_pitches() {
    for pack in [false, true] {
        for fine in [false, true] {
            let (mut b, c, _) = voices();
            let e = &mut b.editors[0];
            let right = e.split_clips(&[c], BAR).unwrap()[0];
            if fine {
                e.set_region_fine_tune(&[right], -15).unwrap();
            } else {
                e.set_region_transpose(&[right], 5).unwrap();
            }
            let ids = [c, right];
            let result = if pack {
                e.pack_takes(&ids)
            } else {
                e.join_clips(&ids)
            };
            assert!(
                matches!(result,Err(EditError::Impossible(message)) if message.contains(if fine {"Fine Tune"} else {"Transpose"})),
                "{pack} {fine} {result:?}"
            );
            assert!(e.project().clip(right).is_some());
        }
    }
}

#[test]
fn clipped_notes_move_only_the_edge_inside_the_region() {
    for left in [true, false] {
        for body in [true, false] {
            let (mut b, c, n) = voices();
            let e = &mut b.editors[0];
            let cut = BEAT * 3 / 2;
            if left {
                e.trim_left(&[(c, cut)]).unwrap();
            } else {
                e.trim_right(&[(c, cut)]).unwrap();
            }
            let delta = if left { 2000 } else { -2000 };
            e.move_pitch_notes(
                c,
                &[n],
                &[n],
                if !left || body { delta } else { 0 },
                if left || body { delta } else { 0 },
            )
            .unwrap();
            let edge = if left { 48000 } else { 24000 };
            assert!(e.points(c).contains(&at(edge, edge + delta)));
            assert!(e.points(c).contains(&at(36000, 36000)));
            assert!(e.move_pitch_notes(c, &[n], &[n], -40000, -40000).is_err());
        }
    }
}

#[test]
fn splitting_keeps_drift_only_on_the_outer_edges() {
    let (mut b, c, n) = voices();
    let e = &mut b.editors[0];
    e.tune_notes(
        c,
        &[n],
        PitchEdit {
            drift_in: Some(-200),
            drift_out: Some(150),
            gain: Some(-200),
            shift: Some(30),
            ..Default::default()
        },
    )
    .unwrap();
    let tuned = changed(e, c)[0];
    e.split_pitch_note(c, tuned, 36000).unwrap();
    assert_eq!(
        changed(e, c),
        [
            PitchNote {
                to: 36000,
                drift_out: 0,
                ..tuned
            },
            PitchNote {
                from: 36000,
                drift_in: 0,
                ..tuned
            }
        ]
    );
}

#[test]
fn editing_the_tail_of_a_join_preserves_other_controls() {
    let (mut b, c, n) = voices();
    let middle = PitchNote::new(48000, 72000, 6200);
    let last = PitchNote::new(72000, 96000, 6300);
    b.editors[0]
        .tune_notes(
            c,
            &[n],
            PitchEdit {
                shift: Some(100),
                gain: Some(-120),
                ..Default::default()
            },
        )
        .unwrap();
    b.sync_all();
    let first = changed(&b.editors[0], c)[0];
    b.editors[0]
        .join_pitch_notes(c, &[first, middle, last])
        .unwrap();
    b.editors[1].shift_pitch(c, &[middle], 300).unwrap();
    b.sync_all();
    let tail = PitchNote {
        from: last.from,
        to: last.to,
        ..first
    };
    let e = &mut b.editors[0];
    let original = changed(e, c);
    assert_eq!(original[2], tail);
    e.reset_pitch(c, &[tail]).unwrap();
    assert_eq!(
        changed(e, c)[2],
        PitchNote::new(tail.from, tail.to, tail.heard)
    );
    e.undo(UndoScope::Edits).unwrap();
    e.tune_notes(
        c,
        &[tail],
        PitchEdit {
            shift: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(changed(e, c)[2], PitchNote { shift: 0, ..tail });
    e.undo(UndoScope::Edits).unwrap();
    e.shift_pitch(c, &[tail], 10).unwrap();
    b.sync_all();
    for e in &b.editors {
        let notes = changed(e, c);
        assert_eq!(notes[..2], original[..2]);
        assert_eq!(notes[2], PitchNote { shift: 110, ..tail });
    }
}

#[test]
fn audio_copies_and_unpacked_takes_keep_both_kinds_of_pitch() {
    let (mut b, c, n) = voices();
    let e = &mut b.editors[0];
    let track = e.project().clip(c).unwrap().track;
    e.shift_pitch(c, &[n], 75).unwrap();
    e.set_region_fine_tune(&[c], -15).unwrap();
    e.set_region_transpose(&[c], 3).unwrap();
    let notes = changed(e, c);
    for alias in [true, false] {
        let copy = e
            .copy_clips(
                &[ClipTarget {
                    clip: c,
                    track,
                    start: 2 * BAR,
                }],
                alias,
            )
            .unwrap()[0];
        let right = e.split_clips(&[copy], 3 * BAR).unwrap()[0];
        assert_eq!(changed(e, right), notes);
        e.join_clips(&[copy, right]).unwrap();
        assert_eq!(
            e.project().audio_spans(track)[1].pitch,
            e.project().audio_spans(track)[0].pitch
        );
        e.delete_clips(&[copy]).unwrap();
    }
    let copy = e
        .copy_clips(
            &[ClipTarget {
                clip: c,
                track,
                start: 2 * BAR,
            }],
            false,
        )
        .unwrap()[0];
    let folder = e.pack_takes(&[c, copy]).unwrap();
    let ids = e.unpack_takes(folder, true).unwrap();
    assert_eq!(ids.len(), 4);
    for id in ids {
        let clip = e.project().clip(id).unwrap();
        assert_eq!((clip.transpose, clip.fine_tune), (3, -15));
        assert_eq!(changed(e, id), notes);
        assert_eq!(
            e.project().track(clip.track).unwrap().flex,
            Some(FlexMode::Pitch)
        );
    }
}

#[test]
fn restoring_boundaries_validates_the_whole_recording() {
    let (mut b, c, n) = voices();
    let e = &mut b.editors[0];
    let track = e.project().clip(c).unwrap().track;
    e.set_track_flex(track, None).unwrap();
    e.trim_left(&[(c, 3 * BEAT)]).unwrap();
    assert!(e.restore_pitch(c, &[n, n]).is_err());
    assert!(
        e.restore_pitch(c, &[n, PitchNote::new(n.to, 300000, n.heard)])
            .is_err()
    );
    assert!(changed(e, c).is_empty());
    e.restore_pitch(c, &[n]).unwrap();
    assert_eq!(changed(e, c), [n]);
    assert!(e.restore_pitch(c, &[n]).is_err());
}

fn shift(e: &mut Editor, c: ClipId, n: PitchNote, shift: i32) {
    let edit = PitchEdit {
        shift: Some(shift),
        ..Default::default()
    };
    e.tune_notes(c, &[n], edit).unwrap();
}

#[test]
fn going_back_gives_pitch_notes_their_length_again() {
    let (mut b, c, n) = voices();
    let e = &mut b.editors[0];
    shift(e, c, n, 200);
    let tuned = changed(e, c);
    let then = e.history().last().unwrap().id;
    let next = PitchNote::new(48000, 72000, 6200);
    e.split_pitch_note(c, tuned[0], 36000).unwrap();
    let split = changed(e, c);
    e.go_back_to(then).unwrap();
    assert_eq!(changed(e, c), tuned);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(changed(e, c), split);
    e.undo(UndoScope::Edits).unwrap();
    e.join_pitch_notes(c, &[tuned[0], next]).unwrap();
    assert_eq!(changed(e, c)[0].to, 72000);
    e.go_back_to(then).unwrap();
    b.sync_all();
    assert_eq!(changed(&b.editors[1], c), tuned);
}

/// Anna tunes a note while Ben, who does not know, cuts or joins it later.
#[test]
fn undoing_a_cut_gives_back_the_range_that_somebody_else_has_tuned() {
    for is_split in [true, false] {
        for ben_first in [true, false] {
            let (mut b, c, n) = voices();
            shift(&mut b.editors[0], c, n, 200);
            let tuned = changed(&b.editors[0], c);
            // His clock is later.
            let ben = &mut b.editors[1];
            let track = ben.project().clip(c).unwrap().track;
            ben.rename_track(track, "Voice").unwrap();
            if is_split {
                ben.split_pitch_note(c, n, 36000).unwrap();
            } else {
                let next = PitchNote::new(48000, 72000, 6200);
                ben.join_pitch_notes(c, &[n, next]).unwrap();
            }
            if ben_first {
                b.sync(1);
            }
            b.sync_all();
            assert_ne!(changed(&b.editors[0], c), tuned);
            b.editors[1].undo(UndoScope::Edits).unwrap();
            b.sync_all();
            assert_eq!(changed(&b.editors[0], c), tuned, "{is_split} {ben_first}");
        }
    }
}

#[test]
fn a_cut_stays_when_somebody_else_works_with_one_part() {
    let (mut b, c, n) = voices();
    shift(&mut b.editors[0], c, n, 200);
    let tuned = changed(&b.editors[0], c)[0];
    b.editors[0].split_pitch_note(c, tuned, 36000).unwrap();
    b.sync_all();
    let parts = changed(&b.editors[1], c);
    let louder = PitchEdit {
        gain: Some(-60),
        ..Default::default()
    };
    b.editors[1].tune_notes(c, &parts[1..], louder).unwrap();
    b.sync_all();
    let error = b.editors[0].undo(UndoScope::Edits).unwrap_err();
    assert!(matches!(error, EditError::UndoBlocked { .. }), "{error}");
    b.editors[1].undo(UndoScope::Edits).unwrap();
    b.sync_all();
    b.editors[0].undo(UndoScope::Edits).unwrap();
    assert_eq!(changed(&b.editors[0], c), [tuned]);
}

#[test]
fn pitch_releases_never_compete_with_attacks_for_the_grid() {
    let attacks = [720, 49_200, 97_440, 145_440];
    let notes = attacks.map(|f| PitchNote::new(f as u64, f as u64 + 43_200, 6040));
    for locked in [false, true] {
        for delta in [-960, 1440, 3000] {
            let (mut e, t, clip) = rig();
            let mut clips = vec![clip];
            if locked {
                let room = e.audio_track();
                clips.push(e.add_recording(room, two_bars(2), 0, 0, "Room").unwrap());
                let g = e.add_group("Pair", 1, &[t, room]).unwrap();
                e.set_group_setting(g, crate::Field::GROUP_QUANTIZE_LOCKED, true)
                    .unwrap();
            }
            e.set_track_flex(t, Some(FlexMode::Pitch)).unwrap();
            for &id in &clips {
                let track = e.project().clip(id).unwrap().track;
                let later = e
                    .add_recording(track, two_bars(3), 3 * BAR, 0, "Later")
                    .unwrap();
                e.tune_notes(
                    later,
                    &notes[..1],
                    PitchEdit {
                        shift: Some(70),
                        ..Default::default()
                    },
                )
                .unwrap();
            }
            let map = |e: &Editor, id| e.project().flex(e.project().clip(id).unwrap().source);
            let quantize = |e: &mut Editor| {
                e.quantize_recording(clip, &attacks, BEAT, FlexMode::Slicing)
                    .unwrap()
            };
            quantize(&mut e);
            let plain = map(&e, clip);
            e.undo(UndoScope::Edits).unwrap();
            e.move_pitch_notes(clip, &notes[2..3], &notes, delta, delta)
                .unwrap();
            for &id in &clips {
                let edges = e
                    .project()
                    .flex_edges(e.project().clip(id).unwrap())
                    .unwrap();
                let m = map(&e, id);
                assert!(m.points().iter().any(|p| p.frame == notes[1].to as i64));
                assert_eq!(m.hit_frames(edges, attacks.into_iter()), attacks);
            }
            quantize(&mut e);
            for &id in &clips {
                let t = e.project().clip(id).unwrap().track;
                assert_eq!(e.project().track(t).unwrap().flex, Some(FlexMode::Pitch));
                assert_eq!(e.project().audio_spans(t)[1].pitch.notes[0].shift, 70);
                assert!(map(&e, id).is_release(notes[2].to as i64));
                for hit in attacks {
                    assert_eq!(map(&e, id).heard_at(hit as f64), plain.heard_at(hit as f64));
                }
            }
        }
    }
}

#[test]
fn markers_of_an_older_moss_stay_hits_until_a_note_is_moved() {
    let (mut e, track, clip) = rig();
    e.set_track_flex(track, Some(FlexMode::Pitch)).unwrap();
    let attacks = [720, 49_200, 97_440, 145_440];
    let notes = attacks.map(|f| PitchNote::new(f as u64, f as u64 + 43_200, 6040));
    e.move_pitch_notes(clip, &notes[1..2], &notes, 960, 960)
        .unwrap();
    let source = e.project().clip(clip).unwrap().source;
    let markers = e.project().events[&source].flex.clone();
    e.edit(crate::ChangeKind::Edit, "As 0.2.3", |e| {
        for marker in &markers {
            e.put(marker.id, crate::Field::PITCH_END, crate::Value::Unset);
        }
        Ok(())
    })
    .unwrap();
    let hits = |e: &Editor| {
        let clip = e.project().clip(clip).unwrap();
        let map = e.project().flex(clip.source);
        let edges = e.project().flex_edges(clip).unwrap();
        (
            map.hit_frames(edges, std::iter::empty()),
            map.points().len(),
        )
    };
    let (found, all) = hits(&e);
    assert_eq!(found.len(), all);
    let before = e.project().audio_spans(track);
    e.move_pitch_notes(clip, &notes[3..], &notes, 960, 960)
        .unwrap();
    assert_eq!(hits(&e).0, attacks);
    assert_ne!(e.project().audio_spans(track), before);
}

#[test]
fn a_shared_pitch_edge_is_an_attack_and_cloned_releases_stay_releases() {
    let (mut e, track, c) = rig();
    e.set_track_flex(track, Some(FlexMode::Pitch)).unwrap();
    let notes = [
        PitchNote::new(24000, 48000, 6100),
        PitchNote::new(48000, 72000, 6300),
    ];
    e.move_pitch_notes(c, &notes, &notes, 500, 500).unwrap();
    let copy = e
        .copy_clips(
            &[ClipTarget {
                clip: c,
                track,
                start: 3 * BAR,
            }],
            false,
        )
        .unwrap()[0];
    for id in [c, copy] {
        let p = e.project();
        let region = p.clip(id).unwrap();
        let m = p.flex(region.source);
        assert_eq!(
            m.hit_frames(p.flex_edges(region).unwrap(), std::iter::empty()),
            [24000, 48000]
        );
    }
}
