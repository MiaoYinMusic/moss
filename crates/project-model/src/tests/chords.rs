//! Check how chords and keys are spelled, and how chords are placed, moved, transposed and repaired.

use super::*;
use crate::{
    Chord, ChordId, ChordKind::*, Extension::*, Extensions, KeySignature, MAX_TIME, NoteName,
    UndoScope::Edits,
};

fn chord(text: &str) -> Chord {
    Chord::parse(text).unwrap_or_else(|| panic!("{text}"))
}

fn key(text: &str) -> KeySignature {
    KeySignature::parse(text).unwrap_or_else(|| panic!("{text}"))
}

#[test]
fn the_circle_of_fifths_keeps_the_written_tonic_and_scale() {
    let tonics = "Cb Gb Db Ab Eb Bb F C G D A E B F# C# Abm Ebm Bbm Fm Cm Gm Dm Am Em Bm F#m C#m G#m D#m A#m";
    assert!(
        KeySignature::all()
            .map(|k| k.to_string())
            .eq(tonics.split_whitespace())
    );
    for k in KeySignature::all() {
        assert_eq!(key(&k.to_string()), k);
        assert_eq!(k.spell(k.tonic().pitch_class()), k.tonic());
        for pitch in 0..12 {
            assert_eq!(k.spell(pitch).pitch_class(), pitch);
        }
        for to in KeySignature::all() {
            assert!((-5..=6).contains(&k.distance_to(to)));
        }
    }
    for (text, canonical) in [
        ("A minor", "Am"),
        ("a min", "Am"),
        ("B♭ major", "Bb"),
        ("f♯m", "F#m"),
        (" C maj ", "C"),
    ] {
        assert_eq!(key(text).to_string(), canonical);
    }
    for text in ["", "H", "G#", "Cbb", "Dbm", "Am7", "a minor minor"] {
        assert_eq!(KeySignature::parse(text), None);
    }
    assert_eq!(KeySignature::new(8, false), None);
    assert_eq!(KeySignature::new(-8, true), None);
    assert_eq!(key("C").spell(1).to_string(), "C#");
    assert_eq!(key("F").spell(1).to_string(), "Db");
    assert_eq!(key("C#").spell(0).to_string(), "B#");
    assert_eq!(key("Cb").spell(4).to_string(), "Fb");
    for (target, by) in [("Am", 0), ("Cm", 0), ("F#", 6), ("G", -5), ("Em", 4)] {
        assert_eq!(key("C").distance_to(key(target)), by);
    }
    assert_eq!(key("Am").distance_to(key("C")), 0);
    assert_eq!(Chord::of_key(key("F#m")), chord("F#m"));
}

#[test]
fn every_combination_has_one_unambiguous_spelling() {
    for kind in [Major, Minor, Augmented, Diminished, Sus4, Sus2, Power] {
        for mask in 0..1 << Extensions::ALL.len() {
            let mut extensions = Extensions::default();
            for (i, e) in Extensions::ALL.into_iter().enumerate() {
                if mask & (1 << i) != 0 {
                    extensions = extensions.with(e);
                }
            }
            for (root, bass) in [
                ("C", None),
                ("Bb", NoteName::parse("F#")),
                ("F#", NoteName::parse("Bb")),
            ] {
                let c = Chord {
                    root: NoteName::parse(root).unwrap(),
                    kind,
                    extensions,
                    bass,
                };
                let text = c.to_string();
                assert!(text.is_ascii());
                assert_eq!(Chord::parse(&text), Some(c), "{text}");
                assert_eq!(Chord::parse(&c.symbol()), Some(c), "{text}");
            }
        }
    }
}

