//! The edits of one person: tracks, regions, notes, the mixer, plug-ins and time signatures.

use std::collections::BTreeSet;
use std::sync::Arc;

use super::*;
use crate::{
    Bpm, ClipTarget, ControlKind, EditError, Loop, MAX_TIME, NewControl, Note, NoteId,
    TimeSignature, UndoScope,
};

fn names(editor: &Editor) -> Vec<String> {
    let tracks = editor.project().tracks_in_order();
    tracks.iter().map(|track| track.name.clone()).collect()
}

/// `(start, length, key)`
fn notes(editor: &Editor, clip: ClipId) -> Vec<(Ticks, Ticks, u8)> {
    let source = editor.project().clip(clip).unwrap().source;
    let notes = editor.project().notes(source);
    notes.iter().map(|n| (n.start, n.length, n.key)).collect()
}

fn ids(editor: &Editor, clip: ClipId) -> Vec<NoteId> {
    let source = editor.project().clip(clip).unwrap().source;
    let notes = editor.project().notes(source);
    notes.iter().map(|note| note.id).collect()
}

#[test]
fn tracks_can_be_put_in_any_order() {
    let mut e = editor(0);
    let tracks: Vec<_> = (0..3).map(|_| e.audio_track()).collect();
    assert_eq!(names(&e), ["Audio 1", "Audio 2", "Audio 3"]);
    let between = e
        .add_track(TrackKind::Instrument, " Lead ", Some(tracks[0]))
        .unwrap();
    assert_eq!(names(&e), ["Audio 1", "Lead", "Audio 2", "Audio 3"]);
    e.move_tracks(&[tracks[2], between], Some(tracks[0]))
        .unwrap();
    assert_eq!(names(&e), ["Audio 3", "Lead", "Audio 1", "Audio 2"]);
    e.move_tracks(&[tracks[2]], None).unwrap();
    assert_eq!(names(&e), ["Lead", "Audio 1", "Audio 2", "Audio 3"]);
    // Dropped where they were.
    e.move_tracks(&[between], Some(between)).unwrap();
    e.move_tracks(&tracks[..2], Some(tracks[1])).unwrap();
    assert_eq!(names(&e), ["Lead", "Audio 1", "Audio 2", "Audio 3"]);
    e.rename_track(between, "主旋律").unwrap();
    e.delete_tracks(&[tracks[0], tracks[1]]).unwrap();
    assert_eq!(names(&e), ["主旋律", "Audio 3"]);
    assert!(matches!(
        e.rename_track(tracks[0], "x"),
        Err(EditError::NoSuchTrack(_))
    ));
    check(&e);
}

#[test]
fn there_is_always_room_between_two_tracks() {
    let mut e = editor(0);
    let first = e.audio_track();
    let mut expected = vec![e.audio_track()];
    for _ in 0..100 {
        expected.push(e.add_track(TrackKind::Audio, "", Some(first)).unwrap());
    }
    expected.push(first);
    expected.reverse();
    let order: Vec<_> = e.project().tracks_in_order().iter().map(|t| t.id).collect();
    assert_eq!(order, expected);
}

#[test]
fn the_mixer_keeps_to_its_limits() {
    let mut e = editor(0);
    let track = e.audio_track();
    e.set_volume(track, 100.0).unwrap();
    e.set_pan(track, -7.0).unwrap();
    e.mute_tracks(&[track], true).unwrap();
    let mixed = e.project().track(track).unwrap().clone();
    assert_eq!((mixed.volume_db, mixed.pan, mixed.muted), (6.0, -1.0, true));
    e.set_volume(track, f64::NEG_INFINITY).unwrap();
    assert_eq!(e.project().track(track).unwrap().volume_db, -96.0);
    assert!(e.set_volume(track, f64::NAN).is_err());
}

#[test]
fn a_strip_has_one_instrument_and_then_effects() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let eq = e.add_slot(track, plugin("EQ", false), None, None).unwrap();
    let delay = e
        .add_slot(track, plugin("Delay", false), None, Some(hash(1)))
        .unwrap();
    e.add_slot(track, plugin("Comp", false), Some(1), None)
        .unwrap();
    let strip = |e: &Editor| -> Vec<String> {
        let slots = e.project().slots(track).iter();
        slots.map(|slot| slot.device.name().to_owned()).collect()
    };
    assert_eq!(strip(&e), ["Serum", "EQ", "Comp", "Delay"]);
    e.move_slot(delay, track, 0).unwrap();
    e.add_slot(track, plugin("Diva", true), None, None).unwrap();
    assert_eq!(strip(&e), ["Diva", "Delay", "EQ", "Comp"]);

    let tape = e
        .replace_slot(delay, plugin("Tape", false), Some(hash(2)))
        .unwrap();
    assert_eq!(strip(&e), ["Diva", "Tape", "EQ", "Comp"]);
    assert_eq!(e.project().slot(tape).unwrap().state, Some(hash(2)));
    e.remove_slot(eq).unwrap();
    e.bypass_slot(tape, true).unwrap();
    e.set_slot_state(tape, hash(3)).unwrap();
    assert_eq!(strip(&e), ["Diva", "Tape", "Comp"]);
    let slot = e.project().slot(tape).unwrap();
    assert_eq!((slot.bypassed, slot.state), (true, Some(hash(3))));

    let audio = e.audio_track();
    assert!(e.add_slot(audio, plugin("Diva", true), None, None).is_err());
    assert!(e.replace_slot(tape, plugin("Diva", true), None).is_err());
    let copy = e
        .duplicate_track(track, |device| device.name() != "Comp")
        .unwrap();
    let copied = e.project().slots(copy);
    assert_eq!(copied.len(), 2);
    assert_eq!((copied[1].bypassed, copied[1].state), (true, Some(hash(3))));
    assert_ne!(copied[1].id, tape);
    check(&e);
}

#[test]
fn a_new_region_begins_on_a_bar_of_its_source() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    e.set_signature(BAR, TimeSignature::new(3, 4)).unwrap();
    let clip = e
        .add_midi_clip(track, BAR + 4 * BEAT, 2 * BEAT, "")
        .unwrap();
    let shown = e.project().clip(clip).unwrap();
    assert_eq!((shown.start, shown.length), (BAR + 4 * BEAT, 2 * BEAT));
    assert_eq!((shown.source_start, shown.source_end), (BEAT, 3 * BEAT));
    assert_eq!(shown.name, "Inst 1");

    let audio = e.audio_track();
    for (track, start, length) in [
        (audio, 0, BAR),
        (track, -1, BAR),
        (track, 0, 0),
        (track, MAX_TIME, 1),
        (track, Ticks::MAX, Ticks::MAX),
    ] {
        assert!(e.add_midi_clip(track, start, length, "").is_err());
    }
}

