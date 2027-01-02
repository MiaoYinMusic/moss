//! Randomizer's controls and the notes and offsets reported by the player.

use super::*;
use family::{homes, homes::Look};
use gpui::{Modifiers, MouseButton, Pixels, TestAppContext};
use midi::bench::{Bench, held};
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

#[test]
fn the_preset_line_fits_even_when_notes_are_left_out_or_saturate() {
    for (size, knobs, edge) in [
        ((82., 24.), [(CHANCE, 0.), (DELAY, 0.)], 23.4),
        ((40., 14.), [(CHANCE, 100.), (DELAY, 960.)], 0.6),
    ] {
        let picture = sketch(&BTreeMap::from(knobs), size);
        let places: Vec<_> = picture.places().collect();
        assert_eq!(places.len(), 16);
        assert!(places.iter().any(|&(_, y)| (y - edge).abs() < 0.001));
        for (x, y) in places {
            assert!((0.599..=size.0 - 0.599).contains(&x), "{x}");
            assert!((0.599..=size.1 - 0.599).contains(&y), "{y}");
        }
    }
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
            for picture in own.pictures(shown, LAYOUT).into_iter().take(3) {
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

#[gpui::test]
fn the_time_scale_keeps_a_note_played_with_a_longer_delay(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(DELAY, 960.), (SEED, 283.)]);
    desk.bench.song = Some(MidiChain::alone(EFFECT, &desk.bench.values));
    desk.bench.notes.push(held(60, 0., 1.));
    desk.play_to(2.);
    desk.set(&[(DELAY, 0.)]);
    desk.with_shown(|own, shown| {
        let played = own.throws(own.state(shown.is_on));
        assert_eq!(played[0].out.unwrap().delay, 480 * TICKS_PER_SHOWN_TICK);
        assert_eq!(own.scales(shown)[0], (TIME_SCALE, 250.));
    });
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
            pictures::marks(sheet, throws, Field::shown(shown), 118., true).len(),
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

#[gpui::test]
fn a_pull_while_the_axis_still_grows_begins_at_the_number(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.rest();
    let mut events = desk.cx.events(&desk.panels);
    desk.set(&[(DELAY, 960.)]);
    desk.with_shown(|_, shown| {
        let scale = shown.scale(TIME_SCALE);
        assert!(scale < 490., "the axis has arrived: {scale}");
    });
    // Straight up, and then up and to the left.
    for left in [0., 10.] {
        let (button, none) = (MouseButton::Left, Modifiers::none());
        let hand = desk.cx.debug_bounds("delay").unwrap().center();
        let to = hand - point(px(left), px(6.));
        desk.cx.simulate_mouse_down(hand, button, none);
        desk.cx.simulate_mouse_move(to, button, none);
        desk.cx.simulate_mouse_up(to, button, none);
        desk.paint();
        let turns = std::iter::from_fn(|| events.try_recv().ok());
        let turns = turns.filter_map(|event| match event {
            PanelEvent::Turn { knobs, .. } => knobs.first().copied(),
            _ => None,
        });
        match turns.last() {
            None => assert_eq!(left, 0., "the hand went to the left"),
            Some((id, now)) => {
                assert_eq!((id, left), (DELAY, 10.), "{now}");
                assert!((700. ..960.).contains(&now), "{now}");
            }
        }
    }
}

#[gpui::test]
fn the_grip_of_human_timing_stands_at_the_latest_time(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    let mut events = desk.cx.events(&desk.panels);
    for (bpm, setting) in [(60., 8.), (120., 38.), (180., 24.)] {
        desk.bench.values.extend([(TIMING, 40.), (DELAY, 0.)]);
        desk.panels.update(desk.cx, |panels, cx| {
            let news = desk.bench.news();
            let song = live::Song { bpm, ..news.song };
            panels.set_values(7, &desk.bench.values, cx);
            panels.hear(7, &News { song, ..news }, cx);
        });
        desk.rest();
        let from = desk.cx.debug_bounds("human-timing").unwrap().center();
        let travel = desk.with_shown(|_, shown| {
            let field = Field::shown(shown);
            field.x(4. * setting) - field.x(160.)
        });
        let to = from + point(px(travel), px(0.));
        desk.cx
            .simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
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
        assert_eq!(turns, [vec![(TIMING, f64::from(setting))]]);

        let latest = f64::from(4. * setting) * ms_per_tick(bpm);
        let value = ticks_note(f64::from(setting), bpm).says.unwrap();
        let tag = pictures::timing_limit(f64::from(setting), bpm);
        assert_eq!(
            tag,
            t!("up to {time}", time = pictures::milliseconds(latest))
        );
        if bpm == 120. {
            assert_eq!(value, "19.8 ms");
            assert_eq!(tag, "up to 79.2 ms");
        }
        assert_ne!(tag, value);

        let mut bench = Bench::new(EFFECT, &[(TIMING, f64::from(setting))]);
        bench.notes = (0..512)
            .map(|n| {
                let beat = f64::from(n) * 0.375;
                held(48 + (n % 32) as u8, beat, beat + 0.125)
            })
            .collect();
        let sounds = bench.sounds();
        assert_eq!(sounds.len(), bench.notes.len());
        let longest = sounds
            .iter()
            .zip(&bench.notes)
            .map(|(out, input)| out.start - input.start)
            .max()
            .unwrap();
        let max_ms = f64::from(shown_ticks(longest)) * ms_per_tick(bpm);
        assert!(
            max_ms <= latest && max_ms >= 0.9 * latest,
            "{max_ms} of {latest}"
        );
    }
}

#[gpui::test]
fn a_new_seed_moves_the_dots_at_once(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(AMOUNTS);
    desk.bench.notes = example(&desk.bench.values)
        .map(|note| PlayNote {
            start: note.start + 2 * STEP,
            end: note.end + 2 * STEP,
            key: 64,
            ..note
        })
        .into();
    let dots = |desk: &Desk<'_>, state| {
        desk.with_shown(|own, shown| {
            Field::shown(shown)
                .dots(own.throws(state))
                .collect::<Vec<_>>()
        })
    };
    desk.play_to(6.);
    assert_eq!(desk.own(|own| own.state(true)), State::LastPlayed);
    let before = [State::Example, State::LastPlayed].map(|state| dots(&desk, state));
    assert_ne!(before[0], before[1]);
    desk.set(&[(SEED, 903.)]);
    let after = [State::Example, State::LastPlayed].map(|state| dots(&desk, state));
    for (before, after) in before.into_iter().zip(after) {
        assert_eq!(after.len(), 16);
        assert_ne!(before, after);
    }
    let mut single = Bench::new(EFFECT, &[]);
    single.values.clone_from(&desk.bench.values);
    let expected: Vec<_> = desk
        .bench
        .notes
        .iter()
        .map(|&note| answer(&mut single, note))
        .collect();
    assert_eq!(
        desk.own(|own| {
            own.throws(State::LastPlayed)
                .iter()
                .map(|throw| throw.out)
                .collect::<Vec<_>>()
        }),
        expected
    );
}

