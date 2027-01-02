//! Verify decoding, writing and malformed files.

use super::*;
use std::f64::consts::TAU;
use std::process::Command;

#[cfg(target_os = "macos")]
use crate::file_sync::with_full_sync_error;

#[cfg(windows)]
#[path = "../../test-support/links.rs"]
mod links;

const RATE: f64 = 48_000.0;

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("moss-media-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{e}"),
            }
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn sine(i: usize, rate: f64) -> f32 {
    (0.625 * (TAU * 440.0 * i as f64 / rate).sin()) as f32
}

fn stereo(frames: usize) -> Vec<f32> {
    (0..frames)
        .flat_map(|i| [sine(i, RATE), -sine(i, RATE) * 2.0])
        .collect()
}

fn load(path: &Path) -> Sound {
    Sound::load(path, RATE, |_| true).unwrap()
}

#[test]
fn shared_types() {
    fn check<T: Send + Sync>() {}
    check::<Sound>();
    check::<Peaks>();
    check::<Store>();
    check::<Hash>();
    check::<Recorder>();
    check::<MediaError>();
}

#[test]
fn a_new_midi_file_publishes_the_same_bytes_as_a_replacement() {
    let tmp = Temp::new();
    let song = midi_file::Song {
        division: 480,
        ..Default::default()
    };
    let new = tmp.path("Keys.mid");
    let old = tmp.path("Other.mid");
    fs::write(&old, b"old file").unwrap();
    midi_file::write_new(&new, &song).unwrap();
    midi_file::write(&old, &song).unwrap();
    assert_eq!(fs::read(&new).unwrap(), fs::read(&old).unwrap());
}

#[test]
fn a_new_file_keeps_the_file_that_took_its_name_before_publication() {
    use std::io::Write;

    let tmp = Temp::new();
    let path = tmp.path("Keys.mid");
    let mut pending = Pending::new(&tmp.0).unwrap();
    pending.file.write_all(b"new file").unwrap();
    pending.file.sync_all().unwrap();
    fs::write(&path, b"other file").unwrap();

    let error = pending.publish_new(&path).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&path).unwrap(), b"other file");
    assert_eq!(fs::read_dir(&tmp.0).unwrap().count(), 1);
}

#[test]
fn file_facts_describe_the_original_wav() {
    let tmp = Temp::new();
    let path = tmp.path("take.bin");
    for (sample_rate, channels, format, bits) in [
        (44_100., 1, Format::Pcm24, 24),
        (96_000., 2, Format::Float32, 32),
    ] {
        write_wav(&path, &[0.25; 960], sample_rate, channels, format).unwrap();
        assert_eq!(
            file_facts(&path).unwrap(),
            FileFacts {
                kind: "WAV",
                sample_rate,
                bits: Some(bits),
                channels: channels as u32,
                bytes: path.metadata().unwrap().len(),
            }
        );
    }
}

#[test]
fn float_wav_preserves_samples_and_progress_can_cancel() {
    let tmp = Temp::new();
    let path = tmp.path("take 音.wav");
    let samples = stereo(50_003);
    assert_eq!(
        write_wav(&path, &samples, RATE, 2, Format::Float32).unwrap(),
        0
    );
    let mut progress = Vec::new();
    let sound = Sound::load(&path, RATE, |fraction| {
        progress.push(fraction);
        true
    })
    .unwrap();
    assert_eq!(sound.sample_rate, RATE);
    assert_eq!(sound.samples.len(), samples.len());
    assert_eq!(&*sound.samples, &samples);
    assert_eq!(sound.peaks.frames(), 50_003);
    assert!(progress.len() >= 4);
    assert_eq!(progress[0], 0.0);
    assert_eq!(progress.last(), Some(&1.0));
    assert!(progress.is_sorted());
    assert!(matches!(
        Sound::load(&path, RATE, |f| f == 0.0),
        Err(MediaError::Cancelled)
    ));
    let mut read = 0;
    let result = read_chunks(&path, RATE, |chunk, _| {
        assert_eq!(&samples[..chunk.len()], chunk);
        read += chunk.len();
        false
    });
    assert!(matches!(result, Err(MediaError::Cancelled)));
    assert!(read > 0 && read < samples.len());
}

#[cfg(target_os = "macos")]
#[test]
fn a_wav_export_uses_an_ordinary_flush_when_needed() {
    let tmp = Temp::new();
    let path = tmp.path("song.wav");
    let samples = [0.25, -0.25];
    with_full_sync_error(io::ErrorKind::Unsupported, || {
        write_wav(&path, &samples, RATE, 2, Format::Float32)
    })
    .unwrap();
    assert_eq!(load(&path).samples.as_ref(), &samples);

    let before = fs::read(&path).unwrap();
    let failed = with_full_sync_error(io::ErrorKind::StorageFull, || {
        write_wav(&path, &[0.0; 4], RATE, 2, Format::Float32)
    });
    assert!(
        matches!(failed, Err(MediaError::Io(error)) if error.kind() == io::ErrorKind::StorageFull)
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read_dir(&tmp.0).unwrap().count(), 1);
}

