//! Recording as somebody at the keyboard and at the microphone sees it. No test
//! opens a device: keys are injected, and the microphone hears what the engine
//! plays.

mod support;

use std::path::PathBuf;
use std::time::Duration;

use moss_media_files::{Sound, Store};
use moss_midi_input::Message;
use moss_project_model::{
    Automated, Choice, Clip, ClipId, ClipTarget, ControlKind, EditError, FileHash, NewNote,
    NewTake, NewTakes, OverlappingAudio, OverlappingMidi, Person, PersonId, SlotId, SourceId,
    Stroke, TICKS_PER_QUARTER as BEAT, TakeId, Ticks, TrackId, TrackKind, UndoScope,
};
use moss_project_session::{
    AutomationMode, Effect, LiveEvent, MidiEvent, OfflineInput, Preferences, SAMPLE_RATE, Session,
    SessionError,
};
use support::{Rig, TICK, hold, instrument, peak};

const BAR: Ticks = 4 * BEAT;
/// At 120 bpm.
const BEAT_TIME: Duration = Duration::from_millis(500);
const BAR_TIME: Duration = Duration::from_secs(2);

// ---- at the keyboard ------------------------------------------------------------

/// Somebody with a selected instrument track.
fn pianist() -> (Rig, TrackId) {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Keys");
    rig.select_track(Some(track));
    rig.tick();
    (rig, track)
}

fn send(rig: &Rig, message: Message) {
    rig.keyboards.inject(MidiEvent {
        source: 1,
        host_time: rig.host_time(),
        channel: 0,
        message,
    });
}

/// Returns where it was pressed.
fn press(rig: &Rig, key: u8) -> Ticks {
    let velocity = 100;
    send(rig, Message::NoteOn { key, velocity });
    rig.playhead().round() as Ticks
}

fn release(rig: &Rig, key: u8) -> Ticks {
    send(rig, Message::NoteOff { key, velocity: 0 });
    rig.playhead().round() as Ticks
}

/// Plays a note now, for this long.
fn tap(rig: &mut Rig, key: u8, time: Duration) -> (Ticks, Ticks) {
    let start = press(rig, key);
    rig.play_for(time);
    (start, release(rig, key))
}

fn clips(rig: &Rig, track: TrackId) -> Vec<Clip> {
    let mut clips: Vec<_> = rig.project().clips_on(track).cloned().collect();
    clips.sort_by_key(|clip| (clip.start, clip.id));
    clips
}

fn only_clip(rig: &Rig, track: TrackId) -> Clip {
    let clips = clips(rig, track);
    assert_eq!(clips.len(), 1, "{clips:?}");
    clips[0].clone()
}

/// Start, end and key on the timeline, as they are heard.
fn played(rig: &Rig, track: TrackId) -> Vec<(Ticks, Ticks, u8)> {
    let notes = rig.project().performance(track).notes;
    notes.iter().map(|n| (n.start, n.end, n.key)).collect()
}

fn near(a: Ticks, b: Ticks) -> bool {
    // Two frames.
    (a - b).abs() <= 2
}

#[track_caller]
fn assert_played(rig: &Rig, track: TrackId, expected: &[(Ticks, Ticks, u8)]) {
    let played = played(rig, track);
    let is_right = played.len() == expected.len()
        && (played.iter().zip(expected))
            .all(|(a, b)| near(a.0, b.0) && near(a.1, b.1) && a.2 == b.2);
    assert!(is_right, "played {played:?}, expected {expected:?}");
}

#[test]
fn a_melody_lands_where_it_was_heard() {
    let (mut rig, track) = pianist();
    rig.seek(2 * BAR);
    rig.record().unwrap();
    assert!(rig.transport().recording && rig.transport().playing);
    rig.play_for(BEAT_TIME);
    assert!(rig.playhead() < (2 * BAR) as f64, "it counts in");
    assert_eq!(rig.recording()[0].end, 2 * BAR);
    rig.play_for(3 * BEAT_TIME + Duration::from_millis(130));

    let (start, end) = tap(&mut rig, 60, Duration::from_millis(400));
    assert!((2 * BAR..2 * BAR + BEAT).contains(&start));
    rig.play_for(Duration::from_millis(250));
    let (start2, end2) = tap(&mut rig, 64, Duration::from_millis(300));
    let preview = &rig.recording()[0];
    assert_eq!((preview.track, preview.start), (track, 2 * BAR));
    assert_eq!(preview.notes.len(), 2);
    assert!(preview.end >= end2 && preview.end < 3 * BAR);
    rig.play_for(BAR_TIME);
    rig.stop();

    // It is there at once.
    assert!(!rig.transport().recording && !rig.transport().playing);
    assert!(rig.recording().is_empty());
    assert_played(&rig, track, &[(start, end, 60), (start2, end2, 64)]);
    let clip = only_clip(&rig, track);
    assert_eq!((clip.start, clip.end()), (2 * BAR, 4 * BAR));
    assert_eq!(rig.project().notes(clip.source)[0].velocity, 100);

    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Record");
    assert!(clips(&rig, track).is_empty());
    rig.redo(UndoScope::Edits).unwrap();
    assert_played(&rig, track, &[(start, end, 60), (start2, end2, 64)]);
}

#[test]
fn nothing_is_left_when_nothing_was_played() {
    let (mut rig, track) = pianist();
    let changes = rig.history().len();
    rig.record().unwrap();
    rig.play_for(2 * BAR_TIME);
    rig.stop();
    assert!(clips(&rig, track).is_empty());
    assert_eq!(rig.history().len(), changes);
}

#[test]
fn the_passes_of_the_cycle_merge() {
    let (mut rig, track) = pianist();
    rig.set_cycle(Some((BAR, 2 * BAR)), true);
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    let first = tap(&mut rig, 60, Duration::from_millis(200));
    // Held while the cycle jumps back.
    rig.play_for(Duration::from_millis(1_000));
    let held = press(&rig, 62);
    rig.play_for(Duration::from_millis(600));
    assert_eq!(rig.recording()[0].pass, 1);
    let released = release(&rig, 62);
    assert!(released < held, "{released} is in the next pass");
    let second = tap(&mut rig, 64, Duration::from_millis(300));
    let preview = &rig.recording()[0];
    assert_eq!((preview.start, preview.end), (BAR, 2 * BAR));
    assert_eq!(preview.notes.len(), 3);
    // Still down when it ends.
    let last = press(&rig, 65);
    rig.play_for(Duration::from_millis(200));
    let stopped = rig.playhead().round() as Ticks;
    rig.stop();

    let mut expected = vec![
        (first.0, first.1, 60),
        (held, 2 * BAR, 62),
        (second.0, second.1, 64),
        (last, stopped, 65),
    ];
    expected.sort_unstable();
    assert_played(&rig, track, &expected);
    let clip = only_clip(&rig, track);
    assert_eq!((clip.start, clip.end()), (BAR, 2 * BAR));
    rig.undo(UndoScope::Edits).unwrap();
    assert!(clips(&rig, track).is_empty());
}

/// The keys of each take of a region, and the name of the one that plays.
fn takes_of(rig: &Rig, clip: &Clip) -> (Vec<Vec<u8>>, String) {
    let folder = rig.project().takes_of(clip).unwrap();
    let keys = folder.takes.iter().map(|take| {
        let notes = rig.project().notes(take.source);
        notes.iter().map(|note| note.key).collect()
    });
    let name = folder.name_of(clip.chosen.unwrap().choice);
    (keys.collect(), name.to_owned())
}

#[test]
fn every_pass_of_the_cycle_is_a_take_and_only_the_last_one_is_heard() {
    let (mut rig, track) = pianist();
    let preferences = Preferences {
        metronome_while_recording: false,
        count_in_bars: 0,
        overlapping_midi: OverlappingMidi::TakeFolder,
        ..Preferences::default()
    };
    rig.set_preferences(preferences).unwrap();
    rig.tick();
    rig.set_cycle(Some((0, BAR)), true);
    let clip = rig.edit(|e| e.add_midi_clip(track, 0, BAR, "Old")).unwrap();
    let source = rig.project().clip(clip).unwrap().source;
    let old = NewNote {
        hold: Default::default(),
        start: 3 * BEAT,
        length: BEAT / 2,
        key: 40,
        velocity: 127,
    };
    rig.edit(|e| e.add_notes(source, &[old])).unwrap();
    rig.play();
    assert!(
        peak(&rig.play_for(BAR_TIME)) > 0.01,
        "the old notes can be heard"
    );
    rig.stop();
    rig.play_for(BAR_TIME);

    rig.seek(0);
    rig.record().unwrap();
    // A choice for the next recording leaves this one alone.
    rig.set_overlapping_midi(OverlappingMidi::Merge);
    rig.play_for(Duration::from_millis(100));
    for key in [60, 62] {
        tap(&mut rig, key, Duration::from_millis(200));
        let rest = rig.play_for(BAR_TIME - Duration::from_millis(200));
        // Neither the region nor the pass before sounds again. This one has died away.
        let rest = &rest[rest.len() / 2..];
        assert!(peak(rest) < 1e-3, "{key}: {}", peak(rest));
        assert_eq!(rig.recording()[0].notes.len(), 0, "it is a new pass");
    }
    // Somebody plays a wrong note, and stops.
    tap(&mut rig, 64, Duration::from_millis(100));
    rig.stop();

    let clip = only_clip(&rig, track);
    // The new attack replaces the downbeat that straddles the stop.
    let keys = vec![vec![40], vec![60], vec![62], vec![64]];
    assert_eq!(takes_of(&rig, &clip), (keys, "Take 3".to_owned()));
    assert_eq!((clip.start, clip.end()), (0, BAR));
    let heard: Vec<_> = played(&rig, track).iter().map(|note| note.2).collect();
    assert_eq!(heard, [62]);
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Record");
    assert_eq!(only_clip(&rig, track).source, source);
    let heard: Vec<_> = played(&rig, track).iter().map(|note| note.2).collect();
    assert_eq!(heard, [40]);
}

#[test]
fn punching_into_a_region_makes_a_take_with_the_rest_of_it() {
    let (mut rig, track) = pianist();
    rig.set_overlapping_midi(OverlappingMidi::TakeFolder);
    let clip = rig
        .edit(|e| e.add_midi_clip(track, 0, 4 * BAR, ""))
        .unwrap();
    let source = rig.project().clip(clip).unwrap().source;
    let old = [0, 1, 2, 3].map(|bar| NewNote {
        hold: Default::default(),
        start: bar * BAR,
        length: BEAT,
        key: 40 + bar as u8,
        velocity: 100,
    });
    rig.edit(|e| e.add_notes(source, &old)).unwrap();
    rig.play_from(BAR - BEAT);
    rig.play_for(BEAT_TIME / 2);
    rig.record().unwrap();
    rig.play_for(BEAT_TIME);
    let (start, end) = tap(&mut rig, 60, BEAT_TIME);
    rig.play_for(2 * BEAT_TIME);
    rig.record().unwrap();
    let expected = [
        (0, BEAT, 40),
        (start, end, 60),
        (2 * BAR, 2 * BAR + BEAT, 42),
        (3 * BAR, 3 * BAR + BEAT, 43),
    ];
    assert_played(&rig, track, &expected);
    let clip = only_clip(&rig, track);
    assert_eq!(takes_of(&rig, &clip).1, "Take 2");
    assert_eq!((clip.start, clip.end()), (0, 4 * BAR));
}

#[test]
fn the_count_in_is_only_for_warming_up() {
    let (mut rig, track) = pianist();
    rig.record().unwrap();
    rig.play_for(BEAT_TIME);
    tap(&mut rig, 50, BEAT_TIME);
    rig.play_for(2 * BEAT_TIME - Duration::from_millis(60));
    // A little too early, as people are.
    let early = press(&rig, 60);
    assert!((-BEAT / 4..0).contains(&early), "{early}");
    rig.play_for(Duration::from_millis(300));
    let end = release(&rig, 60);
    rig.stop();
    assert_played(&rig, track, &[(0, end, 60)]);
}

/// Nothing is written before the first bar, but the knob waits for it.
#[test]
fn a_preset_in_the_count_in_ends_what_a_hand_has_left() {
    let (mut rig, track) = pianist();
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.record().unwrap();
    rig.play_for(BEAT_TIME);
    rig.turn_by_hand(slot, &[(0, -50.)], true).unwrap();
    rig.play_for(BEAT_TIME);
    assert_eq!(rig.knob(slot, 0), Some(-50.));
    rig.load_preset(slot, 1).unwrap();
    rig.play_for(BAR_TIME);
    let put = Session::standing_knob(rig.project().slot(slot).unwrap(), 0);
    assert_eq!(rig.knob(slot, 0), put);
    rig.stop();
    rig.tick();
    let of = Automated::Knob(slot, 0);
    assert!(rig.project().points(of).is_empty());
}

#[test]
fn what_is_down_when_the_recording_begins_belongs_to_it() {
    let (mut rig, track) = pianist();
    // A pad and the pedal, long before.
    press(&rig, 48);
    let pedal = |down| Message::Control {
        controller: 64,
        value: if down { 127 } else { 0 },
    };
    send(&rig, pedal(true));
    rig.play_for(BEAT_TIME);
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    let up = release(&rig, 48);
    rig.play_for(BEAT_TIME);
    rig.stop();
    assert_played(&rig, track, &[(0, up, 48)]);
    let controls = rig.project().performance(track).controls;
    assert_eq!((controls[0].tick, controls[0].amount), (0, 1.0));
    assert_eq!(controls.last().unwrap().amount, 0.0, "the pedal goes up");
}

#[test]
fn pedals_and_wheels_are_recorded() {
    let (mut rig, track) = pianist();
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    let mut expected = Vec::new();
    let sustain = ControlKind::Controller(64);
    let modulation = ControlKind::Controller(1);
    for (event, kind, amount) in [
        (LiveEvent::Sustain(true), sustain, 1.0),
        (LiveEvent::Bend(-0.5), ControlKind::PitchBend, -0.5),
        (LiveEvent::Modulation(0.25), modulation, 0.25),
        (LiveEvent::Sustain(false), sustain, 0.0),
        (LiveEvent::Bend(0.0), ControlKind::PitchBend, 0.0),
        (LiveEvent::Modulation(0.0), modulation, 0.0),
    ] {
        rig.play_live(event);
        expected.push((rig.playhead().round() as Ticks, kind, amount));
        rig.play_for(Duration::from_millis(100));
    }
    send(&rig, Message::ChannelPressure(127));
    let pressed = rig.playhead().round() as Ticks;
    expected.push((pressed, ControlKind::Pressure, 1.0));
    rig.play_for(Duration::from_millis(100));
    expected.push((rig.playhead().round() as Ticks, ControlKind::Pressure, 0.0));
    rig.stop();
    let controls = rig.project().controls(only_clip(&rig, track).source);
    assert_eq!(controls.len(), expected.len(), "{controls:?}");
    for (control, (tick, kind, amount)) in controls.iter().zip(expected) {
        assert_eq!((control.kind, control.amount), (kind, amount));
        assert!(near(control.tick, tick), "{control:?} {tick}");
    }
}

#[test]
fn musical_typing_is_recorded_like_a_keyboard() {
    let (mut rig, track) = pianist();
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    let (key, velocity) = (60, 80);
    rig.play_live(LiveEvent::NoteOn { key, velocity });
    let start = rig.playhead().round() as Ticks;
    rig.play_for(BEAT_TIME);
    rig.play_live(LiveEvent::NoteOff { key });
    let end = rig.playhead().round() as Ticks;
    rig.stop();
    assert_played(&rig, track, &[(start, end, 60)]);
    let notes = rig.project().notes(only_clip(&rig, track).source);
    assert_eq!(notes[0].velocity, 80);
}

#[test]
fn a_transposed_keyboard_sounds_shows_and_records_the_same_note() {
    let perform = |keyboard_transpose, key| {
        let (mut rig, track) = pianist();
        let preferences = Preferences {
            keyboard_transpose,
            metronome_while_recording: false,
            ..Preferences::default()
        };
        rig.set_preferences(preferences).unwrap();
        rig.record().unwrap();
        rig.play_for(BAR_TIME);
        press(&rig, key);
        let sound = rig.play_for(BEAT_TIME);
        let held: Vec<_> = rig.held_keys().collect();
        release(&rig, key);
        rig.play_for(BEAT_TIME);
        rig.stop();
        let recorded: Vec<_> = played(&rig, track).iter().map(|note| note.2).collect();
        (sound, held, recorded)
    };
    let (sound, held, recorded) = perform(2, 60);
    assert_eq!((held, recorded), (vec![62], vec![62]));
    let differs = |other: &[f32]| {
        peak(
            &sound
                .iter()
                .zip(other)
                .map(|(a, b)| a - b)
                .collect::<Vec<_>>(),
        )
    };
    assert!(peak(&sound) > 0.01);
    assert_eq!(differs(&perform(0, 62).0), 0.0);
    assert!(differs(&perform(0, 60).0) > 0.01);
}

#[test]
fn a_key_releases_what_it_has_played_after_the_transpose_has_changed() {
    let (mut rig, _) = pianist();
    let (bass, _) = rig.add_instrument("Bass");
    let before = rig.history();
    rig.set_keyboard_transpose(2);
    press(&rig, 60);
    rig.play_for(BEAT_TIME);
    rig.set_keyboard_transpose(-12);
    rig.select_track(Some(bass));
    press(&rig, 64);
    rig.play_for(BEAT_TIME);
    assert!(rig.held_keys().eq([52, 62]));
    release(&rig, 60);
    rig.play_for(BEAT_TIME);
    assert!(rig.held_keys().eq([52]));
    release(&rig, 64);
    rig.play_for(BAR_TIME);
    assert!(rig.held_keys().next().is_none());
    assert_eq!(peak(&rig.play_for(BEAT_TIME)), 0.0);

    // The first release is lost on the way.
    press(&rig, 60);
    rig.set_keyboard_transpose(0);
    press(&rig, 60);
    rig.play_for(BEAT_TIME);
    assert!(rig.held_keys().eq([60]));
    release(&rig, 60);
    rig.play_for(BAR_TIME);
    assert_eq!(peak(&rig.play_for(BEAT_TIME)), 0.0);
    assert_eq!(rig.history(), before);
}

#[test]
fn notes_beyond_the_range_of_midi_are_not_played() {
    let (mut rig, _) = pianist();
    // Farther than it goes.
    for (semitones, last, beyond, sounds) in [(100, 103, 104, 127), (-100, 24, 23, 0)] {
        rig.set_keyboard_transpose(semitones);
        assert_eq!(
            rig.preferences().keyboard_transpose,
            semitones.signum() * 24
        );
        press(&rig, beyond);
        assert_eq!(peak(&rig.play_for(BEAT_TIME)), 0.0);
        assert!(rig.held_keys().next().is_none());
        press(&rig, last);
        rig.play_for(BEAT_TIME);
        // By now it would be a note, but it has never begun.
        rig.set_keyboard_transpose(0);
        release(&rig, beyond);
        rig.play_for(BEAT_TIME);
        assert!(rig.held_keys().eq([sounds]));
        release(&rig, last);
        rig.play_for(BAR_TIME);
        assert!(rig.held_keys().next().is_none());
    }
}

#[test]
fn what_is_clicked_on_the_screen_is_not_transposed() {
    let (mut rig, track) = pianist();
    let drums = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Kit", None))
        .unwrap();
    let pads = rig
        .insert_instrument(drums, moss_project_session::Instrument::Drums)
        .unwrap();
    rig.select_track(Some(track));
    rig.set_keyboard_transpose(5);
    rig.play_live(LiveEvent::NoteOn {
        key: 60,
        velocity: 80,
    });
    rig.play_pad(pads, 36, None).unwrap();
    rig.tick();
    assert!(rig.held_keys().eq([36, 60]));
    rig.play_live(LiveEvent::NoteOff { key: 60 });
    rig.release_pad(pads, 36);
    rig.tick();
    assert!(rig.held_keys().next().is_none());
}

/// Somebody else can do that at any time, and the button still comes up.
#[test]
fn a_pad_whose_instrument_is_deleted_lets_go_of_its_key() {
    let (mut rig, track) = pianist();
    let drums = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Kit", None))
        .unwrap();
    let pads = rig
        .insert_instrument(drums, moss_project_session::Instrument::Drums)
        .unwrap();
    rig.select_track(Some(track));
    rig.play_pad(pads, 36, None).unwrap();
    rig.tick();
    assert!(rig.held_keys().eq([36]));
    rig.edit(|e| e.remove_slot(pads)).unwrap();
    rig.release_pad(pads, 36);
    rig.tick();
    assert!(rig.held_keys().next().is_none());
}

#[test]
fn the_keyboard_comes_back_from_a_pad_whose_instrument_is_gone() {
    let (mut rig, track) = pianist();
    let drums = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Kit", None))
        .unwrap();
    let pads = rig
        .insert_instrument(drums, moss_project_session::Instrument::Drums)
        .unwrap();
    rig.select_track(Some(track));
    rig.play_pad(pads, 36, None).unwrap();
    rig.edit(|e| e.remove_slot(pads)).unwrap();
    rig.release_pad(pads, 36);
    assert!(rig.held_keys().next().is_none());
    rig.play_live(LiveEvent::NoteOn {
        key: 60,
        velocity: 80,
    });
    assert!(peak(&rig.play_for(BEAT_TIME)) > 0.);
}

