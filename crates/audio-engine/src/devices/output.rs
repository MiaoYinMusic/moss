//! The connection between the renderer and a sound card.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering::*};
use std::time::{Duration, Instant};

#[cfg(not(target_os = "macos"))]
pub(crate) use cpal::Stream as OutputStream;
use cpal::traits::DeviceTrait;
#[cfg(not(target_os = "macos"))]
use cpal::{BufferSize, OutputCallbackInfo, traits::StreamTrait};
use cpal::{Device, ErrorKind, StreamConfig};

#[cfg(target_os = "macos")]
pub(crate) use crate::devices::device_stream::DeviceStream as OutputStream;
use crate::devices::host_clock::now_nanos;
use crate::devices::latency::{self, Direction};
use crate::devices::resample::Converter;
use crate::devices::{EngineError, allowed_buffer, find, id_of, name_of};
use crate::engine::OutputInfo;
use crate::engine::playhead::Playhead;
use crate::engine::realtime::AudioThreadGuard;
use crate::renderer::live_input::LiveQueue;
use crate::renderer::track::PeakMeter;
use crate::renderer::{Renderer, Timing};

/// The share of the available time after which the callback stops waiting for
/// plugins. The rest is for mixing, and for waking up late.
const DEADLINE: f32 = 0.75;

/// How long to wait for a callback to end. It normally does within one block.
const CLOSING_TIMEOUT: Duration = Duration::from_millis(500);

/// What the audio thread tells everyone else.
#[derive(Default)]
pub(crate) struct Shared {
    pub playhead: Arc<Playhead>,
    pub live: Arc<LiveQueue>,
    pub meter: PeakMeter,
    /// The bits of an `f32`, like the levels in `meter`.
    pub load: AtomicU32,
    pub underruns: AtomicU64,
    /// From the hardware timestamp of a frame until it is heard.
    pub latency_after_timestamp: AtomicU64,
    /// See [`heard_after`](Self::heard_after), but one more than that. 0 means that nobody has
    /// told it yet.
    heard_after: AtomicU64,
    pub plugin_latency: AtomicU32,
    pub live_delay: AtomicU64,
    pub device_changed: AtomicBool,
    pub failed: AtomicBool,
    pub muted: AtomicBool,
    /// Sticky for the life of the engine: no reopened stream clears it. Inputs
    /// share it.
    pub realtime_denied: Arc<AtomicBool>,
}

impl Shared {
    /// From a callback until its first frame is heard, as Linux and Windows tell it there. An
    /// output can also take no time at all.
    pub fn heard_after(&self) -> Option<Duration> {
        let told = self.heard_after.load(Relaxed);
        told.checked_sub(1).map(Duration::from_nanos)
    }

    #[cfg(any(test, not(target_os = "macos")))]
    pub fn set_heard_after(&self, after: Duration) {
        let nanos = after.as_nanos() as u64;
        self.heard_after.store(nanos.saturating_add(1), Relaxed);
    }

    /// CoreAudio reports overloads from the audio thread itself, so this must be as
    /// careful as [`callback`](Self::callback).
    fn stream_error(&self, kind: ErrorKind) {
        match kind {
            ErrorKind::Xrun => {
                self.underruns.fetch_add(1, Relaxed);
            }
            ErrorKind::DeviceChanged => self.device_changed.store(true, Relaxed),
            // The stream still plays, at a lower priority.
            ErrorKind::RealtimeDenied => self.realtime_denied.store(true, Relaxed),
            _ => self.failed.store(true, Relaxed),
        }
    }

    fn reset_for_new_stream(&self) {
        self.failed.store(false, Relaxed);
        self.device_changed.store(false, Relaxed);
        self.heard_after.store(0, Relaxed);
    }

    /// The audio callback. `at_hardware` is when the first frame gets there, in
    /// nanoseconds like `now`. See the real-time rules in [`crate::renderer`].
    pub fn callback(
        &self,
        renderer: &mut Renderer,
        output: &mut [f32],
        channels: usize,
        sample_rate: f64,
        now: u64,
        at_hardware: u64,
    ) {
        let started = Instant::now();
        let available = output.len() as f32 / channels as f32 / sample_rate as f32;
        let timing = Timing {
            now,
            heard_at: at_hardware + self.latency_after_timestamp.load(Relaxed),
            deadline: started + Duration::from_nanos((available * DEADLINE * 1e9) as u64),
        };
        if self.device_changed.load(Relaxed) {
            renderer.reset_input();
        }
        renderer.render(output, channels, timing, &self.playhead);
        self.meter.raise(renderer.take_peaks());
        self.plugin_latency
            .store(renderer.latency() as u32, Relaxed);
        self.live_delay.store(renderer.live_delay_nanos(), Relaxed);
        // Behind the meters: a call is not a part of the song.
        renderer.add_voice(output, channels, now);
        if self.muted.load(Relaxed) {
            output.fill(0.0);
        }
        let load = started.elapsed().as_secs_f32() / available;
        self.load.fetch_max(load.to_bits(), Relaxed);
    }
}

