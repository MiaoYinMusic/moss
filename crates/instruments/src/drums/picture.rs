//! A picture of a hit, made by the voice that plays it, and what a window has to know about a
//! sound.

use super::{
    body::Body,
    chance::Chance,
    filter::response,
    lines,
    parameters::{KNOBS, Knobs, Of, of},
    sounds::sound,
    step::FRAMES,
    voice::{Hit, PadFilter, Voice},
};
use crate::wave::transform;
use moss_sound_kit::{Manual, level::power_db, log2, octaves, sine};

const RATE: f64 = 48000.;
/// How many frames the spectrum hears. A third of a second.
const HEARD: usize = 1 << 14;
/// The bands of a spectrum, from 20 Hz to 20 kHz.
pub const BANDS: usize = 96;

/// The wave of one hit.
pub struct PadWave {
    /// How long the columns are together.
    pub seconds: f64,
    /// The lowest and the highest sample of each part of that time.
    pub columns: Vec<[f32; 2]>,
    /// How high the body is there, in Hertz. 0 is no pitch.
    pub pitch: Vec<f32>,
}

/// The wave of a whole hit, and its spectrum.
pub struct PadPicture {
    pub seconds: f64,
    pub columns: Vec<[f32; 2]>,
    pub pitch: Vec<f32>,
    /// In decibels. A sine at full scale is 0.
    pub spectrum: [f32; BANDS],
}

/// One hit without the kit, from velocity 0 to 1. The columns share `span` seconds, or else the
/// whole hit. What is behind the end of the hit is 0. A long hit takes some milliseconds, so not
/// on the main thread.
pub fn pad_wave(
    values: &[(u16, f64)],
    pad: usize,
    velocity: f64,
    span: Option<f64>,
    columns: usize,
) -> PadWave {
    let frames = span.map(|seconds| (seconds.max(0.) * RATE).round() as usize);
    Struck::new(values, pad, velocity, frames).columns(columns)
}

pub fn pad_picture(values: &[(u16, f64)], pad: usize, velocity: f64, columns: usize) -> PadPicture {
    let struck = Struck::new(values, pad, velocity, None);
    let wave = struck.columns(columns);
    PadPicture {
        seconds: wave.seconds,
        columns: wave.columns,
        pitch: wave.pitch,
        spectrum: spectrum(&struck.wave),
    }
}

struct Struck {
    wave: Vec<f32>,
    /// Of each step.
    pitches: Vec<f32>,
}

impl Struck {
    /// So many frames of a hit, or all.
    fn new(values: &[(u16, f64)], pad: usize, velocity: f64, frames: Option<usize>) -> Self {
        let mut knobs = Knobs::new(std::array::from_fn(|i| {
            Manual::new(&KNOBS[i], values).get()
        }));
        // A picture does not turn, and it is the same each time.
        knobs.set(of(pad, Of::Pan), 0.);
        let sound = sound(knobs.pad(pad, Of::Sound) as usize);
        if let Some(cymbal) = &sound.cymbal {
            lines::build(cymbal.metal);
        }
        let hit = Hit {
            pad,
            number: 1,
            sound,
            velocity: velocity.clamp(1. / 127., 1.),
            chance: &Chance::new(0, pad, 0.),
            rate: RATE,
        };
        let mut voice = Voice::new(&hit, &knobs);
        let (mut wave, mut pitches) = (Vec::new(), Vec::new());
        while !voice.is_over() && frames.is_none_or(|frames| wave.len() < frames) {
            let mut mix = [[0.; FRAMES]; 3];
            voice.add(&knobs, 1., &mut mix, FRAMES);
            pitches.push(voice.pitch());
            wave.extend(mix[0]);
        }
        wave.resize(frames.unwrap_or(wave.len()), 0.);
        Self { wave, pitches }
    }

