//! Decode audio files to stereo samples.

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::ptr::{NonNull, null_mut};
use std::sync::Arc;

use objc2_audio_toolbox::{
    ExtAudioFileDispose, ExtAudioFileGetProperty, ExtAudioFileOpenURL, ExtAudioFileRead,
    ExtAudioFileRef, ExtAudioFileSetProperty, kExtAudioFileProperty_ClientDataFormat,
    kExtAudioFileProperty_FileDataFormat, kExtAudioFileProperty_FileLengthFrames,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, kAudioFormatFlagsNativeFloatPacked,
    kAudioFormatLinearPCM,
};
use objc2_core_foundation::CFURL;

use crate::{FileFacts, MediaError, Peaks, check_rate};

/// Why no audio file can be read on this system, if that is so.
pub const CANNOT_READ: Option<&str> = None;

const CHUNK: usize = 16_384;
const TRUNCATED: MediaError =
    MediaError::Invalid("The audio file ends early. Restore a complete copy.");
const INVALID: MediaError =
    MediaError::Invalid("Invalid audio format. Re-export the file as WAV or CAF.");
const TOO_BIG: MediaError =
    MediaError::Invalid("Not enough memory for this audio. Import a shorter file.");

#[derive(Clone, Debug)]
pub struct Sound {
    /// Interleaved left, right at the requested sample rate.
    pub samples: Arc<[f32]>,
    pub sample_rate: f64,
    pub peaks: Arc<Peaks>,
}

impl Sound {
    /// Progress is a fraction from 0 to 1. Return false to cancel.
    pub fn load(
        path: impl AsRef<Path>,
        sample_rate: f64,
        mut progress: impl FnMut(f64) -> bool,
    ) -> Result<Self, MediaError> {
        let mut samples = Vec::new();
        let mut peaks = Peaks::new();
        let mut decoder = Decoder::open(path.as_ref(), sample_rate)?;
        // Treat file lengths as hints. A corrupt header must not force an
        // arbitrary allocation before we have decoded a single sample.
        let reserve = decoder.estimate.min(48_000 * 60 * 5) * 2;
        if !progress(0.0) {
            return Err(MediaError::Cancelled);
        }
        samples.try_reserve_exact(reserve).map_err(|_| TOO_BIG)?;
        decoder.read(|chunk, fraction| {
            if !progress(fraction) {
                return Err(MediaError::Cancelled);
            }
            samples.try_reserve(chunk.len()).map_err(|_| TOO_BIG)?;
            samples.extend_from_slice(chunk);
            peaks.append_channels(chunk, 2)
        })?;
        Ok(Self {
            samples: samples.into(),
            sample_rate,
            peaks: Arc::new(peaks),
        })
    }
}

pub fn file_facts(path: &Path) -> Result<FileFacts, MediaError> {
    let file = Handle::open(path)?;
    let format = file.format()?;
    // The codec alone cannot tell WAV, AIFF and CAF apart.
    let kind = match &file.header[..4] {
        b"RIFF" | b"RF64" | b"BW64" => "WAV",
        b"FORM" => "AIFF",
        b"caff" => "CAF",
        b"fLaC" => "FLAC",
        b".snd" => "AU",
        _ if &file.header[4..] == b"ftyp" => "M4A",
        _ => match &format.mFormatID.to_be_bytes() {
            b".mp3" => "MP3",
            b".mp2" => "MP2",
            b"flac" => "FLAC",
            b"alac" => "ALAC",
            b"aac " | b"aach" | b"aacp" => "AAC",
            b"lpcm" => "PCM",
            _ => "Audio",
        },
    };
    Ok(FileFacts {
        kind,
        sample_rate: format.mSampleRate,
        bits: (format.mFormatID == kAudioFormatLinearPCM).then_some(format.mBitsPerChannel),
        channels: format.mChannelsPerFrame,
        bytes: file.bytes,
    })
}

/// Only native-rate PCM has an exact frame count before conversion.
pub fn preview_frames(path: &Path, rate: f64) -> Result<Option<usize>, MediaError> {
    let file = Handle::open(path)?;
    let format = file.format()?;
    Ok(
        (format.mFormatID == kAudioFormatLinearPCM && format.mSampleRate == rate)
            .then(|| file.length())
            .filter(|&n| n > 0),
    )
}

