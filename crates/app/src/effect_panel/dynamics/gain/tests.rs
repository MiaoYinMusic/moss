//! Compare the Gain window with a device and use its controls in a test window.

use super::bench::Bench;
use super::test_parts::{self, paint, parameters, peak, room, silence, tone, values, width};
use super::*;
use crate::effect_panel::family::ask_tests::Desk;
use crate::effect_panel::family::homes::{self, Look};
use crate::effect_panel::tests::center;
use crate::ui_tests::automation::in_each_language;
use crate::widgets::parameters::{name_of, value_of};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use std::time::Duration;

const DEVICE: Face = Face::Fx(Effect::Gain);
const SETTINGS: usize = 3;

fn open<'a>(
    cx: &'a mut TestAppContext,
    changes: &[(u16, f64)],
) -> (Entity<Panels>, &'a mut VisualTestContext) {
    test_parts::open(cx, DEVICE, &GAIN, changes)
}

fn bench(changes: &[(u16, f64)]) -> Bench {
    Bench::new(Effect::Gain, &values(DEVICE, changes))
}

fn hear(own: &mut Gain, bench: &Bench) -> bool {
    bench.tell(|news| own.hear(news, Open::default()).pictures)
}

fn listen(own: &mut Gain, bench: &mut Bench) {
    // The ring collects samples once someone has asked for it.
    bench.play(256, &|_| [0.; 2], None);
    hear(own, bench);
}

fn tell(panels: &Entity<Panels>, bench: &Bench, cx: &mut VisualTestContext) {
    panels.update(cx, |panels, cx| bench.tell(|news| panels.hear(7, news, cx)));
}

fn played_angle([left, right]: [f32; 2]) -> Option<f64> {
    let (l, r) = (f64::from(left), f64::from(right));
    (l != 0. || r != 0.).then(|| {
        // Follow the positive middle. The direction is independent of the sign of the sample.
        let sign = if l + r < 0. { -1. } else { 1. };
        (sign * (r - l)).atan2((r + l).abs())
    })
}

fn one_side(bench: &mut Bench, side: usize) -> [f32; 2] {
    let tone = tone(-6.);
    let sound = move |frame| {
        let mut pair = [0.; 2];
        pair[side] = tone(frame)[0];
        pair
    };
    let sample = 2048 + (12 - (bench.at + 2048)).rem_euclid(48) as usize;
    bench.play(2048 + 48, &sound, None)[sample]
}

#[test]
fn the_lines_are_where_each_side_alone_comes_out() {
    for bits in 0..32 {
        let changes = [
            (LEVEL, if bits & 1 == 0 { -4. } else { -96. }),
            (MONO, f64::from(bits & 1)),
            (INVERT_LEFT, f64::from((bits >> 1) & 1)),
            (INVERT_RIGHT, f64::from((bits >> 2) & 1)),
            (SWAP, f64::from((bits >> 3) & 1)),
            (CHANNEL, f64::from((bits / 5) % 3)),
            (BALANCE, [-40., 0., 60.][bits as usize % 3]),
            (WIDTH, [0., 72., 150., 200.][bits as usize % 4]),
            (MID, if bits == 15 { -96. } else { -4. }),
            (SIDE, if bits == 31 { -96. } else { 3. }),
        ];
        let settings = values(DEVICE, &changes);
        let picture = directions(LAYOUT, &settings, &settings, true);
        let b = bounds((0., 0., LAYOUT.stage().2, LAYOUT.stage().3));
        let shapes = drawing::made_for(2., || (picture.draw)(b));
        let ink: gpui::Background = look::signal(true, 0xf5f8f5).into();
        let lines: Vec<_> = shapes.iter().filter(|(_, color)| *color == ink).collect();

        // The window shows which way a column points even if the output trim is silent.
        let sounding = with(&settings, &[(LEVEL, 0.)]);
        let mut device = Bench::new(Effect::Gain, &sounding);
        let apex = place(CENTER, FOOT);
        let played = [0, 1].map(|side| played_angle(one_side(&mut device, side)));
        // Both ends of the ground are one axis, and there each side has its own if a width can
        // part them.
        let apart = |a: f64, b: f64| (a - b).abs();
        let is_one = matches!(played, [Some(a), Some(b)] if apart(a, b) < 1e-4
            && (a.abs() < FRAC_PI_2 - 1e-4 || settings[&MONO] != 0.));
        let count = if is_one {
            1
        } else {
            played.iter().flatten().count()
        };
        assert_eq!(lines.len(), count, "{changes:?}");
        let expected = played.into_iter().flatten();
        for (line, expected) in lines.into_iter().zip(expected) {
            let corners: Vec<_> = drawing::places(line)
                .into_iter()
                .filter(|&at| (at - apex).magnitude() > f64::from(TIP) - 1.)
                .collect();
            let middle = |axis: fn(&Pos) -> Pixels| {
                let ends = corners.iter().map(axis);
                (ends.clone().min().unwrap() + ends.max().unwrap()) * 0.5
            };
            let end = point(middle(|p| p.x), middle(|p| p.y));
            assert!(((end - apex).magnitude() - f64::from(TIP)).abs() < 1.);
            let angle =
                f64::from((end.x - apex.x) / px(1.)).atan2(f64::from((apex.y - end.y) / px(1.)));
            let difference = (angle - expected).abs();
            // Not every corner of the line can be read, and half its width is 0.6 degrees.
            assert!(
                difference.min((PI - difference).abs()).to_degrees() < 0.7,
                "{changes:?}"
            );
        }
    }
}

