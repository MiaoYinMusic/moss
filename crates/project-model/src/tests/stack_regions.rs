//! Editing regions on the main track of a Summing Stack and reading their changes.

pub(super) mod crossings;
mod flatten;
mod rights;

use super::{BAR, BEAT, Band, editor, note, plugin, two_bars};
use crate::change::Write;
use crate::{
    Change, ChangeError, ChangeKind, ClipId, ClipTarget, EditError, Editor, Field, NewMidiTake,
    NoteCopies, Placement, SlotId, SourceId, StackKind, Ticks, TrackId, TrackKind, UndoScope,
    Value, newest_format, offer_stack_regions,
};

const NO_BUS_REGIONS: &str = "a bus has no regions; it plays what other tracks send into it";

fn instruments(e: &mut Editor) -> [TrackId; 2] {
    ["Keys", "Pad"].map(|name| e.add_track(TrackKind::Instrument, name, None).unwrap())
}

pub(super) fn summing_stack(e: &mut Editor, tracks: &[TrackId]) -> TrackId {
    e.create_track_stack(tracks, StackKind::Summing, "Band")
        .unwrap()
}

fn owned_instrument(e: &mut Editor, name: &str) -> (TrackId, SlotId) {
    let id = e.add_track(TrackKind::Instrument, name, None).unwrap();
    let slot = e.add_slot(id, plugin(name, true), None, None).unwrap();
    (id, slot)
}

pub(super) fn source(e: &Editor, clip: ClipId) -> SourceId {
    e.project().clip(clip).unwrap().source
}

pub(super) fn target(clip: ClipId, track: TrackId, start: Ticks) -> ClipTarget {
    ClipTarget { clip, track, start }
}

fn two_takes(start: Ticks) -> [NewMidiTake; 2] {
    [60, 64].map(|key| NewMidiTake {
        start,
        end: start + BAR,
        notes: vec![note(start, BEAT, key)],
        ..Default::default()
    })
}

pub(super) fn placed_on(e: &Editor, clip: ClipId, track: TrackId, at: Ticks) {
    let Value::Placement(place) = e.document().value(clip.0, Field::PLACEMENT) else {
        panic!("no placement was written for {clip:?}");
    };
    assert_eq!(
        (place.track, place.sound_from, place.at),
        (track, track, at)
    );
}

fn refused(result: Result<impl std::fmt::Debug, EditError>, why: &str) {
    assert!(
        matches!(&result, Err(EditError::WrongKind(text)) if *text == why),
        "{result:?}"
    );
}

