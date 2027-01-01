//! The window of the Delay against the echoes of the engine.

use super::grips::{carrier, feedback, wet};
use super::pictures::{MOST_POINTS, at_rest, beside, count};
use super::walls::{REST, ruler};
use super::*;
use crate::effect_panel::tests::center;
use crate::ui_tests::automation::in_each_language;
use family::example::tests::open_example;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use moss_audio_engine::Transport;
use std::time::Instant;

pub(super) const DEVICE: Face = Face::Fx(Effect::Delay);

/// A Delay with these numbers and else as it is when it is new.
pub(super) fn values(own: &[(u16, f64)]) -> BTreeMap<u16, f64> {
    let new = Effect::Delay.parameters().iter();
    let mut values: BTreeMap<_, _> = new.map(|p| (p.id, p.default)).collect();
    values.extend(own.iter().copied());
    values
}

fn walls(own: &[(u16, f64)]) -> Walls {
    Walls::new(&values(own), 120.)
}

/// All presets of ours, with these numbers changed.
pub(super) fn presets(own: &[(u16, f64)]) -> Vec<(String, BTreeMap<u16, f64>)> {
    let preset = |preset: &InstrumentPreset| {
        let mut all = values(&[]);
        all.extend(preset.to_sound().unwrap().knobs);
        all.extend(own.iter().copied());
        (preset.name.clone(), all)
    };
    let all: Vec<_> = DEVICE.presets().iter().map(preset).collect();
    assert_eq!(all.len(), 13);
    all
}

fn at_rest_view(walls: &Walls) -> View {
    View::new(walls.span_ms, walls.lanes.into())
}

#[test]
fn the_dense_benchmark_uses_a_preset_with_the_most_walls() {
    let counts: Vec<_> = presets(&[])
        .into_iter()
        .map(|(name, knobs)| (name, Walls::new(&knobs, 120.).echoes.len()))
        .collect();
    let (_, dense) = counts
        .iter()
        .find(|(name, _)| name == DENSE_PRESET)
        .expect("a factory preset");
    for (name, count) in &counts {
        assert!(
            dense >= count,
            "{DENSE_PRESET} has {dense} walls, {name} has {count}"
        );
    }
}

pub(super) fn open<'a>(
    cx: &'a mut TestAppContext,
    family: &'static Family,
    own: &[(u16, f64)],
) -> (Entity<Panels>, Entity<Panel>, &'a mut VisualTestContext) {
    let (panels, cx) = open_example(cx, DEVICE, family);
    set(&panels, &values(own), cx);
    let panel = cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone());
    (panels, panel, cx)
}

fn set(panels: &Entity<Panels>, values: &BTreeMap<u16, f64>, cx: &mut VisualTestContext) {
    panels.update(cx, |panels, cx| panels.set_values(7, values, cx));
    hear(panels, 120., cx);
}

fn hear(panels: &Entity<Panels>, bpm: f64, cx: &mut VisualTestContext) {
    let heard = BTreeMap::new();
    let mut news = News::quiet(&heard);
    news.song.bpm = bpm;
    panels.update(cx, |panels, cx| panels.hear(7, &news, cx));
    paint(cx);
}

