//! Opus for speech, with the codec that is part of macOS.

use std::ffi::c_void;
use std::fmt;
use std::ptr::{NonNull, null_mut};

use objc2_audio_toolbox::{
    AudioConverterDispose, AudioConverterFillComplexBuffer, AudioConverterNew, AudioConverterRef,
    AudioConverterSetProperty, kAudioConverterEncodeBitRate,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioStreamPacketDescription,
    kAudioFormatFlagsNativeFloatPacked, kAudioFormatLinearPCM, kAudioFormatOpus,
};

use crate::{FRAME, RATE};

/// Full quality for one voice, in bit/s. A packet has about 90 bytes.
const BIT_RATE: u32 = 32_000;
/// No packet of one frame is longer.
pub(crate) const MAX_PACKET: usize = 1275;
/// What the converter says when a call has used all its input. Any number that
/// Core Audio does not use.
const USED_UP: i32 = i32::from_be_bytes(*b"more");

/// macOS could not encode or decode, with the status of AudioToolbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodecError(pub i32);

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "macOS cannot encode or decode Opus (AudioToolbox {}).",
            self.0
        )
    }
}

impl std::error::Error for CodecError {}

fn check(status: i32) -> Result<(), CodecError> {
    if status == 0 {
        Ok(())
    } else {
        Err(CodecError(status))
    }
}

fn pcm() -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: f64::from(RATE),
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagsNativeFloatPacked,
        mBytesPerPacket: 4,
        mFramesPerPacket: 1,
        mBytesPerFrame: 4,
        mChannelsPerFrame: 1,
        mBitsPerChannel: 32,
        mReserved: 0,
    }
}

fn opus() -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: f64::from(RATE),
        mFormatID: kAudioFormatOpus,
        mFormatFlags: 0,
        mBytesPerPacket: 0,
        mFramesPerPacket: FRAME as u32,
        mBytesPerFrame: 0,
        mChannelsPerFrame: 1,
        mBitsPerChannel: 0,
        mReserved: 0,
    }
}

const NO_PACKET: AudioStreamPacketDescription = AudioStreamPacketDescription {
    mStartOffset: 0,
    mVariableFramesInPacket: 0,
    mDataByteSize: 0,
};

fn bytes(samples: &mut [f32; FRAME]) -> &mut [u8] {
    // SAFETY: floats have no padding, and any four bytes are a float.
    unsafe { std::slice::from_raw_parts_mut(samples.as_mut_ptr().cast(), FRAME * 4) }
}

struct Converter {
    raw: AudioConverterRef,
    /// The converter may look at its input until it asks for more, which can
    /// be in the next call.
    input: Box<[f32; FRAME]>,
}

// SAFETY: a converter has no thread of its own, and it is used through `&mut`.
unsafe impl Send for Converter {}

impl Drop for Converter {
    fn drop(&mut self) {
        // SAFETY: the converter is uniquely owned and disposed exactly once.
        unsafe { AudioConverterDispose(self.raw) };
    }
}

/// The input of one call.
struct Input {
    data: *mut c_void,
    bytes: u32,
    packets: u32,
    packet: AudioStreamPacketDescription,
}

unsafe extern "C-unwind" fn feed(
    _: AudioConverterRef,
    packets: NonNull<u32>,
    list: NonNull<AudioBufferList>,
    descriptions: *mut *mut AudioStreamPacketDescription,
    user: *mut c_void,
) -> i32 {
    // SAFETY: `run` passes an `Input` that outlives the call. Both formats are
    // mono, so the list has exactly one buffer.
    unsafe {
        let input = &mut *user.cast::<Input>();
        let buffer = &mut (*list.as_ptr()).mBuffers[0];
        *packets.as_ptr() = input.packets;
        if input.packets == 0 {
            buffer.mDataByteSize = 0;
            return USED_UP;
        }
        input.packets = 0;
        buffer.mNumberChannels = 1;
        buffer.mDataByteSize = input.bytes;
        buffer.mData = input.data;
        if !descriptions.is_null() {
            *descriptions = &mut input.packet;
        }
    }
    0
}

