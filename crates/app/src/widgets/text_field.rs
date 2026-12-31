pub use moss_ui_kit::text_field::*;

#[cfg(feature = "capture")]
use super::theme;
#[cfg(feature = "capture")]
use gpui::{App, Context, EntityInputHandler, Focusable, Window, div, prelude::*};

#[cfg(feature = "capture")]
pub(crate) fn preview(name: &str, window: &mut Window, cx: &mut App) -> gpui::AnyView {
    struct Preview(Vec<gpui::Entity<TextField>>);

    impl Render for Preview {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .flex_col()
                .p_4()
                .gap_3()
                .bg(theme::panel())
                .children(self.0.iter().cloned())
        }
    }

    let title = if name == "field-narrow" {
        "Lead Vocals • 主唱 • Take 3"
    } else {
        "主唱 • Take 3"
    };
    let input = cx.new(|cx| TextField::with_value(title.into(), cx));
    input.update(cx, |field, cx| {
        field.focus_handle(cx).focus(window, cx);
        if name != "field-selection" {
            let end = field.text().encode_utf16().count();
            field.set_selected_text_range(end..end, window, cx);
            field.replace_and_mark_text_in_range(None, " ni", Some(3..3), window, cx);
        }
    });
    let search = cx.new(|cx| TextField::new("Search", cx));
    let long = cx.new(|cx| {
        TextField::with_value(
            "🎹 Café • Electric Piano and Strings (Alternate Take)".into(),
            cx,
        )
    });
    let invalid = cx.new(|cx| {
        let mut field = TextField::with_value("128..0".into(), cx);
        field.is_wrong = true;
        field
    });
    cx.new(|_| Preview(vec![input, search, long, invalid]))
        .into()
}

#[cfg(test)]
mod tests {
    use super::{ConsumeKey, TextField, Undo};
    use gpui::{
        ClipboardItem, Context, Entity, EntityInputHandler, Focusable, KeyBinding, KeyDownEvent,
        Keystroke, Modifiers, TestAppContext, VisualTestContext, Window, div, prelude::*,
    };
    use std::ops::Range;

    fn field<'a>(
        cx: &'a mut TestAppContext,
        value: &str,
    ) -> (Entity<TextField>, &'a mut VisualTestContext) {
        cx.add_window_view(|window, cx| {
            let field = TextField::with_value(value.into(), cx);
            field.focus_handle(cx).focus(window, cx);
            field
        })
    }

    fn check(
        cx: &mut VisualTestContext,
        field: &Entity<TextField>,
        text: &str,
        selection: Range<usize>,
    ) {
        field.update_in(cx, |field, window, cx| {
            assert_eq!(field.text(), text);
            let utf16 = |i| text[..i].encode_utf16().count();
            assert_eq!(
                field.selected_text_range(false, window, cx).unwrap().range,
                utf16(selection.start)..utf16(selection.end)
            );
        });
    }

    fn edit_menu(cx: &mut VisualTestContext, label: &str) {
        cx.update(|window, cx| {
            let action = cx
                .get_menus()
                .unwrap()
                .into_iter()
                .find(|menu| menu.name == "Edit")
                .unwrap()
                .items
                .into_iter()
                .find_map(|item| match item {
                    gpui::OwnedMenuItem::Action { name, action, .. } if name == label => {
                        Some(action)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing Edit > {label}"));
            window.dispatch_action(action, cx);
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn menu_actions_and_shortcuts_edit_only_the_selection(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::commands::bind_keys(cx);
            cx.set_menus(crate::commands::app_menus(
                &[],
                &[],
                &[],
                None,
                Default::default(),
            ));
        });
        let (field, cx) = field(cx, "One two");
        cx.simulate_keystrokes(&crate::commands::pressed(
            "end alt-shift-left cmd-c home cmd-v",
        ));
        check(cx, &field, "twoOne two", 3..3);
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-a cmd-x"));
        check(cx, &field, "", 0..0);
        for action in ["Paste", "Select All", "Copy", "Cut"] {
            edit_menu(cx, action);
        }
        check(cx, &field, "", 0..0);
        edit_menu(cx, "Undo");
        check(cx, &field, "twoOne two", 0..10);
        edit_menu(cx, "Redo");
        check(cx, &field, "", 0..0);
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-z"));
        edit_menu(cx, "Delete");
        check(cx, &field, "", 0..0);
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-z"));
        cx.write_to_clipboard(ClipboardItem::new_string(
            " 你\r\n好\rA\nB\u{2028}C ".into(),
        ));
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-v cmd-shift-z"));
        check(cx, &field, " 你 好 A B C ", 15..15);
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-z cmd-shift-z"));
        check(cx, &field, " 你 好 A B C ", 15..15);
        field.update(cx, |field, cx| field.set_value("reset".into(), true, cx));
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-z x"));
        check(cx, &field, "x", 1..1);
    }

    #[gpui::test]
    fn focused_field_registers_text_input_and_blocks_project_keys(cx: &mut TestAppContext) {
        struct Parent(Entity<TextField>);
        impl Render for Parent {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .key_context("Daw")
                    .on_action(|_: &crate::commands::ZoomIn, _, _| panic!("zoomed"))
                    .on_action(|_: &Undo, _, _| panic!("project undo"))
                    .on_key_down(|event, _, _| panic!("leaked {:?}", event.keystroke))
                    .capture_key_down(|event, _, _| {
                        assert!(!matches!(event.keystroke.key.as_str(), "escape" | "enter"));
                    })
                    .child(self.0.clone())
            }
        }

        cx.update(crate::commands::bind_keys);
        let field = cx.new(|cx| TextField::new("Search", cx));
        let (_, cx) = cx.add_window_view(|_, _| Parent(field.clone()));
        let p = cx.debug_bounds("text-field").unwrap().center();
        cx.simulate_click(p, Modifiers::none());
        // GPUI only prefers text over a binding if it finds a live input handler.
        cx.update(|_, cx| cx.bind_keys([KeyBinding::new("k", ConsumeKey, Some("EditingText"))]));
        cx.simulate_event(KeyDownEvent {
            keystroke: Keystroke {
                key_char: Some("你".into()),
                ..Keystroke::parse("k").unwrap()
            },
            prefer_character_input: true,
            is_held: false,
        });
        cx.simulate_keystrokes(&crate::commands::pressed("space c cmd-right cmd-g cmd-z"));
        // On Windows, only a dead key comes like this, and the space ends it.
        let typed = if cfg!(windows) { "你" } else { "你 " };
        check(cx, &field, typed, typed.len()..typed.len());
        field.update_in(cx, |f, w, cx| {
            f.replace_and_mark_text_in_range(None, "ni", None, w, cx)
        });
        cx.simulate_keystrokes("escape enter");
        let typed = format!("{typed}ni");
        check(cx, &field, &typed, typed.len()..typed.len());
    }
}