pub(super) fn paint(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

fn note<T>(panel: &Entity<Panel>, id: u16, cx: &VisualTestContext, read: impl Fn(&Note) -> T) -> T {
    cx.read(|cx| {
        let note = panel.read(cx).parameters.read(cx).note(id);
        read(note.unwrap_or(&Note::default()))
    })
}

fn value(panel: &Entity<Panel>, id: u16, cx: &VisualTestContext) -> f64 {
    cx.read(|cx| panel.read(cx).parameters.read(cx).value(id))
}

/// What the window shows now.
fn scene(panel: &Entity<Panel>, cx: &VisualTestContext) -> Scene {
    cx.read(|cx| {
        let panel = panel.read(cx);
        let (_, live) = panel.family.as_ref().unwrap();
        panel.own::<Delay>(cx).scene(&live.read(cx).shown())
    })
}

fn looks() -> [homes::Look; 3] {
    [&[][..], &[(SYNC, 0.)], &[(DUAL, 1.)]].map(|values| homes::Look {
        values,
        ..homes::Look::default()
    })
}

#[gpui::test]
fn every_number_of_the_delay_has_one_place(cx: &mut TestAppContext) {
    const TEST: &str =
        "effect_panel::family::delay::tests::every_number_of_the_delay_has_one_place";
    homes::every_number_has_one_home(TEST, DEVICE, &DELAY, &looks(), cx);
}

#[gpui::test]
fn nothing_of_the_delay_vanishes_without_retina(cx: &mut TestAppContext) {
    homes::nothing_vanishes_without_retina(DEVICE, &DELAY, &looks(), cx);
}

/// Two controls that lie on each other cannot both be pressed, and no name leaves its place.
#[gpui::test]
fn no_two_controls_of_the_delay_overlap(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::family::delay::tests::no_two_controls_of_the_delay_overlap";
    if !in_each_language(TEST, &["en", "zh-Hans"]) {
        return;
    }
    let longest = [
        (NOTE, 9.),
        (DUAL, 1.),
        (RIGHT_NOTE, 12.),
        (FEEDBACK, 110.),
        (OFFSET, -50.),
        (LOW_CUT, 880.),
        (HIGH_CUT, 12_000.),
        (MODULATION, 100.),
        (CHARACTER, ANALOG),
        (DUCKING, 24.),
        (DUCKING_RELEASE, 2000.),
    ];
    let free = [(SYNC, 0.), (TIME, 1.), (DUAL, 1.), (RIGHT_TIME, 2000.)];
    for own in [&[][..], &longest, &free] {
        let (_, _, cx) = open(cx, &DELAY, own);
        let window = cx.debug_bounds("effect-7").unwrap();
        let fixed = ["effect-power", "effect-close", "preset-name"];
        let fixed = fixed.into_iter().chain(["preset-previous", "preset-next"]);
        let knobs = (0..25).map(|id| format!("knob-{id}"));
        let names: Vec<_> = fixed.map(String::from).chain(knobs).collect();
        let all = names.iter().filter_map(|name| {
            let bounds = cx.debug_bounds(name.clone().leak())?;
            Some((bounds, name))
        });
        let all: Vec<_> = all.collect();
        // Character has tabs, and a time and its note are at one place.
        assert_eq!(all.len(), 26);
        for (n, (one, name)) in all.iter().enumerate() {
            let is_inside = window.contains(&one.origin) && window.contains(&one.bottom_right());
            assert!(is_inside, "{name} leaves the window");
            for (other, other_name) in &all[n + 1..] {
                // The name and the value of a time go over the button beside its ring.
                let beside = ["knob-0 knob-1", "knob-0 knob-2"];
                let beside = [beside, ["knob-16 knob-17", "knob-16 knob-18"]].concat();
                if beside.contains(&format!("{name} {other_name}").as_str()) {
                    continue;
                }
                let both = one.intersect(other).size;
                // A dial keeps room for a long name, and the button beside it lies on that.
                let is_dial = [one, other].iter().any(|it| it.size.height > px(100.));
                let least = px(if is_dial { 12. } else { 0.5 });
                let is_free = both.width < least || both.height < px(0.5);
                assert!(
                    is_free,
                    "{name} {one:?} and {other_name} {other:?} with {own:?}"
                );
            }
        }
    }
}

#[gpui::test]
fn the_milliseconds_follow_the_tempo_and_the_note_stays(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx, &DELAY, &[(DUAL, 1.)]);
    let also = |id, cx: &VisualTestContext| note(&panel, id, cx, |note| note.also.clone().unwrap());
    let says = |cx: &VisualTestContext| {
        cx.read(|cx| {
            let params = panel.read(cx).parameters.read(cx);
            [NOTE, RIGHT_NOTE].map(|id| params.says(id))
        })
    };
    let notes = says(cx);
    for bpm in [120., 90.] {
        hear(&panels, bpm, cx);
        let times = delay_times(&|id| value(&panel, id, cx), bpm);
        let drawn = [NOTE, RIGHT_NOTE].map(|id| also(id, cx));
        assert_eq!(drawn, times.map(ms), "at {bpm}");
        assert_eq!(says(cx), notes);
    }
    // L/R Offset moves one side, and only that one says another time.
    let before = also(NOTE, cx);
    set(&panels, &values(&[(DUAL, 1.), (OFFSET, 50.)]), cx);
    let times = delay_times(&|id| value(&panel, id, cx), 120.);
    assert_eq!(also(NOTE, cx), ms(times[0]));
    assert!(times[0] < times[1] || also(NOTE, cx) != before);
}

#[gpui::test]
fn left_and_right_can_be_typed(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx, &DELAY, &[(OFFSET, 20.)]);
    let says = |cx: &VisualTestContext| note(&panel, OFFSET, cx, |note| note.says.clone());
    assert_eq!(says(cx).as_deref(), Some("L 20 %"));
    let typed = |text: &str| {
        note(&panel, OFFSET, cx, |note| note.typed.clone()).and_then(|typed| typed(text))
    };
    for (text, wanted) in [
        ("L 20 %", Some(20.)),
        ("r20", Some(-20.)),
        ("R 12.5", Some(-12.5)),
        // The number of the song goes the usual way.
        ("-20", None),
        ("", None),
        ("左", None),
    ] {
        assert_eq!(typed(text), wanted, "{text}");
    }
    for (value, wanted) in [(0., "0 %"), (-20., "R 20 %"), (-12.5, "R 13 %")] {
        set(&panels, &values(&[(OFFSET, value)]), cx);
        assert_eq!(says(cx).as_deref(), Some(wanted));
    }
    let tip = note(&panel, OFFSET, cx, |note| note.tip.clone());
    assert_eq!(tip.as_deref(), Some("L/R Offset R 12.5 %"));
    // The side that it names is the one that comes earlier.
    let [left, right] = walls(&[(OFFSET, 20.)]).times;
    assert!(left < right, "{left} and {right}");
}

