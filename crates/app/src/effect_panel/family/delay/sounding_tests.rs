//! What the window of the Delay shows while it sounds, against a Delay that sounds.

use super::tests::{let_go, open, paint, presets, pull_grip, values};
use super::*;
use crate::effect_panel::dynamics::bench::{self, Bench, drums};
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};
use moss_project_session::EffectSlice;
use std::cell::Cell;
use std::time::{Duration, Instant};

/// For one picture of thirty in a second.
const PICTURE: usize = 1600;
const SLOT: u128 = 7;

fn silence(_: i64) -> [f32; 2] {
    [0.; 2]
}

/// 20 ms of a tone at the beginning of the song.
fn hit(frame: i64) -> [f32; 2] {
    let tone = 0.5 * (std::f64::consts::TAU * 1000. * frame as f64 / bench::RATE).sin();
    [if (0..960).contains(&frame) {
        tone as f32
    } else {
        0.
    }; 2]
}

/// Only the echoes, without what makes them longer or quieter.
fn clear(own: &[(u16, f64)]) -> BTreeMap<u16, f64> {
    let all = [
        (SYNC, 0.),
        (DRY, 0.),
        (WET, 100.),
        (WIDTH, 100.),
        (LOW_CUT, 20.),
        (HIGH_CUT, 20_000.),
        (MODULATION, 0.),
        (DUCKING, 0.),
    ];
    values(&[&all[..], own].concat())
}

/// A session that answers with made-up slices.
#[derive(Default)]
struct Made {
    new: Cell<Vec<EffectSlice>>,
}

impl Ask for Made {
    fn slices(&self, _: &mut u64) -> Vec<(Option<f64>, EffectSlice)> {
        let new = self.new.take().into_iter();
        new.map(|slice| (None, slice)).collect()
    }
}

/// One slice is loud, and it is not the last one of its picture.
#[test]
fn one_hit_lights_each_echo_once_at_its_time() {
    for own in [
        &[(TIME, 300.), (FEEDBACK, 60.)][..],
        &[(TIME, 1.), (FEEDBACK, 90.)],
        &[(TIME, 130.), (FEEDBACK, 50.), (PING_PONG, 1.), (WIDTH, 40.)],
    ] {
        let heard = clear(own);
        let walls = Walls::new(&heard, 120.);
        let mut sounding = Sounding::default();
        let start = Instant::now();
        let long = 256. / bench::RATE;
        let made = Made::default();
        let mut lit = vec![Vec::new(); walls.echoes.len()];
        // The pictures do not come evenly, and the audio comes in blocks.
        let (mut now, mut slices) = (0., 0);
        let mut hit = None;
        for picture in 0..400 {
            now += [0.033, 0.016, 0.041][picture % 3];
            let mut new = Vec::new();
            while (slices + 8) as f64 * long <= now {
                for n in 0..8 {
                    let is_hit = slices + n == 51;
                    let input = if is_hit { 0.8 } else { 0. };
                    hit = hit.or(is_hit.then_some(now));
                    new.push(EffectSlice {
                        input,
                        ..EffectSlice::default()
                    });
                }
                slices += 8;
            }
            made.new.set(new);
            let news = News {
                song: Song {
                    bpm: 120.,
                    rate: bench::RATE,
                    ..Song::default()
                },
                now: start + Duration::from_secs_f64(now),
                ask: &made,
                ..News::quiet(&heard)
            };
            sounding.hear(&news, &walls);
            for (light, lit) in sounding.lights(&walls).into_iter().zip(&mut lit) {
                if light > 0. {
                    assert!(light > 0.9, "{light}");
                    lit.push(now);
                }
            }
        }
        let hit = hit.expect("a hit");
        for (echo, lit) in walls.echoes.iter().zip(&lit) {
            let [at] = lit[..] else {
                panic!("{:.0} ms is lit {lit:?}: {own:?}", echo.ms);
            };
            // No earlier than it can be, and no later than a picture and a block after it.
            let late = at - hit - echo.ms / 1000.;
            assert!((-0.043..0.042).contains(&late), "{late} at {} ms", echo.ms);
        }
    }
}

