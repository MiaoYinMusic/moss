//! The same performance with and without Record.

use std::time::Duration;

use moss_midi_input::{Message, MidiEvent};
use moss_project_model::{
    Bpm, Clip, ClipTarget, ControlKind, NewControl, NewNote, OverlappingMidi, SourceId,
    TICKS_PER_QUARTER as BEAT,
};

use super::*;
use crate::support::{Rig, peak, texts};

pub(super) const BAR: Ticks = 4 * BEAT;

pub(super) fn keys() -> (Rig, TrackId) {
    let mut rig = Rig::new("Keys");
    let (track, _) = rig.add_instrument("Organ");
    rig.select_track(Some(track));
    rig.set_preferences(Preferences {
        count_in_bars: 0,
        ..Preferences::default()
    })
    .unwrap();
    rig.tick();
    (rig, track)
}

pub(super) fn wait(rig: &mut Rig, ms: u64) {
    rig.let_pass(Duration::from_millis(ms));
    rig.tick();
}

pub(super) fn on(rig: &mut Rig, key: u8) {
    rig.play_live(LiveEvent::NoteOn { key, velocity: 90 });
}

pub(super) fn off(rig: &mut Rig, key: u8) {
    rig.play_live(LiveEvent::NoteOff { key });
}

fn tap(rig: &mut Rig, key: u8, ms: u64) {
    on(rig, key);
    wait(rig, ms);
    off(rig, key);
}

pub(super) fn send(rig: &Rig, keyboard: u8, host_time: u64, message: Message) {
    rig.keyboards.inject(MidiEvent {
        source: keyboard.into(),
        host_time,
        channel: keyboard,
        message,
    });
}

pub(super) fn clip(rig: &Rig, track: TrackId) -> &Clip {
    let mut clips = rig.project().clips_on(track);
    let one = clips.next().unwrap();
    assert!(clips.next().is_none());
    one
}

fn heard(rig: &Rig, track: TrackId) -> Vec<u8> {
    let notes = rig.project().performance(track).notes;
    notes.iter().map(|note| note.key).collect()
}

pub(super) fn events(project: &Project, source: SourceId) -> (Vec<NewNote>, Vec<NewControl>) {
    let notes = project.notes(source);
    let controls = project.controls(source);
    (
        notes.iter().map(NewNote::from).collect(),
        controls.iter().map(NewControl::from).collect(),
    )
}

pub(super) fn nothing(rig: &mut Rig) {
    let key = if cfg!(target_os = "macos") {
        "⇧R"
    } else {
        "Shift+R"
    };
    assert_eq!(
        rig.capture_midi().unwrap_err().to_string(),
        format!(
            "Nothing to capture. Play a software instrument while the song plays, then press {key}."
        )
    );
}

fn perform(mode: OverlappingMidi, cycles: bool, record: bool) -> (Rig, TrackId) {
    let (mut rig, track) = keys();
    rig.set_overlapping_midi(mode);
    rig.set_cycle(Some((0, BAR)), cycles);
    rig.set_keyboard_transpose(2);
    if record {
        rig.record().unwrap();
    } else {
        rig.play();
    }
    let passes = if cycles { 3 } else { 1 };
    for pass in 0..passes {
        let time = rig.host_time();
        wait(&mut rig, 16);
        let key = 60 + pass;
        send(&rig, 1, time, Message::NoteOn { key, velocity: 90 });
        rig.play_live(LiveEvent::Sustain(true));
        send(&rig, 2, rig.host_time(), Message::PitchBend(-4096));
        wait(&mut rig, 160);
        send(&rig, 1, rig.host_time(), Message::ChannelPressure(100));
        let high = 72;
        let down = Message::NoteOn {
            key: high,
            velocity: 80,
        };
        send(&rig, 2, rig.host_time(), down);
        let expression = Message::Control {
            controller: 11,
            value: 80 + pass,
        };
        send(&rig, 2, rig.host_time(), expression);
        wait(&mut rig, 320);
        for (keyboard, key) in [(1, key), (2, high)] {
            let up = Message::NoteOff { key, velocity: 0 };
            send(&rig, keyboard, rig.host_time(), up);
        }
        wait(&mut rig, 160);
        rig.play_live(LiveEvent::Sustain(false));
        if cycles && pass < 2 {
            wait(&mut rig, 1344);
        }
    }
    rig.stop();
    if !record {
        rig.capture_midi().unwrap();
    }
    (rig, track)
}

#[test]
fn the_same_notes_controllers_and_takes_as_record() {
    for mode in OverlappingMidi::ALL {
        for cycles in [false, true] {
            let (a, first) = perform(mode, cycles, true);
            let (b, second) = perform(mode, cycles, false);
            let left = clip(&a, first);
            let right = clip(&b, second);
            assert_eq!(left.name, right.name);
            assert_eq!((left.start, left.end()), (right.start, right.end()));
            assert_eq!(
                a.project().performance(first),
                b.project().performance(second)
            );
            assert_eq!(
                events(a.project(), left.source),
                events(b.project(), right.source)
            );
            let folder = cycles && mode == OverlappingMidi::TakeFolder;
            let keys = heard(&b, second);
            assert_eq!(keys[0], if folder { 63 } else { 62 });
            assert!(keys.contains(&74));
            let controls = b.project().performance(second).controls;
            assert!(controls.iter().any(|c| c.kind == ControlKind::Pressure));
            let takes = |rig: &Rig, clip: &Clip| {
                let folder = rig.project().takes_of(clip);
                folder
                    .into_iter()
                    .flat_map(|f| &f.takes)
                    .map(|t| (t.name.clone(), events(rig.project(), t.source)))
                    .collect::<Vec<_>>()
            };
            let expected = takes(&a, left);
            if folder {
                assert_eq!(expected.len(), 3);
            }
            assert_eq!(expected, takes(&b, right));
        }
    }
}

#[test]
fn merge_snaps_to_the_cycle_start_even_before_the_jump() {
    for (record, jump) in [(true, false), (false, false), (false, true)] {
        let (mut rig, track) = keys();
        rig.core.preferences.input_quantize = Some(BEAT);
        rig.set_overlapping_midi(OverlappingMidi::Merge);
        rig.set_cycle(Some((0, 2 * BAR)), true);
        rig.play();
        wait(&mut rig, 3_520);
        if record {
            rig.record().unwrap();
        }
        wait(&mut rig, 320);
        let at = rig.playhead().round() as Ticks;
        tap(&mut rig, 60, 80);
        let length = rig.playhead().round() as Ticks - at;
        if jump {
            wait(&mut rig, 320);
        }
        rig.stop();
        if !record {
            rig.capture_midi().unwrap();
        }
        let notes = rig.project().performance(track).notes;
        assert_eq!(notes.len(), 1);
        assert_eq!((notes[0].start, notes[0].end), (0, length));
    }
}