#[test]
fn another_song_starts_without_the_old_peaks_or_fan() {
    let mut own = Gain::default();
    let mut bench = bench(&[]);
    listen(&mut own, &mut bench);
    bench.play(4096, &tone(-6.), None);
    hear(&mut own, &bench);
    assert!(own.readings.high.is_some() && own.readings.correlation.is_some());
    assert!(own.bins.iter().any(|bin| *bin > 0.));
    assert!(own.readings.bars[0][0] > 0.);
    bench.play(4096, &tone(-3.), None);
    bench.stand(4096, &silence);

    own.forget();
    bench.controls.begin_history();
    hear(&mut own, &bench);
    assert!(own.readings.high.is_none() && own.readings.correlation.is_none());
    assert_eq!(own.readings.bars, [[0.; 2]; 2]);
    assert_eq!(own.bins, [0.; BINS]);

    bench.stand(4096, &silence);
    hear(&mut own, &bench);
    assert!(own.readings.high.is_none());
    assert_eq!(own.bins, [0.; BINS]);
}

#[test]
fn the_fan_leans_to_the_louder_side() {
    for right in [false, true] {
        let mut own = Gain::default();
        let mut bench = bench(&[]);
        listen(&mut own, &mut bench);
        let tone = tone(-3.);
        let sound = move |frame| {
            let loud = tone(frame)[0];
            if right {
                [loud * 0.3, loud]
            } else {
                [loud, loud * 0.3]
            }
        };
        let out = bench.play(4096, &sound, None);
        assert!(hear(&mut own, &bench));
        let real = out.iter().find_map(|&pair| played_angle(pair)).unwrap();
        let edge = radii(own.bins);
        let (bin, radius) = edge
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        let drawn = (bin as f64 - 24.) * PI / 48.;
        assert!((drawn - real).abs() < PI / 48.);
        assert!(*radius > 45.);
        assert_eq!(drawn.is_sign_positive(), right);
    }
}

#[test]
fn a_side_turned_over_reads_minus_one() {
    let mut own = Gain::default();
    let mut bench = bench(&[(INVERT_LEFT, 1.)]);
    listen(&mut own, &mut bench);
    let middle = || {
        let tone = tone(-6.);
        move |frame| [tone(frame)[0]; 2]
    };
    let out = bench.play(4096, &middle(), None);
    assert!(out.iter().all(|[left, right]| *left == -*right));
    assert!(peak(&out) > -7.);
    assert!(hear(&mut own, &bench));
    assert_eq!(own.readings.correlation, Some(-1.));
    bench.controls.set(BALANCE, 100.);
    let out = bench.play(4096, &middle(), None);
    assert!(out[2048..].iter().all(|[left, _]| *left == 0.));
    assert!(hear(&mut own, &bench));
    assert_eq!(own.readings.correlation, None);
}

#[test]
fn the_shape_falls_with_time_and_not_with_pictures() {
    let mut one = Gain::default();
    let mut many = Gain::default();
    let mut bench = bench(&[]);
    listen(&mut one, &mut bench);
    hear(&mut many, &bench);
    let tone = tone(-6.);
    let sound = move |frame| [tone(frame)[0]; 2];
    let out = bench.play(4096, &sound, None);
    hear(&mut one, &bench);
    hear(&mut many, &bench);
    let radius = |own: &Gain| radii(own.bins).into_iter().fold(0., f64::max);
    let expected = 108. * 10_f64.powf(peak(&out) / 40.);
    let before = radius(&one);
    assert!((before - expected).abs() < 1e-4);

    let silence = bench.play(4096, &|_| [0.; 2], None);
    assert_eq!(peak(&silence), f64::NEG_INFINITY);
    hear(&mut many, &bench);
    for ms in [91, 169, 740] {
        bench.wait(Duration::from_millis(ms));
        assert!(hear(&mut many, &bench));
    }
    assert!(hear(&mut one, &bench));
    let dt = 1. + 4096. / bench::RATE;
    assert!((radius(&one) - before * (-0.8 * dt).exp()).abs() < 1e-8);
    assert!((radius(&one) - radius(&many)).abs() < 1e-8);
    bench.wait(Duration::from_secs(10));
    assert!(hear(&mut one, &bench));
    assert_eq!(radius(&one), 0.);
    assert!(!hear(&mut one, &bench));
}

