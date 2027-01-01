use super::project_folder::Scratch;
use super::*;
use crate::{
    AudioFile, Bpm, Choice, FlexMode, FlexPoint, NewTake, NewTakes, Stroke, UndoScope, Zone,
};

fn only_file(e: &Editor) -> AudioFile {
    let mut files = e.audio_files();
    assert_eq!(files.len(), 1);
    files.remove(0)
}

fn passes(file: u8, count: u64) -> NewTakes {
    NewTakes {
        file: hash(file),
        frames: count * 96_000,
        bpm: Bpm::default(),
        takes: (0..count)
            .map(|i| NewTake {
                start: 0,
                end: BAR,
                frame: (i * 96_000) as f64,
            })
            .collect(),
    }
}

#[test]
fn five_passes_are_one_use_and_only_the_chosen_parts_are_heard() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record_takes(track, &passes(1, 5), "Lead").unwrap()[0];
    let file = only_file(&e);
    assert_eq!(file.name, "Lead");
    assert_eq!(file.frames, 480_000);
    assert_eq!(file.uses(), 1);
    assert_eq!(file.regions, [clip]);
    assert_eq!(file.heard.len(), 1);
    assert_eq!(file.heard[0], 384_000..480_000);

    let folder = e
        .project()
        .takes_of(e.project().clip(clip).unwrap())
        .unwrap();
    let stroke = Stroke {
        start: BAR / 2,
        end: BAR,
        take: Some(folder.takes[1].id),
    };
    e.comp(clip, &[stroke]).unwrap();
    assert_eq!(only_file(&e).heard, [144_000..192_000, 384_000..432_000]);
}

#[test]
fn two_regions_share_one_file_and_the_newest_name_survives_deletion() {
    let mut e = editor(0);
    let track = e.audio_track();
    let last = e
        .add_recording(track, two_bars(1), BAR, BAR, "End")
        .unwrap();
    let first = e.add_recording(track, two_bars(1), 0, 0, "Intro").unwrap();
    let file = only_file(&e);
    assert_eq!(file.regions, [first, last]);
    assert_eq!(file.uses(), 2);
    assert_eq!(file.name, "Intro");
    assert_eq!(file.heard.len(), 1);
    assert_eq!(file.heard[0], 0..192_000);

    e.delete_clips(&[first, last]).unwrap();
    let unused = only_file(&e);
    assert_eq!(unused.uses(), 0);
    assert!(unused.heard.is_empty());
    assert_eq!(unused.name, "Intro");
}

#[test]
fn undo_keeps_the_recording_and_redo_plays_it_again() {
    let mut e = editor(0);
    let track = e.audio_track();
    e.add_recording(track, two_bars(1), 0, 0, "Solo").unwrap();
    let file = only_file(&e);
    e.undo(UndoScope::Edits).unwrap();
    let unused = only_file(&e);
    assert_eq!(unused.name, "Solo");
    assert_eq!(unused.uses(), 0);
    assert!(unused.heard.is_empty());
    e.redo(UndoScope::Edits).unwrap();
    assert_eq!(only_file(&e), file);
}

#[test]
fn the_import_name_wins_over_the_region_and_its_take_even_after_deletion() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record_takes(track, &passes(2, 1), "Lead Vocal").unwrap()[0];
    e.name_recording_file(clip, "Verse.wav").unwrap();
    e.record_takes(track, &passes(1, 1), "Punch").unwrap();
    let files = e.audio_files();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].name, "Lead Vocal, Take 2");
    assert!(!files[0].imported);
    assert!(files[1].imported);
    assert_eq!(files[1].name, "Verse.wav");
    assert_eq!(files[1].regions, [clip]);
    assert!(files[1].heard.is_empty());
    e.delete_clips(&[clip]).unwrap();
    assert_eq!(e.audio_files()[0].name, "Lead Vocal, Take 2");
    assert_eq!(e.audio_files()[1].name, "Verse.wav");
    assert!(e.audio_files()[1].imported);
}

