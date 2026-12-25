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
    assert_eq!(files[1].name, "Verse.wav");
    assert_eq!(files[1].regions, [clip]);
    assert!(files[1].heard.is_empty());
    e.delete_clips(&[clip]).unwrap();
    assert_eq!(e.audio_files()[0].name, "Lead Vocal, Take 2");
    assert_eq!(e.audio_files()[1].name, "Verse.wav");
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
    let zone = Zone::new(hash(1), 100);
    e.add_named_zone(slot, zone, "Hit.wav").unwrap();
    let file = only_file(&e);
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
