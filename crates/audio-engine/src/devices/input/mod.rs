//! Recording audio, and finding out what was heard meanwhile.
//!
//! The callback only copies samples into a ring. Whoever has the [`Take`] reads
//! them there and writes the file. Because the callback knows when each sample was
//! at the microphone, and the [`Playhead`] knows what was heard at that time, the
//! recording can be put exactly where the musician played.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cpal::traits::DeviceTrait;
#[cfg(not(target_os = "macos"))]
use cpal::{BufferSize, InputCallbackInfo, Stream as InputStream, traits::StreamTrait};
use cpal::{Device, ErrorKind, StreamConfig};
use moss_project_model::InputChannels;
use rtrb::chunks::ChunkError;
use rtrb::{Consumer, Producer, RingBuffer};

#[cfg(target_os = "macos")]
use crate::devices::device_stream::DeviceStream as InputStream;
use crate::devices::host_clock::{nanos_from_host, now_nanos};
use crate::devices::latency::{self, Direction};
use crate::devices::{EngineError, allowed_buffer, find, id_of, name_of};
use crate::engine::playhead::{Anchor, Playhead, Run};
use crate::engine::realtime::AudioThreadGuard;
use crate::voice_chat::VoiceIn;

/// How long the writer of a file may be held up.
const RING_SECONDS: f64 = 10.0;
/// Takes of one input at the same time. Enough for a large interface.
const MAX_TAKES: usize = 64;
/// A call has a place of its own beside them. The second one is for the moment when
/// another microphone takes over, until the callback has let go of the first.
const MAX_VOICES: usize = 2;
const PLACES: usize = MAX_TAKES + MAX_VOICES;
/// Jumps of the transport that can wait for the reader.
const MAX_SEGMENTS: usize = 1024;
/// Jumps of the transport within one callback that are told apart.
const MAX_RUNS: usize = 16;
/// The device has left something out if a buffer comes later than this. A clock can shake by less.
const GAP: u64 = 5_000_000;
/// Silence that is written at once to make up for a gap.
const MOST_SILENCE: usize = 1 << 14;
/// Shorter recordings are no good for measuring the rate.
const SHORTEST_MEASUREMENT: u64 = 10_000_000_000;
/// How long to wait for the last samples of a take.
const STOP_TIMEOUT: u64 = 1_000_000_000;

#[derive(Clone, Debug, PartialEq)]
pub struct InputInfo {
    pub device: String,
    pub id: String,
    /// The rate of the recorded samples: that of the device.
    pub sample_rate: f64,
    /// As many as could be opened: all that the device has, or those of its first stream.
    pub channels: u16,
    /// From the microphone to the computer, as the device reports it. It is taken
    /// into account.
    pub latency: Duration,
}

/// An open audio input. Dropping it closes the device and ends all takes and monitoring.
pub struct AudioInput {
    pub(crate) reader: Option<Box<crate::devices::monitor::Reader>>,
    pub(crate) monitor: Arc<crate::devices::monitor::Status>,
    stream: Option<InputStream>,
    to_callback: Producer<Recording>,
    finished: Consumer<Recording>,
    /// Includes takes still waiting for their first callback.
    outstanding: usize,
    /// The same for calls.
    voices: usize,
    shared: Arc<Shared>,
    info: InputInfo,
    /// What the user has measured, in nanoseconds.
    correction: i64,
}

struct Shared {
    playhead: Arc<Playhead>,
    /// The bits of the highest level of each channel. See `PeakMeter`.
    levels: Box<[AtomicU32]>,
    buffers: AtomicU64,
    /// The device has left something out before the next buffer.
    overloaded: AtomicBool,
    failed: AtomicBool,
    closed: AtomicBool,
    /// Until when the test has played sound into an input without a device.
    offline_until: Option<AtomicU64>,
}

impl Shared {
    fn now(&self) -> u64 {
        match &self.offline_until {
            Some(until) => until.load(Relaxed),
            None => now_nanos(),
        }
    }
}

impl AudioInput {
    pub(crate) fn reader_is_real(&self) -> bool {
        self.shared.offline_until.is_none()
    }

    pub fn output_changed(&self) -> bool {
        self.monitor.changed.load(Acquire)
    }

    pub fn output_checked(&self) {
        self.monitor.changed.store(false, Release);
    }

    pub fn monitoring_tripped(&self) -> bool {
        self.monitor.tripped.load(Acquire)
    }

