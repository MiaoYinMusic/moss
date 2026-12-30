//! A frozen track with an effect that hears other tracks. What they do to it is in its file.
//! They stay free, and after an edit of them the track plays live again.

#[path = "support/freezing.rs"]
mod freezing;
mod support;

use std::time::{Duration, Instant};

use freezing::*;
use moss_project_model::{
    Automated, NewNote, NewTake, NewTakes, TICKS_PER_QUARTER as BEAT, Tap, TrackId, TrackKind,
    UndoScope,
};
use moss_project_session::{
    Effect, EqBand, FileState, FreezeState, RegionSound, SessionError, SharingStatus, SlotStatus,
};
use support::{LIMIT, Rig, Saving, difference, effect, instrument, peak, until};

/// The drums hold the gain of the bass open. Nobody hears them otherwise.
struct Song {
    /// One bar, and an echo that goes on in front of the gain.
    bass: TrackId,
    organ: moss_project_model::SlotId,
    duck: moss_project_model::SlotId,
    /// Four bars. It plays into the drums.
    kick: TrackId,
    boom: moss_project_model::SlotId,
    drums: TrackId,
}

fn song(rig: &mut Rig) -> Song {
    let (kick, boom) = rig.add_instrument("Kick");
    for bar in 0..4 {
        play_notes(rig, kick, bar * BAR, BAR);
    }
    wait_for(rig, boom);
    let drums = rig.edit(|e| {
        let drums = e.add_track(TrackKind::Bus, "Drums", None)?;
        e.set_output(&[kick], drums)?;
        e.set_output(&[drums], None)?;
        e.set_volume(kick, -3.)?;
        Ok(drums)
    });
    let drums = drums.unwrap();
    // Its sound is soft for a gain.
    let boost = rig.insert_effect(drums, Effect::Gain, None).unwrap();
    let (bass, organ) = bass(rig);
    let echo = rig.insert_effect(bass, Effect::Delay, None).unwrap();
    rig.edit(|e| {
        e.turn_knobs(boost, &[(0, Some(24.))])?;
        e.turn_knobs(echo, &[(3, Some(45.)), (11, Some(80.))])
    })
    .unwrap();
    let duck = rig.insert_plugin(bass, effect(), None).unwrap();
    wait_for(rig, duck);
    rig.edit(|e| e.set_side_chain(&[duck], Some(drums)))
        .unwrap();
    until_all_play(rig, bass);
    Song {
        bass,
        organ,
        duck,
        kick,
        boom,
        drums,
    }
}

/// The only file in the folder that is for this track.
fn sound_of(rig: &Rig, track: TrackId) -> Vec<f32> {
    let key = rig.project().freeze_key(track).unwrap();
    let name = format!("{:032x}-{key}.wav", track.raw());
    assert!(names(&rig.song()).contains(&name));
    read(&rig.song().join("freeze").join(name))
}

/// The first bars, after the echo of the last time has died away.
fn hear(rig: &mut Rig, bars: usize) -> Vec<f32> {
    rig.play_for(Duration::from_secs(12));
    listen(rig, bars)
}

fn until_frozen(rig: &mut Rig, song: &Song) {
    rig.until("the file plays", |rig| {
        rig.freeze_state(song.bass) == FreezeState::Frozen
            && rig.slot_state(song.organ).status == SlotStatus::Frozen
    });
}

#[test]
fn the_file_has_what_other_tracks_do_to_it() {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    let heard = hear(&mut rig, 3);
    // The echo goes on for longer than the regions of the bass, and so does the kick.
    assert!(peak(&heard[BAR_SAMPLES + 48_000..]) > 1e-3);
    freeze(&mut rig, song.bass).unwrap();
    assert_same("the file", &heard, &sound_of(&rig, song.bass));
    until_frozen(&mut rig, &song);
    assert_same("the frozen bass", &heard, &hear(&mut rig, 3));
    assert_eq!(rig.slot_state(song.duck).status, SlotStatus::Frozen);
    assert_eq!(rig.slot_state(song.boom).status, SlotStatus::Ready);
}

