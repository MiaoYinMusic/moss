//! Exercise a window that keeps something for itself: a lane, a stroke in the hand, a key that
//! sounds and a search that takes its time.

use super::*;
use crate::effect_panel::tests::{center, name_in_focus, tab_until, tap};
use crate::widgets::parameters::Press;
use gesture::{Hand, Phase};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use live::{Picture, Wants};
use moss_project_model::{FileHash, Zone, ZoneId};
use moss_project_session::FileState;
use tests::{key, page_key};

/// The notes that a hand picks for the key 60 are one step of the song, when it lets go.
#[derive(Default)]
struct Voices {
    lane: u8,
    stroke: Vec<u8>,
    /// All that the last gesture has said.
    hands: Vec<(Hand, Phase)>,
    /// How far a search is that somebody else does.
    done: Option<u8>,
    has_no_keyboard: bool,
}

impl Alive for Voices {
    fn hear(&mut self, _: &News, _: Open) -> Wants {
        let controls = self.done.is_some();
        self.done = self.done.map(|done| done + 1);
        Wants {
            controls,
            ..Wants::default()
        }
    }

    fn pictures(&self, _: &Shown, _: Layout) -> Vec<Picture> {
        Vec::new()
    }

    fn words(&self, _: &Shown, _: Layout) -> Vec<(Frame, Div)> {
        let lane = self.lane;
        let word = div().debug_selector(move || format!("moving-lane-{lane}"));
        vec![((600., 90., 100., 24.), word)]
    }
}

/// Each point is a note.
const NOTES: Frame = (16., 330., 128., 24.);

/// Picks each note from here to there. The zone stands for the thing that the hand holds.
fn pick(panel: &mut Panel, press: &MouseDownEvent, _: &mut Window, cx: &mut Context<Panel>) {
    let zone = |panel: &Panel, _: &App| panel.data.zones.first().map(|zone| zone.zone);
    panel.tell(cx, |own: &mut Voices| own.hands.clear());
    let follow = |panel: &mut Panel, hand: Hand, phase, cx: &mut Context<Panel>| {
        let picked = panel.tell(cx, |own: &mut Voices| {
            own.hands.push((hand, phase));
            if phase != Phase::Moves {
                return std::mem::take(&mut own.stroke);
            }
            let [from, to] = [hand.before, hand.now].map(|at| (f32::from(at.x) - NOTES.0) as u8);
            own.stroke.extend(from.min(to)..=from.max(to));
            own.stroke.sort();
            own.stroke.dedup();
            Vec::new()
        });
        if phase == Phase::Ends {
            cx.emit(PanelEvent::Chord(panel.data.slot, 60, picked));
        }
    };
    panel.take_hold(press, zone, follow, cx);
}

static VOICES: Family = Family {
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    sizes: |_| &[Layout::EFFECT],
    stage: |panel, _, cx| {
        let done = panel.own::<Voices>(cx).done;
        let said = done.map(|done| div().debug_selector(move || format!("done-{done}")));
        let lane = panel.own::<Voices>(cx).lane;
        let lanes = ["Notes", "Lengths", "Strengths", "Chances"]
            .map(Into::into)
            .to_vec();
        let choose = |panel: &mut Panel, lane: usize, cx: &mut Context<Panel>| {
            panel.tell(cx, |own: &mut Voices| own.lane = lane as u8);
        };
        let lanes = look::own_choice(
            panel,
            "lane",
            n!("Page"),
            lanes,
            (lane.into(), "Here".into(), None),
            choose,
            cx,
        );
        let lanes = area(600., 60., 100., 24.).child(lanes);
        let stage = div().children(said).child(lanes);
        match panel.open.page == 0 || panel.own::<Voices>(cx).has_no_keyboard {
            true => stage,
            false => stage.child(area(16., 180., 488., 60.).child(parts::notes::Touch {
                id: "held-key",
                keys: parts::notes::Keys {
                    from: 48,
                    count: 25,
                },
                cursor: None,
                menu: None,
                play: parts::notes::sounding(cx),
            })),
        }
    },
    cards: |panel, _, cx| {
        let notes = parts::placed(NOTES).debug_selector(|| "notes".into());
        let notes = notes.on_mouse_down(MouseButton::Left, cx.listener(pick));
        div().children((panel.open.page == 1).then_some(notes))
    },
    notes: |_| BTreeMap::new(),
    live: || Box::new(Voices::default()),
    ..stand::EMPTY
};