#[gpui::test]
fn time_change_is_quiet_with_a_machine_and_can_still_be_chosen(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx, &DELAY, &[]);
    let quiet = |id, cx: &VisualTestContext| note(&panel, id, cx, |note| note.quiet);
    assert_eq!(quiet(TIME_CHANGE, cx), None);
    for machine in [TAPE, ANALOG] {
        set(&panels, &values(&[(CHARACTER, machine)]), cx);
        assert_eq!(quiet(TIME_CHANGE, cx), Some("Tape and Analog always glide"));
    }
    let at = center(cx, "knob-9");
    cx.simulate_click(at, Modifiers::none());
    paint(cx);
    assert!(
        cx.debug_bounds("option-1").is_some(),
        "the list of a quiet number does not open"
    );
}

/// What has no effect says so, and what has one does not.
#[gpui::test]
fn a_number_without_effect_says_why(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx, &DELAY, &[]);
    let mut quiet = |own: &[(u16, f64)]| {
        set(&panels, &values(own), cx);
        let ids = (0..25).filter(|id| {
            let note = |cx: &App| {
                let panel = panel.read(cx).parameters.read(cx);
                panel.note(*id).and_then(|note| note.quiet)
            };
            cx.read(note).is_some()
        });
        ids.collect::<Vec<_>>()
    };
    let none = [(DUAL, 1.), (MODULATION, 20.), (DUCKING, 6.)];
    assert_eq!(quiet(&none), [] as [u16; 0]);
    let all = [(DUAL, 0.), (MODULATION, 0.), (DUCKING, 0.)];
    assert_eq!(quiet(&all), [RATE, RIGHT_NOTE, RIGHT_TIME, DUCKING_RELEASE]);
    // A tape sways without Modulation.
    let tape = quiet(&[&all[..], &[(CHARACTER, TAPE)]].concat());
    assert!(!tape.contains(&RATE), "{tape:?}");
}

/// What the device makes of 20 ms of a tone: how loud it is at each of these times, in decibels.
/// The tone is so quiet that the device does not have to hold it.
fn rings(own: &[(u16, f64)], side: usize, times: &[f64]) -> Vec<f64> {
    const RATE: f64 = 48_000.;
    const TONE: usize = 960;
    let (mut device, _) = moss_effects::create(Effect::Delay, RATE, own);
    let end = times.last().unwrap() + 50.;
    let mut left = vec![0.; (end * RATE / 1000.) as usize / 512 * 512 + 512];
    for (n, x) in left[..TONE].iter_mut().enumerate() {
        *x = 0.05 * (std::f64::consts::TAU * 1000. * n as f64 / RATE).sin() as f32;
    }
    let energy = |sound: &[f32]| sound.iter().map(|x| f64::from(x * x)).sum::<f64>();
    let whole = energy(&left);
    let mut right = left.clone();
    let transport = Transport {
        playing: false,
        bpm: 120.,
        position_beats: 0.,
        time_signature: (4, 4),
        bar_start_beats: 0.,
        bar: 0,
        position_samples: 0,
        continuous_samples: 0,
        loop_beats: None,
    };
    for (left, right) in left.chunks_mut(512).zip(right.chunks_mut(512)) {
        device.process(&transport, &[], Instant::now(), left, right);
    }
    let sound = [left, right].into_iter().nth(side).unwrap();
    let loud = |ms: &f64| {
        let at = (ms * RATE / 1000.) as usize;
        10. * (energy(&sound[at - 24..at + TONE + 48]) / whole).log10()
    };
    times.iter().map(loud).collect()
}

/// The walls stand where the sound of the device comes, and as high.
#[test]
fn the_walls_are_the_sound_of_the_device() {
    for own in [
        &[(FEEDBACK, 60.), (WIDTH, 100.)][..],
        &[(FEEDBACK, 70.), (PING_PONG, 1.), (WIDTH, 100.)],
        &[(FEEDBACK, 50.), (DUAL, 1.), (WIDTH, 60.), (OFFSET, -30.)],
    ] {
        let plain = [
            (DRY, 0.),
            (WET, 80.),
            (LOW_CUT, 20.),
            (HIGH_CUT, 20_000.),
            (MODULATION, 0.),
            (DIFFUSION, 0.),
            (DRIVE, 0.),
            (DUCKING, 0.),
        ];
        let own = [&plain[..], own].concat();
        let walls = walls(&own);
        let view = at_rest_view(&walls);
        let mut seen = 0;
        for (side, all) in walls.own.iter().enumerate() {
            let all = &all[..all.len().min(5)];
            let times: Vec<_> = all.iter().map(|own| own.ms).collect();
            for (own, sounds) in all.iter().zip(rings(&own, side, &times)) {
                let ((x, y), _) = pictures::crest(own, side, &walls, view);
                let lean = f64::from(x) - view.x(own.ms);
                assert!((0. ..=34.).contains(&lean), "{lean}");
                let high = (view.floor(side) - f64::from(y)) / (view.height() + view.back());
                let drawn = 60. * (high - 1.);
                assert!(
                    (drawn - sounds).abs() < 1.,
                    "{:.0} ms sounds {sounds:.1} dB, drawn {drawn:.1} dB: {own:?}",
                    own.ms
                );
                seen += 1;
            }
        }
        assert!(seen >= 8, "{seen}");
    }
}

