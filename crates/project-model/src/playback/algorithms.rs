//! Which algorithm makes the sound of each of Moss's own devices.

use crate::Device;

/// Goes into the recipe of everything that is rendered with the device, so that a file with the
/// old sound is not taken for one with the new. `None` for what sounds as in 0.2.13. A number
/// goes up when the same settings sound different after a release.
pub(super) fn algorithm_of(device: &Device) -> Option<u8> {
    match device {
        // The Drums.
        Device::Instrument { number: 1, .. } => Some(2),
        _ => None,
    }
}
