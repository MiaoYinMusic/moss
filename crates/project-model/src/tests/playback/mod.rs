//! Test playback boundaries and audible events.

mod behind_the_end;
pub(super) mod flex;
mod freeze;
mod held_prints;
pub(super) mod midi_takes;
pub(super) mod mixing;
mod stack_regions;
pub(super) mod stacks;
pub(super) mod takes;
pub(super) mod timing;
pub(super) mod track_renders;
pub(super) mod versions;

use super::*;
use crate::{Bpm, ClipTarget, ControlKind, FadeType, Loop, MAX_TIME, NewControl, PlayControl};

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
    let control = |tick, kind, amount| NewControl::new(tick, kind, amount);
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
    let play = |tick, kind, amount| PlayControl {
        hold: Default::default(),
        tick,
        kind,
        amount,
    };
    assert_eq!(
        e.project().performance(track).controls,
        [
            // What was set before the edge, and only the last of it.
            play(BAR, pedal, 1.0),
            play(BAR, volume, 0.5),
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
fn gains_for_playback_give_the_same_project_as_an_edit() {
    let mut e = editor(0);
    let track = e.audio_track();
    // A crossfade, and a region that is reversed, stretched and looped.
    let left = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let right = e.split_clips(&[left], BAR).unwrap()[0];
    let other = e.add_recording(track, two_bars(2), 8 * BAR, 0, "").unwrap();
    e.set_region_reverse(&[other], true).unwrap();
    e.stretch_regions(&[other], 1.5).unwrap();
    e.loop_clips(&[other], Loop::Until(20 * BAR)).unwrap();
    assert_eq!(e.project().audio_spans(track)[0].end, 2 * BAR);
    e.set_clip_fades(&[left], 0., 80.).unwrap();
    e.set_fade_type(&[left], FadeType::EqP).unwrap();
    let before = e.project().audio_spans(track);
    let gains = [(left, -40.), (right, 40.), (other, 6.)].into();
    let heard = e.project().with_clip_gains(&gains);
    assert_ne!(heard.audio_spans(track), before);
    e.set_clip_gains(&gains).unwrap();
    assert_eq!(&heard, e.project());
    e.delete_clips(&[right]).unwrap();
    let heard = e
        .project()
        .with_clip_gains(&[(left, 3.), (right, 3.)].into());
    assert_eq!(heard.clip(left).unwrap().gain_db, 3.);
    assert!(heard.clip(right).is_none());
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
    plugin: crate::PluginKey::Vst3([7; 16]),
    nth: 0,
    parameter: 42,
};

fn knob(tick: Ticks, amount: f32) -> NewControl {
    NewControl::new(tick, KNOB, amount)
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
    for &(t, v, _) in curve.points() {
        assert!((joined.parameters[&KNOB].at(t as f64) - v).abs() < 1e-6);
    }
    e.undo(crate::UndoScope::Edits).unwrap();
    assert_eq!(played, e.project().performance(track));
}

#[test]
fn matching_class_bytes_in_different_formats_do_not_share_a_recipe_or_lane() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = clip_with(&mut e, track, 0, &[]);
    let source = e.project().clip(clip).unwrap().source;
    let Device::Plugin(p) = plugin("Echo", false) else {
        panic!()
    };
    let id = e
        .add_slot(track, Device::Plugin(p.clone()), None, None)
        .unwrap();
    let vst = e.project().recipe(source, track).unwrap();
    let kind = e.project().parameter_kind(id, 7).unwrap();
    let au = e
        .replace_slot(
            id,
            Device::Plugin(crate::Plugin {
                format: crate::PluginFormat::AudioUnit,
                ..p
            }),
            None,
        )
        .unwrap();
    assert_ne!(e.project().recipe(source, track).unwrap(), vst);
    assert_eq!(e.project().resolve_parameter(track, kind), None);
    let kind = e.project().parameter_kind(au, 7).unwrap();
    assert_eq!(e.project().resolve_parameter(track, kind), Some((au, 7)));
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
        plugin: device,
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
                crate::Value::Birth(crate::project::value::Birth::Control { kind: KNOB, .. })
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
                    crate::Value::Birth(crate::project::value::Birth::Control {
                        kind: ControlKind::Parameter {
                            plugin: crate::PluginKey::AudioUnit(_),
                            ..
                        },
                        ..
                    })
                ));
                future[tag] = 5;
                assert!(matches!(
                    crate::Value::from_bytes(&future),
                    crate::Value::Birth(crate::project::value::Birth::Control {
                        kind: ControlKind::Parameter {
                            plugin: crate::PluginKey::Other(_),
                            ..
                        },
                        ..
                    })
                ));
                future[tag] = 6;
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
        b.place_controls(source, &[point], "Move"),
        b.draw_controls(
            source,
            ControlKind::PitchBend,
            0..20,
            &[(0, 0.5, Default::default())],
        ),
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
        plugin: crate::PluginKey::Vst3([7; 16]),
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

fn midi(tick: Ticks, kind: ControlKind, amount: f32) -> NewControl {
    NewControl::new(tick, kind, amount)
}

/// The events of one kind.
fn lane(e: &Editor, source: crate::SourceId, kind: ControlKind) -> Vec<(Ticks, f32)> {
    let controls = e.project().controls(source);
    let lane = controls.iter().filter(|c| c.kind == kind);
    lane.map(|c| (c.tick, c.amount)).collect()
}