#[test]
fn lead_sheet_symbols_and_alternate_spellings() {
    for text in "C Cm Caug Cdim Csus4 Csus2 C5 C6 Cm6 C6/9 C7 Cmaj7 Cm7 Cm(maj7) Cdim7 Cm7b5 C9 Cmaj9 Cm9 C11 C13 Cadd9 C7sus4 C7b9 C7#9 Cmaj7#11 C/E F#m7b5/C C7(b9,#11) C6/9/E Cb5 C(b5)".split_whitespace() {
        assert_eq!(chord(text).to_string(), text);
    }
    for (text, expected) in [
        ("CM7", "Cmaj7"),
        ("Cma7", "Cmaj7"),
        ("CΔ", "Cmaj7"),
        ("CΔ7", "Cmaj7"),
        ("Cmin7", "Cm7"),
        ("C-7", "Cm7"),
        ("Cmi7", "Cm7"),
        ("C+", "Caug"),
        ("C°", "Cdim"),
        ("Co7", "Cdim7"),
        ("Cø", "Cm7b5"),
        ("Cø7", "Cm7b5"),
        ("C69", "C6/9"),
        ("Csus", "Csus4"),
        ("C7sus", "C7sus4"),
        ("C2", "Csus2"),
        ("C4", "Csus4"),
        ("Cadd2", "Cadd9"),
        ("Cm7(b5)", "Cm7b5"),
        ("C7(b9 #11)", "C7(b9,#11)"),
        ("  db ", "Db"),
        ("bb", "Bb"),
        (" f♯m7♭5/c ", "F#m7b5/C"),
    ] {
        assert_eq!(chord(text).to_string(), expected, "{text}");
    }
    assert_eq!(chord("Bb7#9").symbol(), "B♭7♯9");
    for text in [
        "",
        "7",
        "H",
        "C7alt",
        "C7b",
        "C7b9foo",
        "C/",
        "C6/8",
        "C/E/G",
        "C//E",
        "Cm7()",
        "C7(b9,)",
        "C7(b9",
        "C7b9)",
        "C7(maj7)",
        "C7(b5,#5)",
        "C77",
        "Cadd",
        "C##",
        "🎶",
    ] {
        assert_eq!(Chord::parse(text), None, "{text}");
    }
    let ex = Extensions::default()
        .with(Seventh)
        .with(MajorSeventh)
        .with(SharpFifth)
        .with(FlatFifth);
    assert!(ex.has(MajorSeventh) && !ex.has(Seventh));
    assert!(ex.has(FlatFifth) && !ex.has(SharpFifth));
    assert!(!ex.without(FlatFifth).has(FlatFifth));
}

#[test]
fn tones_and_preview_keep_the_bass_first_and_never_double_a_pitch() {
    for (name, pitches) in [
        ("C", vec![0, 4, 7]),
        ("C/E", vec![4, 0, 7]),
        ("G/B", vec![11, 7, 2]),
        ("Cdim7", vec![0, 3, 6, 9]),
        ("Cø", vec![0, 3, 6, 10]),
        ("C5", vec![0, 7]),
        ("Caug", vec![0, 4, 8]),
        ("Csus2", vec![0, 2, 7]),
        ("C7sus4", vec![0, 5, 7, 10]),
        ("C9", vec![0, 4, 7, 10, 2]),
        ("C11", vec![0, 4, 7, 10, 5]),
        ("C13", vec![0, 4, 7, 10, 9]),
        ("Cmaj7#11", vec![0, 4, 7, 11, 6]),
        ("Cm7#9", vec![0, 3, 7, 10]),
    ] {
        let c = chord(name);
        assert_eq!(c.pitch_classes(), pitches, "{name}");
        let notes = c.notes();
        assert_eq!(notes.len(), pitches.len());
        assert!(notes.is_sorted());
        assert!(notes.iter().all(|n| pitches.contains(&(n % 12))));
        if c.bass.is_some() {
            assert!((36..48).contains(&notes[0]));
        }
    }
}

#[test]
fn a_chord_is_named_from_its_pitches() {
    let named = |pitches: &[u8]| Chord::of_pitches(pitches).map(|c| c.symbol());
    for root in "C C♯ D E♭ E F F♯ G A♭ A B♭ B".split(' ') {
        for kind in ["", "m", "aug", "dim", "sus4", "sus2", "5"] {
            let text = format!("{root}{kind}");
            assert_eq!(named(&chord(&text).notes()), Some(text));
        }
    }
    for (pitches, name) in [
        (&[60, 64, 67, 71][..], "Cmaj7"),
        (&[67, 60, 76, 64, 64], "C"),
        (&[52, 60, 67], "C/E"),
        (&[55, 60, 64], "C/G"),
        (&[57, 60, 64, 67], "Am7"),
        (&[60, 64, 67, 69], "C6"),
        (&[53, 59, 62, 67], "G/F"),
        (&[50, 60, 64, 67], "C/D"),
        (&[59, 62, 65, 69], "Bm7♭5"),
        (&[59, 62, 65, 68], "Bdim7"),
        (&[60, 64, 67, 70, 74, 81], "C13(9)"),
        (&[60, 64, 67, 70, 75], "C7♯9"),
        (&[62, 67, 69, 72], "D7sus4"),
        (&[67, 60], "C5"),
        (&[55, 60], "C5/G"),
    ] {
        assert_eq!(named(pitches).as_deref(), Some(name), "{pitches:?}");
    }
    for pitches in [
        &[][..],
        &[60],
        &[60, 72],
        &[60, 64],
        &[60, 61, 62],
        &[127, 126, 125],
    ] {
        assert_eq!(named(pitches), None, "{pitches:?}");
    }
}

