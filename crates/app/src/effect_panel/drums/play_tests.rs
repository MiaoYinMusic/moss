//! What lights up and moves while the Drums play, and that nothing does at rest.

use super::heard::Heard;
use super::live::Beat;
use super::tests::*;
use super::*;
use crate::effect_panel::tests::center;
use family::live::{Ask, News, Song};
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};
use moss_project_session::drums::View;
use std::time::{Duration, Instant};

/// The places of these in `Beat::pictures`, behind the pads.
const STRIKE: usize = 16;
const PLAYHEAD: usize = 17;
const VELOCITY: usize = 18;
const PEDAL_HAT: usize = 5;
const OPEN_HAT: usize = 6;

struct Played<'a>(&'a View);

impl Ask for Played<'_> {
    fn drums(&self) -> Option<View> {
        Some(*self.0)
    }
}

/// A window that hears what a test invents.
struct Player {
    panels: Entity<Panels>,
    view: View,
    values: BTreeMap<u16, f64>,
    start: Instant,
    /// Seconds since then.
    now: f32,
}

impl Player {
    fn new(cx: &mut TestAppContext, layout: Layout) -> (Self, &mut VisualTestContext) {
        let (panels, cx) = open(cx, layout);
        let mut player = Self {
            panels,
            view: View::default(),
            values: new_kit(),
            start: Instant::now(),
            now: 0.,
        };
        player.hear(0., cx);
        (player, cx)
    }

    fn hit(&mut self, pad: usize, velocity: u8) {
        self.view.hits[pad] += 1;
        self.view.velocities[pad] = velocity;
        self.view.ages[pad] = 0.;
        self.view.levels[pad] = 0.5;
    }

    /// The next news, so many seconds later. Returns true if the pictures are drawn again.
    fn hear(&mut self, seconds: f32, cx: &mut VisualTestContext) -> bool {
        self.now += seconds;
        self.view.ages.iter_mut().for_each(|age| *age += seconds);
        let now = self.start + Duration::from_secs_f32(self.now);
        let drawn = self.drawn(cx);
        let news = News {
            now,
            ask: &Played(&self.view),
            song: Song::default(),
            ..News::quiet(&self.values)
        };
        self.panels
            .update(cx, |panels, cx| panels.hear(7, &news, cx));
        cx.run_until_parked();
        // Only what has asked for it is drawn.
        cx.update(|w, cx| w.draw(cx).clear(cx));
        self.drawn(cx) != drawn
    }

    /// How often each picture was made.
    fn drawn(&self, cx: &VisualTestContext) -> usize {
        let tiles = 1000..1005;
        let all = (0..=VELOCITY).chain(tiles);
        all.map(|picture| self.times_made(picture, cx)).sum()
    }

    fn times_made(&self, picture: usize, cx: &VisualTestContext) -> usize {
        let panel = panel(cx, &self.panels);
        cx.read(|cx| {
            let (_, live) = panel.read(cx).family.as_ref().unwrap();
            live.read(cx).kept.times_made(picture)
        })
    }

    fn light(&self, pad: usize, cx: &VisualTestContext) -> f32 {
        let panel = panel(cx, &self.panels);
        cx.read(|cx| {
            let panel = panel.read(cx);
            let (_, live) = panel.family.as_ref().unwrap();
            let shown = live.read(cx).shown();
            panel.own::<Beat>(cx).heard.light(pad, &shown)
        })
    }
}

fn chosen_pad(pad: usize) -> Open {
    Open {
        chosen: Some(pad as u128),
        ..Open::default()
    }
}

#[gpui::test]
fn a_hit_lights_its_pad_and_goes_out(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (mut player, cx) = Player::new(cx, layout);
        cx.update(|_, cx| cx.set_reduce_motion(false));
        let of_all = |player: &Player, cx: &VisualTestContext| {
            let times = (0..PADS.len()).map(|pad| player.times_made(pad, cx));
            times.collect::<Vec<_>>()
        };
        for (pad, velocity) in [(3, 127), (12, 64)] {
            let before = of_all(&player, cx);
            let full = f32::from(velocity) / 127.;
            player.hit(pad, velocity);
            for (seconds, part) in [(0., 1.), (0.07, 0.75), (0.07, 0.5), (0.07, 0.25)] {
                assert!(player.hear(seconds, cx));
                let light = player.light(pad, cx);
                assert!((light - full * part).abs() < 1e-3, "{light}");
            }
            player.hear(0.08, cx);
            assert_eq!(player.light(pad, cx), 0.);
            let mut expected = before;
            expected[pad] += 5;
            assert_eq!(of_all(&player, cx), expected, "no other pad is made again");
        }
    }
}

