//! The audio inputs and outputs of this computer.

#[cfg_attr(target_os = "linux", path = "host_clock_linux.rs")]
pub(super) mod host_clock;
pub(super) mod input;
#[cfg_attr(target_os = "linux", path = "latency_linux.rs")]
pub(super) mod latency;
pub(super) mod monitor;
pub(super) mod output;
pub(super) mod resample;

use std::fmt;

use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{Device, SupportedBufferSize};

use crate::devices::latency::Direction;

/// An audio input or output to choose from.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    /// Stays the same when the device is plugged in again, and between runs of the
    /// app. Save this in settings.
    pub id: String,
    pub name: String,
    pub channels: u16,
    /// The rate at which it runs now.
    pub sample_rate: f64,
    /// The rates that it offers, rising.
    pub sample_rates: Vec<f64>,
    /// Chosen in the system settings.
    pub is_default: bool,
}

#[derive(Debug)]
pub enum EngineError {
    NoOutputDevice,
    NoInputDevice,
    /// The device that was asked for is not there.
    NotConnected,
    /// The input has fewer channels than were asked for.
    NoSuchChannel {
        channels: u16,
    },
    Stream(cpal::Error),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoOutputDevice => {
                f.write_str("There is no audio output. Connect one, and Moss will use it.")
            }
            Self::NoInputDevice => {
                f.write_str("There is no audio input. Connect a microphone or an interface.")
            }
            Self::NotConnected => f.write_str(
                "The chosen audio device is not connected. Connect it or choose another one.",
            ),
            Self::NoSuchChannel { channels: 1 } => {
                f.write_str("This input has only one channel. Choose input 1 and a mono format.")
            }
            Self::NoSuchChannel { channels } => write!(
                f,
                "This input has only {channels} channels. Choose one of them."
            ),
            Self::Stream(error) => write!(f, "The audio device cannot be opened: {error}."),
        }
    }
}

impl std::error::Error for EngineError {}

impl From<cpal::Error> for EngineError {
    fn from(error: cpal::Error) -> Self {
        Self::Stream(error)
    }
}

/// All audio outputs that are connected now.
pub fn output_devices() -> Vec<DeviceInfo> {
    list(Direction::Output)
}

/// All audio inputs that are connected now. Does not open any of them, so macOS
/// does not ask for permission.
pub fn input_devices() -> Vec<DeviceInfo> {
    list(Direction::Input)
}

