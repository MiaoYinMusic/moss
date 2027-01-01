use super::*;

const HZ: Parameter = range(1, "Frequency", Hertz, 20., 1000., 20000., 100.);
const LEVEL: Parameter = percent(2, "Level", 25.);

#[test]
fn ranges_pass_through_the_midpoint_and_round_trip() {
    for p in [
        HZ,
        LEVEL,
        range(3, "Attack", Milliseconds, 0., 200., 6600., 6.),
    ] {
        let Kind::Range { min, mid, max, .. } = p.kind else {
            unreachable!()
        };
        assert_eq!([0., 0.5, 1.].map(|t| p.from_unit(t)), [min, mid, max]);
        for i in 0..=256 {
            let t = i as f64 / 256.;
            assert!((p.to_unit(p.from_unit(t)) - t).abs() < 1e-10);
        }
    }
}

#[test]
fn a_logarithm_goes_the_way_back() {
    for i in -4000..=4000 {
        let x = f64::from(i) * 0.013;
        assert!((log2(octaves(x)) - x).abs() < 1e-9, "{x}");
        assert!((log2(x.abs() + 1e-9) - (x.abs() + 1e-9).log2()).abs() < 1e-13);
        // Exact for whole octaves.
        let whole = f64::from(i % 60);
        assert_eq!(log2(octaves(whole)), whole);
    }
}

#[test]
fn text_accepts_units_spacing_and_choice_labels() {
    assert_eq!(HZ.parse("1.2k"), Some(1200.));
    assert_eq!(HZ.text(1200.), "1.2 kHz");
    assert_eq!(HZ.parse_unclamped("21 kHz"), Some(21000.));
    assert_eq!(HZ.parse("21 kHz"), Some(20000.));
    // The text of a slow wave gives the same wave again.
    let slow = range(1, "Rate", Hertz, 0.05, 1., 20., 0.37);
    for (rate, text) in [(0.05, "0.05 Hz"), (0.37, "0.37 Hz"), (1., "1 Hz")] {
        assert_eq!(slow.text(rate), text);
        assert_eq!(slow.parse(text), Some(rate));
    }
    assert_eq!(HZ.text(62.54), "62.5 Hz");
    let fine = range(1, "Fine", Cents, -100., 0., 100., 0.);
    assert_eq!(fine.text(-3.5), "−3.5 ct");
    assert_eq!(fine.parse("−3.5 ct"), Some(-3.5));
    assert_eq!(switch(1, "Mono", true).parse(" OFF "), Some(0.));
    assert_eq!(
        range(1, "Ratio", Ratio, 1., 4., 30., 4.).parse("3:1"),
        Some(3.)
    );
    let note = choice(1, "Note", &["1/8", "1/8 T"], 0.);
    assert_eq!(note.parse("1/8 t"), Some(1.));
    assert_eq!(note.parse("1/8T"), Some(1.));
    let octave = choice(2, "Octave", &["−2", "−1", "0", "+1"], 2.);
    assert!(octave.needs_text());
    assert_eq!(octave.parse("-1"), Some(1.));
    assert_eq!(octave.parse("3"), None);
}

/// A curve goes through what lies between two of them, and the sound takes the nearest one.
#[test]
fn a_count_is_written_as_the_number_that_counts() {
    let voices = range(1, "Voices", Count, 1., 8.5, 16., 16.);
    assert_eq!([7.43, 7.5, 9.6].map(|n| voices.text(n)), ["7", "8", "10"]);
    let octave = range(1, "Octave", Count, -4., 0., 4., 0.);
    assert_eq!([-0.4, -1.5].map(|n| octave.text(n)), ["0", "−2"]);
    let semitone = range(1, "Semitone", WholeSemitones, -12., 0., 12., 0.);
    assert_eq!(semitone.text(6.6), "7 st");
    for knob in [voices, semitone] {
        assert_eq!(knob.parse(&knob.text(6.6)), Some(7.));
    }
}

#[test]
fn dotted_note_choices_accept_the_old_spelling() {
    let note = choice(1, "Note", &["1/8 D", "1/8", "1/8 T"], 1.);
    assert_eq!(note.parse(" 1/8. "), Some(0.));
    assert_eq!(note.parse("1/8 D"), Some(0.));
    assert_eq!(note.parse("1/8T"), Some(2.));
    assert_eq!(note.parse("1/8. T"), None);
    let other = choice(2, "Other", &["Part.", "Part D"], 0.);
    assert_eq!(other.parse("Part."), Some(0.));
}