#[gpui::test]
fn another_song_lights_no_pad_for_the_hits_of_the_one_before(cx: &mut TestAppContext) {
    use crate::effect_panel::family::ask_tests::Desk;
    use moss_project_model::ChangeId;

    let (mut desk, slot) = Desk::with(Instrument::Drums, cx);
    desk.run();
    desk.rig.new_alternative("Slow").unwrap();
    desk.open(slot, &DRUMS, cx);
    // The Drums answer from the second picture on.
    desk.frame(40, cx);
    desk.frame(40, cx);
    let light = |desk: &Desk, cx: &TestAppContext| {
        cx.read(|cx| {
            let panels = desk.effects.panels.read(cx);
            let panel = panels.get(slot.raw()).unwrap().panel.read(cx);
            let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
            let heard = &shown.own::<Beat>().heard;
            (heard.light(0, &shown), heard.velocities[0])
        })
    };
    desk.rig.play_pad(slot, 36, Some(127)).unwrap();
    desk.frame(40, cx);
    let (bright, velocity) = light(&desk, cx);
    assert!(bright > 0. && velocity == 127);

    desk.rig.open_alternative(ChangeId::MAIN).unwrap();
    cx.update(|cx| desk.effects.panels.update(cx, |p, cx| p.song_changed(cx)));
    assert_eq!(light(&desk, cx), (0., 0));
    desk.frame(40, cx);
    assert_eq!(light(&desk, cx), (0., 0));

    desk.rig.release_pad(slot, 36);
    desk.rig.play_pad(slot, 36, Some(96)).unwrap();
    desk.frame(40, cx);
    let (bright, velocity) = light(&desk, cx);
    assert!(bright > 0. && velocity == 96);
}

#[gpui::test]
fn reduce_motion_ends_at_once(cx: &mut TestAppContext) {
    let (mut player, cx) = Player::new(cx, LARGE);
    player.hit(3, 127);
    for seconds in [0., 0.1, 0.1] {
        player.hear(seconds, cx);
        assert_eq!(player.light(3, cx), 1., "nothing fades");
    }
    player.hear(0.1, cx);
    assert_eq!(player.light(3, cx), 0.);
}

#[gpui::test]
fn a_choked_pad_goes_dark(cx: &mut TestAppContext) {
    let (mut player, cx) = Player::new(cx, LARGE);
    show(cx, &player.panels, chosen_pad(OPEN_HAT));
    let at = |player: &Player, cx: &VisualTestContext| beat(cx, &player.panels, |it| it.heard.at);
    let tight_snare = 7;
    player.hit(OPEN_HAT, 127);
    player.hit(tight_snare, 127);
    player.hear(0.02, cx);
    assert!(player.light(OPEN_HAT, cx) > 0. && at(&player, cx).is_some());
    player.hit(PEDAL_HAT, 90);
    player.hear(0.02, cx);
    let lit = |player: &Player, pad, cx: &VisualTestContext| player.light(pad, cx) > 0.;
    assert!(!lit(&player, OPEN_HAT, cx), "both have Choke 1");
    assert_eq!(at(&player, cx), None);
    assert!(lit(&player, PEDAL_HAT, cx) && lit(&player, tight_snare, cx));
    // With another number it goes on.
    player
        .values
        .insert(knobs_of_pad(PEDAL_HAT)[Of::Choke as usize], 2.);
    player.hit(OPEN_HAT, 127);
    player.hear(0.02, cx);
    player.hit(PEDAL_HAT, 90);
    player.hear(0.02, cx);
    assert!(lit(&player, OPEN_HAT, cx) && at(&player, cx).is_some());
}

#[gpui::test]
fn after_the_last_hit_nothing_is_drawn(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (mut player, cx) = Player::new(cx, layout);
        cx.update(|_, cx| cx.set_reduce_motion(false));
        player.hear(0.1, cx);
        assert!(!player.hear(0.1, cx), "nobody has played yet");
        // The test can see it if something is drawn.
        player.view.reduction = 2.;
        assert!(player.hear(0.1, cx));
        player.view.reduction = 0.;
        assert!(player.hear(0.1, cx));
        player.hit(0, 100);
        let end = beat(cx, &player.panels, |it| it.strike.as_ref().unwrap().end()) as f32;
        let strikes = player.times_made(STRIKE, cx);
        let mut seen = 0.;
        while player.hear(0.02, cx) {
            seen += 0.02;
            assert!(seen < 10., "it never rests");
        }
        assert!((seen - end).abs() < 0.05, "it moves for {seen} of {end} s");
        assert_eq!(
            player.times_made(STRIKE, cx),
            strikes,
            "only the line moves"
        );
        for _ in 0..10 {
            assert!(!player.hear(0.02, cx));
        }
        assert_eq!(cx.update(|w, cx| w.simulate_next_frame(cx)), 0);
        // What is left says how hard that was.
        let velocity = player.times_made(VELOCITY, cx);
        player.hit(0, 100);
        player.hear(0.02, cx);
        assert_eq!(player.times_made(VELOCITY, cx), velocity + 1, "green again");
        assert!(player.times_made(PLAYHEAD, cx) > 10);
    }
}