#[test]
fn a_region_grows_with_its_notes_until_somebody_trims_it() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, BAR, BAR);
    let source = e.project().clip(clip).unwrap().source;
    e.add_notes(source, &[note(BAR + BEAT, BEAT, 70)]).unwrap();
    assert_eq!(e.span(clip), (BAR, 3 * BAR));
    e.trim_right(&[(clip, 2 * BAR)]).unwrap();
    e.add_notes(source, &[note(5 * BAR, BEAT, 70)]).unwrap();
    assert_eq!(e.span(clip), (BAR, 2 * BAR));
}

#[test]
fn trimming_leaves_the_content_where_it_is() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, BAR, 2 * BAR);
    e.trim_left(&[(clip, BAR + BEAT)]).unwrap();
    e.trim_right(&[(clip, 2 * BAR)]).unwrap();
    assert_eq!(e.span(clip), (BAR + BEAT, 2 * BAR));
    assert_eq!(e.project().clip(clip).unwrap().source_start, BEAT);
    // Back out, beyond the beginning even: notes may have silence before them.
    e.trim_left(&[(clip, BAR - BEAT)]).unwrap();
    assert_eq!(e.span(clip), (BAR - BEAT, 2 * BAR));
    // An edge cannot cross the other one.
    e.trim_left(&[(clip, 9 * BAR)]).unwrap();
    let (start, end) = e.span(clip);
    assert!(start < end && end == 2 * BAR);
}

#[test]
fn a_recording_can_be_pulled_out_only_as_far_as_it_goes() {
    let mut e = editor(0);
    let track = e.audio_track();
    let recording = NewRecording {
        beat_zero: 24_000,
        ..two_bars(1)
    };
    // Recorded from one beat before bar 2, shown from bar 2.
    let clip = e.add_recording(track, recording, BAR, BAR, "Take").unwrap();
    assert_eq!(e.span(clip), (BAR, 3 * BAR - BEAT));
    e.trim_left(&[(clip, 0)]).unwrap();
    e.trim_right(&[(clip, 9 * BAR)]).unwrap();
    assert_eq!(e.span(clip), (BAR - BEAT, 3 * BAR - BEAT));
    e.trim_left(&[(clip, 2 * BAR)]).unwrap();
    assert_eq!(e.span(clip), (2 * BAR, 3 * BAR - BEAT));
}

/// Recorded at the beginning of the song, with a bar of count-in before it.
#[test]
fn a_count_in_stays_hidden_wherever_the_region_goes() {
    for follow_tempo in [false, true] {
        let mut e = editor(0);
        let track = e.audio_track();
        let take = NewRecording {
            frames: 3 * 96_000,
            beat_zero: 96_000,
            follow_tempo,
            ..two_bars(1)
        };
        let clip = e.add_recording(track, take, 0, 0, "Take").unwrap();
        assert_eq!(e.span(clip), (0, 2 * BAR));
        let at = |start| ClipTarget { clip, track, start };
        e.move_clips(&[at(4 * BAR)]).unwrap();
        let copy = e.copy_clips(&[at(8 * BAR)], false).unwrap()[0];
        assert_eq!(e.span(clip), (4 * BAR, 6 * BAR));
        assert_eq!(e.span(copy), (8 * BAR, 10 * BAR));
        assert_eq!(e.project().audio_spans(track)[0].first_frame, 96_000);
        // But it can still be pulled out.
        e.trim_left(&[(clip, 0)]).unwrap();
        assert_eq!(e.span(clip), (3 * BAR, 6 * BAR));
        check(&e);
    }

    // A slower song has more room before beat zero.
    let mut e = editor(0);
    let track = e.audio_track();
    let take = NewRecording {
        frames: 4 * 96_000,
        beat_zero: 2 * 96_000,
        ..two_bars(1)
    };
    e.add_recording(track, take, BAR, 0, "Take").unwrap();
    e.set_bpm(Bpm::new(60.0).unwrap()).unwrap();
    assert_eq!(e.project().audio_spans(track)[0].first_frame, 96_000);
}

#[test]
fn audio_keeps_its_seconds_and_its_cuts_when_the_tempo_changes() {
    let mut e = editor(0);
    let track = e.audio_track();
    let fixed = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let right = e.split_clips(&[fixed], BAR).unwrap()[0];
    let recording = NewRecording {
        follow_tempo: true,
        ..two_bars(2)
    };
    let following = e
        .add_recording(track, recording, 4 * BAR, 4 * BAR, "")
        .unwrap();
    let trimmed = e
        .add_recording(track, two_bars(3), 8 * BAR, 8 * BAR, "")
        .unwrap();
    e.trim_left(&[(trimmed, 9 * BAR)]).unwrap();
    e.set_bpm(Bpm::new(60.0).unwrap()).unwrap();
    assert_eq!(e.span(trimmed), (9 * BAR, 9 * BAR + BAR / 2));
    // At half the tempo, the same seconds are half as many beats.
    assert_eq!(e.span(fixed), (0, BAR / 2));
    assert_eq!(e.span(right), (BAR, BAR + BAR / 2));
    assert_eq!(e.span(following), (4 * BAR, 6 * BAR));
    e.set_follow_tempo(&[right], true).unwrap();
    assert_eq!(e.span(right), (BAR, 2 * BAR));
    check(&e);
}

#[test]
fn split_halves_show_the_same_notes_and_join_again() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, 2 * BAR);
    e.set_clip_fades(&[clip], 5.0, 7.0).unwrap();
    e.mute_clips(&[clip], true).unwrap();
    let before = e.project().clone();
    let right = e.split_clips(&[clip], BAR).unwrap()[0];
    let (l, r) = (
        e.project().clip(clip).unwrap(),
        e.project().clip(right).unwrap(),
    );
    assert_eq!((e.span(clip), e.span(right)), ((0, BAR), (BAR, 2 * BAR)));
    assert_eq!(l.source, r.source);
    assert_eq!((l.fade_in_ms, l.fade_out_ms), (5.0, 0.0));
    assert_eq!((r.fade_in_ms, r.fade_out_ms, r.muted), (0.0, 7.0, true));
    assert!(e.split_clips(&[clip], BAR).is_err(), "on the edge");

    assert_eq!(e.join_clips(&[right, clip]).unwrap(), clip);
    assert_eq!(*e.project(), before);
}

#[test]
fn joining_different_regions_makes_one_with_all_their_notes() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let first = e.chords(track, BAR, BAR);
    let second = e.chords(track, 3 * BAR, BAR);
    e.trim_right(&[(first, BAR + 3 * BEAT / 2)]).unwrap();
    e.loop_clips(&[second], Loop::Until(5 * BAR)).unwrap();
    let joined = e.join_clips(&[first, second]).unwrap();
    assert_eq!(e.span(joined), (BAR, 5 * BAR));
    let notes = notes(&e, joined);
    assert_eq!(notes.len(), 2 + 8);
    assert_eq!(notes[1], (BEAT, BEAT / 2, 61), "cut at the edge");
    assert_eq!(notes[2], (2 * BAR, BEAT, 60));
    assert!(e.project().clip(first).is_none());

    let audio = e.audio_track();
    let a = e.add_recording(audio, two_bars(1), 0, 0, "").unwrap();
    let b = e.add_recording(audio, two_bars(2), 2 * BAR, 0, "").unwrap();
    assert!(e.join_clips(&[a, b]).is_err());
    assert!(e.join_clips(&[a, joined]).is_err());
    assert!(e.join_clips(&[a]).is_err());
}

