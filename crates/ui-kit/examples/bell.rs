//! A headless panel for the patch in sound-kit/examples/bell.rs.
use gpui::{
    Context, Entity, Modifiers, MouseButton, TestAppContext, Window, div, point, prelude::*, px,
    size,
};
use moss_sound_kit::{Mode, Patch, envelope_level};
use moss_ui_kit::parameters::{Edit, EnvelopeKnobs, Parameters};
use std::collections::BTreeMap;
#[path = "../../sound-kit/examples/bell/patch.rs"]
mod patch;

struct Bell {
    params: Entity<Parameters>,
    patch: Patch,
    preview: bool,
    menu: Option<(u16, gpui::Point<gpui::Pixels>)>,
}

impl Bell {
    fn new(cx: &mut Context<Self>) -> Self {
        let params = cx.new(|cx| Parameters::new(patch::TABLE, None, cx));
        cx.observe(&params, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&params, |b, _, edit: &Edit, cx| b.edit(edit, cx))
            .detach();
        let patch = patch::patch(params.read(cx).values());
        Self {
            params,
            patch,
            preview: false,
            menu: None,
        }
    }
    fn edit(&mut self, edit: &Edit, cx: &mut Context<Self>) {
        match *edit {
            Edit::Turn { finished, .. } => self.preview = !finished,
            Edit::Reset(_) | Edit::LetGo(_) => self.preview = false,
            Edit::Menu { id, at } => {
                self.menu = Some((id, at));
                return;
            }
        }
        self.patch = patch::patch(self.params.read(cx).values());
    }
    fn refresh(&mut self, values: &BTreeMap<u16, f64>, cx: &mut Context<Self>) {
        if self.params.update(cx, |p, _| p.update_values(values)) {
            self.patch = patch::patch(self.params.read(cx).values());
            cx.notify();
        }
    }
    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(edit) = self.params.update(cx, |p, _| p.finish(true)) {
            self.edit(&edit, cx);
        }
    }
}

const ADSR: EnvelopeKnobs = EnvelopeKnobs {
    ids: [1, 2, 3, 4],
    release: true,
    level: envelope_level,
};

impl Render for Bell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.params.read(cx);
        let envelope = div().relative().w_full().h(px(134.));
        let knobs = div().w_full().h(px(106.));
        let body = div()
            .w(px(435.))
            .h(px(266.))
            .child(p.envelope_card(envelope, "Level", ADSR, false, 28.))
            .child(p.tabs(div().w_full().h(px(26.)), 8))
            .child(p.card(knobs, "Tone", &[5, 6, 7]));
        p.panel(body, size(px(435.), px(266.)))
    }
}

fn main() {
    let mut app = TestAppContext::single();
    let (bell, cx) = app.add_window_view(|_, cx| Bell::new(cx));
    cx.simulate_resize(size(px(435.), px(266.)));
    bell.update(cx, |b, cx| b.refresh(&[(5, 1200.)].into(), cx));
    let none = Modifiers::none();
    let at = cx.debug_bounds("knob-5").unwrap().center();
    assert_eq!(cx.read(|cx| bell.read(cx).patch.cutoff_hz), 1200.);
    cx.simulate_click(at, Modifiers { alt: true, ..none });
    assert_eq!(cx.read(|cx| bell.read(cx).patch.cutoff_hz), 2400.);
    cx.simulate_mouse_down(at, MouseButton::Right, none);
    cx.simulate_mouse_up(at, MouseButton::Right, none);
    assert_eq!(cx.read(|cx| bell.read(cx).menu), Some((5, at)));
    let tab = cx.debug_bounds("tab-8-1").unwrap().center();
    cx.simulate_click(tab, none);
    assert!(cx.read(|cx| bell.read(cx).patch.mode == Mode::Band));
    for (name, dx, dy) in [("knob-5", 0., -20.), ("envelope-1-attack", 15., 0.)] {
        let from = cx.debug_bounds(name).unwrap().center();
        let to = from + point(px(dx), px(dy));
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        assert!(cx.read(|cx| bell.read(cx).preview));
        if dx == 0. {
            cx.simulate_mouse_up(to, MouseButton::Left, none);
        } else {
            bell.update(cx, Bell::close);
        }
        assert!(!cx.read(|cx| bell.read(cx).preview));
    }
    cx.read(|cx| {
        let p = &bell.read(cx).patch;
        assert!(p.cutoff_hz > 2400. && p.amp.attack_ms > 1.);
    });
}

#[test]
fn edits_refresh_the_patch_and_close_finishes_the_preview() {
    main();
}
