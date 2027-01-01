//! MIDI effects in a whole session: the pictures in their windows, and music to listen to.

mod support;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use moss_media_files::write_wav;
use moss_project_model::{
    Automated, Bpm, DrawnSteps, KeySignature,
    MidiEffect::{self, *},
    NewNote, PlayNote, SlotId, StepLane, TICKS_PER_QUARTER as BEAT, Ticks, TimeSignature, TrackId,
    TrackKind, UndoScope,
};
use moss_project_session::{Format, Instrument, LevelMeter, RegionLevels};
use support::{Rig, peak};

const BAR: Ticks = 4 * BEAT;
const SIXTEENTH: Ticks = BEAT / 4;

/// Start and length in ticks, the keys, and how hard they are struck.
type Strike = (Ticks, Ticks, Vec<u8>, u8);

/// Strikes of these keys that are held for a whole number of sixteenths.
fn at(start: Ticks, length: Ticks, keys: &[u8], velocity: u8) -> Strike {
    let [start, length] = [start, length].map(|it| it * SIXTEENTH);
    (start, length, keys.to_vec(), velocity)
}

/// A preset of an effect, and what is turned after that.
type Loaded = (MidiEffect, &'static str, &'static [(u16, f64)]);

struct Part {
    instrument: Instrument,
    sound: &'static str,
    effects: Vec<Loaded>,
    strikes: Vec<Strike>,
    decibels: f64,
}

/// Puts a track with one region into the song.
fn add(rig: &mut Rig, bars: Ticks, part: &Part) -> (TrackId, Vec<SlotId>) {
    let name = part.instrument.name();
    let track = rig.edit(|e| e.add_track(TrackKind::Instrument, name, None));
    let track = track.unwrap();
    let slot = rig.insert_instrument(track, part.instrument).unwrap();
    let sounds = part.instrument.presets();
    let sound = sounds.iter().position(|name| *name == part.sound);
    rig.load_preset(slot, sound.unwrap_or(0)).unwrap();
    let mut slots = Vec::new();
    for (effect, preset, turned) in &part.effects {
        let slot = rig.insert_midi_effect(track, *effect, None).unwrap();
        let mut presets = effect.presets().iter();
        let index = presets.position(|it| it.name == *preset);
        rig.load_preset(slot, index.unwrap_or_else(|| panic!("no {preset}")))
            .unwrap();
        let turned = turned.iter().map(|(id, value)| (*id, Some(*value)));
        rig.turn_knobs(slot, &turned.collect::<Vec<_>>()).unwrap();
        slots.push(slot);
    }
    let notes = part.strikes.iter();
    let notes = notes.flat_map(|(start, length, keys, velocity)| {
        keys.iter().map(|key| NewNote {
            start: *start,
            length: *length,
            key: *key,
            velocity: *velocity,
            hold: Default::default(),
        })
    });
    let notes: Vec<_> = notes.collect();
    rig.edit(|e| {
        e.set_volume(track, part.decibels)?;
        let clip = e.add_midi_clip(track, 0, bars * BAR, name)?;
        let source = e.project().clip(clip).unwrap().source;
        e.add_notes(source, &notes)
    })
    .unwrap();
    (track, slots)
}

fn synth(sound: &'static str, effects: &[Loaded], strikes: Vec<Strike>, decibels: f64) -> Part {
    Part {
        instrument: Instrument::Synth,
        sound,
        effects: effects.to_vec(),
        strikes,
        decibels,
    }
}

#[test]
fn a_group_of_midi_knobs_is_one_edit_and_undo_leaves_a_later_turn() {
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let slot = rig.insert_midi_effect(track, Transposer, None).unwrap();
    let numbers = |rig: &Rig| [3021, 4289, 4291].map(|id| rig.knob(slot, id).unwrap());
    let before = numbers(&rig);
    let steps = rig.editor().history_len();
    assert!(
        rig.change_knobs("Change Scale", slot, &[(3021, 2.), (9999, 1.)])
            .is_err()
    );
    assert_eq!(numbers(&rig), before);
    assert_eq!(rig.editor().history_len(), steps);

    rig.change_knobs(
        "Change Scale",
        slot,
        &[(3021, 2.), (4289, 2.), (4291, -10.)],
    )
    .unwrap();
    assert_eq!(numbers(&rig), [2., 2., 0.]);
    assert_eq!(rig.editor().history_len(), steps + 1);

    rig.turn_knobs(slot, &[(3020, Some(7.))]).unwrap();
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Change Scale");
    assert_eq!(numbers(&rig), before);
    assert_eq!(rig.knob(slot, 3020), Some(7.));
}

