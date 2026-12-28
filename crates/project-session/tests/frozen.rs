//! What a frozen track plays: its file instead of its regions, its instrument and its inserts,
//! which do not run. Everything behind the inserts stays live.

// See scripts/windows-skips.txt.
#![cfg(unix)]

#[path = "support/freezing.rs"]
mod freezing;
mod support;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::time::Duration;

use freezing::*;
use moss_project_model::{
    Automated, NewTake, NewTakes, StackKind, Tap, TimeSignature, TrackId, TrackKind, UndoScope,
};
use moss_project_session::{
    AutomationMode, Effect, FreezeState, LiveEvent, Offer, OfflineInput, RegionSound, SAMPLE_RATE,
    Session, SharingStatus, SlotStatus,
};
use support::{FakePlugins, Rig, Saving, TICK, attempts, difference, effect, peak, until};

// ---- helpers ------------------------------------------------------------------------

fn knobs(plugins: &FakePlugins) -> Vec<u8> {
    let running = plugins.running();
    let mut knobs: Vec<_> = running.iter().map(|plugin| plugin.knob()).collect();
    knobs.sort_unstable();
    knobs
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
    assert_same("the bass", &heard, &listen(&mut rig, 2));
    assert_eq!(rig.plugins.loads.get(), loads);
    assert!(rig.plugins.running().is_empty());

    unfreeze(&mut rig, track);
    assert_eq!(rig.freeze_state(track), FreezeState::Live);
    assert_eq!(names(&rig.song()), [""; 0]);
    assert_eq!(knobs(&rig.plugins), [77, 100]);
    assert_same("the bass", &heard, &listen(&mut rig, 2));
}

#[test]
fn a_frozen_track_is_still_frozen_when_the_song_is_opened_again() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    let loads = rig.plugins.loads.get();
    rig.open();
    assert_eq!(rig.freeze_state(track), FreezeState::Frozen);
    rig.until("the file is there", |rig| rig.jobs().is_empty());
    assert_same("the bass", &heard, &listen(&mut rig, 2));
    assert_eq!(rig.plugins.loads.get(), loads);

    unfreeze(&mut rig, track);
    assert_eq!(knobs(&rig.plugins), [77, 100]);
    rig.open();
    assert_eq!(rig.freeze_state(track), FreezeState::Live);
    until_all_play(&mut rig, track);
    assert_eq!(knobs(&rig.plugins), [77, 100]);
    assert_same("the bass", &heard, &listen(&mut rig, 2));
}

