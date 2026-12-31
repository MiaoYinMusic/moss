//! What flattening a Summing Stack hands down to its players.

use super::*;
use crate::project::value::Birth;
use crate::tests::live_fields;
use crate::{Device, Loop, Performance};

fn moss_instrument(e: &mut Editor, name: &str) -> TrackId {
    let id = e.add_track(TrackKind::Instrument, name, None).unwrap();
    let synth = Device::Instrument {
        number: 0,
        name: "Synth".into(),
    };
    e.add_slot(id, synth, None, None).unwrap();
    id
}

fn at(e: &Editor, track: TrackId, start: Ticks) -> &crate::Clip {
    let mut clips = e.project().starting_at(track, start);
    let clip = clips.next().unwrap();
    assert!(clips.next().is_none());
    clip
}

fn performance(e: &Editor, tracks: &[TrackId]) -> Vec<Performance> {
    tracks
        .iter()
        .map(|&track| e.project().performance(track))
        .collect()
}

fn hears(e: &Editor, tracks: &[TrackId], key: u8, start: Ticks) -> Vec<TrackId> {
    tracks
        .iter()
        .copied()
        .filter(|&track| {
            e.project()
                .performance(track)
                .notes
                .iter()
                .any(|n| (n.start, n.end, n.key) == (start, start + BEAT, key))
        })
        .collect()
}

#[test]
fn flatten_keeps_the_sound_and_every_owner_can_go_on_editing() {
    offer_stack_regions();
    let mut band = Band::new(3);
    let anna = ["Keys", "Pad"].map(|name| owned_instrument(&mut band.editors[0], name).0);
    let ben = ["Strings", "Brass"].map(|name| owned_instrument(&mut band.editors[1], name).0);
    band.sync_all();
    let e = &mut band.editors[0];
    let moss = ["Synth", "Bass"].map(|name| moss_instrument(e, name));
    let roots = [
        e.create_track_stack(&[anna[0], ben[0]], StackKind::Folder, "Parts")
            .unwrap(),
        e.create_track_stack(&moss, StackKind::Summing, "Synths")
            .unwrap(),
        anna[1],
        ben[1],
    ];
    let [folder, inner, ..] = roots;
    let main = summing_stack(e, &roots);
    e.set_volume(main, -3.0).unwrap();

    let own = e.chords(anna[0], BAR, BAR);
    e.loop_clips(&[own], Loop::UntilNext).unwrap();
    e.chords(anna[0], 7 * BAR, BAR);
    let late = e.chords(anna[1], 9 * BAR, BAR);
    e.loop_clips(&[late], Loop::UntilNext).unwrap();
    e.chords(anna[1], 11 * BAR, BAR);
    let above = e.chords(main, 2 * BAR, BAR);
    e.loop_clips(&[above], Loop::UntilNext).unwrap();
    let split = e.chords(main, 5 * BAR, BAR);
    let cut = 5 * BAR + 2 * BEAT;
    let right = e.split_clips(&[split], cut).unwrap()[0];

    let takes = e
        .record_midi_takes(main, None, &two_takes(8 * BAR), Some(1))
        .unwrap();
    e.trim_left(&[(takes, 8 * BAR + BEAT)]).unwrap();
    e.set_clip_gain(&[takes], -5.0).unwrap();
    e.mute_clips(&[takes], true).unwrap();
    e.set_clip_colour(&[takes], Some(0x804020)).unwrap();
    e.rename_clips(&[takes], "Variations").unwrap();

    let original_source = source(e, above);
    let saved = e.project().clip(takes).unwrap().clone();
    let players = [anna, ben, moss].concat();
    band.sync_all();
    let e = &mut band.editors[0];
    let before = e.project().clone();
    let fields = live_fields(e);
    let heard = performance(e, &players);

    assert_eq!(e.flatten_track_stack(main).unwrap(), before.subtracks(main));
    let [flatten] = e.outgoing() else {
        panic!("expected one change");
    };
    let flatten = flatten.id;
    assert!(e.project().placed_on(main).is_empty());
    for id in [above, split, right, takes] {
        assert_eq!(e.document().value(id.0, Field::DELETED), &Value::Flag(true));
    }
    assert_eq!(e.project().track(main).unwrap().volume_db, -3.0);
    assert_eq!(e.project().track(inner).unwrap().output, Some(main));
    assert_eq!(e.project().track(anna[0]).unwrap().stack, Some(folder));
    assert_eq!(e.project().subtracks(inner), moss);
    assert!(moss.iter().all(|&id| e.project().placed_on(id).is_empty()));
    assert_eq!(performance(e, &players), heard);
    for &track in &players {
        let key = |p: &crate::Project| p.freeze_key_of(track).unwrap();
        assert_eq!(key(e.project()), key(&before));
    }

    assert_eq!(e.project().clip(own).unwrap().looped, Loop::Until(7 * BAR));
    assert_eq!(e.project().clip(late).unwrap().looped, Loop::UntilNext);
    let receivers = [anna[0], anna[1], ben[0], ben[1], inner];
    for track in receivers {
        let first = at(e, track, 2 * BAR);
        assert_eq!(
            (first.looped, first.repeats_until),
            (Loop::Until(5 * BAR), 5 * BAR)
        );
        assert_eq!(at(e, track, 5 * BAR).source, at(e, track, cut).source);

        let copy = at(e, track, saved.start);
        let folder = e.project().takes_of(copy).unwrap();
        assert_eq!(folder.takes.len(), 2);
        assert_eq!(copy.source_start, saved.source_start);
        assert_eq!(copy.source_end, saved.source_end);
        assert_eq!(
            (&copy.name, copy.colour, copy.gain_db, copy.muted),
            (&saved.name, saved.colour, saved.gain_db, true)
        );
    }
    let [keys, pad, strings, brass, synths] = receivers.map(|t| at(e, t, 2 * BAR).source);
    assert_eq!((pad, brass, synths), (keys, strings, original_source));
    assert_ne!(keys, strings);
    assert_ne!(keys, original_source);
    assert_ne!(strings, original_source);

    let after = e.project().clone();
    e.undo(UndoScope::Edits).unwrap();
    let [_, undo] = e.outgoing() else {
        panic!("expected one undo");
    };
    assert_eq!(undo.kind, ChangeKind::Undo(vec![flatten]));
    let undo = undo.id;
    assert_eq!(live_fields(e), fields);
    assert_eq!(performance(e, &players), heard);
    // Undo keeps the deleted sources and take members in the project for redo.
    let restored = e.project().clone();
    e.redo(UndoScope::Edits).unwrap();
    let [_, _, redo] = e.outgoing() else {
        panic!("expected one redo");
    };
    assert_eq!(redo.kind, ChangeKind::Redo(undo));
    assert_eq!(e.project(), &after);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project(), &restored);
    e.redo(UndoScope::Edits).unwrap();
    assert_eq!(e.project(), &after);
    band.sync_all();

    let edits = band.editors.iter_mut().zip([anna[0], ben[0], inner]);
    for (i, (e, track)) in edits.enumerate() {
        let notes = at(e, track, 2 * BAR).source;
        let ids = e
            .add_notes(notes, &[note(BEAT, BEAT, 90 + i as u8)])
            .unwrap();
        assert_eq!(ids.len(), 1);
    }
    band.sync_all();
    for (i, tracks) in [anna, ben, moss].into_iter().enumerate() {
        assert_eq!(
            hears(&band.editors[0], &players, 90 + i as u8, 2 * BAR + BEAT),
            tracks
        );
    }
}