#[test]
fn a_drawn_course_has_no_event_that_changes_nothing() {
    let bend = ControlKind::PitchBend;
    let volume = ControlKind::Controller(7);
    let pedal = ControlKind::Controller(64);
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = clip_with(&mut e, track, 0, &[]);
    let source = e.project().clip(clip).unwrap().source;
    let steps = [(0, 0.0), (BEAT, 0.5), (2 * BEAT, 0.5), (3 * BEAT, -1.0)];
    let steps = steps.map(|(tick, value)| (tick, value, Default::default()));
    // The wheel is at rest before its first event, and goes back there.
    e.draw_controls(source, bend, 0..BAR, &steps).unwrap();
    let drawn = [(BEAT, 0.5), (3 * BEAT, -1.0), (BAR, 0.0)];
    assert_eq!(lane(&e, source, bend), drawn);
    // Nobody knows how loud it was before.
    e.draw_controls(source, volume, 0..BAR, &[(0, 0.0, Default::default())])
        .unwrap();
    assert_eq!(lane(&e, source, volume), [(0, 0.0)]);
    // What is outside of the range is heard as before, with or without an event
    // where the range ends.
    let part = BEAT + 10..3 * BEAT;
    e.draw_controls(source, bend, part, &[(2 * BEAT, 0.25, Default::default())])
        .unwrap();
    let expected = [(BEAT, 0.5), (2 * BEAT, 0.25), (3 * BEAT, -1.0), (BAR, 0.0)];
    assert_eq!(lane(&e, source, bend), expected);
    let part = BEAT..2 * BEAT + 10;
    e.draw_controls(source, bend, part, &[(BEAT, 1.0, Default::default())])
        .unwrap();
    let expected = [
        (BEAT, 1.0),
        (2 * BEAT + 10, 0.25),
        (3 * BEAT, -1.0),
        (BAR, 0.0),
    ];
    assert_eq!(lane(&e, source, bend), expected);
    // Without steps, what was before goes on.
    e.draw_controls(source, bend, 2 * BEAT..BAR, &[]).unwrap();
    assert_eq!(lane(&e, source, bend), [(BEAT, 1.0), (BAR, 0.0)]);
    // Nothing plays after the end of the source, so nothing is written there.
    let end = e.project().source(source).unwrap().end;
    e.draw_controls(
        source,
        pedal,
        BEAT..2 * BEAT,
        &[(BEAT, 1.0, Default::default())],
    )
    .unwrap();
    e.draw_controls(
        source,
        pedal,
        end - BEAT..end,
        &[(end - BEAT, 1.0, Default::default())],
    )
    .unwrap();
    let presses = [(BEAT, 1.0), (2 * BEAT, 0.0), (end - BEAT, 1.0)];
    assert_eq!(lane(&e, source, pedal), presses);
    assert_eq!(lane(&e, source, volume), [(0, 0.0)]);
}

#[test]
fn what_cannot_be_drawn_leaves_everything_as_it_is() {
    let bend = ControlKind::PitchBend;
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = clip_with(&mut e, track, 0, &[]);
    let source = e.project().clip(clip).unwrap().source;
    e.add_controls(source, &[midi(10, bend, 0.5)]).unwrap();
    for (kind, range, step) in [
        (bend, 0..20, (20, 0.0)),
        (bend, 5..20, (4, 0.0)),
        (bend, 20..20, (20, 0.0)),
        (bend, -1..20, (0, 0.0)),
        (bend, 0..MAX_TIME + 1, (0, 0.0)),
        (bend, 0..20, (0, -1.1)),
        (bend, 0..20, (0, f64::NAN)),
        (ControlKind::Pressure, 0..20, (0, -0.1)),
        (ControlKind::Controller(128), 0..20, (0, 0.0)),
        (KNOB, 0..20, (0, 0.0)),
    ] {
        let result = e.draw_controls(
            source,
            kind,
            range.clone(),
            &[(step.0, step.1, Default::default())],
        );
        assert!(result.is_err(), "{kind:?} {range:?} {step:?}");
    }
    assert_eq!(lane(&e, source, bend), [(10, 0.5)]);
}

#[test]
fn placed_events_push_others_of_their_kind_out_of_the_way() {
    let bend = ControlKind::PitchBend;
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = clip_with(&mut e, track, 0, &[]);
    let source = e.project().clip(clip).unwrap().source;
    let wheel = ControlKind::Controller(1);
    let events = [10, 20, 30, 40, 50].map(|tick| midi(tick, bend, 0.1));
    e.add_controls(source, &events).unwrap();
    e.add_controls(source, &[midi(35, wheel, 0.5)]).unwrap();
    let old = e.project().controls(source);
    let moved: Vec<_> = (old.iter())
        .filter(|c| [20, 30].contains(&c.tick))
        .map(|c| crate::Control {
            tick: c.tick + 10,
            amount: -0.5,
            ..*c
        })
        .collect();
    let passed = crate::passed_controls(&old, &moved);
    assert_eq!(passed.len(), 1);
    e.place_controls(source, &moved, "Change Pitch Bend")
        .unwrap();
    let expected = [(10, 0.1), (30, -0.5), (40, -0.5), (50, 0.1)];
    assert_eq!(lane(&e, source, bend), expected);
    assert_eq!(lane(&e, source, wheel), [(35, 0.5)]);
    e.undo(crate::UndoScope::Edits).unwrap();
    assert_eq!(old, e.project().controls(source));
    // Between them, only the one that they come to lie on goes.
    let outer: Vec<_> = (old.iter())
        .filter(|c| [10, 40].contains(&c.tick))
        .map(|c| crate::Control {
            tick: c.tick + 10,
            ..*c
        })
        .collect();
    e.place_controls(source, &outer, "Move").unwrap();
    let ticks: Vec<_> = lane(&e, source, bend).iter().map(|c| c.0).collect();
    assert_eq!(ticks, [20, 30, 50]);
    e.undo(crate::UndoScope::Edits).unwrap();
    // Nothing goes if one of the places is impossible.
    let wrong = crate::Control {
        amount: 2.0,
        ..moved[1]
    };
    assert!(e.place_controls(source, &[wrong], "Move").is_err());
    assert_eq!(old, e.project().controls(source));
}