/// Who has read it once does not have to read it at each start.
#[test]
fn a_changed_track_says_nothing_when_the_song_is_opened_again() {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    tempo(&mut rig, 90.);
    until_all_play(&mut rig, track);
    let heard = listen(&mut rig, 2);
    rig.changes.clear();
    rig.open();
    until_all_play(&mut rig, track);
    assert_eq!(rig.freeze_state(track), FreezeState::Changed);
    assert_same("the bass", &heard, &listen(&mut rig, 2));
    assert_eq!(rig.notices(), [""; 0]);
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
    assert_same("the bass", &heard, &listen(&mut rig, 2));
    // Its regions still show a waveform.
    rig.open();
    rig.until("the file is there", |rig| rig.jobs().is_empty());
    assert!(rig.peaks(file).is_some());
    assert_same("the bass", &heard, &listen(&mut rig, 2));
    unfreeze(&mut rig, track);
    assert_same("the bass", &heard, &listen(&mut rig, 2));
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
            let folder = rig.create_track_stack(&[bass, keys], StackKind::Folder, "Band", None);
            let folder = folder.unwrap();
            rig.edit(|e| e.set_volume(folder, -5.)).unwrap();
        }),
        ("a summing stack", |rig, bass, keys| {
            let sum = rig.create_track_stack(&[bass, keys], StackKind::Summing, "Band", None);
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
    assert_same("alone", &heard, &alone);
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
    assert_same("the bass", &heard, &listen(&mut rig, 2));
    let slot = rig.project().instrument(track).unwrap().id;
    assert_eq!(rig.slot_state(slot).status, SlotStatus::Loading);
    rig.plugins.is_slow.set(false);
    until_all_play(&mut rig, track);
    assert_same("the bass", &heard, &listen(&mut rig, 2));
}

/// An effect of Moss is there at once, and is in the file already.
#[test]
fn the_file_goes_past_the_effects_that_are_there_already() {
    let mut rig = Rig::new("Anna");
    let (track, organ) = bass(&mut rig);
    let delay = rig.insert_effect(track, Effect::Delay, None).unwrap();
    let heard = listen(&mut rig, 2);
    freeze(&mut rig, track).unwrap();
    until_unloaded(&mut rig);
    rig.plugins.is_slow.set(true);
    rig.unfreeze_track(track).unwrap();
    assert_same("the bass", &heard, &listen(&mut rig, 2));
    assert_eq!(rig.slot_state(organ).status, SlotStatus::Loading);
    assert_eq!(rig.slot_state(delay).status, SlotStatus::Ready);
}

/// The recording has to be brought into its pitch first. Before that, it plays as it is.
#[test]
fn a_transposed_recording_never_falls_back_into_its_old_pitch() {
    let mut rig = Rig::new("Anna");
    let (track, _) = sing(&mut rig);
    let clip = rig.project().clips_on(track).next().unwrap().id;
    rig.edit(|e| e.set_region_transpose(&[clip], 2)).unwrap();
    freeze(&mut rig, track).unwrap();
    let heard = listen(&mut rig, 1);
    // This also forgets the recording in its pitch.
    rig.open();
    rig.until("the file is there", |rig| rig.jobs().is_empty());
    rig.play_for(Duration::from_millis(200));
    rig.play_from(0);
    let mut now = rig.play_for(Duration::from_millis(100));
    rig.unfreeze_track(track).unwrap();
    now.extend(rig.play_for(Duration::from_millis(1_500)));
    assert_same("the voice", &heard[..now.len()], &now);
    // It does not play its file for ever.
    rig.edit(|e| e.mute_clips(&[clip], true)).unwrap();
    let is_over = attempts().any(|_| peak(&listen(&mut rig, 1)) == 0.0);
    assert!(is_over);
}

/// It plays at its own tempo, as on every other track.
#[test]
fn a_recording_that_cannot_be_stretched_ends_the_file_too() {
    let mut rig = Rig::new("Anna");
    tempo(&mut rig, 40.);
    let (track, _) = sing(&mut rig);
    let clip = rig.project().clips_on(track).next().unwrap().id;
    rig.edit(|e| e.set_follow_tempo(&[clip], true)).unwrap();
    freeze(&mut rig, track).unwrap();
    // Ten times as fast.
    tempo(&mut rig, 400.);
    let is_heard = attempts().any(|_| peak(&listen(&mut rig, 4)) > 0.1);
    assert!(is_heard);
    let notices = rig.notices().join(" ");
    assert!(notices.contains("could not stretch"), "{notices}");
}

/// Then the track says itself why it is silent.
#[test]
fn plug_ins_that_do_not_start_any_more_end_the_file_too() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    let kept = rig.project().clone();
    rig.plugins.is_broken.set(true);
    assert_same("the bass", &heard, &listen(&mut rig, 2));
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

/// The window draws a slot only when it is told.
#[test]
fn everybody_hears_of_plug_ins_that_come_and_go() {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    let slots: Vec<_> = rig.project().slots(track).iter().map(|s| s.id).collect();
    type Step = fn(&mut Rig, TrackId);
    let steps: [(SlotStatus, Step); 3] = [
        (SlotStatus::Ready, |rig, track| {
            rig.unfreeze_track(track).unwrap()
        }),
        (SlotStatus::Frozen, |rig, track| {
            rig.freeze_track(track).map(drop).unwrap()
        }),
        (SlotStatus::Ready, |rig, _| tempo(rig, 90.)),
    ];
    let mut known: Vec<_> = slots.iter().map(|_| SlotStatus::Frozen).collect();
    let mut state = FreezeState::Frozen;
    for (end, act) in steps {
        act(&mut rig, track);
        for _ in attempts() {
            let changed = rig.tick();
            let now = rig.freeze_state(track);
            assert!(now == state || changed.tracks, "{now:?}");
            state = now;
            let told = changed.slots;
            for (slot, known) in slots.iter().zip(&mut known) {
                let now = rig.slot_state(*slot).status;
                assert!(*known == now || told.contains(slot), "{known:?} to {now:?}");
                *known = now;
            }
            if known.iter().all(|status| *status == end) {
                break;
            }
        }
        assert!(known.iter().all(|status| *status == end), "{known:?}");
    }
}

/// Somebody who unfreezes a track and freezes it again wants another file.
#[test]
fn a_track_is_rendered_anew_when_it_is_frozen_again() {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    let loads = rig.plugins.loads.get();
    rig.unfreeze_track(track).unwrap();
    freeze(&mut rig, track).unwrap();
    // Each of the two here, and once more to render.
    assert_eq!(rig.plugins.loads.get(), loads + 4);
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
    assert!(notices.contains("“Bass” sounds different now"), "{notices}");
    rig.plugins.is_slow.set(false);
    until_all_play(&mut rig, track);
    assert!(peak(&listen(&mut rig, 2)) > 0.02);
    // The file is still there for who takes that back.
    rig.undo(UndoScope::Edits).unwrap();
    until_unloaded(&mut rig);
    assert_eq!(rig.freeze_state(track), FreezeState::Frozen);
    assert_same("the bass", &heard, &listen(&mut rig, 2));
}

/// The file still runs in step.
#[test]
fn a_new_time_signature_leaves_no_gap() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    rig.plugins.is_slow.set(true);
    let signature = TimeSignature::new(3, 4);
    rig.edit(|e| e.set_signature(0, signature)).unwrap();
    assert_same("the bass", &heard, &listen(&mut rig, 2));
    assert_eq!(rig.freeze_state(track), FreezeState::Changed);
    rig.plugins.is_slow.set(false);
    until_all_play(&mut rig, track);
    assert_same("the bass", &heard, &listen(&mut rig, 2));
}