#[test]
fn a_take_that_is_deleted_or_undone_keeps_its_name() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record_takes(track, &passes(1, 1), "Lead Vocal").unwrap()[0];
    e.record_takes(track, &passes(2, 1), "Punch").unwrap();
    let name = |e: &Editor, file| {
        let files = e.audio_files();
        let row = files.iter().find(|row| row.file == hash(file)).unwrap();
        (row.name.clone(), row.uses())
    };
    let folder = e.project().takes_of(e.project().clip(clip).unwrap());
    let first = folder.unwrap().takes[0].id;
    e.delete_take(Choice::Take(first)).unwrap();
    assert_eq!(name(&e, 1), ("Lead Vocal, Take 1".into(), 0));
    e.undo(UndoScope::Edits).unwrap();
    e.rename_track(track, "Anna").unwrap();
    e.flatten_takes(&[clip]).unwrap();
    assert_eq!(name(&e, 1), ("Anna, Take 1".into(), 0));
    for _ in 0..2 {
        e.undo(UndoScope::Edits).unwrap();
    }
    // Without the second recording the region has no takes any more.
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(name(&e, 1), ("Lead Vocal".into(), 1));
    assert_eq!(name(&e, 2), ("Lead Vocal, Take 2".into(), 0));
    e.delete_clips(&[clip]).unwrap();
    assert_eq!(name(&e, 2), ("Lead Vocal, Take 2".into(), 0));
}

/// Flatten and Merge puts one new region in the place of the folder.
#[test]
fn the_files_of_a_merged_comp_keep_the_names_of_their_takes() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record_takes(track, &passes(1, 1), "Verse").unwrap()[0];
    e.record_takes(track, &passes(2, 1), "Punch").unwrap();
    let folder = e.project().takes_of(e.project().clip(clip).unwrap());
    let stroke = Stroke {
        start: 0,
        end: BAR / 2,
        take: Some(folder.unwrap().takes[0].id),
    };
    e.comp(clip, &[stroke]).unwrap();
    let rows = |e: &Editor| {
        let files = e.audio_files().into_iter();
        let rows = files.map(|row| format!("{}: {}", row.name, row.uses()));
        rows.collect::<Vec<_>>()
    };
    assert_eq!(rows(&e), ["Verse, Take 2: 1", "Verse, Take 1: 1"]);
    let new = crate::NewRecording {
        frames: 96_001,
        ..two_bars(3)
    };
    e.replace_with_recording(&[clip], new, BAR, "Verse")
        .unwrap();
    let merged = ["Verse: 1", "Verse, Take 2: 0", "Verse, Take 1: 0"];
    assert_eq!(rows(&e), merged);
    e.undo(UndoScope::Edits).unwrap();
    let undone = ["Verse: 0", "Verse, Take 2: 1", "Verse, Take 1: 1"];
    assert_eq!(rows(&e), undone);
    e.redo(UndoScope::Edits).unwrap();
    assert_eq!(rows(&e), merged);
}

#[test]
fn flattening_renaming_and_deleting_in_one_step_names_the_file_after_the_region() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record_takes(track, &passes(1, 1), "Verse").unwrap()[0];
    e.record_takes(track, &passes(2, 1), "Punch").unwrap();
    e.group("Flatten and Remove", |e| {
        let regions = e.flatten_takes(&[clip])?;
        assert_eq!(regions, [clip]);
        e.rename_clips(&regions, "Chorus")?;
        e.delete_clips(&regions)
    })
    .unwrap();
    let row = |e: &Editor| {
        e.audio_files()
            .into_iter()
            .find(|row| row.file == hash(2))
            .unwrap()
    };
    assert_eq!(row(&e).name, "Chorus");
    assert_eq!(row(&e).uses(), 0);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(row(&e).name, "Verse, Take 2");
    e.redo(UndoScope::Edits).unwrap();
    assert_eq!(row(&e).name, "Chorus");
}

