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
fn a_cut_at_a_tempo_step_leaves_one_continuous_stretch() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    e.set_follow_tempo(&[clip], true).unwrap();
    e.add_points(crate::Automated::Tempo, &[(BAR, 60.)])
        .unwrap();
    let before = e.project().audio_spans(track);
    assert_eq!(
        before[0].flex.as_ref().unwrap().1.output_frame(192000.),
        288000.
    );
    e.split_clips(&[clip], BAR).unwrap();
    assert_eq!(e.project().audio_spans(track), before);
}

#[test]
fn natural_loops_leave_space_or_cut_the_file_at_the_next_pass() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    e.loop_clips(&[clip], Loop::Until(6 * BAR)).unwrap();
    e.add_points(crate::Automated::Tempo, &[(2 * BAR, 60.), (4 * BAR, 240.)])
        .unwrap();
    assert_eq!(
        spans(&e, track),
        [
            (1, 0, 2 * BAR, 0, 192_000),
            (1, 2 * BAR, 3 * BAR, 0, 192_000),
            (1, 4 * BAR, 6 * BAR, 0, 96_000),
        ]
    );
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

const KNOB: ControlKind = ControlKind::Parameter {
    device: [7; 16],
    nth: 0,
    parameter: 42,
};

fn knob(tick: Ticks, amount: f32) -> NewControl {
    NewControl {
        tick,
        kind: KNOB,
        amount,
    }
}

#[test]
fn parameter_windows_chase_repeat_and_keep_their_value_across_silence() {
    let mut e = editor(0);
    let track = e.synth_track("Organ");
    let clip = clip_with(&mut e, track, 0, &[]);
    let source = e.project().clip(clip).unwrap().source;
    let before = e.project().recipe(source, track);
    e.add_controls(source, &[knob(0, 0.0), knob(2 * BAR, 1.0)])
        .unwrap();
    assert_ne!(before, e.project().recipe(source, track));
    e.trim_left(&[(clip, BAR / 2)]).unwrap();
    e.trim_right(&[(clip, BAR + BAR / 2)]).unwrap();
    let played = e.project().performance(track);
    assert!(played.controls.is_empty());
    let curve = &played.parameters[&KNOB];
    assert_eq!(curve.at(0.0), 0.25);
    assert_eq!(curve.at(BAR as f64), 0.5);
    assert_eq!(curve.at((2 * BAR) as f64), 0.75);
    let right = e.split_clips(&[clip], BAR).unwrap()[0];
    assert_eq!(played, e.project().performance(track));
    let alias = e
        .copy_clips(
            &[ClipTarget {
                clip: right,
                track,
                start: 2 * BAR,
            }],
            true,
        )
        .unwrap()[0];
    e.loop_clips(&[alias], Loop::Until(3 * BAR + BEAT)).unwrap();
    let played = e.project().performance(track);
    let curve = &played.parameters[&KNOB];
    assert_eq!(curve.at((2 * BAR - 1) as f64), 0.75);
    assert_eq!(curve.at((2 * BAR) as f64), 0.5);
    assert_eq!(curve.at((3 * BAR) as f64), 0.5);
    assert_eq!(curve.at((4 * BAR) as f64), 0.625);
    e.mute_clips(&[alias], true).unwrap();
    assert_eq!(
        e.project().performance(track).parameters[&KNOB].at((4 * BAR) as f64),
        0.75
    );
    e.mute_clips(&[alias], false).unwrap();
    e.make_independent(&[alias]).unwrap();
    assert_eq!(played, e.project().performance(track));
    e.join_clips(&[clip, right, alias]).unwrap();
    let joined = e.project().performance(track);
    for &(t, v) in curve.points() {
        assert!((joined.parameters[&KNOB].at(t as f64) - v).abs() < 1e-6);
    }
    e.undo(crate::UndoScope::Edits).unwrap();
    assert_eq!(played, e.project().performance(track));
}

