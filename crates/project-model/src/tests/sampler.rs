//! What a Sampler knows of its zones, besides their settings.

use crate::tests::*;
use crate::{SliceEdit, SliceMapping, SlotId, Sound, UndoScope, Zone, ZoneId};

fn sampler(e: &mut Editor) -> (TrackId, SlotId) {
    let track = e.synth_track("Loops");
    let old = e.project().instrument(track).unwrap().id;
    let device = Device::Instrument {
        number: 2,
        name: "Sampler".into(),
    };
    (track, e.replace_slot(old, device, None).unwrap())
}

fn looped() -> Zone {
    Zone {
        sustain: Some((100, 9100)),
        crossfade: 700,
        ..Zone::new(hash(77), 48000)
    }
}

/// As 0.2.13 makes it.
fn old_zone(e: &mut Editor, slot: SlotId, zone: Zone) -> ZoneId {
    e.edit(crate::ChangeKind::Edit, "Add Sample", |e| {
        Ok(e.create_zone(slot, zone))
    })
    .unwrap()
}

fn sounds(e: &Editor, slot: SlotId) -> Vec<Sound> {
    e.project().sounds(slot).collect()
}

/// Without the zone itself.
fn loops(sound: Sound) -> (bool, Option<bool>) {
    (sound.bounce, sound.release)
}

#[test]
fn another_file_forgets_how_the_loop_of_the_old_one_was_played() {
    let mut e = editor(0);
    let (_, slot) = sampler(&mut e);
    let old = old_zone(&mut e, slot, looped());
    assert_eq!(e.project().sound(old).unwrap().release, None);
    let other = Zone::new(hash(78), 24_000);
    e.replace_sample(old, other, "Other.wav").unwrap();
    let sound = e.project().sound(old).unwrap();
    assert_eq!((sound.bounce, sound.release), (false, Some(true)));
}

#[test]
fn only_a_new_zone_says_how_it_loops() {
    let mut band = Band::new(1);
    let e = &mut band.editors[0];
    let (_, slot) = sampler(e);
    let old = old_zone(e, slot, looped());
    let new = e.add_zone(slot, looped()).unwrap();
    let of = |e: &Editor, id| loops(e.project().sound(id).unwrap());
    assert_eq!(of(e, old), (false, None));
    assert_eq!(of(e, new), (false, Some(true)));
    // Its other settings leave it as it is.
    let louder = Zone {
        gain_db: 3.,
        ..looped()
    };
    e.change_zone(old, louder).unwrap();
    assert_eq!(of(e, old), (false, None));
    e.set_loop_release(old, false).unwrap();
    e.set_loop_bounce(old, true).unwrap();
    assert_eq!(of(e, old), (true, Some(false)));
    e.undo(UndoScope::Edits).unwrap();
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(of(e, old), (false, None));
    check(e);
}

#[test]
fn a_copy_of_a_track_loops_like_the_original() {
    let mut band = Band::new(1);
    let e = &mut band.editors[0];
    let (track, slot) = sampler(e);
    old_zone(e, slot, looped());
    let named = e.add_named_zone(slot, looped(), "pad.wav").unwrap();
    e.set_loop_bounce(named, true).unwrap();
    let copy = e.duplicate_track(track, |_| true).unwrap();
    let copy = e.project().instrument(copy).unwrap().id;
    let all = |slot| -> Vec<_> {
        let sounds = sounds(e, slot).into_iter();
        let mut all: Vec<_> = sounds
            .map(|it| (loops(it), e.zone_name(it.id).map(str::to_owned), it.zone))
            .collect();
        all.sort_by_key(|(loops, ..)| *loops);
        all
    };
    assert_eq!(all(copy), all(slot));
    assert_eq!(all(copy).len(), 2);
    let ids = |slot| sounds(e, slot).iter().map(|it| it.id).collect::<Vec<_>>();
    assert!(ids(copy).iter().all(|id| !ids(slot).contains(id)));
    check(e);
}

#[test]
fn two_people_can_change_a_loop_and_how_it_runs() {
    let mut band = Band::new(2);
    let (_, slot) = sampler(&mut band.editors[0]);
    let zone = band.editors[0].add_zone(slot, looped()).unwrap();
    band.sync_all();
    let shorter = Zone {
        sustain: Some((100, 5100)),
        ..looped()
    };
    band.editors[0].change_zone(zone, shorter).unwrap();
    band.editors[1].set_loop_bounce(zone, true).unwrap();
    band.editors[1].set_loop_release(zone, false).unwrap();
    band.sync_all();
    let sound = Sound {
        id: zone,
        zone: shorter,
        bounce: true,
        release: Some(false),
        turn_of: None,
    };
    assert_eq!(sounds(&band.editors[1], slot), [sound]);
}

/// A snare with two more recordings that take turns with it.
fn snare(e: &mut Editor, slot: SlotId) -> [ZoneId; 3] {
    let zone = Zone {
        keys: (38, 40),
        velocities: (1, 90),
        choke: 3,
        ..Zone::new(hash(80), 48000)
    };
    let first = e.add_named_zone(slot, zone, "Snare 1").unwrap();
    let [second, third] = [81, 82].map(|file| {
        let turn = Zone::new(hash(file), 24000);
        let name = format!("Snare {}", file - 79);
        e.add_round_robin(first, turn, &name).unwrap()
    });
    [first, second, third]
}

