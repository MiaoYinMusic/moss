//! Compare the sounding EQ window with the engine and with the hand.

use super::tests::{AFTER, BAND, BEFORE, SLOT, SoundAt, THRESHOLD, news, open, paint, set, sine};
use super::*;
use crate::effect_panel::drawing::Shape;
use crate::effect_panel::dynamics::bench::{Bench, RATE};
use crate::effect_panel::tests::click;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use moss_effects::{EqChannels, EqCurve};
use std::cell::Cell;
use std::f64::consts::TAU;
use std::time::{Duration, Instant};

const SETTING: usize = 4;
const SUMS: usize = 5;
const STEMS: usize = 6;
const HZ: f64 = 1000.;

fn one_band() -> Vec<(u16, f64)> {
    BANDS
        .map(|band| (band.on, 0.))
        .into_iter()
        .chain([
            (BAND.on, 1.),
            (BAND.kind, 0.),
            (BAND.frequency, HZ),
            (BAND.gain, 0.),
            (BAND.range, -12.),
            (BAND.q, 0.71),
        ])
        .collect()
}

fn tell(panels: &Entity<Panels>, news: &News, cx: &mut VisualTestContext) {
    panels.update(cx, |p, cx| p.hear(SLOT, news, cx));
    paint(cx);
}

fn sounded(level: f32, moved: f32) -> SoundAt {
    let mut bands = [(-120., 0.); 8];
    bands[index(BAND)] = (level, moved);
    SoundAt {
        bands: Some(bands),
        ..SoundAt::default()
    }
}

fn playing<'a>(values: &'a BTreeMap<u16, f64>, ask: &'a SoundAt) -> News<'a> {
    let mut news = news(values, ask);
    news.song.is_playing = true;
    news
}

fn drawn(panel: &Entity<Panel>, n: usize, cx: &VisualTestContext) -> (Rect, Vec<Shape>) {
    cx.read(|cx| {
        let (_, live) = panel.read(cx).family.as_ref().unwrap();
        let kept = &live.read(cx).kept;
        (kept.bounds(n).unwrap(), kept.shapes(n).to_vec())
    })
}

fn near_response(
    frame: Rect,
    shape: &Shape,
    expected: &EqCurve,
    channel: EqChannels,
    frequency: f64,
) {
    let points = drawing::places(shape);
    let x = frame.left() + px(plot::x(frequency) as f32);
    let db = expected.sum(channel, frequency);
    let y = frame.top() + px((139. - 88. * db / 12.) as f32);
    assert!(
        points
            .iter()
            .any(|p| (p.x - x).abs() <= px(2.) && (p.y - y).abs() <= px(2.)),
        "{frequency} Hz, {channel:?}: the line should pass near {x:?}, {y:?} ({db} dB)"
    );
}

#[test]
fn another_song_has_no_old_spectrum_and_keeps_the_analyzer_settings() {
    let values = one_band().into_iter().collect();
    let mut bench = Bench::new(Effect::Eq, &values);
    let mut eq = Eq::default();
    bench.tell(|news| eq.hear(news, Open::default()));
    eq.analyzer = Analyzer::After;
    eq.scale = 24;
    let tone = |frame| [0.5 * (TAU * HZ * frame as f64 / RATE).sin() as f32; 2];
    bench.play(8192, &tone, None);
    bench.tell(|news| eq.hear(news, Open::default()));
    assert!(eq.heard.levels().is_some() && eq.heard.is_live());

    eq.forget();
    assert!(eq.heard.levels().is_none() && !eq.heard.is_live());
    assert!(matches!(eq.analyzer, Analyzer::After));
    assert_eq!(eq.scale, 24);
}