    pub fn reset_monitoring_guard(&self) {
        self.monitor.tripped.store(false, Release);
    }

    /// The delay from capture to rendering, including the input buffer.
    pub fn monitoring_delay(&self) -> Option<Duration> {
        let delay = self.monitor.delay_ns.load(Relaxed);
        (delay > 0).then(|| Duration::from_nanos(delay) + self.info.latency)
    }

    pub fn info(&self) -> &InputInfo {
        &self.info
    }

    /// `false` once the device has been unplugged or has failed. Then open an input
    /// again.
    pub fn is_connected(&self) -> bool {
        !self.shared.failed.load(Relaxed)
    }

    /// How many buffers have arrived since the input was opened, silence too.
    pub fn buffers(&self) -> u64 {
        self.shared.buffers.load(Relaxed)
    }

    /// The highest level of each channel since the last call.
    pub fn take_levels(&self) -> Vec<f32> {
        let levels = self.shared.levels.iter();
        levels
            .map(|level| f32::from_bits(level.swap(0, Relaxed)))
            .collect()
    }

    /// Moves recordings to an earlier position, by as much as they are still late
    /// when a loop of cable from the output to the input is recorded. Negative if
    /// they are early. Zero at first. Devices do not always tell their latency.
    ///
    /// It counts from the next take on. Within one, a jump in time is a gap.
    pub fn set_correction(&mut self, seconds: f64) {
        self.correction = (seconds * 1e9) as i64;
    }

    /// How many takes can start together now, including room freed since the last start.
    pub fn available_takes(&mut self) -> usize {
        self.free_finished();
        MAX_TAKES.saturating_sub(self.outstanding)
    }

    fn free_finished(&mut self) {
        while let Ok(recording) = self.finished.pop() {
            match recording.is_voice {
                true => self.voices -= 1,
                false => self.outstanding -= 1,
            }
        }
    }

    /// Listens to these channels for a call, from the next buffer on. This is no
    /// recording: it takes none of the places for takes, and they do not change.
    ///
    /// `None` if the input has no such channel. Drop the old one before you ask for
    /// another: with more than two there is no place either.
    pub fn start_voice(&mut self, channels: InputChannels) -> Option<VoiceIn> {
        self.free_finished();
        let places = places(channels, self.info.channels).ok()?;
        if self.voices == MAX_VOICES {
            return None;
        }
        let pass = Arc::new(AtomicU64::new(u64::MAX));
        // A single channel twice. So there is only one case from here on.
        let (mut recording, take) = self.new_take(places, 2, pass);
        recording.is_voice = true;
        self.to_callback.push(recording).ok()?;
        self.voices += 1;
        Some(VoiceIn::new(take))
    }

    /// Starts to record these channels with the next buffer, each into a take of its
    /// own. All begin with the same frame, so microphones around one instrument stay
    /// together. Start it before the transport, and find out from
    /// [`Take::segments`] what belongs to the music.
    ///
    /// Up to 64 takes can run at the same time. Further ones end at once. Dropping a
    /// take ends it too.
    pub fn start_takes(&mut self, wanted: &[InputChannels]) -> Result<Vec<Take>, EngineError> {
        let available = self.available_takes();
        let pass = Arc::new(AtomicU64::new(u64::MAX));
        let mut recordings = Vec::with_capacity(wanted.len());
        let mut takes = Vec::with_capacity(wanted.len());
        for channels in wanted {
            let places = places(*channels, self.info.channels)?;
            let (recording, take) = self.new_take(places, channels.count(), pass.clone());
            recordings.push(recording);
            takes.push(take);
        }
        // The callback sees all of them or none. Too many for one callback end there.
        let count = recordings.len();
        match self.to_callback.write_chunk_uninit(count) {
            Ok(chunk) if count <= available => {
                chunk.fill_from_iter(recordings);
                self.outstanding += count;
            }
            _ => {
                for recording in recordings {
                    recording.state.is_done.store(true, Release);
                }
            }
        }
        Ok(takes)
    }

