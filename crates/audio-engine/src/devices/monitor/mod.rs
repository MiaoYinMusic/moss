//! One clock per device. Only the listening copy crosses this ring.
//! The file writer still gets every original sample and its hardware time.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};

use moss_project_model::InputChannels;
use rtrb::{Consumer, Producer, RingBuffer};

use crate::processor::MAX_BLOCK;
use crate::renderer::track::Stereo;

const CAPACITY: usize = 16384;
const MARGIN: f64 = 0.0015;

#[derive(Default)]
pub(crate) struct Status {
    pub changed: AtomicBool,
    pub lost: AtomicBool,
    pub gap: AtomicBool,
    pub tripped: AtomicBool,
    pub delay_ns: AtomicU64,
    pub written: AtomicU64,
    packet: AtomicUsize,
    until: AtomicU64,
}

pub(crate) struct Writer {
    queue: Producer<f32>,
    status: Arc<Status>,
    due: Option<u64>,
}

impl Writer {
    pub fn disconnect(&self) {
        self.status.lost.store(true, Release);
    }
    pub fn push(&mut self, samples: &[f32], frames: usize, at: u64, rate: f64) {
        if self.queue.is_abandoned() || frames == 0 {
            return;
        }
        if self.due.is_some_and(|due| at.abs_diff(due) > 5_000_000) {
            self.status.gap.store(true, Release);
        }
        let until = at.saturating_add((frames as f64 * 1e9 / rate) as u64);
        self.due = Some(until);
        self.status.packet.store(frames, Relaxed);
        if let Ok(chunk) = self.queue.write_chunk_uninit(samples.len()) {
            chunk.fill_from_iter(samples.iter().copied());
            self.status.until.store(until, Relaxed);
            self.status.written.fetch_add(frames as u64, Release);
        } else {
            self.status.gap.store(true, Release);
        }
    }
}

pub(crate) fn connect(rate: f64, channels: u16) -> (Writer, Box<Reader>) {
    let channels = usize::from(channels).max(1);
    let (tx, rx) = RingBuffer::new(CAPACITY * channels);
    let status = Arc::<Status>::default();
    let writer = Writer {
        queue: tx,
        status: status.clone(),
        due: None,
    };
    let reader = Reader {
        queue: rx,
        status,
        rate,
        channels,
        block: vec![0.; MAX_BLOCK * channels].into_boxed_slice(),
        valid: false,
        phase: 0.,
        ratio: 1.,
        target: 1.,
        lowest: CAPACITY as f64,
        elapsed: 0.,
        consumed: 0,
        first: 0,
        primed: false,
        guard: Guard::default(),
    };
    (writer, Box::new(reader))
}

pub(crate) struct Reader {
    queue: Consumer<f32>,
    pub status: Arc<Status>,
    rate: f64,
    channels: usize,
    block: Box<[f32]>,
    valid: bool,
    phase: f64,
    ratio: f64,
    target: f64,
    lowest: f64,
    elapsed: f64,
    consumed: u64,
    first: u64,
    primed: bool,
    pub guard: Guard,
}

impl Reader {
    pub fn reset(&mut self) {
        let count = self.queue.slots();
        if let Ok(chunk) = self.queue.read_chunk(count) {
            chunk.commit_all();
            self.consumed += (count / self.channels) as u64;
        }
        self.primed = false;
        self.valid = false;
        self.lowest = CAPACITY as f64;
        self.elapsed = 0.;
        self.phase = 0.;
        self.ratio = 1.;
        self.target = 1.;
    }

    pub fn enabled(&self) -> bool {
        !self.status.changed.load(Acquire)
            && !self.status.lost.load(Acquire)
            && !self.status.tripped.load(Acquire)
    }

