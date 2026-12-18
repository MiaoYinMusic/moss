//! The sound of a call: what the others say, and what is said here.
//!
//! Neither is a part of the song. What the others say is added behind the mix, its
//! meters and its limiter, so no meter shows it and no file has it. What is said
//! here comes from the same open input as the recordings, which do not change.
//!
//! Packets, and people who are late, are the business of whoever has the two ends.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use moss_project_model::SAMPLE_RATE;
use rtrb::{Consumer, Producer, RingBuffer};

use crate::devices::input::{Take, TakeStatus};
use crate::devices::resample::Converter;

/// Room for the longest callback that a slow headset can have.
const CAPACITY: usize = 16_384;
/// What is kept beyond the next callback, 10 ms, in case the writer wakes up late.
const RESERVE: usize = 480;
/// With so much beyond that, 40 ms, the rest is too old to be played.
const TOO_MUCH: usize = 1_920;
/// For how long the longest callback counts.
const SECOND: usize = 48_000;
/// Every sound begins and ends within 5 ms.
const FADE_STEP: f32 = 1.0 / 240.0;

/// What is read too late is not read at all.
const BACKLOG_SECONDS: f64 = 0.06;

/// Plays what the others say, all of them mixed, in mono at 48 kHz. See
/// [`Engine::take_voice_output`](crate::Engine::take_voice_output).
pub struct VoiceOut {
    samples: Producer<f32>,
    target: Arc<AtomicUsize>,
}

impl VoiceOut {
    /// How many samples to push now. Ask again within 10 ms, or there can be a gap.
    /// Zero while there is no output and the ring is full.
    pub fn wanted(&self) -> usize {
        let waiting = CAPACITY - self.samples.slots();
        self.target.load(Relaxed).saturating_sub(waiting)
    }

    /// Adds samples, as many as there is room for, and returns how many. Never
    /// waits. Much more than [`wanted`](Self::wanted) only makes it skip the oldest
    /// ones.
    pub fn push(&mut self, samples: &[f32]) -> usize {
        let count = samples.len().min(self.samples.slots());
        if let Ok(chunk) = self.samples.write_chunk_uninit(count) {
            // One that is no number would pass the clamp, and reach the speakers.
            let samples = samples.iter().map(|sample| match sample.is_finite() {
                true => *sample,
                false => 0.0,
            });
            chunk.fill_from_iter(samples);
        }
        count
    }
}

pub(crate) fn connect() -> (VoiceOut, VoiceReader) {
    let (samples_in, samples) = RingBuffer::new(CAPACITY);
    let target = Arc::new(AtomicUsize::new(RESERVE));
    let output = VoiceOut {
        samples: samples_in,
        target: target.clone(),
    };
    let reader = VoiceReader {
        samples,
        target,
        longest: [0; 2],
        passed: 0,
        asked: 0,
        asked_at: 0,
        joint: Joint::default(),
    };
    (output, reader)
}

/// The callback's side of a [`VoiceOut`]. The rules of [`crate::renderer`] apply.
pub(crate) struct VoiceReader {
    samples: Consumer<f32>,
    target: Arc<AtomicUsize>,
    /// The most frames that one callback took, in this second and the one before.
    longest: [usize; 2],
    /// Frames of this second.
    passed: usize,
    /// Frames of the callback at `asked_at` so far.
    asked: usize,
    asked_at: u64,
    joint: Joint,
}

