//! The repeater's numbers, the picture of its notes and the player it follows.

use super::*;
use family::{homes, homes::Look};
use gpui::{Modifiers, MouseButton, Pixels, TestAppContext};
use midi::bench::{Bench, held, jumping};
use moss_project_model::{Performance, UndoScope};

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
const LOOKS: [Look; 6] = [
    FRESH,
    Look {
        values: &[(INTERVAL, 3.), (REPEATS, 4.), (RATIO, 70.), (STEP, 0.)],
        ..FRESH
    },
    Look {
        values: &[(PITCH, 12.)],
        ..FRESH
    },
    Look {
        values: &[(CHANCE, 50.)],
        ..FRESH
    },
    Look {
        values: &[(RATIO, 40.), (REPEATS, 16.)],
        ..FRESH
    },
    Look {
        values: &[(LOW, 90.), (HIGH, 20.)],
        ..FRESH
    },
];

type Desk<'a> = midi::desk::Desk<'a, Repeater>;
type Hands<'a> = midi::desk::Hands<'a, Repeater>;
const GRIPS: [(u16, &str); 4] = [
    (INTERVAL, "interval"),
    (RATIO, "velocity-ratio"),
    (REPEATS, "repeats"),
    (PITCH, "pitch"),
];

fn open(cx: &mut TestAppContext) -> Desk<'_> {
    Desk::open(cx, (EFFECT, &REPEATER), &[])
}

#[gpui::test]
fn every_number_of_the_repeater_has_one_place(cx: &mut TestAppContext) {
    const TEST: &str = concat!(
        "effect_panel::family::note_repeater::tests::",
        "every_number_of_the_repeater_has_one_place",
    );
    assert_eq!(DEVICE.parameters().len(), 10);
    homes::every_number_has_one_home(TEST, DEVICE, &REPEATER, &LOOKS, cx);
}

#[gpui::test]
fn nothing_of_the_repeater_vanishes_without_retina(cx: &mut TestAppContext) {
    homes::nothing_vanishes_without_retina(DEVICE, &REPEATER, &LOOKS, cx);
    let mut desk = open(cx);
    let defaults = desk.bench.values.clone();
    for look in LOOKS {
        desk.bench.values.clone_from(&defaults);
        desk.set(look.values);
        desk.rest();
        stage_controls(&mut desk);
        desk.with_shown(|own, shown| {
            for picture in own.pictures(shown, LAYOUT).into_iter().take(3) {
                let shapes = drawing::made_for(1., || (picture.draw)(live::bounds(picture.at)));
                assert!(!shapes.is_empty());
                for shape in shapes {
                    let places = drawing::places(&shape);
                    let axes: [fn(&Pos) -> Pixels; 2] = [|p| p.x, |p| p.y];
                    for axis in axes {
                        let edges = places.iter().map(axis);
                        let width = edges.clone().max().unwrap() - edges.min().unwrap();
                        assert!(width >= px(0.999), "{:?}", picture.at);
                    }
                }
            }
        });
    }
}

fn stage_controls(desk: &mut Desk<'_>) {
    let stage = live::bounds(LAYOUT.stage());
    let (inside, origin) = desk.cx.read(|cx| {
        let panel = desk.panel.read(cx);
        let own = panel.own::<Repeater>(cx);
        let origin = desk.panels.read(cx).get(7).unwrap().origin.unwrap();
        (own.row(State::Example).inside, origin)
    });
    let pitched = desk.own(|own| own.pitched);
    let room_at_rest = desk.with_shown(|own, shown| {
        let plot = own.plot(&own.example, shown.scale("beats"));
        plot.x(own.example.at[0]) - plot.x(0) >= 88. && inside && !pitched
    });
    for (id, grip) in GRIPS {
        let tag = desk
            .cx
            .read(|cx| format!("tag-{}", desk.panel.read(cx).parameters.read(cx).name(id)));
        let grip = desk.cx.debug_bounds(grip);
        assert_eq!(grip.is_some(), inside && (id != PITCH || pitched));
        let tag = desk.cx.debug_bounds(tag.leak());
        assert_eq!(
            tag.is_some(),
            room_at_rest && [RATIO, REPEATS].contains(&id)
        );
        for bounds in grip.into_iter().chain(tag) {
            let at = bounds - origin;
            assert!(
                stage.contains(&at.origin) && stage.contains(&at.bottom_right()),
                "{id}"
            );
            assert!(at.size.width >= px(1.) && at.size.height >= px(1.), "{id}");
        }
    }
}

#[gpui::test]
fn the_list_of_interval_begins_with_the_shortest_and_stores_the_old_number(
    cx: &mut TestAppContext,
) {
    let mut hands = midi::desk::Hands::<Repeater>::open(cx, (EFFECT, &REPEATER), |_, _| {});
    let knob = hands.cx.debug_bounds("knob-3041").unwrap().center();
    hands.down(knob, Modifiers::none());
    hands.up(knob);
    let first = hands.cx.debug_bounds("option-0").unwrap().center();
    assert!(hands.cx.debug_bounds("option-11").unwrap().top() > first.y);
    hands.down(first, Modifiers::none());
    hands.up(first);
    let value = |hands: &midi::desk::Hands<'_, Repeater>| {
        hands.cx.read(|cx| {
            let params = hands.panel.read(cx).parameters.read(cx);
            (params.value(INTERVAL), params.says(INTERVAL))
        })
    };
    assert_eq!(value(&hands), (11., t!("1/32 T").into()));
    let in_song = |hands: &midi::desk::Hands<'_, Repeater>| {
        hands.desk.rig.project().slot(hands.slot).unwrap().knobs[&INTERVAL]
    };
    assert_eq!(in_song(&hands), 11.);
    hands.cx.update(|w, cx| {
        let params = hands.panel.read(cx).parameters.clone();
        params.update(cx, |params, cx| {
            params.give_keys(INTERVAL, w, cx);
            assert!(params.key(&family::tests::key("up"), w, cx));
        });
    });
    hands.settle();
    assert_eq!(value(&hands), (10., t!("1/32").into()));
    assert_eq!(in_song(&hands), 10.);
    let spoken = homes::said(hands.cx);
    assert!(spoken.contains(&format!("{:?}", t!("1/32"))), "{spoken}");
}

