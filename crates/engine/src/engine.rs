use std::cell::Cell;
use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, OutputCallbackInfo, Stream};
use moss_model::{Project, Ticks};
use rtrb::{Consumer, Producer, PushError, RingBuffer};

use crate::latency::{self, DeviceLatency};
use crate::playhead::{Anchor, Playhead};
use crate::processor::AudioProcessor;
use crate::realtime::AudioThreadGuard;
use crate::renderer::{Garbage, Message, Renderer, Slot};
use crate::schedule::Schedule;
use crate::test_synth::TestSynth;

const QUEUE_CAPACITY: usize = 64;

/// How long to wait for the audio thread when closing the stream. It normally
/// answers within one block.
const CLOSING_TIMEOUT: Duration = Duration::from_millis(100);

/// The share of the available time after which the callback stops waiting for
/// plugins. The rest is for mixing, and for waking up late.
const DEADLINE: f32 = 0.75;

/// The main thread's handle to the audio thread.
///
/// Apart from starting and dropping it, nothing here waits for audio: requests
/// are queued, status is read from atomics. Call [`poll`](Self::poll) regularly.
///
/// Dropping the engine takes the processors back from the audio thread, drops
/// them on the calling thread and stops the stream. So drop it on the main
/// thread.
pub struct Engine {
    stream: Stream,
    to_audio: Producer<Message>,
    /// Requests that did not fit in the ring yet.
    outbox: VecDeque<Message>,
    garbage: Consumer<Garbage>,
    shared: Arc<Shared>,
    output: OutputInfo,
    last_playhead: Cell<f64>,
}

/// What the audio thread tells the main thread.
#[derive(Default)]
struct Shared {
    playhead: Playhead,
    /// Bits of non-negative `f32`s. Their order as integers matches their
    /// order as floats, so `fetch_max` keeps the peak.
    levels: [AtomicU32; 2],
    load: AtomicU32,
    underruns: AtomicU64,
    latency_after_timestamp_nanos: AtomicU64,
    device_changed: AtomicBool,
    failed: AtomicBool,
    muted: AtomicBool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutputInfo {
    pub device: String,
    /// The rate at which everything is rendered.
    pub sample_rate: f64,
    pub buffer_frames: u32,
    /// From the moment a block is rendered until it is heard.
    pub latency: Duration,
}

impl fmt::Display for OutputInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}, {:.1} kHz, {} frames, {:.0} ms latency",
            self.device,
            self.sample_rate / 1e3,
            self.buffer_frames,
            self.latency.as_secs_f64() * 1e3,
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Meters {
    /// Highest level of each channel since the last call.
    pub levels: [f32; 2],
    /// Highest share of the available time used since the last call. Audio
    /// drops out near 1.0.
    pub load: f32,
    /// Dropouts since the stream started.
    pub underruns: u64,
}

#[derive(Debug)]
pub enum EngineError {
    NoOutputDevice,
    Stream(cpal::Error),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoOutputDevice => f.write_str("no audio output device"),
            Self::Stream(error) => write!(f, "cannot open the audio output: {error}"),
        }
    }
}

impl std::error::Error for EngineError {}

impl From<cpal::Error> for EngineError {
    fn from(error: cpal::Error) -> Self {
        Self::Stream(error)
    }
}

impl Engine {
    /// Opens the default output and starts rendering, with the transport
    /// stopped and the built-in synth as the instrument.
    pub fn start(project: &Project, buffer_frames: u32, muted: bool) -> Result<Self, EngineError> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or(EngineError::NoOutputDevice)?;
        // Keep the device's own sample rate: asking for another one makes cpal
        // switch the hardware for every application.
        let mut config = device.default_output_config()?.config();
        config.buffer_size = BufferSize::Fixed(buffer_frames);
        let sample_rate = f64::from(config.sample_rate);
        let channels = usize::from(config.channels);

        let shared = Arc::new(Shared {
            muted: AtomicBool::new(muted),
            ..Shared::default()
        });
        let (to_audio, inbox) = RingBuffer::new(QUEUE_CAPACITY);
        let (garbage_in, garbage) = RingBuffer::new(QUEUE_CAPACITY);
        let mut renderer = Renderer::new(
            sample_rate,
            Box::new(Schedule::compile(project)),
            inbox,
            garbage_in,
        );

