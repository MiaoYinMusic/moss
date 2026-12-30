//! Layout and the hooks for a window of one of Moss's own devices.

use super::parts::Frame;
use super::presets::{Places, Shelves, Sizes};
use super::*;
use live::{Alive, Shown};

pub(super) mod live;

#[cfg(test)]
mod browser_tests;
#[cfg(any(test, feature = "capture"))]
pub(super) mod example;
#[cfg(any(test, feature = "capture"))]
pub(super) mod preview;
#[cfg(test)]
mod tests;

/// Which page and tile are open, and which band, pad or zone is chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Open {
    pub(super) page: u8,
    pub(super) part: Option<u8>,
    pub(super) chosen: Option<u128>,
}

/// Controls, each with its frame in the window.
pub(super) type Placed = Vec<(Frame, Div)>;

/// What the window of one of our own devices is made of.
pub(super) struct Family {
    /// The sizes for this page, largest first. The last one scrolls if none fits.
    pub(super) sizes: fn(Open) -> &'static [Layout],
    /// The controls in the title. A press in their frames does not move the window.
    pub(super) title: fn(&Panel, Layout, &Context<Panel>) -> Placed,
    /// Controls in the stage, where the pictures and their grips go.
    pub(super) stage: fn(&Panel, Layout, &Context<Panel>) -> Div,
    /// The knobs and cards below the stage.
    pub(super) cards: fn(&Panel, Layout, &Context<Panel>) -> Div,
    /// What the controls say about their values and how to read a typed value.
    pub(super) notes: fn(&Shown) -> BTreeMap<u16, Note>,
    /// Gives up a gesture of this window, such as a pull on a zone.
    pub(super) escape: fn(&mut Panel, &mut Context<Panel>) -> bool,
    /// Makes the part that draws what is heard in this window.
    pub(super) live: fn() -> Box<dyn Alive>,
    /// A small picture of a sound in the list of presets, from -1 to 1.
    pub(super) sketch: fn(&BTreeMap<u16, f64>) -> Vec<f32>,
}

impl Family {
    /// None until a device has its new window.
    pub(super) fn of(_face: Face) -> Option<&'static Self> {
        None
    }

    pub(super) fn layout(&self, open: Open, room: Pixels) -> Layout {
        let sizes = (self.sizes)(open);
        let fits = sizes.iter().find(|size| px(size.height) <= room);
        *fits.or(sizes.last()).expect("a family has a size")
    }
}

const SIDE: f32 = 12.;
const GAP: f32 = 8.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum BrowserAt {
    Below,
    Right,
}

/// How large a window is, and how high its rows are: the stage, the knobs and the small cards.
/// Only rows with a height take up space and leave a gap before the next row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layout {
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) rows: [f32; 3],
    pub(super) browser: BrowserAt,
}

impl Layout {
    pub(super) const EFFECT: Self = Self::new(820., [212., 124., 72.], BrowserAt::Below);
    #[cfg_attr(all(not(test), feature = "capture"), expect(dead_code))]
    pub(super) const PLAIN: Self = Self::new(820., [292., 124., 0.], BrowserAt::Below);
    pub(super) const NARROW: Self = Self::new(560., [212., 124., 72.], BrowserAt::Below);
    #[cfg_attr(all(not(test), feature = "capture"), expect(dead_code))]
    pub(super) const NARROW_PLAIN: Self = Self::new(560., [292., 124., 0.], BrowserAt::Below);
    pub(super) const LARGE: Self = Self::new(900., [388., 124., 88.], BrowserAt::Right);
    pub(super) const LOW: Self = Self::new(900., [248., 100., 60.], BrowserAt::Right);

    pub(super) const fn new(width: f32, rows: [f32; 3], browser: BrowserAt) -> Self {
        let mut height = TITLE + 10. + SIDE;
        let mut has_row = false;
        let mut n = 0;
        while n < rows.len() {
            if rows[n] > 0. {
                if has_row {
                    height += GAP;
                }
                height += rows[n];
                has_row = true;
            }
            n += 1;
        }
        Self {
            width,
            height,
            rows,
            browser,
        }
    }

