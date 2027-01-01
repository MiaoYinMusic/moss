//! MIDI effects in a song: what an older version has saved, and what the rack changes.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

use super::project_folder::Scratch;
use super::*;
use crate::{
    Automated, DrawnSteps, MIDI_STEPS, MidiEffect::*, PlayNote, SlotId, StepLane, UndoScope,
};

/// 0.2.13 has saved the song in `fixtures/0.2.13` and has written down the notes that it plays
/// itself, so do not make these files again.
const HEARD: &str = include_str!("fixtures/0.2.13/midi-effects.txt");

/// The tracks on which every later version plays something else on purpose. The notes come from
/// a model of the rules, and not from this code.
const UPGRADED: &str = include_str!("fixtures/0.2.13/midi-effects-upgraded.txt");

/// The numbers that bring the old notes of these tracks back.
const OLD_WAYS: [(&str, u16, f64); 3] = [
    // Outside Notes: Up.
    ("Outside the Scale", 4288, 1.),
    // Catch.
    ("Late Chord", 4002, 0.),
    ("Early Chord", 4002, 0.),
];

fn song_of_0_2_13(scratch: &Scratch) -> Editor {
    std::fs::create_dir(scratch.project()).unwrap();
    let old = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/fixtures/0.2.13");
    let old = Path::new(old).join("midi-effects.log");
    std::fs::copy(old, scratch.project().join("changes.log")).unwrap();
    let (e, repaired) = Editor::open(&scratch.project(), person(0)).unwrap();
    assert_eq!(repaired, None);
    check(&e);
    e
}

/// As in the file: a line for each note with its start, end, key and velocity.
fn written(notes: &[PlayNote]) -> String {
    let mut text = String::new();
    for n in notes {
        writeln!(text, "{} {} {} {}", n.start, n.end, n.key, n.velocity).unwrap();
    }
    text
}

/// The notes of each track in such a file, by the name of the track.
fn tracks(text: &'static str) -> impl Iterator<Item = (&'static str, &'static str)> {
    let tracks = text.split('[').skip(1);
    tracks.map(|track| track.split_once("]\n").unwrap())
}

#[test]
fn a_song_of_0_2_13_plays_the_same_notes() {
    let scratch = Scratch::new("midi-effects-0.2.13");
    let mut e = song_of_0_2_13(&scratch);
    let upgraded: BTreeMap<_, _> = tracks(UPGRADED).collect();
    let mut count = 0;
    for (name, old) in tracks(HEARD) {
        let mut all = e.project().tracks_in_order().into_iter();
        let track = all.find(|t| t.name == name).unwrap().id;
        let plays = |e: &Editor| written(&e.project().performance(track).notes);
        let now = upgraded.get(name).copied().unwrap_or(old);
        assert_eq!(plays(&e), now, "{name}");
        count += 1;
        if let Some((_, knob, value)) = OLD_WAYS.iter().find(|way| way.0 == name) {
            assert_ne!(now, old, "{name}");
            let slot = e.project().midi_slots(track)[0].id;
            e.turn_knobs(slot, &[(*knob, Some(*value))]).unwrap();
            assert_eq!(plays(&e), old, "{name} in the old way");
        }
    }
    assert_eq!((count, upgraded.len()), (27, 7));
}

/// An instrument track with these effects and a note on each beat of four bars.
fn keys_with(e: &mut Editor, effects: &[crate::MidiEffect]) -> (TrackId, Vec<SlotId>) {
    let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    // Everybody has the Synth, so two people can turn its effects.
    let synth = Device::Instrument {
        number: 0,
        name: "Synth".into(),
    };
    e.add_slot(track, synth, None, None).unwrap();
    e.chords(track, 0, 4 * BAR);
    let slots = effects.iter();
    let slots = slots.map(|fx| e.insert_midi_effect(track, *fx, None).unwrap());
    (track, slots.collect())
}

