//! Verify selection and text editing.

use super::*;
use gpui::{Entity, Keystroke, TestAppContext, VisualTestContext, size};

fn field<'a>(
    cx: &'a mut TestAppContext,
    value: &str,
) -> (Entity<TextField>, &'a mut VisualTestContext) {
    cx.add_window_view(|window, cx| {
        let field = TextField::with_value(value.into(), cx);
        field.focus.focus(window, cx);
        field
    })
}

fn check(cx: &VisualTestContext, field: &Entity<TextField>, text: &str, selection: Range<usize>) {
    cx.read(|cx| {
        let field = field.read(cx);
        assert_eq!(field.text(), text);
        assert_eq!(field.value.selection(), selection);
    });
}

#[gpui::test]
fn editing_keeps_whole_graphemes_and_selection_direction(cx: &mut TestAppContext) {
    let (field, cx) = field(cx, "你👩🏽‍🎤e\u{301}好");
    cx.simulate_keystrokes("right left backspace");
    check(cx, &field, "你👩🏽‍🎤好", 18..18);
    cx.simulate_keystrokes("shift-left");
    field.update_in(cx, |f, window, cx| {
        let selected = f.selected_text_range(false, window, cx).unwrap();
        assert!(selected.reversed);
        assert_eq!(selected.range, 1..8);
    });
    cx.simulate_keystrokes("left delete");
    check(cx, &field, "你好", 3..3);
    cx.simulate_keystrokes("home backspace end delete");
    check(cx, &field, "你好", 6..6);
    cx.simulate_keystrokes("cmd-left shift-right shift-left shift-right x");
    check(cx, &field, "x好", 1..1);
}

#[gpui::test]
fn words_and_ends(cx: &mut TestAppContext) {
    let (field, cx) = field(cx, "Big blue sky");
    // Ctrl+A selects all on Linux, as everywhere there.
    #[cfg(target_os = "macos")]
    cx.simulate_keystrokes("ctrl-a alt-right shift-alt-right");
    #[cfg(target_os = "linux")]
    cx.simulate_keystrokes("home alt-right shift-alt-right");
    check(cx, &field, "Big blue sky", 3..8);
    cx.simulate_keystrokes("right shift-alt-left");
    check(cx, &field, "Big blue sky", 4..8);
    cx.simulate_keystrokes("ctrl-e alt-backspace");
    check(cx, &field, "Big blue ", 9..9);
    cx.simulate_keystrokes("alt-left cmd-backspace");
    check(cx, &field, "blue ", 0..0);
    cx.simulate_keystrokes("cmd-shift-right");
    check(cx, &field, "blue ", 0..5);
    cx.simulate_keystrokes("cmd-right shift-home");
    check(cx, &field, "blue ", 0..5);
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
                gpui::OwnedMenuItem::Action { name, action, .. } if name == label => Some(action),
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
        cx.set_menus(crate::commands::app_menus(&[], None));
    });
    let (field, cx) = field(cx, "One two");
    cx.simulate_keystrokes("end alt-shift-left secondary-c home secondary-v");
    check(cx, &field, "twoOne two", 3..3);
    cx.simulate_keystrokes("secondary-a secondary-x");
    check(cx, &field, "", 0..0);
    for action in ["Paste", "Select All", "Copy", "Cut"] {
        edit_menu(cx, action);
    }
    check(cx, &field, "", 0..0);
    edit_menu(cx, "Undo");
    check(cx, &field, "twoOne two", 0..10);
    edit_menu(cx, "Redo");
    check(cx, &field, "", 0..0);
    cx.simulate_keystrokes("secondary-z");
    edit_menu(cx, "Delete");
    check(cx, &field, "", 0..0);
    cx.simulate_keystrokes("secondary-z");
    cx.write_to_clipboard(ClipboardItem::new_string(
        " 你\r\n好\rA\nB\u{2028}C ".into(),
    ));
    cx.simulate_keystrokes("secondary-v secondary-shift-z");
    check(cx, &field, " 你 好 A B C ", 15..15);
    cx.simulate_keystrokes("secondary-z secondary-shift-z");
    check(cx, &field, " 你 好 A B C ", 15..15);
    field.update(cx, |field, cx| field.set_value("reset".into(), true, cx));
    cx.simulate_keystrokes("secondary-z x");
    check(cx, &field, "x", 1..1);
}

