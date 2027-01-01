//! The homes of Velocity's numbers and the examples that its player gives.

use super::*;
use family::{homes, homes::Look};
use gpui::{Pixels, TestAppContext};
use midi::bench::{Bench, held};
use moss_effects::Kind;

const DEVICE: Face = Face::Midi(MidiEffect::Velocity);
const FRESH: Look = Look {
    open: Open {
        page: 0,
        part: None,
        chosen: None,
    },
    values: &[],
    data: None,
    then: None,
};
const LOOKS: [Look; 4] = [
    FRESH,
    Look {
        values: &[(FIXED, 100.)],
        ..FRESH
    },
    Look {
        values: &[(DYNAMICS, 60.), (KEY_TRACK, -96.)],
        ..FRESH
    },
    Look {
        values: &[(LOW, 90.), (HIGH, 20.)],
        ..FRESH
    },
];

type Desk<'a> = midi::desk::Desk<'a, Velocity>;

fn open(cx: &mut TestAppContext) -> Desk<'_> {
    Desk::open(cx, (MidiEffect::Velocity, &VELOCITY), &[])
}

#[gpui::test]
fn every_number_of_velocity_has_one_place(cx: &mut TestAppContext) {
    const TEST: &str = concat!(
        "effect_panel::family::velocity::tests::",
        "every_number_of_velocity_has_one_place",
    );
    homes::every_number_has_one_home(TEST, DEVICE, &VELOCITY, &LOOKS, cx);
}

#[gpui::test]
fn nothing_of_velocity_vanishes_without_retina(cx: &mut TestAppContext) {
    homes::nothing_vanishes_without_retina(DEVICE, &VELOCITY, &LOOKS, cx);
    let mut desk = open(cx);
    let usual = desk.bench.values.clone();
    for look in LOOKS {
        desk.bench.values.clone_from(&usual);
        desk.set(look.values);
        desk.with_shown(|own, shown| {
            let pictures = own.pictures(shown, LAYOUT);
            for (n, picture) in pictures.into_iter().enumerate() {
                let shapes = drawing::made_for(1., || (picture.draw)(live::bounds(picture.at)));
                let is_track = n == 2;
                let has_track = look
                    .values
                    .iter()
                    .any(|&(id, value)| id == KEY_TRACK && value != 0.);
                assert_eq!(shapes.is_empty(), is_track && !has_track);
                for shape in shapes {
                    let places = drawing::places(&shape);
                    let axes: [fn(&Pos) -> Pixels; 2] = [|at| at.x, |at| at.y];
                    for axis in axes {
                        let edges = places.iter().map(axis);
                        assert!(
                            edges.clone().max().unwrap() - edges.min().unwrap() >= px(1.),
                            "{n}",
                        );
                    }
                }
            }
        });
    }
}

fn sound(bench: &mut Bench, inputs: impl IntoIterator<Item = (u8, u8)>) -> Vec<u8> {
    bench.notes = inputs
        .into_iter()
        .enumerate()
        .map(|(n, (key, velocity))| {
            let mut note = held(key, n as f64, n as f64 + 0.5);
            note.velocity = velocity;
            note
        })
        .collect();
    let mut notes = bench.sounds();
    notes.sort_by_key(|note| note.start);
    assert_eq!(notes.len(), bench.notes.len());
    notes.into_iter().map(|note| note.velocity).collect()
}