#[test]
fn wav_progress_keeps_dither_and_cancellation_keeps_the_old_file() {
    let tmp = Temp::new();
    let path = tmp.path("song.wav");
    let samples = [1.0 / 65_536.0; 2].repeat(50_003);
    let format = Format::Pcm16;
    let clipped = write_wav(&path, &samples, RATE, 2, format).unwrap();
    let before = fs::read(&path).unwrap();
    let data = &before[44..];
    let chunk_bytes = 32_768 * 2;
    assert_ne!(data[..chunk_bytes], data[chunk_bytes..2 * chunk_bytes]);
    let mut progress = Vec::new();
    assert_eq!(
        write_wav_with_progress(&path, &samples, RATE, 2, format, None, |fraction| {
            progress.push(fraction);
            true
        })
        .unwrap(),
        clipped
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(progress.is_sorted());
    assert!(progress.iter().any(|&f| 0.0 < f && f < 1.0));

    let mut stopped = 0.0;
    let result = write_wav_with_progress(&path, &samples, RATE, 2, format, None, |f| {
        stopped = f;
        f < 0.5
    });
    assert!(matches!(result, Err(MediaError::Cancelled)));
    assert!((0.5..1.0).contains(&stopped));
    assert!(matches!(
        write_wav_with_progress(&path, &[], RATE, 2, format, None, |_| false),
        Err(MediaError::Cancelled)
    ));
    assert!(matches!(
        write_wav_with_progress(&path, &[0.25, -0.25], RATE, 2, format, None, |f| f == 0.0),
        Err(MediaError::Cancelled)
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read_dir(&tmp.0).unwrap().count(), 1);
}

#[cfg(target_os = "macos")]
#[test]
fn a_midi_export_uses_an_ordinary_flush_when_needed() {
    let tmp = Temp::new();
    let path = tmp.path("song.mid");
    let song = midi_file::Song {
        division: 480,
        tempos: vec![(0, 500_000)],
        ..Default::default()
    };
    with_full_sync_error(io::ErrorKind::Unsupported, || {
        midi_file::write(&path, &song)
    })
    .unwrap();
    assert_eq!(midi_file::read(&path).unwrap(), song);

    let new = tmp.path("new.mid");
    with_full_sync_error(io::ErrorKind::Unsupported, || {
        midi_file::write_new(&new, &song)
    })
    .unwrap();
    assert_eq!(midi_file::read(&new).unwrap(), song);
}

#[test]
fn recording_is_complete_before_and_after_finish() {
    let tmp = Temp::new();
    let path = tmp.path("take.caf");
    let mut recorder = Recorder::create(&path, RATE, 2).unwrap();
    let samples = stereo(29_173);
    for chunk in samples.chunks(24_000) {
        recorder.append(chunk).unwrap();
    }
    assert_eq!(&fs::read(&path).unwrap()[56..64], &(-1_i64).to_be_bytes());
    let recovery = load(&path);
    assert_eq!(recovery.samples.len(), samples.len());
    assert_eq!(recovery.samples.as_ref(), samples);
    assert_eq!(recorder.peaks(), recovery.peaks.as_ref());
    let peaks = recorder.finish().unwrap();
    assert_eq!(
        &fs::read(&path).unwrap()[56..64],
        &(4 + samples.len() as i64 * 4).to_be_bytes()
    );
    let finished = load(&path);
    assert_eq!(file_facts(&path).unwrap().kind, "CAF");
    assert_eq!(finished.samples.as_ref(), samples);
    assert_eq!(peaks, *finished.peaks);
    assert!(Recorder::create(&path, RATE, 2).is_err());
}

#[cfg(target_os = "macos")]
#[test]
fn a_recording_finishes_when_the_disk_needs_an_ordinary_flush() {
    let tmp = Temp::new();
    let path = tmp.path("take.caf");
    let samples = stereo(64);
    let mut recorder = Recorder::create(&path, RATE, 2).unwrap();
    recorder.append(&samples).unwrap();
    let peaks = with_full_sync_error(io::ErrorKind::Unsupported, || recorder.finish()).unwrap();
    assert_eq!(
        &fs::read(&path).unwrap()[56..64],
        &(4 + samples.len() as i64 * 4).to_be_bytes()
    );
    let sound = load(&path);
    assert_eq!(sound.samples.as_ref(), samples.as_slice());
    assert_eq!(peaks, *sound.peaks);
}

#[test]
fn mono_resampling_keeps_duration_frequency_and_level() {
    let tmp = Temp::new();
    let path = tmp.path("mono.wav");
    let mono: Vec<_> = (0..44_100).map(|i| sine(i, 44_100.0)).collect();
    write_wav(&path, &mono, 44_100.0, 1, Format::Float32).unwrap();
    let sound = load(&path);
    assert_eq!(sound.samples.len(), 96_000);
    for (i, frame) in sound.samples.as_chunks::<2>().0.iter().enumerate() {
        assert_eq!(frame[0], frame[1]);
        if (100..47_900).contains(&i) {
            assert!(
                (frame[0] - sine(i, RATE)).abs() < 0.001,
                "frame {i}: {} vs {}",
                frame[0],
                sine(i, RATE)
            );
        }
    }
}

#[test]
fn surround_uses_only_first_pair() {
    let tmp = Temp::new();
    let path = tmp.path("surround.wav");
    let samples = [0.1, -0.2, 1.0, -0.9, 0.5, 0.3, -0.7, 0.8];
    write_wav(&path, &samples, RATE, 4, Format::Float32).unwrap();
    assert_eq!(&*load(&path).samples, &[0.1, -0.2, 0.5, 0.3]);
    let caf = tmp.path("surround.caf");
    let mut recorder = Recorder::create(&caf, RATE, 4).unwrap();
    assert!(recorder.append(&samples[..3]).is_err());
    assert!(recorder.append(&[f32::NAN; 4]).is_err());
    recorder.append(&samples).unwrap();
    let peaks = recorder.finish().unwrap();
    assert_eq!(peaks, *load(&caf).peaks);
    assert_eq!(peaks, *load(&path).peaks);
}

#[test]
fn pcm24_full_scale_clipping_rounding_and_odd_padding() {
    let tmp = Temp::new();
    let path = tmp.path("mono.wav");
    let step = 1.0 / 8_388_608.0;
    let mono = [
        -1.2,
        -1.0,
        -1.5 * step,
        -0.49 * step,
        0.5 * step,
        1.51 * step,
        0.5,
        1.0,
        1.2,
    ];
    assert_eq!(write_wav(&path, &mono, RATE, 1, Format::Pcm24).unwrap(), 2);
    let data = fs::read(&path).unwrap();
    assert_eq!(data.len(), 44 + 27 + 1);
    assert_eq!(&data[40..44], &27_u32.to_le_bytes());
    let expected = [
        -1.,
        -1.,
        -2. * step,
        0.,
        step,
        2. * step,
        0.5,
        1. - step,
        1. - step,
    ];
    let stereo: Vec<_> = expected.into_iter().flat_map(|x| [x, x]).collect();
    assert_eq!(&*load(&path).samples, stereo);
}

/// How loud a tone with this many cycles in the whole sound is, in dB below full scale.
fn level_of(samples: &[f64], cycles: usize) -> f64 {
    let (mut sin, mut cos) = (0.0, 0.0);
    for (i, sample) in samples.iter().enumerate() {
        let at = TAU * (i * cycles % samples.len()) as f64 / samples.len() as f64;
        sin += sample * at.sin();
        cos += sample * at.cos();
    }
    20.0 * (2.0 * sin.hypot(cos) / samples.len() as f64).log10()
}

#[test]
fn sixteen_bits_are_written_with_an_even_noise() {
    let tmp = Temp::new();
    let path = tmp.path("mono.wav");
    // One second of 1 kHz at -80 dB: a wave of three steps.
    let quiet: Vec<_> = (0..48_000)
        .map(|i| (1e-4 * (TAU * i as f64 / 48.0).sin()) as f32)
        .collect();
    assert_eq!(write_wav(&path, &quiet, RATE, 1, Format::Pcm16).unwrap(), 0);
    let data = fs::read(&path).unwrap();
    // Whole numbers, one channel, 48 kHz, 96,000 bytes a second, two a frame, 16 bits.
    let mut header = b"WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
    header.extend_from_slice(&48_000_u32.to_le_bytes());
    header.extend_from_slice(&96_000_u32.to_le_bytes());
    header.extend_from_slice(b"\x02\0\x10\0data");
    header.extend_from_slice(&96_000_u32.to_le_bytes());
    assert_eq!(data[8..44], header);
    assert_eq!(data[4..8], (data.len() as u32 - 8).to_le_bytes());
    let written: Vec<_> = (data[44..].as_chunks::<2>().0.iter())
        .map(|&bytes| f64::from(i16::from_le_bytes(bytes)))
        .collect();
    let errors: Vec<_> = written
        .iter()
        .zip(&quiet)
        .map(|(new, old)| new - f64::from(*old) * 32_768.0)
        .collect();
    assert!(errors.iter().all(|e| e.abs() <= 1.5));
    let average = errors.iter().sum::<f64>() / errors.len() as f64;
    assert!(average.abs() < 0.02, "{average} steps");
    let written: Vec<_> = written.iter().map(|x| x / 32_768.0).collect();
    assert!((level_of(&written, 1_000) + 80.0).abs() < 0.05);
    for overtone in [3_000, 5_000, 7_000] {
        let level = level_of(&written, overtone);
        assert!(level < -125.0, "{overtone} Hz: {level:.1} dB");
    }
    // The same song gives the same file.
    write_wav(&path, &quiet, RATE, 1, Format::Pcm16).unwrap();
    assert_eq!(fs::read(&path).unwrap(), data);
    // Silence stays silent, and nothing wraps around at full scale.
    write_wav(&path, &[0.0; 100], RATE, 1, Format::Pcm16).unwrap();
    assert_eq!(fs::read(&path).unwrap()[44..], [0; 200]);
    let loud = [1.0, -1.0, 1.2, -1.2].repeat(1_000);
    let clipped = write_wav(&path, &loud, RATE, 1, Format::Pcm16).unwrap();
    assert_eq!(clipped, 2_000);
    let data = fs::read(&path).unwrap();
    for (&bytes, sample) in data[44..].as_chunks::<2>().0.iter().zip(loud) {
        let pcm = i16::from_le_bytes(bytes);
        assert!(if sample > 0.0 {
            pcm > 32_764
        } else {
            pcm < -32_764
        });
    }
}

/// Every byte as Moss 0.2.13 wrote it.
#[test]
fn without_a_tempo_a_wav_file_is_the_same_as_before() {
    let tmp = Temp::new();
    let path = tmp.path("four.wav");
    let samples = [0.0, 0.5, -0.5, 1.0];
    write_wav(&path, &samples, RATE, 1, Format::Pcm24).unwrap();
    let pcm24 =
        b"RIFF\x30\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\x80\x32\x02\0\x03\0\x18\0\
        data\x0c\0\0\0\0\0\0\0\0\x40\0\0\xc0\xff\xff\x7f";
    assert_eq!(fs::read(&path).unwrap(), pcm24);
    write_wav(&path, &samples, RATE, 1, Format::Float32).unwrap();
    let float =
        b"RIFF\x42\0\0\0WAVEfmt \x12\0\0\0\x03\0\x01\0\x80\xbb\0\0\0\xee\x02\0\x04\0\x20\0\0\0\
        fact\x04\0\0\0\x04\0\0\0data\x10\0\0\0\0\0\0\0\0\0\0\x3f\0\0\0\xbf\0\0\x80\x3f";
    assert_eq!(fs::read(&path).unwrap(), float);
}

#[test]
fn a_wav_at_the_riff_limit_has_room_for_its_header_and_padding() {
    for (format, width, header) in [
        (Format::Pcm16, 2, 36),
        (Format::Pcm24, 3, 36),
        (Format::Float32, 4, 50),
    ] {
        for tempo in [false, true] {
            let header = header + if tempo { 32 } else { 0 };
            let last = (u64::from(u32::MAX) - 1 - header) / width;
            let bytes = last * width;
            assert_eq!(
                u64::from(format.wav_riff_size(last, tempo).unwrap()),
                header + bytes + bytes % 2
            );
            assert!(format.wav_riff_size(last + 1, tempo).is_err());
        }
    }
    assert!(Format::Float32.wav_riff_size(u64::MAX, false).is_err());
}

/// The names of the chunks and what is in them.
fn chunks(wav: &[u8]) -> Vec<(&[u8], &[u8])> {
    assert_eq!((&wav[..4], &wav[8..12]), (&b"RIFF"[..], &b"WAVE"[..]));
    let size = |at: usize| u32::from_le_bytes(wav[at..at + 4].try_into().unwrap()) as usize;
    assert_eq!(size(4), wav.len() - 8);
    let (mut at, mut chunks) = (12, Vec::new());
    while at < wav.len() {
        let end = at + 8 + size(at + 4);
        chunks.push((&wav[at..at + 4], &wav[at + 8..end]));
        at = end.next_multiple_of(2);
    }
    chunks
}

#[test]
fn a_wav_file_can_say_its_tempo() {
    let tmp = Temp::new();
    let path = tmp.path("loop.wav");
    // Two beats at 120 BPM are one second. One more frame makes it no loop.
    for (frames, one_shot) in [(48_000, 0), (48_001, 0), (48_002, 1), (47_000, 1)] {
        let song = music(frames, RATE);
        for (format, before) in [
            (Format::Pcm16, vec!["fmt "]),
            (Format::Pcm24, vec!["fmt "]),
            (Format::Float32, vec!["fmt ", "fact"]),
        ] {
            write_wav(&path, &song, RATE, 2, format).unwrap();
            let without = fs::read(&path).unwrap();
            let info = LoopInfo {
                bpm: 120.0,
                beats: 2,
                signature: (6, 8),
            };
            write_wav_with(&path, &song, RATE, 2, format, Some(info)).unwrap();
            let with = fs::read(&path).unwrap();
            let names: Vec<_> = chunks(&with).iter().map(|(name, _)| *name).collect();
            let expected: Vec<_> = before.iter().chain(&["acid", "data"]).collect();
            let expected: Vec<_> = expected.iter().map(|name| name.as_bytes()).collect();
            assert_eq!(names, expected, "{format:?}");
            let mut acid = vec![
                one_shot, 0, 0, 0, 0, 0, 0, 0x80, 0, 0, 0, 0, 2, 0, 0, 0, 8, 0, 6, 0,
            ];
            acid.extend_from_slice(&120.0_f32.to_le_bytes());
            let mut others = chunks(&with);
            let (_, found) = others.remove(before.len());
            assert_eq!(found, acid, "{frames} frames");
            assert_eq!(others, chunks(&without), "{format:?}");
        }
    }
    // Moss passes over it.
    if cfg!(target_os = "macos") {
        assert_eq!(load(&path).samples.len(), 2 * 47_000);
    }
}

/// Two tones and a little noise, for which an encoder needs its bits.
fn music(frames: usize, rate: f64) -> Vec<f32> {
    let mut seed = 1_u32;
    let tone = |hz: f64, i: usize| (TAU * hz * i as f64 / rate).sin();
    (0..frames)
        .flat_map(|i| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = 0.005 * f64::from(seed as i32) / f64::from(i32::MAX);
            let [low, high] = [0.3 * tone(220.0, i), 0.1 * tone(3_100.0, i)];
            [(low + high + noise) as f32, (low - high + noise) as f32]
        })
        .collect()
}

#[cfg(target_os = "macos")]
#[test]
fn an_m4a_file_has_the_length_the_place_and_the_level() {
    let tmp = Temp::new();
    let path = tmp.path("song.m4a");
    for rate in [44_100.0, 48_000.0] {
        // Not a whole number of packets, which have 1,024 frames.
        let frames = 20 * rate as usize + 123;
        let song = music(frames, rate);
        write_m4a(&path, &song, rate, |_| true).unwrap();
        let back = Sound::load(&path, rate, |_| true).unwrap().samples;
        assert_eq!(back.len(), song.len(), "{rate} Hz");
        let error_at = |shift: isize| {
            let sum: f64 = (5_000..frames as isize - 5_000)
                .step_by(7)
                .map(|i| {
                    let [old, new] = [i, i + shift].map(|i| 2 * i as usize);
                    f64::from(back[new] - song[old]).powi(2)
                })
                .sum();
            10.0 * (sum / (frames as f64 / 7.0)).log10()
        };
        let best = (-3..=3).min_by(|a, b| error_at(*a).total_cmp(&error_at(*b)));
        assert_eq!(best, Some(0), "{rate} Hz");
        assert!(error_at(0) < -45.0, "{rate} Hz: {:.1} dB", error_at(0));
        let power = |sound: &[f32]| sound.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>();
        let change = 10.0 * (power(&back) / power(&song)).log10();
        assert!(change.abs() < 0.05, "{rate} Hz: {change:.3} dB");
        let kbits = fs::metadata(&path).unwrap().len() as f64 * 8.0 / 1_000.0 / 20.0;
        assert!(
            (230.0..333.0).contains(&kbits),
            "{rate} Hz: {kbits:.0} kbit/s"
        );
        assert_eq!(file_facts(&path).unwrap().sample_rate, rate);
    }
    let cancelled = write_m4a(&path, &music(96_000, RATE), RATE, |done| done < 0.5);
    assert!(matches!(cancelled, Err(MediaError::Cancelled)));
    // The song before is still there, and others may read it, as they may a WAV file.
    assert!(load(&path).samples.len() > 2 * 96_000);
    let other = tmp.path("song.wav");
    write_wav(&other, &[0.0; 2], RATE, 2, Format::Pcm16).unwrap();
    let rights = |path| fs::metadata(path).unwrap().permissions();
    assert_eq!(rights(&path), rights(&other));
    // Shorter than a packet.
    for frames in [1, 1_000] {
        write_m4a(&path, &music(frames, RATE), RATE, |_| true).unwrap();
        assert_eq!(load(&path).samples.len(), 2 * frames);
    }
    let missing = tmp.path("missing/song.m4a");
    assert!(write_m4a(&missing, &[0.0; 2], RATE, |_| true).is_err());
}

#[cfg(target_os = "macos")]
#[test]
fn an_m4a_export_uses_an_ordinary_flush_when_needed() {
    let tmp = Temp::new();
    let path = tmp.path("song.m4a");
    let samples = music(1_000, RATE);
    with_full_sync_error(io::ErrorKind::Unsupported, || {
        write_m4a(&path, &samples, RATE, |_| true)
    })
    .unwrap();
    assert_eq!(load(&path).samples.len(), samples.len());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn m4a_is_refused_where_it_cannot_be_written() {
    let tmp = Temp::new();
    let path = tmp.path("song.m4a");
    let refused = write_m4a(&path, &music(100, RATE), RATE, |_| true).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "M4A files can only be written on a Mac."
    );
    assert!(!path.exists());
}

#[test]
fn invalid_writes_keep_the_previous_file() {
    let tmp = Temp::new();
    let path = tmp.path("export.wav");
    fs::write(&path, b"previous").unwrap();
    for (rate, channels, sample) in [
        (0., 1, 0.),
        (RATE, 0, 0.),
        (RATE, 2, 0.),
        (RATE, 1, f32::NAN),
        (f64::NAN, 1, 0.),
    ] {
        assert!(write_wav(&path, &[sample], rate, channels, Format::Float32).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"previous");
    }
    assert!(write_wav(&tmp.0, &[0.], RATE, 1, Format::Float32).is_err());
    assert_eq!(fs::read_dir(&tmp.0).unwrap().count(), 1);
    let old = File::open(&path).unwrap();
    write_wav(&path, &[0.], RATE, 1, Format::Float32).unwrap();
    assert_eq!(old.metadata().unwrap().len(), 8);
}

#[test]
fn damaged_and_missing_audio_returns_errors() {
    let tmp = Temp::new();
    let path = tmp.path("broken.wav");
    assert!(Sound::load(&path, RATE, |_| true).is_err());
    let noise: Vec<_> = (0_u32..1024)
        .map(|i| i.wrapping_mul(2654435761).to_be_bytes()[0])
        .collect();
    for data in [&[][..], &noise[..], b"RIFF\x08\0\0\0WAVEfmt "] {
        fs::write(&path, data).unwrap();
        let err = Sound::load(&path, RATE, |_| true).unwrap_err();
        assert!(err.to_string().split_whitespace().count() > 3);
    }
    write_wav(&path, &stereo(4000), RATE, 2, Format::Float32).unwrap();
    let caf = tmp.path("short.caf");
    let mut rec = Recorder::create(&caf, RATE, 2).unwrap();
    rec.append(&stereo(4000)).unwrap();
    rec.finish().unwrap();
    for path in [path, caf] {
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(4000)
            .unwrap();
        assert!(Sound::load(&path, RATE, |_| true).is_err());
    }
}

#[test]
fn recording_survives_process_exit_without_destructors() {
    const CHILD: &str = "MOSS_TEST_ABANDON_CAF";
    if let Some(path) = std::env::var_os(CHILD) {
        let mut recorder = Recorder::create(path, RATE, 1).unwrap();
        recorder.append(&[0.5; 12_000]).unwrap();
        recorder.append(&[-0.25; 137]).unwrap();
        std::process::exit(23);
    }
    let tmp = Temp::new();
    let path = tmp.path("crash.caf");
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::recording_survives_process_exit_without_destructors",
        ])
        .env(CHILD, &path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(23));
    let sound = load(&path);
    assert_eq!(&sound.samples[..24_000], &[0.5; 24_000]);
    assert_eq!(&sound.samples[24_000..], &[-0.25; 274]);
    // An interrupted write can also leave a fraction of a frame at EOF.
    let file = File::options().write(true).open(&path).unwrap();
    file.set_len(file.metadata().unwrap().len() - 1).unwrap();
    assert_eq!(&*load(&path).samples, &sound.samples[..24_272]);
}