/// The window of this Delay.
fn window<'a>(
    bench: &Bench,
    cx: &'a mut TestAppContext,
) -> (Entity<Panels>, Entity<Panel>, &'a mut VisualTestContext) {
    let own: Vec<_> = Effect::Delay.parameters().iter().collect();
    let own: Vec<_> = own
        .iter()
        .map(|p| (p.id, bench.controls.get(p.id)))
        .collect();
    open(cx, &DELAY, &own)
}

/// The device plays this, and the window makes a picture of it.
fn step(
    bench: &mut Bench,
    panels: &Entity<Panels>,
    sound: impl Fn(i64) -> [f32; 2] + 'static,
    cx: &mut VisualTestContext,
) -> Vec<[f32; 2]> {
    let out = bench.play(PICTURE, &sound, None);
    bench.tell(|news| panels.update(cx, |panels, cx| panels.hear(SLOT, news, cx)));
    paint(cx);
    out
}

fn turn(bench: &Bench, panels: &Entity<Panels>, id: u16, value: f64, cx: &mut VisualTestContext) {
    bench.controls.set(id, value);
    let value = [(id, value)].into();
    panels.update(cx, |panels, cx| panels.set_values(SLOT, &value, cx));
}

fn own<R>(
    panel: &Entity<Panel>,
    cx: &VisualTestContext,
    read: impl FnOnce(&Delay, &Shown) -> R,
) -> R {
    cx.read(|cx| {
        let panel = panel.read(cx);
        let (_, live) = panel.family.as_ref().unwrap();
        read(panel.own::<Delay>(cx), &live.read(cx).shown())
    })
}

/// The walls that are lit are those that the device plays just then.
#[gpui::test]
fn a_wall_is_lit_while_one_hears_its_echo(cx: &mut TestAppContext) {
    for own_values in [
        &[(TIME, 250.), (FEEDBACK, 70.)][..],
        &[(TIME, 200.), (FEEDBACK, 70.), (PING_PONG, 1.)],
        &[
            (TIME, 200.),
            (FEEDBACK, 50.),
            (DUAL, 1.),
            (RIGHT_TIME, 330.),
        ],
    ] {
        let mut bench = Bench::new(Effect::Delay, &clear(own_values));
        let (panels, panel, cx) = window(&bench, cx);
        let (mut heard, mut before) = (0, [0_f32; 2]);
        for _ in 0..45 {
            let out = step(&mut bench, &panels, hit, cx);
            own(&panel, cx, |own, shown| {
                let walls = own.scene(shown).heard;
                let lights = own.sounding.lights(&walls);
                for side in [0, 1] {
                    let lights = walls.echoes.iter().zip(&lights);
                    let lit = lights.filter(|(echo, light)| echo.side == side && **light > 0.);
                    let lit: Vec<_> = lit.map(|(echo, _)| echo.ms).collect();
                    let loud = |out: &[[f32; 2]]| {
                        let side = out.iter().map(|out| out[side].abs());
                        side.fold(0., f32::max)
                    };
                    // A slice says its time only to some milliseconds, so an echo that begins at
                    // the end of a picture can have its light in the next one.
                    let sounds = loud(&out[..PICTURE - 480]);
                    let last = std::mem::replace(&mut before[side], loud(&out));
                    if sounds > 0.1 {
                        assert_eq!(lit.len(), 1, "{sounds} on side {side}: {lit:?}");
                        heard += 1;
                    } else if loud(&out).max(last) == 0. {
                        assert!(lit.is_empty(), "silence on side {side}: {lit:?}");
                    }
                }
            });
        }
        assert!(heard >= 5, "{heard}");
    }
}

/// The number is the louder side of the echoes alone.
#[gpui::test]
fn dry_does_not_move_the_level(cx: &mut TestAppContext) {
    for (dry, wet) in [(0., 100.), (100., 40.), (100., 0.)] {
        let all = clear(&[
            (TIME, 90.),
            (FEEDBACK, 50.),
            (DRY, dry),
            (WET, wet),
            (OFFSET, 30.),
        ]);
        let echoes = [
            &all.clone().into_iter().collect::<Vec<_>>()[..],
            &[(DRY, 0.)],
        ]
        .concat();
        let mut alone = Bench::new(Effect::Delay, &echoes.into_iter().collect());
        let mut bench = Bench::new(Effect::Delay, &all);
        let (panels, panel, cx) = window(&bench, cx);
        let mut adds = f32::NEG_INFINITY;
        for _ in 0..40 {
            let out = alone.play(PICTURE, &drums, None);
            let peak = out
                .iter()
                .flatten()
                .fold(0_f32, |most, x| most.max(x.abs()));
            // It falls 24 dB in a second.
            adds = (adds - 0.8).max(20. * peak.log10());
            step(&mut bench, &panels, drums, cx);
        }
        let level = own(&panel, cx, |own, _| own.sounding.level.db());
        match wet {
            0. => assert_eq!(level, None, "the dry sound is no echo"),
            _ => {
                let away = level.unwrap() - adds;
                assert!(away.abs() < 0.9, "Wet {wet}: {level:?} for {adds}");
            }
        }
    }
}