#[test]
fn a_second_randomizer_draws_its_own_numbers() {
    let mut e = editor(0);
    let (one, _) = keys_with(&mut e, &[Randomizer]);
    let (two, slots) = keys_with(&mut e, &[Randomizer, Randomizer]);
    let plain = |i: usize| 100 - i32::from(e.project().performance(one).notes[i].velocity);
    let both = e.project().performance(two).notes;
    let twice = (0..16).filter(|&i| 100 - i32::from(both[i].velocity) == 2 * plain(i));
    assert!(twice.count() < 5, "the second one repeats the first");

    // Off, the first one still counts.
    e.bypass_slot(slots[0], true).unwrap();
    let second = e.project().performance(two).notes;
    let first = e.project().performance(one).notes;
    assert_ne!(second, first);
    for i in 0..16 {
        let [both, second, first] =
            [&both, &second, &first].map(|notes| i32::from(notes[i].velocity) - 100);
        assert_eq!(both, first + second, "note {i}");
    }
}

fn steps(slot: SlotId, lane: StepLane, from: usize, values: &[i32]) -> DrawnSteps {
    let values = (from..).zip(values.iter().copied()).collect();
    DrawnSteps { slot, lane, values }
}

#[test]
fn two_people_draw_different_steps() {
    let mut band = Band::new(2);
    let (track, slots) = keys_with(&mut band.editors[0], &[Arpeggiator]);
    band.sync_all();
    let kinds = steps(slots[0], StepLane::Kind, 0, &[0, 1, 2, 3]);
    let accents = steps(slots[0], StepLane::Velocity, 2, &[50, 120]);
    band.editors[0].set_midi_steps(&kinds).unwrap();
    band.editors[1].set_midi_steps(&accents).unwrap();
    let later = steps(slots[0], StepLane::Kind, 8, &[5, 1]);
    band.editors[1].set_midi_steps(&later).unwrap();
    band.sync_all();
    let expected = [
        (4032, 0.),
        (4033, 1.),
        (4034, 2.),
        (4035, 3.),
        (4040, 5.),
        (4041, 1.),
        (4066, 50.),
        (4067, 120.),
    ];
    let knobs = |e: &Editor| e.project().slot(slots[0]).unwrap().knobs.clone();
    assert_eq!(knobs(&band.editors[0]), expected.into_iter().collect());

    // Over the same steps at once, one of the two has drawn all of them.
    let one = steps(slots[0], StepLane::Kind, 0, &[1, 1, 2, 3]);
    let two = steps(slots[0], StepLane::Kind, 0, &[0, 0, 0, 0]);
    band.editors[0].set_midi_steps(&one).unwrap();
    band.editors[1].set_midi_steps(&two).unwrap();
    band.sync_all();
    let now = knobs(&band.editors[0]);
    let now = [4032, 4033, 4034, 4035].map(|id| now.get(&id).copied().unwrap_or(0.));
    assert!(now == [1., 1., 2., 3.] || now == [0.; 4], "{now:?}");
    let sound = |e: &Editor| e.project().performance(track).notes;
    assert_eq!(sound(&band.editors[0]), sound(&band.editors[1]));
}

#[test]
fn only_a_changed_pattern_adds_a_step_to_history() {
    let mut e = editor(0);
    let (_, slots) = keys_with(&mut e, &[Arpeggiator]);
    let slot = slots[0];
    let lane = StepLane::Velocity;
    e.turn_knobs(slot, &[(lane.id(1), Some(100.))]).unwrap();
    let before = e.history_len();

    // One step has never been written, and one stores its usual value.
    e.set_midi_steps(&steps(slot, lane, 0, &[100, 100]))
        .unwrap();
    assert_eq!(e.history_len(), before);

    let change = steps(slot, lane, 0, &[80, 100, 100]);
    e.set_midi_steps(&change).unwrap();
    assert_eq!(e.history_len(), before + 1);
    let knobs = &e.project().slot(slot).unwrap().knobs;
    assert_eq!(knobs.get(&lane.id(0)), Some(&80.));
    assert!(
        !knobs.contains_key(&lane.id(1)),
        "the stroke writes every step"
    );
    assert_eq!(knobs.get(&lane.id(2)), Some(&100.));

    e.set_midi_steps(&change).unwrap();
    assert_eq!(e.history_len(), before + 1);
    e.undo(UndoScope::Edits).unwrap();
    let knobs = &e.project().slot(slot).unwrap().knobs;
    assert!(!knobs.contains_key(&lane.id(0)));
}