#[gpui::test]
fn the_pairs_and_the_curve_are_what_the_player_plays(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    let usual = desk.bench.values.clone();
    let presets = DEVICE
        .presets()
        .iter()
        .map(|preset| (preset.name.as_ref(), preset.to_sound().unwrap().knobs));
    let settings: [(&str, &[(u16, f64)]); 7] = [
        ("Curve 100", &[(CURVE, 100.)]),
        (
            "Curve -100",
            &[(CURVE, -100.), (MINIMUM, 20.), (MAXIMUM, 99.)],
        ),
        ("Key Track", &[(KEY_TRACK, -96.), (LOW, 55.), (HIGH, 72.)]),
        ("Crossed limits", &[(MINIMUM, 99.), (MAXIMUM, 33.)]),
        ("Fixed", &[(FIXED, 64.), (CURVE, 77.)]),
        ("Dynamics 0", &[(DYNAMICS, 0.), (CENTER, 33.)]),
        ("Scale 0", &[(SCALE, 0.), (DYNAMICS, 60.)]),
    ];
    let settings = settings.map(|(name, values)| (name, values.iter().copied().collect()));
    for (name, knobs) in presets.chain(settings) {
        desk.bench.values.clone_from(&usual);
        desk.bench.values.extend(knobs);
        desk.hear();
        let (pairs, curve) = desk.own(|own| (own.touches.pairs.clone(), own.touches.curve.clone()));
        let low = desk.bench.values[&LOW] as u8;
        let high = desk.bench.values[&HIGH] as u8;
        let root = example_key(low, high);
        let tracks = desk.bench.values[&KEY_TRACK] != 0.;
        let offsets = [
            -12_i16, 0, 4, 7, -17, -5, 0, 12, -12, 4, 7, 16, -5, 0, 7, 19,
        ];
        let strikes = [
            106, 37, 68, 24, 84, 56, 118, 45, 96, 31, 60, 81, 121, 40, 66, 92,
        ];
        let keys = offsets.map(|offset| {
            if tracks && low <= high {
                (i16::from(root) + offset).clamp(low.into(), high.into()) as u8
            } else {
                root
            }
        });
        let velocities = sound(&mut desk.bench, keys.into_iter().zip(strikes));
        assert_eq!(pairs.len(), 16, "{name}");
        for (n, pair) in pairs.iter().enumerate() {
            assert_eq!(
                (pair.key, pair.input, pair.output),
                (keys[n], strikes[n], velocities[n]),
                "{name}, bar {n}",
            );
            let top = pictures::output_bar(n, *pair).1;
            let expected = 228. - (f32::from(velocities[n]) - 1.) * 138. / 126.;
            assert!((top - expected).abs() < 0.001, "{name}, bar {n}");
        }

        let key = keys[15];
        let outputs = sound(&mut desk.bench, (1..=127).map(|input| (key, input)));
        assert!(
            curve.len() < 64,
            "{name}: each whole number would be a step"
        );
        for (input, &output) in (1_u8..).zip(&outputs) {
            let next = curve.partition_point(|&(x, _)| x < input).max(1);
            let [(x0, y0), (x1, y1)] =
                [curve[next - 1], curve[next]].map(|(x, y)| (f32::from(x), f32::from(y)));
            let drawn = y0 + (y1 - y0) * (f32::from(input) - x0) / (x1 - x0);
            let off = (drawn - f32::from(output)).abs();
            assert!(off <= 1., "{name}, input {input}: {drawn} for {output}");
        }
        for (input, output) in curve {
            assert_eq!(
                output,
                outputs[usize::from(input - 1)],
                "{name}, input {input}"
            );
            let (x, y) = pictures::curve_point(input, output);
            assert!((x - (392. + f32::from(input - 1) * 140. / 126.)).abs() < 0.001);
            assert!((y - (228. - f32::from(output - 1) * 138. / 126.)).abs() < 0.001);
        }
    }
}

#[gpui::test]
fn a_bar_at_a_limit_has_its_dot(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(MINIMUM, 36.), (MAXIMUM, 90.)]);
    let dots = desk.own(|own| {
        own.touches
            .pairs
            .iter()
            .enumerate()
            .filter_map(|(n, pair)| pictures::limit_dot(n, *pair, [36, 90]).map(|_| n))
            .collect::<Vec<_>>()
    });
    // Of the strikes 106, 24, 118, 96, 31, 121 and 92.
    assert_eq!(dots, [0, 3, 6, 8, 9, 12, 15]);
}

#[gpui::test]
fn a_strike_outside_passes_through(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(LOW, 90.), (HIGH, 20.), (FIXED, 31.), (MAXIMUM, 92.)]);
    assert!(desk.cx.debug_bounds("velocity-pass-through").is_some());
    desk.own(|own| {
        assert_eq!(own.touches.pairs.len(), 16);
        for (n, pair) in own.touches.pairs.iter().enumerate() {
            assert!(!pair.inside);
            assert_eq!(pair.output, pair.input);
            assert!(pictures::limit_dot(n, *pair, [1, 92]).is_none());
        }
    });
    desk.set(&[(HIGH, 105.)]);
    assert!(desk.cx.debug_bounds("velocity-pass-through").is_none());
    assert_eq!(desk.own(|own| own.touches.last().unwrap().output), 31);
}

fn ends(id: u16) -> [f64; 2] {
    let parameter = DEVICE.parameters().iter().find(|p| p.id == id).unwrap();
    let Kind::Range { min, max, .. } = parameter.kind else {
        panic!("{} is a number", parameter.name);
    };
    [min, max]
}