/// How often each picture of the window was made.
fn made(panel: &Entity<Panel>, cx: &VisualTestContext) -> [usize; 10] {
    cx.read(|cx| {
        let (_, live) = panel.read(cx).family.as_ref().unwrap();
        std::array::from_fn(|n| live.read(cx).kept.times_made(n))
    })
}

#[gpui::test]
fn after_the_last_echo_nothing_asks_for_a_picture(cx: &mut TestAppContext) {
    let own = [(TIME, 120.), (FEEDBACK, 30.), (DRY, 100.), (DUCKING, 9.)];
    let own = [&own[..], &[(DUCKING_RELEASE, 100.), (MODULATION, 20.)]].concat();
    let mut bench = Bench::new(Effect::Delay, &clear(&own));
    let (panels, panel, cx) = window(&bench, cx);
    let notices = Rc::new(Cell::new(0));
    let count = notices.clone();
    cx.update(|_, cx| {
        let (_, live) = panel.read(cx).family.as_ref().unwrap();
        let live = live.clone();
        cx.observe(&live, move |_, _| count.set(count.get() + 1))
            .detach();
    });
    for _ in 0..3 {
        step(&mut bench, &panels, silence, cx);
    }
    // At rest a number that somebody turns makes one picture.
    notices.take();
    let rest = made(&panel, cx);
    turn(&bench, &panels, FEEDBACK, 35., cx);
    step(&mut bench, &panels, silence, cx);
    assert!(notices.take() > 0);
    let turned = made(&panel, cx);
    let new = |before: [usize; 10], now: [usize; 10]| -> Vec<usize> {
        (0..10).filter(|&n| now[n] > before[n]).collect()
    };
    assert_eq!(new(rest, turned), [4, 6], "the walls and their line");
    assert!((0..10).all(|n| turned[n] <= rest[n] + 1), "{turned:?}");
    for _ in 0..10 {
        step(&mut bench, &panels, silence, cx);
    }
    assert_eq!((notices.take(), made(&panel, cx)), (0, turned));
    // A sound moves the white of Dry, the light, the dot and the strip, and nothing else.
    for _ in 0..30 {
        step(&mut bench, &panels, drums, cx);
    }
    assert!(notices.take() >= 30);
    assert_eq!(new(turned, made(&panel, cx)), [3, 5, 8, 9]);
    // Four seconds until the strip has forgotten it, and all else is over sooner.
    for _ in 0..150 {
        step(&mut bench, &panels, silence, cx);
    }
    notices.take();
    let over = made(&panel, cx);
    for _ in 0..10 {
        step(&mut bench, &panels, silence, cx);
    }
    assert_eq!((notices.take(), made(&panel, cx)), (0, over));
}

/// The device does not run any more, and its last samples stay there.
#[gpui::test]
fn the_same_samples_again_are_no_sound(cx: &mut TestAppContext) {
    let mut bench = Bench::new(Effect::Delay, &clear(&[(TIME, 50.), (FEEDBACK, 90.)]));
    let (panels, panel, cx) = window(&bench, cx);
    for _ in 0..20 {
        step(&mut bench, &panels, drums, cx);
    }
    let level = |cx: &VisualTestContext| own(&panel, cx, |own, _| own.sounding.level.db());
    let before = level(cx).unwrap();
    let mut old = [[0.; 64]; 2];
    let [left, right] = &mut old;
    assert_eq!(bench.controls.recent_pair(left, right), 64);
    assert!(left.iter().any(|x| *x != 0.), "the samples are still there");
    for n in 1..=90 {
        bench.wait(Duration::from_secs(1) / 30);
        bench.tell(|news| panels.update(cx, |panels, cx| panels.hear(SLOT, news, cx)));
        paint(cx);
        if n == 15 {
            let fallen = before - level(cx).unwrap();
            assert!((fallen - 12.).abs() < 0.1, "{fallen}");
        }
    }
    assert_eq!(level(cx), None);
    let lights = own(&panel, cx, |own, shown| {
        own.sounding.lights(&own.scene(shown).heard)
    });
    assert!(lights.iter().all(|light| *light == 0.));
}