/// After Flatten or Unpack, a region can get a name of its own before somebody deletes it.
#[test]
fn a_renamed_region_of_a_former_folder_names_its_file_after_it_is_deleted() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record_takes(track, &passes(1, 1), "Verse").unwrap()[0];
    e.record_takes(track, &passes(2, 1), "Punch").unwrap();
    let regions = e.unpack_takes(clip, false).unwrap();
    for (region, name) in regions.iter().zip(["High", "Low"]) {
        e.rename_clips(&[*region], name).unwrap();
    }
    let rows = |e: &Editor| {
        let files = e.audio_files().into_iter();
        let rows = files.map(|row| format!("{}: {}", row.name, row.uses()));
        rows.collect::<Vec<_>>()
    };
    assert_eq!(rows(&e), ["High: 1", "Low: 1"]);
    e.delete_clips(&regions[..1]).unwrap();
    assert_eq!(rows(&e), ["High: 0", "Low: 1"]);
    e.delete_clips(&regions[1..]).unwrap();
    assert_eq!(rows(&e), ["High: 0", "Low: 0"]);
}

#[test]
fn an_unnamed_region_uses_the_track_name_even_on_a_deleted_track() {
    let mut e = editor(0);
    let track = e.add_track(TrackKind::Audio, "Keys", None).unwrap();
    e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    assert_eq!(only_file(&e).name, "Keys");
    e.rename_track(track, "").unwrap();
    assert_eq!(only_file(&e).name, "Untitled");
    e.rename_track(track, "Piano").unwrap();
    e.delete_tracks(&[track]).unwrap();
    let file = only_file(&e);
    assert_eq!(file.name, "Piano");
    assert_eq!(file.uses(), 0);
    assert!(file.heard.is_empty());
}

#[test]
fn the_first_import_counts_even_if_it_arrives_last() {
    let mut band = Band::new(2);
    band.editors[0] = Editor::with_session(person(0), 7, Clock::fixed(900_000));
    for (e, name) in band.editors.iter_mut().zip(["First.wav", "Copy.wav"]) {
        let track = e.audio_track();
        let clip = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
        e.name_recording_file(clip, name).unwrap();
    }
    band.sync(1);
    band.sync_all();
    for e in &band.editors {
        let file = only_file(e);
        assert_eq!(file.author, person(0).id);
        assert_eq!(file.made.unix_ms(), 900_000);
        assert_eq!(file.name, "First.wav");
        assert_eq!(file.uses(), 2);
    }
}

#[test]
fn a_sample_belongs_to_who_added_it_and_stays_after_the_last_zone() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
    let sampler = Device::Instrument {
        number: 2,
        name: "Sampler".into(),
    };
    let slot = e.add_slot(track, sampler, None, None).unwrap();
    band.sync_all();
    let e = &mut band.editors[1];
    let a = e
        .add_named_zone(slot, Zone::new(hash(1), 100), "Hit.wav")
        .unwrap();
    let b = e.add_zone(slot, Zone::new(hash(1), 200)).unwrap();
    band.sync_all();
    let e = &mut band.editors[0];
    let file = only_file(e);
    assert_eq!(file.author, person(1).id);
    assert_eq!(file.made.unix_ms(), 1_000_000);
    assert_eq!(file.frames, 200);
    assert_eq!(file.zones, [a, b]);
    assert_eq!(file.uses(), 2);
    e.remove_zone(a).unwrap();
    e.remove_zone(b).unwrap();
    let unused = only_file(e);
    assert_eq!(unused.name, "Hit.wav");
    assert!(unused.imported);
    assert_eq!(unused.uses(), 0);

    // The region came later than the sample.
    let track = e.audio_track();
    e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let both = only_file(e);
    assert_eq!((both.author, both.made), (person(1).id, file.made));
    assert_eq!(both.frames, two_bars(1).frames);
}

