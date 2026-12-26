//! What a frozen track plays: its file instead of its regions, its instrument and its inserts,
//! which do not run. Everything behind the inserts stays live.

#[path = "support/freezing.rs"]
mod freezing;
mod support;

use std::fs;
use std::path::Path;
use std::time::Duration;

use freezing::*;
use moss_project_model::{Bpm, EditError, StackKind, Tap, TrackId, UndoScope};
use moss_project_session::{BounceRange, Format, FreezeState, SessionError, SlotStatus};
use support::{FakePlugins, Rig, difference, effect, peak};

// ---- helpers ------------------------------------------------------------------------

/// A bass with a Fake Gain, frozen, and what was heard of it before.
fn frozen_bass(rig: &mut Rig) -> (TrackId, Vec<f32>) {
    let (track, organ) = bass(rig);
    turn(rig, organ, 77);
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    wait_for(rig, gain);
    turn(rig, gain, 100);
    let heard = listen(rig, 2);
    assert!(peak(&heard) > 0.02);
    freeze(rig, track).unwrap();
    until_unloaded(rig);
    (track, heard)
}

fn until_unloaded(rig: &mut Rig) {
    let plugins = rig.plugins.clone();
    rig.until("no plug-in runs", |_| plugins.running().is_empty());
}

fn until_all_play(rig: &mut Rig, track: TrackId) {
    rig.until("the plug-ins play again", |rig| {
        let mut slots = rig.project().slots(track).iter();
        slots.all(|slot| rig.slot_state(slot.id).status == SlotStatus::Ready)
    });
}

fn unfreeze(rig: &mut Rig, track: TrackId) {
    rig.unfreeze_track(track).unwrap();
    until_all_play(rig, track);
}

fn knobs(plugins: &FakePlugins) -> Vec<u8> {
    let running = plugins.running();
    let mut knobs: Vec<_> = running.iter().map(|plugin| plugin.knob()).collect();
    knobs.sort_unstable();
    knobs
}

fn bounce(rig: &mut Rig) -> Vec<f32> {
    let path = rig.folder().join("bounce.wav");
    let job = rig
        .bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    finish(rig, job).unwrap();
    read(&path)
}

/// Nobody can hear the difference, and nothing hides behind the end of the shorter one.
#[track_caller]
fn assert_same(what: &str, live: &[f32], frozen: &[f32]) {
    let both = live.len().min(frozen.len());
    let most = difference(&live[..both], &frozen[..both]);
    let rest = peak(&live[both..]).max(peak(&frozen[both..]));
    assert!(peak(live) > 0.01, "{what}: there is nothing to hear");
    assert_eq!(most, 0.0, "{what}");
    assert!(rest < 5e-5, "{what}: {rest} is missing at the end");
}

fn tempo(rig: &mut Rig, bpm: f64) {
    rig.edit(|e| e.set_bpm(Bpm::new(bpm).unwrap())).unwrap();
}

#[track_caller]
fn assert_frozen(result: Result<(), SessionError>, name: &str) {
    let error = result.expect_err("it should be refused");
    let text = format!("“{name}” is frozen. Unfreeze it first.");
    assert_eq!(error.to_string(), text);
    // The window offers the way out.
    let is_offered = matches!(error, SessionError::Edit(EditError::Frozen(_)));
    assert!(is_offered, "{error:?}");
}

// ---- what plays ---------------------------------------------------------------------

#[test]
fn a_frozen_track_plays_its_file_and_none_of_its_plug_ins_runs() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    assert_eq!(rig.freeze_state(track), FreezeState::Frozen);
    for slot in rig.project().slots(track) {
        assert_eq!(rig.slot_state(slot.id).status, SlotStatus::Frozen);
    }
    let loads = rig.plugins.loads.get();
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
    assert_eq!(rig.plugins.loads.get(), loads);
    assert!(rig.plugins.running().is_empty());

    unfreeze(&mut rig, track);
    assert_eq!(rig.freeze_state(track), FreezeState::Live);
    assert_eq!(names(&rig.song()), [""; 0]);
    assert_eq!(knobs(&rig.plugins), [77, 100]);
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
}

#[test]
fn a_frozen_track_is_still_frozen_when_the_song_is_opened_again() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    let loads = rig.plugins.loads.get();
    rig.open();
    assert_eq!(rig.freeze_state(track), FreezeState::Frozen);
    rig.until("the file is there", |rig| rig.jobs().is_empty());
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
    assert_eq!(rig.plugins.loads.get(), loads);

    unfreeze(&mut rig, track);
    assert_eq!(knobs(&rig.plugins), [77, 100]);
    rig.open();
    assert_eq!(rig.freeze_state(track), FreezeState::Live);
    until_all_play(&mut rig, track);
    assert_eq!(knobs(&rig.plugins), [77, 100]);
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
}

