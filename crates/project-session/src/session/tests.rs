//! Check a session: opening, Save As, undo, transport, track settings, plug-ins and faders.

use std::collections::BTreeSet;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use moss_project_model::{
    Automated, Bpm, ChangeId, ClipId, EditError, Editor, TICKS_PER_QUARTER, TrackKind, UndoScope,
    gain_of,
};

use super::free_folder;
use crate::support::{Rig, TempFolder, difference, effect, instrument, peak};
use crate::test_server::TestServer;
use crate::{Offer, Session, SessionError};

const BAR: i64 = 4 * TICKS_PER_QUARTER;

#[test]
fn a_project_is_there_again_after_closing() {
    let mut rig = Rig::new("Anna");
    assert_eq!(rig.project().name(), "Song");
    let track = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let track = track.unwrap();
    rig.set_window_state(vec![1, 2, 3]).unwrap();
    assert!(rig.tick().project.tracks.contains(&track));
    assert!(rig.tick().is_empty(), "nothing has happened since");
    let changes = rig.history().len();

    rig.open();
    assert_eq!(rig.project().track(track).unwrap().name, "Voice");
    assert_eq!(rig.window_state(), [1, 2, 3]);
    assert_eq!(rig.history().len(), changes);
}

#[test]
fn a_new_name_is_told_to_the_others() {
    let name = |rig: &Rig| {
        let me = rig.project().person(rig.editor().me()).unwrap();
        me.name.clone()
    };
    let mut rig = Rig::new("Anna");
    rig.close();
    rig.profile.set_me("Anna B.", None).unwrap();
    rig.open();
    assert_eq!(name(&rig), "Anna B.");
    rig.set_me("Ben", Some(0xff_00_00)).unwrap();
    assert_eq!(name(&rig), "Ben");
    let changes = rig.history().len();
    rig.set_me("Ben", Some(0xff_00_00)).unwrap();
    assert_eq!(rig.history().len(), changes);
}

#[test]
fn a_project_is_open_only_once() {
    let rig = Rig::new("Anna");
    let Err(error) = Session::open(&rig.song(), rig.setup()) else {
        panic!("opened twice");
    };
    assert!(matches!(error, SessionError::Folder(_)), "{error}");
    let Err(error) = Session::create(&rig.song(), rig.setup()) else {
        panic!("created twice");
    };
    assert!(error.to_string().contains("exists already"), "{error}");
}

