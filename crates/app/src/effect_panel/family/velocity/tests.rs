//! Velocity's controls and the strikes and curves they show.

use super::*;
use family::{homes, homes::Look};
use gpui::{Modifiers, MouseButton, Pixels, TestAppContext};
use midi::bench::{Bench, held, jumping, staggered_chord};
use moss_effects::Kind;
use moss_project_model::UndoScope;

const DEVICE: Face = Face::Midi(MidiEffect::Velocity);
/// A control lies on whole pixels, two for a point.
const HALF: Pixels = px(0.5);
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

fn play(desk: &mut Desk, key: u8, velocity: u8, from: f64, to: f64) {
    desk.bench.notes.push(PlayNote {
        velocity,
        ..held(key, from, to)
    });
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
        let beat = desk.bench.beat + 1.;
        play(&mut desk, 60, 84, beat, beat + 0.5);
        desk.play_to(beat + 0.25);
        desk.with_shown(|own, shown| {
            let pictures = own.pictures(shown, LAYOUT);
            assert_eq!(pictures.len(), 5);
            for (n, picture) in pictures.into_iter().enumerate() {
                let shapes = drawing::made_for(1., || (picture.draw)(live::bounds(picture.at)));
                let is_track = n == 3;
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
        let (pairs, curve) =
            desk.with_shown(|own, shown| (own.pairs(State::Example).to_vec(), own.curve(shown)));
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
        for &(input, output) in curve.iter() {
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
        own.pairs(State::Example)
            .iter()
            .enumerate()
            .filter_map(|(n, pair)| pictures::limit_dot(n, *pair).map(|_| n))
            .collect::<Vec<_>>()
    });
    // Of the strikes 106, 24, 118, 96, 31, 121 and 92.
    assert_eq!(dots, [0, 3, 6, 8, 9, 12, 15]);
}

#[gpui::test]
fn changing_the_maximum_neither_removes_nor_adds_a_dot_to_an_old_bar(cx: &mut TestAppContext) {
    let at = point(px(356.), px(pictures::velocity_y(90)));
    let ring = drawing::ringed_spot(at, 2.5, 1.5, gpui::rgb(midi::PALE));
    let outline = drawing::places(&ring[0]);
    assert!(!outline.is_empty());
    for (input, before, after, has_dot) in [(120, 90., 100., true), (90, 100., 90., false)] {
        let mut desk = open(cx);
        desk.set(&[(MAXIMUM, before)]);
        play(&mut desk, 60, input, 0., 0.5);
        desk.play_to(0.75);
        desk.set(&[(MAXIMUM, after)]);
        desk.with_shown(|own, shown| {
            let state = own.state(shown.is_on);
            assert_eq!(state, State::LastPlayed);
            assert_eq!(own.pairs(state)[0].output, 90);
            let plot = &own.pictures(shown, LAYOUT)[0];
            let shapes = (plot.draw)(live::bounds(plot.at));
            let drawn = shapes.iter().any(|shape| drawing::places(shape) == outline);
            assert_eq!(drawn, has_dot, "Maximum changed from {before} to {after}");
        });
    }
}

#[gpui::test]
fn a_strike_outside_passes_through(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(LOW, 90.), (HIGH, 20.), (FIXED, 31.), (MAXIMUM, 92.)]);
    assert!(desk.cx.debug_bounds("velocity-pass-through").is_some());
    desk.own(|own| {
        assert_eq!(own.pairs(State::Example).len(), 16);
        for (n, pair) in own.pairs(State::Example).iter().enumerate() {
            assert!(!pair.inside);
            assert_eq!(pair.output, pair.input);
            assert!(pictures::limit_dot(n, *pair).is_none());
        }
    });
    desk.set(&[(HIGH, 105.)]);
    assert!(desk.cx.debug_bounds("velocity-pass-through").is_none());
    assert_eq!(desk.own(|own| own.pairs(State::Example)[15].output), 31);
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
    let empty = t!("The key range is empty");
    let crossed = t!("Minimum is above Maximum");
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
        (
            &[(LOW, 90.), (HIGH, 20.), (FIXED, 32.)],
            &[
                (CURVE, empty),
                (DYNAMICS, empty),
                (CENTER, empty),
                (SCALE, empty),
                (FIXED, empty),
                (KEY_TRACK, empty),
                (MINIMUM, empty),
                (MAXIMUM, empty),
            ],
        ),
        (
            &[(MINIMUM, 90.), (MAXIMUM, 40.), (FIXED, 32.)],
            &[
                (CURVE, crossed),
                (DYNAMICS, crossed),
                (CENTER, crossed),
                (SCALE, crossed),
                (FIXED, crossed),
                (KEY_TRACK, crossed),
            ],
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
            let [low, high] = ends(id).map(|end| {
                let mut values = BTreeMap::from_iter(setting.iter().copied());
                values.insert(id, end);
                values
            });
            for key in 0..=127 {
                for input in 1..=127 {
                    assert_eq!(
                        touch(&low, key, input),
                        touch(&high, key, input),
                        "{setting:?}, {id}, key {key}, input {input}"
                    );
                }
            }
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
                    .take(2)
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
    desk.with_shown(|own, shown| {
        let pictures = own.pictures(shown, LAYOUT);
        assert_eq!(pictures.len(), 5);
        assert!(pictures[1].of.is_empty());
    });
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
        assert_eq!(velocity.pairs(State::Example)[15].output, 32);
        assert!(!velocity.hear(news, Open::default()).pictures);
    });
}