#[test]
fn a_region_that_shows_a_part_of_its_source_takes_the_notes_where_they_were_heard() {
    let (mut rig, track) = pianist();
    let clip = rig
        .edit(|e| {
            let clip = e.add_midi_clip(track, 0, 4 * BAR, "Verse")?;
            // Now it begins in the middle of its source, and somewhere else.
            e.trim_left(&[(clip, BAR)])?;
            let start = 5 * BAR;
            e.move_clips(&[moss_project_model::ClipTarget { clip, track, start }])?;
            Ok(clip)
        })
        .unwrap();
    rig.tick();
    rig.seek(6 * BAR);
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    let (start, end) = tap(&mut rig, 60, BEAT_TIME);
    assert!((6 * BAR..7 * BAR).contains(&start));
    rig.stop();
    let merged = only_clip(&rig, track);
    assert_eq!(merged.id, clip);
    assert_eq!((merged.start, merged.end()), (5 * BAR, 8 * BAR));
    assert_played(&rig, track, &[(start, end, 60)]);
}

#[test]
fn notes_that_were_cut_off_do_not_come_back() {
    let (mut rig, track) = pianist();
    rig.edit(|e| {
        let clip = e.add_midi_clip(track, 0, 2 * BAR, "Verse")?;
        let source = e.project().clip(clip).unwrap().source;
        let note = |start, key| moss_project_model::NewNote {
            hold: Default::default(),
            start,
            length: BEAT,
            key,
            velocity: 90,
        };
        e.add_notes(source, &[note(0, 40), note(BAR, 41)])?;
        e.trim_right(&[(clip, BAR)])
    })
    .unwrap();
    rig.tick();
    rig.seek(BAR - 2 * BEAT);
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    let first = tap(&mut rig, 60, Duration::from_millis(250));
    rig.play_for(BEAT_TIME);
    let second = tap(&mut rig, 61, Duration::from_millis(250));
    assert!(first.0 < BAR && second.0 > BAR);
    rig.stop();
    let expected = [
        (0, BEAT, 40),
        (first.0, first.1, 60),
        (second.0, second.1, 61),
    ];
    assert_played(&rig, track, &expected);
}

#[test]
fn notes_can_snap_to_the_grid() {
    let (mut rig, track) = pianist();
    let preferences = Preferences {
        input_quantize: Some(BEAT),
        ..Preferences::default()
    };
    rig.set_preferences(preferences).unwrap();
    rig.set_cycle(Some((0, BAR)), true);
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME + Duration::from_millis(40));
    let length = {
        let (start, end) = tap(&mut rig, 60, Duration::from_millis(300));
        end - start
    };
    // Shortly before the first beat of the next pass.
    rig.play_for(3 * BEAT_TIME - Duration::from_millis(400));
    let early = press(&rig, 64);
    assert!(early > BAR - BEAT / 4, "{early}");
    rig.play_for(BEAT_TIME);
    let end = release(&rig, 64);
    rig.stop();
    assert_played(&rig, track, &[(0, end, 64), (BEAT, BEAT + length, 60)]);
}

#[test]
fn recording_begins_and_ends_while_playing() {
    let (mut rig, track) = pianist();
    rig.play();
    rig.play_for(BAR_TIME);
    tap(&mut rig, 50, BEAT_TIME);
    rig.record().unwrap();
    let position = rig.playhead();
    rig.play_for(Duration::from_millis(100));
    assert!(rig.playhead() > position, "it does not jump or count in");
    let (start, end) = tap(&mut rig, 60, BEAT_TIME);
    rig.record().unwrap();
    assert!(rig.transport().playing && !rig.transport().recording);
    tap(&mut rig, 70, BEAT_TIME);
    rig.stop();
    assert_played(&rig, track, &[(start, end, 60)]);
}

#[test]
fn a_recording_is_thrown_away() {
    let (mut rig, track) = pianist();
    for cancel in [Rig::cancel as fn(&mut Rig), |rig| {
        drop(rig.undo(UndoScope::Edits).unwrap())
    }] {
        rig.record().unwrap();
        rig.play_for(BAR_TIME + BEAT_TIME);
        tap(&mut rig, 60, BEAT_TIME);
        cancel(&mut rig);
        assert!(!rig.transport().recording && rig.recording().is_empty());
        rig.play_for(BEAT_TIME);
        assert!(clips(&rig, track).is_empty());
    }
}

impl Rig {
    fn cancel(&mut self) {
        self.cancel_recording();
    }
}

#[test]
fn moving_the_playhead_ends_the_recording() {
    let (mut rig, track) = pianist();
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    let (start, end) = tap(&mut rig, 60, BEAT_TIME);
    rig.seek(8 * BAR);
    assert!(!rig.transport().recording && rig.transport().playing);
    rig.play_for(BEAT_TIME);
    assert!(rig.playhead() > (8 * BAR) as f64);
    assert_played(&rig, track, &[(start, end, 60)]);
}

#[test]
fn closing_keeps_what_was_played() {
    let (mut rig, track) = pianist();
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    let (start, end) = tap(&mut rig, 60, BEAT_TIME);
    rig.open();
    assert_played(&rig, track, &[(start, end, 60)]);
}

#[test]
fn a_track_that_somebody_deletes_does_not_take_the_notes_with_it() {
    let (mut rig, track) = pianist();
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    let (start, end) = tap(&mut rig, 60, BEAT_TIME);
    rig.edit(|e| e.delete_tracks(&[track])).unwrap();
    rig.play_for(BEAT_TIME);
    rig.stop();
    let new = rig.project().tracks_in_order()[0].id;
    assert_ne!(new, track);
    assert_eq!(rig.project().track(new).unwrap().name, "Keys");
    assert_played(&rig, new, &[(start, end, 60)]);
}

#[test]
fn a_take_lands_on_a_track_that_was_frozen_meanwhile() {
    // The notes of a crash are not anywhere else either.
    for crashed in [false, true] {
        let (mut rig, track) = pianist();
        rig.record().unwrap();
        rig.play_for(BAR_TIME);
        tap(&mut rig, 60, BEAT_TIME);
        rig.edit(|e| {
            e.set_frozen([track].into());
            Ok(())
        })
        .unwrap();
        if crashed {
            let logs = note_logs(&rig);
            rig.cancel_recording();
            reopen_with_logs(&mut rig, logs);
            rig.edit(|e| {
                e.set_frozen([track].into());
                Ok(())
            })
            .unwrap();
            let path = rig.interrupted_recordings()[0].path.clone();
            rig.recover_recording(&path).unwrap();
        } else {
            rig.stop();
        }
        assert_eq!(played(&rig, track).len(), 1);
        assert_eq!(rig.notices(), Vec::<String>::new());
        let clip = only_clip(&rig, track).id;
        let error = rig.edit(|e| e.mute_clips(&[clip], true)).unwrap_err();
        assert!(matches!(error, EditError::Frozen(_)), "{error}");
    }
}

#[test]
fn switching_autopunch_off_keeps_the_range_without_an_edit() {
    use moss_project_model::{MAX_TIME, TICKS_PER_SHOWN_TICK};

    let mut rig = Rig::new("Keys");
    let steps = rig.history().len();
    assert!(rig.set_punch(None, true).is_err());
    let range = Some((0, TICKS_PER_SHOWN_TICK));
    rig.set_punch(range, true).unwrap();
    assert!(rig.tick().transport);
    assert_eq!(rig.transport().active_punch(), range);
    for bad in [
        (-1, BEAT),
        (BEAT, 0),
        (BEAT, BEAT),
        (0, TICKS_PER_SHOWN_TICK - 1),
        (0, MAX_TIME + 1),
    ] {
        assert!(rig.set_punch(Some(bad), false).is_err(), "{bad:?}");
        assert_eq!(rig.transport().active_punch(), range);
    }
    rig.set_punch(None, false).unwrap();
    assert_eq!(rig.transport().punch, range);
    assert_eq!(rig.transport().active_punch(), None);
    rig.set_punch(Some((BEAT, MAX_TIME)), false).unwrap();
    assert_eq!(rig.transport().punch, Some((BEAT, MAX_TIME)));
    assert!(!rig.transport().punch_is_on);
    assert_eq!(rig.history().len(), steps);
}

#[test]
fn recording_locks_autopunch_but_r_still_ends_it_after_the_range() {
    let (mut rig, _) = pianist();
    let range = Some((0, BEAT));
    rig.set_punch(range, true).unwrap();
    rig.record().unwrap();
    let error = rig.set_punch(None, false).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Stop recording first, and then change Autopunch."
    );
    assert_eq!(rig.transport().active_punch(), range);
    rig.play_for(BAR_TIME + 2 * BEAT_TIME);
    assert!(rig.playhead() > BEAT as f64 && rig.transport().recording);
    rig.record().unwrap();
    assert!(rig.transport().playing && !rig.transport().recording);
}

#[test]
fn an_unreachable_punch_opens_neither_a_recording_nor_a_note_log() {
    let (mut singer, keys) = duet();
    let rig = &mut singer.rig;
    rig.arm_track(keys, true);
    let steps = rig.history().len();
    rig.set_punch(Some((BEAT, 2 * BEAT)), true).unwrap();
    for (from, cycle) in [(2 * BEAT, None), (0, Some((0, BEAT)))] {
        rig.seek(from);
        rig.set_cycle(cycle, cycle.is_some());
        let error = rig.record().unwrap_err();
        assert_eq!(
            error.to_string(),
            "Playback can't reach the punch range from here. Start before it, \
             or turn off Cycle or Autopunch."
        );
        assert!(!rig.transport().playing && !rig.has_pending_recording());
        assert!(rig.recording().is_empty());
        assert!(rig.track_state(keys).armed && rig.track_state(singer.track).armed);
        assert_eq!(unfinished(rig), (0, 0));
        assert_eq!(rig.history().len(), steps);
    }
}

#[test]
fn what_cannot_be_recorded_is_refused_with_a_reason() {
    let mut rig = Rig::new("Anna");
    let refuse = |rig: &mut Rig, what: &str| {
        let error = rig.record().unwrap_err().to_string();
        assert!(error.contains(what), "{error}");
        assert!(!rig.transport().recording && !rig.transport().playing);
        assert!(rig.recording().is_empty());
    };
    refuse(&mut rig, "Select");
    let add = |rig: &mut Rig, kind, name| rig.edit(|e| e.add_track(kind, name, None)).unwrap();
    let voice = add(&mut rig, TrackKind::Audio, "Voice");
    rig.select_track(Some(voice));
    refuse(&mut rig, "Arm");
    // There is no device, and only the Mac looks for one yet.
    rig.arm_track(voice, true);
    let why = match cfg!(target_os = "macos") {
        true => "input",
        false => "is not available on",
    };
    refuse(&mut rig, why);
    rig.disarm_tracks();

    let keys = add(&mut rig, TrackKind::Instrument, "Keys");
    rig.select_track(Some(keys));
    refuse(&mut rig, "instrument");
    let slot = rig.insert_plugin(keys, instrument(), None).unwrap();
    let ben = Person {
        id: PersonId::generate(),
        name: "Ben".into(),
        colour: None,
    };
    rig.edit(|e| {
        e.introduce(&ben)?;
        e.hand_over_slot(slot, ben.id)
    })
    .unwrap();
    let error = rig.record().unwrap_err();
    let is_locked = matches!(error, SessionError::Edit(EditError::Locked { .. }));
    assert!(is_locked && error.to_string().contains("Ben"), "{error}");
}

/// What is in the folder for unfinished recordings, with the discarded ones.
fn unfinished(rig: &Rig) -> (usize, usize) {
    let folder = rig.song().join("unfinished");
    let discarded = folder.join("discarded");
    let count = |folder: &PathBuf| std::fs::read_dir(folder).map_or(0, Iterator::count);
    let is_there = usize::from(discarded.exists());
    (count(&folder) - is_there, count(&discarded))
}

fn note_logs(rig: &Rig) -> Vec<(PathBuf, Vec<u8>)> {
    std::fs::read_dir(rig.song().join("unfinished"))
        .unwrap()
        .map(|file| file.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "notes"))
        .map(|path| {
            let bytes = std::fs::read(&path).unwrap();
            (path, bytes)
        })
        .collect()
}

fn reopen_with_logs(rig: &mut Rig, logs: Vec<(PathBuf, Vec<u8>)>) {
    rig.close();
    for (path, bytes) in logs {
        std::fs::write(path, bytes).unwrap();
    }
    rig.open();
}

fn movements(rig: &Rig, track: TrackId) -> Vec<(Ticks, ControlKind, f32)> {
    let clip = only_clip(rig, track);
    rig.project()
        .controls(clip.source)
        .iter()
        .map(|c| (c.tick, c.kind, c.amount))
        .collect()
}

/// Now, on the clock of a plug-in.
fn nanos(rig: &Rig) -> u64 {
    let second = moss_audio_engine::host_time_from_nanos(1_000_000_000);
    (u128::from(rig.host_time()) * 1_000_000_000 / u128::from(second)) as u64
}

/// The newest effect that runs.
fn running_effect(rig: &Rig) -> std::rc::Rc<support::FakePlugin> {
    let mut running = rig.plugins.running().into_iter();
    running.rfind(|it| !it.plugin.is_instrument).unwrap()
}

fn hand_to_partner(rig: &mut Rig, slot: SlotId) {
    let partner = Person {
        id: PersonId::generate(),
        name: "Partner".into(),
        colour: None,
    };
    rig.edit(|e| {
        e.introduce(&partner)?;
        e.hand_over_slot(slot, partner.id)
    })
    .unwrap();
}

#[test]
fn recovered_knobs_and_notes_match_stop_across_cycle_passes() {
    use moss_project_session::ParameterEdit;
    for overlapping_midi in OverlappingMidi::ALL {
        let (mut rig, track) = pianist();
        let preferences = Preferences {
            count_in_bars: 0,
            overlapping_midi,
            ..rig.preferences().clone()
        };
        rig.set_preferences(preferences).unwrap();
        rig.set_automation_mode(&[track], AutomationMode::Touch);
        rig.set_cycle(Some((0, BAR)), true);
        rig.record().unwrap();
        let plugin = rig.plugin();
        rig.play_for(BEAT_TIME);
        plugin.gesture(500_000_000, ParameterEdit::Touched(7));
        for beat in 1..=13 {
            let time = (beat * BEAT_TIME).as_nanos() as u64;
            plugin.gesture(time, ParameterEdit::Moved(7, f64::from(beat) / 16.));
            tap(&mut rig, 60 + beat as u8, BEAT_TIME);
        }
        plugin.gesture(7_000_000_000, ParameterEdit::Released(7));
        rig.play_for(3 * BEAT_TIME);
        let logs = note_logs(&rig);
        rig.stop();
        let notes = played(&rig, track);
        let points = movements(&rig, track);
        assert!(!notes.is_empty() && points.len() > 3);
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Record");
        reopen_with_logs(&mut rig, logs);
        let found = rig.interrupted_recordings()[0].path.clone();
        rig.recover_recording(&found).unwrap();
        assert_eq!(played(&rig, track), notes);
        assert_eq!(movements(&rig, track), points);
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Record");
        assert!(clips(&rig, track).is_empty());
    }
}

#[test]
fn recovered_knobs_still_in_hand_need_no_notes_on_either_track() {
    use moss_project_session::ParameterEdit;
    for mode in OverlappingMidi::ALL {
        let (mut rig, keys) = pianist();
        let first = rig.plugin();
        let (pad, _) = rig.add_instrument("Pad");
        rig.tick();
        let second = rig.plugin();
        rig.set_overlapping_midi(mode);
        rig.set_automation_mode(&[keys, pad], AutomationMode::Touch);
        for track in [keys, pad] {
            rig.edit(|e| e.add_midi_clip(track, 0, 2 * BAR, ""))
                .unwrap();
            rig.arm_track(track, true);
        }
        rig.record().unwrap();
        rig.play_for(BAR_TIME + BEAT_TIME);
        for (plugin, amount) in [(first, 0.25), (second, 0.75)] {
            plugin.gesture(2_500_000_000, ParameterEdit::Touched(7));
            plugin.gesture(2_500_000_000, ParameterEdit::Moved(7, amount));
        }
        rig.play_for(3 * BEAT_TIME);
        let logs = note_logs(&rig);
        rig.cancel_recording();
        reopen_with_logs(&mut rig, logs);
        let found = rig.interrupted_recordings().to_vec();
        assert_eq!(found.len(), 2);
        for take in found {
            rig.recover_recording(&take.path).unwrap();
        }
        for (track, amount) in [(keys, 0.25), (pad, 0.75)] {
            let points = movements(&rig, track);
            assert!(points.iter().any(|p| p.2 == amount));
            assert!(points.iter().all(|p| p.2 != 1. - amount));
        }
        for _ in 0..2 {
            assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Record");
        }
        assert!(movements(&rig, keys).is_empty() && movements(&rig, pad).is_empty());
    }
}

#[test]
fn recovered_knobs_skip_only_the_removed_or_foreign_effect() {
    use moss_project_session::ParameterEdit;
    for removed in [true, false] {
        let (mut rig, keys) = pianist();
        let instrument = rig.plugin();
        let slot = rig.insert_plugin(keys, support::effect(), None).unwrap();
        rig.set_automation_mode(&[keys], AutomationMode::Touch);
        rig.record().unwrap();
        rig.play_for(BAR_TIME + BEAT_TIME);
        for (plugin, amount) in [(instrument, 0.25), (rig.plugin(), 0.75)] {
            plugin.gesture(2_500_000_000, ParameterEdit::Moved(7, amount));
        }
        tap(&mut rig, 60, BEAT_TIME);
        rig.play_for(BAR_TIME);
        let logs = note_logs(&rig);
        rig.cancel_recording();
        reopen_with_logs(&mut rig, logs);
        if removed {
            rig.remove_plugin(slot).unwrap();
        } else {
            hand_to_partner(&mut rig, slot);
        }
        let found = rig.interrupted_recordings()[0].path.clone();
        rig.recover_recording(&found).unwrap();
        assert_eq!(played(&rig, keys)[0].2, 60);
        let points = movements(&rig, keys);
        assert!(points.iter().any(|p| p.2 == 0.25));
        assert!(points.iter().all(|p| p.2 != 0.75));
        assert!(rig.tick().notices.is_empty());
    }
}

/// A ride belongs to the track where it began, also if its effect moves to another track that
/// records.
#[test]
fn moving_an_effect_while_recording_costs_neither_track_its_notes() {
    use moss_project_session::ParameterEdit;
    for goes_back in [false, true] {
        let (mut rig, keys) = pianist();
        let (pad, _) = rig.add_instrument("Pad");
        let slot = rig.insert_plugin(keys, support::effect(), None).unwrap();
        for track in [keys, pad] {
            rig.arm_track(track, true);
        }
        rig.set_automation_mode(&[keys, pad], AutomationMode::Touch);
        rig.record().unwrap();
        rig.play_for(BAR_TIME + BEAT_TIME);
        let plugin = running_effect(&rig);
        plugin.gesture(nanos(&rig), ParameterEdit::Touched(7));
        plugin.gesture(nanos(&rig), ParameterEdit::Moved(7, 0.25));
        tap(&mut rig, 60, 3 * BEAT_TIME);
        rig.move_plugin(slot, pad, 0).unwrap();
        plugin.gesture(nanos(&rig), ParameterEdit::Moved(7, 0.5));
        tap(&mut rig, 62, 3 * BEAT_TIME);
        if goes_back {
            rig.move_plugin(slot, keys, 0).unwrap();
        }
        plugin.gesture(nanos(&rig), ParameterEdit::Moved(7, 0.75));
        tap(&mut rig, 64, 3 * BEAT_TIME);
        plugin.gesture(nanos(&rig), ParameterEdit::Released(7));
        rig.play_for(3 * BEAT_TIME);
        let logs = note_logs(&rig);
        rig.stop();
        let expected = [keys, pad].map(|track| (played(&rig, track), movements(&rig, track)));
        assert_eq!(expected[0].0.len(), 3);
        assert_eq!(expected[0].1.is_empty(), !goes_back);
        rig.undo(UndoScope::Edits).unwrap();
        reopen_with_logs(&mut rig, logs);
        for take in rig.interrupted_recordings().to_vec() {
            rig.recover_recording(&take.path).unwrap();
        }
        let recovered = [keys, pad].map(|track| (played(&rig, track), movements(&rig, track)));
        assert_eq!(recovered, expected);
    }
}

#[test]
fn a_stop_keeps_the_knob_of_an_effect_that_somebody_has_taken_over() {
    use moss_project_session::ParameterEdit;
    let (mut rig, keys) = pianist();
    let slot = rig.insert_plugin(keys, support::effect(), None).unwrap();
    rig.set_automation_mode(&[keys], AutomationMode::Touch);
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    running_effect(&rig).gesture(nanos(&rig), ParameterEdit::Moved(7, 0.75));
    tap(&mut rig, 60, BEAT_TIME);
    hand_to_partner(&mut rig, slot);
    rig.play_for(BEAT_TIME);
    rig.stop();
    assert_eq!(played(&rig, keys)[0].2, 60);
    assert!(movements(&rig, keys).iter().any(|p| p.2 == 0.75));
}

