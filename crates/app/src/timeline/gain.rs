//! The Gain tool. Only the release changes the project, or that the song is closed.

use std::collections::BTreeMap;

use gpui::{Bounds, Context, MouseDownEvent, MouseMoveEvent, Pixels, point, px, size};
use moss_project_model::{ClipId, MAX_CLIP_GAIN_DB, Ticks, Track, TrackId, TrackKind};

use super::paint::{LABEL_HEIGHT, Painter, clip_inset, clip_title_bottom};
use super::{DRAG_THRESHOLD, Gesture, Timeline, Tool};
use crate::mixer::channel_strip::db_text;
use crate::project_window::workspace::Workspace;
use crate::widgets::theme;

#[derive(Clone, Debug)]
pub struct GainDrag {
    /// The pressed region.
    pub(super) id: ClipId,
    /// All that change, with their gains before.
    pub(super) starts: Vec<(ClipId, f64)>,
    last: Pixels,
    /// In dB for each point.
    rate: f64,
    /// Where the pointer has brought the pressed region, neither rounded nor limited.
    db: f64,
    /// While the gain does not move: points from the middle of that place.
    stopped: Option<f32>,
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

impl GainDrag {
    fn start(&self) -> f64 {
        let start = self.starts.iter().find(|(id, _)| *id == self.id);
        start.map_or(0., |s| s.1)
    }

    /// The gain before and 0 dB hold the pointer for some points, the same on each way.
    fn advance(&mut self, y: Pixels, fine: bool) {
        let way = f32::from(self.last - y);
        self.last = y;
        let rate = self.rate * if fine { 0.1 } else { 1. };
        let start = self.start();
        let half = |stop| DRAG_THRESHOLD / if stop == start { 1. } else { 2. };
        let mut points = way;
        loop {
            if let Some(from) = self.stopped {
                let at = from + points;
                if at.abs() <= half(self.db) {
                    self.stopped = Some(at);
                    return;
                }
                points = at - half(self.db).copysign(at);
                self.stopped = None;
                self.moved = true;
            }
            let from = self.db;
            let to = from + f64::from(points) * rate;
            let stops = [start, 0.].into_iter();
            let passed = stops.filter(|&s| s != from && (s - from) * (s - to) <= 0.);
            let Some(stop) = passed.min_by(|a, b| (a - from).abs().total_cmp(&(b - from).abs()))
            else {
                self.db = to;
                return;
            };
            points -= ((stop - from) / rate) as f32;
            self.db = stop;
            self.stopped = Some(-half(stop).copysign(way));
        }
    }

    /// None before it has begun.
    pub(super) fn in_hand(&self) -> Vec<ClipId> {
        let starts = self.starts.iter().filter(|_| self.moved);
        starts.map(|&(id, _)| id).collect()
    }

    fn gains(&self) -> BTreeMap<ClipId, f64> {
        let start = self.start();
        let mut change = (self.db * 10.).round() / 10. - start;
        // From 4.02 dB, the first step up is 4.1 and not 4.0.
        if change * (self.db - start) <= 0. {
            change = 0.;
        }
        // All stop with the first at a limit. What the pointer went beyond comes back first.
        for &(_, db) in &self.starts {
            change = change.clamp(-MAX_CLIP_GAIN_DB - db, MAX_CLIP_GAIN_DB - db);
        }
        let changed = |db: f64| match change {
            0. => db,
            // Without noise such as 5.9999999999.
            _ => ((db + change) * 1e9).round() / 1e9,
        };
        let starts = self.starts.iter();
        starts.map(|&(id, db)| (id, changed(db))).collect()
    }
}

impl Timeline {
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
            return self.click_regions(clicked, toggle, cx);
        }
        let w = self.document.read(cx);
        let targets = w.selected_regions().filter(|c| c.kind == TrackKind::Audio);
        if event.modifiers.alt {
            let gains = targets.map(|c| (c.id, 0.)).collect();
            self.document.update(cx, |w, cx| write_gains(w, gains, cx));
            return;
        }
        let mut drag = GainDrag {
            id: clicked[0],
            starts: targets.map(|c| (c.id, c.gain_db)).collect(),
            last: event.position.y,
            rate: rate(self.viewport.track_height()),
            db: 0.,
            stopped: Some(0.),
            moved: false,
            toggle,
        };
        drag.db = drag.start();
        self.gesture = Some(Gesture::Gain(drag));
    }

    /// As with the Pointer: of a selection, a click leaves only this. With what adds to a selection,
    /// it takes this out.
    fn click_regions(&mut self, clicked: &[ClipId], toggle: bool, cx: &mut Context<Self>) {
        let before = &self.before_drag.regions;
        if !clicked.iter().all(|id| before.contains(id)) {
            // The press has selected it.
            return;
        }
        let w = self.document.read(cx);
        let mut ids = w.with_partners(clicked.iter().copied());
        if toggle {
            let mut rest = w.selection().regions.clone();
            rest.retain(|id| !ids.contains(id));
            ids = rest;
        }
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
        if drag.moved {
            self.document.update(cx, |w, _| {
                w.session_mut().hold_region_gains(drag.gains());
            });
        }
        drag
    }

    pub(super) fn release_gain(&mut self, drag: GainDrag, cx: &mut Context<Self>) {
        if drag.moved {
            self.document.update(cx, |w, cx| {
                write_gains(w, drag.gains(), cx);
                w.session_mut().hold_region_gains(Default::default());
            });
        } else {
            self.click_regions(&[drag.id], drag.toggle, cx);
        }
    }

    pub(super) fn cancel_gain(&self, cx: &mut Context<Self>) {
        if matches!(self.gesture, Some(Gesture::Gain(_))) {
            self.document.update(cx, |w, _| {
                w.session_mut().hold_region_gains(Default::default())
            });
        }
    }
}

