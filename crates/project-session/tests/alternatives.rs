//! Going from one alternative of a song to another: it is like closing the song and opening it
//! with the other one, but the plug-ins and the sound go on.

#[path = "alternatives/random_songs.rs"]
mod random_songs;
mod support;

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use moss_media_files::{Store, write_wav};
use moss_midi_input::Message;
use moss_project_model::{
    Alternative, Automated, ChangeId, ControlKind, Field, FileHash, NewControl, NewNote, NewTake,
    NewTakes, Project, ProjectFolder, SlotId, TICKS_PER_QUARTER as BEAT, Ticks, TimeSignature,
    TrackId, TrackKind, UndoScope,
};
use moss_project_session::{
    AutomationMode, BounceRange, FinishedRecording, Format, GainMethod, GainProcess, GainTarget,
    MidiEvent, Preferences, SAMPLE_RATE, Session, SlotStatus,
};
use support::{FakePlugin, Rig, difference, effect, peak};

const BAR: Ticks = 4 * BEAT;
/// At 120 bpm.
const BAR_TIME: Duration = Duration::from_secs(2);
const BEAT_TIME: Duration = Duration::from_millis(500);
const MOMENT: Duration = Duration::from_millis(100);

// ---- a song -----------------------------------------------------------------

/// A song with an instrument that plays, and nothing else.
fn song() -> (Rig, TrackId, SlotId) {
    let mut rig = Rig::new("Anna");
    let (keys, organ) = rig.add_instrument("Keys");
    play_note(&mut rig, keys, 0, 4 * BAR, 60);
    wait(&mut rig);
    (rig, keys, organ)
}

fn play_note(rig: &mut Rig, track: TrackId, start: Ticks, length: Ticks, key: u8) {
    rig.edit(|e| {
        e.group("New Region", |e| {
            let clip = e.add_midi_clip(track, start, length, "")?;
            let source = e.project().clip(clip).unwrap().source;
            let note = NewNote {
                start: 0,
                length,
                key,
                velocity: 100,
                hold: Default::default(),
            };
            e.add_notes(source, &[note])
        })
    })
    .unwrap();
}

/// Until all plug-ins run with the settings of the song.
fn wait(rig: &mut Rig) {
    rig.until("the plug-ins are ready", |session| {
        let project = session.project();
        let strips = project.strips_in_order();
        let slots = strips.iter().flat_map(|track| project.slots(track.id));
        let mut plugins = slots.filter(|slot| slot.device.plugin().is_some());
        plugins.all(|slot| session.slot_state(slot.id).status == SlotStatus::Ready)
            && session.jobs().is_empty()
    });
}

