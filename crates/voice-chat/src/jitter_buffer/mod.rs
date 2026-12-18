//! Steady sound from an unsteady line: which frame is heard now.
//!
//! The number of a frame says when it was spoken. How much later it arrives
//! than the fastest frames is its delay. Sound is played late enough for most
//! of them, and no later.

use std::collections::{BTreeMap, VecDeque};
use std::time::Instant;

// All times are in milliseconds.
const FRAME_MS: f64 = 20.;
/// The wait before anything is known about the line.
const START: f64 = 60.;
const SHORTEST: f64 = 40.;
const LONGEST: f64 = 250.;
/// How long an arrival counts for the wait.
const MEMORY: f64 = 5000.;
/// Twice what comes in that time.
const MOST: usize = 500;
/// So many arrivals say something about the line.
const ENOUGH: usize = 50;
/// No wait helps against a longer stall, so it does not count for the wait.
const STALL: f64 = 500.;
/// When so many frames in a row come too late, what was learned is wrong.
const LOST: u32 = 25;

/// Frames in a row that are missing before the sound fades out, and the
/// frames that this takes.
const CONCEALED: u32 = 3;
pub(crate) const FADED: u32 = 2;
/// How much shorter or longer than at the begin of a voice the wait may be.
const MARGIN: f64 = 5.;
/// The wait is corrected when it was wrong for so many frames. In the second
/// case even where it can be heard.
const CORRECT_QUIET: i32 = 25;
const CORRECT_ANY: i32 = 75;
/// Frames farther from the newest are wrong or too old.
const REACH: i64 = 64;

pub(crate) enum Pull {
    Silence,
    Frame(Vec<u8>),
    /// From the first frame over into the second, in the time of one.
    Skip(Vec<u8>, Vec<u8>),
    /// Go on with the sound of the last frame.
    Conceal,
    /// The same, but fade out.
    FadeOut,
}

struct Arrival {
    at: f64,
    number: i64,
    transit: f64,
}

pub(crate) struct JitterBuffer {
    frames: BTreeMap<i64, Vec<u8>>,
    /// The next frame, while somebody speaks.
    next: Option<i64>,
    /// How many frames in a row are missing.
    missing: u32,
    /// For how many frames the wait has been too long, or too short if negative.
    wrong_for: i32,
    /// How long a frame waits after the fastest one could have arrived.
    wait: f64,
    /// The shortest time from being spoken to arriving. Only differences mean
    /// anything, as the two clocks start anywhere.
    fastest: f64,
    arrivals: VecDeque<Arrival>,
    stalled: bool,
    /// How many frames in a row came too late, and the transit of the first.
    late: Option<(u32, f64)>,
    /// The last number, which goes on where the sender's wraps.
    newest: Option<i64>,
    start: Option<Instant>,
}

impl Default for JitterBuffer {
    fn default() -> Self {
        Self {
            frames: BTreeMap::new(),
            next: None,
            missing: 0,
            wrong_for: 0,
            wait: START,
            fastest: f64::INFINITY,
            arrivals: VecDeque::new(),
            stalled: false,
            late: None,
            newest: None,
            start: None,
        }
    }
}

impl JitterBuffer {
    fn time(&mut self, now: Instant) -> f64 {
        let start = *self.start.get_or_insert(now);
        now.saturating_duration_since(start).as_secs_f64() * 1000.
    }

    pub fn push(&mut self, number: u32, packet: &[u8], now: Instant) {
        let now = self.time(now);
        let number = match self.newest {
            Some(newest) => newest + i64::from(number.wrapping_sub(newest as u32) as i32),
            None => i64::from(number),
        };
        self.newest = Some(number);
        if !self.measure(number, now) {
            return;
        }
        if self.next.is_none_or(|next| number >= next) {
            self.frames.insert(number, packet.to_vec());
        }
        self.frames.retain(|n, _| (n - number).abs() < REACH);
    }

    /// Learns from an arrival. False if this frame was here before.
    fn measure(&mut self, number: i64, now: f64) -> bool {
        while let Some(oldest) = self.arrivals.front()
            && (now - oldest.at > MEMORY || self.arrivals.len() >= MOST)
        {
            self.arrivals.pop_front();
        }
        if self.arrivals.iter().any(|a| a.number == number) {
            return false;
        }
        let transit = now - number as f64 * FRAME_MS;
        if !self.arrivals.is_empty() && transit < self.fastest - STALL {
            self.forget();
        }
        // After a pause the clocks can differ a little, so begin anew. But if it
        // was a stall, these frames are old.
        let is_old = self.stalled || transit > self.fastest + STALL;
        if !self.arrivals.is_empty() || !is_old {
            let transits = self.arrivals.iter().map(|a| a.transit);
            self.fastest = transits.fold(transit, f64::min);
        }
        let delay = transit - self.fastest;
        self.stalled = delay > STALL || self.stalled && delay > self.wait;
        if !self.stalled {
            self.arrivals.push_back(Arrival {
                at: now,
                number,
                transit,
            });
            self.choose_wait();
        }
        if delay <= self.wait {
            self.late = None;
            return true;
        }
        let (count, first) = match self.late {
            Some((count, first)) if transit > first - FRAME_MS => (count + 1, first),
            // After a stall, frames come faster than they were spoken. Only the
            // end of them is what is said now.
            _ => (1, transit),
        };
        self.late = Some((count, first));
        if count >= LOST {
            self.forget();
            self.fastest = transit;
        }
        true
    }

