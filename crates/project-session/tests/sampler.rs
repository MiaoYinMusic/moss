//! The Sampler in a song: files that somebody drops on it, recordings that take turns, and what
//! only a newer Moss knows of it.

#[path = "support/freezing.rs"]
mod freezing;
mod support;

use std::f64::consts::TAU;
use std::path::PathBuf;
use std::time::Duration;

use freezing::*;
use moss_media_files::{Format, write_wav};
use moss_project_model::{
    Automated, EditError, Editor, FileHash, SlotId, TrackId, TrackKind, UndoScope, Zone, ZoneId,
};
use moss_project_session::{
    BounceRange, FileImport, FileState, Instrument, JobKind, LoopWay, SAMPLE_RATE, SampleSearch,
    SampleTarget, SampleUse, SessionError, SharingStatus, SlotStatus,
};
use support::{Rig, difference, peak, until};

/// A tone that fades, on a key and so many cents beside it.
fn tone(rig: &Rig, name: &str, key: f64, seconds: f64) -> PathBuf {
    let hz = 440. * ((key - 69.) / 12.).exp2();
    let samples: Vec<_> = (0..(seconds * SAMPLE_RATE) as usize)
        .map(|i| {
            let t = i as f64 / SAMPLE_RATE;
            (0.5 * (TAU * hz * t).sin() * (-t).exp()) as f32
        })
        .collect();
    let path = rig.folder().join(name);
    write_wav(&path, &samples, SAMPLE_RATE, 1, Format::Float32).unwrap();
    path
}

fn load(rig: &mut Rig, target: SampleTarget, paths: &[PathBuf]) {
    rig.add_zones_from_files(target, paths).unwrap();
    rig.until("the samples are loaded", |rig| {
        !rig.jobs().iter().any(|job| job.kind == JobKind::Importing)
    });
}

/// The only Sampler.
fn sampler(rig: &Rig) -> Option<(TrackId, SlotId)> {
    let project = rig.project();
    let mut tracks = project.strips_in_order().into_iter();
    tracks.find_map(|track| Some((track.id, project.instrument(track.id)?.id)))
}

fn zones(rig: &Rig, slot: SlotId) -> Vec<(ZoneId, Zone)> {
    rig.zones(slot).map(|(id, zone)| (id, *zone)).collect()
}

/// A bar of notes on a Sampler with this file.
fn play(rig: &mut Rig, path: PathBuf) -> (TrackId, SlotId) {
    load(rig, SampleTarget::New, &[path]);
    let (track, slot) = sampler(rig).unwrap();
    play_notes(rig, track, 0, BAR);
    until_all_play(rig, track);
    (track, slot)
}

fn search(
    rig: &mut Rig,
    start: impl Fn(&Rig) -> Result<SampleSearch, SessionError>,
) -> Result<(), String> {
    let search = start(rig).map_err(|error| error.to_string())?;
    finish_search(rig, search)
}

fn finish_search(rig: &mut Rig, search: SampleSearch) -> Result<(), String> {
    let mut result = None;
    until([rig], "the search has finished", |[rig]| {
        result = search.poll(rig);
        result.is_some()
    });
    result.unwrap().map(drop).map_err(|error| error.to_string())
}

// ---- dropped files -----------------------------------------------------------------

#[test]
fn a_dropped_sample_is_in_tune_and_one_undo_takes_it_back() {
    let mut rig = Rig::new("Anna");
    let path = tone(&rig, "Low A.wav", 45.2, 2.);
    load(&mut rig, SampleTarget::New, &[path]);
    let (_, slot) = sampler(&rig).unwrap();
    let (_, zone) = zones(&rig, slot)[0];
    assert_eq!((zone.root, zone.keys), (45, (0, 127)));
    assert!((zone.cents + 20.).abs() < 5., "{}", zone.cents);
    assert_eq!((zone.start, zone.end), (0, 96000));
    // The next one makes room, and each keeps what brings it on a key.
    let path = tone(&rig, "High.wav", 74.9, 1.);
    load(&mut rig, SampleTarget::Slot(slot), &[path]);
    let two = zones(&rig, slot);
    assert_eq!(two[0].1.keys, (48, 48));
    assert_eq!(two[1].1.keys, (49, 49));
    assert_eq!(two[0].1.cents, zone.cents);
    assert!((two[1].1.cents - 10.).abs() < 5.);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(zones(&rig, slot), [(two[0].0, zone)]);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(sampler(&rig), None);
}

