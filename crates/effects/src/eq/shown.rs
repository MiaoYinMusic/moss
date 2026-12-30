//! What a window and the audio thread tell each other about an EQ. Neither waits for the other.

use std::sync::atomic::{
    AtomicI32, AtomicU8, AtomicU32,
    Ordering::{AcqRel, Relaxed},
};

pub(crate) struct Shown {
    /// What each band hears, and how far that moves it, in dB.
    levels: [AtomicU32; 8],
    moved: [AtomicU32; 8],
    /// The loudest since somebody has read it, in thousandths of a dB.
    loudest: [AtomicI32; 8],
    /// A bit for each band whose loudest level somebody wants to know.
    asked: AtomicU8,
    /// The band that is heard alone, from 1 on. 0 ends it.
    solo: AtomicU8,
}

pub(super) const SILENCE: f32 = -120.;
const NOTHING: i32 = i32::MIN;
const NO_CALL: u8 = u8::MAX;

impl Default for Shown {
    fn default() -> Self {
        Self {
            levels: std::array::from_fn(|_| AtomicU32::new(SILENCE.to_bits())),
            moved: Default::default(),
            loudest: std::array::from_fn(|_| AtomicI32::new(NOTHING)),
            asked: AtomicU8::new(0),
            solo: AtomicU8::new(NO_CALL),
        }
    }
}

/// For the window.
impl Shown {
    pub fn bands(&self) -> [(f32, f32); 8] {
        let read = |number: &AtomicU32| f32::from_bits(number.load(Relaxed));
        std::array::from_fn(|i| (read(&self.levels[i]), read(&self.moved[i])))
    }
    pub fn loudest(&self, band: usize) -> Option<f32> {
        let loudest = self.loudest.get(band)?;
        self.asked.fetch_or(1 << band, Relaxed);
        let level = loudest.swap(NOTHING, AcqRel);
        (level != NOTHING).then_some(level as f32 / 1000.)
    }
    pub fn listen(&self, band: Option<usize>) {
        let band = band
            .filter(|band| *band < 8)
            .map_or(0, |band| band as u8 + 1);
        self.solo.store(band, Relaxed);
    }
}

/// For the audio thread.
impl Shown {
    pub fn show(&self, band: usize, level: f64, moved: f64) {
        self.levels[band].store((level as f32).to_bits(), Relaxed);
        self.moved[band].store((moved as f32).to_bits(), Relaxed);
    }
    pub fn hear(&self, band: usize, level: f64) {
        // Silence is no level that somebody could set a Threshold from.
        if level > -100. {
            self.loudest[band].fetch_max((level * 1000.) as i32, AcqRel);
        }
    }
    /// The bands that somebody has asked for since the last call.
    pub fn asked(&self) -> u8 {
        self.asked.swap(0, Relaxed)
    }
    /// What `listen` has said since the last call.
    pub fn solo(&self) -> Option<Option<usize>> {
        let band = self.solo.swap(NO_CALL, Relaxed);
        (band != NO_CALL).then(|| (band as usize).checked_sub(1))
    }
    pub fn clear(&self) {
        for band in 0..8 {
            self.show(band, SILENCE.into(), 0.);
        }
    }
}