/// So does a bypassed one, whose ring is empty while the song goes on.
#[test]
fn a_reading_without_sound_keeps_the_last_shape() {
    let mut own = Gain::default();
    let mut bench = bench(&[]);
    listen(&mut own, &mut bench);
    bench.play(4096, &tone(-6.), None);
    hear(&mut own, &bench);
    let (bins, correlation) = (own.bins, own.readings.correlation);
    assert!(correlation.is_some());
    bench.silence();
    for _ in 0..3 {
        bench.wait(Duration::from_secs(1));
        hear(&mut own, &bench);
        assert!(own.bins == bins && own.readings.correlation == correlation);
    }
}

#[test]
fn peak_change_is_output_less_input() {
    let mut bench = bench(&[(LEVEL, -2.), (SIDE, -12.)]);
    let mut own = Gain::default();
    let loud = tone(-3.);
    let input = move |frame| {
        let sample = loud(frame)[0];
        if frame < 4096 {
            [sample, -sample]
        } else {
            [0.7 * sample; 2]
        }
    };
    let played = bench.play(8192, &input, None);
    let given: Vec<_> = (0..8192).map(input).collect();
    assert!(hear(&mut own, &bench));
    let want = peak(&played) - peak(&given);
    assert_eq!(own.readings.change(), signed_db(want, true));
    let [input, output] = own.readings.high.unwrap();
    assert!((db(input) - peak(&given)).abs() < 1e-6);
    assert!((db(output) - peak(&played)).abs() < 1e-6);
    assert!(want > -7. && want < -4.);

    bench.controls.set(LEVEL, -96.);
    bench.stand(1024, &|_| [0.; 2]);
    hear(&mut own, &bench);
    bench.play(2048, &|_| [0.; 2], None);
    let played = bench.play(4096, &tone(-3.), None);
    assert_eq!(peak(&played), f64::NEG_INFINITY);
    assert!(hear(&mut own, &bench));
    assert_eq!(own.readings.change(), t!("{db} dB", db = "−∞"));
}

#[test]
fn the_highest_begin_anew_with_play_and_not_with_a_loop() {
    let mut bench = bench(&[]);
    let mut own = Gain::default();
    bench.play(4096, &tone(-10.), None);
    hear(&mut own, &bench);
    let high = own.readings.high;
    bench.at -= 4096;
    bench.play(4096, &tone(-20.), None);
    hear(&mut own, &bench);
    assert_eq!(own.readings.high, high);

    // The last 128 frames are published by Stop, which also brings unplaced sound.
    let last = bench.play(128, &tone(-3.), None);
    bench.stand(1024, &tone(0.));
    assert!(hear(&mut own, &bench));
    let stopped = own.readings.high.unwrap();
    assert!((db(stopped[0]) - peak(&last)).abs() < 1e-6);
    assert!((db(stopped[1]) - peak(&last)).abs() < 1e-6);
    bench.stand(9_600, &silence);
    assert!(hear(&mut own, &bench));
    assert_eq!(own.readings.bars, [[0.; 2]; 2]);
    assert_eq!(own.readings.correlation, None);
    assert!(!hear(&mut own, &bench));

    let next = bench.play(512, &tone(-24.), None);
    assert!(hear(&mut own, &bench));
    let next_high = own.readings.high.unwrap();
    assert!((db(next_high[0]) - peak(&next)).abs() < 1e-6);
    assert!((db(next_high[1]) - peak(&next)).abs() < 1e-6);
}

#[test]
fn the_highest_are_not_those_of_a_playback_that_the_window_missed() {
    let mut bench = bench(&[]);
    let mut own = Gain::default();
    bench.play(4096, &tone(-3.), None);
    hear(&mut own, &bench);
    let high = own.readings.high;

    // Closed for a moment, and nothing is missed.
    bench.play(48_000, &tone(-20.), None);
    hear(&mut own, &bench);
    assert_eq!(own.readings.high, high);

    // Closed for longer than the slices are kept, and with them goes the one that tells of Stop.
    bench.stand(4096, &|_| [0.; 2]);
    bench.controls.set(LEVEL, -12.);
    bench.play(7 * 48_000, &tone(-20.), None);
    hear(&mut own, &bench);
    let [input, output] = own.readings.high.unwrap();
    assert!((db(input) + 20.).abs() < 0.1, "{}", db(input));
    assert!((db(output) + 32.).abs() < 0.1, "{}", db(output));
}

#[gpui::test]
fn the_highest_are_not_those_of_the_device_before(cx: &mut TestAppContext) {
    // A short time and a long one: the new device has done less than the old one, or more.
    for (old, new) in [(1_000, 200), (200, 1_000)] {
        let (mut desk, _) = Desk::with(Instrument::Synth, cx);
        let slot = desk.insert(Effect::Gain);
        desk.open(slot, &GAIN, cx);
        desk.play();
        desk.frame(old, cx);
        let high = |desk: &Desk, cx: &TestAppContext| {
            desk.own(slot, cx, |own: &Gain| own.readings.high.unwrap())
        };
        let [_, before] = high(&desk, cx);
        assert!(before > 0.);
        desk.rig.turn_knobs(slot, &[(LEVEL, Some(-96.))]).unwrap();
        desk.make_anew(slot);
        desk.frame(new, cx);
        let [_, after] = high(&desk, cx);
        assert_eq!(after, 0., "{new} ms after {old}");
    }
}

