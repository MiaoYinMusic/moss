//! Two people change the same project at the same time. Each row of the table in
//! COLLABORATION.md, section 4, is a test.

use super::*;
use crate::{Agent, ClipTarget, EditError, TimeSignature, UndoScope};

/// Anna has a region on a track of her own, and Ben has seen it.
fn band() -> (Band, TrackId, ClipId) {
    let mut band = Band::new(2);
    let track = band.editors[0].synth_track("Serum");
    let clip = band.editors[0].chords(track, 0, 4 * BAR);
    band.sync_all();
    (band, track, clip)
}

fn to(clip: ClipId, track: TrackId, start: Ticks) -> ClipTarget {
    ClipTarget { clip, track, start }
}

#[test]
fn both_drag_the_same_region_and_the_later_place_wins() {
    let (mut band, track, clip) = band();
    let other = band.editors[1].synth_track("Korg");
    band.sync_all();
    band.editors[0]
        .move_clips(&[to(clip, track, 3 * BAR)])
        .unwrap();
    band.editors[1]
        .move_clips(&[to(clip, other, 7 * BAR)])
        .unwrap();
    // Ben's clock is later by one step.
    band.sync_all();
    let placed = band.editors[0].project().clip(clip).unwrap();
    assert_eq!((placed.track, placed.start), (other, 7 * BAR));
}

#[test]
fn one_trims_the_left_edge_and_one_the_right() {
    let (mut band, _, clip) = band();
    band.editors[0].trim_left(&[(clip, BAR)]).unwrap();
    band.editors[1].trim_right(&[(clip, 3 * BAR)]).unwrap();
    band.sync_all();
    assert_eq!(band.editors[0].span(clip), (BAR, 3 * BAR));
}

#[test]
fn one_drags_and_one_trims_or_changes_the_gain() {
    let (mut band, track, clip) = band();
    band.editors[0]
        .move_clips(&[to(clip, track, 4 * BAR)])
        .unwrap();
    band.editors[1].trim_left(&[(clip, BAR)]).unwrap();
    band.editors[1].set_clip_gain(&[clip], -6.0).unwrap();
    band.sync_all();
    // The notes are where Anna has put them, without the bar that Ben cut off.
    assert_eq!(band.editors[0].span(clip), (5 * BAR, 8 * BAR));
    assert_eq!(band.editors[0].project().clip(clip).unwrap().gain_db, -6.0);
}

#[test]
fn what_lies_before_the_start_of_the_song_stays_hidden_when_dragged() {
    let mut band = Band::new(2);
    let track = band.editors[0].audio_track();
    let take = NewRecording {
        follow_tempo: true,
        ..two_bars(1)
    };
    let clip = band.editors[0]
        .add_recording(track, take, 3 * BAR, 4 * BAR, "Take")
        .unwrap();
    band.sync_all();
    band.editors[0].move_clips(&[to(clip, track, 0)]).unwrap();
    band.editors[1].trim_left(&[(clip, 3 * BAR)]).unwrap();
    band.sync_all();
    let anna = &mut band.editors[0];
    let shown = anna.span(clip);
    assert_eq!(shown.0, 0);
    let target = to(clip, track, 8 * BAR);
    anna.move_clips(&[target]).unwrap();
    assert_eq!(anna.span(clip), (8 * BAR, 8 * BAR + shown.1));
}

#[test]
fn both_trim_until_nothing_is_left() {
    let (mut band, _, clip) = band();
    band.editors[0].trim_left(&[(clip, 3 * BAR)]).unwrap();
    band.editors[1].trim_right(&[(clip, BAR)]).unwrap();
    band.sync_all();
    let (start, end) = band.editors[0].span(clip);
    assert!(start == 3 * BAR && end > start, "still there to be pulled");
}

#[test]
fn one_deletes_and_one_edits() {
    let (mut band, _, clip) = band();
    band.editors[0].delete_clips(&[clip]).unwrap();
    band.editors[1].rename_clips(&[clip], "Verse").unwrap();
    band.sync_all();
    assert!(band.editors[1].project().clip(clip).is_none());
    // The edit is not lost: it is there when the region comes back.
    band.editors[0].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    assert_eq!(band.editors[1].project().clip(clip).unwrap().name, "Verse");
}