#[test]
fn a_list_keeps_its_positions_when_it_grows() {
    let today = list(1, "Table", &["Saw", "Glass"], 128, 0.);
    let later = list(1, "Table", &["Saw", "Glass", "Bow"], 128, 0.);
    for item in 0..128 {
        let item = f64::from(item);
        assert_eq!(today.to_unit(item), later.to_unit(item));
        assert_eq!(today.from_unit(today.to_unit(item)), item);
    }
    // What a newer Moss has written stays, so that somebody can be told.
    assert_eq!(today.clamp(2.), 2.);
    assert_eq!([1., 2.].map(|item| today.knows(item)), [true, false]);
    assert!(later.knows(2.));
    assert_eq!([1., 2.].map(|item| today.text(item)), ["Glass", "2"]);
    // But nobody can choose it by hand.
    assert_eq!(
        ["glass", "1", "2"].map(|text| today.parse(text)),
        [Some(1.), Some(1.), None]
    );
    assert_eq!(today.clamp(f64::INFINITY), 127.);
}

#[test]
fn a_grown_choice_keeps_old_positions() {
    const OLD: Parameter = choice(0, "Type", &["Room", "Hall", "Plate"], 1.);
    const NEW: Parameter = choice(
        0,
        "Type",
        &["Room", "Hall", "Plate", "Chamber", "Bloom", "Foil"],
        1.,
    )
    .grown(3);
    for item in 0..3 {
        assert_eq!(NEW.to_unit(item.into()), OLD.to_unit(item.into()));
    }
    for item in 0..6 {
        let position = NEW.to_unit(item.into());
        assert_eq!(NEW.from_unit(position), f64::from(item));
        // The engine sends it as an `f32`.
        assert_eq!(NEW.from_unit(f64::from(position as f32)), f64::from(item));
        // What an older version hears in place of a new item.
        if item >= 3 {
            assert_eq!(OLD.from_unit(position), 0.);
            assert_eq!(position, f64::from(item - 2) / 1024.);
            let bits = (position as f32).to_bits();
            for near in [f32::from_bits(bits - 1), f32::from_bits(bits + 1)] {
                assert_eq!(NEW.from_unit(f64::from(near)), 0.);
            }
        }
    }
    // This is the value sent in a cell on a curve from Room to Hall.
    assert_eq!(NEW.from_unit(0.000_976_540), 0.);
    assert_eq!(NEW.from_unit(f64::from(0.000_976_540_f32)), 0.);
    // Between the exact positions of the new items, a line has the old choices.
    for i in 0..=4096 {
        let position = (f64::from(i) + 0.5) / 4097.;
        assert_eq!(NEW.from_unit(position), OLD.from_unit(position));
    }
    assert_eq!(NEW.parse("foil"), Some(5.));
    assert_eq!(NEW.clamp(9.), 5.);
}

#[test]
fn written_positions_keep_old_curves() {
    const OLD: Parameter = choice(1, "Character", &["Digital", "Opto"], 0.);
    const NEW: Parameter =
        choice(1, "Character", &["Digital", "Opto", "VCA"], 0.).at(&[0., 1., 1. / 3.]);
    for item in [0., 1.] {
        assert_eq!(NEW.to_unit(item), OLD.to_unit(item));
        assert_eq!(NEW.from_unit(item), item);
    }
    // As far off as a thinned ride or a drawn line may be, and in the numbers of the engine.
    for off in [-0.004, 0., 0.004] {
        let position = (NEW.to_unit(2.) + off) as f32;
        assert_eq!(NEW.from_unit(position.into()), 2.);
        assert_eq!(OLD.from_unit(position.into()), 0.);
    }
    assert_eq!(NEW.parse("vca"), Some(2.));
    assert_eq!(NEW.text(2.), "VCA");
    for positions in [&[0., 1.][..], &[0., 1., 1.5], &[0., 1., 0.98]] {
        let choice = || choice(1, "Test", &["A", "B", "C"], 0.);
        assert!(std::panic::catch_unwind(|| choice().at(positions)).is_err());
    }
}

const SLOPE: Parameter = choice(
    1,
    "Slope",
    &["6 dB", "12 dB", "18 dB", "24 dB", "36 dB", "48 dB"],
    1.,
)
.stored(&[0.2, 0., 0.4, 1., 1.4, 2.]);

#[test]
fn a_choice_with_new_items_between_the_old_ones_keeps_the_old_values() {
    let old = choice(1, "Slope", &["12 dB", "24 dB", "48 dB"], 0.);
    assert_eq!(SLOPE.default, 0.);
    for item in 0..6 {
        let value = SLOPE.value_of(item);
        assert_eq!(SLOPE.item(value), item);
        assert_eq!(SLOPE.clamp(value), value);
        assert_eq!(SLOPE.from_unit(SLOPE.to_unit(value)), value);
        assert_eq!(SLOPE.parse(&SLOPE.text(value)), Some(value));
        // The engine passes positions as f32.
        assert_eq!(SLOPE.from_unit(SLOPE.to_unit(value) as f32 as f64), value);
    }
    for (value, text) in [(0., "12 dB"), (1., "24 dB"), (2., "48 dB")] {
        assert_eq!([SLOPE.text(value), old.text(value)], [text, text]);
        assert_eq!(SLOPE.to_unit(value), old.to_unit(value));
    }
    // What released versions make of the new ones.
    let heard = [0.2, 0.4, 1.4].map(|value| old.text(old.clamp(value)));
    assert_eq!(heard, ["12 dB", "12 dB", "24 dB"]);
    assert_eq!(
        [-1., 0.1, 0.35, 0.69, 9.].map(|v| SLOPE.clamp(v)),
        [0., 0., 0.4, 0.4, 2.]
    );
    // A bare number could mean a slope or an item.
    assert_eq!(["2", "18"].map(|text| SLOPE.parse(text)), [None; 2]);
    assert!(std::panic::catch_unwind(|| old.stored(&[0., 1.])).is_err());
}