#[test]
fn samples_are_mapped_by_their_pitch() {
    let mut rig = Rig::new("Anna");
    let paths = [("C.wav", 48.), ("G.wav", 55.), ("D.wav", 62.)]
        .map(|(name, key)| tone(&rig, name, key, 1.));
    load(&mut rig, SampleTarget::New, &paths);
    let (_, slot) = sampler(&rig).unwrap();
    // One beside them has no pitch, and stays.
    let quiet = rig.folder().join("Quiet.wav");
    write_wav(&quiet, &[0.; 4800], SAMPLE_RATE, 1, Format::Float32).unwrap();
    load(&mut rig, SampleTarget::Slot(slot), &[quiet]);
    let before = zones(&rig, slot);
    search(&mut rig, |rig| rig.map_by_pitch(slot, None)).unwrap();
    let mapped: Vec<_> = (zones(&rig, slot).iter())
        .map(|(_, zone)| (zone.root, zone.keys))
        .collect();
    let wanted = [
        (48, (0, 51)),
        (55, (52, 58)),
        (62, (59, 127)),
        (51, (51, 51)),
    ];
    assert_eq!(mapped, wanted);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(zones(&rig, slot), before);
}

#[test]
fn mapping_by_pitch_skips_a_damaged_sample() {
    let mut rig = Rig::new("Anna");
    let paths = [("C.wav", 48.), ("Damaged.wav", 51.), ("G.wav", 55.)]
        .map(|(name, key)| tone(&rig, name, key, 1.));
    load(&mut rig, SampleTarget::New, &paths);
    let (track, slot) = sampler(&rig).unwrap();
    play_notes(&mut rig, track, 0, BAR);
    let [low, damaged, high] = [0, 1, 2].map(|i| zones(&rig, slot)[i].1.file);
    // One more sample is fine, but not the other recording of it, which would get out of tune.
    let odd = zones(&rig, slot)[1].1;
    let pair = rig
        .edit(|e| {
            let good = Zone {
                file: low,
                root: 90,
                keys: (90, 90),
                ..odd
            };
            let id = e.add_named_zone(slot, good, "Pair")?;
            e.add_round_robin(id, odd, "Damaged, too")?;
            Ok(id)
        })
        .unwrap();
    let before = zones(&rig, slot);
    rig.close();
    let stored = rig.song().join("files").join(format!("{damaged}.wav"));
    std::fs::write(stored, b"RIFF").unwrap();
    rig.open();
    rig.until("the files have been checked", |s| {
        s.file_state(damaged) == FileState::Damaged
            && [low, high]
                .into_iter()
                .all(|file| s.file_state(file) == FileState::Ready)
    });
    search(&mut rig, |rig| rig.map_by_pitch(slot, None)).unwrap();
    let after = zones(&rig, slot);
    assert_eq!((after[0].1.root, after[0].1.keys), (48, (0, 51)));
    assert_eq!(after[1], before[1]);
    assert_eq!(after[3], before[3]);
    assert_eq!(after[3].0, pair);
    assert_eq!((after[2].1.root, after[2].1.keys), (55, (52, 127)));
}