#[gpui::test]
fn the_curve_stays_under_the_hand(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    play(&mut desk, 67, 64, 0., 2.);
    desk.play_to(0.25);
    let left = MouseButton::Left;
    let none = Modifiers::none();
    let parameters = desk.cx.read(|cx| desk.panel.read(cx).parameters.clone());
    for scale in [50., 100., 200.] {
        for track in [0., 64.] {
            let before = -19.;
            let settings = [(SCALE, scale), (KEY_TRACK, track), (CURVE, before)];
            desk.set(&settings);
            let mut bench = Bench::new(MidiEffect::Velocity, &settings);
            let outputs: [u8; 201] = std::array::from_fn(|n| {
                bench.values.insert(CURVE, n as f64 - 100.);
                sound(&mut bench, [(67, 64)])[0]
            });
            let [low, high] = [outputs.iter().min(), outputs.iter().max()].map(|v| *v.unwrap());
            let grip = desk.cx.debug_bounds("curve").unwrap().center();
            let origin_y = grip.y - px(pictures::velocity_y(outputs[(before + 100.) as usize]));
            desk.cx.simulate_mouse_down(grip, left, none);
            desk.paint();
            let chosen = |desk: &Desk| desk.cx.read(|cx| parameters.read(cx).value(CURVE));
            for y in (90..=228).step_by(3) {
                let at = point(grip.x, origin_y + px(y as f32));
                desk.cx.simulate_mouse_move(at, left, none);
                desk.paint();
                let value = chosen(&desk);
                assert_eq!(value.fract(), 0.);
                bench.values.insert(CURVE, value);
                let out = sound(&mut bench, [(67, 64)])[0];
                let wanted = 1. + (228. - y as f32) * 126. / 138.;
                assert!(
                    (f32::from(out) - wanted.clamp(low.into(), high.into())).abs() <= 1.,
                    "Scale {scale}, Key Track {track}, y {y}: {out}",
                );
            }
            desk.cx.simulate_mouse_move(grip, left, none);
            desk.paint();
            assert_eq!(chosen(&desk), before);
            desk.cx.simulate_mouse_up(grip, left, none);
            desk.paint();
        }
    }
    let mut outputs = [1; 201];
    outputs[100..].fill(127);
    assert_eq!(curve_for(&outputs, 159., -4), -4.);
    assert_eq!(curve_for(&outputs, 159., 3), 3.);
}

#[gpui::test]
fn a_grip_goes_in_whole_steps_and_is_one_step_to_undo(cx: &mut TestAppContext) {
    let mut hands: midi::desk::Hands<'_, Velocity> =
        midi::desk::Hands::open(cx, (MidiEffect::Velocity, &VELOCITY), |song, slot| {
            song.rig.turn_knobs(slot, &[(DYNAMICS, Some(80.))]).unwrap();
        });
    let panels = hands.desk.effects.panels.clone();
    for (id, grip, dx, dy) in [
        (MAXIMUM, "maximum", 0., 27.3),
        (MINIMUM, "minimum", 0., -29.3),
        (CENTER, "center", 21.3, 0.),
        (CURVE, "curve", 0., -27.3),
    ] {
        let value =
            |hands: &midi::desk::Hands<'_, Velocity>| hands.desk.rig.knob(hands.slot, id).unwrap();
        let before = value(&hands);
        let steps = hands.history();
        let from = hands.cx.debug_bounds(grip).unwrap().center();
        let to = from + point(px(dx), px(dy));
        hands.down(from, Modifiers::none());
        hands.move_to(from + (to - from) * 0.5);
        hands.move_to(to);
        assert_ne!(value(&hands), before, "{grip}");
        assert_eq!(value(&hands).fract(), 0., "{grip}");
        let off = hands.cx.debug_bounds(grip).unwrap().center() - to;
        assert!(off.magnitude() < 1.2, "{grip} is {off:?} from the hand");
        assert_eq!(hands.history(), steps);
        hands.up(to);
        assert_eq!(hands.history(), steps + 1, "{grip}");
        hands.undo(UndoScope::Everything);
        assert_eq!(value(&hands), before, "{grip}");

        let steps = hands.history();
        let from = hands.cx.debug_bounds(grip).unwrap().center();
        let to = from + point(px(dx), px(dy));
        hands.down(from, Modifiers::none());
        hands.move_to(to);
        assert_ne!(value(&hands), before, "{grip}");
        hands.cx.update(|_, cx| {
            panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
        });
        hands.settle();
        hands.up(to);
        assert_eq!(hands.history(), steps, "{grip}");
        assert_eq!(value(&hands), before, "{grip}");
    }
}