/// There may be a region or the plug-in again later, so the only copy stays.
#[test]
fn knobs_that_fit_nowhere_are_kept_with_a_reason() {
    use moss_project_session::ParameterEdit;
    for (overlapping, case) in OverlappingMidi::ALL
        .into_iter()
        .flat_map(|it| [(it, "removed"), (it, "foreign"), (it, "no region")])
    {
        let (mut rig, keys) = pianist();
        let slot = rig.insert_plugin(keys, support::effect(), None).unwrap();
        rig.set_overlapping_midi(overlapping);
        rig.set_automation_mode(&[keys], AutomationMode::Touch);
        if case != "no region" {
            rig.edit(|e| e.add_midi_clip(keys, 0, 2 * BAR, "")).unwrap();
        }
        rig.record().unwrap();
        rig.play_for(BAR_TIME + BEAT_TIME);
        running_effect(&rig).gesture(nanos(&rig), ParameterEdit::Moved(7, 0.75));
        rig.play_for(3 * BEAT_TIME);
        let logs = note_logs(&rig);
        rig.cancel_recording();
        reopen_with_logs(&mut rig, logs);
        match case {
            "removed" => rig.remove_plugin(slot).unwrap(),
            "foreign" => hand_to_partner(&mut rig, slot),
            _ => {}
        }
        let steps = rig.history().len();
        let found = rig.interrupted_recordings()[0].path.clone();
        let error = rig.recover_recording(&found).unwrap_err().to_string();
        let reason = match case {
            "no region" => "no MIDI region there",
            _ => "gone from the track or belongs to someone else",
        };
        assert!(error.contains(reason), "{case}: {error}");
        assert_eq!(rig.history().len(), steps, "{case}");
        assert_eq!(rig.interrupted_recordings().len(), 1, "{case}");
        assert!(found.exists(), "{case}");
        match case {
            "removed" => drop(rig.undo(UndoScope::Everything).unwrap()),
            "foreign" => rig.take_over_plugins(&[slot]).unwrap(),
            _ => drop(rig.edit(|e| e.add_midi_clip(keys, 0, 2 * BAR, "")).unwrap()),
        }
        rig.recover_recording(&found).unwrap();
        assert!(movements(&rig, keys).iter().any(|p| p.2 == 0.75), "{case}");
        assert!(rig.interrupted_recordings().is_empty() && !found.exists());
    }
}

/// What a partner has drawn since the hand took the knob stays, as after a stop.
#[test]
fn recovered_knobs_leave_what_a_partner_has_drawn_meanwhile() {
    use moss_project_session::{AutomationMode, Instrument, ParameterEdit};
    let mut anna = Rig::new("Anna");
    let add = anna.edit(|e| e.add_track(TrackKind::Instrument, "Keys", None));
    let keys = add.unwrap();
    anna.insert_instrument(keys, Instrument::Synth).unwrap();
    let slot = anna.insert_plugin(keys, support::effect(), None).unwrap();
    anna.edit(|e| e.add_midi_clip(keys, 0, 2 * BAR, ""))
        .unwrap();
    anna.select_track(Some(keys));
    anna.set_automation_mode(&[keys], AutomationMode::Touch);
    anna.share().unwrap();
    anna.until("ready to invite", |s| {
        s.sharing().status == moss_project_session::SharingStatus::Connected
            && s.sharing().unsent == 0
    });
    let mut ben = Rig::without_project("Ben");
    ben.join(anna.sharing().invite.as_deref().unwrap());
    let same = |rigs: &mut [&mut Rig; 2]| {
        rigs.iter().all(|rig| rig.sharing().unsent == 0) && rigs[0].project() == rigs[1].project()
    };
    support::until([&mut anna, &mut ben], "all is shared", same);

    let of = Automated::Parameter(slot, 7);
    // This was there before, so the gesture replaces it.
    let old = 5 * BEAT + BEAT / 2;
    ben.edit(|e| e.add_points(of, &[(old, 0.1)])).unwrap();
    support::until([&mut anna, &mut ben], "the old point arrived", same);
    let preferences = Preferences {
        count_in_bars: 0,
        ..anna.preferences().clone()
    };
    anna.set_preferences(preferences).unwrap();
    anna.record().unwrap();
    anna.play_for(BEAT_TIME);
    let plugin = running_effect(&anna);
    plugin.gesture(nanos(&anna), ParameterEdit::Touched(7));
    plugin.gesture(nanos(&anna), ParameterEdit::Moved(7, 0.25));
    anna.play_for(BEAT_TIME);
    ben.edit(|e| e.add_points(of, &[(3 * BEAT, 0.9), (4 * BEAT, 0.8)]))
        .unwrap();
    support::until([&mut anna, &mut ben], "his points arrived", same);
    while anna.playhead() < (6 * BEAT) as f64 {
        anna.play_for(TICK);
    }
    plugin.gesture(nanos(&anna), ParameterEdit::Released(7));
    anna.play_for(3 * BEAT_TIME);
    let logs = note_logs(&anna);
    anna.stop();
    let stopped = movements(&anna, keys);
    let has = |points: &[(Ticks, ControlKind, f32)], tick| points.iter().any(|p| p.0 == tick);
    assert!(has(&stopped, 3 * BEAT) && has(&stopped, 4 * BEAT));
    assert!(!has(&stopped, old), "{stopped:?}");
    // The second time he also draws between the crash and the recovery.
    for later in [false, true] {
        anna.undo(UndoScope::Edits).unwrap();
        support::until([&mut anna, &mut ben], "the undo arrived", same);
        reopen_with_logs(&mut anna, logs.clone());
        if later {
            ben.edit(|e| e.add_points(of, &[(5 * BEAT, 0.7)])).unwrap();
        }
        support::until([&mut anna, &mut ben], "all is there again", same);
        let found = anna.interrupted_recordings()[0].path.clone();
        anna.recover_recording(&found).unwrap();
        let recovered = movements(&anna, keys);
        match later {
            false => assert_eq!(recovered, stopped),
            true => assert!(has(&recovered, 5 * BEAT) && !has(&recovered, old)),
        }
    }
}

/// Such as one of a newer version.
#[test]
fn a_ride_that_makes_no_sense_costs_only_itself() {
    use moss_project_session::ParameterEdit;
    let (mut rig, keys) = pianist();
    rig.set_automation_mode(&[keys], AutomationMode::Touch);
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    let plugin = rig.plugin();
    plugin.gesture(nanos(&rig), ParameterEdit::Moved(7, 0.25));
    rig.play_for(3 * BEAT_TIME);
    tap(&mut rig, 60, BEAT_TIME);
    plugin.gesture(nanos(&rig), ParameterEdit::Moved(7, 0.75));
    rig.play_for(3 * BEAT_TIME);
    let (path, bytes) = note_logs(&rig).pop().unwrap();
    rig.cancel_recording();
    let text = String::from_utf8(bytes).unwrap();
    let lines = text.split_inclusive('\n').map(|line| {
        let is_first = line.starts_with("ride = ") && line.split(' ').nth(4) == Some("0");
        match is_first {
            true => line.replace(" touch ", " trim "),
            false => line.to_owned(),
        }
    });
    let text: String = lines.collect();
    assert!(text.contains(" trim ") && text.contains(" touch "));
    reopen_with_logs(&mut rig, vec![(path.clone(), text.into_bytes())]);
    rig.recover_recording(&path).unwrap();
    let (start, _, key) = played(&rig, keys)[0];
    assert_eq!(key, 60);
    let points = movements(&rig, keys);
    assert!(points.iter().any(|p| p.2 == 0.75));
    assert!(points.iter().all(|p| p.0 > start), "{points:?}");
}

#[test]
fn an_older_reader_skips_rides_and_a_torn_ride_leaves_the_previous_one() {
    use moss_project_session::ParameterEdit;
    let (mut rig, keys) = pianist();
    rig.set_automation_mode(&[keys], AutomationMode::Touch);
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    let plugin = rig.plugin();
    plugin.gesture(2_500_000_000, ParameterEdit::Touched(7));
    plugin.gesture(2_500_000_000, ParameterEdit::Moved(7, 0.25));
    rig.play_for(2 * BEAT_TIME);
    tap(&mut rig, 60, BEAT_TIME);
    rig.play_for(BEAT_TIME);
    plugin.gesture(4_500_000_000, ParameterEdit::Moved(7, 0.75));
    rig.play_for(2 * BEAT_TIME);
    let (path, bytes) = note_logs(&rig).pop().unwrap();
    rig.cancel_recording();
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.find("ride = ").unwrap() < text.find("on = ").unwrap());
    // v0.2.10, NoteTake::repeat: check the pass and tick, then skip an unknown name.
    let old = text.replace("ride = ", "unknown = ");
    reopen_with_logs(&mut rig, vec![(path.clone(), old.into_bytes())]);
    rig.recover_recording(&path).unwrap();
    assert_eq!(played(&rig, keys)[0].2, 60);
    assert!(movements(&rig, keys).is_empty());
    rig.undo(UndoScope::Edits).unwrap();

    let last = text.rfind("ride = ").unwrap();
    let torn = &text[..last + text[last..].find('\n').unwrap()];
    assert!(torn[last..].contains("0.75"));
    reopen_with_logs(&mut rig, vec![(path.clone(), torn.as_bytes().to_vec())]);
    rig.recover_recording(&path).unwrap();
    assert_eq!(played(&rig, keys)[0].2, 60);
    let points = movements(&rig, keys);
    assert!(points.iter().any(|p| p.2 == 0.25));
    assert!(points.iter().all(|p| p.2 != 0.75));
}

#[test]
fn notes_survive_a_crash() {
    let (mut rig, track) = pianist();
    rig.set_cycle(Some((BAR, 2 * BAR)), true);
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    send(&rig, Message::PitchBend(-4_096));
    let first = tap(&mut rig, 60, BEAT_TIME);
    rig.play_for(BAR_TIME);
    let second = tap(&mut rig, 62, BEAT_TIME);
    let held = press(&rig, 64);
    rig.play_for(2 * BEAT_TIME);
    // A crash leaves the files as they are now.
    let folder = rig.song().join("unfinished");
    let files = || {
        std::fs::read_dir(&folder)
            .unwrap()
            .map(|file| file.unwrap().path())
    };
    let files: Vec<_> = files().filter(|path| path.is_file()).collect();
    let [file] = &files[..] else {
        panic!("{files:?}");
    };
    // Also in the middle of a line.
    let mut left = std::fs::read(file).unwrap();
    left.extend(b"off = 1 14");
    rig.cancel_recording();
    assert_eq!(unfinished(&rig), (0, 1), "it is discarded");
    rig.close();
    std::fs::write(file, left).unwrap();
    rig.open();

    let [found] = rig.interrupted_recordings() else {
        panic!("not found");
    };
    let found = found.clone();
    assert_eq!(found.track, "Keys");
    // Two bars and a beat, up to a second less.
    assert!((3.5..=4.5).contains(&found.seconds), "{found:?}");
    rig.recover_recording(&found.path).unwrap();
    assert!(rig.interrupted_recordings().is_empty());
    let mut notes = played(&rig, track);
    let last = notes.pop().unwrap();
    assert_eq!((last.0, last.2), (held, 64));
    assert!(
        last.1 > held + BEAT / 2 && last.1 <= held + 2 * BEAT,
        "{last:?}"
    );
    assert_eq!(notes, [(first.0, first.1, 60), (second.0, second.1, 62)]);
    let controls = rig.project().performance(track).controls;
    let bend = controls.iter().find(|it| it.kind == ControlKind::PitchBend);
    assert_eq!(bend.map(|bend| bend.amount), Some(-0.5));
    assert_eq!(unfinished(&rig), (0, 1));
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Record");
}

#[test]
fn a_crash_leaves_the_takes_of_notes_apart() {
    let (mut rig, track) = pianist();
    rig.set_overlapping_midi(OverlappingMidi::TakeFolder);
    rig.set_cycle(Some((BAR, 2 * BAR)), true);
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    for key in [60, 62] {
        tap(&mut rig, key, BEAT_TIME);
        rig.play_for(3 * BEAT_TIME);
    }
    let folder = rig.song().join("unfinished");
    let files = std::fs::read_dir(&folder).unwrap();
    let mut files = files.map(|file| file.unwrap().path());
    let file = files.find(|path| path.is_file()).unwrap();
    let left = std::fs::read(&file).unwrap();
    rig.cancel_recording();
    rig.close();
    std::fs::write(&file, left).unwrap();
    rig.open();
    // It has nothing to do with what is chosen now.
    rig.set_overlapping_midi(OverlappingMidi::Merge);
    let found = rig.interrupted_recordings()[0].path.clone();
    rig.recover_recording(&found).unwrap();
    let clip = only_clip(&rig, track);
    assert_eq!(takes_of(&rig, &clip).0, [vec![60], vec![62]]);
}

#[test]
fn nothing_is_kept_of_a_recording_that_has_landed() {
    let (mut rig, track) = pianist();
    for is_played in [true, false] {
        rig.record().unwrap();
        rig.play_for(BAR_TIME + BEAT_TIME);
        if is_played {
            tap(&mut rig, 60, BEAT_TIME);
        }
        assert_eq!(unfinished(&rig).0, 1);
        rig.stop();
        assert_eq!(unfinished(&rig), (0, 0));
        assert_eq!(clips(&rig, track).len(), 1);
    }
    // Nor of one that was only tried.
    rig.record().unwrap();
    rig.play_for(BAR_TIME);
    rig.cancel_recording();
    assert_eq!(unfinished(&rig), (0, 0));
}

#[test]
fn a_key_that_is_pressed_right_before_the_stop_is_let_go() {
    let (mut rig, track) = pianist();
    rig.play();
    rig.play_for(BEAT_TIME);
    // No tick comes between the two.
    press(&rig, 60);
    rig.stop();
    rig.play_for(BEAT_TIME);
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    rig.stop();
    assert_eq!(played(&rig, track), []);
}

// ---- at the microphone ------------------------------------------------------------

/// Somebody with a microphone in front of the speakers, which play the metronome.
struct Singer {
    rig: Rig,
    track: TrackId,
    microphone: OfflineInput,
    stereo: bool,
    /// The left channel of all that was heard so far.
    heard: Vec<f32>,
}

impl Singer {
    fn new() -> Self {
        Self::on(Rig::new("Ben"))
    }

    fn on(mut rig: Rig) -> Self {
        // This fixture cables the output back into the recording input.
        rig.set_software_monitoring(false);
        let add = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
        let track = add.unwrap();
        let microphone = rig.use_offline_input(1);
        rig.arm_track(track, true);
        rig.tick();
        Self {
            rig,
            track,
            microphone,
            stereo: false,
            heard: Vec::new(),
        }
    }

    fn add_room(&mut self) -> TrackId {
        let room = self
            .rig
            .edit(|e| e.add_track(TrackKind::Audio, "Room", None))
            .unwrap();
        self.microphone = self.rig.use_offline_input(2);
        self.stereo = true;
        self.rig
            .set_track_input(
                room,
                moss_project_model::InputChannels {
                    first: 1,
                    stereo: false,
                },
            )
            .unwrap();
        self.rig.arm_track(room, true);
        room
    }

    /// Lets time pass, and adds `voice` to what the microphone hears.
    fn sing(&mut self, time: Duration, voice: f32) {
        for _ in 0..time.as_millis() / TICK.as_millis() {
            self.rig.tick();
            let host_time = self.rig.host_time();
            let heard = self.rig.let_pass(TICK);
            let heard: Vec<_> = heard.iter().step_by(2).map(|s| s + voice).collect();
            if self.stereo {
                let pair: Vec<_> = heard.iter().flat_map(|&v| [v, 0.5 * v]).collect();
                self.microphone.feed(&pair, host_time);
            } else {
                self.microphone.feed(&heard, host_time);
            }
            self.heard.extend(heard);
        }
        self.rig.tick();
    }

    fn listen(&mut self, time: Duration) {
        self.sing(time, 0.0);
    }

    /// Until the file is in the project.
    fn wait(&mut self) {
        // What was still on its way.
        self.listen(Duration::from_millis(30));
        (self.rig).until("the recording is complete", |s| !s.has_pending_recording());
    }

    fn clips(&self) -> Vec<Clip> {
        clips(&self.rig, self.track)
    }

    fn samples(&self, clip: &Clip) -> Vec<f32> {
        self.file(self.rig.project().recording(clip.source).unwrap().file)
    }

    fn file(&self, file: FileHash) -> Vec<f32> {
        let store = Store::open(self.rig.song().join("files")).unwrap();
        let path = store.path(&moss_media_files::Hash(file.0)).unwrap();
        let sound = Sound::load(path, SAMPLE_RATE, |_| true).unwrap();
        sound.samples.iter().copied().step_by(2).collect()
    }

    /// What an audible clip plays at this position.
    fn sound_at(&self, clip: &Clip, tick: Ticks) -> Vec<f32> {
        let recording = self.rig.project().recording(clip.source).unwrap();
        let per_tick = recording.bpm.samples_per_tick(SAMPLE_RATE);
        let frame = recording.beat_zero as f64 + clip.to_source(tick) as f64 * per_tick;
        self.samples(clip)[frame.round() as usize..].to_vec()
    }
}

/// Frames at 120 bpm.
fn frames(ticks: Ticks) -> usize {
    (ticks as f64 * 24_000.0 / BEAT as f64).round() as usize
}

#[test]
fn a_voice_lands_exactly_under_what_was_heard() {
    let mut singer = Singer::new();
    singer.rig.seek(BAR + BEAT);
    singer.listen(BEAT_TIME);
    let before = singer.heard.len();
    singer.rig.record().unwrap();
    singer.listen(BAR_TIME / 2);
    let preview = &singer.rig.recording()[0];
    assert_eq!((preview.start, preview.end), (BAR + BEAT, BAR + BEAT));
    singer.listen(BAR_TIME / 2 + 5 * BEAT_TIME + Duration::from_millis(100));
    singer.rig.until("the waveform grows", |session| {
        let preview = &session.recording()[0];
        preview
            .peaks
            .as_ref()
            .is_some_and(|peaks| peaks.frames() > 150_000)
    });
    let preview = singer.rig.recording()[0].clone();
    assert_eq!(preview.start, BAR + BEAT);
    assert!(preview.end > 2 * BAR + 2 * BEAT, "{preview:?}");
    let shown = preview.first_frame..preview.first_frame + preview.frames;
    assert!(
        shown.start.abs_diff(96_000) <= 600,
        "after the count-in: {shown:?}"
    );
    let length = frames(preview.end - preview.start) as u64;
    assert!(length.abs_diff(preview.frames) < 10, "{shown:?}");
    let stopped = singer.rig.playhead().round() as Ticks;
    singer.rig.stop();
    assert!(!singer.rig.transport().playing);
    assert!(
        !singer.rig.recording().is_empty(),
        "until the real region is there"
    );
    singer.wait();

    let clips = singer.clips();
    let [clip] = &clips[..] else {
        panic!("{clips:?}")
    };
    assert_eq!((clip.name.as_str(), clip.muted), ("Voice", false));
    assert_eq!(clip.start, BAR + BEAT);
    assert!(near(clip.end(), stopped), "{} {stopped}", clip.end());
    // Beat zero of the source is on a bar line.
    assert_eq!(clip.to_timeline(0), BAR);
    // The count-in has four beats.
    let heard = &singer.heard[before + 4 * 24_000..][..120_000];
    assert!(peak(heard) > 0.01, "the metronome is heard");
    let recorded = &singer.sound_at(clip, BAR + BEAT)[..120_000];
    assert_eq!(support::difference(recorded, heard), 0.0);
    // Nothing is left of the unfinished file.
    let unfinished = std::fs::read_dir(singer.rig.song().join("unfinished")).unwrap();
    assert_eq!(unfinished.count(), 0);

    singer.rig.undo(UndoScope::Edits).unwrap();
    assert!(singer.clips().is_empty());
}

#[test]
fn every_pass_of_the_cycle_is_kept() {
    let mut singer = Singer::new();
    singer.rig.set_cycle(Some((BAR, 2 * BAR)), true);
    singer.rig.record().unwrap();
    let start = singer.heard.len();
    singer.listen(BAR_TIME);
    // A different voice in each pass, and the last one is shorter than a bar.
    for voice in [0.1, 0.2, 0.3] {
        singer.sing(BAR_TIME, voice);
        // The file is written in real time.
        std::thread::sleep(Duration::from_millis(30));
    }
    singer.sing(BEAT_TIME, 0.4);
    let preview = &singer.rig.recording()[0];
    assert_eq!((preview.pass, preview.start), (3, BAR));
    assert!(near(preview.end - BAR, BEAT) || preview.end - BAR < BEAT + 600);
    singer.rig.stop();
    singer.wait();

    // One region with three takes, of which the last one is heard.
    let [clip] = &singer.clips()[..] else {
        panic!("{:?}", singer.clips())
    };
    assert_eq!((clip.start, clip.end(), clip.muted), (BAR, 2 * BAR, false));
    let folder = singer.rig.project().takes_of(clip).unwrap().clone();
    assert_eq!(folder.takes.len(), 3);
    let last = Choice::Take(folder.takes[2].id);
    assert_eq!(clip.chosen.unwrap().choice, last);
    for (pass, take) in folder.takes.iter().enumerate() {
        let choice = Choice::Take(take.id);
        (singer
            .rig
            .edit(|editor| editor.choose_take(clip.id, choice)))
        .unwrap();
        let span = singer.rig.project().audio_spans(singer.track).remove(0);
        assert_eq!((span.start, span.end), (BAR, 2 * BAR));
        let from = start + (pass + 1) * 96_000;
        let heard = &singer.heard[from..][..90_000];
        let recorded = &singer.file(span.file)[span.first_frame as usize..][..90_000];
        // The jump falls between two frames.
        assert!(support::difference(recorded, heard) < 1e-6, "pass {pass}");
    }
    // Three choices, and the recording.
    for _ in 0..4 {
        singer.rig.undo(UndoScope::Edits).unwrap();
    }
    assert!(singer.clips().is_empty(), "all passes are one step");
}