    pub(super) fn extent(self) -> Size<Pixels> {
        size(px(self.width), px(self.height))
    }

    fn row(self, n: usize) -> Frame {
        let mut above: f32 = self.rows[..n]
            .iter()
            .filter(|&&height| height > 0.)
            .map(|height| height + GAP)
            .sum();
        if self.rows[n] == 0. && above > 0. {
            above -= GAP;
        }
        let top = TITLE + 10. + above;
        (SIDE, top, self.width - 2. * SIDE, self.rows[n])
    }

    pub(super) fn stage(self) -> Frame {
        self.row(0)
    }

    pub(super) fn knobs(self) -> Frame {
        self.row(1)
    }

    pub(super) fn cards(self) -> Frame {
        self.row(2)
    }

    /// Widths are in points. With no widths, the cards share the row evenly.
    pub(super) fn split<const N: usize>(row: Frame, widths: Option<[f32; N]>) -> [Frame; N] {
        let (mut x, y, w, h) = row;
        let even = (w - GAP * N.saturating_sub(1) as f32) / N as f32;
        widths.unwrap_or([even; N]).map(|width| {
            let card = (x, y, width, h);
            x += width + GAP;
            card
        })
    }

    /// The preset name, star and steps go at the left of this row.
    pub(super) fn preset_row(self, width: Option<f32>) -> Frame {
        let (x, y, w, _) = self.stage();
        let inset = match self.browser {
            BrowserAt::Below => 7.,
            BrowserAt::Right => 10.,
        };
        (
            x + SIDE,
            y + inset,
            (w - 2. * SIDE).min(width.unwrap_or(278.)),
            30.,
        )
    }

    /// The right end of the stage row, beside the preset controls.
    pub(super) fn stage_end(self) -> Frame {
        let (x, y, w, h) = self.preset_row(None);
        let (left, _, width, _) = self.stage();
        let start = x + w + GAP;
        (start, y, left + width - SIDE - start, h)
    }

    pub(super) fn preset_places(self) -> Places {
        let (x, y, w, h) = self.stage();
        let whole = match self.browser {
            BrowserAt::Below => {
                let top = self.knobs().1.min(self.height - SIDE - 204.);
                (x, top, w, self.height - SIDE - top)
            }
            BrowserAt::Right => (x + 442., y, w - 442., h),
        };
        let (_, _, width, height) = whole;
        let (shelves, left, search_left, search_top, list_bottom, gap, background) =
            match self.browser {
                BrowserAt::Below => (
                    Shelves::Column((8., 8., 104., height - 16.)),
                    120.,
                    120.,
                    8.,
                    height - 8.,
                    10.,
                    0x292c2d,
                ),
                BrowserAt::Right => (
                    Shelves::Row((8., 8., width - 48., 26.), (width - 34., 8., 26., 26.)),
                    8.,
                    8.,
                    height - 34.,
                    height - 39.,
                    4.,
                    0x282b2c,
                ),
            };
        let right = self.browser == BrowserAt::Right;
        let list_width = width - left - 8.;
        let columns = if list_width >= 360. { 2 } else { 1 };
        let two_lines = (list_width - gap * (columns - 1) as f32) / columns as f32 >= 200.;
        let save = (width - 140., search_top + 1., 48., 24.);
        let save_as = (width - 84., save.1, 76., 24.);
        Places {
            whole,
            shelves,
            search: (search_left, search_top, save.0 - 8. - search_left, 26.),
            list: (left, 39., list_width, list_bottom - 39.),
            columns,
            column_gap: gap,
            row: if two_lines { 39. } else { 26. },
            row_gap: if right { 4. } else { 0. },
            background: Some(background),
            buttons: Some([save, save_as]),
            sizes: if two_lines {
                Sizes::TWO_LINES
            } else {
                Sizes::ONE_LINE
            },
        }
    }
}