#[gpui::test]
fn minimum_above_maximum_draws_what_comes_out(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    let settings = [(MINIMUM, 90.), (MAXIMUM, 40.)];
    desk.set(&settings);
    let mut player = Bench::new(MidiEffect::Velocity, &settings);
    let expected = sound(&mut player, [(60, 64)])[0];
    assert_eq!(expected, 90);
    play(&mut desk, 60, 64, 0., 2.);
    desk.play_to(0.25);
    desk.with_shown(|own, shown| {
        let [pair] = own.pairs(own.state(shown.is_on)) else {
            panic!("one strike is shown");
        };
        assert_eq!(pair.output, expected);
        assert!(own.curve(shown).iter().all(|&(_, out)| out == expected));
    });
    let mut at = |grip| desk.cx.debug_bounds(grip).unwrap().center();
    let (minimum, maximum) = (at("minimum"), at("maximum"));
    assert_eq!(minimum.x, maximum.x);
    assert!((maximum.y - minimum.y - px(50. * 138. / 126.)).abs() <= HALF);
}

#[gpui::test]
fn the_grip_in_the_hand_keeps_its_side_when_the_limits_meet(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    for (minimum, maximum, to) in [(40., 90., 42), (60., 70., 112)] {
        desk.set(&[(MINIMUM, minimum), (MAXIMUM, maximum)]);
        let left = MouseButton::Left;
        let none = Modifiers::none();
        let from = desk.cx.debug_bounds("maximum").unwrap().center();
        let dy = pictures::velocity_y(to) - pictures::velocity_y(maximum as u8);
        let to = from + point(px(0.), px(dy));
        desk.cx.simulate_mouse_down(from, left, none);
        desk.paint();
        desk.cx.simulate_mouse_move(to, left, none);
        desk.paint();
        let held = desk.cx.debug_bounds("maximum").unwrap().center();
        assert_eq!(held.x, from.x);
        assert!((held.y - to.y).abs() <= HALF);
        desk.cx.simulate_mouse_up(to, left, none);
        desk.paint();
        let released = desk.cx.debug_bounds("maximum").unwrap().center();
        assert_eq!((released.x - from.x).abs(), px(154.));
    }
}

