//! Verify selection and text editing.

use super::*;
use gpui::{Entity, Keystroke, TestAppContext, VisualTestContext, size};

/// These Mac keys, or those in their place on a PC.
fn pressed(mac: &str) -> String {
    if cfg!(target_os = "macos") {
        mac.to_owned()
    } else {
        mac.replace("cmd-", "ctrl-")
    }
}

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
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-left"
    } else {
        "home"
    });
    cx.simulate_keystrokes("shift-right shift-left shift-right x");
    check(cx, &field, "x好", 1..1);
}

#[gpui::test]
fn words_and_ends(cx: &mut TestAppContext) {
    let (field, cx) = field(cx, "Big blue sky");
    #[cfg(target_os = "macos")]
    cx.simulate_keystrokes("ctrl-a alt-right shift-alt-right");
    #[cfg(not(target_os = "macos"))]
    cx.simulate_keystrokes("home alt-right shift-alt-right");
    check(cx, &field, "Big blue sky", 3..8);
    cx.simulate_keystrokes("right shift-alt-left");
    check(cx, &field, "Big blue sky", 4..8);
    if !cfg!(target_os = "macos") {
        cx.simulate_keystrokes(&pressed("cmd-e"));
        check(cx, &field, "Big blue sky", 4..8);
        cx.simulate_keystrokes("end alt-backspace");
        check(cx, &field, "Big blue ", 9..9);
        return;
    }
    cx.simulate_keystrokes("ctrl-e alt-backspace");
    check(cx, &field, "Big blue ", 9..9);
    cx.simulate_keystrokes("alt-left cmd-backspace");
    check(cx, &field, "blue ", 0..0);
    cx.simulate_keystrokes("cmd-shift-right");
    check(cx, &field, "blue ", 0..5);
    cx.simulate_keystrokes("cmd-right shift-home");
    check(cx, &field, "blue ", 0..5);
}

/// Home and End do what Command does with an arrow on a Mac.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn control_moves_by_words_and_super_does_nothing_of_its_own(cx: &mut TestAppContext) {
    let (field, cx) = field(cx, "Big blue sky");
    cx.simulate_keystrokes(&pressed("end cmd-left"));
    check(cx, &field, "Big blue sky", 9..9);
    cx.simulate_keystrokes(&pressed("cmd-shift-left"));
    check(cx, &field, "Big blue sky", 4..9);
    cx.simulate_keystrokes(&pressed("cmd-right cmd-backspace"));
    check(cx, &field, "Big  sky", 4..4);
    cx.simulate_keystrokes(&pressed("cmd-delete"));
    check(cx, &field, "Big ", 4..4);
    cx.simulate_keystrokes("super-left");
    check(cx, &field, "Big ", 3..3);
    cx.simulate_keystrokes("super-backspace");
    check(cx, &field, "Bi ", 2..2);
}

