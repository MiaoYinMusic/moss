//! The surface and reading for gain reduction.

use super::look;
use crate::effect_panel::Pos;
use crate::effect_panel::drawing::{Shape, below, straight};
use crate::widgets::even_digits;
use gpui::{Div, FontWeight, Pixels, div, prelude::*, px};

pub(in crate::effect_panel) fn strip(
    line: &[Pos],
    top: Pixels,
    on: bool,
    active: bool,
) -> Vec<Shape> {
    if line.len() < 2 {
        return Vec::new();
    }
    let gold = look::signal(on, look::GOLD).opacity(if active { 1. } else { 0.45 });
    below(line, top, gold.opacity(0.32))
        .into_iter()
        .chain(straight(line, 1.55, gold))
        .collect()
}

/// What was taken away, below zero, or a dash.
pub(in crate::effect_panel) fn text(reduction: Option<f32>, on: bool) -> String {
    let Some(reduction) = reduction.filter(|r| on && r.is_finite()) else {
        return "—".into();
    };
    let magnitude = if reduction > 0. { reduction } else { 0. };
    let mut db = format!("{magnitude:.1}");
    if db != "0.0" {
        db.insert(0, '−');
    }
    t!("{db} dB", db)
}

/// Fills its frame, which is 30 high.
pub(in crate::effect_panel) fn number(reduction: Option<f32>, on: bool) -> Div {
    div()
        .debug_selector(|| "reduction".into())
        .size_full()
        .text_right()
        .whitespace_nowrap()
        .text_size(px(25.))
        .line_height(px(30.))
        .font_weight(FontWeight::SEMIBOLD)
        .font_features(even_digits())
        .text_color(look::signal(on, look::GOLD))
        .child(text(reduction, on))
}

#[cfg(test)]
mod tests {
    use super::text;

    #[test]
    fn reduction_has_one_decimal_and_uses_a_minus_sign() {
        assert_eq!(text(Some(9.), true), "−9.0 dB");
        assert_eq!(text(Some(9.26), true), "−9.3 dB");
    }

    #[test]
    fn a_reading_that_rounds_to_zero_has_no_minus_sign() {
        for reading in [0., -0., 0.01] {
            assert_eq!(text(Some(reading), true), "0.0 dB");
        }
    }

    #[test]
    fn missing_and_bypassed_readings_show_a_dash() {
        assert_eq!(text(None, true), "—");
        assert_eq!(text(Some(9.), false), "—");
        assert_eq!(text(Some(f32::NAN), true), "—");
    }
}
