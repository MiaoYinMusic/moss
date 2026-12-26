//! What people say to each other while they work on a song. Sound goes in and
//! comes out in frames of 20 ms. The devices and the network are elsewhere.

mod gate;
mod jitter_buffer;
#[cfg_attr(not(target_os = "macos"), path = "opus/linux.rs")]
mod opus;
mod remote_voice;

pub use gate::Gate;
pub use opus::{CodecError, Encoder};
pub use remote_voice::RemoteVoice;

/// Samples per second, mono.
pub const RATE: u32 = 48_000;
/// Samples in a frame of 20 ms.
pub const FRAME: usize = 960;

/// Below this level, in dB of full scale, nobody speaks.
const SILENCE: f32 = -50.;

/// The level in dB of full scale.
fn level(samples: &[f32; FRAME]) -> f32 {
    let power = samples.iter().map(|x| x * x).sum::<f32>() / FRAME as f32;
    10. * power.log10()
}

#[cfg(test)]
mod tests;