#[test]
fn a_new_project_that_cannot_open_its_media_folder_leaves_the_name_free() {
    let rig = Rig::without_project("Anna");
    let path = rig.song();
    super::REPLACE_DIR_BEFORE_OPEN_STORE.set(Some(path.join("files")));

    let result = Session::create(&path, rig.setup());
    assert!(matches!(result, Err(SessionError::Media(_))));
    assert_eq!(
        path.symlink_metadata().unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    drop(Session::create(&path, rig.setup()).unwrap());
}

#[test]
fn save_as_goes_on_with_the_copy() {
    let mut rig = Rig::new("Anna");
    let other = TempFolder::new("copy");
    let path = other.path().join("Copy.moss");
    rig.save_as(&path).unwrap();
    assert_eq!(rig.path(), Some(path));
    rig.edit(|e| e.set_bpm(Bpm::new(90.0).unwrap())).unwrap();
    rig.open();
    assert_eq!(rig.project().bpm().get(), 120.0, "the old one is unchanged");
}

#[test]
fn a_written_copy_only_becomes_the_open_project_when_accepted() {
    let mut rig = Rig::new("Anna");
    let old = rig.song();
    let other = TempFolder::new("copy");
    let path = other.path().join("Copy.moss");
    let file = rig.core.store.put_bytes(b"sound", "wav").unwrap();

    let write = rig.prepare_save_as(&path, &BTreeSet::new()).unwrap();
    assert!(!path.exists());
    let mut copy = std::thread::spawn(write).join().unwrap().unwrap();
    assert_eq!(rig.path(), Some(old.clone()));
    assert!(
        moss_media_files::Store::open(path.join("files"))
            .unwrap()
            .contains(&file)
    );

    assert!(rig.finish_save_as(&mut copy).unwrap());
    assert_eq!(rig.path(), Some(path));
    assert!(old.is_dir());
}

#[test]
fn a_copy_cannot_replace_edits_made_while_it_was_written() {
    let mut rig = Rig::new("Anna");
    let old = rig.song();
    let other = TempFolder::new("copy");
    let path = other.path().join("Copy.moss");
    let write = rig.prepare_save_as(&path, &BTreeSet::new()).unwrap();

    rig.edit(|e| e.set_bpm(Bpm::new(90.0).unwrap())).unwrap();
    let mut copy = write().unwrap();
    assert!(!rig.finish_save_as(&mut copy).unwrap());
    drop(copy);

    assert!(!path.exists());
    assert_eq!(rig.path(), Some(old));
    rig.open();
    assert_eq!(rig.project().bpm().get(), 90.0);
}

#[test]
fn a_copy_does_not_leave_a_share_that_began_while_it_was_written() {
    let server = TestServer::start();
    for is_accepted in [true, false] {
        let mut rig = Rig::new("Anna");
        rig.use_server(&server);
        let old = rig.song();
        let other = TempFolder::new("copy");
        let path = other.path().join("Copy.moss");
        let write = rig.prepare_save_as(&path, &BTreeSet::new()).unwrap();

        rig.begin_share().unwrap();
        if is_accepted {
            rig.share().unwrap();
        }
        let mut copy = write().unwrap();
        assert!(rig.finish_save_as(&mut copy).is_err(), "{is_accepted}");
        drop(copy);
        assert!(!path.exists());
        assert_eq!(rig.path(), Some(old));
        rig.share().unwrap();
        assert!(rig.sharing().invite.is_some());
    }
}

/// Somebody can have joined as soon as the server has accepted it.
#[test]
fn a_copy_does_not_leave_a_share_that_was_accepted_while_it_was_written() {
    let server = TestServer::start();
    let mut rig = Rig::new("Anna");
    rig.use_server(&server);
    rig.begin_share().unwrap();
    let other = TempFolder::new("copy");
    let path = other.path().join("Copy.moss");
    let write = rig.prepare_save_as(&path, &BTreeSet::new()).unwrap();
    assert!(rig.sharing().invite.is_none());

    rig.share().unwrap();
    let mut copy = write().unwrap();
    assert!(rig.finish_save_as(&mut copy).is_err());
}

#[test]
fn a_second_copy_does_not_leave_a_share_that_began_after_the_first() {
    let server = TestServer::start();
    let mut rig = Rig::new("Anna");
    rig.use_server(&server);
    let old = rig.song();
    let other = TempFolder::new("copy");
    let path = other.path().join("Copy.moss");
    let shared_as = rig.shared_as();
    let write = rig.prepare_save_as(&path, &BTreeSet::new()).unwrap();
    rig.edit(|e| e.set_bpm(Bpm::new(90.0).unwrap())).unwrap();
    let mut copy = write().unwrap();
    assert!(!rig.finish_save_as(&mut copy).unwrap());
    drop(copy);

    rig.share().unwrap();
    let again = rig.save_as_without(&path, &BTreeSet::new(), shared_as.as_ref());
    assert!(again.is_err());
    assert!(!path.exists());
    assert_eq!(rig.path(), Some(old));
    assert!(rig.sharing().invite.is_some());
}

#[test]
fn a_copy_cannot_switch_back_to_an_alternative_left_while_it_was_written() {
    let mut rig = Rig::new("Anna");
    let old = rig.song();
    let other = TempFolder::new("copy");
    let path = other.path().join("Copy.moss");
    let slow = rig.new_alternative("Slow").unwrap();
    let write = rig.prepare_save_as(&path, &BTreeSet::new()).unwrap();
    let mut copy = write().unwrap();

    rig.open_alternative(ChangeId::MAIN).unwrap();
    assert!(!rig.finish_save_as(&mut copy).unwrap());
    drop(copy);
    assert!(!path.exists());
    assert_eq!(rig.path(), Some(old));
    assert_eq!(rig.editor().alternative(), ChangeId::MAIN);
    rig.open_alternative(slow).unwrap();
}

#[test]
fn a_first_save_copies_temporary_media_before_the_song_moves() {
    let mut rig = Rig::untitled("Anna");
    let song = rig.song();
    let media = rig.core.store.put_bytes(b"sound", "wav").unwrap();
    let temporary = rig.core.store.path(&media).unwrap();
    let write = rig.prepare_save_as(&song, &BTreeSet::new()).unwrap();
    let mut copy = write().unwrap();

    assert!(rig.path().is_none() && temporary.is_file());
    assert!(
        moss_media_files::Store::open(song.join("files"))
            .unwrap()
            .contains(&media)
    );
    assert!(rig.finish_save_as(&mut copy).unwrap());
    drop(copy);
    assert_eq!(rig.path(), Some(song));
    assert!(!temporary.exists());
}

#[test]
fn a_first_save_keeps_the_song_open_if_temporary_media_cannot_be_copied_by_its_hash() {
    let mut rig = Rig::untitled("Anna");
    let path = rig.song();
    let media = rig.core.store.put_bytes(b"sound", "wav").unwrap();
    let temporary = rig.core.store.path(&media).unwrap();
    std::fs::write(&temporary, b"damaged").unwrap();
    let write = rig.prepare_save_as(&path, &BTreeSet::new()).unwrap();

    let Err(error) = write() else {
        panic!("accepted damaged media");
    };
    assert!(matches!(error, SessionError::Media(_)));
    assert!(!path.exists());
    assert!(rig.path().is_none());
    // The second copy after an edit is as careful.
    assert!(rig.save_as_without(&path, &BTreeSet::new(), None).is_err());
    assert!(!path.exists());
    assert!(rig.path().is_none());
    assert_eq!(std::fs::read(temporary).unwrap().as_slice(), b"damaged");
}

#[test]
fn a_first_save_keeps_temporary_media_if_the_destination_media_folder_is_replaced() {
    let mut rig = Rig::untitled("Anna");
    let song = rig.song();
    let media = rig.core.store.put_bytes(b"sound", "wav").unwrap();
    let temporary = rig.core.store.path(&media).unwrap();
    let write = rig.prepare_save_as(&song, &BTreeSet::new()).unwrap();
    let mut copy = write().unwrap();

    let files = song.join("files");
    std::fs::rename(&files, song.join("Earlier files")).unwrap();
    std::fs::create_dir(&files).unwrap();
    let replacement = files.join("Keep");
    std::fs::write(&replacement, b"another file").unwrap();

    assert!(rig.finish_save_as(&mut copy).is_err());
    drop(copy);
    assert!(rig.path().is_none());
    assert!(temporary.is_file());
    assert!(replacement.is_file());
}

#[test]
fn a_copy_of_one_untitled_song_cannot_replace_another() {
    let mut rig = Rig::untitled("Anna");
    let editor = Editor::in_memory(rig.profile.me().clone());
    let mut other = Session::with_editor(editor, rig.setup()).unwrap();
    rig.edit(|e| e.set_bpm(Bpm::new(90.0).unwrap())).unwrap();
    other.edit(|e| e.set_bpm(Bpm::new(100.0).unwrap())).unwrap();
    let path = rig.song();
    let write = rig.prepare_save_as(&path, &BTreeSet::new()).unwrap();
    let mut copy = write().unwrap();

    assert!(!other.finish_save_as(&mut copy).unwrap());
    drop(copy);
    assert!(!path.exists());
    assert!(other.path().is_none());
    assert_eq!(other.project().bpm().get(), 100.0);
}

#[test]
fn a_copy_is_refused_if_the_media_folder_was_replaced_while_it_was_written() {
    let mut rig = Rig::new("Anna");
    let old = rig.song();
    let other = TempFolder::new("copy");
    let path = other.path().join("Copy.moss");
    let write = rig.prepare_save_as(&path, &BTreeSet::new()).unwrap();
    let mut copy = write().unwrap();

    let files = old.join("files");
    std::fs::rename(&files, old.join("Earlier files")).unwrap();
    std::fs::create_dir(&files).unwrap();
    let media = rig.core.store.put_bytes(b"new sound", "wav").unwrap();
    assert!(!rig.finish_save_as(&mut copy).unwrap());
    drop(copy);
    assert_eq!(rig.path(), Some(old));
    assert!(rig.core.store.contains(&media));
    assert!(!path.exists());
}

#[test]
fn the_demo_becomes_a_project_with_its_files() {
    let rig = Rig::without_project("Anna");
    let editor = Editor::in_memory(rig.profile.me().clone());
    let mut session = Session::with_editor(editor, rig.setup()).unwrap();
    let file = session.core.store.put_bytes(b"sound", "wav").unwrap();
    let temporary = session.core.store.path(&file).unwrap();
    session.save_as(&rig.song()).unwrap();
    assert!(!temporary.exists());
    session.close().unwrap();
    let (session, _) = Session::open(&rig.song(), rig.setup()).unwrap();
    assert!(session.core.store.contains(&file));
}

#[test]
fn an_edit_is_undone() {
    let mut rig = Rig::new("Anna");
    let slow = Bpm::new(60.0).unwrap();
    rig.edit(|editor| editor.set_bpm(slow)).unwrap();
    assert!(rig.tick().project.time);
    rig.undo(UndoScope::Edits).unwrap();
    assert!(rig.tick().project.time);
    assert_eq!(rig.project().bpm().get(), 120.0);
    rig.redo(UndoScope::Edits).unwrap();
    assert_eq!(rig.project().bpm().get(), 60.0);
    let error = rig.redo(UndoScope::Edits).unwrap_err();
    assert!(matches!(error, EditError::NothingToRedo));
}

#[test]
fn the_transport_follows_logic() {
    let mut rig = Rig::new("Anna");
    rig.play();
    rig.play_for(Duration::from_millis(500));
    assert!(rig.transport().playing);
    let (position, expected) = (rig.playhead(), TICKS_PER_QUARTER as f64);
    assert!((position - expected).abs() < expected / 10.0, "{position}");

    rig.stop();
    rig.play_for(Duration::from_millis(100));
    assert!(rig.playhead() >= position, "it stays where it is");
    rig.stop();
    rig.play_for(Duration::from_millis(100));
    assert_eq!(rig.playhead(), 0.0, "and goes back the second time");

    rig.set_cycle(Some((BAR, 2 * BAR)), true);
    rig.play_or_stop();
    rig.play_for(Duration::from_millis(100));
    assert!(rig.playhead() >= BAR as f64, "the cycle is where it begins");
    rig.play_for(Duration::from_secs(2));
    assert!(rig.playhead() < 2.0 * BAR as f64, "it repeats");
    rig.play_or_stop();
    rig.toggle_cycle();
    assert_eq!(rig.transport().active_cycle(), None);
    assert_eq!(rig.transport().cycle, Some((BAR, 2 * BAR)));
    rig.set_cycle(Some((BAR, BAR)), true);
    assert!(!rig.transport().cycle_is_on, "an empty range cannot repeat");
}

#[test]
fn the_metronome_is_heard() {
    let mut rig = Rig::new("Anna");
    rig.play();
    assert_eq!(peak(&rig.play_for(Duration::from_millis(200))), 0.0);
    rig.set_metronome(true);
    assert!(rig.tick().transport);
    assert!(peak(&rig.play_for(Duration::from_secs(1))) > 0.01);
}

#[test]
fn local_settings_of_a_track_go_with_it() {
    let mut rig = Rig::new("Anna");
    let mut add = |kind| rig.edit(|e| e.add_track(kind, "", None)).unwrap();
    let (voice, keys) = (add(TrackKind::Audio), add(TrackKind::Instrument));
    let changes = rig.history().len();
    rig.arm_track(voice, true);
    rig.select_track(Some(voice));
    rig.solo_tracks(&[voice], true);
    assert!(rig.tick().tracks);
    assert_eq!(rig.history().len(), changes, "they are not in the project");
    let state = rig.track_state(voice);
    assert!(state.armed && state.soloed && state.selected);
    assert!(!state.silenced_by_solo && rig.track_state(keys).silenced_by_solo);

    rig.edit(|editor| editor.delete_tracks(&[voice])).unwrap();
    assert!(rig.tick().tracks);
    assert_eq!(rig.selected_track(), None);
    assert!(!rig.track_state(keys).silenced_by_solo);
}

#[test]
fn plugins_are_edits_that_can_be_refused() {
    let mut rig = Rig::new("Anna");
    let (track, first) = rig.add_instrument("Keys");
    let second = rig.insert_plugin(track, instrument(), None).unwrap();
    assert_ne!(first, second);
    assert_eq!(rig.project().slots(track).len(), 1);
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    rig.bypass_plugin(gain, true).unwrap();
    assert!(rig.project().slot(gain).unwrap().bypassed);
    rig.remove_plugin(gain).unwrap();
    let error = rig.remove_plugin(gain).unwrap_err();
    assert_eq!(error.to_string(), "This plug-in has been removed.");
}

#[test]
fn a_fader_in_a_hand_stays_there_whatever_happens_around_it() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Keys");
    rig.tick();
    let (volume, pan) = (Automated::Volume(track), Automated::Pan(track));
    let changes = rig.history().len();
    rig.hold(volume, -20.0);
    rig.hold(pan, 0.5);
    assert_eq!(rig.history().len(), changes, "nobody else knows");
    // Work on the same track, by anybody.
    rig.edit(|e| e.add_midi_clip(track, 0, BAR, "Verse"))
        .unwrap();
    rig.edit(|e| e.set_volume(track, -3.0)).unwrap();
    rig.tick();
    assert_eq!(rig.value_of(volume), Some(-20.0));
    rig.release(volume).unwrap();
    assert_eq!(rig.project().track(track).unwrap().volume_db, -20.0);
    rig.cancel_hold(pan);
    assert_eq!(rig.value_of(pan), Some(0.0));
    assert_eq!(rig.project().track(track).unwrap().pan, 0.0);

    rig.hold(volume, -30.0);
    rig.edit(|e| e.delete_tracks(&[track])).unwrap();
    rig.tick();
    assert!(rig.core.mix.held.is_empty());
    rig.release(volume).unwrap();
    rig.hold(volume, 0.0);
    assert!(rig.core.mix.held.is_empty() && rig.value_of(volume).is_none());
}