/// A device that is off has no light and no level, also if it still tells some.
#[gpui::test]
fn a_delay_that_is_off_shows_no_sound(cx: &mut TestAppContext) {
    let all = clear(&[
        (TIME, 90.),
        (FEEDBACK, 70.),
        (DRY, 100.),
        (DUCKING, 9.),
        (MODULATION, 20.),
    ]);
    let mut bench = Bench::new(Effect::Delay, &all);
    let (panels, panel, cx) = window(&bench, cx);
    for _ in 0..20 {
        step(&mut bench, &panels, drums, cx);
    }
    let moving = |cx: &VisualTestContext| {
        own(&panel, cx, |own, shown| {
            let pictures = own.pictures(shown, LAYOUT).into_iter().enumerate();
            let moving = pictures.filter(|(n, _)| [3, 5, 8].contains(n));
            let drawn = moving.map(|(_, it)| (it.draw)(live::bounds(it.at)).len());
            drawn.collect::<Vec<_>>()
        })
    };
    assert!(
        moving(cx).iter().all(|shapes| *shapes > 0),
        "{:?}",
        moving(cx)
    );
    let words =
        |cx: &VisualTestContext| own(&panel, cx, |own, shown| own.words(shown, LAYOUT).len());
    let sounding = words(cx);
    panels.update(cx, |panels, cx| {
        let mut data = panels.get(SLOT).unwrap().panel.read(cx).data.clone();
        data.bypassed = true;
        panels.set_data(vec![data], cx);
    });
    paint(cx);
    assert_eq!(moving(cx), [0; 3]);
    let off = words(cx);
    panel.update(cx, |panel, cx| {
        panel.tell(cx, |own: &mut Delay| own.sounding = Sounding::default());
    });
    assert_eq!(words(cx), off, "nothing of the sound");
    assert!(off <= sounding - 2, "the level and the reduction");
}

#[test]
fn at_most_4500_moving_points() {
    let extremes = [
        vec![
            (SYNC, 0.),
            (TIME, 1.),
            (FEEDBACK, 110.),
            (WIDTH, 50.),
            (PING_PONG, 1.),
        ],
        vec![
            (FEEDBACK, 110.),
            (DUAL, 1.),
            (WIDTH, 50.),
            (NOTE, 0.),
            (DIFFUSION, 100.),
        ],
    ];
    let extremes = extremes
        .iter()
        .map(|own| ("an extreme".into(), values(own)));
    for (name, values) in presets(&[]).into_iter().chain(extremes) {
        for make in [Walls::new, Walls::held] {
            let walls = make(&values, 120.);
            let view = View::new(walls.span_ms, walls.lanes.into());
            let taken = pictures::beside(&walls, view, 4.);
            let all = pictures::walls(&walls, view, taken);
            let rest = taken + pictures::count(&pictures::at_rest(&walls, view, &all, true));
            assert!(rest <= pictures::MOST_POINTS, "{name}: {rest}");
            let lights = vec![1.; walls.echoes.len()];
            let lit = pictures::light(&walls, view, &all, &lights);
            // With two bars of Dry, the dot and four seconds of Ducking.
            let points = pictures::count(&lit) + 4 + 16 + 125;
            assert!(!lit.is_empty() && points <= 4500, "{name}: {points}");
        }
    }
}

/// What comes out in each part of so many milliseconds, in decibels, and the loudest of both sides.
fn energy(out: &[[f32; 2]], side: usize, ms: f64, length: f64) -> f64 {
    let frame = |ms: f64| (ms * bench::RATE / 1000.) as usize;
    let part = &out[frame(ms)..frame(ms + length)];
    10. * part
        .iter()
        .map(|out| f64::from(out[side]).powi(2))
        .sum::<f64>()
        .log10()
}