#[test]
fn mapping_by_pitch_names_the_sample_still_loading() {
    let mut rig = Rig::new("Anna");
    let path = tone(&rig, "Pad.wav", 57., 1.);
    load(&mut rig, SampleTarget::New, &[path]);
    let (track, slot) = sampler(&rig).unwrap();
    play_notes(&mut rig, track, 0, BAR);
    let before = zones(&rig, slot);
    let file = before[0].1.file;
    let name = rig.editor().zone_name(before[0].0).unwrap().to_owned();
    rig.open();
    rig.play_file(file, 0).unwrap();
    rig.tick();
    assert!(matches!(rig.file_state(file), FileState::Loading(_)));
    let why = search(&mut rig, |rig| rig.map_by_pitch(slot, None)).unwrap_err();
    assert_eq!(why, format!("Wait until “{name}” has loaded."));
    assert_eq!(zones(&rig, slot), before);
}

#[test]
fn a_loop_is_found_and_set_in_one_step() {
    let mut rig = Rig::new("Anna");
    let path = tone(&rig, "Pad.wav", 57., 3.);
    load(&mut rig, SampleTarget::New, &[path]);
    let (_, slot) = sampler(&rig).unwrap();
    let (id, before) = zones(&rig, slot)[0];
    search(&mut rig, |rig| rig.find_loop(id, None)).unwrap();
    let (_, zone) = zones(&rig, slot)[0];
    let (start, end) = zone.sustain.unwrap();
    let periods = (end - start) as f64 * 220. / SAMPLE_RATE;
    assert!((periods - periods.round()).abs() < 0.05, "{periods}");
    // The tone falls, so a long loop would jump up at its end.
    assert!(zone.crossfade > 0 && end - start >= 3000);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(zones(&rig, slot), [(id, before)]);
    // A hit has none, and the message says what to do.
    let hit = rig.folder().join("Hit.wav");
    let samples: Vec<_> = (0..24000)
        .map(|i| (i as f32 * 0.1).sin() * (-i as f32 * 0.001).exp())
        .collect();
    write_wav(&hit, &samples, SAMPLE_RATE, 1, Format::Float32).unwrap();
    load(&mut rig, SampleTarget::Slot(slot), &[hit]);
    let hit = zones(&rig, slot)[1].0;
    let error = search(&mut rig, |rig| rig.find_loop(hit, None)).unwrap_err();
    assert!(error.contains("no steady part"), "{error}");
}

#[test]
fn finding_a_loop_keeps_a_loop_edited_while_the_search_runs() {
    let mut rig = Rig::new("Anna");
    let path = tone(&rig, "Pad.wav", 57., 3.);
    load(&mut rig, SampleTarget::New, &[path]);
    let (_, slot) = sampler(&rig).unwrap();
    let (id, mut zone) = zones(&rig, slot)[0];
    let search = rig.find_loop(id, None).unwrap();
    zone.sustain = Some((4800, 24000));
    zone.crossfade = 960;
    rig.edit(|e| e.change_zone(id, zone)).unwrap();
    let result = finish_search(&mut rig, search);
    assert_eq!(zones(&rig, slot), [(id, zone)]);
    assert_eq!(
        result,
        Err("Somebody has changed this sample meanwhile. Try again.".into())
    );
}

#[test]
fn mapping_by_pitch_keeps_keys_edited_while_the_search_runs() {
    let mut rig = Rig::new("Anna");
    let paths = [tone(&rig, "C.wav", 48., 1.), tone(&rig, "G.wav", 55., 1.)];
    load(&mut rig, SampleTarget::New, &paths);
    let (_, slot) = sampler(&rig).unwrap();
    let (id, mut zone) = zones(&rig, slot)[0];
    let search = rig.map_by_pitch(slot, None).unwrap();
    zone.keys = (40, 43);
    rig.edit(|e| e.change_zone(id, zone)).unwrap();
    let wanted = zones(&rig, slot);
    let result = finish_search(&mut rig, search);
    assert_eq!(zones(&rig, slot), wanted);
    assert_eq!(
        result,
        Err("Somebody has changed these samples meanwhile. Try again.".into())
    );
}