/// Cmd-W and Cmd-Q do not wait until the button comes up.
#[test]
fn a_song_that_is_left_keeps_what_is_in_a_hand() {
    let close = |rig: &mut Rig| rig.open();
    let open_another = |rig: &mut Rig| {
        rig.new_alternative("Slow").unwrap();
        rig.open_alternative(ChangeId::MAIN).unwrap();
    };
    for leave in [close as fn(&mut Rig), open_another] {
        let mut rig = Rig::new("Anna");
        let [voice, room, keys] = ["Voice", "Room", "Keys"].map(|name| {
            let track = rig.edit(|e| e.add_track(TrackKind::Audio, name, None));
            Automated::Volume(track.unwrap())
        });
        let pair = [voice, room];
        let tracks = pair.map(|of| rig.project().track_of(of).unwrap());
        rig.edit(|e| e.add_group("Pair", 1, &tracks)).unwrap();
        // This one goes back to its curve as soon as nobody holds it.
        rig.edit(|e| e.add_points(keys, &[(0, -6.0)])).unwrap();
        rig.hold(voice, -12.0);
        rig.hold(keys, -20.0);
        let heard = pair.map(|of| rig.value_of(of));
        assert_eq!(heard, [Some(-12.0); 2]);

        leave(&mut rig);
        assert_eq!(pair.map(|of| rig.project().fixed_value(of)), heard);
        assert_eq!(rig.value_of(keys), Some(-6.0));
        let steps = rig.history();
        let steps = steps.iter().filter(|step| step.label == "Change Volume");
        assert_eq!(steps.count(), 1);
    }
}