#[test]
fn a_note_that_crosses_a_flatten_stays_on_the_tracks_of_whoever_flattens() {
    offer_stack_regions();
    for order in [[0, 1], [1, 0]] {
        for late in [0, 1] {
            for with_moss in [false, true] {
                let mut band = Band::new(2);
                let e = &mut band.editors[0];
                let anna = ["Keys", "Pad"].map(|name| owned_instrument(e, name).0);
                let (ben, _) = owned_instrument(&mut band.editors[1], "Strings");
                band.sync_all();
                let e = &mut band.editors[0];
                let moss: Vec<_> = if with_moss {
                    ["Synth", "Bass"]
                        .map(|name| moss_instrument(e, name))
                        .to_vec()
                } else {
                    Vec::new()
                };
                let players = [anna.as_slice(), &[ben], moss.as_slice()].concat();
                let main = summing_stack(e, &players);
                let clip = e.chords(main, 0, BAR);
                band.sync_all();
                assert_eq!(hears(&band.editors[0], &players, 90, BEAT), []);

                band.editors[late].set_clock_correction(60_000);
                let original = source(&band.editors[1], clip);
                band.editors[0].flatten_track_stack(main).unwrap();
                band.editors[1]
                    .add_notes(original, &[note(BEAT, BEAT, 90)])
                    .unwrap();
                let changes = [0, 1].map(|i| band.editors[i].outgoing()[0].id);
                assert_eq!(changes[0] > changes[1], late == 0);

                for who in order {
                    band.sync(who);
                    assert_eq!(band.editors[who].settle_crossings().unwrap().len(), 0);
                }
                band.sync_all();
                let expected = if with_moss { &moss[..] } else { &anna[..] };
                assert_eq!(
                    hears(&band.editors[0], &players, 90, BEAT).as_slice(),
                    expected
                );
            }
        }
    }
}