pub fn preview_peaks(
    path: &Path,
    rate: f64,
    cancelled: impl Fn() -> bool,
) -> Result<Peaks, MediaError> {
    let mut peaks = Peaks::new();
    Decoder::open(path, rate)?.read(|chunk, _| {
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        peaks.append_channels(chunk, 2)
    })?;
    Ok(peaks)
}

/// Stream interleaved stereo, with an estimated progress fraction. An empty
/// slice at 1.0 signals EOF. Return false to stop with MediaError::Cancelled.
pub fn read_chunks(
    path: impl AsRef<Path>,
    sample_rate: f64,
    mut consume: impl FnMut(&[f32], f64) -> bool,
) -> Result<(), MediaError> {
    Decoder::open(path.as_ref(), sample_rate)?.read(|chunk, fraction| {
        if consume(chunk, fraction) {
            Ok(())
        } else {
            Err(MediaError::Cancelled)
        }
    })
}

struct Handle {
    raw: ExtAudioFileRef,
    header: [u8; 8],
    bytes: u64,
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is uniquely owned and disposed exactly once.
        unsafe {
            ExtAudioFileDispose(self.raw);
        }
    }
}

struct Decoder {
    file: Handle,
    channels: usize,
    estimate: usize,
    pcm: bool,
}

fn check(status: i32, fallback: &'static str) -> Result<(), MediaError> {
    if status == 0 {
        return Ok(());
    }
    let reason = match &status.to_be_bytes() {
        b"typ?" | b"fmt?" => "Unsupported or damaged audio. Re-export it as WAV or CAF.",
        b"dta?" | b"chk?" | b"pck?" => "The audio file is damaged. Restore a complete copy.",
        b"prm?" => "Permission denied. Check the file's sharing and permissions.",
        _ => fallback,
    };
    Err(MediaError::Decode { reason, status })
}

pub(crate) fn pcm_format(rate: f64, channels: u32) -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: rate,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagsNativeFloatPacked,
        mBytesPerPacket: channels * 4,
        mFramesPerPacket: 1,
        mBytesPerFrame: channels * 4,
        mChannelsPerFrame: channels,
        mBitsPerChannel: 32,
        mReserved: 0,
    }
}

impl Handle {
    fn open(path: &Path) -> Result<Self, MediaError> {
        let (header, bytes) = check_container(path)?;
        let url =
            CFURL::from_file_path(path).ok_or(MediaError::Invalid("Invalid audio file path."))?;
        let mut raw = null_mut();
        // SAFETY: url and the writable output pointer live through the call.
        let status = unsafe { ExtAudioFileOpenURL(&url, NonNull::from(&mut raw)) };
        check(
            status,
            "Cannot open audio. Check the file format and permissions.",
        )?;
        if raw.is_null() {
            return Err(INVALID);
        }
        Ok(Self { raw, header, bytes })
    }

    fn format(&self) -> Result<AudioStreamBasicDescription, MediaError> {
        let mut format = pcm_format(0.0, 0);
        let mut size = size_of_val(&format) as u32;
        // SAFETY: FileDataFormat writes one AudioStreamBasicDescription.
        let status = unsafe {
            ExtAudioFileGetProperty(
                self.raw,
                kExtAudioFileProperty_FileDataFormat,
                NonNull::from(&mut size),
                NonNull::from(&mut format).cast(),
            )
        };
        check(
            status,
            "Cannot read the audio format. Check for a damaged header.",
        )?;
        let channels = format.mChannelsPerFrame;
        if size as usize != size_of_val(&format)
            || check_rate(format.mSampleRate).is_err()
            || channels == 0
            || channels > 1024
        {
            return Err(INVALID);
        }
        Ok(format)
    }

    fn length(&self) -> usize {
        let mut length = 0_i64;
        let mut size = size_of_val(&length) as u32;
        // SAFETY: FileLengthFrames writes one signed 64-bit frame count.
        let status = unsafe {
            ExtAudioFileGetProperty(
                self.raw,
                kExtAudioFileProperty_FileLengthFrames,
                NonNull::from(&mut size),
                NonNull::from(&mut length).cast(),
            )
        };
        if status == 0 && length > 0 {
            length as usize
        } else {
            0
        }
    }