    fn new_take(
        &self,
        places: [usize; 2],
        channels: u16,
        pass: Arc<AtomicU64>,
    ) -> (Recording, Take) {
        let frames = (RING_SECONDS * self.info.sample_rate) as usize;
        let (samples_in, samples) = RingBuffer::new(frames * usize::from(channels));
        let (segments_in, new_segments) = RingBuffer::new(MAX_SEGMENTS);
        let state = Arc::new(TakeState::new(pass));
        let recording = Recording {
            samples: samples_in,
            segments: segments_in,
            state: state.clone(),
            is_voice: false,
            correction: self.correction,
            places,
            channels: channels.into(),
            frames: 0,
            owed: 0,
            started_at: 0,
            due_at: None,
            run: None,
        };
        let take = Take {
            samples,
            read_frames: 0,
            new_segments,
            segments: Vec::new(),
            channels,
            sample_rate: self.info.sample_rate,
            handle: TakeHandle {
                state,
                input: self.shared.clone(),
            },
        };
        (recording, take)
    }
}

impl Drop for AudioInput {
    fn drop(&mut self) {
        if let Some(stream) = self.stream.take() {
            // As with the output: this returns once the callback has ended.
            let _ = stream.pause();
        }
        self.shared.closed.store(true, Release);
        self.monitor.lost.store(true, Release);
    }
}

/// A recording. It belongs to the thread that writes the file.
pub struct Take {
    samples: Consumer<f32>,
    read_frames: u64,
    new_segments: Consumer<Segment>,
    segments: Vec<Segment>,
    channels: u16,
    sample_rate: f64,
    handle: TakeHandle,
}

/// Stops a [`Take`] that another thread has.
#[derive(Clone)]
pub struct TakeHandle {
    state: Arc<TakeState>,
    input: Arc<Shared>,
}

struct TakeState {
    /// Shared by the takes of one call to start_takes.
    pass_stop_at: Arc<AtomicU64>,
    /// The last sample to record is the one at this time.
    stop_at: AtomicU64,
    is_done: AtomicBool,
    frames: AtomicU64,
    /// Frames of the last buffer alone.
    last_buffer: AtomicU64,
    lost: AtomicU64,
    /// The bits of an `f64`, or zero while it is not known.
    rate: AtomicU64,
}

