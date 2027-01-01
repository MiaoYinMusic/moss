//! Audio from or to one device of Core Audio, without an audio unit in between.
//!
//! An audio unit stops itself when its device is pulled out, on a thread that holds the lock of
//! Core Audio. If the program stops any stream in the same moment, both wait for each other for
//! ever: each has the lock that the other one wants. Or macOS asks for access to the system
//! audio, because the device is gone, and the thread waits for the answer. So the listeners here
//! only say what has happened, and the owner of the stream closes it.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::ptr::{NonNull, null};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::{Error, ErrorKind};
use objc2_core_audio::{
    AudioDeviceCreateIOProcID, AudioDeviceDestroyIOProcID, AudioDeviceIOProcID, AudioDeviceStart,
    AudioDeviceStop, AudioObjectAddPropertyListener, AudioObjectGetPropertyDataSize, AudioObjectID,
    AudioObjectPropertyAddress, AudioObjectRemovePropertyListener, AudioObjectSetPropertyData,
    kAudioDeviceProcessorOverload, kAudioDevicePropertyBufferFrameSize,
    kAudioDevicePropertyDeviceIsAlive, kAudioDevicePropertyIOProcStreamUsage,
    kAudioDevicePropertyNominalSampleRate, kAudioDevicePropertyStreams,
    kAudioDevicePropertyUsesVariableBufferFrameSizes, kAudioHardwarePropertyDefaultOutputDevice,
    kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput,
    kAudioObjectPropertyScopeOutput, kAudioStreamPropertyVirtualFormat,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp, AudioTimeStampFlags,
    kAudioFormatFlagIsFloat, kAudioFormatLinearPCM,
};

use crate::devices::host_clock::{nanos_from_host, now_nanos};
use crate::devices::latency::{self, Direction, SYSTEM, address, read};

/// What Moss asks for at most. Some devices have no smaller buffer.
const MOST_FRAMES: u32 = 1024;
/// How long to wait for a callback to end. It normally does within one buffer.
const CLOSING_TIMEOUT: Duration = Duration::from_millis(500);
const LISTENED: [(u32, ErrorKind); 4] = [
    (
        kAudioDevicePropertyDeviceIsAlive,
        ErrorKind::DeviceNotAvailable,
    ),
    (
        kAudioDevicePropertyNominalSampleRate,
        ErrorKind::StreamInvalidated,
    ),
    (kAudioDeviceProcessorOverload, ErrorKind::Xrun),
    (
        kAudioHardwarePropertyDefaultOutputDevice,
        ErrorKind::DeviceChanged,
    ),
];

/// Gets the buffers of all streams of the device, and when their first frame passes the
/// hardware. Returns `false` if they do not have the expected channels.
type Callback = Box<dyn FnMut(&[AudioBuffer], u64) -> bool + Send>;

struct Client {
    direction: Direction,
    /// `None` once the stream is closed.
    callback: Mutex<Option<Callback>>,
    on_error: Box<dyn Fn(ErrorKind) + Send + Sync>,
    /// Then nobody wants to know of errors any more.
    is_closed: AtomicBool,
}

impl Client {
    fn new(
        direction: Direction,
        callback: Callback,
        on_error: impl Fn(ErrorKind) + Send + Sync + 'static,
    ) -> Self {
        let callback = Mutex::new(Some(callback));
        // The first use of a lock can allocate, so not on the audio thread.
        drop(callback.lock());
        Self {
            direction,
            callback,
            on_error: Box::new(on_error),
            is_closed: AtomicBool::new(false),
        }
    }

    fn report(&self, kind: ErrorKind) {
        if !self.is_closed.load(Relaxed) {
            (self.on_error)(kind);
        }
    }
}

