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
    let place = |start| e.free_place(192_000, Some(track), start);
    assert_eq!(place(3 * BAR).track, None);
    assert_eq!(place(3 * BAR).below, Some(track));
    assert_eq!(place(4 * BAR).track, Some(track));
    assert_eq!(place(5 * BAR).track, None);
    assert_eq!(place(7 * BAR).track, None);
    assert_eq!(place(8 * BAR).track, Some(track));
    assert_eq!(e.free_place(384_000, Some(track), 5 * BAR).track, None);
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
    let place = e.free_place(192_000, Some(keys), BAR);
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
        let place = e.free_place(192_000, Some(after), 0);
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
    let place = e.free_place(192_000, Some(track), BAR);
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
    let place = e.free_place(96_000, None, 0);
    let id = e.add_audio_file(hash(1), 96_000, place).unwrap();
    let c = e.project().clip(id).unwrap();
    assert_eq!(c.name, "Bell");
    assert_eq!(e.recording_file_name(c.source), Some("Bell.wav"));
    assert_eq!(c.end(), BAR);
    assert_eq!(only_file(&e).uses(), 2);
}