#[test]
fn a_sample_stays_after_undo() {
    let mut e = editor(0);
    let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
    let sampler = Device::Instrument {
        number: 2,
        name: "Sampler".into(),
    };
    let slot = e.add_slot(track, sampler, None, None).unwrap();
    let mut zone = Zone::new(hash(1), 100);
    zone.start = 20;
    e.add_named_zone(slot, zone, "Hit.wav").unwrap();
    let file = only_file(&e);
    assert_eq!(file.heard.len(), 1);
    assert_eq!(file.heard[0], 20..100);
    e.undo(UndoScope::Edits).unwrap();
    let unused = only_file(&e);
    assert_eq!((unused.name.as_str(), unused.uses()), ("Hit.wav", 0));
    e.redo(UndoScope::Edits).unwrap();
    assert_eq!(only_file(&e), file);
}

#[test]
fn a_muted_region_uses_the_file_but_plays_nothing() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    e.mute_clips(&[clip], true).unwrap();
    let file = only_file(&e);
    assert_eq!(file.regions, [clip]);
    assert!(file.heard.is_empty());
}

#[test]
fn a_cut_at_a_moved_hit_ends_at_the_original_frame() {
    let mut e = editor(0);
    let track = e.audio_track();
    e.set_track_flex(track, Some(FlexMode::Slicing)).unwrap();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "Beat").unwrap();
    e.flex(clip, &[FlexPoint::new(48_000, 60_000)], "Move Hit")
        .unwrap();
    e.trim_right(&[(clip, 5 * BEAT / 2)]).unwrap();
    let file = only_file(&e);
    assert_eq!(file.heard.len(), 1);
    assert_eq!(file.heard[0], 0..48_000);
}

#[test]
fn newest_first_without_reading_every_region_for_each_file() {
    use crate::project::CLIP_VISITS;

    let mut band = Band::new(2);
    band.editors[0] = Editor::with_session(person(0), 7, Clock::fixed(900_000));
    for file in (1..=8).rev() {
        let e = &mut band.editors[usize::from(file > 1)];
        let track = e.audio_track();
        e.add_recording(track, two_bars(file), 0, 0, "Beat")
            .unwrap();
    }
    band.sync_all();
    CLIP_VISITS.set(0);
    let files = band.editors[0].audio_files();
    assert!(CLIP_VISITS.get() <= 16);
    let order: Vec<_> = files.iter().map(|row| row.file).collect();
    assert_eq!(order, [2, 3, 4, 5, 6, 7, 8, 1].map(hash));
}

#[test]
fn a_file_fits_between_muted_loops_and_the_next_region() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    e.loop_clips(&[clip], crate::Loop::Until(4 * BAR)).unwrap();
    e.mute_clips(&[clip], true).unwrap();
    e.add_recording(track, two_bars(2), 6 * BAR, 6 * BAR, "")
        .unwrap();
    let place = |start| e.free_place(hash(1), 192_000, Some(track), start);
    assert_eq!(place(3 * BAR).track, None);
    assert_eq!(place(3 * BAR).below, Some(track));
    assert_eq!(place(4 * BAR).track, Some(track));
    assert_eq!(place(5 * BAR).track, None);
    assert_eq!(place(7 * BAR).track, None);
    assert_eq!(place(8 * BAR).track, Some(track));
    assert_eq!(
        e.free_place(hash(1), 384_000, Some(track), 5 * BAR).track,
        None
    );
}

