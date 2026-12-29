//! Several audio tracks, each with an input of its own. No test opens a device.

mod support;

use std::time::Duration;

use moss_media_files::{Sound, Store};
use moss_project_model::{
    Bpm, Clip, InputChannels, TICKS_PER_QUARTER as BEAT, Ticks, TrackId, TrackKind, UndoScope,
};
use moss_project_session::{OfflineInput, Preferences, SAMPLE_RATE, SessionError};
use support::{Rig, TICK};

#[global_allocator]
static ALLOCATOR: moss_audio_engine::CheckedAllocator = moss_audio_engine::CheckedAllocator;

const BAR: Ticks = 4 * BEAT;
/// At 120 bpm.
const BAR_TIME: Duration = Duration::from_secs(2);

fn mono(first: u16) -> InputChannels {
    let stereo = false;
    InputChannels { first, stereo }
}

fn stereo(first: u16) -> InputChannels {
    let stereo = true;
    InputChannels { first, stereo }
}

fn add_track(rig: &mut Rig, name: &str) -> TrackId {
    let add = rig.edit(|e| e.add_track(TrackKind::Audio, name, None));
    add.unwrap()
}

/// A band in front of an interface with eight inputs. What is at input `n` is always
/// `n / 10`, so that nobody can be mistaken for somebody else.
struct Band {
    rig: Rig,
    interface: OfflineInput,
    bass: TrackId,
    voice: TrackId,
    piano: TrackId,
}

impl Band {
    fn new() -> Self {
        let mut rig = Rig::new("Ben");
        let preferences = Preferences {
            metronome_while_recording: false,
            ..Preferences::default()
        };
        rig.set_preferences(preferences).unwrap();
        // Leave headroom for all three monitored inputs together.
        rig.set_master_volume(-6.);
        let [bass, voice, piano] = ["Bass", "Voice", "Piano"].map(|name| add_track(&mut rig, name));
        let interface = rig.use_offline_input(8);
        rig.set_track_input(bass, mono(1)).unwrap();
        rig.set_track_input(voice, mono(7)).unwrap();
        rig.set_track_input(piano, stereo(4)).unwrap();
        for track in [bass, voice, piano] {
            rig.arm_track(track, true);
        }
        rig.tick();
        Self {
            rig,
            interface,
            bass,
            voice,
            piano,
        }
    }

    fn play(&mut self, time: Duration) {
        for _ in 0..time.as_millis() / TICK.as_millis() {
            self.rig.tick();
            let host_time = self.rig.host_time();
            let frames = self.rig.let_pass(TICK).len() / 2;
            let frame: Vec<f32> = (0..8).map(|input| input as f32 / 10.0).collect();
            self.interface.feed(&frame.repeat(frames), host_time);
        }
        self.rig.tick();
    }

    /// Until all files are in the project.
    fn wait(&mut self) {
        self.play(Duration::from_millis(30));
        (self.rig).until("the recording is complete", |s| s.recording().is_empty());
    }

    fn tracks(&self) -> [TrackId; 3] {
        [self.bass, self.voice, self.piano]
    }

    fn clips(&self, track: TrackId) -> Vec<Clip> {
        let mut clips: Vec<_> = self.rig.project().clips_on(track).cloned().collect();
        clips.sort_by_key(|clip| clip.start);
        clips
    }

    /// Left and right of a frame in the middle of the region.
    fn sound(&self, clip: &Clip) -> [f32; 2] {
        let recording = self.rig.project().recording(clip.source).unwrap();
        let store = Store::open(self.rig.song().join("files")).unwrap();
        let path = store
            .path(&moss_media_files::Hash(recording.file.0))
            .unwrap();
        let sound = Sound::load(path, SAMPLE_RATE, |_| true).unwrap();
        let frame = recording.beat_zero as usize + 24_000;
        [sound.samples[2 * frame], sound.samples[2 * frame + 1]]
    }
}