#[gpui::test]
fn edit_keys_reach_a_focused_field(cx: &mut TestAppContext) {
    let (field, cx) = field(cx, "One two");
    cx.simulate_keystrokes(&pressed("cmd-a"));
    check(cx, &field, "One two", 0..7);
    cx.simulate_keystrokes(&pressed("cmd-c right cmd-v"));
    check(cx, &field, "One twoOne two", 14..14);
    cx.simulate_keystrokes(&pressed("shift-alt-left cmd-x"));
    check(cx, &field, "One twoOne ", 11..11);
    cx.simulate_keystrokes(&pressed("home cmd-v"));
    check(cx, &field, "twoOne twoOne ", 3..3);
    cx.simulate_keystrokes(&pressed("cmd-z"));
    check(cx, &field, "One twoOne ", 0..0);
    cx.simulate_keystrokes(&pressed("cmd-z"));
    check(cx, &field, "One twoOne two", 11..14);
    cx.simulate_keystrokes(&pressed("cmd-shift-z"));
    check(cx, &field, "One twoOne ", 0..0);
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn control_y_redoes_an_edit(cx: &mut TestAppContext) {
    let (field, cx) = field(cx, "One");
    cx.simulate_keystrokes(&pressed("end x cmd-z"));
    check(cx, &field, "One", 3..3);
    cx.simulate_keystrokes(&pressed("cmd-y"));
    check(cx, &field, "Onex", 4..4);
}

pub(super) struct WindowsKeys;
impl Global for WindowsKeys {}

fn windows_field(cx: &mut TestAppContext) -> (Entity<TextField>, &mut VisualTestContext) {
    let (field, cx) = field(cx, "");
    cx.update(|_, cx| cx.set_global(WindowsKeys));
    (field, cx)
}

fn windows_key(cx: &mut VisualTestContext, key: &'static str, text: &str, prefers_text: bool) {
    let mut keystroke = Keystroke::parse(key).unwrap();
    keystroke.key_char = Some(text.into());
    cx.simulate_event(KeyDownEvent {
        keystroke,
        is_held: false,
        prefer_character_input: prefers_text,
    });
}

#[gpui::test]
fn altgr_types_its_sign_and_single_modifiers_do_not(cx: &mut TestAppContext) {
    let (field, cx) = windows_field(cx);
    let mut events = cx.events(&field);
    windows_key(cx, "ctrl-alt-enter", "\r", false);
    assert!(events.try_recv().is_err());
    windows_key(cx, "alt-a", "a", false);
    windows_key(cx, "ctrl-e", "e", false);
    windows_key(cx, "ctrl-alt-a", "ą", true);
    windows_key(cx, "ctrl-alt-e", "€", true);
    windows_key(cx, "ctrl-alt-q", "@", true);
    windows_key(cx, "ctrl-alt-shift-7", "{", true);
    windows_key(cx, "ctrl-alt-shift-0", "}", true);
    check(cx, &field, "ą€@{}", 8..8);
}

#[gpui::test]
fn a_windows_dead_key_marks_its_sign_and_makes_one_letter(cx: &mut TestAppContext) {
    let (field, cx) = windows_field(cx);
    windows_key(cx, "'", "´", true);
    check(cx, &field, "´", 2..2);
    assert!(cx.read(|cx| field.read(cx).is_composing()));
    windows_key(cx, "e", "e", false);
    check(cx, &field, "é", 2..2);
    assert!(!cx.read(|cx| field.read(cx).is_composing()));
    cx.simulate_keystrokes(&pressed("cmd-z"));
    check(cx, &field, "", 0..0);
}

#[gpui::test]
fn an_unmarked_apostrophe_is_an_ordinary_character(cx: &mut TestAppContext) {
    let (field, cx) = windows_field(cx);
    windows_key(cx, "'", "'", false);
    assert!(!cx.read(|cx| field.read(cx).is_composing()));
    windows_key(cx, "e", "e", false);
    windows_key(cx, "'", "'", true);
    windows_key(cx, "e", "e", false);
    check(cx, &field, "'eé", 4..4);
}

#[gpui::test]
fn an_incompatible_letter_and_a_repeated_dead_key_keep_both_signs(cx: &mut TestAppContext) {
    let (field, cx) = windows_field(cx);
    windows_key(cx, "'", "´", true);
    windows_key(cx, "x", "x", false);
    check(cx, &field, "´x", 3..3);
    windows_key(cx, "'", "´", true);
    windows_key(cx, "'", "´", true);
    check(cx, &field, "´x´´", 7..7);
    assert!(!cx.read(|cx| field.read(cx).is_composing()));
}

#[gpui::test]
fn a_different_dead_key_commits_the_first_sign_and_marks_the_next(cx: &mut TestAppContext) {
    let (field, cx) = windows_field(cx);
    windows_key(cx, "'", "´", true);
    windows_key(cx, "`", "~", true);
    check(cx, &field, "´~", 3..3);
    assert!(cx.read(|cx| field.read(cx).is_composing()));
    windows_key(cx, "n", "n", false);
    check(cx, &field, "´ñ", 4..4);
    assert!(!cx.read(|cx| field.read(cx).is_composing()));
}

#[gpui::test]
fn space_commits_a_dead_key_and_backspace_erases_it(cx: &mut TestAppContext) {
    let (field, cx) = windows_field(cx);
    windows_key(cx, "'", "´", true);
    windows_key(cx, "space", " ", false);
    check(cx, &field, "´", 2..2);
    assert!(!cx.read(|cx| field.read(cx).is_composing()));
    windows_key(cx, "'", "´", true);
    cx.simulate_keystrokes("backspace");
    check(cx, &field, "´", 2..2);
    assert!(!cx.read(|cx| field.read(cx).is_composing()));
}

#[gpui::test]
fn an_arrow_commits_a_dead_key_and_moves(cx: &mut TestAppContext) {
    let (field, cx) = windows_field(cx);
    for sign in ["o", "n", "e"] {
        windows_key(cx, sign, sign, false);
    }
    windows_key(cx, "'", "´", true);
    cx.simulate_keystrokes("left");
    check(cx, &field, "one´", 3..3);
    assert!(!cx.read(|cx| field.read(cx).is_composing()));
    windows_key(cx, "'", "´", true);
    cx.simulate_keystrokes("home");
    check(cx, &field, "one´´", 0..0);
    windows_key(cx, "'", "´", true);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "alt-right"
    } else {
        "ctrl-right"
    });
    check(cx, &field, "´one´´", 5..5);
}

