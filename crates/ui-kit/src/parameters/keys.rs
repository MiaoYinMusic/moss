//! Keys and what the controls say about each parameter.

use super::*;
use gpui::{SharedString, Stateful};

type ReadValue = dyn Fn(&str) -> Option<f64>;

#[derive(Clone, Default)]
pub struct Note {
    /// Why this control has no effect now. Its dial is at 45% and the tip and reader say why.
    pub quiet: Option<&'static str>,
    /// The name of somebody else who has the control in hand.
    pub hand: Option<SharedString>,
    /// What to show in place of the usual value.
    pub says: Option<String>,
    /// How to read the text somebody types for this value.
    pub typed: Option<Rc<ReadValue>>,
    /// Turning up makes the value smaller.
    pub turned: bool,
}

impl Parameters {
    pub fn key(&mut self, _: &KeyDownEvent, _: &mut Window, _: &mut Context<Self>) -> bool {
        false
    }

    /// Closes a list or gives up a pull. A text field handles its own Escape.
    pub fn escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.has_menu() {
            self.close_menu(cx);
            return true;
        }
        let Some(drag) = self.drag.take() else {
            return false;
        };
        for (id, value) in drag.first {
            self.put(id, value);
        }
        cx.emit(Edit::LetGo(
            drag.turns.into_iter().map(|(id, _)| id).collect(),
        ));
        cx.notify();
        true
    }

    pub fn stop(&self, element: Stateful<Div>, _key: &str, _cx: &App) -> Stateful<Div> {
        element
    }

    pub fn set_notes(&mut self, notes: BTreeMap<u16, Note>) -> bool {
        let empty = Note::default();
        let same = |a: &Note, b: &Note| {
            a.quiet == b.quiet && a.hand == b.hand && a.says == b.says && a.turned == b.turned
        };
        let changed = self.notes.keys().chain(notes.keys()).any(|id| {
            !same(
                self.notes.get(id).unwrap_or(&empty),
                notes.get(id).unwrap_or(&empty),
            )
        });
        self.notes = notes;
        changed
    }
}