    /// Observe the low point of the sawtooth, not its mean. This measures how
    /// far apart callbacks actually get, including scheduling jitter and bursts.
    pub fn begin(&mut self, frames: usize, rate: f64, now: u64, listening: bool) {
        let available = self.queue.slots() / self.channels;
        let packet = self.status.packet.load(Relaxed) as f64;
        // How long since the end of the last capture block. Between
        // callbacks the hardware keeps sampling, but we cannot read it yet.
        let age = now.saturating_sub(self.status.until.load(Relaxed)) as f64 * 1e-9 * self.rate;
        let need = frames as f64 * self.rate / rate;
        let reserve = self.rate * MARGIN + 4.;
        let start = (need + packet + reserve).ceil() as usize;
        if self.status.gap.swap(false, AcqRel) || !listening || !self.enabled() {
            self.reset();
            return;
        }
        if !self.primed {
            if available < start {
                return;
            }
            let skip = available - start;
            if let Ok(chunk) = self.queue.read_chunk(skip * self.channels) {
                chunk.commit_all();
                self.consumed += skip as u64;
            }
            self.primed = true;
            self.publish_delay(start as f64 + age);
            return;
        }
        let left = available as f64 - need * self.ratio - self.phase;
        if left < 4. || available > 3 * start + 256 {
            self.reset();
            return;
        }
        // Even two equally sized callbacks can swap order as their clocks
        // drift. Keep room for a whole input packet in that case too.
        self.lowest = self.lowest.min(left + age.min(packet) - packet);
        let seconds = frames as f64 / rate;
        self.elapsed += seconds;
        if self.elapsed >= 0.25 {
            // Correct a fill error over a second. Slew gently even after
            // a particularly late packet. Never jump a sample to catch up.
            self.target = 1. + ((self.lowest - reserve) / self.rate).clamp(-0.001, 0.001);
            self.publish_delay(available as f64 + age - self.phase);
            self.elapsed = 0.;
            self.lowest = CAPACITY as f64;
        }
        self.ratio += (self.target - self.ratio) * (seconds * 6.).min(1.);
    }

    fn publish_delay(&self, frames: f64) {
        self.status
            .delay_ns
            .store((frames * 1e9 / self.rate) as u64, Relaxed);
    }

