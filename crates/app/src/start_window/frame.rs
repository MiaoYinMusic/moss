//! The upper and the lower edge of the start window.

use gpui::{
    App, Bounds, ClickEvent, Context, Div, FontWeight, IntoElement, MouseButton, MouseMoveEvent,
    SharedString, Stateful, canvas, div, fill, linear_color_stop, linear_gradient, point,
    prelude::*, px, rgb, size,
};

use super::{Page, StartEvent, StartWindow, Step, soft};
use crate::widgets::icons::{Icon, icon};
use crate::{widgets, widgets::theme};

/// Also where macOS has its three buttons, whose place is [`BUTTONS`].
pub(super) const TOOLBAR: f32 = 46.;
pub(super) const FOOTER: f32 = 40.;
/// With buttons of 14 points, they are in the middle of the toolbar.
pub const BUTTONS: (f32, f32) = (15., 16.);

impl StartWindow {
    pub(super) fn toolbar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let back = match &self.page {
            // The way back is in the same place. The second click of a double-click is not for it.
            Page::New => round_button("join-invite", Icon::People, t!("Join"))
                .tooltip(widgets::tip(t!("Join   ⌘J")))
                .on_click(cx.listener(|this, click: &ClickEvent, window, cx| {
                    if click.click_count() == 1 {
                        this.show_join(window, cx);
                    }
                })),
            Page::Join(Step::Copy { .. }) => round_button("back-to-invite", Icon::Back, t!("Back"))
                .on_click(cx.listener(|this, _, window, cx| this.go_back(window, cx))),
            Page::Join(_) => round_button("new-project", Icon::Back, t!("Back")).on_click(
                cx.listener(|this, click: &ClickEvent, window, cx| {
                    if click.click_count() == 1 {
                        this.go_back(window, cx);
                    }
                }),
            ),
        };
        let open = round_button("open-panel", Icon::Folder, t!("Open…"))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(StartEvent::OpenPanel)));
        let title = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(7.))
            .child(logo())
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::BOLD)
                    .child(crate::application::start_title(cx)),
            );
        let bar = div()
            .id("start-toolbar")
            .debug_selector(|| "start-toolbar".into())
            .relative()
            .flex_none()
            .h(px(TOOLBAR))
            .px(px(16.))
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .bg(theme::bar())
            .border_b_1()
            .border_color(theme::border())
            .child(title)
            // The welcome has larger ones.
            .when(!self.is_first() || !matches!(self.page, Page::New), |bar| {
                bar.child(open).child(back)
            });
        // Linux has a bar of its own above this one.
        bar.when(cfg!(target_os = "macos"), |bar| self.moves_window(bar, cx))
    }

    /// As every title bar on a Mac does.
    fn moves_window(&self, bar: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        let release = cx.listener(|this, _, _, _| this.is_grabbed = false);
        bar.on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, _| this.is_grabbed = true),
        )
        .on_mouse_up(MouseButton::Left, release)
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, _| {
            let is_down = event.pressed_button == Some(MouseButton::Left);
            if std::mem::take(&mut this.is_grabbed) && is_down {
                window.start_window_move();
            }
        }))
        .on_click(|click: &ClickEvent, window, _| {
            if click.click_count() == 2 {
                window.titlebar_double_click();
            }
        })
    }

    /// At the first start there is nothing to reopen.
    pub(super) fn has_footer(&self, cx: &App) -> bool {
        !self.is_first() || self.project_open || crate::updates::ready(cx).is_some()
    }

    pub(super) fn footer(&self, cx: &Context<Self>) -> Div {
        let is_on = self.data.reopen_last;
        let reopen = div()
            .id("reopen-last")
            .debug_selector(|| "reopen-last".into())
            .relative();
        let reopen = widgets::findable(reopen, "reopen-last", t!("Reopen Last Project"))
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .child(switch(is_on))
            .child(t!("Reopen Last Project"))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(StartEvent::ReopenLast(!is_on))));
        let update = crate::updates::ready(cx).map(|version| {
            let text: SharedString = t!("Update to Moss {version}…", version).into();
            let button = div()
                .id("update")
                .debug_selector(|| "update".into())
                .relative();
            widgets::findable(button, "update", text.clone())
                .h(px(29.))
                .px(px(6.))
                .flex()
                .items_center()
                .gap(px(7.))
                .rounded(px(7.))
                .text_color(soft())
                .cursor_pointer()
                .hover(|style| style.bg(gpui::white().opacity(0.05)))
                .child(icon(Icon::Download, 14., soft()))
                .child(text)
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(crate::commands::CheckForUpdates), cx);
                })
        });
        let cancel = widgets::button("cancel-start", t!("Cancel"))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(StartEvent::Close)));
        div()
            .debug_selector(|| "start-footer".into())
            .flex_none()
            .h(px(FOOTER))
            .px(px(22.))
            .flex()
            .items_center()
            .gap_2()
            .bg(theme::bar())
            .border_t_1()
            .border_color(theme::border())
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .when(!self.is_first(), |footer| footer.child(reopen))
            .child(div().flex_1())
            .children(update)
            .when(self.project_open, |footer| footer.child(cancel))
    }
}

fn round_button(id: &'static str, shape: Icon, label: &'static str) -> Stateful<Div> {
    let button = div().id(id).debug_selector(|| id.into()).relative();
    widgets::findable(button, id, label)
        .h(px(29.))
        .px(px(10.5))
        .flex()
        .items_center()
        .gap(px(7.))
        .rounded_full()
        .bg(theme::capsule())
        .border_1()
        .border_color(theme::divider())
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|style| style.bg(theme::control_hover()))
        // A press here is not one on the bar behind it.
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(icon(shape, 17., theme::text()))
        .child(label)
}

fn switch(is_on: bool) -> Div {
    let knob = div()
        .size(px(13.))
        .rounded_full()
        .bg(rgb(0xf3f4f5))
        .shadow_sm();
    let groove = match is_on {
        true => theme::accent(),
        false => rgb(0x505457).into(),
    };
    div()
        .w(px(29.))
        .h(px(17.))
        .p(px(1.))
        .border_1()
        .border_color(gpui::white().opacity(0.06))
        .flex()
        .when(is_on, |groove| groove.justify_end())
        .rounded_full()
        .bg(groove)
        .child(knob)
}

/// The blades of the icon, see `assets/icon.swift`.
fn logo() -> impl IntoElement {
    const BLADES: [f32; 15] = [
        11., 15., 20., 17., 26., 33., 24., 35., 29., 21., 31., 19., 23., 15., 12.,
    ];
    const SCALE: f32 = 0.52;
    let blades = canvas(
        |_, _, _| (),
        |place, (), window, _| {
            let green = linear_gradient(
                180.,
                linear_color_stop(rgb(0xc4f28e), 0.),
                linear_color_stop(rgb(0x418043), 1.),
            );
            for (i, height) in BLADES.into_iter().enumerate() {
                let at = point(px(i as f32 * 3.4 * SCALE), px((18. - height / 2.) * SCALE));
                let blade = size(px(2.5 * SCALE), px(height * SCALE));
                let blade = fill(Bounds::new(place.origin + at, blade), green);
                window.paint_quad(blade.corner_radii(px(1.25 * SCALE)));
            }
        },
    );
    blades.flex_none().w(px(50. * SCALE)).h(px(36. * SCALE))
}
