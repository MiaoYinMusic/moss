use std::cell::Cell;
use std::collections::HashSet;

use moss_model::{
    ClipTarget, Clock, Device, Editor, NewNote, NewRecording, NewVersion, Person, PersonId,
    TICKS_PER_QUARTER,
};

use super::*;
use crate::support;

const BAR: Ticks = 4 * TICKS_PER_QUARTER;
/// At 120 BPM.
const FRAMES_PER_BAR: u64 = 96_000;

#[derive(Default)]
struct Fake {
    files: HashMap<FileHash, Arc<[f32]>>,
    live: HashSet<TrackId>,
    /// On the disk, and not loaded.
    here: HashSet<FileHash>,
    asked: Cell<usize>,
}

impl Fake {
    fn with_file(mut self, file: FileHash, frames: u64) -> Self {
        self.add(file, frames);
        self
    }

    fn add(&mut self, file: FileHash, frames: u64) {
        (self.files).insert(file, vec![0.0; 2 * frames as usize].into());
    }
}

impl Material for Fake {
    fn samples(&self, file: FileHash, _: f64) -> Option<Samples> {
        self.asked.set(self.asked.get() + 1);
        let data = self.files.get(&file)?.clone();
        Some(Samples { data, speed: 1.0 })
    }

    fn plays_live(&self, track: TrackId) -> bool {
        self.live.contains(&track)
    }

    fn file_state(&self, file: FileHash) -> FileState {
        match self.files.contains_key(&file) {
            true => FileState::Ready,
            false => FileState::Missing,
        }
    }

    fn is_here(&self, file: FileHash) -> bool {
        self.here.contains(&file)
    }
}

fn editor() -> Editor {
    let me = Person {
        id: PersonId::from_raw(1),
        name: "Anna".into(),
        colour: None,
    };
    Editor::with_session(me, 1, Clock::fixed(1_000))
}

fn file(number: u8) -> FileHash {
    FileHash([number; 32])
}

/// A region of 2 bars with a note in the second one, and its instrument.
fn notes(editor: &mut Editor) -> (TrackId, Clip) {
    let track = editor.add_track(TrackKind::Instrument, "", None).unwrap();
    let organ = Device::Vst3(support::instrument());
    editor.add_slot(track, organ, None, None).unwrap();
    let clip = editor.add_midi_clip(track, BAR, 2 * BAR, "").unwrap();
    let clip = editor.project().clip(clip).unwrap().clone();
    let note = NewNote {
        start: BAR,
        length: BAR / 4,
        key: 60,
        velocity: 127,
    };
    editor.add_notes(clip.source, &[note]).unwrap();
    (track, clip)
}

/// A file of 2 bars and one bar of tail, with 100 frames before beat zero.
fn publish(editor: &mut Editor, track: TrackId, clip: &Clip) -> FileHash {
    publish_as(editor, track, clip, file(1))
}

fn publish_as(editor: &mut Editor, track: TrackId, clip: &Clip, file: FileHash) -> FileHash {
    let project = editor.project();
    let version = NewVersion {
        source: clip.source,
        slots: (project.first_segment(track).iter())
            .map(|slot| slot.id)
            .collect(),
        recipe: project.recipe(clip.source, track).unwrap(),
        file,
        gain: 2.0,
        bpm: project.bpm(),
        beat_zero: 100,
        frames: 100 + 3 * FRAMES_PER_BAR,
        length: 2 * BAR,
    };
    editor.publish_version(version).unwrap();
    file
}

fn add_note(editor: &mut Editor, clip: &Clip, key: u8) {
    let note = NewNote {
        start: 0,
        length: BAR,
        key,
        velocity: 1,
    };
    editor.add_notes(clip.source, &[note]).unwrap();
}

fn plan(planner: &mut Planner, editor: &Editor, material: &Fake) -> Plan {
    planner.plan(editor.project(), material, &Mix::default(), None, false)
}

#[test]
fn notes_play_live_or_from_their_file() {
    let mut editor = editor();
    let (track, clip) = notes(&mut editor);
    let sound = |editor: &Editor, material: &Fake| region_sound(editor.project(), material, &clip);
    let mut material = Fake::default();
    assert_eq!(sound(&editor, &material), RegionSound::NoSound);
    let file = publish(&mut editor, track, &clip);
    assert_eq!(sound(&editor, &material), RegionSound::Loading);
    material.add(file, 100 + 3 * FRAMES_PER_BAR);
    assert_eq!(sound(&editor, &material), RegionSound::UpToDate);

    let mut planner = Planner::default();
    let played = plan(&mut planner, &editor, &material);
    assert!(played.tracks[0].notes.is_empty());
    let from_file = &played.tracks[0].clips[0];
    // The tail goes on after the region.
    assert_eq!((from_file.start, from_file.end), (BAR, 4 * BAR));
    assert_eq!((from_file.first_frame, from_file.gain), (100, 2.0));

    material.live.insert(track);
    planner.forget(&Dirty::default(), &[], &[track]);
    let played = plan(&mut planner, &editor, &material);
    assert!(played.tracks[0].clips.is_empty());
    let note = played.tracks[0].notes[0];
    assert_eq!((note.start, note.velocity), (2 * BAR, 1.0));
}