fn data() -> PanelData {
    let device = Face::Midi(MidiEffect::Velocity);
    let sound = Sound {
        device: Some(device),
        ..Sound::default()
    };
    PanelData {
        zones: vec![zone()],
        turns: vec![],
        ..stand::data(device, 7, sound)
    }
}

pub(super) fn zone() -> ZoneView {
    ZoneView {
        analysis: None,
        tempo: (120., false),
        id: ZoneId::from_raw(1),
        zone: Zone::new(FileHash([1; 32]), 48_000),
        bounce: false,
        release: Some(true),
        turn_of: None,
        name: "Kick".into(),
        samples: None,
        peaks: None,
        state: FileState::Ready,
    }
}

fn open(cx: &mut TestAppContext) -> (Entity<Panels>, &mut VisualTestContext) {
    let (panels, cx) = cx.add_window_view(|_, cx| {
        let mut panels = Panels::default();
        panels.open_as(data(), Some(&VOICES), cx);
        panels
    });
    cx.simulate_resize(size(px(900.), px(700.)));
    cx.update(|w, _| w.activate_window());
    show(cx, &panels, 1);
    (panels, cx)
}

fn panel(cx: &VisualTestContext, panels: &Entity<Panels>) -> Entity<Panel> {
    cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone())
}

fn paint(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| w.draw(cx).clear(cx));
}

fn show(cx: &mut VisualTestContext, panels: &Entity<Panels>, page: u8) {
    panel(cx, panels).update(cx, |p, cx| p.show(Open { page, ..p.open }, cx));
    paint(cx);
}

fn hear(cx: &mut VisualTestContext, panels: &Entity<Panels>) {
    let heard = BTreeMap::new();
    panels.update(cx, |p, cx| p.hear(7, &News::quiet(&heard), cx));
    paint(cx);
}

/// All ways in which a window can be taken from a hand.
type Leave = fn(&mut VisualTestContext, &Entity<Panels>);
const ESCAPE: Leave = |cx, panels| panels.update(cx, |p, cx| assert!(p.escape(cx)));
const CLOSE: Leave = |cx, panels| panels.update(cx, |p, cx| p.close(7, cx));
const PAGE: Leave = |cx, panels| show(cx, panels, 0);
const OTHER_APP: Leave = |cx, _| cx.deactivate_window();
const GONE: Leave = |cx, panels| panels.update(cx, |p, cx| p.set_data(Vec::new(), cx));

#[gpui::test]
fn a_key_ends_once_whatever_takes_its_picture_from_the_hand(cx: &mut TestAppContext) {
    for leave in [ESCAPE, CLOSE, PAGE, OTHER_APP, GONE] {
        let (panels, cx) = open(cx);
        let mut events = cx.events(&panels);
        let at = center(cx, "held-key");
        let none = Modifiers::none();
        let mut downs = || {
            let all = std::iter::from_fn(|| events.try_recv().ok());
            let keys = all.filter_map(|event| match event {
                PanelEvent::Play(7, ..) => Some(true),
                PanelEvent::Release(7, _) => Some(false),
                _ => None,
            });
            keys.collect::<Vec<_>>()
        };
        cx.simulate_mouse_down(at, MouseButton::Left, none);
        leave(cx, &panels);
        paint(cx);
        assert_eq!(downs(), [true, false]);
        cx.simulate_mouse_up(at, MouseButton::Left, none);
        paint(cx);
        assert!(downs().is_empty());
    }
}