        let on_audio = shared.clone();
        let on_error = shared.clone();
        let stream = device.build_output_stream::<f32, _, _>(
            config,
            move |output: &mut [f32], info: &OutputCallbackInfo| {
                let _guard = AudioThreadGuard::enter();
                on_audio.callback(&mut renderer, output, channels, sample_rate, info);
            },
            // CoreAudio reports overloads from the audio thread itself, so
            // this must be as careful as the callback above.
            move |error: cpal::Error| match error.kind() {
                ErrorKind::Xrun => {
                    on_error.underruns.fetch_add(1, Relaxed);
                }
                ErrorKind::DeviceChanged => on_error.device_changed.store(true, Relaxed),
                _ => on_error.failed.store(true, Relaxed),
            },
            None,
        )?;

        let mut engine = Self {
            output: OutputInfo {
                device: name_of(&device).unwrap_or_else(|| "Unknown output".to_owned()),
                sample_rate,
                buffer_frames: stream.buffer_size()?,
                latency: Duration::ZERO,
            },
            stream,
            to_audio,
            outbox: VecDeque::new(),
            garbage,
            shared,
            last_playhead: Cell::new(0.0),
        };
        engine.set_plugin(Slot::Instrument, None);
        engine.measure_latency();
        engine.stream.play()?;
        Ok(engine)
    }

    fn measure_latency(&mut self) {
        let Some(DeviceLatency {
            sample_rate,
            after_timestamp,
            safety_offset,
        }) = latency::default_output()
        else {
            return;
        };
        self.shared
            .latency_after_timestamp_nanos
            .store(after_timestamp.as_nanos() as u64, Relaxed);
        let buffer = Duration::from_secs_f64(f64::from(self.output.buffer_frames) / sample_rate);
        self.output.latency = buffer + safety_offset + after_timestamp;
    }

    /// cpal has moved the stream to a new default device. It does not tell when
    /// a device merely changes its sample rate; the latency is then off.
    fn follow_device(&mut self) {
        // Not a failure: cpal keeps following the default, if one appears.
        self.output.device = cpal::default_host()
            .default_output_device()
            .and_then(|device| name_of(&device))
            .unwrap_or_else(|| "No output device".to_owned());
        if let Ok(frames) = self.stream.buffer_size() {
            self.output.buffer_frames = frames;
        }
        self.measure_latency();
    }

    pub fn output(&self) -> &OutputInfo {
        &self.output
    }

    pub fn play(&mut self) {
        self.send(Message::Play);
    }

    pub fn stop(&mut self) {
        self.send(Message::Stop);
    }

    pub fn seek(&mut self, tick: Ticks) {
        self.send(Message::Seek(tick));
    }

    /// Repeats `start..end`, or plays straight through if `None`.
    pub fn set_loop(&mut self, range: Option<(Ticks, Ticks)>) {
        self.send(Message::Loop(range));
    }

    /// Makes the audio thread play the project as it is now.
    pub fn set_project(&mut self, project: &Project) {
        let schedule = Box::new(Schedule::compile(project));
        // The outbox only fills when audio has stopped taking messages, for
        // example after the device was lost. Then only the newest snapshot
        // matters.
        if let Some(Message::Schedule(waiting)) = self.outbox.back_mut() {
            *waiting = schedule;
        } else {
            self.send(Message::Schedule(schedule));
        }
    }

    /// Replaces the processor in `slot`. `None` removes it; the instrument
    /// slot then falls back to the built-in synth.
    ///
    /// The old processor is returned by a later [`poll`](Self::poll).
    pub fn set_plugin(&mut self, slot: Slot, processor: Option<Box<dyn AudioProcessor>>) {
        let processor = match (slot, processor) {
            (Slot::Instrument, None) => {
                Some(Box::new(TestSynth::new(self.output.sample_rate)) as Box<dyn AudioProcessor>)
            }
            (_, processor) => processor,
        };
        self.send(Message::Insert(slot, processor));
    }

    /// Silences the speakers only: processing and metering continue.
    pub fn set_muted(&mut self, muted: bool) {
        self.shared.muted.store(muted, Relaxed);
    }

    fn send(&mut self, message: Message) {
        self.outbox.push_back(message);
        self.flush();
    }

    fn flush(&mut self) {
        while let Some(message) = self.outbox.pop_front() {
            if let Err(PushError::Full(message)) = self.to_audio.push(message) {
                self.outbox.push_front(message);
                break;
            }
        }
    }

    /// Sends what is still queued, and returns processors that were replaced.
    ///
    /// The engine does not know what dropping them does, so that is up to the
    /// caller.
    #[must_use = "the processors are dropped otherwise"]
    pub fn poll(&mut self) -> Vec<Box<dyn AudioProcessor>> {
        let mut retired = Vec::new();
        while let Ok(garbage) = self.garbage.pop() {
            if let Garbage::Processor(processor) = garbage {
                retired.push(processor);
            }
        }
        self.flush();
        if self.shared.device_changed.swap(false, Relaxed) {
            self.follow_device();
        }
        retired
    }

    /// True once the stream has died. A new engine is needed.
    pub fn has_failed(&self) -> bool {
        self.shared.failed.load(Relaxed)
    }

    /// The position being heard right now, in ticks.
    pub fn playhead(&self) -> f64 {
        let now = self.stream.now().as_nanos() as u64;
        if let Some(ticks) = self.shared.playhead.at(now) {
            self.last_playhead.set(ticks);
        }
        self.last_playhead.get()
    }

    pub fn take_meters(&self) -> Meters {
        let take = |bits: &AtomicU32| f32::from_bits(bits.swap(0, Relaxed));
        Meters {
            levels: [take(&self.shared.levels[0]), take(&self.shared.levels[1])],
            load: take(&self.shared.load),
            underruns: self.shared.underruns.load(Relaxed),
        }
    }
}