/// Also gives other threads time to finish what nobody waits for.
fn rest(rig: &mut Rig) {
    for _ in 0..50 {
        rig.play_for(Duration::from_millis(10));
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Turns the knob of the only instrument, and waits until the song has it.
fn turn(rig: &mut Rig, knob: u8) -> Rc<FakePlugin> {
    let plugin = organ(rig);
    let state = |project: &Project| {
        let strips = project.strips_in_order();
        strips
            .iter()
            .find_map(|track| project.instrument(track.id)?.state)
    };
    let before = state(rig.project());
    plugin.turn_knob(knob);
    rig.until("the knob is in the song", |s| state(s.project()) != before);
    plugin
}

fn organ(rig: &Rig) -> Rc<FakePlugin> {
    let mut running = rig.plugins.running().into_iter();
    running.find(|it| it.plugin.is_instrument).unwrap()
}

/// When a plug-in says that somebody has moved a knob in its window.
fn nanos(rig: &Rig) -> u64 {
    let second = moss_audio_engine::host_time_from_nanos(1_000_000_000);
    (u128::from(rig.host_time()) * 1_000_000_000 / u128::from(second)) as u64
}

fn name(rig: &Rig) -> String {
    rig.editor().alternative_name()
}

fn log(rig: &Rig) -> Vec<u8> {
    std::fs::read(rig.song().join("changes.log")).unwrap()
}

// ---- what a person sees and hears ----------------------------------------------

#[derive(Debug, PartialEq)]
struct Shown {
    alternative: ChangeId,
    list: Vec<Alternative>,
    project: Project,
    history: Vec<String>,
    undo: Option<String>,
    redo: Option<String>,
    knobs: Vec<(String, u8)>,
    modes: Vec<AutomationMode>,
}

fn undo_label(rig: &Rig) -> Option<String> {
    rig.editor().undo_label(UndoScope::Edits).map(Into::into)
}

fn shown(rig: &Rig) -> Shown {
    let editor = rig.editor();
    let plugins = rig.plugins.running().into_iter();
    let mut knobs: Vec<_> = plugins
        .map(|it| (it.plugin.name.clone(), it.knob()))
        .collect();
    knobs.sort();
    let tracks = rig.project().strips_in_order();
    Shown {
        alternative: editor.alternative(),
        list: editor.alternatives(),
        project: rig.project().clone(),
        history: editor.history().into_iter().map(|it| it.label).collect(),
        undo: undo_label(rig),
        redo: editor.redo_label(UndoScope::Edits).map(Into::into),
        knobs,
        modes: tracks.iter().map(|t| rig.automation_mode(t.id)).collect(),
    }
}

/// The first bars, after silence.
fn listen(rig: &mut Rig) -> Vec<f32> {
    rig.stop();
    rig.play_for(BEAT_TIME);
    rig.play_from(0);
    let heard = rig.play_for(2 * BAR_TIME);
    rig.stop();
    rig.play_for(BEAT_TIME);
    heard
}

/// The song that is open now is the same as after closing and opening it.
#[track_caller]
fn assert_as_opened(rig: &mut Rig) {
    wait(rig);
    // Curves move the knobs, so listen before looking at them.
    let (heard, seen) = (listen(rig), shown(rig));
    rig.open();
    wait(rig);
    let opened = listen(rig);
    let again = shown(rig);
    assert_eq!((&again.history, &again.knobs), (&seen.history, &seen.knobs));
    assert_eq!(again, seen);
    assert!(difference(&heard, &opened) < 1e-3, "it sounds different");
}

#[test]
fn a_switch_is_like_closing_and_opening() {
    let (mut rig, keys, _) = song();
    let gain = rig.insert_plugin(keys, effect(), None).unwrap();
    wait(&mut rig);
    let slow = rig.new_alternative("Slow").unwrap();
    assert_eq!(name(&rig), "Slow");
    assert_as_opened(&mut rig);

    rig.edit(|e| e.rename_track(keys, "Lead")).unwrap();
    rig.edit(|e| e.set_bpm(moss_project_model::Bpm::new(90.0).unwrap()))
        .unwrap();
    rig.edit(|e| e.set_volume(keys, -12.0)).unwrap();
    turn(&mut rig, 200);
    let (pad, _) = rig.add_instrument("Pad");
    play_note(&mut rig, pad, BAR, BAR, 67);
    wait(&mut rig);
    let there = (listen(&mut rig), shown(&rig));

    rig.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(name(&rig), "Main");
    assert_as_opened(&mut rig);
    assert_eq!(rig.project().track(keys).unwrap().name, "Keys");
    assert_eq!(organ(&rig).knob(), 0);
    rig.remove_plugin(gain).unwrap();

    rig.open_alternative(slow).unwrap();
    wait(&mut rig);
    assert!(difference(&listen(&mut rig), &there.0) < 1e-3);
    assert_eq!(shown(&rig), there.1);
    assert_as_opened(&mut rig);
}

/// Each step is one that people do in a song, and after each switch it is as after opening.
#[test]
fn random_work_in_several_alternatives_stays_where_it_was_done() {
    for seed in 0..6_u64 {
        let mut dice = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) + 1;
        let mut roll = |sides: u64| {
            dice ^= dice << 13;
            dice ^= dice >> 7;
            dice ^= dice << 17;
            dice % sides
        };
        let (mut rig, keys, organ_slot) = song();
        rig.new_alternative("Other").unwrap();
        for step in 0..24 {
            let of = Automated::Parameter(organ_slot, 7);
            if rig.project().track(keys).is_none() {
                // Undo went back to before the track.
                rig.redo(UndoScope::Edits).unwrap();
                wait(&mut rig);
                continue;
            }
            match roll(9) {
                0 => organ(&rig).turn_knob(roll(256) as u8),
                1 => {
                    let (at, value) = (roll(8) as Ticks * BEAT, roll(100) as f64 / 100.0);
                    let known = |s: &moss_project_session::Session| {
                        s.plugin_parameters(organ_slot).is_some()
                    };
                    rig.until("the parameters", known);
                    // Only where a region is.
                    rig.edit(|e| e.add_points(of, &[(at, value)])).ok();
                }
                2 if !rig.project().points(of).is_empty() => {
                    rig.edit(|e| e.delete_automation(&[of])).unwrap();
                }
                3 => play_note(&mut rig, keys, roll(8) as Ticks * BEAT, BEAT, 50 + step),
                4 => drop(rig.undo(UndoScope::Edits)),
                5 => drop(rig.redo(UndoScope::Edits)),
                6 => {
                    let slots = rig.project().slots(keys).to_vec();
                    match slots.iter().find(|slot| !slot.device.is_instrument()) {
                        Some(slot) => rig.remove_plugin(slot.id).unwrap(),
                        None => drop(rig.insert_plugin(keys, effect(), None).unwrap()),
                    }
                }
                _ => {
                    let all = rig.editor().alternatives();
                    let open = rig.editor().alternative();
                    let to = all.iter().find(|it| it.id != open).unwrap().id;
                    if roll(2) == 0 {
                        rig.play_from(roll(4) as Ticks * BEAT);
                        rig.play_for(MOMENT);
                    }
                    rig.open_alternative(to).unwrap();
                    assert_as_opened(&mut rig);
                }
            }
            wait(&mut rig);
        }
    }
}

#[test]
fn playback_goes_on_at_the_same_bar() {
    let (mut rig, keys, _) = song();
    let waltz = rig.new_alternative("Waltz").unwrap();
    rig.edit(|e| e.set_signature(0, TimeSignature::new(3, 4)))
        .unwrap();
    rig.edit(|e| e.set_volume(keys, -6.0)).unwrap();
    rig.open_alternative(ChangeId::MAIN).unwrap();
    wait(&mut rig);
    rig.play_from(2 * BAR);
    rig.play_for(BEAT_TIME);
    let place = |rig: &Rig| {
        let at = rig.playhead() as Ticks;
        let bar = rig.project().bars().at(at);
        (bar.index, at - bar.start)
    };
    let (bar, beat) = place(&rig);
    assert_eq!(bar, 2);
    rig.open_alternative(waltz).unwrap();
    assert!(rig.transport().playing);
    rig.let_pass(Duration::from_millis(10));
    let (bar_there, beat_there) = place(&rig);
    assert_eq!(bar_there, 2);
    assert!((beat_there - beat).abs() < BEAT / 8, "{beat_there} {beat}");
    // The note that sounds there is heard at once, not only the next one.
    assert!(peak(&rig.play_for(MOMENT)) > 0.02);
    assert!(rig.transport().playing);

    // Also while nothing plays.
    rig.stop();
    rig.seek(9 * BEAT);
    rig.play_for(MOMENT);
    assert_eq!(place(&rig), (3, 0));
    rig.open_alternative(ChangeId::MAIN).unwrap();
    rig.play_for(MOMENT);
    assert_eq!(place(&rig), (3, 0));
    assert!(!rig.transport().playing);
}

// ---- what belongs to the song that is left ----------------------------------------

#[test]
fn rides_are_written_where_they_were_made() {
    let (mut rig, keys, slot) = song();
    let of = Automated::Volume(keys);
    let knob = Automated::Parameter(slot, 7);
    rig.until("the parameters", |s| s.plugin_parameters(slot).is_some());
    let slow = rig.new_alternative("Slow").unwrap();
    rig.set_automation_mode(&[keys], AutomationMode::Latch);
    rig.play_from(0);
    rig.play_for(BEAT_TIME);
    rig.hold(of, -20.0);
    use moss_project_session::ParameterEdit::{Moved, Touched};
    let plugin = organ(&rig);
    plugin.gesture(nanos(&rig), Touched(7));
    plugin.gesture(nanos(&rig), Moved(7, 0.5));
    rig.play_for(BEAT_TIME);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    assert!(rig.project().points(of).is_empty());
    assert!(rig.project().points(knob).is_empty());
    assert_eq!(rig.automation_mode(keys), AutomationMode::Read);
    // The hand is still there, but it holds nothing any more.
    rig.play_for(BEAT_TIME);
    rig.release(of).unwrap();
    rig.play_for(BEAT_TIME);
    assert!(rig.project().points(of).is_empty());
    rig.open_alternative(slow).unwrap();
    assert!(!rig.project().points(of).is_empty());
    assert!(!rig.project().points(knob).is_empty());
    assert_eq!(rig.automation_mode(keys), AutomationMode::Read);
}

/// Before and after a ride, a knob stays where it is in this song.
#[test]
fn a_ride_on_a_knob_does_not_begin_with_its_place_in_the_other_song() {
    use moss_project_session::ParameterEdit::Moved;
    let (mut rig, keys, slot) = song();
    let knob = Automated::Parameter(slot, 7);
    rig.until("the parameters", |s| s.plugin_parameters(slot).is_some());
    let plugin = organ(&rig);
    let turn = |rig: &mut Rig, value: f64| {
        let state = |s: &Session| s.project().slot(slot).unwrap().state;
        let before = state(rig);
        plugin.gesture(nanos(rig), Moved(7, value));
        rig.until("the knob is in the song", |s| state(s) != before);
    };
    turn(&mut rig, 0.2);
    rig.new_alternative("Slow").unwrap();
    turn(&mut rig, 0.8);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    wait(&mut rig);
    assert_eq!(plugin.knob(), 51);
    rig.set_automation_mode(&[keys], AutomationMode::Touch);
    rig.play_from(0);
    rig.play_for(BEAT_TIME);
    plugin.gesture(nanos(&rig), Moved(7, 0.5));
    rig.play_for(BAR_TIME);
    rig.stop();
    rig.tick();
    let curve = rig.project().curve(knob).unwrap();
    let ends = [0, 3 * BAR].map(|tick| (curve.at(tick as f64) * 255.0).round());
    assert_eq!(ends, [51.0, 51.0]);
}

/// The hand is still on the fader, but the group is not in this song.
#[test]
fn a_held_fader_takes_no_group_along_from_the_song_that_is_left() {
    let (mut rig, keys, _) = song();
    let voice = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    rig.new_alternative("Slow").unwrap();
    rig.edit(|e| {
        let pair = e.add_group("Pair", 1, &[keys, voice])?;
        e.set_group_setting(pair, Field::GROUP_VOLUME, true)
    })
    .unwrap();
    rig.set_groups_active(true);
    let volumes = |rig: &Rig| [keys, voice].map(|it| rig.value_of(Automated::Volume(it)).unwrap());
    rig.hold(Automated::Volume(keys), -10.0);
    assert_eq!(volumes(&rig), [-10.0, -10.0]);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(volumes(&rig), [0.0, 0.0]);
    rig.hold(Automated::Volume(keys), -20.0);
    rig.release(Automated::Volume(keys)).unwrap();
    assert_eq!(volumes(&rig), [-20.0, 0.0]);
}

#[test]
fn the_last_movement_of_a_knob_stays_in_the_song_that_is_left() {
    let (mut rig, _, _) = song();
    let slow = rig.new_alternative("Slow").unwrap();
    let plugin = organ(&rig);
    plugin.turn_knob(200);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    wait(&mut rig);
    assert_eq!(plugin.knob(), 0);
    rig.let_pass(BAR_TIME);
    std::thread::sleep(Duration::from_millis(1200));
    rig.play_for(MOMENT);
    assert_eq!(plugin.knob(), 0);
    plugin.turn_knob(50);
    rig.open_alternative(slow).unwrap();
    wait(&mut rig);
    assert_eq!(plugin.knob(), 200);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    wait(&mut rig);
    assert_eq!(plugin.knob(), 50);
}

#[test]
fn auditions_end_and_what_was_undone_does_not_come_back() {
    let (mut rig, keys, _) = song();
    let hit = wav(&rig, "Hit.wav", 0.5);
    rig.import_audio(&hit, None, 0).unwrap();
    rig.until("it is imported", |s| s.jobs().is_empty());
    let file = rig.editor().audio_files()[0].file;
    let slow = rig.new_alternative("Slow").unwrap();
    rig.play_file(file, 0).unwrap();
    rig.play_for(MOMENT);
    rig.audition(Some(keys));
    let region = rig.project().clips().last().unwrap().clone();
    rig.hold_region_gains([(region.id, -20.0)].into());
    rig.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(rig.listening(), None);
    assert_eq!(rig.region_gain(&region), region.gain_db);
    // The keyboard plays what is selected again, and that is nothing.
    rig.select_track(None);
    rig.play_for(MOMENT);
    send(
        &rig,
        Message::NoteOn {
            key: 64,
            velocity: 100,
        },
    );
    assert_eq!(peak(&rig.play_for(MOMENT)), 0.0);
    send(
        &rig,
        Message::NoteOff {
            key: 64,
            velocity: 0,
        },
    );

    // A recording that Undo has hidden is not in any song.
    rig.select_track(Some(keys));
    let preferences = Preferences {
        count_in_bars: 0,
        ..rig.preferences().clone()
    };
    rig.set_preferences(preferences).unwrap();
    rig.record().unwrap();
    rig.play_for(BEAT_TIME);
    send(
        &rig,
        Message::NoteOn {
            key: 64,
            velocity: 100,
        },
    );
    rig.play_for(BEAT_TIME);
    send(
        &rig,
        Message::NoteOff {
            key: 64,
            velocity: 0,
        },
    );
    rig.play_for(MOMENT);
    rig.stop();
    rig.until("the recording is written", |s| s.check_leaving().is_ok());
    assert_eq!(rig.project().performance(keys).notes.len(), 2);
    rig.undo(UndoScope::Edits).unwrap();
    rig.open_alternative(slow).unwrap();
    assert!(rig.redo(UndoScope::Edits).is_err());
    assert_eq!(rig.tick().recorded, FinishedRecording::default());
}

#[test]
fn capture_does_not_put_into_one_song_what_was_played_over_the_other() {
    let (mut rig, keys, _) = song();
    let slow = rig.new_alternative("Slow").unwrap();
    rig.select_track(Some(keys));
    let play = |rig: &mut Rig| {
        rig.play_from(0);
        rig.play_for(BEAT_TIME);
        send(
            rig,
            Message::NoteOn {
                key: 64,
                velocity: 100,
            },
        );
        rig.play_for(BEAT_TIME);
        send(
            rig,
            Message::NoteOff {
                key: 64,
                velocity: 0,
            },
        );
        rig.play_for(BEAT_TIME);
    };
    for is_playing in [false, true] {
        play(&mut rig);
        if !is_playing {
            rig.stop();
            rig.tick();
        }
        let to = match rig.editor().alternative() == slow {
            true => ChangeId::MAIN,
            false => slow,
        };
        rig.open_alternative(to).unwrap();
        rig.play_for(MOMENT);
        assert!(rig.capture_midi().is_err(), "playing: {is_playing}");
        play(&mut rig);
        rig.capture_midi().unwrap();
        rig.stop();
        rig.tick();
    }
    // In a new alternative the song is the same, so it still fits.
    play(&mut rig);
    rig.stop();
    rig.new_alternative("Third").unwrap();
    rig.capture_midi().unwrap();
}

fn send(rig: &Rig, message: Message) {
    rig.keyboards.inject(MidiEvent {
        source: 1,
        host_time: rig.host_time(),
        channel: 0,
        message,
    });
}

#[test]
fn undo_is_about_the_song_that_is_open() {
    let (mut rig, keys, _) = song();
    rig.edit(|e| e.rename_track(keys, "In Main")).unwrap();
    let slow = rig.new_alternative("Slow").unwrap();
    play_note(&mut rig, keys, 0, BEAT, 72);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Rename Track");
    rig.open_alternative(slow).unwrap();
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "New Region");
    assert_eq!(rig.project().track(keys).unwrap().name, "In Main");
    // Redo is there again, too.
    rig.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(rig.redo(UndoScope::Edits).unwrap(), "Rename Track");
}