fn played(row: &Row) -> Vec<(Ticks, Ticks, u8, u8)> {
    row.echoes
        .iter()
        .filter(|echo| echo.sounds)
        .map(|echo| (echo.start, echo.end, echo.key as u8, echo.velocity))
        .collect()
}

fn notes(notes: Vec<PlayNote>) -> Vec<(Ticks, Ticks, u8, u8)> {
    let mut notes: Vec<_> = notes
        .into_iter()
        .map(|note| (note.start, note.end, note.key, note.velocity))
        .collect();
    notes.sort_unstable();
    notes
}

#[gpui::test]
fn the_row_is_what_the_player_plays(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    let defaults = desk.bench.values.clone();
    let presets = DEVICE
        .presets()
        .iter()
        .map(|preset| (preset.name.as_ref(), preset.to_sound().unwrap().knobs));
    let settings: [(&str, &[(u16, f64)]); 8] = [
        ("fresh", &[]),
        ("chance zero", &[(CHANCE, 0.)]),
        ("luck", &[(CHANCE, 50.), (SEED, 42.), (REPEATS, 16.)]),
        (
            "too close",
            &[(INTERVAL, 11.), (SPACING, 50.), (REPEATS, 16.)],
        ),
        ("silent", &[(RATIO, 40.), (STEP, 0.), (REPEATS, 16.)]),
        ("only the step", &[(RATIO, 0.), (STEP, 18.)]),
        ("outside MIDI", &[(PITCH, -24.), (REPEATS, 16.)]),
        ("crossed keys", &[(LOW, 90.), (HIGH, 20.)]),
    ];
    let settings = settings.map(|(name, values)| (name, values.iter().copied().collect()));
    for (name, knobs) in presets.chain(settings) {
        desk.bench.values.clone_from(&defaults);
        desk.bench.values.extend(knobs);
        desk.hear();
        let (strike, expected) = desk.own(|own| {
            let row = own.row(State::Example);
            (row.strike, played(row))
        });
        desk.bench.notes = vec![strike];
        assert_eq!(expected, notes(desk.bench.sounds()), "{name}");
    }
}

#[gpui::test]
fn the_second_repeater_has_the_luck_it_has_in_the_rack(cx: &mut TestAppContext) {
    let hands = midi::desk::Hands::<Repeater>::open(cx, (EFFECT, &REPEATER), |song, slot| {
        let track = song.track;
        let first = song.rig.insert_midi_effect(track, EFFECT, Some(0)).unwrap();
        song.rig.turn_knobs(first, &[(CHANCE, Some(0.))]).unwrap();
        song.rig
            .turn_knobs(slot, &[(CHANCE, Some(50.)), (REPEATS, Some(16.))])
            .unwrap();
    });
    hands.with_shown(|own, shown| {
        let row = own.row(State::Example);
        let music = Performance {
            notes: vec![row.strike],
            ..Performance::default()
        };
        let rack = hands
            .desk
            .rig
            .project()
            .midi_chain(hands.desk.track)
            .unwrap();
        let until = row.release() + BEAT;
        assert_eq!(played(row), notes(rack.score(&music, [until]).notes()));
        let alone = MidiChain::alone(EFFECT, shown.heard);
        let strike = row.strike;
        let row_alone = Row::new(
            &alone,
            shown.heard,
            strike.key,
            strike.velocity,
            strike.start,
            |_| strike.end - strike.start,
        );
        assert_ne!(played(row), played(&row_alone));
    });
}

#[gpui::test]
fn a_row_that_ends_early_says_why(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(REPEATS, 16.), (RATIO, 40.), (STEP, 0.)]);
    desk.rest();
    assert_eq!(
        desk.own(|own| own.row(State::Example).end),
        Some(EchoEnd::Silent)
    );
    tag_clears_the_bars(&mut desk, t!("Silent"));

    desk.set(&[(INTERVAL, 11.), (SPACING, 50.), (RATIO, 100.)]);
    desk.rest();
    assert_eq!(
        desk.own(|own| own.row(State::Example).end),
        Some(EchoEnd::TooClose)
    );
    tag_clears_the_bars(&mut desk, t!("Too Close"));

    desk.set(&[(LOW, 90.), (HIGH, 20.)]);
    tag_clears_the_bars(&mut desk, t!("Pass Through"));
    assert_eq!(desk.own(|own| own.row(State::Example).echoes.len()), 1);
}

fn tag_clears_the_bars(desk: &mut Desk<'_>, why: &str) {
    let origin = desk
        .cx
        .read(|cx| desk.panels.read(cx).get(7).unwrap().origin.unwrap());
    let selector: &'static str = format!("tag-{why}").leak();
    let tag = desk.cx.debug_bounds(selector).unwrap() - origin;
    desk.with_shown(|own, shown| {
        let row = own.row(State::Example);
        let plot = pictures::Plot::new(row, shown.scale("beats"), own.meter, own.pitched);
        assert!(
            plot.bars(row)
                .all(|(_, frame)| !tag.intersects(&live::bounds(frame)))
        );
    });
}

