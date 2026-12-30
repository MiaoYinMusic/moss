//! A PipeWire-shaped host for tests: the devices it lists are made up, and its
//! streams play only what a test asks for. Installed per thread, so tests in parallel
//! do not see each other's devices.

use std::cell::RefCell;
use std::fmt;

use cpal::platform::CustomHost;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    Data, DeviceDescription, DeviceDescriptionBuilder, DeviceDirection, DeviceId, Error, ErrorKind,
    FrameCount, HostId, InputCallbackInfo, OutputCallbackInfo, OutputStreamTimestamp, SampleFormat,
    StreamConfig, StreamInstant, SupportedBufferSize, SupportedStreamConfig,
    SupportedStreamConfigRange,
};

type OutputCallback = Box<dyn FnMut(&mut Data, &OutputCallbackInfo) + Send>;

thread_local! {
    static DEVICES: RefCell<Option<Vec<FakeDevice>>> = const { RefCell::new(None) };
    /// Of the output that was opened last.
    static OUTPUT: RefCell<Option<OutputCallback>> = const { RefCell::new(None) };
}

/// The id of a device that is listed, but that another program keeps for itself.
pub(crate) const BUSY: &str = "alsa_output.busy";

/// Lists the three stand-ins that cpal always lists, then `nodes` by id and
/// direction, until the guard is dropped.
#[must_use]
pub(crate) fn install(nodes: &[(&str, DeviceDirection)]) -> Installed {
    let stand_ins = [
        ("sink_default", DeviceDirection::Duplex),
        ("input_default", DeviceDirection::Input),
        ("output_default", DeviceDirection::Output),
    ];
    let devices = (stand_ins.iter().chain(nodes))
        .map(|(id, direction)| FakeDevice {
            id: (*id).to_owned(),
            direction: *direction,
        })
        .collect();
    DEVICES.with(|devices_now| *devices_now.borrow_mut() = Some(devices));
    Installed
}

pub(crate) struct Installed;

impl Drop for Installed {
    fn drop(&mut self) {
        DEVICES.with(|devices| *devices.borrow_mut() = None);
        OUTPUT.with(|output| *output.borrow_mut() = None);
    }
}

/// Asks the output that was opened last for a buffer, as PipeWire does: `at` is when the cycle
/// begins, and `delay` how long the sound takes from there to the device, both in nanoseconds.
pub(crate) fn play_a_buffer(at: u64, delay: u64) {
    let timestamp = OutputStreamTimestamp {
        callback: StreamInstant::from_nanos(at),
        playback: StreamInstant::from_nanos(at + delay),
    };
    let mut samples = vec![0f32; 2 * BUFFER_FRAMES as usize];
    let (start, length) = (samples.as_mut_ptr().cast(), samples.len());
    // SAFETY: these are as many samples of this format, and nobody else has them.
    let mut data = unsafe { Data::from_parts(start, length, SampleFormat::F32) };
    OUTPUT.with(|output| {
        let mut output = output.borrow_mut();
        let callback = output.as_mut().expect("an open output");
        callback(&mut data, &OutputCallbackInfo::new(timestamp));
    });
}

pub(super) fn installed() -> Option<cpal::Host> {
    let devices = DEVICES.with(|devices| devices.borrow().clone())?;
    Some(CustomHost::from_host(FakeHost(devices)).into())
}

#[derive(Clone)]
struct FakeHost(Vec<FakeDevice>);

impl FakeHost {
    fn by_id(&self, id: &str) -> Option<FakeDevice> {
        self.0.iter().find(|device| device.id == id).cloned()
    }
}

impl HostTrait for FakeHost {
    type Device = FakeDevice;
    type Devices = std::vec::IntoIter<FakeDevice>;

    fn is_available() -> bool {
        true
    }

    fn devices(&self) -> Result<Self::Devices, Error> {
        Ok(self.0.clone().into_iter())
    }

    fn default_input_device(&self) -> Option<FakeDevice> {
        self.by_id("input_default")
    }

