//! Device latency, read from CoreAudio because cpal does not report all of it.

use std::ffi::c_void;
use std::ptr::{NonNull, null};
use std::time::Duration;

use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectID, AudioObjectPropertyAddress,
    kAudioDevicePropertyLatency, kAudioDevicePropertyNominalSampleRate,
    kAudioDevicePropertySafetyOffset, kAudioDevicePropertyStreams,
    kAudioHardwarePropertyDefaultInputDevice, kAudioHardwarePropertyDefaultOutputDevice,
    kAudioHardwarePropertyTranslateUIDToDevice, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput,
    kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject, kAudioStreamPropertyLatency,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Direction {
    Input,
    Output,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DeviceLatency {
    /// The device's own rate. After the default output has changed, it can
    /// differ from the rate of the stream.
    pub sample_rate: f64,
    /// Between the hardware timestamp of a buffer and the sound: how much later an
    /// output is heard, or how much earlier an input has happened.
    pub beyond_timestamp: Duration,
    /// Extra margin CoreAudio keeps between a callback and the hardware.
    pub safety_offset: Duration,
}

/// Latency of a device, or of the default one if `id` is `None`. Zero where the
/// device reports none. `None` if there is no such device.
pub(crate) fn of_device(id: Option<&str>, direction: Direction) -> Option<DeviceLatency> {
    let (default, scope) = match direction {
        Direction::Input => (
            kAudioHardwarePropertyDefaultInputDevice,
            kAudioObjectPropertyScopeInput,
        ),
        Direction::Output => (
            kAudioHardwarePropertyDefaultOutputDevice,
            kAudioObjectPropertyScopeOutput,
        ),
    };
    let device = match id {
        Some(id) => device_with_id(id)?,
        None => read(SYSTEM, default, kAudioObjectPropertyScopeGlobal)?,
    };
    let sample_rate: f64 = read(
        device,
        kAudioDevicePropertyNominalSampleRate,
        kAudioObjectPropertyScopeGlobal,
    )?;
    let of_device = |selector| read::<u32>(device, selector, scope).unwrap_or(0);
    // Reads the first stream only, the one cpal plays through.
    let stream = read(device, kAudioDevicePropertyStreams, scope)
        .and_then(|stream| {
            read::<u32>(
                stream,
                kAudioStreamPropertyLatency,
                kAudioObjectPropertyScopeGlobal,
            )
        })
        .unwrap_or(0);
    let seconds = |frames: u32| Duration::from_secs_f64(f64::from(frames) / sample_rate.max(1.0));
    Some(DeviceLatency {
        sample_rate,
        beyond_timestamp: seconds(of_device(kAudioDevicePropertyLatency).saturating_add(stream)),
        safety_offset: seconds(of_device(kAudioDevicePropertySafetyOffset)),
    })
}

const SYSTEM: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithBytes(
        allocator: *const c_void,
        bytes: *const u8,
        length: isize,
        encoding: u32,
        is_external: u8,
    ) -> *const c_void;
    fn CFRelease(object: *const c_void);
}
const UTF8: u32 = 0x0800_0100;

/// cpal knows the unique name of a device, but hides its number.
fn device_with_id(id: &str) -> Option<AudioObjectID> {
    // SAFETY: the bytes are valid for the call, which copies them.
    let string =
        unsafe { CFStringCreateWithBytes(null(), id.as_ptr(), id.len() as isize, UTF8, 0) };
    if string.is_null() {
        return None;
    }
    let device = read_qualified(
        SYSTEM,
        kAudioHardwarePropertyTranslateUIDToDevice,
        kAudioObjectPropertyScopeGlobal,
        Some(&string),
    );
    // SAFETY: this is the reference that was created above.
    unsafe { CFRelease(string) };
    // Zero means that there is no such device.
    device.filter(|device| *device != 0)
}

/// The types of the properties read here. Any bit pattern is a valid number.
trait Number: Default {}
impl Number for u32 {}
impl Number for f64 {}

/// Reads a number, or the first of a list of numbers.
fn read<T: Number>(object: AudioObjectID, selector: u32, scope: u32) -> Option<T> {
    read_qualified(object, selector, scope, None)
}

/// The same for a property that needs a string to say what is asked for.
fn read_qualified<T: Number>(
    object: AudioObjectID,
    selector: u32,
    scope: u32,
    string: Option<&*const c_void>,
) -> Option<T> {
    let address = AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut value = T::default();
    let mut size = size_of::<T>() as u32;
    let (qualifier, qualifier_size) = match string {
        Some(string) => (
            std::ptr::from_ref(string).cast::<c_void>(),
            size_of::<*const c_void>() as u32,
        ),
        None => (null(), 0),
    };
    // SAFETY: CoreAudio writes at most `size` bytes to `value`, and reads
    // `qualifier_size` bytes from the qualifier. All of them outlive the call.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            qualifier_size,
            qualifier,
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    (status == 0 && size == size_of::<T>() as u32).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_no_device_with_an_invented_name() {
        for id in ["", "Moss: no such device", "\u{1F3B9}"] {
            assert_eq!(of_device(Some(id), Direction::Output), None);
        }
    }
}
