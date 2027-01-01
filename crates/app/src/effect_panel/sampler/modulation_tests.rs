//! The Sampler's Modulation page, from a route under the hand to the sound it moves.

use super::heard::notes;
use super::heard_tests::hear;
use super::tests::{Stand, let_go, numbers, paint, place, pull};
use super::wave_tests::made;
use super::*;
use crate::effect_panel::tests::{center, click};
use family::homes::{self, Look};
use family::live::{Alive, News, bounds};
use family::tests::{key, page_key};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use moss_audio_engine::{NoteEvent, NoteKind, Transport};
use moss_project_model::{FileHash, Sound as Recording, Zone};
use moss_project_session::sampler::{Swing, View};
use std::time::Instant;

const MOD: Open = Open {
    page: MODULATION,
    chosen: Some(2),
    part: None,
};

fn focus(stand: &Stand, id: u16, cx: &mut VisualTestContext) {
    let panel = stand.panel(cx);
    cx.update(|w, cx| {
        panel.update(cx, |panel, cx| {
            matrix::choose(panel, id, cx);
            matrix::focus(panel, id, w, cx);
        });
    });
    paint(cx);
}

fn focused(stand: &Stand, cx: &mut VisualTestContext) -> Option<u16> {
    let panel = stand.panel(cx);
    cx.update(|w, cx| panel.read(cx).parameters.read(cx).focused(w))
}

fn choose<const ID: u16>(panel: &mut Panel, cx: &mut Context<Panel>) {
    matrix::choose(panel, ID, cx);
}

pub(super) fn looks() -> Vec<Look> {
    type Then = fn(&mut Panel, &mut Context<Panel>);
    let open = Look {
        open: MOD,
        data: Some(example::samples),
        ..Look::default()
    };
    let choose: [Then; 33] = [
        choose::<7000>,
        choose::<7001>,
        choose::<7002>,
        choose::<7003>,
        choose::<7004>,
        choose::<7010>,
        choose::<7011>,
        choose::<7012>,
        choose::<7013>,
        choose::<7014>,
        choose::<7020>,
        choose::<7021>,
        choose::<7022>,
        choose::<7023>,
        choose::<7024>,
        choose::<7030>,
        choose::<7031>,
        choose::<7032>,
        choose::<7033>,
        choose::<7040>,
        choose::<7041>,
        choose::<7042>,
        choose::<7044>,
        choose::<2004>,
        choose::<7052>,
        choose::<7053>,
        choose::<7060>,
        choose::<7061>,
        choose::<7062>,
        choose::<7064>,
        choose::<7070>,
        choose::<7071>,
        choose::<7072>,
    ];
    let synced = Look {
        values: &[(2062, 1.), (2072, 1.)],
        ..open
    };
    std::iter::once(synced)
        .chain(choose.map(|then| Look {
            then: Some(then),
            ..open
        }))
        .collect()
}

#[gpui::test]
fn rate_and_note_share_a_place_and_never_a_number(cx: &mut TestAppContext) {
    for layout in [LARGE_PAGE, LOW_PAGE] {
        let (mut stand, cx) = Stand::new(cx, layout);
        stand.set(cx, &[(2061, 0.37), (2062, 0.), (2063, 13.)]);
        stand.show(cx, MOD);
        let rate = place(cx, "knob-2061").unwrap();
        assert!(place(cx, "knob-2063").is_none());
        click(cx, "knob-2062");
        paint(cx);
        assert_eq!(place(cx, "knob-2063"), Some(rate));
        assert!(place(cx, "knob-2061").is_none());
        let current = stand.panel_value(2063, cx);
        let panel = stand.panel(cx);
        cx.update(|w, cx| {
            let set = panel.read(cx).parameters.clone();
            set.update(cx, |set, cx| set.give_keys(2063, w, cx));
        });
        paint(cx);
        assert!(page_key(cx, &stand.panels, &key("right")));
        paint(cx);
        assert_eq!(
            parameter(2063).item(stand.panel_value(2063, cx)),
            parameter(2063).item(current) + 1
        );
        assert_eq!(stand.panel_value(2061, cx), 0.37);
        let note = stand.panel_value(2063, cx);
        click(cx, "knob-2062");
        paint(cx);
        assert_eq!(place(cx, "knob-2061"), Some(rate));
        assert_eq!(stand.panel_value(2063, cx), note);
    }
}