#[test]
fn a_region_put_on_a_deleted_track_comes_back_with_the_track() {
    let mut band = Band::new(2);
    let track = band.editors[0].audio_track();
    band.sync_all();
    band.editors[0].delete_tracks(&[track]).unwrap();
    let clip = band.editors[1]
        .add_recording(track, two_bars(1), 0, 0, "Take")
        .unwrap();
    band.sync_all();
    assert!(band.editors[1].project().clip(clip).is_none());
    band.editors[0].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    assert_eq!(band.editors[0].span(clip), (0, 2 * BAR));
}

#[test]
fn both_split_the_same_region() {
    let (mut band, track, clip) = band();
    let before = band.editors[0].project().performance(track);
    band.editors[0].split_clips(&[clip], BAR).unwrap();
    band.editors[1].split_clips(&[clip], 2 * BAR).unwrap();
    band.sync_all();
    let project = band.editors[0].project();
    let mut edges: Vec<_> = project.clips().map(|c| (c.start, c.end())).collect();
    edges.sort_unstable();
    // Two right halves overlap, but what they share sounds once.
    assert_eq!(edges.len(), 3);
    for cut in [BAR, 2 * BAR] {
        assert!(edges.iter().any(|(start, _)| *start == cut), "{edges:?}");
    }
    assert_eq!(project.performance(track), before);
}

#[test]
fn both_choose_an_instrument_for_the_same_track() {
    let mut band = Band::new(2);
    let track = band.editors[0]
        .add_track(TrackKind::Instrument, "", None)
        .unwrap();
    band.sync_all();
    for (i, name) in ["Serum", "Korg"].iter().enumerate() {
        band.editors[i]
            .add_slot(track, plugin(name, true), None, None)
            .unwrap();
    }
    band.sync_all();
    let slots = band.editors[0].project().slots(track);
    assert_eq!(slots.len(), 1);
    assert_eq!(slots[0].device.name(), "Korg");
}

#[test]
fn both_set_the_same_time_signature() {
    let mut band = Band::new(2);
    band.editors[0]
        .set_signature(BAR, TimeSignature::new(3, 4))
        .unwrap();
    band.editors[1]
        .set_signature(BAR, TimeSignature::new(7, 8))
        .unwrap();
    band.sync_all();
    let bars = band.editors[0].project().bars();
    assert_eq!(bars.signatures().len(), 2);
    assert_eq!(bars.signature_at(BAR), TimeSignature::new(7, 8));
}

#[test]
fn a_wrong_clock_does_not_stop_the_others() {
    let mut band = Band::new(2);
    // Ten years ahead.
    band.editors[0].set_clock_correction(10 * 365 * 86_400_000);
    band.editors[0].rename_project("From the future").unwrap();
    band.sync_all();
    band.editors[1].rename_project("Now").unwrap();
    band.sync_all();
    assert_eq!(band.editors[0].project().name(), "Now");
}

