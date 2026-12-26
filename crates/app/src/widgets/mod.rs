//! Shared controls and the parts that draw the project.

pub(super) mod editor_paint;
mod menus;
pub(super) mod text_field;

use std::cell::Cell;
use std::rc::Rc;

use crate::project_window::layout::TITLE_ROW_HEIGHT;
use gpui::{
    ClickEvent, Div, FontWeight, MouseButton, MouseMoveEvent, Pixels, Point, Size, Stateful, div,
    point, prelude::*, px,
};
pub use menus::{MenuLine, Menus};
pub use moss_ui_kit::*;

/// Keep the top left in reach even if the panel no longer fits, and leave the title bar alone.
pub fn inside(at: Point<Pixels>, panel: Size<Pixels>, window: Size<Pixels>) -> Point<Pixels> {
    point(
        at.x.min(window.width - panel.width).max(px(0.)),
        (at.y.min(window.height - panel.height)).max(px(TITLE_ROW_HEIGHT)),
    )
}

/// `bar` is where a Mac has the title of the window, so it moves the window and does what a
/// double-click does there. Linux and Windows have a bar of their own for that.
/// `is_grabbed` belongs to the window. Whatever can be pressed in the bar stops the press.
pub fn moves_window(bar: Stateful<Div>, is_grabbed: &Rc<Cell<bool>>) -> Stateful<Div> {
    if !cfg!(target_os = "macos") {
        return bar;
    }
    let [pressed, released, outside, moved] = [(); 4].map(|()| is_grabbed.clone());
    bar.on_mouse_down(MouseButton::Left, move |_, _, _| pressed.set(true))
        .on_mouse_up(MouseButton::Left, move |_, _, _| released.set(false))
        .on_mouse_up_out(MouseButton::Left, move |_, _, _| outside.set(false))
        .on_mouse_move(move |event: &MouseMoveEvent, window, _| {
            let is_down = event.pressed_button == Some(MouseButton::Left);
            if moved.take() && is_down {
                window.start_window_move();
            }
        })
        .on_click(|click: &ClickEvent, window, _| {
            if click.click_count() == 2 {
                window.titlebar_double_click();
            }
        })
}

/// A small dialog that asks for a name or shows a list, see [`over_window`].
pub fn dialog(selector: &'static str, title: &'static str) -> Div {
    empty_dialog(selector)
        .w(px(400.0))
        .p_4()
        .gap_3()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
}

/// From top to bottom, whatever is put into it.
pub fn empty_dialog(selector: &'static str) -> Div {
    div()
        .debug_selector(|| selector.into())
        .occlude()
        .flex()
        .flex_col()
        .floating()
        .key_context("TextField")
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

/// Darkens the whole window, and shows a dialog in its middle.
pub fn over_window(dialog: Div) -> Div {
    div()
        .absolute()
        .inset_0()
        .occlude()
        .bg(theme::shade())
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.0))
        .text_color(theme::text())
        .child(dialog)
}

/// A narrow panel for checking shared controls without opening an audio device.
#[cfg(feature = "capture")]
pub fn capture_controls(args: &crate::args::Args) -> std::process::ExitCode {
    use gpui::{Window, size};
    use std::process::ExitCode;
    use text_field::TextField;
    struct Panel(gpui::Entity<TextField>, gpui::Entity<TextField>);
    impl Render for Panel {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .text_size(px(13.0))
                .bg(theme::panel())
                .text_color(theme::text())
                .child(self.0.clone())
                .child(self.1.clone())
                .child(popup(
                    "input",
                    vec![(1, "Studio Keyboard".into())],
                    &1,
                    false,
                    None,
                    |_, _, _| {},
                ))
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(toggle("play", "Play", true))
                        .child(button("stop", "Stop")),
                )
        }
    }
    let Some((path, _)) = args.capture.as_ref().filter(|_| args.mute) else {
        eprintln!("Use --mute --show controls --capture PATH 0.");
        return ExitCode::FAILURE;
    };
    let mut cx = gpui::HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        std::sync::Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let result = cx
        .open_window(size(px(224.), px(148.)), |_, cx| {
            let search = cx.new(|cx| TextField::new("Search", cx));
            let name =
                cx.new(|cx| TextField::with_value("Studio Piano — 青苔工作室 Take 12".into(), cx));
            cx.new(|_| Panel(search, name))
        })
        .and_then(|window| {
            cx.update_window(window.into(), |_, w, cx| {
                w.draw(cx).clear(cx);
                w.render_to_image()
            })?
        })
        .and_then(|image| Ok(image.save(path)?));
    if let Err(error) = result {
        eprintln!("Cannot save controls. {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