#[gpui::test]
fn the_window_says_why_a_knob_is_quiet(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    let usual = desk.bench.values.clone();
    let fixed = t!("Fixed replaces it");
    let scaled = t!("Scale is 0 %");
    for (setting, quiet) in [
        (
            &[(DYNAMICS, 100.)][..],
            &[(CENTER, t!("Works when Dynamics is not 100 %"))][..],
        ),
        (
            &[(FIXED, 64.), (DYNAMICS, 60.)],
            &[
                (CURVE, fixed),
                (DYNAMICS, fixed),
                (CENTER, fixed),
                (SCALE, fixed),
            ],
        ),
        (&[(DYNAMICS, 0.)], &[(CURVE, t!("Dynamics is 0 %"))]),
        (
            &[(SCALE, 0.), (DYNAMICS, 60.)],
            &[(CURVE, scaled), (DYNAMICS, scaled), (CENTER, scaled)],
        ),
    ] {
        desk.bench.values.clone_from(&usual);
        desk.set(setting);
        let expected: BTreeMap<_, _> = quiet.iter().copied().collect();
        let said = desk.cx.read(|cx| {
            let panel = desk.panel.read(cx);
            let params = panel.parameters.read(cx);
            DEVICE
                .parameters()
                .iter()
                .filter_map(|p| Some((p.id, params.note(p.id)?.quiet?)))
                .collect::<BTreeMap<_, _>>()
        });
        assert_eq!(said, expected, "{setting:?}");
        for &(id, _) in quiet {
            let mut bench = Bench::new(MidiEffect::Velocity, setting);
            let outputs = ends(id).map(|end| {
                bench.values.insert(id, end);
                sound(&mut bench, (1..=127).map(|input| (67, input)))
            });
            assert_eq!(outputs[0], outputs[1], "{setting:?}, {id}");
        }
    }
}

#[gpui::test]
fn all_numbers_at_both_ends_stay_in_the_stage(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    let usual = desk.bench.values.clone();
    let (x, y, w, h) = LAYOUT.stage();
    let inside = |(left, top, wide, high): Frame| {
        left >= x && top >= y && left + wide <= x + w && top + high <= y + h
    };
    let origin = desk
        .cx
        .read(|cx| desk.panels.read(cx).get(7).unwrap().origin.unwrap());
    let panel_bottom = origin.y + px(LAYOUT.height);
    let panel_right = origin.x + px(LAYOUT.width);
    for parameter in DEVICE.parameters() {
        let id = parameter.id;
        for end in ends(id) {
            desk.bench.values.clone_from(&usual);
            desk.set(&[(id, end)]);
            desk.with_shown(|own, shown| {
                let frames = own.words(shown, LAYOUT).into_iter().map(|(at, _)| at);
                let plots = own
                    .pictures(shown, LAYOUT)
                    .into_iter()
                    .take(1)
                    .map(|picture| picture.at);
                for at in frames.chain(plots) {
                    assert!(inside(at), "{} {end}: {at:?}", parameter.name);
                }
            });
            let field = format!("knob-{id}");
            let at = desk
                .cx
                .debug_bounds(field.leak())
                .expect("a home for the number");
            assert!(
                at.left() >= origin.x
                    && at.top() >= origin.y
                    && at.right() <= panel_right
                    && at.bottom() <= panel_bottom
                    && at.size.width > px(0.)
                    && at.size.height > px(0.),
                "{} {end}: {at:?}",
                parameter.name,
            );
        }
    }
    desk.set(&[
        (MINIMUM, 0.),
        (MAXIMUM, 255.),
        (CENTER, 0.),
        (DYNAMICS, 60.),
    ]);
    desk.with_shown(|own, shown| {
        let picture = own.pictures(shown, LAYOUT).remove(0);
        let shapes = (picture.draw)(live::bounds(picture.at));
        let stage = live::bounds(LAYOUT.stage());
        assert!(!shapes.is_empty());
        assert!(
            shapes
                .iter()
                .flat_map(drawing::places)
                .all(|at| stage.contains(&at))
        );
    });
}

#[gpui::test]
fn at_rest_it_draws_nothing(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.rest();
    let before = desk.made();
    // The curve moves at input 1, below the softest example strike.
    desk.set(&[(MINIMUM, 2.)]);
    let after = desk.made();
    assert_eq!(after[0], before[0] + 1);
    assert_eq!(after[1..], before[1..]);
    for _ in 0..10 {
        desk.hear();
        assert_eq!(desk.made(), after);
    }
}

#[gpui::test]
fn the_example_uses_the_automated_value_in_the_song(cx: &mut TestAppContext) {
    use crate::presenters::effects;
    use moss_project_model::{Automated, TICKS_PER_QUARTER};

    let (mut desk, _) = family::ask_tests::Desk::with(Instrument::Synth, cx);
    let slot = desk
        .rig
        .insert_midi_effect(desk.track, MidiEffect::Velocity, None)
        .unwrap();
    desk.rig.turn_knobs(slot, &[(FIXED, Some(100.))]).unwrap();
    let fixed = Automated::Knob(slot, FIXED);
    desk.rig
        .edit(|e| e.add_points(fixed, &[(0, 32. / 127.), (TICKS_PER_QUARTER, 0.5)]))
        .unwrap();

    let mut velocity = Velocity::default();
    effects::tell(&desk.rig, slot, effects::song(&desk.rig), |news| {
        assert_eq!(news.heard[&FIXED], 32.);
        assert!(velocity.hear(news, Open::default()).pictures);
        assert_eq!(velocity.touches.last().unwrap().output, 32);
        assert!(!velocity.hear(news, Open::default()).pictures);
    });
}