#[gpui::test]
fn a_band_that_follows_moves_its_curve_and_says_how_far(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let mut values = one_band();
    values.extend([(BAND.channels, 1.), (AMOUNT, 50.)]);
    set(&panels, &values, cx);
    let values = values.into_iter().collect();
    let ask = sounded(-20., -4.);
    tell(&panels, &playing(&values, &ask), cx);

    let set = EqCurve::new(
        |id| values.get(&id).copied().unwrap_or(parameter(id).default),
        RATE,
    );
    let mut movement = [0.; 8];
    movement[index(BAND)] = -4.;
    let heard = set.moved(movement);
    let (frame, sums) = drawn(&panel, SUMS, cx);
    let (_, setting) = drawn(&panel, SETTING, cx);
    for frequency in [HZ / 4., HZ, HZ * 4.] {
        near_response(frame, &sums[0], &heard, EqChannels::Left, frequency);
        near_response(frame, &setting[0], &set, EqChannels::Left, frequency);
    }
    assert!(homes::said(cx).contains("Now −4 dB"));

    let (_, stems) = drawn(&panel, STEMS, cx);
    let dot = drawing::places(stems.last().expect("a dot past the stems"));
    let x = frame.left() + px(plot::x(HZ) as f32);
    let y = frame.top() + px(139. + 88. * 4. / 12.);
    assert!(
        dot.iter()
            .any(|p| (p.x - x).abs() <= px(3.5) && (p.y - y).abs() <= px(3.5))
    );

    let ask = sounded(-20., -5.);
    tell(&panels, &playing(&values, &ask), cx);
    let (_, again) = drawn(&panel, SETTING, cx);
    assert_eq!(drawing::places(&setting[0]), drawing::places(&again[0]));

    let lit = drawn(&panel, STEMS, cx).1.len();
    let mut data = cx.read(|cx| panel.read(cx).data.clone());
    data.values = values;
    data.bypassed = true;
    panels.update(cx, |p, cx| p.set_data(vec![data], cx));
    paint(cx);
    let (frame, sums) = drawn(&panel, SUMS, cx);
    near_response(frame, &sums[0], &set, EqChannels::Left, HZ);
    assert!(drawn(&panel, SETTING, cx).1.is_empty());
    assert_eq!(drawn(&panel, STEMS, cx).1.len(), lit - 1, "no dot");
    assert!(!homes::said(cx).contains("Now "));
}

#[gpui::test]
fn a_band_that_is_switched_off_has_no_gain_now(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    for (on, says) in [(1., true), (0., false)] {
        let mut values = one_band();
        values.push((BAND.on, on));
        set(&panels, &values, cx);
        let values = values.into_iter().collect();
        tell(&panels, &playing(&values, &sounded(-20., -4.)), cx);
        assert_eq!(homes::said(cx).contains("Now "), says);
        assert_eq!(!drawn(&panel, STEMS, cx).1.is_empty(), says);
    }
}

#[gpui::test]
fn the_dot_follows_a_frequency_that_automation_moves(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    set(&panels, &one_band(), cx);
    let mut heard: BTreeMap<_, _> = one_band().into_iter().collect();
    heard.insert(BAND.frequency, 4. * HZ);
    tell(&panels, &playing(&heard, &sounded(-20., -6.)), cx);

    let (frame, stems) = drawn(&panel, STEMS, cx);
    let dot = drawing::places(stems.last().expect("a dot past the stems"));
    let x = frame.left() + px(plot::x(4. * HZ) as f32);
    let y = frame.top() + px(139. + 44.);
    assert!(
        dot.iter()
            .any(|p| (p.x - x).abs() <= px(3.5) && (p.y - y).abs() <= px(3.5))
    );
}