#[test]
fn parameter_addresses_count_bypassed_slots_and_survive_duplication() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let first = e
        .add_slot(track, plugin("Echo", false), None, None)
        .unwrap();
    let second = e
        .add_slot(track, plugin("Echo", false), None, None)
        .unwrap();
    e.bypass_slot(first, true).unwrap();
    let (device, nth) = e.project().parameter_device(second).unwrap();
    assert_eq!(nth, 1);
    assert_eq!(e.project().parameter_slot(track, device, nth), Some(second));
    let copy = e.duplicate_track(track, |_| true).unwrap();
    let copied = e.project().parameter_slot(copy, device, nth).unwrap();
    assert_ne!(second, copied);
    assert_eq!(e.project().parameter_device(copied), Some((device, 1)));
    let c = clip_with(&mut e, track, 0, &[]);
    let source = e.project().clip(c).unwrap().source;
    let kind = ControlKind::Parameter {
        device,
        nth,
        parameter: 42,
    };
    e.add_controls(
        source,
        &[NewControl {
            kind,
            ..knob(0, 0.3)
        }],
    )
    .unwrap();
    let recipe = e.project().recipe(source, track);
    assert_eq!(recipe, e.project().recipe(source, copy));
    e.bypass_slot(second, true).unwrap();
    e.bypass_slot(first, false).unwrap();
    assert_ne!(recipe, e.project().recipe(source, track));
}

#[test]
fn controller_operations_preserve_the_outside_and_reject_invalid_edits() {
    use crate::{Control, UndoScope};
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = clip_with(&mut e, track, 0, &[]);
    let source = e.project().clip(clip).unwrap().source;
    let ids = e
        .add_controls(source, &[knob(10, 0.25), knob(20, 0.5), knob(30, 0.75)])
        .unwrap();
    e.move_controls(source, &ids, -100, 0.9).unwrap();
    let list = e.project().controls(source);
    assert_eq!((list[0].tick, list[2].amount), (0, 1.0));
    assert!(
        e.change_controls(
            source,
            &[Control {
                amount: f32::NAN,
                ..list[0]
            }],
            "Move"
        )
        .is_err()
    );
    assert!(
        e.change_controls(
            source,
            &[Control {
                tick: -1,
                ..list[0]
            }],
            "Move"
        )
        .is_err()
    );
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.thin_controls(source, KNOB, 0.001).unwrap(), 1);
    let before = e.project().parameter_curve(source, KNOB).unwrap();
    let old = e.project().controls(source);
    for (tick, amount) in [(15, f64::NAN), (20, 0.0), (14, 0.0), (17, 1.1)] {
        assert!(
            e.write_controls(source, KNOB, 15..20, &[(tick, amount)], 0.0)
                .is_err()
        );
    }
    assert!(e.thin_controls(source, KNOB, -0.1).is_err());
    assert_eq!(old, e.project().controls(source));
    e.write_controls(source, KNOB, 15..20, &[(17, 0.0)], 0.0)
        .unwrap();
    let new = e.project().parameter_curve(source, KNOB).unwrap();
    for tick in (0..15).chain(20..40) {
        assert!((new.at(tick as f64) - before.at(tick as f64)).abs() < 1e-6);
    }
    assert_eq!(new.at(17.0), 0.0);
    e.delete_control_kind(source, KNOB).unwrap();
    assert!(e.project().controls(source).is_empty());
    for kind in [
        ControlKind::PitchBend,
        ControlKind::Pressure,
        ControlKind::Controller(64),
    ] {
        e.write_controls(source, kind, 10..20, &[(12, 1.0)], 0.25)
            .unwrap();
        let c = e.project().parameter_curve(source, kind).unwrap();
        assert_eq!(c.at(19.99), 1.0);
        assert_eq!(c.at(20.0), 0.25);
    }
}

