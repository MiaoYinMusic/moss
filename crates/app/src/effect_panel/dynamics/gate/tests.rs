//! The Gate follows the device, and each knob has one place that a hand or a key can reach.

use super::*;
use crate::effect_panel::family::homes::{self, Look};
use crate::effect_panel::tests::center;
use crate::ui_tests::automation::in_each_language;
use bench::{Bench, RATE, Sound as BenchSound, bass, kick, snare};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use pictures::{END, Pulse, Times};
use std::time::Duration;
use test_parts::{paint, parameters, peak, room, silence, tone, width};

const DEVICE: Face = Face::Fx(Effect::Gate);

fn values(changes: &[(u16, f64)]) -> Values {
    test_parts::values(DEVICE, changes)
}

#[test]
fn the_gate_forgets_its_history_and_max_with_the_same_device() {
    let mut gate = Gate::default();
    let mut bench = Bench::new(Effect::Gate, &values(&[]));
    bench.tell(|news| gate.hear(news, Open::default()));
    bench.play(4096, &tone(-6.), None);
    bench.tell(|news| gate.hear(news, Open::default()));
    assert!(gate.pass.last.is_some() && gate.pass.max.is_some());
    bench.play(4096, &tone(-6.), None);

    bench.stand(4096, &silence);
    gate.forget();
    bench.controls.begin_history();
    bench.tell(|news| gate.hear(news, Open::default()));
    assert!(gate.pass.highest_level().is_none());
    assert!(gate.pass.max.is_none() && gate.pass.now.is_none());
}

/// Each shortest time with each longest one, in both modes, with a side chain and without.
fn extremes(range: f64) -> impl Iterator<Item = (Values, bool)> {
    (0..64).map(move |n| {
        let pick = |bit: u32, [a, b]: [f64; 2]| if n >> bit & 1 == 0 { a } else { b };
        let values = values(&[
            (THRESHOLD, -20.),
            (HYSTERESIS, 6.),
            (RANGE, range),
            (MODE, pick(0, [0., 1.])),
            (ATTACK, pick(1, [0.1, 200.])),
            (HOLD, pick(2, [0., 2000.])),
            (RELEASE, pick(3, [1., 3000.])),
            (LOOKAHEAD, pick(4, [0., 2.])),
        ]);
        (values, n >> 5 == 1)
    })
}

#[test]
fn the_example_opens_and_closes_like_the_device() {
    for (values, key) in extremes(18.) {
        let samples = pictures::example(&values, key);
        let times = Times::of(&values);
        let pulse = Pulse::new(&values, key);
        let input = move |frame| tone(pulse.input(frame as f64 / RATE))(frame);
        let side = move |frame| tone(pulse.detector(frame as f64 / RATE))(frame);
        let side = key.then_some(&side as &BenchSound);
        let mut bench = Bench::new(Effect::Gate, &values);
        let late = bench.controls.latency() as usize;
        let frame = |x: f32, before| {
            let time = times.at(x.clamp(FROM, FROM + EXAMPLE));
            let time = pulse.sample_time(time, before, RATE);
            (time * RATE).round() as usize + late
        };
        let out = bench.play(frame(FROM + EXAMPLE, false) + 1, &input, side);
        assert_eq!(samples.iter().filter(|(x, _)| *x == END).count(), 2);
        for (x, drawn) in samples {
            // What the eye can tell apart: one point to each side, and one in the height.
            let near = frame(x - 1., x - 1. <= END)..=frame(x + 1., x + 1. < END);
            let levels = out[near].iter().map(|&[l, r]| decibels(l.hypot(r)));
            let [low, high] = levels.fold([f32::INFINITY, f32::NEG_INFINITY], |[low, high], db| {
                [low.min(db), high.max(db)]
            });
            let y = |db| HIGH * down(db, 72.);
            let (drawn, range) = (y(decibels(drawn.output)), y(high) - 1.0..=y(low) + 1.);
            let what = format!("{values:?}, key {key}, x {x}");
            assert!(range.contains(&drawn), "{what}: {drawn} outside {range:?}");
        }
    }
}