// ---- plug-ins ------------------------------------------------------------------

#[test]
fn plugins_that_both_songs_have_go_on_running() {
    let (mut rig, keys, _) = song();
    let slow = rig.new_alternative("Slow").unwrap();
    let plugin = turn(&mut rig, 200);
    rig.insert_plugin(keys, effect(), None).unwrap();
    wait(&mut rig);
    assert_eq!(
        (rig.plugins.loads.get(), rig.plugins.running().len()),
        (2, 2)
    );
    rig.open_alternative(ChangeId::MAIN).unwrap();
    wait(&mut rig);
    let plugins = rig.plugins.clone();
    rig.until("the effect has gone", |_| plugins.running().len() == 1);
    assert!(Rc::ptr_eq(&plugin, &organ(&rig)));
    assert_eq!(rig.plugins.loads.get(), 2);
    rig.open_alternative(slow).unwrap();
    wait(&mut rig);
    assert_eq!(
        (rig.plugins.loads.get(), rig.plugins.running().len()),
        (3, 2)
    );
    assert_eq!(plugin.knob(), 200);
    assert!(rig.notices().is_empty(), "{:?}", rig.notices());
}

/// A curve leaves a knob where it was, and the settings of the other song are the same.
#[test]
fn what_a_song_has_moved_in_a_plugin_is_gone_in_the_other() {
    for with_settings in [false, true] {
        for by_curve in [true, false] {
            let (mut rig, keys, slot) = song();
            rig.until("the parameters", |s| s.plugin_parameters(slot).is_some());
            if with_settings {
                turn(&mut rig, 40);
            }
            let before = listen(&mut rig);
            let slow = rig.new_alternative("Slow").unwrap();
            if by_curve {
                let of = Automated::Parameter(slot, 7);
                rig.edit(|e| e.add_points(of, &[(0, 1.0)])).unwrap();
            } else {
                let source = rig.project().clips_on(keys).next().unwrap().source;
                let control = NewControl {
                    tick: 0,
                    kind: ControlKind::Controller(74),
                    amount: 1.0,
                    hold: Default::default(),
                    bend: Default::default(),
                };
                rig.edit(|e| e.add_controls(source, &[control])).unwrap();
            }
            listen(&mut rig);
            assert_eq!(organ(&rig).knob(), 255);
            rig.open_alternative(ChangeId::MAIN).unwrap();
            wait(&mut rig);
            assert_eq!(organ(&rig).knob(), if with_settings { 40 } else { 0 });
            assert!(difference(&listen(&mut rig), &before) < 1e-3);
            // And back, to a place after it.
            for is_playing in [false, true] {
                rig.play_from(BEAT);
                rig.play_for(BEAT_TIME);
                if !is_playing {
                    rig.stop();
                }
                rig.open_alternative(slow).unwrap();
                wait(&mut rig);
                rig.play();
                rig.play_for(BEAT_TIME);
                assert_eq!(organ(&rig).knob(), 255);
                rig.open_alternative(ChangeId::MAIN).unwrap();
                wait(&mut rig);
            }
        }
    }
}