impl TakeState {
    fn new(pass_stop_at: Arc<AtomicU64>) -> Self {
        Self {
            pass_stop_at,
            stop_at: AtomicU64::new(u64::MAX),
            is_done: AtomicBool::new(false),
            frames: AtomicU64::new(0),
            last_buffer: AtomicU64::new(0),
            lost: AtomicU64::new(0),
            rate: AtomicU64::new(0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakeStatus {
    Recording,
    /// It was stopped, or its [`AudioInput`] was dropped.
    Stopped,
    /// The device was unplugged or has failed. What was recorded until then is
    /// there.
    Disconnected,
}

/// A part of a [`Take`] during which the music went on without a jump, or stood
/// still. The next one begins where it ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    /// Its first frame, counted from the start of the take.
    pub frame: u64,
    /// The musical position that was heard when that frame was recorded. Below zero
    /// during a count-in before the first bar. The jump of a cycle falls between two
    /// frames, so this can be a fraction of a frame before its start.
    pub tick: f64,
    /// Zero while playback stood still.
    pub ticks_per_frame: f64,
    /// See [`Heard::pass`](crate::Heard::pass).
    pub pass: u32,
}

impl Segment {
    pub fn tick_at(&self, frame: u64) -> f64 {
        self.tick + (frame as f64 - self.frame as f64) * self.ticks_per_frame
    }

    /// The frame, with a fraction, at which `tick` was heard, as if the segment had
    /// no end. `None` while playback stood still.
    pub fn frame_at(&self, tick: f64) -> Option<f64> {
        (self.ticks_per_frame > 0.0)
            .then(|| self.frame as f64 + (tick - self.tick) / self.ticks_per_frame)
    }
}

impl TakeHandle {
    /// Ends the take with what is at the microphone now. That still needs a moment
    /// to arrive, so go on reading until [`status`](Self::status) has changed.
    pub fn stop(&self) {
        self.state.stop_at.fetch_min(self.input.now(), Relaxed);
    }

    /// Ends every take started together with this one on the same buffer.
    pub fn stop_pass(&self) {
        self.state.pass_stop_at.fetch_min(self.input.now(), Relaxed);
    }

    pub fn status(&self) -> TakeStatus {
        if self.state.is_done.load(Acquire) {
            return TakeStatus::Stopped;
        }
        if self.input.failed.load(Acquire) {
            return TakeStatus::Disconnected;
        }
        let stop_at = self
            .state
            .stop_at
            .load(Relaxed)
            .min(self.state.pass_stop_at.load(Relaxed));
        let overdue = self.input.now() > stop_at.saturating_add(STOP_TIMEOUT);
        match overdue || self.input.closed.load(Acquire) {
            true => TakeStatus::Stopped,
            false => TakeStatus::Recording,
        }
    }

    /// The length so far, in frames.
    pub fn frames(&self) -> u64 {
        self.state.frames.load(Relaxed)
    }

    /// Frames that could not be recorded, because the computer was too busy or the
    /// file was not written fast enough. There is silence in their place.
    pub fn lost_frames(&self) -> u64 {
        self.state.lost.load(Relaxed)
    }
}

impl Take {
    pub fn handle(&self) -> TakeHandle {
        self.handle.clone()
    }

    /// 1 or 2 samples per frame.
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// The rate that the device claims to have. It can differ from that of the
    /// engine. Then convert the recording, or say it in the file.
    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    /// The rate by the clock of the computer, some parts in a million off. `None`
    /// for takes that are shorter than 10 seconds.
    pub fn measured_rate(&self) -> Option<f64> {
        let rate = f64::from_bits(self.handle.state.rate.load(Relaxed));
        (rate > 0.0).then_some(rate)
    }

    /// Copies new samples, interleaved, to the start of `samples`, and returns how
    /// many. Always whole frames. Never waits: call it some 10 times a second with
    /// room for a second, and at least once in 10 seconds.
    ///
    /// The take is complete when this returns 0 after the status has changed:
    ///
    /// ```ignore
    /// loop {
    ///     let is_over = take.handle().status() != TakeStatus::Recording;
    ///     match take.read(&mut buffer) {
    ///         0 if is_over => break,
    ///         0 => std::thread::sleep(Duration::from_millis(50)),
    ///         n => write(&buffer[..n])?,
    ///     }
    /// }
    /// ```
    pub fn read(&mut self, samples: &mut [f32]) -> usize {
        let ended = self.handle.status() != TakeStatus::Recording;
        let channels = usize::from(self.channels);
        let count = samples.len().min(self.samples.slots());
        let count = count - count % channels;
        if ended && count == 0 {
            // The ring was full at the end. No callback will pay the remaining silence.
            let owed = self.handle.frames().saturating_sub(self.read_frames);
            let frames = (samples.len() / channels).min(owed as usize);
            samples[..frames * channels].fill(0.0);
            self.read_frames += frames as u64;
            return frames * channels;
        }
        let Ok(chunk) = self.samples.read_chunk(count) else {
            // It asked for no more than there is.
            return 0;
        };
        let (first, second) = chunk.as_slices();
        samples[..first.len()].copy_from_slice(first);
        samples[first.len()..count].copy_from_slice(second);
        chunk.commit_all();
        self.read_frames += (count / channels) as u64;
        count
    }

    /// Whole frames that can be read now.
    pub(crate) fn waiting(&self) -> usize {
        self.samples.slots() / usize::from(self.channels)
    }

    /// How many of them came together, at the end.
    pub(crate) fn last_buffer(&self) -> usize {
        self.handle.state.last_buffer.load(Relaxed) as usize
    }

    /// Throws away the oldest frames.
    pub(crate) fn skip(&mut self, frames: usize) {
        let count = frames * usize::from(self.channels);
        if let Ok(chunk) = self.samples.read_chunk(count) {
            chunk.commit_all();
            self.read_frames += frames as u64;
        }
    }

    /// What was heard during the take, in order of time, as far as it is known now.
    /// A count-in and the music after it are one segment, and each pass of the cycle
    /// is one.
    ///
    /// Everything is taken into account already: the latencies of the output, of the
    /// plugins and of the input.
    ///
    /// A dropout of the output also begins a new segment, because the music is heard
    /// later from then on. So to find the frame of a position, use the last segment
    /// of its pass that begins at or before it.
    pub fn segments(&mut self) -> &[Segment] {
        while let Ok(segment) = self.new_segments.pop() {
            if self
                .segments
                .last()
                .is_some_and(|last| last.frame == segment.frame)
            {
                self.segments.pop();
            }
            self.segments.push(segment);
        }
        &self.segments
    }
}

/// The callback's side of a take.
struct Recording {
    samples: Producer<f32>,
    segments: Producer<Segment>,
    state: Arc<TakeState>,
    is_voice: bool,
    /// See [`AudioInput::set_correction`].
    correction: i64,
    /// Of its channels in a frame of the device.
    places: [usize; 2],
    channels: usize,
    /// The length so far.
    frames: u64,
    /// Frames of silence that are still to be written.
    owed: u64,
    started_at: u64,
    /// When the next buffer should begin.
    due_at: Option<u64>,
    /// The run of the transport that the last segment is about.
    run: Option<u64>,
}

impl Recording {
    /// Records a buffer whose first frame was at the microphone at `at`. Returns
    /// whether the take goes on.
    fn record(
        &mut self,
        buffer: &Buffer,
        at: u64,
        gap: u64,
        rate: f64,
        playhead: &Playhead,
        pass_stop: u64,
    ) -> bool {
        match self.due_at {
            None => self.started_at = at,
            Some(due) if at > due + gap => {
                self.lose(((at - due) as f64 * 1e-9 * rate).round() as u64);
            }
            Some(_) => {}
        }
        let frames = buffer.frames();
        self.find_segments(at, frames, rate, playhead);

        // Before the samples, so that whoever sees them also knows how many came.
        self.state.last_buffer.store(frames as u64, Relaxed);
        self.pay();
        let length = frames * self.channels;
        match self.samples.write_chunk_uninit(length) {
            Ok(chunk) if self.owed == 0 => {
                chunk.fill_from_iter(buffer.samples(&self.places[..self.channels]));
                self.frames += frames as u64;
            }
            Ok(_) | Err(ChunkError::TooFewSlots(_)) => self.lose(frames as u64),
        }

        let end = at + (frames as f64 / rate * 1e9) as u64;
        self.due_at = Some(end);
        self.state.frames.store(self.frames, Relaxed);
        let elapsed = end.saturating_sub(self.started_at);
        if elapsed > SHORTEST_MEASUREMENT {
            let measured = self.frames as f64 / (elapsed as f64 * 1e-9);
            self.state.rate.store(measured.to_bits(), Relaxed);
        }
        // Without the [`Take`], nobody can read it, or stop it any more.
        end < pass_stop.min(self.state.stop_at.load(Relaxed)) && !self.samples.is_abandoned()
    }

    /// Goes on as if `frames` frames of silence had been recorded.
    fn lose(&mut self, frames: u64) {
        self.owed += frames;
        if self.is_voice {
            // Nobody waits for minutes of silence. Go on with what is said next.
            self.owed = self.owed.min(MOST_SILENCE as u64);
        }
        self.frames += frames;
        self.state.lost.fetch_add(frames, Relaxed);
    }

    /// Writes silence for lost frames as soon as there is room.
    fn pay(&mut self) {
        let room = self.samples.slots() / self.channels;
        let frames = (self.owed).min(room.min(MOST_SILENCE) as u64) as usize;
        if let Ok(chunk) = self.samples.write_chunk_uninit(frames * self.channels) {
            chunk.fill_from_iter(std::iter::repeat(0.0));
            self.owed -= frames as u64;
        }
    }

    /// Writes down which positions were heard in the next `frames` frames.
    ///
    /// Within a segment, the sound cards are trusted to run equally fast.
    fn find_segments(&mut self, at: u64, frames: usize, rate: f64, playhead: &Playhead) {
        let nanos = (frames as f64 / rate * 1e9) as u64;
        // From the end back to the run that was there before.
        let mut found = [Run::default(); MAX_RUNS];
        let mut count = 0;
        let mut time = at + nanos.saturating_sub(1);
        while count < MAX_RUNS
            && let Some(Anchor {
                host_nanos, run, ..
            }) = playhead.anchor_at(time)
            && Some(run.number) != self.run
        {
            if count == 0 || found[count - 1].number != run.number {
                found[count] = run;
                count += 1;
            }
            let start = run.nanos.min(host_nanos);
            if start <= at {
                break;
            }
            time = start - 1;
        }
        for run in found[..count].iter().rev() {
            // The frame during which the run starts, as when playing.
            let since = run.nanos as f64 - at as f64;
            let frame = (since * 1e-9 * rate + 1e-3).floor().max(0.0);
            if frame as usize >= frames {
                // Found again with the next buffer.
                break;
            }
            let into_run = frame / rate - since * 1e-9;
            let now = playhead
                .anchor_at(at)
                .filter(|now| now.run.number == run.number);
            let tick = match now {
                // It has started long ago, and the clock of the sound card may have
                // drifted away from that of the computer since.
                Some(now) if since <= 0.0 => {
                    let elapsed = (at - now.host_nanos) as f64 * 1e-9;
                    now.ticks + elapsed * run.ticks_per_second
                }
                _ => run.tick + into_run * run.ticks_per_second,
            };
            let segment = Segment {
                frame: self.frames + frame as u64,
                tick,
                ticks_per_frame: run.ticks_per_second / rate,
                pass: run.pass,
            };
            // Without room, the reader has been away for a thousand jumps.
            let _ = self.segments.push(segment);
            self.run = Some(run.number);
        }
    }
}

/// What the device delivers with one callback.
struct Buffer<'a> {
    /// Interleaved, with `channels` samples per frame.
    samples: &'a [f32],
    channels: usize,
}

impl Buffer<'_> {
    fn frames(&self) -> usize {
        self.samples.len() / self.channels
    }

    /// Some of the channels, interleaved.
    fn samples(&self, places: &[usize]) -> impl Iterator<Item = f32> {
        (self.samples.chunks_exact(self.channels))
            .flat_map(move |frame| places.iter().map(|place| frame[*place]))
    }

    /// Raises the levels of all channels. `peaks` has room for one of each.
    fn measure(&self, peaks: &mut [f32], levels: &[AtomicU32]) {
        peaks.fill(0.0);
        for frame in self.samples.chunks_exact(self.channels) {
            for (peak, sample) in peaks.iter_mut().zip(frame) {
                *peak = peak.max(sample.abs());
            }
        }
        for (peak, level) in peaks.iter().zip(levels) {
            level.fetch_max(peak.to_bits(), Relaxed);
        }
    }
}

/// What the callback owns.
struct Capture {
    monitor: crate::devices::monitor::Writer,
    inbox: Consumer<Recording>,
    finished: Producer<Recording>,
    /// The capacity never changes.
    recordings: Vec<Recording>,
    /// Of one buffer, for each channel.
    peaks: Box<[f32]>,
    shared: Arc<Shared>,
    sample_rate: f64,
    /// From the microphone to the timestamp, in nanoseconds.
    latency: u64,
}

impl Capture {
    /// The audio callback. `captured_at` is when the first frame came out of the
    /// hardware.
    fn receive(&mut self, buffer: &Buffer, captured_at: u64) {
        self.shared.buffers.fetch_add(1, Relaxed);
        // The sender reserves a place for each take until we return it.
        while let Ok(recording) = self.inbox.pop() {
            self.recordings.push(recording);
        }
        buffer.measure(&mut self.peaks, &self.shared.levels);
        if self.shared.failed.load(Relaxed) {
            // The takes are over, as their status says.
            return;
        }
        self.monitor.push(
            buffer.samples,
            buffer.frames(),
            captured_at,
            self.sample_rate,
        );
        let gap = match self.shared.overloaded.swap(false, Relaxed) {
            // A buffer or more is missing then, so less than half of one is only the clock.
            true => GAP.min((buffer.frames() as f64 / self.sample_rate * 0.5e9) as u64),
            false => GAP,
        };
        let at = captured_at.saturating_sub(self.latency);
        // Keep each pass together and read its stop request only once per buffer.
        let mut previous = None;
        let mut stop = u64::MAX;
        let done = self.recordings.extract_if(.., |recording| {
            let pass = &recording.state.pass_stop_at;
            let id = Arc::as_ptr(pass);
            if previous != Some(id) {
                previous = Some(id);
                stop = pass.load(Relaxed);
            }
            let at = at.saturating_add_signed(-recording.correction);
            let playhead = &self.shared.playhead;
            !recording.record(buffer, at, gap, self.sample_rate, playhead, stop)
        });
        for recording in done {
            Self::finish(&mut self.finished, recording);
        }
    }

