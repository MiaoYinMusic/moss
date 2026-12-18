//! `--bench`: scrolls and zooms by itself, reports frame times, then quits.

pub(super) mod frame_stats;
#[cfg(feature = "offscreen")]
pub(super) mod offscreen;

use std::time::{Duration, Instant};

use crate::benchmark::frame_stats::{Frame, Percentiles, Summary};
use crate::timeline::viewport::{Extent, Viewport};

const PHASE: Duration = Duration::from_secs(5);
/// Launching, shader compilation and first layouts are not what is measured.
const WARM_UP: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Motion {
    WarmUp,
    Scroll,
    Zoom,
}

pub struct Bench {
    /// The time between two refreshes, if it is not up to the display.
    pace: Option<Duration>,
    motion: Motion,
    since: Option<Instant>,
    animated_at: Instant,
    frames: Vec<Frame>,
    results: Vec<(&'static str, Summary, usize)>,
    finished: bool,
}

impl Bench {
    pub fn new(pace: Option<Duration>) -> Self {
        Self {
            pace,
            motion: Motion::WarmUp,
            since: None,
            animated_at: Instant::now(),
            frames: Vec::new(),
            results: Vec::new(),
            finished: false,
        }
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Moves the viewport by as much as a steady hand would since last frame.
    pub fn animate(&mut self, viewport: &mut Viewport, extent: Extent) {
        let now = Instant::now();
        let since = *self.since.get_or_insert(now);
        let elapsed = (now - since).as_secs_f64();
        let step = (now - self.animated_at).as_secs_f64().min(0.05);
        self.animated_at = now;
        match self.motion {
            Motion::WarmUp => {}
            Motion::Scroll => {
                // Away from the start of the project and back.
                let speed = 3_000.0 * (elapsed * std::f64::consts::TAU / 5.0).sin();
                viewport.pan(-(speed * step) as f32, 0.0, extent);
            }
            Motion::Zoom => {
                // In and back out, over a range of about 20 times.
                let rate = 3.8 * (elapsed * std::f64::consts::TAU / 2.5).cos();
                viewport.zoom_at(extent.width * 0.5, (rate * step).exp(), extent);
            }
        }
    }

    /// `refresh` is the time between refreshes of the display, if known.
    pub fn record(&mut self, frame: Frame, refresh: Option<Duration>) {
        let length = match self.motion {
            Motion::WarmUp => WARM_UP,
            _ => PHASE,
        };
        self.frames.push(frame);
        if self.since.is_none_or(|since| since.elapsed() < length) {
            return;
        }
        let frames = std::mem::take(&mut self.frames);
        self.since = None;
        self.motion = match self.motion {
            Motion::WarmUp => Motion::Scroll,
            Motion::Scroll => {
                self.finish_phase("scroll", &frames, refresh);
                Motion::Zoom
            }
            Motion::Zoom => {
                self.finish_phase("zoom", &frames, refresh);
                self.finished = true;
                Motion::WarmUp
            }
        };
    }

    fn finish_phase(&mut self, name: &'static str, frames: &[Frame], refresh: Option<Duration>) {
        if let Some(summary) = Summary::of(frames.iter()) {
            let refresh = self
                .pace
                .or(refresh)
                .unwrap_or(Duration::from_secs_f64(summary.interval.p50 * 1e-3));
            // Half a refresh late means the display showed a frame twice.
            let late = frames
                .iter()
                .filter(|f| f.interval > refresh.mul_f64(1.5))
                .count();
            self.results.push((name, summary, late));
        }
    }

    pub fn report(&self) -> String {
        let row =
            |p: Percentiles| format!("{:6.2} {:6.2} {:6.2} {:6.2}", p.p50, p.p95, p.p99, p.max);
        let mut report = String::from(
            "motion  frames  late  quads/frame |  interval ms: p50 p95 p99 max  |  paint ms: p50 p95 p99 max\n",
        );
        for (name, s, late) in &self.results {
            report += &format!(
                "{name:6}  {:6}  {late:4}  {:11} |  {}  |  {}\n",
                s.frames,
                s.mean_quads,
                row(s.interval),
                row(s.paint),
            );
        }
        report
    }
}