/// What an effect alone makes of these notes in the first bar.
fn plays(rig: &Rig, slot: SlotId, notes: &[PlayNote]) -> Vec<PlayNote> {
    rig.midi_chain_of(slot).unwrap().plays(notes, BAR)
}

#[test]
fn a_window_shows_what_the_hand_does_and_the_song_gets_it_then() {
    let mut rig = Rig::new("Anna");
    let strikes = vec![at(0, 16, &[60, 64, 67], 100)];
    let part = synth("Reed Piano", &[(Arpeggiator, "Canter", &[])], strikes, 0.);
    let (track, slots) = add(&mut rig, 1, &part);
    let slot = slots[0];
    let keys = [60, 64, 67].map(|key| PlayNote {
        hold: Default::default(),
        start: 0,
        end: BAR,
        key,
        velocity: 100,
    });
    let shown = |rig: &Rig| plays(rig, slot, &keys);
    let heard = |rig: &Rig| rig.project().performance(track).notes;
    let before = shown(&rig);
    assert_eq!(before, heard(&rig));
    assert_eq!(before.len(), 12);

    // A knob in the hand, and a step under the pointer.
    let order = Automated::Knob(slot, 3000);
    rig.hold(order, 1.);
    let rest = DrawnSteps {
        slot,
        lane: StepLane::Kind,
        values: [(0, 1)].into(),
    };
    rig.draw_midi_steps(rest.clone(), false).unwrap();
    let held = shown(&rig);
    assert_eq!(held.len(), 8);
    assert_eq!(heard(&rig), before, "nothing is written yet");
    assert_eq!(rig.midi_fields(slot)[&StepLane::Kind.id(0)], 1.);

    rig.release(order).unwrap();
    rig.draw_midi_steps(rest, true).unwrap();
    assert_eq!(shown(&rig), held);
    assert_eq!(heard(&rig), held);
}

#[test]
fn the_grid_of_a_window_is_that_of_the_song_and_of_the_hand() {
    let mut rig = Rig::new("Anna");
    let part = synth(
        "Reed Piano",
        &[(Arpeggiator, "Ascending", &[])],
        Vec::new(),
        0.,
    );
    let (track, slots) = add(&mut rig, 4, &part);
    let slot = slots[0];
    let seven = TimeSignature::new(7, 8);
    rig.edit(|e| e.set_signature(BAR, seven)).unwrap();
    let from = |rig: &Rig, from| {
        rig.midi_chain_of(slot)
            .unwrap()
            .lines_from(from, 3)
            .unwrap()
    };
    assert_eq!(from(&rig, 100).ticks, [0, SIXTEENTH, 2 * SIXTEENTH]);

    // Rate in the hand, at 1/4. The bar of 7/8 ends with half a step.
    rig.hold(Automated::Knob(slot, 3001), 1. / 11.);
    let shown = from(&rig, BAR + 2 * BEAT);
    assert_eq!(shown.step, BEAT);
    let bar = BAR + 7 * BEAT / 2;
    assert_eq!(shown.ticks, [BAR + 2 * BEAT, BAR + 3 * BEAT, bar]);

    // Chance in the hand at 0: nothing is heard, but the picture still knows the steps.
    rig.hold(Automated::Knob(slot, 4004), 0.);
    let key = [PlayNote {
        hold: Default::default(),
        start: 0,
        end: BAR,
        key: 60,
        velocity: 100,
    }];
    assert_eq!(plays(&rig, slot, &key), []);
    let chain = rig.midi_chain_of(slot).unwrap();
    let all = chain.letting_all().plays(&key, BAR);
    let starts: Vec<_> = all.iter().map(|note| note.start).collect();
    assert_eq!(starts, [0, BEAT, 2 * BEAT, 3 * BEAT]);

    let instrument = rig.project().slots(track)[0].id;
    assert_eq!(rig.midi_chain_of(instrument), None);
}

