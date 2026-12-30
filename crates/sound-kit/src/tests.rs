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
fn text_accepts_units_spacing_and_choice_labels() {
    assert_eq!(HZ.parse("1.2k"), Some(1200.));
    assert_eq!(HZ.text(1200.), "1.2 kHz");
    assert_eq!(HZ.parse_unclamped("21 kHz"), Some(21000.));
    assert_eq!(HZ.parse("21 kHz"), Some(20000.));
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
    }
}
