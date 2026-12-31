//! The keys of a menu that is open inside a window.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{App, Div, KeyDownEvent, Point, ScrollHandle, Stateful, prelude::*};

use crate::{is_held, theme};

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
    /// Begins at a line, such as the value that is in effect. The rows of such a list
    /// have no colour for the pointer of their own. It would show a second mark if the
    /// list opens under the pointer.
    pub fn at(line: usize) -> Self {
        let keys = Self::default();
        keys.marked.set(Some(line));
        keys.scroll.scroll_to_item(line);
        keys
    }

    pub fn has_mark(&self) -> bool {
        self.marked().is_some()
    }

    pub fn marked(&self) -> Option<usize> {
        self.marked.get()
    }

    /// For the next time that the menu opens.
    pub fn reset(&self) {
        self.marked.set(None);
        self.scroll.set_offset(Point::default());
    }

    /// `enabled` has an entry for each line. The mark skips those that cannot be
    /// chosen. Whoever calls this must keep the key from everybody else.
    pub fn press(&self, event: &KeyDownEvent, enabled: &[bool], cx: &App) -> Option<MenuKey> {
        self.press_in_columns(event, enabled, 1, cx)
    }

    /// The same for a list that runs in rows of `columns` items, in which Left and
    /// Right also move the mark.
    pub fn press_in_columns(
        &self,
        event: &KeyDownEvent,
        enabled: &[bool],
        columns: usize,
        cx: &App,
    ) -> Option<MenuKey> {
        let can_choose = |line: &usize| enabled.get(*line) == Some(&true);
        self.go(event, can_choose, cx, |marked, key| {
            let after = |step: usize| {
                let first = marked.map_or(0, |line| line + step);
                (first..enabled.len()).step_by(step).find(can_choose)
            };
            let before = |step: usize| {
                let end = marked.unwrap_or(enabled.len() + step - 1);
                let mut lines = (0..end).rev().skip(step - 1).step_by(step);
                lines.find(can_choose)
            };
            match key {
                "down" => after(columns),
                "up" => before(columns),
                "right" if columns > 1 => after(1),
                "left" if columns > 1 => before(1),
                _ => None,
            }
        })
    }

    /// The same for `count` items in columns of `rows`, each from the top down. Up and Down stay
    /// in their column, Left and Right in their row.
    pub fn press_in_grid(
        &self,
        event: &KeyDownEvent,
        count: usize,
        rows: usize,
        cx: &App,
    ) -> Option<MenuKey> {
        let is_there = |item: &usize| *item < count;
        self.go(event, is_there, cx, |marked, key| {
            let row = marked.map(|item| item % rows);
            let next = match (key, marked) {
                ("down" | "up" | "right" | "left", None) => Some(0),
                ("down", Some(item)) if row != Some(rows - 1) => Some(item + 1),
                ("up", Some(item)) if row != Some(0) => Some(item - 1),
                ("right", Some(item)) => Some(item + rows),
                ("left", Some(item)) => item.checked_sub(rows),
                _ => None,
            };
            next.filter(is_there)
        })
    }

    fn go(
        &self,
        event: &KeyDownEvent,
        can_choose: impl Fn(&usize) -> bool,
        cx: &App,
        step: impl FnOnce(Option<usize>, &str) -> Option<usize>,
    ) -> Option<MenuKey> {
        let marked = self.marked.get();
        let next = match event.keystroke.key.as_str() {
            "escape" => return Some(MenuKey::Close),
            // A held key must not go on in the menu that a line opens.
            "enter" if !is_held(event, cx) => {
                return marked.filter(can_choose).map(MenuKey::Choose);
            }
            key => step(marked, key),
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