    fn set_client(&self, rate: f64, channels: u32) -> Result<(), MediaError> {
        // Keep all channels in the converter to avoid surround downmixing
        // and changes in level when duplicating a mono signal.
        let client = pcm_format(rate, channels);
        // SAFETY: ClientDataFormat copies this fully initialized description.
        let status = unsafe {
            ExtAudioFileSetProperty(
                self.raw,
                kExtAudioFileProperty_ClientDataFormat,
                size_of_val(&client) as u32,
                NonNull::from(&client).cast(),
            )
        };
        check(
            status,
            "Cannot convert the audio. Check the sample rate and channel count.",
        )
    }

    fn read_into(&mut self, input: &mut [f32], channels: usize) -> Result<usize, MediaError> {
        let capacity = input.len() / channels;
        let mut frames = capacity as u32;
        let mut list = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: channels as u32,
                mDataByteSize: size_of_val(input) as u32,
                mData: input.as_mut_ptr().cast(),
            }],
        };
        // SAFETY: the interleaved client has one buffer with room for
        // capacity frames. All pointers stay valid through this synchronous read.
        let status = unsafe {
            ExtAudioFileRead(
                self.raw,
                NonNull::from(&mut frames),
                NonNull::from(&mut list),
            )
        };
        check(
            status,
            "Cannot decode the audio. Check for a damaged or incomplete file.",
        )?;
        if frames as usize > capacity {
            return Err(INVALID);
        }

        Ok(frames as usize)
    }
}

impl Decoder {
    fn open(path: &Path, rate: f64) -> Result<Self, MediaError> {
        check_rate(rate)?;
        let file = Handle::open(path)?;
        let format = file.format()?;
        let channels = format.mChannelsPerFrame;
        let estimate = (file.length() as f64 * rate / format.mSampleRate).round() as usize;
        file.set_client(rate, channels)?;
        Ok(Self {
            file,
            channels: channels as usize,
            estimate,
            pcm: format.mFormatID == kAudioFormatLinearPCM,
        })
    }

    fn read(
        &mut self,
        mut consume: impl FnMut(&[f32], f64) -> Result<(), MediaError>,
    ) -> Result<(), MediaError> {
        let mut input = vec![0_f32; CHUNK * self.channels];
        let mut stereo = Vec::with_capacity(CHUNK * 2);
        let mut total = 0_usize;
        loop {
            let frames = self.file.read_into(&mut input, self.channels)?;
            if frames == 0 {
                break;
            }
            let samples = &input[..frames * self.channels];
            let chunk = if self.channels == 2 {
                samples
            } else {
                stereo.clear();
                for frame in samples.chunks_exact(self.channels) {
                    stereo.extend_from_slice(&[frame[0], frame[1.min(self.channels - 1)]]);
                }
                &stereo
            };
            if chunk.iter().any(|v| !v.is_finite()) {
                return Err(MediaError::Invalid(
                    "The audio file contains non-finite samples. Re-export the source.",
                ));
            }
            total = total.checked_add(frames).ok_or(TOO_BIG)?;
            let fraction = if self.estimate == 0 {
                0.0
            } else {
                (total as f64 / self.estimate as f64).min(1.0 - f64::EPSILON)
            };
            consume(chunk, fraction)?;
        }
        if self.pcm && self.estimate.saturating_sub(total) > 1 {
            return Err(TRUNCATED);
        }
        if total == 0 {
            return Err(MediaError::Invalid(
                "The file contains no readable audio frames.",
            ));
        }
        consume(&[], 1.0)
    }
}