#[test]
fn a_version_is_heard_as_soon_as_it_is_there() {
    let mut editor = editor();
    let (track, clip) = notes(&mut editor);
    // The same notes and plugins on another track use the same file.
    let other = editor.add_track(TrackKind::Instrument, "", None).unwrap();
    let organ = Device::Vst3(support::instrument());
    editor.add_slot(other, organ, None, None).unwrap();
    let copy = ClipTarget {
        clip: clip.id,
        track: other,
        start: BAR,
    };
    editor.copy_clips(&[copy], false).unwrap();
    let material = Fake::default().with_file(file(1), 100 + 3 * FRAMES_PER_BAR);
    let mut planner = Planner::default();
    let silent = plan(&mut planner, &editor, &material);
    assert!(silent.tracks.iter().all(|track| track.clips.is_empty()));
    editor.take_dirty();
    publish(&mut editor, track, &clip);
    planner.forget(&editor.take_dirty(), &[], &[]);
    let played = plan(&mut planner, &editor, &material);
    assert!(played.tracks.iter().all(|track| track.clips.len() == 1));
}

#[test]
fn a_new_note_makes_the_file_older() {
    let mut editor = editor();
    let (track, clip) = notes(&mut editor);
    let file = publish(&mut editor, track, &clip);
    let material = Fake::default().with_file(file, 100 + 3 * FRAMES_PER_BAR);
    add_note(&mut editor, &clip, 64);
    let sound = region_sound(editor.project(), &material, &clip);
    assert_eq!(sound, RegionSound::Older);
    let played = plan(&mut Planner::default(), &editor, &material);
    assert_eq!(played.tracks[0].clips.len(), 1, "better than silence");
}

#[test]
fn the_old_file_plays_until_the_new_one_is_here() {
    let mut editor = editor();
    let (track, clip) = notes(&mut editor);
    let frames = 100 + 3 * FRAMES_PER_BAR;
    let files = [1, 2, 3].map(file);
    let mut material = Fake::default();
    for (key, file) in [60, 62, 64].into_iter().zip(files) {
        add_note(&mut editor, &clip, key);
        publish_as(&mut editor, track, &clip, file);
    }
    let mut planner = Planner::default();
    let mut heard = |material: &Fake, come: &[FileHash]| {
        planner.forget(&Dirty::default(), come, &[]);
        let played = plan(&mut planner, &editor, material);
        let clips = played.tracks[0].clips.iter();
        let file = clips.map(|clip| {
            let found = (material.files.iter()).find(|(_, data)| Arc::ptr_eq(data, &clip.samples));
            *found.unwrap().0
        });
        let mut needs = planner.needs(0);
        needs.sort_by_key(|need| need.file);
        let sound = region_sound(editor.project(), material, &clip);
        let needs = needs.into_iter().map(|need| need.file);
        (file.collect::<Vec<_>>(), needs.collect::<Vec<_>>(), sound)
    };
    let (loading, older) = (RegionSound::Loading, RegionSound::Older);
    assert_eq!(heard(&material, &[]), (vec![], vec![files[2]], loading));

    // The project was just opened: the older ones are on the disk.
    material.here.extend([files[0], files[1]]);
    let both = vec![files[1], files[2]];
    let found = heard(&material, &[files[2]]);
    assert_eq!(found, (vec![], both.clone(), loading));
    material.add(files[1], frames);
    let found = heard(&material, &[files[1]]);
    assert_eq!(found, (vec![files[1]], both.clone(), older));

    // The new one is on the disk, and still being read.
    material.here.insert(files[2]);
    let found = heard(&material, &[files[2]]);
    assert_eq!(found, (vec![files[1]], both, older));
    material.add(files[2], frames);
    let found = heard(&material, &[files[2]]);
    let new = vec![files[2]];
    assert_eq!(found, (new.clone(), new, RegionSound::UpToDate));
}

#[test]
fn a_copy_plays_what_it_was_copied_from_until_its_own_file_is_here() {
    let mut editor = editor();
    let (track, clip) = notes(&mut editor);
    let frames = 100 + 3 * FRAMES_PER_BAR;
    let original = publish(&mut editor, track, &clip);
    let copy = ClipTarget {
        clip: clip.id,
        track,
        start: 10 * BAR,
    };
    let copy = editor.copy_clips(&[copy], false).unwrap()[0];
    let copy = editor.project().clip(copy).unwrap().clone();
    add_note(&mut editor, &copy, 70);
    publish_as(&mut editor, track, &copy, file(2));
    let material = Fake::default().with_file(original, frames);
    let sound = region_sound(editor.project(), &material, &copy);
    assert_eq!(sound, RegionSound::Older);
    let played = plan(&mut Planner::default(), &editor, &material);
    assert_eq!(played.tracks[0].clips.len(), 2);
}