#[test]
fn thinning_keeps_where_a_controller_comes_to_rest() {
    let bend = ControlKind::PitchBend;
    let pedal = ControlKind::Controller(64);
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = clip_with(&mut e, track, 0, &[]);
    let source = e.project().clip(clip).unwrap().source;
    let sweep = [0.5, 0.501, 0.502, 0.01, 0.0, 0.001, 0.0, 0.3, 0.301];
    let events: Vec<_> = (sweep.iter().enumerate())
        .map(|(i, amount)| midi(i as Ticks * 10, bend, *amount))
        .collect();
    e.add_controls(source, &events).unwrap();
    let half = [(0, 63.0), (10, 64.0), (20, 65.0), (30, 63.0), (40, 62.0)];
    let events = half.map(|(tick, number)| midi(tick, pedal, number / 127.0));
    e.add_controls(source, &events).unwrap();
    // Only the part that is asked for.
    assert_eq!(e.thin_controls_in(source, bend, 0..30, 0.01).unwrap(), 1);
    assert_eq!(lane(&e, source, bend)[..2], [(0, 0.5), (20, 0.502)]);
    assert_eq!(e.thin_controls(source, bend, 0.01).unwrap(), 3);
    let expected = [(0, 0.5), (30, 0.01), (40, 0.0), (70, 0.3), (80, 0.301)];
    assert_eq!(lane(&e, source, bend), expected);
    // It still goes down and up at the same moments.
    assert_eq!(e.thin_controls(source, pedal, 0.02).unwrap(), 1);
    let expected = [(0, 63.0), (10, 64.0), (30, 63.0), (40, 62.0)];
    assert_eq!(
        lane(&e, source, pedal),
        expected.map(|(tick, number)| (tick, number / 127.0))
    );
}

#[test]
fn a_region_knows_where_its_controllers_stand() {
    let volume = ControlKind::Controller(7);
    let pan = ControlKind::Controller(10);
    let pedal = ControlKind::Controller(64);
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let first = clip_with(&mut e, track, 0, &[]);
    let clip = clip_with(&mut e, track, 4 * BAR, &[]);
    let of = |e: &Editor, clip| e.project().clip(clip).unwrap().source;
    let before = |e: &Editor, clip| {
        let project = e.project();
        project.controllers_before(project.clip(clip).unwrap())
    };
    let source = of(&e, first);
    e.add_controls(
        source,
        &[
            midi(0, volume, 0.2),
            midi(BAR, volume, 0.6),
            midi(BAR, pedal, 1.0),
            midi(BAR, pan, 0.4),
            // It is never played.
            midi(3 * BAR, volume, 0.9),
        ],
    )
    .unwrap();
    let source = of(&e, clip);
    e.add_controls(source, &[midi(0, volume, 0.1), midi(BEAT, pedal, 1.0)])
        .unwrap();
    assert!(before(&e, first).is_empty());
    // The pedal goes up where a region ends.
    assert_eq!(before(&e, clip), [(volume, 0.6), (pan, 0.4)].into());
    // What has been cut off at the left comes later.
    e.trim_left(&[(clip, 4 * BAR + 2 * BEAT)]).unwrap();
    let expected = [(volume, 0.1), (pan, 0.4), (pedal, 1.0)];
    assert_eq!(before(&e, clip), expected.into());
    e.mute_clips(&[first], true).unwrap();
    assert_eq!(before(&e, clip), [(volume, 0.1), (pedal, 1.0)].into());
}