#[test]
fn adding_an_unused_import_below_an_instrument_in_a_stack_is_one_edit() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "Old").unwrap();
    e.name_recording_file(clip, "Room.2.wav").unwrap();
    e.delete_clips(&[clip]).unwrap();
    let keys = e.add_track(TrackKind::Instrument, "", None).unwrap();
    let stack = e
        .create_track_stack(&[keys], crate::StackKind::Summing, "")
        .unwrap();
    let place = e.free_place(hash(1), 192_000, Some(keys), BAR);
    assert_eq!((place.track, place.below), (None, Some(keys)));
    let id = e.add_audio_file(hash(1), 192_000, place).unwrap();
    let c = e.project().clip(id).unwrap();
    let added = c.track;
    assert_eq!(e.project().subtracks(stack), [keys, added]);
    assert_eq!(e.project().track(added).unwrap().name, "Room.2");
    assert_eq!(c.name, "Room.2");
    assert_eq!(e.recording_file_name(c.source), Some("Room.2.wav"));
    assert_eq!(e.undo_label(UndoScope::Edits), Some("Add Audio"));
    e.undo(UndoScope::Edits).unwrap();
    assert!(e.project().clip(id).is_none());
    assert!(e.project().track(added).is_none());
    e.redo(UndoScope::Edits).unwrap();
    assert_eq!(e.project().clip(id).unwrap().track, added);
    assert_eq!(e.project().subtracks(stack), [keys, added]);
}

#[test]
fn a_file_goes_after_a_stack_or_bus_and_above_stereo_out() {
    let mut e = editor(0);
    let track = e.audio_track();
    e.add_recording(track, two_bars(1), 0, 0, "Lead").unwrap();
    let stack = e
        .create_track_stack(&[track], crate::StackKind::Folder, "")
        .unwrap();
    let bus = e.add_track(TrackKind::Bus, "", None).unwrap();
    e.audio_track();
    for after in [stack, bus, TrackId::OUTPUT] {
        let place = e.free_place(hash(1), 192_000, Some(after), 0);
        let clip = e.add_audio_file(hash(1), 192_000, place).unwrap();
        let added = e.project().clip(clip).unwrap().track;
        assert_eq!(e.project().track(added).unwrap().stack, None);
        if after == TrackId::OUTPUT {
            assert_eq!(e.track_below(added), None);
        } else {
            assert_eq!(e.track_below(after), Some(added));
        }
    }
}

#[test]
fn adding_a_take_plays_the_whole_file_across_a_tempo_change() {
    let mut e = editor(0);
    let track = e.audio_track();
    e.record_takes(track, &passes(1, 2), "Lead.2").unwrap();
    e.add_tempo_point(2 * BAR, Bpm::new(60.)).unwrap();
    let place = e.free_place(hash(1), 192_000, Some(track), BAR);
    assert_eq!(place.track, Some(track));
    assert_eq!(place.end, 2 * BAR + BAR / 2);
    let id = e.add_audio_file(hash(1), 192_000, place).unwrap();
    let c = e.project().clip(id).unwrap();
    assert_eq!((c.start, c.end()), (BAR, place.end));
    assert_eq!(c.name, "Lead.2");
    assert_eq!(e.recording_file_name(c.source), None);
    assert!(!c.follow_tempo);
    assert!(e.project().takes_of(c).is_none());
    let r = e.project().recording(c.source).unwrap();
    assert_eq!((r.file, r.frames, r.beat_zero), (hash(1), 192_000, 0));
    assert_eq!(r.bpm, Bpm::default());
}

/// Where one bar of count-in ends in a file that Moss has recorded, with a little silence
/// before it.
const COUNT_IN: u64 = 96_480;

/// One file with a count-in, and what was recorded behind it.
fn sung(passes: &[(Ticks, Ticks)]) -> NewTakes {
    let mut frame = COUNT_IN as f64;
    let takes = passes.iter().map(|&(start, end)| {
        let take = NewTake { start, end, frame };
        frame += Bpm::default().samples_per_tick(crate::SAMPLE_RATE) * (end - start) as f64;
        take
    });
    NewTakes {
        file: hash(1),
        takes: takes.collect(),
        // It goes on a little after Stop.
        frames: frame as u64 + 700,
        bpm: Bpm::default(),
    }
}

/// Adds the file of [`sung`] again, and says with which frame the new region begins.
fn begins_with(e: &mut Editor, at: Ticks) -> f64 {
    let frames = e.project().recording_frames(hash(1)).unwrap();
    let place = e.free_place(hash(1), frames, None, at);
    let id = e.add_audio_file(hash(1), frames, place).unwrap();
    check(e);
    let c = e.project().clip(id).unwrap();
    assert_eq!((c.start, c.end()), (at, place.end));
    let r = e.project().recording(c.source).unwrap();
    r.frame_of(c.source_start)
}

