//! What the Sampler has to sound like. All samples are made here.

mod cuts;
mod edits;
mod layers;
mod loops;
mod moving;
mod music;
mod playing;
mod presets;
mod reading;
mod shaping;
mod steps;
mod wearing;
mod window;

use moss_audio_engine::{
    AudioProcessor, AudioThreadGuard, CheckedAllocator, NoteEvent,
    NoteKind::{self, *},
    Transport,
};
use moss_instruments::{Controls, Instrument, Sample, create};
use moss_project_model::{FileHash, Sound, Zone, ZoneId};
use std::{f64::consts::TAU, time::Instant};

#[global_allocator]
static ALLOCATOR: CheckedAllocator = CheckedAllocator;

const RATE: f64 = 48000.;

/// Knobs by their numbers, with values in their units.
type Knobs<'a> = &'a [(u16, f64)];

fn event(frame: usize, key: u8, kind: NoteKind) -> NoteEvent {
    NoteEvent {
        offset: frame as u32,
        key,
        kind,
    }
}
fn on(frame: usize, key: u8) -> NoteEvent {
    event(frame, key, On { velocity: 1. })
}
fn off(frame: usize, key: u8) -> NoteEvent {
    event(frame, key, Off)
}
fn control(frame: usize, controller: u8, value: f32) -> NoteEvent {
    event(frame, 0, Control { controller, value })
}
/// Turns a knob to a value in its unit.
fn turn(frame: usize, id: u16, value: f64) -> NoteEvent {
    let knob = Instrument::Sampler.parameter(id).unwrap();
    let value = knob.to_unit(value) as f32;
    let id = id.into();
    event(frame, 0, Parameter { id, value })
}

/// A file of its own with a zone of its whole length, as a drop makes it.
fn sample(id: u8, frames: usize, f: impl Fn(usize) -> f64) -> Sample {
    let data = (0..frames).flat_map(|i| [f(i) as f32; 2]).collect();
    let zone = Zone::new(FileHash([id; 32]), frames as u64);
    let sound = Sound {
        release: Some(true),
        ..Sound::new(ZoneId::from_raw(id.into()), zone)
    };
    (sound, data)
}
fn wave(hz: f64, i: usize) -> f64 {
    (TAU * hz * i as f64 / RATE).sin()
}
fn tone(hz: f64, frames: usize, level: f64) -> Sample {
    sample(1, frames, |i| level * wave(hz, i))
}
/// From -0.5 to 0.5.
fn noise(frames: usize, seed: u32) -> Vec<f64> {
    let mut x = seed;
    let mut next = || {
        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(x as i32) / 4294967296.
    };
    (0..frames).map(|_| next()).collect()
}

/// A Sampler in a song, on the audio thread.
struct Player {
    device: Box<dyn AudioProcessor>,
    controls: Controls,
    rate: f64,
    block: usize,
    playing: bool,
    bpm: f64,
    /// How far the song is.
    frame: usize,
}

impl Player {
    fn new(knobs: &[(u16, f64)], samples: Vec<Sample>) -> Self {
        Self::at(RATE, knobs, samples)
    }

    fn at(rate: f64, knobs: &[(u16, f64)], samples: Vec<Sample>) -> Self {
        let (device, controls) = create(Instrument::Sampler, rate, knobs, samples);
        Self {
            device,
            controls,
            rate,
            block: 512,
            playing: true,
            bpm: 120.,
            frame: 0,
        }
    }

    /// The next frames on both sides. The events are in order and count from here.
    fn play(&mut self, frames: usize, events: &[NoteEvent]) -> [Vec<f32>; 2] {
        let sides = self.play_anything(frames, events);
        assert!(sides.iter().flatten().all(|x| x.abs() < 100.));
        sides
    }

    /// Also what is so loud that a file must be broken.
    fn play_anything(&mut self, frames: usize, events: &[NoteEvent]) -> [Vec<f32>; 2] {
        let [mut left, mut right] = [vec![0.; frames], vec![0.; frames]];
        let blocks = left.chunks_mut(self.block);
        for (i, (left, right)) in blocks.zip(right.chunks_mut(self.block)).enumerate() {
            let start = i * self.block;
            let of_block =
                |e: &&NoteEvent| (start..start + left.len()).contains(&(e.offset as usize));
            let mut events: Vec<_> = events.iter().filter(of_block).copied().collect();
            for event in &mut events {
                event.offset -= start as u32;
            }
            let frame = self.frame + if self.playing { start } else { 0 };
            let transport = Transport {
                playing: self.playing,
                bpm: self.bpm,
                position_beats: frame as f64 * self.bpm / (60. * self.rate),
                time_signature: (4, 4),
                bar_start_beats: 0.,
                bar: 0,
                position_samples: frame as i64,
                continuous_samples: 0,
                loop_beats: None,
            };
            let now = Instant::now();
            let _guard = AudioThreadGuard::enter();
            self.device.process(&transport, &events, now, left, right);
        }
        self.frame += if self.playing { frames } else { 0 };
        [left, right]
    }

    fn left(&mut self, frames: usize, events: &[NoteEvent]) -> Vec<f64> {
        let [left, _] = self.play(frames, events);
        left.into_iter().map(f64::from).collect()
    }
}

/// The left side of so many frames.
fn play(
    knobs: &[(u16, f64)],
    samples: Vec<Sample>,
    frames: usize,
    events: &[NoteEvent],
) -> Vec<f64> {
    Player::new(knobs, samples).left(frames, events)
}