#[test]
fn undoing_a_loop_search_restores_the_old_loop_and_back_and_forth_flag() {
    let mut rig = Rig::new("Anna");
    let path = tone(&rig, "Pad.wav", 57., 3.);
    load(&mut rig, SampleTarget::New, &[path]);
    let (_, slot) = sampler(&rig).unwrap();
    let (id, mut zone) = zones(&rig, slot)[0];
    zone.sustain = Some((4800, 24000));
    rig.edit(|e| {
        e.group("Set Loop", |e| {
            e.change_zone(id, zone)?;
            e.set_loop_bounce(id, true)
        })
    })
    .unwrap();
    let before = rig.project().sound(id).unwrap();
    let steps = rig.history().len();
    search(&mut rig, |rig| rig.find_loop(id, None)).unwrap();
    let after = rig.project().sound(id).unwrap();
    assert!(!after.bounce);
    assert_ne!(after.zone.sustain, before.zone.sustain);
    assert!(after.zone.crossfade > 0);
    assert_eq!(rig.history().len(), steps + 1);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(rig.project().sound(id), Some(before));
}

#[test]
fn a_pending_sample_search_keeps_the_alternative_open() {
    let mut rig = Rig::new("Anna");
    let path = tone(&rig, "Pad.wav", 57., 3.);
    load(&mut rig, SampleTarget::New, &[path]);
    let (_, slot) = sampler(&rig).unwrap();
    let (id, _) = zones(&rig, slot)[0];
    let agent = rig.agent_edit("Agent", "Search");
    let find = rig.find_loop(id, Some(agent)).unwrap();
    let agent = rig.agent_edit("Agent", "Map");
    let map = rig.map_by_pitch(slot, Some(agent)).unwrap();
    let why = "Moss is importing a file or listening to samples. Try again when that is done.";
    assert_eq!(rig.new_alternative("Other").unwrap_err().to_string(), why);
    drop(find);
    assert_eq!(rig.new_alternative("Other").unwrap_err().to_string(), why);
    drop(map);
    rig.new_alternative("Other").unwrap();
}

/// A file that is not here.
fn silent(rig: &mut Rig) -> (SlotId, ZoneId, Zone) {
    let track = rig.edit(|e| e.add_track(TrackKind::Instrument, "Pad", None));
    let slot = rig.insert_instrument(track.unwrap(), Instrument::Sampler);
    let slot = slot.unwrap();
    let zone = Zone {
        start: 1_000,
        ..Zone::new(FileHash([1; 32]), 48_000)
    };
    (slot, rig.add_zone(slot, zone).unwrap(), zone)
}

#[test]
fn back_and_forth_is_one_step_to_undo() {
    let mut rig = Rig::new("Anna");
    let (_, id, zone) = silent(&mut rig);
    let now = |rig: &Rig| {
        let sound = rig.project().sound(id).unwrap();
        let loops = (sound.zone.sustain, sound.zone.crossfade);
        (loops, sound.bounce, sound.release)
    };
    let off = now(&rig);
    assert_eq!(off, ((None, 0), false, Some(true)));

    // All of the sample first, and then the loop that is there.
    rig.set_loop(id, LoopWay::Forward, None).unwrap();
    let all = Some((1_000, 48_000));
    assert_eq!(now(&rig), ((all, 0), false, Some(true)));
    let bounds = Some((10_000, 20_000));
    let looped = Zone {
        sustain: bounds,
        crossfade: 2_000,
        ..zone
    };
    rig.change_zone(id, looped).unwrap();
    let forward = now(&rig);

    rig.set_loop(id, LoopWay::Both, Some(false)).unwrap();
    assert_eq!(now(&rig), ((bounds, 0), true, Some(false)));
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(now(&rig), forward);
    rig.set_loop(id, LoopWay::Off, None).unwrap();
    assert_eq!(now(&rig), off);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(now(&rig), forward);
    // Once more the same is no step.
    rig.set_loop(id, LoopWay::Forward, Some(true)).unwrap();
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(now(&rig), ((all, 0), false, Some(true)));
}