/// Holds the renderer while a stream exists. The callback borrows it for as long
/// as it runs; the main thread can take it away for good, without any callback
/// having to cooperate. So the plugins survive a stream that has died.
pub(crate) struct RendererCell(AtomicPtr<Renderer>);

impl RendererCell {
    pub fn new(renderer: Box<Renderer>) -> Arc<Self> {
        Arc::new(Self(AtomicPtr::new(Box::into_raw(renderer))))
    }

    /// Does nothing if the renderer has been taken, or is in use.
    pub fn borrow(&self, f: impl FnOnce(&mut Renderer)) {
        let renderer = self.0.swap(std::ptr::null_mut(), Acquire);
        if renderer.is_null() {
            return;
        }
        // SAFETY: it came from a box, and whoever swaps the pointer out of the
        // cell is the only one to have it.
        f(unsafe { &mut *renderer });
        self.0.store(renderer, Release);
    }

    fn try_take(&self) -> Option<Box<Renderer>> {
        let renderer = self.0.swap(std::ptr::null_mut(), Acquire);
        // SAFETY: as in `borrow`, and the pointer does not go back.
        (!renderer.is_null()).then(|| unsafe { Box::from_raw(renderer) })
    }

    /// Waits for a callback that is using it. `None` if that never ends.
    pub fn take(&self) -> Option<Box<Renderer>> {
        let deadline = Instant::now() + CLOSING_TIMEOUT;
        loop {
            let renderer = self.try_take();
            if renderer.is_some() || Instant::now() > deadline {
                return renderer;
            }
            std::thread::sleep(Duration::from_micros(500));
        }
    }
}

impl Drop for RendererCell {
    fn drop(&mut self) {
        drop(self.try_take());
    }
}

/// Opens an output and starts it. It plays what is in `renderer`, at
/// `sample_rate`, whatever rate the device has.
pub(crate) fn open(
    id: Option<&str>,
    buffer_frames: u32,
    sample_rate: f64,
    renderer: &Arc<RendererCell>,
    shared: &Arc<Shared>,
) -> Result<(OutputStream, OutputInfo), EngineError> {
    let device = find(id, Direction::Output)?;
    // Keep the device's own sample rate: asking for another one makes cpal switch
    // the hardware for every application.
    let supported = device.default_output_config()?;
    let config = supported.config();
    let frames = allowed_buffer(buffer_frames, *supported.buffer_size());
    let device_rate = f64::from(config.sample_rate);
    let channels = usize::from(config.channels);

    shared.reset_for_new_stream();
    let (renderer, on_audio) = (renderer.clone(), shared.clone());
    let mut converter =
        (device_rate != sample_rate).then(|| Converter::new(sample_rate, device_rate));
    let fill = move |output: &mut [f32], at_hardware: u64| {
        let _guard = AudioThreadGuard::enter();
        let now = now_nanos();
        // What is left as it is, is silent.
        renderer.borrow(|renderer| match &mut converter {
            None => {
                on_audio.callback(renderer, output, channels, sample_rate, now, at_hardware);
            }
            Some(converter) => converter.fill(output, channels, |source, early| {
                let at_hardware = at_hardware.saturating_add_signed(early);
                on_audio.callback(renderer, source, 2, sample_rate, now, at_hardware);
            }),
        });
    };
    let stream = open_stream(&device, id.is_none(), config, frames, shared, fill)?;

    let mut info = OutputInfo {
        device: name_of(&device).unwrap_or_else(|| "Unknown output".to_owned()),
        id: id_of(&device).unwrap_or_default(),
        sample_rate,
        device_rate,
        buffer_frames: stream.buffer_size()?,
        latency: Duration::ZERO,
    };
    measure_latency(id, &mut info, shared);
    stream.play()?;
    Ok((stream, info))
}

/// `fill` gets each buffer, full of silence, and when its first frame reaches the hardware.
#[cfg(not(target_os = "macos"))]
fn open_stream(
    device: &Device,
    _is_default: bool,
    config: StreamConfig,
    frames: u32,
    shared: &Arc<Shared>,
    mut fill: impl FnMut(&mut [f32], u64) + Send + 'static,
) -> Result<OutputStream, cpal::Error> {
    let buffer_size = BufferSize::Fixed(frames);
    let config = StreamConfig {
        buffer_size,
        ..config
    };
    let (on_audio, on_error) = (shared.clone(), shared.clone());
    device.build_output_stream::<f32, _, _>(
        config,
        move |output: &mut [f32], info: &OutputCallbackInfo| {
            // On Linux, `callback` is when the cycle begins, on Windows the time of the call.
            let timestamp = info.timestamp();
            let after = timestamp.playback.duration_since(timestamp.callback);
            on_audio.set_heard_after(after);
            fill(output, timestamp.playback.as_nanos() as u64);
        },
        move |error: cpal::Error| on_error.stream_error(error.kind()),
        None,
    )
}