/// A band of an EQ moves in steps, and those are at the same places of the song in the file.
#[test]
fn the_file_has_a_band_that_the_drums_push_down() {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    let before = hear(&mut rig, 3);
    let eq = rig.insert_effect(song.bass, Effect::Eq, None).unwrap();
    let band = EqBand::of(2);
    rig.edit(|e| {
        let knobs = [
            (band.frequency, 2000.),
            (band.range, -18.),
            (band.threshold, -50.),
        ];
        e.turn_knobs(eq, &knobs.map(|(knob, value)| (knob, Some(value))))?;
        e.set_side_chain(&[eq], Some(song.drums))
    })
    .unwrap();
    until_all_play(&mut rig, song.bass);
    let heard = hear(&mut rig, 3);
    assert!(peak(&heard) < 0.5 * peak(&before));
    freeze(&mut rig, song.bass).unwrap();
    assert_same("the file", &heard, &sound_of(&rig, song.bass));
}

/// Without a side chain, an insert can still go on moving after the last region.
#[test]
fn a_tail_follows_the_curves_of_its_inserts() {
    let mut rig = Rig::new("Anna");
    let (track, organ) = bass(&mut rig);
    rig.insert_effect(track, Effect::Delay, None).unwrap();
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    wait_for(&mut rig, gain);
    let feedback = Automated::Knob(rig.project().slots(track)[1].id, 3);
    rig.edit(|e| {
        let points = [(0, 0.4), (BAR + BEAT / 4, 0.4), (BAR + BEAT, 0.6)];
        e.add_points(feedback, &points)
    })
    .unwrap();
    wait_for(&mut rig, organ);
    let heard = hear(&mut rig, 10);
    assert!(peak(&heard[BAR_SAMPLES + 48_000..]) > 1e-3);
    freeze(&mut rig, track).unwrap();
    assert_same("the file", &heard, &sound_of(&rig, track));
}

// ---- edits of what steers it ----------------------------------------------------------

type Edit = fn(&mut Rig, &Song);

/// Makes the edit. How often it has to be undone.
fn steps_of(rig: &mut Rig, song: &Song, edit: Edit) -> usize {
    let before = rig.history().len();
    edit(rig, song);
    rig.history().len() - before
}

fn undo(rig: &mut Rig, count: usize) {
    for _ in 0..count {
        rig.undo(UndoScope::Everything).unwrap();
    }
}

const EDITS: [(&str, Edit); 9] = [
    ("the fader of the kick", |rig, song| {
        rig.edit(|e| e.set_volume(song.kick, -9.)).unwrap();
    }),
    ("the muted kick", |rig, song| {
        rig.edit(|e| e.mute_tracks(&[song.kick], true)).unwrap();
    }),
    ("a note of the kick", |rig, song| {
        let clip = rig.project().clips_on(song.kick).next().unwrap();
        let source = clip.source;
        let note = NewNote {
            hold: Default::default(),
            start: 0,
            length: BEAT,
            key: 40,
            velocity: 90,
        };
        rig.edit(|e| e.add_notes(source, &[note])).unwrap();
    }),
    ("the kick goes elsewhere", |rig, song| {
        rig.edit(|e| e.set_output(&[song.kick], None)).unwrap();
    }),
    ("a send in place of the output", |rig, song| {
        rig.edit(|e| {
            e.group("Send", |e| {
                e.set_output(&[song.kick], None)?;
                let send = e.add_send(song.kick, song.drums)?;
                e.set_send_level(send, -20.)?;
                e.set_send_tap(send, Tap::PreFader)
            })
        })
        .unwrap();
    }),
    ("no kick", |rig, song| {
        rig.edit(|e| e.delete_tracks(&[song.kick])).unwrap();
    }),
    ("no drums", |rig, song| {
        rig.edit(|e| {
            e.group("Delete", |e| {
                e.delete_tracks(&[song.drums])?;
                // Otherwise it is heard now.
                e.set_output(&[song.kick], None)
            })
        })
        .unwrap();
    }),
    ("an effect on the drums", |rig, song| {
        let slot = rig.insert_effect(song.drums, Effect::Gain, None).unwrap();
        rig.edit(|e| e.turn_knobs(slot, &[(0, Some(-12.))]))
            .unwrap();
    }),
    ("the curve of the kick", |rig, song| {
        let points = [(0, -30.), (BAR, 0.)];
        rig.edit(|e| e.add_points(Automated::Volume(song.kick), &points))
            .unwrap();
    }),
];