    fn columns(&self, columns: usize) -> PadWave {
        let from = |column: usize| column * self.wave.len() / columns.max(1);
        let ends = |column: usize| {
            let part = &self.wave[from(column)..];
            let length = (from(column + 1) - from(column)).max(1);
            let ends = part.iter().take(length);
            let ends = ends.fold([f32::MAX, f32::MIN], |[low, high], x| {
                [low.min(*x), high.max(*x)]
            });
            if part.is_empty() { [0.; 2] } else { ends }
        };
        let pitch = |column| self.pitches.get(from(column) / FRAMES).copied();
        PadWave {
            seconds: self.wave.len() as f64 / RATE,
            columns: (0..columns).map(ends).collect(),
            pitch: (0..columns)
                .map(|column| pitch(column).unwrap_or_default())
                .collect(),
        }
    }
}

/// The strongest line of each band.
fn spectrum(wave: &[f32]) -> [f32; BANDS] {
    let mut lines = vec![[0.; 2]; HEARD];
    for (i, (line, x)) in lines.iter_mut().zip(wave).enumerate() {
        // A hit begins at once, so only the end is faded.
        let way = i as f64 / HEARD as f64;
        line[0] = f64::from(*x) * (0.5 + 0.5 * sine(0.5 * way + 0.25));
    }
    transform(&mut lines, -1.);
    let line = |hertz: f64| hertz * HEARD as f64 / RATE;
    std::array::from_fn(|band| {
        let edge = |band: usize| line(20. * octaves(log2(1000.) * band as f64 / BANDS as f64));
        let (from, to) = (edge(band) as usize, edge(band + 1) as usize);
        let power = (lines[from..=to.max(from)].iter())
            .map(|[a, b]| a * a + b * b)
            .fold(0., f64::max);
        // Two lines belong to a sine, and the fade takes half of it.
        let full = (HEARD as f64 / 4.).powi(2);
        (3.010_299_956_639_812 * log2(power / full + 1e-12)) as f32
    })
}

/// Which of the knobs from Sound to Choke do something on a sound: a bit for each, in the order
/// of their ids.
pub fn uses(number: usize) -> u32 {
    let sound = sound(number);
    let bit = |of: Of| 1 << (of as usize - Of::Sound as usize);
    let mut all = (1 << (Of::Choke as usize - Of::Sound as usize + 1)) - 1;
    if !sound.is_struck() {
        all &= !bit(Of::Strike);
    }
    if matches!(sound.body, Body::None) {
        all &= !(bit(Of::Body) | bit(Of::Sweep) | bit(Of::SweepTime));
    }
    if sound.hiss.is_none() && sound.cymbal.is_none() {
        all &= !(bit(Of::Noise) | bit(Of::NoiseDecay));
    }
    all
}

/// The layer that a picture shows largest: Noise for a sound without a body and for the rides,
/// whose metal rings on when the body is over, and otherwise Body.
pub fn front(number: usize) -> Of {
    let sound = sound(number);
    if matches!(sound.body, Body::None) || sound.cymbal.is_some() {
        Of::Noise
    } else {
        Of::Body
    }
}

/// How much louder Filter at `knob` makes a sine, in decibels.
pub fn pad_filter(knob: f64, hertz: f64) -> f64 {
    let way = knob * 0.01;
    let (pass, corner) = PadFilter::corner(way);
    let wet = f64::from(PadFilter::share(way));
    let [real, imaginary] = response(pass, corner, PadFilter::QUALITY, hertz, RATE);
    power_db((1. + (real - 1.) * wet).powi(2) + (imaginary * wet).powi(2))
}

/// Where Filter at `knob` cuts, in Hertz. `None` where it lets everything through.
pub fn pad_corner(knob: f64) -> Option<f64> {
    (knob != 0.).then(|| PadFilter::corner(knob * 0.01).1)
}

/// How high the body of a sound is with this Tune, in Hertz. `None` if it has no pitch.
pub fn pitch(number: usize, tune: f64) -> Option<f64> {
    let hertz = match &sound(number).body {
        Body::None => return None,
        Body::Skin(skin) => skin.hertz,
        Body::Tone(tone) => tone.hertz,
    };
    Some(hertz * octaves(tune / 12.))
}
