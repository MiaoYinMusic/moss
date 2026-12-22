//! The keys of a menu that is open inside a window.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Div, KeyDownEvent, Point, ScrollHandle, Stateful, prelude::*};

use crate::theme;

/// Which line of an open menu is marked. As on the Mac, the arrow keys move the
/// mark, and so does the pointer.
#[derive(Default)]
pub struct MenuKeys {
    marked: Rc<Cell<Option<usize>>>,
    /// For the list, if it scrolls. Each line must be a child of its own.
    pub scroll: ScrollHandle,
}

/// What a key asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKey {
    Choose(usize),
    Close,
}

impl MenuKeys {
    /// Begins at a line, such as the value that is in effect.
    pub fn at(line: usize) -> Self {
        let keys = Self::default();
        keys.marked.set(Some(line));
        keys
    }

    pub fn has_mark(&self) -> bool {
        self.marked.get().is_some()
    }

    /// For the next time that the menu opens.
    pub fn reset(&self) {
        self.marked.set(None);
        self.scroll.set_offset(Point::default());
    }

    /// `enabled` has an entry for each line. The mark skips those that cannot be
    /// chosen. Whoever calls this must keep the key from everybody else.
    pub fn press(&self, event: &KeyDownEvent, enabled: &[bool]) -> Option<MenuKey> {
        let marked = self.marked.get();
        let can_choose = |line: &usize| enabled.get(*line) == Some(&true);
        let next = match event.keystroke.key.as_str() {
            "escape" => return Some(MenuKey::Close),
            // A held key must not go on in the menu that a line opens.
            "enter" if !event.is_held => {
                return marked.filter(can_choose).map(MenuKey::Choose);
            }
            "down" => (marked.map_or(0, |line| line + 1)..enabled.len()).find(can_choose),
            "up" => (0..marked.unwrap_or(enabled.len())).rev().find(can_choose),
            _ => None,
        };
        if let Some(line) = next {
            self.marked.set(next);
            self.scroll.scroll_to_item(line);
        }
        None
    }

    /// Shows the mark on a line that can be chosen, and lets the pointer move it.
    pub fn line(&self, index: usize, row: Stateful<Div>) -> Stateful<Div> {
        let (over, left) = (self.marked.clone(), self.marked.clone());
        row.when(self.marked.get() == Some(index), |row| {
            row.bg(theme::accent_soft())
        })
        .on_mouse_move(move |_, window, _| {
            if over.replace(Some(index)) != Some(index) {
                window.refresh();
            }
        })
        .on_hover(move |is_over, window, _| {
            // GPUI also ends the hover at each key, wherever the pointer is.
            let has_left = !is_over && !window.last_input_was_keyboard();
            if has_left && left.get() == Some(index) {
                left.set(None);
                window.refresh();
            }
        })
    }
}
