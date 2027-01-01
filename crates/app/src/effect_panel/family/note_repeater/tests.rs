//! The repeater's numbers, the picture of its notes and the player it follows.

use super::*;
use family::{homes, homes::Look};
use gpui::{Modifiers, Pixels, TestAppContext};
use midi::bench::Bench;
use moss_project_model::Performance;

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
const LOOKS: [Look; 5] = [
    FRESH,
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
        desk.with_shown(|own, shown| {
            for picture in own.pictures(shown, LAYOUT) {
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

#[gpui::test]
fn the_list_of_interval_goes_from_short_to_long_and_stores_the_old_number(cx: &mut TestAppContext) {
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
        let plot = pictures::Plot::new(row, shown.scale("beats"), own.pitched);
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
        let plot = pictures::Plot::new(row, shown.scale("beats"), true);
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
    ] {
        desk.bench.values.clone_from(&usual);
        desk.set(&settings);
        desk.rest();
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
    let cases: &[(&[(u16, f64)], &[u16], Option<&str>)] = &[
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
}
