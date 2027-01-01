//! Invented samples for the tests and the pictures.

use super::*;
use moss_project_model::{FileHash, Zone};
use moss_project_session::{FileState, Peaks};
use std::f64::consts::TAU;
use std::sync::{Arc, LazyLock};

const SECOND: u64 = 48_000;

/// The samples of a file, left and right in turn, and what one sees of them from afar.
type Sound = (Arc<[f32]>, Arc<Peaks>);

/// `wave` gets the time in seconds and a noise from -1 to 1.
pub(super) fn sound(length: f64, wave: impl Fn(f64, f64) -> f64) -> Sound {
    let frames = (length * SECOND as f64) as u64;
    let mut noise = 281_u64;
    let mut frame = |n: u64| {
        noise = noise
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        let noise = (noise >> 40) as f64 / f64::from(1 << 23) - 1.;
        [wave(n as f64 / SECOND as f64, noise) as f32; 2]
    };
    let samples: Arc<[f32]> = (0..frames).flat_map(&mut frame).collect();
    let mut peaks = Peaks::new();
    peaks.append(&samples).expect("whole frames");
    (samples, Arc::new(peaks))
}

/// A few voices that swell.
static CHOIR: LazyLock<Sound> = LazyLock::new(|| {
    sound(4.2, |t, noise| {
        let p = TAU * 130. * t + 0.09 * (4.7 * t).sin();
        let swell = (1. - (-5. * t).exp()) * (1. - (-8. * (4.2 - t)).exp());
        let voices = p.sin()
            + 0.37 * (2. * p + 0.12 * t.sin()).sin()
            + 0.29 * (3. * p).sin()
            + 0.24 * (4. * p + 0.7).sin()
            + 0.12 * noise;
        let slow = 0.61
            + 0.2 * (0.69 * TAU * t - 0.21).sin()
            + 0.14 * (1.48 * TAU * t + 0.7).sin()
            + 0.05 * (4. * TAU * t).sin();
        swell * voices * slow
    })
});

static SNARE: LazyLock<Sound> = LazyLock::new(|| {
    sound(0.49, |t, noise| {
        let ring = 0.63 * (191. * TAU * t).sin() + 0.24 * (335. * TAU * t).sin();
        ring * (-21. * t).exp() + 0.78 * noise * (-13. * t).exp()
    })
});

fn recording(id: u128, name: &str, length: f64) -> ZoneView {
    let file = FileHash([id as u8; 32]);
    let frames = (length * SECOND as f64) as u64;
    ZoneView {
        analysis: None,
        tempo: (120., false),
        id: ZoneId::from_raw(id),
        zone: Zone::new(file, frames),
        bounce: false,
        release: None,
        turn_of: None,
        name: name.into(),
        samples: None,
        peaks: None,
        state: FileState::Ready,
    }
}

impl ZoneView {
    fn with(mut self, (samples, peaks): &Sound) -> Self {
        self.samples = Some(samples.clone());
        self.peaks = Some(peaks.clone());
        self
    }
}

/// Six samples on the keys. The second one is open and loops, and two recordings take turns with
/// the third.
pub(super) fn samples(data: &mut PanelData) {
    let names = ["C2", "C3", "F3", "C4", "F4", "C5"];
    let sample =
        |(n, key): (usize, &str)| recording(n as u128 + 1, &format!("Tape Choir {key}"), 4.2);
    let sample = |named| sample(named).with(&CHOIR);
    data.zones = names.into_iter().enumerate().map(sample).collect();
    let second = &mut data.zones[1];
    second.zone.sustain = Some((SECOND * 27 / 20, SECOND * 18 / 5));
    second.zone.crossfade = SECOND * 18 / 100;
    second.release = Some(true);
    let turn = |n: u128| ZoneView {
        turn_of: Some(ZoneId::from_raw(3)),
        ..recording(10 + n, &format!("Tape Choir F3 {}", n + 2), 3.9)
    };
    data.turns = [0, 1].map(turn).into();
}

pub(super) fn one_hit(data: &mut PanelData) {
    data.zones = vec![recording(1, "Oak Snare 1", 0.49).with(&SNARE)];
}

/// The second of `samples` with a part of the sound.
pub(super) fn second(part: Option<u8>) -> Open {
    Open {
        part,
        chosen: Some(2),
        ..Open::default()
    }
}

/// How long the break is, and each of its sixteen hits.
const BREAK: f64 = 5.217;
const HIT: u64 = (BREAK * SECOND as f64 / 16.) as u64;

