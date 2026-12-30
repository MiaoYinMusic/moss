//! Only macOS tells how busy each kind of core is, see `cores.rs`.

use std::time::Duration;

pub fn pretend_to_be_an_app(_is_behind: bool) {}

pub fn slow_cores() -> Option<usize> {
    None
}

pub struct Usage;

impl Usage {
    pub fn now() -> Self {
        Self
    }

    pub fn since(&self, _before: &Self) -> Option<Used> {
        None
    }
}

pub struct Used {
    pub time: Duration,
    pub fast_cores: f64,
    pub slow_cores: f64,
    pub others: f64,
    pub on_fast_cores: f64,
    pub audio_thread: Duration,
}