/// Only Mix has lines for the levels.
#[test]
fn a_level_that_nobody_sees_asks_for_no_picture() {
    let (mut view, values) = (View::default(), new_kit());
    let mut heard = Heard::default();
    for (page, asks) in [(0, false), (MIX, true)] {
        let open = Open {
            page,
            ..Open::default()
        };
        for level in [0.5, 0.25, 0.] {
            view.levels[8] = level;
            let news = News {
                ask: &Played(&view),
                ..News::quiet(&values)
            };
            let is_new = heard.hear(&news, open, 1.);
            assert_eq!(is_new, asks, "page {page} at {level}");
        }
    }
}

#[gpui::test]
fn the_mixer_shows_how_loud_each_pad_is(cx: &mut TestAppContext) {
    let (mut player, cx) = Player::new(cx, LARGE);
    let mixer = Open {
        page: MIX,
        ..Open::default()
    };
    show(cx, &player.panels, mixer);
    let level = |player: &Player, cx: &VisualTestContext| {
        beat(cx, &player.panels, |it| it.heard.levels.unwrap()[8])
    };
    player.hear(0.1, cx);
    let made = player.times_made(8, cx);
    player.view.levels[8] = 0.5;
    player.hear(0.1, cx);
    assert_eq!(level(&player, cx), -6.);
    assert_eq!(player.times_made(8, cx), made + 1);
    // Its line ends where the bar of Level would end with this number.
    let panel = panel(cx, &player.panels);
    let line = cx.read(|cx| {
        let panel = panel.read(cx);
        let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
        let bars = mix::Bars::of(panel.own::<Beat>(cx), 8, &shown, LARGE);
        bars.values().nth(3).unwrap()
    });
    let level_of = Instrument::Drums.parameter(knobs_of_pad(8)[Of::Level as usize]);
    let there = level_of.unwrap().to_unit(-6.);
    assert!((line - there).abs() < 1e-6, "{line} and not {there}");
    player.view.levels[8] = 0.;
    assert!(player.hear(0.1, cx));
    assert!(!player.hear(0.1, cx));
}

#[gpui::test]
fn the_height_in_the_pad_is_the_velocity(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        let events = told(cx, &panels);
        let pad = cx.debug_bounds("pad-38").unwrap();
        let press = |cx: &mut VisualTestContext, y, keys: Modifiers| {
            let at = point(pad.center().x, y);
            cx.simulate_mouse_down(at, MouseButton::Left, keys);
            cx.simulate_mouse_up(at + point(px(300.), px(0.)), MouseButton::Left, keys);
            paint(cx);
            events.take()
        };
        for (y, velocity) in [
            (pad.top() + px(0.1), 127),
            (pad.center().y, 64),
            (pad.bottom() - px(0.1), 1),
        ] {
            let expected = [
                PanelEvent::Play(7, 38, Some(velocity)),
                PanelEvent::Release(7, 38),
            ];
            assert_eq!(press(cx, y, Modifiers::none()), expected);
        }
        // With Option one only chooses a pad.
        show(cx, &panels, Open::default());
        assert!(press(cx, pad.center().y, Modifiers::alt()).is_empty());
        let open = panel(cx, &panels);
        assert_eq!(cx.read(|cx| open.read(cx).open.chosen), Some(1));
        // The Drums are off, so nothing would sound.
        let mut data = cx.read(|cx| open.read(cx).data.clone());
        data.bypassed = true;
        panels.update(cx, |panels, cx| panels.set_data(vec![data], cx));
        paint(cx);
        assert!(press(cx, pad.center().y, Modifiers::none()).is_empty());
    }
}

#[gpui::test]
fn another_pad_finishes_a_pull_before_it_strikes(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, LARGE);
    let events = told(cx, &panels);
    let grip = center(cx, "strike-decay");
    press(cx, grip);
    pull_to(cx, grip - point(px(30.), px(0.)));
    assert!(!events.borrow().is_empty());
    // The button came up where nobody has seen it.
    let snare = center(cx, "pad-38");
    press(cx, snare);
    let all = events.take();
    let finished = |event: &PanelEvent| matches!(event, PanelEvent::Turn { finished: true, .. });
    let struck = |event: &PanelEvent| matches!(event, PanelEvent::Play(7, 38, _));
    let [finished, struck] = [all.iter().position(finished), all.iter().position(struck)];
    assert!(finished.is_some() && finished < struck, "{all:?}");
}