fn convert(source: &Path, target: &Path, container: &str, codec: &str) {
    let output = Command::new("/usr/bin/afconvert")
        .args(["-f", container, "-d", codec])
        .arg(source)
        .arg(target)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{codec}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn has_compressed_codecs() -> bool {
    // Some macOS sandboxes expose the file formats but no AudioCodecs.
    let output = Command::new("/usr/bin/afconvert")
        .arg("-hf")
        .output()
        .unwrap();
    let listing = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(listing.contains("BEI24"));
    listing.contains("alac") || listing.contains("'aac ")
}

#[test]
fn afconvert_round_trips() {
    let tmp = Temp::new();
    let path = tmp.path("in.wav");
    let samples: Vec<_> = (0..48_000)
        .flat_map(|i| [sine(i, RATE), sine(i, RATE) * 0.5])
        .collect();
    write_wav(&path, &samples, RATE, 2, Format::Pcm24).unwrap();
    let mut formats = vec![("AIFF", "BEI24", "test.aiff"), ("m4af", "LEI16", "pcm.m4a")];
    if has_compressed_codecs() {
        formats.extend([
            ("m4af", "aac", "aac.m4a"),
            ("m4af", "alac", "lossless.m4a"),
            ("flac", "flac", "test.flac"),
        ]);
    } else {
        eprintln!(
            "Skipping compressed round trips: afconvert lists no Apple Lossless or AAC codec"
        );
    }
    for (container, codec, name) in formats {
        let target = tmp.path(name);
        convert(&path, &target, container, codec);
        let facts = file_facts(&target).unwrap();
        let kind = match container {
            "m4af" => "M4A",
            "flac" => "FLAC",
            _ => "AIFF",
        };
        assert_eq!(facts.kind, kind);
        assert_eq!(facts.bits.is_some(), matches!(codec, "BEI24" | "LEI16"));
        let decoded = load(&target);
        if codec == "aac" {
            assert!(decoded.samples.len().abs_diff(samples.len()) <= 4096);
            let rms = (decoded.samples.iter().map(|x| x * x).sum::<f32>()
                / decoded.samples.len() as f32)
                .sqrt();
            assert!((rms - 0.349).abs() < 0.03);
        } else {
            assert_eq!(decoded.samples.len(), samples.len(), "{codec}");
            assert!(
                decoded
                    .samples
                    .iter()
                    .zip(&samples)
                    .all(|(a, b)| (a - b).abs() < 0.0001),
                "{codec}"
            );
        }
    }
}

#[test]
#[ignore = "five-minute release benchmark"]
fn five_minutes() {
    let tmp = Temp::new();
    let path = tmp.path("five.wav");
    let one_second: Vec<_> = (0..48_000)
        .flat_map(|i| [sine(i, RATE), sine(i, RATE) * 0.5])
        .collect();
    write_wav(&path, &one_second.repeat(300), RATE, 2, Format::Float32).unwrap();
    let measure = |path: &Path, format: &str| {
        let start = Instant::now();
        let sound = load(path);
        eprintln!(
            "{format} Sound::load with peaks: {:?}, {} frames",
            start.elapsed(),
            sound.peaks.frames()
        );
        assert!(sound.peaks.frames().abs_diff(14_400_000) <= 2048);
    };
    measure(&path, "Float32 WAV");
    let target = tmp.path("five.m4a");
    let codec = if has_compressed_codecs() {
        "aac"
    } else {
        "LEI16"
    };
    convert(&path, &target, "m4af", codec);
    measure(&target, &format!("{codec} M4A"));
}

#[test]
fn store_hashes_exact_bytes_deduplicates_and_detects_corruption() {
    let tmp = Temp::new();
    let folder = tmp.path("media");
    let store = Store::open(&folder).unwrap();
    let other = Store::open(&folder).unwrap();
    let source = tmp.path("source.WAV");
    fs::write(&source, b"abc").unwrap();
    let hash = store.put_file(&source).unwrap();
    let hex = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert_eq!(hash.to_string(), hex);
    assert_eq!(hash, hex.to_ascii_uppercase().parse().unwrap());
    for invalid in [
        "",
        &hex[..63],
        &"a".repeat(65),
        &"é".repeat(32),
        &"x".repeat(64),
    ] {
        assert!(invalid.parse::<Hash>().is_err());
    }
    let path = folder.join(format!("{hex}.wav"));
    assert_eq!(other.path(&hash), Some(path.clone()));
    assert_eq!(other.put_bytes(b"abc", "caf").unwrap(), hash);
    assert_eq!(other.put_file(&source).unwrap(), hash);
    assert!(other.verify(&hash).unwrap());
    fs::write(&source, b"xyz").unwrap();
    let second = store.put_file(&source).unwrap();
    assert_ne!(hash, second);
    assert_eq!(store.list().unwrap().len(), 2);
    assert!(store.verify(&second).unwrap());
    assert_eq!(fs::read(&path).unwrap(), b"abc");
    fs::write(&path, b"abc!").unwrap();
    assert!(!store.verify(&hash).unwrap());
    for ext in ["", ".", "/bad", "aac/../../escape", ".wav"] {
        assert!(store.put_bytes(b"abc", ext).is_err());
    }
    assert!(store.put_file(&folder).is_err());
    assert!(!store.contains(&Hash([0; 32])));
    assert!(!store.verify(&Hash([0; 32])).unwrap());
}

#[cfg(target_os = "macos")]
#[test]
fn an_imported_audio_file_is_stored_when_the_disk_needs_an_ordinary_flush() {
    let tmp = Temp::new();
    let source = tmp.path("take.wav");
    write_wav(&source, &stereo(64), RATE, 2, Format::Float32).unwrap();
    let store = Store::open(tmp.path("files")).unwrap();
    let hash =
        with_full_sync_error(io::ErrorKind::Unsupported, || store.put_file(&source)).unwrap();
    let stored = store.path(&hash).unwrap();
    assert_eq!(fs::read(stored).unwrap(), fs::read(source).unwrap());
}

#[test]
fn an_existing_store_is_opened_without_making_one() {
    let tmp = Temp::new();
    let folder = tmp.path("store");
    assert!(Store::existing(&folder).is_none());
    assert!(!folder.exists());
    let store = Store::open(&folder).unwrap();
    let hash = store.put_bytes(b"abc", "wav").unwrap();
    assert!(Store::existing(&folder).unwrap().path(&hash).is_some());
}

#[test]
fn concurrent_publication_ignores_interrupted_copies() {
    const CHILD: &str = "MOSS_TEST_SHARED_FOLDER";
    let bytes = vec![37; 512 * 1024 + 3];
    if let Some(folder) = std::env::var_os(CHILD) {
        let store = Store::open(folder).unwrap();
        store.put_bytes(&bytes, "caf").unwrap();
        return;
    }
    let tmp = Temp::new();
    let folder = tmp.path("shared");
    let store = Store::open(&folder).unwrap();
    fs::write(folder.join(".moss-123-0.tmp"), b"partial").unwrap();
    assert!(store.list().unwrap().is_empty());
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::concurrent_publication_ignores_interrupted_copies",
        ])
        .env(CHILD, &folder)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let source = tmp.path("source.wav");
    fs::write(&source, &bytes).unwrap();
    let hash = store.put_file(source).unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(store.list().unwrap(), [hash]);
    assert!(store.verify(&hash).unwrap());
    assert_eq!(
        fs::read_dir(&folder)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| !e.file_name().as_encoded_bytes().starts_with(b"."))
            .count(),
        1
    );
}