#[test]
fn a_loop_cannot_be_set_in_a_sample_that_is_gone() {
    let mut rig = Rig::new("Anna");
    let (_, id, _) = silent(&mut rig);
    rig.remove_zone(id).unwrap();
    let why = rig.set_loop(id, LoopWay::Both, None).unwrap_err();
    let wanted = "Choose a sample that is still in the project.";
    assert_eq!(why.to_string(), wanted);
}

/// Waits until the files have been read.
fn finish_samples(rig: &mut Rig, files: FileImport, purpose: SampleUse) -> Result<(), String> {
    let mut result = None;
    until([rig], "the files have been read", |[rig]| {
        result = files.poll_samples(rig, purpose);
        result.is_some()
    });
    result.unwrap().map_err(|error| error.to_string())
}

#[test]
fn files_take_turns_or_replace_a_sample_in_one_step() {
    let mut rig = Rig::new("Anna");
    let paths = [("One.wav", 57.), ("Two.wav", 58.), ("Three.wav", 60.)]
        .map(|(name, key)| tone(&rig, name, key, 1.));
    load(&mut rig, SampleTarget::New, &paths[..1]);
    let (_, slot) = sampler(&rig).unwrap();
    let (first, _) = zones(&rig, slot)[0];
    let set = Zone {
        keys: (50, 70),
        gain_db: -3.,
        pan: 0.25,
        reverse: true,
        sustain: Some((1_000, 20_000)),
        ..zones(&rig, slot)[0].1
    };
    rig.change_zone(first, set).unwrap();
    rig.set_loop(first, LoopWay::Both, Some(false)).unwrap();
    let before = rig.project().sound(first).unwrap();
    assert_eq!((before.bounce, before.release), (true, Some(false)));

    let files = FileImport::start_samples(&rig, paths[1..].to_vec());
    finish_samples(&mut rig, files, SampleUse::Turns(first)).unwrap();
    let names = |rig: &Rig| -> Vec<_> {
        let sounds = rig.project().sounds(slot);
        sounds
            .map(|it| (rig.editor().zone_name(it.id).unwrap().to_owned(), it))
            .collect()
    };
    let all = names(&rig);
    assert_eq!(all.len(), 3);
    for ((name, sound), wanted) in all.iter().zip(["One", "Two", "Three"]) {
        assert!(name.starts_with(wanted), "{name}");
        assert_eq!((sound.zone.root, sound.zone.keys), (57, (50, 70)));
    }
    assert_eq!(all[2].1.turn_of, Some(first));
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(names(&rig).len(), 1);

    // Another file with what was set for the keys. Its loop was in the old file.
    let files = FileImport::start_samples(&rig, vec![paths[2].clone()]);
    finish_samples(&mut rig, files, SampleUse::Instead(first, set.file)).unwrap();
    let (name, now) = names(&rig).remove(0);
    assert!(name.starts_with("Three"), "{name}");
    assert_ne!(now.zone.file, set.file);
    let wanted = Zone {
        file: now.zone.file,
        sustain: None,
        ..set
    };
    assert_eq!(now.zone, wanted);
    assert_eq!((now.bounce, now.release), (false, Some(true)));
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(names(&rig)[0], all[0]);

    // Somebody has removed it meanwhile.
    let files = FileImport::start_samples(&rig, paths[1..].to_vec());
    rig.remove_zone(first).unwrap();
    let why = finish_samples(&mut rig, files, SampleUse::Turns(first)).unwrap_err();
    assert_eq!(why, "Choose a sample that is still in the project.");
    assert_eq!(names(&rig).len(), 0);
}