/// Freeze comes in the middle of the first round, and then each wall is as loud as its round of the
/// loop, at its time.
#[test]
fn a_held_loop_is_drawn_as_it_sounds() {
    for own in [
        &[(TIME, 300.), (FEEDBACK, 40.)][..],
        &[(TIME, 200.), (FEEDBACK, 40.), (PING_PONG, 1.)],
        &[
            (TIME, 200.),
            (FEEDBACK, 40.),
            (DUAL, 1.),
            (RIGHT_TIME, 310.),
            (WET, 50.),
        ],
    ] {
        let all = clear(own);
        let mut bench = Bench::new(Effect::Delay, &all);
        let mut out = bench.play((0.1 * bench::RATE) as usize, &hit, None);
        bench.controls.set(FREEZE, 1.);
        out.extend(bench.play(2 * bench::RATE as usize, &silence, None));
        assert!(bench.controls.meters().held);
        let came: Vec<_> = (0..960).map(hit).collect();
        let whole = energy(&came, 0, 0., 20.);
        let walls = Walls::held(&all, 120.);
        let mut seen = 0;
        for echo in walls.echoes.iter().filter(|echo| echo.ms < 2000.) {
            let sounds = energy(&out, echo.side, echo.ms - 1., 22.) - whole;
            let away = (sounds - echo.gain_db).abs();
            assert!(away < 0.5, "{echo:?} sounds {sounds:.1} dB, with {own:?}");
            // And between them is nothing.
            let before = energy(&out, echo.side, echo.ms - 40., 30.);
            assert!(before < whole - 60., "{before} before {echo:?}");
            seen += 1;
        }
        assert!(seen >= 9, "{seen}");
        // The line goes on behind the edge.
        let view = View::new(walls.span_ms, walls.lanes.into());
        for side in view.sides(&walls) {
            let tops = pictures::tops(*side, &walls, view);
            assert!(tops.last().unwrap().0 >= walls::EDGE as f32);
            assert!(tops.iter().all(|top| (top.1 - tops[0].1).abs() < 0.01));
        }
    }
}

fn quiet(panel: &Entity<Panel>, cx: &VisualTestContext) -> Vec<u16> {
    cx.read(|cx| {
        let params = panel.read(cx).parameters.read(cx);
        let is_quiet = |id: &u16| params.note(*id).is_some_and(|note| note.quiet.is_some());
        (0..25).filter(is_quiet).collect()
    })
}

/// All that the pictures depend on.
fn pictures_of(panel: &Entity<Panel>, cx: &VisualTestContext) -> Vec<Vec<f64>> {
    own(panel, cx, |own, shown| {
        let all = own.pictures(shown, LAYOUT).into_iter();
        all.map(|picture| picture.of).collect()
    })
}

#[test]
fn another_song_lights_no_echoes_of_the_one_before() {
    let mut bench = Bench::new(Effect::Delay, &clear(&[(TIME, 200.), (DUCKING, 9.)]));
    let mut delay = Delay::default();
    let hear = |delay: &mut Delay, bench: &Bench| {
        bench.tell(|news| delay.hear(news, Open::default()));
    };
    hear(&mut delay, &bench);
    for _ in 0..16 {
        bench.play(PICTURE, &drums, None);
        hear(&mut delay, &bench);
    }
    assert!(delay.sounding.dry.db().is_some() && delay.sounding.level.db().is_some());
    bench.play(PICTURE, &drums, None);

    delay.forget();
    bench.controls.begin_history();
    hear(&mut delay, &bench);
    assert!(delay.sounding.dry.db().is_none());
}