/// Two bars from the second one on, cut out of longer music with a pedal.
fn cut_out_chords(e: &mut Editor, track: TrackId) -> ClipId {
    let clip = e.chords(track, BAR / 2, 4 * BAR);
    let source = e.project().clip(clip).unwrap().source;
    let pedal = |tick, amount| NewControl::new(tick, ControlKind::Controller(64), amount);
    let over_the_edges = [note(BEAT, 2 * BEAT, 41), note(2 * BAR, 2 * BAR, 40)];
    e.add_notes(source, &over_the_edges).unwrap();
    e.add_controls(
        source,
        &[
            pedal(BEAT, 1.),
            pedal(2 * BAR, 0.),
            pedal(2 * BAR + BEAT, 1.),
        ],
    )
    .unwrap();
    e.trim_left(&[(clip, BAR)]).unwrap();
    e.trim_right(&[(clip, 3 * BAR)]).unwrap();
    clip
}

#[test]
fn joining_one_looped_region_writes_its_repetitions_out() {
    // One repetition, three, and one and a bit.
    for until in [5 * BAR, 9 * BAR, 5 * BAR + BEAT / 2] {
        let mut e = editor(0);
        let track = e.synth_track("Serum");
        let clip = cut_out_chords(&mut e, track);
        e.set_clip_colour(&[clip], Some(0xdeadbe)).unwrap();
        e.loop_clips(&[clip], Loop::Until(until)).unwrap();
        let (before, played) = (e.project().clone(), e.project().performance(track));
        assert!(e.joins_at_once(&[clip]).unwrap());
        let joined = e.join_clips(&[clip]).unwrap();
        let new = e.project().clip(joined).unwrap();
        assert_eq!((new.start, new.end()), (BAR, until));
        assert_eq!((new.looped, new.repeats_until), (Loop::Off, until));
        assert_eq!((&*new.name, new.colour), ("Chords", Some(0xdeadbe)));
        assert_eq!(e.project().performance(track), played);
        assert_eq!(e.project().clips().count(), 1);
        check(&e);
        assert_eq!(e.undo(UndoScope::Edits).unwrap(), "Join Regions");
        assert!(e.project().clips().eq(before.clips()));
    }
}

#[test]
fn joining_a_loop_until_the_next_region_ends_there() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, 2 * BAR);
    let next = e.chords(track, 5 * BAR, BAR);
    e.loop_clips(&[clip], Loop::UntilNext).unwrap();
    let played = e.project().performance(track);
    let joined = e.join_clips(&[clip]).unwrap();
    assert_eq!(e.project().performance(track), played);
    e.delete_clips(&[next]).unwrap();
    assert_eq!(e.span(joined), (0, 5 * BAR));
}

#[test]
fn joining_the_loop_of_an_alias_leaves_the_other_regions_as_they_are() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    e.loop_clips(&[clip], Loop::Until(3 * BAR)).unwrap();
    let start = 4 * BAR;
    let alias = e
        .copy_clips(&[ClipTarget { clip, track, start }], true)
        .unwrap()[0];
    e.loop_clips(&[alias], Loop::Until(6 * BAR)).unwrap();
    let (old, played) = (
        e.project().clip(clip).unwrap().clone(),
        e.project().performance(track),
    );
    let joined = e.join_clips(&[alias]).unwrap();
    let source = e.project().clip(joined).unwrap().source;
    assert_eq!(e.project().performance(track), played);
    e.add_notes(source, &[note(0, BEAT, 99)]).unwrap();
    assert_eq!(*e.project().clip(clip).unwrap(), old);
    assert_eq!(notes(&e, clip).len(), 4);
}

#[test]
fn joining_one_region_needs_a_loop_that_repeats_it() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    e.chords(track, BAR, BAR);
    for looped in [Loop::Off, Loop::UntilNext] {
        e.loop_clips(&[clip], looped).unwrap();
        let before = e.project().clone();
        for result in [
            e.joins_at_once(&[clip]).map(drop),
            e.join_clips(&[clip]).map(drop),
        ] {
            let why = result.unwrap_err().to_string();
            assert!(why.contains("or one that repeats with Loop"), "{why}");
        }
        assert_eq!(*e.project(), before);
    }
}

/// It plays an earlier sound, not its notes.
#[test]
fn a_region_that_is_pinned_to_a_version_does_not_join() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    let next = e.chords(track, 4 * BAR, BAR);
    let version = e.render(clip);
    e.loop_clips(&[clip], Loop::Until(3 * BAR)).unwrap();
    e.pin_version(clip, version).unwrap();
    for clips in [&[clip][..], &[clip, next]] {
        let why = e.join_clips(clips).unwrap_err().to_string();
        assert!(why.contains("Set its Version to Automatic"), "{why}");
        assert_eq!(e.project().clip(clip).unwrap().pinned, version);
    }
    e.pin_version(clip, None).unwrap();
    e.join_clips(&[clip]).unwrap();
}

#[test]
fn halves_that_stay_with_different_versions_do_not_join() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let left = e.chords(track, 0, 2 * BAR);
    let [old, new] = [e.render(left), e.render(left)];
    assert_ne!(old, new);
    let right = e.split_clips(&[left], BAR).unwrap()[0];
    for [a, b] in [[old, new], [old, None], [None, new]] {
        e.pin_version(left, a).unwrap();
        e.pin_version(right, b).unwrap();
        let why = e.join_clips(&[left, right]).unwrap_err().to_string();
        assert!(why.contains("Set its Version to Automatic"), "{why}");
        assert_eq!(e.project().clip(right).unwrap().pinned, b);
    }
    // Nothing is lost if both stay with the same one.
    e.pin_version(left, new).unwrap();
    assert_eq!(e.join_clips(&[left, right]).unwrap(), left);
    let whole = e.project().clip(left).unwrap();
    assert_eq!((whole.pinned, whole.end()), (new, 2 * BAR));
}