#[test]
fn a_chord_is_a_pair_for_each_note() {
    use live::{Ask, Song};
    use moss_project_model::{MidiLights, MidiPlayer, Performance, TICKS_PER_QUARTER};

    struct Track {
        lights: MidiLights,
        chain: MidiChain,
    }
    impl Ask for Track {
        fn lights(&self) -> Option<&MidiLights> {
            Some(&self.lights)
        }
        fn place(&self) -> Option<usize> {
            Some(0)
        }
        fn chain(&self) -> Option<MidiChain> {
            Some(self.chain.clone())
        }
    }

    let settings = [(KEY_TRACK, 64.), (CURVE, -35.)];
    let mut bench = Bench::new(MidiEffect::Velocity, &settings);
    let inputs = [(60, 84), (64, 51), (67, 99)];
    let output = sound(&mut bench, inputs);
    let expected: Vec<_> = inputs
        .into_iter()
        .zip(output)
        .map(|((key, input), output)| (key, input, output))
        .collect();
    let track = Track {
        lights: MidiLights::default(),
        chain: MidiChain::alone(MidiEffect::Velocity, &bench.values),
    };
    let notes = (0..8).flat_map(|n| {
        inputs
            .into_iter()
            .rev()
            .map(move |(key, velocity)| PlayNote {
                velocity,
                ..held(key, f64::from(n), f64::from(n) + 0.5)
            })
    });
    let music = Performance {
        notes: notes.collect(),
        ..Performance::default()
    };
    let score = track.chain.clone().score(&music, [8 * TICKS_PER_QUARTER]);
    let mut own = Velocity::default();
    let hear = |own: &mut Velocity, beat| {
        let news = News {
            song: Song {
                beat,
                is_playing: true,
                ..Song::default()
            },
            ask: &track,
            ..News::quiet(&bench.values)
        };
        own.hear(&news, Open::default());
    };
    hear(&mut own, 0.);
    let mut player = MidiPlayer::default();
    let play_to = |player: &mut MidiPlayer, own: &mut Velocity, beat: f64| {
        let until = ((beat + 0.05) * TICKS_PER_QUARTER as f64) as Ticks;
        player.run_lit(&score, until, true, &[], Some(&track.lights), |_, _, _| {});
        hear(own, beat);
    };
    let pairs = |own: &Velocity| {
        own.pairs(own.state(true))
            .iter()
            .map(|p| (p.key, p.input, p.output))
            .collect::<Vec<_>>()
    };
    play_to(&mut player, &mut own, 0.25);
    assert_eq!(pairs(&own), expected);
    assert_eq!(own.keys(State::Playing), [60, 64, 67]);
    play_to(&mut player, &mut own, 0.75);
    assert_eq!(own.keys(State::LastPlayed), [60, 64, 67]);

    player.seek(&score, 0);
    play_to(&mut player, &mut own, 0.25);
    assert_eq!(pairs(&own), expected.repeat(2));
    play_to(&mut player, &mut own, 7.25);
    let all = expected.repeat(8);
    assert_eq!(pairs(&own), all[all.len() - 16..]);
}

#[test]
fn a_late_key_joins_the_newest_chord_in_pitch_order() {
    let mut player = Bench::new(MidiEffect::Velocity, &[(KEY_TRACK, 64.)]);
    let inputs = [(60, 60), (67, 67), (64, 64)];
    let outputs = sound(&mut player, inputs);
    let mut played = Vec::<Pair>::new();
    let mut group = (Ticks::MIN, Default::default());
    let keys = |pairs: &[Pair]| pairs.iter().map(|p| p.key).collect::<Vec<_>>();
    for (n, ((key, input), output)) in inputs.into_iter().zip(outputs).enumerate() {
        if n == 2 {
            assert_eq!(keys(&played), [60, 67]);
        }
        remember(
            &mut played,
            &mut group,
            0,
            Pair {
                key,
                input,
                output,
                inside: true,
                at_limit: false,
            },
        );
    }
    assert_eq!(keys(&played), [60, 64, 67]);
}

#[gpui::test]
fn last_played_shows_a_chord_with_staggered_strikes_in_pitch_order(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.bench.play_with_keys(1.5, &staggered_chord());
    desk.hear();
    desk.own(|own| {
        let state = own.state(true);
        assert_eq!(state, State::LastPlayed);
        assert_eq!(own.keys(state), [60, 64, 67]);
        let bars: Vec<_> = own.pairs(state).iter().map(|pair| pair.key).collect();
        assert_eq!(bars, [60, 64, 67]);
    });
}

#[gpui::test]
fn a_strike_stays_as_it_was_played_when_a_knob_turns(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    let settings = [(CURVE, -35.)];
    desk.set(&settings);
    let mut player = Bench::new(MidiEffect::Velocity, &settings);
    let before = sound(&mut player, [(60, 84)])[0];
    play(&mut desk, 60, 84, 0., 0.5);
    play(&mut desk, 60, 84, 1., 2.);
    desk.play_to(0.25);
    desk.set(&[(HIGH, 48.)]);
    player.values.insert(HIGH, 48.);
    let after = sound(&mut player, [(60, 84)])[0];
    assert_ne!(before, after);
    desk.play_to(1.25);
    desk.own(|own| {
        let [a, b] = own.pairs(State::Playing) else {
            panic!("two strikes are shown");
        };
        assert_eq!((a.output, a.inside), (before, true));
        assert_eq!((b.output, b.inside), (after, false));
    });
    assert!(desk.cx.debug_bounds("velocity-pass-through").is_some());
}