#[gpui::test]
fn a_held_loop_stays_and_the_echoes_come_back(cx: &mut TestAppContext) {
    let all = clear(&[
        (TIME, 200.),
        (FEEDBACK, 60.),
        (DUAL, 1.),
        (RIGHT_TIME, 300.),
    ]);
    let mut bench = Bench::new(Effect::Delay, &all);
    let (panels, panel, cx) = window(&bench, cx);
    for _ in 0..20 {
        step(&mut bench, &panels, drums, cx);
    }
    let before = (pictures_of(&panel, cx), quiet(&panel, cx));
    for grip in ["time", "right-time", "wet", "feedback"] {
        assert!(cx.debug_bounds(grip).is_some(), "{grip}");
    }
    turn(&bench, &panels, FREEZE, 1., cx);
    for _ in 0..3 {
        step(&mut bench, &panels, drums, cx);
    }
    assert!(bench.controls.meters().held);
    for grip in ["time", "right-time", "feedback"] {
        assert!(
            cx.debug_bounds(grip).is_none(),
            "{grip} of a loop that is made"
        );
    }
    assert!(cx.debug_bounds("wet").is_some());
    let [walls, line] = [4, 6];
    let held = pictures_of(&panel, cx);
    assert!(held[walls] != before.0[walls] && held[line] != before.0[line]);

    // What the loop is made of moves nothing, and the rest goes on working.
    for (id, value, moves) in [
        (TIME, 150., false),
        (RIGHT_TIME, 100., false),
        (OFFSET, 20., false),
        (CHARACTER, TAPE, false),
        (FEEDBACK, 20., false),
        (INPUT, 50., false),
        (WET, 50., true),
        (HIGH_CUT, 2000., true),
        (WIDTH, 50., true),
        (DIFFUSION, 50., true),
        (PING_PONG, 1., true),
    ] {
        let last = pictures_of(&panel, cx);
        turn(&bench, &panels, id, value, cx);
        step(&mut bench, &panels, silence, cx);
        let now = pictures_of(&panel, cx);
        assert_eq!(now[walls] != last[walls], moves, "{id}");
    }
    for (&id, &value) in &all {
        turn(&bench, &panels, id, value, cx);
    }
    step(&mut bench, &panels, silence, cx);
    let after = pictures_of(&panel, cx);
    assert_eq!(
        (&after[walls], &after[line]),
        (&before.0[walls], &before.0[line])
    );
    assert!(cx.debug_bounds("feedback").is_some());
    assert_eq!(quiet(&panel, cx), before.1);
    // What was held has echoes now, and the walls say so.
    let mut lit = 0;
    for _ in 0..12 {
        let out = step(&mut bench, &panels, silence, cx);
        let sounds = out.iter().flatten().any(|x| x.abs() > 0.05);
        let lights = own(&panel, cx, |own, shown| {
            own.sounding.lights(&own.scene(shown).heard)
        });
        lit += usize::from(sounds && lights.iter().any(|light| *light > 0.));
    }
    assert!(lit > 6, "{lit}");
}

/// Nobody hears that a loop comes some samples sooner at the end. The engine has a test of why.
fn is_as_good_as(a: &[[f32; 2]], b: &[[f32; 2]]) -> bool {
    let energy = |x: f32| f64::from(x).powi(2);
    let (a, b) = (&a[a.len() / 2..], &b[b.len() / 2..]);
    let whole: f64 = b.iter().flatten().copied().map(energy).sum();
    (0..=4).any(|by| {
        let pairs = a.iter().flatten().zip(b[by..].iter().flatten());
        pairs.map(|(a, b)| energy(a - b)).sum::<f64>() < whole * 0.001
    })
}

/// Freeze takes the grip of Feedback away from under a hand. The hand goes on turning the number,
/// and it ends as each pull does.
#[gpui::test]
fn a_pull_ends_also_if_freeze_takes_its_grip_away(cx: &mut TestAppContext) {
    let all = clear(&[(TIME, 200.), (FEEDBACK, 60.)]);
    for is_given_up in [false, true] {
        let mut bench = Bench::new(Effect::Delay, &all);
        let (panels, panel, cx) = window(&bench, cx);
        for _ in 0..20 {
            step(&mut bench, &panels, drums, cx);
        }
        let feedback = |cx: &VisualTestContext| {
            cx.read(|cx| panel.read(cx).parameters.read(cx).value(FEEDBACK))
        };
        let (to, _) = pull_grip("feedback", (0., -10.), cx);
        let pulled = feedback(cx);
        assert!(pulled > 60.);
        // Somebody else presses Freeze.
        turn(&bench, &panels, FREEZE, 1., cx);
        step(&mut bench, &panels, drums, cx);
        step(&mut bench, &panels, drums, cx);
        assert!(cx.debug_bounds("feedback").is_none());
        let on = to - point(px(0.), px(5.));
        cx.simulate_mouse_move(on, MouseButton::Left, Modifiers::none());
        paint(cx);
        assert!(feedback(cx) > pulled, "the number is still in the hand");
        let left = if is_given_up {
            panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
            60.
        } else {
            feedback(cx)
        };
        let_go(on, cx);
        assert!(own(&panel, cx, |_, shown| shown.before.is_none()));
        cx.simulate_mouse_move(to, None, Modifiers::none());
        paint(cx);
        assert_eq!(feedback(cx), left);
    }
}