/// The file goes on until the plug-ins of the bass play. Nothing is silent in between.
#[test]
fn an_edit_of_what_steers_a_frozen_track_lets_it_play_live_again() {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    let heard = hear(&mut rig, 3);
    freeze(&mut rig, song.bass).unwrap();
    until_frozen(&mut rig, &song);
    for (name, edit) in EDITS {
        let notices = rig.notices().len();
        rig.plugins.is_slow.set(true);
        let steps = steps_of(&mut rig, &song, edit);
        rig.tick();
        assert_eq!(rig.freeze_state(song.bass), FreezeState::Changed, "{name}");
        assert_same(name, &heard, &hear(&mut rig, 3));
        let news = rig.notices()[notices..].join(" ");
        let text = "“Bass” sounds different now, so it plays live again.";
        assert_eq!(news, text, "{name}");
        assert_eq!(rig.slot_state(song.organ).status, SlotStatus::Loading);
        rig.plugins.is_slow.set(false);
        until_all_play(&mut rig, song.bass);
        let now = hear(&mut rig, 3);
        assert!(difference(&heard, &now) > 1e-3, "{name}");
        // Its file is still there.
        assert_eq!(names(&rig.song()).len(), 1, "{name}");
        undo(&mut rig, steps);
        until_frozen(&mut rig, &song);
        assert_same(name, &heard, &hear(&mut rig, 3));
        assert_eq!(rig.notices().len(), notices + 1, "{name}");
    }
}

/// A freeze after the edit has what is heard then.
#[test]
fn a_track_can_be_frozen_again_after_an_edit_of_what_steers_it() {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    freeze(&mut rig, song.bass).unwrap();
    let first = sound_of(&rig, song.bass);
    let before = names(&rig.song());
    for (name, edit) in EDITS {
        let steps = steps_of(&mut rig, &song, edit);
        until_all_play(&mut rig, song.bass);
        let heard = hear(&mut rig, 3);
        freeze(&mut rig, song.bass).unwrap();
        let file = names(&rig.song());
        assert_eq!(file.len(), 1, "{name}");
        assert_ne!(file, before, "{name}");
        // Nothing opens the gain in some of them.
        if peak(&heard) > 1e-3 {
            assert_same(name, &heard, &sound_of(&rig, song.bass));
        } else {
            assert!(peak(&sound_of(&rig, song.bass)) < 1e-3, "{name}");
        }
        until_frozen(&mut rig, &song);
        undo(&mut rig, steps);
        until_all_play(&mut rig, song.bass);
    }
    freeze(&mut rig, song.bass).unwrap();
    assert_eq!(first, sound_of(&rig, song.bass));
}

/// It ends 30 seconds after the last region of the bass, with bar 16.
#[test]
fn what_comes_after_its_file_leaves_a_track_frozen() {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    freeze(&mut rig, song.bass).unwrap();
    until_frozen(&mut rig, &song);
    let file = sound_of(&rig, song.bass);
    play_notes(&mut rig, song.kick, 16 * BAR, BAR);
    rig.play_for(Duration::from_millis(100));
    assert_eq!(rig.freeze_state(song.bass), FreezeState::Frozen);
    rig.unfreeze_track(song.bass).unwrap();
    until_all_play(&mut rig, song.bass);
    freeze(&mut rig, song.bass).unwrap();
    assert_eq!(file, sound_of(&rig, song.bass));
    play_notes(&mut rig, song.kick, 15 * BAR, BAR);
    rig.tick();
    assert_eq!(rig.freeze_state(song.bass), FreezeState::Changed);
}