/// Three passes of a cycle, a comp of the last two, flattened, and the two parts joined.
#[test]
fn takes_of_a_cycle_become_one_recording() {
    let mut singer = Singer::new();
    singer.rig.set_cycle(Some((BAR, 2 * BAR)), true);
    singer.rig.record().unwrap();
    let start = singer.heard.len();
    singer.listen(BAR_TIME);
    for voice in [0.1, 0.2, 0.3] {
        singer.sing(BAR_TIME, voice);
        std::thread::sleep(Duration::from_millis(30));
    }
    singer.rig.stop();
    singer.wait();
    let [folder] = &singer.clips()[..] else {
        panic!("{:?}", singer.clips())
    };
    let takes = singer.rig.project().takes_of(folder).unwrap().takes.clone();
    let middle = (folder.source_start + folder.source_end) / 2;
    let part = |start, end, take: usize| Stroke {
        start,
        end,
        take: Some(takes[take].id),
    };
    let strokes = [
        part(folder.source_start, middle, 2),
        part(middle, folder.source_end, 1),
    ];
    let id = folder.id;
    let parts = singer.rig.edit(|e| {
        e.comp(id, &strokes)?;
        e.flatten_takes(&[id])
    });
    let parts = parts.unwrap();
    assert_eq!(parts.len(), 2);
    // Both lie in the file of the recording, as takes of their own.
    let regions = singer.clips();
    let recordings: Vec<_> = (regions.iter())
        .map(|c| singer.rig.project().recording(c.source).unwrap())
        .collect();
    assert_eq!(recordings[0].file, recordings[1].file);
    assert_ne!(regions[0].source, regions[1].source);

    let old = recordings[0].file;
    let moss_project_session::Joined::Later(job) = singer.rig.join_regions(&parts, None).unwrap()
    else {
        panic!("two different takes need a recording")
    };
    singer.rig.until("the takes are joined", |s| {
        !s.jobs().iter().any(|j| j.name == "Joined Regions")
    });
    let done = singer.rig.take_finished_job(job).unwrap().unwrap();
    let joined = only_clip(&singer.rig, singer.track);
    assert_eq!(done.regions, [joined.id]);
    assert_eq!((joined.start, joined.end()), (BAR, 2 * BAR));
    let project = singer.rig.project();
    assert_eq!(joined.name, project.track(singer.track).unwrap().name);
    assert!(regions.iter().all(|c| c.source != joined.source));
    let new = project.recording(joined.source).unwrap();
    assert_ne!(new.file, old);
    assert_eq!(done.recordings, [new.file]);
    let samples = singer.file(new.file);
    let body = &samples[new.beat_zero as usize..];
    // Leave the seam and the last block of the pass out of the comparison.
    for (pass, from) in [(3, 0), (2, 49_000)] {
        let heard = &singer.heard[start + pass * 96_000 + from..][..45_000];
        assert!(support::difference(&body[from..][..45_000], heard) < 1e-6);
    }
    assert_eq!(singer.rig.undo(UndoScope::Edits).unwrap(), "Join Regions");
    assert_eq!(singer.clips(), regions);
}

/// A folder on another track, far behind everything that is recorded.
fn takes_elsewhere(singer: &mut Singer, source: SourceId) -> (ClipId, TakeId) {
    let project = singer.rig.project();
    let recording = project.recording(source).unwrap();
    let takes = NewTakes {
        file: recording.file,
        frames: recording.frames,
        bpm: project.bpm(),
        takes: [0., 48_000.]
            .map(|frame| NewTake {
                start: 16 * BAR,
                end: 17 * BAR,
                frame,
            })
            .to_vec(),
    };
    let clip = singer.rig.edit(|e| {
        let track = e.add_track(TrackKind::Audio, "Guide", None)?;
        Ok(e.record_takes(track, &takes, "Guide")?[0])
    });
    let clip = clip.unwrap();
    let project = singer.rig.project();
    let folder = project.takes_of(project.clip(clip).unwrap()).unwrap();
    (clip, folder.takes[0].id)
}

/// The join can end before the recording or after it. Both stay in the song.
#[test]
fn a_recording_over_regions_that_are_joined_meanwhile_is_kept() {
    let is_joined = |s: &Session| !s.jobs().iter().any(|j| j.name == "Joined Regions");
    // Whether somebody still listens to a take when the recording begins.
    let cases = [(true, false), (false, false), (true, true), (false, true)];
    for overlapping in OverlappingAudio::ALL {
        for (joined_first, listens) in cases {
            let (mut singer, first) = sung(overlapping);
            let pair = singer.rig.edit(|e| {
                let second = e.split_clips(&[first.id], BAR)?[0];
                e.set_clip_gain(&[second], -6.)?;
                Ok([first.id, second])
            });
            let pair = pair.unwrap();
            let join = |singer: &mut Singer| match singer.rig.join_regions(&pair, None) {
                Ok(moss_project_session::Joined::Later(id)) => id,
                other => panic!("{other:?}"),
            };
            singer.rig.seek(BAR + BAR / 2);
            if listens {
                let (clip, take) = takes_elsewhere(&mut singer, first.source);
                singer.rig.audition_take(clip, take, None, true).unwrap();
                singer.rig.until("the take is heard", |s| {
                    s.auditioned_take().is_some_and(|it| it.is_playing)
                });
            }
            singer.rig.record().unwrap();
            assert!(singer.rig.auditioned_take().is_none());
            singer.sing(3 * BEAT_TIME, 0.3);
            let id = join(&mut singer);
            if joined_first {
                // The clocks stand still, or the microphone would miss something.
                support::wait_for_message([&mut singer.rig], "the join", |[s]| is_joined(s));
            }
            singer.sing(BEAT_TIME, 0.3);
            singer.rig.stop();
            singer.wait();
            singer.rig.until("the regions are joined", is_joined);
            let result = singer.rig.take_finished_job(id).unwrap();
            assert!(result.is_ok() || !joined_first, "{result:?}");

            let clips = singer.clips();
            let last = clips.last().unwrap();
            let project = singer.rig.project();
            match overlapping {
                OverlappingAudio::TakeFolder => {
                    assert_eq!(clips.len(), if result.is_ok() { 1 } else { 2 });
                    assert_eq!(project.takes_of(last).unwrap().takes.len(), 2);
                }
                OverlappingAudio::NewRegion => {
                    assert_eq!(clips.len(), if result.is_ok() { 2 } else { 3 });
                }
            }
            // What was sung last is heard.
            let spans = project.audio_spans(singer.track);
            let heard = spans.last().unwrap();
            assert_eq!((heard.start, heard.clip), (BAR + BAR / 2, last.id));
            assert_eq!(spans[0].start, 0);
            // The old regions have a level of 0.2 at most.
            let sound = &singer.file(heard.file)[heard.first_frame as usize..][..90_000];
            let mean = sound.iter().sum::<f32>() / 90_000.;
            assert!(mean > 0.25, "{mean}");
        }
    }
}

/// The regions are joined while the punch waits, while it records, or behind it.
#[test]
fn a_punch_into_regions_that_are_joined_meanwhile_is_kept() {
    let range = (BAR + BEAT, BAR + 2 * BEAT);
    for overlapping in OverlappingAudio::ALL {
        for joined_in in 0..3 {
            let why = format!("{overlapping:?}, beat {joined_in}");
            let (mut singer, first) = sung(overlapping);
            let pair = singer.rig.edit(|e| {
                let second = e.split_clips(&[first.id], BAR)?[0];
                e.set_clip_gain(&[second], -6.)?;
                Ok([first.id, second])
            });
            let pair = pair.unwrap();
            singer.rig.set_punch(Some(range), true).unwrap();
            singer.rig.seek(BAR);
            singer.rig.record().unwrap();
            let mut done = None;
            for beat in 0..4 {
                singer.sing(BEAT_TIME / 2, 0.3);
                if beat == joined_in {
                    let job = match singer.rig.join_regions(&pair, None) {
                        Ok(moss_project_session::Joined::Later(id)) => id,
                        other => panic!("{why}: {other:?}"),
                    };
                    // The clocks stand still, or the microphone would miss something.
                    support::wait_for_message([&mut singer.rig], "the join", |[s]| {
                        done = s.take_finished_job(job);
                        done.is_some()
                    });
                }
                singer.sing(BEAT_TIME / 2, 0.3);
            }
            singer.rig.stop();
            singer.wait();
            assert!(matches!(done, Some(Ok(_))), "{why}: {done:?}");

            // One join and one punch, each with its own undo.
            let project = singer.rig.project();
            let spans = project.audio_spans(singer.track);
            let level = |at: Ticks| {
                let span = spans.iter().find(|s| s.start <= at && at < s.end);
                let span = span.unwrap_or_else(|| panic!("{why}: nothing at {at}"));
                let from = span.first_frame as usize + frames(at - span.start);
                let sound = &singer.file(span.file)[from..][..4_800];
                sound.iter().sum::<f32>() / 4_800.
            };
            for at in [BEAT, BAR + BEAT / 2, range.1 + BEAT / 2] {
                assert!((0.05..0.21).contains(&level(at)), "{why}: {}", level(at));
            }
            let sung = level(range.0 + BEAT / 2);
            assert!((0.29..0.31).contains(&sung), "{why}: {sung}");
            singer.rig.undo(UndoScope::Edits).unwrap();
            singer.rig.undo(UndoScope::Edits).unwrap();
            let back: Vec<_> = singer.clips().iter().map(|c| c.id).collect();
            assert_eq!(back, pair, "{why}");
        }
    }
}

/// The plan waits for the end of a recording, and so does the joined region.
#[test]
fn regions_can_be_joined_while_another_track_records() {
    let mut singer = Singer::new();
    singer.rig.record().unwrap();
    // A bar to count in.
    singer.listen(BAR_TIME);
    singer.sing(BAR_TIME, 0.2);
    singer.rig.stop();
    singer.wait();
    let track = singer.track;
    let first = only_clip(&singer.rig, track).id;
    let pair = singer.rig.edit(|e| {
        let second = e.split_clips(&[first], 2 * BEAT)?[0];
        e.set_clip_gain(&[second], -6.)?;
        Ok([first, second])
    });
    let pair = pair.unwrap();
    let room = (singer.rig).edit(|e| e.add_track(TrackKind::Audio, "Room", None));
    let room = room.unwrap();
    singer.rig.arm_track(track, false);
    singer.rig.arm_track(room, true);
    singer.rig.tick();
    singer.rig.seek(0);
    singer.rig.record().unwrap();
    singer.listen(BAR_TIME + BEAT_TIME);
    singer.rig.join_regions(&pair, None).unwrap();
    singer.listen(BAR_TIME);
    singer.rig.stop();
    singer.wait();
    singer.rig.until("the regions are joined", |s| {
        s.project().clips_on(track).count() == 1
    });
    let take = only_clip(&singer.rig, room);
    assert_eq!(take.start, 0);
    assert!(take.end() > BAR);
}

#[test]
fn a_last_pass_of_a_bar_or_more_comes_first_and_the_one_before_fills_the_rest() {
    let mut singer = Singer::new();
    singer.rig.set_cycle(Some((0, 2 * BAR)), true);
    singer.rig.record().unwrap();
    singer.listen(BAR_TIME);
    singer.sing(2 * BAR_TIME, 0.1);
    singer.sing(BAR_TIME + BEAT_TIME, 0.2);
    singer.rig.stop();
    singer.wait();
    let spans = singer.rig.project().audio_spans(singer.track);
    let [last, first] = &spans[..] else {
        panic!("{spans:?}")
    };
    assert_eq!((last.start, first.end), (0, 2 * BAR));
    assert_eq!(last.end, first.start);
    assert!(near(last.end, BAR + BEAT) || (last.end - BAR - BEAT).abs() < 600);
    assert_eq!(last.clip, first.clip, "a comp of both");
    let at = |span: &moss_project_model::AudioSpan| {
        singer.file(span.file)[span.first_frame as usize + 12_000]
    };
    assert!((at(last) - 0.2).abs() < 0.05 && (at(first) - 0.1).abs() < 0.05);
}

#[test]
fn a_recording_covers_the_old_one_only_where_it_was_recorded() {
    let mut singer = Singer::new();
    singer.rig.seek(BAR);
    singer.rig.record().unwrap();
    singer.listen(BAR_TIME);
    singer.sing(2 * BAR_TIME, 0.1);
    singer.rig.stop();
    singer.wait();
    let old = singer.clips()[0].clone();
    // From a bar before until the middle of it.
    singer.rig.seek(0);
    singer.rig.record().unwrap();
    singer.listen(BAR_TIME);
    singer.sing(2 * BAR_TIME, 0.2);
    let stopped = singer.rig.playhead().round() as Ticks;
    singer.rig.stop();
    singer.wait();
    let spans = singer.rig.project().audio_spans(singer.track);
    let places: Vec<_> = spans.iter().map(|span| (span.start, span.end)).collect();
    assert_eq!(places.len(), 2, "{places:?}");
    assert!(places[0].0 == 0 && near(places[0].1, stopped), "{places:?}");
    assert_eq!(places[1], (places[0].1, old.end()));
    singer.rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(singer.clips(), [old]);
}

#[test]
fn a_voice_lands_on_a_track_that_was_frozen_meanwhile() {
    let mut singer = Singer::new();
    singer.rig.record().unwrap();
    singer.listen(BAR_TIME);
    singer.sing(BAR_TIME, 0.1);
    let track = singer.track;
    let freeze = |e: &mut moss_project_model::Editor| {
        e.set_frozen([track].into());
        Ok(())
    };
    singer.rig.edit(freeze).unwrap();
    singer.rig.stop();
    singer.wait();
    assert_eq!(singer.clips().len(), 1);
    assert_eq!(singer.rig.notices(), Vec::<String>::new());
}

/// Records a bar and a half from half a bar before the end of a region of two bars.
fn overdub(singer: &mut Singer) {
    singer.rig.seek(BAR + BAR / 2);
    singer.rig.record().unwrap();
    singer.sing(6 * BEAT_TIME, 0.3);
}

/// A region of two bars on the track, and no count-in.
fn sung(overlapping: OverlappingAudio) -> (Singer, Clip) {
    let mut singer = Singer::new();
    let preferences = Preferences {
        count_in_bars: 0,
        overlapping_audio: overlapping,
        ..singer.rig.preferences().clone()
    };
    singer.rig.set_preferences(preferences).unwrap();
    singer.rig.record().unwrap();
    singer.sing(2 * BAR_TIME, 0.2);
    singer.rig.stop();
    singer.wait();
    let clips = singer.clips();
    let [clip] = &clips[..] else {
        panic!("{clips:?}")
    };
    (singer, clip.clone())
}

#[test]
fn the_end_of_a_region_gets_a_take_or_a_new_region_as_was_chosen() {
    for overlapping in OverlappingAudio::ALL {
        let (mut singer, old) = sung(overlapping);
        assert!(old.chosen.is_none() && (old.end() - 2 * BAR).abs() < 1_000);
        let steps = singer.rig.history().len();
        overdub(&mut singer);
        singer.rig.stop();
        singer.wait();
        let clips = singer.clips();
        match overlapping {
            OverlappingAudio::TakeFolder => {
                let [clip] = &clips[..] else {
                    panic!("{clips:?}")
                };
                assert_eq!((clip.id, clip.start), (old.id, 0));
                assert!((clip.end() - 3 * BAR).abs() < 1_000, "{clip:?}");
                let folder = singer.rig.project().takes_of(clip).unwrap();
                assert_eq!(folder.takes.len(), 2);
            }
            OverlappingAudio::NewRegion => {
                assert_eq!((clips.len(), &clips[0]), (2, &old));
                assert_eq!(clips[1].start, BAR + BAR / 2);
                assert!((clips[1].end() - 3 * BAR).abs() < 1_000, "{clips:?}");
                assert!(clips.iter().all(|clip| clip.chosen.is_none()));
            }
        }
        // It is heard, and it is one step.
        let spans = singer.rig.project().audio_spans(singer.track);
        assert_eq!(spans.last().unwrap().start, BAR + BAR / 2);
        assert_eq!(singer.rig.history().len(), steps + 1);
        singer.rig.undo(UndoScope::Edits).unwrap();
        assert_eq!(singer.clips(), [old]);
    }
}

#[test]
fn a_recording_keeps_to_what_was_chosen_when_it_began_on_all_its_tracks() {
    for chosen in OverlappingAudio::ALL {
        let (mut singer, old) = sung(chosen);
        // The other track has a region of its own there.
        let room = singer.add_room();
        let target = ClipTarget {
            clip: old.id,
            track: room,
            start: 0,
        };
        let copy = singer.rig.edit(|e| e.copy_clips(&[target], false));
        let copy = copy.unwrap()[0];
        overdub(&mut singer);
        let check_preview = |singer: &Singer| {
            let previews = singer.rig.recording();
            assert_eq!(previews.len(), 2);
            for preview in previews {
                assert_eq!(preview.new_region, chosen == OverlappingAudio::NewRegion);
            }
        };
        check_preview(&singer);
        // That is for the next recording.
        let other = OverlappingAudio::ALL.into_iter().find(|it| *it != chosen);
        singer.rig.set_overlapping_audio(other.unwrap());
        singer.rig.tick();
        check_preview(&singer);
        singer.rig.stop();
        singer.wait();
        for (track, old) in [(singer.track, old.id), (room, copy)] {
            let project = singer.rig.project();
            let has_takes = project.clip(old).unwrap().chosen.is_some();
            assert_eq!(has_takes, chosen == OverlappingAudio::TakeFolder);
            let regions = if has_takes { 1 } else { 2 };
            assert_eq!(project.clips_on(track).count(), regions, "{chosen:?}");
        }
    }
}

/// The regions that were said to have a recording, since somebody has last asked.
fn recorded(rig: &mut Rig) -> Vec<ClipId> {
    rig.tick();
    let changes = rig.changes.drain(..);
    changes
        .flat_map(|changed| changed.recorded.regions)
        .collect()
}

#[test]
fn a_recording_tells_which_regions_have_it() {
    let (mut singer, old) = sung(OverlappingAudio::TakeFolder);
    assert_eq!(recorded(&mut singer.rig), [old.id], "a new one");
    let room = singer.add_room();
    // An old region on one track and a new one on the other.
    overdub(&mut singer);
    assert_eq!(recorded(&mut singer.rig), [], "not before it is there");
    singer.rig.stop();
    singer.wait();
    let new = only_clip(&singer.rig, room).id;
    assert_eq!(recorded(&mut singer.rig), [old.id, new]);

    // Nobody wants these.
    overdub(&mut singer);
    singer.rig.cancel_recording();
    singer.wait();
    assert_eq!(recorded(&mut singer.rig), []);
    overdub(&mut singer);
    singer.rig.stop();
    singer.rig.undo(UndoScope::Edits).unwrap();
    singer.wait();
    (singer.rig).until("it is there, and undone", |s| {
        s.editor().redo_label(UndoScope::Edits).is_some()
    });
    assert_eq!(recorded(&mut singer.rig), []);
}

#[test]
fn recorded_notes_tell_which_regions_have_them() {
    for overlapping_midi in OverlappingMidi::ALL {
        let (mut rig, track) = pianist();
        let preferences = Preferences {
            count_in_bars: 0,
            overlapping_midi,
            ..rig.preferences().clone()
        };
        rig.set_preferences(preferences).unwrap();
        let [first, second] = [0, BAR].map(|start| {
            let add = rig.edit(|e| e.add_midi_clip(track, start, BAR, ""));
            add.unwrap()
        });
        let record = |rig: &mut Rig, bars: &[bool]| {
            rig.seek(0);
            rig.record().unwrap();
            for is_played in bars {
                rig.play_for(BEAT_TIME);
                match is_played {
                    true => drop(tap(rig, 60, BEAT_TIME)),
                    false => drop(rig.play_for(BEAT_TIME)),
                }
                rig.play_for(2 * BEAT_TIME);
            }
            rig.stop();
            recorded(rig)
        };
        for (bars, with_takes) in [
            ([false, true], &[second][..]),
            ([true, false], &[first]),
            ([true, true], &[first, second]),
            ([false, false], &[]),
        ] {
            let expected = match overlapping_midi {
                // The region at the beginning grows, and has all of it.
                OverlappingMidi::Merge if !with_takes.is_empty() => &[first],
                _ => with_takes,
            };
            let told = record(&mut rig, &bars);
            assert_eq!(told, expected, "{overlapping_midi:?}, {bars:?}");
        }
        // Something is undone before anybody was told of the recording.
        for is_recording_undone in [false, true] {
            rig.seek(0);
            rig.record().unwrap();
            tap(&mut rig, 60, BEAT_TIME);
            rig.stop();
            if !is_recording_undone {
                rig.edit(|e| e.add_marker(0, "Chorus")).unwrap();
            }
            let undone = rig.undo(UndoScope::Edits).unwrap();
            assert_eq!(undone == "Record", is_recording_undone, "{undone}");
            let expected = if is_recording_undone {
                &[][..]
            } else {
                &[first]
            };
            assert_eq!(recorded(&mut rig), expected, "{overlapping_midi:?}");
        }
        rig.edit(|e| e.delete_clips(&[first, second])).unwrap();
        rig.record().unwrap();
        tap(&mut rig, 60, BEAT_TIME);
        rig.stop();
        let new = only_clip(&rig, track).id;
        assert_eq!(recorded(&mut rig), [new], "a new one");
    }
}