#[test]
fn concurrent_parameter_edits_merge_and_older_readers_keep_the_other_events() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
    let clip = clip_with(e, track, 0, &[note(0, BEAT, 60)]);
    let source = e.project().clip(clip).unwrap().source;
    e.add_controls(
        source,
        &[
            knob(0, 0.1),
            knob(10, 0.5),
            NewControl {
                kind: ControlKind::Pressure,
                ..knob(5, 0.3)
            },
        ],
    )
    .unwrap();
    band.sync_all();
    let mut old = crate::Document::default();
    let mut restored = crate::Document::default();
    for mut change in band.server.clone() {
        for w in &mut change.writes {
            if matches!(
                w.value,
                crate::Value::Birth(crate::value::Birth::Control { kind: KNOB, .. })
            ) {
                let bytes = w.value.to_bytes();
                // One past the newest tag simulates the same unknown variant
                // that a pre-parameter reader sees at tag 3.
                let mut future = bytes.clone();
                let tag = future.len() - 4 - 1 - 1 - 16 - 1;
                assert_eq!(future[tag], 3);
                future[tag] = 4;
                assert!(matches!(
                    crate::Value::from_bytes(&future),
                    crate::Value::Raw(_)
                ));
                w.value = crate::Value::Raw(bytes.into());
            }
        }
        old.merge(&change);
        restored.merge(&Change::from_bytes(&change.to_bytes()).unwrap());
    }
    assert_eq!(&restored, band.editors[0].document());
    let old = Project::of(&old);
    assert_eq!(old.notes(source).len(), 1);
    assert_eq!(old.controls(source).len(), 1);
    let list = old.controls(source);
    assert_eq!(list[0].kind, ControlKind::Pressure);
    for (i, e) in band.editors.iter_mut().enumerate() {
        let c = e.project().controls(source)[2 * i];
        e.take_dirty();
        e.change_controls(
            source,
            &[crate::Control { amount: 0.75, ..c }],
            "Change Controller",
        )
        .unwrap();
        assert!(e.take_dirty().tracks.contains(&track));
    }
    band.sync_all();
    let list = band.editors[0].project().controls(source);
    assert_eq!([list[0].amount, list[2].amount], [0.75, 0.75]);
}

#[test]
fn all_controller_operations_respect_the_instrument_owner() {
    let mut band = Band::new(2);
    let a = &mut band.editors[0];
    let track = a.synth_track("Keys");
    let clip = clip_with(a, track, 0, &[]);
    let source = a.project().clip(clip).unwrap().source;
    let ids = a
        .add_controls(source, &[knob(0, 0.0), knob(10, 0.5), knob(20, 1.0)])
        .unwrap();
    band.sync_all();
    let b = &mut band.editors[1];
    let list = b.project().controls(source);
    let mut point = list[0];
    point.tick += 1;
    for result in [
        b.move_controls(source, &ids, 1, 0.0),
        b.change_controls(source, &[point], "Move"),
        b.write_controls(source, KNOB, 0..20, &[(0, 0.5)], 0.0),
        b.thin_controls(source, KNOB, 0.1).map(drop),
        b.delete_control_kind(source, KNOB),
    ] {
        assert!(matches!(result, Err(crate::EditError::Locked { .. })));
    }
    assert_eq!(list, b.project().controls(source));
}

#[test]
fn a_later_region_takes_over_only_its_own_parameter() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let a = clip_with(&mut e, track, 0, &[]);
    let b = clip_with(&mut e, track, BAR, &[]);
    let source = e.project().clip(a).unwrap().source;
    let second = e.project().clip(b).unwrap().source;
    let other = ControlKind::Parameter {
        device: [7; 16],
        nth: 0,
        parameter: 43,
    };
    e.add_controls(
        source,
        &[
            knob(0, 0.0),
            knob(2 * BAR, 1.0),
            NewControl {
                kind: other,
                ..knob(0, 0.5)
            },
        ],
    )
    .unwrap();
    e.add_controls(second, &[knob(0, 0.25)]).unwrap();
    let played = e.project().performance(track);
    assert!(played.parameters[&KNOB].at((BAR - 1) as f64) > 0.49);
    assert_eq!(played.parameters[&KNOB].at(BAR as f64), 0.25);
    assert_eq!(played.parameters[&other].at(BAR as f64), 0.5);
}
