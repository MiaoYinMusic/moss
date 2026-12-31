//! When to read a whole song again. That takes long, so not at each change. And when to try again
//! what has failed.

use std::time::{Duration, Instant};

pub(super) struct Pace {
    /// The first and the last change since then.
    changed: Option<[Instant; 2]>,
    /// So long after the last change.
    pub quiet: Duration,
    /// At the latest so long after the first one. In a busy song it is never quiet.
    pub latest: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self::new(Duration::from_secs(30))
    }
}

impl Pace {
    pub fn new(latest: Duration) -> Self {
        Self {
            changed: None,
            quiet: Duration::from_secs(2),
            latest,
        }
    }

    pub fn changed(&mut self) {
        let now = Instant::now();
        self.changed = Some([self.changed.map_or(now, |[first, _]| first), now]);
    }

    /// Nothing has changed since it was read, or is about to be.
    pub fn is_done(&self) -> bool {
        self.changed.is_none()
    }

    pub fn is_due(&self) -> bool {
        self.changed.is_some_and(|[first, last]| {
            last.elapsed() >= self.quiet || first.elapsed() >= self.latest
        })
    }

    pub fn done(&mut self) {
        self.changed = None;
    }
}

/// It has failed. The longer that goes on, the longer the pauses.
#[derive(Clone, Copy)]
pub(super) struct Retry {
    pub at: Instant,
    pub delay: Duration,
}

impl Retry {
    pub fn after(previous: Option<&Self>) -> Self {
        Self::after_with_limits(previous, Duration::from_secs(2), Duration::from_secs(60))
    }

    pub fn after_with_limits(previous: Option<&Self>, first: Duration, longest: Duration) -> Self {
        let delay = previous.map_or(first, |retry| (retry.delay * 2).min(longest));
        Self {
            at: Instant::now() + delay,
            delay,
        }
    }
}
