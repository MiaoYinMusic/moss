//! What the editors below the tracks draw in the same way.

use gpui::{App, Bounds, Pixels, Window, px};
use moss_project_model::{Bars, Ticks};
pub use moss_ui_kit::editor_paint::*;

use crate::timeline::grid::{Grid, Line, bars_between};
use crate::timeline::viewport::Viewport;
use crate::widgets::theme;

type Rect = Bounds<Pixels>;

/// The bar numbers and lines of a ruler, and the lines below it down to `bottom`.
pub fn paint_lines(
    ruler: Rect,
    bottom: Pixels,
    viewport: &Viewport,
    grid: &Grid,
    bars: &Bars,
    window: &mut Window,
    cx: &mut App,
) {
    let scale = viewport.ticks_per_px();
    let first = viewport.tick_at(0.0) as Ticks;
    let last = viewport.tick_at(ruler.size.width.into()).ceil() as Ticks;
    grid.lines(bars, scale, first, last, |tick, line| {
        let x = ruler.left() + px(viewport.x_of(tick as f64));
        let (height, bg) = match line {
            Line::Bar(i) => {
                let signature = bars.get(i).signature;
                if i % bars_between(signature, 56.0, scale) == 0 {
                    label(
                        window,
                        cx,
                        (i + 1).to_string(),
                        x + px(4.0),
                        ruler.center().y + px(7.0),
                        theme::text_dim(),
                    );
                }
                (16.0, theme::control_hover())
            }
            Line::Group => (10.0, theme::control_hover().opacity(0.7)),
            Line::Beat => (6.0, theme::grid_bar()),
            Line::Division => (3.0, theme::grid_bar().opacity(0.42)),
        };
        vertical(
            window,
            x,
            ruler.bottom() - px(height),
            ruler.bottom(),
            theme::text_dim().opacity(0.6),
        );
        vertical(window, x, ruler.bottom(), bottom, bg);
    });
}