/// The others hear a file of each region, and hear it with the gain of the region.
#[test]
fn regions_with_different_gains_do_not_join_if_files_play_them() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clips = [0, 2 * BAR].map(|start| e.chords(track, start, BAR));
    e.set_clip_gain(&clips[1..], -6.0).unwrap();
    let before = e.project().clone();
    let why = e.join_clips(&clips).map(drop).unwrap_err().to_string();
    assert!(why.contains("Gain"), "{why}");
    assert_eq!(*e.project(), before);
    e.set_clip_gain(&clips[..1], -6.0).unwrap();
    let joined = e.join_clips(&clips).unwrap();
    assert_eq!(e.project().clip(joined).unwrap().gain_db, -6.0);
    let half = e.split_clips(&[joined], BAR).unwrap()[0];
    e.set_clip_gain(&[half], 0.0).unwrap();
    assert!(e.join_clips(&[joined, half]).is_err());

    // Moss plays its own instruments without files, so nobody hears a gain there.
    let own = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let clips = [0, 2 * BAR].map(|start| e.chords(own, start, BAR));
    e.set_clip_gain(&clips[1..], -6.0).unwrap();
    e.join_clips(&clips).unwrap();
}

#[test]
fn a_looped_recording_needs_a_new_one_to_join() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    e.loop_clips(&[clip], Loop::Until(6 * BAR)).unwrap();
    assert!(!e.joins_at_once(&[clip]).unwrap());
    e.mute_clips(&[clip], true).unwrap();
    let why = e.joins_at_once(&[clip]).unwrap_err().to_string();
    assert!(why.starts_with("Unmute"), "{why}");
}

#[test]
fn joining_audible_fades_needs_a_recording() {
    let mut e = editor(0);
    let track = e.audio_track();
    let a = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let b = e.split_clips(&[a], BAR).unwrap()[0];
    let pair = [a, b];
    assert!(e.joins_at_once(&pair).unwrap());
    e.set_fade_length(&[b], true, 30.).unwrap();
    assert!(!e.joins_at_once(&pair).unwrap());
    e.mute_clips(&pair, true).unwrap();
    assert!(e.joins_at_once(&pair).is_err());
    e.set_fade_length(&[a], false, 100.).unwrap();
    e.set_fade_type(&[a], crate::FadeType::X).unwrap();
    assert!(e.joins_at_once(&pair).unwrap());
    assert_eq!(e.join_clips(&pair).unwrap(), a);
}

#[test]
fn trying_a_join_inside_an_edit_keeps_what_the_edit_has_changed() {
    let mut e = editor(0);
    let keys = e.synth_track("Keys");
    let track = e.audio_track();
    let a = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let b = e.split_clips(&[a], BAR).unwrap()[0];
    e.take_dirty();
    e.group("Edit", |e| {
        e.chords(keys, 0, BAR);
        assert!(e.joins_at_once(&[a, b])?);
        Ok(())
    })
    .unwrap();
    // The other track is as before.
    assert_eq!(e.take_dirty().tracks, [keys].into());
}

#[test]
fn a_trial_does_not_leave_actions_in_the_edit() {
    let mut e = editor(0);
    let track = e.audio_track();
    let region = e.add_recording(track, two_bars(1), 0, 0, "Verse").unwrap();
    e.take_outgoing();
    for fails in [false, true] {
        e.group("Rename", |e| {
            e.begin_action("rename");
            e.rename_clips(&[region], if fails { "Verse" } else { "Chorus" })?;
            let trial = e.preview(|e| {
                e.rename_clips(&[region], "Trial")?;
                e.begin_action("delete");
                if fails {
                    return Err(EditError::Impossible("trial refused"));
                }
                e.delete_clips(&[region])
            });
            assert_eq!(trial.is_err(), fails);
            Ok(())
        })
        .unwrap();
        let changes = e.take_outgoing();
        assert_eq!(changes.len(), 1);
        let actions = changes[0].actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].name, "rename");
    }
}

#[test]
fn a_joined_recording_keeps_the_first_place_colour_and_height() {
    let mut e = editor(0);
    let track = e.audio_track();
    let under = e.add_recording(track, two_bars(1), BAR, BAR, "").unwrap();
    let left = e.add_recording(track, two_bars(2), BAR, BAR, "").unwrap();
    let cover = e.add_recording(track, two_bars(4), BAR, BAR, "").unwrap();
    let a = e.split_clips(&[left], BAR + BEAT).unwrap()[0];
    e.delete_clips(&[cover]).unwrap();
    let b = e.split_clips(&[a], 2 * BAR).unwrap()[0];
    e.set_clip_colour(&[a], Some(0xdeadbe)).unwrap();
    e.set_follow_tempo(&[b], true).unwrap();
    e.set_clip_gain(&[b], -3.).unwrap();
    let before = e.project().clone();
    let first = before.clip(a).unwrap();
    assert_eq!(first.layer_offset, BEAT);
    let mut new = two_bars(3);
    new.frames += 500;
    new.beat_zero = 481;
    let id = e
        .replace_with_recording(&[b, a], new, 3 * BAR, "Pair")
        .unwrap();
    let c = e.project().clip(id).unwrap();
    assert_eq!(
        (c.start, c.end(), c.name.as_str()),
        (BAR + BEAT, 3 * BAR, "Pair")
    );
    assert_eq!((c.colour, c.layer), (first.colour, first.layer));
    assert_eq!(c.layer_offset, first.layer_offset);
    assert!(c.follow_tempo);
    assert!(c.height() > e.project().clip(under).unwrap().height());
    assert_eq!(e.project().audio_spans(track)[1].first_frame, 481);
    assert!(e.project().clip(a).is_none() && e.project().clip(b).is_none());
    assert_eq!(e.undo(UndoScope::Edits).unwrap(), "Join Regions");
    assert!(e.project().clips().eq(before.clips()));
}

/// A hand that slips on an edge says where it is already.
#[test]
fn an_edge_that_stays_where_it_is_is_no_edit() {
    for reversed in [false, true] {
        for percent in [100., 137.] {
            let mut e = editor(0);
            let track = e.audio_track();
            let clip = e.add_recording(track, two_bars(1), BEAT, 0, "").unwrap();
            e.set_region_stretch(&[clip], percent).unwrap();
            e.set_region_reverse(&[clip], reversed).unwrap();
            let (start, end) = e.span(clip);
            let before = e.document().clone();
            e.trim_left(&[(clip, start)]).unwrap();
            assert!(*e.document() == before, "left, {reversed}, {percent}");
            e.trim_right(&[(clip, end)]).unwrap();
            assert!(*e.document() == before, "right, {reversed}, {percent}");
        }
    }
}

#[test]
fn joining_cannot_cover_or_uncover_another_region() {
    for (start, end) in [(BEAT, 2 * BEAT), (0, BEAT), (BAR, 2 * BAR)] {
        let mut e = editor(0);
        let track = e.audio_track();
        let a = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
        let other = e
            .add_recording(track, two_bars(2), start, start, "")
            .unwrap();
        let b = e.add_recording(track, two_bars(3), BAR, BAR, "").unwrap();
        e.trim_right(&[(a, BEAT), (other, end), (b, 2 * BAR)])
            .unwrap();
        let before = e.project().clone();
        let result = e.replace_with_recording(&[a, b], two_bars(4), 2 * BAR, "Pair");
        assert!(
            matches!(result, Err(EditError::Impossible(why)) if why.starts_with("Another region"))
        );
        assert_eq!(*e.project(), before);
    }
}

