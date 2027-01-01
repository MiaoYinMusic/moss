//! Write M4A files with the AAC encoder of macOS.

use std::fs::File;
use std::path::Path;
use std::ptr::{NonNull, null, null_mut};

use objc2_audio_toolbox::{
    AudioConverterRef, AudioConverterSetProperty, AudioFileFlags, ExtAudioFileCreateWithURL,
    ExtAudioFileDispose, ExtAudioFileGetProperty, ExtAudioFileRef, ExtAudioFileSetProperty,
    ExtAudioFileWrite, kAudioConverterEncodeBitRate, kAudioFileM4AType,
    kExtAudioFileProperty_AudioConverter, kExtAudioFileProperty_ClientDataFormat,
    kExtAudioFileProperty_ConverterConfig,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, kAudioFormatMPEG4AAC,
};
use objc2_core_foundation::CFURL;

use crate::decode_audio::pcm_format;
use crate::record_and_export::validate;
use crate::{M4A_NOT_WRITTEN, MediaError, Pending, check_rate, file_sync};

const BITS_PER_SECOND: u32 = 256_000;
const CHUNK: usize = 16_384;

/// Interleaved stereo. A finished file replaces what is at the path. `go_on` hears how far it is,
/// and returns false to cancel. The encoder says nothing if the disk becomes full while it closes
/// the file, so only who reads that back knows that all is there.
pub fn write_m4a(
    path: &Path,
    samples: &[f32],
    sample_rate: f64,
    go_on: impl Fn(f32) -> bool,
) -> Result<(), MediaError> {
    check_rate(sample_rate)?;
    validate(samples, 2)?;
    let temp = Pending::new(path.parent().unwrap_or(Path::new(".")))?;
    let mut encoder = Encoder::create(&temp.path, sample_rate)?;
    for (index, chunk) in samples.chunks(2 * CHUNK).enumerate() {
        if !go_on((index * 2 * CHUNK) as f32 / samples.len() as f32) {
            return Err(MediaError::Cancelled);
        }
        encoder.write(chunk)?;
    }
    encoder.finish()?;
    // The encoder has opened the file for itself.
    file_sync::sync(&File::open(&temp.path)?)?;
    Ok(temp.publish(path)?)
}

fn check(status: i32) -> Result<(), MediaError> {
    match status {
        0 => Ok(()),
        _ => Err(MediaError::Decode {
            reason: M4A_NOT_WRITTEN,
            status,
        }),
    }
}

struct Encoder(ExtAudioFileRef);

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: the handle is uniquely owned, and `finish` does not come here.
        unsafe {
            ExtAudioFileDispose(self.0);
        }
    }
}

impl Encoder {
    fn create(path: &Path, sample_rate: f64) -> Result<Self, MediaError> {
        let url =
            CFURL::from_file_path(path).ok_or(MediaError::Invalid("Invalid audio file path."))?;
        // The encoder fills in the rest.
        let mut format = AudioStreamBasicDescription {
            mSampleRate: sample_rate,
            mFormatID: kAudioFormatMPEG4AAC,
            mFormatFlags: 0,
            mBytesPerPacket: 0,
            mFramesPerPacket: 0,
            mBytesPerFrame: 0,
            mChannelsPerFrame: 2,
            mBitsPerChannel: 0,
            mReserved: 0,
        };
        let mut raw = null_mut();
        // SAFETY: the URL, the description and the output pointer live through the call. Two
        // channels need no layout.
        let status = unsafe {
            ExtAudioFileCreateWithURL(
                &url,
                kAudioFileM4AType,
                NonNull::from(&mut format),
                null(),
                AudioFileFlags::EraseFile.0,
                NonNull::from(&mut raw),
            )
        };
        check(status)?;
        if raw.is_null() {
            return Err(MediaError::Invalid(M4A_NOT_WRITTEN));
        }
        let encoder = Self(raw);
        encoder.set(
            kExtAudioFileProperty_ClientDataFormat,
            &pcm_format(sample_rate, 2),
        )?;
        let mut converter: AudioConverterRef = null_mut();
        let mut size = size_of_val(&converter) as u32;
        // SAFETY: the property is one pointer, which the file keeps.
        let status = unsafe {
            ExtAudioFileGetProperty(
                encoder.0,
                kExtAudioFileProperty_AudioConverter,
                NonNull::from(&mut size),
                NonNull::from(&mut converter).cast(),
            )
        };
        check(status)?;
        // SAFETY: the converter belongs to the open file, and the property is a u32.
        let status = unsafe {
            AudioConverterSetProperty(
                converter,
                kAudioConverterEncodeBitRate,
                size_of_val(&BITS_PER_SECOND) as u32,
                NonNull::from(&BITS_PER_SECOND).cast(),
            )
        };
        check(status)?;
        // The file looks at its converter again only when this is set.
        encoder.set(
            kExtAudioFileProperty_ConverterConfig,
            &null::<std::ffi::c_void>(),
        )?;
        Ok(encoder)
    }

    fn set<T>(&self, property: u32, value: &T) -> Result<(), MediaError> {
        // SAFETY: the value lives through the call, which copies it.
        let status = unsafe {
            ExtAudioFileSetProperty(
                self.0,
                property,
                size_of::<T>() as u32,
                NonNull::from(value).cast(),
            )
        };
        check(status)
    }

    fn write(&mut self, samples: &[f32]) -> Result<(), MediaError> {
        let mut list = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: 2,
                mDataByteSize: size_of_val(samples) as u32,
                mData: samples.as_ptr().cast_mut().cast(),
            }],
        };
        // SAFETY: one buffer with that many frames, which the call only reads.
        let status = unsafe {
            ExtAudioFileWrite(self.0, (samples.len() / 2) as u32, NonNull::from(&mut list))
        };
        check(status)
    }

    /// Only this writes how long the file is and where its sound begins.
    fn finish(self) -> Result<(), MediaError> {
        let raw = self.0;
        std::mem::forget(self);
        // SAFETY: the handle is not used again.
        check(unsafe { ExtAudioFileDispose(raw) })
    }
}
