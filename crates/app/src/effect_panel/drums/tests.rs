use super::*;
use crate::effect_panel::family::example::tests::open_example;
use crate::effect_panel::family::homes::{self, Look};
use crate::effect_panel::tests::name_in_focus;
use gpui::{TestAppContext, VisualTestContext};
use moss_project_session::Instrument;
use std::cell::RefCell;
use std::rc::Rc;

const FACE: Face = Face::Instrument(Instrument::Drums);
const SIZES: [Layout; 2] = [Layout::LARGE, Layout::LOW];
/// A pad without a body.
const CLOSED_HAT: usize = 4;

fn open(cx: &mut TestAppContext, layout: Layout) -> (Entity<Panels>, &mut VisualTestContext) {
    let (panels, cx) = open_example(cx, FACE, &DRUMS);
    // An open tile is there at once.
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + layout.height)));
    paint(cx);
    (panels, cx)
}

fn panel(cx: &VisualTestContext, panels: &Entity<Panels>) -> Entity<Panel> {
    cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone())
}

fn show(cx: &mut VisualTestContext, panels: &Entity<Panels>, open: Open) {
    panel(cx, panels).update(cx, |panel, cx| panel.show(open, cx));
    paint(cx);
}

fn paint(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

/// All that the window tells the song from now on.
fn told(cx: &mut VisualTestContext, panels: &Entity<Panels>) -> Rc<RefCell<Vec<PanelEvent>>> {
    let told: Rc<RefCell<Vec<PanelEvent>>> = Rc::default();
    let keep = told.clone();
    let panel = panel(cx, panels);
    cx.update(|_, cx| {
        cx.subscribe(&panel, move |_, event: &PanelEvent, _| {
            keep.borrow_mut().push(event.clone());
        })
        .detach();
    });
    told
}

#[gpui::test]
fn every_number_has_one_home(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::drums::tests::every_number_has_one_home";
    let look = |page, part, chosen: usize| Look {
        open: Open {
            page,
            part,
            chosen: Some(chosen as u128),
        },
        ..Look::default()
    };
    let of_pads = (0..PADS.len()).flat_map(|pad| (0..3).map(move |part| (Some(part), pad)));
    let mut looks: Vec<_> = of_pads.map(|(part, pad)| look(0, part, pad)).collect();
    looks.extend([look(0, None, 0), look(0, Some(3), 0), look(MIX, None, 0)]);
    homes::every_number_has_one_home(TEST, FACE, &DRUMS, &looks, cx);
}

#[gpui::test]
fn a_knob_without_use_says_so_and_still_turns(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        let ids = knobs_of_pad(CLOSED_HAT);
        let body = ids[Of::Body as usize];
        let at = |part| Open {
            part: Some(part),
            chosen: Some(CLOSED_HAT as u128),
            ..Open::default()
        };
        show(cx, &panels, at(0));
        let view = panel(cx, &panels);
        let params = cx.read(|cx| view.read(cx).parameters.clone());
        let quiet = |cx: &VisualTestContext, of: Of| {
            cx.read(|cx| look::is_quiet(params.read(cx), ids[of as usize]))
        };
        assert!(quiet(cx, Of::Body) && quiet(cx, Of::Sweep));
        assert!(!quiet(cx, Of::Noise) && !quiet(cx, Of::Hold));
        let before = cx.read(|cx| params.read(cx).value(body));
        let ring = cx.debug_bounds(format!("knob-{body}").leak()).unwrap();
        let none = gpui::Modifiers::none();
        cx.simulate_mouse_down(ring.center(), MouseButton::Left, none);
        let up = ring.center() - point(px(0.), px(30.));
        cx.simulate_mouse_move(up, MouseButton::Left, none);
        cx.simulate_mouse_up(up, MouseButton::Left, none);
        assert!(cx.read(|cx| params.read(cx).value(body)) > before);
    }
}

#[gpui::test]
fn the_arrows_go_from_pad_to_pad_and_return_strikes_it(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        let told = told(cx, &panels);
        let params = panel(cx, &panels);
        let params = cx.read(|cx| params.read(cx).parameters.clone());
        let mut passed = Vec::new();
        while passed.last().is_none_or(|name| name != "Kit") {
            assert!(passed.len() < 60, "Tab reaches {passed:?}");
            cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
            paint(cx);
            passed.push(name_in_focus(cx));
        }
        let now = |cx: &VisualTestContext| {
            let panel = panel(cx, &panels);
            cx.read(|cx| PADS[chosen(panel.read(cx).open)].1)
        };
        for (keys, name) in [
            ("right", "Snare"),
            ("down", "Snare"),
            ("up", "Pedal Hat"),
            ("up up up", "Ride"),
            ("right right right", "Shaker"),
            ("left left left left", "Crash"),
        ] {
            cx.simulate_keystrokes(keys);
            paint(cx);
            assert_eq!(now(cx), name, "after {keys}");
        }
        assert!(told.borrow().is_empty(), "the arrows make no sound");
        cx.simulate_keystrokes("enter");
        let crash = PADS[12].0;
        let expected = [
            PanelEvent::Play(7, crash, Some(USUAL_VELOCITY)),
            PanelEvent::Release(7, crash),
        ];
        assert_eq!(*told.borrow(), expected);
    }
}