#[test]
fn one_undo_takes_back_a_filled_pattern() {
    let mut e = editor(0);
    let (track, slots) = keys_with(&mut e, &[Arpeggiator]);
    e.set_midi_steps(&steps(slots[0], StepLane::Kind, 0, &[1, 0, 1]))
        .unwrap();
    let before = e.project().performance(track).notes;
    let full = steps(slots[0], StepLane::Kind, 0, &[1; MIDI_STEPS]);
    e.set_midi_steps(&full).unwrap();
    assert_eq!(e.project().performance(track).notes, []);
    // Cmd-Z leaves single knobs alone, but not what somebody has drawn.
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project().performance(track).notes, before);
    e.redo(UndoScope::Edits).unwrap();
    assert_eq!(e.project().performance(track).notes, []);
    check(&e);
}

#[test]
fn one_undo_takes_back_the_chord_of_a_key() {
    let mut e = editor(0);
    let (track, slots) = keys_with(&mut e, &[Chord]);
    let before = e.project().performance(track).notes;
    e.set_midi_chord(slots[0], 60, &[36, 72]).unwrap();
    assert_ne!(e.project().performance(track).notes, before);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project().performance(track).notes, before);
    check(&e);
}

#[test]
fn only_steps_of_an_arpeggiator_can_be_drawn() {
    let mut e = editor(0);
    let (_, slots) = keys_with(&mut e, &[Arpeggiator, Chord]);
    let mut draw = |slot, lane, from, value| {
        let drawn = steps(slot, lane, from, &[value]);
        e.set_midi_steps(&drawn).is_ok()
    };
    assert!(draw(slots[0], StepLane::Hits, 31, 8));
    assert!(!draw(slots[0], StepLane::Hits, 32, 8));
    assert!(!draw(slots[0], StepLane::Hits, 0, 9));
    assert!(!draw(slots[1], StepLane::Hits, 0, 8));
}

/// Turns knobs and says what the track plays then.
fn turned(e: &mut Editor, track: TrackId, slot: SlotId, knobs: &[(u16, f64)]) -> Vec<PlayNote> {
    let knobs: Vec<_> = knobs
        .iter()
        .map(|(id, value)| (*id, Some(*value)))
        .collect();
    e.turn_knobs(slot, &knobs).unwrap();
    e.project().performance(track).notes
}