/// The project does not know it yet when the file fits again.
#[test]
fn a_knob_that_was_turned_while_a_track_played_live_is_kept() {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    let states = |rig: &Session| -> Vec<_> {
        let slots = rig.project().slots(track).iter();
        slots.map(|slot| slot.state).collect()
    };
    let before = states(&rig);
    tempo(&mut rig, 90.);
    until_all_play(&mut rig, track);
    rig.plugin().saving.set(Saving::Refused);
    rig.plugin().turn_knob(33);
    rig.tick();
    tempo(&mut rig, 120.);
    rig.play_for(Duration::from_secs(3));
    assert!(knobs(&rig.plugins).contains(&33));
    for () in attempts() {
        rig.play_for(Duration::from_millis(100));
        if rig.notices().join(" ").contains("cannot be saved") {
            break;
        }
    }
    rig.play_for(Duration::from_secs(1));
    assert!(knobs(&rig.plugins).contains(&33), "after it has failed");
    rig.plugin().saving.set(Saving::Works);
    rig.until("the settings are saved", |rig| states(rig) != before);
    rig.tick();
    assert_eq!(rig.freeze_state(track), FreezeState::Live);
    assert!(knobs(&rig.plugins).contains(&33));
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

/// It has to play live as long as it is armed. So it says that, and can be edited.
#[test]
fn an_undo_does_not_freeze_a_track_that_is_armed() {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    let fits_again_while_armed = |rig: &mut Rig| {
        tempo(rig, 90.);
        until_all_play(rig, track);
        rig.arm_track(track, true);
        rig.undo(UndoScope::Edits).unwrap();
        rig.play_for(Duration::from_millis(300));
        assert_eq!(rig.freeze_state(track), FreezeState::Changed);
    };
    fits_again_while_armed(&mut rig);
    let why = rig.freeze_track(track).unwrap_err().to_string();
    assert_eq!(why, "Turn off Record Enable on “Bass” to freeze it.");
    rig.arm_track(track, false);
    until_unloaded(&mut rig);
    assert_eq!(rig.freeze_state(track), FreezeState::Frozen);

    fits_again_while_armed(&mut rig);
    play_notes(&mut rig, track, 4 * BAR, BAR);
    rig.tick();
    assert_eq!(rig.freeze_state(track), FreezeState::Live);
    assert_eq!(names(&rig.song()), [""; 0]);
}

/// One sentence, not one for each.
#[test]
fn many_tracks_that_change_at_once_are_told_together() {
    let mut rig = Rig::new("Anna");
    let (bass, _) = frozen_bass(&mut rig);
    let (voice, _) = sing(&mut rig);
    freeze(&mut rig, voice).unwrap();
    let before = rig.notices().len();
    tempo(&mut rig, 90.);
    until_all_play(&mut rig, bass);
    rig.until("both play live", |rig| rig.jobs().is_empty());
    for track in [bass, voice] {
        assert_eq!(rig.freeze_state(track), FreezeState::Changed);
    }
    let text = "2 frozen tracks sound different now, so they play live again.";
    assert_eq!(rig.notices()[before..], [text]);
    assert_eq!(rig.offers(), [Offer::FreezeAgain]);
}

#[test]
fn a_stack_freezes_the_tracks_in_it() {
    use FreezeState::{Changed, Frozen, Live};
    let mut rig = Rig::new("Anna");
    let (line, _) = bass(&mut rig);
    let (voice, _) = sing(&mut rig);
    let (empty, _) = rig.add_instrument("Empty");
    let all = [line, voice, empty];
    let stack = rig
        .create_track_stack(&all, StackKind::Folder, "Band", None)
        .unwrap();
    assert_eq!(rig.freeze_targets(&[stack, line]).len(), 3);
    assert_eq!(rig.freeze_targets(&[TrackId::OUTPUT]), []);
    let states = |rig: &Session| [line, voice].map(|id| rig.freeze_state(id));

    rig.arm_track(voice, true);
    let error = rig.freeze_tracks(&[stack]).unwrap_err().to_string();
    assert_eq!(error, "Turn off Record Enable on “Voice” to freeze it.");
    assert_eq!(rig.freeze_job(line).unwrap().1.name, "Bass");
    assert!(rig.freeze_job(voice).is_none());
    assert_eq!(
        rig.can_freeze(&[stack]),
        [voice],
        "one is on its way, and one is empty"
    );
    rig.until("the bass is frozen", |rig| rig.freeze_state(line) == Frozen);

    rig.arm_track(voice, false);
    rig.freeze_tracks(&[stack]).unwrap();
    rig.until("both are frozen", |rig| states(rig) == [Frozen; 2]);
    assert_eq!(rig.can_unfreeze(&[stack]), [line, voice]);
    assert_eq!(rig.can_freeze(&[stack]), [], "only the empty one is left");
    let error = rig.freeze_tracks(&[empty]).unwrap_err().to_string();
    assert!(error.starts_with("“Empty” has no regions"), "{error}");

    tempo(&mut rig, 90.);
    rig.until("both have changed", |rig| states(rig) == [Changed; 2]);
    let changed = rig.changed_since_freeze();
    assert_eq!(changed, [line, voice]);
    rig.freeze_tracks(&changed).unwrap();
    assert_eq!(rig.changed_since_freeze(), []);
    rig.until("both are frozen again", |rig| states(rig) == [Frozen; 2]);

    rig.unfreeze_tracks(&[stack]).unwrap();
    assert_eq!(states(&rig), [Live; 2]);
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
    assert_same("the bass", &heard, &listen(&mut rig, 2));
}

#[test]
fn the_plug_ins_play_until_the_file_has_been_read() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    tempo(&mut rig, 90.);
    until_all_play(&mut rig, track);
    // Its file goes out of memory.
    rig.play_for(Duration::from_millis(100));
    tempo(&mut rig, 120.);
    rig.tick();
    assert_eq!(rig.freeze_state(track), FreezeState::Changed);
    for slot in rig.project().slots(track) {
        assert_eq!(rig.slot_state(slot.id).status, SlotStatus::Ready);
    }
    until_unloaded(&mut rig);
    assert_eq!(rig.freeze_state(track), FreezeState::Frozen);
    assert_same("the bass", &heard, &listen(&mut rig, 2));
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
    assert_same("the bass", &heard, &listen(&mut rig, 2));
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
    assert_same("the bass", &heard, &listen(&mut rig, 2));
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
            fs::set_permissions(path, fs::Permissions::from_mode(0o0)).unwrap();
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
        assert_same(what, &heard, &listen(&mut rig, 2));
    }
}