#[test]
fn reverse_then_trim_split_cross_loop_and_rejoin() {
    let mut e = editor(0);
    let track = e.audio_track();
    let id = e.add_recording(track, two_bars(4), 0, 0, "").unwrap();
    e.set_region_reverse(&[id], true).unwrap();
    e.set_region_stretch(&[id], 200.).unwrap();
    assert_eq!(e.span(id), (0, 4 * BAR));
    e.trim_left(&[(id, BAR)]).unwrap();
    e.trim_right(&[(id, 3 * BAR)]).unwrap();
    assert_eq!(spans(&e, track), [(4, BAR, 3 * BAR, 48000, 96000)]);
    let right = e.split_clips(&[id], 2 * BAR).unwrap()[0];
    e.set_fade_type(&[id], crate::FadeType::EqP).unwrap();
    e.set_fade_length(&[id], false, 300.).unwrap();
    e.set_fade_length(&[right], true, 100.).unwrap();
    let all = e.project().audio_spans(track);
    assert_eq!(all.len(), 1);
    assert!(all[0].reversed);
    assert_eq!(
        (all[0].speed, all[0].first_frame, all[0].frames),
        (0.5, 48000, 96000)
    );
    e.loop_clips(&[right], Loop::Until(4 * BAR)).unwrap();
    assert_eq!(spans(&e, track)[1], (4, 3 * BAR, 4 * BAR, 48000, 48000));
    e.loop_clips(&[right], Loop::Off).unwrap();
    e.join_clips(&[id, right]).unwrap();
    let joined = e.project().audio_spans(track);
    assert_eq!(joined.len(), 1);
    assert_eq!(
        (joined[0].first_frame, joined[0].frames),
        (all[0].first_frame, all[0].frames)
    );
    e.set_track_flex(track, Some(crate::FlexMode::Polyphonic))
        .unwrap();
    assert!(!e.project().audio_spans(track)[0].reversed);
    assert!(e.set_region_reverse(&[id], false).is_err());
    e.set_track_flex(track, None).unwrap();
    assert!(e.project().audio_spans(track)[0].reversed);
    check(&e);
}

#[test]
fn cross_needs_a_touching_neighbour_and_ignores_its_fade() {
    let mut e = editor(0);
    let track = e.audio_track();
    let a = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let b = e.add_recording(track, two_bars(2), 2 * BAR, 0, "").unwrap();
    e.set_follow_tempo(&[b], true).unwrap();
    e.set_region_reverse(&[b], true).unwrap();
    e.set_clip_fades(&[a], 0., 123.).unwrap();
    e.set_clip_fades(&[b], 23., 0.).unwrap();
    e.set_fade_type(&[a], crate::FadeType::XS).unwrap();
    e.set_fade_curve(&[a], false, -88).unwrap();
    let s = e.project().audio_spans(track);
    assert_eq!(
        (s[1].cross_in, s[1].fade_in_ms, s[1].fade_in_curve),
        (crate::FadeType::XS, 123., -88)
    );
    assert_eq!(e.project().passages(track)[0].clips, [a, b]);
    for in_place in [false, true] {
        for span in &s {
            assert_eq!(
                e.project()
                    .render_spans(track, |c| c.id == span.clip, in_place),
                std::slice::from_ref(span)
            );
        }
    }
    e.move_clips(&[ClipTarget {
        clip: b,
        track,
        start: 2 * BAR + 1,
    }])
    .unwrap();
    let s = e.project().audio_spans(track);
    assert_eq!(
        (s[0].cross_out, s[1].fade_in_ms),
        (crate::FadeType::Out, 23.)
    );
}

#[test]
fn drag_modes_trim_and_undo_both_edges_together() {
    let mut e = editor(0);
    let t = e.audio_track();
    let a = e.add_recording(t, two_bars(1), 0, 0, "").unwrap();
    let b = e.add_recording(t, two_bars(2), 3 * BAR, 0, "").unwrap();
    let target = ClipTarget {
        clip: b,
        track: t,
        start: BAR,
    };
    for mode in [crate::DragMode::XFade, crate::DragMode::NoOverlap] {
        let before = e.project().clone();
        e.drag_regions(&[target], false, false, mode).unwrap();
        let s = e.project().audio_spans(t);
        assert_eq!(s[0].end, s[1].start);
        if mode == crate::DragMode::XFade {
            assert_eq!(
                (s[0].end, s[0].fade_out_ms, s[1].cross_in),
                (BAR + BAR / 2, 2000., crate::FadeType::EqP)
            );
        } else {
            assert_eq!(e.span(a), (0, BAR));
        }
        e.undo(crate::UndoScope::Edits).unwrap();
        assert_eq!(e.project(), &before);
    }
    e.trim_right(&[(b, 3 * BAR + BEAT)]).unwrap();
    e.drag_regions(&[target], false, false, crate::DragMode::NoOverlap)
        .unwrap();
    assert_eq!(spans(&e, t)[2], (1, BAR + BEAT, 2 * BAR, 120000, 72000));
}

/// What was cut off a region must not count any more once its edge is pulled out again.
#[test]
fn a_region_that_is_pulled_out_again_is_heard_from_its_new_start() {
    let mut e = editor(0);
    let t = e.audio_track();
    let a = e.add_recording(t, two_bars(1), 4 * BAR, 0, "").unwrap();
    let b = e.add_recording(t, two_bars(2), BEAT, 0, "").unwrap();
    let to_the_start = ClipTarget {
        clip: a,
        track: t,
        start: 0,
    };
    e.drag_regions(&[to_the_start], false, false, crate::DragMode::NoOverlap)
        .unwrap();
    assert_eq!(e.span(b), (2 * BAR, 2 * BAR + BEAT));
    e.trim_left(&[(b, BEAT)]).unwrap();
    assert_eq!(e.span(b), (BEAT, 2 * BAR + BEAT));
    let heard = |e: &Editor| -> Vec<_> {
        let spans = e.project().audio_spans(t);
        spans.iter().map(|s| (s.clip, s.start, s.end)).collect()
    };
    assert_eq!(heard(&e), [(a, 0, BEAT), (b, BEAT, 2 * BAR + BEAT)]);
}