/// `frames` is the longest buffer.
fn hear(
    channels: usize,
    frames: usize,
    mut on_samples: impl FnMut(&[f32], u64) + Send + 'static,
) -> Callback {
    let mut whole = vec![0.0; frames * channels];
    Box::new(move |buffers, at| {
        let streams = buffers.iter().map(|buffer| {
            // SAFETY: Core Audio has filled them for this call.
            let samples: &[f32] = unsafe { samples(buffer) };
            (buffer.mNumberChannels as usize, samples)
        });
        let Some(length) = interleave(streams, channels, &mut whole) else {
            return false;
        };
        on_samples(&whole[..length], at);
        true
    })
}

fn play(channels: u32, mut fill: impl FnMut(&mut [f32], u64) + Send + 'static) -> Callback {
    Box::new(move |buffers, at| {
        for buffer in buffers {
            // SAFETY: they are to be filled in this call, and nobody else has them.
            unsafe { samples(buffer) }.fill(0.0);
        }
        match buffers.first() {
            Some(first) if first.mNumberChannels == channels => {
                // SAFETY: as above, and the loop is over.
                fill(unsafe { samples(first) }, at);
                true
            }
            _ => false,
        }
    })
}

/// Dropping it closes it. Do that soon after `on_error` has said that the device is lost.
pub(crate) struct DeviceStream {
    device: AudioObjectID,
    callback: AudioDeviceIOProcID,
    /// Core Audio has a pointer to it, for ever if the device has been pulled out.
    client: ManuallyDrop<Arc<Client>>,
    buffer_frames: u32,
    /// Whether it wants to know of another default output.
    is_default: bool,
}

impl DeviceStream {
    /// All channels interleaved, and when the first frame came out of the hardware, in
    /// nanoseconds of the host clock. Begins with [`play`](Self::play).
    pub fn input(
        id: &str,
        channels: u16,
        buffer_frames: u32,
        on_samples: impl FnMut(&[f32], u64) + Send + 'static,
        on_error: impl Fn(ErrorKind) + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        let device = latency::device_with_id(id).ok_or(ErrorKind::DeviceNotAvailable)?;
        let frames = largest_buffer(device).max(buffer_frames);
        let client = Client::new(
            Direction::Input,
            hear(channels.into(), frames as usize, on_samples),
            on_error,
        );
        Self::open(device, false, buffer_frames, client)
    }

    /// The channels of the first stream interleaved, to be filled, and when the first frame
    /// reaches the hardware. The other streams stay silent. If this is the output that is chosen
    /// in the system settings, `on_error` also says when another one is chosen there.
    pub fn output(
        id: &str,
        is_default: bool,
        channels: u16,
        buffer_frames: u32,
        fill: impl FnMut(&mut [f32], u64) + Send + 'static,
        on_error: impl Fn(ErrorKind) + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        let device = latency::device_with_id(id).ok_or(ErrorKind::DeviceNotAvailable)?;
        let client = Client::new(Direction::Output, play(channels.into(), fill), on_error);
        Self::open(device, is_default, buffer_frames, client)
    }

    fn open(
        device: AudioObjectID,
        is_default: bool,
        buffer_frames: u32,
        client: Client,
    ) -> Result<Self, Error> {
        if !has_float_samples(device, client.direction) {
            return Err(ErrorKind::UnsupportedConfig.into());
        }
        let size = address(
            kAudioDevicePropertyBufferFrameSize,
            kAudioObjectPropertyScopeGlobal,
        );
        // SAFETY: the property is a `u32`, which outlives the call.
        check(unsafe {
            AudioObjectSetPropertyData(
                device,
                NonNull::from(&size),
                0,
                null(),
                size_of::<u32>() as u32,
                NonNull::from(&buffer_frames).cast(),
            )
        })?;
        let mut stream = Self {
            device,
            callback: None,
            client: ManuallyDrop::new(Arc::new(client)),
            buffer_frames: read(device, size.mSelector, size.mScope).unwrap_or(buffer_frames),
            is_default,
        };
        // SAFETY: `client` lives until the callback is removed, or for ever.
        check(unsafe {
            AudioDeviceCreateIOProcID(
                device,
                Some(on_cycle),
                stream.client(),
                NonNull::from(&mut stream.callback),
            )
        })?;
        stream.use_one_direction()?;
        for (object, address) in stream.listened() {
            // SAFETY: as for the callback.
            check(unsafe {
                AudioObjectAddPropertyListener(
                    object,
                    NonNull::from(&address),
                    Some(on_change),
                    stream.client(),
                )
            })?;
        }
        Ok(stream)
    }

