use super::*;
use crate::{Bpm, ClipTarget, ControlKind, Loop, NewControl, PlayControl};

/// `(start, end, key)`
fn played(editor: &Editor, track: TrackId) -> Vec<(Ticks, Ticks, u8)> {
    let performance = editor.project().performance(track);
    let notes = performance.notes.iter();
    notes.map(|n| (n.start, n.end, n.key)).collect()
}

fn clip_with(e: &mut Editor, track: TrackId, start: Ticks, notes: &[NewNote]) -> ClipId {
    let clip = e.add_midi_clip(track, start, 2 * BAR, "").unwrap();
    let source = e.project().clip(clip).unwrap().source;
    e.add_notes(source, notes).unwrap();
    clip
}

#[test]
fn notes_are_cut_at_both_edges() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = clip_with(
        &mut e,
        track,
        BAR,
        &[
            note(0, BEAT, 60),        // before the left edge
            note(BEAT, 2 * BEAT, 61), // over it
            note(3 * BEAT, BAR, 62),  // over the right edge
            note(BAR + 2 * BEAT, BEAT, 63),
        ],
    );
    e.trim_left(&[(clip, BAR + 2 * BEAT)]).unwrap();
    e.trim_right(&[(clip, 2 * BAR + BEAT)]).unwrap();
    assert_eq!(
        played(&e, track),
        [
            (BAR + 2 * BEAT, BAR + 3 * BEAT, 61),
            (BAR + 3 * BEAT, 2 * BAR + BEAT, 62)
        ]
    );
    e.mute_clips(&[clip], true).unwrap();
    assert_eq!(played(&e, track), []);
}

#[test]
fn a_split_cannot_be_heard_until_a_half_moves() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = clip_with(&mut e, track, 0, &[note(0, 2 * BAR, 60)]);
    let right = e.split_clips(&[clip], BAR).unwrap()[0];
    assert_eq!(played(&e, track), [(0, 2 * BAR, 60)]);
    e.move_clips(&[ClipTarget {
        clip: right,
        track,
        start: 2 * BAR,
    }])
    .unwrap();
    assert_eq!(
        played(&e, track),
        [(0, BAR, 60), (2 * BAR, 3 * BAR, 60)],
        "the rest of the note sounds where the second half went"
    );
}

#[test]
fn loops_repeat_and_the_last_pass_is_cut_off() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = clip_with(&mut e, track, 0, &[note(0, BAR, 60), note(BAR, BAR, 62)]);
    e.loop_clips(&[clip], Loop::Until(5 * BAR + BEAT)).unwrap();
    assert_eq!(
        played(&e, track),
        [
            (0, BAR, 60),
            (BAR, 2 * BAR, 62),
            (2 * BAR, 3 * BAR, 60),
            (3 * BAR, 4 * BAR, 62),
            (4 * BAR, 5 * BAR, 60),
            (5 * BAR, 5 * BAR + BEAT, 62),
        ]
    );
    let passes: Vec<_> = e.project().clip(clip).unwrap().passes().collect();
    assert_eq!(passes.len(), 3);
    assert_eq!(passes[2], (4 * BAR, 5 * BAR + BEAT));
}

#[test]
fn overlapping_regions_sound_together_but_strike_a_key_once() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    clip_with(&mut e, track, 0, &[note(0, BAR, 60), note(0, BEAT, 64)]);
    clip_with(&mut e, track, 0, &[note(0, BEAT, 60), note(BEAT, BEAT, 64)]);
    clip_with(&mut e, track, 0, &[note(2 * BEAT, BEAT, 60)]);
    assert_eq!(
        played(&e, track),
        [
            // Two strokes at once are one, as long as the longer.
            (0, 2 * BEAT, 60),
            (0, BEAT, 64),
            (BEAT, 2 * BEAT, 64),
            (2 * BEAT, 3 * BEAT, 60),
        ]
    );
}