impl VoiceReader {
    /// Adds the next frames to the first two channels of `output`, or to its only
    /// one. `now` is the same for all parts of one callback.
    pub fn add_to(&mut self, output: &mut [f32], channels: usize, now: u64) {
        let channels = channels.max(1);
        let frames = output.len() / channels;
        let target = self.target_for(frames, now);

        let mut waiting = self.samples.slots();
        if waiting > target + TOO_MUCH {
            if let Ok(chunk) = self.samples.read_chunk(waiting - target) {
                chunk.commit_all();
            }
            waiting = target;
            self.joint.begin();
        }
        let count = waiting.min(frames);
        if count == 0 && self.joint.is_silent() {
            return;
        }
        let Ok(chunk) = self.samples.read_chunk(count) else {
            // It asked for no more than there is.
            return;
        };
        let (first, second) = chunk.as_slices();
        let mut voice = first.iter().chain(second).copied();
        for frame in output.chunks_exact_mut(channels) {
            let voice = self.joint.next(voice.next());
            for sample in frame.iter_mut().take(2) {
                // The limiter of the mix is behind us.
                *sample = (*sample + voice).clamp(-1.0, 1.0);
            }
        }
        chunk.commit_all();
    }

    /// How much should be in the ring before a callback like the longest ones of
    /// late. Tells it to the writer too.
    fn target_for(&mut self, frames: usize, now: u64) -> usize {
        // A device with another rate can ask in several parts at once.
        self.asked = match now == self.asked_at {
            true => self.asked + frames,
            false => frames,
        };
        self.asked_at = now;
        if self.passed >= SECOND {
            self.longest = [0, self.longest[0]];
            self.passed = 0;
        }
        self.passed += frames;
        self.longest[0] = self.longest[0].max(self.asked);
        let target = self.longest[0].max(self.longest[1]) + RESERVE;
        let target = target.min(CAPACITY);
        self.target.store(target, Relaxed);
        target
    }
}

/// Leads from what was heard last to what comes now, so that nothing clicks where
/// the sound begins, ends or skips something.
#[derive(Default)]
struct Joint {
    is_playing: bool,
    last: f32,
    from: f32,
    /// How much of `from` is left.
    level: f32,
}

impl Joint {
    fn begin(&mut self) {
        self.from = self.last;
        self.level = 1.0;
    }

    /// `None` when there is no sound.
    fn next(&mut self, sample: Option<f32>) -> f32 {
        if sample.is_some() != self.is_playing {
            self.is_playing = !self.is_playing;
            self.begin();
        }
        self.level = (self.level - FADE_STEP).max(0.0);
        self.last = self.from * self.level + sample.unwrap_or(0.0) * (1.0 - self.level);
        self.last
    }

    fn is_silent(&self) -> bool {
        !self.is_playing && self.level == 0.0
    }
}

/// What is at a microphone now, for a call. See
/// [`AudioInput::start_voice`](crate::AudioInput::start_voice). Dropping it ends it.
pub struct VoiceIn {
    /// Always in stereo. A single channel is there twice.
    take: Take,
    /// Also for a device that has the right rate, because it makes mono as well.
    converter: Converter,
}

impl VoiceIn {
    pub(crate) fn new(take: Take) -> Self {
        let converter = Converter::new(take.sample_rate(), SAMPLE_RATE);
        Self { take, converter }
    }

    /// Appends what is new, in mono at 48 kHz. Never waits. A stereo pair is
    /// averaged.
    ///
    /// Read it some 50 times a second. If more than 60 ms have piled up behind the
    /// last buffer of the device, all but that buffer are skipped, because in a call
    /// late is worse than lost.
    pub fn read(&mut self, samples: &mut Vec<f32>) {
        // In this order, or the last buffer could be one that is not known yet.
        let waiting = self.take.waiting();
        let newest = self.take.last_buffer();
        let most = newest + (BACKLOG_SECONDS * self.take.sample_rate()) as usize;
        if waiting > most {
            self.take.skip(waiting - newest);
        }
        let start = samples.len();
        let frames = self.converter.frames_from(self.take.waiting());
        samples.resize(start + frames, 0.0);
        let take = &mut self.take;
        self.converter.fill(&mut samples[start..], 1, |source, _| {
            // All of it is there, as `frames_from` was told.
            take.read(source);
        });
    }

    /// `false` once the input was unplugged, has failed or was closed. Then start
    /// another one on the input that is open now.
    pub fn is_connected(&self) -> bool {
        self.take.handle().status() == TakeStatus::Recording
    }
}

#[cfg(test)]
mod tests;