#[gpui::test]
fn a_resting_lfo_is_not_drawn(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE_PAGE);
    stand.show(cx, MOD);
    stand.set(cx, &[(7003, 80.)]);
    let mut view = notes(&[(2, 400, 0.7)]);
    view.lfos[0] = Swing {
        level: 0.5,
        way: 0.2,
        fade: 1.,
        random: 0.6,
    };
    let before = made(&stand, 1, cx);
    hear(&stand, view, cx);
    assert_eq!(made(&stand, 1, cx), before + 1);
    stand.set(cx, &[(7003, 0.)]);
    hear(&stand, view, cx);
    let rest = [0, 1, 6, 7].map(|n| made(&stand, n, cx));
    let draws = std::rc::Rc::new(std::cell::Cell::new(0));
    let live = stand.read(cx, |panel, _| panel.family.as_ref().unwrap().1.clone());
    let seen = draws.clone();
    cx.update(|_, cx| {
        cx.observe(&live, move |_, _| seen.set(seen.get() + 1))
            .detach()
    });
    for i in 0..10 {
        view.lfos[0].way = i as f32 / 10.;
        view.lfos[0].level = 1. - view.lfos[0].way;
        hear(&stand, view, cx);
    }
    assert_eq!([0, 1, 6, 7].map(|n| made(&stand, n, cx)), rest);
    assert_eq!(draws.get(), 0);
}

#[gpui::test]
fn the_matrix_has_every_amount_once(cx: &mut TestAppContext) {
    let (stand, cx) = Stand::new(cx, LARGE_PAGE);
    stand.show(cx, MOD);
    let all: Vec<_> = (0..8)
        .flat_map(|source| (0..5).filter_map(move |target| matrix::id(source, target)))
        .collect();
    let known: BTreeSet<_> = Instrument::Sampler
        .parameters()
        .iter()
        .filter(|p| p.id >= 7000 || p.id == KEY_TRACK)
        .map(|p| p.id)
        .collect();
    assert_eq!(all.len(), 33);
    assert_eq!(all.iter().copied().collect::<BTreeSet<_>>(), known);
    for id in all {
        assert!(place(cx, format!("route-{id}")).is_some(), "{id}");
    }
    focus(&stand, 7042, cx);
    cx.simulate_keystrokes("right");
    paint(cx);
    assert_eq!(focused(&stand, cx), Some(7044));
    cx.simulate_keystrokes("down");
    paint(cx);
    assert_eq!(focused(&stand, cx), Some(7064));
    assert!(page_key(cx, &stand.panels, &key("tab")));
    paint(cx);
    assert_eq!(focused(&stand, cx), Some(2060));

    let panel = stand.panel(cx);
    cx.update(|w, cx| panel.update(cx, |panel, cx| panel.search(w, cx)));
    paint(cx);
    assert!(place(cx, "route-7000").is_some());
    assert!(place(cx, "route-7001").is_none());
    assert!(place(cx, "route-2004").is_none());
}

#[gpui::test]
fn delete_ends_a_route(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LOW_PAGE);
    stand.set(cx, &[(7001, 10.), (KEY_TRACK, 75.)]);
    stand.show(cx, MOD);
    for (id, key) in [(7001, "delete"), (KEY_TRACK, "0")] {
        focus(&stand, id, cx);
        cx.simulate_keystrokes(key);
        paint(cx);
        assert_eq!(stand.panel_value(id, cx), 0.);
        assert_eq!(focused(&stand, cx), Some(id));
    }
    focus(&stand, 7001, cx);
    cx.simulate_keystrokes("1");
    paint(cx);
    cx.simulate_keystrokes("7 enter");
    paint(cx);
    assert_eq!(stand.panel_value(7001, cx), 17.);
}