#[test]
fn autopunch_keeps_both_microphones_on_the_same_sample() {
    let (mut singer, old) = sung(OverlappingAudio::NewRegion);
    let room = singer.add_room();
    let steps = singer.rig.history().len();
    let range = (BEAT, 3 * BEAT);
    singer.rig.set_punch(Some(range), true).unwrap();
    singer.rig.seek(0);
    let before = singer.heard.len();
    singer.rig.record().unwrap();
    singer.listen(BEAT_TIME / 2);
    assert!(singer.rig.recording().is_empty());
    singer.sing(BAR_TIME, 0.25);
    assert!(singer.rig.transport().recording);
    singer.rig.stop();
    assert_eq!(singer.rig.recording().len(), 2);
    for preview in singer.rig.recording() {
        assert_eq!((preview.start, preview.end), range);
    }
    singer.wait();

    let clips = singer.clips();
    assert_eq!(clips.len(), 2);
    let other = only_clip(&singer.rig, room);
    let heard = &singer.heard[before + frames(range.0)..before + frames(range.1)];
    for (clip, gain) in [(&clips[1], 1.0), (&other, 0.5)] {
        assert_eq!((clip.start, clip.end()), range);
        let length = singer.samples(clip).len();
        assert!(length.abs_diff(heard.len() + 2 * 960) <= 1, "{length}");
        let kept = singer.sound_at(clip, clip.start);
        assert!(kept.len().abs_diff(heard.len() + 960) <= 1);
        let mut pairs = kept[..heard.len()].iter().zip(heard);
        assert!(pairs.all(|(&a, &b)| a == b * gain));
    }
    assert_eq!(singer.rig.history().len(), steps + 1);
    singer.rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(singer.clips(), [old]);
    assert_eq!(singer.rig.project().clips_on(room).count(), 0);
}

#[test]
fn autopunch_can_begin_or_end_inside_the_range() {
    for inside in [true, false] {
        let mut singer = Singer::new();
        let start = if inside { 2 * BEAT } else { 0 };
        singer.rig.seek(start);
        singer.rig.set_punch(Some((BEAT, 3 * BEAT)), true).unwrap();
        singer.rig.record().unwrap();
        singer.sing(BAR_TIME + 2 * BEAT_TIME, 0.3);
        let stopped = singer.rig.playhead().round() as Ticks;
        singer.rig.stop();
        singer.wait();
        let clip = only_clip(&singer.rig, singer.track);
        assert_eq!(clip.start, start.max(BEAT));
        assert!(near(clip.end(), stopped.min(3 * BEAT)));
    }
}

#[test]
fn autopunch_keeps_a_short_pass_only_if_it_reached_the_end() {
    for complete in [true, false] {
        let mut singer = Singer::new();
        let range = (BEAT, 3 * BEAT);
        singer.rig.set_cycle(Some((0, BAR)), true);
        singer.rig.set_punch(Some(range), true).unwrap();
        singer.rig.record().unwrap();
        singer.listen(BAR_TIME);
        singer.sing(BAR_TIME, 0.1);
        singer.sing(BAR_TIME, 0.2);
        let last = if complete {
            BAR_TIME - BEAT_TIME / 2
        } else {
            BAR_TIME / 2
        };
        singer.sing(last, 0.3);
        if complete {
            support::wait_for_message([&mut singer.rig], "the third waveform", |[rig]| {
                let preview = &rig.recording()[0];
                preview.first_frame > 99_000
            });
            let preview = &singer.rig.recording()[0];
            assert_eq!((preview.start, preview.end), range);
            let previous = preview.previous.unwrap();
            assert_eq!((previous.start, previous.end), range);
            assert!(previous.first_frame.abs_diff(51_840) <= 2);
            assert!(preview.first_frame.abs_diff(102_720) <= 3);
        }
        singer.rig.stop();
        singer.wait();
        let clip = only_clip(&singer.rig, singer.track);
        assert_eq!((clip.start, clip.end()), range);
        let folder = singer.rig.project().takes_of(&clip).unwrap().clone();
        assert_eq!(folder.takes.len(), if complete { 3 } else { 2 });
        let last = Choice::Take(folder.takes.last().unwrap().id);
        assert_eq!(clip.chosen.unwrap().choice, last);
        for (pass, take) in folder.takes.iter().enumerate() {
            let choice = Choice::Take(take.id);
            singer.rig.edit(|e| e.choose_take(clip.id, choice)).unwrap();
            let span = singer.rig.project().audio_spans(singer.track).remove(0);
            let heard = &singer.heard[(pass + 1) * frames(BAR) + frames(BEAT)..];
            let file = singer.file(span.file);
            let kept = &file[span.first_frame as usize..];
            assert_eq!(support::difference(&kept[..48_000], &heard[..48_000]), 0.0);
        }
    }
}

#[test]
fn undo_just_after_stopping_before_the_punch_undoes_the_previous_edit() {
    let mut singer = Singer::new();
    singer.rig.set_punch(Some((BAR, 2 * BAR)), true).unwrap();
    singer.rig.record().unwrap();
    singer.rig.stop();
    singer.rig.undo(UndoScope::Edits).unwrap();
    assert!(singer.rig.project().track(singer.track).is_none());
}

#[test]
fn ending_before_the_punch_leaves_nothing_and_says_so_once() {
    let notice = "Nothing was recorded, because playback did not reach the punch range.";
    let (mut rig, _) = pianist();
    rig.set_punch(Some((BAR, 2 * BAR)), true).unwrap();
    rig.record().unwrap();
    rig.play_for(BAR_TIME);
    tap(&mut rig, 60, BEAT_TIME);
    rig.stop();
    rig.tick();
    assert_eq!(rig.notices(), [notice]);
    assert_eq!(unfinished(&rig), (0, 0));
    assert_eq!(rig.project().clips().count(), 0);

    for how in ["stop", "space", "record", "seek", "seek at once", "cancel"] {
        let (mut singer, keys) = duet();
        singer.add_room();
        singer.rig.arm_track(keys, true);
        let steps = singer.rig.history().len();
        let tracks = singer.rig.project().tracks_in_order().len();
        singer.rig.set_punch(Some((BAR, 2 * BAR)), true).unwrap();
        singer.rig.record().unwrap();
        if how != "seek at once" {
            singer.listen(BAR_TIME);
            verse(&mut singer, 60);
            singer.listen(3 * BEAT_TIME - TICK);
        }
        assert!(singer.rig.recording().is_empty());
        match how {
            "stop" => singer.rig.stop(),
            "space" => singer.rig.play_or_stop(),
            "record" => singer.rig.record().unwrap(),
            // Even the first buffer can already be at the destination.
            "seek" | "seek at once" => singer.rig.seek(BAR + BEAT),
            _ => singer.rig.cancel_recording(),
        }
        assert!(singer.rig.recording().is_empty());
        assert!(!singer.rig.has_pending_recording());
        singer.wait();
        let folder = singer.rig.song().join("unfinished");
        singer.rig.until("the files are gone", |_| {
            std::fs::read_dir(&folder).unwrap().next().is_none()
        });
        assert_eq!(unfinished(&singer.rig), (0, 0));
        assert_eq!(singer.rig.project().tracks_in_order().len(), tracks);
        assert_eq!(singer.rig.project().clips().count(), 0);
        assert_eq!(singer.rig.history().len(), steps);
        let notices = singer.rig.notices();
        if how == "cancel" {
            assert!(notices.is_empty());
        } else {
            assert_eq!(notices, [notice], "{how}");
        }
    }
}

#[test]
fn a_punch_waits_even_if_the_music_behind_it_is_still_heard_at_r() {
    let notice = "Nothing was recorded, because playback did not reach the punch range.";
    for playing in [false, true] {
        let (mut rig, _) = pianist();
        rig.set_punch(Some((BAR, 2 * BAR)), true).unwrap();
        rig.play_from(3 * BAR);
        rig.play_for(BEAT_TIME);
        if !playing {
            rig.stop();
        }
        rig.seek(0);
        rig.record().unwrap();
        rig.play_for(BEAT_TIME);
        assert!(rig.recording().is_empty(), "{playing}");
        rig.stop();
        rig.tick();
        assert_eq!(rig.notices(), [notice], "{playing}");
    }
}

#[test]
fn punching_in_and_out_while_playing() {
    let mut singer = Singer::new();
    singer.rig.play();
    singer.listen(BAR_TIME + Duration::from_millis(330));
    singer.rig.record().unwrap();
    let from = singer.rig.playhead().round() as Ticks;
    singer.sing(BAR_TIME, 0.3);
    let until = singer.rig.playhead().round() as Ticks;
    singer.rig.record().unwrap();
    assert!(singer.rig.transport().playing && !singer.rig.transport().recording);
    singer.sing(BEAT_TIME, 0.5);
    singer.wait();
    let clip = &singer.clips()[0];
    // The take begins with the next buffer.
    assert!(
        (from..from + 600).contains(&clip.start),
        "{} {from}",
        clip.start
    );
    assert!(near(clip.end(), until));
    let recorded = singer.sound_at(clip, clip.start);
    let end = frames(clip.length);
    let from = frames(clip.start);
    assert_eq!(recorded[..end - 1], singer.heard[from..from + end - 1]);
}

#[test]
fn a_take_is_thrown_away_at_any_time() {
    let mut singer = Singer::new();
    singer.rig.record().unwrap();
    singer.listen(BAR_TIME + BEAT_TIME);
    assert_eq!(singer.rig.undo(UndoScope::Edits).unwrap(), "Record");
    assert!(singer.rig.recording().is_empty());
    singer.listen(Duration::from_millis(50));
    let folder = singer.rig.song().join("unfinished");
    let count = |folder: &PathBuf| std::fs::read_dir(folder).map_or(0, Iterator::count);
    // Who did not mean it finds it there.
    let discarded = folder.join("discarded");
    (singer.rig).until("the file is put away", |_| {
        count(&discarded) == 2 && count(&folder) == 1
    });
    assert!(singer.clips().is_empty());

    // Nothing but the count-in was recorded.
    for is_stopped in [false, true] {
        singer.rig.record().unwrap();
        singer.listen(BEAT_TIME);
        match is_stopped {
            true => singer.rig.stop(),
            false => singer.rig.cancel_recording(),
        }
        singer.wait();
        (singer.rig).until("the file is gone", |_| count(&folder) == 1);
        assert_eq!(count(&discarded), 2);
        assert!(singer.clips().is_empty());
    }
    singer.rig.open();
    assert!(singer.rig.interrupted_recordings().is_empty());
}

#[test]
fn a_take_that_is_undone_at_once_can_be_done_again() {
    let mut singer = Singer::new();
    let record = |singer: &mut Singer, voice| {
        singer.rig.record().unwrap();
        singer.sing(BAR_TIME + BEAT_TIME, voice);
        singer.rig.stop();
    };
    record(&mut singer, 0.1);
    // The file is not complete yet.
    assert_eq!(singer.rig.undo(UndoScope::Edits).unwrap(), "Record");
    assert!(singer.rig.recording().is_empty());
    singer.wait();
    (singer.rig).until("it is there, and undone", |s| {
        s.editor().redo_label(UndoScope::Edits).is_some()
    });
    assert!(singer.clips().is_empty());
    assert_eq!(singer.rig.redo(UndoScope::Edits).unwrap(), "Record");
    assert_eq!(singer.clips().len(), 1);
    singer.rig.undo(UndoScope::Edits).unwrap();

    // Changed my mind twice.
    singer.rig.seek(0);
    record(&mut singer, 0.2);
    singer.rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(singer.rig.redo(UndoScope::Edits).unwrap(), "Record");
    assert!(!singer.rig.recording().is_empty());
    singer.wait();
    assert_eq!(singer.clips().len(), 1);

    // The second step back is the one before. The take has to be in the project first, so that
    // both can be done again.
    singer.rig.seek(0);
    record(&mut singer, 0.3);
    assert_eq!(singer.rig.undo(UndoScope::Edits).unwrap(), "Record");
    let early = singer.rig.undo(UndoScope::Edits).unwrap_err().to_string();
    assert!(early.contains("still being written"), "{early}");
    assert_eq!(singer.clips().len(), 1);
    singer.wait();
    (singer.rig).until("it is there, and undone", |s| {
        s.editor().redo_label(UndoScope::Edits).is_some()
    });
    assert_eq!(singer.rig.undo(UndoScope::Edits).unwrap(), "Record");
    assert!(singer.clips().is_empty());
    for _ in 0..2 {
        assert_eq!(singer.rig.redo(UndoScope::Edits).unwrap(), "Record");
    }
    let discarded = singer.rig.song().join("unfinished/discarded");
    assert!(!discarded.exists(), "a take was put away");

    // Recording does not wait for what is undone.
    singer.rig.seek(0);
    record(&mut singer, 0.4);
    singer.rig.undo(UndoScope::Edits).unwrap();
    singer.rig.record().unwrap();
}

#[test]
fn a_microphone_that_starts_late_loses_only_what_it_has_missed() {
    for late in [100, 600, 1_500, 3_000] {
        let mut singer = Singer::new();
        let preferences = Preferences {
            count_in_bars: 0,
            ..Preferences::default()
        };
        singer.rig.set_preferences(preferences).unwrap();
        singer.rig.record().unwrap();
        singer.rig.play_for(Duration::from_millis(late));
        let from = singer.rig.playhead().round() as Ticks;
        singer.sing(2 * BEAT_TIME, 0.2);
        let until = singer.rig.playhead().round() as Ticks;
        singer.rig.stop();
        singer.wait();
        let clips = singer.clips();
        let [clip] = &clips[..] else {
            panic!("{late} ms: {clips:?} {:?}", singer.rig.notices());
        };
        assert!((clip.start - from).abs() < 400, "{late} ms: {clip:?}");
        assert!(near(clip.end(), until), "{late} ms: {clip:?}");
        assert!(singer.sound_at(clip, clip.start)[0] > 0.1);
    }
}

#[test]
fn a_microphone_that_says_nothing_is_noticed_while_recording() {
    let mut singer = Singer::new();
    singer.rig.record().unwrap();
    singer.rig.play_for(BAR_TIME / 2);
    assert_eq!(singer.rig.notices(), [""; 0], "it may still come");
    singer.rig.play_for(BAR_TIME);
    let notices = singer.rig.notices();
    assert!(notices[0].contains("Nothing comes from the input"));
    let preview = &singer.rig.recording()[0];
    assert_eq!(preview.start, preview.end, "nothing grows");
    singer.rig.stop();
    singer.wait();
    assert_eq!(singer.rig.notices().len(), 1, "once is enough");

    // So short that there was no time for it.
    let preferences = Preferences {
        count_in_bars: 0,
        ..Preferences::default()
    };
    singer.rig.set_preferences(preferences).unwrap();
    singer.rig.seek(0);
    singer.rig.record().unwrap();
    singer.rig.play_for(BEAT_TIME);
    singer.rig.stop();
    // Time goes on, also without samples.
    singer.rig.let_pass(Duration::from_millis(50));
    singer.microphone.feed(&[], singer.rig.host_time());
    (singer.rig).until("it is over", |session| session.recording().is_empty());
    assert_eq!(singer.rig.notices().len(), 2);
    assert!(singer.clips().is_empty());
}

#[test]
fn an_unplugged_microphone_ends_the_take_and_keeps_it() {
    let mut singer = Singer::new();
    singer.rig.record().unwrap();
    singer.sing(BAR_TIME + 2 * BEAT_TIME, 0.2);
    singer.microphone.disconnect();
    let track = singer.track;
    singer.rig.until("the take is there", |session| {
        session.project().clips_on(track).count() == 1
    });
    assert!(!singer.rig.transport().recording);
    let notices = singer.rig.notices().join("\n");
    assert_eq!(
        notices,
        "The input was disconnected. What was recorded until then is in the project."
    );
    let clip = &singer.clips()[0];
    assert!(clip.start == 0 && (clip.end() - 2 * BEAT).abs() < 1_000);
    assert!(singer.rig.record().is_err(), "until there is one again");
    let _microphone = singer.rig.use_offline_input(1);
    singer.rig.record().unwrap();
}

#[test]
fn what_others_do_meanwhile_does_not_move_the_take() {
    let mut singer = Singer::new();
    singer.rig.seek(BAR);
    singer.rig.record().unwrap();
    singer.listen(BAR_TIME);
    singer.sing(2 * BEAT_TIME, 0.2);
    let track = singer.track;
    singer
        .rig
        .edit(|e| {
            e.set_bpm(moss_project_model::Bpm::new(60.0).unwrap())?;
            e.delete_tracks(&[track])
        })
        .unwrap();
    singer.sing(2 * BEAT_TIME, 0.2);
    let heard = singer.heard[96_000..][..90_000].to_vec();
    singer.rig.stop();
    singer.wait();
    let found = singer.rig.project().tracks_in_order()[0].clone();
    assert_eq!(
        (found.name.as_str(), found.kind),
        ("Voice", TrackKind::Audio)
    );
    let spans = singer.rig.project().audio_spans(found.id);
    // As long as it lasts, at half the tempo.
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].start, BAR);
    assert!((spans[0].end - BAR - BAR / 2).abs() < 600, "{spans:?}");
    let clip = singer.rig.project().clip(spans[0].clip).unwrap();
    let samples = &singer.samples(clip)[spans[0].first_frame as usize..][..90_000];
    assert_eq!(support::difference(samples, &heard), 0.0);
}

#[test]
fn closing_keeps_what_was_sung() {
    let mut singer = Singer::new();
    singer.rig.record().unwrap();
    singer.sing(BAR_TIME + 2 * BEAT_TIME, 0.2);
    singer.rig.open();
    let clip = &singer.clips()[0];
    assert!((clip.length - 2 * BEAT).abs() < 1_000, "{clip:?}");
    assert!(singer.rig.interrupted_recordings().is_empty());
}

/// A project with the files that a crash after three beats leaves behind, and the
/// region that would have been there.
fn after_a_crash(cycle: Option<(Ticks, Ticks)>) -> (Singer, PathBuf, Vec<Clip>) {
    let mut singer = Singer::new();
    singer.rig.set_cycle(cycle, cycle.is_some());
    singer.rig.record().unwrap();
    singer.sing(BAR_TIME + 3 * BEAT_TIME, 0.2);
    let (unfinished, clips) = crash(&mut singer, 96_000 + 71_500);
    (singer, unfinished, clips)
}

/// The project as it is after a crash when so many frames have been recorded. Returns the
/// folder with the files that are left, and the regions that would have been there.
fn crash(singer: &mut Singer, frames: usize) -> (PathBuf, Vec<Clip>) {
    let unfinished = singer.rig.song().join("unfinished");
    support::wait_for_message([&mut singer.rig], "all is written", |[session]| {
        if frames == 0 {
            // The leading fade is on disk, but there is no preview yet.
            let files = std::fs::read_dir(&unfinished).unwrap();
            return files.flatten().any(|file| {
                file.path().extension().is_some_and(|ext| ext == "caf")
                    && file.metadata().unwrap().len() > 68
            });
        }
        let peaks = session.recording().first().and_then(|r| r.peaks.as_ref());
        peaks.is_some_and(|peaks| peaks.frames() >= frames)
    });
    let copy = singer.rig.folder().join("crashed");
    std::fs::create_dir(&copy).unwrap();
    let mut files = 0;
    for file in std::fs::read_dir(&unfinished).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), copy.join(file.file_name())).unwrap();
        files += 1;
    }
    assert_eq!(files, 2);
    singer.rig.stop();
    singer.wait();
    let clips = singer.clips();
    if frames > 0 {
        assert_eq!(std::fs::read_dir(&unfinished).unwrap().count(), 0);
        singer.rig.undo(UndoScope::Edits).unwrap();
    }
    singer.rig.close();
    for file in std::fs::read_dir(&copy).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), unfinished.join(file.file_name())).unwrap();
    }
    singer.rig.open();
    (unfinished, clips)
}

#[test]
fn autopunch_recovers_only_what_was_sung_inside_the_range() {
    for beats in [1, 2, 4] {
        let mut singer = Singer::new();
        singer.rig.set_punch(Some((BEAT, 3 * BEAT)), true).unwrap();
        if beats == 4 {
            singer.rig.set_cycle(Some((0, 2 * BEAT)), true);
        }
        singer.rig.record().unwrap();
        if beats == 1 {
            singer.listen(BAR_TIME + BEAT_TIME - TICK);
            let (_, clips) = crash(&mut singer, 0);
            assert!(clips.is_empty());
            assert!(singer.rig.interrupted_recordings().is_empty());
            assert_eq!(unfinished(&singer.rig), (0, 2));
            continue;
        }
        singer.sing(BAR_TIME + BEAT_TIME, 0.25);
        if beats == 4 {
            singer.rig.toggle_cycle();
        }
        singer.sing((beats - 1) * BEAT_TIME, 0.25);
        let from = frames(BAR + BEAT);
        let written = (singer.heard.len() - from + 960).min(48_000 + 2 * 960);
        let (_, expected) = crash(&mut singer, written - 1);
        if beats == 4 {
            assert_eq!(expected[0].end(), 3 * BEAT);
        }
        let [found] = singer.rig.interrupted_recordings() else {
            panic!("missing punch")
        };
        let seconds = if beats == 2 { 0.5 } else { 1.0 };
        assert!((found.seconds - seconds).abs() < 0.01);
        let path = found.path.clone();
        singer.rig.recover_recording(&path).unwrap();
        singer
            .rig
            .until("the punch is recovered", |s| !s.has_pending_recording());
        let clip = only_clip(&singer.rig, singer.track);
        assert_eq!(clip.start, BEAT);
        if beats == 2 {
            assert!(near(clip.end(), expected[0].end()));
        } else {
            assert_eq!(clip.end(), 3 * BEAT);
        }
        let kept = singer.sound_at(&clip, BEAT);
        let count = frames(clip.length) - 1;
        assert_eq!(kept[..count], singer.heard[from..from + count]);
    }
}