#[test]
fn delays_that_overtake_each_other_keep_their_notes() {
    let mut bench = Bench::new(EFFECT, &[(DELAY, 960.), (VELOCITY, 39.)]);
    let inputs: Vec<_> = (48..64)
        .map(|key| {
            let start = i64::from(key - 48) * TICKS_PER_SHOWN_TICK;
            PlayNote {
                start,
                end: start + 4 * TICKS_PER_QUARTER,
                key,
                velocity: key,
                hold: Default::default(),
            }
        })
        .collect();
    bench.notes.clone_from(&inputs);
    let mut own = Randomizer::default();
    own.hear(&bench.news(), Open::default());
    bench.play_to(2.);
    own.hear(&bench.news(), Open::default());
    let sounds = bench.sounds();
    assert_eq!(sounds.len(), inputs.len());
    assert!(sounds.windows(2).any(|pair| pair[0].key > pair[1].key));
    assert_eq!(own.state(true), State::Playing);
    let columns = own.throws(State::Playing);
    assert_eq!(columns.len(), 16);
    for (column, input) in columns.iter().zip(inputs) {
        let out = sounds.iter().find(|out| out.key == input.key).unwrap();
        assert_eq!((column.key, column.input), (input.key, input.velocity));
        assert_eq!(
            column.out,
            Some(Out {
                key: out.key,
                velocity: out.velocity,
                delay: out.start - input.start,
            })
        );
    }
    assert_eq!(own.keys(State::Playing), (48..64).collect::<Vec<_>>());
    bench.play_to(6.);
    own.hear(&bench.news(), Open::default());
    assert_eq!(own.state(true), State::LastPlayed);
    assert_eq!(own.keys(State::LastPlayed), (48..64).collect::<Vec<_>>());
}