#[test]
fn an_alias_elsewhere_does_not_lock_what_was_handed_down() {
    offer_stack_regions();
    let mut band = Band::new(2);
    let anna = ["Keys", "Pad"].map(|name| owned_instrument(&mut band.editors[0], name).0);
    let (strings, _) = owned_instrument(&mut band.editors[1], "Strings");
    let ben = band.editors[1].me();
    band.sync_all();
    let e = &mut band.editors[0];
    let main = summing_stack(e, &anna);
    let above = e.chords(main, 0, BAR);
    let original = source(e, above);
    let cut = 2 * BEAT;
    e.split_clips(&[above], cut).unwrap();
    let alias = e.copy_clips(&[target(above, strings, 0)], true).unwrap()[0];
    assert_eq!(source(e, alias), original);
    let unrelated = e.chords(main, 2 * BAR, BAR);
    let unshared = source(e, unrelated);
    band.sync_all();

    let e = &mut band.editors[0];
    e.flatten_track_stack(main).unwrap();
    let copy = at(e, anna[0], 0).source;
    assert_ne!(copy, original);
    for track in anna {
        assert_eq!(
            [at(e, track, 0).source, at(e, track, cut).source],
            [copy; 2]
        );
        assert_eq!(at(e, track, 2 * BAR).source, unshared);
    }
    assert_eq!(source(e, alias), original);
    assert_eq!(e.notes_locked_by(original), Some(ben));
    assert_eq!(e.notes_locked_by(copy), None);
    e.add_notes(copy, &[note(0, BEAT, 90)]).unwrap();
    band.sync_all();
    assert_eq!(
        hears(&band.editors[0], &[anna[0], anna[1], strings], 90, 0),
        anna
    );
}

#[test]
fn flatten_does_not_lock_the_notes_of_an_alias_on_an_instrument_of_moss() {
    offer_stack_regions();
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let keys = owned_instrument(e, "Keys").0;
    let synth = moss_instrument(e, "Synth");
    let main = summing_stack(e, &[keys]);
    let above = e.chords(main, 0, BAR);
    let notes = source(e, above);
    e.copy_clips(&[target(above, synth, 0)], true).unwrap();
    e.flatten_track_stack(main).unwrap();
    assert_ne!(at(e, keys, 0).source, notes);
    band.sync_all();
    let ben = &mut band.editors[1];
    assert_eq!(at(ben, synth, 0).source, notes);
    ben.add_notes(notes, &[note(BEAT, BEAT, 90)]).unwrap();
}

#[test]
fn a_region_that_borrows_an_instrument_does_not_lock_what_was_handed_down() {
    offer_stack_regions();
    let mut band = Band::new(2);
    let keys = owned_instrument(&mut band.editors[0], "Keys").0;
    let (strings, _) = owned_instrument(&mut band.editors[1], "Strings");
    let bens = band.editors[1].chords(strings, 0, BAR);
    band.sync_all();
    let e = &mut band.editors[0];
    let main = summing_stack(e, &[keys]);
    let targets = [target(bens, keys, 2 * BAR), target(bens, main, 0)];
    let borrowed = e.copy_clips(&targets, true).unwrap()[0];
    let borrowed = e.project().clip(borrowed).unwrap();
    assert_eq!((borrowed.track, borrowed.sound_from), (keys, strings));
    let heard = performance(e, &[keys, strings]);
    e.flatten_track_stack(main).unwrap();
    assert_eq!(performance(e, &[keys, strings]), heard);
    let own = at(e, keys, 0).source;
    e.add_notes(own, &[note(BEAT, BEAT, 91)]).unwrap();
}