/// From each place, all the way out and all the way in, and further than the fan goes.
#[test]
fn a_pull_at_a_tip_goes_only_one_way() {
    // With the third one, a closed fan with one side turned over is beside the ground. With the
    // last ones, a line comes to the ground at 200 % or a hair before.
    let sides = [
        (0., 0.),
        (-6., 0.),
        (-12., 6.),
        (0., -6.),
        (0., -20. * 4_f64.log10()),
        (0., -9.5424),
    ];
    for bits in 0..8 {
        for balance in [-80., -200. / 3., -50., -10., 0., 10., 50., 200. / 3., 80.] {
            for (mid, side) in sides {
                for width in [0., 40., 100., 150., 180., 200.] {
                    let values = values(
                        DEVICE,
                        &[
                            (INVERT_LEFT, f64::from(bits & 1)),
                            (INVERT_RIGHT, f64::from((bits >> 1) & 1)),
                            (SWAP, f64::from((bits >> 2) & 1)),
                            (BALANCE, balance),
                            (MID, mid),
                            (SIDE, side),
                            (WIDTH, width),
                        ],
                    );
                    let ends = tips(&values);
                    for i in 0..2 {
                        if i == 0 && are_one(ends) {
                            continue;
                        }
                        let turn = WidthAt::new(&values, i);
                        let from = f64::from((ends[i].unwrap().x - px(CENTER)) / px(TIP));
                        for way in [-0.01, 0.01] {
                            let pull = (1..250).map(|n| turn.width(from + way * f64::from(n)));
                            let pull: Vec<_> = [width].into_iter().chain(pull).collect();
                            let goes = |to: fn(f64) -> f64| {
                                pull.windows(2).all(|two| to(two[1] - two[0]) > -0.01)
                            };
                            assert!(
                                goes(|by| by) || goes(|by| -by),
                                "{bits}, {balance}, {mid}, {side}, {width}, {i}, {way}: {pull:?}"
                            );
                            // The line goes with the hand as far as it can, and never back. From
                            // a closed fan it is the one that opens to this side.
                            let end_at = |width: f64, line: usize| {
                                let now = tips(&with(&values, &[(WIDTH, width)]));
                                f64::from((now[line].unwrap().x - px(CENTER)) / px(TIP))
                            };
                            let is_other = are_one(ends) && (end_at(0.1, i) - from) * way < 0.;
                            let line = if is_other { 1 - i } else { i };
                            let drawn: Vec<_> = pull.iter().map(|&w| end_at(w, line)).collect();
                            for (n, two) in drawn.windows(2).enumerate() {
                                let by = (two[1] - two[0]) * way.signum();
                                assert!(
                                    (-1e-3..0.02).contains(&by),
                                    "{bits}, {balance}, {mid}, {side}, {width}, {i}, {way}, {n}: {two:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

fn drag(cx: &mut VisualTestContext, key: &'static str, by: f32) -> (Pos, Pos) {
    let from = center(cx, key);
    let to = from + place(by, 0.);
    let left = MouseButton::Left;
    let none = Modifiers::none();
    cx.simulate_mouse_down(from, left, none);
    cx.simulate_mouse_move(to, left, none);
    paint(cx);
    (from, to)
}

fn output_x(settings: &Values, side: usize) -> f32 {
    let mut bench = Bench::new(Effect::Gain, settings);
    played_angle(one_side(&mut bench, side)).unwrap().sin() as f32 * TIP
}

#[gpui::test]
fn both_tips_turn_one_width(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[(WIDTH, 80.)]);
    let params = parameters(&panels, cx);
    let mut found = Vec::new();
    for i in 0..2 {
        test_parts::set(&panels, DEVICE, &[(WIDTH, 80.)], cx);
        let mut events = cx.events(&panels);
        let (_, to) = drag(cx, WIDTH_KEYS[i], [-20., 20.][i]);
        let settings = cx.read(|cx| params.read(cx).values().clone());
        found.push(settings[&WIDTH]);
        assert_eq!(settings[&BALANCE], 0.);
        assert!(settings[&WIDTH] > 80.);
        let from = values(DEVICE, &[(WIDTH, 80.)]);
        let moved = output_x(&settings, i) - output_x(&from, i);
        assert!((moved - [-20., 20.][i]).abs() < 1.);
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        let mut turned = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let PanelEvent::Turn { knobs, .. } = event {
                turned.extend(knobs.into_iter().map(|(id, _)| id));
            }
        }
        assert!(!turned.is_empty() && turned.iter().all(|&id| id == WIDTH));
    }
    assert!((found[0] - found[1]).abs() < 0.01);
}

/// A quiet Mid puts the tips so near the ground that a place in the window is the end of the fan.
#[gpui::test]
fn a_tip_at_the_end_of_the_fan_can_be_pulled_further_out(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[]);
    let params = parameters(&panels, cx);
    for (swap, mid) in [(0., -72.), (1., -72.), (0., -95.9)] {
        for (i, key) in WIDTH_KEYS.into_iter().enumerate() {
            let changes = [(SWAP, swap), (MID, mid), (SIDE, 0.), (WIDTH, 100.)];
            test_parts::set(&panels, DEVICE, &changes, cx);
            let outward = if (i == 0) == (swap == 0.) { -5. } else { 5. };
            for (by, wanted) in [(outward, 199.0..=200.), (-outward, 0.0..=1.)] {
                let (_, to) = drag(cx, key, by);
                let width = cx.read(|cx| params.read(cx).value(WIDTH));
                assert!(
                    wanted.contains(&width),
                    "{swap}, {mid}, {key}, {by}: {width}"
                );
                cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
                test_parts::set(&panels, DEVICE, &changes, cx);
            }
        }
    }
}

#[gpui::test]
fn a_closed_fan_opens_to_either_side(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[(WIDTH, 0.)]);
    let params = parameters(&panels, cx);
    for (side, by) in [-32., 32.].into_iter().enumerate() {
        test_parts::set(&panels, DEVICE, &[(WIDTH, 0.)], cx);
        assert!(cx.debug_bounds(WIDTH_KEYS[0]).is_none());
        let (_, to) = drag(cx, WIDTH_KEYS[1], by);
        let settings = cx.read(|cx| params.read(cx).values().clone());
        assert!(settings[&WIDTH] > 0.);
        assert!((output_x(&settings, side) - by).abs() < 1.);
        // To the left, the line of the other input is under the hand, and its grip shows the pull.
        assert!((center(cx, WIDTH_KEYS[side]).x - to.x).abs() <= px(1.));
        assert!(cx.debug_bounds(WIDTH_KEYS[0]).is_some());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    }
}

#[gpui::test]
fn every_grip_stays_under_the_hand(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[]);
    let params = parameters(&panels, cx);
    for (balance, width, invert_left, invert_right, swap) in [
        (0., 100., 0., 0., 0.),
        (-60., 70., 0., 0., 1.),
        (60., 75., 0., 0., 0.),
        (0., 100., 1., 1., 0.),
        (-60., 120., 0., 1., 1.),
        (60., 115., 1., 0., 0.),
        (0., 8., 0., 0., 0.),
    ] {
        let changes = [
            (BALANCE, balance),
            (WIDTH, width),
            (INVERT_LEFT, invert_left),
            (INVERT_RIGHT, invert_right),
            (SWAP, swap),
        ];
        let from_settings = values(DEVICE, &changes);
        for by in [-15., -3., 5., 21.] {
            for (i, key) in WIDTH_KEYS.into_iter().chain([BALANCE_KEY]).enumerate() {
                test_parts::set(&panels, DEVICE, &changes, cx);
                let (_, to) = drag(cx, key, by);
                let settings = cx.read(|cx| params.read(cx).values().clone());
                // At an end of the knob it stays behind, and the line with it.
                let is_at_end = i != 2 && [0., 200.].contains(&settings[&WIDTH]);
                if i == 2 {
                    assert_eq!(settings[&BALANCE], balance + f64::from(by));
                    assert_eq!(settings[&WIDTH], width);
                } else {
                    assert_eq!(settings[&BALANCE], balance);
                    let moved = output_x(&settings, i) - output_x(&from_settings, i);
                    let missing = (moved - by).abs();
                    assert!(
                        missing < 1. || is_at_end,
                        "{changes:?}, tip {i}, {by}: {moved}"
                    );
                }
                if !is_at_end {
                    let missing = (center(cx, key).x - to.x).abs();
                    assert!(missing <= px(1.), "{key}, {changes:?}, {by}");
                }
                cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
            }
        }
    }
}

#[gpui::test]
fn the_name_of_balance_stands_above_its_rail(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[]);
    for balance in [-100., 0., 100.] {
        test_parts::set(&panels, DEVICE, &[(BALANCE, balance)], cx);
        let (rail, name) = (center(cx, BALANCE_KEY), center(cx, "tag-Balance"));
        assert!(
            (rail.y - name.y - px(13.)).abs() <= px(2.),
            "{rail:?}, {name:?}"
        );
        assert!((rail.x - name.x).abs() < px(80.));
    }
}

/// A side turned over closes at the ground, where both ends are one axis.
#[gpui::test]
fn a_side_turned_over_closes_under_the_hand(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[]);
    let params = parameters(&panels, cx);
    for (id, swap, key, by) in [
        (INVERT_LEFT, 0., WIDTH_KEYS[0], -24.),
        (INVERT_RIGHT, 0., WIDTH_KEYS[1], 24.),
        (INVERT_LEFT, 1., WIDTH_KEYS[0], 24.),
    ] {
        test_parts::set(&panels, DEVICE, &[(id, 1.), (SWAP, swap)], cx);
        let (from, to) = drag(cx, key, by);
        assert_eq!(cx.read(|cx| params.read(cx).value(WIDTH)), 0.);
        assert!(
            (center(cx, key).x - to.x).abs() <= px(2.),
            "{from:?}, {to:?}"
        );
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    }
}

#[gpui::test]
fn a_tip_can_be_pulled_shut_and_open_again(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[(WIDTH, 100.)]);
    let params = parameters(&panels, cx);
    for (i, outward) in [-1., 1.].into_iter().enumerate() {
        test_parts::set(&panels, DEVICE, &[(WIDTH, 100.)], cx);
        let key = WIDTH_KEYS[i];
        let first = output_x(&values(DEVICE, &[]), i);
        let (from, _) = drag(cx, key, -first - 5. * outward);
        assert_eq!(cx.read(|cx| params.read(cx).value(WIDTH)), 0.);
        // One grip is there for both, and the one in the hand can be the other one.
        assert!(cx.debug_bounds(WIDTH_KEYS[0]).is_none());

        let to = from + place(-20. * outward, 0.);
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        paint(cx);
        let now = cx.read(|cx| params.read(cx).values().clone());
        assert!(now[&WIDTH] > 0. && now[&WIDTH] < 100.);
        assert!((output_x(&now, i) - (first - 20. * outward)).abs() < 1.);
        assert!((center(cx, key).x - to.x).abs() <= px(1.));
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    }
}

#[gpui::test]
fn a_tip_pulled_past_the_closed_fan_stays_there(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[]);
    let params = parameters(&panels, cx);
    for (balance, i, inward) in [(80., 0, 1.), (-80., 1, -1.)] {
        test_parts::set(&panels, DEVICE, &[(BALANCE, balance)], cx);
        let (from, _) = drag(cx, WIDTH_KEYS[i], 8. * inward);
        let mut last = 100.;
        for n in 2..=24_u8 {
            let to = from + place(8. * inward * f32::from(n), 0.);
            cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
            paint(cx);
            let now = cx.read(|cx| params.read(cx).value(WIDTH));
            assert!(now <= last, "{balance}, {n}: {last} to {now}");
            last = now;
        }
        assert_eq!(last, 0.);
        cx.simulate_mouse_up(from, MouseButton::Left, Modifiers::none());
    }
}