#[test]
fn a_held_region_gain_changes_the_sound_without_an_edit_or_a_jump() {
    let (mut rig, id) = recorded_region();
    let project = rig.project().clone();
    let history = rig.history();
    let undo = rig.editor().undo_label(UndoScope::Edits).map(str::to_owned);
    let unsent = rig.editor().unsent().count();
    rig.play_from(0);
    let mut heard = rig.advance(Duration::from_millis(50));
    let step = |s: &[f32]| difference(&s[2..], &s[..s.len() - 2]);
    let largest = step(&heard);
    let at = heard.len();
    let level = heard[at - 2];
    assert!(level > 0.1);
    let position = rig.playhead();
    let jumps = rig.core.jumps;
    let mut changed = Default::default();
    // A quick hand: one step after the other.
    for db in 1..=6 {
        rig.hold_region_gains([(id, db.into())].into());
        assert!(rig.core.editor.take_outgoing().is_empty());
        changed = rig.tick();
        let before = heard[heard.len() - 2];
        heard.extend(rig.advance(Duration::from_millis(5)));
        assert!(heard[heard.len() - 2] > 1.05 * before, "{db} dB");
    }
    let moved = heard.len();
    heard.extend(rig.advance(Duration::from_millis(50)));
    for sample in &heard[moved + 2 * 480..] {
        let ratio = sample / level;
        assert!((ratio - gain_of(6.)).abs() < 0.001, "{ratio}");
    }
    assert!(step(&heard[at - 2..]) <= largest);
    assert!(rig.transport().playing && rig.playhead() > position);
    assert!(rig.core.engine.heard_at(rig.host_time()).unwrap().playing);
    assert_eq!(rig.core.jumps, jumps);
    assert!(changed.region_gains && changed.project.is_empty());
    assert_eq!(rig.project(), &project);
    assert_eq!(rig.history(), history);
    assert_eq!(rig.editor().undo_label(UndoScope::Edits), undo.as_deref());
    assert_eq!(rig.editor().unsent().count(), unsent);
    rig.hold_region_gains([(id, 6.)].into());
    assert!(!rig.tick().region_gains);
}