#[test]
fn reuniting_two_halves_cannot_uncover_another_region() {
    let mut e = editor(0);
    let track = e.audio_track();
    let a = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let b = e.split_clips(&[a], BAR).unwrap()[0];
    let new = NewRecording {
        frames: 96_000,
        ..two_bars(2)
    };
    let half = BAR / 2;
    e.add_recording(track, new, half, half, "").unwrap();
    let before = e.project().clone();
    let result = e.join_clips(&[a, b]);
    assert!(matches!(result, Err(EditError::NeedsRecording)));
    let result = e.replace_with_recording(&[a, b], two_bars(3), 2 * BAR, "Pair");
    assert!(
        matches!(result, Err(EditError::Impossible(why)) if why.starts_with("Another region lies"))
    );
    assert_eq!(*e.project(), before);
}

#[test]
fn halves_whose_fade_in_is_heard_do_not_join_at_once() {
    let mut e = editor(0);
    let track = e.audio_track();
    let a = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let b = e.split_clips(&[a], BAR).unwrap()[0];
    e.set_fade_length(&[a], false, 400.).unwrap();
    e.set_fade_type(&[a], crate::FadeType::X).unwrap();
    e.set_fade_length(&[b], true, 400.).unwrap();
    assert!(e.joins_at_once(&[a, b]).unwrap());
    // It ends right at the cut, so nothing is left there to cross with.
    let half = BAR / 2;
    let cover = e.add_recording(track, two_bars(2), half, half, "").unwrap();
    e.trim_right(&[(cover, BAR)]).unwrap();
    assert!(!e.joins_at_once(&[a, b]).unwrap());
    e.set_fade_length(&[b], true, 0.).unwrap();
    assert!(e.joins_at_once(&[a, b]).unwrap());
}

/// The transition to a neighbour can still go on when another one begins inside the join.
#[test]
fn a_join_keeps_two_crossings_at_the_same_time() {
    let new = NewRecording {
        frames: 400_000,
        ..two_bars(4)
    };
    for middle in [BAR / 4, BAR] {
        let mut e = editor(0);
        let track = e.audio_track();
        let a = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
        let b = e.add_recording(track, two_bars(2), BAR, BAR, "").unwrap();
        let c = e
            .add_recording(track, two_bars(3), BAR + middle, BAR, "")
            .unwrap();
        e.trim_right(&[(a, BAR), (b, BAR + middle)]).unwrap();
        e.set_fade_length(&[a, b], false, 900.).unwrap();
        e.set_fade_type(&[a, b], crate::FadeType::X).unwrap();
        let end = e.project().clip(c).unwrap().end();
        let edges = [(vec![b, c], end), (vec![a, b], BAR + middle)];
        for (ids, end) in edges {
            let before = e.project().clone();
            e.replace_with_recording(&ids, new.clone(), end, "Pair")
                .unwrap();
            e.undo(UndoScope::Edits).unwrap();
            assert!(e.project().clips().eq(before.clips()));
        }
        e.replace_with_recording(&[a, b, c], new.clone(), end, "All")
            .unwrap();
    }
}

/// At this tempo the end of the fade is a tiny part of a frame behind the cut.
#[test]
fn a_fade_that_ends_at_the_cut_does_not_stop_a_join() {
    let mut e = editor(0);
    e.set_bpm(Bpm::new(91.).unwrap()).unwrap();
    let track = e.audio_track();
    let second = NewRecording {
        frames: 48_000,
        ..two_bars(1)
    };
    let a = e.add_recording(track, second, 0, 0, "").unwrap();
    let start = e.project().clip(a).unwrap().end();
    let two = NewRecording {
        frames: 96_000,
        ..two_bars(2)
    };
    let b = e.add_recording(track, two, start, start, "").unwrap();
    e.set_fade_length(&[b], true, 500.).unwrap();
    let cut = start + start / 2;
    e.split_clips(&[b], cut).unwrap();
    e.replace_with_recording(&[a, b], two_bars(3), cut, "Pair")
        .unwrap();
}

/// What is one sound can depend on the regions around it: two recordings of one file are
/// heard as one where they meet. The fade behind a tempo change is there either way.
#[test]
fn a_join_keeps_the_fade_behind_a_tempo_change() {
    let mut e = editor(0);
    e.set_bpm(Bpm::new(60.).unwrap()).unwrap();
    e.write_tempo(&[(2 * BEAT, Bpm::new(120.).unwrap(), None)])
        .unwrap();
    let track = e.audio_track();
    let file = NewRecording {
        bpm: Some(Bpm::new(120.).unwrap()),
        follow_tempo: true,
        ..two_bars(1)
    };
    let a = e.add_recording(track, file.clone(), 0, 0, "").unwrap();
    e.trim_right(&[(a, BEAT)]).unwrap();
    let b = e.add_recording(track, file, 0, BEAT, "").unwrap();
    let c = e.split_clips(&[b], 2 * BEAT).unwrap()[0];
    e.set_fade_length(&[c], false, 900.).unwrap();
    let ends = |spans: Vec<crate::AudioSpan>| -> Vec<_> { spans.iter().map(|s| s.end).collect() };
    let end = e.project().clip(c).unwrap().end();
    assert_eq!(ends(e.project().audio_spans(track)), [2 * BEAT, end]);
    let (parts, _) = e.project().sound_to_join(track, (BEAT, end), |c| c.id != a);
    let spans: Vec<_> = parts.into_iter().map(|(span, _)| span).collect();
    let last = spans.last().unwrap();
    assert_eq!((last.end, last.fade_out_ms), (end, 900.));
    assert_eq!(last.fade_out_after_ms, 0.);
    assert_eq!(ends(spans), [2 * BEAT, end]);
}

#[test]
fn a_join_keeps_the_crossing_to_the_next_region() {
    let mut e = editor(0);
    let track = e.audio_track();
    let a = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let b = e.split_clips(&[a], BAR).unwrap()[0];
    e.add_recording(track, two_bars(2), 2 * BAR, 2 * BAR, "")
        .unwrap();
    e.set_clip_gain(&[b], -3.).unwrap();
    e.set_fade_length(&[b], false, 100.).unwrap();
    e.set_fade_curve(&[b], false, -42).unwrap();
    e.set_fade_type(&[b], crate::FadeType::EqP).unwrap();
    let before = e.project().audio_spans(track);
    e.replace_with_recording(&[a, b], two_bars(3), 2 * BAR, "Pair")
        .unwrap();
    let after = e.project().audio_spans(track);
    assert_eq!(after[0].cross_out, crate::FadeType::EqP);
    assert_eq!(after[0].fade_out_curve, -42);
    assert_eq!(after[1], before[2]);
}