#[test]
fn a_replacement_leaves_the_file_that_a_friend_has_chosen_meanwhile() {
    let mut rig = Rig::new("Anna");
    let paths = [("One.wav", 57.), ("Two.wav", 58.)].map(|(name, key)| tone(&rig, name, key, 1.));
    load(&mut rig, SampleTarget::New, &paths[..1]);
    let (_, slot) = sampler(&rig).unwrap();
    let (id, old) = zones(&rig, slot)[0];

    let files = FileImport::start_samples(&rig, paths[1..].to_vec());
    let of_ben = Zone {
        file: FileHash([7; 32]),
        ..old
    };
    rig.edit(|e| e.replace_sample(id, of_ben, "Ben.wav"))
        .unwrap();
    let why = finish_samples(&mut rig, files, SampleUse::Instead(id, old.file)).unwrap_err();
    assert_eq!(
        why,
        "Somebody has changed this sample meanwhile. Try again."
    );
    assert_eq!(zones(&rig, slot), [(id, of_ben)]);
}

// ---- recordings that take turns ----------------------------------------------------

#[test]
fn an_alternate_travels_to_a_friend_who_bounces_the_same() {
    let mut anna = Rig::new("Anna");
    let path = tone(&anna, "One.wav", 57., 1.);
    let (track, slot) = play(&mut anna, path);
    let (first, _) = zones(&anna, slot)[0];
    let alone = bounce(&mut anna);
    // The second one is an octave higher.
    let path = tone(&anna, "Two.wav", 69., 1.);
    load(&mut anna, SampleTarget::Track(track), &[path]);
    let (other, turn) = zones(&anna, slot)[1];
    anna.undo(UndoScope::Edits).unwrap();
    assert!(anna.project().zone(other).is_none());
    let turn = Zone { root: 57, ..turn };
    let turn = anna
        .edit(|e| e.add_round_robin(first, turn, "Two.wav"))
        .unwrap();
    assert_eq!(anna.zones(slot).count(), 1);
    assert_eq!(anna.project().sounds(slot).count(), 2);
    let both = bounce(&mut anna);
    assert!(difference(&alone, &both) > 0.1);

    anna.share().unwrap();
    anna.until("Anna can copy the invitation", |anna| {
        anna.sharing().status == SharingStatus::Connected && anna.sharing().unsent == 0
    });
    let mut ben = Rig::without_project("Ben");
    ben.join(&anna.sharing().invite.clone().unwrap());
    let sounds = anna.project().sounds(slot);
    let files: Vec<_> = sounds.map(|sound| sound.zone.file).collect();
    until([&mut anna, &mut ben], "Ben has both files", |[_, ben]| {
        let is_here = |file: &FileHash| ben.file_state(*file) == FileState::Ready;
        ben.project().sound(turn).is_some() && files.iter().all(is_here)
    });
    until_all_play(&mut ben, track);
    assert!(bounce(&mut ben) == both);
}

// ---- while it plays ----------------------------------------------------------------

#[test]
fn a_change_of_one_sample_leaves_the_notes_of_another() {
    let mut rig = Rig::new("Anna");
    let paths = [("Low.wav", 45.), ("High.wav", 69.)].map(|(name, key)| tone(&rig, name, key, 3.));
    load(&mut rig, SampleTarget::New, &paths);
    let (track, slot) = sampler(&rig).unwrap();
    play_notes(&mut rig, track, 0, BAR);
    until_all_play(&mut rig, track);
    let all = zones(&rig, slot);
    let low = Zone {
        keys: (0, 60),
        ..all[0].1
    };
    let high = Zone {
        keys: (61, 127),
        ..all[1].1
    };
    rig.change_zone(all[0].0, low).unwrap();
    rig.change_zone(all[1].0, high).unwrap();
    let whole = listen(&mut rig, 1);
    // The first beat has the low one. The other changes in the middle of it.
    rig.play_from(0);
    let mut heard = rig.play_for(Duration::from_millis(250));
    let quieter = Zone {
        gain_db: -60.,
        ..high
    };
    rig.change_zone(all[1].0, quieter).unwrap();
    heard.extend(rig.play_for(Duration::from_millis(750)));
    rig.stop();
    let beat = BAR_SAMPLES / 4;
    assert_eq!(rig.slot_state(slot).status, SlotStatus::Ready);
    assert!(peak(&heard[beat / 2..beat - 960]) > 0.1);
    assert!(difference(&heard[..beat - 960], &whole[..beat - 960]) < 1e-6);
    // The second beat has the new gain. The low one has rung out 240 ms after its key.
    let alone = beat + 28_800..beat + 43_200;
    assert!(peak(&heard[alone.clone()]) < 0.01 * peak(&whole[alone]));
}