/// The window hears of the strike only after a curve has gone on.
#[test]
fn an_earlier_strike_has_the_range_and_the_limits_of_its_own_time() {
    for (knob, [from, to], now) in [(HIGH, [1., 0.], 0.), (MAXIMUM, [0., 1.], 127.)] {
        let mut bench = Bench::new(MidiEffect::Velocity, &[]);
        bench.song = Some(jumping(MidiEffect::Velocity, &[], knob, [from, to]));
        bench.notes = vec![held(60, 0., 2.)];
        let mut own = Velocity::default();
        own.hear(&bench.news(), Open::default());
        bench.values.insert(knob, now);
        bench.play_to(1.1);
        own.hear(&bench.news(), Open::default());
        let [pair] = own.pairs(State::Playing) else {
            panic!("one strike");
        };
        assert!(pair.inside, "{knob}");
        assert_eq!(pair.at_limit, knob == MAXIMUM, "{knob}");
    }
}

#[gpui::test]
fn a_fixed_velocity_strike_keeps_its_bar_and_readout_when_fixed_turns_before_the_picture(
    cx: &mut TestAppContext,
) {
    let mut desk = open(cx);
    desk.set(&[(FIXED, 32.)]);
    play(&mut desk, 60, 84, 0., 1.);
    desk.bench.play_to(0.5);
    desk.set(&[(FIXED, 90.)]);

    desk.with_shown(|own, shown| {
        assert_eq!(shown.heard[&FIXED], 90.);
        let [pair] = own.pairs(State::Playing) else {
            panic!("expected one bar");
        };
        assert_eq!(pair.output, 32);
        assert_eq!(
            pictures::output_bar(KEPT - 1, *pair).1,
            pictures::velocity_y(32)
        );
    });
}

#[gpui::test]
fn the_curve_is_made_anew_only_for_a_key_that_differs(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(HIGH, 72.)]);
    for (n, key) in [60, 67, 80, 84, 67, 60, 67, 67].into_iter().enumerate() {
        play(&mut desk, key, 84, n as f64, n as f64 + 0.5);
    }
    let curve = |desk: &Desk| desk.with_shown(|own, shown| own.curve(shown));
    for (from, to, same) in [(0.25, 1.25, true), (2.25, 3.25, true), (3.25, 4.25, false)] {
        desk.play_to(from);
        let before = curve(&desk);
        desk.play_to(to);
        assert_eq!(Rc::ptr_eq(&before, &curve(&desk)), same);
    }
    let before = curve(&desk);
    desk.set(&[(KEY_TRACK, 64.)]);
    assert!(!Rc::ptr_eq(&before, &curve(&desk)));
    for (beat, same) in [(5.25, false), (6.25, false), (7.25, true)] {
        let before = curve(&desk);
        desk.play_to(beat);
        assert_eq!(Rc::ptr_eq(&before, &curve(&desk)), same);
    }
}

#[gpui::test]
fn the_hand_keeps_its_curve_while_other_keys_are_played(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    let settings = [(KEY_TRACK, 64.), (CURVE, -35.)];
    desk.set(&settings);
    let mut player = Bench::new(MidiEffect::Velocity, &settings);
    let outputs = sound(&mut player, [60, 75, 85].map(|key| (key, 64)));
    for (n, key) in [60, 75, 85].into_iter().enumerate() {
        play(&mut desk, key, 84, n as f64, n as f64 + 0.5);
    }
    desk.play_to(0.25);
    let grip = |desk: &mut Desk| desk.cx.debug_bounds("curve").unwrap().center();
    let start = grip(&mut desk);
    let y = |out| start.y + px(pictures::velocity_y(out) - pictures::velocity_y(outputs[0]));
    for (n, escape) in [false, true].into_iter().enumerate() {
        let at = grip(&mut desk);
        let old = desk.with_shown(|own, shown| own.curve(shown));
        desk.cx
            .simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        desk.paint();
        desk.play_to(n as f64 + 1.25);
        let held = desk.with_shown(|own, shown| own.curve(shown));
        assert!(Rc::ptr_eq(&old, &held));
        assert_eq!(grip(&mut desk), at);
        if escape {
            let to = at - point(px(0.), px(24.));
            desk.cx
                .simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
            desk.paint();
            assert_ne!(grip(&mut desk).y, at.y);
            desk.cx.update(|_, cx| {
                desk.panels
                    .update(cx, |panels, cx| assert!(panels.escape(cx)));
            });
            desk.paint();
        }
        desk.cx
            .simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        desk.paint();
        assert!((grip(&mut desk).y - y(outputs[n + 1])).abs() <= HALF);
        let released = desk.with_shown(|own, shown| own.curve(shown));
        assert!(!Rc::ptr_eq(&old, &released));
    }
}

