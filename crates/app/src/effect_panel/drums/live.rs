//! The pictures of the Drums.

use super::*;
use drawing::{Shape, rounded, rounded_line, straight};
use family::live::{Alive, Picture};
use gpui::{linear_color_stop, linear_gradient, rgba};
use parts::look::signal;
use parts::tiles::Tile;

const PAD: [u32; 2] = [0x43494b, 0x2d3234]; // The ground of a pad, from its top to its foot.
const PAD_LIGHT: u32 = 0xffffff1c; // On its upper edge.
const CHOSEN: u32 = 0xa9e77e; // The line around the pad that is chosen.

/// What moves in the window of the Drums.
#[derive(Default)]
pub(super) struct Beat {}

/// The first two layers that the sound has, for the tile that shows them.
fn layers(sound: usize) -> [Of; 2] {
    let mut all = [Of::Body, Of::Strike, Of::Noise, Of::Room].into_iter();
    let mut next = || all.find(|&of| is_used(sound, of));
    // Room is always there, and no sound has only that.
    [next(), next()].map(|of| of.unwrap_or(Of::Room))
}

impl Alive for Beat {
    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let page = shown.open.page;
        let now = chosen(shown.open);
        let on = shown.is_on;
        let pads = (0..PADS.len()).map(|pad| Picture {
            at: grid(layout, page, pad),
            of: vec![f64::from(u8::from(pad == now))],
            draw: Box::new(move |b| ground(b, pad == now, on).into_iter().flatten().collect()),
        });
        pads.collect()
    }

    fn tiles(&self, shown: &Shown) -> Option<[Tile; 4]> {
        let id = |of| knob(shown.open, of);
        let sound = sound_of(shown.values, chosen(shown.open));
        let first = match is_used(sound, Of::Sweep) {
            true => Of::Sweep,
            false => Of::Attack,
        };
        Some([
            Tile::new(n!("Layers"), layers(sound).map(id)).wide([156., 132.]),
            Tile::new(n!("Shape"), [first, Of::Hold].map(id)).wide([156., 66.]),
            Tile::new(n!("Response"), [Of::Velocity, Of::VelTone].map(id)),
            Tile::new(n!("Room & Vary"), [VARY, ROOM_DECAY]),
        ])
    }
}

/// A pad without what is on it.
fn ground(b: Rect, is_chosen: bool, on: bool) -> [Option<Shape>; 3] {
    let [top, foot] = PAD.map(|color| rgb(color));
    let face = linear_gradient(
        180.,
        linear_color_stop(top, 0.),
        linear_color_stop(foot, 1.),
    );
    let edge = [b.origin, point(b.right(), b.top())];
    let edge = edge.map(|at| at + point(px(0.), px(0.5)));
    let inset = point(px(7.), px(0.));
    let light = straight(&[edge[0] + inset, edge[1] - inset], 1., rgba(PAD_LIGHT));
    let line = is_chosen.then(|| rounded_line(b, 7., 2., signal(on, CHOSEN)));
    [rounded(b, 7., face), light, line.flatten()]
}