#[gpui::test]
fn what_does_nothing_is_quiet_and_says_why(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[]);
    let params = parameters(&panels, cx);
    let low = test_parts::tone_at(-12., 60.);
    let high = test_parts::tone_at(-15., 1700.);
    let sound = move |frame| {
        let [a, b] = low(frame);
        let [c, d] = high(frame);
        [a + c + 0.1, b + d - 0.05]
    };
    for base in [&[][..], &[(MONO, 1.)], &[(CHANNEL, 1.)], &[(CHANNEL, 2.)]] {
        test_parts::set(&panels, DEVICE, base, cx);
        let played = bench(base).play(24_000, &sound, None);
        let changed = [-6., -35., 160., 1., 1., 1., 1., 1., -6., 6., 130., 1.];
        for (id, turn) in (0_u16..).zip(changed) {
            let mut settings = values(DEVICE, base);
            let turn = if settings[&id] == turn { 0. } else { turn };
            settings.insert(id, turn);
            let output = Bench::new(Effect::Gain, &settings).play(24_000, &sound, None);
            let same = played[12_000..]
                .iter()
                .flatten()
                .zip(output[12_000..].iter().flatten())
                .all(|(before, after)| (before - after).abs() < 1e-6);
            let reason = cx.read(|cx| params.read(cx).note(id).and_then(|note| note.quiet));
            assert_eq!(reason.is_some(), same, "{base:?}, knob {id}");
            if same {
                let expected = if base[0].0 == MONO {
                    t!("Has no effect in Mono")
                } else {
                    t!("Needs both channels")
                };
                assert_eq!(reason, Some(expected));
            }
        }
    }
}