#[gpui::test]
fn an_echo_without_luck_is_an_outline(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(CHANCE, 0.), (PITCH, 24.)]);
    desk.rest();
    desk.with_shown(|own, shown| {
        let row = own.row(State::Example);
        assert_eq!(row.count, 0);
        let [strike, first, second, outside] = row.echoes.as_slice() else {
            panic!("a strike and three echoes");
        };
        assert_eq!(
            row.cells()[..4],
            [Cell::LeftOut, Cell::LeftOut, Cell::LeftOut, Cell::Empty]
        );
        assert!(outside.key > 127);
        assert!(strike.sounds && !first.sounds && !second.sounds);
        assert_eq!(first.end - first.start, row.strike.end - row.strike.start);
        let plot = pictures::Plot::new(row, shown.scale("beats"), own.meter, true);
        let bars: Vec<_> = plot.bars(row).collect();
        assert_eq!(bars.len(), 3);
        let at = pictures::PLOT;
        let sheet = midi::Sheet::new(live::bounds(at), at, pictures::RIGHT);
        let outline = drawing::made_for(1., || {
            pictures::column(sheet, bars[1].1, *first, 3, true, false)
        });
        assert_eq!(outline.len(), 4);
    });
}

#[gpui::test]
fn all_numbers_at_both_ends_stay_in_the_stage(cx: &mut TestAppContext) {
    const TEST: &str = concat!(
        "effect_panel::family::note_repeater::tests::",
        "all_numbers_at_both_ends_stay_in_the_stage",
    );
    if !crate::ui_tests::automation::in_each_language(TEST, &["en", "zh-Hans"]) {
        return;
    }
    let mut desk = open(cx);
    let usual = desk.bench.values.clone();
    let limits = |high| {
        EFFECT
            .knobs()
            .iter()
            .map(|knob| {
                let end = if high { knob.max } else { knob.min };
                (knob.id, f64::from(end))
            })
            .collect::<Vec<_>>()
    };
    for settings in [
        limits(false),
        limits(true),
        vec![(REPEATS, 16.), (INTERVAL, 0.), (SPACING, 150.)],
        vec![(REPEATS, 16.), (PITCH, 24.)],
        vec![(REPEATS, 16.), (PITCH, -24.)],
        vec![(INTERVAL, 3.), (REPEATS, 4.), (RATIO, 70.), (STEP, 0.)],
    ] {
        desk.bench.values.clone_from(&usual);
        desk.set(&settings);
        desk.rest();
        stage_controls(&mut desk);
        let (echoes, beats) = desk.with_shown(|own, shown| {
            let stage = live::bounds(LAYOUT.stage());
            for (frame, _) in own.words(shown, LAYOUT) {
                let word = live::bounds(frame);
                assert!(stage.contains(&word.origin) && stage.contains(&word.bottom_right()));
            }
            let plot = &own.pictures(shown, LAYOUT)[0];
            for shape in drawing::made_for(1., || (plot.draw)(live::bounds(plot.at))) {
                assert!(
                    drawing::places(&shape).iter().all(|p| stage.contains(p)),
                    "{settings:?}"
                );
            }
            let row = own.row(State::Example);
            assert!(
                ((row.release() - row.strike.start) as f32)
                    < 0.96 * shown.scale("beats") * BEAT as f32
            );
            (
                pictures::echo_words(row),
                pictures::beat_words(row, own.meter),
            )
        });
        desk.cx.update(|window, _| {
            let width = |text: &str, points: f32| {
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
            let needed = width(&echoes, 18.) + px(8.) + width(&beats, 11.);
            // The letters of a test are all as wide as an "m", so the real ones have room to spare.
            let room = px(LAYOUT.stage_end().2);
            assert!(needed <= room, "{echoes}, {beats}: {needed} of {room}");
        });
    }
}

#[gpui::test]
fn the_window_says_why_a_knob_is_quiet(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    let usual = desk.bench.values.clone();
    type Case<'a> = (&'a [(u16, f64)], &'a [u16], Option<&'a str>);
    let cases: &[Case<'_>] = &[
        (&[], &[SEED], Some(t!("Works when Chance is below 100 %"))),
        (&[(CHANCE, 40.)], &[], None),
        (
            &[(REPEATS, 1.), (CHANCE, 50.)],
            &[SPACING],
            Some(t!("Works with more than one repeat")),
        ),
        (
            &[(CHANCE, 0.)],
            &[REPEATS, INTERVAL, STEP, PITCH, RATIO, SPACING, SEED],
            Some(t!("Works when Chance is above 0 %")),
        ),
        (
            &[(LOW, 90.), (HIGH, 20.)],
            &[REPEATS, INTERVAL, STEP, PITCH, RATIO, SPACING, CHANCE, SEED],
            Some(t!("The key range is empty")),
        ),
    ];
    for &(setting, quiet, why) in cases {
        desk.bench.values.clone_from(&usual);
        desk.set(setting);
        let said = desk.cx.read(|cx| {
            let params = desk.panel.read(cx).parameters.read(cx);
            EFFECT
                .knobs()
                .iter()
                .filter_map(|knob| params.note(knob.id)?.quiet.map(|why| (knob.id, why)))
                .collect::<BTreeMap<_, _>>()
        });
        assert_eq!(
            said.keys().copied().collect::<Vec<_>>(),
            quiet,
            "{setting:?}"
        );
        for id in quiet {
            let knob = EFFECT.knobs().iter().find(|knob| knob.id == *id).unwrap();
            assert_eq!(Some(said[id]), why, "{id}");
            let mut bench = Bench::new(EFFECT, setting);
            bench.notes = [1, 64, 108, 127]
                .into_iter()
                .enumerate()
                .map(|(i, velocity)| {
                    let beat = 32. * i as f64;
                    PlayNote {
                        velocity,
                        ..midi::bench::held(60, beat, beat + 0.5)
                    }
                })
                .collect();
            let sounds = [knob.min, knob.max].map(|end| {
                bench.values.insert(*id, f64::from(end));
                notes(bench.sounds())
            });
            assert_eq!(sounds[0], sounds[1], "{id}: {}", said[id]);
        }
    }
}