/// The repeats behind a cut lie where the first pass did, until somebody pulls at them.
#[test]
fn repeats_behind_a_cut_begin_where_their_edge_is_pulled_to() {
    let mut e = editor(0);
    let t = e.audio_track();
    let looped = e.add_recording(t, two_bars(1), 0, 0, "").unwrap();
    e.trim_right(&[(looped, BAR)]).unwrap();
    e.loop_clips(&[looped], Loop::Until(8 * BAR)).unwrap();
    let over = e.add_recording(t, two_bars(2), 10 * BAR, 0, "").unwrap();
    e.trim_right(&[(over, 11 * BAR + 2 * BEAT)]).unwrap();
    let target = ClipTarget {
        clip: over,
        track: t,
        start: BAR,
    };
    e.drag_regions(&[target], false, false, crate::DragMode::NoOverlap)
        .unwrap();
    let repeats = e.project().clips_on(t).find(|c| c.start == 3 * BAR);
    let repeats = repeats.unwrap().id;
    e.trim_left(&[(repeats, 3 * BAR + 2 * BEAT)]).unwrap();
    let third = e
        .add_recording(t, two_bars(3), 3 * BAR + BEAT, 0, "")
        .unwrap();
    let spans = e.project().audio_spans(t);
    let third: Vec<_> = spans.iter().filter(|s| s.clip == third).collect();
    assert_eq!(third.len(), 1);
    assert_eq!(
        (third[0].start, third[0].end),
        (3 * BAR + BEAT, 3 * BAR + 2 * BEAT)
    );
}

/// Both right halves begin at the same tick. The one below must not come out.
#[test]
fn splitting_a_stack_does_not_change_what_is_heard() {
    let mut e = editor(0);
    let t = e.audio_track();
    let below = e.add_recording(t, two_bars(1), 0, 0, "").unwrap();
    let above = e.add_recording(t, two_bars(2), BEAT, 0, "").unwrap();
    let heard = |e: &Editor| -> Vec<_> {
        let spans = e.project().audio_spans(t);
        spans.iter().map(|s| (s.file, s.start, s.end)).collect()
    };
    let before = heard(&e);
    e.split_clips(&[below, above], BAR).unwrap();
    assert_eq!(heard(&e), before);
}

#[test]
fn stretching_an_alias_moves_notes_and_pedal_without_touching_the_original() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let id = e.chords(track, 0, BAR);
    let source = e.project().clip(id).unwrap().source;
    e.add_controls(
        source,
        &[NewControl::new(BEAT, ControlKind::Controller(64), 1.)],
    )
    .unwrap();
    let alias = e
        .copy_clips(
            &[ClipTarget {
                track,
                clip: id,
                start: 3 * BAR,
            }],
            true,
        )
        .unwrap()[0];
    let old = e.project().clone();
    e.stretch_from_edge(&[alias], 2., true).unwrap();
    let p = e.project();
    let copy = p.clip(alias).unwrap().source;
    assert_ne!(source, copy);
    assert_eq!(e.span(alias), (2 * BAR, 4 * BAR));
    assert_eq!(p.controls(copy)[0].tick, 2 * BEAT);
    assert_eq!(p.notes(copy)[1].length, 2 * BEAT);
    assert_eq!(p.notes(source)[1].length, BEAT);
    e.undo(crate::UndoScope::Edits).unwrap();
    // Like a deleted copy, the source can be referenced again by Redo.
    let p = e.project();
    assert_eq!(old.clip(alias), p.clip(alias));
    assert_eq!(old.clip(id), p.clip(id));
    assert_eq!(old.notes(source), p.notes(source));
    assert_eq!(old.controls(source), p.controls(source));
    assert!(p.clips().all(|c| c.source != copy));
}

#[test]
fn a_later_region_in_a_drop_cuts_the_pieces_left_by_the_first() {
    for mode in [crate::DragMode::NoOverlap, crate::DragMode::XFade] {
        let mut e = editor(0);
        let track = e.audio_track();
        let from = e.audio_track();
        e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
        e.add_recording(track, two_bars(2), 0, 0, "").unwrap();
        let a = e.add_recording(from, two_bars(3), BAR, BAR, "").unwrap();
        let b = e
            .add_recording(from, two_bars(4), 3 * BAR, 3 * BAR, "")
            .unwrap();
        e.trim_right(&[(a, BAR + BEAT), (b, 3 * BAR + BEAT)])
            .unwrap();
        let at = |clip, start| ClipTarget { clip, track, start };
        e.drag_regions(&[at(b, 3 * BEAT), at(a, BEAT)], false, false, mode)
            .unwrap();
        let heard: Vec<_> = spans(&e, track)
            .into_iter()
            .map(|(file, start, end, _, _)| (file, start, end))
            .collect();
        assert_eq!(
            heard,
            [
                (2, 0, BEAT),
                (3, BEAT, 2 * BEAT),
                (2, 2 * BEAT, 3 * BEAT),
                (4, 3 * BEAT, BAR),
                (2, BAR, 2 * BAR),
            ],
            "{mode:?}"
        );
        assert_eq!(e.project().placed_on(track).len(), 8);
    }
}

