//! Pure geometry of the timeline: which part of the project is on screen.

use std::ops::Range;

use moss_project_model::{TICKS_PER_SHOWN_TICK, Ticks};
use serde::{Deserialize, Serialize};

use crate::timeline::DRAG_THRESHOLD;

/// Zoom limits, in ticks per logical pixel.
const TICKS_PER_PX: Range<f64> = TICK..3_840.0 * TICK;
/// Zooming counts in the ticks that people see.
const TICK: f64 = TICKS_PER_SHOWN_TICK as f64;
pub const TRACK_HEIGHT: Range<f32> = 28.0..400.0;

/// Maps ticks and tracks to pixels relative to the top-left of the lanes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Viewport {
    ticks_per_px: f64,
    track_height: f32,
    /// Project time at the left edge.
    left: f64,
    /// Pixels scrolled off the top.
    top: f32,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            ticks_per_px: 32.0 * TICK,
            track_height: 84.0,
            left: 0.0,
            top: 0.0,
        }
    }
}

/// What the viewport may scroll over.
#[derive(Clone, Copy, Debug)]
pub struct Extent {
    pub width: f32,
    pub height: f32,
    /// The last point of interest in the project.
    pub end: Ticks,
    pub tracks: usize,
    /// What lies between the tracks and does not grow with them.
    pub between: f32,
}

impl Viewport {
    pub fn ticks_per_px(&self) -> f64 {
        self.ticks_per_px
    }

    pub fn track_height(&self) -> f32 {
        self.track_height
    }

    /// Whether the rows are as high and as far scrolled as in `other`.
    pub fn has_rows_of(&self, other: Self) -> bool {
        self.track_height == other.track_height && self.top == other.top
    }

    /// Rows that still are as in `was` become as in `now`. Returns whether they were.
    pub fn rows_go_along(&mut self, was: Self, now: Self) -> bool {
        let is_same = self.has_rows_of(was);
        if is_same {
            self.track_height = now.track_height;
            self.top = now.top;
        }
        is_same
    }

    /// The time that still is as in `was` becomes as in `now`.
    pub fn time_goes_along(&mut self, was: Self, now: Self) {
        if self.ticks_per_px == was.ticks_per_px && self.left == was.left {
            self.ticks_per_px = now.ticks_per_px;
            self.left = now.left;
        }
    }

    pub fn x_of(&self, tick: f64) -> f32 {
        ((tick - self.left) / self.ticks_per_px) as f32
    }

    pub fn tick_at(&self, x: f32) -> f64 {
        self.left + f64::from(x) * self.ticks_per_px
    }

    pub fn y_of_track(&self, index: usize) -> f32 {
        index as f32 * self.track_height - self.top
    }

    /// The lane under `y`. May be past the last track.
    pub fn track_at(&self, y: f32) -> Option<usize> {
        let y = y + self.top;
        (y >= 0.0).then(|| (y / self.track_height) as usize)
    }

    /// Scrolls so that content follows the fingers: positive `dx` reveals
    /// earlier time, positive `dy` reveals earlier tracks.
    pub fn pan(&mut self, dx: f32, dy: f32, extent: Extent) {
        self.left -= f64::from(dx) * self.ticks_per_px;
        self.top -= dy;
        self.clamp(extent);
    }