#[test]
fn the_bars_spent_listening_are_left_out() {
    let (mut rig, track) = keys();
    rig.play();
    wait(&mut rig, 8_000);
    tap(&mut rig, 60, 1_600);
    wait(&mut rig, 5_000);
    rig.capture_midi().unwrap();
    let clip = clip(&rig, track);
    assert_eq!((clip.start, clip.end()), (4 * BAR, 5 * BAR));
}

pub(super) fn four_bars() -> (Rig, TrackId, SourceId, [NewNote; 4]) {
    let (mut rig, track) = keys();
    rig.set_overlapping_midi(OverlappingMidi::TakeFolder);
    rig.edit(|e| e.add_midi_clip(track, 0, 4 * BAR, "Old"))
        .unwrap();
    let old = clip(&rig, track).source;
    let notes = [0, 1, 2, 3].map(|bar| NewNote {
        start: bar * BAR,
        length: BEAT,
        key: 40 + bar as u8,
        velocity: 90,
        hold: Default::default(),
    });
    rig.edit(|e| e.add_notes(old, &notes)).unwrap();
    (rig, track, old, notes)
}

#[test]
fn the_old_take_still_plays_on_both_sides_of_the_new_one() {
    let (mut rig, track, old, notes) = four_bars();
    rig.play();
    wait(&mut rig, 1_600);
    tap(&mut rig, 60, 1_000);
    wait(&mut rig, 5_000);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [40, 60, 42, 43]);
    let folder = rig.project().takes_of(clip(&rig, track)).unwrap();
    assert_eq!(folder.takes.len(), 2);
    assert_eq!(folder.takes[0].source, old);
    assert_eq!(events(rig.project(), old).0, notes);
}

#[test]
fn resetting_controllers_does_not_extend_a_take() {
    let (mut rig, track, _, _) = four_bars();
    rig.play();
    wait(&mut rig, 160);
    tap(&mut rig, 60, 160);
    wait(&mut rig, 6_000);
    let reset = Message::Control {
        controller: 121,
        value: 0,
    };
    send(&rig, 1, rig.host_time(), reset);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [40, 60, 41, 42, 43]);
}

#[test]
fn the_grid_and_overlap_at_capture_apply_across_a_tempo_change() {
    let (mut rig, track, _, _) = four_bars();
    rig.set_overlapping_midi(OverlappingMidi::Merge);
    rig.play();
    wait(&mut rig, 400);
    tap(&mut rig, 60, 160);
    rig.edit(|e| e.set_bpm(Bpm::new(60.).unwrap())).unwrap();
    rig.tick();
    wait(&mut rig, 1_000);
    tap(&mut rig, 64, 160);
    rig.stop();
    rig.core.preferences.input_quantize = Some(BEAT);
    rig.set_overlapping_midi(OverlappingMidi::TakeFolder);
    rig.capture_midi().unwrap();
    assert!(clip(&rig, track).chosen.is_some());
    let notes = rig.project().performance(track).notes;
    let at = |key| notes.iter().find(|n| n.key == key).unwrap().start;
    assert_eq!((at(60), at(64)), (BEAT, 2 * BEAT));
}

#[test]
fn an_early_downbeat_brings_the_pedal_but_a_short_note_stays_before_the_line() {
    for mode in OverlappingMidi::ALL {
        for short in [false, true] {
            let (mut rig, track) = keys();
            rig.set_overlapping_midi(mode);
            rig.play();
            wait(&mut rig, 1_904);
            rig.play_live(LiveEvent::Sustain(true));
            wait(&mut rig, 48);
            let at = rig.playhead().round() as Ticks;
            tap(&mut rig, 60, if short { 16 } else { 320 });
            rig.play_live(LiveEvent::Sustain(false));
            rig.capture_midi().unwrap();
            assert_eq!(clip(&rig, track).start, if short { 0 } else { BAR });
            let played = rig.project().performance(track);
            assert_eq!(played.notes[0].start, if short { at } else { BAR });
            if !short {
                assert_eq!(played.controls[0].tick, BAR);
            }
        }
    }
}

#[test]
fn a_key_and_a_pedal_already_down_at_play() {
    let (mut rig, track) = keys();
    on(&mut rig, 48);
    rig.play_live(LiveEvent::Sustain(true));
    rig.play_from(BAR);
    wait(&mut rig, 500);
    off(&mut rig, 48);
    wait(&mut rig, 500);
    rig.capture_midi().unwrap();
    let played = rig.project().performance(track);
    assert_eq!(played.notes[0].start, BAR);
    assert_eq!(
        (played.controls[0].tick, played.controls[0].amount),
        (BAR, 1.)
    );
    let end = rig.playhead().round() as Ticks;
    assert_eq!(played.controls.last().unwrap().tick, end);
}

#[test]
fn a_key_left_on_another_instrument_at_play_does_not_count() {
    let (mut rig, first) = keys();
    let (other, _) = rig.add_instrument("Pad");
    rig.select_track(Some(first));
    rig.play_live(LiveEvent::Sustain(true));
    on(&mut rig, 60);
    rig.select_track(Some(other));
    rig.play();
    wait(&mut rig, 500);
    off(&mut rig, 60);
    nothing(&mut rig);
    rig.select_track(Some(first));
    tap(&mut rig, 64, 160);
    rig.play_live(LiveEvent::Sustain(false));
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, first), [64]);
    let controls = rig.project().performance(first).controls;
    assert_eq!(controls[0].amount, 1.);
}

#[test]
fn a_keyboard_still_counts_while_the_mouse_holds_a_pad() {
    let (mut rig, track) = keys();
    let (pad, slot) = rig.add_instrument("Pad");
    rig.select_track(Some(track));
    rig.play();
    wait(&mut rig, 160);
    rig.play_pad(slot, 48, None).unwrap();
    let key = 60;
    let down = Message::NoteOn { key, velocity: 90 };
    send(&rig, 1, rig.host_time(), down);
    wait(&mut rig, 160);
    rig.release_pad(slot, 48);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60]);
    assert!(heard(&rig, pad).is_empty());
}

