//! cargo run --offline --release -p moss-instruments --example wave_cost -- target/waves
//! Print what the Wave Synth costs, and write a file for each warp if there is a folder for
//! them. Nothing here opens an audio device.

use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_instruments::{Instrument, create, wave::Part, wave::pair};
use moss_media_files::{Format, write_wav};
use std::{array, env, f64::consts::TAU, fs, hint::black_box, path::Path, time::Instant};

const RATE: usize = 48000;
const BLOCK: usize = 128;
const KEYS: [u8; 16] = [
    36, 43, 48, 52, 55, 59, 62, 64, 67, 69, 71, 72, 74, 76, 79, 83,
];
/// Position, Warp Amount, Width and Level of both oscillators.
const MOVING: [u32; 8] = [4102, 4104, 4111, 4115, 4132, 4134, 4141, 4145];
/// The switches of the effects.
const EFFECTS: [u16; 7] = [6000, 6100, 6200, 6300, 6400, 6500, 6600];
/// Tracks, notes and unison.
const SIZES: [(usize, usize, usize); 6] = [
    (1, 1, 1),
    (1, 1, 7),
    (1, 1, 16),
    (1, 8, 7),
    (1, 16, 16),
    (10, 8, 7),
];

struct Synth {
    processor: Box<dyn AudioProcessor>,
    /// Where the song is.
    frame: usize,
    sound: [[f32; BLOCK]; 2],
}

impl Synth {
    fn new(knobs: &[(u16, f64)]) -> Self {
        let (processor, _) = create(Instrument::WaveSynth, RATE as f64, knobs, vec![]);
        Self {
            processor,
            frame: 0,
            sound: [[0.; BLOCK]; 2],
        }
    }

    fn next(&mut self, events: &[NoteEvent]) {
        let transport = Transport {
            playing: true,
            bpm: 120.,
            position_beats: self.frame as f64 * 2. / RATE as f64,
            time_signature: (4, 4),
            bar_start_beats: 0.,
            bar: 0,
            position_samples: self.frame as i64,
            continuous_samples: self.frame as i64,
            loop_beats: None,
        };
        let [left, right] = &mut self.sound;
        (self.processor).process(&transport, events, Instant::now(), left, right);
        self.frame += BLOCK;
    }
}

fn on(key: u8) -> NoteEvent {
    NoteEvent {
        offset: 0,
        key,
        kind: NoteKind::On { velocity: 0.8 },
    }
}

/// A filter with 24 dB and Drive, and 32 modulations from all envelopes, LFOs and macros.
fn moving() -> impl Iterator<Item = (u16, f64)> {
    let filter = [(4200, 1.), (4201, 1.), (4202, 2000.), (4204, 6.)];
    let macros = (4010..4014).map(|id| (id, 50.));
    let pairs = (0..32).map(|i| (pair(i % 11, i, Part::Amount), 20.));
    filter.into_iter().chain(macros).chain(pairs)
}

/// Tracks with different tables. Both oscillators, the sub and the noise play, and all effects
/// or none.
fn synths(warp: usize, tracks: usize, notes: usize, unison: usize, effects: f64) -> Vec<Synth> {
    (0..tracks)
        .map(|track| {
            let (table, warp, unison) = (2. * track as f64, warp as f64, unison as f64);
            let mut knobs = vec![
                (4001, notes as f64),
                (4101, table),
                (4103, warp),
                (4104, 50.),
                (4108, unison),
                (4130, 1.),
                (4131, table + 1.),
                (4133, warp),
                (4134, 50.),
                (4138, unison),
                (4160, 1.),
                (4170, 1.),
            ];
            knobs.extend(moving());
            knobs.extend(EFFECTS.map(|id| (id, effects)));
            let mut synth = Synth::new(&knobs);
            synth.next(&chord(notes, 0));
            synth
        })
        .collect()
}

/// In percent of one core, for one track with a chord of eight notes, with these switches on.
fn effects(on: &[u16]) -> f64 {
    let on: Vec<_> = on.iter().map(|id| (*id, 1.)).collect();
    let mut synth = Synth::new(&on);
    synth.next(&chord(8, 0));
    let mut second = || {
        let start = Instant::now();
        for _ in 0..RATE / BLOCK {
            synth.next(&[]);
            black_box(&synth.sound);
        }
        start.elapsed().as_secs_f64() * 100.
    };
    (0..20).map(|_| second()).fold(f64::MAX, f64::min)
}

/// So many semitones higher than written.
fn chord(notes: usize, up: u8) -> Vec<NoteEvent> {
    let keys = KEYS[16 - notes.max(8)..].iter().take(notes);
    keys.map(|key| on(key + up)).collect()
}