#[test]
fn a_band_is_recorded_at_the_same_time() {
    let mut band = Band::new();
    let before = band.rig.history().len();
    band.rig.record().unwrap();
    band.play(2 * BAR_TIME + Duration::from_millis(200));
    let recording: Vec<_> = band.rig.recording().iter().map(|it| it.track).collect();
    assert_eq!(recording, band.tracks());
    let previews = band.rig.recording();
    assert!(previews.iter().all(|it| it.end == previews[0].end));
    assert!(previews[0].end > BEAT);
    band.rig.stop();
    band.wait();

    let clips = band.tracks().map(|track| {
        let clips = band.clips(track);
        assert_eq!(clips.len(), 1, "{clips:?}");
        clips[0].clone()
    });
    for (clip, name) in clips.iter().zip(["Bass", "Voice", "Piano"]) {
        assert_eq!((clip.start, clip.name.as_str()), (0, name));
        assert_eq!(clip.length, clips[0].length);
        // To the sample, or microphones around one instrument would sound hollow.
        let recording = |clip: &Clip| band.rig.project().recording(clip.source).unwrap().clone();
        assert_eq!(recording(clip).beat_zero, recording(&clips[0]).beat_zero);
        assert_eq!(recording(clip).frames, recording(&clips[0]).frames);
    }
    let sounds = [[0.1; 2], [0.7; 2], [0.4, 0.5]];
    assert_eq!(clips.each_ref().map(|clip| band.sound(clip)), sounds);

    // One gesture is one step.
    assert_eq!(band.rig.history().len(), before + 1);
    assert_eq!(band.rig.undo(UndoScope::Edits).unwrap(), "Record");
    assert_eq!(band.rig.project().clips().len(), 0);
    band.rig.redo(UndoScope::Edits).unwrap();
    assert_eq!(band.rig.project().clips().len(), 3);
    let unfinished = band.rig.song().join("unfinished");
    assert_eq!(std::fs::read_dir(unfinished).unwrap().count(), 0);
    assert_eq!(band.rig.notices(), [""; 0]);
}

#[test]
fn passes_of_the_cycle_stay_together() {
    let mut band = Band::new();
    band.rig.set_cycle(Some((0, BAR)), true);
    band.rig.record().unwrap();
    // The count-in, three passes, and a rest that is too short to keep.
    band.play(4 * BAR_TIME + BAR_TIME / 2);
    band.rig.stop();
    band.wait();
    let shape = |track| -> Vec<_> {
        let project = band.rig.project();
        let clips = band.clips(track);
        assert_eq!(clips.len(), 1);
        let folder = project.takes_of(&clips[0]).unwrap();
        let takes = folder.takes.iter();
        takes.map(|take| (take.start, take.end)).collect()
    };
    let first = shape(band.bass);
    assert_eq!(first, [(0, BAR); 3]);
    assert_eq!(shape(band.voice), first);
    assert_eq!(shape(band.piano), first);
}

#[test]
fn an_undo_before_the_files_are_complete_is_about_all_of_them() {
    let mut band = Band::new();
    band.rig.record().unwrap();
    band.play(BAR_TIME * 2);
    band.rig.stop();
    assert_eq!(band.rig.recording().len(), 3);
    assert_eq!(band.rig.undo(UndoScope::Edits).unwrap(), "Record");
    assert_eq!(band.rig.recording().len(), 0);
    band.play(Duration::from_millis(50));
    band.rig.until("it can be done again", |session| {
        session.editor().redo_label(UndoScope::Edits).is_some()
    });
    assert_eq!(band.rig.project().clips().len(), 0);
    band.rig.redo(UndoScope::Edits).unwrap();
    assert_eq!(band.rig.project().clips().len(), 3);

    // Thrown away: nothing of it is left in the project.
    band.rig.record().unwrap();
    band.play(BAR_TIME * 2);
    band.rig.cancel_recording();
    band.play(Duration::from_millis(50));
    assert_eq!(band.rig.project().clips().len(), 3);
    let discarded = band.rig.song().join("unfinished/discarded");
    band.rig.until("all files are closed", |_| {
        std::fs::read_dir(&discarded).is_ok_and(|files| files.count() == 6)
    });
}