#[test]
fn a_window_knows_the_scale_of_a_transposer_in_the_song_and_in_the_hand() {
    let mut rig = Rig::new("Anna");
    let track = rig.edit(|e| e.add_track(TrackKind::Instrument, "Keys", None));
    let slot = rig.insert_midi_effect(track.unwrap(), Transposer, None);
    let slot = slot.unwrap();
    let minor = KeySignature::parse("A minor");
    rig.edit(|e| e.set_key(BAR, minor, false)).unwrap();
    let scale = |rig: &Rig, at| rig.midi_chain_of(slot).unwrap().scale(at);
    // Nothing is corrected until somebody has Song Key in the hand.
    assert_eq!(scale(&rig, 0), Some((0, 0)));
    rig.hold(Automated::Knob(slot, 4289), 1. / 15.);
    let tones = |tones: &[u16]| tones.iter().fold(0, |all, tone| all | 1 << tone);
    let major = tones(&[0, 2, 4, 5, 7, 9, 11]);
    assert_eq!(scale(&rig, BAR - 1), Some((0, major)));
    let minor = tones(&[0, 2, 3, 5, 7, 8, 10]);
    assert_eq!(scale(&rig, BAR), Some((9, minor)));
    rig.release(Automated::Knob(slot, 4289)).unwrap();
}

#[test]
fn undoing_a_slot_removal_does_not_restore_its_unfinished_drawing() {
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let slot = rig.insert_midi_effect(track, Arpeggiator, None).unwrap();
    let notes = [PlayNote {
        hold: Default::default(),
        start: 0,
        end: BAR,
        key: 60,
        velocity: 100,
    }];
    let heard = |rig: &Rig| plays(rig, slot, &notes);
    let before = heard(&rig);
    let rest = DrawnSteps {
        slot,
        lane: StepLane::Kind,
        values: [(0, 1)].into(),
    };
    rig.draw_midi_steps(rest, false).unwrap();
    assert_ne!(heard(&rig), before);

    rig.remove_plugin(slot).unwrap();
    assert!(rig.project().slot(slot).is_none());
    rig.tick();
    rig.undo(UndoScope::Everything).unwrap();
    assert!(rig.project().slot(slot).is_some());
    assert_eq!(heard(&rig), before);
}

/// The notes of this song are compared in `moss-project-model`.
#[test]
fn a_song_of_0_2_13_opens_sounds_and_is_left_as_it_was() {
    let saved = include_bytes!("../../project-model/src/tests/fixtures/0.2.13/midi-effects.log");
    let mut rig = Rig::without_project("Ben");
    std::fs::create_dir(rig.song()).unwrap();
    let log = rig.song().join("changes.log");
    std::fs::write(&log, saved).unwrap();
    rig.open();
    rig.play_from(0);
    let sound = rig.play_for(Duration::from_secs(2));
    assert!(peak(&sound) > 0.01, "nothing sounds");
    rig.stop();
    rig.tick();
    // Ben has said his name, and nothing else.
    assert!(std::fs::read(&log).unwrap().starts_with(saved));
    let me = rig.profile.me().id;
    let mine = rig.history().into_iter();
    let mine = mine.filter(|it| it.author.person == me).map(|it| it.label);
    assert_eq!(mine.collect::<Vec<_>>(), ["Introduce"]);

    // A preset takes the place of the old numbers, and is there after the next start.
    let tracks: Vec<_> = rig
        .project()
        .tracks_in_order()
        .iter()
        .map(|t| t.id)
        .collect();
    let slot = rig.project().midi_slots(tracks[0])[0].id;
    let names = Arpeggiator.presets().iter();
    let line = { names }.position(|it| it.name == "Rubber Line").unwrap();
    rig.load_preset(slot, line).unwrap();
    rig.open();
    let knobs = rig.project().slot(slot).unwrap().knobs.clone();
    let mut preset = Arpeggiator.preset(line).unwrap();
    preset.retain(|(id, value)| Arpeggiator.usual(*id).map(f64::from) != Some(*value));
    assert_eq!(knobs, preset.into_iter().collect());
}