#[test]
fn a_recording_that_a_crash_has_interrupted_is_offered_and_recovered() {
    let (mut singer, unfinished, expected) = after_a_crash(Some((BAR, 3 * BAR)));
    let [found] = singer.rig.interrupted_recordings() else {
        panic!("not found")
    };
    let found = found.clone();
    assert_eq!(found.track, "Voice");
    assert!((found.seconds - 1.5).abs() < 0.1, "{found:?}");
    assert!(found.when.elapsed().unwrap() < Duration::from_secs(60));
    assert!(!singer.rig.has_pending_recording());
    singer.rig.recover_recording(&found.path).unwrap();
    // Close can run before the first tick after Recover.
    assert!(singer.rig.has_pending_recording());
    assert!(singer.rig.interrupted_recordings().is_empty());
    let track = singer.track;
    singer.rig.until("it is recovered", |session| {
        session.project().clips_on(track).count() == 1
    });
    assert!(!singer.rig.has_pending_recording());
    let clip = &singer.clips()[0];
    assert_eq!(clip.start, expected[0].start);
    let recorded = (BAR + 3 * BEAT - 1_000)..=expected[0].end();
    assert!(recorded.contains(&clip.end()), "{clip:?} {expected:?}");
    let recovered = &singer.sound_at(clip, BAR)[..70_000];
    assert!((peak(recovered) - 0.2).abs() < 0.5 && recovered[100] > 0.1);
    assert_eq!(recovered, &singer.heard[96_000..][..70_000]);
    assert_eq!(std::fs::read_dir(unfinished).unwrap().count(), 0);
    singer.rig.open();
    assert!(singer.rig.interrupted_recordings().is_empty());
}

#[test]
fn a_recovered_recording_does_what_was_chosen_when_it_began() {
    for chosen in OverlappingAudio::ALL {
        let (mut singer, old) = sung(chosen);
        overdub(&mut singer);
        let (files, expected) = crash(&mut singer, 143_000);
        let other = OverlappingAudio::ALL.into_iter().find(|it| *it != chosen);
        singer.rig.set_overlapping_audio(other.unwrap());
        assert_eq!(singer.clips(), std::slice::from_ref(&old));
        let found = singer.rig.interrupted_recordings()[0].path.clone();
        assert_eq!(found.parent(), Some(&*files));
        singer.rig.recover_recording(&found).unwrap();
        (singer.rig).until("it is recovered", |session| {
            !session.has_pending_recording()
        });
        let clips = singer.clips();
        let places = |clips: &[Clip]| -> Vec<_> {
            let clips = clips.iter().map(|c| (c.start, c.chosen.is_some()));
            clips.collect()
        };
        assert_eq!(places(&clips), places(&expected), "{chosen:?}");
        assert!(clips.last().unwrap().end() > old.end() + BAR / 2);
        assert_eq!(
            clips.len(),
            if chosen == OverlappingAudio::NewRegion {
                2
            } else {
                1
            }
        );
    }
}

#[test]
fn an_interrupted_recording_that_nobody_wants_is_not_offered_again() {
    let (mut singer, unfinished, _) = after_a_crash(None);
    let path = singer.rig.interrupted_recordings()[0].path.clone();
    singer.rig.discard_recording(&path).unwrap();
    assert!(singer.rig.interrupted_recordings().is_empty());
    assert!(singer.rig.discard_recording(&path).is_err());
    assert!(singer.rig.recover_recording(&path).is_err());
    singer.rig.open();
    assert!(singer.rig.interrupted_recordings().is_empty());
    let kept = std::fs::read_dir(unfinished.join("discarded")).unwrap();
    assert_eq!(kept.count(), 2);
}

#[test]
fn the_level_is_shown_before_recording() {
    let mut singer = Singer::new();
    singer.rig.disarm_tracks();
    singer.rig.test_input(true).unwrap();
    singer.sing(Duration::from_millis(50), -0.5);
    assert_eq!(singer.rig.input_levels(), [0.5]);
    assert_eq!(singer.rig.input_levels(), [0.0]);
    singer.rig.test_input(false).unwrap();
    let mut nobody = Rig::new("Anna");
    assert!(nobody.input_levels().is_empty());
    assert!(nobody.test_input(true).is_err());
}

#[test]
fn the_delay_of_the_settings_moves_a_recording() {
    let mut singer = Singer::new();
    let preferences = Preferences {
        recording_delay: 480,
        ..Preferences::default()
    };
    singer.rig.set_preferences(preferences).unwrap();
    singer.rig.record().unwrap();
    singer.listen(BAR_TIME + BAR_TIME);
    singer.rig.stop();
    singer.wait();
    let clip = &singer.clips()[0];
    assert_eq!(clip.start, 0);
    // What was heard before the first beat is now on it.
    let recorded = &singer.sound_at(clip, 0)[..80_000];
    let heard = &singer.heard[96_000 - 480..][..80_000];
    assert_eq!(support::difference(recorded, heard), 0.0);
}

#[test]
fn samples_that_are_no_numbers_do_not_end_a_take() {
    let mut singer = Singer::new();
    singer.rig.record().unwrap();
    singer.sing(BAR_TIME + BEAT_TIME, 0.2);
    singer.sing(Duration::from_millis(50), f32::NAN);
    singer.sing(BEAT_TIME, 0.2);
    singer.rig.stop();
    singer.wait();
    let clip = &singer.clips()[0];
    assert!((clip.length - 2 * BEAT - BEAT / 10).abs() < 1_000);
    let samples = singer.sound_at(clip, 0);
    assert_eq!(samples[24_000 + 1_200], 0.0);
    assert!(samples[24_000 + 12_000] > 0.1);
}

#[cfg(unix)]
#[test]
fn a_recording_is_not_lost_when_the_disk_refuses_it() {
    let (mut singer, keys) = duet();
    let files = singer.rig.song().join("files");
    let allow_writing = |is_allowed: bool| {
        use std::os::unix::fs::PermissionsExt;
        let mode = if is_allowed { 0o755 } else { 0o555 };
        std::fs::set_permissions(&files, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    singer.rig.record().unwrap();
    singer.listen(BAR_TIME);
    verse(&mut singer, 62);
    allow_writing(false);
    singer.rig.stop();
    singer.wait();
    allow_writing(true);
    assert!(singer.clips().is_empty());
    assert_eq!(played(&singer.rig, keys)[0].2, 62);
    let notices = singer.rig.notices().join("\n");
    assert!(
        notices.contains("kept as an interrupted recording"),
        "{notices}"
    );
    let [kept] = singer.rig.interrupted_recordings() else {
        panic!("it is lost")
    };
    let path = kept.path.clone();
    singer.rig.recover_recording(&path).unwrap();
    let track = singer.track;
    singer.rig.until("it is recovered", |session| {
        session.project().clips_on(track).count() == 1
    });
    assert!(singer.rig.recover_recording(&path).is_err());
}

#[test]
fn a_file_whose_note_is_lost_goes_to_the_beginning() {
    let (mut singer, unfinished, _) = after_a_crash(None);
    singer.rig.close();
    for file in std::fs::read_dir(&unfinished).unwrap() {
        let path = file.unwrap().path();
        if path.extension().unwrap() == "txt" {
            std::fs::write(path, "nonsense").unwrap();
        }
    }
    std::fs::write(unfinished.join("broken.caf"), "caff").unwrap();
    singer.rig.open();
    let [found] = singer.rig.interrupted_recordings() else {
        panic!("not one")
    };
    // With its count-in, because nobody knows about it.
    assert!((found.seconds - 3.5).abs() < 0.1, "{found:?}");
    let path = found.path.clone();
    singer.rig.recover_recording(&path).unwrap();
    singer.rig.until("it is recovered", |session| {
        session.project().tracks_in_order().len() == 2
    });
    let tracks = singer.rig.project().tracks_in_order();
    let new = tracks.iter().find(|track| track.id != singer.track);
    let new = new.unwrap();
    let clips = clips(&singer.rig, new.id);
    assert_eq!((new.name.as_str(), clips[0].start), ("Recovered", 0));
}

#[test]
fn what_was_edited_right_before_is_recorded_with() {
    // Without a tick in between: the engine has to know it, because it hears of
    // nothing else during the recording.
    let (mut rig, track) = pianist();
    rig.edit(|e| e.set_bpm(moss_project_model::Bpm::new(60.0).unwrap()))
        .unwrap();
    rig.record().unwrap();
    // Four beats of count-in and one more.
    rig.play_for(5 * 2 * BEAT_TIME);
    let (start, _) = tap(&mut rig, 60, BEAT_TIME);
    assert!((start - BEAT).abs() < 600, "{start}");
    rig.stop();
    assert_eq!(played(&rig, track).len(), 1);
}

#[test]
fn another_microphone_cannot_be_chosen_while_recording() {
    let mut singer = Singer::new();
    singer.rig.record().unwrap();
    let other = Preferences {
        input: Some("another".into()),
        ..Preferences::default()
    };
    assert!(singer.rig.set_preferences(other.clone()).is_err());
    assert_eq!(singer.rig.preferences().input, None);
    singer.rig.cancel_recording();
    singer.rig.set_preferences(other).unwrap();
}

#[test]
fn a_strip_selection_arms_together_but_skips_foreign_instruments() {
    let (mut rig, keys) = pianist();
    let (pad, _) = rig.add_instrument("Pad");
    let (other, slot) = rig.add_instrument("Ben’s keys");
    let ben = Person {
        id: PersonId::generate(),
        name: "Ben".into(),
        colour: None,
    };
    rig.edit(|e| {
        e.introduce(&ben)?;
        e.hand_over_slot(slot, ben.id)
    })
    .unwrap();
    rig.select_strips(&[keys, pad, other]);
    rig.arm_track(keys, true);
    assert!(rig.track_state(keys).armed && rig.track_state(pad).armed);
    assert!(!rig.track_state(other).armed);
    rig.arm_track_exclusively(pad, true);
    assert_eq!(rig.live_tracks(), &[pad]);
    assert!(!rig.track_state(keys).armed);
    rig.select_strips(&[]);
    rig.arm_track(other, true);
    rig.arm_track_exclusively(other, true);
    assert_eq!(rig.live_tracks(), &[pad]);
    assert!(!rig.track_state(other).armed);
    rig.arm_track(pad, false);
    assert_eq!(rig.live_tracks(), &[keys]);
}

#[test]
fn stop_while_idle_does_not_carry_keys_or_the_pedal_into_a_new_recording() {
    let (mut rig, keys) = pianist();
    let (pad, _) = rig.add_instrument("Pad");
    rig.arm_track(keys, true);
    rig.arm_track(pad, true);
    press(&rig, 48);
    rig.play_live(LiveEvent::Sustain(true));
    rig.play_for(BEAT_TIME);
    rig.stop();
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    release(&rig, 48);
    rig.play_live(LiveEvent::Sustain(false));
    rig.stop();
    assert_eq!(rig.project().clips().len(), 0);
}

#[test]
fn a_closed_sum_records_one_region_on_each_instrument_without_arming() {
    let (mut rig, keys) = pianist();
    let (pad, _) = rig.add_instrument("Pad");
    let sum = rig
        .create_track_stack(
            &[keys, pad],
            moss_project_model::StackKind::Summing,
            "",
            None,
        )
        .unwrap();
    rig.select_track(Some(sum));
    rig.toggle_stack(sum, false, false);
    rig.tick();
    assert_eq!(rig.live_tracks().len(), 2);
    rig.play();
    rig.play_for(BEAT_TIME);
    rig.record().unwrap();
    tap(&mut rig, 57, BEAT_TIME);
    rig.stop();
    for track in [keys, pad] {
        assert_eq!(only_clip(&rig, track).track, track);
        assert_eq!(played(&rig, track)[0].2, 57);
    }
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(rig.project().clips().len(), 0);
    assert!(rig.closed(sum, false));
}

#[test]
fn a_held_key_belongs_to_the_original_layers_at_punch_in() {
    let (mut rig, keys) = pianist();
    let (pad, _) = rig.add_instrument("Pad");
    rig.arm_track(keys, true);
    press(&rig, 48);
    rig.play_live(LiveEvent::Sustain(true));
    rig.arm_track(pad, true);
    rig.play();
    rig.play_for(BEAT_TIME);
    rig.record().unwrap();
    rig.arm_track(keys, false);
    rig.select_track(None);
    assert_eq!(rig.live_tracks().len(), 2);
    rig.play_for(BEAT_TIME);
    release(&rig, 48);
    rig.play_live(LiveEvent::Sustain(false));
    tap(&mut rig, 53, BEAT_TIME);
    rig.record().unwrap();
    assert_eq!(rig.live_tracks(), &[pad]);
    assert_eq!(
        played(&rig, keys).iter().map(|n| n.2).collect::<Vec<_>>(),
        [48, 53]
    );
    assert_eq!(
        played(&rig, pad).iter().map(|n| n.2).collect::<Vec<_>>(),
        [53]
    );
    assert!(
        rig.project()
            .performance(keys)
            .controls
            .iter()
            .any(|m| m.amount == 1.)
    );
    assert!(rig.project().performance(pad).controls.is_empty());
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(rig.project().clips().len(), 0);
}

#[test]
fn recording_over_two_aliases_writes_each_note_once_and_undo_restores_the_alias() {
    let (mut rig, keys) = pianist();
    let (pad, _) = rig.add_instrument("Pad");
    rig.edit(|e| {
        let clip = e.add_midi_clip(keys, 0, BAR, "Verse")?;
        let target = moss_project_model::ClipTarget {
            clip,
            track: pad,
            start: 0,
        };
        e.copy_clips(&[target], true)
    })
    .unwrap();
    let source = only_clip(&rig, keys).source;
    assert_eq!(only_clip(&rig, pad).source, source);
    for track in [keys, pad] {
        rig.arm_track(track, true);
    }
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME);
    tap(&mut rig, 60, BEAT_TIME);
    rig.stop();
    assert_ne!(only_clip(&rig, keys).source, only_clip(&rig, pad).source);
    for track in [keys, pad] {
        assert_eq!(played(&rig, track).len(), 1);
    }
    rig.undo(UndoScope::Edits).unwrap();
    for track in [keys, pad] {
        assert_eq!(only_clip(&rig, track).source, source);
        assert!(played(&rig, track).is_empty());
    }
}

#[test]
fn one_crashed_layer_does_not_silence_the_other_or_lose_notes() {
    let (mut rig, keys) = pianist();
    rig.play_for(BEAT_TIME);
    let (pad, _) = rig.add_instrument("Pad");
    rig.play_for(BEAT_TIME);
    rig.arm_track(keys, true);
    rig.arm_track(pad, true);
    rig.record().unwrap();
    rig.play_for(BAR_TIME);
    rig.plugin().crash();
    rig.play_for(5 * TICK);
    tap(&mut rig, 65, BEAT_TIME);
    assert!(rig.take_track_levels(keys)[0] > 0.);
    assert_eq!(rig.take_track_levels(pad), [0.; 2]);
    rig.stop();
    assert_eq!(played(&rig, keys), played(&rig, pad));
    assert_eq!(played(&rig, pad)[0].2, 65);
}

#[test]
fn instruments_and_audio_inputs_can_be_armed_independently() {
    let (mut rig, track) = pianist();
    assert!(!rig.track_state(track).armed);
    assert_eq!(rig.live_track(), Some(track));
    let (other, _) = rig.add_instrument("Organ");
    rig.arm_track(other, true);
    assert_eq!(rig.live_track(), Some(other));
    rig.arm_track(track, true);
    assert!(rig.track_state(track).armed && rig.track_state(other).armed);
    assert_eq!(rig.live_tracks().len(), 2);
    rig.arm_track(other, false);
    assert!(rig.track_state(track).armed && !rig.track_state(other).armed);
    assert_eq!(rig.take_input_level(track), None);
    let voice = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let voice = voice.unwrap();
    rig.arm_track(voice, true);
    assert!(rig.track_state(voice).armed);
    rig.select_track(Some(voice));
    assert_eq!(rig.live_track(), Some(track));
    // No input. Do not start a partial pass or leave a recovery log.
    assert!(rig.record().is_err());
    assert!(rig.recording().is_empty());
    let _input = rig.use_offline_input(1);
    rig.record().unwrap();
    assert_eq!(rig.recording().len(), 2);
    rig.cancel_recording();
    rig.disarm_tracks();
    assert_eq!(rig.live_track(), None);
    rig.select_track(Some(track));
    rig.record().unwrap();
    assert_eq!(rig.recording()[0].track, track);
}

/// The disk can need more than a second for the file of a voice.
#[test]
fn closing_right_after_stop_waits_for_a_slow_disk() {
    let mut singer = Singer::new();
    singer.rig.record().unwrap();
    singer.listen(BAR_TIME + BEAT_TIME);
    let files = hold(&singer.rig.song().join("files"));
    let disk = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(2));
        drop(files);
    });
    singer.rig.stop();
    singer.rig.close();
    disk.join().unwrap();
    singer.rig.open();
    assert_eq!(singer.clips().len(), 1);
    assert!(singer.rig.interrupted_recordings().is_empty());
}

#[test]
fn a_copy_takes_interrupted_recordings_along() {
    let (mut singer, unfinished, _) = after_a_crash(None);
    let count = || std::fs::read_dir(&unfinished).unwrap().count();
    let copy = singer.rig.folder().join("Copy.moss");
    singer.rig.save_as(&copy).unwrap();
    assert_eq!(count(), 2, "the old project keeps its own");
    let [found] = singer.rig.interrupted_recordings() else {
        panic!("it is gone");
    };
    let path = found.path.clone();
    assert!(path.starts_with(&copy), "{path:?}");

    singer.rig.recover_recording(&path).unwrap();
    let third = singer.rig.folder().join("Third.moss");
    // It is on its way into the folder of this project.
    let error = singer.rig.save_as(&third).unwrap_err().to_string();
    assert!(error.contains("Try again"), "{error}");
    let track = singer.track;
    singer.rig.until("it is recovered", |session| {
        session.project().clips_on(track).count() == 1
    });
    singer.rig.save_as(&third).unwrap();
    let clip = singer.clips()[0].clone();
    let file = singer.rig.project().recording(clip.source).unwrap().file;
    for project in [copy, third] {
        let store = Store::open(project.join("files")).unwrap();
        assert!(
            store.contains(&moss_media_files::Hash(file.0)),
            "{project:?}"
        );
    }
    assert_eq!(count(), 2);
}

// ---- a singer at the keyboard ------------------------------------------------

fn duet() -> (Singer, TrackId) {
    let (rig, keys) = pianist();
    (Singer::on(rig), keys)
}

fn verse(singer: &mut Singer, key: u8) {
    press(&singer.rig, key);
    singer.sing(BEAT_TIME, 0.25);
    release(&singer.rig, key);
}

#[test]
fn notes_and_voice_are_one_edit_even_when_undone_before_the_file_arrives() {
    for early in [false, true] {
        let (mut singer, keys) = duet();
        let before = singer.rig.history().len();
        singer.rig.record().unwrap();
        assert_eq!(singer.rig.recording().len(), 2);
        singer.listen(BAR_TIME);
        verse(&mut singer, 62);
        singer.rig.stop();
        assert_eq!(singer.rig.recording().len(), 2);
        assert_eq!(singer.rig.project().clips().len(), 0);
        if !early {
            singer.wait();
            assert_eq!(singer.rig.history().len(), before + 1);
            assert_eq!(singer.rig.project().clips().len(), 2);
        }
        assert_eq!(singer.rig.undo(UndoScope::Edits).unwrap(), "Record");
        assert!(singer.rig.recording().is_empty());
        if early {
            assert!(singer.rig.can_redo_recording());
            singer.listen(3 * TICK);
            singer.rig.until("the undo reached the log", |s| {
                s.editor().redo_label(UndoScope::Edits) == Some("Record")
            });
        }
        assert_eq!(singer.rig.project().clips().len(), 0);
        assert_eq!(singer.rig.redo(UndoScope::Edits).unwrap(), "Record");
        assert_eq!(singer.clips().len(), 1);
        assert_eq!(played(&singer.rig, keys)[0].2, 62);
    }
}

fn ensemble() -> (Singer, [TrackId; 3], TrackId) {
    let (mut singer, keys) = duet();
    let (pad, _) = singer.rig.add_instrument("Pad");
    let (bass, _) = singer.rig.add_instrument("Bass");
    let room = singer.add_room();
    let tracks = [keys, pad, bass];
    for track in tracks {
        singer.rig.arm_track(track, true);
    }
    (singer, tracks, room)
}