#[test]
fn a_copy_has_its_own_notes_and_an_alias_does_not() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    let other = e.synth_track("Diva");
    let to = |track, start| ClipTarget { clip, track, start };
    let copy = e.copy_clips(&[to(track, BAR)], false).unwrap()[0];
    let alias = e.copy_clips(&[to(other, BAR)], true).unwrap()[0];
    let source = e.project().clip(clip).unwrap().source;
    let first = ids(&e, clip)[0];
    e.delete_notes(source, &[first]).unwrap();
    assert_eq!(notes(&e, clip).len(), 3);
    assert_eq!(notes(&e, alias).len(), 3);
    assert_eq!(notes(&e, copy).len(), 4);
    assert_eq!(e.project().clip(alias).unwrap().sound_from, other);

    e.make_independent(&[alias]).unwrap();
    e.delete_notes(source, &ids(&e, clip)).unwrap();
    assert_eq!(notes(&e, alias).len(), 3);
    check(&e);
}

#[test]
fn halves_that_are_copied_together_still_share_their_notes() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let left = e.chords(track, 0, 2 * BAR);
    let right = e.split_clips(&[left], BAR).unwrap()[0];
    let target = |clip, start| ClipTarget { clip, track, start };
    let copies = e
        .copy_clips(&[target(left, 4 * BAR), target(right, 5 * BAR)], false)
        .unwrap();
    let source = |clip| e.project().clip(clip).unwrap().source;
    assert_eq!(source(copies[0]), source(copies[1]));
    assert_ne!(source(copies[0]), source(left));
}

#[test]
fn moving_keeps_identity_and_refuses_impossible_places() {
    let mut e = editor(0);
    let synth = e.synth_track("Serum");
    let audio = e.audio_track();
    let clip = e.chords(synth, 0, BAR);
    let second = e.chords(synth, BAR, BAR);
    let to = |clip, track, start| ClipTarget { clip, track, start };
    e.loop_clips(&[clip], Loop::Until(4 * BAR)).unwrap();
    e.move_clips(&[to(clip, synth, 2 * BAR)]).unwrap();
    let moved = e.project().clip(clip).unwrap();
    assert_eq!((moved.start, moved.repeats_until), (2 * BAR, 6 * BAR));
    let before = e.project().clone();
    let history = e.history().len();
    for bad in [
        to(clip, audio, 0),
        to(clip, synth, -1),
        to(clip, synth, Ticks::MAX),
    ] {
        // The first one is fine, and must not move alone.
        assert!(e.move_clips(&[to(second, synth, 0), bad]).is_err());
        assert_eq!(*e.project(), before);
    }
    e.move_clips(&[to(clip, synth, MAX_TIME - BAR)]).unwrap();
    assert_eq!(e.span(clip).1, MAX_TIME);
    assert_eq!(e.history().len(), history + 1);
}

#[test]
fn an_edit_that_changes_nothing_leaves_no_trace() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    e.take_outgoing();
    let history = e.history().len();
    let source = e.project().clip(clip).unwrap().source;
    let notes: Vec<Note> = e.project().notes(source).to_vec();
    e.change_notes(source, &notes, "Nothing").unwrap();
    e.move_clips(&[ClipTarget {
        clip,
        track,
        start: 0,
    }])
    .unwrap();
    e.mute_clips(&[clip], false).unwrap();
    e.set_bpm(Bpm::default()).unwrap();
    e.set_signature(0, Some(TimeSignature::default())).unwrap();
    e.group("There and Back", |e| {
        e.mute_clips(&[clip], true)?;
        e.mute_clips(&[clip], false)
    })
    .unwrap();
    assert_eq!(e.history().len(), history);
    assert_eq!(e.take_outgoing(), []);
    check(&e);
}

#[test]
fn notes_move_together_and_stop_at_the_limits() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    let source = e.project().clip(clip).unwrap().source;
    let all = ids(&e, clip);
    e.move_notes(source, &all, BEAT, 12).unwrap();
    assert_eq!(notes(&e, clip)[0], (BEAT, BEAT, 72));
    e.move_notes(source, &all, -9 * BAR, -100).unwrap();
    let keys: Vec<_> = notes(&e, clip).iter().map(|n| n.2).collect();
    assert_eq!(notes(&e, clip)[0], (0, BEAT, 0));
    assert_eq!(keys, [0, 1, 2, 3], "the chord keeps its shape");

    e.resize_notes(source, &all[..1], -9 * BEAT).unwrap();
    assert!(notes(&e, clip)[0].1 > 0);
    e.change_velocity(source, &all, 100).unwrap();
    e.set_velocity(source, &all[..1], 0).unwrap();
    let velocities: Vec<_> = (e.project().notes(source).iter())
        .map(|note| note.velocity)
        .collect();
    assert_eq!(velocities, [1, 127, 127, 127]);
    check(&e);
}

#[test]
fn an_octave_moves_whole_or_not_at_all() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.synth_track("Serum");
    let clip = e.add_midi_clip(track, 0, BAR, "").unwrap();
    let source = e.project().clip(clip).unwrap().source;
    // C2 and G2.
    let all = e
        .add_notes(source, &[note(0, BEAT, 48), note(BEAT, BEAT, 55)])
        .unwrap();
    let keys = |e: &Editor| notes(e, clip).iter().map(|n| n.2).collect::<Vec<_>>();
    let steps = e.history().len();
    e.transpose_notes(source, &all, 12).unwrap();
    assert_eq!(keys(e), [60, 67], "C3 and G3");
    assert_eq!(e.history().len(), steps + 1);
    band.sync_all();
    assert_eq!(keys(&band.editors[1]), [60, 67], "the others have it too");

    let e = &mut band.editors[0];
    e.transpose_notes(source, &all, -12).unwrap();
    assert_eq!(keys(e), [48, 55]);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(keys(e), [60, 67], "in one step");

    // At the limits nothing moves, and the history stays as it is.
    e.transpose_notes(source, &all, 53).unwrap();
    assert_eq!(keys(e), [113, 120]);
    let refused = |e: &mut Editor, semitones| {
        let (before, steps) = (keys(e), e.history().len());
        let result = e.transpose_notes(source, &all, semitones);
        assert!(matches!(result, Err(EditError::OutOfRange(_))));
        assert_eq!((keys(e), e.history().len()), (before, steps));
    };
    // C8 would only reach G8.
    refused(e, 12);
    e.transpose_notes(source, &all, 7).unwrap();
    assert_eq!(keys(e), [120, 127]);
    refused(e, 1);
    e.transpose_notes(source, &all, -120).unwrap();
    assert_eq!(keys(e), [0, 7]);
    refused(e, -12);
    refused(e, -1);
    band.sync_all();
    assert_eq!(keys(&band.editors[1]), [0, 7]);
}

