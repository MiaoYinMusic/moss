//! Layout and the live drawing layer for the shared windows of Moss's own devices.

use super::drawing::{Kept, Shape};
use super::parts::Frame;
use super::*;

#[cfg(any(test, feature = "capture"))]
pub(super) mod example;
#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "capture"))]
pub(super) fn open_example(panels: &mut Panels, slot: u128, cx: &mut Context<Panels>) {
    panels.open_as(
        PanelData {
            slot,
            effect: Face::Fx(Effect::Reverb),
            zones: vec![],
            track: t!("Vocals").into(),
            side_chain: None,
            bypassed: false,
            values: BTreeMap::new(),
            automated: BTreeSet::from([2]),
            wave: WaveView::default(),
        },
        Some(&example::REVERB),
        cx,
    );
}

/// What the window of one of our own devices is made of. The frame, the title, the stage, the
/// row of the preset and the browser are the same for all.
pub(super) struct Family {
    /// The largest first. The first that has room below the title row of Moss is taken, else the
    /// last, which scrolls.
    pub(super) sizes: &'static [Layout],
    /// The controls: those on the stage, and the cards.
    pub(super) body: fn(&Panel, Layout, &Context<Panel>) -> Div,
    /// What lies below the controls, always in the same order.
    pub(super) pictures: fn(&Shown, Layout) -> Vec<Picture>,
    /// A sound small in the list of the presets, from -1 to 1.
    pub(super) sketch: fn(&BTreeMap<u16, f64>) -> Vec<f32>,
}

impl Family {
    /// None until a device has its new window.
    pub(super) fn of(_face: Face) -> Option<&'static Self> {
        None
    }

    pub(super) fn layout(&self, room: Pixels) -> Layout {
        let mut sizes = self.sizes.iter();
        let fits = sizes.find(|size| px(size.height) <= room);
        *fits.or(self.sizes.last()).expect("a family has a size")
    }
}

const SIDE: f32 = 12.;
const GAP: f32 = 8.;

/// How large a window is, and how high its rows are: the stage, the knobs and the small cards.
/// Between them, the title and the edges, 46 + 2 * 8 + 12 points stay.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layout {
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) rows: [f32; 3],
}

// Until a device has such a window. Clippy says when this can go.
#[cfg_attr(not(test), expect(dead_code))]
impl Layout {
    pub(super) const LARGE: Self = Self::new(1064., [388., 124., 88.]);
    pub(super) const DRUMS: Self = Self::new(900., [388., 124., 88.]);
    /// For Drums in a low window.
    pub(super) const LOW_DRUMS: Self = Self::new(900., [248., 100., 60.]);
    pub(super) const SMALL: Self = Self::new(420., [116., 72., 52.]);
}

impl Layout {
    pub(super) const EFFECT: Self = Self::new(820., [212., 124., 72.]);

    const fn new(width: f32, rows: [f32; 3]) -> Self {
        let height = TITLE + 10. + rows[0] + GAP + rows[1] + GAP + rows[2] + SIDE;
        Self {
            width,
            height,
            rows,
        }
    }

    pub(super) fn extent(self) -> Size<Pixels> {
        size(px(self.width), px(self.height))
    }

    /// Whether a press here in the title moves the window. The buttons are beside.
    pub(super) fn holds_title(self, x: Pixels, face: Face) -> bool {
        let end = match face {
            Face::Fx(Effect::Compressor | Effect::Gate) => 260.,
            _ => 38.,
        };
        x > px(42.) && x < px(self.width - end)
    }

    fn row(self, n: usize) -> Frame {
        let above: f32 = self.rows[..n].iter().map(|height| height + GAP).sum();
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
        let inset = if self.rows[0] > 300. { 10. } else { 7. };
        (x + SIDE, y + inset, (w - 2. * SIDE).min(278.), 30.)
    }

    /// The right end of the stage row, beside the preset controls.
    pub(super) fn stage_end(self) -> Frame {
        let (x, y, w, h) = self.preset_row();
        let (left, _, width, _) = self.stage();
        let start = x + w + GAP;
        (start, y, left + width - SIDE - start, h)
    }
}

pub(super) struct Picture {
    pub(super) at: Frame,
    pub(super) of: Vec<f64>,
    pub(super) draw: Box<dyn Fn(Rect) -> Vec<Shape>>,
}

pub(super) struct Shown<'a> {
    pub(super) values: &'a BTreeMap<u16, f64>,
    pub(super) meters: Meters,
    pub(super) is_on: bool,
}

pub(super) struct Live {
    family: &'static Family,
    values: BTreeMap<u16, f64>,
    meters: Meters,
    is_on: bool,
    kept: Kept<usize>,
}

impl Live {
    pub(super) fn new(family: &'static Family, values: &BTreeMap<u16, f64>, is_on: bool) -> Self {
        Self {
            family,
            values: values.clone(),
            is_on,
            meters: Meters::default(),
            kept: Kept::default(),
        }
    }

    pub(super) fn follow(
        &mut self,
        values: &BTreeMap<u16, f64>,
        is_on: bool,
        cx: &mut Context<Self>,
    ) {
        if self.values != *values || self.is_on != is_on {
            self.values.clone_from(values);
            self.is_on = is_on;
            cx.notify();
        }
    }

    pub(super) fn hear(&mut self, meters: Meters, cx: &mut Context<Self>) {
        let readings = |m: Meters| (m.input, m.output, m.reduction);
        if readings(self.meters) != readings(meters) {
            self.meters = meters;
            cx.notify();
        }
    }
}

impl Render for Live {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = self.family.layout(room(w));
        let is_on = self.is_on;
        let shown = Shown {
            values: &self.values,
            meters: self.meters,
            is_on,
        };
        let pictures = (self.family.pictures)(&shown, layout);
        let live = cx.entity();
        div()
            .relative()
            .size_full()
            .child(look::stage(layout.stage(), shown.is_on))
            .children(pictures.into_iter().enumerate().map(
                move |(id, Picture { at, mut of, draw })| {
                    // A bypass changes the palette of every picture at once.
                    of.push(f64::from(u8::from(is_on)));
                    let live = live.clone();
                    parts::placed(at).child(
                        canvas(
                            |_, _, _| (),
                            move |b, (), w, cx| {
                                live.update(cx, |live, _| {
                                    live.kept.paint(id, b, of, w, || draw(b));
                                })
                            },
                        )
                        .size_full(),
                    )
                },
            ))
    }
}
