//! An envelope: its curve, and the dot that runs along it.

use super::sources::first_id;
use super::stage::{below, dot, straight};
use super::*;
use moss_project_session::wave_synth::{Passing, Stage, envelope_level};
use widgets::envelope::Envelope;

/// The curve of an envelope in a picture so large.
fn shape(source: usize, extent: Size<Pixels>, set: impl Fn(u16) -> f64) -> Envelope {
    let first = first_id(source);
    let unit = |n| parameter(first + n).to_unit(set(first + n));
    let is_small = extent.height < px(60.);
    Envelope {
        hold: Some(unit(1)),
        pad: if is_small { 5. } else { 16. },
        level: envelope_level,
        ..Envelope::adsr(
            [unit(0), unit(2), unit(3), unit(4)],
            extent.width.into(),
            extent.height.into(),
            true,
        )
    }
}

/// Where a note is on the curve. While it is held, that is the middle of the plateau.
fn time(shape: Envelope, passing: Passing) -> Option<f64> {
    let [attack, hold, decay, plateau, release] = shape.ends();
    let (from, to) = match passing.stage {
        Stage::Attack => (0., attack),
        Stage::Hold => (attack, hold),
        Stage::Decay => (hold, decay),
        Stage::Sustain => return Some((decay + plateau) * 0.5),
        Stage::Release => (plateau, release),
        Stage::Over => return None,
    };
    Some(from + (to - from) * f64::from(passing.way))
}

impl Panel {
    pub(super) fn envelope(&self, params: &Parameters, width: f32, source: usize) -> Vec<Div> {
        let first = first_id(source);
        let extent = size(px(width), px(SOURCE_HEIGHT));
        let shape = shape(source, extent, |id| params.value(id));
        let ids = [first, first + 2, first + 3, first + 4];
        let handles = params.envelope_handles(shape, ids, Some(first + 1), source_color(source));
        let cell = |id| div().flex_1().min_w_0().h_full().child(field(params, id));
        let knobs = (first..first + 5).map(cell);
        vec![
            area(12., 46., width, SOURCE_HEIGHT).children(handles),
            area(12., 234., width, 90.)
                .flex()
                .gap(px(6.))
                .children(knobs),
        ]
    }
}

impl Live {
    pub(super) fn envelope(&mut self, picture: Picture, source: usize, b: Rect, w: &mut Window) {
        let first = first_id(source);
        let set: Vec<_> = (first..first + 5).map(|id| self.set(id)).collect();
        let color = source_color(source);
        if matches!(picture, Picture::Large(_)) {
            grid(w, b, 8, 4);
        }
        self.keep((picture, false), b, set, w, |live| {
            let line = shape(source, b.size, |id| live.set(id)).curve();
            let line: Vec<_> = line.into_iter().map(|at| b.origin + at).collect();
            surface_and_line(&line, b, color)
        });
        if let Some(at) = self.envelope_dot(source, b) {
            dot(
                w,
                at,
                if b.size.height < px(60.) { 2.5 } else { 4. },
                theme::text(),
            );
        }
    }

    pub(super) fn envelope_dot(&self, source: usize, b: Rect) -> Option<Pos> {
        let passing = self.view?.envelopes[source];
        let shape = shape(source, b.size, |id| self.set(id));
        Some(b.origin + shape.at(time(shape, passing)?, passing.level.into()))
    }
}

/// So many parts beside and above each other.
fn grid(w: &mut Window, b: Rect, columns: usize, rows: usize) {
    use super::super::paint::horizontal;
    use widgets::editor_paint::vertical;
    let color = theme::divider().opacity(0.45);
    for n in 1..columns {
        let x = b.left() + b.size.width * (n as f32 / columns as f32);
        vertical(w, x, b.top(), b.bottom(), color);
    }
    for n in 1..rows {
        let y = b.top() + b.size.height * (n as f32 / rows as f32);
        horizontal(w, b.left(), b.right(), y, color);
    }
}

/// How a source looks, whatever its shape.
pub(super) fn surface_and_line(line: &[Pos], b: Rect, color: Hsla) -> Vec<stage::Shape> {
    let is_small = b.size.height < px(60.);
    let ground = b.bottom() - px(if is_small { 5. } else { 16. });
    let line_width = if is_small { 1.5 } else { 2.2 };
    let surface = below(line, ground, color.opacity(0.16));
    surface
        .into_iter()
        .chain(straight(line, line_width, color))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use widgets::envelope::Handle;

    /// Where the pieces of a shape begin. GPUI shows them only as a text.
    fn places(shape: &stage::Shape) -> Vec<Pos> {
        let text = format!("{:?}", shape.0);
        let pieces = text.split("p0: Point { x: ").skip(1);
        let place = |piece: &str| {
            let (x, rest) = piece.split_once(", y: ")?;
            let (y, _) = rest.split_once(' ')?;
            Some(point(px(x.parse().ok()?), px(y.parse().ok()?)))
        };
        pieces.filter_map(place).collect()
    }

    #[test]
    fn the_line_goes_through_every_dot() {
        let b = Rect::new(Pos::default(), size(px(424.), px(178.)));
        let set = [300., 200., 2500., 40., 600.];
        let shape = shape(1, b.size, |id| set[(id - first_id(1)) as usize]);
        let shapes = surface_and_line(&shape.curve(), b, theme::text());
        let line = places(&shapes[1]);
        let handles = [
            Handle::Attack,
            Handle::Hold,
            Handle::Decay,
            Handle::Sustain,
            Handle::Release,
        ];
        for handle in handles {
            let dot = shape.position(handle);
            let far = line.iter().map(|at| (*at - dot).magnitude());
            let nearest = far.fold(f64::MAX, f64::min);
            assert!(nearest < 2.5, "{handle:?} is {nearest} away");
        }
    }
}
