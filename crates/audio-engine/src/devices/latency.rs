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
use objc2_core_audio_types::AudioStreamBasicDescription;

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

pub(super) const SYSTEM: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;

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
pub(super) fn device_with_id(id: &str) -> Option<AudioObjectID> {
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

/// The types of the properties read here.
///
/// # Safety
///
/// Any bit pattern must be a valid value.
pub(super) unsafe trait Number {}
// SAFETY: they are numbers, or have nothing else in them.
unsafe impl Number for u32 {}
unsafe impl Number for f64 {}
unsafe impl Number for AudioStreamBasicDescription {}

pub(super) fn address(selector: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    }
}

/// Reads a number, or the first of a list of numbers.
pub(super) fn read<T: Number>(object: AudioObjectID, selector: u32, scope: u32) -> Option<T> {
    read_qualified(object, selector, scope, None)
}

/// The same for a property that needs a string to say what is asked for.
fn read_qualified<T: Number>(
    object: AudioObjectID,
    selector: u32,
    scope: u32,
    string: Option<&*const c_void>,
) -> Option<T> {
    let address = address(selector, scope);
    // SAFETY: see `Number`.
    let mut value: T = unsafe { std::mem::zeroed() };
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
            assert!(!feedback_risk(id, id));
        }
    }
}

#[derive(Default)]
struct Port {
    transport: Option<u32>,
    source: Option<u32>,
    terminal: Option<u32>,
}

fn port(id: &str, scope: u32) -> Port {
    use objc2_core_audio::{
        kAudioDevicePropertyDataSource, kAudioDevicePropertyTransportType,
        kAudioStreamPropertyTerminalType,
    };
    let Some(device) = device_with_id(id) else {
        return Port::default();
    };
    let global = kAudioObjectPropertyScopeGlobal;
    let stream = read(device, kAudioDevicePropertyStreams, scope);
    Port {
        transport: read(device, kAudioDevicePropertyTransportType, global),
        source: read(device, kAudioDevicePropertyDataSource, scope),
        terminal: stream.and_then(|s| read(s, kAudioStreamPropertyTerminalType, global)),
    }
}

fn could_feed_back(input: Port, output: Port) -> bool {
    use objc2_core_audio::{
        kAudioDeviceTransportTypeBuiltIn as BUILT_IN, kAudioStreamTerminalTypeHeadsetMicrophone,
        kAudioStreamTerminalTypeLine,
    };
    // If the built-in route is ambiguous, wait for explicit permission.
    if [input.transport, output.transport]
        .into_iter()
        .flatten()
        .any(|t| t != 0 && t != BUILT_IN)
    {
        return false;
    }
    if input.terminal == Some(kAudioStreamTerminalTypeLine)
        || input.terminal == Some(kAudioStreamTerminalTypeHeadsetMicrophone)
    {
        return false;
    }
    is_speaker(&output).unwrap_or(true)
}

/// `None` if the output does not say what is connected to it.
fn is_speaker(output: &Port) -> Option<bool> {
    use objc2_core_audio::{
        kAudioStreamTerminalTypeHeadphones as HEADPHONES, kAudioStreamTerminalTypeLine as LINE,
        kAudioStreamTerminalTypeSpeaker as SPEAKER,
    };
    match output.source.map(u32::to_be_bytes).as_ref() {
        Some(b"ispk") => return Some(true),
        Some(b"hdpn") => return Some(false),
        _ => {}
    }
    match output.terminal {
        Some(SPEAKER) => Some(true),
        Some(HEADPHONES | LINE) => Some(false),
        _ => None,
    }
}

fn is_own_speaker(output: &Port) -> bool {
    output.transport == Some(objc2_core_audio::kAudioDeviceTransportTypeBuiltIn)
        && is_speaker(output) == Some(true)
}

/// Whether this output is known to be the Mac's own speakers. Then a microphone in
/// the room also hears what is played, whatever microphone it is. No device is
/// opened to find out.
pub fn plays_on_speakers(output_id: &str) -> bool {
    is_own_speaker(&port(output_id, kAudioObjectPropertyScopeOutput))
}

pub(crate) fn feedback_risk(input: &str, output: &str) -> bool {
    // A device that has just been pulled out hears nothing, and says nothing about itself.
    has_input(input)
        && could_feed_back(
            port(input, kAudioObjectPropertyScopeInput),
            port(output, kAudioObjectPropertyScopeOutput),
        )
}

/// Whether the device with this id can be opened now.
pub fn has_input(id: &str) -> bool {
    of_device(Some(id), Direction::Input).is_some()
}

/// The same for an output.
pub(crate) fn has_output(id: &str) -> bool {
    of_device(Some(id), Direction::Output).is_some()
}

/// Estimate before an input is open, without starting it.
pub fn input_delay(id: Option<&str>, frames: u32) -> Option<Duration> {
    let device = of_device(id, Direction::Input)?;
    let buffer = Duration::from_secs_f64(f64::from(frames) / device.sample_rate.max(1.));
    Some(device.beyond_timestamp + device.safety_offset + buffer)
}

#[test]
fn only_the_mac_microphone_and_speakers_need_permission() {
    use objc2_core_audio::*;
    let built_in = || Port {
        transport: Some(kAudioDeviceTransportTypeBuiltIn),
        ..Port::default()
    };
    let mic = || Port {
        terminal: Some(kAudioStreamTerminalTypeMicrophone),
        ..built_in()
    };
    let speakers = || Port {
        terminal: Some(kAudioStreamTerminalTypeSpeaker),
        ..built_in()
    };
    let usb = || Port {
        transport: Some(kAudioDeviceTransportTypeUSB),
        ..Port::default()
    };
    assert!(could_feed_back(mic(), speakers()));
    assert!(could_feed_back(mic(), built_in()));
    assert!(!could_feed_back(
        mic(),
        Port {
            source: Some(u32::from_be_bytes(*b"hdpn")),
            ..built_in()
        }
    ));
    assert!(!could_feed_back(
        mic(),
        Port {
            terminal: Some(kAudioStreamTerminalTypeHeadphones),
            ..built_in()
        }
    ));
    assert!(!could_feed_back(mic(), usb()));
    assert!(!could_feed_back(usb(), speakers()));
}

#[test]
fn only_what_is_known_to_be_the_speakers_of_the_mac_plays_on_them() {
    use objc2_core_audio::*;
    let output = |transport, source: Option<&[u8; 4]>, terminal| {
        is_own_speaker(&Port {
            transport: Some(transport),
            source: source.map(|source| u32::from_be_bytes(*source)),
            terminal,
        })
    };
    let built_in = kAudioDeviceTransportTypeBuiltIn;
    let speaker = Some(kAudioStreamTerminalTypeSpeaker);
    assert!(output(built_in, Some(b"ispk"), None));
    assert!(output(built_in, None, speaker));
    // Headphones in the same device.
    assert!(!output(built_in, Some(b"hdpn"), speaker));
    let headphones = Some(kAudioStreamTerminalTypeHeadphones);
    assert!(!output(built_in, None, headphones));
    assert!(!output(built_in, None, None));
    assert!(!output(kAudioDeviceTransportTypeUSB, None, speaker));
    assert!(!output(kAudioDeviceTransportTypeBluetooth, None, speaker));
    // No device at all.
    assert!(!plays_on_speakers(""));
    assert!(!plays_on_speakers("Moss: no such device"));
}