#[test]
fn a_region_on_a_main_track_is_refused_until_it_is_offered() {
    let mut e = editor(0);
    let [keys, pad] = instruments(&mut e);
    let main = summing_stack(&mut e, &[keys]);
    let folder = e
        .create_track_stack(&[pad], StackKind::Folder, "Parts")
        .unwrap();
    let bus = e.add_track(TrackKind::Bus, "Return", None).unwrap();
    let audio = e.audio_track();
    let recording = e.add_recording(audio, two_bars(1), 0, 0, "Audio").unwrap();
    let clip = e.chords(keys, 0, BAR);
    let takes = e
        .record_midi_takes(keys, None, &two_takes(BAR), Some(1))
        .unwrap();
    let copied = e.project().clip(takes).unwrap().clone();
    let saved = e.project().saved_midi_takes(&copied);
    assert_eq!(saved.len(), 2);

    let copy = ClipTarget {
        clip,
        track: main,
        start: BAR,
    };
    let alias = ClipTarget {
        start: 2 * BAR,
        ..copy
    };
    let moved = ClipTarget {
        start: 3 * BAR,
        ..copy
    };
    let paste = |e: &mut Editor| {
        e.paste_midi_takes(&copied, &saved, &mut NoteCopies::default(), main, 4 * BAR)
    };
    let before = e.document().clone();
    e.take_outgoing();
    refused(e.add_midi_clip(main, 0, BAR, "Chords"), NO_BUS_REGIONS);
    refused(e.copy_clips(&[copy], false), NO_BUS_REGIONS);
    refused(e.copy_clips(&[alias], true), NO_BUS_REGIONS);
    refused(e.move_clips(&[moved]), NO_BUS_REGIONS);
    refused(paste(&mut e), NO_BUS_REGIONS);
    assert_eq!(e.document(), &before);
    assert_eq!(e.take_outgoing(), []);

    offer_stack_regions();
    for (track, why) in [
        (folder, "choose a subtrack for the region"),
        (bus, NO_BUS_REGIONS),
        (TrackId::OUTPUT, NO_BUS_REGIONS),
        (
            audio,
            "notes need a software instrument track; this is an audio track",
        ),
    ] {
        refused(e.add_midi_clip(track, 0, BAR, "Chords"), why);
    }
    let recording = ClipTarget {
        clip: recording,
        track: main,
        start: 0,
    };
    refused(e.move_clips(&[recording]), NO_BUS_REGIONS);
    refused(
        e.add_recording(main, two_bars(2), 0, 0, "Audio"),
        NO_BUS_REGIONS,
    );
    assert_eq!(e.document(), &before);
    assert_eq!(e.take_outgoing(), []);

    let new = e.add_midi_clip(main, 0, BAR, "Chords").unwrap();
    let [copy] = e.copy_clips(&[copy], false).unwrap().try_into().unwrap();
    let [alias] = e.copy_clips(&[alias], true).unwrap().try_into().unwrap();
    e.move_clips(&[moved]).unwrap();
    let pasted = paste(&mut e).unwrap();
    for (clip, start) in [
        (new, 0),
        (copy, BAR),
        (alias, 2 * BAR),
        (clip, 3 * BAR),
        (pasted, 4 * BAR),
    ] {
        placed_on(&e, clip, main, start);
    }
}