#[test]
fn own_echoes_are_the_echoes_of_the_engine() {
    for (name, values) in presets(&[(WIDTH, 100.)]) {
        let walls = Walls::new(&values, 120.);
        for side in [0, 1] {
            let echoes = walls.echoes.iter().filter(|echo| echo.side == side);
            let echoes: Vec<_> = echoes.collect();
            assert!(!echoes.is_empty(), "{name}");
            assert_eq!(walls.own[side].len(), echoes.len(), "{name}, side {side}");
            for (own, echo) in walls.own[side].iter().zip(echoes) {
                assert!((own.ms - echo.ms).abs() < 1e-6, "{name}: {own:?}, {echo:?}");
                let away = own.gain_db - echo.gain_db;
                assert!(away.abs() < 0.01, "{name}: {own:?}, {echo:?}");
                assert_eq!((own.low_hz, own.high_hz), (echo.low_hz, echo.high_hz));
            }
        }
    }
    // With less Width each side also has what comes across from the other one.
    for (name, values) in presets(&[(WIDTH, 50.)]) {
        let walls = Walls::new(&values, 120.);
        for (side, own) in walls.own.iter().enumerate() {
            for own in own {
                let is_it = |echo: &&moss_effects::Echo| {
                    echo.side == side && (echo.ms - own.ms).abs() < 1e-6
                };
                let echo = walls.echoes.iter().find(is_it);
                let echo = echo.unwrap_or_else(|| panic!("{name}: no echo {own:?}"));
                // At the same time something can come across, too.
                assert!(
                    echo.gain_db > own.gain_db - 0.01,
                    "{name}: {own:?}, {echo:?}"
                );
            }
        }
    }
}

#[test]
fn one_lane_when_both_sides_are_the_same() {
    let lanes = |own: &[(u16, f64)]| walls(own).lanes;
    assert_eq!(lanes(&[]), 1);
    assert_eq!(lanes(&[(PING_PONG, 1.)]), 2);
    assert_eq!(lanes(&[(OFFSET, 5.)]), 2);
    assert_eq!(lanes(&[(DUAL, 1.), (NOTE, 10.), (RIGHT_NOTE, 10.)]), 1);
    assert_eq!(lanes(&[(DUAL, 1.), (NOTE, 10.), (RIGHT_NOTE, 11.)]), 2);
    assert_eq!(lanes(&[(PING_PONG, 1.), (WIDTH, 0.)]), 1);
    // And then all echoes are on both sides.
    for (name, values) in presets(&[]) {
        let walls = Walls::new(&values, 120.);
        if walls.lanes == 1 {
            let side = |side| {
                let echoes = walls.echoes.iter().filter(move |echo| echo.side == side);
                echoes
                    .map(|echo| (echo.ms, echo.gain_db))
                    .collect::<Vec<_>>()
            };
            assert_eq!(side(0), side(1), "{name}");
        }
    }
}

#[test]
fn no_wall_begins_before_its_time() {
    for (name, values) in presets(&[(DIFFUSION, 100.)]) {
        let walls = Walls::new(&values, 120.);
        let view = at_rest_view(&walls);
        let all = pictures::walls(&walls, view, 0);
        assert!(!all.is_empty());
        for wall in all {
            let (x, _) = wall.feet[0];
            let times = walls.echoes.iter().map(|echo| view.x(echo.ms) as f32);
            assert!(times.into_iter().any(|time| time == x), "{name}: {x}");
            for stroke in wall.at_rest(100., true) {
                let left = stroke.points.iter().map(|point| point.0);
                let left = left.fold(f32::MAX, f32::min);
                assert!(left > x - 0.01, "{name}: {left} before {x}");
            }
        }
    }
}

fn drawn_points(values: &BTreeMap<u16, f64>) -> (usize, usize) {
    let walls = Walls::new(values, 120.);
    let view = at_rest_view(&walls);
    let taken = beside(&walls, view, 4.);
    let all = pictures::walls(&walls, view, taken);
    (all.len(), taken + count(&at_rest(&walls, view, &all, true)))
}

#[test]
fn at_most_5000_points() {
    let extremes = [
        vec![(SYNC, 0.), (TIME, 1.), (FEEDBACK, 110.)],
        vec![(SYNC, 0.), (TIME, 1.), (FEEDBACK, 110.), (DIFFUSION, 100.)],
        vec![(FEEDBACK, 110.), (DIFFUSION, 100.), (PING_PONG, 1.)],
        vec![
            (FEEDBACK, 110.),
            (DIFFUSION, 100.),
            (DUAL, 1.),
            (WIDTH, 50.),
            (NOTE, 0.),
        ],
    ];
    let extremes = extremes
        .into_iter()
        .map(|own| ("an extreme".to_owned(), values(&own)));
    for (name, values) in presets(&[]).into_iter().chain(extremes) {
        let (count, points) = drawn_points(&values);
        assert!(points <= MOST_POINTS, "{name}: {points} in {count} walls");
        assert!(count > 0, "{name}");
    }
    // The outline of an echo is never what is left out.
    let (count, _) = drawn_points(&values(&[(SYNC, 0.), (TIME, 1.), (FEEDBACK, 110.)]));
    assert_eq!(count, 32);
}