#[gpui::test]
fn off_it_shows_the_example(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    play(&mut desk, 67, 84, 0., 2.);
    desk.play_to(0.25);
    assert_eq!(desk.own(|own| own.pairs(own.state(true)).len()), 1);
    desk.cx.update(|_, cx| {
        let mut data = desk.panel.read(cx).data.clone();
        data.bypassed = true;
        desk.panels
            .update(cx, |panels, cx| panels.set_data(vec![data], cx));
    });
    desk.paint();
    desk.with_shown(|own, shown| {
        assert!(!shown.is_on);
        let state = own.state(shown.is_on);
        assert_eq!(state, State::Example);
        assert_eq!(own.pairs(state).len(), 16);
        assert_eq!(own.keys(state), [60]);
        assert!(own.pictures(shown, LAYOUT)[1].of.is_empty());
    });
}

#[gpui::test]
fn only_the_light_goes_when_the_key_comes_up(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    play(&mut desk, 60, 84, 0., 0.5);
    desk.play_to(0.25);
    desk.with_shown(|own, shown| {
        let pictures = own.pictures(shown, LAYOUT);
        assert!(!pictures[1].of.is_empty());
        assert_eq!(pictures[4].of.iter().sum::<f64>(), 1.);
        let plot = &pictures[0];
        let shapes = (plot.draw)(live::bounds(plot.at));
        assert!(shapes.iter().any(|shape| {
            let xs: Vec<_> = drawing::places(shape).iter().map(|p| p.x).collect();
            xs.iter().min() == Some(&px(351.)) && xs.iter().max() == Some(&px(361.))
        }));
    });
    let before = desk.made();
    desk.play_to(0.75);
    let after = desk.made();
    assert_eq!(after[0], before[0]);
    assert_eq!(after[1], before[1] + 1);
    assert_eq!(after[2], before[2] + 1);
    assert_eq!(after[3..], before[3..]);
    desk.with_shown(|own, shown| {
        assert_eq!(own.state(shown.is_on), State::LastPlayed);
        let pictures = own.pictures(shown, LAYOUT);
        assert!(pictures[1].of.is_empty());
        assert!((pictures[1].draw)(live::bounds(pictures[1].at)).is_empty());
    });
}

#[gpui::test]
fn an_open_velocity_window_shows_the_example_in_another_song(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    play(&mut desk, 67, 84, 0., 0.5);
    desk.play_to(1.5);
    assert_eq!(desk.own(|own| own.state(true)), State::LastPlayed);

    desk.panels
        .update(desk.cx, |panels, cx| panels.song_changed(cx));
    desk.paint();
    desk.own(|own| {
        let state = own.state(true);
        assert_eq!(state, State::Example);
        assert_eq!(own.pairs(state).len(), KEPT);
    });
}

#[gpui::test]
fn a_closed_velocity_window_shows_the_example_when_reopened_in_another_song(
    cx: &mut TestAppContext,
) {
    let mut desk = open(cx);
    play(&mut desk, 67, 84, 0., 0.5);
    desk.play_to(1.5);
    assert_eq!(desk.own(|own| own.state(true)), State::LastPlayed);

    let data = desk.panel.read_with(desk.cx, |panel, _| panel.data.clone());
    desk.panels.update(desk.cx, |panels, cx| {
        panels.close(7, cx);
        panels.song_changed(cx);
        panels.open_as(data, Some(&VELOCITY), cx);
    });
    desk.panel = desk
        .panels
        .read_with(desk.cx, |panels, _| panels.get(7).unwrap().panel.clone());
    desk.paint();
    assert_eq!(desk.own(|own| own.state(true)), State::Example);
}