#[gpui::test]
fn the_engine_and_the_picture_agree_while_a_band_moves(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let mut values = one_band();
    values.extend([(BAND.threshold, -36.), (BAND.gain, 2.)]);
    set(&panels, &values, cx);
    let values = values.into_iter().collect();
    let mut bench = Bench::new(Effect::Eq, &values);
    let tone = |frame: i64| [(0.5 * (TAU * HZ * frame as f64 / RATE).sin()) as f32; 2];
    bench.tell(|news| tell(&panels, news, cx));
    bench.play(24_000, &tone, None);
    let output = bench.play(4_800, &tone, None);
    let (_, movement) = bench.controls.bands()[index(BAND)];
    assert!((movement + 12.).abs() < 0.1, "{movement} dB");
    let average = output
        .iter()
        .map(|[left, _]| f64::from(*left).powi(2))
        .sum::<f64>()
        / output.len() as f64;
    let measured = 10. * (average / 0.125).log10();
    let heard = EqCurve::new(|id| bench.controls.get(id), RATE)
        .moved(bench.controls.bands().map(|(_, db)| f64::from(db)));
    assert!(
        (heard.sum(EqChannels::Stereo, HZ) - measured).abs() < 0.2,
        "{measured} dB"
    );
    bench.tell(|news| tell(&panels, news, cx));
    let (frame, sums) = drawn(&panel, SUMS, cx);
    near_response(frame, &sums[1], &heard, EqChannels::Stereo, HZ);
    assert!(homes::said(cx).contains("Now −10 dB"));
}

#[gpui::test]
fn minus_120_is_no_level(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    set(&panels, &one_band(), cx);
    let values = BTreeMap::new();
    let marks = |cx: &VisualTestContext| [THRESHOLD, STEMS].map(|n| drawn(&panel, n, cx).1.len());
    let no_level = marks(cx);
    let ask = sounded(-20., -4.);
    tell(&panels, &playing(&values, &ask), cx);
    let live = marks(cx);
    assert!(live[0] > no_level[0] && live[1] > no_level[1]);

    let ask = sounded(-120., 0.);
    tell(&panels, &playing(&values, &ask), cx);
    assert_eq!(marks(cx), no_level);
    assert!(drawn(&panel, SETTING, cx).1.is_empty());
    assert!(!homes::said(cx).contains("Now "));
}

#[gpui::test]
fn the_last_sound_stays_dim_and_still_after_stop(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    set(&panels, &one_band(), cx);
    let mut ask = sounded(-20., -4.);
    ask.before = sine(1000.);
    ask.after = sine(1000.);
    let values = BTreeMap::new();
    let mut news = playing(&values, &ask);
    tell(&panels, &news, cx);
    let lit: [_; 2] = [BEFORE, AFTER].map(|n| drawn(&panel, n, cx).1);
    assert!(lit.iter().all(|shapes| !shapes.is_empty()));
    let live = cx.read(|cx| panel.read(cx).family.as_ref().unwrap().1.clone());

    news.song.is_playing = false;
    news.now += Duration::from_millis(200);
    tell(&panels, &news, cx);
    let dim: [_; 2] = [BEFORE, AFTER].map(|n| drawn(&panel, n, cx).1);
    for (lit, dim) in lit.iter().zip(&dim) {
        assert_eq!(lit.len(), dim.len());
        for (lit, dim) in lit.iter().zip(dim) {
            assert_eq!(drawing::places(lit), drawing::places(dim));
            assert_ne!(format!("{:?}", lit.1), format!("{:?}", dim.1));
        }
    }
    assert!(!homes::said(cx).contains("Now "));
    let count = |cx: &VisualTestContext| {
        cx.read(|cx| [BEFORE, AFTER, SUMS, STEMS].map(|n| live.read(cx).kept.times_made(n)))
    };
    let stopped = count(cx);
    for _ in 0..10 {
        news.now += Duration::from_millis(17);
        tell(&panels, &news, cx);
        assert_eq!(count(cx), stopped);
    }
}

#[gpui::test]
fn off_hides_both_spectra(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let mut ask = sounded(-20., -4.);
    ask.before = sine(1000.);
    ask.after = sine(1000.);
    let values = BTreeMap::new();
    tell(&panels, &playing(&values, &ask), cx);
    for n in [BEFORE, AFTER] {
        assert!(!drawn(&panel, n, cx).1.is_empty());
    }
    click(cx, "analyzer");
    paint(cx);
    click(cx, "option-0");
    paint(cx);
    for n in [BEFORE, AFTER] {
        assert!(drawn(&panel, n, cx).1.is_empty());
    }
}