#[test]
fn input_or_wet_0_leaves_no_wall() {
    for id in [INPUT, WET] {
        let walls = walls(&[(id, 0.), (PING_PONG, 1.)]);
        assert!(walls.own.iter().all(Vec::is_empty));
        let view = at_rest_view(&walls);
        assert!(pictures::walls(&walls, view, 0).is_empty());
        assert!(pictures::falling(&walls, None, view, true).is_empty());
        // The ruler still says when they would come.
        assert!(view.x(walls.first()[1]) <= REST);
        // And both echoes of the grips have a place on the floor.
        for (side, passes) in [(0, 0), carrier(&walls, &walls, view)] {
            let own = walls.after(side, passes);
            let ((_, y), _) = pictures::crest(&own, side, &walls, view);
            assert_eq!(f64::from(y), view.floor(side));
        }
    }
}

#[test]
fn the_ruler_has_the_bars_of_the_song() {
    let says = |own: &[(u16, f64)], bar: f64| {
        let walls = walls(own);
        let marks = ruler(&walls, at_rest_view(&walls), bar).into_iter();
        let marks = marks.filter(|mark| !mark.says.is_empty());
        marks.map(|mark| (mark.ms, mark.says)).collect::<Vec<_>>()
    };
    let free = says(&[(SYNC, 0.), (TIME, 300.), (FEEDBACK, 40.)], 4.);
    for (ms, says) in &free[1..] {
        let number: f64 = says.split(' ').next().unwrap().parse().unwrap();
        let unit = if says.ends_with("ms") { 1. } else { 1000. };
        assert!((number * unit - ms).abs() < 0.01, "{says} at {ms}");
    }
    let bars = |bar: f64| {
        let all = says(&[(NOTE, 10.), (FEEDBACK, 80.)], bar).into_iter();
        let bars = all.filter(|(_, says)| says.contains("bar"));
        bars.collect::<Vec<_>>()
    };
    // A quarter has 500 ms.
    let first = |bar: f64| bars(bar)[0].clone();
    assert_eq!(first(4.), (2000., "1 bar".to_owned()));
    assert_eq!(first(3.), (1500., "1 bar".to_owned()));
    let short = says(&[(NOTE, 3.), (FEEDBACK, 20.)], 4.);
    assert!(short.len() > 3, "{short:?}");
    for (ms, says) in &short[1..] {
        let (above, below) = says.split_once('/').expect("a part of a whole note");
        let [above, below] = [above, below].map(|it| it.parse::<f64>().unwrap());
        assert!((above / below * 2000. - ms).abs() < 1e-6, "{says} at {ms}");
    }
}

/// The numbers and the height of a wall are each other's way back.
#[test]
fn a_height_is_the_level_that_has_it() {
    for (name, values) in presets(&[]) {
        let walls = Walls::new(&values, 120.);
        let view = at_rest_view(&walls);
        let late = carrier(&walls, &walls, view);
        for loudness in [wet(&walls, view), feedback(&walls, view, late)] {
            for value in [0., 0.5, 5., 30., 80., 100.] {
                let back = loudness.value(loudness.y(value)).unwrap();
                assert!((back - value).abs() < 1e-6, "{name}: {value} and {back}");
            }
        }
    }
}

/// So far below the ground a hand still turns Feedback down to 0, while the grip waits above it.
#[test]
fn the_last_of_feedback_lies_below_the_ground() {
    let (_, cloud) = presets(&[]).swap_remove(11);
    let walls = Walls::new(&cloud, 120.);
    let view = at_rest_view(&walls);
    let late = carrier(&walls, &walls, view);
    assert_eq!(
        late,
        (0, 10),
        "the eleventh echo, 30 dB below the first one"
    );
    let loudness = feedback(&walls, view, late);
    let below = |value| loudness.y(value) - view.floor(0);
    assert!((below(70.) + 34.1).abs() < 0.1, "{}", below(70.));
    assert!((below(42.1) - 5.9).abs() < 0.1, "{}", below(42.1));
    assert!((below(0.) - 24.).abs() < 1e-9);
    let silent = walls.with(FEEDBACK, 42.1).after(0, 10);
    assert!(silent.gain_db < -60.);
}

/// The grip of Feedback stays on the echo of the press when more of them come.
#[test]
fn the_grip_of_feedback_keeps_its_echo_when_others_come() {
    for ping in [0., 1.] {
        let own = [(PING_PONG, ping), (FEEDBACK, 40.)];
        let at_press = walls(&own);
        let view = at_rest_view(&at_press);
        let more = at_press.with(FEEDBACK, 90.);
        assert!(more.own[0].len() > at_press.own[0].len() + 2);
        let late = carrier(&at_press, &more, view);
        assert_eq!(late, carrier(&at_press, &at_press, view));
        // After the pull it goes to one that is later.
        assert!(carrier(&more, &more, at_rest_view(&more)).1 > late.1);
    }
}