#[test]
fn adding_good_bytes_repairs_corrupt_store_entries() {
    let tmp = Temp::new();
    let store = Store::open(tmp.path("store")).unwrap();
    let source = tmp.path("take.caf");
    fs::write(&source, b"abc").unwrap();
    let hash = store.put_file(&source).unwrap();
    let path = store.path(&hash).unwrap();
    for damaged in [b"bad".as_slice(), b"x"] {
        for from_file in [false, true] {
            fs::write(&path, damaged).unwrap();
            let added = if from_file {
                store.put_file(&source)
            } else {
                store.put_bytes(b"abc", "bin")
            };
            assert_eq!(added.unwrap(), hash);
            assert!(store.verify(&hash).unwrap());
            assert_eq!(store.path(&hash).unwrap(), path);
        }
    }
}

#[cfg(windows)]
#[test]
fn a_sound_gets_its_place_although_somebody_holds_that_for_a_moment() {
    use std::os::windows::fs::OpenOptionsExt;
    let tmp = Temp::new();
    let store = Store::open(tmp.path("store")).unwrap();
    let hash = store.put_bytes(b"abc", "caf").unwrap();
    let path = store.path(&hash).unwrap();
    fs::write(&path, b"bad").unwrap();
    // As some virus scanners do it: others may read the file, and nobody may replace it.
    let holder = File::options()
        .read(true)
        .share_mode(1)
        .open(&path)
        .unwrap();
    let holder = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        drop(holder);
    });
    let added = store.put_bytes(b"abc", "caf");
    holder.join().unwrap();
    assert_eq!(added.unwrap(), hash);
    assert!(store.verify(&hash).unwrap());
}