#[test]
fn a_typed_key_can_go_up_while_the_mouse_holds_a_pad() {
    let (mut rig, track) = keys();
    let (_, slot) = rig.add_instrument("Pad");
    rig.select_track(Some(track));
    rig.play();
    wait(&mut rig, 160);
    on(&mut rig, 60);
    wait(&mut rig, 160);
    rig.play_pad(slot, 48, None).unwrap();
    off(&mut rig, 60);
    let at = rig.playhead().round() as Ticks;
    wait(&mut rig, 320);
    rig.release_pad(slot, 48);
    rig.capture_midi().unwrap();
    let notes = rig.project().performance(track).notes;
    assert_eq!((notes.len(), notes[0].end), (1, at));
}

#[test]
fn a_key_or_pedal_held_during_capture_is_not_captured_twice() {
    for mode in OverlappingMidi::ALL {
        let (mut rig, track) = keys();
        rig.set_overlapping_midi(mode);
        rig.play();
        wait(&mut rig, 100);
        rig.play_live(LiveEvent::Sustain(true));
        on(&mut rig, 60);
        wait(&mut rig, 500);
        rig.capture_midi().unwrap();
        wait(&mut rig, 500);
        nothing(&mut rig);
        off(&mut rig, 60);
        nothing(&mut rig);
        rig.play_live(LiveEvent::Sustain(false));
        nothing(&mut rig);
        assert_eq!(heard(&rig, track), [60]);
    }
}

#[test]
fn a_key_held_through_a_capture_is_not_in_the_next_one() {
    let (mut rig, track) = keys();
    rig.play();
    wait(&mut rig, 160);
    on(&mut rig, 60);
    wait(&mut rig, 160);
    rig.capture_midi().unwrap();
    tap(&mut rig, 64, 160);
    wait(&mut rig, 160);
    off(&mut rig, 60);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60, 64]);
}

#[test]
fn a_selected_stack_goes_on_playing_its_instruments() {
    let (mut rig, first) = keys();
    let layers = [rig.add_instrument("Pad").0, rig.add_instrument("Bells").0];
    let summing = moss_project_model::StackKind::Summing;
    let stack = rig.create_track_stack(&layers, summing, "", None).unwrap();
    rig.select_track(Some(first));
    rig.play();
    wait(&mut rig, 160);
    tap(&mut rig, 60, 160);
    rig.select_track(Some(stack));
    rig.capture_midi().unwrap();
    let recorded = rig.tick().recorded;
    assert_eq!(recorded.regions.len(), 1);
    assert!(recorded.tracks.contains(&stack));
}

#[test]
fn a_controller_alone_counts_and_the_next_capture_inherits_the_pedal() {
    let (mut rig, track) = keys();
    rig.play();
    wait(&mut rig, 160);
    rig.play_live(LiveEvent::Sustain(true));
    wait(&mut rig, 160);
    rig.capture_midi().unwrap();
    wait(&mut rig, 320);
    let at = rig.playhead().round() as Ticks;
    tap(&mut rig, 60, 160);
    rig.play_live(LiveEvent::Sustain(false));
    rig.capture_midi().unwrap();
    let played = rig.project().performance(track);
    let down: Vec<_> = played.controls.iter().filter(|c| c.amount == 1.).collect();
    assert_eq!(down.len(), 2);
    assert_eq!(down[1].tick, at);
}

#[test]
fn listening_through_many_cycles_does_not_fill_the_log() {
    let (mut rig, track) = keys();
    rig.recording.capture.limit = Some(2);
    rig.set_cycle(Some((0, BEAT)), true);
    rig.play();
    for _ in 0..6 {
        wait(&mut rig, 520);
    }
    tap(&mut rig, 60, 160);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60]);
    assert!(rig.tick().notices.is_empty());
}

fn last_pass(record: bool, wait_after: u64) -> Vec<u8> {
    let (mut rig, track) = keys();
    rig.set_overlapping_midi(OverlappingMidi::TakeFolder);
    rig.set_cycle(Some((0, 4 * BAR)), true);
    if record {
        rig.record().unwrap();
    } else {
        rig.play();
    }
    wait(&mut rig, 80);
    tap(&mut rig, 60, 400);
    wait(&mut rig, 7_600);
    tap(&mut rig, 64, 400);
    wait(&mut rig, wait_after);
    rig.stop();
    if !record {
        rig.capture_midi().unwrap();
    }
    heard(&rig, track)
}

#[test]
fn the_last_pass_plays_unless_playback_ended_in_its_first_bar() {
    for (wait, key) in [(500, 60), (4_500, 64)] {
        let recorded = last_pass(true, wait);
        assert_eq!(recorded, [key]);
        assert_eq!(last_pass(false, wait), recorded);
    }
}

#[test]
fn each_jump_remembers_its_own_cycle() {
    let (mut rig, track) = keys();
    rig.set_cycle(Some((0, BAR)), true);
    rig.play();
    wait(&mut rig, 1_600);
    on(&mut rig, 60);
    wait(&mut rig, 800);
    off(&mut rig, 60);
    rig.set_cycle(Some((BAR, 2 * BAR)), true);
    wait(&mut rig, 3_200);
    on(&mut rig, 64);
    wait(&mut rig, 800);
    off(&mut rig, 64);
    tap(&mut rig, 67, 160);
    rig.capture_midi().unwrap();
    let notes = rig.project().performance(track).notes;
    let end = |key| notes.iter().find(|n| n.key == key).unwrap().end;
    assert_eq!((end(60), end(64)), (BAR, 2 * BAR));
}

#[test]
fn a_new_play_or_seek_forgets_even_late_notes_but_stop_and_move_keeps_them() {
    let (mut rig, track) = keys();
    rig.play();
    wait(&mut rig, 160);
    tap(&mut rig, 60, 160);
    rig.stop();
    rig.play();
    wait(&mut rig, 160);
    nothing(&mut rig);
    let old = rig.host_time();
    tap(&mut rig, 61, 160);
    rig.seek(0);
    wait(&mut rig, 160);
    send(
        &rig,
        1,
        old,
        Message::NoteOn {
            key: 62,
            velocity: 80,
        },
    );
    send(
        &rig,
        1,
        old,
        Message::NoteOff {
            key: 62,
            velocity: 0,
        },
    );
    tap(&mut rig, 63, 160);
    rig.stop();
    rig.seek(8 * BAR);
    wait(&mut rig, 160);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [63]);
}