#[gpui::test]
fn at_rest_it_draws_nothing(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    let before = desk.made();
    desk.set(&[(RATIO, 72.)]);
    let after = desk.made();
    assert_eq!(after[0], before[0] + 1);
    assert_eq!(after[1..], before[1..]);
    for _ in 0..10 {
        desk.hear();
        assert_eq!(desk.made(), after);
    }

    let mut own = Repeater::default();
    own.hear(&desk.bench.news(), Open::default());
    desk.bench.values.insert(RATIO, 65.);
    assert!(own.hear(&desk.bench.news(), Open::default()).pictures);
    let echoes = own.row(State::Example).echoes.as_ptr();
    for _ in 0..10 {
        assert_eq!(
            own.hear(&desk.bench.news(), Open::default()),
            Wants::default()
        );
        assert_eq!(own.row(State::Example).echoes.as_ptr(), echoes);
    }

    desk.bench.notes = vec![held(64, 0.5, 0.75)];
    desk.play_to(1.);
    desk.bench.stop();
    desk.hear();
    desk.rest();
    assert_eq!(desk.own(|own| own.state(true)), State::LastPlayed);
    let after = desk.made();
    let row = desk.own(|own| own.row(State::LastPlayed).echoes.as_ptr());
    for _ in 0..10 {
        desk.hear();
        assert_eq!(desk.made(), after);
        assert_eq!(
            desk.own(|own| own.row(State::LastPlayed).echoes.as_ptr()),
            row
        );
    }
}

fn hands<'a>(cx: &'a mut TestAppContext, settings: &[(u16, f64)]) -> Hands<'a> {
    Hands::open(cx, (EFFECT, &REPEATER), |song, slot| {
        let turns: Vec<_> = settings
            .iter()
            .map(|&(id, value)| (id, Some(value)))
            .collect();
        song.rig.turn_knobs(slot, &turns).unwrap();
    })
}

fn in_song(hands: &Hands<'_>, id: u16) -> f64 {
    hands.desk.rig.project().slot(hands.slot).unwrap().knobs[&id]
}

fn set_in_song(hands: &mut Hands<'_>, id: u16, value: f64) {
    hands
        .desk
        .rig
        .turn_knobs(hands.slot, &[(id, Some(value))])
        .unwrap();
    hands.settle();
    for _ in 0..3 {
        hands
            .cx
            .executor()
            .advance_clock(std::time::Duration::from_secs(1));
        hands.cx.update(|w, cx| w.simulate_next_frame(cx));
        hands.settle();
    }
}

fn pull_to(hands: &mut Hands<'_>, grip: &'static str, dx: f32, dy: f32) {
    let from = hands.cx.debug_bounds(grip).unwrap().center();
    let to = from + point(px(dx), px(dy));
    hands.down(from, Modifiers::none());
    hands.move_to(to);
    hands.up(to);
}

#[gpui::test]
fn each_repeat_can_be_pulled_to(cx: &mut TestAppContext) {
    for (interval, spacing) in [(4., 100.), (11., 50.)] {
        let mut hands = hands(
            cx,
            &[
                (INTERVAL, interval),
                (SPACING, spacing),
                (STEP, 0.),
                (REPEATS, 16.),
            ],
        );
        let places =
            hands.with_shown(|own, shown| echo_row(shown.heard, own.example.strike.velocity).at);
        let mut reached = Vec::new();
        for (n, tick) in places.into_iter().enumerate() {
            if n > 0 && tick == places[n - 1] {
                continue;
            }
            set_in_song(&mut hands, REPEATS, if n == 15 { 15. } else { 16. });
            let dx = hands.with_shown(|own, shown| {
                let row = &own.example;
                let plot = own.plot(row, shown.scale("beats"));
                let edge = plot.x(row.offset() + row.length());
                assert!(plot.x(places[15] + row.length()) < pictures::RIGHT);
                // Stay just to the left of a shared end, inside this repeat's nearest place.
                let end = plot.x(tick + row.length());
                let spare = if n == 0 {
                    0.
                } else {
                    (end - plot.x(places[n - 1] + row.length())) * 0.25
                };
                end - spare - edge
            });
            let scale = |hands: &Hands<'_>| hands.with_shown(|_, shown| shown.scale("beats"));
            let before = scale(&hands);
            let from = hands.cx.debug_bounds("repeats").unwrap().center();
            let to = from + point(px(dx), px(0.));
            hands.down(from, Modifiers::none());
            hands.move_to(to);
            assert_eq!(scale(&hands), before);
            hands.up(to);
            assert_eq!(
                in_song(&hands, REPEATS),
                (n + 1) as f64,
                "{interval} at {tick}"
            );
            reached.push(n);
        }
        assert_eq!(reached.len(), if interval == 4. { 16 } else { 11 });
        if spacing == 50. {
            pull_to(&mut hands, "repeats", 100., 0.);
            assert_eq!(in_song(&hands, REPEATS), 16.);
        }
    }
}

#[gpui::test]
fn a_silent_row_keeps_repeats_until_the_second_echo_end(cx: &mut TestAppContext) {
    let mut hands = hands(
        cx,
        &[(INTERVAL, 7.), (REPEATS, 16.), (RATIO, 0.), (STEP, 0.)],
    );
    let second = hands.with_shown(|own, shown| {
        let row = &own.example;
        assert_eq!(row.last(), 0);
        let plot = own.plot(row, shown.scale("beats"));
        plot.x(row.at[1] + row.length()) - plot.x(row.length())
    });
    for dx in [-1., second - 1.] {
        pull_to(&mut hands, "repeats", dx, 0.);
        assert_eq!(in_song(&hands, REPEATS), 16.);
    }
    pull_to(&mut hands, "repeats", second + 1., 0.);
    assert_eq!(in_song(&hands, REPEATS), 2.);
}