/// On Windows a file locks the folder, and is deleted when it is closed.
#[cfg(windows)]
#[test]
fn the_lock_never_deletes_what_a_link_leads_to() {
    let tmp = Temp::new();
    let store = Store::open(tmp.path("store")).unwrap();
    let mine = tmp.path("mine");
    fs::write(&mine, b"mine").unwrap();
    if !links::symlink(&mine, &tmp.path("store").join(".moss-lock")) {
        return;
    }
    store.put_bytes(b"abc", "caf").unwrap();
    assert_eq!(fs::read(&mine).unwrap(), b"mine");
}

#[test]
fn lost_recording_path_is_reported_before_success() {
    let tmp = Temp::new();
    let path = tmp.path("take.caf");
    let mut rec = Recorder::create(&path, RATE, 2).unwrap();
    rec.append(&stereo(10)).unwrap();
    fs::remove_file(&path).unwrap();
    assert!(rec.append(&stereo(20)).is_err());
    assert_eq!(rec.peaks().frames(), 10);
    assert!(rec.finish().is_err());
}

#[test]
fn a_replacement_cannot_be_mistaken_for_the_finished_take() {
    let tmp = Temp::new();
    let path = tmp.path("take.caf");
    let mut rec = Recorder::create(&path, RATE, 2).unwrap();
    rec.append(&stereo(10)).unwrap();
    fs::rename(&path, tmp.path("moved.caf")).unwrap();
    fs::write(&path, b"other").unwrap();
    assert!(rec.finish().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"other");
}

