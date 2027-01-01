//! The EQ picture against the effect, and the places its shapes and grips can take.

use super::pictures;
use super::plot::{Curves, HEIGHT, LEFT, Line, Plot, TOP, WIDTH, apart, hz, reach, value, x};
use super::{AMOUNT, BANDS, Face, Rect, drawing, point, px, size};
use crate::effect_panel::dynamics::bench::{Bench, RATE};
use moss_effects::{Effect, EqChannels, EqType};
use std::collections::BTreeMap;
use std::f64::consts::TAU;
use std::rc::Rc;

pub(super) fn presets() -> impl Iterator<Item = (&'static str, BTreeMap<u16, f64>)> {
    let presets = Face::Fx(Effect::Eq).presets();
    assert_eq!(presets.len(), 18);
    presets
        .iter()
        .map(|preset| (preset.name.as_str(), preset.knobs().into_iter().collect()))
}

#[test]
fn x_and_y_give_back_what_they_got() {
    for frequency in [10., 20., 100., 1000., 20_000., 25_000.] {
        assert!((hz(x(frequency)) / frequency - 1.).abs() < 1e-12);
    }
    for point in [0., LEFT, 530.2, LEFT + WIDTH, 800.] {
        assert!((x(hz(point)) - point).abs() < 1e-12);
    }
    assert_eq!([20., 20_000.].map(x), [42., 772.]);
    for scale_db in [6., 9.5, 12., 24.] {
        let plot = Plot { scale_db };
        assert_eq!(
            [scale_db, 0., -scale_db].map(|db| plot.y(db)),
            [51., 139., 227.]
        );
        for db in [-48., -12.5, -0.5, 0., 3., 18., 48.] {
            assert!((plot.db(plot.y(db)) - db).abs() < 1e-12);
        }
    }
}

#[test]
fn the_line_is_the_sum_of_the_engine() {
    let output_only = ("Output Gain", BTreeMap::from([(0, 3.)]));
    for (name, mut values) in presets().chain([output_only]) {
        values.insert(1, 0.);
        for band in BANDS {
            values.insert(band.range, 0.);
        }
        // An in-phase sine has no Side. An opposed pair leaves out any Mid band.
        let has_mid = BANDS
            .iter()
            .any(|band| EqChannels::of(value(&values, band.channels)) == EqChannels::Mid);
        let right = if has_mid { -1. } else { 1. };
        let curves = Curves::new(&values, RATE);
        let (channels, stereo) = curves.sums.last().unwrap();
        assert_eq!(*channels, EqChannels::Stereo);
        for step in [61, 78, 96, 117, 139, 164, 190, 220, 254, 286, 324, 357] {
            let at = LEFT + WIDTH * (f64::from(step) / 368.);
            let db = stereo.iter().find(|(x, _)| *x == at).unwrap().1;
            let frequency = hz(at);
            let tone = move |frame| {
                let sample = (0.125 * (TAU * frequency * frame as f64 / RATE).sin()) as f32;
                [sample, right * sample]
            };
            let mut bench = Bench::new(Effect::Eq, &values);
            bench.play(24_000, &tone, None);
            let start = bench.at;
            let output = bench.play(24_000, &tone, None);
            let power = |sample: f32| f64::from(sample).powi(2);
            let input_power: f64 = (start..bench.at).map(|frame| power(tone(frame)[0])).sum();
            let output_power: f64 = output.iter().map(|frame| power(frame[0])).sum();
            let actual = 10. * (output_power / input_power).log10();
            assert!(
                (actual - db).abs() < 0.2,
                "{name}, {frequency} Hz: {actual} vs {db}"
            );
        }
    }
}

#[test]
fn a_side_band_has_a_line_of_its_own() {
    let side = BANDS[2];
    let mut values = BTreeMap::from([(side.channels, 4.), (side.range, -6.), (0, 3.)]);
    let mut curves = Curves::new(&values, RATE);
    assert_eq!(curves.sums.len(), 2);
    assert_eq!(curves.sums[0].0, EqChannels::Side);
    assert_eq!(curves.sums[1].0, EqChannels::Stereo);
    assert_eq!(
        pictures::letters(&curves, Plot { scale_db: 12. })[0].1,
        EqChannels::Side
    );

    values.insert(side.gain, -9.);
    curves.update(&values, RATE, [0.; 8]);
    let centre = x(value(&values, side.frequency));
    let at_centre = |line: &Line| line.iter().find(|point| point.0 == centre).unwrap().1;
    assert!(at_centre(&curves.sums[0].1) < -5.);
    assert_eq!(at_centre(&curves.sums[1].1), 3.);
    values.insert(side.on, 0.);
    curves.update(&values, RATE, [0.; 8]);
    assert_eq!(curves.sums.len(), 1);
}

