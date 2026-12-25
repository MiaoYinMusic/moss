//! The Gain tool. Only the release changes the project.

use std::collections::BTreeMap;

use gpui::{
    Bounds, Context, CursorStyle, MouseDownEvent, MouseMoveEvent, Pixels, Point, point, px, size,
};
use moss_project_model::{ClipId, MAX_CLIP_GAIN_DB, Ticks, Track, TrackId, TrackKind};

use super::paint::{LABEL_HEIGHT, Painter, clip_inset, clip_title_bottom};
use super::{DRAG_THRESHOLD, Gesture, Timeline, Tool};
use crate::project_window::workspace::Workspace;
use crate::widgets::theme;

#[derive(Clone, Debug)]
pub struct GainDrag {
    pub(super) id: ClipId,
    starts: Vec<(ClipId, f64)>,
    last: Pixels,
    rate: f64,
    travel: f64,
    remaining: f32,
    moved: bool,
    toggle: bool,
}

fn body_height(height: f32) -> f32 {
    height - clip_title_bottom(height) - clip_inset(height)
}

fn rate(height: f32) -> f64 {
    (60. / f64::from(body_height(height))).min(1.)
}

fn line_y(height: f32, db: f64) -> f32 {
    clip_title_bottom(height) + body_height(height) * (0.5 - db as f32 / 60.)
}

fn pressed_gain(start: f64, travel: f64, rate: f64) -> f64 {
    let mut db = start + travel;
    if start * db < 0. {
        let rest = 3. * rate;
        db = db.signum() * (db.abs() - rest).max(0.);
    }
    (db * 10.).round() / 10.
}

impl GainDrag {
    fn new(id: ClipId, starts: Vec<(ClipId, f64)>, last: Pixels, rate: f64, toggle: bool) -> Self {
        Self {
            id,
            starts,
            last,
            rate,
            travel: 0.,
            remaining: DRAG_THRESHOLD,
            moved: false,
            toggle,
        }
    }

    fn advance(&mut self, y: Pixels, fine: bool) {
        let dy = f32::from(self.last - y);
        self.last = y;
        let skip = self.remaining.min(dy.abs());
        self.remaining -= skip;
        if dy.abs() > skip {
            self.moved = true;
            let points = f64::from(dy - skip.copysign(dy));
            self.travel += points * self.rate * if fine { 0.1 } else { 1. };
        }
    }

    fn gains(&self) -> BTreeMap<ClipId, f64> {
        if !self.moved {
            return self.starts.iter().copied().collect();
        }
        let start = self.starts.iter().find(|(id, _)| *id == self.id).unwrap().1;
        let mut change = pressed_gain(start, self.travel, self.rate) - start;
        // Clamp the common change, keeping the travel beyond either limit.
        for &(_, db) in &self.starts {
            change = change.clamp(-MAX_CLIP_GAIN_DB - db, MAX_CLIP_GAIN_DB - db);
        }
        self.starts
            .iter()
            .map(|&(id, db)| {
                // Keep the extra precision of a gain set in the inspector.
                let gain = if change == 0. {
                    db
                } else {
                    ((db + change) * 1e9).round() / 1e9
                };
                (id, gain)
            })
            .collect()
    }
}

impl Timeline {
    pub(super) fn gain_cursor(&self, at: Point<Pixels>, cx: &Context<Self>) -> Option<CursorStyle> {
        if self.block_under(at, cx).is_some() {
            return Some(CursorStyle::OperationNotAllowed);
        }
        Some(if self.clip_under(at, cx)?.kind == TrackKind::Audio {
            CursorStyle::ResizeUpDown
        } else {
            CursorStyle::OperationNotAllowed
        })
    }