#[gpui::test]
fn the_matrix_reads_its_values_without_losing_the_phase(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.show(cx, MOD);
    for (id, before, text, after) in [
        (7000, -10., "±7 st", -7.),
        (7000, -10., "7 st", -7.),
        (7000, -10., "7", -7.),
        (7000, 10., "-7", -7.),
        (7000, 10., "−7 st", -7.),
        (7000, -10., "+7", 7.),
        (7012, 10., "−7 dB", 7.),
        (7012, -10., "−7", -7.),
        (7012, -10., "+7", 7.),
        (7023, -10., "±7 %", -7.),
        (7031, -10., "7 st", 7.),
        (7031, 10., "−7 st", -7.),
        (7040, 10., "-999 st", -12.),
        (KEY_TRACK, 10., "75 %", 75.),
    ] {
        stand.set(cx, &[(id, before)]);
        focus(&stand, id, cx);
        cx.simulate_keystrokes("enter");
        paint(cx);
        assert!(place(cx, "text-field").is_some());
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
        paint(cx);
        assert_eq!(stand.panel_value(id, cx), after, "{id} · {text}");
        assert!(place(cx, "text-field").is_none());
    }
}

#[gpui::test]
fn key_track_is_one_number_in_two_places(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.set(cx, &[(FILTER, 0.), (KEY_TRACK, 35.)]);
    stand.show(cx, MOD);
    let route = center(cx, "route-2004");
    let end = pull(cx, route, (16., 0.));
    let_go(cx, end);
    let value = stand.panel_value(KEY_TRACK, cx);
    assert!((value - 45.).abs() < 0.1, "{value}");
    stand.show(cx, example::second(Some(0)));
    assert!(place(cx, "knob-2004").is_some());
    assert!(place(cx, "route-2004").is_none());
    assert_eq!(stand.panel_value(KEY_TRACK, cx), value);
    assert!(stand.told().iter().any(|event| matches!(event,
        PanelEvent::Turn { knobs, .. } if knobs.iter().any(|&(id, _)| id == KEY_TRACK))));
}

#[gpui::test]
fn option_click_ends_routes_and_restores_the_sample_knob(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, |data| {
        data.automated.insert(KEY_TRACK);
    });
    stand.set(cx, &[(FILTER, 0.), (KEY_TRACK, 70.), (7000, 5.)]);
    stand.show(cx, MOD);
    stand.told();
    for id in [KEY_TRACK, KEY_TRACK, 7000] {
        let at = center(cx, format!("route-{id}").leak());
        cx.simulate_click(at, Modifiers::alt());
        paint(cx);
        assert_eq!(stand.panel_value(id, cx), 0.);
        assert!(matches!(
            stand.told().as_slice(),
            [PanelEvent::Turn { knobs, finished: true, .. }] if knobs.as_slice() == [(id, 0.)]
        ));
    }

    stand.show(cx, example::second(Some(0)));
    let at = center(cx, "knob-2004");
    cx.simulate_click(at, Modifiers::alt());
    paint(cx);
    assert_eq!(stand.panel_value(KEY_TRACK, cx), 35.);
    assert!(matches!(
        stand.told().as_slice(),
        [PanelEvent::Reset { knobs, .. }] if knobs.as_slice() == [KEY_TRACK]
    ));
}

#[gpui::test]
fn an_arc_leads_to_its_place(cx: &mut TestAppContext) {
    for layout in [LARGE, LOW] {
        let (mut stand, cx) = Stand::new(cx, layout);
        stand.set(cx, &[(CUTOFF, 1000.), (7001, 10.)]);
        let on = stand
            .read(cx, |panel, cx| {
                panel.dots.as_ref().unwrap().read(cx).on_arc(7001)
            })
            .unwrap();
        cx.simulate_click(on, Modifiers::none());
        paint(cx);
        assert_eq!(
            (stand.open(cx).page, stand.open(cx).chosen),
            (MODULATION, Some(2))
        );
        assert_eq!(focused(&stand, cx), Some(7001));
        assert!(place(cx, "route-7001").is_some());
    }
}