/// A freeze belongs to this copy of the song.
#[test]
fn nobody_hears_of_a_freeze() {
    let mut rig = Rig::new("Anna");
    let (track, slot) = bass(&mut rig);
    turn(&mut rig, slot, 77);
    rig.play_for(Duration::from_millis(100));
    let (document, steps) = (rig.editor().document().clone(), rig.history().len());
    let changes = rig.editor().changes_since(0).count();
    freeze(&mut rig, track).unwrap();
    until_unloaded(&mut rig);
    listen(&mut rig, 1);
    unfreeze(&mut rig, track);
    listen(&mut rig, 1);
    assert_eq!(rig.editor().document(), &document);
    assert_eq!(rig.history().len(), steps);
    assert_eq!(rig.editor().changes_since(0).count(), changes);
}

/// Of recordings, the file replaces the inserts.
#[test]
fn a_track_with_recordings_plays_its_file() {
    let mut rig = Rig::new("Anna");
    let (track, file) = sing(&mut rig);
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    wait_for(&mut rig, gain);
    turn(&mut rig, gain, 100);
    let heard = listen(&mut rig, 2);
    freeze(&mut rig, track).unwrap();
    until_unloaded(&mut rig);
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
    // Its regions still show a waveform.
    rig.open();
    rig.until("the file is there", |rig| rig.jobs().is_empty());
    assert!(rig.peaks(file).is_some());
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
    unfreeze(&mut rig, track);
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
}

/// Held notes and tails sound as from the beginning, like in a recording.
#[test]
fn playback_can_begin_in_the_middle_of_a_file() {
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    freeze(&mut rig, track).unwrap();
    let file = read(&file_of(&rig, track));
    rig.play_from(BAR / 2);
    let heard = rig.play_for(Duration::from_millis(1_500));
    // Behind the short fade at the start.
    let from = 2_000;
    let part = &file[BAR_SAMPLES / 2..];
    assert_eq!(difference(&heard[from..90_000], &part[from..90_000]), 0.0);
}

// ---- what stays live ----------------------------------------------------------------

/// The whole mix, live and frozen, after each of these moves.
#[test]
fn everything_behind_the_inserts_stays_live() {
    type Move = fn(&mut Rig, TrackId, TrackId);
    let moves: [(&str, Move); 10] = [
        ("nothing", |_, _, _| {}),
        ("the fader", |rig, bass, _| {
            rig.edit(|e| e.set_volume(bass, -9.)).unwrap()
        }),
        ("the pan", |rig, bass, _| {
            rig.edit(|e| e.set_pan(bass, -0.7)).unwrap()
        }),
        ("curves", |rig, bass, _| {
            use moss_project_model::Automated::{Pan, Volume};
            rig.edit(|e| {
                e.add_points(Volume(bass), &[(0, -30.), (BAR, 0.)])?;
                e.add_points(Pan(bass), &[(0, -1.), (BAR, 1.)])
            })
            .map(drop)
            .unwrap()
        }),
        ("a send in front of the fader", |rig, bass, _| {
            let (send, hall) = rig.edit(|e| e.add_send_to_new_bus(bass, "Hall")).unwrap();
            rig.edit(|e| {
                e.set_send_level(send, -6.)?;
                e.set_send_tap(send, Tap::PreFader)?;
                e.set_volume(bass, -20.)
            })
            .unwrap();
            let gain = rig.insert_plugin(hall, effect(), None).unwrap();
            wait_for(rig, gain);
            turn(rig, gain, 50);
        }),
        ("a folder stack", |rig, bass, keys| {
            let folder = rig.create_track_stack(&[bass, keys], StackKind::Folder, "Band");
            let folder = folder.unwrap();
            rig.edit(|e| e.set_volume(folder, -5.)).unwrap();
        }),
        ("a summing stack", |rig, bass, keys| {
            let sum = rig.create_track_stack(&[bass, keys], StackKind::Summing, "Band");
            let sum = sum.unwrap();
            rig.edit(|e| e.set_volume(sum, -5.)).unwrap();
        }),
        ("a group", |rig, bass, keys| {
            rig.edit(|e| e.add_group("Pair", 1, &[bass, keys])).unwrap();
            use moss_project_model::Automated::Volume;
            rig.set_value(Volume(keys), -7.).unwrap();
        }),
        ("a side chain that listens to it", |rig, bass, keys| {
            let gain = rig.insert_plugin(keys, effect(), None).unwrap();
            wait_for(rig, gain);
            rig.edit(|e| e.set_side_chain(&[gain], Some(bass))).unwrap();
            until_all_play(rig, keys);
        }),
        ("mute", |rig, bass, _| {
            rig.edit(|e| e.mute_tracks(&[bass], true)).unwrap()
        }),
    ];
    for (what, act) in moves {
        let mut rig = Rig::new("Anna");
        let (bass, _) = bass(&mut rig);
        let (keys, organ) = rig.add_instrument("Keys");
        play_notes(&mut rig, keys, BAR / 2, BAR);
        wait_for(&mut rig, organ);
        freeze(&mut rig, bass).unwrap();
        act(&mut rig, bass, keys);
        assert_eq!(rig.freeze_state(bass), FreezeState::Frozen, "{what}");
        let (played, bounced) = (listen(&mut rig, 2), bounce(&mut rig));
        unfreeze(&mut rig, bass);
        assert_same(what, &listen(&mut rig, 2), &played);
        assert_same(what, &bounce(&mut rig), &bounced);
    }
}