#[test]
fn a_named_chord_has_the_pitches_that_it_was_named_from() {
    let mut count = 0;
    for set in 1..1 << 12 {
        let tones: Vec<u8> = (0..12).filter(|tone| set >> tone & 1 != 0).collect();
        for lowest in &tones {
            let pitches: Vec<u8> = { tones.iter() }
                .map(|tone| 48 + tone + 12 * u8::from(tone < lowest))
                .collect();
            let Some(chord) = Chord::of_pitches(&pitches) else {
                continue;
            };
            count += 1;
            let mut classes = chord.pitch_classes();
            assert_eq!(classes[0], *lowest, "{chord}");
            classes.sort_unstable();
            assert_eq!(classes, tones, "{chord}");
        }
    }
    assert!(count > 1000, "{count}");
}

fn layout(e: &Editor) -> Vec<(Ticks, Ticks, String)> {
    e.project()
        .chords()
        .iter()
        .map(|c| (c.start, c.end(), c.chord.to_string()))
        .collect()
}

#[test]
fn placing_a_chord_cuts_both_edges_or_splits_the_middle() {
    let mut e = editor(0);
    let a = e.add_chord(0, Some(100), chord("A")).unwrap();
    let written = live_fields(&e);
    let before = e.project().clone();
    let b = e.add_chord(20, Some(40), chord("B")).unwrap();
    assert_eq!(
        layout(&e),
        [
            (0, 20, "A".into()),
            (20, 60, "B".into()),
            (60, 100, "A".into())
        ]
    );
    let right = e.project().chords()[2].id;
    assert_ne!(a, right);
    assert_eq!(e.project().chords()[0].id, a);
    e.resize_chord(b, 10, 80).unwrap();
    assert_eq!(
        layout(&e),
        [
            (0, 10, "A".into()),
            (10, 80, "B".into()),
            (80, 100, "A".into())
        ]
    );
    assert_eq!(e.project().chords()[2].id, right);
    e.write_chords(5..90, &[(10, 10, chord("C")), (25, 65, chord("D"))])
        .unwrap();
    assert_eq!(
        layout(&e),
        [
            (0, 5, "A".into()),
            (10, 20, "C".into()),
            (25, 90, "D".into()),
            (90, 100, "A".into())
        ]
    );
    assert!(e.project().chord_at(5).is_none());
    assert_eq!(e.project().chord_at(90).unwrap().id, right);
    e.write_chords(0..100, &[]).unwrap();
    assert!(e.project().chords().is_empty());
    for _ in 0..4 {
        e.undo(Edits).unwrap();
        check(&e);
    }
    assert_eq!(live_fields(&e), written);
    assert_eq!(e.project(), &before);
}

#[test]
fn a_group_covers_others_but_never_itself() {
    let mut e = editor(0);
    let a = e.add_chord(0, Some(10), chord("C")).unwrap();
    let b = e.add_chord(20, Some(10), chord("D")).unwrap();
    e.add_chord(40, Some(50), chord("E")).unwrap();
    let copies = e.copy_chords(&[b, a], 50).unwrap();
    assert_eq!(
        layout(&e),
        [
            (0, 10, "C".into()),
            (20, 30, "D".into()),
            (40, 50, "E".into()),
            (50, 60, "C".into()),
            (60, 70, "E".into()),
            (70, 80, "D".into()),
            (80, 90, "E".into())
        ]
    );
    assert_eq!(e.project().chord_at(70).unwrap().id, copies[0]);
    e.move_chords(&[b, a], 20).unwrap();
    assert_eq!(e.project().chord_at(20).unwrap().id, a);
    assert_eq!(e.project().chord_at(40).unwrap().id, b);
    e.delete_chords(&copies).unwrap();
    assert!(e.project().chord_at(50).is_none());
    check(&e);
}