#[gpui::test]
fn a_page_that_goes_lets_its_key_go(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx);
    let mut events = cx.events(&panels);
    let at = center(cx, "held-key");
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    paint(cx);
    assert!(matches!(events.try_recv(), Ok(PanelEvent::Play(7, ..))));
    // Nobody says that the page goes. Its picture is not drawn any more.
    let panel = panel(cx, &panels);
    panel.update(cx, |p, cx| {
        p.tell(cx, |own: &mut Voices| own.has_no_keyboard = true);
    });
    paint(cx);
    assert!(matches!(events.try_recv(), Ok(PanelEvent::Release(7, _))));
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    assert!(events.try_recv().is_err());
}

/// The place of a note in the main window.
fn note(cx: &mut VisualTestContext, note: u8) -> Pos {
    cx.debug_bounds("notes").unwrap().origin + point(px(f32::from(note) + 0.5), px(12.))
}

/// Presses the button on one note and pulls to another.
fn stroke(cx: &mut VisualTestContext, [from, to]: [u8; 2]) {
    let (from, to) = (note(cx, from), note(cx, to));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    paint(cx);
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    paint(cx);
}

fn chords(next: impl FnMut() -> Option<PanelEvent>) -> Vec<Vec<u8>> {
    let all = std::iter::from_fn(next);
    let chords = all.filter_map(|event| match event {
        PanelEvent::Chord(7, 60, notes) => Some(notes),
        _ => None,
    });
    chords.collect()
}

#[gpui::test]
fn a_stroke_is_kept_when_the_window_goes_and_given_up_at_escape(cx: &mut TestAppContext) {
    const LETS_GO: Leave = |cx, _| {
        let at = note(cx, 67);
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    };
    const OTHER_SONG: Leave = |cx, panels| panels.update(cx, |p, cx| p.song_changed(cx));
    for (leave, is_kept) in [
        (LETS_GO, true),
        (ESCAPE, false),
        (CLOSE, true),
        (PAGE, true),
        (OTHER_APP, true),
        // There is nothing left that could keep it.
        (GONE, false),
        (OTHER_SONG, false),
    ] {
        let (panels, cx) = open(cx);
        let mut events = cx.events(&panels);
        stroke(cx, [64, 67]);
        assert!(
            chords(|| events.try_recv().ok()).is_empty(),
            "the song waits for the end"
        );
        leave(cx, &panels);
        paint(cx);
        let kept = Vec::from_iter(is_kept.then(|| vec![64, 65, 66, 67]));
        assert_eq!(chords(|| events.try_recv().ok()), kept);
        if leave as usize == ESCAPE as usize {
            let page = panel(cx, &panels).read_with(cx, |p, _| p.open.page);
            assert_eq!(page, 1, "Escape gives up one thing at a time");
        }
        // The hand is still there, but has nothing any more.
        let at = point(px(20.), px(5.));
        cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        paint(cx);
        assert!(chords(|| events.try_recv().ok()).is_empty());
    }
}

#[gpui::test]
fn a_tap_that_ends_before_the_next_picture_is_a_whole_stroke(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx);
    let mut events = cx.events(&panels);
    let at = note(cx, 64);
    tap(cx, at);
    assert_eq!(chords(|| events.try_recv().ok()), [[64]]);
}

/// Moss has not heard that the hand has let go.
#[gpui::test]
fn a_second_press_ends_the_first_stroke(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx);
    let mut events = cx.events(&panels);
    stroke(cx, [64, 67]);
    let at = note(cx, 72);
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    paint(cx);
    assert_eq!(chords(|| events.try_recv().ok()), [[64, 65, 66, 67]]);
}