impl Converter {
    fn new(
        mut from: AudioStreamBasicDescription,
        mut to: AudioStreamBasicDescription,
    ) -> Result<Self, CodecError> {
        let mut raw = null_mut();
        // SAFETY: the three pointers are valid during the call.
        check(unsafe {
            AudioConverterNew(
                NonNull::from(&mut from),
                NonNull::from(&mut to),
                NonNull::from(&mut raw),
            )
        })?;
        Ok(Self {
            raw,
            input: Box::new([0.; FRAME]),
        })
    }

    /// Converts the first bytes of `input`. Returns how many bytes and packets
    /// came out, of at most `packets`.
    fn run(
        &mut self,
        (bytes, count): (usize, u32),
        out: &mut [u8],
        mut packets: u32,
        description: *mut AudioStreamPacketDescription,
    ) -> Result<(usize, u32), CodecError> {
        assert!(bytes <= size_of_val(&*self.input));
        let mut input = Input {
            data: self.input.as_mut_ptr().cast(),
            bytes: bytes as u32,
            packets: count,
            packet: AudioStreamPacketDescription {
                mDataByteSize: bytes as u32,
                ..NO_PACKET
            },
        };
        let mut list = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: 1,
                mDataByteSize: out.len() as u32,
                mData: out.as_mut_ptr().cast(),
            }],
        };
        // SAFETY: the sound that goes in lives as long as the converter, and
        // everything else until the call returns.
        let status = unsafe {
            AudioConverterFillComplexBuffer(
                self.raw,
                Some(feed),
                (&raw mut input).cast(),
                NonNull::from(&mut packets),
                NonNull::from(&mut list),
                description,
            )
        };
        if status != USED_UP {
            check(status)?;
        }
        Ok((list.mBuffers[0].mDataByteSize as usize, packets))
    }
}

/// The sound comes out 6.5 ms later. So a packet after a pause begins with the
/// end of the frame that was encoded before it.
pub struct Encoder(Converter);

impl Encoder {
    pub fn new() -> Result<Self, CodecError> {
        let converter = Converter::new(pcm(), opus())?;
        // SAFETY: the property is a u32, and the pointer is valid during the call.
        check(unsafe {
            AudioConverterSetProperty(
                converter.raw,
                kAudioConverterEncodeBitRate,
                size_of_val(&BIT_RATE) as u32,
                NonNull::from(&BIT_RATE).cast(),
            )
        })?;
        Ok(Self(converter))
    }

    /// Replaces what is in `packet`.
    pub fn encode(
        &mut self,
        samples: &[f32; FRAME],
        packet: &mut Vec<u8>,
    ) -> Result<(), CodecError> {
        for (to, &x) in self.0.input.iter_mut().zip(samples) {
            *to = clip(x);
        }
        packet.resize(MAX_PACKET, 0);
        let mut description = NO_PACKET;
        let input = (FRAME * 4, FRAME as u32);
        let result = self.0.run(input, packet, 1, &mut description);
        packet.truncate(if let Ok((bytes, 1)) = result {
            bytes
        } else {
            0
        });
        match result? {
            (_, 1) => Ok(()),
            _ => Err(CodecError(USED_UP)),
        }
    }
}

pub(crate) struct Decoder(Converter);

impl Decoder {
    pub fn new() -> Result<Self, CodecError> {
        let mut decoder = Self(Converter::new(opus(), pcm())?);
        // The first packet always gives 120 samples less. Let an empty one be
        // the first, so that a frame is a frame from then on.
        let _ = decoder.decode(&[], &mut [0.; FRAME]);
        Ok(decoder)
    }

    /// An empty packet continues the sound over a lost one.
    pub fn decode(&mut self, packet: &[u8], out: &mut [f32; FRAME]) -> Result<(), CodecError> {
        bytes(&mut self.0.input)
            .get_mut(..packet.len())
            .ok_or(CodecError(USED_UP))?
            .copy_from_slice(packet);
        // Never ask for descriptions here. The converter would write one for
        // every sample.
        let result = self
            .0
            .run((packet.len(), 1), bytes(out), FRAME as u32, null_mut());
        // A damaged packet can decode to millions.
        for x in out.iter_mut() {
            *x = clip(*x);
        }
        match result? {
            (_, count) if count as usize == FRAME => Ok(()),
            _ => Err(CodecError(USED_UP)),
        }
    }
}

fn clip(x: f32) -> f32 {
    if x.is_nan() { 0. } else { x.clamp(-1., 1.) }
}

#[cfg(test)]
mod tests;