#[test]
fn an_instrument_belongs_to_whoever_added_it() {
    let (mut band, track, clip) = band();
    let eq = band.editors[0]
        .add_slot(track, plugin("EQ", false), None, None)
        .unwrap();
    band.sync_all();
    let [anna, ben] = band.editors.as_mut_slice() else {
        unreachable!()
    };
    let synth = ben.project().instrument(track).unwrap().id;
    let source = ben.project().clip(clip).unwrap().source;
    assert_eq!(ben.notes_locked_by(source), Some(anna.me()));
    assert_eq!(ben.slot_locked_by(synth), Some(anna.me()));
    assert_eq!(anna.notes_locked_by(source), None);

    let before = ben.document().clone();
    let first = ben.project().notes(source)[0].id;
    let drop_in = |ben: &mut Editor| ben.add_slot(track, plugin("Korg", true), None, None);
    let refused = [
        ben.add_notes(source, &[note(0, 1, 1)]).map(drop),
        ben.move_notes(source, &[first], 1, 0),
        ben.delete_notes(source, &[first]),
        ben.add_midi_clip(track, 0, BAR, "").map(drop),
        ben.record_midi(track, Some(clip), 0, BAR, &[], &[])
            .map(drop),
        ben.set_slot_state(synth, hash(1)),
        ben.remove_slot(synth),
        ben.bypass_slot(synth, true),
        drop_in(ben).map(drop),
        ben.set_slot_state(eq, hash(1)),
        ben.move_slot(eq, track, 0),
    ];
    for result in refused {
        let error = result.unwrap_err();
        assert!(matches!(error, EditError::Locked { .. }), "{error}");
        assert!(error.to_string().contains("Anna"), "{error}");
    }
    assert_eq!(*ben.document(), before);

    // Everything else is open to all, also switching off an effect.
    ben.bypass_slot(eq, true).unwrap();
    ben.remove_slot(eq).unwrap();
    ben.split_clips(&[clip], BAR).unwrap();
    ben.set_volume(track, -3.0).unwrap();

    ben.take_over_slots(&[synth]).unwrap();
    ben.add_notes(source, &[note(0, 1, 1)]).unwrap();
    band.sync_all();
    assert!(matches!(
        band.editors[0].set_slot_state(synth, hash(1)),
        Err(EditError::Locked { .. })
    ));
}

#[test]
fn what_is_rendered_together_changes_hands_together() {
    let (mut band, track, _) = band();
    let add = |editor: &mut Editor, name| {
        let slot = editor.add_slot(track, plugin(name, false), None, None);
        slot.unwrap()
    };
    let eq = add(&mut band.editors[0], "EQ");
    let off = add(&mut band.editors[0], "Delay");
    band.editors[0].bypass_slot(off, true).unwrap();
    let reverb = add(&mut band.editors[0], "Reverb");
    band.sync_all();
    let own = add(&mut band.editors[1], "Tape");
    band.sync_all();
    let late = add(&mut band.editors[0], "Limiter");
    band.sync_all();

    let synth = band.editors[0].project().instrument(track).unwrap().id;
    let with = |project: &Project, slot| -> Vec<_> {
        let slots = project.taken_with(slot).into_iter();
        slots.map(|slot| slot.id).collect()
    };
    let project = band.editors[1].project();
    let all = [synth, eq, off, reverb];
    for slot in all {
        assert_eq!(with(project, slot), all);
    }
    for slot in [own, late] {
        assert_eq!(with(project, slot), [slot]);
    }
    // Nobody hears it, so it does not stand between the others.
    band.editors[1].take_over_slots(&[off]).unwrap();
    assert_eq!(with(band.editors[1].project(), reverb), [synth, eq, reverb]);

    let before = band.editors[1].project().clone();
    band.editors[1].take_over_slots(&all).unwrap();
    band.sync_all();
    let label = band.editors[1].undo_label(UndoScope::Edits);
    assert_eq!(label, Some("Take Over Serum"));
    let project = band.editors[0].project();
    assert!(
        (project.slots(track).iter())
            .all(|slot| slot.id == late || slot.owner == Some(band.editors[1].me()))
    );
    band.editors[1].undo(UndoScope::Edits).unwrap();
    assert_eq!(*band.editors[1].project(), before);
}