#[test]
fn a_note_delayed_by_more_than_a_beat_is_shown_as_played() {
    let mut bench = Bench::new(EFFECT, &[(DELAY, 960.), (TIMING, 60.), (SEED, 57.)]);
    let out = answer(&mut bench, held(60, 0., 2.)).unwrap();
    assert_eq!(out.delay, 1153 * TICKS_PER_SHOWN_TICK);

    let mut own = Randomizer::default();
    own.hear(&bench.news(), Open::default());
    bench.play_to(1.5);
    own.hear(&bench.news(), Open::default());
    assert_eq!(own.throws(State::Playing)[0].out, Some(out));
}

#[gpui::test]
fn the_newest_bar_waits_for_its_own_output_start(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.bench.notes = vec![held(60, 0., 0.5), held(60, 0.5, 2.)];
    let second = desk.bench.notes[1].start;
    let (seed, first, newest) = (1..64)
        .find_map(|seed| {
            desk.bench
                .values
                .extend([(SEED, f64::from(seed)), (DELAY, 480.)]);
            let sounds = desk.bench.sounds();
            let [first, newest] = sounds.as_slice() else {
                return None;
            };
            (first.start < second && second < first.end && second < newest.start)
                .then_some((seed, *first, *newest))
        })
        .unwrap();
    desk.set(&[(SEED, f64::from(seed)), (DELAY, 480.)]);
    desk.rest();
    desk.play_to(0.5);
    desk.with_shown(|own, shown| {
        let last = *own.throws(State::Playing).last().unwrap();
        assert_eq!(last.tick, second);
        assert!(
            own.strikes
                .sounds
                .iter()
                .any(|note| note.tick == first.start)
        );
        assert!(!own.lit(last));
        let layer = &own.pictures(shown, LAYOUT)[3];
        assert_eq!((layer.draw)(live::bounds(layer.at)).len(), 2);
    });
    let before = desk.made();
    desk.play_to(newest.start as f64 / TICKS_PER_QUARTER as f64);
    desk.with_shown(|own, shown| {
        assert!(own.lit(*own.throws(State::Playing).last().unwrap()));
        let layer = &own.pictures(shown, LAYOUT)[3];
        assert_eq!((layer.draw)(live::bounds(layer.at)).len(), 3);
    });
    let after = desk.made();
    assert_eq!(after[0], before[0]);
    assert_eq!(after[3], before[3] + 1);
}

#[test]
fn columns_keep_the_last_sixteen_inputs_including_notes_left_out() {
    let mut bench = Bench::new(EFFECT, &[(CHANCE, 50.), (PITCH, 7.), (DELAY, 90.)]);
    bench.notes = (0..17)
        .map(|n| {
            let beat = f64::from(n) * 0.5;
            held(48 + n as u8, beat, beat + 0.125)
        })
        .collect();
    let mut own = Randomizer::default();
    own.hear(&bench.news(), Open::default());
    bench.play_to(0.25);
    own.hear(&bench.news(), Open::default());
    assert_eq!(own.throws(State::LastPlayed).len(), 1);
    bench.play_to(9.);
    own.hear(&bench.news(), Open::default());
    let sounds = bench.sounds();
    let columns = own.throws(State::LastPlayed);
    assert_eq!(columns.len(), 16);
    let mut left_out = 0;
    for (column, input) in columns.iter().zip(&bench.notes[1..]) {
        let out = sounds
            .iter()
            .find(|out| (input.start..input.end).contains(&out.start));
        left_out += usize::from(out.is_none());
        assert_eq!((column.key, column.input), (input.key, input.velocity));
        assert_eq!(
            column.out,
            out.map(|note| Out {
                key: note.key,
                velocity: note.velocity,
                delay: note.start - input.start,
            })
        );
    }
    assert!((1..16).contains(&left_out));
}

