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

/// The first changes to the notes played by 0.2.13. They come from a model of the rules.
const UPGRADED: &str = include_str!("fixtures/0.2.13/midi-effects-upgraded.txt");

/// Too Many Echoes with overlapping gates. Each line gives the start tick followed by the
/// keys, end ticks and velocities in playing order. The expected notes are modeled from the
/// saved chords and two repeaters, including the limit on waiting edges and owed releases.
const OVERLAPPING_ECHOES: &str = "\
0 60/7680/70 64/7680/83 67/7680/96 68/7680/83 71/7680/96 72/7680/70 74/7680/96 76/7680/83 79/7680/96 80/7680/83 83/7680/96 86/7680/96
7680 60/15360/70 64/15360/83 67/15360/96 68/15360/83 71/15360/96 72/15360/70 74/15360/96 76/15360/83 79/15360/96 80/15360/83 83/15360/96 86/15360/96
15360 60/23040/70 64/23040/83 67/23040/96 68/23040/83 71/23040/96 72/23040/70 74/23040/96 76/23040/83 79/23040/96 80/23040/83 83/23040/96 86/23040/96
23040 60/30720/70 64/30720/83 67/30720/96 68/30720/83 71/30720/96 72/30720/70 74/30720/96 76/30720/83 79/30720/96 80/30720/83 83/30720/96 86/30720/96
30720 60/38400/70 64/38400/83 67/38400/96 68/38400/83 71/38400/96 72/38400/70 74/38400/96 76/38400/83 79/38400/96 80/38400/83 83/38400/96 86/38400/96
38400 60/46080/70 64/46080/70 67/46080/70 68/46080/83 71/46080/96 72/46080/70 74/46080/96 76/46080/70 79/46080/96 80/46080/83 83/46080/96 86/46080/96
46080 60/53760/70 64/53760/83 67/53760/96 68/53760/83 71/53760/96 72/53760/70 74/53760/96 76/53760/83 79/53760/96 80/53760/83 83/53760/96 86/53760/96
53760 60/61440/70 64/61440/70 67/61440/70 68/61440/83 71/61440/96 72/61440/70 74/61440/96 76/61440/70 79/61440/96 80/61440/83 83/61440/96 86/61440/96
61440 57/76800/70 60/69120/83 61/76800/70 64/69120/96 67/69120/83 68/69120/96 69/76800/109 71/69120/96 72/69120/83 73/76800/109 74/69120/96 76/69120/109 79/69120/83 80/69120/96 81/96000/109 83/69120/96 85/96000/109 86/69120/96 88/96000/109
69120 60/76800/70 64/76800/70 67/76800/70 68/76800/83 71/76800/96 72/76800/70 74/76800/96 76/76800/83 79/76800/96 80/76800/83 83/76800/96 86/76800/96
76800 57/92160/70 60/84480/70 61/92160/70 64/84480/70 67/84480/96 68/84480/83 69/92160/70 71/84480/96 72/84480/70 73/92160/70 74/84480/96 76/84480/83 79/84480/96 80/84480/83 83/84480/96 86/84480/96
84480 60/92160/70 64/92160/83 67/92160/70 68/92160/83 71/92160/96 72/92160/70 74/92160/96 76/92160/70 79/92160/70 80/92160/83 83/92160/96 86/92160/96
92160 57/107520/70 60/99840/70 61/107520/70 64/99840/70 67/99840/96 68/99840/83 69/107520/70 71/99840/96 72/99840/70 73/107520/70 74/99840/96 76/99840/83 79/99840/96 80/99840/83 83/99840/96 86/99840/96
99840 60/107520/70 64/107520/83 67/107520/70 68/107520/83 71/107520/96 72/107520/70 74/107520/96 76/107520/70 79/107520/70 80/107520/83 83/107520/96 86/107520/96
107520 57/122880/70 60/115200/70 61/122880/70 64/115200/70 67/115200/96 68/115200/83 69/122880/70 71/115200/96 72/115200/70 73/122880/70 74/115200/96 76/115200/83 79/115200/96 80/115200/83 83/115200/96 86/115200/96
115200 60/122880/70 64/122880/83 67/122880/70 68/122880/83 71/122880/96 72/122880/70 74/122880/96 76/122880/70 79/122880/70 80/122880/83 83/122880/96 86/122880/96
122880 57/138240/70 60/130560/70 61/138240/70 64/130560/70 67/130560/96 68/130560/83 69/138240/70 71/130560/96 72/130560/70 73/138240/70 74/130560/96 76/130560/83 79/130560/96 80/130560/83 83/130560/96 86/130560/96
130560 60/138240/70 64/138240/83 67/138240/70 68/138240/83 71/138240/83 72/138240/70 74/138240/96 76/138240/70 79/138240/70 80/138240/83 83/138240/96 86/138240/96
138240 57/153600/70 60/145920/70 61/153600/70 64/145920/70 67/145920/96 68/145920/83 69/153600/70 71/145920/96 72/145920/70 73/153600/70 74/153600/96 76/145920/83 79/145920/96 80/153600/83 83/153600/96 86/153600/96
145920 60/153600/70 64/153600/83 67/153600/70 68/153600/83 71/153600/83 72/153600/70 76/153600/70 79/153600/70
153600 57/168960/70 60/161280/70 61/168960/70 64/161280/70 67/161280/96 68/161280/83 69/168960/70 71/161280/96 72/161280/70 73/168960/70 74/168960/96 76/161280/83 79/161280/96 80/168960/83 83/168960/96 86/168960/96
161280 60/168960/70 64/168960/83 67/168960/70 68/168960/83 71/168960/83 72/168960/70 76/168960/70 79/168960/70
168960 57/184320/70 60/176640/70 61/184320/70 62/184320/70 64/176640/70 65/184320/83 66/184320/70 67/176640/96 68/176640/83 69/184320/83 71/176640/96 72/176640/83 73/184320/70 74/184320/70 76/176640/83 77/207360/83 78/184320/70 79/176640/96 80/184320/83 81/184320/83 83/184320/96 84/207360/83 86/184320/96
176640 60/184320/70 64/184320/83 67/184320/70 68/184320/83 71/184320/83 72/184320/70 76/184320/70 79/184320/70
184320 57/199680/70 60/192000/70 61/199680/70 62/199680/70 64/192000/70 65/199680/83 66/199680/70 67/192000/96 68/192000/83 69/199680/83 71/192000/96 72/192000/83 73/199680/70 74/199680/70 76/192000/83 78/199680/70 79/192000/96 80/199680/83 81/199680/70 83/199680/96 86/199680/96
192000 60/199680/70 64/199680/83 67/199680/70 68/199680/83 71/199680/83 72/199680/70 76/199680/70 79/199680/70
199680 57/215040/70 60/207360/70 61/215040/70 62/215040/70 64/207360/70 65/215040/83 66/215040/70 67/207360/96 68/207360/83 69/215040/83 71/207360/96 72/207360/70 73/215040/70 74/215040/70 76/207360/83 78/215040/70 79/207360/96 80/215040/83 81/215040/70 83/215040/96 86/215040/96
207360 60/215040/70 64/215040/83 67/215040/70 68/215040/83 71/215040/83 72/215040/70 76/215040/70 79/215040/70
215040 57/230400/70 60/222720/70 61/230400/70 62/230400/70 64/222720/70 65/230400/83 66/230400/70 67/222720/96 68/222720/83 69/230400/83 71/222720/96 72/222720/70 73/230400/70 74/230400/70 76/222720/83 78/230400/70 79/222720/96 80/230400/83 81/230400/70 83/230400/96 86/230400/96
222720 60/230400/70 64/230400/83 67/230400/70 68/230400/83 71/230400/83 72/230400/70 76/230400/70 79/230400/70
230400 57/245760/70 60/238080/70 61/245760/70 62/245760/70 64/238080/70 65/245760/83 66/245760/70 67/238080/96 68/238080/83 69/245760/83 71/238080/96 72/238080/70 73/245760/70 74/245760/70 76/238080/83 78/245760/70 79/238080/96 80/245760/83 81/245760/70 83/245760/96 86/245760/96
238080 60/245760/70 64/245760/83 67/245760/70 68/245760/83 71/245760/83 72/245760/70 76/245760/70 79/245760/70
245760 55/261120/70 57/261120/70 59/261120/83 60/253440/70 61/261120/70 62/261120/96 63/261120/83 64/253440/70 65/261120/83 66/261120/96 67/253440/70 68/253440/83 69/261120/96 71/253440/83 72/253440/70 73/261120/70 74/261120/96 75/288000/83 76/253440/83 78/261120/96 79/253440/96 80/276480/83 81/261120/96 83/276480/96 86/276480/96
253440 60/261120/70 64/261120/83 67/261120/70 68/261120/83 71/261120/83 72/261120/70 76/261120/70 79/261120/70
261120 55/276480/70 57/268800/70 59/276480/83 60/268800/70 61/268800/70 62/268800/70 63/276480/83 64/268800/70 65/276480/83 66/268800/83 67/268800/70 68/268800/83 69/268800/83 71/268800/70 72/268800/70 73/268800/70 74/268800/70 76/268800/70 78/268800/70 79/268800/70 81/276480/70
268800 57/276480/70 60/276480/70 61/276480/70 62/276480/70 64/276480/70 66/276480/70 67/276480/70 68/276480/83 69/276480/70 71/276480/83 72/276480/70 73/276480/70 74/276480/70 76/276480/70 78/276480/70 79/276480/70
276480 55/291840/70 57/284160/70 59/291840/83 60/284160/70 61/284160/70 62/284160/70 63/291840/83 64/284160/70 65/291840/83 66/284160/83 67/284160/70 68/284160/83 69/284160/83 71/284160/70 72/284160/70 73/284160/70 74/284160/70 76/284160/70 78/284160/70 79/284160/70 81/291840/70
284160 57/291840/70 60/291840/70 61/291840/70 62/291840/70 64/291840/70 66/291840/70 67/291840/70 68/291840/83 69/291840/70 71/291840/83 72/291840/70 73/291840/70 74/291840/70 76/291840/70 78/291840/70 79/291840/70
291840 55/307200/70 57/299520/70 59/307200/83 60/299520/70 61/299520/70 62/299520/70 63/307200/83 64/299520/70 65/307200/83 66/299520/83 67/299520/70 68/299520/83 69/299520/83 71/299520/70 72/299520/70 73/299520/70 74/299520/70 76/299520/70 78/299520/70 79/299520/70 81/307200/70
299520 57/307200/70 60/307200/70 61/307200/70 62/307200/70 64/307200/70 66/307200/70 67/307200/70 68/307200/83 69/307200/70 71/307200/83 72/307200/70 73/307200/70 74/307200/70 76/307200/70 78/307200/70 79/307200/70
";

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
        if name == "Too Many Echoes" {
            // Holding the overlapping gates changes how much room is left for new echoes.
            let mut expected = String::new();
            for line in OVERLAPPING_ECHOES.lines() {
                let (start, notes) = line.split_once(' ').unwrap();
                for note in notes.split_whitespace() {
                    let (key, tail) = note.split_once('/').unwrap();
                    let (end, velocity) = tail.split_once('/').unwrap();
                    writeln!(expected, "{start} {end} {key} {velocity}").unwrap();
                }
            }
            assert_eq!(plays(&e), expected, "{name}");
        } else {
            assert_eq!(plays(&e), now, "{name}");
        }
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