#[test]
fn notes_keep_their_instrument_where_the_mover_cannot_play_them() {
    let (mut band, track, clip) = band();
    let korg = band.editors[1].synth_track("Korg");
    band.sync_all();
    let ben = &mut band.editors[1];
    ben.move_clips(&[to(clip, korg, 0)]).unwrap();
    let moved = ben.project().clip(clip).unwrap();
    assert_eq!((moved.track, moved.sound_from), (korg, track));
    assert_eq!(ben.project().borrowed_instruments(korg), [track]);
    assert!(ben.project().performance(korg).notes.is_empty());
    let borrowed = ben.project().performance_from(korg, track);
    assert_eq!(borrowed.notes.len(), 16);
    // So his track sounds different when she turns a knob.
    let serum = ben.project().instrument(track).unwrap().id;
    band.sync_all();
    band.editors[1].take_dirty();
    band.editors[0].set_slot_state(serum, hash(1)).unwrap();
    band.sync_all();
    assert!(band.editors[1].take_dirty().tracks.contains(&korg));

    // It is still hers when the track is gone, and she can take it back.
    band.sync_all();
    band.editors[1].delete_tracks(&[track]).unwrap();
    band.sync_all();
    let anna = &mut band.editors[0];
    assert!(anna.project().instrument(track).is_some());
    let diva = anna.synth_track("Diva");
    anna.move_clips(&[to(clip, diva, 0)]).unwrap();
    assert_eq!(anna.project().clip(clip).unwrap().sound_from, diva);
}

#[test]
fn halves_with_different_instruments_are_not_joined() {
    let (mut band, track, clip) = band();
    let empty = band.editors[0]
        .add_track(TrackKind::Instrument, "", None)
        .unwrap();
    let right = band.editors[0].split_clips(&[clip], BAR).unwrap()[0];
    band.sync_all();
    // Ben cannot play Anna's instrument, so his half goes on using it.
    band.editors[1].move_clips(&[to(clip, empty, 0)]).unwrap();
    band.sync_all();
    let anna = &mut band.editors[0];
    anna.move_clips(&[to(right, empty, BAR)]).unwrap();
    let sounds = |id| anna.project().clip(id).unwrap().sound_from;
    assert_eq!((sounds(clip), sounds(right)), (track, empty));
    assert!(anna.join_clips(&[clip, right]).is_err());
}

#[test]
fn an_agent_is_another_author() {
    let (mut band, _, clip) = band();
    let anna = &mut band.editors[0];
    anna.rename_clips(&[clip], "Mine").unwrap();
    let claude = Agent {
        task: 1,
        name: "Claude".into(),
    };
    anna.set_agent(Some(claude));
    anna.set_clip_gain(&[clip], -3.0).unwrap();
    anna.mute_clips(&[clip], true).unwrap();
    anna.set_agent(None);
    let history = anna.history();
    let [.., gain, mute] = history.as_slice() else {
        panic!()
    };
    assert_eq!(anna.author_name(&mute.author), "Claude, for You");
    let task = [gain.id, mute.id];

    // Cmd-Z takes back what Anna did herself.
    assert_eq!(anna.undo(UndoScope::Edits).unwrap(), "Rename Region");
    assert!(anna.project().clip(clip).unwrap().muted);
    anna.set_clip_gain(&[clip], -9.0).unwrap();
    anna.undo_changes(&task).unwrap();
    let undone = anna.project().clip(clip).unwrap();
    assert_eq!((undone.muted, undone.gain_db), (false, 0.0));
    assert!(
        anna.history()
            .iter()
            .any(|h| h.id == mute.id && h.is_undone)
    );

    // Ben's work on top of it makes it fail, whole.
    band.sync_all();
    assert!(band.editors[1].undo_changes(&task).is_err(), "not his");
}

#[test]
fn going_online_again_sends_only_what_is_missing() {
    let (mut band, _, clip) = band();
    let count = band.server.len();
    band.editors[1].rename_clips(&[clip], "A").unwrap();
    let unsent: Vec<_> = band.editors[1].unsent().map(|c| c.id).collect();
    assert_eq!(unsent.len(), 1);
    band.sync_all();
    assert_eq!(band.server.len(), count + 1);
    assert_eq!(band.editors[1].unsent().count(), 0);
    assert_eq!(band.editors[1].seen(), count as u64 + 1);
}

#[test]
fn an_early_acknowledgement_does_not_hide_what_is_still_missing() {
    // Ben's change got to the server first, but Anna hears about hers first.
    let mut anna = editor(0);
    let mut ben = editor(1);
    let annas = anna.take_outgoing().remove(0);
    let bens = ben.take_outgoing().remove(0);
    anna.acknowledged(annas.id, 2).unwrap();
    // If the connection breaks now, she has to ask for his again.
    assert_eq!(anna.seen(), 0);
    assert_eq!(anna.unsent().count(), 0);
    anna.receive([(1, bens)]).unwrap();
    assert_eq!(anna.seen(), 2);
    assert_eq!(anna.project().people().len(), 2);
}

