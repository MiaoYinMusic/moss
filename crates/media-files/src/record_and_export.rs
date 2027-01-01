//! Record CAF and export WAV files.

use std::fs::{File, Metadata};
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::{MediaError, Peaks, Pending, check_rate, file_sync};

pub(crate) fn validate(samples: &[f32], channels: usize) -> Result<(), MediaError> {
    if channels == 0 || !samples.len().is_multiple_of(channels) {
        return Err(MediaError::Invalid(
            "Choose at least one channel and supply complete audio frames.",
        ));
    }
    if samples.iter().any(|v| !v.is_finite()) {
        return Err(MediaError::Invalid(
            "Audio contains non-finite samples. Check the input or plug-in.",
        ));
    }
    Ok(())
}

fn float_bytes(samples: &[f32]) -> &[u8] {
    // SAFETY: f32 has no padding, u8 has alignment one, and the returned
    // slice borrows the input. Apple silicon stores floats little-endian.
    unsafe { std::slice::from_raw_parts(samples.as_ptr().cast(), size_of_val(samples)) }
}

/// A CAF writer for the recording worker. Use a fresh path for every take.
/// Every append goes directly to the OS, so call it at least every 250 ms.
pub struct Recorder {
    file: File,
    path: PathBuf,
    channels: usize,
    data_size: i64,
    peaks: Peaks,
}

impl Recorder {
    pub fn create(
        path: impl AsRef<Path>,
        sample_rate: f64,
        channels: usize,
    ) -> Result<Self, MediaError> {
        check_rate(sample_rate)?;
        if channels == 0 || channels > (u32::MAX / 4) as usize {
            return Err(MediaError::Invalid(
                "Choose a valid channel count for recording.",
            ));
        }
        let path = std::path::absolute(path)?;
        let mut file = File::create_new(&path)?;
        file.write_all(b"caff\0\x01\0\0desc")?;
        file.write_all(&32_i64.to_be_bytes())?;
        file.write_all(&sample_rate.to_be_bytes())?;
        file.write_all(b"lpcm")?;
        file.write_all(&3_u32.to_be_bytes())?; // CAF float + little-endian
        file.write_all(&(channels as u32 * 4).to_be_bytes())?;
        file.write_all(&1_u32.to_be_bytes())?;
        file.write_all(&(channels as u32).to_be_bytes())?;
        file.write_all(&32_u32.to_be_bytes())?;
        file.write_all(b"data")?;
        file.write_all(&(-1_i64).to_be_bytes())?;
        file.write_all(&0_u32.to_be_bytes())?; // edit count is part of the data chunk
        Ok(Self {
            file,
            path,
            channels,
            data_size: 4,
            peaks: Peaks::new(),
        })
    }

    // An open file can still accept writes after its folder has gone away.
    // A short write also leaves the length out of step with the preview.
    fn check_take(&self) -> Result<(), MediaError> {
        let open = self.file.metadata()?;
        let saved = self.path.metadata().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                MediaError::Invalid("The recording file disappeared. Check the project folder before recording again.")
            } else {
                MediaError::Io(e)
            }
        })?;
        if !self.is_at_its_path(&open, &saved)? || open.len() != 64 + self.data_size as u64 {
            return Err(MediaError::Invalid(
                "The recording file changed. Open the project again and recover the unfinished \
                 recording before you record again.",
            ));
        }
        Ok(())
    }

    #[cfg(unix)]
    fn is_at_its_path(&self, open: &Metadata, saved: &Metadata) -> Result<bool, MediaError> {
        use std::os::unix::fs::MetadataExt;
        Ok((open.dev(), open.ino()) == (saved.dev(), saved.ino()))
    }

    #[cfg(windows)]
    fn is_at_its_path(&self, _: &Metadata, _: &Metadata) -> Result<bool, MediaError> {
        let id = |file: &File| {
            let info = winapi_util::file::information(file)?;
            Ok::<_, MediaError>((info.volume_serial_number(), info.file_index()))
        };
        Ok(id(&self.file)? == id(&File::open(&self.path)?)?)
    }

    /// Interleaved frames. Stop recording on a disk error and recover the
    /// complete frames from the unfinished file.
    pub fn append(&mut self, samples: &[f32]) -> Result<(), MediaError> {
        validate(samples, self.channels)?;
        let bytes = float_bytes(samples);
        let size = self
            .data_size
            .checked_add(bytes.len() as i64)
            .ok_or(MediaError::Invalid(
                "Recording too large. Start another take.",
            ))?;
        self.check_take()?;
        self.file.write_all(bytes)?;
        self.file.flush()?;
        self.data_size = size;
        self.peaks.append_channels(samples, self.channels)
    }

    pub fn peaks(&self) -> &Peaks {
        &self.peaks
    }

    pub fn finish(mut self) -> Result<Peaks, MediaError> {
        self.check_take()?;
        self.file.seek(SeekFrom::Start(56))?;
        self.file.write_all(&self.data_size.to_be_bytes())?;
        file_sync::sync(&self.file)?;
        Ok(self.peaks)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    Float32,
    Pcm24,
    Pcm16,
}