fn write_gains(w: &mut Workspace, mut gains: BTreeMap<ClipId, f64>, cx: &mut Context<Workspace>) {
    gains.retain(|&id, db| w.project().clip(id).is_some_and(|c| c.gain_db != *db));
    if !gains.is_empty() {
        w.edit(cx, |e| e.set_clip_gains(&gains));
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
            let width = px(58.);
            if id != primary && right - left < width {
                continue;
            }
            let height = px(LABEL_HEIGHT + 4.);
            let name = lane.top() + px(clip_title_bottom(self.viewport.track_height()));
            let top = (y - height / 2.)
                .max(name.max(lanes.top()))
                .min(lane.bottom().min(lanes.bottom()) - height);
            let left = left.min(lanes.right() - width).max(lanes.left());
            plates.push((Bounds::new(point(left, top), size(width, height)), db));
        }
        // A neighbouring line can run under the plate of a very short region.
        for (plate, db) in plates {
            p.cover_labels(plate);
            p.rounded(plate, 4., theme::window().opacity(0.95));
            p.label(
                format!("{} dB", db_text(db as f32)),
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

    /// A drag that began at 0 points, with these gains. The first region is pressed.
    fn drag(rate: f64, gains: &[f64]) -> GainDrag {
        let ids = (1..).map(ClipId::from_raw);
        GainDrag {
            id: ClipId::from_raw(1),
            starts: ids.zip(gains.iter().copied()).collect(),
            last: px(0.),
            rate,
            db: gains[0],
            stopped: Some(0.),
            moved: false,
            toggle: false,
        }
    }

    fn up(d: &mut GainDrag, points: f32, fine: bool) -> Vec<f64> {
        d.advance(px(-points), fine);
        d.gains().into_values().collect()
    }

    #[test]
    fn zero_has_a_rest_of_three_points_only_when_it_is_passed() {
        for sign in [-1_f32, 1.] {
            for fine in [false, true] {
                let step = if fine { 0.1 } else { 1. } * f64::from(sign);
                let mut d = drag(1., &[-2. * step]);
                let mut db = |points: f32| up(&mut d, points * sign, fine)[0];
                assert_eq!(db(4.), -step);
                for points in [6., 8.] {
                    assert_eq!(db(points), 0.);
                }
                assert_eq!(db(9.), step);
                assert_eq!(db(10.), 2. * step);
            }
        }
        assert_eq!(up(&mut drag(1., &[0.]), 4., false), [1.]);
    }

    #[test]
    fn only_leaving_the_threshold_begins_a_drag_and_fine_motion_does_not_jump() {
        let mut d = drag(0.5, &[0.]);
        for points in [2., 0., -3., 3.] {
            up(&mut d, points, false);
            assert!(!d.moved);
        }
        assert_eq!(up(&mut d, 9., false), [3.]);
        for points in 10..=19 {
            up(&mut d, points as f32, true);
        }
        assert_eq!(d.gains().into_values().next(), Some(3.5));
        assert_eq!(up(&mut d, 17., false), [2.5]);
    }

    #[test]
    fn the_first_limit_stops_everyone_until_the_pointer_comes_back() {
        let mut d = drag(1., &[4., 29.]);
        for (points, gains) in [
            (10., [5., 30.]),
            (4., [5., 30.]),
            (3., [4., 29.]),
            (-4., [3., 28.]),
            (-43., [-30., -5.]),
        ] {
            assert_eq!(up(&mut d, points, false), gains);
        }
        assert_eq!(up(&mut drag(1., &[4.7, -3.27]), 4.3, false), [6., -1.97]);
    }

    #[test]
    fn a_gain_between_two_steps_never_goes_the_other_way() {
        let mut d = drag(0.1, &[4.02]);
        assert_eq!(up(&mut d, 3.1, false), [4.02]);
        assert_eq!(up(&mut d, 4., false), [4.1]);
        assert_eq!(up(&mut d, 2.5, false), [4.02]);
        assert_eq!(up(&mut d, -3.5, false), [4.]);
    }

    #[test]
    fn the_same_place_gives_the_same_gain_on_each_way() {
        for start in [12., 2., 0., -5.] {
            let mut d = drag(0.5, &[start]);
            let mut at = |points: i32| up(&mut d, points as f32, false)[0];
            let there: Vec<_> = (0..50).map(&mut at).collect();
            assert_eq!(there[..5], [0., 0., 0., 0., 0.5].map(|db| start + db));
            let back: Vec<_> = (0..50).rev().map(&mut at).collect();
            assert!(there.iter().eq(back.iter().rev()));
            // Also in one leap, over the gain before and over 0 dB.
            let below = at(-40);
            for points in [0, 25, 0, -40, 25, -40, 0] {
                let db = match points {
                    -40 => below,
                    points => there[points as usize],
                };
                assert_eq!(at(points), db, "{start} dB, {points} points");
            }
        }
    }
}