#[test]
fn stopping_local_playback_keeps_the_last_keys_in_the_queue() {
    use crate::Audition;

    let (mut rig, track) = keys();
    rig.local_transport(Audition::Play(Some(0))).unwrap();
    wait(&mut rig, 160);
    let down = Message::NoteOn {
        key: 60,
        velocity: 80,
    };
    send(&rig, 1, rig.host_time(), down);
    rig.let_pass(Duration::from_millis(160));
    rig.local_transport(Audition::Stop).unwrap();
    rig.capture_midi().unwrap();
    let played = rig.project().performance(track);
    assert_eq!(played.notes[0].key, 60);
    assert!(played.notes[0].end - played.notes[0].start > BEAT / 4);
}

/// Four seconds, on a track of its own.
fn add_file(rig: &mut Rig) -> moss_project_model::FileHash {
    use moss_media_files::{Format, write_wav};

    let path = rig.folder().join("Take.wav");
    write_wav(&path, &[0.25; 192_000], SAMPLE_RATE, 1, Format::Float32).unwrap();
    rig.import_audio(&path, None, 0).unwrap();
    rig.until("the import", |s| s.project().clips().len() == 1);
    let source = rig.project().clips().next().unwrap().source;
    rig.project().recording(source).unwrap().file
}

#[test]
fn a_file_that_ends_the_song_keeps_the_last_keys_like_stop() {
    let kept = [false, true].map(|with_file| {
        let (mut rig, track) = keys();
        let file = add_file(&mut rig);
        rig.play();
        wait(&mut rig, 160);
        let down = |key| Message::NoteOn { key, velocity: 80 };
        send(&rig, 1, rig.host_time(), down(60));
        wait(&mut rig, 160);
        // The rest is still in the queue.
        send(&rig, 1, rig.host_time(), down(64));
        rig.let_pass(Duration::from_millis(160));
        if with_file {
            rig.play_file(file, 0).unwrap();
        } else {
            rig.stop();
        }
        wait(&mut rig, 160);
        tap(&mut rig, 72, 160);
        rig.capture_midi().unwrap();
        rig.tick();
        assert_eq!(rig.listening().is_some(), with_file);
        let notes = rig.project().performance(track).notes;
        let notes = notes.iter().map(|note| (note.key, note.start, note.end));
        notes.collect::<Vec<_>>()
    });
    assert_eq!(kept[0].len(), 2);
    assert_eq!(kept[0], kept[1]);
}

#[test]
fn what_is_played_to_a_file_from_rest_is_not_captured() {
    let (mut rig, track) = keys();
    let file = add_file(&mut rig);
    let along = |rig: &mut Rig, key| {
        rig.play_file(file, 0).unwrap();
        wait(rig, 160);
        tap(rig, key, 160);
        assert!(rig.listening().unwrap().frame > Some(0));
    };
    along(&mut rig, 72);
    nothing(&mut rig);
    assert!(rig.listening().is_some());
    rig.stop();

    // The last performance to the song is still there, as after Stop.
    rig.play();
    wait(&mut rig, 160);
    tap(&mut rig, 60, 160);
    wait(&mut rig, 160);
    rig.stop();
    along(&mut rig, 73);
    // A key that is down when the song begins counts, but not when it was struck.
    on(&mut rig, 74);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60]);
    assert!(rig.listening().is_some());
    rig.play();
    assert!(rig.listening().is_none());
    wait(&mut rig, 160);
    off(&mut rig, 74);
    wait(&mut rig, 160);
    rig.stop();
    rig.capture_midi().unwrap();
    assert!(heard(&rig, track).contains(&74));
}

#[test]
fn with_no_position_only_a_release_counts_at_the_last_place_heard() {
    let (mut rig, track) = keys();
    rig.play();
    wait(&mut rig, 160);
    on(&mut rig, 60);
    wait(&mut rig, 320);
    let end = rig.playhead().round() as Ticks;
    let session: &mut crate::Session = &mut rig;
    for (key, kind) in [(61, NoteKind::On { velocity: 1. }), (60, NoteKind::Off)] {
        let played = Played {
            kind,
            key,
            from: None,
            heard: None,
        };
        session.recording.play(&session.core, &played);
    }
    wait(&mut rig, 320);
    rig.capture_midi().unwrap();
    let notes = rig.project().performance(track).notes;
    assert_eq!(notes.len(), 1);
    assert_eq!((notes[0].key, notes[0].end), (60, end));
}

#[test]
fn the_tracks_that_heard_it_get_it_even_if_one_is_gone() {
    let (mut rig, first) = keys();
    let (other, _) = rig.add_instrument("Pad");
    let empty = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Empty", None))
        .unwrap();
    rig.select_track(Some(empty));
    rig.play();
    wait(&mut rig, 160);
    tap(&mut rig, 50, 160);
    assert!(rig.audition(Some(first)));
    tap(&mut rig, 51, 160);
    rig.audition(None);
    nothing(&mut rig);
    rig.select_track(Some(first));
    on(&mut rig, 52);
    wait(&mut rig, 160);
    rig.select_track(Some(other));
    off(&mut rig, 52);
    tap(&mut rig, 53, 160);
    rig.edit(|e| e.delete_tracks(&[first])).unwrap();
    rig.tick();
    rig.capture_midi().unwrap();
    let tracks = rig.project().tracks_in_order();
    let new = tracks.iter().find(|t| t.name == "Organ").unwrap().id;
    assert_ne!(new, first);
    assert_eq!(heard(&rig, new), [52]);
    assert_eq!(heard(&rig, other), [53]);
    assert!(heard(&rig, empty).is_empty());
}