    /// Magnifies by `factor`, keeping the time under `x` in place unless that
    /// would scroll past the start or end of the project.
    pub fn zoom_at(&mut self, x: f32, factor: f64, extent: Extent) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let anchor = self.tick_at(x);
        self.ticks_per_px =
            (self.ticks_per_px / factor).clamp(TICKS_PER_PX.start, TICKS_PER_PX.end);
        self.left = anchor - f64::from(x) * self.ticks_per_px;
        self.clamp(extent);
    }

    /// As [`zoom_at`](Self::zoom_at), for a wheel or a drag that went down by `way`
    /// pixels. A way up is negative and makes everything smaller.
    pub fn zoom_by_way(&mut self, x: f32, way: f32, extent: Extent) {
        self.zoom_at(x, (f64::from(way) * 0.01).exp(), extent);
    }

    /// The view while one drags in the ruler: `self` is the one at the press at `x`, and the
    /// pointer is `way` pixels below that. The way back leads to `self`, also from a limit.
    pub fn zoomed_by_drag(mut self, x: f32, way: f32, extent: Extent) -> Self {
        if way.abs() > DRAG_THRESHOLD {
            self.zoom_by_way(x, way, extent);
        }
        self
    }

    /// Makes tracks higher by `factor`, keeping what is at `y` in place unless
    /// that would scroll past the first or last track.
    pub fn zoom_tracks_at(&mut self, y: f32, factor: f32, extent: Extent) {
        self.zoom_rows_at(y, factor, extent, TRACK_HEIGHT);
    }

    /// Piano keys use the same geometry but can be much shorter than tracks.
    pub fn zoom_rows_at(&mut self, y: f32, factor: f32, extent: Extent, heights: Range<f32>) {
        let anchor = (y + self.top) / self.track_height;
        self.track_height = (self.track_height * factor).clamp(heights.start, heights.end);
        self.top = anchor * self.track_height - y;
        self.clamp(extent);
    }

    /// Zooms and scrolls until `time` and the tracks in `rows` fill the view, see
    /// [`fit_rows`](Self::fit_rows).
    pub fn fit(
        &mut self,
        time: Range<Ticks>,
        rows: Range<usize>,
        between: Range<f32>,
        extent: Extent,
    ) {
        self.fit_time(time, extent);
        self.fit_rows(rows, between, extent, TRACK_HEIGHT);
    }

    pub fn fit_time(&mut self, time: Range<Ticks>, extent: Extent) {
        const MARGIN: f64 = 0.02;
        let width = f64::from(extent.width);
        let length = (time.end - time.start) as f64;
        let wanted = length / (width * (1.0 - 2.0 * MARGIN));
        self.ticks_per_px = wanted.clamp(TICKS_PER_PX.start, TICKS_PER_PX.end);
        self.left = time.start as f64 - width * MARGIN * self.ticks_per_px;
        self.clamp(extent);
    }

    /// `between` is how much of the lanes between the tracks is above the start and above the
    /// end of what is wanted. Without any row, only lanes come into view, and the heights stay.
    pub fn fit_rows(
        &mut self,
        rows: Range<usize>,
        between: Range<f32>,
        extent: Extent,
        heights: Range<f32>,
    ) {
        if !rows.is_empty() {
            let height = extent.height - (between.end - between.start);
            self.track_height = (height / rows.len() as f32).clamp(heights.start, heights.end);
        }
        self.top = rows.start as f32 * self.track_height + between.start;
        self.clamp(extent);
    }

    /// How far it is zoomed in, from 0 to 1.
    pub fn zoom_levels(&self, heights: Range<f32>) -> ZoomLevels {
        let Range { start, end } = TICKS_PER_PX;
        let horizontal = 1.0 - (self.ticks_per_px / start).ln() / (end / start).ln();
        let Range { start, end } = heights;
        ZoomLevels {
            horizontal: horizontal as f32,
            // Very high lanes leave a single height.
            vertical: if end > start {
                (self.track_height / start).ln() / (end / start).ln()
            } else {
                1.0
            },
        }
    }

    /// The factors for [`zoom_at`](Self::zoom_at) and
    /// [`zoom_rows_at`](Self::zoom_rows_at) that lead to `levels`.
    pub fn factors_to(&self, levels: ZoomLevels, heights: Range<f32>) -> (f64, f32) {
        let row_range = (heights.end / heights.start).ln();
        let now = self.zoom_levels(heights);
        let range = (TICKS_PER_PX.end / TICKS_PER_PX.start).ln();
        let horizontal = f64::from(levels.horizontal - now.horizontal) * range;
        let vertical = (levels.vertical - now.vertical) * row_range;
        (horizontal.exp(), vertical.exp())
    }

    pub fn turns_at(&self, tick: f64, extent: Extent) -> bool {
        let x = self.x_of(tick);
        x < 0.0 || x > extent.width * 0.95
    }

    /// Turns the page during playback: when `tick` is off screen or close to
    /// the right edge, scrolls so that it appears near the left edge.
    pub fn follow(&mut self, tick: f64, extent: Extent) {
        if self.turns_at(tick, extent) {
            self.left = tick - f64::from(extent.width) * 0.1 * self.ticks_per_px;
            self.clamp(extent);
        }
    }

    pub fn clamp(&mut self, extent: Extent) {
        // Allow scrolling until the project's end reaches mid-screen.
        let half_screen = f64::from(extent.width) * 0.5 * self.ticks_per_px;
        let max_left = (extent.end as f64 - half_screen).max(0.0);
        self.left = self.left.clamp(0.0, max_left);
        let height = extent.tracks as f32 * self.track_height + extent.between;
        let max_top = (height - extent.height).max(0.0);
        self.top = self.top.clamp(0.0, max_top);
    }
}

/// The views before each zoom to something, the last one at the end. They are not saved.
#[derive(Debug, Default)]
pub struct FormerViews(Vec<Viewport>);

impl FormerViews {
    /// For a change that they all go along with, such as another size of the view.
    pub fn for_each(&mut self, update: impl FnMut(&mut Viewport)) {
        self.0.iter_mut().for_each(update);
    }

