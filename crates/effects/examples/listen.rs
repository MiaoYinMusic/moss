//! cargo run --offline -p moss-effects --example listen -- target/listen
//! Render the same source and tail for every file, without opening an audio device.

use moss_audio_engine::Transport;
use moss_effects::{Effect, create};
use std::{
    env,
    f64::consts::TAU,
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::Path,
    time::Instant,
};

const RATE: u32 = 48000;
const FRAMES: usize = 8 * RATE as usize;

fn drums(t: f64, noise: f64, high: f64) -> [f64; 2] {
    let beat = t % 0.5;
    let kick =
        0.6 * (TAU * (50. * beat + 2.4 * (1. - (-65. * beat).exp()))).sin() * (-12. * beat).exp();
    let snare = if t % 1. >= 0.5 {
        (0.23 * noise + 0.17 * (TAU * 187. * beat).sin()) * (-20. * beat).exp()
    } else {
        0.
    };
    let hat = (if beat < 0.25 { 0.06 } else { 0.1 }) * high * (-65. * (beat % 0.25)).exp();
    [kick + snare + hat, kick + 0.9 * snare + 0.55 * hat]
}

fn chord(t: f64) -> [f64; 2] {
    let mut result = [0.; 2];
    for (i, hz) in [146.832, 220., 261.626, 349.228, 659.255]
        .into_iter()
        .enumerate()
    {
        let time = t % 2. - 0.022 * i as f64;
        if time <= 0. {
            continue;
        }
        let phase = TAU * hz * time;
        let envelope =
            (1. - (-120. * time).exp()) * (-1.8 * time).exp() * (10. * (2. - t % 2.)).min(1.);
        let note = 0.11
            * envelope
            * (phase.sin() + 0.35 * (phase * 2.002).sin() + 0.18 * (phase * 3.).sin());
        let pan = 0.15 * i as f64;
        result[0] += note * (1. - pan);
        result[1] += note * (0.4 + pan);
    }
    result
}

fn source(drumming: bool) -> [Vec<f32>; 2] {
    let mut seed = 33_u32;
    let mut prev = 0.;
    let mut channels = [vec![0.; FRAMES], vec![0.; FRAMES]];
    let [l, r] = &mut channels;
    for (i, (left, right)) in l.iter_mut().zip(r).take(FRAMES / 2).enumerate() {
        let t = i as f64 / f64::from(RATE);
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let noise = f64::from(seed as i32) / 2147483648.;
        let x = if drumming {
            drums(t, noise, noise - prev).map(|v| v * 0.58)
        } else {
            chord(t)
        };
        prev = noise;
        *left = x[0] as f32;
        *right = x[1] as f32;
    }
    channels
}

fn preset(effect: Effect) -> &'static [(u16, f64)] {
    match effect {
        Effect::Gain => &[(0, -4.), (2, 170.)],
        Effect::Eq => &[
            (100, 1.),
            (101, 70.),
            (302, -5.),
            (601, 4000.),
            (602, 4.),
            (702, 3.),
        ],
        Effect::Compressor => &[(0, -24.), (1, 5.), (6, 5.)],
        Effect::Reverb => &[],
        Effect::Delay => &[(1, 11.), (4, 1.), (11, 40.)],
        Effect::Gate => &[(0, -24.)],
        Effect::Limiter => &[(0, 12.)],
    }
}

fn wav(path: &Path, [left, right]: &[Vec<f32>; 2]) -> io::Result<()> {
    let mut out = BufWriter::new(File::create(path)?);
    let size = FRAMES as u32 * 8;
    out.write_all(b"RIFF")?;
    out.write_all(&(size + 48).to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16u32.to_le_bytes())?;
    out.write_all(&3u16.to_le_bytes())?; // IEEE float
    out.write_all(&2u16.to_le_bytes())?;
    out.write_all(&RATE.to_le_bytes())?;
    out.write_all(&(8 * RATE).to_le_bytes())?;
    out.write_all(&8u16.to_le_bytes())?;
    out.write_all(&32u16.to_le_bytes())?;
    out.write_all(b"fact")?;
    out.write_all(&4u32.to_le_bytes())?;
    out.write_all(&(FRAMES as u32).to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(&size.to_le_bytes())?;
    for (l, r) in left.iter().zip(right) {
        out.write_all(&l.to_le_bytes())?;
        out.write_all(&r.to_le_bytes())?;
    }
    out.flush()
}

fn main() -> io::Result<()> {
    let folder = env::args_os().nth(1).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Give a destination folder for the WAV files.",
        )
    })?;
    let folder = Path::new(&folder);
    fs::create_dir_all(folder)?;
    for (name, drumming) in [("drums", true), ("chord", false)] {
        let original = source(drumming);
        wav(&folder.join(format!("{name}-dry.wav")), &original)?;
        for &effect in Effect::ALL {
            let (mut processor, _) = create(effect, RATE.into(), preset(effect));
            let mut audio = original.clone();
            let [l, r] = &mut audio;
            for (i, (left, right)) in l.chunks_mut(512).zip(r.chunks_mut(512)).enumerate() {
                let sample = (i * 512) as i64;
                let beats = sample as f64 * 2. / f64::from(RATE);
                let transport = Transport {
                    playing: true,
                    bpm: 120.,
                    position_beats: beats,
                    time_signature: (4, 4),
                    bar_start_beats: (beats / 4.).floor() * 4.,
                    bar: (beats / 4.) as i32,
                    position_samples: sample,
                    continuous_samples: sample,
                    loop_beats: None,
                };
                processor.process(&transport, &[], Instant::now(), left, right);
            }
            let file = format!("{name}-{}.wav", effect.name().to_ascii_lowercase());
            wav(&folder.join(file), &audio)?;
        }
    }
    Ok(())
}