/// `None` if there is no such device. Without any output, cpal still returns a
/// default device, and formatting that one with `to_string` would panic.
fn name_of(device: &cpal::Device) -> Option<String> {
    let description = device.description().ok()?;
    Some(description.name().to_owned())
}

impl Drop for Engine {
    /// Dropping the stream is not enough. While the default output changes, a
    /// thread of cpal's shares it, and would then be the one to stop the audio
    /// and to drop the processors, at some later time.
    fn drop(&mut self) {
        for slot in [Slot::Instrument, Slot::Effect] {
            self.send(Message::Insert(slot, None));
        }
        let deadline = Instant::now() + CLOSING_TIMEOUT;
        while (!self.outbox.is_empty() || self.to_audio.slots() < QUEUE_CAPACITY)
            && !self.has_failed()
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(1));
            drop(self.poll());
        }
        // Returns once the callback has ended, so that nothing is left in it.
        // An error means that the stream is dead already.
        let _ = self.stream.pause();
        drop(self.poll());
    }
}

impl Shared {
    /// The audio callback. See the real-time rules in [`crate::renderer`].
    fn callback(
        &self,
        renderer: &mut Renderer,
        output: &mut [f32],
        channels: usize,
        sample_rate: f64,
        info: &OutputCallbackInfo,
    ) {
        let started = Instant::now();
        let available = output.len() as f32 / channels as f32 / sample_rate as f32;
        let deadline = started + Duration::from_nanos((available * DEADLINE * 1e9) as u64);
        // Despite its name, `callback` is when the first frame reaches the
        // hardware. cpal's `playback` counts the buffer twice.
        let heard_at = info.timestamp().callback.as_nanos() as u64
            + self.latency_after_timestamp_nanos.load(Relaxed);
        let peaks = renderer.render(
            output,
            channels,
            deadline,
            |frame, ticks, ticks_per_second| {
                self.playhead.publish(Anchor {
                    host_nanos: heard_at + (frame as f64 / sample_rate * 1e9) as u64,
                    ticks,
                    ticks_per_second,
                });
            },
        );
        for (level, peak) in self.levels.iter().zip(peaks) {
            level.fetch_max(peak.to_bits(), Relaxed);
        }
        if self.muted.load(Relaxed) {
            output.fill(0.0);
        }
        let load = started.elapsed().as_secs_f32() / available;
        self.load.fetch_max(load.to_bits(), Relaxed);
    }
}