#[test]
fn the_grip_of_a_time_stands_on_the_line() {
    for (values, key) in extremes(18.).chain(extremes(80.)) {
        let samples = pictures::example(&values, key);
        for grip in &grip_places(&values, 72., key)[3..] {
            let (x, y) = (f32::from(grip.x), f32::from(grip.y));
            let near = samples.iter().filter(|(at, _)| (at - x).abs() <= 1.);
            let line = near.map(|(_, slice)| height(decibels(slice.output).into(), 72.).min(175.));
            let [top, foot] = line.fold([f32::INFINITY, 0.], |[a, b], y| [a.min(y), b.max(y)]);
            let what = format!("{values:?}, key {key}, x {x}");
            assert!(
                (top - 1. ..=foot + 1.).contains(&y),
                "{what}: {y} outside {top} to {foot}"
            );
        }
    }
}

#[test]
fn the_transfer_is_where_the_device_plays_a_steady_tone() {
    for mode in [0., 1.] {
        let values = values(&[
            (THRESHOLD, -20.),
            (HYSTERESIS, 8.),
            (RANGE, 18.),
            (MODE, mode),
            (ATTACK, 1.),
            (HOLD, 0.),
            (RELEASE, 10.),
        ]);
        let levels = Levels::of(&values);
        for (threshold, start) in [(levels.threshold, -50.), (levels.close, -10.)] {
            for input in [-15., -24., -40.] {
                let mut bench = Bench::new(Effect::Gate, &values);
                bench.play(4_800, &tone(start), None);
                bench.play(9_600, &tone(input), None);
                let heard = peak(&bench.play(480, &tone(input), None));
                let [(x, y), (end, out)] = pictures::segments(levels, threshold, 72.)
                    .find(|[(x, _), (end, _)]| *x < input && input < *end)
                    .expect("a part of the drawn line at this level");
                let drawn = y + (input - x) * (out - y) / (end - x);
                assert!(
                    (heard - drawn).abs() < 0.2,
                    "{mode} {threshold} {input}: {heard} vs {drawn}"
                );
            }
        }
    }
}

#[test]
fn the_strip_says_open_only_where_nothing_is_taken_away() {
    let reading = |range, db| {
        let values = values(&[(THRESHOLD, -20.), (RANGE, range), (RELEASE, 10.)]);
        let mut bench = Bench::new(Effect::Gate, &values);
        bench.play(9_600, &tone(db), None);
        let heard = peak(&bench.play(480, &tone(db), None));
        [db as f32, heard as f32, (db - heard) as f32, db as f32]
    };
    let run = history::Run {
        is_now: true,
        columns: vec![
            (0., reading(18., -10.)),
            (0.01, reading(0.9, -30.)),
            (0.02, [0., -1., 1., 0.]),
            (0.03, reading(1.1, -30.)),
            (0.04, reading(18., -10.)),
        ],
    };
    let spans: Vec<_> = pictures::open_spans(&run).collect();
    assert_eq!(spans.len(), 2);
    for ((from, to), (left, right)) in spans.into_iter().zip([(0., 0.02), (0.04, 0.05)]) {
        assert!((from - left).abs() < 1e-6 && (to - right).abs() < 1e-6);
    }
}

#[test]
fn the_dot_shows_one_moment_and_the_number_the_most() {
    let mut bench = Bench::new(Effect::Gate, &values(&[(THRESHOLD, -20.), (RANGE, 18.)]));
    let mut pass = Pass::default();
    let hear = |bench: &Bench, pass: &mut Pass| {
        bench.tell(|news| {
            pass.hear(
                news,
                |now| [now.level, now.reduction],
                |reading| reading.output,
            )
        });
    };
    hear(&bench, &mut pass);
    bench.play(9_600, &tone(-40.), None);
    bench.play(9_600, &tone(-12.), None);
    hear(&bench, &mut pass);
    let Now {
        level,
        reduction,
        most,
    } = pass.now.unwrap();
    assert!(
        (level + 12.).abs() < 0.1 && reduction < 0.1,
        "{level} {reduction}"
    );
    assert!((most - 18.).abs() < 0.1);
}