/// Whoever sends a song could let one lead to other files of the reader.
#[test]
fn links_and_foreign_names_do_not_count() {
    type Change = fn(&Path, &Path);
    let ways: [(&str, Change); 3] = [
        ("a link", |file, elsewhere| {
            fs::rename(file, elsewhere).unwrap();
            symlink(elsewhere, file).unwrap();
        }),
        ("a folder that is a link", |file, elsewhere| {
            let folder = file.parent().unwrap();
            fs::rename(folder, elsewhere).unwrap();
            symlink(elsewhere, folder).unwrap();
        }),
        ("another name", |file, _| {
            let name = file.file_stem().unwrap().to_str().unwrap();
            let name = format!("{}.wav", name.to_uppercase());
            fs::rename(file, file.with_file_name(name)).unwrap();
        }),
    ];
    for (what, change) in ways {
        let mut rig = Rig::new("Anna");
        let (track, _) = frozen_bass(&mut rig);
        let file = file_of(&rig, track);
        rig.close();
        change(&file, &rig.folder().join("Elsewhere"));
        rig.open();
        assert_eq!(rig.freeze_state(track), FreezeState::Live, "{what}");
        until_all_play(&mut rig, track);
        assert_eq!(rig.notices(), [""; 0], "{what}");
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
    assert_same("the bass", &heard, &listen(&mut rig, 2));
    rig.unfreeze_track(track).unwrap();
    assert_eq!(names(&copy), [""; 0]);
    assert_eq!(names(&rig.song()).len(), 1);
}

#[test]
fn a_track_without_a_file_in_the_copy_is_not_frozen_there() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    fs::remove_file(file_of(&rig, track)).unwrap();
    let copy = rig.folder().join("Copy.moss");
    rig.save_as(&copy).unwrap();
    assert_eq!(rig.freeze_state(track), FreezeState::Live);
    until_all_play(&mut rig, track);
    assert_same("the bass", &heard, &listen(&mut rig, 2));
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
    assert_same("the bass", &heard, &listen(&mut rig, 2));
}

