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
    assert!(octave.has_numeric_choices());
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
