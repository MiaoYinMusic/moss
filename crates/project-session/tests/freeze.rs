//! Freezing a track writes one file into the folder `freeze` of the project. Its name says
//! for which track it is and how that sounded. No other list says which tracks are frozen,
//! so nothing half done may ever have such a name.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use moss_media_files::{Format, Sound, Store, write_wav};
use moss_plugin_host::Timing;
use moss_project_model::{
    Bpm, ChangeId, ClipTarget, Editor, FileHash, NewNote, NewRecording, SlotId,
    TICKS_PER_QUARTER as BEAT, Ticks, TrackId, TrackKind, UndoScope, Zone,
};
use moss_project_session::{
    BounceResult, FileState, Instrument, JobId, SAMPLE_RATE, Session, SlotStatus,
};
use support::{LIMIT, Rig, Saving, TICK, TempFolder, difference, effect, peak};

const BAR: Ticks = 4 * BEAT;
/// At the tempo of a new project.
const BAR_SAMPLES: usize = 2 * 96_000;

// ---- helpers ------------------------------------------------------------------

fn play_notes(rig: &mut Rig, track: TrackId, start: Ticks, length: Ticks) {
    let note = |(key, beat)| NewNote {
        hold: Default::default(),
        start: beat * BEAT,
        length: BEAT,
        key,
        velocity: 100,
    };
    let notes = [57, 64, 60, 69].into_iter().zip(0..).map(note);
    let notes: Vec<_> = notes.collect();
    rig.edit(|editor| {
        editor.group("New Region", |editor| {
            let clip = editor.add_midi_clip(track, start, length, "Line")?;
            let source = editor.project().clip(clip).unwrap().source;
            editor.add_notes(source, &notes).map(drop)
        })
    })
    .unwrap();
}

/// It runs, and the project has its settings.
fn wait_for(rig: &mut Rig, slot: SlotId) {
    rig.until("the plug-in is ready", |rig| {
        rig.slot_state(slot).status == SlotStatus::Ready
            && rig.project().slot(slot).unwrap().state.is_some()
    });
}

/// Turns the knob of the newest plug-in, which is the one in this slot.
fn turn(rig: &mut Rig, slot: SlotId, knob: u8) {
    let state = |rig: &Session| rig.project().slot(slot).unwrap().state;
    let before = state(rig);
    rig.plugin().turn_knob(knob);
    rig.until("the settings are saved", |rig| state(rig) != before);
}

/// One bar of notes on a track of its own.
fn bass(rig: &mut Rig) -> (TrackId, SlotId) {
    let (track, slot) = rig.add_instrument("Bass");
    play_notes(rig, track, 0, BAR);
    wait_for(rig, slot);
    (track, slot)
}

fn finish(rig: &mut Rig, job: JobId) -> Result<BounceResult, String> {
    rig.until("the freeze has ended", |rig| {
        rig.bounce_jobs().all(|(id, _)| id != job)
    });
    rig.take_finished_job(job).unwrap()
}

fn freeze(rig: &mut Rig, track: TrackId) -> Result<BounceResult, String> {
    let job = rig.freeze_track(track).map_err(|error| error.to_string())?;
    finish(rig, job)
}