#[gpui::test]
fn a_hand_is_seen_on_a_route_and_on_each_card(cx: &mut TestAppContext) {
    let (stand, cx) = Stand::new(cx, LARGE_PAGE);
    stand.show(cx, MOD);
    let ids = [7000, 2061, 2071, 2055];
    stand.give_to_anna(&ids, cx);
    for id in ids {
        assert!(place(cx, format!("hand-{id}")).is_some(), "{id}");
    }
    stand.give_to_anna(&[], cx);
    for id in ids {
        assert!(place(cx, format!("hand-{id}")).is_none(), "{id}");
    }
}

#[gpui::test]
fn nothing_on_modulation_vanishes_without_retina(cx: &mut TestAppContext) {
    let mod_page = Look {
        open: MOD,
        data: Some(example::samples),
        ..Look::default()
    };
    let filter = Look {
        open: example::second(Some(0)),
        ..mod_page
    };
    let looks = [
        Look {
            values: &[(7000, 0.15), (7044, -12.), (7052, 10.)],
            ..mod_page
        },
        Look {
            values: &[(2062, 1.), (2072, 1.), (7000, 0.15), (7044, -12.)],
            ..mod_page
        },
        filter,
    ];
    homes::nothing_vanishes_without_retina(
        Face::Instrument(Instrument::Sampler),
        &SAMPLER,
        &looks,
        cx,
    );
}

/// Both sides of a steady sample at 0.219 seconds, and what the engine says then.
fn render(settings: &[(u16, f64)]) -> ([f32; 2], View) {
    render_note(settings, |_| 0.2)
}

fn render_note(settings: &[(u16, f64)], frame: impl Fn(usize) -> f32) -> ([f32; 2], View) {
    let rate = moss_project_session::SAMPLE_RATE;
    let settings = numbers(settings);
    let zone = Zone::new(FileHash([9; 32]), rate as u64);
    let sound = Recording::new(ZoneId::from_raw(2), zone);
    let samples: Vec<_> = (0..rate as usize).flat_map(|i| [frame(i); 2]).collect();
    let sample = (sound, samples.into());
    let settings: Vec<_> = settings.into_iter().collect();
    let (mut device, controls) =
        moss_project_session::sampler::create(rate, &settings, vec![sample]);
    controls.sampler_shown();
    let end = (0.219 * rate) as usize;
    let mut out = [vec![0.; end], vec![0.; end]];
    let [left, right] = &mut out;
    let event = [NoteEvent {
        offset: 0,
        key: 60,
        kind: NoteKind::On { velocity: 1. },
    }];
    for (block, (left, right)) in left.chunks_mut(32).zip(right.chunks_mut(32)).enumerate() {
        let transport = Transport {
            playing: false,
            bpm: 120.,
            position_beats: 0.,
            time_signature: (4, 4),
            bar_start_beats: 0.,
            bar: 0,
            position_samples: (block * 32) as i64,
            continuous_samples: 0,
            loop_beats: None,
        };
        let events = if block == 0 { &event[..] } else { &[] };
        device.process(&transport, events, Instant::now(), left, right);
    }
    let mean = out.map(|samples| samples[end - 64..].iter().sum::<f32>() / 64.);
    (mean, controls.sampler_shown().unwrap())
}