#[test]
fn xfade_joins_only_the_audible_neighbour_of_a_moved_block() {
    for muted in [true, false] {
        let mut e = editor(0);
        let track = e.audio_track();
        let mut add = |file, at| e.add_recording(track, two_bars(file), at, 0, "").unwrap();
        let a = add(1, 0);
        let b = add(2, 0);
        let c = add(3, 0);
        let moved = add(4, 3 * BAR);
        if muted {
            e.mute_clips(&[b, c], true).unwrap();
        }
        let target = ClipTarget {
            clip: moved,
            track,
            start: BAR,
        };
        e.drag_regions(&[target], false, false, crate::DragMode::XFade)
            .unwrap();
        let spans = e.project().audio_spans(track);
        assert_eq!(e.span(moved).0, 3 * BAR / 2);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].clip, if muted { a } else { c });
        assert_eq!(spans[1].cross_in, crate::FadeType::EqP);
    }
    let mut e = editor(0);
    let track = e.audio_track();
    e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let a = e.add_recording(track, two_bars(2), 3 * BAR, 0, "").unwrap();
    e.trim_right(&[(a, 4 * BAR)]).unwrap();
    let b = e.add_recording(track, two_bars(3), 4 * BAR, 0, "").unwrap();
    let at = |clip, start| ClipTarget { track, clip, start };
    e.drag_regions(
        &[at(b, 3 * BAR / 2), at(a, BAR / 2)],
        false,
        false,
        crate::DragMode::XFade,
    )
    .unwrap();
    assert_eq!(e.span(a).1, e.span(b).0);
    assert_eq!(e.span(b).0, 3 * BAR / 2);
}

#[test]
fn only_an_unmuted_region_dropped_on_the_same_track_blocks_a_crossfade() {
    for (same_track, muted) in [(true, false), (true, true), (false, false)] {
        let mut e = editor(0);
        let track = e.audio_track();
        let from = e.audio_track();
        e.add_recording(track, two_bars(1), 2 * BAR, 2 * BAR, "")
            .unwrap();
        let a = e
            .add_recording(from, two_bars(2), 6 * BAR, 6 * BAR, "")
            .unwrap();
        let b = e
            .add_recording(from, two_bars(3), 8 * BAR, 8 * BAR, "")
            .unwrap();
        if muted {
            e.mute_clips(&[b], true).unwrap();
        }
        let targets = [
            ClipTarget {
                clip: a,
                track,
                start: BAR,
            },
            ClipTarget {
                clip: b,
                track: if same_track { track } else { from },
                start: 3 * BAR,
            },
        ];
        e.drag_regions(&targets, false, false, crate::DragMode::XFade)
            .unwrap();
        let a = e.project().clip(a).unwrap();
        if same_track && !muted {
            assert_eq!((a.end(), a.fade_type), (3 * BAR, FadeType::Out));
        } else {
            assert_eq!((a.end(), a.fade_type), (5 * BAR / 2, FadeType::EqP));
        }
        assert_eq!(e.span(b), (3 * BAR, 5 * BAR));
    }
}

#[test]
fn a_crossfade_does_not_expose_an_inner_edge_of_the_drop() {
    let mut e = editor(0);
    let track = e.audio_track();
    let from = e.audio_track();
    let first_edge = 3 * BAR / 2;
    let inner_edge = first_edge + BEAT;
    let between_start = first_edge + BEAT / 2;
    e.add_recording(track, two_bars(1), BAR, BAR, "").unwrap();
    let between = e
        .add_recording(track, two_bars(2), between_start, between_start, "")
        .unwrap();
    let a = e
        .add_recording(from, two_bars(3), 4 * BAR, 4 * BAR, "")
        .unwrap();
    let b = e
        .add_recording(from, two_bars(4), 6 * BAR, 6 * BAR, "")
        .unwrap();
    e.trim_right(&[(between, inner_edge + BEAT / 2), (b, 6 * BAR + BEAT)])
        .unwrap();
    let at = |clip, start| ClipTarget { clip, track, start };
    e.drag_regions(
        &[at(a, 0), at(b, inner_edge)],
        false,
        false,
        crate::DragMode::XFade,
    )
    .unwrap();
    assert_eq!(e.span(a).1, first_edge);
    assert_eq!(e.span(b), (inner_edge, inner_edge + BEAT));
}

#[test]
fn reversed_trims_and_move_merge_in_either_order() {
    for left in [false, true] {
        for first in 0..2 {
            let mut band = Band::new(2);
            let e = &mut band.editors[0];
            let track = e.audio_track();
            let id = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
            e.set_follow_tempo(&[id], true).unwrap();
            e.set_region_reverse(&[id], true).unwrap();
            band.sync_all();
            band.editors[0]
                .move_clips(&[ClipTarget {
                    clip: id,
                    track,
                    start: 8 * BAR,
                }])
                .unwrap();
            let ben = &mut band.editors[1];
            if left {
                ben.trim_left(&[(id, BEAT)]).unwrap();
            } else {
                ben.trim_right(&[(id, 2 * BAR - BEAT)]).unwrap();
            }
            band.sync(first);
            band.sync_all();
            let start = 8 * BAR + if left { BEAT } else { 0 };
            assert_eq!(band.editors[0].span(id), (start, start + 2 * BAR - BEAT));
            band.editors[1].undo(crate::UndoScope::Edits).unwrap();
            band.sync_all();
            assert_eq!(band.editors[0].span(id), (8 * BAR, 10 * BAR));
        }
    }
}