#[test]
fn recordings_that_take_turns_play_on_the_keys_of_the_first() {
    let mut band = Band::new(1);
    let e = &mut band.editors[0];
    let (_, slot) = sampler(e);
    let [first, second, third] = snare(e, slot);
    let all = sounds(e, slot);
    assert_eq!(all.len(), 3);
    for sound in &all {
        let zone = sound.zone;
        assert_eq!((zone.keys, zone.velocities), ((38, 40), (1, 90)));
        assert_eq!((zone.choke, sound.release), (3, Some(true)));
    }
    let turns = |e: &Editor| -> Vec<_> { e.project().turns_of(first).map(|it| it.id).collect() };
    assert_eq!(turns(e), [second, third]);
    assert_eq!(e.zone_name(third), Some("Snare 3"));
    // Versions up to 0.2.14 see only this, and that is what the panel lists.
    let zones: Vec<_> = e.project().zones(slot).map(|(id, _)| id).collect();
    assert_eq!(zones, [first]);
    let moved = Zone {
        keys: (50, 50),
        ..*e.project().zone(first).unwrap().1
    };
    e.change_zone(first, moved).unwrap();
    assert!(sounds(e, slot).iter().all(|it| it.zone.keys == (50, 50)));
    // One more for the second is one more for the first.
    let fourth = Zone::new(hash(83), 24000);
    let fourth = e.add_round_robin(second, fourth, "").unwrap();
    assert_eq!(turns(e), [second, third, fourth]);
    for _ in 4..crate::MOST_TURNS {
        e.add_round_robin(first, moved, "").unwrap();
    }
    assert!(e.add_round_robin(first, moved, "").is_err());
    check(e);
}

/// The keys on which a recording sounds as in its file, and those that play it.
fn roots(e: &Editor, slot: SlotId) -> Vec<(u8, (u8, u8))> {
    let sounds = sounds(e, slot).into_iter();
    sounds.map(|it| (it.zone.root, it.zone.keys)).collect()
}

/// Another recording of what a zone plays, as the session and an agent add it.
fn alternate(e: &mut Editor, first: ZoneId, file: u8) -> ZoneId {
    let zone = e.project().sound(first).unwrap().zone;
    let turn = zone.taking_turns(Zone::new(hash(file), 24000));
    e.add_round_robin(first, turn, "").unwrap()
}

#[test]
fn recordings_that_take_turns_stay_in_tune_when_the_first_gets_another_key() {
    let mut band = Band::new(1);
    let e = &mut band.editors[0];
    let (_, slot) = sampler(e);
    let first = Zone::new(hash(80), 48000);
    let first = e.add_chromatic_zone(slot, first, "").unwrap();
    let other = alternate(e, first, 81);
    // The next sample gets a key of its own, and so does this one.
    let next = Zone::new(hash(90), 48000);
    let next = e.add_chromatic_zone(slot, next, "").unwrap();
    let [low, high] = [(48, (48, 48)), (49, (49, 49))];
    assert_eq!(roots(e, slot), [low, low, high]);
    e.remove_zone(next).unwrap();
    e.edit_slices(first, SliceEdit::Key(70)).unwrap();
    assert_eq!(roots(e, slot), [(70, (70, 70)); 2]);
    // What it is beside that pitch stays its own.
    let zone = e.project().sound(other).unwrap().zone;
    e.change_zone(other, Zone { cents: 30., ..zone }).unwrap();
    let cents: Vec<_> = sounds(e, slot).iter().map(|it| it.zone.cents).collect();
    assert_eq!(cents, [0., 30.]);
    check(e);
}

#[test]
fn a_new_cut_leaves_the_alternates_of_later_slices_in_tune() {
    let mut band = Band::new(1);
    let e = &mut band.editors[0];
    let (_, slot) = sampler(e);
    let whole = e.add_zone(slot, Zone::new(hash(1), 48000)).unwrap();
    let cut = SliceEdit::Cut(vec![12000, 24000], 36, SliceMapping::Chromatic);
    let set = e.edit_slices(whole, cut).unwrap();
    alternate(e, set[2].0, 2);
    let insert = SliceEdit::Insert(6000, SliceMapping::Chromatic);
    e.edit_slices(set[0].0, insert).unwrap();
    let mut roots = roots(e, slot);
    roots.sort_unstable();
    let wanted = [36, 37, 38, 39, 39].map(|key| (key, (key, key)));
    assert_eq!(roots, wanted);
}

#[test]
fn an_alternate_and_a_new_key_at_once_are_in_tune() {
    let mut band = Band::new(2);
    let (_, slot) = sampler(&mut band.editors[0]);
    let first = band.editors[0].add_zone(slot, looped()).unwrap();
    band.sync_all();
    alternate(&mut band.editors[1], first, 81);
    let moved = Zone {
        root: 50,
        keys: (50, 50),
        ..looped()
    };
    band.editors[0].change_zone(first, moved).unwrap();
    band.sync_all();
    for e in &band.editors {
        assert_eq!(roots(e, slot), [(50, (50, 50)); 2]);
    }
}

