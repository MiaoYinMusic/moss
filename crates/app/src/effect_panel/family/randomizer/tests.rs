//! Randomizer's controls and the notes and offsets reported by the player.

use super::*;
use family::{homes, homes::Look};
use gpui::{Modifiers, MouseButton, Pixels, TestAppContext};
use midi::bench::Bench;
use moss_project_model::{Automated, Editor, Performance, Person, PersonId, TrackKind};
use pictures::{Field, PLOT};

const DEVICE: Face = Face::Midi(EFFECT);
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
const AMOUNTS: &[(u16, f64)] = &[(TIMING, 16.), (TOUCH, 8.), (DELAY, 100.), (VELOCITY, 14.)];
const LOOKS: [Look; 5] = [
    FRESH,
    Look {
        values: AMOUNTS,
        ..FRESH
    },
    Look {
        values: &[(PITCH, 7.), (CHANCE, 50.)],
        ..FRESH
    },
    Look {
        values: &[(CHANCE, 0.)],
        ..FRESH
    },
    Look {
        values: &[(LOW, 90.), (HIGH, 20.)],
        ..FRESH
    },
];

type Desk<'a> = midi::desk::Desk<'a, Randomizer>;

fn open(cx: &mut TestAppContext) -> Desk<'_> {
    Desk::open(cx, (EFFECT, &RANDOMIZER), &[])
}

#[gpui::test]
fn every_number_of_the_randomizer_has_one_place(cx: &mut TestAppContext) {
    const TEST: &str = concat!(
        "effect_panel::family::randomizer::tests::",
        "every_number_of_the_randomizer_has_one_place",
    );
    homes::every_number_has_one_home(TEST, DEVICE, &RANDOMIZER, &LOOKS, cx);
}

#[gpui::test]
fn nothing_of_the_randomizer_vanishes_without_retina(cx: &mut TestAppContext) {
    homes::nothing_vanishes_without_retina(DEVICE, &RANDOMIZER, &LOOKS, cx);
    let mut desk = open(cx);
    let usual = desk.bench.values.clone();
    for look in LOOKS {
        desk.bench.values.clone_from(&usual);
        desk.set(look.values);
        desk.rest();
        desk.with_shown(|own, shown| {
            for picture in own.pictures(shown, LAYOUT) {
                let shapes = drawing::made_for(1., || (picture.draw)(live::bounds(picture.at)));
                assert!(!shapes.is_empty(), "{:?}", look.values);
                for shape in shapes {
                    let places = drawing::places(&shape);
                    let axes: [fn(&Pos) -> Pixels; 2] = [|at| at.x, |at| at.y];
                    for axis in axes {
                        let edges = places.iter().map(axis);
                        assert!(
                            edges.clone().max().unwrap() - edges.min().unwrap() >= px(1.),
                            "{:?}, {:?}",
                            picture.at,
                            look.values
                        );
                    }
                }
            }
        });
    }
}

fn answer(bench: &mut Bench, note: PlayNote) -> Option<Out> {
    let start = note.start;
    bench.notes = vec![note];
    let sounds = bench.sounds();
    match sounds.as_slice() {
        [] => None,
        [out] => Some(Out {
            key: out.key,
            velocity: out.velocity,
            delay: out.start - start,
        }),
        _ => panic!("one input can sound at most once"),
    }
}