    /// Ends a take and sends it back, to be freed.
    fn finish(finished: &mut Producer<Recording>, recording: Recording) {
        recording.state.is_done.store(true, Release);
        // There is room for all that can exist. If not, leaking is better than
        // freeing memory here.
        if let Err(rtrb::PushError::Full(recording)) = finished.push(recording) {
            std::mem::forget(recording);
        }
    }
}

/// Connects the two sides of an input, which is yet to be opened.
fn connect(info: InputInfo, playhead: Arc<Playhead>, is_offline: bool) -> (AudioInput, Capture) {
    let shared = Arc::new(Shared {
        playhead,
        levels: (0..info.channels).map(|_| AtomicU32::new(0)).collect(),
        buffers: AtomicU64::new(0),
        overloaded: AtomicBool::new(false),
        failed: AtomicBool::new(false),
        closed: AtomicBool::new(false),
        offline_until: is_offline.then(AtomicU64::default),
    });
    let (to_callback, inbox) = RingBuffer::new(PLACES);
    let (finished_in, finished) = RingBuffer::new(4 * PLACES);
    let (monitor, reader) = crate::devices::monitor::connect(info.sample_rate, info.channels);
    let capture = Capture {
        monitor,
        inbox,
        finished: finished_in,
        recordings: Vec::with_capacity(PLACES),
        peaks: vec![0.0; info.channels.into()].into(),
        shared: shared.clone(),
        sample_rate: info.sample_rate,
        latency: info.latency.as_nanos() as u64,
    };
    let input = AudioInput {
        monitor: reader.status.clone(),
        reader: Some(reader),
        stream: None,
        to_callback,
        finished,
        outstanding: 0,
        voices: 0,
        shared,
        info,
        correction: 0,
    };
    (input, capture)
}

static ONLY_INPUTS: OnceLock<&str> = OnceLock::new();

/// From now on, no input can be opened whose ID does not begin like this.
pub fn open_only_inputs(prefix: &'static str) {
    let _ = ONLY_INPUTS.set(prefix);
}

fn may_open(id: &str, only: Option<&&str>) -> bool {
    only.is_none_or(|prefix| id.starts_with(prefix))
}

/// `buffer_frames` should be that of the output. If both are the same device, it has
/// only one buffer size in this process, and the last one to ask for it wins. It has
/// no influence on where a recording is put.
pub(crate) fn open(
    id: Option<&str>,
    buffer_frames: u32,
    playhead: Arc<Playhead>,
    realtime_denied: Arc<AtomicBool>,
) -> Result<AudioInput, EngineError> {
    let device = find(id, Direction::Input)?;
    let id_found = id_of(&device).unwrap_or_default();
    if !may_open(&id_found, ONLY_INPUTS.get()) {
        return Err(EngineError::NotConnected);
    }
    // The device's own rate, as for the output.
    let supported = device.default_input_config()?;
    let config = supported.config();
    let frames = allowed_buffer(buffer_frames, *supported.buffer_size());
    let sample_rate = f64::from(config.sample_rate);

    let latency = latency::of_device(Some(&id_found), Direction::Input)
        .map_or(Duration::ZERO, |device| device.beyond_timestamp);
    let info = InputInfo {
        device: name_of(&device).unwrap_or_else(|| "Unknown input".to_owned()),
        id: id_found,
        sample_rate,
        channels: config.channels,
        latency,
    };
    let start = |channels| -> Result<AudioInput, EngineError> {
        let info = InputInfo {
            channels,
            ..info.clone()
        };
        let config = StreamConfig { channels, ..config };
        let channels = usize::from(channels);
        let (mut input, mut capture) = connect(info, playhead.clone(), false);
        let on_error = input.shared.clone();
        let lost = input.monitor.clone();
        let realtime_denied = realtime_denied.clone();
        let stream = open_stream(
            &device,
            config,
            frames,
            move |samples, captured_at| {
                let _guard = AudioThreadGuard::enter();
                let buffer = Buffer { samples, channels };
                // Whatever the time of the first frame is, all of the buffer was captured
                // before now.
                let length = (buffer.frames() as f64 / sample_rate * 1e9) as u64;
                let latest = now_nanos().saturating_sub(length);
                capture.receive(&buffer, captured_at.min(latest));
            },
            move |kind| stream_error(kind, &lost, &on_error, &realtime_denied),
        )?;
        stream.play()?;
        input.stream = Some(stream);
        Ok(input)
    };
    // The default format counts the channels of the first Core Audio stream only, the supported
    // ones those of all streams, as in `list`.
    let all = (device.supported_input_configs().ok())
        .and_then(|configs| configs.map(|config| config.channels()).max());
    if let Some(channels) = all
        && channels > config.channels
        && let Ok(input) = start(channels)
    {
        return Ok(input);
    }
    start(config.channels)
}

/// `on_samples` gets each buffer and the time of its first frame.
#[cfg(not(target_os = "macos"))]
fn open_stream(
    device: &Device,
    config: StreamConfig,
    frames: u32,
    mut on_samples: impl FnMut(&[f32], u64) + Send + 'static,
    on_error: impl Fn(ErrorKind) + Send + Sync + 'static,
) -> Result<InputStream, cpal::Error> {
    let buffer_size = BufferSize::Fixed(frames);
    let config = StreamConfig {
        buffer_size,
        ..config
    };
    device.build_input_stream::<f32, _, _>(
        config,
        move |samples: &[f32], info: &InputCallbackInfo| {
            on_samples(samples, info.timestamp().callback.as_nanos() as u64);
        },
        move |error: cpal::Error| on_error(error.kind()),
        None,
    )
}

/// Not through cpal, see the output. cpal also takes a device that is just being pulled out for an
/// output, and records what the whole computer plays there.
#[cfg(target_os = "macos")]
fn open_stream(
    device: &Device,
    config: StreamConfig,
    frames: u32,
    on_samples: impl FnMut(&[f32], u64) + Send + 'static,
    on_error: impl Fn(ErrorKind) + Send + Sync + 'static,
) -> Result<InputStream, cpal::Error> {
    let id = id_of(device).ok_or(ErrorKind::DeviceNotAvailable)?;
    InputStream::input(&id, config.channels, frames, on_samples, on_error)
}

/// Can come from the audio thread, see the output.
fn stream_error(
    kind: ErrorKind,
    monitor: &crate::devices::monitor::Status,
    shared: &Shared,
    realtime_denied: &AtomicBool,
) {
    match kind {
        // macOS says it before the next buffer, whose timestamp shows how much is missing. Other
        // systems say it at other times, so their clocks alone decide.
        ErrorKind::Xrun => shared.overloaded.store(cfg!(target_os = "macos"), Relaxed),
        // The stream still records, at a lower priority.
        ErrorKind::RealtimeDenied => realtime_denied.store(true, Relaxed),
        _ => {
            monitor.lost.store(true, Release);
            shared.failed.store(true, Release);
        }
    }
}

/// The places of the channels in a frame. The same twice for mono.
fn places(channels: InputChannels, available: u16) -> Result<[usize; 2], EngineError> {
    let InputChannels { first, stereo } = channels;
    let last = first.saturating_add(stereo.into());
    if last >= available {
        return Err(EngineError::NoSuchChannel {
            channels: available,
        });
    }
    Ok([first.into(), last.into()])
}

/// Plays sound into an input without a device, see
/// [`Engine::open_offline_input`](crate::Engine::open_offline_input).
pub struct OfflineInput {
    capture: Capture,
    channels: usize,
}

impl OfflineInput {
    /// Delivers a buffer, interleaved, whose first frame came out of the hardware at
    /// `host_time`. It was at the microphone earlier, by the latency of the input.
    pub fn feed(&mut self, samples: &[f32], host_time: u64) {
        let buffer = Buffer {
            samples,
            channels: self.channels,
        };
        let captured_at = nanos_from_host(host_time);
        let length = buffer.frames() as f64 / self.capture.sample_rate * 1e9;
        {
            let _guard = AudioThreadGuard::enter();
            self.capture.receive(&buffer, captured_at);
        }
        if let Some(until) = &self.capture.shared.offline_until {
            until.store(captured_at + length as u64, Relaxed);
        }
    }

    /// What macOS says when the computer was too busy. The next buffer comes later then.
    pub fn overload(&mut self) {
        self.capture.shared.overloaded.store(true, Relaxed);
    }

    /// What happens when the device is unplugged.
    pub fn disconnect(&mut self) {
        self.capture.monitor.disconnect();
        self.capture.shared.failed.store(true, Release);
    }
}

pub(crate) fn open_offline(
    sample_rate: f64,
    channels: u16,
    latency: Duration,
    playhead: Arc<Playhead>,
) -> (AudioInput, OfflineInput) {
    let info = InputInfo {
        device: "Offline".to_owned(),
        id: String::new(),
        sample_rate,
        channels,
        latency,
    };
    let (input, capture) = connect(info, playhead, true);
    let channels = channels.into();
    (input, OfflineInput { capture, channels })
}

#[cfg(test)]
mod tests;
