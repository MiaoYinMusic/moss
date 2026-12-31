//! Playback and rendering of regions on the main track of a Summing Stack.

use super::*;
use crate::tests::stack_regions::{placed_on, source, summing_stack, target};
use crate::{Dirty, offer_stack_regions};

#[test]
fn a_note_edit_marks_the_main_track_its_players_and_their_listeners() {
    offer_stack_regions();
    let mut e = editor(0);
    let [keys, pad, outside] = ["Keys", "Pad", "Bass"].map(|name| e.synth_track(name));
    let main = summing_stack(&mut e, &[keys, pad]);
    let listener = e.audio_track();
    let detector = e
        .add_slot(listener, plugin("Compressor", false), None, None)
        .unwrap();
    e.set_side_chain(&[detector], Some(keys)).unwrap();
    e.set_output(&[outside], None).unwrap();
    let clip = e.chords(main, 0, BAR);
    let other = e.chords(outside, 0, BAR);

    e.take_dirty();
    e.add_notes(source(&e, clip), &[note(BEAT, BEAT, 90)])
        .unwrap();
    assert_eq!(
        e.take_dirty(),
        Dirty {
            tracks: [main, keys, pad, listener, TrackId::OUTPUT].into(),
            ..Dirty::default()
        }
    );
    e.add_notes(source(&e, other), &[note(BEAT, BEAT, 90)])
        .unwrap();
    assert_eq!(
        e.take_dirty(),
        Dirty {
            tracks: [outside].into(),
            ..Dirty::default()
        }
    );
    check(&e);
}

#[test]
fn a_main_region_keeps_its_row_when_the_last_player_leaves() {
    offer_stack_regions();
    let scratch = crate::tests::project_folder::Scratch::new("stack-regions");
    let mut band = crate::tests::alternatives::band(&scratch, 1);
    let e = &mut band.editors[0];
    let keys = e.synth_track("Keys");
    let main = summing_stack(e, &[keys]);
    let clip = e.chords(main, 0, BAR);
    let original = e.alternative();
    let alternate = e.new_alternative("Without Keys").unwrap();
    e.delete_tracks(&[keys]).unwrap();
    assert!(e.project().track(main).unwrap().is_shown);
    assert_eq!(e.project().all_played().count(), 0);
    assert_eq!(e.project().played(clip, keys), e.project().clip(clip));
    check(e);
    e.open_alternative(original).unwrap();
    assert_eq!(e.project().played(clip, keys).unwrap().above, Some(main));
    check(e);
    e.open_alternative(alternate).unwrap();
    e.delete_clips(&[clip]).unwrap();
    assert!(!e.project().track(main).unwrap().is_shown);
    check(e);
}

#[test]
fn moving_and_copying_a_friends_region_write_the_main_track_as_its_sound() {
    offer_stack_regions();
    let mut band = Band::new(2);
    let ben = &mut band.editors[1];
    let ben_keys = ben.synth_track("Keys");
    let clip = ben.chords(ben_keys, 0, BAR);
    let version = ben.render(clip).unwrap();
    ben.pin_version(clip, Some(version)).unwrap();
    assert_eq!(ben.project().clip(clip).unwrap().pinned, Some(version));
    band.sync_all();
    let anna = &mut band.editors[0];
    let pad = anna.synth_track("Pad");
    let main = summing_stack(anna, &[pad]);
    for (alias, at) in [(false, BAR), (true, 2 * BAR)] {
        let copy = anna.copy_clips(&[target(clip, main, at)], alias).unwrap()[0];
        placed_on(anna, copy, main, at);
        assert_eq!(anna.project().played(copy, pad).unwrap().pinned, None);
    }
    anna.move_clips(&[target(clip, main, 0)]).unwrap();
    placed_on(anna, clip, main, 0);
    assert_eq!(anna.project().played(clip, pad).unwrap().pinned, None);
    check(anna);
}

#[test]
fn an_alias_from_the_main_track_never_borrows_an_instrument() {
    offer_stack_regions();
    let mut band = Band::new(2);
    let strings = band.editors[1].synth_track("Strings");
    band.sync_all();
    let anna = &mut band.editors[0];
    let keys = anna.synth_track("Keys");
    let own = anna.add_track(TrackKind::Instrument, "Own", None).unwrap();
    let synth = Device::Instrument {
        number: 0,
        name: "Synth".into(),
    };
    anna.add_slot(own, synth, None, None).unwrap();
    let main = summing_stack(anna, &[keys, strings]);
    let clip = anna.chords(main, 0, BAR);
    // Ben's instrument plays an alias of the same notes.
    let friends = anna
        .copy_clips(&[target(clip, strings, BAR)], true)
        .unwrap()[0];
    assert_eq!(anna.project().clip(friends).unwrap().sound_from, strings);
    for track in [keys, own] {
        let alias = anna
            .copy_clips(&[target(clip, track, 2 * BAR)], true)
            .unwrap()[0];
        assert_eq!(anna.project().clip(alias).unwrap().sound_from, track);
        anna.delete_clips(&[alias]).unwrap();
    }
    check(anna);
}

#[test]
fn the_return_of_an_instrument_has_what_the_instrument_plays() {
    offer_stack_regions();
    let mut e = editor(0);
    let [keys, pad] = ["Keys", "Pad"].map(|name| e.synth_track(name));
    let slot = e.project().instrument(keys).unwrap().id;
    e.set_output_names(slot, &["Main".into(), "Room".into()])
        .unwrap();
    let room = e.add_output_bus(keys).unwrap();
    let main = summing_stack(&mut e, &[keys, pad]);
    let [above, below] = [main, keys].map(|track| e.chords(track, 0, BAR));
    let p = e.project();
    assert_eq!(p.track(room).unwrap().input, Some((keys, 1)));
    assert_eq!(p.played(above, room), p.played(above, keys));
    assert_eq!(p.played(above, room).unwrap().above, Some(main));
    assert_eq!(p.played(below, room), p.clip(below));
    check(&e);
}