/// Both songs have the curve, but Main does not follow it.
#[test]
fn a_curve_that_is_switched_off_does_not_hold_a_knob() {
    let (mut rig, keys, slot) = song();
    rig.until("the parameters", |s| s.plugin_parameters(slot).is_some());
    turn(&mut rig, 40);
    let of = Automated::Parameter(slot, 7);
    rig.edit(|e| e.add_points(of, &[(0, 1.0)])).unwrap();
    rig.edit(|e| e.ignore_automation(&[keys], true)).unwrap();
    rig.new_alternative("Slow").unwrap();
    rig.edit(|e| e.ignore_automation(&[keys], false)).unwrap();
    listen(&mut rig);
    assert_eq!(organ(&rig).knob(), 255);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    wait(&mut rig);
    assert_eq!(organ(&rig).knob(), 40);
}

/// Both songs have the controller, but Main does not play it.
#[test]
fn a_controller_that_nobody_hears_does_not_hold_a_knob() {
    for (is_muted, hides_again) in [(true, false), (false, false), (true, true), (false, true)] {
        let (mut rig, keys, _) = song();
        turn(&mut rig, 40);
        let region = rig.project().clips_on(keys).next().unwrap().clone();
        let control = NewControl {
            tick: BAR,
            kind: ControlKind::Controller(74),
            amount: 1.0,
            hold: Default::default(),
            bend: Default::default(),
        };
        rig.edit(|e| e.add_controls(region.source, &[control]))
            .unwrap();
        let hide = |rig: &mut Rig, hides: bool| {
            let end = if hides { BAR } else { region.end() };
            rig.edit(|e| match is_muted {
                true => e.mute_clips(&[region.id], hides),
                false => e.trim_right(&[(region.id, end)]),
            })
            .unwrap();
        };
        hide(&mut rig, true);
        rig.new_alternative("Slow").unwrap();
        hide(&mut rig, false);
        listen(&mut rig);
        assert_eq!(organ(&rig).knob(), 255);
        hide(&mut rig, hides_again);
        rig.open_alternative(ChangeId::MAIN).unwrap();
        wait(&mut rig);
        assert_eq!(organ(&rig).knob(), 40, "{is_muted} {hides_again}");
    }
}

/// Its window goes on while Moss waits for its settings.
#[test]
fn a_knob_that_is_turned_during_a_switch_does_not_go_along() {
    let (mut rig, _, slot) = song();
    let plugin = turn(&mut rig, 40);
    rig.new_alternative("Slow").unwrap();
    rig.open_plugin_window(slot).unwrap();
    rig.until("its window", |s| s.slot_state(slot).window_is_open);
    plugin.turn_knob(40);
    let turned = plugin.clone();
    let turn = move || turned.turn_knob(200);
    plugin.meanwhile.set(Some(Box::new(turn)));
    rig.open_alternative(ChangeId::MAIN).unwrap();
    wait(&mut rig);
    assert_eq!(plugin.knob(), 40);
}

#[test]
fn a_plugin_that_has_crashed_starts_again_in_the_other_song() {
    let (mut rig, _, slot) = song();
    rig.new_alternative("Slow").unwrap();
    organ(&rig).crash();
    rig.until("it has crashed", |s| {
        matches!(s.slot_state(slot).status, SlotStatus::Crashed(_))
    });
    rig.open_alternative(ChangeId::MAIN).unwrap();
    wait(&mut rig);
}