#[test]
fn only_regions_that_show_the_same_notes_hold_each_other_back() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    // C3 in bars 1, 2 and 4, C8 in bar 3, and nothing in bar 5.
    let first = e.add_midi_clip(track, 0, 5 * BAR, "Verse").unwrap();
    let source = e.project().clip(first).unwrap().source;
    let bars = [(0, 60), (1, 60), (2, 120), (3, 60)];
    let bars = bars.map(|(bar, key)| note(bar * BAR, BEAT, key));
    e.add_notes(source, &bars).unwrap();
    let second = e.split_clips(&[first], BAR).unwrap()[0];
    let fourth = e.split_clips(&[second], 3 * BAR).unwrap()[0];
    let empty = e.split_clips(&[fourth], 4 * BAR).unwrap()[0];
    // Aliases of bars 2 to 3, one of which shows only the C3.
    let at = |e: &mut Editor, start| {
        let alias = ClipTarget {
            clip: second,
            track,
            start,
        };
        e.copy_clips(&[alias], true).unwrap()[0]
    };
    let (whole, short) = (at(&mut e, 8 * BAR), at(&mut e, 12 * BAR));
    e.trim_right(&[(short, 13 * BAR)]).unwrap();
    let keys =
        |e: &Editor| -> Vec<_> { (e.project().notes(source).iter()).map(|n| n.key).collect() };
    assert_eq!(keys(&e), [60, 60, 120, 60]);

    let steps = e.history().len();
    let all = [short, empty, fourth, whole, second, first];
    let stay: BTreeSet<_> = e.transpose_regions(&all, 12).unwrap().into_iter().collect();
    assert_eq!(keys(&e), [72, 60, 120, 72]);
    assert_eq!(stay, BTreeSet::from([second, whole, short]));
    assert_eq!(e.history().len(), steps + 1);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(keys(&e), [60, 60, 120, 60]);

    // The short alias by itself, whose only note has room.
    assert_eq!(e.transpose_regions(&[short, empty], 12).unwrap(), []);
    assert_eq!(keys(&e), [60, 72, 120, 60]);
    let steps = e.history().len();
    assert_eq!(e.transpose_regions(&[second], 12).unwrap(), [second]);
    assert_eq!(e.history().len(), steps);
    check(&e);
}

#[test]
fn a_note_at_the_end_of_time_can_be_resized() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.add_midi_clip(track, 0, BAR, "").unwrap();
    let source = e.project().clip(clip).unwrap().source;
    let last = e.add_notes(source, &[note(MAX_TIME - 4, 2, 60)]).unwrap();
    e.resize_notes(source, &last, 100).unwrap();
    assert_eq!(notes(&e, clip), [(MAX_TIME - 4, 4, 60)]);
}

#[test]
fn quantizing_moves_starts_to_the_grid() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.add_midi_clip(track, 0, BAR, "").unwrap();
    let source = e.project().clip(clip).unwrap().source;
    let sixteenth = BEAT / 4;
    e.add_notes(
        source,
        &[
            note(100, BEAT, 60),
            note(BEAT - 200, BEAT, 61),
            note(BEAT + sixteenth, 50, 62),
        ],
    )
    .unwrap();
    let all = ids(&e, clip);
    e.quantize_notes(source, &all, sixteenth, 0.5).unwrap();
    assert_eq!(
        notes(&e, clip),
        [
            (50, BEAT, 60),
            (BEAT - 100, BEAT, 61),
            (BEAT + sixteenth, 50, 62)
        ]
    );
    e.quantize_notes(source, &all, sixteenth, 1.0).unwrap();
    let starts: Vec<_> = notes(&e, clip).iter().map(|n| n.0).collect();
    assert_eq!(starts, [0, BEAT, BEAT + sixteenth]);
    assert!(e.quantize_notes(source, &all, 0, 1.0).is_err());
}

#[test]
fn impossible_notes_are_refused() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    let source = e.project().clip(clip).unwrap().source;
    let before = e.project().clone();
    let good = note(0, BEAT, 60);
    for bad in [
        note(0, BEAT, 128),
        note(-1, BEAT, 60),
        note(0, 0, 60),
        note(1, Ticks::MAX, 60),
        NewNote {
            velocity: 0,
            ..good
        },
        NewNote {
            velocity: 128,
            ..good
        },
    ] {
        assert!(e.add_notes(source, &[good, bad]).is_err(), "{bad:?}");
        assert_eq!(*e.project(), before);
    }
    let audio = e.audio_track();
    let recording = e.add_recording(audio, two_bars(1), 0, 0, "").unwrap();
    let recording = e.project().clip(recording).unwrap().source;
    assert!(e.add_notes(recording, &[good]).is_err());
}

#[test]
fn recorded_notes_make_a_region_or_go_into_one() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let pedal = NewControl::new(BAR + BEAT, ControlKind::Controller(64), 1.0);
    let clip = e
        .record_midi(
            track,
            None,
            BAR + BEAT,
            2 * BAR + 50,
            &[note(BAR + BEAT, BEAT, 60), note(2 * BAR, 50, 62)],
            &[pedal],
        )
        .unwrap()[0];
    assert_eq!(e.span(clip), (BAR, 3 * BAR), "from bar line to bar line");
    assert_eq!(notes(&e, clip), [(BEAT, BEAT, 60), (BAR, 50, 62)]);
    let source = e.project().clip(clip).unwrap().source;
    assert_eq!(e.project().controls(source)[0].tick, BEAT);

    e.record_midi(
        track,
        Some(clip),
        2 * BAR,
        4 * BAR,
        &[note(3 * BAR, BAR, 64)],
        &[],
    )
    .unwrap();
    assert_eq!(e.span(clip), (BAR, 4 * BAR));
    assert_eq!(notes(&e, clip)[2], (2 * BAR, BAR, 64));
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.span(clip), (BAR, 3 * BAR));
    check(&e);
}

#[test]
fn time_signatures_move_bar_lines_but_not_regions() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 4 * BAR, BAR);
    let seven_eight = TimeSignature::new(7, 8);
    e.set_signature(BAR, seven_eight).unwrap();
    assert_eq!(e.project().bars().get(2).start, BAR + 7 * BEAT / 2);
    e.move_signature(BAR, 2 * BAR).unwrap();
    assert_eq!(e.project().bars().signature_at(BAR), None);
    assert_eq!(e.project().bars().signature_at(2 * BAR), seven_eight);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project().bars().signature_at(BAR), seven_eight);
    assert_eq!(e.span(clip), (4 * BAR, 5 * BAR));
    for start in [-1, 0, Ticks::MAX] {
        assert!(e.set_signature(start, None).is_err(), "{start}");
    }
    assert!(e.move_signature(5, 10).is_err());
    check(&e);
}