#[test]
fn whatever_is_written_a_main_track_borrows_no_instrument_and_has_no_recording() {
    offer_stack_regions();
    let mut e = editor(0);
    let keys = owned_instrument(&mut e, "Keys").0;
    let main = summing_stack(&mut e, &[keys]);
    let clip = e.chords(main, 0, BAR);
    let audio = e.audio_track();
    let recording = e.add_recording(audio, two_bars(1), 0, 0, "Loop").unwrap();
    e.group("Move Regions", |e| {
        for id in [clip, recording] {
            let place = Placement {
                track: main,
                sound_from: keys,
                source_tick: 0,
                at: 0,
                layer: 0,
            };
            e.put(id, Field::PLACEMENT, place);
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(e.project().clip(clip).unwrap().sound_from, main);
    assert_eq!(e.project().clip(recording), None);
    super::check(&e);
}

fn one_change(e: &mut Editor) -> Change {
    let [change] = e.take_outgoing().try_into().unwrap();
    change
}

fn take_back_a_placement() -> Change {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let tracks = instruments(anna);
    let main = summing_stack(anna, &tracks);
    let first = anna.chords(tracks[0], 0, BAR);
    let second = anna.split_clips(&[first], 2 * BEAT).unwrap()[0];
    let region = anna.add_midi_clip(main, BAR, BAR, "Chords").unwrap();
    band.sync_all();

    let anna = &mut band.editors[0];
    anna.group("Join Regions", |e| {
        e.join_clips(&[first, second])?;
        let Value::Placement(old) = e.document().value(region.0, Field::PLACEMENT) else {
            panic!("the main region has no placement");
        };
        let placement = Placement {
            at: 2 * BAR,
            ..*old
        };
        e.put(region, Field::PLACEMENT, placement);
        Ok(())
    })
    .unwrap();
    let join = anna.changes_since(0).next_back().unwrap().id;
    placed_on(anna, region, main, 2 * BAR);
    band.editors[1].delete_clips(&[first]).unwrap();
    band.sync(0);
    band.sync(1);
    band.sync(0);

    let anna = &mut band.editors[0];
    anna.settle_crossings().unwrap();
    placed_on(anna, region, main, BAR);
    anna.take_outgoing()
        .into_iter()
        .find(|change| change.takes_back() == Some(join))
        .unwrap()
}

#[test]
fn only_a_region_on_a_main_track_needs_the_newest_moss() {
    let mut e = editor(0);
    let [keys, pad] = instruments(&mut e);
    e.take_outgoing();

    offer_stack_regions();
    assert_eq!(newest_format(), 5);
    let main = summing_stack(&mut e, &[keys]);
    assert_eq!(one_change(&mut e).to_bytes()[0], 2);
    e.move_tracks_to(&[pad], Some(main), None).unwrap();
    assert_eq!(one_change(&mut e).to_bytes()[0], 2);
    let clip = e.add_midi_clip(pad, 0, BAR, "Chords").unwrap();
    assert_eq!(one_change(&mut e).to_bytes()[0], 1);
    e.move_tracks_to(&[pad], None, None).unwrap();
    assert_eq!(one_change(&mut e).to_bytes()[0], 2);
    assert_eq!(e.flatten_track_stack(main).unwrap(), [keys]);
    assert_eq!(one_change(&mut e).to_bytes()[0], 2);

    let main = summing_stack(&mut e, &[keys, pad]);
    assert_eq!(one_change(&mut e).to_bytes()[0], 2);
    let new = e.add_midi_clip(main, 0, BAR, "Chords").unwrap();
    let created = one_change(&mut e);
    e.undo(UndoScope::Edits).unwrap();
    let undone = one_change(&mut e);
    assert_eq!(undone.kind, ChangeKind::Undo(vec![created.id]));
    assert_eq!(undone.to_bytes()[0], 1);
    assert_eq!(
        e.document().value(new.0, Field::DELETED),
        &Value::Flag(true)
    );

    e.move_clips(&[ClipTarget {
        clip,
        track: main,
        start: BAR,
    }])
    .unwrap();
    let moved = one_change(&mut e);
    let document = e.document().clone();
    e.undo(UndoScope::Edits).unwrap();
    let unmoved = one_change(&mut e);
    assert_eq!(unmoved.kind, ChangeKind::Undo(vec![moved.id]));
    assert_eq!(unmoved.to_bytes()[0], 1);
    placed_on(&e, clip, pad, 0);

    let recorded = e
        .group("Record", |e| {
            let start = 2 * BAR;
            let clip = e.record_midi_takes(keys, None, &two_takes(start), Some(1))?;
            e.move_clips(&[ClipTarget {
                clip,
                track: main,
                start,
            }])?;
            Ok(clip)
        })
        .unwrap();
    placed_on(&e, recorded, main, 2 * BAR);
    let take = one_change(&mut e);
    assert!(take.writes.iter().any(|write| write.field == Field::NOTES));

    // Redo cannot put a region where the project cannot show it yet.
    let mut redo = e
        .new_change(ChangeKind::Redo(unmoved.id), "Redo Move Region")
        .unwrap();
    redo.writes.push(Write {
        object: clip.0,
        field: Field::PLACEMENT,
        value: document.value(clip.0, Field::PLACEMENT).clone(),
        origin: Some(moved.id),
    });
    let mut bytes = vec![
        created.to_bytes(),
        moved.to_bytes(),
        take.to_bytes(),
        take_back_a_placement().to_bytes(),
    ];
    let bytes = std::thread::spawn(move || {
        assert_eq!(newest_format(), 4);
        redo.finish(redo.seen, &document);
        bytes.push(redo.to_bytes());
        for bytes in &bytes {
            assert_eq!(bytes[0], 5);
            assert_eq!(Change::from_bytes(bytes), Err(ChangeError::TooNew));
        }
        bytes
    })
    .join()
    .unwrap();

    for bytes in bytes {
        assert_eq!(Change::from_bytes(&bytes).unwrap().to_bytes(), bytes);
    }
    assert_eq!(Change::from_bytes(&[0]), Err(ChangeError::TooNew));
}