/// Only a new tempo silences it: the kick would be somewhere else.
#[test]
fn only_the_tempo_silences_a_steered_track() {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    freeze(&mut rig, song.bass).unwrap();
    until_frozen(&mut rig, &song);
    rig.plugins.is_slow.set(true);
    tempo(&mut rig, 60.);
    assert_eq!(peak(&hear(&mut rig, 2)), 0.0);
    rig.plugins.is_slow.set(false);
    until_all_play(&mut rig, song.bass);
    assert!(peak(&hear(&mut rig, 2)) > 1e-3);
}

// ---- solo -----------------------------------------------------------------------------

/// A detector hears its track whatever is soloed, so solo is no part of a file.
#[test]
fn solo_never_reaches_a_detector() {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    let check = |rig: &mut Rig, heard: &[f32]| {
        for (what, soloed, is_heard) in [
            ("the bass", song.bass, true),
            ("the kick", song.kick, false),
            ("the drums", song.drums, false),
        ] {
            rig.solo_tracks(&[soloed], true);
            let now = hear(rig, 2);
            rig.solo_tracks(&[soloed], false);
            match is_heard {
                true => assert_same(what, heard, &now),
                false => assert_eq!(peak(&now), 0.0, "{what}"),
            }
        }
    };
    let heard = hear(&mut rig, 2);
    check(&mut rig, &heard);
    // A freeze has no solo.
    rig.solo_tracks(&[song.bass], true);
    freeze(&mut rig, song.bass).unwrap();
    rig.solo_tracks(&[song.bass], false);
    until_frozen(&mut rig, &song);
    check(&mut rig, &heard);
    assert_eq!(rig.freeze_state(song.bass), FreezeState::Frozen);
}

/// Nothing in the project changes by that, so the frozen track plays its file.
#[test]
fn a_take_of_what_steers_a_frozen_track_can_be_heard() {
    let mut rig = Rig::new("Anna");
    let (voice, file) = sing(&mut rig);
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
    rig.edit(|e| e.record_takes(voice, &takes, "Take")).unwrap();
    let clip = rig.project().clips_on(voice).next().unwrap().clone();
    let take = rig.project().takes_of(&clip).unwrap().takes[0].id;
    let (track, _) = bass(&mut rig);
    let duck = rig.insert_plugin(track, effect(), None).unwrap();
    wait_for(&mut rig, duck);
    rig.edit(|e| e.set_side_chain(&[duck], Some(voice)))
        .unwrap();
    until_all_play(&mut rig, track);
    freeze(&mut rig, track).unwrap();
    until_unloaded(&mut rig);
    rig.audition_take(clip.id, take, None, true).unwrap();
    rig.until("the take plays", |rig| {
        rig.auditioned_take().is_some_and(|take| take.is_playing)
    });
    assert!(peak(&rig.play_for(Duration::from_millis(300))) > 0.02);
    assert_eq!(rig.freeze_state(track), FreezeState::Frozen);
    // The bass itself plays no other take, so it can also be frozen meanwhile.
    rig.unfreeze_track(track).unwrap();
    let job = rig.freeze_track(track).unwrap();
    assert!(rig.cancel(job));
    let why = rig.freeze_track(voice).unwrap_err().to_string();
    assert!(why.contains("Stop listening to the take"), "{why}");
    rig.end_audition();
}

/// Although only a sound below -90 dB comes after its last region here.
#[test]
fn a_file_is_as_long_next_to_another_frozen_track() {
    let mut rig = Rig::new("Anna");
    let (voice, _) = sing(&mut rig);
    let clip = rig.project().clips_on(voice).next().unwrap().id;
    let quiet = rig.insert_effect(voice, Effect::Gain, None).unwrap();
    rig.edit(|e| {
        e.trim_right(&[(clip, BEAT)])?;
        e.set_clip_gain(&[clip], -30.)?;
        e.turn_knobs(quiet, &[(0, Some(-60.))])
    })
    .unwrap();
    let (track, _) = bass(&mut rig);
    freeze(&mut rig, voice).unwrap();
    let alone = sound_of(&rig, voice);
    assert!(alone.len() > BAR_SAMPLES / 4);
    unfreeze(&mut rig, voice);
    freeze(&mut rig, track).unwrap();
    freeze(&mut rig, voice).unwrap();
    assert_eq!(alone.len(), sound_of(&rig, voice).len());
}