#[test]
fn cycles_merge_raw_notes_on_each_layer_and_keep_each_audio_pass() {
    let (mut singer, tracks, room) = ensemble();
    let rig = &mut singer.rig;
    rig.insert_midi_effect(tracks[1], moss_project_model::MidiEffect::Chord, None)
        .unwrap();
    rig.insert_midi_effect(tracks[2], moss_project_model::MidiEffect::Arpeggiator, None)
        .unwrap();
    let mut preferences = rig.preferences().clone();
    preferences.input_quantize = Some(BEAT);
    rig.set_preferences(preferences).unwrap();
    rig.set_cycle(Some((BAR, 2 * BAR)), true);
    rig.record().unwrap();
    assert_eq!(rig.recording().len(), 5);
    singer.listen(BAR_TIME);
    for key in [60, 64, 67] {
        singer.listen(4 * TICK);
        singer.rig.play_live(LiveEvent::Modulation(0.5));
        verse(&mut singer, key);
        singer.rig.play_live(LiveEvent::Modulation(0.));
        singer.listen(BAR_TIME - BEAT_TIME - 4 * TICK);
    }
    singer.listen(TICK);
    for track in tracks {
        assert!(singer.rig.take_track_levels(track)[0] > 0.);
        let take = singer
            .rig
            .recording()
            .iter()
            .find(|p| p.track == track)
            .unwrap();
        assert_eq!(take.notes.len(), 3);
    }
    singer.rig.stop();
    singer.rig.undo(UndoScope::Edits).unwrap();
    assert!(singer.rig.recording().is_empty());
    singer.rig.redo(UndoScope::Edits).unwrap();
    assert_eq!(singer.rig.recording().len(), 5);
    singer.wait();
    let project = singer.rig.project();
    let mut sources = std::collections::BTreeSet::new();
    for track in tracks {
        let clip = only_clip(&singer.rig, track);
        assert!(sources.insert(clip.source));
        let notes = project.notes(clip.source);
        assert_eq!(
            notes.iter().map(|n| n.key).collect::<Vec<_>>(),
            [60, 64, 67]
        );
        assert!(notes.iter().all(|n| clip.to_timeline(n.start) == BAR));
        assert!(
            project
                .controls(clip.source)
                .iter()
                .any(|m| m.kind == ControlKind::Controller(1) && m.amount == 0.5)
        );
    }
    for track in [singer.track, room] {
        let clip = only_clip(&singer.rig, track);
        assert_eq!(project.takes_of(&clip).unwrap().takes.len(), 3);
    }
    singer.rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(singer.rig.project().clips().len(), 0);
    singer.rig.redo(UndoScope::Edits).unwrap();
    assert_eq!(singer.rig.project().clips().len(), 5);
}

#[test]
fn unplugging_keeps_the_keyboard_and_the_voice_until_then() {
    let (mut singer, keys) = duet();
    singer.rig.record().unwrap();
    singer.listen(BAR_TIME);
    verse(&mut singer, 63);
    singer.microphone.disconnect();
    singer.rig.until("the pass is complete", |s| {
        !s.transport().recording && s.recording().is_empty()
    });
    assert_eq!(played(&singer.rig, keys)[0].2, 63);
    assert_eq!(singer.clips().len(), 1);
    assert!(singer.rig.notices().join(" ").contains("disconnected"));
    singer.rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(singer.rig.project().clips().len(), 0);
}

#[test]
fn deleting_either_track_during_a_duet_keeps_both_parts() {
    for delete_keys in [true, false] {
        let (mut singer, keys) = duet();
        singer.rig.arm_track(keys, true);
        singer.rig.record().unwrap();
        singer.listen(BAR_TIME);
        let deleted = if delete_keys { keys } else { singer.track };
        singer.rig.edit(|e| e.delete_tracks(&[deleted])).unwrap();
        singer.rig.tick();
        assert!(!singer.rig.track_state(deleted).armed);
        verse(&mut singer, 66);
        singer.rig.stop();
        singer.wait();
        let project = singer.rig.project();
        let find = |kind| project.clips().find(|clip| clip.kind == kind).unwrap();
        assert_eq!(project.notes(find(TrackKind::Instrument).source)[0].key, 66);
        assert!(project.recording(find(TrackKind::Audio).source).is_some());
        assert!(project.track(deleted).is_none());
        singer.rig.undo(UndoScope::Edits).unwrap();
        assert_eq!(singer.rig.project().clips().len(), 0);
        assert_eq!(singer.rig.project().track_count(), 1);
    }
}

#[test]
fn an_instrument_that_somebody_takes_over_never_blocks_the_singer() {
    let (mut singer, keys) = duet();
    let slot = singer.rig.project().instrument(keys).unwrap().id;
    let (bass, _) = singer.rig.add_instrument("Bass");
    singer.rig.arm_track(keys, true);
    singer.rig.select_track(Some(bass));
    assert_eq!(singer.rig.live_track(), Some(keys));
    let ben = Person {
        id: PersonId::generate(),
        name: "Ben".into(),
        colour: None,
    };
    singer
        .rig
        .edit(|e| {
            e.introduce(&ben)?;
            e.hand_over_slot(slot, ben.id)
        })
        .unwrap();
    singer.rig.tick();
    assert!(!singer.rig.track_state(keys).armed);
    assert_eq!(singer.rig.live_track(), Some(bass));
    // Its selection is no reason to stop the band either.
    singer.rig.select_track(Some(keys));
    singer.rig.record().unwrap();
    assert_eq!(singer.rig.recording().len(), 1);
    assert_eq!(singer.rig.recording()[0].track, singer.track);
    singer.listen(BAR_TIME);
    verse(&mut singer, 66);
    singer.rig.stop();
    singer.wait();
    assert!(played(&singer.rig, keys).is_empty());
    assert_eq!(singer.clips().len(), 1);
    singer.rig.disarm_tracks();
    assert!(singer.rig.record().unwrap_err().to_string().contains("Ben"));
    assert!(!singer.rig.transport().recording);
}

#[test]
fn a_clicked_note_sounds_with_its_own_instrument_and_gets_into_no_recording() {
    let (mut rig, keys) = pianist();
    let (bass, _) = rig.add_instrument("Bass");
    // Only the bass can be heard.
    rig.edit(|e| e.mute_tracks(&[keys], true)).unwrap();
    rig.set_preferences(Preferences {
        metronome_while_recording: false,
        ..Preferences::default()
    })
    .unwrap();
    rig.arm_track(keys, true);
    rig.play_for(BEAT_TIME);
    let play = |rig: &mut Rig, key| {
        press(rig, key);
        let sound = support::peak(&rig.play_for(BEAT_TIME));
        release(rig, key);
        rig.play_for(BEAT_TIME);
        sound
    };
    assert_eq!(play(&mut rig, 60), 0.0);
    assert!(rig.audition(Some(bass)));
    assert_eq!(rig.live_track(), Some(keys), "the keyboards stay there");
    assert!(play(&mut rig, 60) > 0.01);
    rig.audition(None);
    assert_eq!(play(&mut rig, 60), 0.0);

    rig.record().unwrap();
    rig.play_for(BAR_TIME);
    assert!(!rig.audition(Some(bass)));
    rig.play_for(BAR_TIME);
    assert_eq!(play(&mut rig, 60), 0.0);
    rig.stop();
    let recorded: Vec<_> = played(&rig, keys).iter().map(|note| note.2).collect();
    assert_eq!(recorded, [60]);
}

#[test]
fn a_region_with_only_the_movement_of_a_knob_has_the_recording_too() {
    use moss_project_session::ParameterEdit;
    for overlapping_midi in OverlappingMidi::ALL {
        for bars_with_notes in [&[][..], &[0], &[1]] {
            let (mut rig, keys) = pianist();
            let preferences = Preferences {
                count_in_bars: 0,
                overlapping_midi,
                ..rig.preferences().clone()
            };
            rig.set_preferences(preferences).unwrap();
            rig.set_automation_mode(&[keys], AutomationMode::Touch);
            let regions = [0, BAR].map(|start| {
                let add = rig.edit(|e| e.add_midi_clip(keys, start, BAR, ""));
                add.unwrap()
            });
            rig.record().unwrap();
            for bar in 0..2 {
                rig.play_for(BEAT_TIME);
                match bars_with_notes.contains(&bar) {
                    true => drop(tap(&mut rig, 60, BEAT_TIME)),
                    false => drop(rig.play_for(BEAT_TIME)),
                }
                if bar == 0 {
                    rig.play_for(BEAT_TIME);
                } else {
                    let now = rig.playhead() / BEAT as f64 * BEAT_TIME.as_nanos() as f64;
                    let plugin = rig.plugin();
                    plugin.gesture(now as u64, ParameterEdit::Touched(7));
                    plugin.gesture(now as u64 + 1_000_000, ParameterEdit::Moved(7, 0.75));
                    rig.play_for(BEAT_TIME);
                    plugin.gesture(now as u64 + 400_000_000, ParameterEdit::Released(7));
                }
                rig.play_for(BEAT_TIME);
            }
            rig.stop();
            // Merge puts all notes into the region where the recording began.
            let has_notes = |index: usize| match overlapping_midi {
                OverlappingMidi::Merge => index == 0 && !bars_with_notes.is_empty(),
                OverlappingMidi::TakeFolder => bars_with_notes.contains(&index),
            };
            let expected: Vec<_> = (0..2)
                .filter(|&index| index == 1 || has_notes(index))
                .map(|index| regions[index])
                .collect();
            let case = format!("{overlapping_midi:?}, notes in {bars_with_notes:?}");
            let has_ride = rig.project().clips_on(keys).any(|clip| {
                let controls = rig.project().controls(clip.source);
                let mut kinds = controls.iter().map(|c| c.kind);
                kinds.any(|kind| matches!(kind, ControlKind::Parameter { parameter: 7, .. }))
            });
            assert!(has_ride, "{case}");
            let mut told = recorded(&mut rig);
            told.sort_unstable();
            assert_eq!(told, expected, "{case}");
        }
    }
}

#[test]
fn a_knob_held_over_several_regions_is_in_all_of_them() {
    use moss_project_session::ParameterEdit;
    let (mut rig, keys) = pianist();
    let preferences = Preferences {
        count_in_bars: 0,
        ..rig.preferences().clone()
    };
    rig.set_preferences(preferences).unwrap();
    rig.set_automation_mode(&[keys], AutomationMode::Touch);
    let regions = [0, BAR, 2 * BAR, 3 * BAR].map(|start| {
        let add = rig.edit(|e| e.add_midi_clip(keys, start, BAR, ""));
        add.unwrap()
    });
    rig.record().unwrap();
    rig.play_for(BEAT_TIME);
    let plugin = rig.plugin();
    let at = |beats: u32| (beats * BEAT_TIME).as_nanos() as u64;
    plugin.gesture(at(1), ParameterEdit::Touched(7));
    plugin.gesture(at(1), ParameterEdit::Moved(7, 0.75));
    rig.play_for(9 * BEAT_TIME);
    plugin.gesture(at(10), ParameterEdit::Released(7));
    rig.play_for(3 * BEAT_TIME);
    rig.stop();
    assert_eq!(recorded(&mut rig), regions[..3]);
}

/// Both parts of a region that was split share a source. Only the upper one gets the ride.
#[test]
fn a_knob_moved_where_parts_of_a_region_overlap_is_in_the_upper_one() {
    use moss_project_session::ParameterEdit;
    let (mut rig, keys) = pianist();
    let preferences = Preferences {
        count_in_bars: 0,
        ..rig.preferences().clone()
    };
    rig.set_preferences(preferences).unwrap();
    rig.set_automation_mode(&[keys], AutomationMode::Touch);
    let left = rig.edit(|e| e.add_midi_clip(keys, 0, 4 * BAR, "")).unwrap();
    let right = rig.edit(|e| e.split_clips(&[left], 2 * BAR)).unwrap()[0];
    let over = ClipTarget {
        clip: right,
        track: keys,
        start: 0,
    };
    rig.edit(|e| e.move_clips(&[over])).unwrap();
    let height = |id| rig.project().clip(id).unwrap().height();
    let upper = match height(left) < height(right) {
        true => right,
        false => left,
    };
    rig.record().unwrap();
    rig.play_for(BEAT_TIME);
    let plugin = rig.plugin();
    let at = |beats: u32| (beats * BEAT_TIME).as_nanos() as u64;
    plugin.gesture(at(1), ParameterEdit::Touched(7));
    plugin.gesture(at(1), ParameterEdit::Moved(7, 0.75));
    rig.play_for(BEAT_TIME);
    plugin.gesture(at(2), ParameterEdit::Released(7));
    rig.play_for(BEAT_TIME);
    rig.stop();
    assert_eq!(recorded(&mut rig), [upper]);
}

#[test]
fn a_knob_still_in_hand_lands_with_both_parts_of_the_punch() {
    use moss_project_session::ParameterEdit;
    let (mut singer, keys) = duet();
    singer
        .rig
        .set_automation_mode(&[keys], AutomationMode::Touch);
    singer.rig.play();
    singer.listen(5 * TICK);
    singer.rig.record().unwrap();
    verse(&mut singer, 60);
    let plugin = singer.rig.plugin();
    plugin.gesture(100_000_000, ParameterEdit::Touched(7));
    plugin.gesture(150_000_000, ParameterEdit::Moved(7, 0.75));
    singer.rig.record().unwrap();
    assert!(singer.rig.transport().playing);
    singer.wait();
    let source = only_clip(&singer.rig, keys).source;
    assert!(singer.rig.project().controls(source).iter().any(|c| {
        matches!(c.kind, ControlKind::Parameter { parameter: 7, .. }) && c.amount == 0.75
    }));
    assert_eq!(singer.rig.project().notes(source).len(), 1);
    assert_eq!(singer.clips().len(), 1);
    singer.rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(singer.rig.project().clips().len(), 0);
}

#[test]
fn a_crash_while_finishing_offers_even_the_last_key() {
    let (mut singer, tracks, room) = ensemble();
    singer.rig.record().unwrap();
    singer.listen(BAR_TIME + BEAT_TIME);
    singer.rig.until("the audio is on disk", |s| {
        s.recording()
            .iter()
            .filter(|r| r.peaks.as_ref().is_some_and(|p| p.frames() > 100_000))
            .count()
            == 2
    });
    press(&singer.rig, 72);
    singer.listen(3 * TICK);
    singer.rig.stop();
    // Leave exactly what was on disk before the last buffer arrived.
    let folder = singer.rig.song().join("unfinished");
    let snapshot: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let bytes = std::fs::read(&path).unwrap();
            (path, bytes)
        })
        .collect();
    singer.rig.cancel_recording();
    singer.listen(3 * TICK);
    singer.rig.close();
    for (path, bytes) in snapshot {
        std::fs::write(path, bytes).unwrap();
    }
    singer.rig.open();
    let found = singer.rig.interrupted_recordings().to_vec();
    assert_eq!(found.len(), 5);
    for take in found {
        singer.rig.recover_recording(&take.path).unwrap();
    }
    for track in tracks {
        assert_eq!(played(&singer.rig, track)[0].2, 72);
    }
    singer
        .rig
        .until("all parts recovered", |s| s.project().clips().len() == 5);
    assert_eq!(clips(&singer.rig, room).len(), 1);
    assert_eq!(singer.clips().len(), 1);
}

#[test]
fn a_partner_deletes_one_layer_mid_pass_and_receives_the_whole_recording() {
    let (mut singer, [keys, pad, bass], room) = ensemble();
    let a = &mut singer.rig;
    a.share().unwrap();
    a.until("ready to invite", |s| {
        s.sharing().status == moss_project_session::SharingStatus::Connected
            && s.sharing().unsent == 0
    });
    let mut b = Rig::without_project("Ben");
    b.join(a.sharing().invite.as_deref().unwrap());
    support::until([a, &mut b], "all tracks shared", |[a, b]| {
        a.project() == b.project()
    });
    b.arm_track(keys, true);
    assert!(!b.track_state(keys).armed);
    a.record().unwrap();
    singer.listen(BAR_TIME);
    verse(&mut singer, 60);
    b.edit(|e| e.delete_tracks(&[pad])).unwrap();
    support::until([&mut singer.rig, &mut b], "Pad is gone", |[a, _]| {
        a.project().track(pad).is_none()
    });
    assert!(singer.rig.transport().recording);
    assert!(!singer.rig.track_state(pad).armed);
    assert_eq!(singer.rig.live_tracks().len(), 2);
    verse(&mut singer, 67);
    singer.rig.stop();
    singer.wait();
    let voice = singer.track;
    let a = &mut singer.rig;
    support::until(
        [a, &mut b],
        "the pass and both audio files arrived",
        |[a, b]| {
            a.project() == b.project()
                && [voice, room].iter().all(|&track| {
                    b.project().clips_on(track).next().is_some_and(|c| {
                        let file = b.project().recording(c.source).unwrap().file;
                        b.file_state(file) == moss_project_session::FileState::Ready
                    })
                })
        },
    );
    let rescued = b
        .project()
        .tracks_in_order()
        .into_iter()
        .find(|t| t.name == "Pad")
        .unwrap()
        .id;
    assert_ne!(rescued, pad);
    assert_eq!(b.project().clips().len(), 5);
    for track in [keys, rescued, bass] {
        assert_eq!(
            played(&b, track).iter().map(|n| n.2).collect::<Vec<_>>(),
            [60, 67]
        );
    }
    a.undo(UndoScope::Edits).unwrap();
    support::until([a, &mut b], "one shared undo", |[a, b]| {
        a.project().clips().len() == 0 && b.project().clips().len() == 0
    });
    assert!(b.project().track(pad).is_none());
}

/// He sings while he plays the piano. An effect on his voice is as busy as the piano.
#[test]
fn a_second_track_that_is_recorded_blocks_take_over() {
    let mut anna = Rig::new("Anna");
    anna.share().unwrap();
    anna.until("ready to invite", |s| {
        s.sharing().status == moss_project_session::SharingStatus::Connected
            && s.sharing().unsent == 0
    });
    let mut ben = Rig::without_project("Ben");
    ben.join(anna.sharing().invite.as_deref().unwrap());
    let mut ben = Singer::on(ben);
    let effect = support::effect();
    let gain = ben.rig.insert_plugin(ben.track, effect, None).unwrap();
    let (piano, organ) = ben.rig.add_instrument("Piano");
    ben.rig.select_track(Some(piano));
    ben.rig.record().unwrap();
    support::until(
        [&mut anna, &mut ben.rig],
        "Anna sees both recordings",
        |[anna, ben]| {
            let people = anna.people().into_iter();
            let mut both = people.map(|person| person.recording.zip(person.also_recording));
            both.any(|both| both.is_some()) && ben.sharing().unsent == 0
        },
    );
    for (slot, track) in [(organ, "Piano"), (gain, "Voice")] {
        let refused = anna.take_over_plugins(&[slot]);
        let why = refused.expect_err(track).to_string();
        assert!(why.contains(&format!("is recording on “{track}”")), "{why}");
    }

    ben.rig.stop();
    ben.listen(4 * TICK);
    support::until([&mut anna, &mut ben.rig], "he is done", |[anna, _]| {
        anna.people()
            .iter()
            .all(|person| person.recording.is_none())
    });
    anna.take_over_plugins(&[organ, gain]).unwrap();
}

#[test]
fn two_people_each_record_a_duet_and_receive_the_other_performance() {
    let mut anna = Rig::new("Anna");
    anna.share().unwrap();
    anna.until("ready to invite", |s| {
        s.sharing().status == moss_project_session::SharingStatus::Connected
            && s.sharing().unsent == 0
    });
    let mut ben = Rig::without_project("Ben");
    ben.join(anna.sharing().invite.as_deref().unwrap());
    let mut a = Singer::on(anna);
    let mut b = Singer::on(ben);
    let (organ, _) = a.rig.add_instrument("Organ");
    let (piano, _) = b.rig.add_instrument("Piano");
    a.rig.arm_track(organ, true);
    b.rig.select_track(Some(piano));
    support::until([&mut a.rig, &mut b.rig], "all tracks shared", |[a, b]| {
        a.project().track_count() == 4 && a.project() == b.project()
    });
    a.rig.record().unwrap();
    b.rig.record().unwrap();
    a.listen(BAR_TIME);
    b.listen(BAR_TIME);
    let voices = [a.track, b.track];
    support::until(
        [&mut a.rig, &mut b.rig],
        "both see where the other records",
        |[a, b]| {
            let on = |rig: &Rig, name: &str| {
                let people = rig.people();
                let person = people.into_iter().find(|person| person.name == name);
                person.and_then(|person| person.recording.zip(person.also_recording))
            };
            on(a, "Ben") == Some((piano, voices[1])) && on(b, "Anna") == Some((organ, voices[0]))
        },
    );
    verse(&mut a, 60);
    press(&b.rig, 67);
    b.sing(BEAT_TIME, 0.4);
    release(&b.rig, 67);
    a.rig.stop();
    b.rig.stop();
    a.listen(4 * TICK);
    b.listen(4 * TICK);
    support::until(
        [&mut a.rig, &mut b.rig],
        "both edits and files arrived",
        |rigs| {
            rigs.iter().all(|rig| {
                let project = rig.project();
                project.clips().len() == 4
                    && voices.iter().all(|id| {
                        project.clips_on(*id).next().is_some_and(|clip| {
                            let file = project.recording(clip.source).unwrap().file;
                            rig.file_state(file) == moss_project_session::FileState::Ready
                        })
                    })
            })
        },
    );
    for rig in [&a.rig, &b.rig] {
        assert_eq!(played(rig, organ)[0].2, 60);
        assert_eq!(played(rig, piano)[0].2, 67);
    }
    a.rig.undo(UndoScope::Edits).unwrap();
    support::until(
        [&mut a.rig, &mut b.rig],
        "only Ben's pass remains",
        |rigs| {
            rigs.iter().all(|rig| {
                rig.project().clips().len() == 2
                    && rig.project().clips_on(piano).count() == 1
                    && rig.project().clips_on(voices[1]).count() == 1
            })
        },
    );
}