#[test]
fn a_recording_that_is_added_again_begins_behind_its_count_in() {
    let scratch = Scratch::new("added-again");
    let mut e = Editor::create(&scratch.project(), person(0)).unwrap();
    let track = e.audio_track();
    let new = sung(&[(BAR, 3 * BAR)]);
    let frames = new.frames;
    let clip = e.record_takes(track, &new, "Voice").unwrap()[0];
    e.delete_clips(&[clip]).unwrap();
    // The place is free up to the end of the file, and the count-in needs none.
    e.add_recording(track, two_bars(2), 7 * BAR + BEAT, 7 * BAR + BEAT, "")
        .unwrap();
    let place = e.free_place(hash(1), frames, Some(track), 5 * BAR);
    assert_eq!((place.track, place.start), (Some(track), 5 * BAR));
    let id = e.add_audio_file(hash(1), frames, place).unwrap();
    let c = e.project().clip(id).unwrap();
    assert_eq!((c.start, c.end()), (5 * BAR, place.end));
    let first = |e: &Editor| {
        let span = &e.project().audio_spans(track)[0];
        (span.start, span.first_frame)
    };
    assert_eq!(first(&e), (5 * BAR, COUNT_IN));

    // The count-in is still there.
    e.trim_left(&[(id, 4 * BAR)]).unwrap();
    assert_eq!(first(&e), (4 * BAR, COUNT_IN - 96_000));
    assert_eq!(e.project().clip(id).unwrap().end(), place.end);

    // That does not change where the next one begins, also in the first bar and after a
    // restart.
    assert_eq!(begins_with(&mut e, 0), COUNT_IN as f64);
    e.save().unwrap();
    drop(e);
    let (mut e, _) = Editor::open(&scratch.project(), person(0)).unwrap();
    assert_eq!(begins_with(&mut e, 9 * BAR), COUNT_IN as f64);
}

#[test]
fn a_recording_from_the_middle_of_a_bar_is_added_from_there() {
    let mut e = editor(0);
    let track = e.audio_track();
    let new = sung(&[(BAR + 2 * BEAT, 3 * BAR)]);
    let clip = e.record_takes(track, &new, "Voice").unwrap()[0];
    e.delete_clips(&[clip]).unwrap();
    assert_eq!(begins_with(&mut e, 5 * BAR), COUNT_IN as f64);
}

#[test]
fn what_was_trimmed_before_a_recording_was_deleted_is_there_again() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record_takes(track, &sung(&[(BAR, 3 * BAR)]), "").unwrap()[0];
    e.trim_left(&[(clip, 2 * BAR)]).unwrap();
    e.delete_clips(&[clip]).unwrap();
    assert_eq!(begins_with(&mut e, 5 * BAR), COUNT_IN as f64);
    // The same with a count-in that was pulled out, and after Undo of the recording.
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record_takes(track, &sung(&[(BAR, 3 * BAR)]), "").unwrap()[0];
    e.trim_left(&[(clip, 0)]).unwrap();
    e.undo(UndoScope::Edits).unwrap();
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(begins_with(&mut e, 5 * BAR), COUNT_IN as f64);
}

#[test]
fn a_recording_in_a_cycle_is_added_from_its_first_pass() {
    // The first pass can begin late in the cycle, and be heard for the longest time.
    for first in [0, BEAT] {
        let mut e = editor(0);
        let track = e.audio_track();
        let new = sung(&[(first, 4 * BAR), (0, 4 * BAR), (0, BAR)]);
        let clips = e.record_takes(track, &new, "Voice").unwrap();
        e.delete_clips(&clips).unwrap();
        assert_eq!(begins_with(&mut e, 5 * BAR), COUNT_IN as f64, "{first}");
        let mut e = editor(0);
        let track = e.audio_track();
        let new = sung(&[(first, 4 * BAR), (0, BAR)]);
        let clips = e.record_takes(track, &new, "Voice").unwrap();
        e.delete_clips(&clips).unwrap();
        assert_eq!(begins_with(&mut e, 5 * BAR), COUNT_IN as f64, "{first}");
    }
}