#[test]
fn the_latest_chord_wins_and_the_hidden_one_stays_gone() {
    for action in 0..4 {
        let mut band = Band::new(2);
        for (i, name) in ["F", "Am7"].into_iter().enumerate() {
            band.editors[i]
                .add_chord(0, Some(BAR), crate::Chord::parse(name).unwrap())
                .unwrap();
        }
        band.sync_all();
        let e = &mut band.editors[0];
        let before = e.project().clone();
        let [span] = before.chords() else { panic!() };
        assert_eq!(span.chord.to_string(), "Am7");
        match action {
            0 => e.delete_chords(&[span.id]).unwrap(),
            1 => e.move_chords(&[span.id], BAR).unwrap(),
            2 => drop(e.write_chords(0..BAR, &[]).unwrap()),
            _ => e.resize_chord(span.id, BEAT, BAR).unwrap(),
        }
        band.sync_all();
        for e in &band.editors {
            assert!(e.project().chord_at(0).is_none());
            check(e);
        }
        band.editors[0].undo(UndoScope::Edits).unwrap();
        band.sync_all();
        assert_eq!(band.editors[1].project(), &before);
    }
}

#[test]
fn moving_a_section_and_changing_its_chord_both_count() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let a = e.add_song_section("", BAR).unwrap();
    let b = e.add_song_section("", BAR).unwrap();
    let id = e
        .add_chord(BAR, None, crate::Chord::parse("C").unwrap())
        .unwrap();
    band.sync_all();
    band.editors[0].move_song_sections(&[b], Some(a)).unwrap();
    band.editors[1]
        .set_chord(id, crate::Chord::parse("Am7").unwrap())
        .unwrap();
    band.sync_all();
    assert_eq!(
        band.editors[0]
            .project()
            .chord_at(0)
            .unwrap()
            .chord
            .to_string(),
        "Am7"
    );
    band.editors[0].resize_chord(id, 0, BEAT).unwrap();
    band.editors[1].move_chords(&[id], 2 * BAR).unwrap();
    band.sync_all();
    assert_eq!(
        band.editors[1].project().chord_at(2 * BAR).unwrap().length,
        BEAT
    );
    let added = band.editors[0]
        .history()
        .into_iter()
        .find(|h| h.label == "New Chord")
        .unwrap();
    let error = band.editors[0].undo_changes(&[added.id]).unwrap_err();
    assert!(error.to_string().contains("the chord “Am7”"));
}

#[test]
fn simultaneous_keys_share_a_field_but_leave_the_metre_alone() {
    let mut band = Band::new(2);
    let time = TimeSignature::new(3, 4);
    band.editors[0].set_signature(BAR, time).unwrap();
    band.sync_all();
    let here = band.editors[0].history().last().unwrap().id;
    for (e, name) in band.editors.iter_mut().zip(["F", "G"]) {
        e.set_key(BAR, crate::KeySignature::parse(name), false)
            .unwrap();
    }
    band.sync_all();
    let e = &mut band.editors[0];
    assert_eq!(e.project().keys().at(BAR).to_string(), "G");
    assert!(
        e.undo(UndoScope::Edits)
            .unwrap_err()
            .to_string()
            .contains("the key signature")
    );
    e.go_back_to(here).unwrap();
    assert_eq!(e.project().keys().starting_at(BAR), None);
    assert_eq!(e.project().bars().signature_at(BAR), time);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project().keys().at(BAR).to_string(), "G");
    band.sync_all();
    band.editors[1].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    assert_eq!(band.editors[0].project().keys().at(BAR).to_string(), "F");
}