#[gpui::test]
fn a_typed_number_goes_to_its_pad_before_another_one_is_struck(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, LARGE);
    let events = told(cx, &panels);
    let tune = center(cx, "knob-2100");
    for clicks in 1..=2 {
        cx.simulate_event(MouseDownEvent {
            position: tune,
            click_count: clicks,
            ..MouseDownEvent::default()
        });
        let_go(cx, tune);
    }
    cx.simulate_input("5");
    let snare = center(cx, "pad-38");
    press(cx, snare);
    let_go(cx, snare);
    let played = [
        PanelEvent::Turn {
            slot: 7,
            knobs: vec![(2100, 5.)],
            finished: true,
        },
        PanelEvent::Play(7, 38, Some(64)),
        PanelEvent::Release(7, 38),
    ];
    assert_eq!(events.take(), played);
}

#[gpui::test]
fn a_window_that_closes_lets_go_of_its_pad(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, LARGE);
    let events = told(cx, &panels);
    let snare = center(cx, "pad-38");
    press(cx, snare);
    let velocity = Some(64);
    assert_eq!(events.take(), [PanelEvent::Play(7, 38, velocity)]);
    panels.update(cx, |panels, cx| panels.close(7, cx));
    paint(cx);
    assert!(events.take().contains(&PanelEvent::Release(7, 38)));
}

/// With the real device: what is dark, dark is.
#[gpui::test]
fn a_window_lights_what_the_song_plays(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let track = stand.desk.track;
    let notes = [(0, OPEN_HAT, 100), (1, PEDAL_HAT, 60)];
    let hats = |e: &mut moss_project_model::Editor| {
        let clip = e.add_midi_clip(track, 0, moss_project_model::TICKS_PER_WHOLE, "Hats")?;
        let source = e.project().clip(clip).unwrap().source;
        let quarter = moss_project_model::TICKS_PER_QUARTER;
        let note = |(beat, pad, velocity): (i64, usize, u8)| moss_project_model::NewNote {
            start: beat * quarter / 2,
            length: quarter / 4,
            key: PADS[pad].0,
            velocity,
            hold: Default::default(),
        };
        e.add_notes(source, &notes.map(note))
    };
    stand.desk.rig.edit(hats).unwrap();
    stand.settle(cx);
    let own = |stand: &Stand, cx: &VisualTestContext| {
        stand.desk.own::<Beat, _>(stand.slot, cx, |beat| {
            let heard = &beat.heard;
            (heard.at, heard.velocities, heard.levels.unwrap())
        })
    };
    // The first question begins the view.
    stand.desk.frame(20, cx);
    stand.desk.play();
    stand.desk.frame(120, cx);
    let (at, velocities, _) = own(&stand, cx);
    let at = at.expect("the Kick sounds");
    assert!((at - 0.12).abs() < 0.03, "{at}");
    assert_eq!([velocities[0], velocities[OPEN_HAT]], [100, 100]);
    // The next eighth is 0.25 s after the first.
    stand.desk.frame(180, cx);
    let (_, velocities, levels) = own(&stand, cx);
    assert_eq!(velocities[PEDAL_HAT], 60);
    assert!(
        levels[OPEN_HAT] < -60.,
        "it is cut off: {}",
        levels[OPEN_HAT]
    );
    let is_dark = cx.read(|cx| {
        let panels = stand.panels.read(cx);
        let panel = panels.get(stand.slot.raw()).unwrap().panel.read(cx);
        let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
        let heard = &panel.own::<Beat>(cx).heard;
        (
            heard.light(OPEN_HAT, &shown),
            heard.light(PEDAL_HAT, &shown) > 0.,
        )
    });
    assert_eq!(is_dark, (0., true));
}

/// Bypass ends each sound at once, and then the device says nothing more.
#[gpui::test]
fn bypass_ends_what_the_window_shows(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let seen = |stand: &Stand, cx: &VisualTestContext| {
        stand.desk.own::<Beat, _>(stand.slot, cx, |beat| {
            let heard = &beat.heard;
            (heard.at.is_some(), heard.levels.unwrap()[0] > -60.)
        })
    };
    stand.desk.frame(20, cx);
    stand.desk.play();
    stand.desk.frame(120, cx);
    assert_eq!(seen(&stand, cx), (true, true), "the Kick sounds");
    for bypassed in [true, false] {
        stand.desk.rig.bypass_plugin(stand.slot, bypassed).unwrap();
        for _ in 0..3 {
            stand.desk.frame(30, cx);
        }
        assert_eq!(seen(&stand, cx), (false, false), "{bypassed}");
    }
}