/// A number is quiet while Freeze holds if the sound is the same without it, and only then.
#[gpui::test]
fn what_is_quiet_while_held_is_not_heard(cx: &mut TestAppContext) {
    // Drive also takes away what is below 5 Hz, and a deep drum has some of that.
    let hits = |frame: i64| hit(frame % 12_000);
    for character in [0., TAPE, ANALOG] {
        let all = clear(&[
            (TIME, 200.),
            (FEEDBACK, 60.),
            (DUAL, 1.),
            (RIGHT_TIME, 300.),
            (DUCKING, 6.),
            (CHARACTER, character),
        ]);
        let second = bench::RATE as usize;
        let sound = |turned: Option<(u16, f64)>| {
            let mut bench = Bench::new(Effect::Delay, &all);
            bench.play(second, &hits, None);
            bench.controls.set(FREEZE, 1.);
            bench.play(second / 4, &hits, None);
            assert!(bench.controls.meters().held);
            if let Some((id, value)) = turned {
                bench.controls.set(id, value);
            }
            bench.play(second * 2, &hits, None)
        };
        let before = sound(None);
        let is_the_same = |p: &&Parameter| {
            let mut values = [0.1, 0.5, 0.9].into_iter().map(|unit| p.from_unit(unit));
            values.all(|value| is_as_good_as(&sound(Some((p.id, value))), &before))
        };
        // With free times nobody sees the notes, and how a time changes is not heard alone.
        let seen = Effect::Delay.parameters().iter();
        let seen = seen.filter(|p| ![NOTE, RIGHT_NOTE, TIME_CHANGE, FREEZE].contains(&p.id));
        let same = seen.filter(is_the_same).map(|p| p.id);
        let mut same: Vec<_> = same.collect();
        if character != 0. {
            same.push(TIME_CHANGE);
            same.sort();
        }
        let mut bench = Bench::new(Effect::Delay, &all);
        let (panels, panel, cx) = window(&bench, cx);
        for _ in 0..10 {
            step(&mut bench, &panels, drums, cx);
        }
        turn(&bench, &panels, FREEZE, 1., cx);
        step(&mut bench, &panels, drums, cx);
        step(&mut bench, &panels, drums, cx);
        assert_eq!(quiet(&panel, cx), same, "Character {character}");
    }
}

/// Freeze without a sound: the button is lit, and the walls stay as they are.
#[gpui::test]
fn freeze_without_a_sound_changes_no_picture(cx: &mut TestAppContext) {
    let mut bench = Bench::new(Effect::Delay, &clear(&[]));
    let (panels, panel, cx) = window(&bench, cx);
    for _ in 0..3 {
        step(&mut bench, &panels, silence, cx);
    }
    let before = (made(&panel, cx), quiet(&panel, cx));
    turn(&bench, &panels, FREEZE, 1., cx);
    for _ in 0..3 {
        step(&mut bench, &panels, silence, cx);
    }
    assert_eq!((made(&panel, cx), quiet(&panel, cx)), before);
}

/// Without travel: the dot stands, and an echo is lit as before, because that is its level.
#[gpui::test]
fn with_reduce_motion_only_the_light_goes_on(cx: &mut TestAppContext) {
    let all = clear(&[(TIME, 90.), (FEEDBACK, 70.), (MODULATION, 50.), (RATE, 2.)]);
    let mut bench = Bench::new(Effect::Delay, &all);
    let (panels, panel, cx) = window(&bench, cx);
    let mut dots = Vec::new();
    for is_still in [false, true] {
        cx.update(|_, cx| cx.set_reduce_motion(is_still));
        panel.update(cx, |_, cx| cx.notify());
        for _ in 0..12 {
            step(&mut bench, &panels, drums, cx);
        }
        let last = pictures_of(&panel, cx);
        step(&mut bench, &panels, drums, cx);
        let now = pictures_of(&panel, cx);
        assert!(!now[8].is_empty());
        dots.push(now[8] != last[8]);
        assert_ne!(now[5], last[5], "the light");
    }
    assert_eq!(dots, [true, false]);
}