#[test]
fn clearing_a_range_does_not_expose_a_concurrent_overlap() {
    let mut band = Band::new(2);
    let c = crate::Chord::parse("C").unwrap();
    band.editors[0].add_chord(0, Some(BAR), c).unwrap();
    band.editors[1].add_chord(BEAT, Some(BEAT), c).unwrap();
    band.sync_all();
    let e = &mut band.editors[0];
    let before = e.project().clone();
    assert_eq!(before.chords()[0].length, BEAT);
    e.write_chords(BEAT..2 * BEAT, &[]).unwrap();
    assert!(e.project().chord_at(BEAT).is_none());
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project(), &before);
    band.sync_all();
}

#[test]
fn the_origin_and_both_edges_of_a_chord_move_independently() {
    for (a, b, start, end) in [(0, 1, 280, 400), (0, 2, 300, 370), (1, 2, 80, 170)] {
        for order in [[a, b], [b, a]] {
            let mut band = Band::new(2);
            let id = band.editors[0]
                .add_chord(100, Some(100), crate::Chord::parse("C").unwrap())
                .unwrap();
            band.sync_all();
            for (e, action) in band.editors.iter_mut().zip(order) {
                match action {
                    0 => e.move_chords(&[id], 200).unwrap(),
                    1 => e.resize_chord(id, 80, 200).unwrap(),
                    _ => e.resize_chord(id, 100, 170).unwrap(),
                }
            }
            band.sync_all();
            let c = band.editors[0].project().chords()[0];
            assert_eq!((c.id, c.start, c.end()), (id, start, end));
            band.editors[0].undo(UndoScope::Edits).unwrap();
            band.sync_all();
            let other = band.editors[1].project().chords()[0];
            assert_eq!(
                (other.start, other.end()),
                [(300, 400), (80, 200), (100, 170)][order[1]]
            );
            band.editors[0].redo(UndoScope::Edits).unwrap();
            band.sync_all();
            assert_eq!(band.editors[1].project().chords(), &[c]);
        }
    }
}

#[test]
fn a_chord_trimmed_away_from_both_sides_can_come_back() {
    for end in [40, 60] {
        let mut band = Band::new(2);
        let id = band.editors[0]
            .add_chord(0, Some(100), crate::Chord::parse("C").unwrap())
            .unwrap();
        band.sync_all();
        band.editors[0].resize_chord(id, 60, 100).unwrap();
        band.editors[1].resize_chord(id, 0, end).unwrap();
        band.sync_all();
        assert!(band.editors[0].project().chords().is_empty());
        band.editors[0].undo(UndoScope::Edits).unwrap();
        band.sync_all();
        assert_eq!(band.editors[1].project().chord_at(0).unwrap().end(), end);
    }
}

#[test]
fn undo_and_redo_of_a_split_leave_a_moved_piece_alone() {
    for redo in [false, true] {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let id = e
            .add_chord(0, Some(100), crate::Chord::parse("C").unwrap())
            .unwrap();
        e.add_chord(20, Some(20), crate::Chord::parse("D").unwrap())
            .unwrap();
        band.sync_all();
        band.editors[1]
            .set_chord(id, crate::Chord::parse("G").unwrap())
            .unwrap();
        band.sync_all();
        band.editors[0].undo(UndoScope::Edits).unwrap();
        if !redo {
            band.editors[0].redo(UndoScope::Edits).unwrap();
        }
        band.sync_all();
        band.editors[1].move_chords(&[id], 200).unwrap();
        band.sync_all();
        let e = &mut band.editors[0];
        let before = e.document().clone();
        let result = if redo {
            e.redo(UndoScope::Edits)
        } else {
            e.undo(UndoScope::Edits)
        };
        assert!(matches!(result, Err(EditError::UndoBlocked { .. })));
        assert_eq!(e.document(), &before);
        let moved = e.project().chord_at(200).unwrap();
        assert_eq!(moved.length, if redo { 100 } else { 20 });
        assert_eq!(moved.chord.to_string(), "G");
    }
}