#[test]
fn a_moving_curve_keeps_the_old_notes_until_a_device_edit() {
    let mut editor = Editor::in_memory(Person {
        id: PersonId::from_raw(1),
        name: String::new(),
        colour: None,
    });
    let track = editor
        .add_track(TrackKind::Instrument, "Keys", None)
        .unwrap();
    let slot = editor.insert_midi_effect(track, EFFECT, None).unwrap();
    editor
        .add_points(
            Automated::Knob(slot, CHANCE),
            &[(0, 1.), (TICKS_PER_QUARTER, 0.)],
        )
        .unwrap();
    let mut bench = Bench::new(EFFECT, &[]);
    bench.notes = vec![held(60, 0., 0.5)];
    let mut own = Randomizer::default();
    let tell = |own: &mut Randomizer, editor: &Editor, bench: &mut Bench| {
        let project = editor.project();
        bench.song = project.midi_chain_of(project.slot(slot).unwrap(), |_| None, None);
        own.hear(&bench.news(), Open::default());
    };
    tell(&mut own, &editor, &mut bench);
    bench.play_to(0.25);
    tell(&mut own, &editor, &mut bench);
    let original = own.throws(State::Playing)[0].out;
    assert!(original.is_some());
    let answers = own.answers;

    bench.play_to(1.5);
    bench.values.insert(CHANCE, 0.);
    tell(&mut own, &editor, &mut bench);
    assert_eq!(own.state(true), State::LastPlayed);
    assert_eq!(own.throws(State::LastPlayed)[0].out, original);
    assert_eq!(own.answers, answers + 16);
    assert!(
        own.throws(State::Example)
            .iter()
            .all(|throw| throw.out.is_none())
    );

    editor.turn_knobs(slot, &[(SEED, Some(903.))]).unwrap();
    tell(&mut own, &editor, &mut bench);
    assert!(own.throws(State::LastPlayed)[0].out.is_some());
}

#[test]
fn the_off_window_shows_the_example() {
    let mut own = Randomizer::default();
    let mut bench = Bench::new(EFFECT, &[]);
    own.hear(&bench.news(), Open::default());
    bench.notes = vec![held(72, 0., 2.)];
    bench.play_to(1.);
    own.hear(&bench.news(), Open::default());
    assert_eq!(own.state(true), State::Playing);
    assert_eq!(own.throws(State::Playing)[0].key, 72);
    assert_eq!(own.state(false), State::Example);
    assert_eq!(
        own.throws(own.state(false))[0].key,
        example(&bench.values)[0].key
    );
}

#[gpui::test]
fn only_the_note_outside_the_range_passes_through(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(LOW, 60.), (HIGH, 64.), (CHANCE, 0.)]);
    desk.bench.notes = vec![held(60, 0., 1.), held(67, 0.5, 1.5), held(64, 2., 3.)];
    desk.play_to(0.75);
    assert!(desk.cx.debug_bounds("randomizer-pass-through").is_some());
    desk.with_shown(|own, shown| {
        let columns = own.throws(State::Playing);
        assert!(!columns[0].passes());
        assert!(columns[0].out.is_none());
        assert!(columns[1].passes());
        assert_eq!(
            columns[1].out,
            Some(Out {
                key: 67,
                velocity: 100,
                delay: 0,
            })
        );
        let sheet = midi::Sheet::new(live::bounds(PLOT), PLOT, 544.);
        assert_eq!(
            pictures::marks(sheet, columns, Field::shown(shown), 92., true).len(),
            10
        );
    });
    desk.play_to(2.25);
    assert!(desk.cx.debug_bounds("randomizer-pass-through").is_none());
}

#[gpui::test]
fn after_a_strike_at_rest_it_draws_nothing(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(CHANCE, 0.)]);
    let before = desk.made();
    desk.bench.notes = example(&desk.bench.values)
        .map(|note| PlayNote {
            velocity: 42,
            ..note
        })
        .into();
    desk.play_to(6.);
    assert_eq!(desk.own(|own| own.state(true)), State::LastPlayed);
    let after = desk.made();
    assert_eq!(after[0], before[0] + 1);
    assert_eq!(after[1..], before[1..]);
    let answers = desk.own(|own| own.answers);
    for _ in 0..10 {
        desk.hear();
        assert_eq!(desk.made(), after);
        assert_eq!(desk.own(|own| own.answers), answers);
    }
}