#[gpui::test]
fn the_ratio_follows_the_head_of_the_first_echo(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(RATIO, 70.), (STEP, 0.)]);
    for (ratio, step, wanted) in [(70., 0., 90), (70., -15., 45), (0., -15., 55)] {
        set_in_song(&mut hands, STEP, step);
        set_in_song(&mut hands, RATIO, ratio);
        let (strike, dy) = hands.with_shown(|own, shown| {
            let row = &own.example;
            let plot = own.plot(row, shown.scale("beats"));
            let head = pictures::guides(row, plot, shown.heard)[1].1;
            (row.strike, plot.y(wanted) - head)
        });
        pull_to(&mut hands, "velocity-ratio", 0., dy);
        let mut bench = Bench::new(EFFECT, &[(RATIO, in_song(&hands, RATIO)), (STEP, step)]);
        bench.notes = vec![strike];
        let first = bench.sounds()[1];
        assert!(
            first.velocity.abs_diff(wanted) <= 1,
            "from {ratio}, step {step}: {first:?}"
        );
    }
}

#[gpui::test]
fn the_interval_jumps_to_the_nearest_note_value(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(INTERVAL, 0.), (REPEATS, 16.)]);
    for n in 0..12 {
        set_in_song(&mut hands, INTERVAL, if n == 0 { 1. } else { 0. });
        let dx = hands.with_shown(|own, shown| {
            let row = &own.example;
            let plot = own.plot(row, shown.scale("beats"));
            let mut values = shown.heard.clone();
            values.insert(INTERVAL, f64::from(n));
            let gap = echo_row(&values, row.strike.velocity).at[0];
            plot.x(gap) - plot.x(row.at[0])
        });
        pull_to(&mut hands, "interval", dx, 0.);
        assert_eq!(in_song(&hands, INTERVAL), f64::from(n));
    }
    set_in_song(&mut hands, INTERVAL, 0.);
    let from = hands.cx.debug_bounds("interval").unwrap().center();
    hands.down(from, Modifiers::none());
    hands.move_to(from + point(px(2.), px(0.)));
    let at = hands.cx.debug_bounds("interval").unwrap().center();
    assert!((at.x - from.x - px(2.)).abs() < px(1.));
    hands.up(at);
    assert_eq!(in_song(&hands, INTERVAL), 0.);
}

#[gpui::test]
fn the_staircase_stays_until_the_hand_lets_go(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(PITCH, 12.), (REPEATS, 4.), (STEP, 0.)]);
    let from = hands.cx.debug_bounds("pitch").unwrap().center();
    let zero = from + point(px(0.), px(19. * 12. / 48.));
    hands.down(from, Modifiers::none());
    hands.move_to(zero);
    assert_eq!(hands.with_shown(|_, shown| number(shown.heard, PITCH)), 0);
    assert!(hands.cx.debug_bounds("pitch").is_some());
    assert_eq!(
        hands.with_shown(|own, shown| own.plot(&own.example, shown.scale("beats")).top),
        145.
    );

    // On the other side of zero, the scale is still the one at the press.
    let below = zero + point(px(0.), px(19. * 6. / 48.));
    hands.move_to(below);
    assert_eq!(hands.with_shown(|_, shown| number(shown.heard, PITCH)), -6);
    hands.move_to(zero);
    hands.up(zero);
    assert_eq!(in_song(&hands, PITCH), 0.);
    assert!(hands.cx.debug_bounds("pitch").is_none());
    assert_eq!(
        hands.with_shown(|own, shown| own.plot(&own.example, shown.scale("beats")).top),
        92.
    );
}

#[gpui::test]
fn one_point_on_the_pitch_is_a_few_semitones(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(STEP, 0.), (RATIO, 100.)]);
    for (repeats, pitch) in [(16., 24.), (16., 12.), (8., 12.), (8., -12.)] {
        set_in_song(&mut hands, REPEATS, repeats);
        set_in_song(&mut hands, PITCH, pitch);
        pull_to(&mut hands, "pitch", 0., f32::signum(pitch as f32));
        let pulled = in_song(&hands, PITCH);
        assert!(
            pulled != pitch && (pulled - pitch).abs() <= 3.,
            "{repeats} repeats, from {pitch} to {pulled}"
        );
    }
}

#[gpui::test]
fn an_echo_lights_up_when_its_time_has_come(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    let strike = held(60, 0.5, 0.775);
    desk.bench.notes = vec![strike];
    desk.set(&[(CHANCE, 50.), (REPEATS, 4.), (STEP, 0.)]);
    let seed = (1..=64)
        .find(|&seed| {
            desk.bench.values.insert(SEED, f64::from(seed));
            let sounds = desk.bench.sounds();
            let at = |offset| {
                sounds
                    .iter()
                    .any(|note| note.start == strike.start + offset)
            };
            at(BEAT / 2) && !at(BEAT) && at(3 * BEAT / 2)
        })
        .unwrap();
    desk.set(&[(SEED, f64::from(seed))]);
    let sounds = desk.bench.sounds();
    let first = sounds[1];
    let play = |desk: &mut Desk<'_>, tick| desk.play_to(tick as f64 / BEAT as f64);
    let lit =
        |desk: &Desk<'_>| desk.with_shown(|own, shown| own.pictures(shown, LAYOUT)[3].of.len());
    let rail = desk.made();
    play(&mut desk, first.start - 1);
    assert_eq!(lit(&desk), 0);
    let before = desk.made();
    assert!(before[0] > rail[0]);
    play(&mut desk, first.start);
    assert_eq!(lit(&desk), 4);
    let active = desk.made();
    // Only the echo and its key light up.
    assert_eq!([active[0], active[2]], [before[0], before[2]]);
    assert_eq!(active[1], before[1] + 1);
    assert_eq!(active[3], before[3] + 1);
    desk.with_shown(|own, shown| {
        let picture = &own.pictures(shown, LAYOUT)[3];
        let bars = drawing::made_for(1., || (picture.draw)(live::bounds(picture.at)));
        assert_eq!(bars.len(), 1);
        assert!(
            drawing::places(&bars[0])
                .iter()
                .all(|p| live::bounds(LAYOUT.stage()).contains(p))
        );
    });
    let power = |desk: &mut Desk<'_>, bypassed| {
        let mut data = desk.cx.read(|cx| desk.panel.read(cx).data.clone());
        data.bypassed = bypassed;
        desk.panels
            .update(desk.cx, |panels, cx| panels.answered(data, cx));
        desk.paint();
    };
    power(&mut desk, true);
    assert_eq!(lit(&desk), 0);
    assert_eq!(
        desk.with_shown(|own, shown| own.state(shown.is_on)),
        State::Example
    );
    power(&mut desk, false);
    assert_eq!(lit(&desk), 4);

    play(&mut desk, first.end);
    assert_eq!(lit(&desk), 0);
    play(&mut desk, strike.start + BEAT);
    assert_eq!(lit(&desk), 0);
}

