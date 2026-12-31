//! Whether a key that goes down is only held, for what a key does once.

use gpui::{App, Global, KeyDownEvent};

/// The key that goes down now repeats the last one. GPUI says that itself, but not on X11. There,
/// whoever sees each key first sets this before the key gets to a window.
pub struct Repeats(pub bool);
impl Global for Repeats {}

/// Ask this and not the event, which is wrong on X11.
pub fn is_held(event: &KeyDownEvent, cx: &App) -> bool {
    event.is_held || cx.try_global::<Repeats>().is_some_and(|it| it.0)
}

#[cfg(test)]
mod tests {
    use gpui::{Keystroke, TestAppContext};

    use super::*;
    use crate::{MenuKey, MenuKeys};

    /// It has opened the menu, or a menu before this one.
    #[gpui::test]
    fn a_held_enter_chooses_nothing_in_a_menu(cx: &mut TestAppContext) {
        let enter = KeyDownEvent {
            keystroke: Keystroke::parse("enter").unwrap(),
            is_held: false,
            prefer_character_input: false,
        };
        cx.update(|cx| {
            let keys = MenuKeys::at(1);
            for (repeats, chosen) in [(true, None), (false, Some(MenuKey::Choose(1)))] {
                cx.set_global(Repeats(repeats));
                assert_eq!(keys.press(&enter, &[true; 3], cx), chosen);
            }
        });
    }

    #[gpui::test]
    fn only_a_new_escape_closes_a_menu(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let keys = MenuKeys::at(1);
            for (is_held, repeats, chosen) in [
                (true, false, None),
                (false, true, None),
                (false, false, Some(MenuKey::Close)),
            ] {
                cx.set_global(Repeats(repeats));
                let event = KeyDownEvent {
                    keystroke: Keystroke::parse("escape").unwrap(),
                    is_held,
                    prefer_character_input: false,
                };
                assert_eq!(keys.press(&event, &[true; 3], cx), chosen);
            }
        });
    }
}