#[gpui::test]
fn the_shoulders_ride_and_stand_still_in_a_hand(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let knobs = one_band();
    set(&panels, &knobs, cx);
    let values: BTreeMap<_, _> = knobs.into_iter().collect();
    let curve = EqCurve::new(
        |id| values.get(&id).copied().unwrap_or(parameter(id).default),
        RATE,
    );
    let shoulders = |cx: &mut VisualTestContext| {
        grips::SHOULDERS.map(|key| cx.debug_bounds(key).unwrap().center())
    };
    let check = |db: f64, cx: &mut VisualTestContext| {
        let (frame, _) = drawn(&panel, SUMS, cx);
        let mut movement = [0.; 8];
        movement[index(BAND)] = db;
        let curve = curve.moved(movement);
        let tips = shoulders(cx);
        for at in tips {
            let x = f64::from(f32::from(at.x - frame.left()));
            let db = curve.band(index(BAND), plot::hz(x));
            let y = frame.top() + px((139. - 88. * db / 12.) as f32);
            assert!((at.y - y).abs() <= px(1.), "{at:?}, expected y {y:?}");
        }
        tips
    };
    let point = cx.debug_bounds("point-5").unwrap();
    let range = cx.debug_bounds(grips::RANGE).unwrap();
    let resting = shoulders(cx);
    let first = sounded(-20., -4.);
    tell(&panels, &playing(&values, &first), cx);
    let before = check(-4., cx);
    assert_eq!(before.map(|p| p.x), resting.map(|p| p.x));
    assert_eq!(cx.debug_bounds("point-5"), Some(point));
    assert_eq!(cx.debug_bounds(grips::RANGE), Some(range));

    let at = before[1];
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    paint(cx);
    let second = sounded(-20., -8.);
    tell(&panels, &playing(&values, &second), cx);
    assert_eq!(shoulders(cx), before);
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    paint(cx);
    assert_ne!(check(-8., cx), before);
}

#[gpui::test]
fn at_rest_nothing_is_made_again(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    set(&panels, &one_band(), cx);
    let live = cx.read(|cx| panel.read(cx).family.as_ref().unwrap().1.clone());
    let controls = Rc::new(Cell::new(0));
    let pictures = Rc::new(Cell::new(0));
    let _panel = cx.update(|_, cx| {
        let count = controls.clone();
        cx.observe(&panel, move |_, _| count.set(count.get() + 1))
    });
    let _live = cx.update(|_, cx| {
        let count = pictures.clone();
        cx.observe(&live, move |_, _| count.set(count.get() + 1))
    });
    let values = BTreeMap::new();
    tell(&panels, &playing(&values, &sounded(-20., 0.)), cx);
    controls.set(0);
    pictures.set(0);
    for db in [-0.01, -0.02, -0.03] {
        tell(&panels, &playing(&values, &sounded(-20., db)), cx);
    }
    assert_eq!((pictures.get(), controls.get()), (0, 0));
    let ask = sounded(-20., -4.);
    tell(&panels, &playing(&values, &ask), cx);
    assert_eq!((pictures.get(), controls.get()), (1, 1));
    let sums = cx.read(|cx| live.read(cx).kept.times_made(SUMS));
    let (_, four) = drawn(&panel, SUMS, cx);
    for _ in 0..10 {
        tell(&panels, &playing(&values, &ask), cx);
        assert_eq!((pictures.get(), controls.get()), (1, 1));
        assert_eq!(cx.read(|cx| live.read(cx).kept.times_made(SUMS)), sums);
    }
    tell(&panels, &playing(&values, &sounded(-20., -4.02)), cx);
    assert_eq!((pictures.get(), controls.get()), (2, 1));
    let (_, more) = drawn(&panel, SUMS, cx);
    assert_ne!(drawing::places(&more[1]), drawing::places(&four[1]));
    tell(&panels, &playing(&values, &sounded(-20., -4.07)), cx);
    assert_eq!((pictures.get(), controls.get()), (3, 2));
}