#[test]
fn controllers_are_caught_up_with_and_let_go() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = clip_with(&mut e, track, 0, &[note(0, BAR, 60)]);
    let source = e.project().clip(clip).unwrap().source;
    let pedal = ControlKind::Controller(64);
    let volume = ControlKind::Controller(7);
    let control = |tick, kind, amount| NewControl { tick, kind, amount };
    e.add_controls(
        source,
        &[
            control(0, pedal, 1.0),
            control(BEAT, volume, 0.25),
            control(2 * BEAT, volume, 0.5),
            control(BAR + BEAT, ControlKind::PitchBend, -9.0),
        ],
    )
    .unwrap();
    e.trim_left(&[(clip, BAR)]).unwrap();
    let play = |tick, kind, amount| PlayControl { tick, kind, amount };
    assert_eq!(
        e.project().performance(track).controls,
        [
            // What was set before the edge, and only the last of it.
            play(BAR, volume, 0.5),
            play(BAR, pedal, 1.0),
            play(BAR + BEAT, ControlKind::PitchBend, -1.0),
            // Nothing is left hanging after the region.
            play(2 * BAR, pedal, 0.0),
            play(2 * BAR, ControlKind::PitchBend, 0.0),
        ]
    );
}

/// `(file, start, end, first frame, frames)`
fn spans(editor: &Editor, track: TrackId) -> Vec<(u8, Ticks, Ticks, u64, u64)> {
    let spans = editor.project().audio_spans(track);
    let spans = spans.iter();
    spans
        .map(|s| (s.file.0[0], s.start, s.end, s.first_frame, s.frames))
        .collect()
}

const FRAMES_PER_BAR: u64 = 96_000;

#[test]
fn the_audio_region_that_starts_later_covers_the_other() {
    let mut e = editor(0);
    let track = e.audio_track();
    let late = e.add_recording(track, two_bars(2), BAR, 0, "").unwrap();
    let long = NewRecording {
        frames: 4 * FRAMES_PER_BAR,
        ..two_bars(1)
    };
    // Put down later, but it starts earlier.
    e.add_recording(track, long, 0, 0, "").unwrap();
    assert_eq!(
        spans(&e, track),
        [
            (1, 0, BAR, 0, FRAMES_PER_BAR),
            (2, BAR, 3 * BAR, 0, 2 * FRAMES_PER_BAR),
            (1, 3 * BAR, 4 * BAR, 3 * FRAMES_PER_BAR, FRAMES_PER_BAR),
        ]
    );
    e.set_clip_fades(&[late], 10.0, 20.0).unwrap();
    let fades: Vec<_> = (e.project().audio_spans(track).iter())
        .map(|s| (s.fade_in_ms, s.fade_out_ms))
        .collect();
    assert_eq!(fades, [(0.0, 0.0), (10.0, 20.0), (0.0, 0.0)]);
    e.mute_clips(&[late], true).unwrap();
    assert_eq!(spans(&e, track), [(1, 0, 4 * BAR, 0, 4 * FRAMES_PER_BAR)]);
    // Together at the start: what was put down last is on top.
    e.add_recording(track, two_bars(3), 0, 0, "").unwrap();
    assert_eq!(spans(&e, track)[0], (3, 0, 2 * BAR, 0, 192_000));
    e.mute_clips(&[late], false).unwrap();
    let (clip, start) = (late, 0);
    e.move_clips(&[ClipTarget { clip, track, start }]).unwrap();
    assert_eq!(spans(&e, track)[0], (2, 0, 2 * BAR, 0, 192_000));
}

#[test]
fn a_split_recording_plays_without_a_seam() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let right = e.split_clips(&[clip], BAR + 7).unwrap()[0];
    assert_eq!(spans(&e, track), [(1, 0, 2 * BAR, 0, 192_000)]);
    e.set_clip_gain(&[right], -3.0).unwrap();
    assert_eq!(spans(&e, track).len(), 2);
}

#[test]
fn looped_audio_starts_again_and_keeps_its_seconds() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    e.loop_clips(&[clip], Loop::Until(5 * BAR)).unwrap();
    assert_eq!(
        spans(&e, track),
        [
            (1, 0, 2 * BAR, 0, 192_000),
            (1, 2 * BAR, 4 * BAR, 0, 192_000),
            (1, 4 * BAR, 5 * BAR, 0, 96_000),
        ]
    );
    e.loop_clips(&[clip], Loop::Off).unwrap();
    e.set_bpm(Bpm::new(240.0).unwrap()).unwrap();
    assert_eq!(spans(&e, track), [(1, 0, 4 * BAR, 0, 192_000)]);
    e.set_follow_tempo(&[clip], true).unwrap();
    assert_eq!(spans(&e, track), [(1, 0, 2 * BAR, 0, 192_000)]);
    assert_eq!(e.project().audio_spans(track)[0].speed, 2.0);
}