// ---- playing and recording ----------------------------------------------------------

/// Sings into the armed tracks for so long, and returns what is heard.
fn sing_along(rig: &mut Rig, input: &mut OfflineInput, time: Duration) -> Vec<f32> {
    let mut heard = Vec::new();
    while heard.len() < 2 * (time.as_secs_f64() * SAMPLE_RATE) as usize {
        let at = rig.host_time();
        let part = rig.advance(TICK);
        input.feed(&vec![0.25; part.len() / 2], at);
        heard.extend(part);
        rig.tick();
    }
    heard
}

/// Whoever records hears the same from the first bar to the last.
#[test]
fn nothing_changes_over_before_a_recording_is_in_the_song() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    let voice = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let voice = voice.unwrap();
    let mut input = rig.use_offline_input(1);
    rig.arm_track(voice, true);
    let mut preferences = rig.preferences().clone();
    preferences.count_in_bars = 0;
    preferences.metronome_while_recording = false;
    preferences.software_monitoring = false;
    rig.set_preferences(preferences).unwrap();
    rig.play_for(Duration::from_millis(100));
    rig.seek(0);
    rig.record().unwrap();
    rig.unfreeze_track(track).unwrap();
    let mut now = sing_along(&mut rig, &mut input, Duration::from_secs(4));
    now.truncate(2 * BAR_SAMPLES);
    assert_same("while recording", &heard[..2 * BAR_SAMPLES], &now);
    assert!(rig.plugins.running().is_empty());
    assert_eq!(rig.project().clips_on(voice).count(), 0);
    rig.stop();
    // What was still on its way.
    sing_along(&mut rig, &mut input, Duration::from_secs(1));
    until_all_play(&mut rig, track);
    assert_eq!(rig.project().clips_on(voice).count(), 1);
    let clip = rig.project().clips_on(voice).next().unwrap().id;
    rig.edit(|e| e.delete_clips(&[clip])).unwrap();
    assert_same("afterwards", &heard, &listen(&mut rig, 2));
}