#[test]
fn wav_data_must_be_there_but_the_header_may_be_careless() {
    let tmp = Temp::new();
    let path = tmp.path("lying.wav");
    write_wav(&path, &stereo(100), RATE, 2, Format::Float32).unwrap();
    let bytes = fs::read(&path).unwrap();
    for (start, n) in [(54, 808u32), (54, u32::MAX - 1), (4, 60)] {
        let mut damaged = bytes.clone();
        damaged[start..start + 4].copy_from_slice(&n.to_le_bytes());
        fs::write(&path, damaged).unwrap();
        assert!(Sound::load(&path, RATE, |_| true).is_err(), "{start} {n}");
    }
    let mut careless = bytes.clone();
    careless[54..58].copy_from_slice(&799u32.to_le_bytes());
    fs::write(&path, &careless).unwrap();
    assert_eq!(load(&path).samples.len() / 2, 99, "half a frame at the end");
    let mut careless = bytes.clone();
    careless.extend_from_slice(b"\0\0\0");
    fs::write(&path, &careless).unwrap();
    assert_eq!(load(&path).samples.len() / 2, 100, "bytes after the end");
}

#[test]
fn finished_caf_must_have_whole_pcm_frames() {
    let tmp = Temp::new();
    let path = tmp.path("short.caf");
    let mut rec = Recorder::create(&path, RATE, 2).unwrap();
    rec.append(&stereo(100)).unwrap();
    rec.finish().unwrap();
    let mut bytes = fs::read(&path).unwrap();
    bytes.pop();
    bytes[56..64].copy_from_slice(&803_i64.to_be_bytes());
    fs::write(&path, bytes).unwrap();
    assert!(Sound::load(&path, RATE, |_| true).is_err());
}