/// In percent of one core, while all of `MOVING` follows curves.
fn cost(warp: usize, tracks: usize, notes: usize, unison: usize, effects: f64) -> f64 {
    let mut synths = synths(warp, tracks, notes, unison, effects);
    let mut second = || {
        let start = Instant::now();
        for _ in 0..RATE / BLOCK {
            for synth in &mut synths {
                // As often as the engine reads a curve. Each second moves in the same way.
                let events: [_; 16] = array::from_fn(|i| {
                    let offset = i / MOVING.len() * 64;
                    let way = (synth.frame + offset) as f64 / RATE as f64 + i as f64 / 8.;
                    let value = (0.5 + 0.4 * (TAU * way).sin()) as f32;
                    let id = MOVING[i % MOVING.len()];
                    NoteEvent {
                        offset: offset as u32,
                        key: 0,
                        kind: NoteKind::Parameter { id, value },
                    }
                });
                synth.next(&events);
                black_box(&synth.sound);
            }
        }
        start.elapsed().as_secs_f64() * 100.
    };
    (0..20).map(|_| second()).fold(f64::MAX, f64::min)
}

/// In percent of one core, in the block in which a chord takes the voices of another on all
/// tracks.
fn change(warp: usize, tracks: usize, notes: usize, unison: usize, effects: f64) -> f64 {
    let mut synths = synths(warp, tracks, notes, unison, effects);
    let mut one = |up: u8| {
        for synth in &mut synths {
            (0..8).for_each(|_| synth.next(&[]));
        }
        let start = Instant::now();
        for synth in &mut synths {
            synth.next(&chord(notes, up));
            black_box(&synth.sound);
        }
        start.elapsed().as_secs_f64() * 100. * (RATE / BLOCK) as f64
    };
    (0..200).map(|i| one(i % 3)).fold(f64::MAX, f64::min)
}

/// A saw on four keys, for three seconds each. In each of them the warp goes all the way to one
/// side and then to the other. FM hears a sine.
fn sound(warp: usize) -> Vec<f32> {
    let mut synth = Synth::new(&[(4102, 200. / 3.), (4103, warp as f64)]);
    let mut frames = vec![];
    for key in [36, 48, 60, 84] {
        let off = NoteEvent {
            kind: NoteKind::Off,
            ..on(key)
        };
        for block in 0..3 * RATE / BLOCK {
            let way = TAU * (block * BLOCK) as f64 / (3 * RATE) as f64;
            let value = (0.5 + 0.5 * way.sin()) as f32;
            let turn = NoteEvent {
                kind: NoteKind::Parameter { id: 4104, value },
                ..on(key)
            };
            match block {
                0 => synth.next(&[turn, on(key)]),
                1100 => synth.next(&[turn, off]),
                _ => synth.next(&[turn]),
            }
            let [left, right] = &synth.sound;
            for (left, right) in left.iter().zip(right) {
                frames.extend([*left, *right]);
            }
        }
    }
    frames
}

fn main() {
    let warp = Instrument::WaveSynth.parameter(4103).unwrap();
    let warps = warp.items().unwrap();
    if let Some(folder) = env::args_os().nth(1) {
        let folder = Path::new(&folder);
        fs::create_dir_all(folder).expect("a folder for the files");
        for (warp, name) in warps.iter().enumerate() {
            let path = folder.join(format!("{name}.wav"));
            let clipped = write_wav(path, &sound(warp), RATE as f64, 2, Format::Pcm24);
            assert_eq!(clipped.expect("a file for each warp"), 0);
        }
    }
    let print = |cost: fn(usize, usize, usize, usize, f64) -> f64, effects: f64| {
        println!("Tracks x notes x oscillators x unison:");
        print!("{:11}", "");
        for (tracks, notes, unison) in SIZES {
            print!("{:>11}", format!("{tracks}x{notes}x2x{unison}"));
        }
        for (warp, name) in warps.iter().enumerate() {
            print!("\n{name:11}");
            for (tracks, notes, unison) in SIZES {
                print!("{:>11.2}", cost(warp, tracks, notes, unison, effects));
            }
        }
        println!();
    };
    println!("Percent of one core at 48 kHz, in blocks of 128, the fastest of 20 seconds.");
    print(cost, 0.);
    println!("With all seven effects:");
    print(cost, 1.);
    println!("The same in the block in which a new chord takes all voices, the fastest of 200.");
    print(change, 0.);
    println!("With all seven effects:");
    print(change, 1.);
    println!("What the effects add to one track:");
    let none = effects(&[]);
    for id in EFFECTS {
        let name = Instrument::WaveSynth.parameter(id).unwrap().group;
        println!("{name:11}{:>11.2}", effects(&[id]) - none);
    }
    println!("{:11}{:>11.2}", "All", effects(&EFFECTS) - none);
}