#[gpui::test]
fn live_gain_moves_the_bars_fan_and_correlation_and_keeps_the_song_peaks(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[]);
    let live = cx.read(|cx| {
        let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
        panel.family.as_ref().unwrap().1.clone()
    });
    let picture = |cx: &mut VisualTestContext| {
        paint(cx);
        cx.read(|cx| {
            let live = live.read(cx);
            (
                live.kept.made_of(1),
                live.kept.made_of(2),
                live.kept.made_of(4)[0],
            )
        })
    };
    let mut bench = bench(&[]);
    for _ in 0..2 {
        bench.play(4_096, &tone(-18.), None);
        tell(&panels, &bench, cx);
    }
    let (_, song_fan, _) = picture(cx);
    assert_eq!(song_fan[BINS], 1.);
    let high = cx.read(|cx| live.read(cx).shown().own::<Gain>().readings.high.unwrap());
    assert!(high.into_iter().all(|peak| (db(peak) + 18.).abs() < 0.1));
    bench.stand(9_600, &silence);
    tell(&panels, &bench, cx);
    let (_, resting_fan, resting_correlation) = picture(cx);
    assert_eq!(&resting_fan[..BINS], &song_fan[..BINS]);
    assert_eq!(resting_fan[BINS], 0.5);

    let tone = tone(-6.);
    let sound = move |frame| {
        let sample = tone(frame)[0];
        [sample, -0.5 * sample]
    };
    bench.stand(4_096, &sound);
    tell(&panels, &bench, cx);
    let (bars, live_fan, correlation) = picture(cx);
    let [left_in, right_in, left_out, right_out] = bars[..4] else {
        panic!("two bars for each side");
    };
    assert!(left_in > right_in && right_in > 0.);
    assert!(left_out > right_out && right_out > 0.);
    // It begins empty, without the shape of the song.
    let directions = live_fan[..BINS].iter().filter(|&&bin| bin > 0.);
    assert_eq!(directions.count(), 1);
    assert_eq!(live_fan[BINS], 1.);
    assert!((correlation + 1.).abs() < 1e-6);
    cx.read(|cx| {
        let shown = live.read(cx).shown();
        let own = shown.own::<Gain>();
        assert!(own.is_live && !shown.song.is_playing);
        assert_eq!(own.readings.high, Some(high));
    });

    bench.stand(9_600, &silence);
    tell(&panels, &bench, cx);
    let (bars, fan, correlation) = picture(cx);
    assert_eq!(bars[..4], [0.; 4]);
    assert_eq!(&fan[..BINS], &live_fan[..BINS]);
    assert_eq!(fan[BINS], 0.5);
    assert_eq!(correlation, resting_correlation);
    cx.read(|cx| {
        let shown = live.read(cx).shown();
        let own = shown.own::<Gain>();
        assert!(!own.is_live);
        assert_eq!(own.readings.correlation, None);
        assert_eq!(own.readings.high, Some(high));
    });
    for _ in 0..10 {
        bench.stand(1_440, &silence);
        let (_, wants) = live.update(cx, |live, cx| bench.tell(|news| live.hear(news, cx)));
        assert!(!wants.pictures);
    }
}