#[gpui::test]
fn a_gesture_ends_when_its_thing_goes(cx: &mut TestAppContext) {
    let changes: [(fn(&mut PanelData), _); 3] = [
        (|data| data.zones.clear(), false),
        (|data| data.zones[0].zone.gain_db = -3., false),
        // Something else changes, and the hand goes on.
        (|data| data.track = "Guitar".into(), true),
    ];
    for (change, goes_on) in changes {
        let (panels, cx) = open(cx);
        let mut events = cx.events(&panels);
        stroke(cx, [64, 67]);
        let mut data = data();
        change(&mut data);
        panels.update(cx, |panels, cx| panels.set_data(vec![data], cx));
        paint(cx);
        let own = panel(cx, &panels);
        let hands = |cx: &VisualTestContext| {
            let hands = |p: &Panel, cx: &App| p.own::<Voices>(cx).hands.clone();
            cx.read(|cx| hands(own.read(cx), cx))
        };
        let last = if goes_on {
            Phase::Moves
        } else {
            Phase::IsGivenUp
        };
        assert_eq!(hands(cx).last().unwrap().1, last);
        let at = note(cx, 69);
        cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        paint(cx);
        let kept = Vec::from_iter(goes_on.then(|| vec![64, 65, 66, 67, 68, 69]));
        assert_eq!(chords(|| events.try_recv().ok()), kept);
        let ends = hands(cx)
            .iter()
            .filter(|hand| hand.1 != Phase::Moves)
            .count();
        assert_eq!(ends, 1);
    }
    // Without the thing there is nothing to begin.
    let (panels, cx) = open(cx);
    let mut empty = data();
    empty.zones.clear();
    panels.update(cx, |panels, cx| panels.set_data(vec![empty], cx));
    paint(cx);
    let mut events = cx.events(&panels);
    stroke(cx, [64, 67]);
    let at = note(cx, 67);
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    assert!(chords(|| events.try_recv().ok()).is_empty());
}

#[gpui::test]
fn option_and_shift_count_at_the_press(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx);
    let pressed = Modifiers {
        alt: true,
        shift: true,
        ..Modifiers::none()
    };
    // The same place is said also where the window is moved or scrolled.
    for scrolled in [px(0.), px(90.)] {
        if scrolled > px(0.) {
            cx.simulate_resize(size(px(900.), px(BELOW_TITLE_ROW + 330.)));
            paint(cx);
            let position = center(cx, "effect-7");
            cx.simulate_event(gpui::ScrollEvent {
                position,
                delta: gpui::ScrollDelta::Pixels(point(px(0.), -scrolled)),
                ..Default::default()
            });
            paint(cx);
        }
        let [a, b, c, d] = [64, 66, 65, 63].map(|key| note(cx, key));
        cx.simulate_mouse_down(a, MouseButton::Left, pressed);
        paint(cx);
        cx.simulate_mouse_move(b, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(c, MouseButton::Left, Modifiers::command());
        // It lets go further than it was seen.
        cx.simulate_mouse_up(d, MouseButton::Left, Modifiers::none());
        paint(cx);
        let hands = panel(cx, &panels);
        let hands = cx.read(|cx| hands.read(cx).own::<Voices>(cx).hands.clone());
        let at = |key: u8| point(px(NOTES.0 + f32::from(key) + 0.5), px(NOTES.1 + 12.));
        let hand = |before, now| Hand {
            from: at(64),
            before: at(before),
            now: at(now),
            modifiers: pressed,
        };
        let expected = [
            (hand(64, 64), Phase::Moves),
            (hand(64, 66), Phase::Moves),
            (hand(66, 65), Phase::Moves),
            (hand(65, 63), Phase::Moves),
            (hand(65, 63), Phase::Ends),
        ];
        assert_eq!(hands, expected);
    }
}