    fn listened(&self) -> impl Iterator<Item = (AudioObjectID, AudioObjectPropertyAddress)> {
        LISTENED.iter().filter_map(|(selector, kind)| {
            let object = match kind {
                ErrorKind::DeviceChanged => self.is_default.then_some(SYSTEM)?,
                _ => self.device,
            };
            Some((object, address(*selector, kAudioObjectPropertyScopeGlobal)))
        })
    }

    /// Without this, a stream that only plays would use the microphones of the device, too.
    fn use_one_direction(&self) -> Result<(), Error> {
        let Some(callback) = self.callback else {
            return Ok(());
        };
        let unused = match self.client.direction {
            Direction::Input => kAudioObjectPropertyScopeOutput,
            Direction::Output => kAudioObjectPropertyScopeInput,
        };
        let streams = count_streams(self.device, unused);
        if streams == 0 {
            return Ok(());
        }
        // An `AudioHardwareIOProcStreamUsage`: the callback, the number of streams as a `u32`, and
        // for each of them another one, 0 for off.
        let mut usage = vec![0_u64; 2 + streams / 2];
        usage[0] = callback as usize as u64;
        usage[1] = streams as u64;
        let size = size_of::<u64>() + size_of::<u32>() * (1 + streams);
        let address = address(kAudioDevicePropertyIOProcStreamUsage, unused);
        // SAFETY: `usage` has at least `size` bytes, and outlives the call.
        check(unsafe {
            AudioObjectSetPropertyData(
                self.device,
                NonNull::from(&address),
                0,
                null(),
                size as u32,
                NonNull::from(usage.as_mut_slice()).cast(),
            )
        })
    }

    pub fn play(&self) -> Result<(), Error> {
        // SAFETY: the callback belongs to this device.
        check(unsafe { AudioDeviceStart(self.device, self.callback) })
    }

    pub fn buffer_size(&self) -> Result<u32, Error> {
        Ok(self.buffer_frames)
    }

    /// Ends it for good and returns once the callback has ended. `false` if that never happens.
    pub fn pause(&self) -> bool {
        self.client.is_closed.store(true, Relaxed);
        // SAFETY: as in `play`. An error means that the device is gone.
        unsafe { AudioDeviceStop(self.device, self.callback) };
        // It can still be in a callback when the device has been pulled out.
        let deadline = Instant::now() + CLOSING_TIMEOUT;
        while Instant::now() < deadline {
            if let Ok(mut callback) = self.client.callback.try_lock() {
                callback.take();
                return true;
            }
            std::thread::sleep(Duration::from_micros(500));
        }
        false
    }

    fn is_alive(&self) -> bool {
        let is_alive = read(
            self.device,
            kAudioDevicePropertyDeviceIsAlive,
            kAudioObjectPropertyScopeGlobal,
        );
        is_alive == Some(1_u32)
    }

    fn client(&self) -> *mut c_void {
        Arc::as_ptr(&self.client).cast_mut().cast()
    }
}

impl Drop for DeviceStream {
    fn drop(&mut self) {
        if self.callback.is_none() {
            // SAFETY: nobody else has a pointer to it, and it is not used after this.
            unsafe { ManuallyDrop::drop(&mut self.client) };
            return;
        }
        let has_ended = self.pause();
        let mut is_listening = false;
        for (object, address) in self.listened() {
            // SAFETY: the same as when it was added.
            let is_removed = (object == SYSTEM || self.is_alive())
                && unsafe {
                    AudioObjectRemovePropertyListener(
                        object,
                        NonNull::from(&address),
                        Some(on_change),
                        self.client(),
                    )
                } == 0;
            is_listening |= !is_removed;
        }
        // It can be pulled out at any time, so the answer must be new.
        if !has_ended || !self.is_alive() {
            // The callback is gone with the device. To remove it nevertheless makes macOS ask for
            // access to the system audio, and this thread waits for the answer.
            return;
        }
        // SAFETY: if both are true, Core Audio has no pointer to `client` any more.
        unsafe {
            if AudioDeviceDestroyIOProcID(self.device, self.callback) == 0 && !is_listening {
                ManuallyDrop::drop(&mut self.client);
            }
        }
    }
}

