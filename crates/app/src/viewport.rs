//! Pure geometry of the timeline: which part of the project is on screen.

use loindaw_model::{TICKS_PER_BAR, TICKS_PER_BEAT, Ticks};

pub const TRACK_HEIGHT: f32 = 84.0;

/// Zoom limits, in ticks per logical pixel.
const MIN_TICKS_PER_PX: f64 = 1.0;
const MAX_TICKS_PER_PX: f64 = 960.0;

/// Maps ticks and tracks to pixels relative to the top-left of the lanes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    ticks_per_px: f64,
    /// Project time at the left edge.
    left: f64,
    /// Pixels scrolled off the top.
    top: f32,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            ticks_per_px: 32.0,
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
}

impl Viewport {
    pub fn ticks_per_px(&self) -> f64 {
        self.ticks_per_px
    }

    pub fn x_of(&self, tick: f64) -> f32 {
        ((tick - self.left) / self.ticks_per_px) as f32
    }

    pub fn tick_at(&self, x: f32) -> f64 {
        self.left + f64::from(x) * self.ticks_per_px
    }

    pub fn y_of_track(&self, index: usize) -> f32 {
        index as f32 * TRACK_HEIGHT - self.top
    }

    /// The lane under `y`. May be past the last track.
    pub fn track_at(&self, y: f32) -> Option<usize> {
        let y = y + self.top;
        (y >= 0.0).then(|| (y / TRACK_HEIGHT) as usize)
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
        self.ticks_per_px = (self.ticks_per_px / factor).clamp(MIN_TICKS_PER_PX, MAX_TICKS_PER_PX);
        self.left = anchor - f64::from(x) * self.ticks_per_px;
        self.clamp(extent);
    }

    /// Turns the page during playback: when `tick` is off screen or close to
    /// the right edge, scrolls so that it appears near the left edge.
    pub fn follow(&mut self, tick: f64, extent: Extent) {
        let x = self.x_of(tick);
        if x < 0.0 || x > extent.width * 0.95 {
            self.left = tick - f64::from(extent.width) * 0.1 * self.ticks_per_px;
            self.clamp(extent);
        }
    }

    pub fn clamp(&mut self, extent: Extent) {
        // Allow scrolling until the project's end reaches mid-screen.
        let half_screen = f64::from(extent.width) * 0.5 * self.ticks_per_px;
        let max_left = (extent.end as f64 - half_screen).max(0.0);
        self.left = self.left.clamp(0.0, max_left);
        let max_top = (extent.tracks as f32 * TRACK_HEIGHT - extent.height).max(0.0);
        self.top = self.top.clamp(0.0, max_top);
    }

    /// Spacing of grid lines and of labelled lines, in ticks. Lines stay at
    /// least `min_px` apart at any zoom.
    pub fn grid(&self, min_px: f64) -> Grid {
        let wanted = min_px * self.ticks_per_px;
        let mut line = TICKS_PER_BEAT / 4;
        while (line as f64) < wanted {
            // Quarter beat, half beat, beat, 2 beats, bar, 2 bars, 4 bars...
            line *= 2;
        }
        let mut label = line.max(TICKS_PER_BAR);
        while (label as f64) < 64.0 * self.ticks_per_px {
            label *= 2;
        }
        Grid { line, label }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub line: Ticks,
    /// Always a whole number of bars.
    pub label: Ticks,
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXTENT: Extent = Extent {
        width: 1_000.0,
        height: 400.0,
        end: 1_000 * TICKS_PER_BAR,
        tracks: 8,
    };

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
    fn grid_lines_never_crowd() {
        let mut v = Viewport::default();
        v.zoom_at(0.0, 1e-9, EXTENT);
        for _ in 0..200 {
            let grid = v.grid(10.0);
            assert!(grid.line as f64 / v.ticks_per_px() >= 10.0);
            assert_eq!(grid.label % grid.line, 0);
            assert_eq!(grid.label % TICKS_PER_BAR, 0);
            v.zoom_at(0.0, 1.05, EXTENT);
        }
    }

    #[test]
    fn track_hit_testing_follows_vertical_scroll() {
        let mut v = Viewport::default();
        assert_eq!(v.track_at(TRACK_HEIGHT * 1.5), Some(1));
        assert_eq!(v.track_at(-1.0), None);
        v.pan(0.0, -TRACK_HEIGHT, EXTENT);
        assert_eq!(v.track_at(TRACK_HEIGHT * 1.5), Some(2));
    }
}