/// One moves the pointer away from a grip and sees where the grip is then.
pub(super) fn pull_grip(
    grip: &'static str,
    by: (f32, f32),
    cx: &mut VisualTestContext,
) -> (Pos, Pos) {
    let at = center(cx, grip);
    let to = at + point(px(by.0), px(by.1));
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    paint(cx);
    (to, center(cx, grip) - to)
}

pub(super) fn let_go(at: Pos, cx: &mut VisualTestContext) {
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    paint(cx);
}

/// While a hand pulls, the grip and with it the picture are below it, with each of our presets.
#[gpui::test]
fn each_grip_of_the_delay_stays_under_the_hand(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx, &DELAY, &[]);
    // The scales of the next preset are there at once.
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let across = [(-20., 0.), (-7., 0.), (7., 0.), (30., 0.)];
    let up = [(0., -25.), (0., -8.), (0., 8.), (0., 20.)];
    let grips = [
        ("time", NOTE, across),
        ("time", TIME, across),
        ("right-time", RIGHT_NOTE, across),
        ("right-time", RIGHT_TIME, across),
        ("wet", WET, up),
        ("feedback", FEEDBACK, up),
        ("cut-6", LOW_CUT, up),
        ("cut-7", HIGH_CUT, up),
    ];
    let width =
        |it: &(String, BTreeMap<u16, f64>)| ["Drum Ping", "Guitar Dual"].contains(&it.0.as_str());
    let narrow = presets(&[(WIDTH, 50.)]).into_iter().filter(width);
    let mut missed = Vec::new();
    let mut there = [0; 8];
    for (name, own) in presets(&[]).into_iter().chain(narrow) {
        for (n, (grip, id, ways)) in grips.iter().enumerate() {
            let mut own = own.clone();
            own.insert(SYNC, f64::from(u8::from(![TIME, RIGHT_TIME].contains(id))));
            if TIMES[1].contains(id) {
                own.insert(DUAL, 1.);
            }
            for by in ways {
                set(&panels, &own, cx);
                let before = value(&panel, *id, cx);
                let (to, beside) = pull_grip(grip, *by, cx);
                // The highest point of a wall is at another frequency when it grows.
                let (off, aside) = match by.0 {
                    0. => (beside.y, beside.x),
                    _ => (beside.x, beside.y),
                };
                let [off, aside] = [off, aside].map(|it| f32::from(it).abs());
                let scene = scene(&panel, cx);
                let now = value(&panel, *id, cx);
                let_go(to, cx);
                if off <= 0.5 && aside < 3. {
                    there[n] += 1;
                    continue;
                }
                let p = &Effect::Delay.parameters()[usize::from(*id)];
                let unit = p.to_unit(now);
                // A number has no more to give, or the ruler ends.
                let is_done = !(0.0005..0.9995).contains(&unit);
                let x = scene
                    .view
                    .x(scene.set.first()[usize::from(TIMES[1].contains(id))]);
                let is_full = TIMES.concat().contains(id) && x >= REST - 0.5;
                let is_nearest = p.items().is_some_and(|items| {
                    let side = usize::from(*id == RIGHT_NOTE);
                    let time = |note: usize| {
                        let moved = scene.set.times_with(*id, note as f64)[side];
                        ((moved - scene.set.times[side]) * scene.view.speed) as f32
                    };
                    // No other note is nearer. A grip is drawn on whole pixels.
                    (0..items.len())
                        .all(|note| (time(note) + f32::from(beside.x)).abs() >= off - 0.51)
                });
                // The wall stood or stands on the floor, or it is as high as it gets.
                let is_flat = [WET, FEEDBACK].contains(id) && {
                    let at_press = Walls::new(&own, 120.);
                    let (side, passes) = match *id {
                        WET => (0, 0),
                        _ => carrier(&at_press, &scene.set, scene.view),
                    };
                    [&at_press, &scene.set].iter().any(|walls| {
                        let gain_db = walls.after(side, passes).gain_db;
                        gain_db <= -60. || gain_db > 0.
                    })
                };
                if !(is_done || is_full || is_nearest || is_flat && now != before) {
                    missed.push(format!(
                        "{name}, {grip} {id} by {by:?}: {beside:?} at {now}"
                    ));
                }
            }
        }
    }
    assert!(missed.is_empty(), "{there:?}\n{}", missed.join("\n"));
    // Notes lie too far from each other to be right below the hand.
    let least = |n: usize| if n == 0 || n == 2 { 1 } else { 30 };
    assert!((0..8).all(|n| there[n] >= least(n)), "{there:?}");
}