/// Not through cpal, whose audio units make Moss wait for ever when a device is pulled out.
#[cfg(target_os = "macos")]
fn open_stream(
    device: &Device,
    is_default: bool,
    config: StreamConfig,
    frames: u32,
    shared: &Arc<Shared>,
    fill: impl FnMut(&mut [f32], u64) + Send + 'static,
) -> Result<OutputStream, cpal::Error> {
    let id = id_of(device).ok_or(ErrorKind::DeviceNotAvailable)?;
    let on_error = shared.clone();
    let on_error = move |kind| on_error.stream_error(kind);
    let stream = OutputStream::output(&id, is_default, config.channels, frames, fill, on_error)?;
    // Another one may have been chosen before the stream listened for that.
    if is_default && default_id().as_deref() != Some(&id) {
        shared.stream_error(ErrorKind::DeviceChanged);
    }
    Ok(stream)
}

/// The output that is chosen in the system settings.
pub(crate) fn default_id() -> Option<String> {
    id_of(&find(None, Direction::Output).ok()?)
}

fn measure_latency(id: Option<&str>, info: &mut OutputInfo, shared: &Shared) {
    let Some(device) = latency::of_device(id, Direction::Output) else {
        return;
    };
    (shared.latency_after_timestamp).store(device.beyond_timestamp.as_nanos() as u64, Relaxed);
    let buffer = f64::from(info.buffer_frames) / device.sample_rate.max(1.0);
    info.latency = Duration::from_secs_f64(buffer) + device.safety_offset + device.beyond_timestamp;
}

/// cpal has moved the stream to a new default device. It does not tell when a
/// device merely changes its sample rate; the latency is then off.
pub(crate) fn follow_default(stream: &OutputStream, info: &mut OutputInfo, shared: &Shared) {
    take_default(find(None, Direction::Output).ok(), info, shared);
    if let Ok(frames) = stream.buffer_size() {
        info.buffer_frames = frames;
    }
    measure_latency(None, info, shared);
}

fn take_default(device: Option<Device>, info: &mut OutputInfo, shared: &Shared) {
    let name = device.as_ref().and_then(name_of);
    info.device = name.unwrap_or_else(|| "No output device".to_owned());
    info.id = device.as_ref().and_then(id_of).unwrap_or_default();
    if device.is_none() {
        lost_output(shared);
    }
}

/// PipeWire moves the stream onto nothing when the last sink goes away, and
/// reports only the move.
#[cfg(target_os = "linux")]
fn lost_output(shared: &Shared) {
    shared.failed.store(true, Relaxed);
}

#[cfg(not(target_os = "linux"))]
fn lost_output(_shared: &Shared) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_without_realtime_priority_keeps_playing() {
        let shared = Shared::default();
        shared.stream_error(ErrorKind::RealtimeDenied);
        assert!(shared.realtime_denied.load(Relaxed));
        assert!(!shared.failed.load(Relaxed));
        assert!(!shared.device_changed.load(Relaxed));
        assert_eq!(shared.underruns.load(Relaxed), 0);
    }

    #[test]
    fn a_lost_device_fails_the_stream_after_realtime_priority_was_refused() {
        let shared = Shared::default();
        shared.stream_error(ErrorKind::RealtimeDenied);
        assert!(!shared.failed.load(Relaxed));
        shared.stream_error(ErrorKind::DeviceNotAvailable);
        assert!(shared.failed.load(Relaxed));
        assert!(shared.realtime_denied.load(Relaxed));
    }

    #[test]
    fn refused_realtime_priority_is_remembered_across_new_streams() {
        let shared = Shared::default();
        shared.stream_error(ErrorKind::RealtimeDenied);
        shared.stream_error(ErrorKind::DeviceNotAvailable);
        shared.stream_error(ErrorKind::DeviceChanged);
        shared.reset_for_new_stream();
        assert!(!shared.failed.load(Relaxed), "the reset ran");
        assert!(!shared.device_changed.load(Relaxed), "the reset ran");
        assert!(shared.realtime_denied.load(Relaxed));
    }

    #[test]
    fn a_lost_device_fails_the_stream() {
        let shared = Shared::default();
        shared.stream_error(ErrorKind::DeviceNotAvailable);
        assert!(shared.failed.load(Relaxed));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_stream_moved_onto_no_output_fails() {
        let shared = Shared::default();
        let mut info = OutputInfo {
            device: "Speakers".to_owned(),
            id: "alsa_output.pci-0000_01_00.1.hdmi-stereo".to_owned(),
            sample_rate: 48_000.0,
            device_rate: 48_000.0,
            buffer_frames: 256,
            latency: Duration::ZERO,
        };
        take_default(None, &mut info, &shared);
        assert!(shared.failed.load(Relaxed));
        assert_eq!(info.device, "No output device");
        assert_eq!(info.id, "");
    }

    #[test]
    fn overloads_and_route_changes_do_not_fail_the_stream() {
        let shared = Shared::default();
        shared.stream_error(ErrorKind::Xrun);
        shared.stream_error(ErrorKind::DeviceChanged);
        assert_eq!(shared.underruns.load(Relaxed), 1);
        assert!(shared.device_changed.load(Relaxed));
        assert!(!shared.failed.load(Relaxed));
    }
}
