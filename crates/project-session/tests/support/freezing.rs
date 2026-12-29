//! What the tests of frozen tracks share: tracks to freeze, and the folder with their files.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use moss_media_files::{Format, Sound, Store, write_wav};
use moss_project_model::{
    Bpm, EditError, FileHash, NewNote, NewRecording, SlotId, TICKS_PER_QUARTER as BEAT, Ticks,
    TrackId, TrackKind,
};
use moss_project_session::{
    BounceRange, BounceResult, FileState, JobId, SAMPLE_RATE, Session, SessionError, SlotStatus,
};

use crate::support::{Rig, difference, effect, peak};

pub const BAR: Ticks = 4 * BEAT;
/// At the tempo of a new project.
pub const BAR_SAMPLES: usize = 2 * 96_000;

pub fn play_notes(rig: &mut Rig, track: TrackId, start: Ticks, length: Ticks) {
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
pub fn wait_for(rig: &mut Rig, slot: SlotId) {
    rig.until("the plug-in is ready", |rig| {
        rig.slot_state(slot).status == SlotStatus::Ready
            && rig.project().slot(slot).unwrap().state.is_some()
    });
}

/// Turns the knob of the newest plug-in, which is the one in this slot.
pub fn turn(rig: &mut Rig, slot: SlotId, knob: u8) {
    let state = |rig: &Session| rig.project().slot(slot).unwrap().state;
    let before = state(rig);
    rig.plugin().turn_knob(knob);
    rig.until("the settings are saved", |rig| state(rig) != before);
}

/// One bar of notes on a track of its own.
pub fn bass(rig: &mut Rig) -> (TrackId, SlotId) {
    let (track, slot) = rig.add_instrument("Bass");
    play_notes(rig, track, 0, BAR);
    wait_for(rig, slot);
    (track, slot)
}

pub fn finish(rig: &mut Rig, job: JobId) -> Result<BounceResult, String> {
    rig.until("the freeze has ended", |rig| {
        rig.bounce_jobs().all(|(id, _)| id != job)
    });
    rig.take_finished_job(job).unwrap()
}

pub fn freeze(rig: &mut Rig, track: TrackId) -> Result<BounceResult, String> {
    let job = rig.freeze_track(track).map_err(|error| error.to_string())?;
    finish(rig, job)
}

pub fn until_unloaded(rig: &mut Rig) {
    let plugins = rig.plugins.clone();
    rig.until("no plug-in runs", |_| plugins.running().is_empty());
}

pub fn until_all_play(rig: &mut Rig, track: TrackId) {
    rig.until("the plug-ins play again", |rig| {
        let mut slots = rig.project().slots(track).iter();
        slots.all(|slot| rig.slot_state(slot.id).status == SlotStatus::Ready)
    });
}

pub fn unfreeze(rig: &mut Rig, track: TrackId) {
    rig.unfreeze_track(track).unwrap();
    until_all_play(rig, track);
}

pub fn tempo(rig: &mut Rig, bpm: f64) {
    rig.edit(|e| e.set_bpm(Bpm::new(bpm).unwrap())).unwrap();
}

/// All names in the folder with the files of frozen tracks, without the folders of other
/// alternatives than Main.
pub fn names(song: &Path) -> Vec<String> {
    let files = fs::read_dir(song.join("freeze")).into_iter().flatten();
    let files = files.map(Result::unwrap);
    let files = files.filter(|file| !file.file_type().unwrap().is_dir());
    let names = files.map(|file| file.file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

/// The file with which this track is frozen now.
pub fn file_of(rig: &Rig, track: TrackId) -> PathBuf {
    let key = rig.project().freeze_key(track).unwrap();
    let name = format!("{:032x}-{key}.wav", track.raw());
    assert_eq!(names(&rig.song()), [name.as_str()]);
    rig.song().join("freeze").join(name)
}

pub fn read(path: &Path) -> Vec<f32> {
    let sound = Sound::load(path, SAMPLE_RATE, |_| true).unwrap();
    sound.samples.to_vec()
}

/// The same of a file with 32-bit samples, on every system.
pub fn samples(path: &Path) -> Vec<f32> {
    let file = fs::read(path).unwrap();
    // The name of this part of the file is followed by its length.
    let start = file.windows(4).position(|name| name == b"data").unwrap() + 8;
    let (samples, _) = file[start..].as_chunks();
    samples.iter().map(|x| f32::from_le_bytes(*x)).collect()
}

/// The first bars, as they are heard.
pub fn listen(rig: &mut Rig, bars: usize) -> Vec<f32> {
    // What was changed fades in.
    rig.play_for(Duration::from_millis(200));
    rig.play_from(0);
    let mut heard = rig.play_for(Duration::from_millis(2_000 * bars as u64 + 50));
    heard.truncate(bars * BAR_SAMPLES);
    rig.stop();
    rig.play_for(Duration::from_secs(1));
    heard
}

/// A bar with a voice on a track of its own, with its file.
pub fn sing(rig: &mut Rig) -> (TrackId, FileHash) {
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

/// A bass with a Fake Gain, frozen, and what was heard of it before.
pub fn frozen_bass(rig: &mut Rig) -> (TrackId, Vec<f32>) {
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

pub fn bounce(rig: &mut Rig) -> Vec<f32> {
    let path = rig.folder().join("bounce.wav");
    let job = rig
        .bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    finish(rig, job).unwrap();
    read(&path)
}

/// The same, sample for sample, up to where the file ends. It ends when the last sound has
/// died away.
#[track_caller]
pub fn assert_same(what: &str, live: &[f32], frozen: &[f32]) {
    assert!(peak(live) > 1e-3, "{what}: there is nothing to hear");
    let both = live.len().min(frozen.len());
    let end = (0..both).find(|&n| live[n] != frozen[n]).unwrap_or(both);
    let most = difference(&live[end..both], &frozen[end..both]);
    let more = peak(&live[both..]).max(peak(&frozen[both..]));
    assert!(
        end >= BAR_SAMPLES.min(both / 2),
        "{what}: it is another one from {end}"
    );
    assert!(
        most < 5e-5 && more < 5e-5,
        "{what}: {most} and {more} from {end}"
    );
}

#[track_caller]
pub fn assert_frozen(result: Result<(), SessionError>, name: &str) {
    let error = result.expect_err("it should be refused");
    let text = format!("“{name}” is frozen. Unfreeze it first.");
    assert_eq!(error.to_string(), text);
    // The window offers the way out.
    let is_offered = matches!(error, SessionError::Edit(EditError::Frozen(_)));
    assert!(is_offered, "{error:?}");
}
