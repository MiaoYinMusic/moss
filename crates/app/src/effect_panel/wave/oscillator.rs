//! An oscillator with its table, and the two plain ones below it.

use super::stage::{Shape, curve};
use super::*;
use moss_project_session::wave_synth::{CATEGORIES, level_gain, noise, unison};

impl Panel {
    pub(super) fn oscillator(&self, body: Div, osc: usize, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let first = oscillator_id(osc);
        let left = card(OSC[0], group_of(first));
        let left = match self.wave.cover {
            // It hides the switch and the table until the next click on its tile.
            Some(source) => self.source(left, OSC[0].2, source, cx),
            None => {
                let picture = area(12., 46., TABLE.2, TABLE.3).cursor(CursorStyle::ResizeUpDown);
                // As far as the lines are from each other.
                let pull = Pull::new(
                    format!("table-{osc}"),
                    None,
                    Some((first + 2, 0.52 * TABLE.3)),
                );
                left.child(first_line(params, first))
                    .child(area(378., 10., 142., 24.).child(params.control(first + 1, true)))
                    .child(params.handle(picture, pull))
            }
        };
        let mut right = card(OSC[1], t!("Oscillator"));
        let rows = [
            (6., &[2u16, 3, 4, 14, 15][..], 484.),
            (116., &[5, 6, 7, 12, 13], 484.),
            (222., &[8, 9, 10, 11], 387.),
        ];
        for (y, knobs, width) in rows {
            let ids: Vec<_> = knobs.iter().map(|knob| first + knob).collect();
            right = right.child(row(params, area(8., y, width, 104.), &ids));
        }
        for y in [113., 219.] {
            right = right.child(area(12., y, 476., 1.).bg(theme::divider()));
        }
        let menu = self.table_menu(first + 1, cx);
        body.child(left).child(right).children(menu)
    }

    pub(super) fn sub(&self, body: Div, params: &Parameters) -> Div {
        let half = |frame, first: u16, knobs: &[u16]| {
            card(frame, group_of(first))
                .child(first_line(params, first))
                .child(row(params, area(12., 204., 492., 110.), knobs))
        };
        body.child(half(HALVES[0], 4160, &[4161, 4162, 4163]))
            .child(half(HALVES[1], 4170, &[4171, 4172]))
    }
}

impl Live {
    /// A wave of the table where it lies in the picture: the further in the table, the higher.
    fn line(&self, osc: usize, position: f64, is_heard: bool, b: Rect) -> Vec<Pos> {
        let inset = if b.size.height < px(60.) { 4. } else { 16. };
        let middle = 0.76 - 0.52 * position as f32 * 0.01;
        self.across(&self.cycle(osc, position, is_heard), b, inset, |y| {
            middle - 0.2 * within(y)
        })
    }

    /// The line that is heard. It is the one that is set while nothing sounds.
    pub(super) fn heard_line(&self, osc: usize, b: Rect) -> Vec<Pos> {
        self.line(osc, self.heard(oscillator_id(osc) + 2), true, b)
    }

    /// Lies on the line that is set.
    pub(super) fn set_line(&self, osc: usize, b: Rect) -> Vec<Pos> {
        self.line(osc, self.set(oscillator_id(osc) + 2), false, b)
    }

    /// The points of a wave over the width of a picture. `y` turns its value into a height, from 0
    /// at the top to 1.
    fn across(&self, wave: &[f32], b: Rect, inset: f32, y: impl Fn(f32) -> f32) -> Vec<Pos> {
        let width = b.size.width - px(2. * inset);
        let last = (wave.len() - 1) as f32;
        let place = |(i, x): (usize, &f32)| {
            b.origin + point(px(inset) + width * (i as f32 / last), b.size.height * y(*x))
        };
        wave.iter().enumerate().map(place).collect()
    }

    pub(super) fn table(&mut self, picture: Picture, osc: usize, b: Rect, w: &mut Window) {
        let (id, other) = (oscillator_id(osc), oscillator_id(1 - osc));
        // FM hears the other oscillator too.
        let own = [0, 1, 3, 4, 5, 6, 7].map(|knob| id + knob);
        let knobs = own
            .into_iter()
            .chain([1, 2, 5, 6, 7].map(|knob| other + knob));
        let knobs: Vec<_> = knobs.collect();
        let all = |live: &Self, is_heard| knobs.iter().map(|id| live.at(*id, is_heard)).collect();
        let is_large = b.size.height > px(60.);
        let still: Vec<f64> = all(self, false);
        self.keep((picture, false), b, still, w, |live| {
            let lines = if is_large { 32 } else { 6 };
            let line = |n| {
                let place = n as f32 / lines as f32;
                let color = theme::text_dim().opacity(0.62 - 0.4 * place);
                let points = live.line(osc, 100. * f64::from(place), false, b);
                curve(&points, if is_large { 1. } else { 0.7 }, color)
            };
            (0..=lines).rev().filter_map(line).collect()
        });
        let [set, heard] = [self.set(id + 2), self.heard(id + 2)];
        let mut moving: Vec<f64> = all(self, true);
        moving.extend([set, heard]);
        self.keep((picture, true), b, moving, w, |live| {
            let dashed = (set != heard).then(|| dashes(&live.set_line(osc, b)));
            let color = match live.is_on(id) {
                true => live.color_of(id + 2),
                false => theme::text_dim(),
            };
            let width = if is_large { 2.6 } else { 1.5 };
            let heard = curve(&live.heard_line(osc, b), width, color);
            dashed.into_iter().flatten().chain(heard).collect()
        });
    }