#[test]
fn solo_works_as_on_any_other_track() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    let (keys, organ) = rig.add_instrument("Keys");
    play_notes(&mut rig, keys, BAR, BAR);
    wait_for(&mut rig, organ);
    rig.solo_tracks(&[track], true);
    let alone = listen(&mut rig, 2);
    assert_eq!(difference(&heard, &alone), 0.0);
    rig.solo_tracks(&[track], false);
    rig.solo_tracks(&[keys], true);
    let other = listen(&mut rig, 2);
    assert_eq!(peak(&other[..BAR_SAMPLES]), 0.0);
    assert!(peak(&other[BAR_SAMPLES..]) > 0.02);
}

// ---- unfreezing ---------------------------------------------------------------------

/// The file plays on until the plug-ins do.
#[test]
fn nothing_is_silent_while_the_plug_ins_start() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    rig.plugins.is_slow.set(true);
    rig.unfreeze_track(track).unwrap();
    assert_eq!(names(&rig.song()), [""; 0]);
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
    let slot = rig.project().instrument(track).unwrap().id;
    assert_eq!(rig.slot_state(slot).status, SlotStatus::Loading);
    rig.plugins.is_slow.set(false);
    until_all_play(&mut rig, track);
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
}

/// Then the track says itself why it is silent.
#[test]
fn plug_ins_that_do_not_start_any_more_end_the_file_too() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    let kept = rig.project().clone();
    rig.plugins.is_broken.set(true);
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
    rig.unfreeze_track(track).unwrap();
    rig.until("they have failed", |rig| {
        let mut slots = rig.project().slots(track).iter();
        slots.all(|slot| matches!(rig.slot_state(slot.id).status, SlotStatus::Crashed(_)))
    });
    assert_eq!(peak(&listen(&mut rig, 2)), 0.0);
    assert_eq!(rig.project(), &kept);
}

#[test]
fn a_track_that_is_not_frozen_cannot_be_unfrozen() {
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    let error = rig.unfreeze_track(track).unwrap_err().to_string();
    assert_eq!(error, "“Bass” is not frozen.");
    freeze(&mut rig, track).unwrap();
    let error = rig.freeze_track(track).unwrap_err().to_string();
    assert_eq!(error, "“Bass” is frozen already.");
}

// ---- what changes it ----------------------------------------------------------------

/// With the tempo, the file would run out of step.
#[test]
fn after_a_change_of_the_tempo_a_track_is_silent_until_its_plug_ins_play() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    rig.plugins.is_slow.set(true);
    tempo(&mut rig, 90.);
    assert_eq!(peak(&listen(&mut rig, 2)), 0.0);
    assert_eq!(rig.freeze_state(track), FreezeState::Changed);
    let notices = rig.notices().join(" ");
    assert!(notices.contains("“Bass” has changed"), "{notices}");
    rig.plugins.is_slow.set(false);
    until_all_play(&mut rig, track);
    assert!(peak(&listen(&mut rig, 2)) > 0.02);
    // The file is still there for who takes that back.
    rig.undo(UndoScope::Edits).unwrap();
    until_unloaded(&mut rig);
    assert_eq!(rig.freeze_state(track), FreezeState::Frozen);
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
}