#[gpui::test]
fn the_scales_stay_while_a_hand_draws(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx);
    let own = panel(cx, &panels);
    // What a picture knows of the press, and what holds the scales.
    let is_held = |cx: &VisualTestContext| {
        cx.read(|cx| {
            let (_, live) = own.read(cx).family.as_ref().unwrap();
            live.read(cx).shown().before.is_some()
        })
    };
    assert!(!is_held(cx));
    stroke(cx, [64, 67]);
    assert!(is_held(cx));
    let at = note(cx, 67);
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    paint(cx);
    assert!(!is_held(cx));
}

#[gpui::test]
fn no_key_does_anything_while_a_hand_draws(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx);
    let mut events = cx.events(&panels);
    let params = panel(cx, &panels);
    let params = cx.read(|cx| params.read(cx).parameters.clone());
    let lane = |cx: &mut VisualTestContext| cx.debug_bounds("moving-lane-0").is_some();
    tab_until(
        cx,
        |cx| {
            cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
            paint(cx);
        },
        |cx| name_in_focus(cx) == "Page",
    );
    stroke(cx, [64, 67]);
    for name in ["down", "enter"] {
        assert!(
            page_key(cx, &panels, &key(name)),
            "{name} is for nobody else"
        );
        paint(cx);
    }
    assert!(cx.debug_bounds("options").is_none());
    assert!(lane(cx));
    let at = note(cx, 67);
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    paint(cx);
    assert_eq!(chords(|| events.try_recv().ok()).len(), 1);
}

#[gpui::test]
fn escape_leaves_what_is_only_the_windows(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx);
    let own = panel(cx, &panels);
    own.update(cx, |p, cx| p.tell(cx, |own: &mut Voices| own.lane = 3));
    stroke(cx, [64, 67]);
    let part = |p: &mut Panel, cx: &mut Context<Panel>| {
        let part = Some(2);
        p.show(Open { part, ..p.open }, cx);
    };
    own.update(cx, part);
    // The tile, then the page.
    for left in [(1, None), (0, None)] {
        panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
        paint(cx);
        cx.read(|cx| {
            let panel = own.read(cx);
            assert_eq!((panel.open.page, panel.open.part), left);
            assert_eq!(panel.own::<Voices>(cx).lane, 3);
        });
    }
}

#[gpui::test]
fn a_window_opens_as_this_person_left_it(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx);
    panel(cx, &panels).update(cx, |p, cx| p.tell(cx, |own: &mut Voices| own.lane = 3));
    panels.update(cx, |p, cx| p.close(7, cx));
    paint(cx);
    panels.update(cx, |p, cx| p.open_as(data(), Some(&VOICES), cx));
    paint(cx);
    let panel = panel(cx, &panels);
    assert_eq!(cx.read(|cx| panel.read(cx).own::<Voices>(cx).lane), 3);
}

#[gpui::test]
fn the_controls_show_how_far_a_work_is(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx);
    panel(cx, &panels).update(cx, |p, cx| {
        p.tell(cx, |own: &mut Voices| own.done = Some(0));
    });
    paint(cx);
    for done in ["done-0", "done-1", "done-2"] {
        assert!(cx.debug_bounds(done).is_some(), "{done} should be shown");
        hear(cx, &panels);
    }
}

#[gpui::test]
fn a_press_reaches_the_moving_part(cx: &mut TestAppContext) {
    let (_, cx) = open(cx);
    assert!(cx.debug_bounds("moving-lane-0").is_some());
    for id in ["lane", "option-2"] {
        let at = center(cx, id);
        cx.simulate_click(at, Modifiers::none());
        paint(cx);
    }
    assert!(cx.debug_bounds("moving-lane-2").is_some());
}