#[test]
fn a_failed_group_takes_everything_back() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    let before = e.project().clone();
    let document = e.document().clone();
    let result = e.group("Build", |e| {
        let track = e.synth_track("Diva");
        e.chords(track, 0, BAR);
        e.delete_clips(&[clip])?;
        // A part of a group that fails is taken back alone, too.
        let inner = e.group("Part", |e| {
            e.rename_track(track, "wrong")?;
            e.delete_clips(&[clip])
        });
        assert!(inner.is_err());
        assert_ne!(e.project().track(track).unwrap().name, "wrong");
        e.set_signature(0, None)
    });
    assert!(result.is_err());
    assert_eq!(*e.project(), before);
    assert_eq!(*e.document(), document);
}

#[test]
fn a_failed_inner_edit_keeps_the_snapshot_for_the_outer_group() {
    for earlier_name in [None, Some("Piano")] {
        let mut e = editor(0);
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let clip = e.chords(track, 0, BAR);
        let source = e.project().clip(clip).unwrap().source;
        let notes = e.project().notes(source);
        let document = e.document().clone();
        let result = e.group("Build", |e| {
            e.keep_project();
            if let Some(name) = earlier_name {
                e.rename_track(track, name)?;
            }
            assert!(matches!(
                e.add_group("", 0, &[track]),
                Err(EditError::Impossible("enter a name for the group"))
            ));
            assert_eq!(
                e.project().track(track).unwrap().name,
                earlier_name.unwrap_or("Keys")
            );
            e.rename_track(track, "Lead")?;
            e.set_signature(0, None)
        });
        assert!(matches!(
            result,
            Err(EditError::Impossible(
                "a project always starts with a time signature; change it instead"
            ))
        ));
        assert_eq!(*e.document(), document);
        assert!(Arc::ptr_eq(&e.project().notes(source), &notes));
    }
}

#[test]
fn edits_say_which_tracks_they_changed() {
    let mut e = editor(0);
    let first = e.synth_track("Serum");
    let second = e.synth_track("Diva");
    let clip = e.chords(first, 0, BAR);
    e.take_dirty();
    e.move_clips(&[ClipTarget {
        clip,
        track: second,
        start: 0,
    }])
    .unwrap();
    assert_eq!(e.take_dirty().tracks, [first, second].into());
    let source = e.project().clip(clip).unwrap().source;
    e.add_notes(source, &[note(0, 10, 1)]).unwrap();
    let dirty = e.take_dirty();
    assert_eq!(dirty.tracks, [second].into());
    assert!(!dirty.time && !dirty.other);
    e.set_bpm(Bpm::new(90.0).unwrap()).unwrap();
    assert!(e.take_dirty().time);
    assert!(e.take_dirty().is_empty());
}

#[test]
fn loops_end_at_the_next_region_or_with_the_song() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let other = e.synth_track("Diva");
    let clip = e.chords(track, 0, BAR);
    let next = e.chords(track, 3 * BAR, BAR);
    e.chords(other, 7 * BAR, BAR);
    e.loop_clips(&[clip, next], Loop::UntilNext).unwrap();
    let until = |e: &Editor, clip| e.project().clip(clip).unwrap().repeats_until;
    assert_eq!(until(&e, clip), 3 * BAR);
    assert_eq!(until(&e, next), 8 * BAR);
    e.delete_clips(&[next]).unwrap();
    assert_eq!(until(&e, clip), 8 * BAR);
    e.loop_clips(&[clip], Loop::Until(10 * BAR)).unwrap();
    assert_eq!(e.project().end(), 10 * BAR);
    e.loop_clips(&[clip], Loop::Off).unwrap();
    assert_eq!(until(&e, clip), BAR);
    check(&e);
}

#[test]
fn what_is_recorded_before_a_region_keeps_its_time() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.add_midi_clip(track, 4 * BAR, BAR, "").unwrap();
    let pedal = |tick, amount| NewControl::new(tick, ControlKind::Controller(64), amount);
    let played = [
        note(2 * BAR + BEAT, BEAT, 60),
        // Held until after the region begins.
        note(3 * BAR, 5 * BEAT, 62),
        // A little early for the region.
        note(4 * BAR - 100, BEAT, 64),
        note(5 * BAR, BEAT, 65),
    ];
    let pedals = [
        pedal(2 * BAR + BEAT, 0.5),
        pedal(3 * BAR, 1.0),
        pedal(4 * BAR + BEAT, 0.0),
    ];
    let clips = e.record_midi(track, Some(clip), 2 * BAR, 6 * BAR, &played, &pedals);
    let [before, into] = clips.unwrap()[..] else {
        panic!("one region has the notes, and one before it");
    };
    assert_eq!(into, clip);
    assert_eq!(e.span(clip), (4 * BAR, 6 * BAR));
    assert_eq!(e.span(before), (2 * BAR, 5 * BAR));
    let performance = e.project().performance(track);
    let heard: Vec<_> = (performance.notes.iter())
        .map(|note| (note.start, note.end, note.key))
        .collect();
    assert_eq!(
        heard,
        [
            (2 * BAR + BEAT, 2 * BAR + 2 * BEAT, 60),
            (3 * BAR, 4 * BAR + BEAT, 62),
            (4 * BAR, 4 * BAR + BEAT - 100, 64),
            (5 * BAR, 5 * BAR + BEAT, 65),
        ]
    );
    // The pedal stays down where the old region begins, until it was released.
    let amounts = performance.controls.iter().map(|c| (c.tick, c.amount));
    assert_eq!(
        amounts.collect::<Vec<_>>(),
        [
            (2 * BAR + BEAT, 0.5),
            (3 * BAR, 1.0),
            (4 * BAR, 1.0),
            (4 * BAR + BEAT, 0.0),
            // The new region ends here, because of the note that was held.
            (5 * BAR, 0.0),
        ]
    );
    assert_eq!(e.undo(UndoScope::Edits).unwrap(), "Record");
    assert_eq!(e.project().clips().len(), 1);
    check(&e);

    // The region has nothing of what was all played before it.
    let clips = e.record_midi(track, Some(clip), 2 * BAR, 4 * BAR, &played[..1], &[]);
    let [before] = clips.unwrap()[..] else {
        panic!("only the new region has it");
    };
    assert_ne!(before, clip);
    e.undo(UndoScope::Edits).unwrap();

    // A region whose beginning was cut off gets it back.
    let notes = [note(0, BEAT, 60)];
    let clip = e.record_midi(track, None, 8 * BAR, 10 * BAR, &notes, &[]);
    let clip = clip.unwrap()[0];
    e.trim_left(&[(clip, 9 * BAR)]).unwrap();
    let notes = [note(8 * BAR + BEAT, BEAT, 70)];
    e.record_midi(track, Some(clip), 8 * BAR, 9 * BAR, &notes, &[])
        .unwrap();
    assert_eq!(e.span(clip), (8 * BAR + BEAT, 10 * BAR));
}