#[gpui::test]
fn enter_and_escape_end_a_dead_key_before_they_end_the_field(cx: &mut TestAppContext) {
    for (key, end) in [
        ("enter", TextFieldEvent::Confirmed),
        ("escape", TextFieldEvent::Cancelled),
    ] {
        let (field, cx) = windows_field(cx);
        let mut events = cx.events(&field);
        windows_key(cx, "'", "´", true);
        cx.simulate_keystrokes(key);
        check(cx, &field, "´", 2..2);
        assert!(!cx.read(|cx| field.read(cx).is_composing()));
        assert!(matches!(events.try_recv(), Ok(TextFieldEvent::Changed)));
        assert!(events.try_recv().is_err());
        windows_key(cx, "e", "e", false);
        check(cx, &field, "´e", 3..3);
        assert!(matches!(events.try_recv(), Ok(TextFieldEvent::Changed)));
        cx.simulate_keystrokes(key);
        let last = events.try_recv().unwrap();
        assert_eq!(std::mem::discriminant(&last), std::mem::discriminant(&end));
    }
}

#[gpui::test]
fn leaving_the_field_commits_a_dead_key(cx: &mut TestAppContext) {
    let (field, cx) = windows_field(cx);
    windows_key(cx, "'", "´", true);
    cx.update(|window, cx| window.blur(cx));
    cx.run_until_parked();
    check(cx, &field, "´", 2..2);
    assert!(!cx.read(|cx| field.read(cx).is_composing()));
}