// Undo retains deleted sources and folder members for redo. Check all reachable
// objects, including IDs and the contents of unselected takes.
pub(super) fn undo_and_redo(rig: &mut Rig, before: &Project) {
    let after = rig.project().clone();
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Record");
    let p = rig.project();
    assert_eq!(p.tracks_in_order(), before.tracks_in_order());
    for track in before.tracks_in_order() {
        assert_eq!(p.slots(track.id), before.slots(track.id));
        assert_eq!(p.performance(track.id), before.performance(track.id));
    }
    assert_eq!(p.tempo(), before.tempo());
    assert_eq!(p.bars(), before.bars());
    assert_eq!(p.end(), before.end());
    assert!(p.clips().eq(before.clips()));
    for c in p.clips() {
        assert_eq!(p.takes_of(c), before.takes_of(c));
        assert_eq!(p.saved_midi_takes(c), before.saved_midi_takes(c));
        assert_eq!(p.source(c.source), before.source(c.source));
        assert_eq!(p.notes(c.source), before.notes(c.source));
        assert_eq!(p.controls(c.source), before.controls(c.source));
    }
    rig.redo(UndoScope::Edits).unwrap();
    assert_eq!(rig.project(), &after);
}

#[test]
fn layers_are_private_until_capture_and_undo_together() {
    let (mut rig, first) = keys();
    let (other, _) = rig.add_instrument("Pad");
    for track in [first, other] {
        rig.arm_track(track, true);
    }
    // The plug-ins' first settings are changes of their own.
    rig.until("both instruments saved", |s| {
        [first, other]
            .into_iter()
            .all(|track| s.project().instrument(track).unwrap().state.is_some())
    });
    let changes = rig.editor().unsent().count();
    rig.play();
    wait(&mut rig, 160);
    tap(&mut rig, 60, 320);
    assert_eq!(rig.editor().unsent().count(), changes);
    assert!(rig.recording().is_empty());
    let folder = rig.song().join("unfinished");
    assert_eq!(std::fs::read_dir(&folder).map_or(0, Iterator::count), 0);
    let before = rig.project().clone();
    let clips = rig.capture_midi_for(None).unwrap();
    assert_eq!(clips.len(), 2);
    assert_eq!(rig.editor().unsent().count(), changes + 1);
    let recorded = rig.tick().recorded;
    assert_eq!(recorded.regions, clips);
    assert_eq!(recorded.tracks.len(), 2);
    undo_and_redo(&mut rig, &before);
    for track in [first, other] {
        assert_eq!(heard(&rig, track), [60]);
    }
    assert_eq!(std::fs::read_dir(folder).map_or(0, Iterator::count), 0);
}

/// Each gets the changes of the other.
pub(super) fn sync(a: &mut Rig, b: &mut Rig) {
    let next = a.editor().seen() + 1;
    let changes: Vec<_> = a
        .editor()
        .unsent()
        .chain(b.editor().unsent())
        .cloned()
        .collect();
    for rig in [a, b] {
        let editor = &mut rig.core.editor;
        editor
            .receive((next..).zip(changes.iter().cloned()))
            .unwrap();
        editor.settle_crossings().unwrap();
    }
}

#[test]
fn an_agents_capture_survives_a_concurrent_region_deletion() {
    let (mut a, track) = keys();
    let mut b = Rig::new("Other");
    let region = a.edit(|e| e.add_midi_clip(track, 0, BAR, "")).unwrap();
    sync(&mut a, &mut b);
    a.set_overlapping_midi(OverlappingMidi::Merge);
    a.play();
    wait(&mut a, 160);
    tap(&mut a, 60, 160);
    let by = a.agent_edit("Helper", "Keep verse");
    assert_eq!(a.capture_midi_for(Some(by)).unwrap(), [region]);
    b.edit(|e| e.delete_clips(&[region])).unwrap();
    sync(&mut a, &mut b);
    // The recovery is itself a change.
    sync(&mut a, &mut b);
    for rig in [&a, &b] {
        assert_eq!(heard(rig, track), [60]);
    }
}

pub(super) fn arm_with_aliases(rig: &mut Rig, first: TrackId) -> TrackId {
    let (track, _) = rig.add_instrument("Pad");
    let copies: Vec<_> = rig
        .project()
        .clips_on(first)
        .map(|c| ClipTarget {
            clip: c.id,
            track,
            start: c.start,
        })
        .collect();
    if !copies.is_empty() {
        rig.edit(|e| e.copy_clips(&copies, true)).unwrap();
    }
    rig.arm_track(first, true);
    rig.arm_track(track, true);
    track
}

#[test]
fn two_armed_aliases_each_get_one_copy_in_the_agents_step() {
    let (mut rig, first) = keys();
    rig.edit(|e| e.add_midi_clip(first, 0, BAR, "")).unwrap();
    let other = arm_with_aliases(&mut rig, first);
    rig.play();
    wait(&mut rig, 160);
    tap(&mut rig, 60, 160);
    let by = rig.agent_edit("Helper", "Keep verse");
    let agent = by.agent.clone();
    let clips = rig.capture_midi_for(Some(by)).unwrap();
    assert_eq!(clips.len(), 2);
    let change = rig.editor().unsent().last().unwrap();
    assert_eq!(change.author.agent, Some(agent));
    assert_eq!(change.label, "Record");
    let step = change.id;
    assert_ne!(clip(&rig, first).source, clip(&rig, other).source);
    for track in [first, other] {
        assert_eq!(events(rig.project(), clip(&rig, track).source).0.len(), 1);
    }
    rig.undo_changes(&[step]).unwrap();
    assert_eq!(clip(&rig, first).source, clip(&rig, other).source);
}

#[test]
fn a_correction_at_the_jump_counts_a_pass_and_one_at_a_bar_line_does_not() {
    let (mut rig, track) = keys();
    rig.set_cycle(Some((0, 2 * BAR)), true);
    rig.set_overlapping_midi(OverlappingMidi::TakeFolder);
    // The second pass begins before the place where playback began.
    rig.core.play_from(BAR / 2);
    wait(&mut rig, 760);
    tap(&mut rig, 60, 160);
    rig.core.correct_playback(BAR);
    wait(&mut rig, 160);
    tap(&mut rig, 61, 160);
    wait(&mut rig, 1_600);
    rig.core.correct_playback(0);
    wait(&mut rig, 160);
    tap(&mut rig, 62, 160);
    rig.capture_midi().unwrap();
    let folder = rig.project().takes_of(clip(&rig, track)).unwrap();
    assert_eq!(folder.takes.len(), 2);
    assert_eq!(heard(&rig, track), [60, 61]);
    // The engine still counts the first pass, but this is no count-in.
    tap(&mut rig, 64, 160);
    rig.capture_midi().unwrap();
}