    pub(super) fn press_gain(
        &mut self,
        event: &MouseDownEvent,
        track: TrackId,
        clicked: &[ClipId],
        audio: bool,
        cx: &mut Context<Self>,
    ) {
        let toggle = self.select_for_drag(track, clicked, event.modifiers, cx);
        if !audio {
            if toggle {
                self.toggle_gain_selection(clicked, cx);
            }
            return;
        }
        let id = clicked[0];
        self.hover = Some((id, event.position));
        let w = self.document.read(cx);
        let targets = w.selected_regions().filter(|c| c.kind == TrackKind::Audio);
        if event.modifiers.alt {
            let gains = targets.map(|c| (c.id, 0.)).collect();
            self.document.update(cx, |w, cx| write_gains(w, gains, cx));
            return;
        }
        let starts = targets.map(|c| (c.id, c.gain_db)).collect();
        let rate = rate(self.viewport.track_height());
        self.gesture = Some(Gesture::Gain(GainDrag::new(
            id,
            starts,
            event.position.y,
            rate,
            toggle,
        )));
    }

    fn toggle_gain_selection(&mut self, clicked: &[ClipId], cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let remove = w.with_partners(clicked.iter().copied());
        let mut ids = w.selection().regions.clone();
        ids.retain(|id| !remove.contains(id));
        self.select(w.selection().track, ids, cx);
    }

    pub(super) fn move_gain(
        &mut self,
        mut drag: GainDrag,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) -> GainDrag {
        let m = event.modifiers;
        drag.advance(event.position.y, m.shift || m.control);
        let gains = drag.gains();
        self.document
            .update(cx, |w, _| w.session_mut().hold_region_gains(gains));
        drag
    }

    pub(super) fn release_gain(&mut self, drag: GainDrag, cx: &mut Context<Self>) {
        if !drag.moved && drag.toggle {
            self.toggle_gain_selection(&[drag.id], cx);
        }
        self.document.update(cx, |w, cx| {
            if drag.moved && w.project().clip(drag.id).is_some() {
                let gains = drag
                    .starts
                    .iter()
                    .filter_map(|&(id, _)| {
                        let clip = w.project().clip(id)?;
                        Some((id, w.session().region_gain(clip)))
                    })
                    .collect();
                write_gains(w, gains, cx);
            }
            w.session_mut().hold_region_gains(Default::default());
        });
    }

    pub(super) fn cancel_gain(&self, cx: &mut Context<Self>) {
        if matches!(self.gesture, Some(Gesture::Gain(_))) {
            self.document.update(cx, |w, _| {
                w.session_mut().hold_region_gains(Default::default())
            });
        }
    }
}

fn write_gains(w: &mut Workspace, mut gains: Vec<(ClipId, f64)>, cx: &mut Context<Workspace>) {
    gains.retain(|&(id, db)| w.project().clip(id).is_some_and(|c| c.gain_db != db));
    if gains.is_empty() {
        return;
    }
    w.edit(cx, |e| {
        e.group("Change Region Gain", |e| {
            for (id, db) in gains {
                e.set_clip_gain(&[id], db)?;
            }
            Ok(())
        })
    });
}

fn value(db: f64) -> String {
    match db.abs() < 0.05 {
        true => "0.0 dB".into(),
        false => format!("{db:+.1} dB"),
    }
}