#[test]
fn a_removed_zone_takes_its_alternates_along() {
    let mut band = Band::new(2);
    let (_, slot) = sampler(&mut band.editors[0]);
    let [first, second, _] = snare(&mut band.editors[0], slot);
    band.sync_all();
    let e = &mut band.editors[0];
    e.remove_zone(second).unwrap();
    assert_eq!(sounds(e, slot).len(), 2);
    e.remove_zone(first).unwrap();
    assert_eq!(sounds(e, slot), []);
    assert!(e.project().files_heard().is_empty());
    assert!(e.change_zone(second, looped()).is_err());
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(sounds(e, slot).len(), 2);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(sounds(e, slot).len(), 3);
    band.sync_all();
    assert_eq!(sounds(&band.editors[1], slot).len(), 3);
}

#[test]
fn undo_of_a_sample_names_who_added_recordings_to_it() {
    let mut band = Band::new(2);
    let (_, slot) = sampler(&mut band.editors[0]);
    let first = band.editors[0].add_zone(slot, looped()).unwrap();
    let added = band.editors[0].history().last().unwrap().id;
    band.sync_all();
    let turn = Zone::new(hash(81), 24000);
    band.editors[1].add_round_robin(first, turn, "").unwrap();
    band.sync_all();
    let error = band.editors[0].undo_changes(&[added]);
    let Err(crate::EditError::UndoBlocked { who, .. }) = error else {
        panic!("{error:?}");
    };
    assert_eq!(who, person(1).name);
    // With the recording gone nothing is in the way.
    band.editors[1].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    band.editors[0].undo_changes(&[added]).unwrap();
}

#[test]
fn an_alternate_can_be_trimmed_and_not_sliced() {
    let mut band = Band::new(1);
    let e = &mut band.editors[0];
    let (_, slot) = sampler(e);
    let [first, second, _] = snare(e, slot);
    let shorter = Zone {
        end: 12000,
        ..*e.project().zone(second).unwrap().1
    };
    e.change_zone(second, shorter).unwrap();
    assert_eq!(e.project().sound(second).unwrap().zone.end, 12000);
    assert_eq!(e.project().zone(first).unwrap().1.end, 48000);
    let cut = || SliceEdit::Cut(vec![6000], 60, SliceMapping::Chromatic);
    assert!(e.slice_set(second).is_err());
    for id in [first, second] {
        assert!(e.edit_slices(id, cut()).is_err());
    }
    assert!(e.edit_slices(first, SliceEdit::Key(70)).is_ok());
    assert_eq!(sounds(e, slot)[1].zone.keys, (70, 70));
    check(e);
}

#[test]
fn a_copy_of_a_track_takes_turns_by_itself() {
    let mut band = Band::new(1);
    let e = &mut band.editors[0];
    let (track, slot) = sampler(e);
    let [first, ..] = snare(e, slot);
    let copy = e.duplicate_track(track, |_| true).unwrap();
    let copy = e.project().instrument(copy).unwrap().id;
    e.remove_zone(first).unwrap();
    let all = sounds(e, copy);
    let files: Vec<_> = all.iter().map(|it| it.zone.file).collect();
    assert_eq!(files, [80, 81, 82].map(hash));
    let of = [None, Some(all[0].id), Some(all[0].id)];
    assert_eq!(all.iter().map(|it| it.turn_of).collect::<Vec<_>>(), of);
    check(e);
}

#[test]
fn a_template_and_the_list_of_files_have_all_that_take_turns() {
    let mut band = Band::new(1);
    let e = &mut band.editors[0];
    let (_, slot) = sampler(e);
    let ids = snare(e, slot);
    let of = |file| {
        let mut files = e.audio_files().into_iter();
        files.find(|it| it.file == hash(file)).unwrap()
    };
    assert_eq!(of(81).name, "Snare 2");
    assert_eq!(of(81).zones, [ids[1]]);
    let files = e.snapshot().unwrap().files().clone();
    assert!([80, 81, 82].iter().all(|file| files.contains(&hash(*file))));
}

#[test]
fn two_samples_that_know_their_pitch_get_a_key_each() {
    let mut band = Band::new(1);
    let e = &mut band.editors[0];
    let (_, slot) = sampler(e);
    for (file, root, cents) in [(1, 45, 12.), (2, 70, -31.)] {
        let zone = Zone {
            root,
            cents,
            ..Zone::new(hash(file), 48000)
        };
        e.add_chromatic_zone(slot, zone, "").unwrap();
        if file == 1 {
            assert_eq!(sounds(e, slot)[0].zone, zone);
        }
    }
    let zones = sounds(e, slot).into_iter().map(|it| it.zone);
    let places: Vec<_> = zones.map(|it| (it.root, it.keys, it.cents)).collect();
    assert_eq!(places, [(48, (48, 48), 12.), (49, (49, 49), -31.)]);
}