#[test]
fn default_length_is_a_bar_or_until_the_next_chord() {
    let mut e = editor(0);
    e.set_signature(0, crate::TimeSignature::new(3, 4)).unwrap();
    let b = e.add_chord(2 * BEAT, None, chord("B")).unwrap();
    let a = e.add_chord(BEAT, None, chord("A")).unwrap();
    assert_eq!(
        layout(&e),
        [
            (BEAT, 2 * BEAT, "A".into()),
            (2 * BEAT, 5 * BEAT, "B".into())
        ]
    );
    assert_eq!(e.add_chord(BEAT, None, chord("C")).unwrap(), a);
    assert_eq!(e.project().chords()[0].length, BEAT);
    let before = e.document().clone();
    let count = e.history().len();
    e.move_chords(&[a, b], 0).unwrap();
    e.resize_chord(a, BEAT, 2 * BEAT).unwrap();
    e.set_chord(a, chord("C")).unwrap();
    let gone = ChordId::from_raw(9);
    assert!(e.add_chord(-1, None, chord("C")).is_err());
    assert!(e.add_chord(MAX_TIME, Some(1), chord("C")).is_err());
    assert!(e.add_chord(1, Some(Ticks::MAX), chord("C")).is_err());
    assert!(e.move_chords(&[a, b], MAX_TIME - 4 * BEAT).is_err());
    assert!(e.copy_chords(&[a, b], Ticks::MAX).is_err());
    assert!(e.delete_chords(&[a, gone]).is_err());
    assert!(e.resize_chord(b, 9, 9).is_err());
    for (start, length) in [(9, 1), (15, 3), (30, 10), (20, 0), (20, Ticks::MAX)] {
        assert!(
            e.write_chords(10..35, &[(10, 10, chord("A")), (start, length, chord("C"))])
                .is_err()
        );
    }
    assert_eq!(e.history().len(), count);
    assert_eq!(e.document(), &before);
    check(&e);
}

#[test]
fn transposition_stops_at_the_next_key_and_undo_restores_both() {
    let mut e = editor(0);
    e.set_key(4, Some(key("G")), false).unwrap();
    for (i, name) in ["C", "C", "Am", "G/B", "C"].iter().enumerate() {
        e.add_chord(i as Ticks, Some(1), chord(name)).unwrap();
    }
    let names = |e: &Editor| {
        e.project()
            .chords()
            .iter()
            .map(|c| c.chord.to_string())
            .collect::<Vec<_>>()
    };
    let written = live_fields(&e);
    let before = e.project().clone();
    e.set_key(1, Some(key("Db")), true).unwrap();
    assert_eq!(names(&e), ["C", "Db", "Bbm", "Ab/C", "C"]);
    assert_eq!(e.project().keys().next_after(1), Some(4));
    assert_eq!(e.undo(Edits).unwrap(), "Change Key Signature");
    assert_eq!(live_fields(&e), written);
    assert_eq!(e.project(), &before);
    e.redo(Edits).unwrap();
    e.set_key(1, None, true).unwrap();
    assert_eq!(e.project(), &before);
    e.set_key(0, Some(key("Am")), true).unwrap();
    assert_eq!(e.project().chords(), before.chords());
    e.move_key(4, 2).unwrap();
    assert_eq!(e.project().keys().at(3), key("G"));
    assert_eq!(e.project().chords(), before.chords());
    let doc = e.document().clone();
    e.move_key(2, 2).unwrap();
    assert!(e.move_key(2, -1).is_err());
    assert!(e.move_key(4, 1).is_err());
    assert!(e.move_key(0, 1).is_err());
    assert!(e.set_key(0, None, true).is_err());
    assert_eq!(e.document(), &doc);
    for (name, expected) in [("C", "E"), ("F/A", "A/C#")] {
        assert_eq!(chord(name).transposed(4, key("E")), chord(expected));
    }
    check(&e);
}