#[test]
fn a_frozen_track_takes_no_recording() {
    let mut rig = Rig::new("Anna");
    let (bass, _) = frozen_bass(&mut rig);
    let (voice, _) = sing(&mut rig);
    freeze(&mut rig, voice).unwrap();
    rig.use_offline_input(1);
    for (track, name) in [(bass, "Bass"), (voice, "Voice")] {
        let text = format!("“{name}” is frozen. Unfreeze it first.");
        for arm in [Session::arm_track, Session::arm_track_exclusively] {
            arm(&mut rig, track, true);
            assert!(!rig.track_state(track).armed);
            rig.tick();
            assert_eq!(rig.notices().last(), Some(&text));
            rig.changes.clear();
        }
        assert_frozen(rig.arm_for_recording(&[track], track, true, false), name);
    }
    rig.select_track(Some(bass));
    assert_frozen(rig.record(), "Bass");
    assert_frozen(rig.set_monitoring(voice, true), "Voice");
    let other = rig.edit(|e| {
        let other = e.add_track(TrackKind::Audio, "Other", None)?;
        e.move_tracks(&[other], Some(voice))?;
        Ok(other)
    });
    let other = other.unwrap();
    assert_frozen(rig.monitor_tracks(&[other, voice], true), "Voice");
    for track in [other, voice] {
        assert!(!rig.track_state(track).monitoring);
    }
    // The I button also goes out while it is on nowhere.
    rig.monitor_tracks(&[voice], false).unwrap();
    assert!(!rig.transport().recording);
}

/// Old notes would sound along with the new ones.
#[test]
fn a_recording_waits_for_the_plug_ins_of_its_track() {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    rig.select_track(Some(track));
    rig.plugins.is_slow.set(true);
    rig.unfreeze_track(track).unwrap();
    let error = rig.record().unwrap_err().to_string();
    assert_eq!(
        error,
        "“Bass” is still being unfrozen. Try again in a moment."
    );
    rig.plugins.is_slow.set(false);
    until_all_play(&mut rig, track);
    rig.record().unwrap();
}

#[test]
fn a_recording_waits_for_all_armed_tracks() {
    let mut rig = Rig::new("Anna");
    let (track, _) = sing(&mut rig);
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    wait_for(&mut rig, gain);
    freeze(&mut rig, track).unwrap();
    until_unloaded(&mut rig);
    let _input = rig.use_offline_input(1);
    rig.plugins.is_slow.set(true);
    rig.unfreeze_track(track).unwrap();
    rig.arm_track(track, true);
    assert!(rig.track_state(track).armed);
    let error = rig.record().unwrap_err().to_string();
    assert_eq!(
        error,
        "“Voice” is still being unfrozen. Try again in a moment."
    );
}

#[test]
fn keys_on_a_frozen_track_say_why_they_are_silent() {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    let press = |rig: &mut Rig| {
        rig.play_live(LiveEvent::NoteOn {
            key: 60,
            velocity: 100,
        });
        let heard = rig.play_for(Duration::from_millis(200));
        rig.play_live(LiveEvent::NoteOff { key: 60 });
        rig.play_for(Duration::from_secs(2));
        peak(&heard)
    };
    rig.play_for(Duration::from_secs(1));
    rig.select_track(Some(track));
    rig.changes.clear();
    assert_eq!(press(&mut rig), 0.0);
    assert_eq!(press(&mut rig), 0.0);
    assert_eq!(rig.notices(), ["“Bass” is frozen. Unfreeze it first."]);
    assert_eq!(rig.offers(), [Offer::Unfreeze(vec![track])]);
    assert!(rig.live_tracks().is_empty());
    assert!(!rig.audition(Some(track)));
    unfreeze(&mut rig, track);
    assert!(press(&mut rig) > 0.02);
    assert!(rig.audition(Some(track)));
}