    /// Convert once, even when many strips hear the same device. Leave the
    /// last three points in the ring for interpolation across block boundaries.
    pub fn render(&mut self, frames: usize, rate: f64) {
        self.valid = false;
        if !self.primed || !self.enabled() {
            return;
        }
        let step = self.ratio * self.rate / rate;
        let end = self.phase + step * frames as f64;
        let n = self.channels;
        let Ok(chunk) = self.queue.read_chunk((end as usize + 4) * n) else {
            self.reset();
            return;
        };
        let (head, tail) = chunk.as_slices();
        let get = |i| {
            if i < head.len() {
                head[i]
            } else {
                tail[i - head.len()]
            }
        };
        self.first = self.consumed;
        for (frame, out) in self.block.chunks_exact_mut(n).take(frames).enumerate() {
            let at = self.phase + step * frame as f64;
            let x = at.fract() as f32;
            for (c, sample) in out.iter_mut().enumerate() {
                let i = at as usize * n + c;
                let [a, b, c, d] = [0, 1, 2, 3].map(|p| get(i + p * n));
                *sample = b + 0.5
                    * x
                    * ((c - a) + x * ((2. * a - 5. * b + 4. * c - d) + x * (3. * (b - c) + d - a)));
            }
        }
        chunk.commit(end as usize * n);
        self.consumed += end as u64;
        self.phase = end.fract();
        self.valid = true;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Selection {
    pub channels: InputChannels,
    pub stopped_only: bool,
    pub since: u64,
}

/// The two fades are independent. Even a stalled device replaces the
/// regions with silence, and a new device never replays the old queue.
#[derive(Default)]
pub(crate) struct Switch {
    pub selection: Option<Selection>,
    pub on: bool,
    /// How far the input is faded in.
    level: f32,
    /// How far the regions are faded out. The same, except where they begin.
    muted: f32,
    last: [f32; 2],
    tail: [f32; 2],
    remaining: f32,
    connected: bool,
}

impl Switch {
    pub fn disconnect(&mut self) {
        if self.connected {
            self.tail = self.last;
            self.remaining = 1.;
            self.connected = false;
        }
    }

    pub fn select(&mut self, selection: Option<Selection>) {
        if self.selection.map(|s| s.channels) != selection.map(|s| s.channels) {
            self.disconnect();
        }
        // Arming an already monitored strip (or starting a take) must
        // not interrupt the sound while the new command crosses the ring.
        self.selection = selection.map(|mut new| {
            if let Some(old) = self.selection
                && new.channels == old.channels
                && self.on
            {
                new.since = old.since;
            }
            new
        });
    }

    /// They start now, with fades of their own.
    pub fn release_regions(&mut self) {
        self.muted = 0.;
    }

    /// Adds the input to the regions, and also to `own`. `gains` is what has become
    /// of the regions.
    pub fn mix(
        &mut self,
        input: Option<&Reader>,
        clips: &mut Stereo,
        own: &mut Stereo,
        gains: &mut [f32],
        step: f32,
        punch: Option<impl Fn(usize) -> bool>,
    ) {
        let source = input.zip(self.selection).filter(|(input, s)| {
            self.on
                && input.valid
                && input.first >= s.since
                && usize::from(s.channels.first) + usize::from(s.channels.stereo) < input.channels
        });
        let enabled = self.on;
        let mut mix = |from: usize, gains: &mut [f32], on: bool, mute: bool| {
            let source = source.filter(|_| on);
            if source.is_none() {
                self.disconnect();
            } else if !self.connected {
                self.connected = true;
                self.remaining = 1.;
                self.tail = self.last;
            }
            let input_step = if on { step } else { -step };
            let mute_step = if mute { step } else { -step };
            for (i, gain) in (from..).zip(gains) {
                self.level = (self.level + input_step).clamp(0., 1.);
                self.muted = (self.muted + mute_step).clamp(0., 1.);
                *gain = 1. - self.muted;
                self.remaining = (self.remaining - step).max(0.);
                for (side, (channel, own)) in clips.iter_mut().zip(&mut *own).enumerate() {
                    let sample = source.map_or(0., |(input, s)| {
                        let c =
                            usize::from(s.channels.first) + side * usize::from(s.channels.stereo);
                        let value = input.block[i * input.channels + c];
                        if value.is_finite() { value } else { 0. }
                    });
                    self.last[side] =
                        self.remaining * self.tail[side] + (1. - self.remaining) * sample;
                    channel[i] = channel[i] * *gain + self.last[side];
                    own[i] += self.last[side];
                }
            }
        };
        if let Some(inside) = punch.filter(|_| enabled) {
            let mut from = 0;
            while from < gains.len() {
                let on = inside(from);
                let end = (from + 1..gains.len())
                    .find(|&i| inside(i) != on)
                    .unwrap_or(gains.len());
                mix(from, &mut gains[from..end], on, false);
                from = end;
            }
        } else {
            mix(0, gains, enabled, enabled);
        }
    }

    pub fn active(&self) -> bool {
        self.on || self.level > 0. || self.remaining > 0. || self.connected
    }
}

#[derive(Default)]
pub(crate) struct Guard {
    frames: usize,
    peak: f32,
    hot: usize,
}

impl Guard {
    /// A howling sine crosses zero twice a period. Look at peaks in 20 ms
    /// windows instead of counting consecutive clipped samples.
    pub fn check(&mut self, sample: f32, rate: f64) -> bool {
        self.peak = self.peak.max(sample.abs());
        self.frames += 1;
        if self.frames >= (rate * 0.02) as usize {
            self.hot = if self.peak >= 0.999 { self.hot + 1 } else { 0 };
            self.peak = 0.;
            self.frames = 0;
        }
        self.hot >= 50
    }
}

#[cfg(test)]
mod tests;