#[gpui::test]
fn a_list_that_is_no_parameter_is_chosen_with_the_hand_and_with_the_keys(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx);
    let mut events = cx.events(&panels);
    let lane = |cx: &VisualTestContext| {
        cx.read(|cx| {
            panels
                .read(cx)
                .get(7)
                .unwrap()
                .panel
                .read(cx)
                .own::<Voices>(cx)
                .lane
        })
    };
    let at = center(cx, "lane");
    cx.simulate_click(at, Modifiers::none());
    paint(cx);
    let [field, list] = ["lane", "options"].map(|id| cx.debug_bounds(id).unwrap());
    assert_eq!(
        (list.left(), list.top()),
        (field.left(), field.bottom() + px(4.))
    );
    let at = center(cx, "option-2");
    cx.simulate_click(at, Modifiers::none());
    paint(cx);
    assert_eq!(lane(cx), 2);
    assert!(cx.debug_bounds("options").is_none());

    tab_until(
        cx,
        |cx| {
            let params = cx.read(|cx| {
                panels
                    .read(cx)
                    .get(7)
                    .unwrap()
                    .panel
                    .read(cx)
                    .parameters
                    .clone()
            });
            cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
            paint(cx);
        },
        |cx| name_in_focus(cx) == "Page",
    );
    cx.simulate_keystrokes("enter");
    paint(cx);
    for key in ["up", "enter"] {
        let event = KeyDownEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
            is_held: false,
            prefer_character_input: false,
        };
        cx.update(|w, cx| panels.update(cx, |p, cx| assert!(p.menu_key(&event, w, cx))));
    }
    paint(cx);
    assert_eq!(lane(cx), 1);
    assert_eq!(name_in_focus(cx), "Page", "and the arrows go on from here");
    assert!(events.try_recv().is_err(), "nothing of it is in the song");
}

#[gpui::test]
fn another_alternative_gets_nothing_of_a_key(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx);
    let mut events = cx.events(&panels);
    let at = center(cx, "held-key");
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    panels.update(cx, |panels, cx| panels.song_changed(cx));
    panels.update(cx, |panels, cx| panels.close(7, cx));
    paint(cx);
    let mut downs = Vec::new();
    while let Ok(event) = events.try_recv() {
        downs.push(match event {
            PanelEvent::Play(7, ..) => true,
            PanelEvent::Release(7, _) => false,
            _ => panic!("{event:?} is for the other alternative"),
        });
    }
    assert_eq!(downs, [true, false]);
}

/// Of the first and the last band.
const SLOPE: u16 = 102;
const LAST_SLOPE: u16 = 802;

/// Two bands of an EQ whose numbers have no knob here: a grip for each, and one stop for both.
static BANDS: Family = Family {
    sizes: |_| &[Layout::EFFECT],
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    stage: |panel, _, cx| {
        let params = panel.parameters.read(cx);
        let grip = |band: u16| point(px(f32::from(band) * 120.), px(112.));
        let grips = [3_u16, 4].map(|band| {
            let base = band * 100;
            let key = format!("band-{band}");
            let pull = pull::Pull::new(key, Some((base + 1, 700.)), Some((base + 2, 200.)));
            // On the grip itself, because it covers what is behind it, and in the capture, because
            // `show` ends what a hand holds and the pull begins after that.
            let choose = cx.listener(move |panel, _: &MouseDownEvent, _, cx| {
                let chosen = Some(band.into());
                panel.show(
                    Open {
                        chosen,
                        ..panel.open
                    },
                    cx,
                );
            });
            let handle = params.handle(div().size_full(), pull).occlude();
            let at = grip(band) - point(px(12.), px(12.));
            area(f32::from(at.x), f32::from(at.y), 24., 24.)
                .child(handle.capture_any_mouse_down(choose))
        });
        let stage = div().size_full().id("bands").role(gpui::Role::Group);
        let keys = cx.listener(move |panel, event: &KeyDownEvent, w, cx| {
            let Some(press) = Press::of(event, cx) else {
                return;
            };
            cx.stop_propagation();
            let band = panel.open.chosen.unwrap_or(3) as u16;
            let id = match press {
                Press::Step { across: 0, .. } => band * 100 + 2,
                _ => band * 100 + 1,
            };
            let turn = |params: &mut Parameters, cx: &mut Context<_>| {
                params.apply(id, press, grip(band), w, cx);
            };
            panel.parameters.update(cx, turn);
        });
        div()
            .size_full()
            .child(
                params
                    .stop(stage.aria_label("Bands"), "bands", cx)
                    .on_key_down(keys)
                    .children(grips),
            )
            .child(area(100., 220., 120., 24.).child(look::choice(params, SLOPE)))
            .child(area(240., 220., 420., 24.).child(look::tabs(params, LAST_SLOPE)))
    },
    cards: |_, _, _| div(),
    notes: |_| BTreeMap::new(),
    live: || Box::new(Voices::default()),
    ..stand::EMPTY
};