fn eight_movements(frame: usize) -> SoundAt {
    let bands = std::array::from_fn(|i| (-25., -0.75 - (i + frame) as f32 * 0.101));
    SoundAt {
        bands: Some(bands),
        ..SoundAt::default()
    }
}

#[gpui::test]
fn at_most_3600_moving_points(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let values = cost::bands();
    set(
        &panels,
        &values.iter().map(|(&id, &db)| (id, db)).collect::<Vec<_>>(),
        cx,
    );
    let mut ask = eight_movements(10);
    ask.before = sine(500.);
    ask.after = sine(500.);
    tell(&panels, &playing(&values, &ask), cx);
    cx.read(|cx| {
        let panel = panel.read(cx);
        let (_, live) = panel.family.as_ref().unwrap();
        let eq = panel.own::<Eq>(cx);
        let curves = eq.heard(&live.read(cx).shown());
        assert_eq!(curves.sums.len(), 3);
        assert!(curves.movement.iter().all(|db| db.abs() > 1.));
        let surfaces: usize = (0..8).map(|i| curves.line(i).unwrap().len() + 2).sum();
        let outline = curves.line(index(BAND)).unwrap().len();
        let sums: usize = curves
            .sums
            .iter()
            .map(|(channels, line)| {
                line.len()
                    * if *channels == EqChannels::Stereo {
                        2
                    } else {
                        1
                    }
            })
            .sum();
        let spectra: usize = eq
            .heard
            .levels()
            .unwrap()
            .iter()
            .map(|spectrum| spectrum.len())
            .sum();
        let total = surfaces + outline + sums + spectra + 1; // The moving dot.
        assert!(total <= 3600, "{total} moving points");
    });
}

#[gpui::test]
#[ignore = "release benchmark"]
fn a_hundred_pictures_of_eight_moving_eq_bands(cx: &mut TestAppContext) {
    let (panels, _, cx) = open(cx);
    let values = cost::bands();
    set(
        &panels,
        &values.iter().map(|(&id, &db)| (id, db)).collect::<Vec<_>>(),
        cx,
    );
    const PICTURES: usize = 100;
    let begin = Instant::now();
    for frame in 0..PICTURES {
        let ask = eight_movements(frame);
        let mut news = playing(&values, &ask);
        news.now = begin + Duration::from_millis(17 * frame as u64);
        tell(&panels, &news, cx);
    }
    println!(
        "EQ with eight moving bands: {:.3} ms per picture",
        begin.elapsed().as_secs_f64() * 1000. / PICTURES as f64
    );
}

/// The other tests count what is made again. This one is about drawing the window at all.
#[test]
fn an_eq_asks_for_nothing_when_the_sound_is_over() {
    // Band 5 is the one that the window shows first.
    let fifth = EqBand::of(5);
    let values: BTreeMap<_, _> = (Effect::Eq.parameters().iter())
        .map(|knob| (knob.id, knob.default))
        .chain([(fifth.on, 1.), (fifth.range, -6.), (fifth.threshold, -40.)])
        .collect();
    let mut bench = Bench::new(Effect::Eq, &values);
    let mut eq = Eq::default();
    let mut hear = |bench: &Bench| bench.tell(|news| eq.hear(news, Open::default()));
    let tone = |n: i64| [(0.5 * (TAU * 600. * n as f64 / RATE).sin()) as f32; 2];
    hear(&bench);
    bench.play(24_000, &tone, None);
    let wants = hear(&bench);
    assert!(wants.pictures && wants.controls);
    for frame in 0..30 {
        bench.stand(1_600, &|_| [0.; 2]);
        let wants = hear(&bench);
        // The last sound stays live for a moment.
        if frame >= 10 {
            assert!(!wants.pictures && !wants.controls, "{frame}");
        }
    }
}