/// The region begins before it, and plays it for the longest time.
#[test]
fn a_take_over_a_longer_region_is_added_from_its_own_beginning() {
    let mut e = editor(0);
    let track = e.audio_track();
    let long = NewRecording {
        frames: 960_000,
        ..two_bars(2)
    };
    let clip = e.add_recording(track, long, 0, 0, "Old").unwrap();
    let new = sung(&[(2 * BAR + BEAT, 9 * BAR)]);
    assert_eq!(e.record_takes(track, &new, "Voice").unwrap(), [clip]);
    assert_eq!(begins_with(&mut e, 20 * BAR), COUNT_IN as f64);
}

#[test]
fn a_recording_is_added_to_the_tick_at_any_tempo() {
    for (bpm, later) in [(120., 120.), (90., 90.), (97.3, 97.3), (90., 141.)] {
        for frame in (0..400).map(|i| 90_000 + i * 7) {
            let mut e = editor(0);
            e.set_bpm(Bpm::new(bpm).unwrap()).unwrap();
            e.add_tempo_point(6 * BAR, Bpm::new(later)).unwrap();
            let track = e.audio_track();
            let mut new = sung(&[(BAR, 3 * BAR)]);
            new.bpm = Bpm::new(bpm).unwrap();
            new.takes[0].frame = frame as f64;
            let clip = e.record_takes(track, &new, "").unwrap()[0];
            e.delete_clips(&[clip]).unwrap();
            assert_eq!(begins_with(&mut e, 5 * BAR), frame as f64);
        }
    }
}

/// What lies before the region then has another tempo than the file.
#[test]
fn a_recording_is_added_to_the_tick_behind_a_change_of_tempo() {
    for (bpm, later) in [(120., 90.), (90., 141.), (141., 47.3), (61.7, 200.)] {
        for at in (0..400).map(|i| 5 * BAR + i * 7) {
            let mut e = editor(0);
            e.set_bpm(Bpm::new(bpm).unwrap()).unwrap();
            let track = e.audio_track();
            let mut new = sung(&[(BAR, 3 * BAR)]);
            new.bpm = Bpm::new(bpm).unwrap();
            let clip = e.record_takes(track, &new, "").unwrap()[0];
            e.delete_clips(&[clip]).unwrap();
            e.add_tempo_point(5 * BAR - BEAT, Bpm::new(later)).unwrap();
            assert_eq!(begins_with(&mut e, at), COUNT_IN as f64, "{bpm} {at}");
        }
    }
}

/// A new song with what this one has now. Its history begins with that.
fn from_template(e: &Editor, scratch: &Scratch) -> Editor {
    let nothing = scratch.0.join("nothing");
    std::fs::create_dir_all(&nothing).unwrap();
    let song = scratch.project();
    let snapshot = e.snapshot().unwrap();
    (snapshot.write(&song, "Song", "New from Template", &nothing, false)).unwrap();
    Editor::open(&song, person(1)).unwrap().0
}

