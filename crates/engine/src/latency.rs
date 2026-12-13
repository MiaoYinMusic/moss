//! Output latency, read from CoreAudio because cpal does not report all of it.

use std::ptr::{NonNull, null};
use std::time::Duration;

use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectID, AudioObjectPropertyAddress,
    kAudioDevicePropertyLatency, kAudioDevicePropertyNominalSampleRate,
    kAudioDevicePropertySafetyOffset, kAudioDevicePropertyStreams,
    kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject,
    kAudioStreamPropertyLatency,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DeviceLatency {
    /// The device's own rate. After the default output has changed, it can
    /// differ from the rate of the stream.
    pub sample_rate: f64,
    /// From the hardware timestamp of a buffer until it is heard.
    pub after_timestamp: Duration,
    /// Extra margin CoreAudio keeps between a callback and the hardware.
    pub safety_offset: Duration,
}

/// Latency of the default output device. Zero where the device reports none.
/// `None` if there is no device.
pub(crate) fn default_output() -> Option<DeviceLatency> {
    let device: AudioObjectID = read(
        kAudioObjectSystemObject as AudioObjectID,
        kAudioHardwarePropertyDefaultOutputDevice,
        kAudioObjectPropertyScopeGlobal,
    )?;
    let sample_rate: f64 = read(
        device,
        kAudioDevicePropertyNominalSampleRate,
        kAudioObjectPropertyScopeGlobal,
    )?;
    let of_device =
        |selector| read::<u32>(device, selector, kAudioObjectPropertyScopeOutput).unwrap_or(0);
    // Reads the first stream only, the one cpal plays through.
    let stream: u32 = read(
        device,
        kAudioDevicePropertyStreams,
        kAudioObjectPropertyScopeOutput,
    )
    .and_then(|stream| {
        read(
            stream,
            kAudioStreamPropertyLatency,
            kAudioObjectPropertyScopeGlobal,
        )
    })
    .unwrap_or(0);
    let seconds = |frames: u32| Duration::from_secs_f64(f64::from(frames) / sample_rate);
    Some(DeviceLatency {
        sample_rate,
        after_timestamp: seconds(of_device(kAudioDevicePropertyLatency) + stream),
        safety_offset: seconds(of_device(kAudioDevicePropertySafetyOffset)),
    })
}

/// The types of the properties read here. Any bit pattern is a valid number.
trait Number: Default {}
impl Number for u32 {}
impl Number for f64 {}

/// Reads a number, or the first of a list of numbers.
fn read<T: Number>(object: AudioObjectID, selector: u32, scope: u32) -> Option<T> {
    let address = AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut value = T::default();
    let mut size = size_of::<T>() as u32;
    // SAFETY: CoreAudio writes at most `size` bytes to `value`, and both
    // outlive the call.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    (status == 0 && size == size_of::<T>() as u32).then_some(value)
}