#[test]
fn a_changed_song_key_reaches_the_playing_track() {
    let mut e = editor(0);
    let (track, slots) = keys_with(&mut e, &[Transposer]);
    let (other, _) = keys_with(&mut e, &[Velocity]);
    // A Transposer with a scale of its own has nothing to do with the key of the song.
    let (plain, own) = keys_with(&mut e, &[Transposer]);
    turned(&mut e, plain, own[0], &[(3020, 5.), (3021, 1.)]);
    let chromatic = e.project().performance(track).notes;
    let in_c = turned(&mut e, track, slots[0], &[(4289, 1.)]);
    assert_ne!(in_c, chromatic, "nobody has chosen a key, so it is C major");

    let before = e.project().clone();
    e.take_dirty();
    let key = crate::KeySignature::parse("F minor").unwrap();
    e.set_key(2 * BAR, Some(key), false).unwrap();
    let dirty = e.take_dirty();
    assert!(dirty.tracks.contains(&track) && !dirty.tracks.contains(&other));
    assert!(!dirty.tracks.contains(&plain));
    let now = e.project().performance(track).notes;
    let is_early = |n: &&PlayNote| n.start < 2 * BAR;
    let early = |notes: &[PlayNote]| notes.iter().filter(is_early).copied().collect::<Vec<_>>();
    assert_eq!(early(&now), early(&in_c));
    assert_ne!(now, in_c);
    let scale = [5, 7, 8, 10, 0, 1, 3];
    let late = now.iter().filter(|n| n.start >= 2 * BAR);
    assert!({ late }.all(|n| scale.contains(&(n.key % 12))));
    // The scores differ, or the player would go on with the old one.
    assert_ne!(before.midi_chain(track), e.project().midi_chain(track));
    assert_eq!(before.midi_chain(other), e.project().midi_chain(other));
    assert_eq!(before.midi_chain(plain), e.project().midi_chain(plain));
    check(&e);

    // Also while somebody only holds the menu, and if a curve gets there.
    let p = e.project();
    let song_key = |of| (of == Automated::Knob(own[0], 4289)).then_some(1. / 15.);
    let held = |p: &Project| p.midi_chain_with(plain, song_key, None);
    assert_ne!(held(&before), held(p));
    assert!(!p.can_hear_key(plain));
    e.add_points(Automated::Knob(own[0], 4289), &[(BAR, 0.5)])
        .unwrap();
    assert!(e.project().can_hear_key(plain));
}

#[test]
fn whoever_sets_the_old_scale_hears_it() {
    let mut e = editor(0);
    let (track, slots) = keys_with(&mut e, &[Transposer]);
    let major = turned(&mut e, track, slots[0], &[(3021, 1.)]);
    let blues = turned(&mut e, track, slots[0], &[(4289, 8.)]);
    assert_ne!(major, blues);
    assert_eq!(turned(&mut e, track, slots[0], &[(3021, 1.)]), major);
    e.undo(UndoScope::Everything).unwrap();
    assert_eq!(e.project().performance(track).notes, blues);
    // Who names both means both.
    let both = turned(&mut e, track, slots[0], &[(3021, 1.), (4289, 8.)]);
    assert_eq!(both, blues);
}

/// What a window shows of a slot.
fn preview(
    p: &Project,
    slot: SlotId,
    held: impl Fn(Automated) -> Option<f64>,
    drawn: Option<&DrawnSteps>,
    (notes, until): (&[PlayNote], Ticks),
) -> Option<Vec<PlayNote>> {
    let chain = p.midi_chain_of(p.slot(slot).unwrap(), held, drawn)?;
    Some(chain.plays(notes, until))
}

#[test]
fn the_preview_is_what_plays() {
    let mut e = editor(0);
    let (track, slots) = keys_with(&mut e, &[Chord, Arpeggiator]);
    let (chord, arpeggiator) = (slots[0], slots[1]);
    e.turn_knobs(arpeggiator, &[(4003, Some(40.)), (3002, Some(2.))])
        .unwrap();
    e.set_midi_steps(&steps(arpeggiator, StepLane::Pitch, 1, &[12, -5]))
        .unwrap();
    let nothing_held = |_| None;
    let (without, _) = keys_with(&mut e, &[]);
    let p = e.project();
    let mut notes = p.performance(without).notes;
    // Each one gets what the one before has made.
    for id in [chord, arpeggiator] {
        let made = preview(p, id, nothing_held, None, (&notes, 4 * BAR));
        notes = made.unwrap();
    }
    assert_eq!(notes, p.performance(track).notes);
    // With a knob and a step in the hand, and the same when they are written.
    let latch = |of| (of == Automated::Knob(arpeggiator, 3000)).then_some(1.);
    let rest = steps(arpeggiator, StepLane::Kind, 0, &[1]);
    let held = preview(p, arpeggiator, latch, Some(&rest), (&notes, 4 * BAR));
    assert_ne!(
        held,
        preview(p, arpeggiator, nothing_held, None, (&notes, 4 * BAR))
    );
    assert_eq!(
        (p.midi_place(chord), p.midi_place(arpeggiator)),
        (Some(0), Some(1))
    );
    e.turn_knobs(arpeggiator, &[(3000, Some(4.))]).unwrap();
    e.set_midi_steps(&rest).unwrap();
    // A window also shows an effect that is off.
    e.bypass_slot(arpeggiator, true).unwrap();
    let p = e.project();
    let written = preview(p, arpeggiator, nothing_held, None, (&notes, 4 * BAR));
    assert_eq!(held, written);
    assert_eq!(p.midi_place(arpeggiator), None);
    // An instrument has none.
    let organ = p.slots(track)[0].id;
    assert_eq!(preview(p, organ, nothing_held, None, (&[], BAR)), None);
}