#[gpui::test]
fn platform_edit_keys_reach_a_focused_field(cx: &mut TestAppContext) {
    let (field, cx) = field(cx, "One two");
    cx.simulate_keystrokes("secondary-a");
    check(cx, &field, "One two", 0..7);
    cx.simulate_keystrokes("secondary-c right secondary-v");
    check(cx, &field, "One twoOne two", 14..14);
    cx.simulate_keystrokes("shift-alt-left secondary-x");
    check(cx, &field, "One twoOne ", 11..11);
    cx.simulate_keystrokes("home secondary-v");
    check(cx, &field, "twoOne twoOne ", 3..3);
    cx.simulate_keystrokes("secondary-z");
    check(cx, &field, "One twoOne ", 0..0);
    cx.simulate_keystrokes("secondary-z");
    check(cx, &field, "One twoOne two", 11..14);
    cx.simulate_keystrokes("secondary-shift-z");
    check(cx, &field, "One twoOne ", 0..0);
}

#[gpui::test]
fn pinyin_uses_utf16_even_between_paints(cx: &mut TestAppContext) {
    let (field, cx) = field(cx, "🎵X好");
    let mut events = cx.events(&field);
    field.update_in(cx, |f, w, cx| {
        let bounds = f.layout.as_ref().unwrap().bounds;
        f.replace_and_mark_text_in_range(Some(2..3), "n", Some(1..1), w, cx);
        let first = f.bounds_for_range(3..3, bounds, w, cx).unwrap();
        f.replace_and_mark_text_in_range(None, "ni", Some(1..2), w, cx);
        assert_eq!(f.text(), "🎵ni好");
        assert_eq!(f.marked_text_range(w, cx), Some(2..4));
        assert_eq!(f.selected_text_range(false, w, cx).unwrap().range, 3..4);
        assert_eq!(f.text_length_utf16(w, cx), Some(5));
        let last = f.bounds_for_range(4..4, bounds, w, cx).unwrap();
        assert!(last.left() > first.left());
        assert_eq!(f.character_index_for_point(last.center(), w, cx), Some(4));
        let mut actual = None;
        assert_eq!(f.text_for_range(1..3, &mut actual, w, cx).unwrap(), "🎵n");
        assert_eq!(actual, Some(0..3));
    });
    cx.simulate_keystrokes("enter escape left backspace");
    for _ in 0..2 {
        assert!(matches!(events.try_recv(), Ok(TextFieldEvent::Changed)));
    }
    assert!(events.try_recv().is_err());
    field.update_in(cx, |f, w, cx| {
        f.replace_text_in_range(None, "你", w, cx);
        assert_eq!(f.marked_text_range(w, cx), None);
        assert_eq!(f.selected_text_range(false, w, cx).unwrap().range, 3..3);
    });
    cx.simulate_keystrokes("enter escape");
    assert!(matches!(events.try_recv(), Ok(TextFieldEvent::Changed)));
    assert!(matches!(events.try_recv(), Ok(TextFieldEvent::Confirmed)));
    assert!(matches!(events.try_recv(), Ok(TextFieldEvent::Cancelled)));
    cx.simulate_keystrokes("secondary-z");
    check(cx, &field, "🎵X好", 0..8);
    cx.simulate_keystrokes("secondary-shift-z");
    check(cx, &field, "🎵你好", 7..7);
}

#[gpui::test]
fn clamps_bad_ranges_and_unmarks_without_erasing(cx: &mut TestAppContext) {
    let (field, cx) = field(cx, "👩‍🚀A");
    field.update_in(cx, |f, w, cx| {
        f.set_selected_text_range(1..1, w, cx);
        assert_eq!(f.selected_text_range(false, w, cx).unwrap().range, 5..5);
        f.replace_and_mark_text_in_range(None, "e\u{301}", Some(0..usize::MAX), w, cx);
        assert_eq!(f.selected_text_range(false, w, cx).unwrap().range, 5..7);
        f.unmark_text(w, cx);
        assert_eq!(f.marked_text_range(w, cx), None);
        assert_eq!(f.text(), "👩‍🚀e\u{301}A");
        f.replace_text_in_range(Some(6..usize::MAX), "B", w, cx);
        assert_eq!(f.text(), "👩‍🚀B");
        f.replace_text_in_range(Some(90..100), "!", w, cx);
        assert_eq!(f.text(), "👩‍🚀B!");
    });
}