/// What moves only in a hand is not heard, and letting go says why.
#[test]
fn nothing_in_a_hand_changes_a_frozen_track() {
    let mut rig = Rig::new("Anna");
    let (track, _) = sing(&mut rig);
    let equalizer = rig.insert_effect(track, Effect::Eq, None).unwrap();
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    wait_for(&mut rig, gain);
    let heard = listen(&mut rig, 2);
    freeze(&mut rig, track).unwrap();
    until_unloaded(&mut rig);

    let clip = rig.project().clips_on(track).next().unwrap().id;
    rig.hold_region_gains([(clip, -20.0)].into());
    assert_same("a region gain", &heard, &listen(&mut rig, 2));
    let result = rig.edit(|e| e.set_clip_gain(&[clip], -20.0));
    assert_frozen(result.map_err(Into::into), "Voice");
    rig.hold_region_gains(Default::default());

    let knob = Automated::Knob(equalizer, 302);
    rig.hold(knob, 12.0);
    assert_same("a knob", &heard, &listen(&mut rig, 2));
    assert_frozen(rig.release(knob), "Voice");
    assert_frozen(rig.set_value(knob, 12.0), "Voice");
    assert_frozen(rig.open_plugin_window(gain), "Voice");
    assert_frozen(rig.restart_plugin(gain), "Voice");
    assert_frozen(rig.prepare_parameter_edit(gain).map(drop), "Voice");
    assert_same("in the end", &heard, &listen(&mut rig, 2));

    // The fader is not in the file.
    rig.hold(Automated::Volume(track), -60.0);
    assert!(peak(&listen(&mut rig, 1)) < 0.01);
    rig.release(Automated::Volume(track)).unwrap();
}

/// Write goes over all curves of a track, but those of the inserts are in the file.
#[test]
fn the_fader_of_a_frozen_track_can_be_written() {
    let mut rig = Rig::new("Anna");
    let (track, _) = sing(&mut rig);
    let equalizer = rig.insert_effect(track, Effect::Eq, None).unwrap();
    let (knob, fader) = (Automated::Knob(equalizer, 302), Automated::Volume(track));
    rig.edit(|e| e.add_points(knob, &[(0, -12.0), (BAR, 12.0)]))
        .unwrap();
    freeze(&mut rig, track).unwrap();
    let curve = rig.project().curve(knob).cloned();
    rig.set_automation_mode(&[track], AutomationMode::Write);
    rig.play_from(0);
    rig.play_for(Duration::from_millis(300));
    rig.hold(fader, -20.0);
    rig.play_for(Duration::from_millis(300));
    rig.release(fader).unwrap();
    rig.stop();
    rig.play_for(Duration::from_millis(100));
    assert_eq!(rig.notices(), [""; 0]);
    assert!(rig.project().curve(fader).is_some());
    assert_eq!(rig.project().curve(knob).cloned(), curve);
    assert_eq!(rig.freeze_state(track), FreezeState::Frozen);
}

#[test]
fn listening_to_a_take_needs_a_live_track() {
    let mut rig = Rig::new("Anna");
    let (track, file) = sing(&mut rig);
    let takes = NewTakes {
        file,
        frames: BAR_SAMPLES as u64 / 2,
        bpm: rig.project().bpm(),
        takes: vec![NewTake {
            start: 0,
            end: BAR,
            frame: 0.0,
        }],
    };
    rig.edit(|e| e.record_takes(track, &takes, "Take")).unwrap();
    let clip = rig.project().clips_on(track).next().unwrap().clone();
    let take = rig.project().takes_of(&clip).unwrap().takes[0].id;
    let heard = listen(&mut rig, 2);
    freeze(&mut rig, track).unwrap();
    assert_frozen(rig.audition_take(clip.id, take, None, true), "Voice");
    // A file of the project plays alone, past all tracks.
    rig.play_file(file, 0).unwrap();
    assert!(peak(&rig.play_for(Duration::from_millis(500))) > 0.02);
    rig.stop_file();
    assert_same("afterwards", &heard, &listen(&mut rig, 2));

    rig.unfreeze_track(track).unwrap();
    until_all_play(&mut rig, track);
    rig.until("the track plays live", |rig| rig.jobs().is_empty());
    rig.audition_take(clip.id, take, None, true).unwrap();
    // It is not frozen while somebody listens.
    let why = rig.freeze_track(track).unwrap_err().to_string();
    assert!(why.starts_with("Stop listening to the take"), "{why}");
}