#[test]
fn two_tracks_do_not_record_the_same_input() {
    let mut band = Band::new();
    let [bass, voice, piano] = band.tracks();
    let armed = |rig: &Rig| [bass, voice, piano].map(|track| rig.track_state(track).armed);
    assert_eq!(armed(&band.rig), [true; 3]);
    // The one that was chosen last has it.
    band.rig.set_track_input(voice, mono(1)).unwrap();
    assert_eq!(armed(&band.rig), [false, true, true]);
    band.rig.arm_track(bass, true);
    assert_eq!(armed(&band.rig), [true, false, true]);
    // A part of a pair is something else.
    band.rig.set_track_input(voice, mono(4)).unwrap();
    band.rig.arm_track(voice, true);
    assert_eq!(armed(&band.rig), [true; 3]);
    band.rig.arm_track(voice, false);
    assert_eq!(armed(&band.rig), [true, false, true]);
    band.rig.disarm_tracks();
    assert_eq!(armed(&band.rig), [false; 3]);
}

#[test]
fn tracks_show_what_comes_from_their_input() {
    let mut band = Band::new();
    let [bass, voice, piano] = band.tracks();
    band.play(TICK);
    let level = |band: &Band, track| band.rig.take_input_level(track);
    assert_eq!(level(&band, bass), Some([0.1; 2]));
    assert_eq!(level(&band, voice), Some([0.7; 2]));
    assert_eq!(level(&band, piano), Some([0.4, 0.5]));
    band.rig.arm_track(voice, false);
    assert_eq!(level(&band, voice), None);
    // All inputs, for the settings. Each call begins again.
    let levels = band.rig.input_levels();
    assert_eq!(levels.len(), 8);
    assert_eq!((levels[0], levels[3]), (0.0, 0.3));
    assert_eq!(band.rig.input_levels(), [0.0; 8]);
    assert_eq!(level(&band, bass), Some([0.0; 2]), "nothing has come since");
    // Nothing is lost between two looks.
    band.play(TICK);
    band.rig.tick();
    band.rig.tick();
    assert_eq!(level(&band, bass), Some([0.1; 2]));
}

#[test]
fn a_track_remembers_its_input_on_this_computer() {
    let mut band = Band::new();
    let [bass, voice, piano] = band.tracks();
    let new = add_track(&mut band.rig, "Guitar");
    assert_eq!(band.rig.track_input(new), mono(0));
    let preferences = Preferences {
        default_input: stereo(2),
        ..band.rig.preferences().clone()
    };
    band.rig.set_preferences(preferences).unwrap();
    assert_eq!(band.rig.track_input(new), stereo(2));
    assert_eq!(band.rig.track_input(bass), mono(1));

    // Undo is for the song.
    band.rig.edit(|e| e.delete_tracks(&[voice])).unwrap();
    band.rig.tick();
    band.rig.undo(UndoScope::Edits).unwrap();
    band.rig.tick();
    assert_eq!(band.rig.track_input(voice), mono(7));
    let copy = band.rig.folder().join("Copy.moss");
    band.rig.save_as(&copy).unwrap();
    assert_eq!(band.rig.track_input(piano), stereo(4));

    band.rig.open();
    assert_eq!(band.rig.track_input(bass), mono(1));
    assert_eq!(band.rig.track_input(voice), mono(7));
    assert_eq!(band.rig.track_input(piano), stereo(4));
    assert_eq!(band.rig.track_input(new), mono(0), "the settings again");
    assert!(!band.rig.track_state(bass).armed);
}

#[test]
fn an_input_that_the_device_does_not_have_is_an_error_at_once() {
    let mut band = Band::new();
    let [_, voice, _] = band.tracks();
    for (input, number) in [(mono(8), "input 9"), (stereo(7), "input 9")] {
        band.rig.set_track_input(voice, input).unwrap();
        band.rig.arm_track(voice, true);
        let error = band.rig.record().unwrap_err();
        let text = error.to_string();
        assert!(matches!(error, SessionError::Say(_)));
        for part in ["“Voice”", number, "only 8 inputs"] {
            assert!(text.contains(part), "{text}");
        }
        assert!(!band.rig.transport().recording && !band.rig.transport().playing);
        assert_eq!(band.rig.recording().len(), 0);
        // The others have not begun without it.
        let unfinished = band.rig.song().join("unfinished");
        let files = std::fs::read_dir(unfinished).map_or(0, |files| files.count());
        assert_eq!(files, 0);
    }
    band.rig.set_track_input(voice, mono(7)).unwrap();
    band.rig.record().unwrap();
    band.play(BAR_TIME * 2);
    // Not under somebody's voice.
    assert!(band.rig.set_track_input(voice, mono(0)).is_err());
    let other = add_track(&mut band.rig, "Guitar");
    band.rig.set_track_input(other, mono(0)).unwrap();
    band.rig.stop();
    band.wait();
    assert_eq!(band.rig.project().clips().len(), 3);
}