#[gpui::test]
fn at_rest_nothing_is_drawn(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[]);
    let live = cx.read(|cx| {
        let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
        panel.family.as_ref().unwrap().1.clone()
    });
    let made = |cx: &mut VisualTestContext| -> [usize; 5] {
        paint(cx);
        cx.read(|cx| std::array::from_fn(|n| live.read(cx).kept.times_made(n)))
    };
    let initial = made(cx);
    assert!(initial.iter().all(|&n| n > 0));
    let changes = [(BALANCE, -40.)];
    test_parts::set(&panels, DEVICE, &changes, cx);
    let mut expected = initial;
    expected[SETTINGS] += 1;
    assert_eq!(made(cx), expected);

    let mut bench = bench(&changes);
    for _ in 0..10 {
        tell(&panels, &bench, cx);
        assert_eq!(made(cx), expected);
    }
    for _ in 0..2 {
        bench.play(4096, &tone(-6.), None);
        tell(&panels, &bench, cx);
    }
    assert_ne!(made(cx), expected);
    bench.stand(9_600, &silence);
    tell(&panels, &bench, cx);
    let stopped = made(cx);
    for _ in 0..10 {
        bench.stand(480, &silence);
        tell(&panels, &bench, cx);
        assert_eq!(made(cx), stopped);
    }
    assert_eq!(cx.update(|w, cx| w.simulate_next_frame(cx)), 0);
}

#[gpui::test]
fn a_pull_that_escape_ends_leaves_no_step(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[]);
    let params = parameters(&panels, cx);
    let before = cx.read(|cx| params.read(cx).values().clone());
    for (id, key) in [
        (BALANCE, BALANCE_KEY),
        (WIDTH, WIDTH_KEYS[0]),
        (WIDTH, WIDTH_KEYS[1]),
    ] {
        let mut events = cx.events(&panels);
        let (_, to) = drag(cx, key, 10.);
        assert_ne!(cx.read(|cx| params.read(cx).value(id)), before[&id]);
        panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        paint(cx);
        assert_eq!(cx.read(|cx| params.read(cx).values().clone()), before);
        let mut last = None;
        while let Ok(event) = events.try_recv() {
            assert!(!matches!(&event, PanelEvent::Turn { finished: true, .. }));
            last = Some(event);
        }
        assert_eq!(
            last,
            Some(PanelEvent::LetGo {
                slot: 7,
                knobs: vec![id],
            })
        );
    }
}

fn looks() -> [Look; 3] {
    [
        Look::default(),
        Look {
            values: &[(MONO, 1.)],
            ..Look::default()
        },
        Look {
            values: &[(CHANNEL, 1.)],
            ..Look::default()
        },
    ]
}