#[gpui::test]
fn the_names_that_fit_leave_the_bars_clear(cx: &mut TestAppContext) {
    const TEST: &str = concat!(
        "effect_panel::family::velocity::tests::",
        "the_names_that_fit_leave_the_bars_clear",
    );
    if !crate::ui_tests::automation::in_each_language(TEST, &["en", "zh-Hans"]) {
        return;
    }
    let mut desk = open(cx);
    desk.set(&[(CURVE, -35.), (CENTER, 80.)]);
    for state in [State::Example, State::LastPlayed] {
        if state == State::LastPlayed {
            // One soft strike leaves room around the limit and curve grips.
            desk.set(&[(MINIMUM, 30.), (MAXIMUM, 112.)]);
            play(&mut desk, 60, 16, 0., 0.5);
            desk.play_to(0.75);
        }
        let origin = desk
            .cx
            .read(|cx| desk.panels.read(cx).get(7).unwrap().origin.unwrap());
        let stage = live::bounds(LAYOUT.stage());
        let bars = desk.own(|own| {
            assert_eq!(own.state(true), state);
            let pairs = own.pairs(state);
            (KEPT - pairs.len()..)
                .zip(pairs)
                .flat_map(|(n, pair)| {
                    let x = 44. + 20. * n as f32;
                    [(x + 3., 2., pair.input), (x + 7., 10., pair.output)].map(|(x, w, v)| {
                        let top = pictures::velocity_y(v);
                        live::bounds((x, top, w, 229. - top))
                    })
                })
                .collect::<Vec<_>>()
        });
        for (id, key) in [
            (MAXIMUM, "maximum"),
            (MINIMUM, "minimum"),
            (CENTER, "center"),
            (CURVE, "curve"),
        ] {
            let name = desk
                .cx
                .read(|cx| desk.panel.read(cx).parameters.read(cx).name(id));
            let tag = format!("tag-{name}").leak();
            assert!(desk.cx.debug_bounds(key).is_some());
            if let Some(mut tag) = desk.cx.debug_bounds(tag) {
                tag.origin -= origin;
                assert!(stage.contains(&tag.origin) && stage.contains(&tag.bottom_right()));
                assert!(bars.iter().all(|bar| !tag.intersects(bar)), "{name}");
            } else {
                assert!(id != CENTER && state == State::Example, "missing {name}");
            }
        }
    }
}

#[gpui::test]
fn the_grip_of_the_curve_follows_what_is_automated(cx: &mut TestAppContext) {
    use moss_project_model::Automated;

    let mut hands: midi::desk::Hands<'_, Velocity> =
        midi::desk::Hands::open(cx, (MidiEffect::Velocity, &VELOCITY), |song, slot| {
            let scale = Automated::Knob(slot, SCALE);
            song.rig
                .edit(|e| e.add_points(scale, &[(0, 0.25)]))
                .unwrap();
        });
    let middle = |hands: &midi::desk::Hands<'_, Velocity>| {
        hands.with_shown(|own, shown| {
            assert_eq!(shown.heard[&SCALE], 50.);
            touch(shown.heard, own.curve_key(shown), 64)
        })
    };
    let is_on_curve = |hands: &mut midi::desk::Hands<'_, Velocity>| {
        let out = middle(hands);
        let [grip, maximum] =
            ["curve", "maximum"].map(|name| hands.cx.debug_bounds(name).unwrap().center());
        let below = pictures::velocity_y(out) - pictures::velocity_y(127);
        assert!((grip.y - maximum.y - px(below)).abs() <= px(1.), "{out}");
        grip
    };
    let from = is_on_curve(&mut hands);
    let to = from - point(px(0.), px(15.));
    hands.down(from, Modifiers::none());
    hands.move_to(to);
    let now = is_on_curve(&mut hands);
    assert!((now.y - to.y).abs() < px(1.2));
    hands.up(to);
}

#[gpui::test]
fn a_window_that_closes_forgets_the_hand(cx: &mut TestAppContext) {
    let mut hands: midi::desk::Hands<'_, Velocity> =
        midi::desk::Hands::open(cx, (MidiEffect::Velocity, &VELOCITY), |_, _| {});
    let grip = hands.cx.debug_bounds("curve").unwrap().center();
    hands.down(grip, Modifiers::none());
    assert_eq!(hands.own(|own| own.curve_in_hand), Some(60));
    let panels = hands.desk.effects.panels.clone();
    let slot = hands.slot.raw();
    let data = hands
        .panel
        .read_with(hands.cx, |panel, _| panel.data.clone());
    panels.update(hands.cx, |panels, cx| {
        panels.close(slot, cx);
        assert!(panels.get(slot).is_none());
        // Opening also clears any hand, so look at what Close left before opening.
        let left: &dyn std::any::Any = panels.left[&slot].1.alive.as_deref().unwrap();
        assert_eq!(left.downcast_ref::<Velocity>().unwrap().curve_in_hand, None);
        panels.open_as(data, Some(&VELOCITY), cx);
    });
    hands.panel = panels.read_with(hands.cx, |panels, _| {
        panels.get(slot).unwrap().panel.clone()
    });
    hands.settle();
    assert_eq!(hands.own(|own| own.curve_in_hand), None);
}

#[gpui::test]
fn a_range_beyond_the_keys_is_drawn_as_it_plays(cx: &mut TestAppContext) {
    let settings = [(LOW, 200.), (FIXED, 32.)];
    let mut bench = Bench::new(MidiEffect::Velocity, &settings);
    assert_eq!(sound(&mut bench, [(126, 64), (127, 64)]), [64, 32]);
    let mut desk = open(cx);
    desk.set(&settings);
    desk.with_shown(|own, shown| {
        assert_eq!(shown.heard[&LOW], 200.);
        assert_eq!(own.pictures(shown, LAYOUT)[2].of[..2], [127., 127.]);
    });
}