#[test]
fn bad_values_are_repaired_in_the_project_and_future_bits_survive() {
    use crate::project::value::Birth;
    use crate::{ChangeKind, Field, ObjectId, Value};

    let mut e = editor(0);
    let mut bad = chord("C");
    bad.root.letter = 255;
    bad.root.accidental = -80;
    let bits = |ex: u16| postcard::to_stdvec(&ex).unwrap();
    bad.extensions = postcard::from_bytes(&bits(0x8006_u16)).unwrap();
    let id = e
        .edit(ChangeKind::Edit, "Import", |e| {
            let id = e.new_id();
            e.put(
                id,
                Field::BIRTH,
                Birth::Chord {
                    start: -1,
                    length: Ticks::MAX,
                    chord: bad,
                    author: e.me(),
                },
            );
            let key = Value::from_bytes(&[16, 100, 0]);
            e.put(ObjectId::signature_at(0), Field::KEY_SIGNATURE, key);
            Ok(id)
        })
        .unwrap();
    let span = e.project().chord_at(0).unwrap();
    assert_eq!(span.end(), MAX_TIME);
    assert_eq!(span.chord.to_string(), "Bb7");
    assert_eq!(e.project().keys().at(0).fifths(), 7);
    let ex = span.chord.extensions.with(MajorSeventh);
    assert_eq!(postcard::to_stdvec(&ex).unwrap(), bits(0x8004_u16));
    assert!(
        matches!(e.document().record(id).unwrap().birth(), Some(Birth::Chord { chord, .. }) if *chord == bad)
    );
    check(&e);
}

#[test]
fn a_damaged_chord_does_not_leave_a_tick_or_cut_its_neighbour() {
    use crate::project::value::Birth;
    use crate::{ChangeKind, Field};

    let mut e = editor(0);
    e.add_chord(0, Some(100), chord("G")).unwrap();
    e.edit(ChangeKind::Edit, "Import", |e| {
        for (start, length) in [
            (10, 0),
            (20, Ticks::MIN),
            (Ticks::MIN, Ticks::MAX),
            (Ticks::MAX, 1),
        ] {
            let id = e.new_id();
            e.put(
                id,
                Field::BIRTH,
                Birth::Chord {
                    start,
                    length,
                    chord: chord("C"),
                    author: e.me(),
                },
            );
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(layout(&e), [(0, 100, "G".into())]);
    check(&e);
}

#[test]
fn confirming_a_symbol_keeps_unknown_extensions_without_an_edit() {
    let mut e = editor(0);
    let mut future = chord("C7");
    future.extensions = postcard::from_bytes(&postcard::to_stdvec(&0x8002_u16).unwrap()).unwrap();
    let id = e.add_chord(0, Some(BAR), future).unwrap();
    let before = e.document().clone();
    e.set_chord(id, chord("C7")).unwrap();
    assert_eq!(
        e.write_chords(0..BAR, &[(0, BAR, chord("C7"))]).unwrap(),
        [id]
    );
    assert_eq!(e.document(), &before);
    e.set_chord(id, chord("G7")).unwrap();
    assert_eq!(e.project().chords()[0].chord.extensions, future.extensions);
}

#[test]
fn only_the_edges_that_changed_are_written() {
    use crate::Field;

    let mut e = editor(0);
    let id = e.add_chord(100, Some(100), chord("C")).unwrap();
    let fields = |e: &mut Editor| {
        let change = e.take_outgoing().pop().unwrap();
        change
            .writes
            .iter()
            .filter(|w| w.object == id.0)
            .map(|w| w.field)
            .collect::<Vec<_>>()
    };
    e.resize_chord(id, 80, 200).unwrap();
    assert_eq!(fields(&mut e), [Field::LEFT]);
    e.move_chords(&[id], 100).unwrap();
    assert_eq!(fields(&mut e), [Field::START]);
    e.resize_chord(id, 180, 290).unwrap();
    assert_eq!(fields(&mut e), [Field::RIGHT]);
    e.resize_chord(id, 190, 300).unwrap();
    assert_eq!(fields(&mut e), [Field::LEFT, Field::RIGHT]);
    e.move_and_resize_chord(id, 400, 50).unwrap();
    assert_eq!(fields(&mut e), [Field::START, Field::RIGHT]);
    assert_eq!(layout(&e), [(400, 450, "C".into())]);
}