fn green(changes: &[(u16, f64)], sound: &BenchSound, key: Option<&BenchSound>) -> Vec<f32> {
    let mut bench = Bench::new(Effect::Gate, &values(changes));
    let mut gate = Gate::default();
    for _ in 0..90 {
        bench.play(1_600, sound, key);
        bench.tell(|news| gate.hear(news, Open::default()));
    }
    let lines = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = lines.clone();
    let draw = move |piece: &Piece<4>, _| {
        let columns = piece.runs().into_iter().flat_map(|run| run.columns);
        seen.borrow_mut()
            .extend(columns.map(|(_, levels)| levels[OUTPUT]));
        Vec::new()
    };
    for piece in gate.pass.history.pieces((0., 0., 800., 1.), &[], draw) {
        (piece.draw)(Rect::default());
    }
    lines.take()
}

#[test]
fn with_listen_on_the_green_line_is_the_sound_without_listen() {
    for (mode, sound, key) in [
        (0., &snare as &BenchSound, None),
        (1., &bass as &BenchSound, Some(&kick as &BenchSound)),
    ] {
        let values = [
            (THRESHOLD, -22.),
            (HYSTERESIS, 6.),
            (RANGE, 9.),
            (MODE, mode),
            (ATTACK, 50.),
            (RELEASE, 120.),
        ];
        let heard = green(&values, sound, key);
        let monitoring = green(&[&values[..], &[(LISTEN, 1.)]].concat(), sound, key);
        assert!(heard.len() > 350);
        assert_eq!(heard.len(), monitoring.len());
        // Nobody has said what was taken before the first slice, which fills two columns.
        let both = heard.iter().zip(&monitoring).skip(2);
        let mut off: Vec<_> = both.map(|(a, b)| (a - b).abs()).collect();
        off.sort_by(f32::total_cmp);
        // A peak can come anywhere in its slice. The greatest slope of these poles, divided by
        // the minimum gain, permits at most 2.5 dB over two slices of 256 frames.
        let [most, all] = [off[off.len() * 95 / 100], off[off.len() - 1]];
        assert!(most < 0.8 && all < 2.6, "{mode}: {most} and {all} dB away");
    }
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    changes: &[(u16, f64)],
) -> (Entity<Panels>, &'a mut VisualTestContext) {
    test_parts::open(cx, DEVICE, &GATE, changes)
}

fn set(panels: &Entity<Panels>, changes: &[(u16, f64)], cx: &mut VisualTestContext) {
    test_parts::set(panels, DEVICE, changes, cx);
}

#[gpui::test]
fn the_gate_shows_live_open_closed_and_then_a_dash(cx: &mut TestAppContext) {
    const POINT: usize = 22;
    let changes = [
        (THRESHOLD, -20.),
        (RANGE, 18.),
        (ATTACK, 0.1),
        (HOLD, 0.),
        (RELEASE, 10.),
    ];
    let (panels, cx) = open(cx, &changes);
    let mut bench = Bench::new(Effect::Gate, &values(&changes));
    let show = |bench: &Bench, cx: &mut VisualTestContext| {
        panels.update(cx, |panels, cx| bench.tell(|news| panels.hear(7, news, cx)));
        paint(cx);
        assert!(cx.debug_bounds("gate-state").is_some());
        assert!(cx.debug_bounds("reduction").is_some());
        cx.read(|cx| {
            let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
            let live = panel.family.as_ref().unwrap().1.read(cx);
            assert!(!live.shown().song.is_playing);
            let now = panel.own::<Gate>(cx).pass.now;
            let word = state(false, now.map(|now| now.most)).0;
            let number = parts::reduction::text(now.map(|now| now.most), true);
            let dot = (!live.kept.shapes(POINT).is_empty()).then(|| live.kept.made_of(POINT)[0]);
            (word, number, dot)
        })
    };
    for (db, word, reduction) in [
        (-12., t!("Open" as gate), "0.0"),
        (-40., t!("Closed" as gate), "−18.0"),
    ] {
        // The number also covers the opening or closing transient in its first picture.
        bench.stand(4_800, &tone(db));
        show(&bench, cx);
        bench.stand(4_800, &tone(db));
        let (says, number, dot) = show(&bench, cx);
        assert_eq!(says, word);
        assert_eq!(number, t!("{db} dB", db = reduction));
        assert!((dot.unwrap() - db).abs() < 0.1);
    }
    bench.stand(9_600, &silence);
    let (word, number, dot) = show(&bench, cx);
    assert_eq!((word, number.as_str(), dot), ("—", "—", None));
}