#[test]
fn a_held_note_stays_one_when_half_of_a_region_is_handed_down() {
    offer_stack_regions();
    for is_nested in [false, true] {
        let mut band = Band::new(2);
        let keys = owned_instrument(&mut band.editors[0], "Keys").0;
        let strings = owned_instrument(&mut band.editors[1], "Strings").0;
        band.sync_all();
        let ben = &mut band.editors[1];
        let root = match is_nested {
            true => summing_stack(ben, &[strings]),
            false => strings,
        };
        let main = summing_stack(ben, &[keys, root]);
        let clip = ben.chords(strings, 0, BAR);
        let notes = source(ben, clip);
        ben.add_notes(notes, &[note(0, BAR, 90)]).unwrap();
        let cut = 2 * BEAT;
        ben.split_clips(&[clip], cut).unwrap();
        ben.move_clips(&[target(clip, main, 0)]).unwrap();
        band.sync_all();

        let anna = &mut band.editors[0];
        let heard = performance(anna, &[keys, strings]);
        let held = |p: &Performance| p.notes.iter().find(|n| n.key == 90).unwrap().end;
        assert_eq!([held(&heard[0]), held(&heard[1])], [cut, BAR]);
        anna.flatten_track_stack(main).unwrap();
        assert_eq!(performance(anna, &[keys, strings]), heard);
        assert_eq!(at(anna, root, 0).source, notes);
        assert_eq!(at(anna, strings, cut).source, notes);

        let own = at(anna, keys, 0).source;
        assert_ne!(own, notes);
        anna.add_notes(own, &[note(BEAT, BEAT, 91)]).unwrap();
        band.sync_all();
    }
}

#[test]
fn flatten_without_a_player_is_refused() {
    offer_stack_regions();
    let mut e = editor(0);
    let audio = e.audio_track();
    let main = summing_stack(&mut e, &[audio]);
    let clip = e.chords(main, 0, BAR);
    e.loop_clips(&[clip], Loop::UntilNext).unwrap();
    e.take_outgoing();
    let document = e.document().clone();
    let before = e.project().clone();

    assert_eq!(
        e.flatten_track_stack(main).unwrap_err().to_string(),
        "No instrument in “Band” plays its regions. Delete them, or add an instrument first."
    );
    assert_eq!(e.document(), &document);
    assert_eq!(e.project(), &before);
    assert_eq!(e.take_outgoing(), []);

    // A bus with nothing inside is no stack any more.
    e.move_tracks_to(&[audio], None, None).unwrap();
    let refused = e.flatten_track_stack(main).unwrap_err();
    assert_eq!(refused.to_string(), "choose a track stack to flatten");
}

#[test]
fn flatten_gives_no_region_to_a_stack_inside_without_an_instrument() {
    offer_stack_regions();
    let mut e = editor(0);
    let (keys, audio) = (e.synth_track("Keys"), e.audio_track());
    let inner = summing_stack(&mut e, &[audio]);
    let main = summing_stack(&mut e, &[keys, inner]);
    e.chords(main, 0, BAR);
    e.flatten_track_stack(main).unwrap();
    let left: Vec<_> = e.project().clips().map(|c| (c.track, c.start)).collect();
    assert_eq!(left, [(keys, 0)]);
    super::super::check(&e);
}

#[test]
fn a_large_stack_still_flattens_in_one_change() {
    offer_stack_regions();
    // Session::flatten_track_stack uses moss_sharing::MAX_CHANGE.
    const LIMIT: usize = 4 * 1024 * 1024;
    const REGIONS: usize = 500;
    let mut e = editor(0);
    let tracks = e
        .group("Create Tracks", |e| {
            (0..64)
                .map(|_| e.add_track(TrackKind::Instrument, "Keys", None))
                .collect::<Result<Vec<_>, _>>()
        })
        .unwrap();
    let main = summing_stack(&mut e, &tracks);
    // Write the setup together so the layers are built only once.
    e.group("New MIDI Regions", |e| {
        for i in 0..REGIONS {
            let source = SourceId(e.new_id());
            let clip = ClipId(e.new_id());
            let birth = Birth::Midi {
                copied_from: None,
                signature: (4, 4),
            };
            e.put(source, Field::BIRTH, birth);
            e.put(source, Field::LENGTH, BAR);
            e.put(clip, Field::BIRTH, Birth::Clip);
            e.put(clip, Field::NAME, "Chords");
            e.put(clip, Field::SOURCE, Value::Object(source.0));
            let place = Placement {
                track: main,
                sound_from: main,
                at: i as Ticks * BAR,
                source_tick: 0,
                layer: 0,
            };
            e.put(clip, Field::PLACEMENT, place);
            e.put_note(source, &note(0, BEAT, 60))?;
            e.put_note(source, &note(BEAT, BEAT, 64))?;
        }
        Ok(())
    })
    .unwrap();
    e.take_outgoing();

    let promoted = e
        .group_within(LIMIT, "Flatten Track Stack", |e| {
            e.flatten_track_stack(main)
        })
        .unwrap();
    assert_eq!(promoted, tracks);
    let bytes = one_change(&mut e).to_bytes().len();
    assert!(bytes < LIMIT, "{bytes} bytes");
    assert!(e.project().placed_on(main).is_empty());
    for track in tracks {
        assert_eq!(e.project().placed_on(track).len(), REGIONS);
    }
}