#[gpui::test]
fn the_row_of_a_strike_is_what_the_player_plays(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(CHANCE, 50.), (REPEATS, 16.), (STEP, 0.), (SEED, 42.)]);
    let strike = PlayNote {
        velocity: 64,
        end: 61 * BEAT / 40,
        ..held(64, 1.25, 2.)
    };
    desk.bench.notes = vec![strike];
    desk.play_to(1.25);
    for settings in [&[][..], &[(RATIO, 60.), (PITCH, 2.)][..]] {
        desk.set(settings);
        assert_eq!(desk.own(|own| own.row(State::Playing).strike), strike);
        assert_eq!(
            desk.own(|own| played(own.row(State::Playing))),
            notes(desk.bench.sounds()),
        );
    }

    desk.set(&[(HIGH, 60.)]);
    assert_eq!(
        desk.own(|own| own.row(State::Playing).notice().unwrap().0),
        t!("Pass Through")
    );
    assert!(desk.cx.debug_bounds("interval").is_none());
    assert_eq!(
        desk.own(|own| played(own.row(State::Playing))),
        notes(vec![strike])
    );
}

#[test]
fn a_note_outside_the_range_leaves_the_row_of_one_inside() {
    for later in [0., 0.25] {
        let mut bench = Bench::new(EFFECT, &[(HIGH, 60.)]);
        bench.notes = vec![
            held(76, 0., 0.2),
            held(48, 1., 1.2),
            held(76, 1. + later, 3.),
        ];
        let mut own = Repeater::default();
        let mut hear = |bench: &mut Bench, beat| {
            bench.play_to(beat);
            own.hear(&bench.news(), Open::default());
            let state = own.state(true);
            let row = own.row(state);
            (state, row.strike.key, row.inside, own.lit(true))
        };
        hear(&mut bench, -1.);
        assert_eq!(hear(&mut bench, 0.), (State::Playing, 76, false, 0));
        assert_eq!(hear(&mut bench, 1.), (State::Playing, 48, true, 0));
        // Between the echoes, only the note outside sounds.
        assert_eq!(hear(&mut bench, 1.4), (State::LastPlayed, 48, true, 0));
        assert_eq!(hear(&mut bench, 1.5), (State::Playing, 48, true, 1 << 1));
    }
}

#[gpui::test]
fn one_pull_is_one_step_to_undo_and_escape_none(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(RATIO, 70.), (STEP, 0.)]);
    let history = hands.history();
    let from = hands.cx.debug_bounds("velocity-ratio").unwrap().center();
    let to = from - point(px(0.), px(20.));
    hands.down(from, Modifiers::none());
    hands.move_to(from - point(px(0.), px(10.)));
    hands.move_to(to);
    hands.up(to);
    assert!(in_song(&hands, RATIO) > 70.);
    assert_eq!(hands.history(), history + 1);
    hands.undo(UndoScope::Everything);
    assert_eq!(in_song(&hands, RATIO), 70.);

    let history = hands.history();
    let from = hands.cx.debug_bounds("velocity-ratio").unwrap().center();
    let to = from - point(px(0.), px(20.));
    hands.down(from, Modifiers::none());
    hands.move_to(to);
    assert!(hands.with_shown(|_, shown| number(shown.values, RATIO)) > 70);
    let panels = hands.desk.effects.panels.clone();
    panels.update(hands.cx, |panels, cx| assert!(panels.escape(cx)));
    hands.settle();
    hands.up(to);
    assert_eq!(hands.with_shown(|_, shown| number(shown.values, RATIO)), 70);
    assert_eq!(in_song(&hands, RATIO), 70.);
    assert_eq!(hands.history(), history);
}

#[gpui::test]
fn the_measures_show_only_while_spacing_is_held(cx: &mut TestAppContext) {
    let mut hands = hands(
        cx,
        &[(INTERVAL, 3.), (SPACING, 110.), (REPEATS, 4.), (STEP, 0.)],
    );
    let spacings = |hands: &mut Hands<'_>| {
        ["repeater-measure-0", "repeater-measure-1"].map(|id| hands.cx.debug_bounds(id))
    };
    assert_eq!(spacings(&mut hands), [None; 2]);
    let knob = hands.cx.debug_bounds("knob-4353").unwrap().center();
    hands.down(knob, Modifiers::none());
    let [Some(first), Some(second)] = spacings(&mut hands) else {
        panic!("two gaps have room for their times");
    };
    assert!(!first.intersects(&second));
    hands.up(knob);
    assert_eq!(spacings(&mut hands), [None; 2]);

    // Also of echoes that are silent.
    set_in_song(&mut hands, RATIO, 0.);
    hands.down(knob, Modifiers::none());
    // The axis ends before the third one.
    assert!(spacings(&mut hands)[0].is_some());
    hands.up(knob);

    let grip = hands.cx.debug_bounds("repeats").unwrap().center();
    hands.down(grip, Modifiers::none());
    assert_eq!(spacings(&mut hands), [None; 2]);
    hands.up(grip);
}