#[gpui::test]
fn a_low_threshold_shows_108_decibels(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[(THRESHOLD, -58.), (HYSTERESIS, 12.)]);
    let seen = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            panels
                .read(cx)
                .get(7)
                .unwrap()
                .panel
                .read(cx)
                .scale(SEEN, cx)
        })
    };
    for _ in 0..60 {
        if seen(cx) == 108. {
            break;
        }
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.update(|w, cx| w.simulate_next_frame(cx));
        paint(cx);
    }
    assert_eq!(seen(cx), 108.);
    assert_eq!(every(seen(cx)), 18.);
    // A curve can go there, too, and a line that one hears may not stand below the picture.
    for (stands, curve, seen) in [(-58., -20., 108.), (-20., -58., 108.), (-20., -30., 72.)] {
        set(&panels, &[(THRESHOLD, stands), (HYSTERESIS, 12.)], cx);
        let heard = values(&[(THRESHOLD, curve), (HYSTERESIS, 12.)]);
        let bench = Bench::new(Effect::Gate, &heard);
        panels.update(cx, |panels, cx| bench.tell(|news| panels.hear(7, news, cx)));
        cx.read(|cx| {
            let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
            let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
            assert_eq!(shown.heard[&THRESHOLD], curve);
            assert_eq!(Gate::default().scales(&shown), [(SEEN, seen)]);
        });
    }
    let edge = values(&[(THRESHOLD, -58.), (HYSTERESIS, 2.)]);
    assert_eq!(Levels::of(&edge).span(), 72.);
    assert_eq!([every(89.9), every(90.1)], [12., 18.]);
}

fn grip(id: u16) -> &'static str {
    format!("gate-{id}").leak()
}

#[gpui::test]
fn every_grip_stays_under_the_hand(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[]);
    let params = parameters(&panels, cx);
    let none = Modifiers::none();
    for mode in [0., 1.] {
        for id in GRIPS {
            for travel in [-4., 4.] {
                let base = [
                    (THRESHOLD, -20.),
                    (HYSTERESIS, 12.),
                    (RANGE, 10.),
                    (ATTACK, 5.),
                    (HOLD, 100.),
                    (RELEASE, 100.),
                    (MODE, mode),
                ];
                set(&panels, &base, cx);
                let before = cx.read(|cx| params.read(cx).values().clone());
                let from = center(cx, grip(id));
                let by = if [ATTACK, HOLD, RELEASE].contains(&id) {
                    place(travel, 0.)
                } else {
                    place(0., travel)
                };
                cx.simulate_mouse_down(from, MouseButton::Left, none);
                cx.simulate_mouse_move(from + by, MouseButton::Left, none);
                paint(cx);
                let off = center(cx, grip(id)) - from - by;
                let off = if by.x == px(0.) { off.y } else { off.x };
                let after = cx.read(|cx| params.read(cx).values().clone());
                cx.simulate_mouse_up(from + by, MouseButton::Left, none);
                let changed: Vec<_> = GRIPS
                    .into_iter()
                    .filter(|id| before[id] != after[id])
                    .collect();
                assert_eq!(changed, [id], "{mode} {id} {travel}");
                assert!(off.abs() < px(1.), "{mode} {id} {travel}: {off:?}");
            }
        }
    }
}

