//! Restrict object destruction to the main thread.

use std::mem::ManuallyDrop;
use std::ops::Deref;

use objc2::MainThreadMarker;

/// Drops its content on the main thread, or never.
///
/// Shared by the two halves of a plugin. The audio half returns to the main thread
/// to be dropped. Tearing a plugin down on any other thread would crash in foreign
/// code, so a mistake there costs a leak instead.
pub struct MainThreadDrop<T>(ManuallyDrop<T>);

impl<T> MainThreadDrop<T> {
    pub fn new(value: T) -> Self {
        Self(ManuallyDrop::new(value))
    }
}

impl<T> Deref for MainThreadDrop<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> Drop for MainThreadDrop<T> {
    fn drop(&mut self) {
        if MainThreadMarker::new().is_some() {
            // SAFETY: `drop` runs once and nothing uses the content afterwards.
            unsafe { ManuallyDrop::drop(&mut self.0) };
        } else {
            eprintln!("moss-host: plugin dropped off the main thread; leaking it");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn leaks_on_other_threads() {
        // The test harness never runs tests on the main thread.
        assert!(MainThreadMarker::new().is_none());
        let value = Rc::new(());
        drop(MainThreadDrop::new(value.clone()));
        assert_eq!(Rc::strong_count(&value), 2);
    }
}
