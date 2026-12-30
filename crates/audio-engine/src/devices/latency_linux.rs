//! Device latency on Linux and Windows. Nobody can ask for it here. The callback of an output tells
//! it (see [`Shared::heard_after`](super::output::Shared::heard_after)), and that of an input is
//! unknown. No output is known to be the computer's own speakers, and none is known not to be.

use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Direction {
    Input,
    Output,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DeviceLatency {
    /// The device's own rate.
    pub sample_rate: f64,
    /// Between the hardware timestamp of a buffer and the sound: how much later an
    /// output is heard, or how much earlier an input has happened.
    pub beyond_timestamp: Duration,
    /// Extra margin kept between a callback and the hardware.
    pub safety_offset: Duration,
}

/// Always `None`: the latency is unknown.
pub(crate) fn of_device(_id: Option<&str>, _direction: Direction) -> Option<DeviceLatency> {
    None
}

/// Always `false`: no output is known to be the computer's own speakers.
pub fn plays_on_speakers(_output_id: &str) -> bool {
    false
}

/// Always `true`: any output may be a speaker, so whoever listens to an input has to decide, as on
/// a Mac with a device that it does not know.
pub(crate) fn feedback_risk(_input: &str, _output: &str) -> bool {
    true
}

/// Whether the device with this id can be opened now.
pub fn has_input(id: &str) -> bool {
    crate::devices::find(Some(id), Direction::Input).is_ok()
}

/// The same for an output.
pub(crate) fn has_output(id: &str) -> bool {
    crate::devices::find(Some(id), Direction::Output).is_ok()
}

/// Always `None` while the latency is unknown.
pub fn input_delay(_id: Option<&str>, _frames: u32) -> Option<Duration> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latency_and_the_route_are_unknown() {
        for direction in [Direction::Input, Direction::Output] {
            assert_eq!(of_device(None, direction), None);
            assert_eq!(of_device(Some("Moss: no such device"), direction), None);
        }
        assert!(!plays_on_speakers("Moss: no such device"));
        assert!(feedback_risk(
            "Moss: no such device",
            "Moss: no such device"
        ));
        assert_eq!(input_delay(None, 256), None);
    }

    #[test]
    fn an_input_that_is_not_there_cannot_be_opened() {
        assert!(!has_input("Moss: no such device"));
    }
}