/// The callback for each buffer, on the audio thread.
unsafe extern "C-unwind" fn on_cycle(
    _device: AudioObjectID,
    _now: NonNull<AudioTimeStamp>,
    input: NonNull<AudioBufferList>,
    input_time: NonNull<AudioTimeStamp>,
    output: NonNull<AudioBufferList>,
    output_time: NonNull<AudioTimeStamp>,
    client: *mut c_void,
) -> i32 {
    // SAFETY: it is freed only after the callback has been removed.
    let client = unsafe { &*client.cast::<Client>() };
    let (list, time) = match client.direction {
        Direction::Input => (input.as_ptr(), input_time),
        Direction::Output => (output.as_ptr(), output_time),
    };
    // SAFETY: Core Audio gives a list of this length and a time, both for the whole call.
    let (buffers, time) = unsafe {
        let first = (&raw const (*list).mBuffers).cast::<AudioBuffer>();
        let count = (*list).mNumberBuffers as usize;
        (std::slice::from_raw_parts(first, count), time.as_ref())
    };
    let at = match time.mFlags.contains(AudioTimeStampFlags::HostTimeValid) {
        true => nanos_from_host(time.mHostTime),
        false => now_nanos(),
    };
    // Somebody else has it only while the stream closes.
    if let Ok(mut callback) = client.callback.try_lock()
        && let Some(callback) = callback.as_mut()
        && !callback(buffers, at)
    {
        client.report(ErrorKind::StreamInvalidated);
    }
    0
}

/// Must not call Core Audio, whose lock this thread has. See the top of this file.
unsafe extern "C-unwind" fn on_change(
    _object: AudioObjectID,
    count: u32,
    addresses: NonNull<AudioObjectPropertyAddress>,
    client: *mut c_void,
) -> i32 {
    // SAFETY: `client` as in `on_cycle`, and Core Audio gives that many addresses.
    let (client, addresses) = unsafe {
        let addresses = std::slice::from_raw_parts(addresses.as_ptr(), count as usize);
        (&*client.cast::<Client>(), addresses)
    };
    for address in addresses {
        if let Some((_, kind)) = LISTENED.iter().find(|(it, _)| *it == address.mSelector) {
            client.report(*kind);
        }
    }
    0
}

/// # Safety
///
/// The buffer must have float samples that nobody else uses during `'a`.
unsafe fn samples<'a>(buffer: &AudioBuffer) -> &'a mut [f32] {
    let length = buffer.mDataByteSize as usize / size_of::<f32>();
    match buffer.mData.is_null() {
        true => &mut [],
        // SAFETY: the caller promises it.
        false => unsafe { std::slice::from_raw_parts_mut(buffer.mData.cast(), length) },
    }
}

/// Puts the channels of all streams side by side, and returns how many samples these are.
/// `None` if the streams do not have as many channels as before, or more frames than expected.
fn interleave<'a>(
    streams: impl Iterator<Item = (usize, &'a [f32])>,
    channels: usize,
    whole: &mut [f32],
) -> Option<usize> {
    let mut place = 0;
    let mut frames = None;
    for (count, samples) in streams {
        if place == channels {
            break;
        }
        let length = samples.len().checked_div(count)?;
        if *frames.get_or_insert(length) != length || place + count > channels {
            return None;
        }
        let whole = whole.get_mut(..length * channels)?;
        for (frame, samples) in (whole.chunks_exact_mut(channels)).zip(samples.chunks_exact(count))
        {
            frame[place..place + count].copy_from_slice(samples);
        }
        place += count;
    }
    (place == channels).then_some(frames? * channels)
}

