//! The chosen band's caption and the room it needs in the plot.

use super::plot::{BOTTOM, Curves, LEFT, Line, Places, Plot, Pos as XY, RIGHT, TOP};
use super::*;
use gpui::{FontWeight, canvas, rgba};

const HEIGHT: f64 = 20.;
const GAP: f64 = 7.;

struct Word {
    text: String,
    ink: Hsla,
    width: Option<f64>,
}

pub(super) struct Caption(Vec<Word>);

impl Caption {
    // The sound's movement is already in dB with Amount in it.
    pub(super) fn new(
        params: &Parameters,
        curves: &Curves,
        band: EqBand,
        on: bool,
        moved: f64,
    ) -> Self {
        let i = index(band);
        let kind = curves.bands[i].kind;
        let hue = color(i, on && params.value(band.on) != 0.);
        let ink = rgb(look::INK).into();
        let mut words = Vec::new();
        let mut add = |text, ink, width| words.push(Word { text, ink, width });
        let mut frequency = params.says(band.frequency);
        if params.pulls() && params.in_hand() == Some(band.frequency) {
            let key = (69. + 12. * (params.value(band.frequency) / 440.).log2()).round();
            if (0. ..=127.).contains(&key) {
                let note = parts::notes::key_name(key as u8);
                frequency = format!("{frequency} · {note}");
            }
        }
        add(frequency, hue, None);
        let gain = curves.set.gain(i);
        if kind.has_gain() {
            add(decibels(gain), ink, None);
        } else if plot::has_q(band, kind, params.value(band.slope)) {
            let says = format!("{} {}", params.name(band.q), params.says(band.q));
            add(says, ink, None);
        }
        if moved.abs() >= 0.05 {
            add(t!("Now").into(), hue, None);
            add(decibels((gain + moved).clamp(-30., 30.)), ink, Some(50.));
        }
        if let Some(name) = [band.frequency, band.gain, band.q]
            .into_iter()
            .find_map(|id| params.hand(id))
        {
            add(name.to_string(), look::VIOLET, None);
        }
        Self(words)
    }