// ---- a zone in the hand ------------------------------------------------------------
// More of it is in `src/sounds/tests/held_zones.rs`.

/// It is cut short and ten times as quiet.
fn pulled(zone: Zone) -> Zone {
    Zone {
        end: zone.end / 4,
        gain_db: -20.,
        ..zone
    }
}

#[test]
fn a_bounce_does_not_know_the_hand() {
    let mut rig = Rig::new("Anna");
    let path = tone(&rig, "Pad.wav", 57., 2.);
    let (_, slot) = play(&mut rig, path);
    let before = bounce(&mut rig);
    let (id, zone) = zones(&rig, slot)[0];
    rig.hold_zone(id, pulled(zone)).unwrap();
    rig.tick();
    let held = bounce(&mut rig);
    assert_eq!(difference(&before, &held), 0.);
    // It is heard all the same, and a bounce has it as soon as it is written.
    rig.change_zone(id, pulled(zone)).unwrap();
    let written = bounce(&mut rig);
    assert!(peak(&written) < 0.2 * peak(&before));
}

#[test]
fn a_frozen_track_holds_nothing() {
    let mut rig = Rig::new("Anna");
    let path = tone(&rig, "Pad.wav", 57., 2.);
    let (track, slot) = play(&mut rig, path);
    let (id, zone) = zones(&rig, slot)[0];
    let before = listen(&mut rig, 1);
    // Pulled when the freeze begins, and again afterwards.
    rig.hold_zone(id, pulled(zone)).unwrap();
    freeze(&mut rig, track).unwrap();
    rig.hold_zone(id, pulled(zone)).unwrap();
    unfreeze(&mut rig, track);
    let after = listen(&mut rig, 1);
    assert_eq!(difference(&before, &after), 0.);
}

#[test]
fn the_window_sees_where_a_note_is() {
    let mut rig = Rig::new("Anna");
    let path = tone(&rig, "One.wav", 57., 3.);
    let (_, slot) = play(&mut rig, path);
    assert_eq!(rig.sampler_shown(slot), None);
    rig.play_from(0);
    rig.play_for(Duration::from_millis(200));
    let view = rig.sampler_shown(slot).unwrap();
    let seen = view.voices[0].unwrap();
    assert_eq!((view.count, seen.zone), (1, zones(&rig, slot)[0].0));
    assert!((4800..14400).contains(&seen.frame), "{}", seen.frame);
}

// ---- what only a newer Moss has ----------------------------------------------------

type Edit = fn(&mut Editor, SlotId) -> Result<(), EditError>;