/// What stands where it does in a new effect is not in the song, and the same preset again is no
/// step.
#[test]
fn a_preset_is_one_step_and_the_same_one_again_is_none() {
    let mut rig = Rig::new("Anna");
    let track = rig.edit(|e| e.add_track(TrackKind::Instrument, "Keys", None));
    let track = track.unwrap();
    for effect in MidiEffect::ALL {
        let slot = rig.insert_midi_effect(track, effect, None).unwrap();
        for (index, preset) in effect.presets().iter().enumerate().rev() {
            let name = preset.name;
            let before = rig.project().clone();
            let steps = rig.editor().history_len();
            rig.load_preset(slot, index).unwrap();
            let after = rig.project().clone();
            let stored = &after.slot(slot).unwrap().knobs;
            let usual = |id| effect.usual(id).map(f64::from);
            for (id, value) in effect.preset(index).unwrap() {
                let stands = stored.get(&id).copied();
                assert_eq!(stands.or(usual(id)), Some(value), "{name}, {id}");
            }
            let mut stored = stored.iter();
            assert!(
                stored.all(|(id, value)| usual(*id) != Some(*value)),
                "{name}"
            );
            rig.load_preset(slot, index).unwrap();
            assert_eq!(*rig.project(), after, "{name}");
            assert_eq!(rig.editor().history_len(), steps + 1, "{name}");
            rig.undo(UndoScope::Everything).unwrap();
            assert_eq!(*rig.project(), before, "{name}");
            rig.redo(UndoScope::Everything).unwrap();
            assert_eq!(*rig.project(), after, "{name}");
        }
    }
}

// ---- music to listen to ---------------------------------------------------------

struct Clip {
    name: &'static str,
    bpm: f64,
    bars: Ticks,
    key: &'static str,
    parts: Vec<Part>,
}

/// Sixteen letters a bar: `x` is a stroke, `o` a soft one.
fn drums(rows: &[(u8, &str)], bars: Ticks) -> Vec<Strike> {
    let mut strikes = Vec::new();
    for bar in 0..bars {
        for (key, row) in rows {
            let of_this_bar = row.chars().cycle().skip(bar as usize * 16).take(16);
            for (step, letter) in (0..).zip(of_this_bar) {
                let velocity = match letter {
                    'x' => 104,
                    'o' => 58,
                    _ => continue,
                };
                strikes.push(at(bar * 16 + step, 1, &[*key], velocity));
            }
        }
    }
    strikes
}

fn kit(effects: &[Loaded], rows: &[(u8, &str)], bars: Ticks, decibels: f64) -> Part {
    Part {
        instrument: Instrument::Drums,
        sound: "Studio",
        effects: effects.to_vec(),
        strikes: drums(rows, bars),
        decibels,
    }
}

const HOUSE: &[(u8, &str)] = &[
    (36, "x...x...x...x..."),
    (39, "....x.......x..."),
    (42, "..x...x...x...x."),
];
const STRAIGHT: &[(u8, &str)] = &[
    (36, "x.......x.x....."),
    (38, "....x.......x..o"),
    (42, "x.x.x.x.x.x.x.x."),
];

/// The same chords for each bar, one after the other.
fn chords(all: &[&[u8]], velocity: u8) -> Vec<Strike> {
    let bars = (0..).zip(all);
    bars.map(|(bar, keys)| at(bar * 16, 16, keys, velocity))
        .collect()
}

/// As hands are: no two keys come down together, and not on the beat. In ticks.
fn by_hand(all: &[&[u8]]) -> Vec<Strike> {
    let off = [95, -210, 340, 60, 265, -150, -385, 20, 180, -300, 110, 240];
    let mut off = off.iter().cycle();
    let bars = (0..).zip(all);
    let strikes = bars.flat_map(|(bar, keys)| {
        keys.iter()
            .map(move |key| (bar * BAR, *key))
            .collect::<Vec<_>>()
    });
    let strikes = strikes.map(|(start, key)| {
        let start = (start + off.next().unwrap()).max(0);
        (start, BAR - 600, vec![key], 96)
    });
    strikes.collect()
}