#[test]
fn an_unplugged_interface_ends_all_takes_and_keeps_them() {
    let mut band = Band::new();
    band.rig.record().unwrap();
    band.play(2 * BAR_TIME);
    band.interface.disconnect();
    band.rig.until("the takes are there", |session| {
        session.project().clips().len() == 3
    });
    assert!(!band.rig.transport().recording);
    assert_eq!(band.rig.notices().len(), 1, "{:?}", band.rig.notices());
    assert_eq!(band.rig.undo(UndoScope::Edits).unwrap(), "Record");
    assert_eq!(band.rig.project().clips().len(), 0);
}

#[test]
fn closing_the_project_keeps_the_whole_recording() {
    let mut band = Band::new();
    band.rig.record().unwrap();
    band.play(2 * BAR_TIME);
    band.rig.open();
    assert_eq!(band.rig.project().clips().len(), 3);
    assert_eq!(band.rig.interrupted_recordings().len(), 0);
}

#[test]
fn a_track_that_is_gone_comes_back_for_its_recording() {
    let mut band = Band::new();
    let [bass, voice, _] = band.tracks();
    band.rig.record().unwrap();
    band.play(BAR_TIME * 2);
    band.rig.edit(|e| e.delete_tracks(&[voice])).unwrap();
    band.play(BAR_TIME / 2);
    assert!(band.rig.transport().recording);
    let bpm = Bpm::new(90.0).unwrap();
    band.rig.edit(|e| e.set_bpm(bpm)).unwrap();
    band.rig.stop();
    band.wait();
    assert_eq!(band.clips(bass).len(), 1);
    assert_eq!(band.rig.project().clips().len(), 3);
    let tracks = band.rig.project().tracks_in_order();
    let found = tracks.iter().find(|track| track.name == "Voice").unwrap();
    let clip = &band.clips(found.id)[0];
    assert_eq!(band.sound(clip), [0.7; 2]);
}

#[test]
fn the_default_cannot_move_a_recording_to_another_input() {
    let mut band = Band::new();
    let track = add_track(&mut band.rig, "Guitar");
    band.rig.arm_track(track, true);
    band.rig.record().unwrap();
    let mut new = band.rig.preferences().clone();
    new.default_input = mono(1);
    assert!(band.rig.set_preferences(new).is_err());
    assert_eq!(band.rig.track_input(track), mono(0));
    assert!(band.rig.track_state(track).armed);
    band.rig.cancel_recording();
}

#[test]
fn a_rejected_device_change_leaves_the_settings_and_arms_alone() {
    let mut band = Band::new();
    let track = add_track(&mut band.rig, "Guitar");
    band.rig.arm_track(track, true);
    band.rig.record().unwrap();
    let old = band.rig.preferences().clone();
    let new = Preferences {
        input: Some("Other".into()),
        default_input: mono(1),
        buffer_frames: 256,
        ..old.clone()
    };
    assert!(band.rig.set_preferences(new).is_err());
    assert_eq!(band.rig.preferences(), &old);
    assert!(band.rig.track_state(track).armed);
    band.rig.cancel_recording();
}

#[test]
fn unplugging_while_armed_clears_the_meters_and_warns_once() {
    let mut band = Band::new();
    band.play(TICK);
    band.interface.disconnect();
    assert!(band.rig.tick().devices);
    assert!(band.rig.input_levels().is_empty());
    assert_eq!(band.rig.take_input_level(band.voice), Some([0.; 2]));
    assert_eq!(band.rig.input_channels(), 0);
    band.rig.tick();
    assert_eq!(band.rig.notices().len(), 1);
    band.rig.use_offline_input(2);
    assert!(band.rig.record().is_err());
}