// ---- others -------------------------------------------------------------------------

/// Ben joins Anna's song. He has none of her plug-ins.
fn ben_joins(anna: &mut Rig) -> Rig {
    anna.share().unwrap();
    let mut ben = Rig::without_project("Ben");
    ben.plugins.uninstall(&effect());
    ben.plugins.uninstall(&support::instrument());
    anna.until("Anna can invite him", |anna| {
        anna.sharing().status == SharingStatus::Connected && anna.sharing().unsent == 0
    });
    ben.join(&anna.sharing().invite.clone().unwrap());
    ben
}

#[test]
fn somebody_without_the_plug_ins_hears_a_frozen_track() {
    let mut anna = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut anna);
    let mut ben = ben_joins(&mut anna);
    let clip = anna.project().clips_on(track).next().unwrap().id;
    until([&mut anna, &mut ben], "Ben has the sound", |[_, ben]| {
        ben.region_sound(clip) == Some(RegionSound::UpToDate)
    });
    let his = listen(&mut ben, 2);
    let most = difference(&heard, &his);
    assert!(most < 1e-4, "{most}");
    assert_eq!(anna.freeze_state(track), FreezeState::Frozen);
    assert_eq!(ben.freeze_state(track), FreezeState::Live);
    assert!(anna.plugins.running().is_empty());
}

/// His own build would make her renders old.
#[test]
fn a_build_of_somebody_else_is_not_entered() {
    let mut anna = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut anna);
    let builds = |rig: &Rig| -> Vec<_> {
        let slots = rig.project().slots(track).iter();
        slots.map(|slot| slot.plugin_build).collect()
    };
    let hers = builds(&anna);
    let mut ben = ben_joins(&mut anna);
    let clip = anna.project().clips_on(track).next().unwrap().id;
    until([&mut anna, &mut ben], "Ben has the sound", |[_, ben]| {
        ben.region_sound(clip) == Some(RegionSound::UpToDate)
    });
    ben.plugins.install(&effect());
    ben.plugins.install(&support::instrument());
    ben.plugins.build.set(3);
    freeze(&mut ben, track).unwrap();
    assert_eq!(ben.freeze_state(track), FreezeState::Frozen);
    ben.play_for(Duration::from_millis(100));
    assert_eq!(builds(&ben), hers);
}

#[test]
fn somebody_else_can_change_a_frozen_track() {
    let mut anna = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut anna);
    let mut ben = ben_joins(&mut anna);
    let clip = anna.project().clips_on(track).next().unwrap().id;
    let see = |anna: &mut Rig, ben: &mut Rig, is_muted| {
        until([anna, ben], "both have it", |rigs| {
            let mut rigs = rigs.iter();
            rigs.all(|rig| {
                rig.project()
                    .clip(clip)
                    .is_some_and(|c| c.muted == is_muted)
            })
        })
    };
    see(&mut anna, &mut ben, false);
    let steps = anna.editor().changes_since(0).count();
    anna.plugins.is_slow.set(true);
    ben.edit(|e| e.mute_clips(&[clip], true)).unwrap();
    see(&mut anna, &mut ben, true);
    // Better an old sound than none.
    assert_same("until the plug-ins play", &heard, &listen(&mut anna, 2));
    assert_eq!(anna.freeze_state(track), FreezeState::Changed);
    let notices = anna.notices().join(" ");
    assert!(notices.contains("“Bass” sounds different now"), "{notices}");
    anna.plugins.is_slow.set(false);
    until_all_play(&mut anna, track);
    assert_eq!(peak(&listen(&mut anna, 2)), 0.0);

    ben.edit(|e| e.mute_clips(&[clip], false)).unwrap();
    see(&mut anna, &mut ben, false);
    until_unloaded(&mut anna);
    assert_eq!(anna.freeze_state(track), FreezeState::Frozen);
    assert_same("as before", &heard, &listen(&mut anna, 2));
    let new = anna.editor().changes_since(0).skip(steps);
    let labels: Vec<_> = new.map(|change| change.label.as_str()).collect();
    assert_eq!(labels, ["Mute Region", "Unmute Region"]);
}