#[gpui::test]
fn wet_and_feedback_come_back_from_0(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx, &DELAY, &[]);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    for ping in [0., 1.] {
        for (grip, id) in [("wet", WET), ("feedback", FEEDBACK)] {
            set(&panels, &values(&[(PING_PONG, ping)]), cx);
            // All the way down, and off the stage.
            let (to, _) = pull_grip(grip, (0., 130.), cx);
            let_go(to, cx);
            assert_eq!(value(&panel, id, cx), 0., "{grip}");
            let (to, _) = pull_grip(grip, (0., -50.), cx);
            let_go(to, cx);
            let now = value(&panel, id, cx);
            // So high above the floor the first echo has −40 dB.
            assert!(now > 1., "{grip} only came to {now}");
        }
    }
    // Without an echo on the stage nothing says how loud the next one would be.
    set(&panels, &values(&[(INPUT, 0.)]), cx);
    for (grip, id) in [("wet", WET), ("feedback", FEEDBACK)] {
        let before = value(&panel, id, cx);
        let (to, _) = pull_grip(grip, (0., -30.), cx);
        let_go(to, cx);
        assert_eq!(value(&panel, id, cx), before, "{grip}");
    }
    // At Wet 0 the whole stage is empty, and still Wet comes back.
    set(
        &panels,
        &values(&[(WET, 0.), (DRY, 0.), (FEEDBACK, 0.)]),
        cx,
    );
    let (to, _) = pull_grip("wet", (0., -50.), cx);
    let_go(to, cx);
    assert!(value(&panel, WET, cx) > 1.);
}

#[gpui::test]
fn lanes_split_only_if_the_pull_changes_a_time(cx: &mut TestAppContext) {
    let both = [(SYNC, 0.), (DUAL, 1.), (TIME, 300.), (RIGHT_TIME, 300.)];
    let (panels, panel, cx) = open(cx, &DELAY, &both);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let split = |cx: &VisualTestContext| scene(&panel, cx).view.split;
    set(&panels, &values(&both), cx);
    assert_eq!(split(cx), 0.);
    let (to, _) = pull_grip("wet", (0., -10.), cx);
    assert_eq!(split(cx), 0.);
    let_go(to, cx);
    let speed = scene(&panel, cx).view.speed;
    let (to, _) = pull_grip("right-time", (20., 0.), cx);
    assert_eq!(split(cx), 1., "two times and one lane");
    assert_eq!(
        scene(&panel, cx).view.speed,
        speed,
        "the ruler moved in the hand"
    );
    // Back at the press the times are the same again, and the lanes wait.
    let back = to - point(px(20.), px(0.));
    cx.simulate_mouse_move(back, MouseButton::Left, Modifiers::none());
    paint(cx);
    assert_eq!(scene(&panel, cx).set.lanes, 1);
    assert_eq!(split(cx), 1., "the lanes became one in the hand");
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    paint(cx);
    let_go(to, cx);
    assert_eq!(split(cx), 1.);
    // Somebody else makes the sides one while a hand has Wet: the lanes wait for it.
    let at = center(cx, "wet");
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    let to = at + point(px(0.), px(-6.));
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    paint(cx);
    let mut own = values(&both);
    own.insert(WIDTH, 0.);
    set(&panels, &own, cx);
    assert_eq!(split(cx), 1.);
    let_go(to, cx);
    paint(cx);
    assert_eq!(split(cx), 0.);
}

/// They would be gone for one picture, until the lanes begin to part.
#[gpui::test]
fn the_right_echoes_are_there_before_the_lanes_part(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx, &DELAY, &[]);
    set(&panels, &values(&[(PING_PONG, 1.)]), cx);
    let scene = scene(&panel, cx);
    assert_eq!(scene.view.split, 0.);
    let all = super::pictures::walls(&scene.heard, scene.view, 0);
    let sides = all.iter().map(|wall| scene.heard.echoes[wall.echo].side);
    assert!(sides.into_iter().any(|side| side == 1));
}

/// A picture is made again only when its numbers change, so they have to have all that is in it.
#[gpui::test]
fn what_one_turns_in_the_delay_is_drawn_again(cx: &mut TestAppContext) {
    let start = [
        (CHARACTER, TAPE),
        (DUAL, 1.),
        (DUCKING, 6.),
        (DIFFUSION, 20.),
        (MODULATION, 30.),
    ];
    let (panels, panel, cx) = open(cx, &DELAY, &start);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let mut draw = |own: &[(u16, f64)]| {
        set(&panels, &values(own), cx);
        let pictures = cx.read(|cx| {
            let (_, live) = panel.read(cx).family.as_ref().unwrap();
            Delay::default().pictures(&live.read(cx).shown(), LAYOUT)
        });
        let drawn = pictures.into_iter().map(|picture| {
            let shapes = (picture.draw)(live::bounds(picture.at));
            (picture.of, format!("{shapes:?}"))
        });
        drawn.collect::<Vec<_>>()
    };
    let before = draw(&start);
    let mut changed = BTreeMap::<u16, usize>::new();
    for p in Effect::Delay.parameters() {
        let now = values(&start)[&p.id];
        let far = if now < p.from_unit(0.6) { 0.9 } else { 0.2 };
        let far = if p.id == CHARACTER {
            ANALOG
        } else {
            p.from_unit(far)
        };
        let turned = [&start[..], &[(p.id, far)]].concat();
        for (n, (old, new)) in before.iter().zip(draw(&turned)).enumerate() {
            let is_same = old.1 == new.1;
            assert!(is_same || old.0 != new.0, "{} and picture {n}", p.name);
            *changed.entry(p.id).or_default() += usize::from(!is_same);
        }
    }
    let without: Vec<_> = changed.iter().filter(|(_, n)| **n == 0).collect();
    // With Sync the free times do nothing, and the others are only heard.
    let ids: Vec<_> = without.into_iter().map(|(id, _)| *id).collect();
    let quiet = [
        TIME,
        TIME_CHANGE,
        RATE,
        RIGHT_TIME,
        FREEZE,
        DUCKING,
        DUCKING_RELEASE,
    ];
    assert_eq!(ids, quiet);
}