/// Only what was done in a song belongs there, even if the other one has it already.
#[test]
fn looking_at_an_alternative_does_not_give_it_the_first_settings_of_a_plugin() {
    let (mut rig, keys, _) = song();
    rig.plugins.is_slow.set(true);
    let slot = rig.insert_plugin(keys, effect(), None).unwrap();
    let state = |s: &Session| s.project().slot(slot).unwrap().state;
    rig.new_alternative("Slow").unwrap();
    let before = rig.project().clone();
    rig.plugins.is_slow.set(false);
    rig.until("its first settings", |s| state(s).is_some());
    rig.open_alternative(ChangeId::MAIN).unwrap();
    wait(&mut rig);
    rest(&mut rig);
    assert_eq!(state(&rig), None);
    assert_eq!(rig.project(), &before);
}

#[test]
fn each_song_says_which_build_of_a_plugin_it_has_played_with() {
    let (mut rig, _, slot) = song();
    rig.new_alternative("Slow").unwrap();
    rig.plugins.build.set(1);
    let has_build = |s: &Session| s.project().slot(slot).unwrap().plugin_build == Some([1; 16]);
    rig.until("Slow says it", has_build);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    rig.until("Main says it", has_build);
}

#[test]
fn what_is_rendered_for_others_in_one_song_does_not_land_in_the_other() {
    let (mut rig, keys, _) = song();
    rig.new_alternative("Slow").unwrap();
    // The copy that renders does not start before the other song is open.
    rig.plugins.is_slow.set(true);
    rig.render_track(keys).unwrap();
    rig.until("it renders", |s| !s.jobs().is_empty());
    rig.open_alternative(ChangeId::MAIN).unwrap();
    let before = rig.project().clone();
    rig.plugins.is_slow.set(false);
    wait(&mut rig);
    rest(&mut rig);
    assert_eq!(rig.project(), &before);
}

/// The engine sends a flat curve only once. Settings that come later must not stay above it.
#[test]
fn a_flat_curve_wins_over_settings_that_were_loaded_later() {
    let (mut rig, _, slot) = song();
    rig.until("the parameters", |s| s.plugin_parameters(slot).is_some());
    let of = Automated::Parameter(slot, 7);
    rig.edit(|e| e.add_points(of, &[(0, 0.4)])).unwrap();
    rig.play_from(0);
    rig.play_for(BEAT_TIME);
    let plugin = organ(&rig);
    assert_eq!(plugin.knob(), 102);
    rig.new_alternative("Slow").unwrap();
    plugin.turn_other(9);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    wait(&mut rig);
    rig.play_for(BEAT_TIME);
    assert_eq!(plugin.other(), 0);
    assert_eq!(plugin.knob(), 102);
}

#[test]
fn a_quick_way_there_and_back_ends_with_the_right_settings() {
    let (mut rig, _, _) = song();
    let plugin = turn(&mut rig, 40);
    let slow = rig.new_alternative("Slow").unwrap();
    turn(&mut rig, 200);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    wait(&mut rig);
    assert_eq!(plugin.knob(), 40);
    plugin.delay_load.set(true);
    rig.open_alternative(slow).unwrap();
    // The settings of Slow are on their way when nobody wants them any more.
    rest(&mut rig);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    rig.play_for(MOMENT);
    plugin.finish_loading();
    wait(&mut rig);
    assert_eq!(plugin.knob(), 40);
}

#[test]
fn a_plugin_that_does_not_take_the_other_settings_does_not_go_on_with_the_wrong_ones() {
    let (mut rig, _, slot) = song();
    turn(&mut rig, 40);
    rig.new_alternative("Slow").unwrap();
    let plugin = turn(&mut rig, 200);
    plugin.refuse_load.set(true);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    rig.until("it has failed", |s| {
        matches!(s.slot_state(slot).status, SlotStatus::Crashed(_))
    });
    drop(plugin);
    assert!(
        rig.notices()
            .iter()
            .any(|it| it.contains("it has no sample"))
    );
    // Another way out, as for each plug-in that has failed.
    rig.restart_plugin(slot).unwrap();
    wait(&mut rig);
    assert_eq!(organ(&rig).knob(), 40);
}

// ---- reasons to refuse ------------------------------------------------------------

/// Neither the window nor the disk shows that somebody has tried it.
#[track_caller]
fn assert_refused(rig: &mut Rig, to: ChangeId, why: &str) {
    let before = (shown(rig), log(rig), rig.transport().clone());
    let answers = [
        rig.open_alternative(to).unwrap_err(),
        rig.new_alternative("Another").unwrap_err(),
    ];
    assert_eq!(answers.map(|it| it.to_string()), [why, why]);
    assert_eq!((shown(rig), log(rig), rig.transport().clone()), before);
}

#[test]
fn nobody_leaves_a_song_in_which_something_still_has_to_land() {
    let (mut rig, keys, _) = song();
    rig.new_alternative("Slow").unwrap();
    let main = ChangeId::MAIN;
    rig.select_track(Some(keys));
    rig.record().unwrap();
    assert_refused(&mut rig, main, "Stop recording first.");
    rig.cancel_recording();
    rig.stop();
    rig.tick();

    let path = rig.folder().join("Mix.wav");
    rig.bounce(&path, BounceRange::Ticks(0, 2 * BAR), Format::Pcm24)
        .unwrap();
    assert_refused(
        &mut rig,
        main,
        "Moss is still working on “Mix.wav”. Wait until it is finished, or cancel it.",
    );
    rig.until("the bounce is done", |s| s.jobs().is_empty());

    let voice = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let wav = wav(&rig, "Verse.wav", 0.25);
    rig.import_audio(&wav, Some(voice), 0).unwrap();
    assert_refused(&mut rig, main, "Wait until “Verse.wav” is imported.");
    rig.until("it is imported", |s| s.jobs().is_empty());

    let agent = rig.agent_edit("Codex", "Import");
    let import = moss_project_session::FileImport::start(&rig, wav, None, 0, false, agent);
    assert_refused(
        &mut rig,
        main,
        "An agent is importing a file or listening to samples. Try again when that is done.",
    );
    drop(import);

    let working_on = |rig: &Rig| {
        let jobs = rig.jobs();
        assert_eq!(jobs.len(), 1);
        let name = &jobs[0].name;
        format!("Moss is still working on “{name}”. Wait until it is finished, or cancel it.")
    };
    let first = rig.project().clips_on(voice).next().unwrap().id;
    let target = GainTarget {
        process: GainProcess::Individually,
        method: GainMethod::Peak,
        level: -1.0,
    };
    rig.normalize_regions(&[first], target).unwrap();
    let why = working_on(&rig);
    assert_refused(&mut rig, main, &why);
    rig.until("it is louder", |s| s.jobs().is_empty());

    let second = rig.edit(|e| e.split_clips(&[first], BEAT)).unwrap();
    let both: Vec<_> = rig.project().clips_on(voice).map(|it| it.id).collect();
    assert_eq!((both.len(), second.len()), (2, 1));
    // With another gain there has to be a new recording.
    rig.edit(|e| e.set_clip_gain(&both[1..], -6.0)).unwrap();
    rig.join_regions(&both, None).unwrap();
    let why = working_on(&rig);
    assert_refused(&mut rig, main, &why);
    rig.until("they are joined", |s| s.jobs().is_empty());
    assert_eq!(rig.project().clips_on(voice).count(), 1);
    rig.open_alternative(main).unwrap();
}

