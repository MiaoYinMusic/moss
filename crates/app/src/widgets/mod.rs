//! Shared controls and the parts that draw the project.

pub(super) mod editor_paint;
mod menus;
mod motion;
pub(super) mod text_field;

use crate::project_window::layout::BELOW_TITLE_ROW;
use gpui::{
    ClickEvent, Div, FontWeight, MouseButton, Pixels, Point, Size, Stateful, deferred, div, point,
    prelude::*, px,
};
pub(crate) use menus::menu_strip_is_open;
pub use menus::{MenuLine, Menus, hide_tip_while_menu_is_open, tip};
pub use moss_ui_kit::*;
#[allow(unused_imports)]
pub use motion::Scales;
#[cfg(any(test, feature = "drive"))]
pub use motion::Still;
pub use motion::{Opening, glide, glide_if, glide_to, light_at, mix};

/// Keep the top left in reach even if the panel no longer fits, and leave the title bar alone.
pub fn inside(at: Point<Pixels>, panel: Size<Pixels>, window: Size<Pixels>) -> Point<Pixels> {
    point(
        at.x.min(window.width - panel.width).max(px(0.)),
        (at.y.min(window.height - panel.height)).max(px(BELOW_TITLE_ROW)),
    )
}

/// `bar` is where a Mac has the title of the window, so it moves the window and does what a
/// double-click does there. Linux and Windows have a bar of their own for that.
/// It begins with the press, because the first move of a quick drag is already outside of the bar.
/// Whatever can be pressed in the bar stops the press.
pub fn moves_window(bar: Stateful<Div>) -> Stateful<Div> {
    if !cfg!(target_os = "macos") {
        return bar;
    }
    bar.on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
        .on_click(|click: &ClickEvent, window, _| {
            if click.click_count() == 2 {
                window.titlebar_double_click();
            }
        })
}

/// For what an item of the menus can open. On Windows and Linux, keep Enter with the
/// menu that ran the item until the key comes up.
pub fn without_menu_key(root: Div) -> Div {
    #[cfg(not(target_os = "macos"))]
    let root = crate::app_menu::without_menu_key(root);
    root
}

/// A small dialog that asks for a name or shows a list, see [`over_window`].
pub fn dialog(selector: &'static str, title: impl IntoElement) -> Div {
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

/// Around all that is in a window where Moss can ask something. GPUI hangs its question, which Linux
/// has, below the layer that it has drawn last over the window, and all that is above that layer gets
/// the keys first. So the last layer is an empty one out here, where nothing takes a key.
pub fn below_questions(content: impl IntoElement) -> Div {
    // A layer of a layer, such as a menu of a menu, is drawn after all the others.
    let inner = deferred(gpui::Empty).priority(usize::MAX);
    let last = deferred(inner).priority(usize::MAX);
    div().size_full().child(content).child(last)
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