#[test]
fn a_cut_log_keeps_the_pedal_and_says_what_happened() {
    let (mut rig, track) = keys();
    rig.recording.capture.limit = Some(2);
    rig.play();
    wait(&mut rig, 160);
    rig.play_live(LiveEvent::Sustain(true));
    tap(&mut rig, 50, 160);
    tap(&mut rig, 60, 160);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60]);
    let controls = rig.project().performance(track).controls;
    assert_eq!(controls[0].kind, ControlKind::Controller(64));
    assert_eq!(controls[0].amount, 1.);
    assert!(
        texts(&rig.tick())
            .iter()
            .any(|n| { n == "You played for so long that only the newest part was captured." })
    );
}

#[test]
fn punching_out_during_count_in_keeps_only_what_reaches_the_start() {
    for from in [0, 4 * BAR] {
        let (mut rig, track) = keys();
        rig.core.preferences.count_in_bars = 1;
        rig.seek(from);
        rig.record().unwrap();
        wait(&mut rig, 320);
        rig.record().unwrap();
        tap(&mut rig, 48, 160);
        on(&mut rig, 60);
        // A pedal a little before the start makes no bar of its own.
        wait(&mut rig, 1_424);
        rig.play_live(LiveEvent::Sustain(true));
        wait(&mut rig, 48);
        rig.play_live(LiveEvent::Sustain(false));
        wait(&mut rig, 368);
        off(&mut rig, 60);
        let at = rig.playhead().round() as Ticks;
        tap(&mut rig, 64, 160);
        rig.capture_midi().unwrap();
        assert_eq!(heard(&rig, track), [60, 64]);
        let notes = rig.project().performance(track).notes;
        assert_eq!((notes[0].start, notes[0].end), (from, at));
        assert_eq!(notes[1].start, at);
        assert_eq!(clip(&rig, track).start, from);
        assert!(rig.project().controls(clip(&rig, track).source).is_empty());
    }
}

#[test]
fn recording_forgets_what_came_before_and_punch_out_begins_again() {
    let (mut rig, track) = keys();
    rig.play();
    wait(&mut rig, 160);
    tap(&mut rig, 50, 160);
    rig.record().unwrap();
    on(&mut rig, 60);
    wait(&mut rig, 320);
    assert_eq!(
        rig.capture_midi().unwrap_err().to_string(),
        "Recording is on. Press R to end it."
    );
    rig.record().unwrap();
    wait(&mut rig, 320);
    off(&mut rig, 60);
    nothing(&mut rig);
    tap(&mut rig, 62, 160);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60, 62]);
}

#[test]
fn an_oversized_agent_capture_leaves_the_notes_for_the_player() {
    let (mut rig, track) = keys();
    rig.play();
    wait(&mut rig, 160);
    tap(&mut rig, 60, 160);
    rig.stop();
    // The region inherits the track name. No need to play thousands of notes.
    let name = "x".repeat(crate::MAX_CHANGE);
    rig.edit(|e| e.rename_track(track, &name)).unwrap();
    let before = rig.editor().history_len();
    let by = rig.agent_edit("Helper", "Keep verse");
    let error = rig.capture_midi_for(Some(by)).unwrap_err().to_string();
    assert!(
        error.contains("too large to share as one change"),
        "{error}"
    );
    assert_eq!(rig.editor().history_len(), before);
    assert!(rig.project().clips().next().is_none());
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60]);
}

#[test]
fn a_failed_capture_can_be_retried_with_more_notes() {
    let (mut rig, track) = keys();
    rig.play();
    wait(&mut rig, 160);
    tap(&mut rig, 60, 160);
    rig.recording.disk_is_full = true;
    assert!(rig.capture_midi().is_err());
    assert_eq!(rig.project().clips().len(), 0);
    rig.recording.disk_is_full = false;
    tap(&mut rig, 62, 160);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60, 62]);
}

#[test]
fn an_unfinished_or_refused_recording_leaves_the_log_alone() {
    let (mut rig, track) = keys();
    let voice = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let mut mic = rig.use_offline_input(1);
    rig.arm_track(voice, true);
    rig.arm_track(track, true);
    rig.record().unwrap();
    let at = rig.host_time();
    let frames = rig.let_pass(Duration::from_millis(160)).len() / 2;
    mic.feed(&vec![0.2; frames], at);
    rig.record().unwrap();
    on(&mut rig, 60);
    let error = rig.capture_midi().unwrap_err().to_string();
    assert!(error.contains("still being written"), "{error}");
    rig.recording.disk_is_full = true;
    mic.feed(&[0.2; 4800], rig.host_time());
    rig.until("disk refused", |s| s.recording.is_refused());
    off(&mut rig, 60);
    let error = rig.capture_midi().unwrap_err().to_string();
    assert!(error.contains("The disk is full"), "{error}");
    rig.recording.disk_is_full = false;
    wait(&mut rig, 1_200);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60]);
}

#[test]
fn a_captured_note_plays_on_the_next_pass_even_before_the_next_tick() {
    let (mut rig, _) = keys();
    rig.set_cycle(Some((0, BAR)), true);
    rig.play();
    wait(&mut rig, 80);
    tap(&mut rig, 60, 320);
    wait(&mut rig, 1_520);
    rig.capture_midi().unwrap();
    assert!(peak(&rig.advance(Duration::from_millis(400))) > 0.01);
}

#[test]
fn a_key_already_down_is_not_lost_when_playback_begins_just_before_a_bar_line() {
    for mode in OverlappingMidi::ALL {
        let (mut rig, track) = keys();
        rig.set_overlapping_midi(mode);
        on(&mut rig, 48);
        rig.play_from(BAR - BEAT / 10);
        wait(&mut rig, 144);
        off(&mut rig, 48);
        rig.capture_midi().unwrap();
        let notes = rig.project().performance(track).notes;
        assert_eq!((notes.len(), notes[0].start), (1, BAR - BEAT / 10));
    }
}

