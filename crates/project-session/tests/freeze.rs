//! Freezing a track writes one file into the folder `freeze` of the project. Its name says
//! for which track it is and how that sounded. No other list says which tracks are frozen,
//! so nothing half done may ever have such a name.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use moss_media_files::Sound;
use moss_project_model::{ClipTarget, NewNote, SlotId, TICKS_PER_QUARTER as BEAT, Ticks, TrackId};
use moss_project_session::{BounceResult, JobId, SAMPLE_RATE, Session, SlotStatus};
use support::{Rig, difference, effect, peak};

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