#[test]
fn cutting_a_crossing_does_not_turn_it_into_an_earlier_fade() {
    let mut e = editor(0);
    let track = e.audio_track();
    let a = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let b = e.add_recording(track, two_bars(2), 3 * BAR, 0, "").unwrap();
    for (mode, start) in [
        (crate::DragMode::XFade, BAR),
        (crate::DragMode::NoOverlap, BAR + BEAT),
    ] {
        e.drag_regions(
            &[ClipTarget {
                clip: b,
                track,
                start,
            }],
            false,
            false,
            mode,
        )
        .unwrap();
    }
    let c = e.project().clip(a).unwrap();
    assert_eq!((c.fade_out_ms, c.fade_type), (0., crate::FadeType::Out));
}

#[test]
fn crossing_handles_fit_both_neighbours_even_when_rendered_alone() {
    for short_left in [false, true] {
        let mut e = editor(0);
        let track = e.audio_track();
        let a = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
        let b = e.add_recording(track, two_bars(2), BAR, 0, "").unwrap();
        e.drag_regions(
            &[ClipTarget {
                clip: b,
                track,
                start: BAR,
            }],
            false,
            false,
            crate::DragMode::XFade,
        )
        .unwrap();
        if short_left {
            e.trim_left(&[(a, 5 * BEAT)]).unwrap();
        } else {
            e.trim_right(&[(b, 7 * BEAT)]).unwrap();
        }
        let s = e.project().audio_spans(track);
        assert_eq!((s[0].fade_out_ms, s[1].fade_in_ms), (1000., 1000.));
        for span in s {
            assert_eq!(
                e.project().render_spans(track, |c| c.id == span.clip, true),
                [span]
            );
        }
    }
}

#[test]
fn stretching_leaves_a_deleted_alias_intact_for_undo() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
    let id = e.chords(track, 0, BAR);
    let alias = e
        .copy_clips(
            &[ClipTarget {
                clip: id,
                track,
                start: BAR,
            }],
            true,
        )
        .unwrap()[0];
    band.sync_all();
    band.editors[0].delete_clips(&[alias]).unwrap();
    band.sync_all();
    band.editors[1].stretch_regions(&[id], 2.).unwrap();
    band.sync_all();
    band.editors[0].undo(crate::UndoScope::Edits).unwrap();
    band.sync_all();
    let p = band.editors[0].project();
    assert_eq!(p.notes(p.clip(alias).unwrap().source)[1].start, BEAT);
    assert_eq!(p.notes(p.clip(id).unwrap().source)[1].start, 2 * BEAT);
}

#[test]
fn stretch_to_minimum_accepts_roundoff_only() {
    let mut e = editor(0);
    let track = e.audio_track();
    let a = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    for percent in [82., 127., 144.] {
        e.set_region_stretch(&[a], percent).unwrap();
        e.stretch_from_edge(&[a], 0.25 / (percent / 100.), false)
            .unwrap();
        assert_eq!(e.project().clip(a).unwrap().stretch, 0.25);
    }
    assert!(e.set_region_stretch(&[a], 24.99).is_err());
    assert!(e.set_region_stretch(&[a], 400.01).is_err());
}

#[test]
fn first_reversed_half_keeps_its_incoming_crossing() {
    let mut e = editor(0);
    let track = e.audio_track();
    let a = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let b = e.add_recording(track, two_bars(2), 2 * BAR, 0, "").unwrap();
    e.set_region_reverse(&[b], true).unwrap();
    e.set_fade_type(&[a], crate::FadeType::X).unwrap();
    e.set_fade_length(&[a], false, 1000.).unwrap();
    e.split_clips(&[b], 3 * BAR).unwrap();
    for inplace in [true, false] {
        let s = e.project().render_spans(track, |c| c.id == b, inplace);
        assert_eq!(
            (s[0].cross_in, s[0].fade_in_ms),
            (crate::FadeType::X, 1000.)
        );
    }
}

#[test]
fn restoring_stretch_after_a_trim_at_zero_keeps_the_source_window() {
    let mut e = editor(0);
    let track = e.audio_track();
    let recording = NewRecording {
        follow_tempo: true,
        ..two_bars(1)
    };
    let a = e
        .add_recording(track, recording.clone(), 0, BEAT, "")
        .unwrap();
    e.set_region_stretch(&[a], 200.).unwrap();
    let saved = e.project().clip(a).unwrap().clone();
    e.delete_clips(&[a]).unwrap();
    let b = e.add_recording(track, recording, -BEAT, 0, "").unwrap();
    e.restore_audio_settings(b, &saved).unwrap();
    assert_eq!(e.span(b), (0, saved.length));
    assert_eq!(e.project().clip(b).unwrap().source_start, BEAT);
}

#[test]
fn a_reversed_split_leaves_the_moved_half_anchored_and_flex_preserves_its_place() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.audio_track();
    let id = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    e.set_region_reverse(&[id], true).unwrap();
    e.set_region_stretch(&[id], 150.).unwrap();
    band.sync_all();
    band.editors[0]
        .move_clips(&[ClipTarget {
            clip: id,
            track,
            start: 4 * BAR,
        }])
        .unwrap();
    let right = band.editors[1].split_clips(&[id], 3 * BEAT).unwrap()[0];
    band.sync_all();
    let e = &mut band.editors[0];
    assert_eq!(e.span(id), (4 * BAR, 4 * BAR + 3 * BEAT));
    assert_eq!(e.span(right), (3 * BEAT, 3 * BAR));
    for mode in [Some(crate::FlexMode::Polyphonic), None] {
        e.set_track_flex(track, mode).unwrap();
        assert_eq!(e.span(id), (4 * BAR, 4 * BAR + 3 * BEAT));
        assert_eq!(e.span(right), (3 * BEAT, 3 * BAR));
    }
    band.sync_all();
}

