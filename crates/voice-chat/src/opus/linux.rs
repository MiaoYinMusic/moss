//! No Opus codec on Linux and Windows yet: an encoder or decoder can't be made.

use std::convert::Infallible;
use std::fmt;

use crate::FRAME;

/// No packet of one frame is longer.
pub(crate) const MAX_PACKET: usize = 1275;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodecError(pub i32);

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match cfg!(windows) {
            true => "Voice calls are not available on Windows yet.",
            false => "Voice calls are not available on Linux yet.",
        })
    }
}

impl std::error::Error for CodecError {}

pub struct Encoder(Infallible);

impl Encoder {
    pub fn new() -> Result<Self, CodecError> {
        Err(CodecError(0))
    }

    /// Replaces what is in `packet`.
    pub fn encode(
        &mut self,
        _samples: &[f32; FRAME],
        _packet: &mut Vec<u8>,
    ) -> Result<(), CodecError> {
        match self.0 {}
    }
}

pub(crate) struct Decoder(Infallible);

impl Decoder {
    pub fn new() -> Result<Self, CodecError> {
        Err(CodecError(0))
    }

    /// An empty packet continues the sound over a lost one.
    pub fn decode(&mut self, _packet: &[u8], _out: &mut [f32; FRAME]) -> Result<(), CodecError> {
        match self.0 {}
    }
}