#[cfg(target_arch = "x86_64")]
#[test]
#[ignore = "measures release performance on an idle machine"]
fn eight_subnormal_voices_cost_about_as_much_as_normal_voices() {
    const FRAMES: usize = 65_536;
    let notes = [53, 57, 60, 64, 67, 71, 74, 77].map(|key| on(0, key));
    let nanos_per_frame = |level| {
        let sample = sample(1, 4 * FRAMES, |_| level);
        let mut player = Player::new(&[], vec![sample]);
        player.play_anything(4096, &notes);

        let start = Instant::now();
        let sound = player.play_anything(FRAMES, &[]);
        std::hint::black_box(&sound);
        start.elapsed().as_secs_f64() * 1e9 / FRAMES as f64
    };
    let subnormal = f64::from(f32::MIN_POSITIVE) * 0.5;
    let times: [[f64; 2]; 7] =
        std::array::from_fn(|_| [nanos_per_frame(0.01), nanos_per_frame(subnormal)]);
    let [normal, subnormal] = [0, 1].map(|i| {
        let mut samples = times.map(|pair| pair[i]);
        samples.sort_by(f64::total_cmp);
        samples[samples.len() / 2]
    });
    println!("{subnormal:.1} ns/frame with subnormals, {normal:.1} ns/frame with normal samples");
    assert!(subnormal <= 1.2 * normal);
}

fn rms(x: &[f64]) -> f64 {
    (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt()
}
fn db(x: f64) -> f64 {
    20. * x.max(1e-12).log10()
}
fn peak(x: &[f64]) -> f64 {
    x.iter().fold(0f64, |most, v| most.max(v.abs()))
}
fn difference(a: &[f64], b: &[f64]) -> Vec<f64> {
    a.iter().zip(b).map(|(a, b)| a - b).collect()
}

/// How loud a tone of this frequency is, and the RMS of all the rest.
fn fit(x: &[f64], hz: f64, rate: f64) -> (f64, f64) {
    let turn = |i: usize| (TAU * hz * i as f64 / rate).sin_cos();
    let [mut ss, mut cc, mut sc, mut xs, mut xc] = [0.; 5];
    for (i, v) in x.iter().enumerate() {
        let (s, c) = turn(i);
        ss += s * s;
        cc += c * c;
        sc += s * c;
        xs += v * s;
        xc += v * c;
    }
    let det = ss * cc - sc * sc;
    let a = (xs * cc - xc * sc) / det;
    let b = (xc * ss - xs * sc) / det;
    let rest: Vec<_> = (x.iter().enumerate())
        .map(|(i, v)| {
            let (s, c) = turn(i);
            v - a * s - b * c
        })
        .collect();
    (a.hypot(b), rms(&rest))
}

/// The loudest moment above 2 kHz behind this frame, in dB: a click. The filter hears all
/// that came before, so that it has settled.
fn click(x: &[f64], from: usize, rate: f64) -> f64 {
    let (s, c) = (TAU * 2000. / rate).sin_cos();
    let mut y = x.to_vec();
    for q in [0.541, 1.307] {
        let alpha = s / (2. * q);
        let a = 1. + alpha;
        let (b0, b1) = ((1. + c) / 2. / a, -(1. + c) / a);
        let (a1, a2) = (-2. * c / a, (1. - alpha) / a);
        let (mut z1, mut z2) = (0., 0.);
        for v in &mut y {
            let out = b0 * *v + z1;
            z1 = b1 * *v - a1 * out + z2;
            z2 = b0 * *v - a2 * out;
            *v = out;
        }
    }
    db(peak(&y[from..]))
}

/// The power of each frequency, with a window whose sides are 92 dB down. Number i is
/// i * rate / x.len(), which is a power of two.
fn spectrum(x: &[f64]) -> Vec<f64> {
    let n = x.len();
    assert!(n.is_power_of_two());
    let window = |i: usize| {
        let t = TAU * i as f64 / n as f64;
        0.35875 - 0.48829 * t.cos() + 0.14128 * (2. * t).cos() - 0.01168 * (3. * t).cos()
    };
    let mut re: Vec<f64> = x.iter().enumerate().map(|(i, v)| v * window(i)).collect();
    let mut im = vec![0.; n];
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            re.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let half = len / 2;
        for k in 0..half {
            let (s, c) = (-TAU * k as f64 / len as f64).sin_cos();
            for i in (k..n).step_by(len) {
                let (a, b) = (re[i + half], im[i + half]);
                let (x, y) = (a * c - b * s, a * s + b * c);
                (re[i + half], im[i + half]) = (re[i] - x, im[i] - y);
                re[i] += x;
                im[i] += y;
            }
        }
        len *= 2;
    }
    (0..=n / 2).map(|i| re[i] * re[i] + im[i] * im[i]).collect()
}

/// How much is not a multiple of `hz`, against what is, in dB. Nobody hears what is above
/// 20 kHz.
fn wrong_tones(x: &[f64], hz: f64, rate: f64) -> f64 {
    let power = spectrum(x);
    let width = rate / x.len() as f64;
    let (mut right, mut wrong) = (0., 0.);
    let last = (20000. / width) as usize;
    for (i, p) in power[..=last].iter().enumerate().skip(8) {
        let far = (i as f64 * width / hz).round() * hz - i as f64 * width;
        if far.abs() <= 5. * width {
            right += p;
        } else {
            wrong += p;
        }
    }
    10. * (wrong / right).log10()
}