#[test]
fn moving_a_reversed_region_away_from_zero_keeps_the_visible_window() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.audio_track();
    let id = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    e.set_region_reverse(&[id], true).unwrap();
    e.trim_left(&[(id, BAR)]).unwrap();
    band.sync_all();
    band.editors[0]
        .move_clips(&[ClipTarget {
            clip: id,
            track,
            start: 0,
        }])
        .unwrap();
    band.editors[1].trim_left(&[(id, 0)]).unwrap();
    band.sync_all();
    let e = &mut band.editors[0];
    assert_eq!(e.span(id), (0, BAR));
    e.move_clips(&[ClipTarget {
        clip: id,
        track,
        start: BAR,
    }])
    .unwrap();
    assert_eq!(e.span(id), (BAR, 2 * BAR));
}

#[test]
fn splitting_only_the_hidden_recording_keeps_it_under_the_other_one() {
    for reversed in [false, true] {
        let mut e = editor(0);
        let t = e.audio_track();
        let below = e.add_recording(t, two_bars(1), 0, 0, "").unwrap();
        e.add_recording(t, two_bars(2), BEAT, 0, "").unwrap();
        e.set_region_reverse(&[below], reversed).unwrap();
        let heard = |e: &Editor| -> Vec<_> {
            e.project()
                .audio_spans(t)
                .iter()
                .map(|s| (s.file, s.start, s.end))
                .collect()
        };
        let before = heard(&e);
        e.split_clips(&[below], BAR).unwrap();
        assert_eq!(heard(&e), before);
        e.undo(crate::UndoScope::Edits).unwrap();
        e.redo(crate::UndoScope::Edits).unwrap();
        assert_eq!(heard(&e), before);
    }
}

#[test]
fn a_destination_before_the_song_is_refused_before_computing_the_shift() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), BAR, 0, "").unwrap();
    let targets = [ClipTarget {
        track,
        clip,
        start: Ticks::MIN,
    }];
    assert!(e.move_clips(&targets).is_err());
    assert!(e.copy_clips(&targets, true).is_err());
}

#[test]
fn splitting_either_handle_keeps_the_original_crossing_clock() {
    for kind in [
        crate::FadeType::EqP,
        crate::FadeType::X,
        crate::FadeType::XS,
    ] {
        for ms in [40., 300., 1000., 5000.] {
            let mut e = editor(0);
            let t = e.audio_track();
            let edge = 2 * BAR;
            let a = e.add_recording(t, two_bars(1), 0, 0, "").unwrap();
            let b = e.add_recording(t, two_bars(2), edge, 0, "").unwrap();
            e.set_fade_type(&[a], kind).unwrap();
            e.set_fade_length(&[a], false, ms).unwrap();
            e.set_fade_curve(&[a], false, 42).unwrap();
            let check = |e: &Editor| {
                let s = e.project().audio_spans(t);
                assert_eq!(s.len(), 2);
                assert_eq!(
                    (s[0].cross_out, s[0].fade_out_ms, s[0].fade_out_curve),
                    (kind, ms, 42)
                );
                assert_eq!(
                    (s[1].cross_in, s[1].fade_in_ms, s[1].fade_in_curve),
                    (kind, ms, 42)
                );
                assert_eq!((s[0].fade_out_after_ms, s[1].fade_in_before_ms), (0., 0.));
            };
            check(&e);
            let cut = BEAT / 32;
            e.split_clips(&[a], edge - cut).unwrap();
            check(&e);
            e.split_clips(&[b], edge + cut).unwrap();
            check(&e);
            e.duplicate_part(&[t], edge - cut, edge + cut, 5 * BAR)
                .unwrap();
            let s = e.project().audio_spans(t);
            assert_eq!((s[2].fade_out_ms, s[3].fade_in_ms), (ms, ms));
        }
    }
}

#[test]
fn recipe_bytes_stay_compatible() {
    let expected = [
        "8f9ac414b3a0494fbc45c6c07bc47f9bb86186f1c822775a19ea86c14c2513ce",
        "5467085f5cbd658552684c94d0115bdc1a808cc5d5740459b12c85ac9286751c",
    ];

    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = clip_with(&mut e, track, 0, &[]);
    let source = e.project().clip(clip).unwrap().source;
    let Device::Plugin(p) = plugin("Echo", false) else {
        panic!()
    };
    for (d, expected) in [
        Device::Plugin(p.clone()),
        Device::Plugin(crate::Plugin {
            format: crate::PluginFormat::AudioUnit,
            ..p
        }),
    ]
    .into_iter()
    .zip(expected)
    {
        let slot = e.add_slot(track, d, None, None).unwrap();
        e.add_points(crate::Automated::Parameter(slot, 7), &[(0, 0.5)])
            .unwrap();
        assert_eq!(
            FileHash(e.project().recipe(source, track).unwrap().full).to_string(),
            expected
        );
        e.remove_slot(slot).unwrap();
    }
}