/// Always, except while another program plays an encoded stream there.
fn has_float_samples(device: AudioObjectID, direction: Direction) -> bool {
    let scope = match direction {
        Direction::Input => kAudioObjectPropertyScopeInput,
        Direction::Output => kAudioObjectPropertyScopeOutput,
    };
    read::<u32>(device, kAudioDevicePropertyStreams, scope)
        .and_then(|stream| {
            read::<AudioStreamBasicDescription>(
                stream,
                kAudioStreamPropertyVirtualFormat,
                kAudioObjectPropertyScopeGlobal,
            )
        })
        .is_some_and(|format| {
            format.mFormatID == kAudioFormatLinearPCM
                && format.mFormatFlags & kAudioFormatFlagIsFloat != 0
                && format.mBitsPerChannel == 32
        })
}

fn largest_buffer(device: AudioObjectID) -> u32 {
    let varies = read(
        device,
        kAudioDevicePropertyUsesVariableBufferFrameSizes,
        kAudioObjectPropertyScopeGlobal,
    );
    MOST_FRAMES.max(varies.unwrap_or(0))
}

fn count_streams(device: AudioObjectID, scope: u32) -> usize {
    let address = address(kAudioDevicePropertyStreams, scope);
    let mut size = 0;
    // SAFETY: both outlive the call.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            device,
            NonNull::from(&address),
            0,
            null(),
            NonNull::from(&mut size),
        )
    };
    match status {
        0 => size as usize / size_of::<AudioObjectID>(),
        _ => 0,
    }
}