/// Without an input method, GPUI on Linux marks a dead key and sends the letter that it makes with
/// the next one as a key. An input method on a Mac sends no keys that type something.
#[cfg(target_os = "linux")]
#[gpui::test]
fn a_dead_key_and_the_next_one_make_a_letter(cx: &mut TestAppContext) {
    let (field, cx) = field(cx, "Caf");
    let press = |cx: &mut VisualTestContext, key: &str, key_char: Option<&str>| {
        cx.simulate_event(KeyDownEvent {
            keystroke: Keystroke {
                key: key.into(),
                key_char: key_char.map(Into::into),
                ..Default::default()
            },
            is_held: false,
            prefer_character_input: false,
        });
    };
    cx.simulate_keystrokes("end");
    field.update_in(cx, |f, w, cx| {
        f.replace_and_mark_text_in_range(None, "´", None, w, cx);
    });
    press(cx, "dead_acute", None);
    check(cx, &field, "Caf´", 5..5);
    press(cx, "eacute", Some("é"));
    check(cx, &field, "Café", 5..5);
    press(cx, "s", Some("s"));
    check(cx, &field, "Cafés", 6..6);
    cx.simulate_keystrokes("backspace backspace");
    check(cx, &field, "Caf", 3..3);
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
    cx.simulate_keystrokes(&pressed("cmd-z"));
    check(cx, &field, "🎵X好", 0..8);
    cx.simulate_keystrokes(&pressed("cmd-shift-z"));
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

/// The window of an input method opens there, and nobody else can convert the place for it.
#[gpui::test]
fn an_input_method_hears_places_in_points_of_the_system(cx: &mut TestAppContext) {
    let size = crate::interface_size::InterfaceSize::default();
    cx.update(|cx| cx.set_global(size.clone()));
    let (field, cx) = field(cx, "你好 Moss");
    field.update_in(cx, |f, w, cx| {
        let bounds = f.layout.as_ref().unwrap().bounds;
        let usual = f.bounds_for_range(2..4, bounds, w, cx).unwrap();
        assert!(usual.left() > px(0.) && usual.size.width > px(0.));
        size.set(1.5);
        let larger = f.bounds_for_range(2..4, bounds, w, cx).unwrap();
        assert_eq!(larger, usual.map(|v| size.to_system(v)));
        assert!(larger.left() > usual.left() * 1.4);
        let start = f.bounds_for_range(3..3, bounds, w, cx).unwrap().center();
        assert_eq!(f.character_index_for_point(start, w, cx), Some(3));
    });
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

#[test]
fn edit_actions_keep_their_menu_names() {
    use gpui::Action;

    assert_eq!(Copy.name(), "daw::Copy");
    assert_eq!(Cut.name(), "daw::Cut");
    assert_eq!(Paste.name(), "daw::Paste");
    assert_eq!(SelectAll.name(), "daw::SelectAll");
    assert_eq!(DeleteSelection.name(), "daw::DeleteSelection");
    assert_eq!(Undo.name(), "daw::Undo");
    assert_eq!(Redo.name(), "daw::Redo");
}

#[gpui::test]
fn both_private_fields_are_redacted_but_only_masking_blocks_copy(cx: &mut TestAppContext) {
    let (field, cx) = field(cx, "invite");
    field.update(cx, |field, _| {
        assert!(!field.is_sensitive());
        field.set_sensitive(true);
        assert!(field.is_sensitive());
    });
    cx.simulate_keystrokes(&pressed("cmd-c"));
    assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), "invite");

    field.update(cx, |field, cx| {
        field.set_sensitive(false);
        field.set_masked(true);
        assert!(field.is_sensitive());
        field.set_value("secret".into(), true, cx);
    });
    cx.simulate_keystrokes(&pressed("cmd-c"));
    assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), "invite");
}

#[gpui::test]
fn a_field_waits_for_a_fresh_typing_key_before_repeating(cx: &mut TestAppContext) {
    let (field, cx) = field(cx, "Voice");
    let down = |cx: &mut VisualTestContext, is_held| {
        cx.simulate_event(KeyDownEvent {
            keystroke: Keystroke {
                key_char: Some("a".into()),
                ..Keystroke::parse("a").unwrap()
            },
            is_held,
            prefer_character_input: false,
        });
    };
    down(cx, true);
    check(cx, &field, "Voice", 0..5);
    down(cx, false);
    down(cx, true);
    check(cx, &field, "aa", 2..2);

    cx.update(|window, cx| window.blur(cx));
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    field.update_in(cx, |f, window, cx| f.focus.focus(window, cx));
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    down(cx, true);
    check(cx, &field, "aa", 2..2);
    down(cx, false);
    down(cx, true);
    check(cx, &field, "aaaa", 4..4);
}

#[gpui::test]
fn a_held_enter_or_escape_answers_once(cx: &mut TestAppContext) {
    let (field, cx) = field(cx, "Voice");
    let mut events = cx.events(&field);
    for key in ["enter", "escape"] {
        cx.simulate_keystrokes(key);
        assert!(events.try_recv().is_ok(), "{key}");
        // As X11 sends it, which does not say that the key repeats.
        cx.update(|_, cx| cx.set_global(crate::Repeats(true)));
        cx.simulate_keystrokes(key);
        assert!(events.try_recv().is_err(), "{key}");
        cx.update(|_, cx| cx.set_global(crate::Repeats(false)));
    }
}