#[gpui::test]
fn range_beyond_the_edge_turns_from_its_true_number(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[]);
    let params = parameters(&panels, cx);
    let from = center(cx, grip(RANGE));
    let none = Modifiers::none();
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    // Move far enough to begin a drag in GPUI, then return to one point of travel.
    cx.simulate_mouse_move(from + place(0., -5.), MouseButton::Left, none);
    cx.simulate_mouse_move(from + place(0., -1.), MouseButton::Left, none);
    paint(cx);
    let now = cx.read(|cx| params.read(cx).value(RANGE));
    assert!((now - (80. - 72. / 136.)).abs() < 0.001, "{now}");
    assert_eq!(center(cx, grip(RANGE)), from);
    cx.simulate_mouse_up(from + place(0., -1.), MouseButton::Left, none);
}

#[gpui::test]
fn both_lines_at_one_place_can_still_be_pulled_apart(cx: &mut TestAppContext) {
    let base = [(THRESHOLD, -20.), (HYSTERESIS, 0.)];
    let (panels, cx) = open(cx, &base);
    let params = parameters(&panels, cx);
    let none = Modifiers::none();
    for (id, bar, press, travel) in [
        (THRESHOLD, false, -3., -6.),
        (HYSTERESIS, false, 3., 6.),
        (THRESHOLD, true, 0., -6.),
        (HYSTERESIS, true, 0., 6.),
    ] {
        set(&panels, &base, cx);
        let at = center(cx, grip(id));
        let from = if bar { at } else { at + place(175., press) };
        let to = from + place(0., travel);
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        let changed: Vec<_> = cx.read(|cx| {
            base.into_iter()
                .filter(|&(id, val)| params.read(cx).value(id) != val)
                .map(|(id, _)| id)
                .collect()
        });
        assert_eq!(changed, [id], "bar {bar}");
    }
    let [above, below] = rail_targets(100., 108.);
    assert_eq!(above.1 + above.3, 104.);
    assert_eq!(below.1, 104.);
}

#[gpui::test]
fn only_the_beat_of_now_is_drawn_again_and_at_rest_nothing(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[]);
    let live = cx.read(|cx| {
        let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
        panel.family.as_ref().unwrap().1.clone()
    });
    const ALL: usize = 26;
    let mut before = [0; ALL];
    let mut made = |cx: &mut VisualTestContext| -> Vec<usize> {
        paint(cx);
        let kept = |id| cx.read(|cx| live.read(cx).kept.times_made(id));
        assert_eq!(kept(ALL), 0);
        let now = std::array::from_fn(kept);
        let last = std::mem::replace(&mut before, now);
        (0..ALL).filter(|&id| now[id] != last[id]).collect()
    };
    assert_eq!(made(cx).len(), ALL);
    set(&panels, &[(ATTACK, 30.)], cx);
    assert_eq!(made(cx), [20]);

    let mut bench = Bench::new(Effect::Gate, &values(&[(ATTACK, 30.)]));
    let tell = |bench: &Bench, cx: &mut VisualTestContext| {
        panels.update(cx, |p, cx| bench.tell(|news| p.hear(7, news, cx)));
    };
    tell(&bench, cx);
    bench.at = 30_000;
    bench.play(1_600, &tone(-12.), None);
    tell(&bench, cx);
    assert!(!made(cx).is_empty());
    bench.play(1_600, &tone(-25.), None);
    tell(&bench, cx);
    assert_eq!(made(cx), [2, 9, 11, 22]);
    bench.stand(9_600, &silence);
    tell(&bench, cx);
    assert!(!made(cx).is_empty());
    for _ in 0..10 {
        bench.stand(1_600, &silence);
        tell(&bench, cx);
        assert!(made(cx).is_empty());
    }
    assert_eq!(cx.update(|w, cx| w.simulate_next_frame(cx)), 0);
}