    /// The line or the numbers are different ones now.
    fn forget(&mut self) {
        self.arrivals.clear();
        self.wait = START;
        self.stalled = false;
        self.late = None;
    }

    fn choose_wait(&mut self) {
        let mut delays: Vec<_> = self
            .arrivals
            .iter()
            .map(|a| a.transit - self.fastest)
            .collect();
        if delays.len() >= ENOUGH {
            let nth = (delays.len() * 95).div_ceil(100) - 1;
            let (_, delay, _) = delays.select_nth_unstable_by(nth, f64::total_cmp);
            self.wait = (*delay + FRAME_MS).clamp(SHORTEST, LONGEST);
        }
    }

    /// Call it every 20 ms. `quiet` tells whether the last frame was quiet, so
    /// that nobody hears a change here.
    pub fn pull(&mut self, now: Instant, quiet: bool) -> Pull {
        let now = self.time(now);
        self.go_on(now, quiet).unwrap_or_else(|| self.begin(now))
    }

    /// The number that should be heard now.
    fn due(&self, now: f64) -> i64 {
        ((now - self.fastest - self.wait) / FRAME_MS).floor() as i64
    }

    fn begin(&mut self, now: f64) -> Pull {
        let due = self.due(now);
        let Some((&first, _)) = self.frames.first_key_value() else {
            return Pull::Silence;
        };
        // Pulls are not exactly 20 ms apart and can miss the time of the first
        // frame by one. Older ones came too late: after a stall, go on with
        // what is said now.
        let begin = if first + 1 == due {
            first
        } else {
            first.max(due)
        };
        self.frames.retain(|&n, _| n >= begin);
        if begin <= due
            && let Some(packet) = self.frames.remove(&begin)
        {
            self.next = Some(begin + 1);
            self.missing = 0;
            self.wrong_for = 0;
            return Pull::Frame(packet);
        }
        Pull::Silence
    }

    /// None when nobody speaks any more.
    fn go_on(&mut self, now: f64, quiet: bool) -> Option<Pull> {
        let next = self.next?;
        let waited = now - next as f64 * FRAME_MS - self.fastest;
        // A voice begins with up to one frame more than the wait. The margins
        // are so wide that one frame less or more is not wrong again.
        let excess = waited - self.wait;
        self.wrong_for = if excess > FRAME_MS + MARGIN {
            self.wrong_for.max(0) + 1
        } else if excess < -MARGIN {
            self.wrong_for.min(0) - 1
        } else {
            0
        };
        let correct = self.wrong_for.abs() >= if quiet { CORRECT_QUIET } else { CORRECT_ANY };
        if correct && self.wrong_for < 0 {
            self.wrong_for = 0;
            return Some(Pull::Conceal);
        }
        let Some(packet) = self.frames.remove(&next) else {
            return self.miss(next);
        };
        self.missing = 0;
        self.next = Some(next + 1);
        // Nobody pulled for a while, for example. Catch up at once.
        let to = if waited > LONGEST + 5. * FRAME_MS {
            self.due(now)
        } else {
            next + i64::from(correct)
        };
        if to > next
            && let Some(new) = self.frames.remove(&to)
        {
            self.frames.retain(|&n, _| n > to);
            self.next = Some(to + 1);
            self.wrong_for = 0;
            return Some(Pull::Skip(packet, new));
        }
        Some(Pull::Frame(packet))
    }

    fn miss(&mut self, next: i64) -> Option<Pull> {
        self.missing += 1;
        if self.missing > CONCEALED + FADED {
            self.next = None;
            return None;
        }
        // With a later frame here, this one is lost. Otherwise it may still
        // come, and nothing of the word is left out then.
        if !self.frames.is_empty() {
            self.next = Some(next + 1);
        }
        Some(if self.missing > CONCEALED {
            Pull::FadeOut
        } else {
            Pull::Conceal
        })
    }
}

#[cfg(test)]
mod tests;