fn open_bands(cx: &mut TestAppContext) -> (Entity<Panels>, &mut VisualTestContext) {
    let (panels, cx) = cx.add_window_view(|_, cx| {
        let device = Face::Fx(Effect::Eq);
        let sound = Sound {
            device: Some(device),
            ..Sound::default()
        };
        let mut panels = Panels::default();
        panels.open_as(stand::data(device, 7, sound), Some(&BANDS), cx);
        panels
    });
    cx.simulate_resize(size(px(900.), px(700.)));
    paint(cx);
    (panels, cx)
}

#[gpui::test]
fn a_press_on_a_grip_chooses_it_and_the_arrows_of_one_stop_turn_what_is_chosen(
    cx: &mut TestAppContext,
) {
    let (panels, cx) = open_bands(cx);
    let mut events = cx.events(&panels);
    let mut turned = || {
        let all = std::iter::from_fn(|| events.try_recv().ok());
        let turns = all.filter_map(|event| match event {
            PanelEvent::Turn {
                knobs, finished, ..
            } => Some((
                knobs.iter().map(|knob| knob.0).collect::<Vec<_>>(),
                finished,
            )),
            _ => None,
        });
        turns.collect::<Vec<_>>()
    };
    let (left, none) = (MouseButton::Left, Modifiers::none());
    let at = center(cx, "band-4");
    cx.simulate_mouse_down(at, left, none);
    paint(cx);
    let to = at + point(px(30.), px(-20.));
    cx.simulate_mouse_move(to, left, none);
    cx.simulate_mouse_up(to, left, none);
    paint(cx);
    let moved = turned();
    assert_eq!(moved.last(), Some(&(vec![401, 402], true)), "{moved:?}");
    cx.read(|cx| {
        let open = panels.read(cx).get(7).unwrap().panel.read(cx).open;
        assert_eq!(open.chosen, Some(4));
    });

    let params = panel(cx, &panels);
    let params = cx.read(|cx| params.read(cx).parameters.clone());
    tab_until(
        cx,
        |cx| {
            cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
            paint(cx);
        },
        |cx| name_in_focus(cx) == "Bands",
    );
    for (key, id) in [("up", 402), ("right", 401)] {
        cx.simulate_keystrokes(key);
        assert_eq!(turned(), [(vec![id], true)], "{key}");
    }

    cx.simulate_keystrokes("enter");
    paint(cx);
    let grip = cx.debug_bounds("band-4").unwrap();
    let field = cx
        .debug_bounds("field-401")
        .expect("one sees what one types");
    assert_eq!(field.top(), grip.bottom() + px(4.));
    assert_eq!(field.center().x, grip.center().x);
    cx.simulate_input("500");
    cx.simulate_keystrokes("enter");
    assert_eq!(turned(), [(vec![401], true)]);
    assert_eq!(name_in_focus(cx), "Bands", "and the arrows go on from here");
    assert_eq!(cx.read(|cx| params.read(cx).value(401)), 500.);
}

#[gpui::test]
fn a_list_of_an_eq_opens_at_its_field_too(cx: &mut TestAppContext) {
    let (_, cx) = open_bands(cx);
    let at = center(cx, "knob-102");
    cx.simulate_click(at, Modifiers::none());
    paint(cx);
    let field = cx.debug_bounds("knob-102").unwrap();
    let list = cx.debug_bounds("options").unwrap();
    assert_eq!(list.left(), field.left());
    assert_eq!(list.top(), field.bottom() + px(4.));
}