#[test]
fn the_old_pedal_is_released_when_recording_a_take() {
    for (up_inside, before, during) in [
        (true, false, false),
        (false, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let (mut rig, track) = pianist();
        let preferences = Preferences {
            metronome_while_recording: false,
            count_in_bars: 1,
            overlapping_midi: OverlappingMidi::TakeFolder,
            ..Preferences::default()
        };
        rig.set_preferences(preferences).unwrap();
        rig.tick();
        let length = if up_inside { 4 * BAR } else { BAR };
        let clip = rig
            .edit(|e| e.add_midi_clip(track, 0, length, "Old"))
            .unwrap();
        let source = rig.project().clip(clip).unwrap().source;
        let note = NewNote {
            hold: Default::default(),
            start: 0,
            length: BEAT,
            key: 40,
            velocity: 100,
        };
        rig.edit(|e| e.add_notes(source, &[note])).unwrap();
        let pedal = ControlKind::Controller(64);
        let mut controls = vec![moss_project_model::NewControl::new(3 * BEAT, pedal, 1.0)];
        if up_inside {
            controls.push(moss_project_model::NewControl::new(
                BAR + BEAT / 2,
                pedal,
                0.0,
            ));
        }
        rig.edit(|e| e.add_controls(source, &controls)).unwrap();
        rig.seek(BAR);
        if before {
            rig.play_live(LiveEvent::Sustain(true));
        }
        rig.record().unwrap();
        rig.play_for(BAR_TIME / 2);
        if during {
            rig.play_live(LiveEvent::Sustain(true));
        }
        rig.play_for(BAR_TIME / 2 + BEAT_TIME);
        tap(&mut rig, 72, BEAT_TIME / 2);
        rig.play_for(BAR_TIME);
        let rest = rig.play_for(BEAT_TIME);
        rig.stop();
        assert_eq!(peak(&rest) > 0.001, before || during, "{}", peak(&rest));
    }
}

#[test]
fn the_old_pedal_is_released_at_r_inside_the_punch_range_too() {
    let (punch, cycle) = (Some((BEAT, 3 * BAR)), Some((0, 4 * BAR)));
    for (punch, cycle, foot) in [
        (None, None, false),
        (punch, None, false),
        (punch, None, true),
        // The old take is silent from the beginning of the cycle on, so its pedal goes up behind
        // the playhead.
        (None, cycle, false),
        (None, cycle, true),
    ] {
        let (mut rig, track) = pianist();
        rig.set_preferences(Preferences {
            metronome_while_recording: false,
            overlapping_midi: OverlappingMidi::TakeFolder,
            ..Preferences::default()
        })
        .unwrap();
        let clip = rig
            .edit(|e| e.add_midi_clip(track, 0, 4 * BAR, "Old"))
            .unwrap();
        let source = rig.project().clip(clip).unwrap().source;
        let pedal = ControlKind::Controller(64);
        let new = moss_project_model::NewControl::new;
        let controls = [new(BEAT / 4, pedal, 1.0), new(3 * BAR + BEAT, pedal, 0.0)];
        rig.edit(|e| e.add_controls(source, &controls)).unwrap();
        rig.set_punch(punch, punch.is_some()).unwrap();
        rig.set_cycle(cycle, cycle.is_some());
        rig.play_from(0);
        rig.play_for(BAR_TIME);
        if foot {
            rig.play_live(LiveEvent::Sustain(true));
        }
        rig.record().unwrap();
        rig.play_for(BEAT_TIME);
        tap(&mut rig, 72, BEAT_TIME / 2);
        rig.play_for(BEAT_TIME);
        let rest = rig.play_for(BEAT_TIME);
        rig.stop();
        assert_eq!(peak(&rest) > 0.001, foot, "{punch:?}, {cycle:?}, {foot}");
    }
}

#[test]
fn the_finishing_duet_plays_the_same_take_after_redo_and_after_the_file_arrives() {
    let (mut singer, keys) = duet();
    let voice = singer.track;
    singer.rig.edit(|e| e.mute_tracks(&[voice], true)).unwrap();
    singer
        .rig
        .set_preferences(Preferences {
            metronome_while_recording: false,
            count_in_bars: 0,
            input_quantize: Some(BEAT),
            overlapping_midi: OverlappingMidi::TakeFolder,
            ..Preferences::default()
        })
        .unwrap();
    singer.rig.record().unwrap();
    singer.listen(Duration::from_millis(1880));
    press(&singer.rig, 62);
    singer.listen(Duration::from_millis(60));
    release(&singer.rig, 62);
    singer.rig.stop();
    // The writer waits for its last buffer while only the output advances.
    let listen = |rig: &mut Rig| {
        rig.play_from(0);
        let heard = rig.play_for(BAR_TIME + BEAT_TIME / 2);
        rig.stop();
        peak(&heard[2 * frames(BAR)..])
    };
    assert!(listen(&mut singer.rig) > 0.01);
    assert!(clips(&singer.rig, keys).is_empty());
    assert!(near(singer.rig.recording()[0].notes[0].start, BAR));
    singer.rig.undo(UndoScope::Edits).unwrap();
    assert!(singer.rig.recording().is_empty());
    assert_eq!(listen(&mut singer.rig), 0.);
    singer.rig.redo(UndoScope::Edits).unwrap();
    assert!(listen(&mut singer.rig) > 0.01);
    assert!(clips(&singer.rig, keys).is_empty());
    singer.wait();
    assert_eq!(singer.clips().len(), 1);
    assert!(near(played(&singer.rig, keys)[0].0, BAR));
    assert!(listen(&mut singer.rig) > 0.01);
}

fn recording_over_an_attack(start: Ticks, count_in_bars: u32) -> Rig {
    let (mut rig, track) = pianist();
    rig.set_preferences(Preferences {
        metronome_while_recording: false,
        count_in_bars,
        overlapping_midi: OverlappingMidi::TakeFolder,
        ..Preferences::default()
    })
    .unwrap();
    rig.edit(|e| {
        let clip = e.add_midi_clip(track, 0, 2 * BAR, "")?;
        let source = e.project().clip(clip).unwrap().source;
        let note = NewNote {
            hold: Default::default(),
            start,
            length: BEAT,
            key: 60,
            velocity: 127,
        };
        e.add_notes(source, &[note])
    })
    .unwrap();
    rig
}

#[test]
fn an_old_attack_just_before_the_jump_or_stop_is_silent_while_recording() {
    for cycling in [false, true] {
        let mut rig = recording_over_an_attack(BAR - BEAT / 8, 0);
        rig.set_cycle(Some((0, BAR)), cycling);
        rig.record().unwrap();
        let heard = rig.play_for(BAR_TIME);
        rig.stop();
        assert_eq!(peak(&heard), 0., "cycle on: {cycling}");
    }
}

#[test]
fn the_first_block_of_a_take_is_silent_even_before_the_first_tick() {
    let peaks = [false, true].map(|cycling| {
        let mut rig = recording_over_an_attack(0, 0);
        rig.set_cycle(Some((0, BAR)), cycling);
        rig.record().unwrap();
        let first = rig.advance(Duration::from_millis(10));
        rig.stop();
        peak(&first)
    });
    assert_eq!(peaks, [0., 0.]);
}

#[test]
fn the_count_in_plays_only_clicks_and_keeps_the_earlier_note_for_playback() {
    for mode in OverlappingMidi::ALL {
        let mut rig = recording_over_an_attack(BEAT / 2, 1);
        rig.set_overlapping_midi(mode);
        rig.seek(BAR);
        rig.record().unwrap();
        let between_clicks =
            |audio: &[f32]| peak(&audio[2 * frames(BEAT / 2)..2 * frames(3 * BEAT / 4)]);
        let first = rig.advance(BEAT_TIME);
        assert!(peak(&first) > 0.01);
        assert_eq!(between_clicks(&first), 0., "{mode:?}");
        rig.play_for(BAR_TIME);
        rig.stop();
        rig.play_from(0);
        assert!(between_clicks(&rig.play_for(BEAT_TIME)) > 0.01, "{mode:?}");
    }
}

#[test]
fn the_first_block_after_ending_an_empty_take_plays_the_original_again() {
    let mut missed = Vec::new();
    for end in ["cancel", "stop", "punch out", "seek"] {
        for tick in [true, false] {
            let mut rig = recording_over_an_attack(0, 0);
            rig.set_cycle(Some((0, BAR)), false);
            rig.record().unwrap();
            rig.play_for(Duration::from_millis(100));
            match end {
                "cancel" => rig.cancel_recording(),
                "stop" => rig.stop(),
                "punch out" => rig.record().unwrap(),
                _ => rig.seek(0),
            }
            if end != "seek" {
                rig.play_from(0);
            }
            if tick {
                rig.tick();
            }
            if peak(&rig.advance(TICK)) <= 0.01 {
                missed.push((end, tick));
            }
            rig.stop();
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn switching_off_the_cycle_just_before_a_jump_keeps_the_old_notes_silent() {
    for tick in [true, false] {
        let mut rig = recording_over_an_attack(BAR, 0);
        rig.set_cycle(Some((0, BAR)), true);
        rig.record().unwrap();
        rig.play_for(BAR_TIME - 2 * TICK);
        rig.advance(TICK);
        rig.toggle_cycle();
        if tick {
            rig.tick();
        }
        assert_eq!(peak(&rig.advance(TICK)), 0., "tick {tick}");
        rig.stop();
    }
}

#[test]
fn punching_out_of_an_empty_take_just_before_an_attack_lets_it_play_at_once() {
    for tick in [true, false] {
        let mut rig = recording_over_an_attack(BEAT, 0);
        rig.record().unwrap();
        rig.play_for(BEAT_TIME - TICK);
        rig.record().unwrap();
        if tick {
            rig.tick();
        }
        assert!(
            peak(&rig.advance(Duration::from_millis(15))) > 0.01,
            "tick {tick}"
        );
        rig.stop();
    }
}

#[test]
fn seeking_after_recording_a_take_plays_the_new_note_before_the_next_tick() {
    let mut rig = recording_over_an_attack(BAR, 0);
    rig.record().unwrap();
    rig.play_for(BEAT_TIME);
    let (at, _) = tap(&mut rig, 62, BEAT_TIME);
    rig.play_for(BAR_TIME);
    rig.seek(at);
    assert!(peak(&rig.advance(TICK)) > 0.01);
    rig.stop();
}

#[test]
fn autopunch_replaces_only_the_notes_between_the_locators() {
    let (mut rig, track) = pianist();
    rig.set_overlapping_midi(OverlappingMidi::TakeFolder);
    let clip = rig.edit(|e| e.add_midi_clip(track, 0, BAR, "")).unwrap();
    let source = rig.project().clip(clip).unwrap().source;
    let (left, right) = (BEAT, 2 * BEAT);
    let old = [(left - 1, 40), (right - 1, 41), (right, 42)].map(|(start, key)| NewNote {
        hold: Default::default(),
        start,
        length: BEAT / 2,
        key,
        velocity: 100,
    });
    rig.edit(|e| e.add_notes(source, &old)).unwrap();
    rig.set_cycle(Some((0, BAR)), true);
    rig.set_punch(Some((left, right)), true).unwrap();
    rig.record().unwrap();
    rig.play_for(BAR_TIME + BEAT_TIME / 2);
    assert!(rig.recording().is_empty());
    for key in [60, 62, 64] {
        press(&rig, key);
        rig.play_for(2 * BEAT_TIME);
        release(&rig, key);
        let preview = &rig.recording()[0];
        assert_eq!((preview.start, preview.end), (left, right));
        assert_eq!(preview.notes[0].key, key);
        if key != 64 {
            rig.play_for(2 * BEAT_TIME);
        }
    }
    rig.stop();
    let clip = only_clip(&rig, track);
    assert_eq!((clip.start, clip.end()), (0, BAR));
    let keys = vec![
        vec![40, 41, 42],
        vec![40, 60, 42],
        vec![40, 62, 42],
        vec![40, 64, 42],
    ];
    assert_eq!(takes_of(&rig, &clip), (keys, "Take 4".into()));
    let expected = [
        (left - 1, left, 40),
        (left, right, 64),
        (right, right + BEAT / 2, 42),
    ];
    assert_eq!(played(&rig, track), expected);
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Record");
    assert_eq!(only_clip(&rig, track).source, source);
}

#[test]
fn starting_and_stopping_inside_the_punch_keeps_only_that_part() {
    for mode in OverlappingMidi::ALL {
        let (mut rig, track) = pianist();
        rig.set_overlapping_midi(mode);
        rig.set_punch(Some((BEAT, BAR)), true).unwrap();
        rig.play_from(2 * BEAT);
        rig.play_for(BEAT_TIME / 4);
        let from = rig.playhead() as Ticks;
        rig.record().unwrap();
        let note = tap(&mut rig, 60, BEAT_TIME / 2);
        rig.play_for(BEAT_TIME / 2);
        let preview = &rig.recording()[0];
        let range = (preview.start, preview.end);
        assert_eq!(range.0, from);
        assert!(near(range.1, rig.playhead().round() as Ticks));
        rig.stop();
        let clip = only_clip(&rig, track);
        assert_eq!((clip.start, clip.end()), range);
        assert_played(&rig, track, &[(note.0, note.1, 60)]);
    }
}

#[test]
fn a_whole_punch_between_two_session_ticks_still_counts() {
    let (mut rig, track) = pianist();
    rig.set_cycle(Some((0, BAR)), true);
    rig.set_punch(Some((BEAT, 2 * BEAT)), true).unwrap();
    press(&rig, 60);
    rig.record().unwrap();
    rig.let_pass(2 * BAR_TIME + TICK);
    rig.toggle_cycle();
    rig.stop();
    assert_eq!(played(&rig, track), [(BEAT, 2 * BEAT, 60)]);
}

#[test]
fn cycles_before_the_punch_count_neither_during_the_wait_nor_between_passes() {
    use moss_project_session::ParameterEdit;
    for (again, resume) in [(false, false), (false, true), (true, true)] {
        let (mut rig, track) = pianist();
        rig.set_overlapping_midi(OverlappingMidi::TakeFolder);
        rig.set_punch(Some((3 * BEAT, BAR)), true).unwrap();
        rig.set_automation_mode(&[track], AutomationMode::Touch);
        if again {
            rig.set_cycle(Some((0, BAR)), true);
        }
        rig.record().unwrap();
        rig.play_for(BAR_TIME + TICK);
        if again {
            rig.play_for(3 * BEAT_TIME);
            tap(&mut rig, 60, BEAT_TIME / 2);
            rig.play_for(BEAT_TIME / 2);
        }
        rig.set_cycle(Some((0, 2 * BEAT)), true);
        if !resume {
            let plugin = rig.plugin();
            plugin.gesture(nanos(&rig), ParameterEdit::Touched(7));
            plugin.gesture(nanos(&rig), ParameterEdit::Moved(7, 0.75));
        }
        rig.play_for(2 * BEAT_TIME);
        tap(&mut rig, 61, BEAT_TIME / 2);
        rig.play_for(3 * BEAT_TIME / 2);
        if again {
            assert_eq!(rig.recording()[0].pass, 0);
        } else {
            assert!(rig.recording().is_empty());
        }
        if resume {
            rig.toggle_cycle();
            rig.play_for(3 * BEAT_TIME);
            tap(&mut rig, 62, BEAT_TIME / 2);
            assert_eq!(rig.recording()[0].pass, u32::from(again));
        }
        rig.stop();
        rig.tick();
        if !resume {
            assert_eq!(
                rig.notices(),
                ["Nothing was recorded, because playback did not reach the punch range."]
            );
            assert!(clips(&rig, track).is_empty());
        } else {
            let clip = only_clip(&rig, track);
            if again {
                assert_eq!(takes_of(&rig, &clip).0, [vec![60], vec![62]]);
            } else {
                let notes = played(&rig, track);
                assert_eq!(notes.len(), 1);
                assert_eq!(notes[0].2, 62);
            }
        }
    }
}

#[test]
fn playing_only_outside_the_punch_makes_no_region_or_step() {
    for mode in OverlappingMidi::ALL {
        let (mut rig, track) = pianist();
        rig.set_overlapping_midi(mode);
        rig.set_punch(Some((BEAT, 2 * BEAT)), true).unwrap();
        let steps = rig.history().len();
        rig.record().unwrap();
        rig.play_for(BAR_TIME);
        tap(&mut rig, 60, BEAT_TIME / 2);
        rig.play_for(2 * BEAT_TIME);
        tap(&mut rig, 62, BEAT_TIME);
        rig.stop();
        assert!(clips(&rig, track).is_empty());
        assert_eq!(rig.history().len(), steps);
        assert_eq!(unfinished(&rig), (0, 0));
    }
}

#[test]
fn a_crash_offers_no_recording_in_which_nothing_was_played() {
    for mode in OverlappingMidi::ALL {
        for punch in [None, Some((BEAT, 2 * BEAT))] {
            let (mut rig, _) = pianist();
            rig.set_overlapping_midi(mode);
            rig.set_punch(punch.or(Some((0, BEAT))), punch.is_some())
                .unwrap();
            rig.record().unwrap();
            rig.play_for(BAR_TIME + 3 * BEAT_TIME);
            if punch.is_some() {
                tap(&mut rig, 60, BEAT_TIME);
            }
            rig.play_for(BAR_TIME);
            let logs = note_logs(&rig);
            assert_eq!(logs.len(), 1);
            rig.cancel_recording();
            reopen_with_logs(&mut rig, logs);
            let found = rig.interrupted_recordings();
            assert!(found.is_empty(), "{mode:?}, {punch:?}: {found:?}");
        }
    }
}

#[test]
fn a_crash_in_the_wait_offers_nothing_and_two_punches_recover_as_played() {
    use moss_project_session::ParameterEdit;
    for (wait, mode) in [
        (true, OverlappingMidi::Merge),
        (true, OverlappingMidi::TakeFolder),
        (false, OverlappingMidi::TakeFolder),
    ] {
        let (mut rig, track) = pianist();
        rig.set_overlapping_midi(mode);
        let range = (BEAT, 2 * BEAT);
        rig.set_cycle(Some((0, BAR)), true);
        rig.set_punch(Some(range), true).unwrap();
        rig.set_automation_mode(&[track], AutomationMode::Touch);
        rig.record().unwrap();
        rig.play_for(BAR_TIME + TICK);
        let plugin = rig.plugin();
        plugin.gesture(nanos(&rig), ParameterEdit::Touched(7));
        plugin.gesture(nanos(&rig), ParameterEdit::Moved(7, 0.75));
        press(&rig, 60);
        if wait {
            rig.play_for(BEAT_TIME / 2);
        } else {
            rig.play_for(2 * BAR_TIME + BEAT_TIME / 2);
        }
        let logs = note_logs(&rig);
        if wait {
            rig.cancel_recording();
            assert_eq!(unfinished(&rig), (0, 0));
            reopen_with_logs(&mut rig, logs);
            assert!(rig.interrupted_recordings().is_empty());
        } else {
            rig.stop();
            let clip = only_clip(&rig, track);
            let takes = takes_of(&rig, &clip);
            assert_eq!(takes.0, [vec![60], vec![60]]);
            let points = movements(&rig, track);
            assert!(points.iter().any(|p| p.2 == 0.75));
            rig.undo(UndoScope::Edits).unwrap();
            reopen_with_logs(&mut rig, logs);
            let found = rig.interrupted_recordings()[0].clone();
            assert!((found.seconds - 1.).abs() < 0.001);
            rig.recover_recording(&found.path).unwrap();
            let clip = only_clip(&rig, track);
            assert_eq!((clip.start, clip.end()), range);
            assert_eq!(takes_of(&rig, &clip), takes);
            assert_eq!(movements(&rig, track), points);
            assert_played(&rig, track, &[(range.0, range.1, 60)]);
        }
    }
}

#[test]
fn stop_play_and_r_at_once_keep_the_recording_while_the_old_pass_is_still_heard() {
    for punch in [None, Some((BEAT, 2 * BEAT))] {
        let (mut singer, keys) = duet();
        singer.rig.set_cycle(Some((0, BAR)), true);
        if punch.is_some() {
            singer.rig.set_punch(punch, true).unwrap();
        }
        singer.rig.play();
        singer.listen(BAR_TIME * 5 / 2);
        // No time passes in between, as with a slow output or plug-ins with latency.
        singer.rig.stop();
        singer.rig.play();
        singer.rig.record().unwrap();
        singer.sing(BEAT_TIME * 5 / 4, 0.2);
        verse(&mut singer, 60);
        singer.sing(BEAT_TIME, 0.2);
        let here = singer.rig.playhead() as Ticks;
        singer.rig.stop();
        singer.wait();
        let place = |clip: &Clip| (clip.start, clip.end());
        let voice: Vec<_> = singer.clips().iter().map(place).collect();
        assert_eq!(voice, [punch.unwrap_or((0, here))]);
        let regions = clips(&singer.rig, keys);
        assert_eq!(regions.len(), 1);
        assert_eq!(regions[0].start, punch.map_or(0, |(left, _)| left));
        assert_eq!(played(&singer.rig, keys).len(), 1);
    }
}