#[gpui::test]
fn a_pull_that_escape_ends_leaves_no_step(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, &[]);
    let params = parameters(&panels, cx);
    let none = Modifiers::none();
    let before = cx.read(|cx| params.read(cx).values().clone());
    for id in GRIPS {
        let mut events = cx.events(&panels);
        let from = center(cx, grip(id));
        let to = from + place(7., 7.);
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        assert_ne!(cx.read(|cx| params.read(cx).value(id)), before[&id]);
        panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        paint(cx);
        assert_eq!(cx.read(|cx| params.read(cx).values().clone()), before);
        let mut last = None;
        while let Ok(event) = events.try_recv() {
            assert!(
                !matches!(&event, PanelEvent::Turn { finished: true, .. }),
                "{event:?}"
            );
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
    [&[][..], &[(FILTER, 1.)], &[(MODE, 1.)]].map(|values| Look {
        values,
        ..Look::default()
    })
}

#[gpui::test]
fn every_number_of_the_gate_has_one_home(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::dynamics::gate::tests::every_number_of_the_gate_has_one_home";
    homes::every_number_has_one_home(TEST, DEVICE, &GATE, &looks(), cx);
}

#[gpui::test]
fn nothing_of_the_gate_vanishes_without_retina(cx: &mut TestAppContext) {
    let mut looks = looks().to_vec();
    looks.extend([
        Look {
            values: &[(THRESHOLD, -58.), (HYSTERESIS, 12.)],
            ..Look::default()
        },
        Look {
            values: &[(HYSTERESIS, 0.)],
            ..Look::default()
        },
    ]);
    homes::nothing_vanishes_without_retina(DEVICE, &GATE, &looks, cx);
}

#[gpui::test]
fn the_words_fit_in_both_languages(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::dynamics::gate::tests::the_words_fit_in_both_languages";
    if !in_each_language(TEST, &["en", "zh-Hans"]) {
        return;
    }
    let (panels, cx) = open(cx, &[(FILTER, 1.), (LISTEN, 1.), (MODE, 1.)]);
    let params = parameters(&panels, cx);
    let fits = |needed: f32, room: f32, what: &str| {
        assert!(
            needed <= room * 0.95,
            "{what} needs {needed}, and has {room}"
        );
    };
    let name = |cx: &mut VisualTestContext, id| cx.read(|cx| params.read(cx).name(id));
    for (id, key, longest, triangle) in [
        (LOW_CUT, "knob-12", "1 kHz", 0.),
        (LOOKAHEAD, "knob-26", "5 ms", 15.),
    ] {
        let needed = width(name(cx, id), 11.) + width(longest, 11.) + 18. + triangle;
        fits(needed, room(key, cx), key);
    }
    let filter = width(t!("Filter 2"), 11.) + width(t!("High Cut"), 11.) + width("20 kHz", 11.);
    fits(
        filter + 39.,
        room("knob-21", cx) + room("knob-22", cx),
        "Filter 2",
    );
    for (key, text, icon) in [
        ("tab-24-0", t!("Gate" as gate), 0.),
        ("tab-24-1", t!("Duck"), 0.),
        ("knob-23", t!("Listen"), 20.),
    ] {
        fits(width(text, 11.) + icon + 8., room(key, cx), key);
    }
    let (start, _, notice_width, _) = notice_frame(LAYOUT);
    let state_width = reduction_frame(LAYOUT).0 - 8. - (start + notice_width);
    for word in [
        t!("Open" as gate),
        t!("Closed" as gate),
        t!("Ducking" as gate),
    ] {
        fits(width(word, 15.), state_width, word);
    }
    let notice = width(t!("Everyone hears the detector"), 11.) + 50.;
    fits(notice, notice_width, "Listen notice");
    // The space is narrower than a letter.
    let number = width(t!("Bar"), 11.) + 4. + width("9", 11.);
    fits(number, PAST / 8., "bar number");
}

#[test]
fn the_grips_of_each_preset_leave_each_other_room() {
    for preset in DEVICE.presets() {
        let sound = preset.to_sound().unwrap();
        let values = with(&values(&[]), &sound.knobs.into_iter().collect::<Vec<_>>());
        let levels = Levels::of(&values);
        for key in [false, true] {
            let grips = grip_places(&values, levels.span(), key);
            for (n, &a) in grips.iter().enumerate() {
                for &b in &grips[n + 1..] {
                    let apart = a - b;
                    assert!(
                        apart.x.abs() >= px(24.) || apart.y.abs() >= px(24.),
                        "{} has overlapping grips at {a:?} and {b:?}",
                        preset.name
                    );
                }
            }
        }
    }
}