/// All names in the folder with the files of frozen tracks.
fn names(song: &Path) -> Vec<String> {
    let files = fs::read_dir(song.join("freeze")).into_iter().flatten();
    let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

/// The file with which this track is frozen now.
fn file_of(rig: &Rig, track: TrackId) -> PathBuf {
    let key = rig.project().freeze_key(track).unwrap();
    let name = format!("{:032x}-{key}.wav", track.raw());
    assert_eq!(names(&rig.song()), [name.as_str()]);
    rig.song().join("freeze").join(name)
}

fn read(path: &Path) -> Vec<f32> {
    let sound = Sound::load(path, SAMPLE_RATE, |_| true).unwrap();
    sound.samples.to_vec()
}

/// The first bars, as they are heard.
fn listen(rig: &mut Rig, bars: usize) -> Vec<f32> {
    // What was changed fades in.
    rig.play_for(Duration::from_millis(200));
    rig.play_from(0);
    let mut heard = rig.play_for(Duration::from_millis(2_000 * bars as u64 + 50));
    heard.truncate(bars * BAR_SAMPLES);
    rig.stop();
    rig.play_for(Duration::from_secs(1));
    heard
}

// ---- the file -------------------------------------------------------------------

#[test]
fn a_frozen_track_has_one_file_with_its_sound_in_front_of_the_fader() {
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    wait_for(&mut rig, gain);
    turn(&mut rig, gain, 100);
    let heard = listen(&mut rig, 1);
    assert!(peak(&heard) > 0.02);
    // Nothing of this is in the file.
    rig.edit(|editor| {
        editor.set_volume(track, -20.0)?;
        editor.set_pan(track, 1.0)?;
        editor.mute_tracks(&[track], true)
    })
    .unwrap();
    let document = rig.editor().document().clone();
    let result = freeze(&mut rig, track).unwrap();
    // Nobody else has to know about it.
    assert_eq!(rig.editor().document(), &document);
    let path = file_of(&rig, track);
    assert_eq!(result.files, [path.as_path()]);
    let frozen = read(&path);
    assert_eq!(difference(&frozen[..BAR_SAMPLES], &heard), 0.0);
}

#[test]
fn the_file_begins_with_the_song_and_ends_with_the_last_sound() {
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    rig.edit(|editor| {
        let clip = editor.project().clips_on(track).next().unwrap().id;
        editor.move_clips(&[ClipTarget {
            clip,
            track,
            start: 2 * BAR,
        }])
    })
    .unwrap();
    // The song goes on for much longer elsewhere.
    let (other, _) = rig.add_instrument("Keys");
    play_notes(&mut rig, other, 19 * BAR, BAR);
    let heard = listen(&mut rig, 3);
    freeze(&mut rig, track).unwrap();
    let frozen = read(&file_of(&rig, track));
    assert_eq!(difference(&frozen[..3 * BAR_SAMPLES], &heard), 0.0);
    assert_eq!(peak(&frozen[..2 * BAR_SAMPLES]), 0.0);
    let tail = frozen.len() - 3 * BAR_SAMPLES;
    assert!((1_000..BAR_SAMPLES).contains(&tail), "{tail}");
    // It has died away, down to -90 dB.
    let last = &frozen[frozen.len() - 2..];
    assert!(last[0].abs() < 1e-4 && last[0] != 0.0, "{last:?}");
}

#[test]
fn a_tail_without_an_end_is_faded_out_after_30_seconds() {
    let mut rig = Rig::new("Anna");
    rig.plugins.are_endless.set(true);
    let (track, _) = bass(&mut rig);
    freeze(&mut rig, track).unwrap();
    let frozen = read(&file_of(&rig, track));
    assert_eq!(frozen.len(), BAR_SAMPLES + 30 * 96_000);
    let second = |n: usize| &frozen[BAR_SAMPLES + n * 96_000..][..96_000];
    assert!(peak(second(28)) > 0.1);
    assert_eq!(second(29)[95_999], 0.0);
}

#[test]
fn a_track_that_is_frozen_again_still_has_one_file() {
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    freeze(&mut rig, track).unwrap();
    let first = file_of(&rig, track);
    play_notes(&mut rig, track, BAR, BAR);
    freeze(&mut rig, track).unwrap();
    let second = file_of(&rig, track);
    assert_ne!(first, second);
    assert!(read(&second).len() > 2 * BAR_SAMPLES);
}

// ---- what changes meanwhile -------------------------------------------------------

/// Starts a freeze whose plug-ins stand still in the middle of the render.
fn start_and_hold(rig: &mut Rig, track: TrackId) -> JobId {
    rig.plugins.holds_renders.store(true, Relaxed);
    let job = rig.freeze_track(track).unwrap();
    rig.until("it renders", |rig| {
        rig.bounce_jobs()
            .any(|(id, state)| id == job && state.fraction.is_some())
    });
    job
}

/// Does something while the plug-ins render.
fn while_it_renders(
    rig: &mut Rig,
    track: TrackId,
    act: impl FnOnce(&mut Rig),
) -> Result<BounceResult, String> {
    let job = start_and_hold(rig, track);
    act(rig);
    rig.plugins.holds_renders.store(false, Relaxed);
    finish(rig, job)
}

#[test]
fn a_knob_that_was_turned_a_moment_ago_is_in_the_file() {
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    rig.plugin().turn_knob(200);
    freeze(&mut rig, track).unwrap();
    let frozen = read(&file_of(&rig, track));
    let heard = listen(&mut rig, 1);
    assert_eq!(difference(&frozen[..BAR_SAMPLES], &heard), 0.0);
}

#[test]
fn a_track_that_changes_while_it_renders_is_not_frozen() {
    type Change = fn(&mut Rig, TrackId);
    let changes: [(&str, bool, Change); 6] = [
        ("a knob", false, |rig, _| rig.plugin().turn_knob(200)),
        ("notes", false, |rig, track| {
            play_notes(rig, track, BAR, BAR)
        }),
        ("the tempo", false, |rig, _| {
            rig.edit(|e| e.set_bpm(Bpm::new(90.).unwrap())).unwrap()
        }),
        ("an effect", false, |rig, track| {
            rig.insert_plugin(track, effect(), None).unwrap();
        }),
        ("the fader", true, |rig, track| {
            rig.edit(|e| e.set_volume(track, -3.)).unwrap()
        }),
        ("notes, and back again", true, |rig, track| {
            play_notes(rig, track, BAR, BAR);
            rig.tick();
            rig.undo(UndoScope::Edits).unwrap();
        }),
    ];
    for (what, is_frozen, change) in changes {
        let mut rig = Rig::new("Anna");
        let (track, _) = bass(&mut rig);
        let result = while_it_renders(&mut rig, track, |rig| change(rig, track));
        assert_eq!(result.is_ok(), is_frozen, "{what}: {result:?}");
        if is_frozen {
            file_of(&rig, track);
            continue;
        }
        let why = result.unwrap_err();
        assert!(why.starts_with("“Bass” was not frozen."), "{what}: {why}");
        assert!(why.contains("changed"), "{what}: {why}");
        assert_eq!(rig.notices().last(), Some(&why));
        assert_eq!(names(&rig.song()), [""; 0], "{what}");
        freeze(&mut rig, track).unwrap();
        file_of(&rig, track);
    }
}

#[test]
fn a_track_that_is_gone_when_the_file_is_there_is_not_frozen() {
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    let delete = |rig: &mut Rig| rig.edit(|e| e.delete_tracks(&[track])).unwrap();
    while_it_renders(&mut rig, track, delete).unwrap_err();
    assert_eq!(names(&rig.song()), [""; 0]);
}

/// Whenever that is: before the settings are read, while it renders, when the file is
/// written, or after it has got its name.
#[test]
fn a_file_that_fits_its_track_sounds_like_it() {
    let mut rig = Rig::new("Anna");
    let (track, slot) = bass(&mut rig);
    let mut fits = 0;
    for ticks in (0..60).step_by(3) {
        let state = |rig: &Session| rig.project().slot(slot).unwrap().state;
        let before = state(&rig);
        let job = rig.freeze_track(track).unwrap();
        for _ in 0..ticks {
            rig.tick();
            rig.let_pass(TICK);
            std::thread::sleep(Duration::from_millis(1));
        }
        rig.plugin().turn_knob(40 + ticks);
        let _ = finish(&mut rig, job);
        rig.until("the settings are saved", |rig| state(rig) != before);
        let key = rig.project().freeze_key(track).unwrap().to_string();
        let files = names(&rig.song());
        if let Some(name) = files.iter().find(|name| name.contains(&key)) {
            fits += 1;
            let frozen = read(&rig.song().join("freeze").join(name));
            let heard = listen(&mut rig, 1);
            let most = difference(&frozen[..BAR_SAMPLES], &heard);
            assert_eq!(most, 0.0, "after {ticks} ticks");
        }
    }
    assert!(fits > 0);
}

#[test]
fn a_freeze_waits_until_a_recording_is_in_the_song() {
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    let voice = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let voice = voice.unwrap();
    let mut input = rig.use_offline_input(1);
    let mut sing = |rig: &mut Rig| {
        for _ in 0..400 {
            let at = rig.host_time();
            let frames = rig.advance(TICK).len() / 2;
            input.feed(&vec![0.25; frames], at);
            rig.tick();
        }
        // Long enough for a freeze.
        std::thread::sleep(Duration::from_millis(500));
        rig.tick();
    };
    rig.arm_track(voice, true);
    // Ordered during a recording, and overtaken by one.
    for is_overtaken in [false, true] {
        let job = match is_overtaken {
            false => {
                rig.record().unwrap();
                rig.freeze_track(track).unwrap()
            }
            true => {
                let job = start_and_hold(&mut rig, track);
                rig.record().unwrap();
                rig.plugins.holds_renders.store(false, Relaxed);
                job
            }
        };
        sing(&mut rig);
        assert!(rig.bounce_jobs().any(|(id, _)| id == job), "{is_overtaken}");
        let is_complete = |name: &String| name.ends_with(".wav");
        assert!(!names(&rig.song()).iter().any(is_complete));
        let takes = rig.project().clips_on(voice).count();
        rig.stop();
        // What was still on its way.
        sing(&mut rig);
        finish(&mut rig, job).unwrap();
        assert!(rig.project().clips_on(voice).count() > takes);
        file_of(&rig, track);
        // The next one gets another key.
        fs::remove_dir_all(rig.song().join("freeze")).unwrap();
        // Another region, and not another take.
        rig.seek(8 * BAR);
    }
}

// ---- settings ---------------------------------------------------------------------

#[test]
fn a_track_whose_settings_cannot_be_saved_is_not_frozen() {
    use std::os::unix::fs::PermissionsExt;
    type Lock = fn(&mut Rig, bool);
    fn allow(path: PathBuf, mode: u32, is_allowed: bool) {
        let mode = if is_allowed { mode } else { mode & 0o555 };
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
    let ways: [(&str, Lock); 2] = [
        ("the plug-in", |rig, works| {
            rig.plugin().saving.set(match works {
                true => Saving::Works,
                false => Saving::Refused,
            })
        }),
        ("the store", |rig, works| {
            allow(rig.song().join("files"), 0o755, works)
        }),
    ];
    for (what, set) in ways {
        let mut rig = Rig::new("Anna");
        let (track, _) = bass(&mut rig);
        rig.plugin().turn_knob(200);
        set(&mut rig, false);
        let result = freeze(&mut rig, track);
        set(&mut rig, true);
        let why = result.expect_err(what);
        assert!(why.contains("settings of “Fake Organ”"), "{what}: {why}");
        assert_eq!(names(&rig.song()), [""; 0], "{what}");
        freeze(&mut rig, track).unwrap();
        let frozen = read(&file_of(&rig, track));
        let heard = listen(&mut rig, 1);
        let most = difference(&frozen[..BAR_SAMPLES], &heard);
        assert_eq!(most, 0.0, "{what}");
    }
}

/// Of a plug-in that never tells its settings, nobody knows how it has to sound.
#[test]
fn a_track_whose_settings_nobody_knows_is_not_frozen() {
    let mut rig = Rig::new("Anna");
    rig.plugins.saving.set(Saving::Refused);
    let (track, slot) = rig.add_instrument("Bass");
    play_notes(&mut rig, track, 0, BAR);
    rig.until("the instrument runs", |rig| {
        rig.slot_state(slot).status == SlotStatus::Ready
    });
    let why = freeze(&mut rig, track).unwrap_err();
    assert!(why.contains("settings of “Fake Organ”"), "{why}");
    assert_eq!(names(&rig.song()), [""; 0]);
}

/// Another one can have a window open that asks something, and never answer.
#[test]
fn only_the_plug_ins_of_the_track_have_to_answer() {
    let mut rig = Rig::new("Anna");
    let (keys, slot) = rig.add_instrument("Keys");
    play_notes(&mut rig, keys, 0, BAR);
    wait_for(&mut rig, slot);
    rig.plugin().turn_knob(99);
    rig.plugin().saving.set(Saving::NoAnswer);
    let (track, _) = bass(&mut rig);
    rig.plugin().turn_knob(200);
    let start = Instant::now();
    freeze(&mut rig, track).unwrap();
    assert!(start.elapsed() < LIMIT / 2);
    file_of(&rig, track);
}

/// Songs of an old Moss do not say how a plug-in has started. Then the project learns it
/// for this track only.
#[test]
fn a_freeze_changes_nothing_on_other_tracks() {
    let mut rig = Rig::new("Anna");
    rig.plugins.saving.set(Saving::Refused);
    let slots = ["Bass", "Keys"].map(|name| {
        let (track, slot) = rig.add_instrument(name);
        play_notes(&mut rig, track, 0, BAR);
        rig.until("the instrument runs", |rig| {
            rig.slot_state(slot).status == SlotStatus::Ready
        });
        (track, slot)
    });
    rig.plugins.saving.set(Saving::Works);
    rig.open();
    rig.until("the instruments run", |rig| {
        (slots.iter()).all(|(_, slot)| rig.slot_state(*slot).status == SlotStatus::Ready)
    });
    let has_settings =
        |rig: &Rig| slots.map(|(_, id)| rig.project().slot(id).unwrap().state.is_some());
    assert_eq!(has_settings(&rig), [false, false]);
    freeze(&mut rig, slots[0].0).unwrap();
    assert_eq!(has_settings(&rig), [true, false]);
    file_of(&rig, slots[0].0);
}

// ---- what cannot be frozen ----------------------------------------------------------

/// A bar with a voice, or `None` if it is not in the store.
fn sing(rig: &mut Rig) -> (TrackId, FileHash) {
    let path = rig.folder().join("voice.wav");
    let samples: Vec<_> = (0..BAR_SAMPLES)
        .map(|sample| 0.3 * (sample as f32 * 0.01).sin())
        .collect();
    write_wav(&path, &samples, SAMPLE_RATE, 2, Format::Float32).unwrap();
    let store = Store::open(rig.song().join("files")).unwrap();
    let file = FileHash(store.put_file(&path).unwrap().0);
    let recording = NewRecording {
        file,
        frames: BAR_SAMPLES as u64 / 2,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    let track = rig.edit(|e| {
        let track = e.add_track(TrackKind::Audio, "Voice", None)?;
        e.add_recording(track, recording, 0, 0, "Take")?;
        Ok(track)
    });
    rig.until("the voice is there", |rig| {
        rig.file_state(file) == FileState::Ready
    });
    (track.unwrap(), file)
}

#[test]
fn some_tracks_are_refused_at_once() {
    let mut rig = Rig::new("Anna");
    let (bass, organ) = bass(&mut rig);
    let (voice, _) = sing(&mut rig);
    #[track_caller]
    fn refused(rig: &mut Rig, track: TrackId, why: &str) {
        let error = rig.freeze_track(track).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
        assert_eq!(rig.bounce_jobs().count(), 0);
        assert_eq!(names(&rig.song()), [""; 0]);
    }
    #[track_caller]
    fn accepted(rig: &mut Rig, track: TrackId) {
        let job = rig.freeze_track(track).unwrap();
        assert!(rig.cancel(job));
    }

    refused(&mut rig, TrackId::OUTPUT, "“Stereo Out” has no regions");
    let empty = rig.edit(|e| e.add_track(TrackKind::Audio, "Empty", None));
    refused(&mut rig, empty.unwrap(), "“Empty” has no regions");

    for track in [bass, voice] {
        rig.arm_track(track, true);
        refused(&mut rig, track, "Turn off Record Enable");
        rig.arm_track(track, false);
        accepted(&mut rig, track);
    }
    let _input = rig.use_offline_input(1);
    rig.set_monitoring(voice, true).unwrap();
    rig.tick();
    refused(&mut rig, voice, "Turn off Input Monitoring");
    rig.set_monitoring(voice, false).unwrap();
    rig.tick();

    let gain = rig.insert_plugin(bass, effect(), None).unwrap();
    rig.edit(|e| e.set_side_chain(&[gain], Some(voice)))
        .unwrap();
    refused(&mut rig, bass, "“Fake Gain” listens to another track");
    rig.bypass_plugin(gain, true).unwrap();
    accepted(&mut rig, bass);
    let names = ["Main".to_owned(), "Room".to_owned()];
    rig.edit(|e| {
        e.set_output_names(organ, &names)?;
        e.add_output_bus(bass)
    })
    .unwrap();
    refused(&mut rig, bass, "more than one output");
    rig.undo(UndoScope::Edits).unwrap();

    // At 120 BPM, an hour has 1800 bars.
    let clip = rig.project().clips_on(bass).next().unwrap().id;
    let place = |bar| ClipTarget {
        clip,
        track: bass,
        start: bar * BAR,
    };
    rig.edit(|e| e.move_clips(&[place(1_799)])).unwrap();
    accepted(&mut rig, bass);
    rig.edit(|e| e.move_clips(&[place(1_800)])).unwrap();
    refused(&mut rig, bass, "longer than an hour");
    rig.undo(UndoScope::Edits).unwrap();

    support::future_slot(&mut rig, bass, true);
    refused(&mut rig, bass, "newer Moss");
}

#[test]
fn a_track_cannot_be_frozen_twice_at_the_same_time() {
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    let job = rig.freeze_track(track).unwrap();
    let error = rig.freeze_track(track).unwrap_err().to_string();
    assert!(error.contains("“Bass” is being frozen"), "{error}");
    finish(&mut rig, job).unwrap();
    file_of(&rig, track);
}

/// An arm or a click on I while it renders has to work as before.
#[test]
fn a_track_that_is_armed_meanwhile_is_not_frozen() {
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    let arm = |rig: &mut Rig| rig.arm_track(track, true);
    let why = while_it_renders(&mut rig, track, arm).unwrap_err();
    assert!(why.contains("Turn off Record Enable"), "{why}");
    assert_eq!(names(&rig.song()), [""; 0]);
}

#[test]
fn a_track_is_not_frozen_without_one_of_its_plug_ins() {
    type Break = fn(&mut Rig);
    let ways: [(&str, Break); 4] = [
        ("missing here", |rig| {
            rig.plugins.uninstall(&effect());
            rig.open();
        }),
        ("“Fake Gain” failed. It crashed", |rig| {
            rig.plugin().crash()
        }),
        // Only the copies that render.
        ("did not start", |rig| rig.plugins.is_broken.set(true)),
        ("did not keep up", |rig| {
            rig.plugins.timing.set(Timing {
                late: 1,
                ..Default::default()
            })
        }),
    ];
    for (reason, destroy) in ways {
        let mut rig = Rig::new("Anna");
        let (track, organ) = bass(&mut rig);
        let gain = rig.insert_plugin(track, effect(), None).unwrap();
        wait_for(&mut rig, gain);
        destroy(&mut rig);
        rig.until("the instrument runs", |rig| {
            rig.slot_state(organ).status == SlotStatus::Ready
        });
        let why = freeze(&mut rig, track).unwrap_err();
        assert!(why.starts_with("“Bass” was not frozen."), "{why}");
        assert!(why.contains(reason), "{why}");
        assert_eq!(names(&rig.song()), [""; 0], "{reason}");
    }
}

/// What does not sound does not have to be there.
#[test]
fn a_bypassed_plug_in_may_be_missing() {
    let mut rig = Rig::new("Anna");
    let (track, organ) = bass(&mut rig);
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    wait_for(&mut rig, gain);
    rig.bypass_plugin(gain, true).unwrap();
    rig.plugins.uninstall(&effect());
    rig.open();
    wait_for(&mut rig, organ);
    freeze(&mut rig, track).unwrap();
    file_of(&rig, track);
}

#[test]
fn a_file_with_a_gap_does_not_count() {
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    let say = |rig: &mut Rig, unusable| {
        rig.plugins.timing.set(Timing {
            unusable,
            ..Default::default()
        })
    };
    say(&mut rig, 4_608);
    let why = freeze(&mut rig, track).unwrap_err();
    assert!(why.contains("no usable sound for 96 ms"), "{why}");
    assert_eq!(names(&rig.song()), [""; 0]);
    // Nobody hears so few.
    say(&mut rig, 20);
    freeze(&mut rig, track).unwrap();
    file_of(&rig, track);
}

#[test]
fn a_track_is_not_frozen_without_one_of_its_files() {
    let mut rig = Rig::new("Anna");
    let (voice, file) = sing(&mut rig);
    let drums = rig.edit(|e| e.add_track(TrackKind::Instrument, "Drums", None));
    let drums = drums.unwrap();
    let sampler = rig.insert_instrument(drums, Instrument::Sampler).unwrap();
    let zone = Zone::new(file, BAR_SAMPLES as u64 / 2);
    rig.edit(|e| e.add_chromatic_zone(sampler, zone, "Hit"))
        .unwrap();
    play_notes(&mut rig, drums, 0, BAR);
    for track in [voice, drums] {
        freeze(&mut rig, track).unwrap();
    }
    let files = names(&rig.song());
    assert_eq!(files.len(), 2);
    fs::remove_dir_all(rig.song().join("freeze")).unwrap();
    rig.close();
    let stored = format!("files/{file}.wav");
    fs::remove_file(rig.song().join(stored)).unwrap();
    let (session, _) = Session::open(&rig.song(), rig.setup()).unwrap();
    drop(session);
    rig.open();
    rig.until("the file is missed", |rig| {
        rig.file_state(file) == FileState::Missing
    });
    for track in [voice, drums] {
        let why = freeze(&mut rig, track).unwrap_err();
        assert!(why.contains("is missing here"), "{why}");
        assert_eq!(names(&rig.song()), [""; 0]);
    }
}

// ---- the disk -----------------------------------------------------------------------

#[test]
fn a_freeze_can_be_cancelled_at_any_moment() {
    let mut rig = Rig::new("Anna");
    let (track, slot) = bass(&mut rig);
    freeze(&mut rig, track).unwrap();
    let old = names(&rig.song());
    turn(&mut rig, slot, 200);
    for ticks in 0..60 {
        let job = rig.freeze_track(track).unwrap();
        for _ in 0..ticks {
            rig.tick();
            rig.let_pass(TICK);
            std::thread::sleep(Duration::from_millis(1));
        }
        if !rig.cancel(job) {
            // It was faster.
            assert!(ticks > 0);
            file_of(&rig, track);
            return;
        }
        let why = rig.take_finished_job(job).unwrap().unwrap_err();
        assert_eq!(why, "Cancelled “Bass”.");
        // A thread that still writes takes its file away.
        rig.until("only the last file is left", |rig| {
            names(&rig.path().unwrap()) == old
        });
    }
}

#[test]
fn a_folder_that_cannot_be_written_leaves_the_track_as_it_is() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    let folder = rig.song().join("freeze");
    let elsewhere = rig.folder().join("Elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    symlink(&elsewhere, &folder).unwrap();
    let why = freeze(&mut rig, track).unwrap_err();
    assert!(why.starts_with("“Bass” was not frozen."), "{why}");
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    fs::remove_file(&folder).unwrap();

    fs::create_dir(&folder).unwrap();
    let allow = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o500);
    let why = freeze(&mut rig, track);
    allow(0o700);
    assert!(why.unwrap_err().starts_with("“Bass” was not frozen."));
    assert_eq!(names(&rig.song()), [""; 0]);
    freeze(&mut rig, track).unwrap();
    file_of(&rig, track);
}

/// A copy of this test in a process of its own, which goes on until it is told to stop.
fn start_child(what: &str, folder: &Path, limits: &str) -> Child {
    let run = format!("{limits} exec \"$0\" \"$@\"");
    Command::new("/bin/sh")
        .args(["-c", &run])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "freezing_child", "--ignored", "--nocapture"])
        .env("MOSS_FREEZE_TEST", what)
        // For its song.
        .env("TMPDIR", folder)
        .current_dir(folder)
        .spawn()
        .unwrap()
}