fn check(status: i32) -> Result<(), Error> {
    match status {
        0 => Ok(()),
        status => Err(Error::with_message(
            ErrorKind::BackendError,
            format!("macOS refused it (error {status})"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};

    use super::*;

    #[repr(C)]
    struct TwoStreams {
        count: u32,
        buffers: [AudioBuffer; 2],
    }

    /// One callback for two streams with these samples.
    fn cycle(client: &Client, streams: [(u32, &mut [f32]); 2]) {
        let buffers = streams.map(|(channels, samples)| AudioBuffer {
            mNumberChannels: channels,
            mDataByteSize: size_of_val(samples) as u32,
            mData: samples.as_mut_ptr().cast(),
        });
        let mut list = TwoStreams { count: 2, buffers };
        // SAFETY: all of it is numbers.
        let mut time: AudioTimeStamp = unsafe { std::mem::zeroed() };
        time.mFlags = AudioTimeStampFlags::HostTimeValid;
        time.mHostTime = 1_000;
        let (list, time) = (NonNull::from(&mut list).cast(), NonNull::from(&mut time));
        let client = std::ptr::from_ref(client).cast_mut().cast();
        // SAFETY: everything outlives the call, and the list has as many buffers as it says.
        unsafe { on_cycle(0, time, list, time, list, time, client) };
    }

    fn change(client: &Client, selector: u32) {
        let mut address = address(selector, kAudioObjectPropertyScopeGlobal);
        let client = std::ptr::from_ref(client).cast_mut().cast();
        // SAFETY: this is one address, and everything outlives the call.
        unsafe { on_change(0, 1, NonNull::from(&mut address), client) };
    }

    fn client(direction: Direction, callback: Callback) -> (Client, Receiver<ErrorKind>) {
        let (errors_in, errors) = channel();
        let client = Client::new(direction, callback, move |kind| {
            errors_in.send(kind).unwrap()
        });
        (client, errors)
    }

    #[test]
    fn the_first_stream_plays_and_the_others_are_silent() {
        let fill = play(2, |samples, at| {
            assert_eq!(at, nanos_from_host(1_000));
            assert!(samples.iter().all(|sample| *sample == 0.0));
            samples.fill(0.5);
        });
        let (client, errors) = client(Direction::Output, fill);
        let (mut first, mut second) = ([9.0; 8], [9.0; 4]);
        cycle(&client, [(2, &mut first), (1, &mut second)]);
        assert_eq!((first, second), ([0.5; 8], [0.0; 4]));
        assert_eq!(errors.try_iter().count(), 0);
        // Another program has changed the streams.
        cycle(&client, [(1, &mut second), (2, &mut first)]);
        assert_eq!((first, second), ([0.0; 8], [0.0; 4]));
        assert_eq!(errors.try_recv(), Ok(ErrorKind::StreamInvalidated));
    }

    #[test]
    fn all_streams_are_heard_until_they_change() {
        let (heard_in, heard) = channel();
        let on_samples = move |samples: &[f32], at| heard_in.send((samples.to_vec(), at)).unwrap();
        let (client, errors) = client(Direction::Input, hear(3, 2, on_samples));
        let (mut pair, mut single) = ([1.0, 2.0, 11.0, 12.0], [3.0, 13.0]);
        cycle(&client, [(2, &mut pair), (1, &mut single)]);
        let samples = vec![1.0, 2.0, 3.0, 11.0, 12.0, 13.0];
        assert_eq!(heard.try_recv(), Ok((samples, nanos_from_host(1_000))));
        assert_eq!(errors.try_iter().count(), 0);
        cycle(&client, [(1, &mut single.clone()), (1, &mut single)]);
        assert_eq!(heard.try_iter().count(), 0);
        assert_eq!(errors.try_recv(), Ok(ErrorKind::StreamInvalidated));
    }

    #[test]
    fn a_lost_device_is_reported_until_the_stream_is_closed() {
        let (client, errors) = client(Direction::Output, play(1, |samples, _| samples.fill(0.5)));
        for (selector, kind) in LISTENED {
            change(&client, selector);
            assert_eq!(errors.try_recv(), Ok(kind));
        }
        change(&client, kAudioDevicePropertyStreams);
        assert_eq!(errors.try_iter().count(), 0);

        client.is_closed.store(true, Relaxed);
        client.callback.lock().unwrap().take();
        change(&client, kAudioDevicePropertyDeviceIsAlive);
        cycle(&client, [(2, &mut [9.0; 4]), (1, &mut [9.0; 2])]);
        assert_eq!(errors.try_iter().count(), 0);
    }

    #[test]
    fn a_device_that_is_not_there_cannot_be_opened() {
        let input = DeviceStream::input("Moss: no such device", 2, 256, |_, _| {}, |_| {});
        let kind = input.err().map(|error| error.kind());
        assert_eq!(kind, Some(ErrorKind::DeviceNotAvailable));
    }

    #[test]
    fn the_streams_of_a_device_become_one() {
        let mut whole = [9.0; 12];
        let (left, right) = ([1.0, 2.0, 11.0, 12.0], [3.0, 13.0]);
        let streams = || [(2, &left[..]), (1, &right[..])].into_iter();
        assert_eq!(interleave(streams(), 3, &mut whole), Some(6));
        assert_eq!(whole[..7], [1.0, 2.0, 3.0, 11.0, 12.0, 13.0, 9.0]);
        // The first stream alone.
        assert_eq!(interleave(streams(), 2, &mut whole), Some(4));
        assert_eq!(whole[..4], left);
    }

    #[test]
    fn other_channels_or_a_longer_buffer_are_refused() {
        let (long, short) = ([0.5; 8], [0.5; 3]);
        let mut whole = [0.0; 12];
        let mut length = |streams: &[(usize, &[f32])], channels| {
            interleave(streams.iter().copied(), channels, &mut whole)
        };
        assert_eq!(length(&[(2, &long)], 3), None, "a stream is missing");
        assert_eq!(length(&[(2, &long), (2, &long)], 3), None);
        assert_eq!(length(&[(2, &long), (1, &short)], 3), None);
        assert_eq!(length(&[(0, &[])], 1), None);
        assert_eq!(length(&[], 1), None);
        assert_eq!(length(&[(2, &long), (2, &long)], 4), None, "no room");
        assert_eq!(length(&[(2, &[])], 2), Some(0));
    }
}