#[test]
fn a_split_region_plays_its_file_without_a_seam() {
    let mut editor = editor();
    let (track, clip) = notes(&mut editor);
    let file = publish(&mut editor, track, &clip);
    let cut = BAR + BAR / 3;
    let right = editor.split_clips(&[clip.id], cut).unwrap();
    let material = Fake::default().with_file(file, 100 + 3 * FRAMES_PER_BAR);
    let clips = |editor: &Editor| {
        let played = plan(&mut Planner::default(), editor, &material);
        let clips = played.tracks[0].clips.iter();
        let clips = clips.map(|clip| (clip.start, clip.end, clip.first_frame));
        clips.collect::<Vec<_>>()
    };
    assert_eq!(clips(&editor), [(BAR, 4 * BAR, 100)]);

    // Cut in the middle, the sound ends there.
    editor.delete_clips(&right).unwrap();
    assert_eq!(clips(&editor), [(BAR, cut, 100)]);
    editor.undo(moss_model::UndoScope::Edits).unwrap();
    editor.delete_clips(&[clip.id]).unwrap();
    let first_frame = 100 + FRAMES_PER_BAR / 3;
    assert_eq!(clips(&editor), [(cut, 4 * BAR, first_frame)]);
}

fn recording(editor: &mut Editor, at: Ticks, file: FileHash) -> TrackId {
    let track = editor.add_track(TrackKind::Audio, "", None).unwrap();
    let recording = NewRecording {
        file,
        frames: FRAMES_PER_BAR,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    editor.add_recording(track, recording, at, at, "").unwrap();
    track
}

#[test]
fn only_what_has_changed_is_computed_again() {
    let mut editor = editor();
    let a = recording(&mut editor, 0, file(1));
    let b = recording(&mut editor, BAR, file(2));
    let mut material = Fake::default().with_file(file(1), FRAMES_PER_BAR);
    let mut planner = Planner::default();
    let first = plan(&mut planner, &editor, &material);
    assert_eq!(first.tracks[0].clips.len(), 1);
    assert_eq!(first.tracks[1].clips.len(), 0, "its file is missing");
    assert_eq!(planner.needs(0)[0].file, file(1));
    assert_eq!(planner.needs(BAR)[0].file, file(2), "it is heard next");
    assert_eq!(planner.needs(BAR).len(), 2);
    let asked = material.asked.get();

    // A fader costs nothing.
    editor.set_volume(a, -96.0).unwrap();
    let second = plan(&mut planner, &editor, &material);
    assert_eq!(material.asked.get(), asked);
    assert_eq!(second.tracks[0].gain, 0.0);
    assert!(Arc::ptr_eq(&first.tracks[0].clips, &second.tracks[0].clips));

    // The file has come.
    material.add(file(2), FRAMES_PER_BAR);
    planner.forget(&Dirty::default(), &[file(2)], &[]);
    let third = plan(&mut planner, &editor, &material);
    assert_eq!(material.asked.get(), asked + 1);
    assert_eq!(third.tracks[1].clips.len(), 1);

    // An edit on the second track.
    let dirty = Dirty {
        tracks: [b].into(),
        ..Dirty::default()
    };
    planner.forget(&dirty, &[], &[]);
    let fourth = plan(&mut planner, &editor, &material);
    assert!(Arc::ptr_eq(&first.tracks[0].clips, &fourth.tracks[0].clips));
    assert!(!Arc::ptr_eq(
        &third.tracks[1].clips,
        &fourth.tracks[1].clips
    ));
}

#[test]
fn during_a_recording_others_change_nothing_that_is_heard() {
    let mut editor = editor();
    let (track, clip) = notes(&mut editor);
    let mut material = Fake::default();
    material.live.insert(track);
    let mut planner = Planner::default();
    plan(&mut planner, &editor, &material);

    editor.delete_clips(&[clip.id]).unwrap();
    editor.set_bpm(Bpm::new(90.0).unwrap()).unwrap();
    editor.add_track(TrackKind::Audio, "", None).unwrap();
    let played = PlanNote {
        start: 0,
        end: 10,
        key: 61,
        velocity: 0.5,
    };
    let overlay = Overlay {
        track,
        notes: [played].into(),
        controls: [].into(),
    };
    let soloed = Mix {
        soloed: [TrackId::from_raw(9)].into(),
        ..Mix::default()
    };
    let held = planner.plan(editor.project(), &material, &soloed, Some(&overlay), true);
    assert_eq!(held.bpm.get(), 120.0);
    assert_eq!(held.tracks.len(), 1);
    let keys: Vec<_> = held.tracks[0].notes.iter().map(|note| note.key).collect();
    assert_eq!(keys, [61, 60], "what was just played and what was there");
    assert!(held.tracks[0].muted, "solo still works");

    planner.forget(&editor.take_dirty(), &[], &[]);
    let after = plan(&mut planner, &editor, &material);
    assert_eq!(after.tracks.len(), 2);
    assert_eq!(after.bpm.get(), 90.0);
    assert!(after.tracks[0].notes.is_empty());
}
