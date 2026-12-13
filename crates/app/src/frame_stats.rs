use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Frames kept for the on-screen statistics: two seconds at 120 Hz.
const WINDOW: usize = 240;

/// Fewer frames say nothing about the frame rate.
const MIN_FRAMES: usize = 30;

/// A longer gap means nothing needed drawing, not that a frame was late.
const IDLE: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug)]
pub struct Frame {
    /// Time since the previous frame started.
    pub interval: Duration,
    /// CPU time spent painting the timeline.
    pub paint: Duration,
    pub quads: usize,
}

#[derive(Default)]
pub struct FrameStats {
    previous: Option<Instant>,
    frames: VecDeque<Frame>,
}

impl FrameStats {
    /// Records a frame whose painting started at `started` and has just ended.
    /// Returns it unless it is the very first one.
    ///
    /// The first frame after an idle period does not enter the summary.
    pub fn record(&mut self, started: Instant, quads: usize) -> Option<Frame> {
        let frame = Frame {
            interval: started.duration_since(self.previous.replace(started)?),
            paint: started.elapsed(),
            quads,
        };
        if frame.interval <= IDLE {
            if self.frames.len() == WINDOW {
                self.frames.pop_front();
            }
            self.frames.push_back(frame);
        }
        Some(frame)
    }

    pub fn summary(&self) -> Option<Summary> {
        if self.frames.len() < MIN_FRAMES {
            return None;
        }
        Summary::of(self.frames.iter())
    }
}

/// Milliseconds at the given percentiles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Percentiles {
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Summary {
    pub frames: usize,
    pub interval: Percentiles,
    pub paint: Percentiles,
    pub mean_quads: usize,
}

impl Summary {
    pub fn of<'a>(frames: impl Iterator<Item = &'a Frame> + Clone) -> Option<Self> {
        let count = frames.clone().count();
        Some(Self {
            frames: count,
            interval: percentiles(frames.clone().map(|f| f.interval))?,
            paint: percentiles(frames.clone().map(|f| f.paint))?,
            mean_quads: frames.map(|f| f.quads).sum::<usize>() / count,
        })
    }

    pub fn fps(&self) -> f64 {
        1_000.0 / self.interval.p50
    }
}

pub fn percentiles(values: impl Iterator<Item = Duration>) -> Option<Percentiles> {
    let mut ms: Vec<f64> = values.map(|d| d.as_secs_f64() * 1e3).collect();
    ms.sort_by(f64::total_cmp);
    let last = ms.len().checked_sub(1)?;
    let at = |q: f64| ms[(last as f64 * q).round() as usize];
    Some(Percentiles {
        p50: at(0.5),
        p95: at(0.95),
        p99: at(0.99),
        max: ms[last],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_of_a_known_distribution() {
        let p = percentiles((0..=100).rev().map(Duration::from_millis)).unwrap();
        assert_eq!((p.p50, p.p95, p.p99, p.max), (50.0, 95.0, 99.0, 100.0));
        assert_eq!(percentiles(std::iter::empty()), None);
    }

    #[test]
    fn idle_gaps_are_not_frames() {
        let mut stats = FrameStats::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        for ms in [0, 8, 900, 908] {
            stats.record(at(ms), 1);
        }
        let intervals: Vec<_> = stats.frames.iter().map(|f| f.interval).collect();
        assert_eq!(intervals, [Duration::from_millis(8); 2]);
    }
}