#[test]
fn an_interrupted_recording_is_answered_first() {
    let (mut rig, keys, _) = song();
    rig.new_alternative("Slow").unwrap();
    rig.select_track(Some(keys));
    rig.record().unwrap();
    rig.play_for(3 * BAR_TIME);
    send(
        &rig,
        Message::NoteOn {
            key: 64,
            velocity: 100,
        },
    );
    rig.play_for(BEAT_TIME);
    send(
        &rig,
        Message::NoteOff {
            key: 64,
            velocity: 0,
        },
    );
    rig.play_for(BEAT_TIME);
    let notes = std::fs::read_dir(rig.song().join("unfinished")).unwrap();
    let notes: Vec<_> = notes.map(|it| it.unwrap().path()).collect();
    let notes = notes
        .into_iter()
        .filter(|it| it.extension().is_some_and(|e| e == "notes"));
    let notes: Vec<_> = notes.map(|it| (std::fs::read(&it).unwrap(), it)).collect();
    rig.cancel_recording();
    rig.close();
    for (bytes, path) in notes {
        std::fs::write(path, bytes).unwrap();
    }
    rig.open();
    wait(&mut rig);
    let found = rig.interrupted_recordings()[0].path.clone();
    assert_refused(
        &mut rig,
        ChangeId::MAIN,
        "Moss has found a recording that was interrupted. Recover or discard it first, so that \
         it lands in the right alternative.",
    );
    rig.recover_recording(&found).unwrap();
    rig.until("it is recovered", |s| s.check_leaving().is_ok());
    rig.open_alternative(ChangeId::MAIN).unwrap();
}

/// Why nobody leaves the song before this plug-in has given its settings.
fn keeps_settings(plugin: &str) -> String {
    format!(
        "“{plugin}” on “Keys” does not give Moss its settings, so your last changes there would \
         be lost. Try again. If that does not help, close the song and open it again."
    )
}

#[test]
fn a_plugin_that_does_not_give_its_settings_is_named() {
    let (mut rig, keys, _) = song();
    let slow = rig.new_alternative("Slow").unwrap();
    let plugin = organ(&rig);
    rig.set_automation_mode(&[keys], AutomationMode::Latch);
    plugin.keeps_settings.set(true);
    plugin.turn_knob(99);
    let start = std::time::Instant::now();
    assert_refused(&mut rig, ChangeId::MAIN, &keeps_settings("Fake Organ"));
    assert!(start.elapsed() < Duration::from_secs(6));
    assert_eq!(rig.automation_mode(keys), AutomationMode::Latch);
    assert_eq!(plugin.knob(), 99);
    plugin.keeps_settings.set(false);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    wait(&mut rig);
    rig.open_alternative(slow).unwrap();
    wait(&mut rig);
    assert_eq!(plugin.knob(), 99);
}

#[test]
fn nobody_leaves_before_a_plugin_has_taken_a_value() {
    let (mut rig, _, slot) = song();
    rig.until("the parameters", |s| s.plugin_parameters(slot).is_some());
    let slow = rig.new_alternative("Slow").unwrap();
    let plugin = organ(&rig);
    plugin.delay_set.set(true);
    rig.set_plugin_parameter(slot, 7, 0.2).unwrap();
    assert_refused(&mut rig, ChangeId::MAIN, &keeps_settings("Fake Organ"));
    plugin.delay_set.set(false);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    wait(&mut rig);
    assert_eq!(plugin.knob(), 0);
    rig.open_alternative(slow).unwrap();
    wait(&mut rig);
    assert_eq!(plugin.knob(), 51);
}

/// Some start with another sound each time.
#[test]
fn nobody_leaves_before_a_plugin_has_told_how_it_starts() {
    let (mut rig, keys, _) = song();
    rig.new_alternative("Slow").unwrap();
    rig.plugins.is_slow.set(true);
    let slot = rig.insert_plugin(keys, effect(), None).unwrap();
    let host = rig.plugins.clone();
    rig.until("it starts", |_| host.loads.get() == 2);
    let plugin = rig.plugin();
    plugin.keeps_settings.set(true);
    rig.plugins.is_slow.set(false);
    wait(&mut rig);
    assert_refused(&mut rig, ChangeId::MAIN, &keeps_settings("Fake Gain"));
    plugin.keeps_settings.set(false);
    rig.new_alternative("Another").unwrap();
    assert!(rig.project().slot(slot).unwrap().state.is_some());
}

