//! Check what the engine gets to play: regions, comps, the mixer, and files that arrive later.

use std::cell::Cell;
use std::collections::HashSet;

use moss_media_files::{Format, write_wav};
use moss_project_model::{
    Bpm, ClipTarget, Clock, Device, Editor, FlexPoint, Loop, NewNote, NewPrint, NewRecording,
    NewVersion, Person, PersonId, TICKS_PER_QUARTER,
};

use super::*;
use crate::support::{self, Rig};

mod printed;
mod side_chains;

const BAR: Ticks = 4 * TICKS_PER_QUARTER;
/// At 120 BPM.
const FRAMES_PER_BAR: u64 = 96_000;

#[derive(Default)]
struct Fake {
    files: HashMap<FileHash, Arc<[f32]>>,
    stretched: HashMap<FileHash, Samples>,
    damaged: HashSet<FileHash>,
    live: HashSet<TrackId>,
    /// On the disk, and not loaded.
    here: HashSet<FileHash>,
    places: HashMap<SlotId, usize>,
    in_hand: HashSet<SlotId>,
    note_effects: HashSet<TrackId>,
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
    fn samples(&self, file: FileHash, _: &Shape) -> Option<Samples> {
        self.asked.set(self.asked.get() + 1);
        if let Some(samples) = self.stretched.get(&file) {
            return Some(samples.clone());
        }
        let data = self.files.get(&file)?.clone();
        Some(Samples {
            map: None,
            data,
            start: 0,
            speed: 1.0,
        })
    }

    fn plays_live(&self, track: TrackId) -> bool {
        self.live.contains(&track)
    }

    fn file_state(&self, file: FileHash) -> FileState {
        if self.files.contains_key(&file) {
            FileState::Ready
        } else if self.damaged.contains(&file) {
            FileState::Damaged
        } else {
            FileState::Missing
        }
    }

    fn is_here(&self, file: FileHash) -> bool {
        self.here.contains(&file)
    }

    fn place_of(&self, slot: SlotId) -> Option<usize> {
        self.places.get(&slot).copied()
    }

    fn is_in_hand(&self, slot: SlotId) -> bool {
        self.in_hand.contains(&slot)
    }

