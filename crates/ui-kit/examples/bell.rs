//! A headless panel for the patch in sound-kit/examples/bell.rs.
use gpui::{
    Context, Entity, Modifiers, MouseButton, TestAppContext, Window, div, point, prelude::*, px,
    size,
};
use moss_sound_kit::{Parameter, Unit::*, choice, range};
use moss_ui_kit::parameters::{Edit, Parameters};

const TABLE: &[Parameter] = &[
    range(1, "Attack", Milliseconds, 0., 10., 500., 1.),
    range(2, "Decay", Milliseconds, 0., 20., 500., 8.),
    range(3, "Sustain", Percent, 0., 50., 100., 25.),
    range(4, "Release", Milliseconds, 0., 10., 500., 5.),
    range(5, "Cutoff", Hertz, 20., 1200., 20000., 2400.),
    range(6, "Resonance", Percent, 0., 50., 100., 10.),
    choice(8, "Filter", &["Low", "Band", "High", "Off"], 0.),
    range(7, "Gain", Factor, 0., 0.5, 1., 0.5),
];

struct Bell(Entity<Parameters>);

impl Render for Bell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.0.read(cx);
        let envelope = div().relative().w_full().h(px(134.));
        let knobs = div().w_full().h(px(106.));
        let body = div()
            .w(px(435.))
            .h(px(266.))
            .child(p.envelope_card(envelope, "Level", [1, 2, 3, 4], true, false, 28.))
            .child(p.tabs(div().w_full().h(px(26.)), 8))
            .child(p.card(knobs, "Tone", &[5, 6, 7]));
        p.panel(body, size(px(435.), px(266.)))
    }
}

fn main() {
    let mut app = TestAppContext::single();
    let (bell, cx) = app.add_window_view(|_, cx| {
        let params = cx.new(|cx| {
            let mut p = Parameters::new(TABLE, None, cx);
            p.sync(&[(5, 2400.), (6, 10.)].into(), &Default::default());
            p
        });
        cx.observe(&params, |_, _, cx| cx.notify()).detach();
        Bell(params)
    });
    cx.simulate_resize(size(px(435.), px(266.)));
    let params = cx.read(|cx| bell.read(cx).0.clone());
    let mut edits = cx.events(&params);
    let none = Modifiers::none();
    for (name, id, dx, dy) in [("knob-5", 5, 0., -20.), ("envelope-1-attack", 1, 15., 0.)] {
        let from = cx.debug_bounds(name).unwrap().center();
        let to = from + point(px(dx), px(dy));
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        let Edit::Turn {
            values,
            finished: false,
        } = edits.try_recv().unwrap()
        else {
            panic!()
        };
        assert_eq!(values[0].0, id);
        assert_eq!(
            edits.try_recv().unwrap(),
            Edit::Turn {
                values,
                finished: true
            }
        );
        assert!(edits.try_recv().is_err());
    }
}

#[test]
fn knob_and_handle_send_a_preview_and_the_same_final_value() {
    main();
}