#[test]
fn what_arrives_late_or_after_a_step_back_can_come_before_the_first_note() {
    for steps_back in [false, true] {
        let (mut rig, track) = keys();
        rig.set_cycle(Some((0, 2 * BAR)), true);
        rig.play();
        wait(&mut rig, 1_200);
        let at = rig.host_time();
        wait(&mut rig, 32);
        let first = rig.playhead().round() as Ticks;
        tap(&mut rig, 60, 160);
        if steps_back {
            rig.core.correct_playback(BEAT);
            wait(&mut rig, 160);
            tap(&mut rig, 64, 160);
        } else {
            let key = 64;
            send(&rig, 2, at, Message::NoteOn { key, velocity: 90 });
            send(
                &rig,
                2,
                rig.host_time(),
                Message::NoteOff { key, velocity: 0 },
            );
        }
        rig.capture_midi().unwrap();
        let notes = rig.project().performance(track).notes;
        assert_eq!(heard(&rig, track), [64, 60]);
        assert!(notes[0].start < first - 16);
        assert_eq!(notes[1].start, first);
    }
}

#[test]
fn a_key_held_past_the_place_where_it_all_began_keeps_its_length() {
    for record in [true, false] {
        let (mut rig, track) = keys();
        rig.set_overlapping_midi(OverlappingMidi::Merge);
        rig.edit(|e| e.add_midi_clip(track, 0, BEAT, "")).unwrap();
        rig.set_cycle(Some((0, BAR)), true);
        rig.play();
        wait(&mut rig, 1_000);
        if record {
            rig.record().unwrap();
        }
        tap(&mut rig, 60, 160);
        wait(&mut rig, 1_340);
        let from = rig.playhead().round() as Ticks;
        tap(&mut rig, 61, 1_000);
        let to = rig.playhead().round() as Ticks;
        rig.stop();
        if !record {
            rig.capture_midi().unwrap();
        }
        let notes = rig.project().performance(track).notes;
        let held = notes.iter().find(|n| n.key == 61).unwrap();
        assert!(from < BAR / 2 && BAR / 2 < to);
        assert_eq!((held.start, held.end), (from, to), "{record}");
    }
}

#[test]
fn a_last_movement_behind_the_old_region_is_heard() {
    let (mut rig, track, _, _) = four_bars();
    rig.set_overlapping_midi(OverlappingMidi::Merge);
    rig.play_from(3 * BAR);
    wait(&mut rig, 1_000);
    tap(&mut rig, 60, 160);
    wait(&mut rig, 1_500);
    let expression = Message::Control {
        controller: 11,
        value: 127,
    };
    send(&rig, 1, rig.host_time(), expression);
    wait(&mut rig, 500);
    rig.capture_midi().unwrap();
    let controls = rig.project().performance(track).controls;
    assert_eq!(controls.last().map(|c| c.amount), Some(1.));
}

#[test]
fn a_full_log_fits_into_one_change_of_a_shared_song() {
    let (mut rig, _) = keys();
    rig.play();
    wait(&mut rig, 160);
    let mut played = Played {
        heard: rig.core.engine.heard_at(rig.host_time()),
        kind: NoteKind::PitchBend(0.),
        key: 0,
        from: None,
    };
    for i in 0..capture::LIMIT {
        played.heard.as_mut().unwrap().tick += 100.;
        played.kind = NoteKind::PitchBend((i % 100) as f32 / 100.);
        let tracks = rig.recording.live_tracks.clone();
        let session: &mut crate::Session = &mut rig;
        (session.recording.capture).play(&session.core, &played, Some(&tracks));
    }
    let by = rig.agent_edit("Helper", "Keep all");
    rig.capture_midi_for(Some(by)).unwrap();
}

#[test]
fn a_wheel_turned_before_comes_with_the_first_note_on_the_grid() {
    for mode in OverlappingMidi::ALL {
        let (mut rig, track) = keys();
        rig.set_overlapping_midi(mode);
        rig.core.preferences.input_quantize = Some(BEAT);
        let wheel = Message::Control {
            controller: 1,
            value: 127,
        };
        wait(&mut rig, 100);
        send(&rig, 1, rig.host_time(), wheel);
        rig.play();
        wait(&mut rig, 1_040);
        tap(&mut rig, 60, 160);
        rig.capture_midi().unwrap();
        let played = rig.project().performance(track);
        assert_eq!(played.notes[0].start, 2 * BEAT);
        assert_eq!(played.controls[0].tick, 2 * BEAT);
        if mode == OverlappingMidi::TakeFolder {
            // Behind the take the wheel is back at zero.
            let said = played.controls.iter().filter(|c| c.amount != 0.);
            assert_eq!(said.count(), 1);
        }
    }
}

#[test]
fn stop_releases_modulation_before_the_next_capture() {
    for (playing, tick) in [(true, true), (true, false), (false, true), (false, false)] {
        let (mut rig, track) = keys();
        rig.set_overlapping_midi(OverlappingMidi::Merge);
        if playing {
            rig.play();
        }
        wait(&mut rig, 160);
        send(
            &rig,
            1,
            rig.host_time(),
            Message::Control {
                controller: 1,
                value: 127,
            },
        );
        wait(&mut rig, 32);
        rig.stop();
        if tick {
            wait(&mut rig, 32);
        }
        rig.play_from(BAR);
        wait(&mut rig, 32);
        tap(&mut rig, 60, 160);
        rig.capture_midi().unwrap();
        let played = rig.project().performance(track);
        assert_eq!(played.notes.len(), 1);
        assert!(played.controls.is_empty(), "{playing} {tick}");
    }
}

#[test]
fn a_room_stop_then_play_between_ticks_does_not_carry_modulation_into_capture() {
    let (mut rig, track) = keys();
    rig.set_overlapping_midi(OverlappingMidi::Merge);
    rig.play();
    wait(&mut rig, 160);
    rig.play_live(LiveEvent::Modulation(1.));
    wait(&mut rig, 32);
    // Both room commands can be applied in the same tick.
    rig.core.stop_playing();
    rig.core.play_from(BAR);
    wait(&mut rig, 32);
    tap(&mut rig, 60, 160);
    rig.capture_midi().unwrap();
    let played = rig.project().performance(track);
    assert_eq!(played.notes.len(), 1);
    assert!(played.controls.is_empty());
}

#[test]
fn a_key_struck_just_before_playback_is_heard_counts_if_it_is_held() {
    for held in [false, true] {
        let (mut rig, track) = keys();
        wait(&mut rig, 100);
        let key = 60;
        let down = Message::NoteOn { key, velocity: 90 };
        send(&rig, 1, rig.host_time(), down);
        let up = Message::NoteOff { key, velocity: 0 };
        if !held {
            send(&rig, 1, rig.host_time(), up);
        }
        rig.play();
        wait(&mut rig, 500);
        if held {
            send(&rig, 1, rig.host_time(), up);
            rig.capture_midi().unwrap();
            let notes = rig.project().performance(track).notes;
            assert_eq!((notes.len(), notes[0].start), (1, 0));
        } else {
            nothing(&mut rig);
        }
    }
}

