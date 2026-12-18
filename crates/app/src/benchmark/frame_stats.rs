//! Summarize timeline frame durations.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub struct Frame {
    /// Time since the previous frame started.
    pub interval: Duration,
    /// CPU time spent painting the timeline.
    pub paint: Duration,
    pub quads: usize,
}

/// Measures the frames of the timeline.
#[derive(Default)]
pub struct FrameClock {
    previous: Option<Instant>,
}

impl FrameClock {
    /// The frame whose painting started at `started` and has just ended. The very
    /// first one has no interval and is not returned.
    pub fn finish(&mut self, started: Instant, quads: usize) -> Option<Frame> {
        Some(Frame {
            interval: started.duration_since(self.previous.replace(started)?),
            paint: started.elapsed(),
            quads,
        })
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
}