#[gpui::test]
fn a_strike_does_not_move_a_grip_in_the_hand(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(TIMING, 10.), (TOUCH, 8.), (VELOCITY, 0.)]);
    let heard = desk.bench.values.clone();
    desk.bench.values.insert(VELOCITY, 127.);
    let note = (48..80)
        .map(|key| held(key, 0., 2.))
        .find(|&note| {
            answer(&mut desk.bench, note)
                .is_some_and(|out| out.velocity.abs_diff(note.velocity) > 40)
        })
        .unwrap();
    desk.bench.notes = vec![note];
    desk.rest();
    let grip = |desk: &mut Desk<'_>| desk.cx.debug_bounds("human-velocity").unwrap().center();
    let field = |desk: &Desk<'_>| {
        desk.with_shown(|_, shown| (shown.scale(VELOCITY_SCALE), Field::shown(shown).x(0.)))
    };
    let (before, hand) = (field(&desk), grip(&mut desk));
    desk.cx
        .simulate_mouse_down(hand, MouseButton::Left, Modifiers::none());
    desk.bench.play_to(1.);
    desk.panels.update(desk.cx, |panels, cx| {
        let news = News {
            heard: &heard,
            ..desk.bench.news()
        };
        panels.hear(7, &news, cx);
    });
    desk.paint();
    assert_eq!(desk.own(|own| own.throws(State::Playing).len()), 1);
    assert_eq!(field(&desk), before);
    assert_eq!(grip(&mut desk), hand);
    desk.cx
        .simulate_mouse_up(hand, MouseButton::Left, Modifiers::none());
    desk.rest();
    assert!(field(&desk).0 > 40.);
}

#[gpui::test]
fn the_longest_played_readout_fits_in_both_languages(cx: &mut TestAppContext) {
    const TEST: &str = concat!(
        "effect_panel::family::randomizer::tests::",
        "the_longest_played_readout_fits_in_both_languages",
    );
    if !crate::ui_tests::automation::in_each_language(TEST, &["en", "zh-Hans"]) {
        return;
    }
    let desk = open(cx);
    let last = Throw {
        key: 60,
        input: 127,
        out: Some(Out {
            key: 60,
            velocity: 1,
            delay: LATEST,
        }),
        pass: false,
        tick: 0,
    };
    let (delay, velocity) = pictures::last_numbers(last, 20.).unwrap();
    assert_eq!(delay, "+3750 ms");
    assert_eq!(velocity, "−126");
    desk.cx.update(|window, _| {
        let width = |text: &str, points| {
            let run = gpui::TextRun {
                len: text.len(),
                font: gpui::Font {
                    weight: gpui::FontWeight::SEMIBOLD,
                    ..crate::widgets::font()
                },
                color: theme::text(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(text.to_owned().into(), px(points), &[run], None)
                .width
        };
        let label = t!("Velocity");
        let needed = width(&delay, 18.) + width(label, 11.) + width(&velocity, 18.) + px(16.);
        let room = px(LAYOUT.stage_end().2);
        assert!(needed * 1.05 <= room, "{label}: {needed} of {room}");
    });
}

#[gpui::test]
fn the_die_is_one_step_and_another_number(cx: &mut TestAppContext) {
    let desk = open(cx);
    let mut events = desk.cx.events(&desk.panels);
    let mut seed = desk.bench.values[&SEED];
    for _ in 0..3 {
        crate::effect_panel::tests::click(desk.cx, "die-3053");
        let PanelEvent::Turn {
            slot: 7,
            knobs,
            finished: true,
        } = events.try_recv().unwrap()
        else {
            panic!("one finished turn");
        };
        let [(SEED, thrown)] = knobs[..] else {
            panic!("the seed alone: {knobs:?}");
        };
        assert_ne!(thrown, seed);
        assert!((0. ..=65535.).contains(&thrown) && thrown.fract() == 0.);
        assert!(events.try_recv().is_err());
        seed = thrown;
    }
}

#[gpui::test]
fn a_time_of_the_song_is_typed_as_it_is_said(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.bench.bpm = 60.;
    desk.hear();
    let mut events = desk.cx.events(&desk.panels);
    let cx = desk.cx;
    for (text, ticks) in [("500", 480.), ("250 ms", 240.), ("960 ticks", 960.)] {
        crate::effect_panel::tests::double(cx, "knob-3052");
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
        let PanelEvent::Turn { knobs, .. } = events.try_recv().unwrap() else {
            panic!("a turn");
        };
        assert_eq!(knobs, [(DELAY, ticks)], "{text}");
    }
}