#[test]
fn a_choice_has_one_way_to_place_its_items() {
    let (first, half): (&[f64], &[f64]) = (&[0., 1., 2.], &[0., 1., 0.5]);
    let plain = || choice(1, "Test", &["A", "B", "C"], 0.);
    let ways: [fn(Parameter) -> Parameter; 3] = [
        |it| it.grown(2),
        |it| it.at(&[0., 1., 0.5]),
        |it| it.stored(&[0., 1., 2.]),
    ];
    assert_eq!(ways[1](plain()).positions, half);
    assert_eq!(ways[2](plain()).values, first);
    for a in ways {
        for b in ways {
            assert!(std::panic::catch_unwind(|| b(a(plain()))).is_err());
        }
    }
}

#[test]
fn keys_read_and_show_their_names() {
    let key = range(1, "Lowest Note", Key, 0., 63.5, 127., 55.);
    for (value, name) in [(0., "C−2"), (54., "F♯2"), (60., "C3"), (127., "G8")] {
        assert_eq!(key.text(value), name);
        assert_eq!(key.parse(name), Some(value));
    }
    for (text, value) in [
        ("g2", 55.),
        ("Bb-1", 22.),
        ("d#3", 63.),
        ("B3", 71.),
        ("61", 61.),
    ] {
        assert_eq!(key.parse(text), Some(value), "{text}");
    }
    assert_eq!(key.parse_unclamped("C12"), Some(168.));
    assert_eq!(key.parse("H2"), None);
    let late = range(2, "Catch", Ticks, 0., 60., 120., 48.);
    assert_eq!(late.text(48.), "48 ticks");
    assert_eq!(late.parse("30 ticks"), Some(30.));
}

#[test]
fn the_last_matching_value_is_clamped() {
    assert_eq!(LEVEL.initial(&[(1, 75.)]), 25.);
    assert_eq!(LEVEL.initial(&[(2, 50.), (2, 123.), (1, 90.)]), 100.);
    assert_eq!(LEVEL.initial(&[(2, f64::NAN)]), 25.);
}

#[test]
fn even_a_repeated_write_advances_the_revision() {
    let manual = Manual::new(&LEVEL, &[]);
    let mut seen = 0;
    assert_eq!(manual.changed(&mut seen), None);
    for revision in 1..=2 {
        manual.set(-1.);
        assert_eq!(manual.changed(&mut seen), Some(0.));
        assert_eq!(seen, revision);
        assert_eq!(manual.changed(&mut seen), None);
    }
}

#[test]
fn invalid_rates_fall_back_to_48_khz() {
    for rate in [8000., 44100., 384000.] {
        assert_eq!(sample_rate_or_default(rate), rate);
    }
    for rate in [7999., 384001., f64::NAN, f64::INFINITY] {
        assert_eq!(sample_rate_or_default(rate), 48000.);
    }
}

#[test]
fn constructors_reject_invalid_tables() {
    for (min, mid, max, default) in [
        (0., 0., 1., 0.),
        (1., 0., -1., 0.),
        (0., 1., 2., 3.),
        (0., 1., f64::INFINITY, 1.),
        (0., f64::NAN, 1., 0.),
    ] {
        assert!(
            std::panic::catch_unwind(|| range(1, "Test", Factor, min, mid, max, default)).is_err()
        );
    }
    for (items, default) in [
        (&[][..], 0.),
        (&["A"][..], 0.),
        (&["A", "B"][..], 2.),
        (&["A", "B"][..], f64::NAN),
    ] {
        assert!(std::panic::catch_unwind(|| choice(1, "Test", items, default)).is_err());
        assert!(std::panic::catch_unwind(|| list(1, "Test", items, 9, default)).is_err());
    }
    assert!(std::panic::catch_unwind(|| list(1, "Test", &["A", "B"], 1, 0.)).is_err());
}

#[test]
fn only_what_can_be_heard_stays() {
    let mut numbers = [0.5, -1e-19, 1e-21, -4e11, 2e12, f32::NEG_INFINITY, f32::NAN];
    settle(&mut numbers);
    assert_eq!(numbers, [0.5, -1e-19, 0., -4e11, 0., 0., 0.]);
}