// ---- several of them ------------------------------------------------------------------

/// The kick plays its own file for the bass, and none of its plug-ins runs for that.
#[test]
fn a_frozen_track_can_steer_a_frozen_track() {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    let heard = hear(&mut rig, 3);
    freeze(&mut rig, song.kick).unwrap();
    let loads = rig.plugins.loads.get();
    freeze(&mut rig, song.bass).unwrap();
    assert_eq!(rig.plugins.loads.get() - loads, 2, "only those of the bass");
    assert_same("the file", &heard, &sound_of(&rig, song.bass));
    until_unloaded(&mut rig);
    assert_same("both", &heard, &hear(&mut rig, 3));

    let kick = rig.project().clips_on(song.kick).next().unwrap().id;
    let refused = rig.edit(|e| e.mute_clips(&[kick], true));
    assert_frozen(refused.map_err(SessionError::from), "Kick");
    assert_eq!(rig.freeze_state(song.bass), FreezeState::Frozen);
    // It sounds the same without its file.
    unfreeze(&mut rig, song.kick);
    assert_eq!(rig.freeze_state(song.bass), FreezeState::Frozen);
    assert_same("the bass", &heard, &hear(&mut rig, 3));
    rig.edit(|e| e.mute_clips(&[kick], true)).unwrap();
    rig.tick();
    assert_eq!(rig.freeze_state(song.bass), FreezeState::Changed);
}

/// The drums steer the bass, and that steers the keys.
#[test]
fn a_chain_of_frozen_tracks_changes_together() {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    let (keys, organ) = rig.add_instrument("Keys");
    play_notes(&mut rig, keys, 0, 2 * BAR);
    wait_for(&mut rig, organ);
    let duck = rig.insert_plugin(keys, effect(), None).unwrap();
    wait_for(&mut rig, duck);
    rig.edit(|e| {
        e.set_side_chain(&[duck], Some(song.bass))?;
        e.set_output(&[song.bass], None)
    })
    .unwrap();
    until_all_play(&mut rig, keys);
    let heard = hear(&mut rig, 2);
    for track in [keys, song.bass] {
        freeze(&mut rig, track).unwrap();
    }
    assert_same("the file", &heard, &sound_of(&rig, keys));
    let states = |rig: &Rig| [song.bass, keys].map(|track| rig.freeze_state(track));
    assert_eq!(states(&rig), [FreezeState::Frozen; 2]);
    until_frozen(&mut rig, &song);
    assert_same("the keys", &heard, &hear(&mut rig, 2));

    let notices = rig.notices().len();
    rig.edit(|e| e.set_volume(song.kick, -9.)).unwrap();
    rig.tick();
    assert_eq!(states(&rig), [FreezeState::Changed; 2]);
    let news = rig.notices()[notices..].join(" ");
    let text = "2 frozen tracks sound different now, so they play live again.";
    assert_eq!(news, text);
    until_all_play(&mut rig, keys);
    rig.undo(UndoScope::Everything).unwrap();
    until_frozen(&mut rig, &song);
    assert_eq!(states(&rig), [FreezeState::Frozen; 2]);
    assert_same("the keys", &heard, &hear(&mut rig, 2));

    // Nothing can close the chain into a loop.
    let slot = rig.insert_plugin(song.drums, effect(), None).unwrap();
    rig.tick();
    let states_before = states(&rig);
    let error = rig.edit(|e| e.set_side_chain(&[slot], Some(keys)));
    let error = error.unwrap_err().to_string();
    assert!(error.contains("feedback loop"), "{error}");
    rig.tick();
    assert_eq!(states(&rig), states_before);
}

// ---- what a freeze needs of them ------------------------------------------------------