fn clips() -> Vec<Clip> {
    const LOW: &[&[u8]] = &[&[33, 40, 43], &[33, 40, 43], &[29, 36, 41], &[31, 38, 43]];
    const HIGH: &[&[u8]] = &[
        &[57, 60, 64, 71],
        &[53, 57, 60, 64],
        &[52, 55, 60, 67],
        &[55, 60, 62, 67],
    ];
    const ROOTS: &[&[u8]] = &[&[33, 45], &[29, 41], &[36, 48], &[31, 43]];
    const SONG_KEY: Loaded = (Transposer, "Song Key", &[]);
    let one_finger = || {
        let melody = [62, 65, 67, 69, 70, 69, 67, 64];
        let strikes = (0..).zip(melody);
        let strikes = strikes.map(|(i, key)| at(i * 8, 7, &[key], 92));
        strikes.collect::<Vec<_>>()
    };
    let strummed = || {
        let bars = (0..).zip([45, 41, 48, 43]);
        let hits = [
            (0, 2, 104),
            (4, 2, 84),
            (6, 2, 72),
            (10, 2, 80),
            (12, 2, 98),
            (14, 2, 70),
        ];
        let bars = bars.flat_map(|(bar, key)| {
            hits.map(|(step, length, velocity)| at(bar * 16 + step, length, &[key], velocity))
        });
        bars.collect::<Vec<_>>()
    };
    let bell = vec![
        at(0, 2, &[76], 96),
        at(12, 2, &[79], 84),
        at(20, 2, &[74], 92),
        at(32, 2, &[72], 96),
        at(44, 2, &[71], 80),
    ];
    let piano = |effects: &[Loaded], strikes| synth("Reed Piano", effects, strikes, -4.);
    let clip = |name, bpm, bars, key, parts| Clip {
        name,
        bpm,
        bars,
        key,
        parts,
    };
    const NOTHING: &[Loaded] = &[];
    // Close voices, and a short strum.
    const IN_KEY: &[Loaded] = &[
        (Chord, "Ninth in Key", &[(4256, 60.), (4259, 1.)]),
        SONG_KEY,
    ];
    const PLAYED: &[Loaded] = &[
        (Randomizer, "Steady Drummer", &[]),
        (Randomizer, "Living Hi-Hat", &[]),
        (NoteRepeater, "Hat Doubles", &[]),
    ];
    const TIGHT: &[Loaded] = &[(Arpeggiator, "Ascending", &[(4002, 0.)])];
    const CAUGHT: &[Loaded] = &[(Arpeggiator, "Ascending", &[])];
    let mut all = vec![
        clip(
            "01-pulse-chords-and-off-beat-bass",
            122.,
            4,
            "A minor",
            vec![
                synth(
                    "Flute Organ",
                    &[(Arpeggiator, "Pulse Chords", &[])],
                    chords(HIGH, 100),
                    -5.,
                ),
                synth(
                    "Rubber Bass",
                    &[(Arpeggiator, "Off-Beat Bass", &[])],
                    chords(ROOTS, 104),
                    -4.,
                ),
                kit(&[], HOUSE, 4, -4.),
            ],
        ),
        clip(
            "02-rubber-line",
            112.,
            4,
            "A minor",
            vec![
                synth(
                    "Rubber Bass",
                    &[(Arpeggiator, "Rubber Line", &[])],
                    chords(LOW, 104),
                    -2.,
                ),
                kit(&[(Randomizer, "Steady Drummer", &[])], STRAIGHT, 4, -5.),
            ],
        ),
        clip(
            "03-left-hand-right-hand",
            88.,
            3,
            "A minor",
            vec![
                piano(
                    &[
                        (Arpeggiator, "Left Hand, Right Hand", &[]),
                        (Randomizer, "Piano Hands", &[]),
                    ],
                    chords(
                        &[&[45, 57, 60, 64], &[41, 57, 60, 65], &[43, 55, 59, 62]],
                        96,
                    ),
                ),
                synth(
                    "Flute Organ",
                    &[(Randomizer, "Breath", &[])],
                    vec![
                        at(4, 6, &[72], 90),
                        at(10, 6, &[76], 96),
                        at(16, 10, &[77], 100),
                        at(28, 4, &[76], 88),
                        at(32, 14, &[74], 94),
                    ],
                    -9.,
                ),
            ],
        ),
        clip(
            "04-found-riff",
            120.,
            4,
            "A minor",
            vec![
                synth(
                    "Glass Pluck",
                    &[
                        (Arpeggiator, "Found Riff", &[]),
                        (NoteRepeater, "Dotted Echo", &[(3040, 2.)]),
                    ],
                    chords(HIGH, 100),
                    -4.,
                ),
                kit(&[], HOUSE, 4, -6.),
            ],
        ),
        clip(
            "06-strummed-eighths",
            108.,
            4,
            "A minor",
            vec![synth(
                "Short Wire",
                &[
                    (Chord, "Strummed Eighths", &[]),
                    SONG_KEY,
                    (Randomizer, "Piano Hands", &[]),
                ],
                strummed(),
                -4.,
            )],
        ),
        clip(
            "08-dotted-echo-and-dropped-ball",
            104.,
            4,
            "A minor",
            vec![
                synth(
                    "Chiming Bell",
                    &[(NoteRepeater, "Dotted Echo", &[])],
                    bell,
                    -4.,
                ),
                synth(
                    "Glass Pluck",
                    &[(NoteRepeater, "Dropped Ball", &[])],
                    vec![at(48, 2, &[69], 104)],
                    -6.,
                ),
            ],
        ),
        clip(
            "09-small-song",
            112.,
            4,
            "A minor",
            vec![
                synth(
                    "Rubber Bass",
                    &[(Arpeggiator, "Canter", &[])],
                    chords(ROOTS, 100),
                    -5.,
                ),
                synth(
                    "Slow Air Pad",
                    &[(Chord, "Warm Open", &[]), SONG_KEY],
                    chords(&[&[57], &[53], &[60], &[55]], 84),
                    -10.,
                ),
                synth(
                    "Chiming Bell",
                    &[(Arpeggiator, "Lantern Rain", &[])],
                    chords(HIGH, 84),
                    -11.,
                ),
                synth(
                    "Narrow Pulse Lead",
                    &[(Transposer, "Up a Third", &[])],
                    vec![
                        at(8, 4, &[69], 84),
                        at(12, 6, &[72], 92),
                        at(24, 8, &[67], 88),
                        at(40, 6, &[71], 90),
                        at(52, 8, &[69], 88),
                    ],
                    -13.,
                ),
                kit(PLAYED, STRAIGHT, 4, -4.),
            ],
        ),
    ];
    for (name, effects) in [
        ("05a-one-finger-without", NOTHING),
        ("05b-one-finger-with-chord-and-song-key", IN_KEY),
    ] {
        let parts = vec![piano(effects, one_finger())];
        all.push(clip(name, 112., 4, "D minor", parts));
    }
    for (name, effects) in [("07a-drums-without", NOTHING), ("07b-drums-played", PLAYED)] {
        all.push(clip(
            name,
            104.,
            4,
            "A minor",
            vec![kit(effects, STRAIGHT, 4, 0.)],
        ));
    }
    for (name, effects) in [
        ("10a-hands-off-the-beat-catch-0", TIGHT),
        ("10b-hands-off-the-beat-catch-48", CAUGHT),
    ] {
        let parts = vec![
            synth("Glass Pluck", effects, by_hand(HIGH), -3.),
            kit(&[], HOUSE, 4, -7.),
        ];
        all.push(clip(name, 120., 4, "A minor", parts));
    }
    all
}