static BEATS: LazyLock<Sound> = LazyLock::new(|| {
    sound(BREAK, |t, noise| {
        let hit = (t * SECOND as f64 / HIT as f64).floor();
        let since = t - hit * HIT as f64 / SECOND as f64;
        let (strong, tone, length) = match hit as usize % 8 {
            0 | 3 | 6 => (0.9, 56., 9.),
            2 | 5 => (1., 190., 11.),
            _ => (0.42, 900., 34.),
        };
        let body = (TAU * tone * since).sin() * (-length * since).exp();
        let edge = noise * (-1.7 * length * since).exp();
        let shorter = if hit < 16. { 1. } else { 0. };
        strong * shorter * (0.62 * body + 0.55 * edge)
    })
});

/// A break that is not cut yet, and Moss knows its hits.
pub(super) fn one_break(data: &mut PanelData) {
    let transients = (1..16).map(|n| moss_project_session::Transient {
        frame: n * HIT,
        loudest: n * HIT,
        strength: if n % 2 == 0 { 1. } else { 0.4 },
    });
    let mut view = recording(1, "Dusty Break 92", BREAK).with(&BEATS);
    view.tempo = (92., true);
    view.analysis = Some(Arc::new(moss_project_session::Analysis {
        transients: transients.collect(),
        mode: moss_project_model::FlexMode::Slicing,
    }));
    data.zones = vec![view];
    data.turns = Vec::new();
    data.values.insert(MODE, SLICE);
}

/// The same with a slice for each hit, on the keys from C1 on.
pub(super) fn slices(data: &mut PanelData) {
    one_break(data);
    let whole = data.zones.remove(0);
    let slice = |n: u64| {
        let mut slice = whole.clone();
        slice.id = ZoneId::from_raw(u128::from(n) + 1);
        slice.zone.start = n * HIT;
        slice.zone.end = if n == 15 {
            whole.frames()
        } else {
            (n + 1) * HIT
        };
        slice.zone.root = 36 + n as u8;
        slice.zone.keys = (slice.zone.root, slice.zone.root);
        slice
    };
    data.zones = (0..16).map(slice).collect();
}

pub(super) fn open(chosen: u128) -> Open {
    Open {
        chosen: Some(chosen),
        ..Open::default()
    }
}

/// The places in a ten-minute recording with a loop of nine minutes.
#[cfg(any(test, all(feature = "offscreen", feature = "capture")))]
pub(super) fn long_take() -> ZoneView {
    let mut view = recording(2, "Long Take", 600.);
    view.zone.sustain = Some((SECOND * 30, SECOND * 570));
    view.zone.crossfade = SECOND / 2;
    view.release = Some(true);
    view
}

/// Ten minutes of sound, such as a whole performance.
#[cfg(all(feature = "offscreen", feature = "capture"))]
pub(super) fn minutes(data: &mut PanelData) {
    static LONG: LazyLock<Sound> = LazyLock::new(|| {
        sound(600., |t, noise| {
            let swell = 0.55 + 0.45 * (0.7 * t).sin();
            swell * (0.6 * (TAU * 110. * t).sin() + 0.2 * noise)
        })
    });
    samples(data);
    data.zones[1] = long_take().with(&LONG);
}

/// The five octaves of a piano, with three strengths and three recordings of the middle F.
pub(super) fn piano(data: &mut PanelData) {
    fn root(index: usize) -> u8 {
        41 + 12 * (index / 3) as u8
    }

    static PIANO: LazyLock<[Sound; 17]> = LazyLock::new(|| {
        std::array::from_fn(|take| {
            let index = if take < 15 { take } else { 7 };
            let pitch = 440. * ((f64::from(root(index)) - 69.) / 12.).exp2();
            let strength = (index % 3) as f64;
            let difference = if take < 15 {
                0.
            } else {
                (take - 14) as f64 * 0.08
            };
            sound(1.6, |t, noise| {
                let phase = TAU * pitch * t;
                let weight = 0.14 + 0.10 * strength + difference;
                let body = phase.sin()
                    + weight * (phase * 2.003 + difference).sin()
                    + 0.12 * (phase * 3.01).sin()
                    + weight * (phase * 4.02).sin();
                let attack = (1. - (-900. * t).exp()) * (-3.8 * t).exp();
                let felt = 0.15 * noise * (-65. * t).exp();
                (0.26 + 0.15 * strength) * attack * body + felt
            })
        })
    });
    let layers = [("p", (1, 43)), ("mf", (44, 87)), ("f", (88, 127))];
    data.zones = (0..15)
        .map(|index| {
            let id = index as u128 + 1;
            let (strength, velocities) = layers[index % 3];
            let suffix = if id == 8 { " 1" } else { "" };
            let octave = index / 3 + 1;
            let name = format!("Felt Piano F{octave} {strength}{suffix}");
            let root = root(index);
            let low = root - 5;
            let mut view = recording(id, &name, 1.6).with(&PIANO[index]);
            view.zone.keys = (low, low + 11);
            view.zone.root = root;
            view.zone.velocities = velocities;
            view
        })
        .collect();
    data.turns = [2, 3]
        .map(|take| {
            let first = &data.zones[7];
            let name = format!("Felt Piano F3 mf {take}");
            let mut view = recording(15 + take, &name, 1.6).with(&PIANO[13 + take as usize]);
            view.turn_of = Some(first.id);
            view.zone = Zone {
                root: first.zone.root,
                keys: first.zone.keys,
                velocities: first.zone.velocities,
                ..view.zone
            };
            view
        })
        .into();
    data.values.insert(mapping::LAYER_FADE, 16.);
}