/// The names of what a screen reader calls chosen.
fn chosen(cx: &mut VisualTestContext, role: &str) -> Vec<String> {
    cx.simulate_accessibility_activation();
    let tree = cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
        w.debug_a11y_tree_json().unwrap()
    });
    let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
    let nodes = tree["nodes"].as_object().unwrap().values();
    let nodes = nodes.map(|node| &node["aria"]);
    let nodes = nodes.filter(|aria| aria["role"] == role && aria["selected"] == true);
    let name = |aria: &serde_json::Value| aria["label"].as_str().unwrap_or_default().to_owned();
    nodes.map(name).collect()
}

/// In the order of a list, and as a song has them: up to 0.2.13 there were only three.
#[gpui::test]
fn each_slope_writes_its_own_number(cx: &mut TestAppContext) {
    const STORED: [f64; 6] = [0.2, 0., 0.4, 1., 1.4, 2.];
    let (panels, cx) = open_bands(cx);
    let params = panel(cx, &panels);
    let params = cx.read(|cx| params.read(cx).parameters.clone());
    let place = |cx: &mut VisualTestContext, id: u16| {
        cx.read(|cx| {
            let params = params.read(cx);
            let item = STORED.iter().position(|it| *it == params.value(id));
            let item = item.unwrap_or_else(|| panic!("{} is no slope", params.value(id)));
            assert_eq!(params.unit(id), item as f32 / 5.);
            item
        })
    };
    let press = |cx: &mut VisualTestContext, name: &'static str| {
        assert!(page_key(cx, &panels, &key(name)), "{name}");
        paint(cx);
    };
    let names = cx.read(|cx| params.read(cx).parameter(SLOPE).items().unwrap());
    for n in [0, 5, 1, 4, 2, 3] {
        let button = format!("tab-{LAST_SLOPE}-{n}").leak();
        let at = center(cx, button);
        cx.simulate_click(at, Modifiers::none());
        paint(cx);
        assert_eq!(place(cx, LAST_SLOPE), n);
        assert_eq!(chosen(cx, "Tab"), [names[n]]);
    }
    for id in [SLOPE, LAST_SLOPE] {
        tab_until(
            cx,
            |cx| {
                cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
                paint(cx);
            },
            |cx| cx.update(|w, cx| params.read(cx).focused(w)) == Some(id),
        );
        for (end, there) in [("end", 5), ("home", 0)] {
            press(cx, end);
            assert_eq!(place(cx, id), there, "{end}");
        }
        for n in [1, 2, 3, 4, 5, 5] {
            press(cx, "right");
            assert_eq!(place(cx, id), n);
        }
        for n in [4, 3, 2, 1, 0, 0] {
            press(cx, "down");
            assert_eq!(place(cx, id), n);
        }
    }
    let field = center(cx, "knob-102");
    for n in [1, 2, 3, 4, 5, 5] {
        cx.simulate_event(gpui::ScrollEvent {
            position: field,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(9.))),
            ..Default::default()
        });
        paint(cx);
        assert_eq!(place(cx, SLOPE), n);
    }
    for n in [0, 2, 4, 1, 3, 5] {
        cx.simulate_click(field, Modifiers::none());
        paint(cx);
        let line = center(cx, format!("option-{n}").leak());
        cx.simulate_click(line, Modifiers::none());
        paint(cx);
        assert_eq!(place(cx, SLOPE), n);
        // The list opens with the check and the mark of the keys on it.
        cx.simulate_click(field, Modifiers::none());
        paint(cx);
        assert_eq!(chosen(cx, "ListItem"), [names[n]]);
        press(cx, "enter");
        assert_eq!(place(cx, SLOPE), n);
    }
}