fn rendered(clip: &Clip) -> Vec<f32> {
    let mut rig = Rig::new("Anna");
    rig.edit(|e| {
        e.set_bpm(Bpm::new(clip.bpm).unwrap())?;
        e.set_key(0, KeySignature::parse(clip.key), false)
    })
    .unwrap();
    for part in &clip.parts {
        add(&mut rig, clip.bars, part);
    }
    rig.play_for(Duration::from_millis(200));
    rig.play_from(0);
    let seconds = clip.bars as f64 * 240. / clip.bpm;
    rig.play_for(Duration::from_secs_f64((seconds + 1.4).min(10.)))
}

fn levels(sound: &[f32]) -> RegionLevels {
    let mut meter = LevelMeter::default();
    for [left, right] in sound.as_chunks().0 {
        meter.add((*left).into(), (*right).into());
    }
    meter.finish()
}

/// All of them are equally loud, and the last fifth of a second goes away.
fn write(sound: &[f32], to: &Path) -> RegionLevels {
    let measured = levels(sound);
    let gain = (-19. - measured.loudness_lufs).min(-1. - measured.true_peak_dbtp);
    let gain = 10_f64.powf(gain / 20.) as f32;
    let end = sound.len();
    let frames = sound.iter().enumerate();
    let sound = frames.map(|(i, v)| v * gain * ((end - i) as f32 / 19_200.).min(1.));
    let sound: Vec<_> = sound.collect();
    write_wav(to, &sound, 48_000., 2, Format::Pcm24).unwrap();
    levels(&sound)
}