#[test]
fn only_the_turned_band_is_sampled_again() {
    let [a, b] = [BANDS[2], BANDS[3]];
    let mut values = BTreeMap::from([(a.gain, 3.), (a.range, -7.), (b.gain, -6.)]);
    let mut curves = Curves::new(&values, 0.);
    let first = curves.clone();
    let at = x(value(&values, a.frequency));
    let at_rate = Curves::new(&values, RATE);
    assert_eq!(
        first.set.sum(EqChannels::Stereo, hz(at)),
        at_rate.set.sum(EqChannels::Stereo, hz(at))
    );

    values.insert(a.threshold, -30.);
    curves.update(&values, 0., [0.; 8]);
    let same =
        |a: &Option<Rc<_>>, b: &Option<Rc<_>>| Rc::ptr_eq(a.as_ref().unwrap(), b.as_ref().unwrap());
    assert!(!same(&first.bands[2].line, &curves.bands[2].line));
    assert!(!same(&first.bands[2].travel, &curves.bands[2].travel));
    assert!(same(&first.bands[3].line, &curves.bands[3].line));

    let turned = curves.clone();
    values.insert(0, 2.);
    curves.update(&values, 0., [0.; 8]);
    assert!(same(&turned.bands[2].line, &curves.bands[2].line));
    assert_ne!(turned.sums, curves.sums);

    values.insert(2, 70.);
    curves.update(&values, 0., [0.; 8]);
    assert!(!same(&turned.bands[3].line, &curves.bands[3].line));
    let with_amount = curves.clone();
    curves.update(&values, 96_000., [0.; 8]);
    assert!(!same(&with_amount.bands[3].line, &curves.bands[3].line));

    let with_rate = curves.clone();
    values.insert(u16::MAX, 1.);
    for _ in 0..10 {
        curves.update(&values, 96_000., [0.; 8]);
    }
    assert!(same(&with_rate.bands[3].line, &curves.bands[3].line));
}

#[test]
fn only_the_band_that_moves_needs_new_samples() {
    let values = super::cost::bands();
    let mut curves = Curves::new(&values, RATE);
    let mut movement = [-4.; 8];
    curves.update(&values, RATE, movement);
    let before = curves.clone();
    movement[4] = -6.;
    curves.update(&values, RATE, movement);
    for i in 0..8 {
        assert_eq!(
            std::ptr::eq(before.line(i).unwrap(), curves.line(i).unwrap()),
            i != 4
        );
        assert!(Rc::ptr_eq(
            before.bands[i].travel.as_ref().unwrap(),
            curves.bands[i].travel.as_ref().unwrap()
        ));
    }
    assert_ne!(before.sums[0].1, curves.sums[0].1);
    assert_eq!(before.sums[1].1, curves.sums[1].1);
    assert_eq!(before.sums[2].1, curves.sums[2].1);
}

#[test]
fn a_narrow_notch_shows_its_whole_depth() {
    let band = BANDS[4];
    let frequency = 3432.1;
    let centre = x(frequency);
    let mut values = BTreeMap::from([
        (band.frequency, frequency),
        (band.kind, f64::from(EqType::Notch as u8)),
        (band.q, 100.),
    ]);
    let curves = Curves::new(&values, RATE);
    let db = curves.set.band(4, hz(centre));
    assert!(db < -60., "{db}");
    let line = curves.bands[4].line.as_ref().unwrap();
    assert_eq!(line[78], (centre, db));
    assert!(curves.sums[0].1.contains(&(centre, db)));

    let [left, right] = [BANDS[2], BANDS[3]];
    values.extend([
        (band.kind, f64::from(EqType::Bell as u8)),
        (band.gain, -18.),
        (left.channels, 1.),
        (left.gain, 3.),
        (right.channels, 2.),
        (right.gain, 3.),
    ]);
    let dense = Curves::new(&values, RATE);
    let db = dense.set.band(4, hz(centre));
    assert!(db < -17.8, "{db}");
    let line = dense.bands[4].line.as_ref().unwrap();
    assert_eq!(line.len(), 113);
    assert_eq!(line[56], (centre, db));
    assert!(dense.sums.last().unwrap().1.contains(&(centre, db)));
}