const ACID_CHUNK_BYTES: usize = 32;

impl Format {
    fn wav_width(self) -> u16 {
        match self {
            Self::Float32 => 4,
            Self::Pcm24 => 3,
            Self::Pcm16 => 2,
        }
    }

    /// The size stored in the RIFF header, for the total number of samples across all channels.
    pub fn wav_riff_size(self, samples: u64, include_tempo: bool) -> Result<u32, MediaError> {
        let data_size = samples.saturating_mul(u64::from(self.wav_width()));
        let extra = if self == Self::Float32 { 14 } else { 0 };
        let acid = if include_tempo {
            ACID_CHUNK_BYTES as u64
        } else {
            0
        };
        let size = data_size.saturating_add(36 + extra + acid + data_size % 2);
        u32::try_from(size)
            .map_err(|_| MediaError::Invalid("WAV exceeds 4 GB. Export a shorter selection."))
    }
}

/// What a loop says about itself, in the `acid` chunk. The makers of ACID thought it out, and other
/// programs read it, too.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoopInfo {
    /// Quarter notes in a minute.
    pub bpm: f32,
    /// How many quarter notes.
    pub beats: u32,
    /// 6/8 is (6, 8).
    pub signature: (u16, u16),
}

/// See [`write_wav_with`].
pub fn write_wav(
    path: impl AsRef<Path>,
    samples: &[f32],
    sample_rate: f64,
    channels: usize,
    format: Format,
) -> Result<usize, MediaError> {
    write_wav_with(path, samples, sample_rate, channels, format, None)
}

/// Replace the destination atomically. Returns the number of individual
/// samples outside [-1, 1] for whole numbers, or zero for unclipped float output.
/// Both full-scale endpoints are accepted. Half steps round away from zero. 16 bits get a
/// triangular noise of one step, as rounding alone would turn quiet tones into distortion.
pub fn write_wav_with(
    path: impl AsRef<Path>,
    samples: &[f32],
    sample_rate: f64,
    channels: usize,
    format: Format,
    info: Option<LoopInfo>,
) -> Result<usize, MediaError> {
    write_wav_with_progress(path, samples, sample_rate, channels, format, info, |_| true)
}