#[test]
fn odd_unknown_chunks_and_unsigned_eight_bit_pcm() {
    let tmp = Temp::new();
    let path = tmp.path("odd.wav");
    let mut bytes = b"RIFF____WAVEJUNK\x03\0\0\0abc\0fmt \x10\0\0\0\x01\0\x01\0".to_vec();
    bytes.extend_from_slice(&48000u32.to_le_bytes().repeat(2));
    bytes.extend_from_slice(b"\x01\0\x08\0data\x03\0\0\0\0\x80\xff\0JUNK\x01\0\0\0a\0");
    let len = bytes.len() as u32 - 8;
    bytes[4..8].copy_from_slice(&len.to_le_bytes());
    fs::write(&path, bytes).unwrap();
    assert_eq!(
        &*load(&path).samples,
        &[-1., -1., 0., 0., 127. / 128., 127. / 128.]
    );
    let path = tmp.path("odd.caf");
    let mut rec = Recorder::create(&path, RATE, 2).unwrap();
    rec.append(&stereo(100)).unwrap();
    rec.finish().unwrap();
    let mut bytes = fs::read(&path).unwrap();
    bytes.splice(52..52, *b"free\0\0\0\0\0\0\0\x03abc");
    fs::write(&path, bytes).unwrap();
    assert_eq!(&*load(&path).samples, stereo(100));
}

