//! Exercise a window that keeps something for itself: a lane, a stroke in the hand, a key that
//! sounds and a search that takes its time.

use super::*;
use crate::effect_panel::tests::{center, name_in_focus};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use live::Picture;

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
        let notes = panel.tell(cx, |own: &mut Voices| std::mem::take(&mut own.stroke));
        if keep && !notes.is_empty() {
            cx.emit(PanelEvent::Chord(panel.data.slot, 60, notes.clone()));
        }
        !notes.is_empty()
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