/// Nothing is drawn while nothing changes, also when the song plays and is as fast as before.
#[gpui::test]
fn the_delay_rests(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx, &DELAY, &[]);
    let made = |cx: &mut VisualTestContext| {
        paint(cx);
        cx.read(|cx| {
            let (_, live) = panel.read(cx).family.as_ref().unwrap();
            std::array::from_fn::<_, 10, _>(|n| live.read(cx).kept.times_made(n))
        })
    };
    let first = made(cx);
    assert!(first.iter().all(|times| *times > 0), "{first:?}");
    let heard = BTreeMap::new();
    for n in 0..5 {
        let mut news = News::quiet(&heard);
        news.song.bpm = 120.;
        news.song.beat = f64::from(n);
        news.song.is_playing = true;
        news.meters.output = [0.1 * n as f32; 2];
        panels.update(cx, |panels, cx| panels.hear(7, &news, cx));
        assert_eq!(made(cx), first);
    }
}

/// The hand of somebody else on a grip, and on the fields of a card.
#[gpui::test]
fn one_sees_what_somebody_else_holds_in_the_delay(cx: &mut TestAppContext) {
    static ANNA: Family = Family {
        notes: |shown| {
            let mut notes = notes(shown);
            for id in [NOTE, FEEDBACK, WET, LOW_CUT, WIDTH, DUCKING_RELEASE] {
                notes.entry(id).or_default().hand = Some("Anna".into());
            }
            notes
        },
        ..DELAY
    };
    let (_, _, cx) = open(cx, &ANNA, &[]);
    for grip in ["time", "feedback", "wet", "cut-6"] {
        let name = format!("hand-on-{grip}").leak();
        assert!(cx.debug_bounds(name).is_some(), "{grip}");
    }
    assert!(cx.debug_bounds("hand-on-cut-7").is_none());
    for id in [WIDTH, DUCKING_RELEASE] {
        let name = format!("hand-{id}").leak();
        assert!(cx.debug_bounds(name).is_some(), "{id}");
    }
}

#[gpui::test]
fn each_number_of_the_delay_shows_the_hand_of_somebody_else(cx: &mut TestAppContext) {
    static ALL: Family = Family {
        notes: |shown| {
            let mut notes = notes(shown);
            for p in Effect::Delay.parameters() {
                notes.entry(p.id).or_default().hand = Some("Ben".into());
            }
            notes
        },
        ..DELAY
    };
    let (panels, _, cx) = open(cx, &ALL, &[]);
    let mut seen = std::collections::BTreeSet::new();
    for own in [&[][..], &[(SYNC, 0.)], &[(DUAL, 1.)]] {
        set(&panels, &values(own), cx);
        for p in Effect::Delay.parameters() {
            let tag: &'static str = format!("hand-{}", p.id).leak();
            if let Some(tag) = cx.debug_bounds(tag) {
                assert!(tag.size.width > px(20.), "{}", p.name);
                seen.insert(p.id);
            }
        }
    }
    let all: Vec<_> = Effect::Delay.parameters().iter().map(|p| p.id).collect();
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), all);
}

/// On a display without Retina a line of less than a point can fall between two pixels.
#[gpui::test]
fn no_line_of_the_delay_is_thinner_than_a_pixel(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx, &DELAY, &[(PING_PONG, 1.), (DIFFUSION, 60.)]);
    cx.simulate_window_scale_factor_change(cx.window_handle(), 1.);
    hear(&panels, 120., cx);
    assert_eq!(cx.update(|w, _| w.scale_factor()), 1.);
    let scene = scene(&panel, cx);
    let (walls, view) = (&scene.heard, scene.view);
    let all = pictures::walls(walls, view, 0);
    let strokes = [
        pictures::ground(walls, view, 4.),
        pictures::dry(88., view, gpui::white()),
        at_rest(walls, view, &all, true),
        pictures::falling(walls, None, view, true),
        pictures::light(walls, view, &all, &vec![0.1; walls.echoes.len()]),
    ];
    for stroke in strokes.iter().flatten() {
        assert!(stroke.width.is_none_or(|width| width >= 1.));
    }
}

/// So long one frame needs to make the picture of the walls. The number is for the notes of a
/// change and no limit, because the computers of the tests are not as fast as each other.
#[test]
fn the_time_of_one_picture() {
    for (name, own) in presets(&[]) {
        let start = Instant::now();
        for _ in 0..20 {
            let walls = Walls::new(&own, 120.);
            let view = at_rest_view(&walls);
            let all = pictures::walls(&walls, view, beside(&walls, view, 4.));
            let b = live::bounds((0., 0., 796., 212.));
            let drawn = pictures::drawn(b, &at_rest(&walls, view, &all, true));
            assert!(!drawn.is_empty());
        }
        println!("{name}: {:.2} ms", start.elapsed().as_secs_f64() * 50.);
    }
}