/// The new song does not know how the file was recorded. The count-in is better than bars that
/// are missing.
#[test]
fn a_song_from_a_template_adds_the_whole_recording() {
    type Edit = fn(&mut Editor);
    let nothing: Edit = |_| {};
    let trimmed: Edit = |e| {
        let clip = e.project().clips().next().unwrap().id;
        e.trim_left(&[(clip, 6 * BAR)]).unwrap();
    };
    // Two bars longer than what was there before, so its clock begins later than its music.
    let flattened: Edit = |e| {
        let clip = e.project().clips().next().unwrap().id;
        e.flatten_takes(&[clip]).unwrap();
    };
    for (before, change) in [(None, nothing), (None, trimmed), (Some(4 * BAR), flattened)] {
        let mut e = editor(0);
        let track = e.audio_track();
        if let Some(start) = before {
            let new = NewTakes {
                file: hash(2),
                ..sung(&[(start, 8 * BAR)])
            };
            e.record_takes(track, &new, "Voice").unwrap();
        }
        let new = sung(&[(2 * BAR, 8 * BAR)]);
        e.record_takes(track, &new, "Voice").unwrap();
        change(&mut e);
        let scratch = Scratch::new("added-from-template");
        let mut new = from_template(&e, &scratch);
        assert_eq!(begins_with(&mut e, 20 * BAR), COUNT_IN as f64, "{before:?}");
        assert_eq!(begins_with(&mut new, 20 * BAR), 0., "{before:?}");
    }
}

#[test]
fn an_import_is_added_from_its_first_frame() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e
        .add_recording(track, two_bars(1), BAR, BAR, "Beat")
        .unwrap();
    e.name_recording_file(clip, "Beat.wav").unwrap();
    e.trim_left(&[(clip, 2 * BAR)]).unwrap();
    let scratch = Scratch::new("import-from-template");
    let mut new = from_template(&e, &scratch);
    assert_eq!(begins_with(&mut e, 5 * BAR), 0.);
    assert_eq!(begins_with(&mut new, 5 * BAR), 0.);
    // A sample has no region at all.
    assert_eq!(e.first_frame(hash(2)), 0);
}

/// An agent can do both in one step.
#[test]
fn a_sample_that_was_added_and_trimmed_at_once_is_added_from_its_first_frame() {
    let mut e = editor(0);
    let keys = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let sampler = Device::Instrument {
        number: 2,
        name: "Sampler".into(),
    };
    let slot = e.add_slot(keys, sampler, None, None).unwrap();
    e.add_named_zone(slot, Zone::new(hash(1), 192_000), "Bell.wav")
        .unwrap();
    e.group("Agent", |e| {
        let place = e.free_place(hash(1), 192_000, None, 0);
        let clip = e.add_audio_file(hash(1), 192_000, place)?;
        e.trim_left(&[(clip, BAR)])
    })
    .unwrap();
    assert_eq!(begins_with(&mut e, 5 * BAR), 0.);
}

/// The list calls it imported then.
#[test]
fn a_recording_whose_file_was_imported_again_is_added_from_its_first_frame() {
    let mut e = editor(0);
    let track = e.audio_track();
    let new = sung(&[(BAR, 3 * BAR)]);
    e.record_takes(track, &new, "Voice").unwrap();
    let import = NewRecording {
        frames: new.frames,
        ..two_bars(1)
    };
    let clip = e.add_recording(track, import, 9 * BAR, 9 * BAR, "Voice");
    e.name_recording_file(clip.unwrap(), "Voice.wav").unwrap();
    assert!(only_file(&e).imported);
    assert_eq!(begins_with(&mut e, 20 * BAR), 0.);
}

#[test]
fn adding_a_sample_ignores_the_trim_of_its_zone() {
    let mut e = editor(0);
    let keys = e.add_track(TrackKind::Instrument, "", None).unwrap();
    let sampler = Device::Instrument {
        number: 2,
        name: "Sampler".into(),
    };
    let slot = e.add_slot(keys, sampler, None, None).unwrap();
    e.add_named_zone(slot, Zone::new(hash(1), 480), "Bell.wav")
        .unwrap();
    let place = e.free_place(hash(1), 96_000, None, 0);
    let id = e.add_audio_file(hash(1), 96_000, place).unwrap();
    let c = e.project().clip(id).unwrap();
    assert_eq!(c.name, "Bell");
    assert_eq!(e.recording_file_name(c.source), Some("Bell.wav"));
    assert_eq!(c.end(), BAR);
    assert_eq!(only_file(&e).uses(), 2);
}