#[test]
fn eight_points_at_one_frequency_all_have_a_place() {
    for x in [LEFT, x(1000.), LEFT + WIDTH] {
        for y in [TOP, TOP + HEIGHT / 2., TOP + HEIGHT] {
            let centres = [(x, y); 8];
            for chosen in 0..8 {
                let placed = apart(centres, chosen);
                assert_eq!(placed[chosen], centres[chosen]);
                for (i, &(x, y)) in placed.iter().enumerate() {
                    assert!((LEFT..=LEFT + WIDTH).contains(&x));
                    assert!((TOP..=TOP + HEIGHT).contains(&y));
                    for &(other_x, other_y) in &placed[..i] {
                        assert!((x - other_x).hypot(y - other_y) >= 23., "{placed:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn no_shape_leaves_the_plot() {
    let stage = Rect::new(point(px(12.25), px(44.25)), size(px(796.), px(292.)));
    let left = stage.left() + px(LEFT as f32);
    let right = left + px(WIDTH as f32);
    let top = stage.top() + px(TOP as f32);
    let bottom = top + px(HEIGHT as f32);
    let db: Vec<_> = (0..=450_u16).map(|i| -0.2 * f32::from(i)).collect();
    let flat = Curves::new(&BTreeMap::new(), RATE);
    for (name, values) in presets() {
        let curves = Curves::new(&values, RATE);
        for scale_db in [6., 12., 24.] {
            let plot = Plot { scale_db };
            for scale in [1., 2.] {
                let shapes = drawing::made_for(scale, || {
                    let mut shapes = pictures::grid(stage, plot);
                    shapes.extend(pictures::after(stage, &db, false, true));
                    shapes.extend(pictures::before(stage, &db, false, true));
                    for chosen in 0..8 {
                        shapes.extend(pictures::bands(stage, &curves, plot, chosen, true));
                    }
                    let different = pictures::different(&curves, &flat, None);
                    shapes.extend(pictures::setting(stage, &curves, &different, plot));
                    shapes.extend(pictures::sums(stage, &curves, plot, true));
                    shapes.extend(pictures::letter_discs(
                        stage,
                        &pictures::letters(&curves, plot),
                    ));
                    shapes.extend(pictures::stem(
                        stage,
                        [(LEFT, -100.), (LEFT, 400.)],
                        1.4,
                        gpui::white(),
                    ));
                    shapes
                });
                let mut places = shapes.iter().flat_map(drawing::places).peekable();
                assert!(places.peek().is_some());
                // Half of the widest line, and its corners.
                let slop = px(3.);
                for p in places {
                    assert!(
                        (left - slop..=right + slop).contains(&p.x)
                            && (top - slop..=bottom + slop).contains(&p.y),
                        "{name}, ±{scale_db} dB, display scale {scale}: {p:?}"
                    );
                }
            }
        }
    }
    let outside = Curves::new(&BTreeMap::from([(0, -24.)]), RATE);
    assert!(pictures::sums(stage, &outside, Plot { scale_db: 6. }, true).is_empty());
}

#[test]
fn a_presets_picture_lies_inside_of_its_field() {
    for (name, values) in presets() {
        for (width, height) in [(40., 21.), (82., 21.)] {
            let sketch = pictures::sketch(&values, (width, height));
            let mut places = sketch.places();
            let (_, baseline) = places.next().unwrap();
            let mut bends = false;
            for (x, y) in places {
                assert!((1. ..=width - 1.).contains(&x), "{name}: {x}");
                assert!((1. ..=height - 1.).contains(&y), "{name}: {y}");
                bends |= (y - baseline).abs() > 0.5;
            }
            assert!(bends, "{name} needs a visible curve");
        }
    }
}

#[test]
fn the_sound_takes_a_bell_as_far_as_its_outline() {
    for [gain, range, amount] in [[3., -6., 100.], [20., -20., 200.], [-4., 9., 50.]] {
        let band = BANDS[4];
        let own = [(band.gain, gain), (band.range, range), (AMOUNT, amount)];
        let curves = Curves::new(&own.into(), 48_000.);
        let outline = curves.bands[4].travel.as_ref().expect("an outline");
        let centre = curves.bands[4].centre;
        let at = outline
            .iter()
            .min_by(|a, b| (a.0 - centre).abs().total_cmp(&(b.0 - centre).abs()));
        let reach = reach(&curves, 4).expect("it moves");
        assert!(
            (at.unwrap().1 - reach).abs() < 0.05,
            "{gain} {range} {amount}: {reach}"
        );
    }
}

#[test]
fn a_curve_on_a_side_band_leaves_the_line_of_its_knobs() {
    let band = BANDS[4];
    let side = |gain| Curves::new(&[(band.channels, 4.), (band.gain, gain)].into(), 48_000.);
    let (set, heard, plot) = (side(6.), side(-6.), Plot { scale_db: 12. });
    let stage = Rect::new(point(px(0.), px(0.)), size(px(796.), px(292.)));
    assert!(
        pictures::setting(stage, &set, &pictures::different(&set, &set, None), plot).is_empty()
    );
    assert!(
        !pictures::setting(stage, &set, &pictures::different(&set, &heard, None), plot).is_empty()
    );
}