impl Timeline {
    pub(super) fn paint_gains(&self, w: &Workspace, tracks: &[&Track], p: &mut Painter) {
        let (primary, targets) = match &self.gesture {
            Some(Gesture::Gain(d)) => (d.id, d.starts.as_slice()),
            None if self.tool == Tool::Gain => {
                let Some((id, _)) = self.hover else { return };
                (id, &[][..])
            }
            _ => return,
        };
        let lanes = self.areas.lanes;
        let from = self.viewport.tick_at(0.) as Ticks;
        let to = self.viewport.tick_at(lanes.size.width.into()).ceil() as Ticks;
        let x = |tick: Ticks| lanes.left() + px(self.viewport.x_of(tick as f64));
        let mut plates = Vec::new();
        let others = targets.iter().map(|t| t.0).filter(|&id| id != primary);
        for id in others.chain([primary]) {
            let Some(c) = w.project().clip(id) else {
                continue;
            };
            if c.kind != TrackKind::Audio || c.start >= to || c.repeats_until <= from {
                continue;
            }
            let Some(row) = tracks.iter().position(|track| track.id == c.track) else {
                continue;
            };
            let lane = self.lane_bounds(row);
            if !lane.intersects(&lanes) {
                continue;
            }
            let db = w.session().region_gain(c);
            let y = lane.top() + px(line_y(self.viewport.track_height(), db));
            let left = x(c.start).max(lanes.left());
            let right = x(c.repeats_until).min(lanes.right());
            for (height, color) in [(3.5, theme::window().opacity(0.75)), (1.5, theme::cycle())] {
                let at = point(left, y - px(height / 2.));
                p.rect(Bounds::new(at, size(right - left, px(height))), color);
            }
            let width = px(68.);
            if id != primary && right - left < width {
                continue;
            }
            let height = px(LABEL_HEIGHT + 4.);
            let top = (y - height / 2.)
                .max(lane.top())
                .min(lane.bottom() - height);
            let left = left.min(lanes.right() - width).max(lanes.left());
            plates.push((Bounds::new(point(left, top), size(width, height)), db));
        }
        // A neighbouring line can run under the plate of a very short region.
        for (plate, db) in plates {
            p.cover_labels(plate);
            p.rounded(plate, 4., theme::window().opacity(0.95));
            p.label(
                value(db),
                plate.origin + point(px(5.), px(2.)),
                plate.intersect(&lanes),
                theme::cycle(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_follows_the_body_on_high_tracks_and_slows_on_low_ones() {
        assert_eq!(rate(142.), 0.5);
        assert_eq!(rate(28.), 1.);
        assert_eq!(line_y(142., 6.), 67.);
        assert_eq!(line_y(28., -30.), 27.);
    }

    #[test]
    fn zero_has_a_rest_only_when_crossing_from_another_gain() {
        for sign in [-1., 1.] {
            let db = |points: f64| pressed_gain(-2. * sign, points * 0.5 * sign, 0.5);
            assert_eq!(db(2.), -sign);
            for points in 4..=7 {
                assert_eq!(db(points as f64), 0.);
            }
            assert_eq!(db(9.), sign);
            assert_eq!(pressed_gain(0., sign, 1.), sign);
        }
        assert_eq!(value(-3.5), "-3.5 dB");
        assert_eq!(value(-0.), "0.0 dB");
        assert_eq!(value(6.), "+6.0 dB");
    }

    #[test]
    fn fine_motion_only_changes_the_next_points() {
        let mut d = GainDrag::new(
            ClipId::from_raw(1),
            vec![(ClipId::from_raw(1), 0.)],
            px(30.),
            0.5,
            false,
        );
        d.advance(px(28.), false);
        assert_eq!(d.travel, 0.);
        d.advance(px(21.), false);
        assert_eq!(d.travel, 3.);
        for i in 1..=10 {
            d.advance(px(21. - i as f32), true);
        }
        assert_eq!(d.gains()[&d.id], 3.5);
        d.advance(px(13.), false);
        assert_eq!(d.gains()[&d.id], 2.5);
    }

    #[test]
    fn the_first_limit_stops_everyone_until_the_pointer_comes_back() {
        let a = ClipId::from_raw(1);
        let b = ClipId::from_raw(2);
        let mut d = GainDrag::new(b, vec![(a, 29.), (b, 4.)], px(20.), 1., false);
        for (y, first, second) in [
            (10., 30., 5.),
            (16., 30., 5.),
            (17., 29., 4.),
            (18., 28., 3.),
            (60., -5., -30.),
        ] {
            d.advance(px(y), false);
            assert_eq!(d.gains(), BTreeMap::from([(a, first), (b, second)]));
        }
        let mut d = GainDrag::new(b, vec![(a, -3.27), (b, 4.7)], px(10.), 1., false);
        d.advance(px(5.7), false);
        assert_eq!(d.gains(), BTreeMap::from([(a, -1.97), (b, 6.)]));
    }
}