fn recorded_region() -> (Rig, ClipId) {
    use moss_media_files::{Format, write_wav};

    let mut rig = Rig::new("A");
    let path = rig.folder().join("Ramp.wav");
    // A short rise to measure the largest step, then a steady level through the edit.
    let frames: Vec<_> = (0..48_000)
        .flat_map(|i| [((i - 512) as f32 / 256.).clamp(0., 0.125); 2])
        .collect();
    write_wav(&path, &frames, crate::SAMPLE_RATE, 2, Format::Float32).unwrap();
    rig.import_audio(&path, None, 0).unwrap();
    rig.until("the recording", |s| s.project().clips().len() == 1);
    let id = rig.project().clips().next().unwrap().id;
    (rig, id)
}

#[test]
fn holding_the_second_half_of_a_split_sounds_like_the_edit() {
    let (mut rig, left) = recorded_region();
    let track = rig.project().clip(left).unwrap().track;
    let right = rig
        .edit(|e| e.split_clips(&[left], TICKS_PER_QUARTER))
        .unwrap()[0];
    rig.tick();
    assert_eq!(rig.project().audio_spans(track).len(), 1);
    let listen = |rig: &mut Rig| {
        rig.tick();
        rig.advance(Duration::from_millis(50));
        rig.play_from(0);
        let heard = rig.advance(Duration::from_millis(750));
        rig.stop();
        rig.advance(Duration::from_millis(50));
        heard
    };
    rig.hold_region_gains([(right, 6.)].into());
    let held = listen(&mut rig);
    rig.hold_region_gains(Default::default());
    rig.edit(|e| e.set_clip_gain(&[right], 6.)).unwrap();
    let edited = listen(&mut rig);
    assert!(peak(&edited[60_000..]) > 1.9 * peak(&edited[..40_000]));
    assert_eq!(difference(&held, &edited), 0.);
}