#[gpui::test]
fn click_shift_click_double_click_and_drag(cx: &mut TestAppContext) {
    let (field, cx) = field(cx, "Bass line");
    let pos = |i| {
        cx.read(|cx| {
            let f = field.read(cx);
            let layout = f.layout.as_ref().unwrap();
            layout.rect(i..i).center()
        })
    };
    let (first, second, middle, end) = (pos(0), pos(1), pos(6), pos(9));
    cx.simulate_click(second, Modifiers::none());
    check(cx, &field, "Bass line", 1..1);
    cx.simulate_click(middle, Modifiers::shift());
    check(cx, &field, "Bass line", 1..6);
    cx.simulate_event(MouseDownEvent {
        position: middle,
        button: MouseButton::Left,
        click_count: 2,
        modifiers: Modifiers::none(),
        first_mouse: false,
    });
    cx.simulate_mouse_up(middle, MouseButton::Left, Modifiers::none());
    check(cx, &field, "Bass line", 5..9);
    cx.simulate_mouse_down(end, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(second, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(second, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(first, None, Modifiers::none());
    check(cx, &field, "Bass line", 1..9);
    cx.simulate_keystrokes("x");
    check(cx, &field, "Bx", 2..2);
}

#[gpui::test]
fn caret_scrolls_blinks_and_returns_input_to_the_window(cx: &mut TestAppContext) {
    let title = "An unusually long name for a narrow field";
    let (field, cx) = field(cx, title);
    cx.simulate_resize(size(px(100.), px(44.)));
    cx.simulate_keystrokes("end");
    let end = cx.read(|cx| {
        let f = field.read(cx);
        let layout = f.layout.as_ref().unwrap();
        let caret = layout.rect(f.value.selection()).center();
        assert!(layout.bounds.contains(&caret));
        assert!(layout.scroll > px(0.));
        caret
    });
    field.update_in(cx, |f, window, cx| {
        let bounds = f.layout.as_ref().unwrap().bounds;
        let i = title.len();
        let candidate = f.bounds_for_range(i..i, bounds, window, cx).unwrap();
        assert_eq!(candidate.center(), end);
        assert_eq!(f.character_index_for_point(end, window, cx), Some(i));
    });
    cx.simulate_click(end, Modifiers::none());
    check(cx, &field, title, title.len()..title.len());
    cx.executor().advance_clock(Duration::from_millis(535));
    cx.run_until_parked();
    assert!(!cx.read(|cx| field.read(cx).caret_visible));
    cx.executor().advance_clock(Duration::from_millis(535));
    cx.run_until_parked();
    assert!(cx.read(|cx| field.read(cx).caret_visible));
    cx.simulate_keystrokes("home");
    cx.read(|cx| {
        let field = field.read(cx);
        assert!(field.caret_visible);
        assert_eq!(field.layout.as_ref().unwrap().scroll, px(0.));
    });
    cx.update(|window, cx| window.blur(cx));
    cx.run_until_parked();
    // dispatch_keystroke would insert via the platform handler after bubbling
    // and return true if the field had left a handler installed.
    assert!(!cx.update(|w, cx| w.dispatch_keystroke(Keystroke::parse("k").unwrap(), cx)));
    check(cx, &field, title, 0..0);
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
    cx.simulate_keystrokes("space c secondary-right secondary-g secondary-z");
    check(cx, &field, "你 ", 4..4);
    field.update_in(cx, |f, w, cx| {
        f.replace_and_mark_text_in_range(None, "ni", None, w, cx)
    });
    cx.simulate_keystrokes("escape enter");
    check(cx, &field, "你 ni", 6..6);
}