#[gpui::test]
fn the_line_and_dot_follow_the_pan_that_the_sampler_renders(cx: &mut TestAppContext) {
    let settings = [
        (FILTER, FILTER_OFF),
        (AMP_ENV[0], 0.),
        (AMP_ENV[2], 100.),
        (2061, 1.),
        (2064, 1.),
        (2065, 750.),
        (7003, 80.),
    ];
    let render = |amount| {
        let mut settings = settings;
        settings[6].1 = amount;
        render(&settings)
    };
    let ([left, right], view) = render(80.);
    let ([left_base, right_base], _) = render(0.);
    let heard = (right / right_base - left / left_base) / 0.8;
    assert!(heard > 0.2, "{heard}, {view:?}");
    for layout in [LARGE_PAGE, LOW_PAGE] {
        let (mut stand, cx) = Stand::new(cx, layout);
        stand.set(cx, &settings);
        stand.show(cx, MOD);
        hear(&stand, view, cx);
        stand.read(cx, |panel, cx| {
            let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
            let own = shown.own::<live::Sounding>();
            let pictures = own.pictures(&shown, layout);
            let [line, dot] = [&pictures[0], &pictures[1]];
            let b = bounds(line.at);
            let curve = (line.draw)(b);
            let dot_shapes = (dot.draw)(b);
            assert_eq!(dot_shapes.len(), 1);
            let dots = drawing::places(&dot_shapes[0]);
            let edges = |vertical| {
                let positions = dots.iter().map(|p| if vertical { p.y } else { p.x });
                let low = positions.clone().fold(px(f32::MAX), |a, b| a.min(b));
                let high = positions.fold(px(f32::MIN), |a, b| a.max(b));
                (low + high) * 0.5
            };
            let (x, y) = (edges(false), edges(true));
            // Pan follows the LFO a few milliseconds later, and a dot lies on whole pixels.
            let wanted_x = b.left() + px(4.) + (b.size.width - px(8.)) * (0.219 * 0.5);
            let wanted_y = b.center().y - (b.size.height * 0.5 - px(4.)) * heard;
            assert!((x - wanted_x).abs() < px(1.), "{x:?}, {wanted_x:?}");
            assert!((y - wanted_y).abs() < px(1.), "{y:?}, {wanted_y:?}");
            let curve = drawing::places(curve.last().unwrap());
            assert!(
                curve
                    .iter()
                    .any(|at| (*at - point(wanted_x, wanted_y)).magnitude() < 2.)
            );
        });
    }
}

/// The wells of the matrix and the dots over them, as so many shapes.
fn drawn(stand: &Stand, cx: &VisualTestContext) -> [usize; 2] {
    stand.read(cx, |panel, cx| {
        let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
        let pictures = shown.own::<live::Sounding>().pictures(&shown, LARGE_PAGE);
        let [.., wells, dots] = pictures.as_slice() else {
            panic!("the matrix is drawn last");
        };
        [wells, dots].map(|it| (it.draw)(bounds(it.at)).len())
    })
}

#[gpui::test]
fn an_lfo_moves_the_start_only_when_a_note_begins(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE_PAGE);
    stand.show(cx, MOD);
    // The dots of LFO 1 and Mod Env on their shapes, and one in the matrix.
    for (route, count) in [(7003, 3), (7004, 2)] {
        stand.set(cx, &[(7003, 0.), (7004, 0.)]);
        stand.set(cx, &[(route, 50.)]);
        hear(&stand, notes(&[(2, 1000, 0.7)]), cx);
        assert_eq!(drawn(&stand, cx)[1], count, "{route}");
    }
    let ramp = |i| i as f32 / 96_000.;
    for (shape, mode, fade, reach, starts) in [
        (0., 1., 0., None, 50.),
        (1., 1., 0., Some([0.5, 0.25]), 25.),
        (1., 2., 0., Some([0.5, 0.25]), 25.),
        (1., 0., 0., Some([0.25, 0.75]), 25.),
        (1., 1., 10., None, 50.),
    ] {
        let settings = [
            (2060, shape),
            (2064, mode),
            (2065, fade),
            (START_OFFSET, 50.),
        ];
        let heard = |route, start| {
            let mut knobs = settings;
            knobs[3].1 = start;
            render_note(&[knobs.as_slice(), &[(7004, route)]].concat(), ramp).0
        };
        let sound = heard(25., 50.);
        assert_eq!(sound, heard(0., starts));
        assert_eq!(sound == heard(0., 50.), starts == 50.);

        stand.set(cx, &settings);
        stand.set(cx, &[(7004, 25.)]);
        let drawn = stand.read(cx, |panel, cx| {
            let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
            matrix::arcs(&shown)
                .into_iter()
                .find(|arc| arc.route == 7004)
                .map(|arc| arc.reach)
        });
        assert_eq!(drawn, reach, "{shape} {mode} {fade}");
    }
}