#[test]
fn a_wheel_turned_before_does_not_bring_back_what_was_trimmed_off() {
    let (mut rig, track, _, _) = four_bars();
    let left = BAR + BEAT + BEAT / 4;
    let id = clip(&rig, track).id;
    rig.edit(|e| e.trim_left(&[(id, left)])).unwrap();
    rig.edit(|e| e.trim_right(&[(id, 3 * BAR)])).unwrap();
    rig.set_overlapping_midi(OverlappingMidi::Merge);
    rig.core.preferences.input_quantize = Some(BEAT);
    let wheel = Message::Control {
        controller: 1,
        value: 127,
    };
    wait(&mut rig, 100);
    send(&rig, 1, rig.host_time(), wheel);
    rig.play_from(left);
    wait(&mut rig, 32);
    tap(&mut rig, 60, 160);
    rig.capture_midi().unwrap();
    assert_eq!(clip(&rig, track).start, left);
    assert_eq!(heard(&rig, track), [60, 42]);
}

#[test]
fn a_movement_at_the_end_does_not_cut_a_note_that_the_grid_would_move_there() {
    let (mut rig, track) = keys();
    rig.set_overlapping_midi(OverlappingMidi::Merge);
    rig.core.preferences.input_quantize = Some(BEAT);
    let id = rig
        .edit(|e| e.add_midi_clip(track, 0, 2 * BAR, ""))
        .unwrap();
    rig.edit(|e| e.trim_right(&[(id, BAR)])).unwrap();
    rig.play();
    wait(&mut rig, 1_808);
    tap(&mut rig, 60, 144);
    wait(&mut rig, 48);
    assert_eq!(rig.playhead().round() as Ticks, BAR);
    let expression = Message::Control {
        controller: 11,
        value: 127,
    };
    send(&rig, 1, rig.host_time(), expression);
    wait(&mut rig, 160);
    rig.capture_midi().unwrap();
    let played = rig.project().performance(track);
    let note = &played.notes[0];
    assert!(note.start < BAR && note.end - note.start > BEAT / 4);
    assert_eq!(played.controls.last().map(|c| c.amount), Some(1.));
}

#[test]
fn a_key_goes_up_on_the_track_that_was_left_meanwhile() {
    let (mut rig, first) = keys();
    let (other, _) = rig.add_instrument("Pad");
    rig.select_track(Some(first));
    rig.play();
    wait(&mut rig, 160);
    on(&mut rig, 60);
    wait(&mut rig, 160);
    rig.select_track(Some(other));
    tap(&mut rig, 64, 160);
    off(&mut rig, 60);
    let end = rig.playhead().round() as Ticks;
    wait(&mut rig, 500);
    rig.capture_midi().unwrap();
    let notes = rig.project().performance(first).notes;
    assert_eq!((notes.len(), notes[0].end), (1, end));
    assert_eq!(heard(&rig, other), [64]);
}

#[test]
fn a_cycle_switched_after_the_last_note_still_decides_where_the_grid_puts_it() {
    let start = |mode, cycles: bool, record: bool| {
        let (mut rig, track) = keys();
        rig.set_overlapping_midi(mode);
        rig.core.preferences.input_quantize = Some(BEAT);
        rig.set_cycle(Some((0, BAR)), !cycles);
        rig.play_from(BAR - BEAT / 2);
        wait(&mut rig, 16);
        if record {
            rig.record().unwrap();
        }
        wait(&mut rig, 64);
        tap(&mut rig, 60, 48);
        wait(&mut rig, 32);
        rig.set_cycle(Some((0, BAR)), cycles);
        wait(&mut rig, 16);
        wait(&mut rig, 624);
        rig.stop();
        if !record {
            rig.capture_midi().unwrap();
        }
        rig.project().performance(track).notes[0].start
    };
    for mode in OverlappingMidi::ALL {
        for cycles in [false, true] {
            let captured = start(mode, cycles, false);
            assert_eq!(captured, start(mode, cycles, true), "{mode:?} {cycles}");
            if !cycles {
                assert_eq!(captured, BAR);
            }
        }
    }
}

#[test]
fn a_wheel_turned_before_still_counts_after_an_old_movement() {
    let (mut rig, track) = keys();
    rig.set_overlapping_midi(OverlappingMidi::Merge);
    rig.core.preferences.input_quantize = Some(BEAT);
    let kind = ControlKind::Controller(1);
    let old = NewControl::new(2 * BEAT + BEAT / 8, kind, 0.);
    rig.edit(|e| e.record_midi(track, None, 0, BAR, &[], &[old]))
        .unwrap();
    let wheel = Message::Control {
        controller: 1,
        value: 127,
    };
    wait(&mut rig, 100);
    send(&rig, 1, rig.host_time(), wheel);
    rig.play_from(2 * BEAT + BEAT / 4);
    wait(&mut rig, 32);
    tap(&mut rig, 60, 160);
    wait(&mut rig, 192);
    tap(&mut rig, 62, 160);
    rig.capture_midi().unwrap();
    let played = rig.project().performance(track);
    let starts: Vec<_> = played.notes.iter().map(|n| n.start).collect();
    assert_eq!(starts, [2 * BEAT, 3 * BEAT]);
    for start in starts {
        let mut before = played.controls.iter().filter(|c| c.tick <= start);
        assert_eq!(before.next_back().map(|c| c.amount), Some(1.), "{start}");
    }
}

#[test]
fn what_a_frozen_track_refuses_can_be_captured_when_it_is_thawed() {
    let (mut rig, track) = keys();
    rig.play();
    wait(&mut rig, 160);
    tap(&mut rig, 60, 160);
    rig.stop();
    let freeze = |rig: &mut Rig, tracks: &[TrackId]| {
        rig.core.editor.set_frozen(tracks.iter().copied().collect());
    };
    freeze(&mut rig, &[track]);
    let error = rig.capture_midi().unwrap_err().to_string();
    assert_eq!(error, "“Organ” is frozen. Unfreeze it first.");
    assert!(heard(&rig, track).is_empty());
    freeze(&mut rig, &[]);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60]);
}
