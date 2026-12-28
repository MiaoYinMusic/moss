//! Check what moves in the Wave Synth.

use moss_instruments::Instrument::WaveSynth;
use moss_instruments::wave::{Points, lfo_value};

/// The places in the menu Shape.
const SINE: usize = 0;
const TRIANGLE: usize = 1;
const SAW_UP: usize = 2;
const SAW_DOWN: usize = 3;
const SQUARE: usize = 4;
const RANDOM: usize = 5;
const DRAWN: usize = 6;

/// The knobs of points with Time, Level and Curve, for the LFO with this first id.
fn drawn(lfo: u16, points: &[[f64; 3]]) -> Vec<(u16, f64)> {
    let mut knobs = vec![(lfo, DRAWN as f64)];
    for (id, [time, level, curve]) in (lfo + 10..).step_by(4).zip(points) {
        knobs.extend([
            (id, 1.),
            (id + 1, *time),
            (id + 2, *level),
            (id + 3, *curve),
        ]);
    }
    knobs
}

/// The level of a drawn shape at a phase, with the points in the first LFO.
fn level(points: &[[f64; 3]]) -> impl Fn(f64) -> f64 + use<> {
    let knobs = drawn(4400, points);
    let points = Points::new(0, |id| {
        let set = knobs.iter().find(|knob| knob.0 == id);
        set.map_or_else(|| WaveSynth.parameter(id).unwrap().default, |knob| knob.1)
    });
    move |phase| lfo_value(DRAWN, &points, phase, 0.)
}

fn is_near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn ready_shapes_begin_and_end_where_they_should() {
    let points = Points::new(0, |_| 0.);
    for (shape, wanted) in [
        (SINE, [0.5, 1., 0.5, 0., 0.5]),
        (TRIANGLE, [0., 0.5, 1., 0.5, 0.]),
        (SAW_UP, [0., 0.25, 0.5, 0.75, 1.]),
        (SAW_DOWN, [1., 0.75, 0.5, 0.25, 0.]),
        (SQUARE, [1., 1., 0., 0., 0.]),
        (RANDOM, [0.3; 5]),
        // Nobody has drawn anything yet.
        (DRAWN, [0.5; 5]),
    ] {
        for (i, wanted) in wanted.into_iter().enumerate() {
            let there = lfo_value(shape, &points, i as f64 / 4., 0.3);
            assert!((there - wanted).abs() < 1e-8, "{shape} at {i}: {there}");
        }
    }
}

#[test]
fn a_drawn_lfo_is_a_circle() {
    // The last point leads over the end to the first. They come in any order.
    let level = level(&[[70., 0., 0.], [20., 100., 0.]]);
    for (phase, wanted) in [
        (0.2, 1.),
        (0.45, 0.5),
        (0.7, 0.),
        (0.95, 0.5),
        (1., 0.6),
        (0., 0.6),
        (0.1, 0.8),
    ] {
        assert!(is_near(level(phase), wanted), "{phase}: {}", level(phase));
    }
    let one = self::level(&[[40., 30., 50.]]);
    assert!([0., 0.4, 0.7, 1.].iter().all(|x| is_near(one(*x), 0.3)));
}

#[test]
fn a_point_at_the_same_time_is_a_jump() {
    let points = [
        [0., 0., 0.],
        [50., 100., 0.],
        [50., 20., 0.],
        [100., 20., 0.],
    ];
    let level = level(&points);
    assert!(level(0.4999) > 0.999 && is_near(level(0.5), 0.2));
    assert!(is_near(level(0.25), 0.5) && is_near(level(1.), 0.2));
}

#[test]
fn a_curve_bends_like_automation() {
    for curve in [-99., -40., 0., 25., 99.] {
        let level = level(&[[0., 0., curve], [50., 100., 0.]]);
        let bend = moss_project_model::Bend::new(curve * 0.01).unwrap();
        for i in 0..50 {
            let time = f64::from(i) / 50.;
            assert!(is_near(level(time * 0.5), bend.way(time)), "{curve} {time}");
        }
    }
}

#[test]
fn sixteen_steps_fit() {
    for curve in [100., -100.] {
        let steps: Vec<_> = (0..16)
            .map(|i| [f64::from(i) * 6.25, f64::from(i * 7 % 16) * 6., curve])
            .collect();
        let level = level(&steps);
        for i in 0..1600 {
            let wanted = steps[i / 100][1] * 0.01;
            let there = level((i as f64 + 0.5) / 1600.);
            assert!(is_near(there, wanted), "{i}: {there}");
        }
    }
}