#[test]
fn a_knob_in_front_of_a_detector_is_in_the_file() {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    let boost = rig.insert_plugin(song.drums, effect(), None).unwrap();
    wait_for(&mut rig, boost);
    rig.plugin().turn_knob(200);
    freeze(&mut rig, song.bass).unwrap();
    let frozen = sound_of(&rig, song.bass);
    rig.until("nothing changes any more", |rig| {
        rig.freeze_state(song.bass) == FreezeState::Frozen
    });
    let start = Instant::now();
    rig.until("a moment has passed", |_| {
        start.elapsed() > Duration::from_millis(1_500)
    });
    assert_eq!(rig.freeze_state(song.bass), FreezeState::Frozen);
    unfreeze(&mut rig, song.bass);
    assert_same("the bass", &hear(&mut rig, 3), &frozen);
}

#[test]
fn a_track_is_not_frozen_if_nobody_knows_what_steers_it() {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    let boost = rig.insert_plugin(song.drums, effect(), None).unwrap();
    wait_for(&mut rig, boost);
    rig.plugin().turn_knob(200);
    rig.plugin().saving.set(Saving::Refused);
    let why = freeze(&mut rig, song.bass).unwrap_err();
    assert!(why.contains("settings of “Fake Gain”"), "{why}");
    assert_eq!(names(&rig.song()), [""; 0]);
    rig.plugin().saving.set(Saving::Works);
    freeze(&mut rig, song.bass).unwrap();
}

/// A track that nobody hears in it can have a plug-in that never answers.
#[test]
fn only_what_steers_a_track_has_to_answer() {
    let mut rig = Rig::new("Anna");
    let (keys, organ) = rig.add_instrument("Keys");
    play_notes(&mut rig, keys, 0, BAR);
    wait_for(&mut rig, organ);
    rig.plugin().turn_knob(99);
    rig.plugin().saving.set(Saving::NoAnswer);
    let song = song(&mut rig);
    let start = Instant::now();
    freeze(&mut rig, song.bass).unwrap();
    assert!(start.elapsed() < LIMIT / 2);
}

#[test]
fn a_track_is_not_frozen_without_a_plug_in_that_steers_it() {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    rig.plugins.uninstall(&instrument());
    let (voice, _) = sing(&mut rig);
    rig.insert_effect(voice, Effect::Delay, None).unwrap();
    let duck = rig.insert_plugin(voice, effect(), None).unwrap();
    wait_for(&mut rig, duck);
    rig.edit(|e| e.set_side_chain(&[duck], Some(song.drums)))
        .unwrap();
    rig.open();
    until_all_play(&mut rig, voice);
    let why = freeze(&mut rig, voice).unwrap_err();
    assert!(why.starts_with("“Voice” was not frozen."), "{why}");
    assert!(
        why.contains("“Fake Organ”") && why.contains("missing here"),
        "{why}"
    );
    assert_eq!(names(&rig.song()), [""; 0]);
    // Nobody hears the drums any more.
    rig.bypass_plugin(duck, true).unwrap();
    freeze(&mut rig, voice).unwrap();
}

#[test]
fn a_track_is_not_frozen_without_a_recording_that_steers_it() {
    let mut rig = Rig::new("Anna");
    let (voice, file) = sing(&mut rig);
    let (track, _) = bass(&mut rig);
    let duck = rig.insert_plugin(track, effect(), None).unwrap();
    wait_for(&mut rig, duck);
    rig.edit(|e| e.set_side_chain(&[duck], Some(voice)))
        .unwrap();
    rig.close();
    let stored = format!("files/{file}.wav");
    std::fs::remove_file(rig.song().join(stored)).unwrap();
    rig.open();
    rig.until("the file is missed", |rig| {
        rig.file_state(file) == FileState::Missing
    });
    until_all_play(&mut rig, track);
    let why = freeze(&mut rig, track).unwrap_err();
    assert!(why.contains("is missing here"), "{why}");
    assert_eq!(names(&rig.song()), [""; 0]);
}

#[test]
fn a_track_is_not_frozen_behind_a_device_of_a_newer_moss() {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    support::future_slot(&mut rig, song.kick, true);
    let why = rig.freeze_track(song.bass).unwrap_err().to_string();
    assert!(why.contains("needs a newer Moss"), "{why}");
}

