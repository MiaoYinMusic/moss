//! Pure geometry of the timeline: which part of the project is on screen.

use std::ops::Range;

use moss_project_model::{TICKS_PER_SHOWN_TICK, Ticks};
use serde::{Deserialize, Serialize};

/// Zoom limits, in ticks per logical pixel.
const TICKS_PER_PX: Range<f64> = TICK..3_840.0 * TICK;
/// Zooming counts in the ticks that people see.
const TICK: f64 = TICKS_PER_SHOWN_TICK as f64;
const TRACK_HEIGHT: Range<f32> = 28.0..400.0;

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

    /// Zooms and scrolls until `time` and `rows` fill the view.
    /// `between` is what lies between the tracks above the first and the last of them.
    pub fn fit(
        &mut self,
        time: Range<Ticks>,
        rows: Range<usize>,
        between: Range<f32>,
        extent: Extent,
    ) {
        const MARGIN: f64 = 0.02;
        let width = f64::from(extent.width);
        let length = (time.end - time.start) as f64;
        let wanted = length / (width * (1.0 - 2.0 * MARGIN));
        self.ticks_per_px = wanted.clamp(TICKS_PER_PX.start, TICKS_PER_PX.end);
        self.left = time.start as f64 - width * MARGIN * self.ticks_per_px;
        let height = extent.height - (between.end - between.start);
        self.track_height =
            (height / rows.len().max(1) as f32).clamp(TRACK_HEIGHT.start, TRACK_HEIGHT.end);
        self.top = rows.start as f32 * self.track_height + between.start;
        self.clamp(extent);
    }

    /// How far it is zoomed in, from 0 to 1.
    pub fn zoom_levels(&self) -> ZoomLevels {
        let Range { start, end } = TICKS_PER_PX;
        let horizontal = 1.0 - (self.ticks_per_px / start).ln() / (end / start).ln();
        let Range { start, end } = TRACK_HEIGHT;
        ZoomLevels {
            horizontal: horizontal as f32,
            vertical: (self.track_height / start).ln() / (end / start).ln(),
        }
    }

    /// The factors for [`zoom_at`](Self::zoom_at) and
    /// [`zoom_tracks_at`](Self::zoom_tracks_at) that lead to `levels`.
    pub fn factors_to(&self, levels: ZoomLevels) -> (f64, f32) {
        let now = self.zoom_levels();
        let range = (TICKS_PER_PX.end / TICKS_PER_PX.start).ln();
        let horizontal = f64::from(levels.horizontal - now.horizontal) * range;
        let range = (TRACK_HEIGHT.end / TRACK_HEIGHT.start).ln();
        let vertical = (levels.vertical - now.vertical) * range;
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
    fn zoom_sliders_reach_where_they_are_dragged() {
        let mut v = Viewport::default();
        for level in [0.0, 0.3, 1.0] {
            let wanted = ZoomLevels {
                horizontal: level,
                vertical: 1.0 - level,
            };
            let (horizontal, vertical) = v.factors_to(wanted);
            v.zoom_at(0.0, horizontal, EXTENT);
            v.zoom_tracks_at(0.0, vertical, EXTENT);
            let reached = v.zoom_levels();
            assert!((reached.horizontal - wanted.horizontal).abs() < 1e-3);
            assert!((reached.vertical - wanted.vertical).abs() < 1e-3);
        }
    }
}