fn wait(child: &mut Child) -> ExitStatus {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if start.elapsed() > LIMIT {
            child.kill().unwrap();
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
#[ignore = "helper process for the tests of the disk"]
fn freezing_child() {
    let Ok(what) = std::env::var("MOSS_FREEZE_TEST") else {
        return;
    };
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Bass");
    // A file of some 23 MB.
    play_notes(&mut rig, track, 0, 30 * BAR);
    let slot = rig.project().instrument(track).unwrap().id;
    wait_for(&mut rig, slot);
    if what == "log" {
        // Until the project cannot grow any more, while there is room for the settings.
        for size in [100_000, 1_000, 10] {
            for letter in ["a", "b"].into_iter().cycle() {
                let name = letter.repeat(size);
                if rig.edit(|e| e.rename_track(track, &name)).is_err() {
                    break;
                }
            }
        }
        rig.plugin().turn_knob(200);
        let why = freeze(&mut rig, track).unwrap_err();
        assert!(why.contains("settings of “Fake Organ”"), "{why}");
        assert_eq!(names(&rig.song()), [""; 0]);
        return;
    }
    if what == "full" {
        let why = freeze(&mut rig, track).unwrap_err();
        assert!(why.starts_with("“Bass” was not frozen."), "{why}");
        assert!(why.contains("free space on the disk"), "{why}");
        rig.until("nothing is left", |rig| {
            names(&rig.path().unwrap()).is_empty()
        });
        return;
    }
    let job = rig.freeze_track(track).unwrap();
    let song = rig.song();
    rig.until("it is time", |rig| match &*what {
        "render" => rig
            .bounce_jobs()
            .any(|(id, state)| id == job && state.fraction.is_some_and(|done| done > 0.2)),
        "write" => names(&song).iter().any(|name| {
            fs::metadata(song.join("freeze").join(name)).is_ok_and(|file| file.len() > 0)
        }),
        _ => panic!("{what}"),
    });
    fs::write("ready", rig.folder().as_os_str().as_encoded_bytes()).unwrap();
    std::thread::sleep(LIMIT);
}

#[test]
fn a_crash_leaves_no_file_that_counts() {
    for what in ["render", "write"] {
        let temp = TempFolder::new("freeze-crash");
        let mut child = start_child(what, temp.path(), "");
        let start = Instant::now();
        let ready = temp.path().join("ready");
        let folder = loop {
            if let Ok(folder) = fs::read_to_string(&ready)
                && !folder.is_empty()
            {
                break PathBuf::from(folder);
            }
            assert_eq!(child.try_wait().unwrap(), None, "{what}: it has ended");
            assert!(start.elapsed() < LIMIT, "{what}");
            std::thread::sleep(Duration::from_millis(1));
        };
        child.kill().unwrap();
        assert!(!wait(&mut child).success());

        let mut rig = Rig::left_by_another(TempFolder::take_over(folder));
        let left = names(&rig.song());
        println!("{what}: {left:?}");
        if left.iter().any(|name| name.ends_with(".wav")) {
            // It was faster. Then all of it has to be there.
            assert_eq!((what, left.len()), ("write", 1));
            let frozen = read(&rig.song().join("freeze").join(&left[0]));
            assert!(frozen.len() > 30 * BAR_SAMPLES);
            continue;
        }
        rig.open();
        assert_eq!(names(&rig.song()), [""; 0], "{what}");
        rig.tick();
        let notices = rig.notices().join(" ");
        assert!(notices.contains("“Bass” was interrupted"), "{notices}");
        let track = rig.project().tracks_in_order()[0].id;
        let slot = rig.project().instrument(track).unwrap().id;
        wait_for(&mut rig, slot);
        freeze(&mut rig, track).unwrap();
        file_of(&rig, track);
    }
}

#[test]
fn a_full_disk_leaves_no_file_that_counts() {
    // The file itself has no room, or the project has none for the settings.
    for what in ["full", "log"] {
        let temp = TempFolder::new("freeze-full");
        // No file can have more than some megabytes, and a write that goes on fails.
        let mut child = start_child(what, temp.path(), "trap '' XFSZ; ulimit -f 4000;");
        assert!(wait(&mut child).success(), "{what}");
    }
}

// ---- copies of the song ---------------------------------------------------------------

#[test]
fn a_copy_of_the_song_has_its_frozen_tracks() {
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    freeze(&mut rig, track).unwrap();
    let sound = read(&file_of(&rig, track));
    fs::write(rig.song().join("freeze/.moss-1-1.part"), "Half").unwrap();
    let copy = rig.folder().join("Copy.moss");
    rig.save_as(&copy).unwrap();
    let files = names(&copy);
    let key = rig.project().freeze_key(track).unwrap();
    assert_eq!(files, [format!("{:032x}-{key}.wav", track.raw())]);
    fs::remove_dir_all(rig.song()).unwrap();
    assert_eq!(read(&copy.join("freeze").join(&files[0])), sound);
}

#[test]
fn a_new_song_takes_its_frozen_tracks_along_when_it_is_saved() {
    let mut rig = Rig::untitled("Anna");
    let (track, _) = bass(&mut rig);
    let result = freeze(&mut rig, track).unwrap();
    let sound = read(&result.files[0]);
    assert!(!result.files[0].starts_with(rig.folder()));
    let song = rig.song();
    rig.save_as(&song).unwrap();
    assert_eq!(read(&file_of(&rig, track)), sound);
    assert!(!result.files[0].exists());
}

#[test]
fn a_freeze_goes_on_in_the_copy() {
    let cases = [(false, false), (false, true), (true, false), (true, true)];
    for (is_new, is_written) in cases {
        let mut rig = match is_new {
            true => Rig::untitled("Anna"),
            false => Rig::new("Anna"),
        };
        let (track, _) = bass(&mut rig);
        let copy = rig.folder().join("Copy.moss");
        let save = |rig: &mut Rig| {
            rig.save_as(&copy).unwrap();
            assert_eq!(names(&copy), [""; 0]);
        };
        match is_written {
            false => while_it_renders(&mut rig, track, save).unwrap(),
            true => {
                let job = start_and_hold(&mut rig, track);
                // The file has to wait for these settings.
                rig.plugin().saving.set(Saving::NoAnswer);
                rig.plugin().turn_knob(200);
                rig.plugins.holds_renders.store(false, Relaxed);
                let mut ticks = 0;
                rig.until("the file is there", |rig| {
                    let done = rig.bounce_jobs().find_map(|(_, job)| job.fraction);
                    ticks += u32::from(done >= Some(0.95));
                    ticks > 50
                });
                save(&mut rig);
                rig.plugin().saving.set(Saving::Works);
                finish(&mut rig, job).unwrap()
            }
        };
        let key = rig.project().freeze_key(track).unwrap();
        assert_eq!(names(&copy), [format!("{:032x}-{key}.wav", track.raw())]);
        rig.until("nothing is left behind", |rig| {
            names(&rig.path().unwrap()).len() == 1
        });
        assert_eq!(names(&rig.song()), [""; 0]);
    }
}

// ---- the next time ----------------------------------------------------------------------

#[test]
fn a_song_that_is_opened_again_keeps_the_files_of_its_tracks() {
    let mut rig = Rig::new("Anna");
    let (bass, _) = bass(&mut rig);
    let (keys, slot) = rig.add_instrument("Keys");
    play_notes(&mut rig, keys, 0, BAR);
    wait_for(&mut rig, slot);
    freeze(&mut rig, bass).unwrap();
    freeze(&mut rig, keys).unwrap();
    let files = names(&rig.song());
    assert_eq!(files.len(), 2);
    let of = |track: TrackId| {
        let start = format!("{:032x}-", track.raw());
        let mut files = files.iter();
        files.find(|name| name.starts_with(&start)).unwrap().clone()
    };
    let folder = rig.song().join("freeze");
    let mine = rig.folder().join("Mine.wav");
    fs::write(&mine, "Mine").unwrap();
    for name in [".moss-4711-1.part", ".moss-4711-2.tmp", "Notes.txt"] {
        fs::write(folder.join(name), "Something").unwrap();
    }
    std::os::unix::fs::symlink(&mine, folder.join("Link.wav")).unwrap();

    rig.edit(|e| e.delete_tracks(&[keys])).unwrap();
    // The undo needs it.
    assert!(folder.join(of(keys)).exists());
    rig.open();
    let mut left = vec![of(bass), "Link.wav".into(), "Notes.txt".into()];
    left.sort();
    assert_eq!(names(&rig.song()), left);
    assert_eq!(fs::read(&mine).unwrap(), b"Mine");
    let key = rig.project().freeze_key(bass).unwrap();
    assert!(of(bass).contains(&key.to_string()));
    rig.tick();
    assert_eq!(rig.notices(), [""; 0]);
}

#[test]
fn a_track_that_another_alternative_has_keeps_its_file() {
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    freeze(&mut rig, track).unwrap();
    let files = names(&rig.song());
    rig.close();
    let (mut editor, _) = Editor::open(&rig.song(), rig.profile.me().clone()).unwrap();
    editor.new_alternative("With a bass").unwrap();
    editor.open_alternative(ChangeId::MAIN).unwrap();
    editor.delete_tracks(&[track]).unwrap();
    drop(editor);
    rig.open();
    assert!(rig.project().track(track).is_none());
    assert_eq!(names(&rig.song()), files);
}