#[test]
fn changing_a_symbol_leaves_the_other_writers_chord_alone() {
    let mut band = Band::new(2);
    let a = band.editors[0]
        .add_chord(0, Some(BAR), crate::Chord::parse("C").unwrap())
        .unwrap();
    let b = band.editors[1]
        .add_chord(0, Some(BAR), crate::Chord::parse("D").unwrap())
        .unwrap();
    band.sync(0);
    band.sync(1);
    band.editors[0].move_chords(&[a], 4 * BAR).unwrap();
    band.editors[1]
        .set_chord(b, crate::Chord::parse("G").unwrap())
        .unwrap();
    band.sync_all();
    let p = band.editors[0].project();
    assert_eq!(p.chord_at(0).unwrap().chord.to_string(), "G");
    assert_eq!(p.chord_at(4 * BAR).unwrap().id, a);
}

#[test]
fn undoing_a_move_keeps_the_new_symbol_and_the_hidden_chord_hidden() {
    let mut band = Band::new(2);
    for (e, name) in band.editors.iter_mut().zip(["C", "D"]) {
        e.add_chord(0, Some(BAR), crate::Chord::parse(name).unwrap())
            .unwrap();
    }
    band.sync_all();
    let id = band.editors[0].project().chords()[0].id;
    band.editors[0].move_chords(&[id], BAR).unwrap();
    band.editors[1]
        .set_chord(id, crate::Chord::parse("G").unwrap())
        .unwrap();
    let check_chord = |band: &mut Band, at| {
        band.sync_all();
        let [c] = band.editors[1].project().chords() else {
            panic!()
        };
        assert_eq!((c.id, c.start, c.chord.to_string()), (id, at, "G".into()));
    };
    check_chord(&mut band, BAR);
    band.editors[0].undo(UndoScope::Edits).unwrap();
    check_chord(&mut band, 0);
    band.editors[0].redo(UndoScope::Edits).unwrap();
    check_chord(&mut band, BAR);
}

#[test]
fn rewriting_a_progression_keeps_the_unchanged_chords() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let mut rows = [(0, "C"), (10, "G"), (20, "Am"), (30, "F")]
        .map(|(start, name)| (start, 10, crate::Chord::parse(name).unwrap()));
    let ids = e.write_chords(0..40, &rows).unwrap();
    let before = e.history().len();
    assert_eq!(e.write_chords(0..40, &rows).unwrap(), ids);
    assert_eq!(e.history().len(), before);
    band.sync_all();
    rows[2].2 = crate::Chord::parse("Dm").unwrap();
    let next = band.editors[0].write_chords(0..40, &rows).unwrap();
    assert_eq!(next, [ids[0], ids[1], next[2], ids[3]]);
    assert_ne!(ids[2], next[2]);
    band.editors[1]
        .set_chord(ids[0], crate::Chord::parse("C7").unwrap())
        .unwrap();
    band.sync_all();
    let chords = band.editors[0].project().chords();
    assert!(chords.iter().map(|c| c.id).eq(next));
    assert!(
        chords
            .iter()
            .map(|c| c.chord.to_string())
            .eq(["C7", "G", "Dm", "F"])
    );
}

#[test]
fn a_clipped_chord_keeps_its_right_edge_until_a_gap_opens() {
    let mut band = Band::new(2);
    let c = crate::Chord::parse("C").unwrap();
    let g = crate::Chord::parse("G").unwrap();
    let id = band.editors[0].add_chord(0, Some(100), c).unwrap();
    band.editors[1].add_chord(50, Some(50), c).unwrap();
    band.sync_all();
    let e = &mut band.editors[0];
    e.resize_chord(id, 10, 50).unwrap();
    let ids = e.write_chords(0..100, &[(10, 40, c), (50, 50, g)]).unwrap();
    assert_eq!(ids[0], id);
    let right = |e: &Editor| {
        e.document()
            .record(id.0)
            .unwrap()
            .integer(crate::Field::RIGHT)
    };
    assert_eq!(right(e), None);
    e.move_chords(&[ids[1]], 100).unwrap();
    assert_eq!(right(e), Some(50));
    assert!(e.project().chord_at(50).is_none());
    band.sync_all();
}
