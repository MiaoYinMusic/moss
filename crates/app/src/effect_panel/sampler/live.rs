//! What the window draws of the sample and of its sound.

use super::controls::{InHand, START};
use super::cuts::{self, Cutting};
use super::heard::Heard;
use super::tiles::{Amp, Filter, TILES};
use super::*;
use family::live::{Alive, News, Picture, Wants};
use parts::tiles::Tile;
use sketch::{Ink, Sketch};
use std::cell::Cell;
use wave::{Outlines, Rows, Scene, is_here};
use zoom::Zoom;

/// How one looks at the sample, and what is heard just now.
pub(super) struct Sounding {
    pub zoom: Zoom,
    /// Which end of the sample or of its loop has the keys.
    pub end: Cell<u16>,
    /// One of them had the keys when somebody looked at another part of the wave. It stays at the
    /// edge, because the keys would go with it.
    pub stays: Cell<Option<u16>>,
    pub cutting: Cutting,
    /// The route that Tab returns to on the Modulation page.
    pub route: Cell<Option<u16>>,
    pub mapping: mapping::State,
    pub heard: Heard,
    outlines: Outlines,
}

impl Default for Sounding {
    fn default() -> Self {
        Self {
            zoom: Zoom::default(),
            end: Cell::new(START),
            stays: Cell::default(),
            cutting: Cutting::default(),
            route: Cell::default(),
            mapping: mapping::State::default(),
            heard: Heard::default(),
            outlines: Outlines::default(),
        }
    }
}

impl Sounding {
    pub fn scene<'a>(&self, now: &'a InHand, shown: &Shown, layout: Layout) -> Scene<'a> {
        let number = |id| shown.values[&id];
        Scene {
            view: &now.view,
            ends: now.ends(),
            slices: now.slices.as_ref(),
            part: self.zoom.of(&now.view),
            rows: Rows::of(layout),
            mode: shown.heard[&MODE],
            velocity: number(VELOCITY),
            offset: number(START_OFFSET),
            is_on: shown.is_on,
        }
    }

    /// Where the wave is silent, from the top of the window.
    pub fn middle(&self, scene: &Scene) -> f32 {
        scene.rows.top + self.outlines.of(scene).1.mid
    }
}

/// The sample whose wave is on the screen.
pub(super) fn drawn(data: &PanelData, open: Open) -> Option<&ZoneView> {
    let view = sample(data, open)?;
    (open.page == SAMPLE && is_here(view)).then_some(view)
}

/// The same as the hand has it now.
fn seen(shown: &Shown) -> Option<InHand> {
    drawn(shown.data, shown.open)?;
    InHand::of(shown)
}

impl Alive for Sounding {
    fn forget(&mut self) {
        self.heard = Heard::default();
        self.stays.set(None);
        self.cutting.forget();
        self.mapping.forget();
    }

    fn let_go(&self, numbers: &BTreeMap<u16, f64>, shown: &Shown, is_kept: bool) {
        self.zoom.let_go(is_kept);
        cuts::let_go(self, numbers, shown, is_kept);
    }

    fn hear(&mut self, news: &News, open: Open) -> Wants {
        Wants::pictures(self.heard.hear(news, open, &self.mapping))
    }

    fn grounds(&self, shown: &Shown, layout: Layout) -> Vec<Frame> {
        match shown.open.page {
            SAMPLE => Vec::new(),
            // Before the first sample there is one wide card with a button.
            MAPPING if shown.data.zones.is_empty() => vec![layout.knobs()],
            MAPPING => mapping::frames(layout).into(),
            _ => modulation::frames(layout).into(),
        }
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        match shown.open.page {
            SAMPLE => {}
            MAPPING => return mapping::pictures(shown, &self.heard.0, layout),
            _ => return modulation::pictures(shown, &self.heard.0, &self.heard.1, layout),
        }
        let Some(now) = seen(shown) else {
            return Vec::new();
        };
        if shown.before.is_none() {
            // The wave is drawn before the controls, and both show the part where no hand pulls.
            self.zoom.rests();
        }
        let scene = self.scene(&now, shown, layout);
        scene.pictures(&self.outlines, &self.heard)
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        if shown.open.page == MAPPING {
            return mapping::words(shown, &self.heard.0, layout);
        }
        let Some(now) = seen(shown) else {
            return Vec::new();
        };
        let scene = self.scene(&now, shown, layout);
        let names = scene.slices.map(|slices| scene.keys(slices));
        let mut words = scene.words();
        words.extend(names.into_iter().flatten());
        words
    }

    fn arcs(&self, shown: &Shown) -> Vec<family::live::RingArc> {
        if shown.open.page == SAMPLE {
            matrix::arcs(shown)
        } else {
            Vec::new()
        }
    }

    /// The other pages have cards of their own.
    fn tiles(&self, shown: &Shown) -> Option<[Tile; 4]> {
        (shown.open.page == SAMPLE).then_some(TILES)
    }

    fn part(&self, shown: &Shown, part: u8, at: Frame, is_row: bool) -> Picture {
        tiles::picture(shown, &self.heard.0.envelopes, part, at, is_row)
    }
}

/// The filter of a preset and the envelope of its level.
pub(super) fn sketch(values: &BTreeMap<u16, f64>, size: (f32, f32)) -> Sketch {
    let filter = Filter::of(values, size, false).line(0.);
    let amp = Amp::of(values, has_release(values), size, false).line();
    Sketch::default()
        .line(filter, 1.2, Ink::Behind)
        .line(amp, 1.2, Ink::Front)
}