#[test]
fn a_smaller_interface_has_none_of_the_previous_levels() {
    let mut band = Band::new();
    band.play(TICK);
    let mut input = band.rig.use_offline_input(2);
    input.feed(&[0.01, 0.02], band.rig.host_time());
    band.rig.tick();
    assert_eq!(band.rig.input_levels(), [0.01, 0.02]);
    assert_eq!(band.rig.take_input_level(band.voice), Some([0.; 2]));
}

#[test]
fn the_largest_stored_input_number_is_reported_without_wrapping() {
    let mut band = Band::new();
    band.rig
        .set_track_input(band.voice, stereo(u16::MAX))
        .unwrap();
    let error = band.rig.record().unwrap_err().to_string();
    assert!(error.contains("65537"), "{error}");
}

#[test]
fn a_pass_too_large_for_the_engine_does_not_start() {
    let mut rig = Rig::new("Ben");
    let _input = rig.use_offline_input(64);
    for input in (0..64).map(mono).chain([stereo(0)]) {
        let track = add_track(&mut rig, "Mic");
        rig.set_track_input(track, input).unwrap();
        rig.arm_track(track, true);
    }
    assert!(rig.record().is_err());
    assert!(!rig.transport().recording);
    assert!(!rig.song().join("unfinished").exists());
}

#[test]
fn all_64_mics_can_record_again_without_allocating_in_the_callback() {
    let engine =
        moss_audio_engine::Engine::offline(moss_audio_engine::Plan::default(), SAMPLE_RATE);
    let (mut input, mut feed) = engine.open_offline_input(1000.0, 64, Duration::ZERO);
    let channels: Vec<_> = (0..64).map(mono).collect();
    let frame = std::array::from_fn::<_, 64, _>(|i| i as f32 / 64.);
    for n in 0..3 {
        assert_eq!(input.available_takes(), 64);
        let mut takes = input.start_takes(&channels).unwrap();
        assert_eq!(input.available_takes(), 0);
        let at = moss_audio_engine::host_time_from_nanos(n * 2_000_000);
        feed.feed(&frame, at);
        takes[0].handle().stop_pass();
        feed.feed(
            &frame,
            at + moss_audio_engine::host_time_from_nanos(1_000_000),
        );
        assert_eq!(input.take_levels(), frame);
        for (take, level) in takes.iter_mut().zip(frame) {
            let mut samples = [0.; 2];
            assert_eq!(take.read(&mut samples), 2);
            assert_eq!(samples, [level; 2]);
        }
    }
    assert_eq!(moss_audio_engine::allocation_violations(), 0);
}

#[test]
fn another_recording_and_save_as_wait_for_every_file() {
    let mut band = Band::new();
    band.rig.record().unwrap();
    band.play(BAR_TIME * 2);
    band.rig.stop();
    let path = band.rig.folder().join("Copy.moss");
    assert!(band.rig.record().is_err());
    assert!(band.rig.save_as(&path).is_err());
    assert!(!path.exists());
    assert_eq!(band.rig.undo(UndoScope::Edits).unwrap(), "Record");
    assert!(band.rig.save_as_it_is(&path).is_err());
    assert_eq!(band.rig.redo(UndoScope::Edits).unwrap(), "Record");
    band.wait();
    band.rig.save_as(&path).unwrap();
    assert_eq!(band.rig.project().clips().len(), 3);
    assert_eq!(band.rig.undo(UndoScope::Edits).unwrap(), "Record");
    assert_eq!(band.rig.project().clips().len(), 0);
}