/// Like [`write_wav_with`], with progress while writing samples. Return false to cancel
/// before replacing the destination.
pub fn write_wav_with_progress(
    path: impl AsRef<Path>,
    samples: &[f32],
    sample_rate: f64,
    channels: usize,
    format: Format,
    info: Option<LoopInfo>,
    mut go_on: impl FnMut(f32) -> bool,
) -> Result<usize, MediaError> {
    check_rate(sample_rate)?;
    validate(samples, channels)?;
    if !go_on(0.0) {
        return Err(MediaError::Cancelled);
    }
    let tag = if format == Format::Float32 { 3_u16 } else { 1 };
    let width = format.wav_width();
    let bad_format = MediaError::Invalid("Choose a whole sample rate and fewer channels for WAV.");
    if sample_rate.fract() != 0.0
        || sample_rate > u32::MAX as f64
        || channels > (u16::MAX / width) as usize
    {
        return Err(bad_format);
    }
    let rate = sample_rate as u32;
    let align = channels as u16 * width;
    let byte_rate = rate.checked_mul(align.into()).ok_or(bad_format)?;
    let riff_size = format.wav_riff_size(samples.len() as u64, info.is_some())?;
    let data_size = samples.len() as u64 * u64::from(width);
    let pad = data_size % 2;
    let acid = info.map(|info| {
        let length = samples.len() as f64 / channels as f64;
        let expected = f64::from(info.beats) * 60.0 / f64::from(info.bpm) * sample_rate;
        // Who takes a file for a loop finds the tempo from its beats and its length. One with a
        // tail is a “one shot”. Two times rounding can make a difference of a frame and a half.
        let is_loop = (length - expected).abs() <= 1.5;
        let mut acid = Vec::with_capacity(ACID_CHUNK_BYTES);
        acid.extend_from_slice(b"acid\x18\0\0\0");
        acid.extend_from_slice(&u32::from(!is_loop).to_le_bytes());
        // No root note, and what others write into the next two fields.
        acid.extend_from_slice(&[0, 0, 0, 0x80, 0, 0, 0, 0]);
        acid.extend_from_slice(&info.beats.to_le_bytes());
        // The lower number of the signature comes first.
        acid.extend_from_slice(&info.signature.1.to_le_bytes());
        acid.extend_from_slice(&info.signature.0.to_le_bytes());
        acid.extend_from_slice(&info.bpm.to_le_bytes());
        acid
    });
    let acid = acid.unwrap_or_default();

    let path = path.as_ref();
    let temp = Pending::new(path.parent().unwrap_or(Path::new(".")))?;
    let mut out = BufWriter::with_capacity(64 * 1024, &temp.file);
    out.write_all(b"RIFF")?;
    out.write_all(&riff_size.to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    let fmt_size = if format == Format::Float32 {
        18_u32
    } else {
        16
    };
    out.write_all(&fmt_size.to_le_bytes())?;
    out.write_all(&tag.to_le_bytes())?;
    out.write_all(&(channels as u16).to_le_bytes())?;
    out.write_all(&rate.to_le_bytes())?;
    out.write_all(&byte_rate.to_le_bytes())?;
    out.write_all(&align.to_le_bytes())?;
    out.write_all(&(width * 8).to_le_bytes())?;
    if format == Format::Float32 {
        out.write_all(b"\0\0fact")?;
        out.write_all(&4_u32.to_le_bytes())?;
        out.write_all(&((samples.len() / channels) as u32).to_le_bytes())?;
    }
    // In front of the audio, so that a program finds it without reading all of that.
    out.write_all(&acid)?;
    out.write_all(b"data")?;
    out.write_all(&(data_size as u32).to_le_bytes())?;
    const CHUNK: usize = 32_768;
    const BEFORE_PUBLISH: f32 = 1.0 - f32::EPSILON;
    let mut clipped = 0;
    let mut noise = Noise(0);
    for (index, chunk) in samples.chunks(CHUNK).enumerate() {
        let done = (index * CHUNK) as f32 / samples.len() as f32;
        if index != 0 && !go_on(done.min(BEFORE_PUBLISH)) {
            return Err(MediaError::Cancelled);
        }
        match format {
            Format::Float32 => out.write_all(float_bytes(chunk))?,
            Format::Pcm24 => {
                for &sample in chunk {
                    clipped += usize::from(sample.abs() > 1.0);
                    let pcm = (sample * 8_388_608.0).round() as i32;
                    out.write_all(&pcm.clamp(-8_388_608, 8_388_607).to_le_bytes()[..3])?;
                }
            }
            Format::Pcm16 => {
                for &sample in chunk {
                    clipped += usize::from(sample.abs() > 1.0);
                    // Silence stays silent.
                    let noise = if sample == 0.0 { 0.0 } else { noise.next() };
                    let pcm = (f64::from(sample) * 32_768.0 + noise).round() as i32;
                    out.write_all(&pcm.clamp(-32_768, 32_767).to_le_bytes()[..2])?;
                }
            }
        }
    }
    if pad != 0 {
        out.write_all(&[0])?;
    }
    out.flush()?;
    drop(out);
    file_sync::sync(&temp.file)?;
    if !go_on(BEFORE_PUBLISH) {
        return Err(MediaError::Cancelled);
    }
    temp.publish(path)?;
    Ok(clipped)
}

/// SplitMix64. It always begins the same, so that the same song gives the same file.
struct Noise(u64);

impl Noise {
    /// The sum of two even numbers, between -1 and 1.
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^= mixed >> 31;
        let [first, second] = [mixed >> 32, mixed & 0xffff_ffff];
        (first + second) as f64 / 4_294_967_296.0 - 1.0
    }
}