#[gpui::test]
fn every_number_of_the_gain_has_one_home(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::dynamics::gain::tests::every_number_of_the_gain_has_one_home";
    homes::every_number_has_one_home(TEST, DEVICE, &GAIN, &looks(), cx);
    let (panels, cx) = open(cx, &[]);
    let params = parameters(&panels, cx);
    let mut order = Vec::new();
    for _ in 0..24 {
        let focused = cx.update(|w, cx| {
            Parameters::tab(&[&params], false, w, cx);
            params.read(cx).focused(w)
        });
        if let Some(id) = focused {
            if order.first() == Some(&id) {
                break;
            }
            order.push(id);
        }
    }
    assert_eq!(
        order,
        [
            LEVEL,
            BALANCE,
            WIDTH,
            BASS_MONO,
            MONO,
            CHANNEL,
            MID,
            SWAP,
            INVERT_LEFT,
            INVERT_RIGHT,
            DC_FILTER,
            SIDE,
        ]
    );
}

#[gpui::test]
fn nothing_of_the_gain_vanishes_without_retina(cx: &mut TestAppContext) {
    let mut looks = looks().to_vec();
    looks.push(Look {
        values: &[(WIDTH, 0.), (BALANCE, -40.)],
        ..Look::default()
    });
    homes::nothing_vanishes_without_retina(DEVICE, &GAIN, &looks, cx);
}

#[gpui::test]
fn the_words_fit_in_both_languages(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::dynamics::gain::tests::the_words_fit_in_both_languages";
    if !in_each_language(TEST, &["en", "zh-Hans"]) {
        return;
    }
    let (panels, cx) = open(
        cx,
        &[
            (LEVEL, -96.),
            (MID, -96.),
            (SIDE, -95.9),
            (BASS_MONO, 499.9),
        ],
    );
    let params = parameters(&panels, cx);
    let fits = |name: &str, needed, room: f32| {
        assert!(
            needed <= room * 0.95,
            "{name} needs {needed} and has {room}"
        );
    };
    for (id, text, size, inset) in [
        (MONO, t!("Mono"), 13., 10.),
        (SWAP, t!("Swap Channels"), 11., 5.),
        (INVERT_LEFT, t!("Invert L"), 11., 5.),
        (INVERT_RIGHT, t!("Invert R"), 11., 5.),
        (DC_FILTER, t!("DC Filter"), 11., 5.),
    ] {
        fits(
            text,
            width(text, size),
            room(&format!("knob-{id}"), cx) - 2. * inset,
        );
    }
    let channel = Effect::Gain.parameter(CHANNEL).unwrap();
    // Not the arrows on the keyboard.
    assert_eq!(value_of(channel, 1.), t!("Left" as channel));
    assert_eq!(value_of(channel, 2.), t!("Right" as channel));
    for i in 0..3 {
        let name = value_of(channel, channel.value_of(i));
        fits(
            &name,
            width(&name, 11.),
            room(&format!("tab-7-{i}"), cx) - 20.,
        );
    }
    for id in [MID, SIDE] {
        let (name, value) = cx.read(|cx| {
            let p = params.read(cx);
            (p.name(id), p.says(id))
        });
        let needed = width(name, 11.) + 4. + width(&value, 11.);
        fits(name, needed, room(&format!("knob-{id}"), cx) - 12.);
    }
    for (id, value, available) in [
        (LEVEL, "−95.9 dB", 150.),
        (BALANCE, "−99.9 %", 126.),
        (WIDTH, "199.9 %", 138.),
        (BASS_MONO, "499.9 Hz", 122.),
    ] {
        let name = name_of(Effect::Gain.parameter(id).unwrap());
        fits(name, width(name, 12.).max(width(value, 14.)), available);
    }
    let warning = t!("Gets quieter in mono");
    fits(
        warning,
        width(t!("Correlation"), 12.) + 8. + width(warning, 11.),
        CORRELATION.2,
    );
    fits(t!("Peak Change"), width(t!("Peak Change"), 12.), 100.);
    fits("peak change", width("−96.0 dB", 25.), PEAK_CHANGE.2 - 100.);
    fits("correlation", width("−100", 12.) + 3., CORRELATION_VALUE.2);
}

#[gpui::test]
fn the_song_begins_without_the_fan_of_the_count_in(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[]);
    let fan = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
            let own = panel.own::<Gain>(cx);
            let sides = own.bins.iter().filter(|&&bin| bin > 0.).count();
            (own.is_live, sides)
        })
    };
    let mut bench = bench(&[]);
    tell(&panels, &bench, cx);
    bench.count_in(4_096, &|frame| [tone(-6.)(frame)[0], 0.]);
    tell(&panels, &bench, cx);
    assert_eq!(fan(cx), (true, 1));
    bench.count_in(9_600, &silence);
    tell(&panels, &bench, cx);
    assert_eq!(fan(cx), (false, 1));
    bench.count_in(4_096, &|frame| [tone(-6.)(frame)[0], 0.]);
    tell(&panels, &bench, cx);
    bench.play(4_096, &|frame| [0., tone(-6.)(frame)[0]], None);
    tell(&panels, &bench, cx);
    assert_eq!(fan(cx), (true, 1));
}