#[gpui::test]
fn the_dots_are_what_the_player_plays(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    let settings: [(&str, &[(u16, f64)]); 6] = [
        ("All four amounts", AMOUNTS),
        ("Big delays", &[(DELAY, 960.), (TIMING, 60.), (EVERY, 1.)]),
        ("Chance zero", &[(CHANCE, 0.)]),
        ("Some notes left out", &[(PITCH, 7.), (CHANCE, 50.)]),
        ("Empty range", &[(LOW, 90.), (HIGH, 20.)]),
        (
            "Pitches above MIDI",
            &[(LOW, 127.), (HIGH, 127.), (PITCH, 24.)],
        ),
    ];
    let presets = DEVICE
        .presets()
        .iter()
        .map(|preset| (preset.name.as_ref(), preset.to_sound().unwrap().knobs));
    let settings = settings.map(|(name, values)| (name, values.iter().copied().collect()));
    let usual = desk.bench.values.clone();
    for (name, knobs) in presets.chain(settings) {
        desk.bench.values.clone_from(&usual);
        desk.set(&knobs.into_iter().collect::<Vec<_>>());
        desk.rest();
        let inputs = example(&desk.bench.values);
        for (n, note) in inputs.iter().enumerate() {
            assert_eq!(note.start, n as Ticks * TICKS_PER_QUARTER / 4);
            assert_eq!(note.end - note.start, 5 * TICKS_PER_QUARTER / 32);
            assert_eq!(note.velocity, INPUTS[n]);
        }
        let expected = inputs.map(|note| answer(&mut desk.bench, note));
        desk.with_shown(|own, shown| {
            let throws = own.throws(own.state(shown.is_on));
            let field = Field::shown(shown);
            let dots: Vec<_> = field.dots(throws).collect();
            let mut seen = Vec::new();
            for (n, out) in expected.into_iter().enumerate() {
                assert_eq!(throws[n].out, out, "{name}: input {n}");
                if let Some(out) = out {
                    let change = i16::from(out.velocity) - i16::from(throws[n].input);
                    seen.push((
                        n,
                        (field.x(shown_ticks(out.delay)), field.y(f32::from(change))),
                    ));
                }
            }
            assert_eq!(dots, seen, "{name}");
        });
    }
}

#[test]
fn the_example_keeps_its_place_in_the_rack() {
    struct Rack(MidiChain);

    impl live::Ask for Rack {
        fn chain(&self) -> Option<MidiChain> {
            Some(self.0.clone())
        }
    }

    let mut editor = Editor::in_memory(Person {
        id: PersonId::from_raw(1),
        name: String::new(),
        colour: None,
    });
    let track = editor
        .add_track(TrackKind::Instrument, "Keys", None)
        .unwrap();
    let first = editor.insert_midi_effect(track, EFFECT, Some(0)).unwrap();
    let slot = editor.insert_midi_effect(track, EFFECT, Some(1)).unwrap();
    editor.turn_knobs(first, &[(VELOCITY, Some(0.))]).unwrap();
    editor.turn_knobs(slot, &[(DELAY, Some(960.))]).unwrap();

    let project = editor.project();
    let slot = project.slot(slot).unwrap();
    let rack = Rack(project.midi_chain_of(slot, |_| None, None).unwrap());
    let heard = |id| (id == Automated::Knob(slot.id, TIMING)).then_some(0.2);
    let player = project.midi_chain_with(track, heard, None).unwrap();
    let mut values = slot.knobs.clone();
    values.insert(TIMING, 12.);
    let news = News {
        ask: &rack,
        ..News::quiet(&values)
    };
    let mut own = Randomizer::default();
    own.hear(&news, Open::default());

    let throws = own.throws(State::Example);
    assert_eq!(throws.len(), INPUTS.len());
    for (input, throw) in example(&values).into_iter().zip(throws) {
        let music = Performance {
            notes: vec![input],
            ..Performance::default()
        };
        let played = player
            .clone()
            .score(&music, [4 * TICKS_PER_QUARTER + LATEST])
            .notes();
        let [note] = played.as_slice() else {
            panic!("both effects pass this note");
        };
        assert_eq!(
            throw.out,
            Some(Out {
                key: note.key,
                velocity: note.velocity,
                delay: note.start - input.start,
            }),
        );
    }
}

#[test]
fn the_time_scale_keeps_an_exact_boundary() {
    assert_eq!(time_scale(0, 120.), 5.);
    assert_eq!(time_scale(960, 120.), 500.);
    assert_eq!(time_scale(960, 0.), 500.);
    assert_eq!(time_scale(1200, 120.), 1000.);
    assert_eq!(time_scale(1200, 30.), 4000.);
}

#[test]
fn each_note_has_its_own_answer() {
    let mut bench = Bench::new(EFFECT, &[]);
    let mut own = Randomizer::default();
    assert!(own.hear(&bench.news(), Open::default()).pictures);
    assert_eq!(own.answers, 16);
    bench.values.insert(SEED, 903.);
    assert!(own.hear(&bench.news(), Open::default()).pictures);
    assert_eq!(own.answers, 32);
    for _ in 0..10 {
        assert_eq!(own.hear(&bench.news(), Open::default()), Wants::default());
    }
    assert_eq!(own.answers, 32);
    assert_eq!(own.throws(State::Example).len(), 16);
}