fn level(rig: &mut Rig) -> f32 {
    rig.tick();
    *rig.advance(Duration::from_millis(50)).last().unwrap()
}

#[test]
fn letting_go_restores_the_sound_even_if_a_held_region_disappears() {
    let (mut rig, id) = recorded_region();
    rig.play_from(0);
    let original = level(&mut rig);
    rig.hold_region_gains([(id, -6.)].into());
    assert!(level(&mut rig) < 0.6 * original);
    rig.hold_region_gains(Default::default());
    assert_eq!(level(&mut rig), original);
    rig.hold_region_gains([(id, 6.)].into());
    assert!(level(&mut rig) > original);
    rig.edit(|e| e.delete_clips(&[id])).unwrap();
    assert_eq!(level(&mut rig), 0.);
    rig.hold_region_gains(Default::default());
    assert_eq!(level(&mut rig), 0.);
}

#[test]
fn letting_go_of_a_gain_plans_the_side_chains_again() {
    let (mut rig, id) = recorded_region();
    let source = rig.project().clip(id).unwrap().track;
    let listener = rig
        .edit(|e| {
            let track = e.add_track(TrackKind::Audio, "", None)?;
            let compressor = crate::effects::device_of(moss_effects::Effect::Compressor);
            let slot = e.add_slot(track, compressor, None, None)?;
            e.set_side_chain(&[slot], Some(source))?;
            Ok(track)
        })
        .unwrap();
    rig.tick();
    rig.hold_region_gains([(id, 6.)].into());
    assert!(!rig.unplanned.1.tracks.contains(&listener));
    rig.tick();
    // Without an edit, nothing else tells it that its print fits again.
    rig.hold_region_gains(Default::default());
    assert!(rig.unplanned.1.tracks.contains(&listener));
}