#[test]
fn resampling_preserves_phase_across_blocks() {
    let tmp = Temp::new();
    let path = tmp.path("rate.wav");
    for rate in [8000., 22050., 32000., 44100., 88200., 96000., 192000.] {
        let n = rate as usize + 17;
        let input: Vec<_> = (0..n)
            .flat_map(|i| [sine(i, rate), -sine(i, rate), 0.5])
            .collect();
        write_wav(&path, &input, rate, 3, Format::Float32).unwrap();
        let sound = load(&path);
        let frames = (n as f64 * RATE / rate).round() as usize;
        assert!(
            sound.peaks.frames().abs_diff(frames) <= 1,
            "{rate} {}",
            sound.peaks.frames()
        );
        for i in 500..frames - 500 {
            let expected = sine(i, RATE);
            assert!(
                (sound.samples[i * 2] - expected).abs() < 0.002
                    && (sound.samples[i * 2 + 1] + expected).abs() < 0.002,
                "{rate} {i} {} {expected}",
                sound.samples[i * 2]
            );
        }
    }
}

#[test]
fn a_partial_disk_write_cannot_be_finalized_as_a_good_recording() {
    use std::io::Write;
    let tmp = Temp::new();
    let path = tmp.path("partial.caf");
    let mut rec = Recorder::create(&path, RATE, 2).unwrap();
    rec.append(&stereo(20)).unwrap();
    // Simulate a short write followed by ENOSPC before the counter advanced.
    File::options()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(&[0; 3])
        .unwrap();
    assert!(rec.finish().is_err());
    assert_eq!(&*load(&path).samples, stereo(20));
}

#[test]
fn rejects_inconsistent_pcm_block_alignment() {
    let tmp = Temp::new();
    let path = tmp.path("align.wav");
    write_wav(&path, &stereo(100), RATE, 2, Format::Float32).unwrap();
    let mut bytes = fs::read(&path).unwrap();
    bytes[32..34].copy_from_slice(&4u16.to_le_bytes());
    fs::write(&path, bytes).unwrap();
    assert!(Sound::load(&path, RATE, |_| true).is_err());
}

#[test]
fn growing_peaks_match_the_source_at_every_zoom() {
    let mut seed = 0x519add19_u32;
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed
    };
    let mut samples = Vec::new();
    let mut peaks = Peaks::new();
    for _ in 0..64 {
        let start = samples.len();
        let count = 1 + random() as usize % 703;
        samples.extend((0..count * 2).map(|_| random() as i32 as f32 / i32::MAX as f32));
        peaks.append(&samples[start..]).unwrap();
        for level in 0..peaks.levels() {
            let width = 256 * 4usize.pow(level as u32);
            let frame = random() as usize % peaks.frames();
            let first = frame / width * width;
            let last = (first + width).min(peaks.frames());
            let block = &samples[2 * first..2 * last];
            let min = block.iter().copied().fold(f32::INFINITY, f32::min);
            let max = block.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let (lo, hi) = peaks.range(level, frame..frame + 1);
            assert!((min - lo).abs() < 0.00002 && (max - hi).abs() < 0.00002);
        }
    }
}

#[test]
fn cancelled_before_eof_never_returns_a_partial_sound() {
    let tmp = Temp::new();
    let path = tmp.path("stop.wav");
    write_wav(&path, &stereo(50_000), RATE, 2, Format::Float32).unwrap();
    for stop in [0., 0.6, 1.] {
        let mut cancelled = false;
        let result = Sound::load(&path, RATE, |progress| {
            assert!(!cancelled);
            cancelled = progress >= stop;
            !cancelled
        });
        assert!(cancelled && matches!(result, Err(MediaError::Cancelled)));
    }
}

#[test]
fn extensible_wave_drops_an_incomplete_multichannel_frame() {
    let tmp = Temp::new();
    let path = tmp.path("extended.wav");
    let mut bytes = b"RIFF____WAVEfmt \x28\0\0\0\xfe\xff\x04\0".to_vec();
    bytes.extend_from_slice(&48000u32.to_le_bytes());
    bytes.extend_from_slice(&(48000u32 * 8).to_le_bytes());
    bytes.extend_from_slice(b"\x08\0\x10\0\x16\0\x10\0\x33\0\0\0");
    bytes.extend_from_slice(b"\x01\0\0\0\0\0\x10\0\x80\0\0\xaa\0\x38\x9b\x71");
    bytes.extend_from_slice(b"data\x10\0\0\0");
    bytes.extend_from_slice(&b"\0\x40\0\xc0\0\0\0\0".repeat(2));
    let size = bytes.len() as u32 - 8;
    bytes[4..8].copy_from_slice(&size.to_le_bytes());
    fs::write(&path, &bytes).unwrap();
    assert_eq!(&*load(&path).samples, &[0.5, -0.5, 0.5, -0.5]);
    bytes[64..68].copy_from_slice(&15u32.to_le_bytes());
    fs::write(&path, bytes).unwrap();
    assert_eq!(&*load(&path).samples, &[0.5, -0.5]);
}
