//! What one sees of the sixteen pads. A pad that is hit lights up with all that is on it, so this
//! lies below the controls and is drawn without them.

use super::live::{Beat, around, places};
use super::shapes::{self, Outline};
use super::*;
use crate::widgets::mix as between;
use drawing::{Shape, filled, rounded, rounded_line, straight};
use family::live::Picture;
use gpui::{Background, Hsla, Rgba, linear_color_stop, linear_gradient, rgba};
use parts::look::signal;

const PAD: [u32; 2] = [0x43494b, 0x2d3234]; // The ground of a pad, from its top to its foot.
const LIT: [u32; 2] = [0xc4f48d, 0x9ad36d]; // The same in full light.
const EDGE: u32 = 0xffffff1c; // On its upper edge.
const CHOSEN: u32 = 0xa9e77e; // The line around the pad that is chosen.
const SHAPE: u32 = 0xc5cccb; // The sound on a pad.
const KEY: u32 = 0xd9dedf; // The name of its key.
const DARK: u32 = 0x10170f; // Words on a pad that is lit.
pub(super) const DARK_SHAPE: u32 = 0x254a26; // The sound on it.
/// From here on one reads what is dark better on the ground of a pad than what is light.
const TURNS_DARK: f32 = 0.27;

/// What is on a pad with this light, in one of two colors.
pub(super) fn ink(light: f32, usual: u32, dark: u32) -> u32 {
    if light > TURNS_DARK { dark } else { usual }
}

pub(super) fn picture(beat: &Beat, pad: usize, shown: &Shown, layout: Layout) -> Picture {
    let page = shown.open.page;
    let is_chosen = pad == chosen(shown.open);
    let on = shown.is_on;
    let light = beat.heard.light(pad, shown);
    let is_target = beat.target == Some(pad);
    let is = |it: bool| f64::from(u8::from(it));
    let mut of = vec![light.into(), is(is_chosen), is(is_target), page.into()];
    let what: Box<dyn Fn(Rect) -> Vec<Shape>> = if page == MIX {
        let bars = mix::Bars::of(beat, pad, shown, layout);
        of.extend(bars.values());
        Box::new(move |b| bars.shapes(b, light, on))
    } else {
        let value = |of: Of| shown.values[&knobs_of_pad(pad)[of as usize]];
        let is_off = value(Of::Level) <= shapes::OFF;
        // In the low window the sign of Choke stands beside the end of the sound.
        let part = match is_low(layout) && value(Of::Choke) != 0. {
            true => 0.74,
            false => 1.,
        };
        of.extend([beat.times[pad] as f64, is(is_off), part]);
        let shape = beat.shape(pad);
        let high = if is_low(layout) { 17. } else { 42. };
        let top = if is_low(layout) { 23. } else { 24. };
        let ink = signal(on, ink(light, SHAPE, DARK_SHAPE)).opacity(if is_off { 0.35 } else { 1. });
        Box::new(move |b| {
            let at = Rect::new(b.origin + point(px(6.), px(top)), size(px(89.), px(high)));
            let shape = shape.iter();
            shape
                .flat_map(|shape| sound(shape, part as f32, at, ink))
                .collect()
        })
    };
    Picture {
        at: grid(layout, page, pad),
        of,
        draw: Box::new(move |b| {
            let ground = ground(b, light, is_chosen, on).into_iter().flatten();
            let target = is_target.then(|| rounded_line(b, 7., 2., rgb(look::INK)));
            ground.chain(what(b)).chain(target.flatten()).collect()
        }),
    }
}

/// What stands on the pads.
pub(super) fn words(beat: &Beat, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
    let page = shown.open.page;
    let word = |pad: usize| {
        let light = beat.heard.light(pad, shown);
        let words = match page {
            MIX => mix::words(pad, shown, layout, light),
            _ => name_and_key(pad, shown, layout, light),
        };
        let words = words
            .size_full()
            .text_size(px(11.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(ink(light, look::INK, DARK)));
        (grid(layout, page, pad), words)
    };
    (0..PADS.len()).map(word).collect()
}

fn name_and_key(pad: usize, shown: &Shown, layout: Layout, light: f32) -> Div {
    let (key, name) = PADS[pad];
    let choke = shown.values[&knobs_of_pad(pad)[Of::Choke as usize]];
    let key = div()
        .flex_none()
        .text_color(rgb(ink(light, KEY, DARK)))
        .child(key_name(key));
    let line = div()
        .px(px(5.))
        .pt(px(5.))
        .flex()
        .justify_between()
        .gap(px(3.))
        .child(div().min_w_0().truncate().child(Text(name).look_up()))
        .child(key);
    let (_, _, _, high) = grid(layout, 0, pad);
    // Pads with the same number cut each other off.
    let group = (choke != 0.).then(|| {
        let color = rgb(ink(light, look::INK, DARK));
        parts::placed((70., high - 19., 26., 16.))
            .flex()
            .items_center()
            .justify_end()
            .gap(px(3.))
            .child(icon(Icon::Link, 11., color.into()))
            .child(format!("{choke}"))
    });
    div().child(line).children(group)
}

/// From the top of a pad to its foot.
fn shaded([top, foot]: [Rgba; 2]) -> Background {
    linear_gradient(
        180.,
        linear_color_stop(top, 0.),
        linear_color_stop(foot, 1.),
    )
}

/// A pad without what is on it.
fn ground(b: Rect, light: f32, is_chosen: bool, on: bool) -> [Option<Shape>; 4] {
    let from = b.origin + point(px(7.), px(0.5));
    let to = point(b.right() - px(7.), from.y);
    let color = |n: usize| between(rgb(PAD[n]), rgb(LIT[n]), light);
    let line = is_chosen.then(|| rounded_line(b, 7., 2., signal(on, CHOSEN)));
    // One would not see that line on a pad that is lit.
    let inner = is_chosen && light > TURNS_DARK;
    let inner = inner.then(|| rounded_line(b.inset(px(2.)), 5., 1., rgb(DARK_SHAPE)));
    [
        rounded(b, px(7.), shaded([color(0), color(1)])),
        straight(&[from, to], 1., rgba(EDGE)),
        line.flatten(),
        inner.flatten(),
    ]
}

/// The first `part` of a sound. The time goes on as fast as on the other pads.
pub(super) fn sound(shape: &Outline, part: f32, mut b: Rect, ink: Hsla) -> Option<Shape> {
    let cut = |heights: &[f32]| (heights.len() as f32 * part) as usize;
    b.size.width *= part;
    match shape {
        Outline::Line(heights) => straight(&places(&heights[..cut(heights)], b, 1.), 1.6, ink),
        Outline::Band(heights) => {
            let heights = &heights[..cut(heights)];
            // A tail without height would still be seen as a hair.
            let seen = heights.iter().rposition(|height| *height > 0.03)? + 1;
            let wide = b.size.width * (seen as f32 / heights.len() as f32);
            let at = Rect::new(b.origin, size(wide, b.size.height));
            filled(&around(&heights[..seen], at), ink)
        }
    }
}