#[gpui::test]
fn in_other_meters_an_echo_stands_at_its_part_of_the_beat(cx: &mut TestAppContext) {
    for (meter, beats, mark, says) in [
        ((2, 2), 2., 1, "0.25 beats"),
        ((3, 1), 4., 0, "0.13 beats"),
        ((6, 8), 1., 1, "1 beat"),
    ] {
        let meter = TimeSignature::new(meter.0, meter.1).unwrap();
        let mut hands = Hands::open(cx, (EFFECT, &REPEATER), |song, slot| {
            song.rig.edit(|e| e.set_signature(0, Some(meter))).unwrap();
            song.rig.turn_knobs(slot, &[(REPEATS, Some(1.))]).unwrap();
        });
        set_in_song(&mut hands, INTERVAL, 4.);
        hands.with_shown(|own, shown| {
            let row = own.row(State::Example);
            assert_eq!(shown.scale("beats"), beats, "{meter:?}");
            assert_eq!(pictures::beat_words(row, own.meter), says);
            let plot = own.plot(row, shown.scale("beats"));
            let echo = plot.x(row.at[0]);
            let words = pictures::axis_words(row, plot, own.meter, State::Example);
            let axis: Vec<_> = (words.iter().map(|(at, _)| at.0))
                .filter(|x| *x >= plot.x(0))
                .collect();
            if mark != 0 {
                assert_eq!(axis[mark], echo, "{meter:?}");
            }
        });
    }
}

#[gpui::test]
fn the_spacing_measures_use_the_tempo_of_the_song(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.bench.bpm = 60.;
    desk.set(&[(INTERVAL, 1.), (REPEATS, 2.)]);
    desk.rest();
    let knob = desk.cx.debug_bounds("knob-4353").unwrap().center();
    desk.cx
        .simulate_mouse_down(knob, MouseButton::Left, Modifiers::none());
    desk.paint();
    let width = desk.with_shown(|own, shown| {
        let row = own.row(own.state(shown.is_on));
        let plot = own.plot(row, shown.scale("beats"));
        let (frame, _) = &pictures::measure_words(row, plot, shown)[0];
        frame.2
    });
    assert_eq!(width, pictures::room_for("1000 ms"));
}

#[gpui::test]
fn every_number_and_grip_shows_whose_hand_it_is_in(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(PITCH, 3.)]);
    for knob in EFFECT.knobs() {
        let id = knob.id;
        desk.panels.update(desk.cx, |panels, cx| {
            panels.set_hands([((7, id), "Ben".into())].into(), cx);
        });
        desk.paint();
        assert!(desk.cx.debug_bounds(format!("hand-{id}").leak()).is_some());
        if let Some((_, grip)) = GRIPS.iter().find(|(number, _)| *number == id) {
            assert!(
                desk.cx
                    .debug_bounds(format!("hand-on-{grip}").leak())
                    .is_some()
            );
            let tag = desk
                .cx
                .read(|cx| format!("tag-{}", desk.panel.read(cx).parameters.read(cx).name(id)));
            assert!(desk.cx.debug_bounds(tag.leak()).is_some());
        }
        if RANGE.contains(&id) {
            assert!(
                desk.cx
                    .debug_bounds(format!("hand-on-range-grip-{id}").leak())
                    .is_some()
            );
        }
    }
}

#[gpui::test]
fn what_chance_leaves_out_is_what_would_have_sounded(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    // With shrinking gaps, each echo cuts off the one before it.
    desk.set(&[(CHANCE, 0.), (REPEATS, 6.), (SPACING, 50.), (STEP, 0.)]);
    let (strike, left_out) = desk.own(|own| {
        let row = own.row(State::Example);
        let all = row.echoes.iter().map(|echo| Echo {
            sounds: true,
            ..*echo
        });
        let all = Row {
            echoes: all.collect(),
            ..row.clone()
        };
        (row.strike, played(&all))
    });
    desk.bench.values.insert(CHANCE, 100.);
    desk.bench.notes = vec![strike];
    assert_eq!(left_out[1..], notes(desk.bench.sounds())[1..]);
}

#[gpui::test]
fn the_grips_stay_under_the_hand_while_other_keys_are_played(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(PITCH, 12.)]);
    let places = |desk: &mut Desk<'_>| GRIPS.map(|(_, grip)| desk.cx.debug_bounds(grip).unwrap());
    let before = places(&mut desk);
    let ratio = before[1].center();
    desk.cx
        .simulate_mouse_down(ratio, MouseButton::Left, Modifiers::none());
    let soft = PlayNote {
        velocity: 20,
        ..held(64, 0.5, 2.)
    };
    desk.bench.notes = vec![soft];
    desk.play_to(0.6);
    assert_eq!(places(&mut desk), before);
    assert_eq!(desk.own(|own| own.state(true)), State::Example);
    desk.cx
        .simulate_mouse_up(ratio, MouseButton::Left, Modifiers::none());
    // The note that was struck meanwhile is still held.
    desk.play_to(0.7);
    assert_eq!(desk.own(|own| own.row(State::Playing).strike.key), 64);
    assert_eq!(desk.own(|own| own.state(true)), State::Playing);
    desk.bench.notes.push(PlayNote {
        start: 5 * BEAT / 2,
        end: 3 * BEAT,
        ..soft
    });
    desk.play_to(2.6);
    assert_eq!(desk.own(|own| own.state(true)), State::Playing);
    assert_ne!(places(&mut desk)[1], before[1]);
}

#[gpui::test]
fn a_strike_waiting_for_the_hand_stays_in_its_song(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    let ratio = desk.cx.debug_bounds("velocity-ratio").unwrap().center();
    desk.cx
        .simulate_mouse_down(ratio, MouseButton::Left, Modifiers::none());
    desk.bench.notes.push(held(64, 0.5, 2.));
    desk.play_to(0.6);
    assert_eq!(desk.own(|own| own.waiting.map(|note| note.key)), Some(64));

    desk.panels
        .update(desk.cx, |panels, cx| panels.song_changed(cx));
    desk.bench = Bench::new(EFFECT, &[]);
    desk.hear();
    assert!(desk.own(|own| own.waiting.is_none() && own.played.is_none()));
}