#[gpui::test]
fn with_chance_0_there_are_outlines_and_no_dots(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(CHANCE, 0.), (PITCH, 7.)]);
    desk.with_shown(|own, shown| {
        let throws = own.throws(State::Example);
        let sheet = midi::Sheet::new(live::bounds(PLOT), PLOT, 544.);
        assert_eq!(
            pictures::marks(sheet, throws, Field::shown(shown), 118., false, true).len(),
            64,
        );
        assert_eq!(Field::shown(shown).dots(throws).count(), 0);
        assert_eq!(pictures::cells_for(throws), [midi::Cell::LeftOut; 16]);
    });
}

#[gpui::test]
fn the_grips_stand_on_their_values(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(AMOUNTS);
    desk.rest();
    let mut events = desk.cx.events(&desk.panels);
    let projected = |field: Field, id, value| match id {
        TIMING => (field.x(4. * value), 233.),
        TOUCH => (534., field.y(value)),
        DELAY => (field.x(value), 91.),
        VELOCITY => (382., field.y(value)),
        _ => unreachable!(),
    };
    for (id, label, wanted) in [
        (TIMING, "human-timing", 28.),
        (TOUCH, "human-velocity", 17.),
        (DELAY, "delay", 170.),
        (VELOCITY, "random-velocity", 27.),
    ] {
        let (from, to) = desk.with_shown(|_, shown| {
            let field = Field::shown(shown);
            (
                projected(field, id, number(shown.values, id) as f32),
                projected(field, id, wanted as f32),
            )
        });
        let origin = desk
            .cx
            .read(|cx| desk.panels.read(cx).get(7).unwrap().origin.unwrap());
        let place = desk.cx.debug_bounds(label).unwrap().center();
        assert!(
            (place.x - origin.x - px(from.0)).abs() <= px(0.5),
            "{label}"
        );
        assert!(
            (place.y - origin.y - px(from.1)).abs() <= px(0.5),
            "{label}"
        );
        let to = place + point(px(to.0 - from.0), px(to.1 - from.1));
        desk.cx
            .simulate_mouse_down(place, MouseButton::Left, Modifiers::none());
        desk.cx
            .simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        desk.cx
            .simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        desk.paint();
        let turns: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| match event {
                PanelEvent::Turn {
                    knobs,
                    finished: true,
                    ..
                } => Some(knobs),
                _ => None,
            })
            .collect();
        assert_eq!(turns, [vec![(id, wanted)]], "{label}");
        desk.set(&[(id, wanted)]);
        desk.rest();
        let expected =
            desk.with_shown(|_, shown| projected(Field::shown(shown), id, wanted as f32));
        let now = desk.cx.debug_bounds(label).unwrap().center() - origin;
        assert!((now.x - px(expected.0)).abs() <= px(0.5));
        assert!((now.y - px(expected.1)).abs() <= px(0.5));
    }
}

#[gpui::test]
fn all_numbers_at_both_ends_stay_in_the_stage(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    for high in [false, true] {
        let settings: Vec<_> = EFFECT
            .knobs()
            .iter()
            .map(|knob| (knob.id, f64::from(if high { knob.max } else { knob.min })))
            .collect();
        desk.set(&settings);
        desk.rest();
        let origin = desk
            .cx
            .read(|cx| desk.panels.read(cx).get(7).unwrap().origin.unwrap());
        let stage = live::bounds(LAYOUT.stage());
        for id in ["human-timing", "human-velocity", "delay", "random-velocity"] {
            let mut bounds = desk.cx.debug_bounds(id).unwrap();
            bounds.origin -= origin;
            assert!(stage.contains(&bounds.origin) && stage.contains(&bounds.bottom_right()));
        }
        desk.with_shown(|own, shown| {
            let plot = &own.pictures(shown, LAYOUT)[0];
            let shapes = (plot.draw)(live::bounds(plot.at));
            for at in shapes.iter().flat_map(drawing::places) {
                assert!(stage.contains(&at), "{at:?}");
            }
            for (frame, _) in own.words(shown, LAYOUT) {
                let bounds = live::bounds(frame);
                assert!(stage.contains(&bounds.origin) && stage.contains(&bounds.bottom_right()));
            }
        });
    }
}