#[test]
fn what_the_player_was_ahead_with_at_a_stop_is_no_strike() {
    let mut bench = Bench::new(MidiEffect::Velocity, &[]);
    bench.notes = vec![held(60, 0., 0.5), held(64, 1.02, 1.5)];
    let mut own = Velocity::default();
    own.hear(&bench.news(), Open::default());
    for beat in [0.2, 1.] {
        bench.play_to(beat);
        own.hear(&bench.news(), Open::default());
    }
    bench.stop();
    own.hear(&bench.news(), Open::default());
    let keys: Vec<_> = own.played.iter().map(|pair| pair.key).collect();
    assert_eq!(keys, [60]);
}

#[gpui::test]
fn each_velocity_range_grip_turns_its_own_limit(cx: &mut TestAppContext) {
    let (panels, cx) = stand::open_window(cx, DEVICE, &VELOCITY);
    panels.update(cx, |panels, cx| {
        panels.set_values(7, &BTreeMap::from([(LOW, 40.), (HIGH, 89.)]), cx);
    });
    cx.run_until_parked();
    let mut events = cx.events(&panels);
    let [(x, y, w, _), _] = card_frames(LAYOUT);
    let strip = live::bounds((x + 44., y + 8., w - 52., 24.));
    let x = |key| parts::notes::ALL.place(strip, key).unwrap().center().x;
    for (id, selector, from, to) in [
        (RANGE[0], "range-grip-4323", 40, 50),
        (RANGE[1], "range-grip-4324", 89, 80),
    ] {
        crate::effect_panel::family::tests::drag(cx, selector, point(x(to) - x(from), px(0.)));
        let mut finished = false;
        while let Ok(PanelEvent::Turn {
            slot,
            knobs,
            finished: done,
        }) = events.try_recv()
        {
            assert_eq!(slot, 7);
            assert_eq!(knobs, [(id, f64::from(to))]);
            finished = done;
        }
        assert!(finished);
    }
}

#[gpui::test]
fn scale_is_quiet_while_a_curve_brings_a_fixed_velocity(cx: &mut TestAppContext) {
    let desk = open(cx);
    let setting = desk.bench.values[&FIXED];
    assert_eq!(setting, 0.);
    let mut heard = Bench::new(MidiEffect::Velocity, &[(FIXED, 64.)]);
    for (fixed, quiet) in [(64., Some(t!("Fixed replaces it"))), (0., None)] {
        heard.values.insert(FIXED, fixed);
        desk.panels.update(desk.cx, |panels, cx| {
            panels.hear(7, &heard.news(), cx);
        });
        desk.cx.read(|cx| {
            let panel = desk.panel.read(cx);
            let params = panel.parameters.read(cx);
            assert_eq!(params.value(FIXED), setting);
            assert_eq!(params.note(SCALE).and_then(|note| note.quiet), quiet);
        });
    }
}

#[gpui::test]
fn a_key_is_typed_as_it_is_said(cx: &mut TestAppContext) {
    let (panels, cx) = stand::open_window(cx, DEVICE, &VELOCITY);
    let mut events = cx.events(&panels);
    for (text, key) in [("g2", 55.), ("G♯2", 56.), ("43", 43.)] {
        crate::effect_panel::tests::double(cx, "knob-4323");
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
        let turn = PanelEvent::Turn {
            slot: 7,
            knobs: vec![(RANGE[0], key)],
            finished: true,
        };
        assert_eq!(events.try_recv().unwrap(), turn, "{text}");
    }
}

#[gpui::test]
fn a_range_without_a_key_says_pass_through_beside_its_grips(cx: &mut TestAppContext) {
    let (panels, cx) = stand::open_window(cx, DEVICE, &VELOCITY);
    assert!(cx.debug_bounds("pass-through").is_none());
    for range in [[127., 0.], [40., 38.], [127., 120.], [90., 30.]] {
        let values = RANGE.into_iter().zip(range).collect();
        panels.update(cx, |panels, cx| panels.set_values(7, &values, cx));
        cx.run_until_parked();
        let word = cx.debug_bounds("pass-through").unwrap();
        for grip in ["range-grip-4323", "range-grip-4324"] {
            let bar = Rect::centered_at(
                crate::effect_panel::tests::center(cx, grip),
                size(px(8.), px(24.)),
            );
            assert!(!bar.intersects(&word), "{range:?} {grip}");
        }
    }
}
