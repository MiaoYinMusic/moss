//! Layout and the hooks for a window of one of Moss's own devices.

use super::parts::Frame;
use super::presets::{Places, Shelves, Sizes};
use super::*;
use live::{Alive, Shown};

pub(super) mod delay;
pub(super) mod eq;
pub(super) mod gesture;
pub(super) mod live;
mod midi;
pub(super) mod own;

#[cfg(test)]
mod ahead_tests;
pub(super) mod arpeggiator;
#[cfg(test)]
pub(super) mod ask_tests;
#[cfg(test)]
mod browser_tests;
pub(super) mod chord;
#[cfg(all(feature = "offscreen", feature = "capture"))]
pub(super) mod cost;
#[cfg(any(test, feature = "capture"))]
pub(super) mod example;
#[cfg(test)]
mod hands_tests;
#[cfg(test)]
pub(super) mod homes;
#[cfg(test)]
mod look_tests;
pub(super) mod note_repeater;
#[cfg(test)]
mod numbers_tests;
#[cfg(test)]
mod own_tests;
#[cfg(any(test, feature = "capture"))]
pub(super) mod preview;
pub(super) mod randomizer;
pub(super) mod reverb;
mod space;
#[cfg(test)]
mod strike_tests;
#[cfg(test)]
pub(super) mod tests;
pub(super) mod transposer;
pub(super) mod velocity;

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
    /// Dim words behind the name of the strip, such as where the dry sound comes from. A press
    /// there moves the window.
    pub(super) aside: fn(&Panel) -> Option<&'static str>,
    /// Controls in the stage, where the pictures and their grips go.
    pub(super) stage: fn(&Panel, Layout, &Context<Panel>) -> Div,
    /// The knobs and cards below the stage.
    pub(super) cards: fn(&Panel, Layout, &Context<Panel>) -> Div,
    /// What the controls say about their values and how to read a typed value.
    pub(super) notes: fn(&Shown) -> BTreeMap<u16, Note>,
    /// Makes the part that draws what is heard in this window.
    pub(super) live: fn() -> Box<dyn Alive>,
    /// A small picture of a sound in the list of presets, for the size that it has there.
    pub(super) sketch: library::Draw,
    /// Numbers that the window turns and that are no knobs of the device.
    pub(super) own: Option<own::Own>,
}

impl Family {
    /// None for the two synthesizers, whose windows are made otherwise.
    pub(super) fn of(face: Face) -> Option<&'static Self> {
        match face {
            Face::Fx(Effect::Eq) => Some(&eq::EQ),
            Face::Fx(Effect::Compressor) => Some(&dynamics::compressor::COMPRESSOR),
            Face::Fx(Effect::Limiter) => Some(&dynamics::limiter::LIMITER),
            Face::Fx(Effect::Gate) => Some(&dynamics::gate::GATE),
            Face::Fx(Effect::Gain) => Some(&dynamics::gain::GAIN),
            Face::Fx(Effect::Reverb) => Some(&reverb::REVERB),
            Face::Fx(Effect::Delay) => Some(&delay::DELAY),
            Face::Instrument(Instrument::Drums) => Some(&drums::DRUMS),
            Face::Midi(MidiEffect::Arpeggiator) => Some(&arpeggiator::ARPEGGIATOR),
            Face::Midi(MidiEffect::Chord) => Some(&chord::CHORD),
            Face::Midi(MidiEffect::Transposer) => Some(&transposer::TRANSPOSER),
            Face::Midi(MidiEffect::Velocity) => Some(&velocity::VELOCITY),
            Face::Midi(MidiEffect::NoteRepeater) => Some(&note_repeater::REPEATER),
            Face::Midi(MidiEffect::Randomizer) => Some(&randomizer::RANDOMIZER),
            Face::Instrument(Instrument::Sampler) => Some(&sampler::SAMPLER),
            _ => None,
        }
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
    preset_width: f32,
    /// From the top of the stage to the preset.
    preset_inset: f32,
}

impl Layout {
    pub(super) const EFFECT: Self = Self::new(820., [212., 124., 72.], BrowserAt::Below);
    pub(super) const PLAIN: Self = Self::new(820., [292., 124., 0.], BrowserAt::Below);
    pub(super) const NARROW: Self = Self::new(560., [212., 124., 72.], BrowserAt::Below);
    pub(super) const NARROW_PLAIN: Self = Self::new(560., [292., 124., 0.], BrowserAt::Below);
    pub(super) const LARGE: Self =
        Self::new(900., [388., 124., 88.], BrowserAt::Right).with_preset_width(306.);
    pub(super) const LOW: Self = Self {
        preset_inset: 6.,
        ..Self::new(900., [248., 100., 60.], BrowserAt::Right).with_preset_width(306.)
    };
    /// As high as the two above, with one row of large cards below the stage.
    pub(super) const LARGE_PLAIN: Self =
        Self::new(900., [388., 220., 0.], BrowserAt::Right).with_preset_width(306.);
    pub(super) const LOW_PLAIN: Self = Self {
        preset_inset: 6.,
        ..Self::new(900., [248., 168., 0.], BrowserAt::Right).with_preset_width(306.)
    };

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
            preset_width: 278.,
            preset_inset: match browser {
                BrowserAt::Below => 7.,
                BrowserAt::Right => 10.,
            },
        }
    }

    pub(super) const fn with_preset_width(mut self, width: f32) -> Self {
        self.preset_width = width;
        self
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
    pub(super) fn preset_row(self) -> Frame {
        let (x, y, w, _) = self.stage();
        let width = (w - 2. * SIDE).min(self.preset_width);
        (x + SIDE, y + self.preset_inset, width, 30.)
    }

    /// The right end of the stage row, beside the preset controls.
    pub(super) fn stage_end(self) -> Frame {
        let (x, y, w, h) = self.preset_row();
        let (left, _, width, _) = self.stage();
        let start = x + w + GAP;
        (start, y, left + width - SIDE - start, h)
    }

    pub(super) fn preset_places(self) -> Places {
        let (x, y, w, h) = self.stage();
        let whole = match self.browser {
            BrowserAt::Below => (x, self.height - 216., w, 204.),
            BrowserAt::Right => (x + 442., y, w - 442., h),
        };
        let (_, _, width, height) = whole;
        let left = 132.;
        let list_width = width - left - 8.;
        let (button_x, button_y, search_width, bottom, background) = match self.browser {
            BrowserAt::Below => (width - 208., 9., width - 216. - left, 8., 0x292c2d),
            BrowserAt::Right => (left, height - 32., list_width, 40., 0x282b2c),
        };
        let mut x = button_x;
        let buttons = [60., 48., 76.].map(|width| {
            let frame = (x, button_y, width, 24.);
            x += width + 8.;
            frame
        });
        Places {
            whole,
            shelves: Shelves::Column((8., 8., 116., height - 16.)),
            search: (left, 8., search_width, 26.),
            list: (left, 39., list_width, height - bottom - 39.),
            columns: if self.browser == BrowserAt::Below && self.width == 820. {
                2
            } else {
                1
            },
            column_gap: 10.,
            row: 28.,
            background: Some(background),
            buttons: Some(buttons),
            sizes: match self.browser {
                BrowserAt::Below => Sizes::BELOW,
                BrowserAt::Right => Sizes::RIGHT,
            },
        }
    }
}