    /// Call it after a zoom from `before` to `now`. Returns whether that changed the view.
    pub fn keep(&mut self, before: Viewport, now: Viewport) -> bool {
        let has_changed = before != now;
        if has_changed {
            self.0.push(before);
        }
        has_changed
    }

    /// Goes one step back, however the view has changed since. Returns false if there is
    /// no other view to go to.
    pub fn go_back(&mut self, view: &mut Viewport, extent: Extent) -> bool {
        while let Some(mut former) = self.0.pop() {
            former.clamp(extent);
            if former != *view {
                *view = former;
                return true;
            }
        }
        false
    }
}

/// Positions of the zoom sliders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ZoomLevels {
    pub horizontal: f32,
    pub vertical: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXTENT: Extent = Extent {
        width: 1_000.0,
        height: 400.0,
        end: 3_840_000 * TICKS_PER_SHOWN_TICK,
        tracks: 8,
        between: 0.0,
    };

    #[test]
    fn catch_brings_the_playhead_back_after_a_loop_wrap() {
        let mut view = Viewport::default();
        view.pan(-2_000.0, 0.0, EXTENT);
        let loop_start = 17_000.0 * TICK;
        assert!(view.x_of(loop_start) < 0.0);
        view.follow(loop_start, EXTENT);
        assert!((0.0..EXTENT.width).contains(&view.x_of(loop_start)));
    }

    #[test]
    fn zoom_keeps_the_time_under_the_cursor_in_place() {
        let mut v = Viewport::default();
        v.pan(-5_000.0, 0.0, EXTENT);
        for factor in [1.01, 1.5, 0.7, 0.98, 1.3] {
            let before = v.tick_at(333.0);
            v.zoom_at(333.0, factor, EXTENT);
            assert!((v.tick_at(333.0) - before).abs() < 1e-6);
        }
    }

    #[test]
    fn a_way_down_zooms_in_and_the_same_way_up_brings_the_view_back() {
        let mut v = Viewport::default();
        v.pan(-5_000.0, 0.0, EXTENT);
        let (before, anchor) = (v, v.tick_at(333.0));
        v.zoom_by_way(333.0, 70.0, EXTENT);
        assert!((1.9..2.1).contains(&(before.ticks_per_px() / v.ticks_per_px())));
        assert!((v.tick_at(333.0) - anchor).abs() < 1e-6);
        v.zoom_by_way(333.0, -70.0, EXTENT);
        assert!((v.ticks_per_px() - before.ticks_per_px()).abs() < 1e-6);
        assert!((v.tick_at(0.0) - before.tick_at(0.0)).abs() < 1e-3);
        for (way, limit) in [(1e3, TICKS_PER_PX.start), (-1e3, TICKS_PER_PX.end)] {
            v.zoom_by_way(333.0, way, EXTENT);
            assert_eq!(v.ticks_per_px(), limit);
        }
    }

    #[test]
    fn x_and_tick_are_inverse() {
        let mut v = Viewport::default();
        v.pan(-777.0, 0.0, EXTENT);
        for x in [0.0, 1.0, 500.5, 999.0] {
            assert!((v.x_of(v.tick_at(x)) - x).abs() < 1e-3);
        }
    }

    #[test]
    fn scrolling_stays_in_bounds() {
        let mut v = Viewport::default();
        v.pan(1e6, 1e6, EXTENT);
        assert_eq!((v.tick_at(0.0), v.y_of_track(0)), (0.0, 0.0));
        v.pan(0.0, -1e6, EXTENT);
        assert_eq!(v.y_of_track(EXTENT.tracks), EXTENT.height);
        v.pan(-1e9, 0.0, EXTENT);
        assert!(v.x_of(EXTENT.end as f64) > 0.0);
    }

    #[test]
    fn track_hit_testing_follows_vertical_scroll() {
        let mut v = Viewport::default();
        let height = v.track_height();
        assert_eq!(v.track_at(height * 1.5), Some(1));
        assert_eq!(v.track_at(-1.0), None);
        v.pan(0.0, -height, EXTENT);
        assert_eq!(v.track_at(height * 1.5), Some(2));
    }

    #[test]
    fn vertical_zoom_keeps_the_track_under_the_cursor_in_place() {
        let mut v = Viewport::default();
        v.pan(0.0, -100.0, EXTENT);
        let row_at = |v: &Viewport| (200.0 - v.y_of_track(0)) / v.track_height();
        let before = row_at(&v);
        v.zoom_tracks_at(200.0, 1.25, EXTENT);
        assert!((row_at(&v) - before).abs() < 1e-3);
        v.zoom_tracks_at(200.0, 1e9, EXTENT);
        assert_eq!(v.track_height(), TRACK_HEIGHT.end);
    }

    #[test]
    fn fitting_shows_all_of_it_and_little_else() {
        let mut v = Viewport::default();
        let (start, end) = (40_000 * TICKS_PER_SHOWN_TICK, 60_000 * TICKS_PER_SHOWN_TICK);
        v.fit(start..end, 3..5, 0.0..0.0, EXTENT);
        assert!((0.0..40.0).contains(&v.x_of(start as f64)));
        assert!((960.0..=1_000.0).contains(&v.x_of(end as f64)));
        assert_eq!((v.y_of_track(3), v.y_of_track(5)), (0.0, 400.0));
        // The end of the project is still somewhere else, so this must not
        // move when the view is clamped again.
        let fitted = v;
        v.clamp(EXTENT);
        assert_eq!(v, fitted);
    }

    #[test]
    fn what_lies_below_a_track_comes_into_view_without_new_heights() {
        let mut v = Viewport::default();
        let (height, scale) = (v.track_height(), v.ticks_per_px());
        let extent = Extent {
            between: 900.0,
            ..EXTENT
        };
        v.fit_rows(3..3, 300.0..420.0, extent, TRACK_HEIGHT);
        assert_eq!((v.track_height(), v.ticks_per_px()), (height, scale));
        assert_eq!(v.y_of_track(3), -300.0);
        // Rows that would be higher than they may be begin at the top.
        let extent = Extent {
            tracks: 80,
            ..EXTENT
        };
        v.fit_rows(3..5, 0.0..0.0, extent, 1.0..36.0);
        assert_eq!((v.track_height(), v.y_of_track(3)), (36.0, 0.0));
    }

    #[test]
    fn former_views_come_back_one_by_one() {
        let mut views = FormerViews::default();
        let all = Viewport::default();
        let mut v = all;
        v.fit(0..3_840 * TICKS_PER_SHOWN_TICK, 2..4, 0.0..0.0, EXTENT);
        assert!(views.keep(all, v));
        let phrase = v;
        v.fit(0..960 * TICKS_PER_SHOWN_TICK, 2..3, 0.0..0.0, EXTENT);
        assert!(views.keep(phrase, v));
        // A zoom that changed nothing is no step.
        assert!(!views.keep(v, v));
        v.pan(-300.0, 0.0, EXTENT);
        for wanted in [phrase, all] {
            assert!(views.go_back(&mut v, EXTENT));
            assert_eq!(v, wanted);
        }
        assert!(!views.go_back(&mut v, EXTENT));
        assert_eq!(v, all);

        // By hand, somebody may have gone back already.
        views.keep(all, phrase);
        views.keep(phrase, v);
        let mut v = phrase;
        assert!(views.go_back(&mut v, EXTENT));
        assert_eq!(v, all);
    }

    #[test]
    fn a_former_view_ends_where_the_project_ends_now() {
        let mut views = FormerViews::default();
        let mut far = Viewport::default();
        far.pan(-1e9, -1e9, EXTENT);
        let mut v = Viewport::default();
        views.keep(far, v);
        let short = Extent {
            end: 0,
            tracks: 1,
            ..EXTENT
        };
        // There is nothing left of it, so this is the view of now.
        assert!(!views.go_back(&mut v, short));
        assert_eq!(v, Viewport::default());
    }

    #[test]
    fn zoom_sliders_reach_where_they_are_dragged() {
        let mut v = Viewport::default();
        for level in [0.0, 0.3, 1.0] {
            let wanted = ZoomLevels {
                horizontal: level,
                vertical: 1.0 - level,
            };
            let (horizontal, vertical) = v.factors_to(wanted, TRACK_HEIGHT);
            v.zoom_at(0.0, horizontal, EXTENT);
            v.zoom_tracks_at(0.0, vertical, EXTENT);
            let reached = v.zoom_levels(TRACK_HEIGHT);
            assert!((reached.horizontal - wanted.horizontal).abs() < 1e-3);
            assert!((reached.vertical - wanted.vertical).abs() < 1e-3);
        }
    }

    /// The lanes of the Piano Roll can be so high that all keys have the greatest height.
    #[test]
    fn a_single_height_has_a_level_and_stays() {
        let view = Viewport {
            track_height: 36.0,
            ..Viewport::default()
        };
        let mut levels = view.zoom_levels(36.0..36.0);
        assert_eq!(levels.vertical, 1.0);
        levels.vertical = 0.3;
        assert_eq!(view.factors_to(levels, 36.0..36.0).1, 1.0);
    }
}
