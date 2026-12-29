//! Whether a key that goes down is only held, for what a key does once.

use gpui::{App, Global, KeyDownEvent};

/// The key that goes down now repeats the last one. GPUI says that itself, but not on X11. There,
/// whoever sees each key first sets this before the key gets to a window.
#[derive(Default)]
pub struct Repeats(pub bool);
impl Global for Repeats {}

/// Ask this and not the event, which is wrong on X11.
pub fn is_held(event: &KeyDownEvent, cx: &App) -> bool {
    event.is_held || cx.try_global::<Repeats>().is_some_and(|it| it.0)
}