    /// Like PipeWire's, there whether or not anything can be heard.
    fn default_output_device(&self) -> Option<FakeDevice> {
        self.by_id("output_default")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct FakeDevice {
    id: String,
    direction: DeviceDirection,
}

impl fmt::Display for FakeDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.id)
    }
}

const RATE: u32 = 48_000;
const BUFFER_FRAMES: FrameCount = 256;
const BUFFER: SupportedBufferSize = SupportedBufferSize::Range {
    min: 32,
    max: 4_096,
};

impl FakeDevice {
    fn configs(&self, is_open: bool) -> std::vec::IntoIter<SupportedStreamConfigRange> {
        let range = SupportedStreamConfigRange::new(2, RATE, RATE, BUFFER, SampleFormat::F32);
        let configs = if is_open { vec![range] } else { Vec::new() };
        configs.into_iter()
    }

    fn config(&self, is_open: bool) -> Result<SupportedStreamConfig, Error> {
        if !is_open {
            return Err(Error::new(ErrorKind::UnsupportedOperation));
        }
        Ok(SupportedStreamConfig::new(
            2,
            RATE,
            BUFFER,
            SampleFormat::F32,
        ))
    }

    fn records(&self) -> bool {
        matches!(
            self.direction,
            DeviceDirection::Input | DeviceDirection::Duplex
        )
    }

    fn plays(&self) -> bool {
        matches!(
            self.direction,
            DeviceDirection::Output | DeviceDirection::Duplex
        )
    }
}

impl DeviceTrait for FakeDevice {
    type SupportedInputConfigs = std::vec::IntoIter<SupportedStreamConfigRange>;
    type SupportedOutputConfigs = std::vec::IntoIter<SupportedStreamConfigRange>;
    type Stream = FakeStream;

    fn description(&self) -> Result<DeviceDescription, Error> {
        Ok(DeviceDescriptionBuilder::new(&self.id)
            .direction(self.direction)
            .build())
    }

    fn id(&self) -> Result<DeviceId, Error> {
        Ok(DeviceId::new(HostId::Custom, &self.id))
    }

    fn supported_input_configs(&self) -> Result<Self::SupportedInputConfigs, Error> {
        Ok(self.configs(self.records()))
    }

    fn supported_output_configs(&self) -> Result<Self::SupportedOutputConfigs, Error> {
        Ok(self.configs(self.plays()))
    }

    fn default_input_config(&self) -> Result<SupportedStreamConfig, Error> {
        self.config(self.records())
    }

    fn default_output_config(&self) -> Result<SupportedStreamConfig, Error> {
        self.config(self.plays())
    }

    fn build_input_stream_raw<D, E>(
        &self,
        _: StreamConfig,
        _: SampleFormat,
        _: D,
        _: E,
        _: Option<std::time::Duration>,
    ) -> Result<FakeStream, Error>
    where
        D: FnMut(&Data, &InputCallbackInfo) + Send + 'static,
        E: FnMut(Error) + Send + 'static,
    {
        Ok(FakeStream)
    }

    fn build_output_stream_raw<D, E>(
        &self,
        _: StreamConfig,
        _: SampleFormat,
        callback: D,
        _: E,
        _: Option<std::time::Duration>,
    ) -> Result<FakeStream, Error>
    where
        D: FnMut(&mut Data, &OutputCallbackInfo) + Send + 'static,
        E: FnMut(Error) + Send + 'static,
    {
        if self.id == BUSY {
            return Err(Error::new(ErrorKind::DeviceBusy));
        }
        OUTPUT.with(|output| *output.borrow_mut() = Some(Box::new(callback)));
        Ok(FakeStream)
    }
}

/// Calls back only in [`play_a_buffer`].
struct FakeStream;

impl StreamTrait for FakeStream {
    fn play(&self) -> Result<(), Error> {
        Ok(())
    }

    fn pause(&self) -> Result<(), Error> {
        Ok(())
    }

    fn buffer_size(&self) -> Result<FrameCount, Error> {
        Ok(BUFFER_FRAMES)
    }

    fn now(&self) -> StreamInstant {
        StreamInstant::new(0, 0)
    }
}
