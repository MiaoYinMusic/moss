//! Draw lines in the EQ and Wave Synth panels.

use super::*;
use crate::widgets::editor_paint::rect;

pub(super) use crate::widgets::editor_paint::path;

pub(super) fn horizontal(w: &mut Window, x: Pixels, right: Pixels, y: Pixels, color: Hsla) {
    rect(
        w,
        Rect::new(point(x, w.pixel_snap(y)), size(right - x, px(1.))),
        color,
    );
}