#[gpui::test]
fn the_window_says_why_a_knob_is_quiet(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(VELOCITY, 0.)]);
    desk.with_shown(|_, shown| {
        let notes = notes(shown);
        assert_eq!(
            notes[&SEED].quiet,
            Some(t!("Works when something is left to chance"))
        );
        assert!(notes.get(&CHANCE).and_then(|note| note.quiet).is_none());
    });
    let inputs = example(&desk.bench.values);
    for seed in [0., 1., 65535.] {
        desk.set(&[(SEED, seed)]);
        for input in &inputs {
            let out = answer(&mut desk.bench, *input).unwrap();
            assert_eq!(
                (out.key, out.velocity, out.delay),
                (input.key, input.velocity, 0)
            );
        }
    }
    desk.set(&[(TIMING, 12.)]);
    desk.with_shown(|_, shown| {
        assert!(
            notes(shown)
                .get(&SEED)
                .and_then(|note| note.quiet)
                .is_none()
        );
    });
    desk.set(&[(CHANCE, 0.)]);
    desk.with_shown(|_, shown| {
        assert_eq!(
            notes(shown)[&TIMING].quiet,
            Some(t!("Works when Chance is above 0 %"))
        );
    });
    for input in inputs {
        assert_eq!(answer(&mut desk.bench, input), None);
    }
    desk.set(&[(LOW, 90.), (HIGH, 20.)]);
    desk.with_shown(|_, shown| {
        assert_eq!(
            notes(shown)[&CHANCE].quiet,
            Some(t!("The key range is empty")),
        );
    });
}

#[gpui::test]
fn at_rest_it_draws_nothing(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    let before = desk.made();
    desk.set(&[(SEED, 903.)]);
    let after = desk.made();
    assert_eq!(after[0], before[0] + 1);
    assert_eq!(after[1..], before[1..]);
    for _ in 0..10 {
        desk.hear();
        assert_eq!(desk.made(), after);
    }
}

#[gpui::test]
fn a_grip_stands_at_what_is_set_while_a_curve_plays_something_else(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(DELAY, 0.), (VELOCITY, 0.)]);
    let mut set = desk.bench.values.clone();
    set.extend([(DELAY, 960.), (VELOCITY, 40.)]);
    desk.panels.update(desk.cx, |panels, cx| {
        panels.set_values(7, &set, cx);
        panels.hear(7, &desk.bench.news(), cx);
    });
    desk.rest();
    desk.with_shown(|own, shown| {
        assert_eq!(own.throws(State::Example)[0].out.unwrap().delay, 0);
        // 960 of 960 ticks are 500 ms, the whole width, and 40 of 52 steps up.
        let field = Field::shown(shown);
        assert_eq!(field.grip(DELAY, 960.), (520., 91.));
        let (x, y) = field.grip(VELOCITY, 40.);
        assert_eq!((x, y.round()), (382., (162. - 59. * 40. / 52_f32).round()));
    });
}

#[gpui::test]
fn the_cross_stays_at_the_press_while_a_curve_plays_a_delay(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(TIMING, 0.), (TOUCH, 0.), (DELAY, 480.)]);
    let mut set = desk.bench.values.clone();
    set.insert(DELAY, 0.);
    desk.panels.update(desk.cx, |panels, cx| {
        panels.set_values(7, &set, cx);
        panels.hear(7, &desk.bench.news(), cx);
    });
    desk.rest();
    let place = |desk: &mut Desk<'_>| desk.cx.debug_bounds("human-velocity").unwrap();
    let cross = |desk: &mut Desk<'_>| desk.with_shown(|_, shown| Field::shown(shown).x(0.));
    let (before, hand) = (cross(&mut desk), place(&mut desk).center());
    desk.cx
        .simulate_mouse_down(hand, gpui::MouseButton::Left, gpui::Modifiers::none());
    desk.hear();
    assert_eq!(cross(&mut desk), before);
    desk.cx
        .simulate_mouse_up(hand, gpui::MouseButton::Left, gpui::Modifiers::none());
}