/// Otherwise an undo much later would freeze it by surprise.
#[test]
fn an_edit_of_a_changed_track_makes_it_an_ordinary_one() {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    tempo(&mut rig, 90.);
    rig.tick();
    // Its fader is not in the file.
    rig.edit(|e| e.set_volume(track, -3.)).unwrap();
    rig.tick();
    assert_eq!(rig.freeze_state(track), FreezeState::Changed);
    play_notes(&mut rig, track, 4 * BAR, BAR);
    until_all_play(&mut rig, track);
    assert_eq!(rig.freeze_state(track), FreezeState::Live);
    assert_eq!(names(&rig.song()), [""; 0]);
    rig.undo(UndoScope::Edits).unwrap();
    rig.undo(UndoScope::Edits).unwrap();
    rig.play_for(Duration::from_millis(100));
    assert_eq!(rig.freeze_state(track), FreezeState::Live);
    assert_eq!(rig.plugins.running().len(), 2);
}

#[test]
fn a_changed_track_can_be_frozen_again() {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    tempo(&mut rig, 90.);
    until_all_play(&mut rig, track);
    let heard = listen(&mut rig, 2);
    freeze(&mut rig, track).unwrap();
    until_unloaded(&mut rig);
    assert_eq!(rig.freeze_state(track), FreezeState::Frozen);
    file_of(&rig, track);
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
}

/// The undo of a deletion brings it back as it was.
#[test]
fn a_deleted_track_comes_back_frozen() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    rig.edit(|e| e.delete_tracks(&[track])).unwrap();
    assert_eq!(peak(&listen(&mut rig, 1)), 0.0);
    let loads = rig.plugins.loads.get();
    rig.undo(UndoScope::Edits).unwrap();
    rig.until("the file is there", |rig| {
        rig.freeze_state(track) == FreezeState::Frozen && rig.jobs().is_empty()
    });
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
    assert_eq!(rig.plugins.loads.get(), loads);
}

/// The settings of a frozen track are safe from an edit by accident.
#[test]
fn an_edit_of_a_frozen_track_is_refused() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    let clip = rig.project().clips_on(track).next().unwrap().id;
    let result = rig.edit(|e| e.delete_clips(&[clip]));
    assert_frozen(result.map_err(Into::into), "Bass");
    let slot = rig.project().slots(track)[1].id;
    assert_frozen(rig.bypass_plugin(slot, true), "Bass");
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
    // From the moment on in which it is unfrozen, everything goes.
    rig.unfreeze_track(track).unwrap();
    rig.edit(|e| e.delete_clips(&[clip])).unwrap();
    until_all_play(&mut rig, track);
    assert_eq!(peak(&listen(&mut rig, 2)), 0.0);
}

// ---- its file -----------------------------------------------------------------------

#[test]
fn a_damaged_or_missing_file_unfreezes_its_track() {
    type Break = fn(&Path);
    let ways: [(&str, Break); 3] = [
        ("damaged", |path| fs::write(path, "No sound").unwrap()),
        ("cut off", |path| {
            let file = fs::OpenOptions::new().write(true).open(path).unwrap();
            file.set_len(100_000).unwrap();
        }),
        ("unreadable", |path| {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0)).unwrap();
        }),
    ];
    for (what, destroy) in ways {
        let mut rig = Rig::new("Anna");
        let (track, heard) = frozen_bass(&mut rig);
        let path = file_of(&rig, track);
        rig.close();
        destroy(&path);
        rig.open();
        until_all_play(&mut rig, track);
        rig.until("it is not frozen", |rig| {
            rig.freeze_state(track) == FreezeState::Live
        });
        let notices = rig.notices().join(" ");
        assert!(
            notices.contains("“Bass” is not frozen any more."),
            "{what}: {notices}"
        );
        assert_eq!(names(&rig.song()), [""; 0], "{what}");
        assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0, "{what}");
    }
}

/// The samples are in memory, and the copy has a file of its own.
#[test]
fn a_frozen_track_stays_frozen_in_a_copy() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    let copy = rig.folder().join("Copy.moss");
    rig.save_as(&copy).unwrap();
    assert_eq!(rig.freeze_state(track), FreezeState::Frozen);
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
    rig.unfreeze_track(track).unwrap();
    assert_eq!(names(&copy), [""; 0]);
    assert_eq!(names(&rig.song()).len(), 1);
}

/// What the renders for other people trust.
#[test]
fn a_new_build_of_a_plug_in_is_entered_for_a_frozen_track() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    rig.plugins.build.set(3);
    let slot = rig.project().instrument(track).unwrap().id;
    rig.until("the build is entered", |rig| {
        rig.project().slot(slot).unwrap().plugin_build == Some([3; 16])
    });
    assert_eq!(rig.freeze_state(track), FreezeState::Frozen);
    assert!(rig.plugins.running().is_empty());
    assert_eq!(difference(&heard, &listen(&mut rig, 2)), 0.0);
}

// ---- playing and recording ----------------------------------------------------------