// AudioToolbox can silently shorten its frame count to match EOF. Check the
// declared lengths first, while allowing streaming CAF and RF64 sentinels.
fn check_container(path: &Path) -> Result<([u8; 8], u64), MediaError> {
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(MediaError::Invalid("Select an audio file."));
    }
    let size = meta.len();
    if size < 8 {
        return Err(TRUNCATED);
    }
    let mut header = [0; 8];
    file.read_exact_at(&mut header, 0)?;
    let [a, b, c, d, e, f, g, h] = header;
    let length = [e, f, g, h];
    match &[a, b, c, d] {
        b"RIFF" | b"FORM" => {
            let declared = if a == b'R' {
                u32::from_le_bytes(length)
            } else {
                u32::from_be_bytes(length)
            };
            if declared != u32::MAX && u64::from(declared) + 8 > size {
                return Err(TRUNCATED);
            }
            if a == b'R' && declared != u32::MAX {
                check_wave(&file, size, u64::from(declared) + 8)?;
            }
        }
        b"caff" => {
            let mut frame = 0;
            let mut offset = 8;
            while offset < size {
                let mut chunk = [0; 12];
                file.read_exact_at(&mut chunk, offset)?;
                let mut length = [0; 8];
                length.copy_from_slice(&chunk[4..]);
                let length = i64::from_be_bytes(length);
                if length == -1 && &chunk[..4] == b"data" {
                    break;
                }
                offset += 12;
                if length < 0 || length as u64 > size.saturating_sub(offset) {
                    return Err(TRUNCATED);
                }
                if &chunk[..4] == b"desc" && length >= 32 {
                    let mut desc = [0; 32];
                    file.read_exact_at(&mut desc, offset)?;
                    if &desc[8..12] == b"lpcm" {
                        frame = u32::from_be_bytes([desc[16], desc[17], desc[18], desc[19]]);
                        if frame == 0 {
                            return Err(INVALID);
                        }
                    }
                }
                // The edit count occupies four bytes before the first frame.
                if &chunk[..4] == b"data"
                    && (length < 4 || (frame != 0 && (length - 4) % i64::from(frame) != 0))
                {
                    return Err(TRUNCATED);
                }
                offset += length as u64;
            }
        }
        _ => {}
    }
    Ok((header, size))
}

/// Bytes by which totals are wrong in files that are fine otherwise.
const CARELESS: u64 = 64;

// Refuses sound that is not all there. Many programs write careless headers: a
// total that is a little too small, a few bytes at the end, half a frame. Other
// programs open such files, and so does Moss. But macOS reads nothing beyond the
// total, and does not say so.
//
// RIFF lengths exclude the pad byte of odd chunks. The data chunk need
// not be last, and metadata lengths must never drive an allocation.
fn check_wave(file: &File, end: u64, total: u64) -> Result<(), MediaError> {
    let mut kind = [0; 4];
    file.read_exact_at(&mut kind, 8)?;
    if &kind != b"WAVE" {
        return Ok(());
    }
    let mut offset = 12;
    let mut data_fits = true;
    while offset + 8 <= end {
        let mut header = [0; 8];
        file.read_exact_at(&mut header, offset)?;
        let [_, _, _, _, a, b, c, d] = header;
        let length = u64::from(u32::from_le_bytes([a, b, c, d]));
        offset += 8;
        let fits = length <= end - offset;
        match &header[..4] {
            b"fmt " if length >= 16 && fits => {
                let mut fmt = [0; 16];
                file.read_exact_at(&mut fmt, offset)?;
                let field = |i: usize| u64::from(u16::from_le_bytes([fmt[i], fmt[i + 1]]));
                // WAVE_FORMAT_EXTENSIBLE stores the format in a subtype GUID.
                let mut tag = field(0);
                if tag == 0xfffe && length >= 40 {
                    let mut subtype = [0; 4];
                    file.read_exact_at(&mut subtype, offset + 24)?;
                    tag = u64::from(u32::from_le_bytes(subtype));
                }
                if matches!(tag, 1 | 3) {
                    let frame = field(12);
                    if frame == 0 || frame != field(2) * field(14).div_ceil(8) {
                        return Err(INVALID);
                    }
                }
            }
            b"data" => data_fits = fits && offset + length <= total.saturating_add(CARELESS),
            _ => {}
        }
        if !fits {
            break;
        }
        offset += length + length % 2;
    }
    if data_fits { Ok(()) } else { Err(TRUNCATED) }
}
