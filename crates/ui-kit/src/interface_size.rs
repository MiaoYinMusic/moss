//! How much larger than usual the whole interface is.
//!
//! The window system converts, so nobody who draws has to know about it. It counts only where Moss
//! tells the system a place or hears one from it without the window in between.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{App, Global, Pixels, px};

/// The window system has it, too, so that both always count alike.
#[derive(Clone)]
pub struct InterfaceSize(Rc<Cell<f32>>);

impl Global for InterfaceSize {}

impl Default for InterfaceSize {
    fn default() -> Self {
        Self(Rc::new(Cell::new(1.0)))
    }
}

impl InterfaceSize {
    /// Points of the system for one point of Moss.
    pub fn factor(&self) -> f32 {
        self.0.get()
    }

    pub fn set(&self, factor: f32) {
        self.0.set(factor);
    }

    pub fn to_moss(&self, of_system: Pixels) -> Pixels {
        px(f32::from(of_system) / self.factor())
    }

    /// Without what the division has lost, or a window would come back a little smaller each time.
    pub fn to_system(&self, of_moss: Pixels) -> Pixels {
        const PARTS: f32 = 64.0;
        match self.factor() {
            1.0 => of_moss,
            factor => px((f32::from(of_moss) * factor * PARTS).round() / PARTS),
        }
    }
}

/// The usual size where nobody has set one, as in most tests.
pub fn of(cx: &App) -> InterfaceSize {
    cx.try_global::<InterfaceSize>()
        .cloned()
        .unwrap_or_default()
}