/// A full round robin for the scrollbar and the choice of a later recording.
pub(super) fn many_turns(data: &mut PanelData) {
    piano(data);
    for n in 4..=moss_project_model::MOST_TURNS {
        let mut turn = data.turns[n % 2].clone();
        turn.id = ZoneId::from_raw(n as u128 + 15);
        turn.name = format!("Felt Piano F3 mf {n}");
        data.turns.push(turn);
    }
}

/// Two recordings share one key and velocity rectangle.
pub(super) fn stacked(data: &mut PanelData) {
    piano(data);
    // Use the same place and another waveform, and leave the original recordings in the zone.
    let mut other = data.zones[7].clone();
    other.id = ZoneId::from_raw(20);
    other.name = "Felt Piano F3 mf Layer".into();
    other.zone.reverse = true;
    data.zones.push(other);
}

/// A single recording of sixteen hits. Each zone trims it to its own sound.
pub(super) fn kit(data: &mut PanelData) {
    const LENGTH: f64 = 0.68;
    const FRAMES: u64 = (LENGTH * SECOND as f64) as u64;
    static DRUMS: LazyLock<Sound> = LazyLock::new(|| {
        sound(16. * LENGTH, |time, noise| {
            let hit = (time / LENGTH) as usize;
            let t = time - hit as f64 * LENGTH;
            let (hz, tail, grain) = match hit {
                0 => (48., 11., 0.10),
                1 => (750., 48., 0.35),
                2 => (185., 13., 0.66),
                3 => (900., 19., 0.90),
                4 => (105., 11., 0.12),
                5..=7 => (446., 38. - (hit - 5) as f64 * 5., 0.88),
                8 => (580., 28., 0.80),
                9 => (139., 13., 0.13),
                10 => (540., 7., 0.83),
                11 => (215., 15., 0.20),
                12 | 13 => (390., 5. + (hit - 12) as f64, 0.69),
                14 => (540., 6., 0.48),
                _ => (562., 12., 0.07),
            };
            let phase = TAU * hz * (t + (1. - (-20. * t).exp()) * 0.02);
            let ring = 0.62 * phase.sin() + 0.29 * (1.48 * phase).sin();
            let noise = noise * (0.8 + 0.2 * (TAU * 613. * t).sin());
            let end = (1. - t / LENGTH).clamp(0., 1.).sqrt();
            ((1. - grain) * ring + grain * noise) * (-tail * t).exp() * end
        })
    });
    let hits = [
        ("Kick", 36, (1, 127), 0),
        ("Side Stick", 37, (1, 127), 0),
        ("Snare", 38, (1, 127), 0),
        ("Clap", 39, (1, 127), 0),
        ("Low Tom", 41, (1, 127), 0),
        ("Hat Closed 1", 42, (1, 43), 1),
        ("Hat Closed 2", 42, (44, 87), 1),
        ("Hat Closed 3", 42, (88, 127), 1),
        ("Hat Pedal", 44, (1, 127), 1),
        ("Mid Tom", 45, (1, 127), 0),
        ("Hat Open", 46, (1, 127), 1),
        ("High Tom", 48, (1, 127), 0),
        ("Crash 1", 49, (1, 70), 0),
        ("Crash 2", 49, (71, 127), 0),
        ("Ride", 51, (1, 127), 0),
        ("Cowbell", 56, (1, 127), 0),
    ];
    let whole = recording(32, "Drum Kit", 16. * LENGTH).with(&DRUMS);
    data.zones = hits
        .into_iter()
        .enumerate()
        .map(|(n, (name, key, velocities, choke))| {
            let mut view = whole.clone();
            view.id = ZoneId::from_raw(n as u128 + 1);
            view.name = name.into();
            view.zone = Zone {
                root: key,
                keys: (key, key),
                velocities,
                choke,
                start: n as u64 * FRAMES,
                end: (n as u64 + 1) * FRAMES,
                ..view.zone
            };
            view
        })
        .collect();
    data.turns.clear();
}

pub(super) fn mapped(chosen: u128) -> Open {
    Open {
        page: MAPPING,
        ..open(chosen)
    }
}