#[test]
fn recording_lets_go_of_region_gains_and_defers_new_ones() {
    let (mut rig, id) = recorded_region();
    let (keys, _) = rig.add_instrument("Keys");
    rig.select_track(Some(keys));
    rig.core.preferences.metronome_while_recording = false;
    rig.edit(|e| e.set_clip_gain(&[id], -3.)).unwrap();
    rig.play_from(0);
    let original = level(&mut rig);
    rig.hold_region_gains([(id, 6.)].into());
    assert!(level(&mut rig) > original);
    rig.record().unwrap();
    assert_eq!(rig.region_gain(rig.project().clip(id).unwrap()), -3.);
    assert_eq!(level(&mut rig), original);
    rig.hold_region_gains([(id, -9.)].into());
    // A mixer change still sends a plan during recording.
    rig.set_master_volume(0.);
    assert_eq!(level(&mut rig), original);
    let track = rig.project().clip(id).unwrap().track;
    assert!(rig.unplanned.1.tracks.contains(&track));
    rig.record().unwrap();
    let after = level(&mut rig) / original;
    assert!((after - gain_of(-6.)).abs() < 0.001, "{after}");
}

fn sync_edits(a: &mut Rig, b: &mut Rig) {
    let next = a.editor().seen() + 1;
    let changes: Vec<_> = a
        .editor()
        .unsent()
        .chain(b.editor().unsent())
        .cloned()
        .collect();
    for rig in [a, b] {
        rig.core
            .editor
            .receive((next..).zip(changes.iter().cloned()))
            .unwrap();
    }
}

#[test]
fn ten_crossed_edits_give_three_details_and_a_total() {
    let (mut anna, mut ben) = (Rig::new("Anna"), Rig::new("Ben"));
    let track = anna
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let regions: Vec<_> = (0..10)
        .map(|i| {
            anna.edit(|e| e.add_midi_clip(track, i * BAR, BAR, &format!("Region {i}")))
                .unwrap()
        })
        .collect();
    sync_edits(&mut anna, &mut ben);
    for region in regions {
        ben.edit(|e| e.set_clip_gain(&[region], -3.0)).unwrap();
        anna.edit(|e| e.delete_clips(&[region])).unwrap();
    }
    sync_edits(&mut anna, &mut ben);
    ben.tick();

    let notices = ben.notices();
    assert_eq!(notices.len(), 4, "{notices:?}");
    assert!(
        notices[..3]
            .iter()
            .all(|text| text.contains("Anna did “Delete Region”"))
    );
    assert_eq!(
        notices[3],
        "This has happened to 10 of your edits in all. Look at Undo History."
    );
    ben.tick();
    assert_eq!(ben.notices(), notices);
}

/// Two tracks can have the same name, so the same is told of both.
#[test]
fn one_button_brings_back_all_that_identical_notices_stand_for() {
    let (mut anna, mut ben) = (Rig::new("Anna"), Rig::new("Ben"));
    let tracks = [(); 2].map(|()| {
        anna.edit(|e| e.add_track(TrackKind::Instrument, "Bass", None))
            .unwrap()
    });
    sync_edits(&mut anna, &mut ben);
    anna.core.editor.set_clock_correction(60_000);
    for (rig, db) in [(&mut ben, -9.0), (&mut anna, -3.0)] {
        for track in tracks {
            rig.edit(|e| e.set_volume(track, db)).unwrap();
        }
    }
    sync_edits(&mut anna, &mut ben);
    ben.tick();
    let notices = ben.notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].ends_with("Repeated 2 times."), "{notices:?}");
    let [Offer::UseMine(lost)] = &ben.offers()[..] else {
        panic!("{:?}", ben.offers());
    };
    ben.edit(|e| e.use_mine(lost)).unwrap();
    for track in tracks {
        assert_eq!(ben.project().track(track).unwrap().volume_db, -9.0);
    }
}