    /// Below the table: its category, and where the note reads it.
    pub(super) fn positions(&self, osc: usize) -> Div {
        let id = oscillator_id(osc);
        let table = self.set(id + 1) as usize;
        let category = CATEGORIES[menus::category(table)].0;
        let knob = parameter(id + 2);
        let [set, heard] = [self.set(id + 2), self.heard(id + 2)].map(|at| value_of(knob, at));
        let moves = (set != heard).then(|| {
            let line = div().flex().gap(px(6.)).child("→");
            line.child(div().text_color(self.color_of(id + 2)).child(heard))
        });
        let dim = |text| div().text_color(theme::text_dim()).child(text);
        let place = div().flex().gap(px(6.));
        let place = place.child(dim(name_of(knob))).child(set).children(moves);
        area(32., 500., 492., 16.)
            .flex()
            .justify_between()
            .child(dim(words::text("", category)))
            .child(place)
    }

    /// The voices of an oscillator, from the lowest to the highest and as high as they are loud.
    pub(super) fn unison(&mut self, picture: Picture, osc: usize, b: Rect, w: &mut Window) {
        let id = oscillator_id(osc) + 8;
        let [detune, blend, width] = [1, 2, 3].map(|knob| self.heard(id + knob));
        let voices = self.count(id);
        let knobs = vec![voices, detune, blend, width];
        self.keep((picture, true), b, knobs, w, |live| {
            let voices = unison(voices as usize, detune, blend, width);
            let loud = |[left, right]: [f32; 2]| left.hypot(right);
            let loudest = voices
                .iter()
                .fold(1e-6, |most, (_, sides)| loud(*sides).max(most));
            let color = live.color_of(id + 1);
            let (ground, half) = (b.bottom() - px(8.), b.size.width * 0.44);
            let bar = |(cents, sides): (f64, [f32; 2])| {
                // The first cents are heard most.
                let away = (cents.abs() * 0.01).sqrt().copysign(cents) as f32;
                let x = b.center().x + half * away;
                let top = ground - (b.size.height - px(18.)) * (loud(sides) / loudest);
                curve(&[point(x, ground), point(x, top)], 2.5, color)
            };
            let ends = [b.left() + px(4.), b.right() - px(4.)].map(|x| point(x, ground));
            let ground = curve(&ends, 1., theme::divider());
            ground
                .into_iter()
                .chain(voices.into_iter().filter_map(bar))
                .collect()
        });
    }

    pub(super) fn sub_wave(&mut self, picture: Picture, b: Rect, w: &mut Window) {
        let knobs = [4160, 4161, 4163].map(|id| self.heard(id));
        self.keep((picture, true), b, knobs.to_vec(), w, |live| {
            let is_small = b.size.height < px(60.);
            if is_small && knobs[0] == 0. {
                return Vec::new();
            }
            let width = if is_small { 1.5 } else { 2.4 };
            let line = curve(&live.sub_line(b), width, lit(knobs[0] != 0.));
            line.into_iter().collect()
        });
    }

    /// Two cycles, as high as they are loud.
    pub(super) fn sub_line(&self, b: Rect) -> Vec<Pos> {
        let loud = 0.44 * level_gain(self.heard(4163)) as f32;
        let twice = [self.sub(), self.sub()].concat();
        self.across(&twice, b, 4., |y| 0.5 - loud * y)
    }

    pub(super) fn noise(&mut self, picture: Picture, b: Rect, w: &mut Window) {
        let knobs = [4170, 4171, 4172].map(|id| self.heard(id));
        self.keep((picture, false), b, knobs.to_vec(), w, |live| {
            let is_small = b.size.height < px(60.);
            if is_small && knobs[0] == 0. {
                return Vec::new();
            }
            let color = match is_small {
                true => theme::text_dim(),
                false => lit(knobs[0] != 0.),
            };
            curve(&live.noise_line(b), 1., color).into_iter().collect()
        });
    }

    pub(super) fn noise_line(&self, b: Rect) -> Vec<Pos> {
        let loud = 0.44 * level_gain(self.heard(4172)) as f32;
        // One for each point of the picture.
        let noise = noise(self.set(4171) as usize, f32::from(b.size.width) as usize);
        self.across(&noise, b, 4., |y| 0.5 - loud * y.clamp(-1., 1.))
    }
}

/// All waves are equally loud, so some have peaks that are higher than the picture. Those bend.
fn within(y: f32) -> f32 {
    const STRAIGHT: f32 = 0.9;
    const ROOM: f32 = 0.25;
    let above = (y.abs() - STRAIGHT).max(0.);
    y.clamp(-STRAIGHT, STRAIGHT) + (ROOM * (1. - (-above / ROOM).exp())).copysign(y)
}

fn lit(is_on: bool) -> Hsla {
    if is_on {
        theme::accent()
    } else {
        theme::text_dim()
    }
}

fn dashes(points: &[Pos]) -> Option<Shape> {
    let mut line = gpui::PathBuilder::stroke(px(1.2)).dash_array(&[px(5.), px(4.)]);
    line.move_to(*points.first()?);
    points.iter().skip(1).for_each(|point| line.line_to(*point));
    Some((line.build().ok()?, theme::text().into()))
}