#[test]
fn a_track_that_steers_changes_while_the_file_is_made() {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    rig.plugins
        .holds_renders
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let job = rig.freeze_track(song.bass).unwrap();
    rig.until("it renders", |rig| {
        rig.bounce_jobs()
            .any(|(id, state)| id == job && state.fraction.is_some())
    });
    rig.edit(|e| e.set_volume(song.kick, -9.)).unwrap();
    rig.plugins
        .holds_renders
        .store(false, std::sync::atomic::Ordering::Relaxed);
    let why = finish(&mut rig, job).unwrap_err();
    assert!(why.contains("changed meanwhile"), "{why}");
    assert_eq!(names(&rig.song()), [""; 0]);
    freeze(&mut rig, song.bass).unwrap();
}

// ---- somebody else --------------------------------------------------------------------

/// Anna plays the kick with a plug-in that Ben does not have. He hears her renders of it, and
/// so does the detector of his own track.
#[test]
fn a_plug_in_that_is_not_here_can_steer_a_frozen_track() {
    let mut anna = Rig::new("Anna");
    let (kick, boom) = anna.add_instrument("Kick");
    for bar in 0..2 {
        play_notes(&mut anna, kick, bar * BAR, BAR);
    }
    wait_for(&mut anna, boom);
    anna.edit(|e| e.set_output(&[kick], None)).unwrap();
    anna.share().unwrap();
    let mut ben = Rig::without_project("Ben");
    ben.plugins.uninstall(&instrument());
    anna.until("Anna can invite him", |anna| {
        anna.sharing().status == SharingStatus::Connected && anna.sharing().unsent == 0
    });
    ben.join(&anna.sharing().invite.clone().unwrap());
    let regions: Vec<_> = anna.project().clips_on(kick).map(|clip| clip.id).collect();
    let until_heard = |anna: &mut Rig, ben: &mut Rig| {
        until([anna, ben], "Ben has the sound", |[_, ben]| {
            let mut regions = regions.iter();
            regions.all(|clip| ben.region_sound(*clip) == Some(RegionSound::UpToDate))
        })
    };
    until_heard(&mut anna, &mut ben);

    let (voice, _) = sing(&mut ben);
    ben.insert_effect(voice, Effect::Delay, None).unwrap();
    let duck = ben.insert_plugin(voice, effect(), None).unwrap();
    wait_for(&mut ben, duck);
    ben.edit(|e| e.set_side_chain(&[duck], Some(kick))).unwrap();
    until_all_play(&mut ben, voice);
    let heard = hear(&mut ben, 2);
    assert!(peak(&heard[BAR_SAMPLES..]) > 1e-3);
    freeze(&mut ben, voice).unwrap();
    assert_same("the file", &heard, &sound_of(&ben, voice));
    assert_same("the voice", &heard, &hear(&mut ben, 2));

    // Her new notes reach him before their sound does.
    let source = anna.project().clip(regions[0]).unwrap().source;
    let note = NewNote {
        hold: Default::default(),
        start: 0,
        length: BEAT,
        key: 40,
        velocity: 90,
    };
    let notices = ben.notices().len();
    anna.edit(|e| e.add_notes(source, &[note])).unwrap();
    until([&mut anna, &mut ben], "Ben has the note", |[_, ben]| {
        ben.freeze_state(voice) == FreezeState::Changed
    });
    let news = ben.notices()[notices..].join(" ");
    assert!(news.contains("“Voice” sounds different now"), "{news}");
    assert!(ben.region_sound(regions[0]) != Some(RegionSound::UpToDate));
    let why = freeze(&mut ben, voice).unwrap_err();
    assert!(why.contains("“Fake Organ”"), "{why}");
    until_heard(&mut anna, &mut ben);
    until_all_play(&mut ben, voice);
    let heard = hear(&mut ben, 2);
    freeze(&mut ben, voice).unwrap();
    assert_same("the new file", &heard, &sound_of(&ben, voice));
    assert_eq!(ben.freeze_state(voice), FreezeState::Frozen);
    // Nothing about it is in the song.
    assert_eq!(anna.freeze_state(voice), FreezeState::Live);
}
