//! Exercise a window that keeps something for itself: a lane, a stroke in the hand, a key that
//! sounds and a search that takes its time.

use super::*;
use crate::effect_panel::tests::{center, name_in_focus};
use crate::widgets::parameters::Press;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use live::Picture;
use tests::{key, page_key};

/// The notes that a hand picks for the key 60 are one step of the song, when it lets go.
#[derive(Default)]
struct Voices {
    lane: u8,
    stroke: Vec<u8>,
    /// How much of a search is done, out of 3.
    done: Option<u8>,
}

impl Alive for Voices {
    fn hear(&mut self, _: &News) -> Wants {
        let Some(done) = &mut self.done else {
            return Wants::default();
        };
        *done += 1;
        let is_done = *done == 3;
        if is_done {
            self.done = None;
        }
        Wants {
            controls: true,
            turns: is_done.then_some((SCALE, 80.)).into_iter().collect(),
            ..Wants::default()
        }
    }

    fn pictures(&self, _: &Shown, _: Layout) -> Vec<Picture> {
        Vec::new()
    }
}

const SCALE: u16 = 3030;

static VOICES: Family = Family {
    title: |_, _, _| Vec::new(),
    stage: |panel, layout, cx| {
        let done = panel.own::<Voices>(cx).done;
        let said = done.map(|done| div().debug_selector(move || format!("done-{done}")));
        let lane = panel.own::<Voices>(cx).lane;
        let lanes = ["Notes", "Lengths", "Strengths", "Chances"]
            .map(Into::into)
            .to_vec();
        let choose = |panel: &mut Panel, lane: usize, cx: &mut Context<Panel>| {
            panel.tell(cx, |own: &mut Voices| own.lane = lane as u8);
        };
        let lanes = look::own_choice(panel, "lane", n!("Page"), lanes, lane.into(), choose, cx);
        let lanes = area(600., 60., 100., 24.).child(lanes);
        let stage = div().children(said).child(lanes);
        match panel.open.page {
            0 => stage,
            _ => stage.child((example::notes::NOTES.stage)(panel, layout, cx)),
        }
    },
    cards: |_, _, _| div(),
    notes: |_| BTreeMap::new(),
    let_go: |panel, keep, cx| {
        let (notes, work) = panel.tell(cx, |own: &mut Voices| {
            let work = own.done.take_if(|_| !keep);
            (std::mem::take(&mut own.stroke), work)
        });
        let was_there = !notes.is_empty() || work.is_some();
        if keep && !notes.is_empty() {
            cx.emit(PanelEvent::Chord(panel.data.slot, 60, notes));
        }
        was_there
    },
    live: || Box::new(Voices::default()),
    ..example::REVERB
};

fn data() -> PanelData {
    let device = Face::Midi(MidiEffect::Velocity);
    let sound = Sound {
        device: Some(device),
        ..Sound::default()
    };
    preview::data(device, 7, sound)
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
    let news = News {
        heard: &BTreeMap::new(),
        meters: Meters::default(),
        song: Song::default(),
        ask: &(),
    };
    panels.update(cx, |panels, cx| panels.hear(7, &news, cx));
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
        let at = center(cx, "velocity-keyboard");
        let none = Modifiers::none();
        let mut downs = || {
            let all = std::iter::from_fn(|| events.try_recv().ok());
            let keys = all.filter_map(|event| match event {
                PanelEvent::Play(7, _, is_down) => Some(is_down),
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
fn a_stroke_is_kept_when_the_window_goes_and_given_up_at_escape(cx: &mut TestAppContext) {
    for (leave, is_kept) in [
        (ESCAPE, false),
        (CLOSE, true),
        (PAGE, true),
        (OTHER_APP, true),
        // There is nothing left that could keep it.
        (GONE, false),
    ] {
        let (panels, cx) = open(cx);
        let mut events = cx.events(&panels);
        panel(cx, &panels).update(cx, |p, cx| {
            p.tell(cx, |own: &mut Voices| own.stroke.extend([64, 67]));
        });
        leave(cx, &panels);
        paint(cx);
        let mut chords = Vec::new();
        while let Ok(event) = events.try_recv() {
            chords.extend(matches!(event, PanelEvent::Chord(..)).then_some(event));
        }
        let kept = PanelEvent::Chord(7, 60, vec![64, 67]);
        assert_eq!(chords, Vec::from_iter(is_kept.then_some(kept)));
        if leave as usize == ESCAPE as usize {
            let page = panel(cx, &panels).read_with(cx, |p, _| p.open.page);
            assert_eq!(page, 1, "Escape gives up one thing at a time");
        }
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
fn a_work_that_takes_its_time_shows_how_far_it_is_and_ends_in_one_step(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx);
    let mut events = cx.events(&panels);
    panel(cx, &panels).update(cx, |p, cx| {
        p.tell(cx, |own: &mut Voices| own.done = Some(0));
    });
    paint(cx);
    for done in ["done-0", "done-1", "done-2"] {
        assert!(cx.debug_bounds(done).is_some(), "{done} should be shown");
        assert!(events.try_recv().is_err());
        hear(cx, &panels);
    }
    let turn = PanelEvent::Turn {
        slot: 7,
        knobs: vec![(SCALE, 80.)],
        finished: true,
    };
    assert_eq!(events.try_recv().unwrap(), turn);
    // The search is over, and what it has found stands there now.
    hear(cx, &panels);
    assert!(events.try_recv().is_err());
    let value = cx.read(|cx| {
        panels
            .read(cx)
            .get(7)
            .unwrap()
            .panel
            .read(cx)
            .value(SCALE, cx)
    });
    assert_eq!(value, 80.);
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

    while name_in_focus(cx) != "Page" {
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
    }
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
fn another_alternative_gets_nothing_of_a_stroke_or_a_work(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx);
    let mut events = cx.events(&panels);
    let at = center(cx, "velocity-keyboard");
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    panel(cx, &panels).update(cx, |p, cx| {
        p.tell(cx, |own: &mut Voices| {
            own.stroke.push(64);
            own.done = Some(0);
        });
    });
    hear(cx, &panels);
    panels.update(cx, |panels, cx| panels.song_changed(cx));
    for _ in 0..3 {
        hear(cx, &panels);
    }
    panels.update(cx, |panels, cx| panels.close(7, cx));
    paint(cx);
    let mut downs = Vec::new();
    while let Ok(event) = events.try_recv() {
        let PanelEvent::Play(7, _, is_down) = event else {
            panic!("{event:?} is for the other alternative");
        };
        downs.push(is_down);
    }
    assert_eq!(downs, [true, false]);
}

/// Of the first and the last band.
const SLOPE: u16 = 102;
const LAST_SLOPE: u16 = 802;

/// Two bands of an EQ whose numbers have no knob here: a grip for each, and one stop for both.
static BANDS: Family = Family {
    title: |_, _, _| Vec::new(),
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
    ..example::REVERB
};

fn open_bands(cx: &mut TestAppContext) -> (Entity<Panels>, &mut VisualTestContext) {
    let (panels, cx) = cx.add_window_view(|_, cx| {
        let device = Face::Fx(Effect::Eq);
        let sound = Sound {
            device: Some(device),
            ..Sound::default()
        };
        let mut panels = Panels::default();
        panels.open_as(preview::data(device, 7, sound), Some(&BANDS), cx);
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
    while name_in_focus(cx) != "Bands" {
        cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
        paint(cx);
    }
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
        while cx.update(|w, cx| params.read(cx).focused(w)) != Some(id) {
            cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
            paint(cx);
        }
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