#[gpui::test]
fn an_automated_route_is_seen_in_its_well(cx: &mut TestAppContext) {
    let (stand, cx) = Stand::new(cx, LARGE_PAGE);
    stand.show(cx, MOD);
    let [empty, _] = drawn(&stand, cx);
    let mut heard = stand.read(cx, |panel, cx| panel.parameters.read(cx).values().clone());
    heard.insert(7001, 10.);
    let news = News::quiet(&heard);
    (stand.panels).update(cx, |panels, cx| panels.hear(7, &news, cx));
    cx.run_until_parked();
    let [used, _] = drawn(&stand, cx);
    assert!(used > empty + 3, "{used}, {empty}");
}

#[gpui::test]
fn the_longest_arcs_are_drawn(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let routes = [(7001, 10.), (7011, 10.), (7021, 10.), (7061, 72.)];
    stand.set(cx, &[(CUTOFF, 19_000.)]);
    stand.set(cx, &routes);
    let arcs = stand.read(cx, |panel, cx| {
        let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
        let arcs = matrix::arcs(&shown);
        arcs.iter().map(|arc| arc.route).collect::<Vec<_>>()
    });
    assert_eq!(arcs, [7001, 7011, 7021]);
}

#[gpui::test]
fn the_dot_of_level_stands_where_the_sound_is(cx: &mut TestAppContext) {
    let fixed = [
        (FILTER, FILTER_OFF),
        (AMP_ENV[0], 0.),
        (AMP_ENV[2], 100.),
        (2061, 2.),
        (2064, 1.),
        (2065, 500.),
        (2055, 500.),
    ];
    let loud = |view: ([f32; 2], View)| (f64::from(view.0[0]), view.1);
    let (whole, _) = loud(render(&fixed));
    let (mut stand, cx) = Stand::new(cx, LARGE_PAGE);
    stand.show(cx, MOD);
    for (id, source) in [(7002, 0), (7032, 3)] {
        for amount in [-12., 12.] {
            let settings: Vec<_> = fixed.into_iter().chain([(id, amount)]).collect();
            let (level, view) = loud(render(&settings));
            let sound = 20. * (level / whole).log10();
            stand.set(cx, &[(7002, 0.), (7032, 0.)]);
            stand.set(cx, &settings);
            hear(&stand, view, cx);
            stand.read(cx, |panel, cx| {
                let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
                let own = shown.own::<live::Sounding>();
                let moved = matrix::moved(source, 2, amount, &own.heard.0, &own.heard.1);
                let dot = moved.unwrap();
                assert!(sound < -1. && sound > -11., "{sound}");
                assert!((dot - sound).abs() < 0.4, "{id} {amount}: {dot}, {sound}");
            });
        }
    }
}

/// What the engine says an LFO does to the level of a sound is where its dot goes.
#[test]
fn an_lfo_takes_the_level_only_down() {
    for amount in [-12., 12.] {
        assert_eq!(matrix::amount_text(0, 2, amount), "−12 dB");
        assert_eq!(matrix::reach(0, 2, amount), [-12., 0.]);
        assert_eq!(matrix::amount_text(0, 1, amount), "±12 st");
    }
    for (amount, says) in [(-6., "−6 dB"), (6., "+6 dB")] {
        assert_eq!(matrix::amount_text(7, 2, amount), says);
        assert_eq!(matrix::reach(7, 2, amount), [-6., 0.]);
    }
    assert_eq!(matrix::amount_text(4, 4, -12.), "−12 %");
    assert_eq!(matrix::amount_text(0, 0, 0.15), "±0.15 st");
}
