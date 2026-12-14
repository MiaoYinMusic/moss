//! Several audio tracks, each with an input of its own. No test opens a device.

mod support;

use std::time::Duration;

use moss_media::{Sound, Store};
use moss_model::{
    Bpm, Clip, InputChannels, TICKS_PER_QUARTER as BEAT, Ticks, TrackId, TrackKind, UndoScope,
};
use moss_session::{OfflineInput, Preferences, SAMPLE_RATE, SessionError};
use support::{Rig, TICK};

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
        let path = store.path(&moss_media::Hash(recording.file.0)).unwrap();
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
        let recording = |clip: &Clip| *band.rig.project().recording(clip.source).unwrap();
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
        let mut clips: Vec<_> = (band.clips(track).iter())
            .map(|clip| (clip.start, clip.length, clip.muted))
            .collect();
        clips.sort();
        clips
    };
    let first = shape(band.bass);
    assert_eq!(first.len(), 3, "{first:?}");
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