/// Writes the music for the owner of a preset or an effect that has changed, and how loud each
/// preset is. `MOSS_CLIPS=folder cargo test --release -p moss-project-session --test
/// midi_effects -- --ignored`
#[test]
#[ignore = "writes files for people to listen to"]
fn write_clips_and_the_level_of_each_preset() {
    let folder = std::env::var_os("MOSS_CLIPS").expect("MOSS_CLIPS says where");
    let folder = Path::new(&folder);
    std::fs::create_dir_all(folder).unwrap();
    println!("clip,seconds,LUFS,true peak dBTP");
    for clip in clips() {
        let sound = rendered(&clip);
        let is = write(&sound, &folder.join(format!("{}.wav", clip.name)));
        let seconds = sound.len() as f64 / 96_000.;
        println!(
            "{},{seconds:.2},{:.1},{:.1}",
            clip.name, is.loudness_lufs, is.true_peak_dbtp
        );
    }

    println!("effect,preset,LUFS,true peak dBTP,LU against the same notes without an effect");
    let mut plain = BTreeMap::new();
    for effect in MidiEffect::ALL {
        for preset in effect.presets() {
            let (instrument, sound, strikes) = match effect {
                Arpeggiator => {
                    let four: &[&[u8]] = &[&[60, 64, 67, 71], &[57, 60, 64, 69]];
                    (Instrument::Synth, "Reed Piano", chords(four, 100))
                }
                _ if ["Snare Roll", "Hat Doubles", "Living Hi-Hat"].contains(&preset.name) => {
                    (Instrument::Drums, "Studio", drums(STRAIGHT, 2))
                }
                _ => {
                    let line = (0..8).map(|i| at(i * 4, 3, &[57 + 2 * i as u8], 100));
                    (Instrument::Synth, "Reed Piano", line.collect())
                }
            };
            let measured = |effects: Vec<Loaded>| {
                let part = Part {
                    instrument,
                    sound,
                    effects,
                    strikes: strikes.clone(),
                    decibels: -6.,
                };
                levels(&rendered(&Clip {
                    name: preset.name,
                    bpm: 120.,
                    bars: 2,
                    key: "C major",
                    parts: vec![part],
                }))
            };
            let before = (plain.entry(strikes.len())).or_insert_with(|| measured(Vec::new()));
            let is = measured(vec![(effect, preset.name, &[])]);
            println!(
                "{},\"{}\",{:.1},{:.1},{:+.1}",
                effect.name(),
                preset.name,
                is.loudness_lufs,
                is.true_peak_dbtp,
                is.loudness_lufs - before.loudness_lufs
            );
            assert!(is.loudness_lufs.is_finite(), "{} is silent", preset.name);
        }
    }
}
