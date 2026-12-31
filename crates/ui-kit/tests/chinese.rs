//! Moss chooses its language once, so what needs another one than English runs in a program of
//! its own.

use gpui::{
    Context, Entity, Modifiers, MouseButton, MouseDownEvent, TestAppContext, Window, div,
    prelude::*, px,
};
use moss_sound_kit::{Parameter, choice, switch};
use moss_ui_kit::{
    parameters::{Edit, Parameters, name_of},
    words,
};

const TABLE: &[Parameter] = &[choice(1, "Filter", &["Off", "Low Pass", "High Pass"], 1.)];

struct View(Entity<Parameters>);

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let knob = self.0.read(cx).control(1, false);
        div().w(px(120.)).h(px(80.)).child(knob)
    }
}

#[gpui::test]
fn a_choice_is_typed_as_the_window_shows_it_or_in_english(cx: &mut TestAppContext) {
    words::start("zh-Hans");
    let (view, cx) = cx.add_window_view(|_, cx| {
        let parameters = cx.new(|cx| Parameters::new(TABLE, Some(|_, _| (0., 0.)), cx));
        cx.observe(&parameters, |_, _, cx| cx.notify()).detach();
        View(parameters)
    });
    let parameters = cx.read(|cx| view.read(cx).0.clone());
    let mut events = cx.events(&parameters);
    for (typed, value) in [("高通", 2.), ("Low Pass", 1.), ("关", 0.)] {
        cx.run_until_parked();
        let position = cx.debug_bounds("knob-1").unwrap().center();
        cx.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count: 2,
            modifiers: Modifiers::none(),
            first_mouse: false,
        });
        cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
        cx.simulate_input(typed);
        cx.simulate_keystrokes("enter");
        let turn = Edit::Turn {
            values: vec![(1, value)],
            finished: true,
        };
        assert_eq!(events.try_recv().ok(), Some(turn), "{typed}");
    }
}

#[test]
fn the_latch_of_the_arpeggiator_is_no_automation_mode() {
    words::start("zh-Hans");
    assert_eq!(name_of(&switch(1, "Latch", false)), "闩锁");
}
