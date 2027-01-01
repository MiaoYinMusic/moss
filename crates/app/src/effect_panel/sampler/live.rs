//! What the window draws of the sample and of its sound.

use super::tiles::{Amp, Filter, TILES};
use super::*;
use family::live::{Alive, News, Picture, Wants};
use parts::tiles::Tile;
use sketch::{Ink, Sketch};

/// What is heard just now. Nothing of it moves yet.
#[derive(Default)]
pub(super) struct Sounding;

impl Alive for Sounding {
    fn hear(&mut self, _: &News, _: Open) -> Wants {
        Wants::default()
    }

    fn pictures(&self, _: &Shown, _: Layout) -> Vec<Picture> {
        Vec::new()
    }

    /// The other pages have cards of their own.
    fn tiles(&self, shown: &Shown) -> Option<[Tile; 4]> {
        (shown.open.page == SAMPLE).then_some(TILES)
    }

    fn part(&self, shown: &Shown, part: u8, at: Frame, is_row: bool) -> Picture {
        tiles::picture(shown, part, at, is_row)
    }
}

/// The filter of a preset and the envelope of its level.
pub(super) fn sketch(values: &BTreeMap<u16, f64>, size: (f32, f32)) -> Sketch {
    let filter = Filter::of(values, size, false).line(0.);
    let amp = Amp::of(values, size, false).line();
    Sketch::default()
        .line(filter, 1.2, Ink::Behind)
        .line(amp, 1.2, Ink::Front)
}