/// The slot falls silent and says why, and no file is made of that. Without the edit it plays
/// again.
#[track_caller]
fn assert_told(what: &str, edit: Edit) {
    const UPDATE: &str = "Update Moss to use “Sampler”.";
    let mut rig = Rig::new("Anna");
    let path = tone(&rig, "One.wav", 57., 1.);
    let (track, slot) = play(&mut rig, path);
    assert!(peak(&listen(&mut rig, 1)) > 0.02);
    rig.edit(|e| edit(e, slot)).unwrap();
    rig.tick();
    let told = SlotStatus::Crashed(UPDATE.into());
    assert_eq!(rig.slot_state(slot).status, told, "{what}");
    assert_eq!(peak(&listen(&mut rig, 1)), 0.0, "{what}");
    let refused = rig.freeze_track(track).unwrap_err().to_string();
    assert_eq!(refused, UPDATE, "{what}");
    let path = rig.folder().join("Song.wav");
    let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
    let refused = finish(&mut rig, job.unwrap()).unwrap_err();
    assert!(refused.ends_with(UPDATE), "{what}: {refused}");
    rig.undo(UndoScope::Everything).unwrap();
    until_all_play(&mut rig, track);
    assert!(peak(&listen(&mut rig, 1)) > 0.02, "{what}");
}

#[test]
fn what_a_newer_moss_adds_to_the_sampler_is_told() {
    assert_told("a knob", |e, slot| e.turn_knobs(slot, &[(2099, Some(1.0))]));
    assert_told("a play mode", |e, slot| {
        e.turn_knobs(slot, &[(2041, Some(7.0))])
    });
    assert_told("a curve", |e, slot| {
        e.add_points(Automated::Knob(slot, 7099), &[(0, 0.5)])
            .map(drop)
    });
}

/// Songs can have such numbers from long ago, and the Sampler has never minded them.
#[test]
fn an_old_number_changes_nothing() {
    let mut rig = Rig::new("Anna");
    let path = tone(&rig, "One.wav", 57., 1.);
    let (_, slot) = play(&mut rig, path);
    let before = listen(&mut rig, 1);
    rig.edit(|e| e.turn_knobs(slot, &[(2016, Some(5.0))]))
        .unwrap();
    rig.tick();
    assert_eq!(rig.slot_state(slot).status, SlotStatus::Ready);
    assert_eq!(difference(&listen(&mut rig, 1), &before), 0.);
}

#[test]
fn a_new_instrument_track_has_no_samples() {
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::Sampler).unwrap();
    until_all_play(&mut rig, track);
    assert!(rig.map_by_pitch(slot, None).is_ok());
    let error = search(&mut rig, |rig| rig.map_by_pitch(slot, None)).unwrap_err();
    assert!(error.contains("one pitch"), "{error}");
}

/// A mixture of two presets is one that nobody has chosen.
#[test]
fn of_two_presets_at_once_one_is_there_whole() {
    let [mut anna, mut ben] = [Rig::new("Anna"), Rig::without_project("Ben")];
    let track = anna
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let slot = anna.insert_instrument(track, Instrument::Sampler).unwrap();
    anna.share().unwrap();
    anna.until("Anna can copy the invitation", |anna| {
        anna.sharing().status == SharingStatus::Connected && anna.sharing().unsent == 0
    });
    ben.join(&anna.sharing().invite.clone().unwrap());
    let agree = |anna: &mut Rig, ben: &mut Rig| {
        until([anna, ben], "both have the same song", |[anna, ben]| {
            let is_done = |rig: &Rig| {
                rig.sharing().status == SharingStatus::Connected && rig.sharing().unsent == 0
            };
            is_done(anna) && is_done(ben) && anna.editor().document() == ben.editor().document()
        });
    };
    agree(&mut anna, &mut ben);
    let count = Instrument::Sampler.presets().len();
    for (n, m) in (0..count).map(|n| (n, (n + 5) % count)) {
        anna.load_preset(slot, n).unwrap();
        ben.load_preset(slot, m).unwrap();
        agree(&mut anna, &mut ben);
        let stands = |(id, _): (u16, f64)| (id, anna.knob(slot, id).unwrap());
        let of = |n| Instrument::Sampler.preset(n).unwrap();
        let now: Vec<_> = of(n).into_iter().map(stands).collect();
        assert!([of(n), of(m)].contains(&now), "{n} and {m}: {now:?}");
    }
}