    pub(super) fn spoken(&self) -> String {
        self.0
            .iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub(super) fn width(&self) -> f64 {
        let text = self.0.iter().map(|word| {
            word.width.unwrap_or_else(|| {
                word.text
                    .chars()
                    .map(|c| if c >= '\u{2e80}' { 11. } else { 6.6 })
                    .sum()
            })
        });
        17. + text.sum::<f64>().ceil() + GAP * (self.0.len() - 1) as f64
    }

    pub(super) fn draw(self, width: f64, left: f64, top: f64, at: XY) -> Div {
        let end = (at.0.clamp(left, left + width), top + HEIGHT / 2.);
        let leader = ((end.1 - at.1).abs() > 38.).then(|| {
            canvas(
                |_, _, _| (),
                move |b, (), w, _| {
                    let ends = [at, end].map(|(x, y)| b.origin + point(px(x as f32), px(y as f32)));
                    let line = || drawing::straight(&ends, 1., rgba(0xffffff52));
                    if let Some((path, color)) = drawing::made_for(w.scale_factor(), line) {
                        w.paint_path(path, color);
                    }
                },
            )
            .absolute()
            .inset_0()
        });
        let face = area(left as f32, top as f32, width as f32, HEIGHT as f32)
            .debug_selector(|| "band-caption".into())
            .flex()
            .items_center()
            .justify_center()
            .gap(px(GAP as f32))
            .rounded(px(5.))
            .bg(rgb(0x161a1b))
            .border_1()
            .border_color(rgba(0xffffff18))
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .font_features(widgets::even_digits())
            .children(self.0.into_iter().map(|word| {
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(word.ink)
                    .when_some(word.width, |d, width| d.w(px(width as f32)))
                    .child(word.text)
            }));
        div().absolute().inset_0().children(leader).child(face)
    }
}

/// Reserve the actual end of the Range and the whole way a shoulder could travel.
pub(super) fn taken(curves: &Curves, places: &Places, plot: Plot, chosen: usize) -> Vec<XY> {
    let mut taken: Vec<_> = places.taken().collect();
    if let Some(range) = places.range {
        taken.push(range.end);
        if curves.set.range(chosen) != 0. {
            let mut travel = [0.; 8];
            travel[chosen] = curves.set.range(chosen);
            let full = curves.set.moved(travel);
            for (x, y) in places.shoulders.into_iter().flatten() {
                let end = plot.y(full.band(chosen, plot::hz(x))).clamp(TOP, BOTTOM);
                let steps = ((end - y).abs() / 12.).ceil() as u32;
                taken.extend(
                    (1..=steps).map(|j| (x, y + (end - y) * f64::from(j) / f64::from(steps))),
                );
            }
        }
    }
    taken
}

pub(super) fn paths(curves: &Curves, chosen: usize) -> Vec<&Line> {
    let band = &curves.bands[chosen];
    curves
        .sums
        .iter()
        .map(|(_, line)| line)
        .chain(curves.full_sums())
        .chain(band.line.as_deref())
        .chain(band.travel.as_deref())
        .collect()
}

/// Look near the point first, then anywhere in the plot. The fallback also clears the curves.
pub(super) fn caption_place(
    width: f64,
    at: XY,
    taken: &[XY],
    paths: &[&Line],
    plot: Plot,
) -> Option<XY> {
    if width > RIGHT - LEFT {
        return None;
    }
    let (x, y) = at;
    let mut best = None;
    let try_at = |best: &mut Option<(f64, XY)>, left: f64, middle: f64, below: f64| {
        let right = left + width;
        let score = (middle - y).abs() + 0.6 * (left + width / 2. - x).abs() + below;
        if best.is_some_and(|(cost, _)| score >= cost)
            || taken
                .iter()
                .any(|&(a, b)| a >= left - 14. && a <= right + 14. && (b - middle).abs() < 24.)
        {
            return;
        }
        if paths
            .iter()
            .any(|line| crosses(line, left - 4., right + 4., middle, plot))
        {
            return;
        }
        *best = Some((score, (left, middle - HEIGHT / 2.)));
    };
    for j in 0..9 {
        for sign in [-1., 1.] {
            let middle = (y + sign * (31. + 18. * f64::from(j))).clamp(TOP + 10., BOTTOM - 10.);
            for shift in [0., -0.25, 0.25, -0.5, 0.5, -0.75, 0.75, -1., 1.] {
                let left = (x + (shift - 0.5) * width).clamp(LEFT, RIGHT - width);
                try_at(&mut best, left, middle, if sign > 0. { 4. } else { 0. });
            }
        }
    }
    if best.is_none() {
        for row in 0..=((BOTTOM - TOP - HEIGHT) / 4.) as u32 {
            let middle = TOP + 10. + 4. * f64::from(row);
            for col in 0..=((RIGHT - LEFT - width) / 8.).ceil() as u32 {
                let left = (LEFT + 8. * f64::from(col)).min(RIGHT - width);
                try_at(&mut best, left, middle, 0.);
            }
        }
    }
    best.map(|(_, at)| at)
}

/// A segment can cross the caption even when neither sample lies in it.
fn crosses(line: &Line, left: f64, right: f64, y: f64, plot: Plot) -> bool {
    let first = line.partition_point(|&(x, _)| x < left).saturating_sub(1);
    let last = (line.partition_point(|&(x, _)| x <= right) + 1).min(line.len());
    line[first..last].windows(2).any(|pair| {
        let [(x, a), (end, b)] = [pair[0], pair[1]];
        let at = |where_: f64| {
            let u = ((where_ - x) / (end - x)).clamp(0., 1.);
            plot.y(a + u * (b - a))
        };
        let (low, high) = if x == end {
            (plot.y(a), plot.y(b))
        } else {
            (at(left), at(right))
        };
        low.min(high) < y + 15. && low.max(high) > y - 15.
    })
}