#[test]
fn a_moving_curve_keeps_the_row_that_was_struck_until_an_edit() {
    let knobs = [(REPEATS, 2.), (INTERVAL, 4.), (RATIO, 100.)];
    let mut bench = Bench::new(EFFECT, &knobs);
    bench.notes = vec![held(60, 0., 0.25)];
    bench.song = Some(MidiChain::alone(EFFECT, &bench.values));
    let mut own = Repeater::default();
    own.hear(&bench.news(), Open::default());
    bench.play_to(0.1);
    own.hear(&bench.news(), Open::default());
    let struck = own.row(State::Playing).clone();

    bench.values.insert(INTERVAL, 7.);
    bench.play_to(struck.at[0] as f64 / BEAT as f64);
    own.hear(&bench.news(), Open::default());
    assert_eq!(played(own.row(State::Playing)), played(&struck));
    assert_eq!(own.lit(true), 1 << 1, "the first echo sounds");
    assert_ne!(own.example.at, struck.at);

    bench.song = Some(MidiChain::alone(EFFECT, &bench.values));
    assert!(own.hear(&bench.news(), Open::default()).controls);
    assert_eq!(own.row(State::Playing).at, own.example.at);
}

/// The window hears of the strike only after a curve has gone on.
#[test]
fn an_earlier_strike_has_the_echoes_of_its_own_time() {
    for (knob, before, now) in [(INTERVAL, 4., 11.), (HIGH, 127., 0.)] {
        let mut bench = Bench::new(EFFECT, &[]);
        let all = Face::Midi(EFFECT).parameters();
        let of = all.iter().find(|p| p.id == knob).unwrap();
        bench.song = Some(jumping(
            EFFECT,
            &[],
            knob,
            [before, now].map(|value| of.to_unit(value)),
        ));
        bench.notes = vec![held(60, 0., 0.25)];
        let mut own = Repeater::default();
        own.hear(&bench.news(), Open::default());
        bench.values.insert(knob, now);
        bench.play_to(1.1);
        own.hear(&bench.news(), Open::default());
        let row = own.played.as_ref().unwrap();
        assert!(row.inside, "{knob}");
        let out = bench.sounds();
        assert!(out.len() > 2, "{knob}");
        let heard: Vec<_> = out.iter().map(|note| note.start).collect();
        let shown: Vec<_> = played(row).iter().map(|echo| echo.0).collect();
        assert_eq!(shown, heard, "{knob}");
    }
}

#[gpui::test]
fn the_first_echo_has_its_place_also_in_silence(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(INTERVAL, 0.), (RATIO, 0.), (STEP, 0.)]);
    hands.with_shown(|own, shown| {
        let row = own.row(State::Example);
        assert_eq!(row.count, 0);
        assert!(own.plot(row, shown.scale("beats")).x(row.at[0]) < pictures::RIGHT - 24.);
    });
    // One point to the left is still the same note value.
    pull_to(&mut hands, "interval", -1., 0.);
    assert_eq!(in_song(&hands, INTERVAL), 0.);
}

#[gpui::test]
fn a_number_goes_only_the_way_of_the_hand(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(RATIO, 0.), (STEP, -15.)]);
    // All heads below 1 have the same place.
    pull_to(&mut hands, "velocity-ratio", 1., 0.);
    assert_eq!(in_song(&hands, RATIO), 0.);
    set_in_song(&mut hands, RATIO, 70.);
    set_in_song(&mut hands, STEP, 127.);
    for dy in [-1., 1., 30.] {
        pull_to(&mut hands, "velocity-ratio", 0., dy);
        assert_eq!(in_song(&hands, RATIO), 70., "{dy}");
    }

    // The row ends after four echoes, they would come too close.
    set_in_song(&mut hands, INTERVAL, 11.);
    set_in_song(&mut hands, SPACING, 50.);
    set_in_song(&mut hands, REPEATS, 16.);
    hands.with_shown(|own, _| assert!(own.example.last() < 16));
    pull_to(&mut hands, "repeats", 1., 0.);
    assert_eq!(in_song(&hands, REPEATS), 16.);
}

#[gpui::test]
fn the_grips_stand_at_what_is_set_while_a_curve_plays_something_else(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    let places = |desk: &mut Desk<'_>| GRIPS.map(|(_, grip)| desk.cx.debug_bounds(grip));
    desk.set(&[(STEP, 0.), (RATIO, 90.), (REPEATS, 6.), (PITCH, 2.)]);
    desk.rest();
    let wanted = places(&mut desk);
    let set = desk.bench.values.clone();
    desk.set(&[(RATIO, 80.), (REPEATS, 7.), (PITCH, 3.)]);
    desk.rest();
    assert_ne!(places(&mut desk), wanted);
    desk.panels.update(desk.cx, |panels, cx| {
        panels.set_values(7, &set, cx);
        panels.hear(7, &desk.bench.news(), cx);
    });
    desk.rest();
    assert_eq!(places(&mut desk), wanted);
}

#[gpui::test]
fn the_time_scale_fits_the_set_repeats_when_a_curve_shortens_the_row(cx: &mut TestAppContext) {
    let mut desk = open(cx);
    desk.set(&[(REPEATS, 16.), (INTERVAL, 4.), (RATIO, 100.), (STEP, 0.)]);
    let set = desk.bench.values.clone();
    desk.set(&[(REPEATS, 1.), (INTERVAL, 11.)]);
    desk.panels.update(desk.cx, |panels, cx| {
        panels.set_values(7, &set, cx);
        panels.hear(7, &desk.bench.news(), cx);
    });
    desk.rest();
    desk.with_shown(|own, shown| {
        let row = &own.example;
        assert_eq!(row.last(), 1);
        let plot = own.plot(row, shown.scale("beats"));
        let [_, _, (grip, _)] = pictures::guides(row, plot, shown.values);
        let set = echo_row(shown.values, row.strike.velocity);
        assert_eq!(set.count, 16);
        assert_eq!(grip, plot.x(set.at[15] + row.length()));
        assert!(grip < pictures::RIGHT);
    });
}