/// How long a window waits for a picture. Run it with `--release`.
#[test]
#[ignore = "only prints times"]
fn what_a_preview_costs() {
    let mut e = editor(0);
    let (_, slots) = keys_with(&mut e, &crate::MidiEffect::ALL);
    let held = [60, 64, 67, 71].map(|key| PlayNote {
        hold: Default::default(),
        start: 0,
        end: 2 * BAR,
        key,
        velocity: 100,
    });
    for points in [0, 200] {
        for i in 0..points {
            e.add_tempo_point(i * BEAT, crate::Bpm::new(100. + i as f64))
                .unwrap();
        }
        let p = e.project();
        for slot in &slots {
            let begin = std::time::Instant::now();
            for _ in 0..1000 {
                let notes = preview(p, *slot, |_| None, None, (&held, 2 * BAR));
                std::hint::black_box(notes);
            }
            let effect = p.slot(*slot).unwrap().device.midi_effect().unwrap();
            let time = begin.elapsed().as_secs_f64() * 1000.;
            println!("{effect:?}, {points} points in the tempo: {time:.1} µs");
        }
    }
}

/// Writes every number of a preset at once.
fn load_preset(e: &mut Editor, slot: SlotId, index: usize) {
    let effect = e.project().slot(slot).unwrap().device.midi_effect();
    let knobs = effect.unwrap().preset(index).unwrap().into_iter();
    let knobs: Vec<_> = knobs.map(|(id, value)| (id, Some(value))).collect();
    e.set_knobs(slot, &knobs).unwrap();
}

/// What a slot has of the numbers that a preset sets.
fn standing(e: &Editor, slot: SlotId, like: &[(u16, f64)]) -> Vec<(u16, f64)> {
    let slot = e.project().slot(slot).unwrap();
    let effect = slot.device.midi_effect().unwrap();
    let usual = |id| effect.usual(id).map(f64::from).unwrap();
    let value = |id: &u16| slot.knobs.get(id).copied();
    let stands = |id| value(id).unwrap_or_else(|| usual(*id));
    like.iter().map(|(id, _)| (*id, stands(id))).collect()
}

#[test]
fn of_two_presets_at_once_one_is_there_whole() {
    for (effect, one, two) in [
        // The first one is that with which every slot begins.
        (Arpeggiator, 0, 13),
        (Arpeggiator, 13, 15),
        (Chord, 0, 14),
        (Transposer, 4, 7),
        (Randomizer, 0, 11),
    ] {
        // After a third one, some numbers of each are there already.
        for before in [None, Some(8)] {
            let mut band = Band::new(2);
            let (track, slots) = keys_with(&mut band.editors[0], &[effect]);
            if let Some(index) = before {
                load_preset(&mut band.editors[0], slots[0], index);
            }
            band.sync_all();
            load_preset(&mut band.editors[0], slots[0], one);
            load_preset(&mut band.editors[1], slots[0], two);
            band.sync_all();
            let presets = [one, two].map(|index| effect.preset(index).unwrap());
            let now = standing(&band.editors[0], slots[0], &presets[0]);
            assert!(presets.contains(&now), "{}: {now:?}", effect.name());
            let sound = |e: &Editor| e.project().performance(track).notes;
            assert_eq!(sound(&band.editors[0]), sound(&band.editors[1]));
        }
    }
}