#[cfg(unix)]
#[test]
fn nobody_leaves_before_the_settings_are_on_the_disk() {
    use std::os::unix::fs::PermissionsExt;
    let (mut rig, _, _) = song();
    let slow = rig.new_alternative("Slow").unwrap();
    let files = rig.song().join("files");
    let lock = |mode| {
        std::fs::set_permissions(&files, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    lock(0o500);
    let plugin = organ(&rig);
    plugin.turn_knob(99);
    assert_refused(&mut rig, ChangeId::MAIN, &keeps_settings("Fake Organ"));
    lock(0o700);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    wait(&mut rig);
    assert_eq!(plugin.knob(), 0);
    rig.open_alternative(slow).unwrap();
    wait(&mut rig);
    assert_eq!(plugin.knob(), 99);
}

/// For a window that does not show alternatives.
#[test]
fn a_song_that_opens_in_main_loses_nothing() {
    let (mut rig, keys, _) = song();
    let slow = rig.new_alternative("Slow").unwrap();
    rig.edit(|e| e.rename_track(keys, "Lead")).unwrap();
    let [main, there] = [ChangeId::MAIN, slow].map(|id| {
        rig.open_alternative(id).unwrap();
        rig.project().clone()
    });
    let all = rig.editor().alternatives();
    rig.open();
    let before = log(&rig);

    rig.only_main = true;
    rig.open();
    assert_eq!(rig.editor().alternative(), ChangeId::MAIN);
    assert!(*rig.project() == main);
    assert_eq!(rig.alternatives(), all[..1]);
    assert_eq!(rig.editor().alternatives(), all);
    // Only which one is open: the length, a checksum, the kind and the id of Main.
    let (old, new) = (before.len(), log(&rig));
    assert_eq!(new[..old], before);
    assert_eq!(new.len() - old, 4 + 4 + 1 + 16);
    assert_eq!(new[old + 8..], [&[5][..], &[0; 16]].concat());
    // The second time, there is nothing to do.
    rig.open();
    assert_eq!(log(&rig), new);

    rig.only_main = false;
    rig.open();
    assert_eq!(rig.alternatives(), all);
    rig.open_alternative(slow).unwrap();
    assert!(*rig.project() == there);
}

/// A ride, an audition and the last knobs are only ended when nothing can go wrong any more.
#[test]
fn an_error_leaves_everything_as_it_was() {
    let (mut rig, keys, _) = song();
    let of = Automated::Volume(keys);
    rig.new_alternative("Slow").unwrap();
    rig.edit(|e| e.rename_track(keys, "Lead")).unwrap();
    rig.set_automation_mode(&[keys], AutomationMode::Latch);
    rig.play_from(0);
    rig.play_for(BEAT_TIME);
    rig.hold(of, -20.0);
    rig.play_for(BEAT_TIME);
    let path = rig.song().join("changes.log");
    let whole = std::fs::read(&path).unwrap();
    let mut damaged = whole.clone();
    damaged[40] ^= 1;
    write_into(&path, &damaged);
    let before = shown(&rig);
    let why = rig
        .open_alternative(ChangeId::MAIN)
        .unwrap_err()
        .to_string();
    assert!(
        why.starts_with("The project on the disk is damaged"),
        "{why}"
    );
    assert_eq!(shown(&rig), before);
    assert_eq!(log(&rig), damaged);
    assert_eq!(rig.automation_mode(keys), AutomationMode::Latch);
    assert!(rig.transport().playing);
    let gone = rig.open_alternative(ChangeId::from_bytes([9; 16]));
    assert_eq!(
        gone.unwrap_err().to_string(),
        "This alternative is not in the project."
    );
    write_into(&path, &whole);
    // The hand is still on the fader.
    rig.play_for(BEAT_TIME);
    rig.release(of).unwrap();
    rig.stop();
    rig.tick();
    assert!(rig.project().points(of).len() > 1);
}

/// Nothing was wrong when Moss looked into the other song, but then it waited for a plug-in.
#[test]
fn a_switch_that_fails_at_the_end_does_not_forget_the_song() {
    let (mut rig, keys, _) = song();
    let slow = rig.new_alternative("Slow").unwrap();
    rig.set_automation_mode(&[keys], AutomationMode::Latch);
    let plugin = organ(&rig);
    plugin.turn_knob(40);
    let path = rig.song().join("changes.log");
    let damage = move || {
        let mut log = std::fs::read(&path).unwrap();
        log[40] ^= 1;
        write_into(&path, &log);
    };
    plugin.meanwhile.set(Some(Box::new(damage)));
    let why = rig.open_alternative(ChangeId::MAIN).unwrap_err();
    assert!(why.to_string().contains("is damaged"), "{why}");
    assert_eq!(rig.editor().alternative(), slow);
    assert_eq!(rig.automation_mode(keys), AutomationMode::Latch);
}

/// Into the same file, which is open and locked.
fn write_into(path: &PathBuf, bytes: &[u8]) {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.write_all(bytes).unwrap();
}

/// What the hands hold could not be written any more.
#[cfg(unix)]
#[test]
fn nothing_ends_on_a_full_disk() {
    run_with_small_files(&["on_a_full_disk", "on_a_disk_that_a_ride_would_fill"]);
}

/// The session is gone after that, and so are its notices.
#[cfg(unix)]
#[test]
fn closing_says_that_a_full_disk_refused_the_level_in_a_hand() {
    run_with_small_files(&["on_a_disk_without_room_for_a_level"]);
}

#[cfg(unix)]
fn run_with_small_files(tests: &[&str]) {
    // To a process, a disk is full as well when no file may get any larger. Shells count in
    // other units, so it finds out the size by itself.
    let small_files = "trap '' XFSZ; ulimit -f 400; exec \"$0\" --ignored --exact \"$@\"";
    let done = std::process::Command::new("/bin/sh")
        .args(["-c", small_files])
        .arg(std::env::current_exe().unwrap())
        .args(tests)
        .env("MOSS_FULL_DISK", "")
        // Through a pipe: the log of all tests can be larger than what it may write.
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&done.stdout);
    let errors = String::from_utf8_lossy(&done.stderr);
    assert!(
        done.status.success() && text.contains(&format!("{} passed", tests.len())),
        "{}\n{text}\n{errors}",
        done.status
    );
}

#[test]
#[ignore = "runs in a process that can only write small files"]
fn on_a_full_disk() {
    if std::env::var_os("MOSS_FULL_DISK").is_none() {
        return;
    }
    let (mut rig, keys, _) = song();
    let slow = rig.new_alternative("Slow").unwrap();
    // Still enough for a ride.
    fill_disk(&mut rig, 10 * 1024);
    let of = Automated::Volume(keys);
    rig.set_automation_mode(&[keys], AutomationMode::Latch);
    rig.play_from(0);
    rig.play_for(BEAT_TIME);
    rig.hold(of, -20.0);
    rig.play_for(BEAT_TIME);
    let before = (shown(&rig), log(&rig));
    let why = rig.open_alternative(ChangeId::MAIN).unwrap_err();
    assert!(why.to_string().contains("disk"), "{why}");
    let why = rig.new_alternative("Short").unwrap_err();
    assert!(why.to_string().contains("disk"), "{why}");
    assert!((shown(&rig), log(&rig)) == before);
    rig.play_for(BEAT_TIME);
    rig.release(of).unwrap();
    rig.stop();
    rig.tick();
    assert!(rig.project().points(of).len() > 1);
    assert_eq!(rig.editor().alternative(), slow);
}

#[test]
#[ignore = "runs in a process that can only write small files"]
fn on_a_disk_without_room_for_a_level() {
    if std::env::var_os("MOSS_FULL_DISK").is_none() {
        return;
    }
    let (mut rig, keys, _) = song();
    fill_disk(&mut rig, 2 * 1024);
    let mut level = 0.0;
    while rig.edit(|e| e.set_volume(TrackId::OUTPUT, level)).is_ok() {
        level -= 0.01;
    }
    let of = Automated::Volume(keys);
    rig.hold(of, -20.0);
    let why = rig.try_to_close().unwrap_err().to_string();
    assert!(why.starts_with("The change could not be saved"), "{why}");
    rig.open();
    assert_eq!(rig.project().fixed_value(of), Some(0.0));
}

/// Leaves room for so many bytes in the log.
fn fill_disk(rig: &mut Rig, room: u64) {
    let largest = {
        use std::io::Write;
        let mut file = std::fs::File::create(rig.folder().join("Large")).unwrap();
        while file.write_all(&[0; 512]).is_ok() {}
        file.metadata().unwrap().len()
    };
    let mut beat = 0;
    while (log(rig).len() as u64) < largest - room {
        beat += BEAT;
        rig.edit(|e| e.add_marker(beat, &"Verse ".repeat(100)))
            .unwrap();
    }
}

/// There is room when somebody wants to leave, but less than what has to be written then.
#[test]
#[ignore = "runs in a process that can only write small files"]
fn on_a_disk_that_a_ride_would_fill() {
    if std::env::var_os("MOSS_FULL_DISK").is_none() {
        return;
    }
    let (mut rig, keys, _) = song();
    let slow = rig.new_alternative("Slow").unwrap();
    fill_disk(&mut rig, 20 * 1024);
    // This recording does not fit either, and Undo has hidden it.
    let preferences = Preferences {
        count_in_bars: 0,
        ..rig.preferences().clone()
    };
    rig.set_preferences(preferences).unwrap();
    rig.select_track(Some(keys));
    rig.record().unwrap();
    for _ in 0..200 {
        for key in 60..70 {
            let velocity = 100;
            send(&rig, Message::NoteOn { key, velocity });
        }
        rig.play_for(MOMENT / 10);
        for key in 60..70 {
            let velocity = 0;
            send(&rig, Message::NoteOff { key, velocity });
        }
        rig.play_for(MOMENT / 10);
    }
    rig.stop();
    rig.until("the disk has refused it", |s| {
        s.check_leaving()
            .is_err_and(|why| why.to_string().contains("disk"))
    });
    rig.undo(UndoScope::Edits).unwrap();
    rig.check_leaving().unwrap();

    let of = Automated::Volume(keys);
    rig.set_automation_mode(&[keys], AutomationMode::Latch);
    rig.play_from(0);
    for step in 0..2000 {
        rig.hold(of, if step % 2 == 0 { -20.0 } else { -5.0 });
        rig.play_for(MOMENT / 10);
    }
    let region = rig.project().clips_on(keys).next().unwrap().clone();
    rig.hold_region_gains([(region.id, -20.0)].into());
    let before = (shown(&rig), log(&rig));
    let ride = rig.being_written(of).unwrap().to_vec();
    let why = rig.open_alternative(ChangeId::MAIN).unwrap_err();
    assert!(why.to_string().contains("disk"), "{why}");
    let why = rig.new_alternative("Short").unwrap_err();
    assert!(why.to_string().contains("disk"), "{why}");
    assert!((shown(&rig), log(&rig)) == before);
    assert_eq!(rig.being_written(of).unwrap(), ride);
    assert_eq!(rig.region_gain(&region), -20.0);
    assert!(rig.can_redo_recording());
    assert_eq!(rig.editor().alternative(), slow);
}

#[test]
fn a_new_alternative_needs_a_name() {
    let (mut rig, keys, _) = song();
    rig.set_automation_mode(&[keys], AutomationMode::Touch);
    let before = (shown(&rig), log(&rig));
    let taken = "There is an alternative with this name already, or a deleted one. Choose another \
         name.";
    for (name, why) in [
        (" ", "An alternative needs a name."),
        ("Main ", taken),
        (
            "A\nB",
            "This name is too long for an alternative, or has a line break or hidden characters.",
        ),
    ] {
        assert_eq!(rig.new_alternative(name).unwrap_err().to_string(), why);
    }
    assert_eq!((shown(&rig), log(&rig)), before);
    let slow = rig.new_alternative("Slow").unwrap();
    rig.rename_alternative(slow, " Slow").unwrap();
    let why = rig.rename_alternative(slow, "Main").unwrap_err();
    assert_eq!(why.to_string(), taken);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    rig.delete_alternative(slow).unwrap();
    assert_eq!(rig.new_alternative("Slow").unwrap_err().to_string(), taken);
}

// ---- the list, files and copies ---------------------------------------------------

#[test]
fn the_list_is_no_part_of_a_song() {
    let (mut rig, _, _) = song();
    let slow = rig.new_alternative("Slow").unwrap();
    rig.tick();
    let undo = undo_label(&rig);
    rig.rename_alternative(slow, "Slower").unwrap();
    assert!(!rig.tick().project.is_empty(), "the window shows the name");
    assert_eq!(name(&rig), "Slower");
    let why = rig.delete_alternative(slow).unwrap_err().to_string();
    assert_eq!(
        why,
        "This alternative is open. Open another one, and then delete it."
    );
    assert!(rig.delete_alternative(ChangeId::MAIN).is_err());
    assert_eq!(undo_label(&rig), undo);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    rig.delete_alternative(slow).unwrap();
    assert!(rig.editor().alternatives()[1].is_gone);
    rig.restore_alternative(slow).unwrap();
    assert!(!rig.editor().alternatives()[1].is_gone);
}

fn wav(rig: &Rig, name: &str, level: f32) -> PathBuf {
    let path = rig.folder().join(name);
    write_wav(&path, &[level; 48_000], SAMPLE_RATE, 1, Format::Float32).unwrap();
    path
}

fn store(rig: &Rig, name: &str, level: f32) -> FileHash {
    let store = Store::open(rig.song().join("files")).unwrap();
    FileHash(store.put_file(wav(rig, name, level)).unwrap().0)
}

fn record(rig: &mut Rig, track: TrackId, file: FileHash) {
    let recording = NewTakes {
        file,
        frames: 48_000,
        bpm: rig.project().bpm(),
        takes: vec![NewTake {
            start: 0,
            end: 2 * BEAT,
            frame: 0.0,
        }],
    };
    rig.edit(|e| e.record_takes(track, &recording, "Verse"))
        .unwrap();
}

#[test]
fn copies_go_back_and_the_start_window_know_the_alternatives() {
    let (mut rig, keys, _) = song();
    let voice = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let file = store(&rig, "Verse.wav", 0.25);
    record(&mut rig, voice, file);
    let here = rig.editor().history().last().unwrap().id;
    let slow = rig.new_alternative("Slow").unwrap();
    let clips: Vec<_> = rig.project().clips_on(voice).map(|it| it.id).collect();
    rig.edit(|e| e.delete_clips(&clips)).unwrap();
    // Main plays it, so nobody may think that it can go.
    let row = rig.editor().audio_files().remove(0);
    assert_eq!((row.uses(), row.is_used()), (0, true));
    assert_eq!(row.alternatives, [ChangeId::MAIN]);
    rig.edit(|e| e.rename_track(keys, "Lead")).unwrap();
    let glance = |rig: &Rig| ProjectFolder::glance(&rig.path().unwrap()).unwrap().project;
    assert_eq!(&glance(&rig), rig.project());

    let copy = rig.folder().join("Copy.moss");
    rig.save_as(&copy).unwrap();
    assert_eq!(rig.path().unwrap(), copy);
    assert_eq!(name(&rig), "Slow");
    rig.open_alternative(ChangeId::MAIN).unwrap();
    wait(&mut rig);
    assert!(rig.project().clips_on(voice).next().is_some());
    assert!(peak(&listen(&mut rig)) > 0.2);
    assert_eq!(&glance(&rig), rig.project());

    rig.open_alternative(slow).unwrap();
    rig.edit(|e| e.go_back_to(here)).unwrap();
    rig.tick();
    assert!(rig.project().clips_on(voice).next().is_some());
    assert_eq!(rig.project().track(keys).unwrap().name, "Keys");
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(rig.project().track(keys).unwrap().name, "Lead");
}
