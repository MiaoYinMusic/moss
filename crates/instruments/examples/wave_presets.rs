//! cargo run --offline --release -p moss-instruments --example wave_presets -- target/presets
//! Write a file for each sound that comes with the Wave Synth: four bars, the last with the
//! wheel up, and the same again with another macro at its end in each bar. Print what each
//! costs, in percent of one core. Nothing here opens an audio device.

use moss_audio_engine::{NoteEvent, NoteKind, Transport};
use moss_instruments::wave::preset::{Preset, factory};
use moss_instruments::{Instrument, create};
use moss_media_files::{Format, write_wav};
use std::{env, fs, path::Path, time::Instant};

const RATE: f64 = 48000.;
const BLOCK: usize = 480;
const BPM: f64 = 108.;
/// Notes begin and end on these: sixteenths.
const STEP: usize = (RATE * 15. / BPM) as usize;
const BAR: usize = 16 * STEP;
const SECONDS_AFTER: f64 = 3.;

/// Start and length in sixteenths, key and velocity.
type Note = (usize, usize, u8, u8);

/// A minor, F, C and G. The upper voices go by steps.
const CHORDS: [[u8; 5]; 4] = [
    [45, 60, 64, 69, 71],
    [41, 60, 64, 65, 69],
    [48, 59, 62, 64, 67],
    [43, 59, 62, 67, 69],
];

fn held(length: usize) -> Vec<Note> {
    let bars = CHORDS.iter().enumerate();
    bars.flat_map(|(bar, keys)| keys.map(|key| (16 * bar, length, key, 92)))
        .collect()
}

/// So many sixteenths from one chord to the next, and how long each is.
fn struck(places: &[(usize, usize)]) -> Vec<Note> {
    let bars = CHORDS.iter().enumerate();
    bars.flat_map(|(bar, keys)| {
        places.iter().flat_map(move |(start, length)| {
            let velocity = if *start == 0 { 112 } else { 78 };
            keys.map(|key| (16 * bar + start, *length, key, velocity))
        })
    })
    .collect()
}

fn broken() -> Vec<Note> {
    let up = [0, 1, 2, 3, 4, 3, 2, 1];
    (0..32)
        .map(|i| {
            let octave = if i % 8 == 0 { 0 } else { 12 };
            let key = CHORDS[i / 8][up[i % 8]] + octave;
            (2 * i, 2, key, [112, 70, 92, 64][i % 4])
        })
        .collect()
}

fn low_line() -> Vec<Note> {
    let bar = [
        (0, 3, 0),
        (3, 2, 0),
        (6, 1, 12),
        (7, 3, 0),
        (10, 2, 7),
        (12, 3, 10),
        (15, 1, 12),
    ];
    let bars = [33, 29, 36, 31].into_iter().enumerate();
    bars.flat_map(|(i, root)| {
        bar.map(|(start, length, up)| {
            let velocity = if start % 4 == 0 { 112 } else { 84 };
            (16 * i + start, length, root + up, velocity)
        })
    })
    .collect()
}

fn melody() -> Vec<Note> {
    // Some overlap, so a sound that glides does.
    vec![
        (0, 7, 69, 104),
        (6, 2, 71, 80),
        (8, 9, 72, 100),
        (16, 5, 69, 90),
        (20, 5, 65, 84),
        (24, 8, 64, 96),
        (32, 5, 67, 104),
        (36, 5, 72, 96),
        (40, 8, 76, 112),
        (48, 16, 74, 104),
    ]
}

fn music(category: &str) -> Vec<Note> {
    match category {
        "Bass" => low_line(),
        "Lead" => melody(),
        "Keys" => struck(&[(0, 5), (6, 3), (10, 5)]),
        "Brass" => struck(&[(0, 2), (3, 2), (6, 9)]),
        "Pluck" | "Bell" => broken(),
        // One long note, for what happens in it.
        "FX" => vec![(0, 60, 45, 100), (0, 60, 57, 90)],
        _ => held(16),
    }
}

fn events(preset: &Preset) -> Vec<(usize, NoteEvent)> {
    let event = |key, kind| NoteEvent {
        offset: 0,
        key,
        kind,
    };
    let mut all = vec![];
    for again in [0, 4 * BAR] {
        for (start, length, key, velocity) in music(&preset.category) {
            let start = again + start * STEP;
            let velocity = f32::from(velocity) / 127.;
            all.push((start, event(key, NoteKind::On { velocity })));
            all.push((start + length * STEP - 1, event(key, NoteKind::Off)));
        }
    }
    for i in 0..=48_usize {
        let value = i.min(48 - i) as f32 / 24.;
        let wheel = NoteKind::Control {
            controller: 1,
            value,
        };
        all.push((3 * BAR + i * BAR / 48, event(0, wheel)));
    }
    for (bar, id) in (4..).zip(4010..4014) {
        let stands = preset.values.get(&id).copied().unwrap_or_default() as f32 / 100.;
        for (at, value) in [(bar * BAR, 1.), ((bar + 1) * BAR - 1, stands)] {
            let id = id.into();
            all.push((at, event(0, NoteKind::Parameter { id, value })));
        }
    }
    all.sort_by_key(|(at, _)| *at);
    all
}

fn clip(preset: &Preset) -> Vec<f32> {
    let knobs: Vec<_> = preset.values.iter().map(|(id, x)| (*id, *x)).collect();
    let (mut synth, _) = create(Instrument::WaveSynth, RATE, &knobs, vec![]);
    let events = events(preset);
    let frames = 8 * BAR + (SECONDS_AFTER * RATE) as usize;
    let mut sound = vec![];
    for start in (0..frames).step_by(BLOCK) {
        let block = start..start + BLOCK;
        let of_block = events.iter().filter(|(at, _)| block.contains(at));
        let events: Vec<_> = of_block
            .map(|(at, event)| NoteEvent {
                offset: (at - start) as u32,
                ..*event
            })
            .collect();
        let transport = Transport {
            playing: true,
            bpm: BPM,
            position_beats: start as f64 * BPM / (60. * RATE),
            time_signature: (4, 4),
            bar_start_beats: (start / BAR * 4) as f64,
            bar: (start / BAR) as i32,
            position_samples: start as i64,
            continuous_samples: start as i64,
            loop_beats: None,
        };
        let [mut left, mut right] = [[0.; BLOCK]; 2];
        synth.process(&transport, &events, Instant::now(), &mut left, &mut right);
        sound.extend(left.into_iter().zip(right).flat_map(|(l, r)| [l, r]));
    }
    sound
}

fn main() {
    let folder = env::args_os().nth(1).expect("a folder for the files");
    let folder = Path::new(&folder);
    fs::create_dir_all(folder).expect("a folder for the files");
    for preset in factory() {
        let path = folder.join(format!("{} {}.wav", preset.category, preset.name));
        let start = Instant::now();
        let clip = clip(preset);
        let cost = start.elapsed().as_secs_f64() / (clip.len() as f64 / (2. * RATE));
        println!("{:20}{:5.2}", preset.name, 100. * cost);
        let clipped = write_wav(path, &clip, RATE, 2, Format::Pcm24);
        assert_eq!(clipped.expect("a file for each sound"), 0);
    }
}