    fn has_note_effect(&self, track: TrackId) -> bool {
        self.note_effects.contains(&track)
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

struct Audio {
    clips: Arc<[PlanClip]>,
}

/// What goes into the first effect of an audio track.
fn audio(project: &Project, material: &impl Material, track: TrackId) -> Audio {
    let (_, clips) = Planned::of_audio(project, material, track).clips.remove(0);
    Audio { clips }
}

fn file(number: u8) -> FileHash {
    FileHash([number; 32])
}

/// A region of 2 bars with a note in the second one, and its instrument.
fn notes(editor: &mut Editor) -> (TrackId, Clip) {
    let track = editor.add_track(TrackKind::Instrument, "", None).unwrap();
    let organ = Device::Plugin(support::instrument());
    editor.add_slot(track, organ, None, None).unwrap();
    let clip = editor.add_midi_clip(track, BAR, 2 * BAR, "").unwrap();
    let clip = editor.project().clip(clip).unwrap().clone();
    let note = NewNote {
        hold: Default::default(),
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
        is_cut: false,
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
        hold: Default::default(),
        start: 0,
        length: BAR,
        key,
        velocity: 1,
    };
    editor.add_notes(clip.source, &[note]).unwrap();
}

/// Only of the tracks. The main output is always there, too.
fn plan(planner: &mut Planner, editor: &Editor, material: &Fake) -> Plan {
    let mut plan = planner.plan(editor.project(), material, &Mix::default(), None, false);
    let output = plan.tracks.pop().expect("the main output");
    assert_eq!(
        (output.key, output.clips.len()),
        (key_of(TrackId::OUTPUT), 0)
    );
    plan
}

#[test]
fn notes_play_live_or_from_their_file() {
    let mut editor = editor();
    let (track, clip) = notes(&mut editor);
    let sound =
        |editor: &Editor, material: &Fake| region_sound(editor.project(), material, &clip, None);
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

fn add_take_and_get_first(editor: &mut Editor, clip: &Clip) -> moss_project_model::Choice {
    let take = NewMidiTake {
        start: BAR,
        end: 3 * BAR,
        notes: vec![NewNote {
            start: BAR,
            length: BAR,
            key: 62,
            velocity: 100,
            hold: Default::default(),
        }],
        ..Default::default()
    };
    editor
        .record_midi_takes(clip.track, Some(clip.id), &[take], Some(0))
        .unwrap();
    let project = editor.project();
    let folder = project.takes_of(project.clip(clip.id).unwrap()).unwrap();
    moss_project_model::Choice::Take(folder.takes[0].id)
}

#[test]
fn choosing_a_take_changes_the_performance_but_moving_the_region_does_not() {
    let mut editor = editor();
    let (track, clip) = notes(&mut editor);
    let choices = |e: &Editor| live_track(e.project(), track, None).performance;
    assert!(choices(&editor).is_empty());
    let first = add_take_and_get_first(&mut editor, &clip);
    let second = choices(&editor)[0];
    assert_eq!((second.start, second.end), (BAR, 3 * BAR));
    editor.choose_take(clip.id, first).unwrap();
    let chosen = choices(&editor)[0];
    assert_eq!(chosen.choice, first);
    assert_ne!(chosen.choice, second.choice);
    editor
        .move_clips(&[ClipTarget {
            clip: clip.id,
            track,
            start: 4 * BAR,
        }])
        .unwrap();
    let moved = choices(&editor)[0];
    assert_eq!((moved.choice, moved.is_live), (chosen.choice, true));
    assert_eq!((moved.start, moved.end), (4 * BAR, 6 * BAR));
    // From a file, it is still the take that plays.
    let source = editor.project().clip(clip.id).unwrap().clone();
    publish(&mut editor, track, &source);
    let version = editor.project().versions_of(source.source).next();
    let version = version.unwrap().id;
    editor.pin_version(clip.id, Some(version)).unwrap();
    let pinned = choices(&editor)[0];
    assert_eq!((pinned.choice, pinned.is_live), (first, false));
    editor.mute_clips(&[clip.id], true).unwrap();
    assert!(choices(&editor).is_empty());
}

#[test]
fn an_audition_follows_the_comp_curve_from_the_first_plan_through_edits() {
    let mut e = editor();
    let (track, clip) = notes(&mut e);
    let first = add_take_and_get_first(&mut e, &clip);
    let slot = e.project().instrument(track).unwrap().id;
    let knob = Automated::Parameter(slot, 7);
    let mut fake = Fake::default();
    fake.live.insert(track);
    fake.places.insert(slot, 0);
    let mut planner = Planner::default();
    e.add_points(knob, &[(BAR, 0.2)]).unwrap();
    e.take_dirty();
    let (tried, dirty) = e.preview(|e| e.choose_take(clip.id, first)).unwrap();
    assert!(tried.curve(knob).is_none());
    planner.set_take_plan(Planner::prepare_take(&tried, &dirty, &fake));
    planner.hearing_take = true;

    let parameters = |planner: &mut Planner, e: &Editor| {
        let played = plan(planner, e, &fake);
        let heard = strip(&played, track);
        assert_eq!(heard.notes[0].key, 60);
        heard.automation.parameters.clone()
    };
    let expected = |e: &Editor| PlanParameter {
        slot: 0,
        parameter: 7,
        curve: e.project().curve(knob).unwrap().clone(),
    };
    assert_eq!(parameters(&mut planner, &e).as_ref(), &[expected(&e)]);
    e.add_points(knob, &[(2 * BAR, 0.8)]).unwrap();
    planner.forget(&e.take_dirty(), &[], &[]);
    assert_eq!(parameters(&mut planner, &e).as_ref(), &[expected(&e)]);
    e.ignore_automation(&[track], true).unwrap();
    planner.forget(&e.take_dirty(), &[], &[]);
    assert!(parameters(&mut planner, &e).is_empty());
}

#[test]
fn a_track_borrowing_the_instrument_keeps_its_own_curve_during_an_audition() {
    let mut e = editor();
    let (track, clip) = notes(&mut e);
    let slot = e.project().instrument(track).unwrap().id;
    let (other, _) = notes(&mut e);
    let target = ClipTarget {
        clip: clip.id,
        track: other,
        start: 4 * BAR,
    };
    e.hand_over_slot(slot, PersonId::from_raw(2)).unwrap();
    e.copy_clips(&[target], true).unwrap();
    e.take_over_slots(&[slot]).unwrap();
    let own = e.project().instrument(other).unwrap().id;
    assert_eq!(e.project().borrowed_instruments(other), [track]);
    let first = add_take_and_get_first(&mut e, &clip);
    let knob = Automated::Parameter(own, 7);
    e.add_points(knob, &[(BAR, 0.3)]).unwrap();
    let mut fake = Fake::default();
    fake.live.extend([track, other]);
    fake.places.insert(own, 0);
    let mut planner = Planner::default();
    plan(&mut planner, &e, &fake);
    e.take_dirty();
    let (tried, dirty) = e.preview(|e| e.choose_take(clip.id, first)).unwrap();
    planner.set_take_plan(Planner::prepare_take(&tried, &dirty, &fake));
    planner.hearing_take = true;
    assert!(planner.instead.0.contains_key(&other));

    e.add_points(knob, &[(2 * BAR, 0.7)]).unwrap();
    planner.forget(&e.take_dirty(), &[], &[]);
    let played = plan(&mut planner, &e, &fake);
    assert_eq!(strip(&played, track).notes[0].key, 60);
    let parameters = &strip(&played, other).automation.parameters;
    assert_eq!(&parameters[0].curve, e.project().curve(knob).unwrap());
}

#[test]
fn a_version_is_heard_as_soon_as_it_is_there() {
    let mut editor = editor();
    let (track, clip) = notes(&mut editor);
    // The same notes and plugins on another track use the same file.
    let other = editor.add_track(TrackKind::Instrument, "", None).unwrap();
    let organ = Device::Plugin(support::instrument());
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
    let sound = region_sound(editor.project(), &material, &clip, None);
    assert_eq!(sound, RegionSound::Older);
    let played = plan(&mut Planner::default(), &editor, &material);
    assert_eq!(played.tracks[0].clips.len(), 1, "better than silence");
}

#[test]
fn a_damaged_render_only_marks_a_region_when_no_older_sound_plays() {
    let mut editor = editor();
    let (track, clip) = notes(&mut editor);
    let older = publish(&mut editor, track, &clip);
    add_note(&mut editor, &clip, 64);
    let damaged = publish_as(&mut editor, track, &clip, file(2));
    let mut material = Fake::default();
    material.here.insert(damaged);
    material.damaged.insert(damaged);
    let sound = |material: &Fake| region_sound(editor.project(), material, &clip, None);
    assert_eq!(sound(&material), RegionSound::Damaged);
    let range = clip.start..clip.repeats_until;
    let versions = awaited(editor.project(), &material, &clip, &range);
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].file, damaged);

    material.add(older, 100 + 3 * FRAMES_PER_BAR);
    assert_eq!(sound(&material), RegionSound::Older);
    material.add(damaged, 100 + 3 * FRAMES_PER_BAR);
    assert_eq!(sound(&material), RegionSound::UpToDate);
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
        let sound = region_sound(editor.project(), material, &clip, None);
        let waits = |from, to| awaited(editor.project(), material, &clip, &(from..to)).len();
        assert_eq!(waits(0, 2 * BAR) == 1, sound == RegionSound::Loading);
        assert_eq!(waits(0, BAR), 0, "before the region");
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
fn listening_to_a_take_downloads_nothing() {
    let mut editor = editor();
    let (track, clip) = notes(&mut editor);
    let file = publish(&mut editor, track, &clip);
    let mut material = Fake::default();
    let mut planner = Planner::default();
    let mut dirty = Dirty::default();
    dirty.tracks.insert(track);
    planner.set_take_plan(Planner::prepare_take(editor.project(), &dirty, &material));
    assert!(planner.needs(0).is_empty());
    material.here.insert(file);
    planner.set_take_plan(Planner::prepare_take(editor.project(), &dirty, &material));
    assert_eq!(planner.needs(0).len(), 1);
}

#[test]
fn trying_a_take_reuses_the_other_track_and_brings_back_the_original_plan() {
    // Give each track both live notes and a pinned file, so neither Arc is empty.
    let mut e = editor();
    let mut material = Fake::default();
    let mut track = |number| {
        let (track, clip) = notes(&mut e);
        let sound = publish_as(&mut e, track, &clip, file(number));
        let version = e.project().versions_of(clip.source).next().unwrap().id;
        e.pin_version(clip.id, Some(version)).unwrap();
        material.add(sound, 100 + 3 * FRAMES_PER_BAR);
        material.live.insert(track);
        let pass = |key| NewMidiTake {
            start: 0,
            end: BAR,
            notes: vec![NewNote {
                start: 0,
                length: BAR / 2,
                key,
                velocity: 100,
                hold: Default::default(),
            }],
            ..Default::default()
        };
        let id = e
            .record_midi_takes(track, None, &[pass(60), pass(62)], Some(1))
            .unwrap();
        (track, id)
    };
    let (voice, id) = track(1);
    let (other, _) = track(2);
    let mut planner = Planner::default();
    let before = plan(&mut planner, &e, &material);
    let folder = e.project().takes_of(e.project().clip(id).unwrap()).unwrap();
    let first = moss_project_model::Choice::Take(folder.takes[0].id);
    let (project, dirty) = e.preview(|e| e.choose_take(id, first)).unwrap();
    planner.set_take_plan(Planner::prepare_take(&project, &dirty, &material));
    planner.hearing_take = true;
    let during = plan(&mut planner, &e, &material);
    assert_eq!(strip(&before, voice).notes[0].key, 62);
    assert_eq!(strip(&during, voice).notes[0].key, 60);
    planner.end_audition();
    let after = plan(&mut planner, &e, &material);
    for (id, plan) in [(other, &during), (other, &after), (voice, &after)] {
        let old = strip(&before, id);
        let new = strip(plan, id);
        assert!(!old.clips.is_empty() && !old.notes.is_empty());
        assert!(Arc::ptr_eq(&old.clips, &new.clips));
        assert!(Arc::ptr_eq(&old.notes, &new.notes));
    }
}

/// The last pass of a loop stops in the middle of a note, and has its own file.
#[test]
fn only_the_files_of_the_passes_in_a_range_are_awaited() {
    let mut editor = editor();
    let (track, clip) = notes(&mut editor);
    let until = Loop::Until(5 * BAR + BAR / 2);
    editor.loop_clips(&[clip.id], until).unwrap();
    add_note(&mut editor, &clip, 64);
    let clip = editor.project().clip(clip.id).unwrap().clone();
    assert_eq!(editor.project().render_passes(&clip), [BAR, 5 * BAR]);
    publish(&mut editor, track, &clip);
    let job = editor.project().render_jobs_at(&clip, 5 * BAR).next();
    let job = job.unwrap();
    let part = NewVersion {
        is_cut: true,
        source: job.source,
        slots: job.slots,
        recipe: job.recipe,
        file: file(2),
        gain: 1.0,
        bpm: editor.project().bpm(),
        beat_zero: 0,
        frames: FRAMES_PER_BAR,
        length: job.length,
    };
    editor.publish_version(part).unwrap();
    let waits = |material: &Fake, from, to| -> Vec<_> {
        let versions = awaited(editor.project(), material, &clip, &(from..to));
        versions.iter().map(|version| version.file).collect()
    };
    let nothing = Fake::default();
    assert_eq!(waits(&nothing, 0, 8 * BAR), [file(1), file(2)]);
    assert_eq!(
        waits(&nothing, 4 * BAR, 5 * BAR),
        [file(1)],
        "the second pass"
    );
    assert_eq!(waits(&nothing, 5 * BAR, 8 * BAR), [file(2)]);
    let part = Fake::default().with_file(file(2), FRAMES_PER_BAR);
    assert_eq!(waits(&part, 0, 8 * BAR), [file(1)]);
    // The whole one stands in for its part.
    let whole = Fake::default().with_file(file(1), 100 + 3 * FRAMES_PER_BAR);
    assert!(waits(&whole, 0, 8 * BAR).is_empty());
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
    let sound = region_sound(editor.project(), &material, &copy, None);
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
    editor.undo(moss_project_model::UndoScope::Edits).unwrap();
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
fn both_audio_tracks_play_the_new_print_as_soon_as_it_is_there() {
    let mut e = editor();
    let track = recording(&mut e, 0, file(1));
    let effect = Device::Plugin(support::effect());
    e.add_slot(track, effect, None, None).unwrap();
    let copy = e.duplicate_track(track, |_| true).unwrap();
    let clip = e.project().clips_on(track).next().unwrap().id;
    let target = ClipTarget {
        clip,
        track: copy,
        start: BAR,
    };
    e.copy_clips(&[target], false).unwrap();
    let jobs = e
        .project()
        .print_jobs(e.me(), |_| true, |_| true, |_, _| false);
    let [job] = &jobs[..] else {
        panic!("both tracks share one job: {jobs:?}");
    };
    let publish = |e: &mut Editor, file| {
        e.publish_print(&NewPrint {
            job: job.clone(),
            file,
            gain: 1.0,
            bpm: Bpm::default(),
            frames: FRAMES_PER_BAR,
        })
        .unwrap();
    };
    let samples = |level| vec![level; 2 * FRAMES_PER_BAR as usize].into();
    let mut material = Fake::default().with_file(file(1), FRAMES_PER_BAR);
    material.files.insert(file(2), samples(0.25));
    material.files.insert(file(4), samples(0.75));
    publish(&mut e, file(2));
    let mut planner = Planner::default();
    let heard = |plan: &Plan| [track, copy].map(|id| strip(plan, id).clips[0].samples[0]);
    assert_eq!(heard(&plan(&mut planner, &e, &material)), [0.25; 2]);
    e.take_dirty();

    publish(&mut e, file(3));
    planner.forget(&e.take_dirty(), &[], &[]);
    assert_eq!(heard(&plan(&mut planner, &e, &material)), [0.25; 2]);
    material.files.insert(file(3), samples(0.5));
    planner.forget(&Dirty::default(), &[file(3)], &[]);
    assert_eq!(heard(&plan(&mut planner, &e, &material)), [0.5; 2]);

    publish(&mut e, file(4));
    planner.forget(&e.take_dirty(), &[], &[]);
    assert_eq!(heard(&plan(&mut planner, &e, &material)), [0.75; 2]);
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
        notes: [played].into(),
        controls: [].into(),
        silences: None,
    };
    let mut soloed = Mix {
        soloed: [TrackId::from_raw(9)].into(),
        ..Mix::default()
    };
    soloed.update_solo(editor.project());
    let mut held = planner.plan(
        editor.project(),
        &material,
        &soloed,
        Some(&[(track, overlay)].into()),
        true,
    );
    held.tracks.pop().expect("the main output");
    assert_eq!(held.tempo.bpm_at(0.).get(), 120.0);
    assert_eq!(held.tracks.len(), 1);
    let keys: Vec<_> = held.tracks[0].notes.iter().map(|note| note.key).collect();
    assert_eq!(keys, [61, 60], "what was just played and what was there");
    assert!(held.tracks[0].muted, "solo still works");

    planner.forget(&editor.take_dirty(), &[], &[]);
    let after = plan(&mut planner, &editor, &material);
    assert_eq!(after.tracks.len(), 2);
    assert_eq!(after.tempo.bpm_at(0.).get(), 90.0);
    assert!(after.tracks[0].notes.is_empty());
}

#[test]
fn a_trimmed_loop_rounds_its_start_only_after_the_tempo_change() {
    let mut rig = Rig::new("Anna");
    let path = rig.folder().join("Hit.wav");
    let mut mono = vec![0.; 48_000];
    mono[24_000] = 1.;
    write_wav(&path, &mono, SAMPLE_RATE, 1, Format::Float32).unwrap();
    rig.import_audio(&path, None, 0).unwrap();
    rig.until("import", |s| s.project().clips().next().is_some());
    let clip = rig.project().clips().next().unwrap().clone();
    rig.edit(|e| {
        e.set_track_flex(clip.track, Some(FlexMode::Slicing))?;
        e.flex(clip.id, &[FlexPoint::new(24_000, 25_500)], "Move")?;
        e.trim_left(&[(clip.id, 17)])?;
        e.loop_clips(&[clip.id], Loop::Until(5 * TICKS_PER_QUARTER))
    })
    .unwrap();
    rig.play_from(TICKS_PER_QUARTER);
    rig.tick();
    rig.edit(|e| e.set_bpm(Bpm::new(90.).unwrap())).unwrap();
    let span = rig.project().audio_spans(clip.track).remove(0);
    let shape = shape_of(rig.project(), &span);
    rig.until("stretch", |s| {
        s.sounds
            .samples(span.file, &shape)
            .is_some_and(|samples| samples.speed == 0.75)
    });
    let plan = audio(rig.project(), &rig.sounds, clip.track);
    assert_eq!(plan.clips.len(), 3);
    for pass in plan.clips.iter() {
        // 17 ticks at 90 BPM is 35.42 frames. Rounding at 120 first gives 36.
        assert_eq!(pass.first_frame, 35);
        assert_eq!(pass.samples[2 * 34_000], 1.);
    }
}

#[test]
fn a_trimmed_flex_loop_keeps_its_offset_and_fades_through_a_bounce() {
    let mut rig = Rig::new("Anna");
    let path = rig.folder().join("Loop.wav");
    let mut mono = vec![0.; 8 * 44_100];
    mono[4 * 44_100] = 1.;
    write_wav(&path, &mono, 44_100., 1, Format::Float32).unwrap();
    rig.import_audio(&path, None, 0).unwrap();
    rig.until("import", |s| s.project().clips().next().is_some());
    let clip = rig.project().clips().next().unwrap().clone();
    let beat = TICKS_PER_QUARTER;
    rig.edit(|e| {
        e.set_track_flex(clip.track, Some(FlexMode::Slicing))?;
        e.trim_left(&[(clip.id, 6 * beat)])?;
        e.trim_right(&[(clip.id, 10 * beat)])?;
        e.flex(clip.id, &[FlexPoint::new(192_000, 195_000)], "Move")?;
        e.set_clip_fades(&[clip.id], 10., 20.)?;
        e.loop_clips(&[clip.id], Loop::Until(14 * beat))?;
        e.set_bpm(Bpm::new(90.).unwrap())
    })
    .unwrap();
    let path = rig.folder().join("Bounce.wav");
    rig.bounce(&path, crate::BounceRange::Song, Format::Float32)
        .unwrap();
    rig.until("bounce", |s| s.jobs().is_empty());
    let heard = moss_media_files::Sound::load(path, SAMPLE_RATE, |_| true)
        .unwrap()
        .samples;
    let plan = audio(rig.project(), &rig.sounds, clip.track);
    assert_eq!(plan.clips.len(), 2);
    for (i, pass) in plan.clips.iter().enumerate() {
        assert_eq!(pass.first_frame, 16_000);
        assert_eq!(pass.samples.len(), 2 * 160_000);
        assert_eq!(
            (pass.fade_in, pass.fade_out),
            (Fade::over(480), Fade::over(960))
        );
        assert!(Arc::ptr_eq(&pass.samples, &plan.clips[0].samples));
        let at = 260_000 + 128_000 * i;
        assert!(heard[2 * at] > 0.2, "pass {i}");
    }
}

#[test]
fn a_comp_plays_parts_of_several_files_that_fade_into_each_other() {
    let mut editor = editor();
    let track = editor.add_track(TrackKind::Audio, "", None).unwrap();
    let bar = 4 * TICKS_PER_QUARTER;
    let takes = |number: u8, start: f64| moss_project_model::NewTakes {
        file: file(number),
        frames: 8 * FRAMES_PER_BAR,
        bpm: editor.project().bpm(),
        takes: vec![moss_project_model::NewTake {
            start: 0,
            end: 4 * bar,
            frame: start,
        }],
    };
    let (first, second) = (takes(1, 0.0), takes(2, 1_000.0));
    let clip = editor.record_takes(track, &first, "Voice").unwrap()[0];
    editor.record_takes(track, &second, "Voice").unwrap();
    // The new one is heard from the second bar on.
    let project = editor.project();
    let folder = project.takes_of(project.clip(clip).unwrap()).unwrap();
    let stroke = moss_project_model::Stroke {
        start: 0,
        end: bar,
        take: Some(folder.takes[0].id),
    };
    editor.comp(clip, &[stroke]).unwrap();
    editor.set_clip_fades(&[clip], 10.0, 3_000.0).unwrap();

    let mut fake = Fake::default().with_file(file(2), 8 * FRAMES_PER_BAR);
    let region = editor.project().clip(clip).unwrap();
    let only_first = Fake::default().with_file(file(1), FRAMES_PER_BAR);
    assert_eq!(
        region_sound(editor.project(), &only_first, region, None),
        RegionSound::Loading
    );
    let needs = Planned::of_audio(editor.project(), &fake, track).needs;
    for number in [1, 2] {
        assert!(needs.iter().any(|need| need.file == file(number)));
    }
    fake.add(file(1), 8 * FRAMES_PER_BAR);
    let clips = audio(editor.project(), &fake, track).clips;
    let places: Vec<_> = (clips.iter())
        .map(|clip| (clip.start, clip.end, clip.first_frame))
        .collect();
    assert_eq!(places, [(0, bar, 0), (bar, 4 * bar, 97_000)]);
    assert!(Arc::ptr_eq(&clips[0].samples, &fake.files[&file(1)]));
    assert!(Arc::ptr_eq(&clips[1].samples, &fake.files[&file(2)]));
    let seam = Fade {
        is_seam: true,
        ..Fade::default()
    };
    assert_eq!(
        (clips[0].fade_in, clips[0].fade_out),
        (Fade::over(480), seam)
    );
    let fades = (clips[1].fade_in, clips[1].fade_out);
    assert_eq!(fades, (seam, Fade::over(144_000)));
}

#[test]
fn a_split_and_a_copy_on_another_track_need_one_continuous_warp() {
    let mut editor = editor();
    let track = editor.add_track(TrackKind::Audio, "", None).unwrap();
    let other = editor.add_track(TrackKind::Audio, "", None).unwrap();
    let recording = NewRecording {
        file: file(1),
        frames: 6 * FRAMES_PER_BAR,
        beat_zero: 0,
        bpm: None,
        follow_tempo: true,
    };
    let id = editor.add_recording(track, recording, 0, 0, "").unwrap();
    for t in [track, other] {
        editor
            .set_track_flex(t, Some(FlexMode::Polyphonic))
            .unwrap();
    }
    editor
        .flex(id, &[FlexPoint::new(192_000, 200_000)], "Move")
        .unwrap();
    let copy = editor
        .copy_clips(
            &[ClipTarget {
                clip: id,
                track: other,
                start: 0,
            }],
            false,
        )
        .unwrap()[0];
    editor.trim_left(&[(copy, 5 * BAR), (id, BAR)]).unwrap();
    editor.trim_right(&[(id, 4 * BAR)]).unwrap();
    editor.split_clips(&[id], 2 * BAR).unwrap();
    editor.set_bpm(Bpm::new(90.).unwrap()).unwrap();
    let mut planner = Planner::default();
    plan(&mut planner, &editor, &Fake::default());
    let spans = editor.project().audio_spans(track);
    assert_eq!(spans.len(), 1);
    let shape = shape_of(editor.project(), &spans[0]);
    // The first trim crosses a slope. Include the file position as well as
    // the time at which it sounds, through the end of the second half.
    assert_eq!(
        shape.part,
        Part {
            start: 92_160,
            end: 384_000
        }
    );
    for head in [0, 5 * BAR] {
        let needs = planner.needs(head);
        let flexed: Vec<_> = needs.iter().filter(|n| n.shape.flex.is_some()).collect();
        assert_eq!(flexed.len(), 1);
        assert_eq!(
            flexed[0].shape.part,
            Part {
                start: 92_160,
                end: 576_000
            }
        );
    }
}

#[test]
fn a_region_starting_past_the_available_audio_is_silent() {
    let mut editor = editor();
    let track = recording(&mut editor, 0, file(1));
    let id = editor.project().clips_on(track).next().unwrap().id;
    editor.trim_left(&[(id, BAR / 2)]).unwrap();
    let material = Fake::default().with_file(file(1), 37);
    let plan = audio(editor.project(), &material, track);
    assert_eq!(plan.clips[0].first_frame, 37);
}

#[test]
fn a_plain_split_through_a_flexed_tone_reuses_the_vocoder_run() {
    let mut rig = Rig::new("Anna");
    let path = rig.folder().join("Tone.wav");
    let samples: Vec<_> = (0..8 * 48_000).map(|i| (i as f32 * 0.03).sin()).collect();
    write_wav(&path, &samples, SAMPLE_RATE, 1, Format::Float32).unwrap();
    rig.import_audio(&path, None, 0).unwrap();
    rig.until("import", |s| s.project().clips().next().is_some());
    let clip = rig.project().clips().next().unwrap().clone();
    rig.edit(|e| {
        e.set_track_flex(clip.track, Some(FlexMode::Polyphonic))?;
        e.trim_left(&[(clip.id, BAR)])?;
        e.trim_right(&[(clip.id, 3 * BAR)])?;
        e.flex(clip.id, &[FlexPoint::new(180_000, 190_000)], "Move")?;
        e.set_bpm(Bpm::new(90.).unwrap())
    })
    .unwrap();
    let plan = |s: &crate::Session| audio(s.project(), &s.sounds, clip.track);
    rig.until("stretch", |s| plan(s).clips[0].first_frame == 16_000);
    let before = plan(&rig);
    assert_eq!(before.clips[0].samples.len(), 2 * 288_000);
    rig.edit(|e| e.split_clips(&[clip.id], 2 * BAR)).unwrap();
    rig.tick();
    let after = plan(&rig);
    assert_eq!(after.clips.len(), 1);
    let pass = &after.clips[0];
    assert!(Arc::ptr_eq(&before.clips[0].samples, &pass.samples));
    assert_eq!(pass.first_frame, before.clips[0].first_frame);
    // No discontinuity where either trim or the split falls.
    for i in [16_000, 144_000, 272_000] {
        let around = &pass.samples[2 * (i - 300)..2 * (i + 300)];
        assert!(
            around
                .windows(3)
                .step_by(2)
                .all(|x| (x[2] - x[0]).abs() < 0.08)
        );
    }
}

#[test]
fn renaming_a_take_reuses_the_plan_of_a_large_comp() {
    let mut e = editor();
    let track = e.add_track(TrackKind::Audio, "Voice", None).unwrap();
    let takes = (0..200).map(|index| moss_project_model::NewTake {
        start: 0,
        end: BAR,
        frame: (index * FRAMES_PER_BAR) as f64,
    });
    let new = moss_project_model::NewTakes {
        file: file(1),
        frames: 200 * FRAMES_PER_BAR,
        bpm: e.project().bpm(),
        takes: takes.collect(),
    };
    let id = e.record_takes(track, &new, "Voice").unwrap()[0];
    let folder = e.project().takes_of(e.project().clip(id).unwrap()).unwrap();
    let first = folder.takes[0].id;
    let strokes = (0..500)
        .map(|i| moss_project_model::Stroke {
            start: i * BAR / 500,
            end: (i + 1) * BAR / 500,
            take: Some(folder.takes[i as usize % 200].id),
        })
        .collect::<Vec<_>>();
    e.comp(id, &strokes).unwrap();
    let mut planner = Planner::default();
    let material = Fake::default().with_file(file(1), 1);
    let before = plan(&mut planner, &e, &material);
    assert_eq!(before.tracks[0].clips.len(), 500);
    e.take_dirty();
    e.rename_take(moss_project_model::Choice::Take(first), "Warm up")
        .unwrap();
    planner.forget(&e.take_dirty(), &[], &[]);
    let after = plan(&mut planner, &e, &material);
    assert!(Arc::ptr_eq(&before.tracks[0].clips, &after.tracks[0].clips));
}

// ---- the mixer -------------------------------------------------------------

/// A voice that goes to a bus and sends to a reverb, next to a guitar.
struct Desk {
    editor: Editor,
    voice: TrackId,
    guitar: TrackId,
    choir: TrackId,
    reverb: TrackId,
    send: moss_project_model::SendId,
}

fn desk() -> Desk {
    let mut editor = editor();
    let mut add = |name| editor.add_track(TrackKind::Audio, name, None).unwrap();
    let (voice, guitar) = (add("Voice"), add("Guitar"));
    let choir = editor.group_into_bus(&[voice], "Choir").unwrap();
    let (send, reverb) = editor.add_send_to_new_bus(voice, "Reverb").unwrap();
    editor.set_send_level(send, -6.0).unwrap();
    Desk {
        editor,
        voice,
        guitar,
        choir,
        reverb,
        send,
    }
}

impl Desk {
    fn plan(&self, mix: &mut Mix) -> Plan {
        mix.update_solo(self.editor.project());
        let fake = Fake::default();
        Planner::default().plan(self.editor.project(), &fake, mix, None, false)
    }

    /// Where something is heard of while these are soloed: the ways that are open,
    /// and whether the first strip is silent.
    fn ways(&self, soloed: &[TrackId]) -> Vec<(&'static str, &'static str)> {
        let mut mix = Mix {
            soloed: soloed.iter().copied().collect(),
            ..Mix::default()
        };
        let plan = self.plan(&mut mix);
        let name = |key| {
            let named = [
                (self.voice, "voice"),
                (self.guitar, "guitar"),
                (self.choir, "choir"),
                (self.reverb, "reverb"),
                (TrackId::OUTPUT, "out"),
            ];
            named.iter().find(|(id, _)| key_of(*id) == key).unwrap().1
        };
        let mut ways = Vec::new();
        for track in &plan.tracks {
            let output = track.output.filter(|_| !track.output_is_off);
            let sends = track.sends.iter().filter(|send| !send.is_off);
            let to: Vec<_> = output
                .into_iter()
                .chain(sends.map(|send| send.to))
                .collect();
            assert!(!track.muted || to.is_empty(), "{}", name(track.key));
            ways.extend(to.into_iter().map(|to| (name(track.key), name(to))));
        }
        ways.sort();
        ways
    }
}

fn strip(plan: &Plan, id: TrackId) -> &PlanTrack {
    plan.tracks.iter().find(|t| t.key == key_of(id)).unwrap()
}

#[test]
fn the_plan_has_all_strips_and_the_ways_between_them() {
    let mut desk = desk();
    let plan = desk.plan(&mut Mix::default());
    assert_eq!(plan.tracks.len(), 5);
    let voice = strip(&plan, desk.voice);
    assert_eq!(voice.output, Some(key_of(desk.choir)));
    assert_eq!(voice.sends[0].to, key_of(desk.reverb));
    assert_eq!(voice.sends[0].gain, gain_of(-6.0));
    assert_eq!(strip(&plan, TrackId::OUTPUT).output, None);

    let send = desk.send;
    desk.editor.bypass_send(send, true).unwrap();
    let plan = desk.plan(&mut Mix::default());
    assert!(strip(&plan, desk.voice).sends[0].is_off);
    desk.editor
        .delete_tracks(&[desk.choir, desk.reverb])
        .unwrap();
    let plan = desk.plan(&mut Mix::default());
    let voice = strip(&plan, desk.voice);
    assert_eq!(voice.output, Some(key_of(TrackId::OUTPUT)));
    assert!(voice.sends.is_empty());
}

#[test]
fn a_solo_takes_its_ways_along_and_nothing_else() {
    let desk = desk();
    let everything = [
        ("choir", "out"),
        ("guitar", "out"),
        ("reverb", "out"),
        ("voice", "choir"),
        ("voice", "reverb"),
    ];
    assert_eq!(desk.ways(&[]), everything);
    let without_guitar = [everything[0], everything[2], everything[3], everything[4]];
    assert_eq!(desk.ways(&[desk.voice]), without_guitar);
    assert_eq!(desk.ways(&[desk.reverb]), [everything[2], everything[4]]);
    assert_eq!(desk.ways(&[desk.choir]), [everything[0], everything[3]]);
    assert_eq!(desk.ways(&[desk.guitar]), [everything[1]]);
    assert_eq!(desk.ways(&[TrackId::OUTPUT]), everything);
    assert_eq!(desk.ways(&[desk.guitar, desk.voice]), everything);
}

#[test]
fn a_hand_counts_more_than_a_curve_and_a_curve_more_than_the_fader() {
    let mut desk = desk();
    let voice = desk.voice;
    let (volume, level) = (Automated::Volume(voice), Automated::Level(desk.send));
    let (mute, pan) = (Automated::Mute(voice), Automated::Pan(voice));
    desk.editor.mute_tracks(&[voice], true).unwrap();
    for of in [volume, level, mute, pan] {
        desk.editor.add_points(of, &[(0, 0.0), (BAR, 1.0)]).unwrap();
    }
    let mut mix = Mix::default();
    let plan = desk.plan(&mut mix);
    let track = strip(&plan, voice);
    let curve = |of| desk.editor.project().curve(of).cloned();
    assert_eq!(track.automation.volume, curve(volume));
    assert_eq!(track.automation.pan, curve(pan));
    assert_eq!(track.automation.mute, curve(mute));
    assert!(!track.muted, "the curve says when");
    assert_eq!(track.sends[0].curve, curve(level));

    mix.held = [(volume, -10.0), (level, -20.0), (mute, 1.0), (pan, 0.5)].into();
    let plan = desk.plan(&mut mix);
    let track = strip(&plan, voice);
    assert_eq!(track.automation, PlanAutomation::default());
    assert_eq!(
        (track.gain, track.pan, track.muted),
        (gain_of(-10.0), 0.5, true)
    );
    let send = &track.sends[0];
    assert_eq!((send.gain, &send.curve), (gain_of(-20.0), &None));

    desk.editor.ignore_automation(&[voice], true).unwrap();
    let plan = desk.plan(&mut Mix::default());
    let track = strip(&plan, voice);
    assert_eq!(track.automation, PlanAutomation::default());
    assert!(track.muted, "and here the switch");
}

#[test]
fn the_mixer_goes_on_during_a_recording_while_the_song_stands_still() {
    let mut desk = desk();
    let mut planner = Planner::default();
    let (mut mix, fake) = (Mix::default(), Fake::default());
    planner.plan(desk.editor.project(), &fake, &mix, None, false);
    // Somebody else goes on with the mix.
    let new = desk
        .editor
        .add_track(TrackKind::Audio, "New", None)
        .unwrap();
    let delay = desk.editor.group_into_bus(&[desk.guitar], "Delay").unwrap();
    let choir = desk.choir;
    desk.editor.delete_tracks(&[desk.voice, choir]).unwrap();
    mix.update_solo(desk.editor.project());
    let plan = planner.plan(desk.editor.project(), &fake, &mix, None, true);
    let has = |id| plan.tracks.iter().any(|track| track.key == key_of(id));
    assert!(!has(new) && !has(choir) && has(delay));
    assert!(strip(&plan, desk.voice).muted);
    assert_eq!(strip(&plan, desk.guitar).output, Some(key_of(delay)));
}

#[test]
fn curves_of_knobs_go_to_where_the_effect_is() {
    let mut desk = desk();
    let eq = crate::effects::device_of(moss_effects::Effect::Eq);
    let slot = desk.editor.add_slot(desk.voice, eq, None, None).unwrap();
    let knobs = [201, 102].map(|id| Automated::Knob(slot, id));
    for of in knobs {
        desk.editor.add_points(of, &[(0, 0.5)]).unwrap();
    }
    let mut fake = Fake::default();
    let parameters = |fake: &Fake| -> Vec<_> {
        let mix = Mix::default();
        let plan = Planner::default().plan(desk.editor.project(), fake, &mix, None, false);
        let found = &strip(&plan, desk.voice).automation.parameters;
        found.iter().map(|it| (it.slot, it.parameter)).collect()
    };
    assert!(parameters(&fake).is_empty(), "it does not run yet");
    fake.places.insert(slot, 3);
    assert_eq!(parameters(&fake), [(3, 102), (3, 201)]);
}

#[test]
fn a_partial_multi_output_download_keeps_the_previous_complete_version() {
    let mut e = editor();
    let (track, clip) = notes(&mut e);
    let frames = 100 + 3 * FRAMES_PER_BAR;
    let old = publish(&mut e, track, &clip);
    let slot = e.project().instrument(track).unwrap().id;
    e.set_output_names(slot, &["Main".into(), "Room".into()])
        .unwrap();
    e.add_output_bus(track).unwrap();
    let mut material = Fake::default().with_file(old, frames);
    let heard = |e: &Editor, m: &Fake| {
        let played = plan(&mut Planner::default(), e, m);
        played
            .tracks
            .iter()
            .map(|t| {
                t.clips.first().map(|c| {
                    assert_eq!((c.first_frame, c.gain), (100, 2.));
                    *m.files
                        .iter()
                        .find(|(_, d)| Arc::ptr_eq(d, &c.samples))
                        .unwrap()
                        .0
                })
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(heard(&e, &material), [Some(old), None]);
    for n in [2, 4] {
        let p = e.project();
        let next = NewVersion {
            is_cut: false,
            source: clip.source,
            slots: vec![slot],
            recipe: p.recipe(clip.source, track).unwrap(),
            file: file(n),
            gain: 2.,
            bpm: p.bpm(),
            beat_zero: 100,
            frames,
            length: 2 * BAR,
        };
        let tempo = p.tempo().clone();
        e.publish_outputs(next, &tempo, &[(1, file(n + 1))])
            .unwrap();
        material.add(file(n), frames);
        let previous = if n == 2 {
            [Some(old), None]
        } else {
            [Some(file(2)), Some(file(3))]
        };
        assert_eq!(heard(&e, &material), previous);
        material.add(file(n + 1), frames);
        assert_eq!(heard(&e, &material), [Some(file(n)), Some(file(n + 1))]);
    }
    e.set_bpm(Bpm::new(90.).unwrap()).unwrap();
    let mut planner = Planner::default();
    plan(&mut planner, &e, &material);
    let needs = planner.needs(0);
    assert_eq!(needs.len(), 2);
    assert_eq!(needs[0].shape.speed, needs[1].shape.speed);
    assert_ne!(needs[0].shape.speed, 1.);
}

#[test]
fn a_tempo_change_after_the_music_keeps_the_live_instrument() {
    let mut e = editor();
    let (track, clip) = notes(&mut e);
    let file = publish(&mut e, track, &clip);
    let mut material = Fake::default().with_file(file, 100 + 3 * FRAMES_PER_BAR);
    material.live.insert(track);
    material.here.insert(file);
    e.add_points(Automated::Tempo, &[(40 * BAR, 121.)]).unwrap();
    let played = plan(&mut Planner::for_bounce(), &e, &material);
    assert!(played.tracks[0].clips.is_empty());
    assert_eq!(played.tracks[0].notes.len(), 1);

    // Only a region that goes through the change comes from its file.
    let target = ClipTarget {
        clip: clip.id,
        track,
        start: 38 * BAR + BAR / 2,
    };
    let late = e.copy_clips(&[target], false).unwrap()[0];
    let late = e.project().clip(late).unwrap().clone();
    let job = e
        .project()
        .render_jobs_at(&late, late.start)
        .next()
        .unwrap();
    let version = NewVersion {
        is_cut: false,
        source: job.source,
        slots: job.slots,
        recipe: job.recipe,
        file: self::file(2),
        gain: 1.,
        bpm: e.project().bpm(),
        beat_zero: 0,
        frames: 3 * FRAMES_PER_BAR,
        length: job.length,
    };
    e.publish_outputs(version, &job.tempo, &[]).unwrap();
    material.add(self::file(2), 3 * FRAMES_PER_BAR);
    material.here.insert(self::file(2));
    let played = plan(&mut Planner::for_bounce(), &e, &material);
    let clips: Vec<_> = played.tracks[0].clips.iter().map(|c| c.start).collect();
    assert_eq!(clips, [late.start]);
    let notes: Vec<_> = played.tracks[0].notes.iter().map(|n| n.start).collect();
    assert_eq!(notes, [2 * BAR]);

    // An effect behind it that hears notes would not get those of a file.
    material.note_effects.insert(track);
    let played = plan(&mut Planner::for_bounce(), &e, &material);
    assert!(played.tracks[0].clips.is_empty());
    assert_eq!(played.tracks[0].notes.len(), 2);
}

#[test]
fn a_print_has_the_notes_if_its_owner_hears_them_with_the_effect() {
    // With and without a detector, the clock of the print is another one.
    for has_side_chain in [false, true] {
        let mut e = editor();
        let (track, clip) = notes(&mut e);
        let instrument = e.project().instrument(track).unwrap().id;
        // A knob that moves, or the detector, keeps the effect out of the first file.
        let eq = crate::effects::device_of(moss_effects::Effect::Eq);
        let eq = e.add_slot(track, eq, None, None).unwrap();
        let effect = Device::Plugin(support::effect());
        let effect = e.add_slot(track, effect, None, None).unwrap();
        if has_side_chain {
            let voice = e.add_track(TrackKind::Audio, "", None).unwrap();
            e.set_side_chain(&[effect], Some(voice)).unwrap();
        } else {
            e.add_points(Automated::Knob(eq, 201), &[(0, 0.5)]).unwrap();
        }
        let file = publish(&mut e, track, &clip);
        let material = Fake::default().with_file(file, 100 + 3 * FRAMES_PER_BAR);
        let print = |e: &Editor| {
            let jobs = (e.project()).print_jobs(e.me(), |_| true, |_| true, |_, _| false);
            let [job] = &jobs[..] else {
                panic!("one print, not {}", jobs.len())
            };
            let print = PrintPlan::new(e.project(), &material, job).unwrap();
            let strips = print.plan.tracks.iter();
            let mut strips = strips.filter(|strip| strip.key == key_of(track));
            strips.next().unwrap().clone()
        };
        let mine = print(&e);
        assert_eq!(mine.clips.len(), 1);
        // The region starts in the second bar, and its note one bar later.
        let bar = if has_side_chain { 2 * BAR } else { BAR };
        let starts: Vec<_> = mine.notes.iter().map(|note| note.start).collect();
        assert!(mine.is_instrument);
        assert_eq!(starts, [bar]);

        let ben = Person {
            id: PersonId::from_raw(2),
            name: "Ben".into(),
            colour: None,
        };
        e.introduce(&ben).unwrap();
        e.hand_over_slot(instrument, ben.id).unwrap();
        // Now I hear a file of it myself.
        let theirs = print(&e);
        assert_eq!(theirs.clips.len(), 1);
        assert!(!theirs.is_instrument && theirs.notes.is_empty());
    }
}

/// Regions often follow each other without a gap. A file has only what steers the effect up to the
/// end of its region, so a later region makes it neither outdated nor wait.
#[test]
fn what_steers_only_from_the_end_on_is_not_in_a_print() {
    for (number, has_plugin) in [(0, false), (0, true), (3, false), (3, true)] {
        let mut e = editor();
        let [lead, kick] = [number, 0].map(|number| {
            let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
            let name = "Synth".to_owned();
            let device = Device::Instrument { number, name };
            e.add_slot(track, device, None, None).unwrap();
            track
        });
        let [_, _, next] = [(lead, 0), (kick, 0), (kick, BAR)].map(|(track, start)| {
            let clip = e.add_midi_clip(track, start, BAR, "").unwrap();
            let clip = e.project().clip(clip).unwrap().clone();
            add_note(&mut e, &clip, 60);
            clip
        });
        let effect = || Device::Plugin(support::effect());
        let gate = e.add_slot(lead, effect(), None, None).unwrap();
        e.set_side_chain(&[gate], Some(kick)).unwrap();
        let what = format!("{number}, {has_plugin}");
        let job = |e: &Editor| {
            let jobs = (e.project()).print_jobs(e.me(), |_| true, |_| true, |_, _| false);
            let [job] = &jobs[..] else {
                panic!("one print, not {}: {what}", jobs.len())
            };
            job.clone()
        };
        let material = Fake::default().with_file(file(1), FRAMES_PER_BAR);
        if has_plugin {
            // Both regions of the kick have one file, and then the plug-in is Ben's.
            let slot = e.add_slot(kick, effect(), None, None).unwrap();
            let print = NewPrint {
                job: job(&e),
                file: file(1),
                gain: 1.0,
                bpm: Bpm::default(),
                frames: FRAMES_PER_BAR,
            };
            e.publish_print(&print).unwrap();
            let ben = Person {
                id: PersonId::from_raw(2),
                name: "Ben".into(),
                colour: None,
            };
            e.introduce(&ben).unwrap();
            e.hand_over_slot(slot, ben.id).unwrap();
        }
        let print = |e: &Editor| {
            let job = job(e);
            let print = PrintPlan::new(e.project(), &material, &job).unwrap();
            let strips = print.plan.tracks.iter();
            let played: Vec<_> = strips.map(|t| (t.notes.clone(), t.clips.len())).collect();
            (job.recipe, played)
        };
        let before = print(&e);
        // Ben makes no file of this before he is back.
        add_note(&mut e, &next, 64);
        let after = print(&e);
        assert_eq!(after.1, before.1, "{what}");
        assert_eq!(after.0, before.0, "{what}");
    }
}

#[test]
fn a_print_plan_ends_where_its_curves_stop() {
    use moss_project_model::{PRINT_RINGS_ON, PassageSound};

    let ben = Person {
        id: PersonId::from_raw(2),
        name: "Ben".into(),
        colour: None,
    };
    for has_side_chain in [false, true] {
        for (bpm, changes) in [
            (120., vec![]),
            (90., vec![]),
            (120., vec![(2 * BAR, 90.)]),
            (120., vec![(3 * BAR, 240.)]),
        ] {
            for source in ["live", "print", "version"] {
                let mut e = editor();
                e.introduce(&ben).unwrap();
                let mut material = Fake::default();
                let track = if source == "version" {
                    let (track, clip) = notes(&mut e);
                    let instrument = e.project().instrument(track).unwrap().id;
                    publish(&mut e, track, &clip);
                    e.hand_over_slot(instrument, ben.id).unwrap();
                    track
                } else {
                    let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
                    let synth = Device::Instrument {
                        number: 0,
                        name: "Synth".into(),
                    };
                    e.add_slot(track, synth, None, None).unwrap();
                    let id = e.add_midi_clip(track, BAR, 2 * BAR, "").unwrap();
                    let clip = e.project().clip(id).unwrap().clone();
                    add_note(&mut e, &clip, 60);
                    track
                };
                e.set_bpm(Bpm::new(bpm).unwrap()).unwrap();
                if !changes.is_empty() {
                    e.add_points(Automated::Tempo, &changes).unwrap();
                }
                let plugin = || Device::Plugin(support::effect());
                let next_job = |e: &Editor| {
                    (e.project())
                        .print_jobs(e.me(), |_| true, |_| false, |_, _| false)
                        .into_iter()
                        .find(|job| job.passage.track == track)
                        .unwrap()
                };
                if source == "print" {
                    let first = e.add_slot(track, plugin(), None, None).unwrap();
                    e.hand_over_slot(first, ben.id).unwrap();
                    let job = next_job(&e);
                    let frames = 4 * FRAMES_PER_BAR;
                    e.publish_print(&NewPrint {
                        job,
                        file: file(2),
                        gain: 1.,
                        bpm: Bpm::default(),
                        frames,
                    })
                    .unwrap();
                    material.add(file(2), frames);
                }
                let gate = e.add_slot(track, plugin(), None, None).unwrap();
                if has_side_chain {
                    // This version keeps going after the receiving print stops.
                    let (kick, clip) = notes(&mut e);
                    let kick_file = publish_as(&mut e, kick, &clip, file(3));
                    material.add(kick_file, 100 + 3 * FRAMES_PER_BAR);
                    e.set_side_chain(&[gate], Some(kick)).unwrap();
                }
                let job = next_job(&e);
                let p = e.project();
                let passage = &job.passage;
                assert_eq!((passage.start, passage.end), (BAR, 3 * BAR));
                if let PassageSound::Notes { version, zero, .. } = passage.sound {
                    let version = p.version(version).unwrap();
                    let (speed, map) = p.version_stretch(version, zero);
                    let end = version.frames as f64;
                    let end = map.as_ref().map_or(end, |map| map.output_frame(end));
                    let samples = Samples {
                        data: vec![0.; 2 * (end / speed).round() as usize].into(),
                        map,
                        start: 0,
                        speed,
                    };
                    material.stretched.insert(version.file, samples);
                }
                let print = PrintPlan::new(p, &material, &job).unwrap();
                let input = job.input.and_then(|id| p.print(id));
                let until = p.print_until(passage, &job.segment, input);
                assert_eq!(
                    print.range.end - print.range.start,
                    until.range - passage.start,
                    "{source}, {changes:?}, {has_side_chain}"
                );
                // 50 ms behind whatever ends last on this strip. What steers may ring on for longer.
                let mut tracks = print.plan.tracks.iter();
                let strip = tracks.find(|t| t.key == key_of(track)).unwrap();
                assert_eq!(strip.clips.len(), usize::from(source != "live"));
                let end = print.range.start + passage.end - passage.start;
                let end = strip
                    .clips
                    .iter()
                    .map(|clip| clip.end)
                    .fold(end, Ticks::max);
                let moment = print.plan.tempo.after_frames(end, PRINT_RINGS_ON);
                let expected = end + moment.ceil() as Ticks;
                assert!(
                    print.range.end.abs_diff(expected) <= 1,
                    "{source}, {changes:?}, {has_side_chain}"
                );
            }
        }
    }
}

#[test]
fn a_later_tempo_leaves_the_input_release_of_a_side_chain_print_in_place() {
    let mut e = editor();
    e.set_bpm(Bpm::new(95.).unwrap()).unwrap();
    let (track, clip) = notes(&mut e);
    let key = e.add_track(TrackKind::Audio, "", None).unwrap();
    let gate = e
        .add_slot(track, Device::Plugin(support::effect()), None, None)
        .unwrap();
    e.set_side_chain(&[gate], Some(key)).unwrap();
    let file = publish(&mut e, track, &clip);
    let material = Fake::default().with_file(file, 100 + 3 * FRAMES_PER_BAR);
    let plan = |e: &Editor| {
        let project = e.project();
        let job = project
            .print_jobs(e.me(), |_| true, |_| true, |_, _| false)
            .remove(0);
        let print = PrintPlan::new(project, &material, &job).unwrap();
        (job.recipe, print.range, print.plan.tempo)
    };
    let before = plan(&e);
    e.add_tempo_point(25 * BAR, Bpm::new(90.)).unwrap();
    assert_eq!(plan(&e), before);
}

/// Anna's plug-in is behind a Reverb whose Freeze goes on. What counts for the print has to be in
/// the plan: see `held_prints.rs` of the model.
#[test]
fn a_print_plan_goes_on_for_thirty_seconds_during_a_hold() {
    use moss_audio_engine::Tail;
    use moss_project_model::{BuiltIn, TimeSignature};

    let second = BAR / 2;
    let synth = |e: &mut Editor, start| {
        let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
        let device = Device::Instrument {
            number: 0,
            name: "Synth".into(),
        };
        e.add_slot(track, device, None, None).unwrap();
        for start in start {
            let id = e.add_midi_clip(track, start, BAR, "").unwrap();
            let clip = e.project().clip(id).unwrap().clone();
            add_note(e, &clip, 60);
        }
        track
    };
    for (is_on, is_steered) in [(false, false), (true, false), (false, true), (true, true)] {
        let what = format!("held {is_on}, steered {is_steered}");
        let mut e = editor();
        let lead = synth(&mut e, vec![0]);
        let reverb = Device::BuiltIn(BuiltIn {
            effect: 3,
            name: "Reverb".into(),
        });
        let reverb = e.add_slot(lead, reverb, None, None).unwrap();
        let points = [(0, 0.), (BAR / 2, f64::from(u8::from(is_on)))];
        e.add_points(Automated::Knob(reverb, 20), &points).unwrap();
        let gate = Device::Plugin(support::effect());
        let gate = e.add_slot(lead, gate, None, None).unwrap();
        let later = [10, 20].map(|seconds| BAR + seconds * second);
        // The last one is behind the 30 s.
        let kick = synth(&mut e, vec![0, later[1], BAR + 40 * second]);
        if is_steered {
            e.set_side_chain(&[gate], Some(kick)).unwrap();
        }
        let slower = [(0, 120.), (later[0], 90.)];
        e.add_points(Automated::Tempo, &slower).unwrap();
        e.set_signature(later[0], TimeSignature::new(3, 4)).unwrap();
        let outside = BAR + 40 * second;
        e.add_tempo_point(outside, Bpm::new(150.)).unwrap();
        e.set_signature(outside, TimeSignature::new(5, 4)).unwrap();

        let p = e.project();
        let jobs = p.print_jobs(e.me(), |_| true, |_| true, |_, _| false);
        let [job] = &jobs[..] else {
            panic!("one job, {what}")
        };
        let PrintPlan { plan, range, tail } = PrintPlan::new(p, &Fake::default(), job).unwrap();
        let until = p.print_until(&job.passage, &job.segment, None);
        assert_eq!(until.is_held(), is_on, "{what}");
        assert_eq!(range, 0..until.range, "{what}");
        let goes_on = matches!(tail, Tail::Playing { may_return: true });
        assert_eq!(goes_on, is_on, "{what}");
        // With a side chain, the clock goes on even while sound dies away.
        let has_clock = is_on || is_steered;
        assert_eq!(plan.tempo.constant().is_none(), has_clock, "{what}");
        assert_eq!(plan.bars.signatures().count() > 1, has_clock, "{what}");
        assert_eq!(
            plan.tempo.bpm_at(outside as f64).get(),
            if has_clock { 90. } else { 120. },
            "{what}"
        );
        assert_eq!(plan.bars.signature_at(outside), None, "{what}");
        let strip = plan.tracks.iter().find(|strip| strip.key == key_of(kick));
        let starts = strip.map(|strip| strip.notes.iter().map(|note| note.start).collect());
        let heard = match is_on {
            true => vec![0, later[1]],
            false => vec![0],
        };
        assert_eq!(starts, is_steered.then_some(heard), "{what}");
    }
}

/// Without one of them there is no plan, so the print would never be made.
#[test]
fn a_held_print_needs_the_files_that_its_side_chain_plays_behind_the_end() {
    for is_on in [false, true] {
        let mut e = editor();
        let mut audio = |files: &[(u8, Ticks)]| {
            let track = e.add_track(TrackKind::Audio, "", None).unwrap();
            for (number, start) in files {
                let recording = NewRecording {
                    file: file(*number),
                    frames: FRAMES_PER_BAR,
                    beat_zero: 0,
                    bpm: Some(Bpm::default()),
                    follow_tempo: false,
                };
                e.add_recording(track, recording, *start, 0, "").unwrap();
            }
            track
        };
        // The last one is behind the 30 s.
        let kick = audio(&[(2, 0), (3, 10 * BAR), (4, 20 * BAR)]);
        let lead = audio(&[(1, 0)]);
        let reverb = crate::effects::device_of(moss_effects::Effect::Reverb);
        let reverb = e.add_slot(lead, reverb, None, None).unwrap();
        let points = [(0, 0.), (BAR / 2, f64::from(u8::from(is_on)))];
        e.add_points(Automated::Knob(reverb, 20), &points).unwrap();
        let gate = Device::Plugin(support::effect());
        let gate = e.add_slot(lead, gate, None, None).unwrap();
        e.set_side_chain(&[gate], Some(kick)).unwrap();

        let p = e.project();
        let job = p
            .print_jobs(e.me(), |_| true, |_| true, |_, _| false)
            .remove(0);
        let needs: HashSet<_> = PrintPlan::needs(p, &job).iter().map(|it| it.file).collect();
        let files: &[u8] = if is_on { &[1, 2, 3] } else { &[1, 2] };
        let files = files.iter().map(|number| file(*number)).collect();
        assert_eq!(needs, files, "held {is_on}");
    }
}

#[test]
fn a_synth_plays_its_older_print_after_a_change_behind_the_end() {
    let mut e = editor();
    let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
    let synth = Device::Instrument {
        number: 0,
        name: "Synth".into(),
    };
    let slot = e.add_slot(track, synth, None, None).unwrap();
    let id = e.add_midi_clip(track, 0, BAR, "").unwrap();
    let clip = e.project().clip(id).unwrap().clone();
    add_note(&mut e, &clip, 60);
    e.add_slot(track, Device::Plugin(support::effect()), None, None)
        .unwrap();
    let of = Automated::Knob(slot, 2014);
    e.add_points(of, &[(0, 0.7), (BAR + BAR / 160, 0.7)])
        .unwrap();
    let job = e
        .project()
        .print_jobs(e.me(), |_| true, |_| true, |_, _| false)
        .pop()
        .unwrap();
    let frames = FRAMES_PER_BAR + 2_400;
    e.publish_print(&NewPrint {
        job,
        file: file(1),
        gain: 1.,
        bpm: Bpm::default(),
        frames,
    })
    .unwrap();
    e.add_points(of, &[(BAR + BAR / 80, 0.)]).unwrap();

    let mut material = Fake::default().with_file(file(1), frames);
    material.live.insert(track);
    material.places.insert(slot, 0);
    let p = e.project();
    let mut planner = Planner::default();
    let played = plan(&mut planner, &e, &material);
    assert_eq!(
        region_sound(p, &material, &clip, planner.behind(&clip)),
        RegionSound::Older
    );
    let strip = played
        .tracks
        .iter()
        .find(|strip| strip.key == key_of(track))
        .unwrap();
    assert!(strip.notes.is_empty());
    assert_eq!(strip.clips.len(), 1);
    assert!(Arc::ptr_eq(
        &strip.clips[0].samples,
        &material.files[&file(1)]
    ));
}

/// A recording of one bar behind a plug-in that does not run here. `print` is what the computer of
/// its owner makes.
struct Behindhand {
    editor: Editor,
    track: TrackId,
    clip: ClipId,
    slot: SlotId,
}

impl Behindhand {
    fn new() -> Self {
        let mut editor = editor();
        let track = editor.add_track(TrackKind::Audio, "", None).unwrap();
        let recording = NewRecording {
            file: file(100),
            frames: FRAMES_PER_BAR,
            beat_zero: 0,
            bpm: Some(Bpm::default()),
            follow_tempo: false,
        };
        let clip = editor.add_recording(track, recording, 0, 0, "").unwrap();
        let effect = Device::Plugin(support::effect());
        let slot = editor.add_slot(track, effect, None, None).unwrap();
        let points = [(0, 0.7), (BAR + BAR / 160, 0.7)];
        (editor.add_points(Automated::Parameter(slot, 7), &points)).unwrap();
        Self {
            editor,
            track,
            clip,
            slot,
        }
    }

    /// Of the newest settings. The file has their number.
    fn print(&mut self, slot: SlotId, settings: u8) {
        let e = &mut self.editor;
        if e.project().slot(slot).unwrap().state != Some(file(settings)) {
            e.set_slot_state(slot, file(settings)).unwrap();
        }
        let owner = e.project().slot(slot).unwrap().owner.unwrap();
        let jobs = e
            .project()
            .print_jobs(owner, |_| true, |_| true, |_, _| false);
        let job = jobs
            .into_iter()
            .find(|it| it.segment.through.last() == Some(&slot));
        let print = NewPrint {
            job: job.unwrap(),
            file: file(settings),
            gain: 1.,
            bpm: Bpm::default(),
            frames: FRAMES_PER_BAR,
        };
        e.publish_print(&print).unwrap();
    }

    /// What was printed before has all settings of now, and another sound only behind the region.
    /// The same happens if the owner has a Moss in which one of its own effects sounds different.
    fn no_print_is_exact(&mut self) {
        let of = Automated::Parameter(self.slot, 7);
        self.editor.add_points(of, &[(BAR + BAR / 80, 0.)]).unwrap();
        let p = self.editor.project();
        let passage = &p.passages(self.track)[0];
        for segment in p.segments(self.track) {
            assert!(p.exact_print(passage, &segment).is_none());
            let with_settings_of_now = p.older_print(passage, &segment, |_| true, |_| true);
            assert!(with_settings_of_now.is_some());
        }
    }

    /// The files of the plug-in that play, those that are asked for, and what the region says.
    fn heard(&self, planner: &mut Planner, material: &Fake) -> (Vec<u8>, Vec<u8>, RegionSound) {
        let played = plan(planner, &self.editor, material);
        let track = &played.tracks[0];
        let clips = track.clips.iter();
        let clips = clips.chain(track.prints.iter().flat_map(|it| it.clips.iter()));
        let file_of = |clip: &PlanClip| {
            let found = (material.files.iter()).find(|(_, data)| Arc::ptr_eq(data, &clip.samples));
            found.unwrap().0.0[0]
        };
        let needs = planner.needs(0).into_iter().map(|need| need.file.0[0]);
        let mut needs: Vec<_> = needs.filter(|file| *file != 100).collect();
        needs.sort_unstable();
        let clip = self.editor.project().clip(self.clip).unwrap();
        let state = region_sound(self.editor.project(), material, clip, planner.behind(clip));
        (clips.map(file_of).collect(), needs, state)
    }
}

#[test]
fn a_newer_print_that_is_not_exact_is_loaded_and_then_played() {
    let mut song = Behindhand::new();
    song.print(song.slot, 1);
    song.print(song.slot, 2);
    song.no_print_is_exact();
    let mut material = Fake::default().with_file(file(1), FRAMES_PER_BAR);
    let mut planner = Planner::default();
    let older = RegionSound::Older;
    assert_eq!(
        song.heard(&mut planner, &material),
        (vec![1], vec![1, 2], older)
    );
    material.add(file(2), FRAMES_PER_BAR);
    planner.forget(&Dirty::default(), &[file(2)], &[]);
    // The old one is in memory for a while.
    assert_eq!(
        song.heard(&mut planner, &material),
        (vec![2], vec![2], older)
    );
}

#[test]
fn a_newest_print_that_never_arrives_leaves_the_older_one_playing() {
    let mut song = Behindhand::new();
    for settings in 1..=3 {
        song.print(song.slot, settings);
    }
    song.no_print_is_exact();
    // The second one is on the disk, and nobody has the third one.
    let mut material = Fake::default();
    material.here.insert(file(2));
    let mut planner = Planner::default();
    let (plays, needs, _) = song.heard(&mut planner, &material);
    assert_eq!((plays, needs), (vec![], vec![2, 3]));
    material.add(file(2), FRAMES_PER_BAR);
    material.damaged.insert(file(3));
    for _ in 0..3 {
        planner.forget(&Dirty::default(), &[file(2), file(3)], &[]);
        assert_eq!(
            song.heard(&mut planner, &material),
            (vec![2], vec![2, 3], RegionSound::Older)
        );
    }
}

/// The owner has undone the last settings, so the print of them is the wrong one, though it is
/// the newest. Then somebody has trimmed the region.
#[test]
fn a_print_with_the_settings_of_now_counts_more_than_a_newer_one() {
    let mut song = Behindhand::new();
    song.print(song.slot, 1);
    song.print(song.slot, 2);
    song.editor.set_slot_state(song.slot, file(1)).unwrap();
    song.editor.trim_right(&[(song.clip, BAR / 2)]).unwrap();
    let has = |files: &[u8]| {
        let files = files.iter().map(|number| file(*number));
        files.fold(Fake::default(), |it, file| {
            it.with_file(file, FRAMES_PER_BAR)
        })
    };
    let heard = |files: &[u8]| song.heard(&mut Planner::default(), &has(files));
    let older = RegionSound::Older;
    assert_eq!(heard(&[1]), (vec![1], vec![1], older));
    assert_eq!(heard(&[2]), (vec![2], vec![1, 2], older));
    assert_eq!(heard(&[1, 2]), (vec![1], vec![1], older));
}

/// Nobody makes the older print again after an undo, because it is there.
#[test]
fn an_undo_of_the_owner_brings_the_older_print_back() {
    let mut song = Behindhand::new();
    song.print(song.slot, 1);
    song.print(song.slot, 2);
    song.editor.set_slot_state(song.slot, file(1)).unwrap();
    song.no_print_is_exact();
    let mut material = Fake::default().with_file(file(2), FRAMES_PER_BAR);
    let mut planner = Planner::default();
    let older = RegionSound::Older;
    assert_eq!(
        song.heard(&mut planner, &material),
        (vec![2], vec![1, 2], older)
    );
    material.add(file(1), FRAMES_PER_BAR);
    planner.forget(&Dirty::default(), &[file(1)], &[]);
    for _ in 0..2 {
        assert_eq!(
            song.heard(&mut planner, &material),
            (vec![1], vec![1], older)
        );
        planner.forget(&Dirty::default(), &[file(1), file(2)], &[]);
    }
}

/// Two people have a plug-in on the track, and the last file of the second one is nowhere.
#[test]
fn the_newer_print_of_the_first_of_two_plugins_is_loaded_too() {
    let mut song = Behindhand::new();
    let effect = Device::Plugin(support::effect());
    let second = (song.editor)
        .add_slot(song.track, effect, None, None)
        .unwrap();
    song.editor.set_slot_state(second, file(3)).unwrap();
    let ben = PersonId::from_raw(2);
    song.editor.hand_over_slot(second, ben).unwrap();
    song.print(song.slot, 1);
    song.print(song.slot, 2);
    song.print(second, 3);
    song.no_print_is_exact();
    let mut material = Fake::default().with_file(file(1), FRAMES_PER_BAR);
    let mut planner = Planner::default();
    let without = RegionSound::WithoutEffects;
    assert_eq!(
        song.heard(&mut planner, &material),
        (vec![1], vec![1, 2, 3], without)
    );
    material.add(file(2), FRAMES_PER_BAR);
    planner.forget(&Dirty::default(), &[file(2)], &[]);
    assert_eq!(
        song.heard(&mut planner, &material),
        (vec![2], vec![2, 3], without)
    );
}

#[test]
fn a_punch_keeps_the_whole_file_at_every_place_it_enters_the_mix() {
    let mut e = editor();
    let voice = recording(&mut e, 0, file(1));
    let (keys, _) = notes(&mut e);
    let slot = e.project().instrument(keys).unwrap().id;
    e.set_output_names(slot, &["Main".into(), "Room".into()])
        .unwrap();
    let room = e.add_output_bus(keys).unwrap();
    let mut material = Fake::default().with_file(file(1), FRAMES_PER_BAR);
    material.places.insert(slot, 1);
    let mut planner = Planner::default();
    plan(&mut planner, &e, &material);
    // Give each entry the same region, spanning both ends of the punch.
    let clips = planner.tracks[&voice].clips[0].1.clone();
    for id in [voice, keys] {
        let track = planner.tracks.get_mut(&id).unwrap();
        track.clips = vec![(vec![], clips.clone()), (vec![slot], clips.clone())];
    }
    let outputs = &mut planner.tracks.get_mut(&keys).unwrap().outputs;
    outputs.insert(1, clips.clone());

    let range = Some((BAR / 4, BAR / 2));
    let mut play = |punch, silences| {
        let mix = Mix {
            recorded: [voice].into(),
            punch,
            ..Mix::default()
        };
        let take = Overlay {
            silences,
            ..Overlay::default()
        };
        let overlay = [(keys, take)].into();
        planner.plan(e.project(), &material, &mix, Some(&overlay), true)
    };
    for silences in [range, None] {
        let plan = play(range, silences);
        for id in [voice, keys, room] {
            let track = strip(&plan, id);
            assert!(!track.muted);
            assert_eq!(track.punch, if id == voice { range } else { silences });
            assert!(Arc::ptr_eq(&track.clips, &clips));
            if id != room {
                assert!(Arc::ptr_eq(&track.prints[0].clips, &clips));
            }
        }
        assert_eq!(strip(&plan, TrackId::OUTPUT).punch, None);
    }
    let plain = play(None, range);
    let voice = strip(&plain, voice);
    assert!(voice.muted && voice.clips.is_empty() && voice.prints.is_empty());
    assert!(plain.tracks.iter().all(|t| t.punch.is_none()));
    assert_eq!(strip(&plain, keys).prints[0].clips[0].end, BAR / 4);
    assert_eq!(strip(&plain, room).clips[0].end, BAR / 4);
}

#[test]
fn a_punch_in_the_middle_of_notes_sounds_like_the_finished_take() {
    use std::time::Duration;

    let mut rig = Rig::new("Keys");
    let (track, _) = rig.add_instrument("Keys");
    rig.select_track(Some(track));
    rig.set_overlapping_midi(moss_project_model::OverlappingMidi::TakeFolder);
    let (left, right) = (BAR / 4, BAR / 2);
    let old = [(0, 60), (left - BAR / 32, 61), (left, 62), (right, 63)];
    let notes = old.map(|(start, key)| NewNote {
        hold: Default::default(),
        start,
        length: BAR / 2,
        key,
        velocity: 100,
    });
    let bend = |at, value| NewControl::new(at, ControlKind::PitchBend, value);
    rig.edit(|e| {
        let clip = e.add_midi_clip(track, 0, BAR, "")?;
        let source = e.project().clip(clip).unwrap().source;
        e.add_notes(source, &notes)?;
        e.add_controls(
            source,
            &[bend(0, 0.5), bend(left, 0.75), bend(right + 1, 0.)],
        )
    })
    .unwrap();
    rig.set_punch(Some((left, right)), true).unwrap();
    rig.until("the instrument", |s| s.sounds.plays_live(track));

    let plan = |s: &crate::Session| {
        let mut plan = Planner::default().plan(
            s.project(),
            &s.sounds,
            &s.core.mix,
            s.overlay.as_ref(),
            false,
        );
        plan.tracks.remove(0)
    };
    rig.record().unwrap();
    let before = plan(&rig);
    rig.play_for(Duration::from_millis(2750));
    rig.play_live(crate::LiveEvent::NoteOn {
        key: 64,
        velocity: 100,
    });
    rig.play_for(Duration::from_millis(500));
    rig.stop();

    let after = plan(&rig);
    assert!(after.notes.iter().map(|n| n.key).eq([60, 61, 64, 63]));
    let outside = after
        .notes
        .iter()
        .filter(|n| n.start < left || n.start >= right);
    assert!(before.notes.iter().eq(outside));
    assert_eq!(before.controls, after.controls);
}

#[test]
fn a_new_take_silences_the_files_of_the_ones_before_it() {
    // The regions of a track can also come from files, for effects that do not run here.
    let clip = |start, end| PlanClip {
        start,
        end,
        samples: Arc::from([]),
        reversed: false,
        first_frame: 7,
        gain: 1.0,
        fade_in: Fade::over(5),
        fade_out: Fade::over(5),
    };
    let clips: Arc<[PlanClip]> =
        [clip(0, 40), clip(10, 200), clip(100, 120), clip(300, 400)].into();
    let mut overlay = Overlay {
        silences: Some((100, 300)),
        ..Overlay::default()
    };
    let left = overlay.outside(&clips);
    let left = left.iter().map(|c| (c.start, c.end, c.fade_out.frames));
    assert!(left.eq([(0, 40, 5), (10, 100, 0), (300, 400, 5)]));
    overlay.silences = None;
    assert!(Arc::ptr_eq(&overlay.outside(&clips), &clips));
}

pub(crate) fn live_track(
    project: &Project,
    track: TrackId,
    overlay: Option<&BTreeMap<TrackId, Overlay>>,
) -> PlanTrack {
    let mut material = Fake::default();
    material.live.insert(track);
    let mut planner = Planner::default();
    let mut plan = planner.plan(project, &material, &Mix::default(), overlay, false);
    plan.tracks.remove(0)
}