#[test]
fn an_untitled_pass_and_its_choices_survive_save_as() {
    let unfinished = format!("moss-unfinished-{}", std::process::id());
    let unfinished = std::env::temp_dir().join(unfinished);
    // An earlier process with the same number may have left one behind.
    let _ = std::fs::remove_dir_all(&unfinished);
    let rig = Rig::without_project("Anna");
    let editor = moss_project_model::Editor::in_memory(rig.profile.me().clone());
    let mut session = moss_project_session::Session::with_editor(editor, rig.setup()).unwrap();
    let mut input = session.use_offline_input(18);
    let tracks = [mono(17), stereo(14)].map(|channels| {
        let track = session
            .edit(|e| e.add_track(TrackKind::Audio, "Mic", None))
            .unwrap();
        session.set_track_input(track, channels).unwrap();
        session.arm_track(track, true);
        track
    });
    session.record().unwrap();
    for _ in 0..26 {
        let at = session.host_time();
        let frames = session.advance(Duration::from_millis(100)).len() / 2;
        input.feed(&vec![0.2; 18 * frames], at);
        session.tick();
    }
    session.stop();
    input.disconnect();
    let end = std::time::Instant::now() + support::LIMIT;
    while !session.recording().is_empty() {
        assert!(std::time::Instant::now() < end);
        session.tick();
        std::thread::sleep(Duration::from_millis(2));
    }
    session.save_as(&rig.song()).unwrap();
    session.close().unwrap();
    // It is empty: the recordings are complete.
    std::fs::remove_dir(unfinished).unwrap();
    let (mut session, _) = moss_project_session::Session::open(&rig.song(), rig.setup()).unwrap();
    assert_eq!(
        tracks.map(|id| session.track_input(id)),
        [mono(17), stereo(14)]
    );
    let store = Store::open(rig.song().join("files")).unwrap();
    for track in tracks {
        let clip = session.project().clips_on(track).next().unwrap();
        let file = session.project().recording(clip.source).unwrap().file;
        assert!(store.verify(&moss_media_files::Hash(file.0)).unwrap());
    }
    assert_eq!(session.undo(UndoScope::Edits).unwrap(), "Record");
    assert_eq!(session.project().clips().len(), 0);
}

#[test]
fn one_failed_writer_keeps_its_file_and_the_others_land_together() {
    let mut band = Band::new();
    let (keys, _) = band.rig.add_instrument("Organ");
    band.rig.arm_track(keys, true);
    band.rig.set_cycle(Some((0, BAR)), true);
    band.rig.record().unwrap();
    band.play(BAR_TIME);
    band.rig.play_live(moss_project_session::LiveEvent::NoteOn {
        key: 64,
        velocity: 80,
    });
    band.play(BAR_TIME / 2);
    let folder = band.rig.song().join("unfinished");
    let note = std::fs::read_dir(&folder)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.extension().is_some_and(|ext| ext == "txt")
                && std::fs::read_to_string(path)
                    .unwrap()
                    .contains("name = Voice")
        })
        .unwrap();
    // Only Voice will fail when its writer tries to save the next cycle jump.
    let file = note.with_extension("caf");
    band.rig.until("the first verse is written", |_| {
        file.metadata().is_ok_and(|info| info.len() > 4 * 120_000)
    });
    // Block the final rename while keeping the last good note for recovery.
    let saved = note.with_extension("saved");
    std::fs::rename(&note, &saved).unwrap();
    std::fs::create_dir(&note).unwrap();
    band.play(BAR_TIME);
    band.rig.until("the failing writer stops the pass", |s| {
        !s.transport().recording
    });
    band.wait();
    std::fs::remove_dir(&note).unwrap();
    std::fs::rename(saved, note).unwrap();
    assert_eq!(band.rig.interrupted_recordings().len(), 1);
    assert_eq!(band.rig.interrupted_recordings()[0].path, file);
    assert!(band.clips(band.voice).is_empty());
    assert_eq!(band.rig.project().performance(keys).notes[0].key, 64);
    assert_eq!(band.rig.project().clips().len(), 3);
    assert_eq!(band.rig.undo(UndoScope::Edits).unwrap(), "Record");
    assert_eq!(band.rig.project().clips().len(), 0);
    band.rig.open();
    assert_eq!(band.rig.interrupted_recordings().len(), 1);
    band.rig.recover_recording(&file).unwrap();
    band.rig.until("voice is back", |s| {
        s.project().clips_on(band.voice).count() == 1
    });
}

#[test]
fn switching_an_armed_track_drops_the_previous_inputs_peak() {
    let mut band = Band::new();
    band.play(TICK);
    band.rig.set_track_input(band.voice, mono(2)).unwrap();
    band.play(TICK);
    assert_eq!(band.rig.take_input_level(band.voice), Some([0.2; 2]));
}