#[test]
fn both_people_can_draw_effect_curves_even_when_only_one_hears_the_effect() {
    use moss_media_files::{Format, write_wav};
    use moss_project_model::{FileHash, NewRecording, TrackId};

    let (mut a, mut b) = (Rig::new("Anna"), Rig::new("Ben"));
    b.plugins.uninstall(&effect());
    let path = a.folder().join("constant.wav");
    write_wav(&path, &vec![0.25; 96_000], 48_000.0, 2, Format::Float32).unwrap();
    let file = FileHash(a.core.store.put_file(&path).unwrap().0);
    b.core.store.put_file(&path).unwrap();
    let recording = NewRecording {
        file,
        frames: 48_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    let voice = a.edit(|e| e.add_track(TrackKind::Audio, "", None)).unwrap();
    a.edit(|e| e.add_recording(voice, recording, 0, 0, ""))
        .unwrap();
    let group = a.edit(|e| e.group_into_bus(&[voice], "Group")).unwrap();
    let mut lanes = Vec::new();
    for track in [voice, group, TrackId::OUTPUT] {
        let slot = a.insert_plugin(track, effect(), None).unwrap();
        lanes.push((track, slot, Automated::Parameter(slot, 7)));
    }
    sync_edits(&mut a, &mut b);
    for &(_, _, of) in &lanes {
        a.edit(|e| e.add_points(of, &[(0, 0.5)])).unwrap();
        b.edit(|e| e.add_points(of, &[(BAR, 0.5)])).unwrap();
    }
    sync_edits(&mut a, &mut b);
    assert_eq!(a.editor().document(), b.editor().document());
    for rig in [&mut a, &mut b] {
        rig.until("the recording", |s| {
            s.file_state(file) == crate::FileState::Ready
        });
    }
    a.until("all effects", |s| {
        lanes
            .iter()
            .all(|(_, slot, _)| s.plugin_parameters(*slot).is_some())
    });
    for &(track, slot, of) in &lanes {
        assert!(b.plugin_parameters(slot).is_none());
        let group = b
            .movables(track)
            .into_iter()
            .find(|g| g.slot == Some(slot))
            .unwrap();
        assert_eq!(group.items, [(of, "Parameter 7".into())]);
        assert_eq!(b.value_of(of), Some(0.5));
        assert_eq!(a.project().points(of).len(), 2);
    }
    a.play_from(0);
    b.play_from(0);
    for (rig, gain) in [(&mut a, 0.125), (&mut b, 1.0)] {
        let samples = rig.play_for(Duration::from_millis(150));
        assert!((samples.last().unwrap() / 0.25 - gain).abs() < 0.01);
    }
    assert!(b.notices().is_empty(), "{:?}", b.notices());
}

#[test]
fn old_loop_edges_are_saved_on_open_and_when_they_reappear() {
    let mut rig = Rig::new("Anna");
    // Undoing a trim that predates a loop leaves the same open edge as 0.2.3.
    let (track, _) = rig.add_instrument("Keys");
    let id = rig
        .edit(|e| {
            let id = e.add_midi_clip(track, 0, BAR, "")?;
            e.trim_right(&[(id, BAR / 2)])?;
            e.set_agent(Some(moss_project_model::Agent {
                name: "Helper".into(),
                task: 1,
            }));
            e.loop_clips(&[id], moss_project_model::Loop::UntilNext)?;
            e.set_agent(None);
            Ok(id)
        })
        .unwrap();
    rig.undo(UndoScope::Edits).unwrap();
    let log = rig.song().join("changes.log");
    let permissions = log.metadata().unwrap().permissions();
    let mut locked = permissions.clone();
    locked.set_readonly(true);
    std::fs::set_permissions(&log, locked).unwrap();
    rig.tick();
    std::fs::set_permissions(&log, permissions).unwrap();
    assert!(rig.project().clip(id).unwrap().is_open_ended);
    let before = rig.history().last().unwrap().id;
    rig.open();
    rig.tick();
    assert!(!rig.project().clip(id).unwrap().is_open_ended);
    assert_eq!(
        rig.history().last().unwrap().kind,
        moss_project_model::ChangeKind::Automatic
    );
    rig.redo(UndoScope::Edits).unwrap();
    assert_eq!(rig.project().clip(id).unwrap().length, BAR / 2);
    rig.undo(UndoScope::Edits).unwrap();
    rig.tick();
    assert!(!rig.project().clip(id).unwrap().is_open_ended);
    rig.select_track(Some(track));
    rig.record().unwrap();
    rig.edit(|e| e.go_back_to(before)).unwrap();
    rig.tick();
    assert!(rig.project().clip(id).unwrap().is_open_ended);
    rig.cancel_recording();
    rig.tick();
    assert!(!rig.project().clip(id).unwrap().is_open_ended);
    let count = rig.history().len();
    rig.tick();
    rig.open();
    assert_eq!(rig.history().len(), count);
}

/// A process number comes again some day, on Windows soon.
#[test]
fn a_new_song_does_not_take_the_folder_of_a_moss_that_crashed() {
    let parent = TempFolder::new("crashed");
    let folder = |next| free_folder(parent.path(), &AtomicU64::new(next));
    let left = [folder(0), folder(1)];
    for path in &left {
        std::fs::create_dir(path).unwrap();
    }
    assert_eq!(folder(0), folder(2));
    assert!(!left.contains(&folder(0)));
}