#[test]
fn a_later_scale_edit_is_heard_over_a_concurrent_preset() {
    for first in [0, 1] {
        let mut band = Band::new(2);
        let (track, slots) = keys_with(&mut band.editors[0], &[Transposer]);
        let key = crate::KeySignature::parse("G major");
        band.editors[0].set_key(0, key, false).unwrap();
        band.sync_all();
        let [before_preset, before_scale] = [0, 1].map(|i| band.editors[i].history_len());
        let slot = slots[0];
        load_preset(&mut band.editors[0], slot, 0);
        let major = turned(&mut band.editors[1], track, slot, &[(3021, 1.)]);
        let preset = band.editors[0].changes_since(before_preset).last().unwrap();
        let scale = band.editors[1].changes_since(before_scale).last().unwrap();
        assert!(scale.id > preset.id);
        assert_eq!(
            band.editors[0].project().performance(track).notes[6].key,
            66
        );
        assert_eq!(major[6].key, 65);

        band.sync(first);
        band.sync_all();
        for e in &band.editors {
            assert_eq!(e.project().performance(track).notes, major);
        }
    }
}

#[test]
fn a_preset_takes_the_place_of_what_was_there() {
    let mut e = editor(0);
    let (track, slots) = keys_with(&mut e, &[Arpeggiator]);
    load_preset(&mut e, slots[0], 0);
    let fresh = e.project().performance(track).notes;
    e.set_midi_steps(&steps(slots[0], StepLane::Kind, 0, &[1; MIDI_STEPS]))
        .unwrap();
    e.set_midi_steps(&steps(slots[0], StepLane::Hits, 3, &[8]))
        .unwrap();
    let silent = e.project().clone();
    load_preset(&mut e, slots[0], 0);
    assert_eq!(e.project().performance(track).notes, fresh);
    e.undo(UndoScope::Everything).unwrap();
    assert_eq!(*e.project(), silent);
    check(&e);
}

#[test]
fn a_preset_leaves_the_root_and_the_chords_of_single_keys() {
    let mut e = editor(0);
    let (_, slots) = keys_with(&mut e, &[Transposer, Chord]);
    e.turn_knobs(slots[0], &[(3022, Some(7.))]).unwrap();
    e.set_midi_chord(slots[1], 60, &[36, 72]).unwrap();
    let of_the_key = crate::midi_effects::chord_start(60)..crate::midi_effects::chord_start(61);
    let kept = |e: &Editor| {
        let [root, chord] = [0, 1].map(|i| e.project().slot(slots[i]).unwrap().knobs.clone());
        let chord = of_the_key.clone().map(|id| chord.get(&id).copied());
        (root.get(&3022).copied(), chord.collect::<Vec<_>>())
    };
    let before = kept(&e);
    assert_eq!(before.0, Some(7.));
    assert_eq!(before.1[..3], [Some(36.), Some(72.), None]);
    load_preset(&mut e, slots[0], 5);
    load_preset(&mut e, slots[1], 3);
    assert_eq!(kept(&e), before);
}

/// A pattern has many numbers, and all of them go to everybody.
#[test]
fn a_preset_is_a_small_change() {
    let mut e = editor(0);
    let (_, slots) = keys_with(&mut e, &[Arpeggiator, Chord]);
    let mut size = |slot, index| {
        e.take_outgoing();
        load_preset(&mut e, slot, index);
        let sent = e.take_outgoing();
        sent.iter()
            .map(|change| change.to_bytes().len())
            .sum::<usize>()
    };
    let sizes = [size(slots[0], 13), size(slots[1], 13)];
    println!("bytes of a pattern and of a chord: {sizes:?}");
    assert!(sizes[0] < 8192 && sizes[1] < 1024, "{sizes:?}");
}