fn list(direction: Direction) -> Vec<DeviceInfo> {
    let default = find(None, direction).ok().and_then(|device| id_of(&device));
    let Ok(devices) = host().and_then(|host| Ok(host.devices()?)) else {
        return Vec::new();
    };
    devices
        .filter_map(|device| {
            let configs: Vec<_> = match direction {
                Direction::Input => device.supported_input_configs().ok()?.collect(),
                Direction::Output => device.supported_output_configs().ok()?.collect(),
            };
            let current = match direction {
                Direction::Input => device.default_input_config(),
                Direction::Output => device.default_output_config(),
            };
            let channels = configs.iter().map(|config| config.channels()).max()?;
            let mut sample_rates: Vec<_> = (configs.iter())
                .flat_map(|config| [config.min_sample_rate(), config.max_sample_rate()])
                .map(f64::from)
                .collect();
            sample_rates.sort_by(f64::total_cmp);
            sample_rates.dedup();
            let id = id_of(&device)?;
            (channels > 0).then_some(DeviceInfo {
                is_default: Some(&id) == default.as_ref(),
                id,
                name: name_of(&device)?,
                channels,
                sample_rate: current.ok()?.sample_rate().into(),
                sample_rates,
            })
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn host() -> Result<cpal::Host, EngineError> {
    Ok(cpal::default_host())
}

/// PipeWire only: cpal's default falls back to ALSA, whose timestamps are not on
/// the host clock.
#[cfg(target_os = "linux")]
fn host() -> Result<cpal::Host, EngineError> {
    Ok(cpal::host_from_id(cpal::HostId::PipeWire)?)
}

/// The device with this id, or the default one.
pub(crate) fn find(id: Option<&str>, direction: Direction) -> Result<Device, EngineError> {
    let host = host()?;
    let Some(id) = id else {
        return match direction {
            Direction::Input => host
                .default_input_device()
                .ok_or(EngineError::NoInputDevice),
            Direction::Output => default_output(&host),
        };
    };
    (host.devices()?)
        .find(|device| id_of(device).as_deref() == Some(id))
        .ok_or(EngineError::NotConnected)
}

#[cfg(target_os = "macos")]
fn default_output(host: &cpal::Host) -> Result<Device, EngineError> {
    (host.default_output_device()).ok_or(EngineError::NoOutputDevice)
}

/// cpal returns a default output even when PipeWire has nothing to play on, and
/// a stream on it plays into nothing.
#[cfg(target_os = "linux")]
fn default_output(host: &cpal::Host) -> Result<Device, EngineError> {
    let devices: Vec<_> = (host.devices()?)
        .filter_map(|device| Some((id_of(&device)?, device.description().ok()?.direction())))
        .collect();
    if !lists_an_output(&devices) {
        return Err(EngineError::NoOutputDevice);
    }
    (host.default_output_device()).ok_or(EngineError::NoOutputDevice)
}

/// The ids of the devices cpal makes up to follow PipeWire's defaults.
#[cfg(target_os = "linux")]
const STAND_INS: [&str; 3] = ["sink_default", "input_default", "output_default"];

/// Whether one of these devices, by id and direction, is a PipeWire node that
/// plays sound somewhere. cpal lists a sink as `Duplex`, because it can also be
/// recorded, and an application's playback stream as `Output`.
#[cfg(target_os = "linux")]
fn lists_an_output(devices: &[(impl AsRef<str>, cpal::DeviceDirection)]) -> bool {
    devices.iter().any(|(id, direction)| {
        *direction == cpal::DeviceDirection::Duplex && !STAND_INS.contains(&id.as_ref())
    })
}

/// `None` if there is no such device. Without any output, cpal still returns a
/// default device, and formatting that one with `to_string` would panic.
pub(crate) fn name_of(device: &Device) -> Option<String> {
    let description = device.description().ok()?;
    Some(description.name().to_owned())
}

pub(crate) fn id_of(device: &Device) -> Option<String> {
    Some(device.id().ok()?.id().to_owned())
}

/// The closest buffer size that the device can have.
pub(crate) fn allowed_buffer(wanted: u32, supported: SupportedBufferSize) -> u32 {
    let wanted = wanted.clamp(32, 1024);
    match supported {
        SupportedBufferSize::Range { min, max } if min <= max => wanted.clamp(min, max),
        _ => wanted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffers_stay_within_what_we_and_the_device_allow() {
        let range = |min, max| SupportedBufferSize::Range { min, max };
        assert_eq!(allowed_buffer(256, range(15, 4_096)), 256);
        assert_eq!(allowed_buffer(8, range(15, 4_096)), 32);
        assert_eq!(allowed_buffer(9_999, range(15, 4_096)), 1_024);
        assert_eq!(allowed_buffer(256, range(480, 480)), 480);
        assert_eq!(allowed_buffer(256, range(9, 1)), 256);
        assert_eq!(allowed_buffer(256, SupportedBufferSize::Unknown), 256);
    }

    #[test]
    fn an_unknown_device_is_an_error_that_tells_what_to_do() {
        let error = find(Some("Moss: no such device"), Direction::Output)
            .err()
            .unwrap();
        assert!(error.to_string().contains("not connected"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_a_sink_or_a_duplex_node_can_play() {
        use cpal::DeviceDirection::{Duplex, Input, Output};
        let stand_ins = [
            ("sink_default", Duplex),
            ("input_default", Input),
            ("output_default", Output),
        ];
        let cases = [
            (
                "source only",
                Some(("alsa_input.usb-mic.mono-fallback", Input)),
                false,
            ),
            ("stand-ins only", None, false),
            (
                "app stream only",
                Some(("cpal-playback-4242", Output)),
                false,
            ),
            (
                "one sink",
                Some(("alsa_output.pci-0000_01_00.1.hdmi-stereo", Duplex)),
                true,
            ),
            (
                "duplex node",
                Some(("alsa_card.usb-interface.pro-audio", Duplex)),
                true,
            ),
        ];
        for (case, node, plays) in cases {
            let mut devices = stand_ins.to_vec();
            devices.extend(node);
            assert_eq!(lists_an_output(&devices), plays, "{case}");
        }
    }
}
