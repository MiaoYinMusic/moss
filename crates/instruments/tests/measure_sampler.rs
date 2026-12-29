//! Measures the cost and the sound of the Sampler and prints a table. It judges nothing.
//! cargo test --release -p moss-instruments --test measure_sampler -- --ignored --nocapture --test-threads=1

use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_instruments::*;
use moss_project_model::{FileHash, Sound, Zone, ZoneId};
use std::{f64::consts::TAU, sync::Arc, time::Instant};

const T: Transport = Transport {
    playing: true,
    bpm: 120.,
    position_beats: 0.,
    time_signature: (4, 4),
    bar_start_beats: 0.,
    bar: 0,
    position_samples: 0,
    continuous_samples: 0,
    loop_beats: None,
};
const RATE: f64 = 48000.;

fn row(group: &str, case: &str, value: f64, unit: &str) {
    println!("CSV,{group},{case},{value:.4},{unit}");
}
fn event(offset: usize, key: u8, kind: NoteKind) -> NoteEvent {
    NoteEvent {
        offset: offset as u32,
        key,
        kind,
    }
}
fn on(offset: usize, key: u8, velocity: f32) -> NoteEvent {
    event(offset, key, NoteKind::On { velocity })
}
fn off(offset: usize, key: u8) -> NoteEvent {
    event(offset, key, NoteKind::Off)
}
fn sample(frames: usize, f: impl Fn(usize) -> [f64; 2]) -> Sample {
    let data: Arc<[f32]> = (0..frames).flat_map(|i| f(i).map(|x| x as f32)).collect();
    let zone = Zone::new(FileHash([1; 32]), frames as u64);
    let sound = Sound {
        release: Some(true),
        ..Sound::new(ZoneId::from_raw(1), zone)
    };
    (sound, data)
}
/// Copies of one zone would take turns.
fn apart(mut samples: Vec<Sample>) -> Vec<Sample> {
    for (i, (sound, _)) in samples.iter_mut().enumerate() {
        sound.id = ZoneId::from_raw(i as u128 + 1);
    }
    samples
}
/// The song so many frames after its start.
fn song(frame: usize, rate: f64) -> Transport {
    Transport {
        position_beats: frame as f64 * T.bpm / (60. * rate),
        position_samples: frame as i64,
        ..T
    }
}
fn tone(hz: f64, frames: usize, level: f64) -> Sample {
    sample(frames, |i| {
        [level * (TAU * hz * i as f64 / 48000.).sin(); 2]
    })
}
fn noise(frames: usize, seed: u32) -> Sample {
    let mut x = seed;
    let mut values = Vec::with_capacity(frames);
    for _ in 0..frames {
        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
        values.push(f64::from(x as i32) / 2147483648. * 0.5);
    }
    sample(frames, move |i| [values[i]; 2])
}
fn render(
    p: &mut dyn AudioProcessor,
    frames: usize,
    block: usize,
    events: &[NoteEvent],
) -> [Vec<f64>; 2] {
    let now = Instant::now();
    let (mut l, mut r) = (vec![0f32; frames], vec![0f32; frames]);
    let mut next = 0;
    let mut start = 0;
    while start < frames {
        let n = block.min(frames - start);
        let first = next;
        while next < events.len() && (events[next].offset as usize) < start + n {
            next += 1;
        }
        let local: Vec<_> = events[first..next]
            .iter()
            .map(|e| NoteEvent {
                offset: e.offset - start as u32,
                ..*e
            })
            .collect();
        let range = start..start + n;
        let song = song(start, RATE);
        p.process(&song, &local, now, &mut l[range.clone()], &mut r[range]);
        start += n;
    }
    [l, r].map(|x| x.into_iter().map(f64::from).collect())
}
fn play(
    values: &[(u16, f64)],
    samples: Vec<Sample>,
    frames: usize,
    events: &[NoteEvent],
) -> Vec<f64> {
    let (mut p, _) = create(Instrument::Sampler, RATE, values, apart(samples));
    let [l, _] = render(&mut *p, frames, 256, events);
    l
}
fn rms(x: &[f64]) -> f64 {
    (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt()
}
fn db(x: f64) -> f64 {
    20. * x.max(1e-12).log10()
}

/// Amplitude of a sine of this frequency, and the RMS of what is left without it.
fn fit(x: &[f64], hz: f64, rate: f64) -> (f64, f64) {
    let (mut ss, mut cc, mut sc, mut xs, mut xc) = (0., 0., 0., 0., 0.);
    for (i, v) in x.iter().enumerate() {
        let (s, c) = (TAU * hz * i as f64 / rate).sin_cos();
        ss += s * s;
        cc += c * c;
        sc += s * c;
        xs += v * s;
        xc += v * c;
    }
    let det = ss * cc - sc * sc;
    let a = (xs * cc - xc * sc) / det;
    let b = (xc * ss - xs * sc) / det;
    let rest: Vec<_> = x
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let (s, c) = (TAU * hz * i as f64 / rate).sin_cos();
            v - a * s - b * c
        })
        .collect();
    (a.hypot(b), rms(&rest))
}

/// Power spectrum with a four-term Blackman-Harris window. Bin i is i * rate / n.
fn spectrum(x: &[f64]) -> Vec<f64> {
    let n = x.len();
    assert!(n.is_power_of_two());
    let mut re: Vec<f64> = x
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let t = TAU * i as f64 / n as f64;
            v * (0.35875 - 0.48829 * t.cos() + 0.14128 * (2. * t).cos() - 0.01168 * (3. * t).cos())
        })
        .collect();
    let mut im = vec![0.; n];
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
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
                let (tr, ti) = (a * c - b * s, a * s + b * c);
                re[i + half] = re[i] - tr;
                im[i + half] = im[i] - ti;
                re[i] += tr;
                im[i] += ti;
            }
        }
        len *= 2;
    }
    (0..=n / 2).map(|i| re[i] * re[i] + im[i] * im[i]).collect()
}

/// The loudest moment above 2 kHz behind this frame: a click. The filter hears all
/// that came before, so that it has settled.
fn click(x: &[f64], from: usize) -> f64 {
    let w = TAU * 2000. / RATE;
    let (s, c) = w.sin_cos();
    let mut y = x.to_vec();
    for q in [0.541, 1.307] {
        let alpha = s / (2. * q);
        let a0 = 1. + alpha;
        let (b0, b1, a1, a2) = (
            (1. + c) / 2. / a0,
            -(1. + c) / a0,
            -2. * c / a0,
            (1. - alpha) / a0,
        );
        let (mut z1, mut z2) = (0., 0.);
        for v in &mut y {
            let input = *v;
            let out = b0 * input + z1;
            z1 = b1 * input - a1 * out + z2;
            z2 = b0 * input - a2 * out;
            *v = out;
        }
    }
    y[from..].iter().fold(0f64, |m, v| m.max(v.abs()))
}

#[test]
#[ignore = "measures"]
fn cost() {
    let long = noise(480_000, 7);
    let looped = |fade: u64| {
        let mut s = long.clone();
        s.0.zone.sustain = Some((0, 480_000));
        s.0.zone.crossfade = fade;
        s
    };
    let mut short = looped(4800);
    short.0.zone.sustain = Some((0, 9600));
    // A loop of the whole file has no sound around it for a fade.
    let mut half = looped(150_000);
    half.0.zone.sustain = Some((100_000, 400_000));
    let keys = |count: usize, first: u8| -> Vec<NoteEvent> {
        (0..count).map(|i| on(0, first + i as u8, 0.8)).collect()
    };
    let low_pass: &[(u16, f64)] = &[(2000, 0.), (2001, 3000.), (2003, 24.)];
    let driven: &[(u16, f64)] = &[
        (2000, 0.),
        (2001, 3000.),
        (2003, 24.),
        (2050, 1.),
        (7000, 0.2),
        (7011, 12.),
        (7031, 12.),
        (2057, 50.),
        (2051, 9.),
    ];
    let moving = &driven[..8];
    let layers = || {
        let mut other = looped(0);
        other.0.zone.pan = 0.3;
        vec![looped(0), other]
    };
    type Case<'a> = (
        &'a str,
        Instrument,
        &'a [(u16, f64)],
        Vec<Sample>,
        Vec<NoteEvent>,
        f64,
    );
    let sampler = Instrument::Sampler;
    let at = |mut s: Sample, root: u8| {
        s.0.zone.root = root;
        s
    };
    let cases: Vec<Case> = vec![
        ("idle", sampler, &[], vec![looped(0)], vec![], RATE),
        (
            "1 voice at the root",
            sampler,
            &[],
            vec![looped(0)],
            keys(1, 60),
            RATE,
        ),
        (
            "1 voice +5 st",
            sampler,
            &[],
            vec![looped(0)],
            keys(1, 65),
            RATE,
        ),
        (
            "8 voices +1..+8 st",
            sampler,
            &[],
            vec![looped(0)],
            keys(8, 61),
            RATE,
        ),
        (
            "8 voices -12..-5 st",
            sampler,
            &[],
            vec![looped(0)],
            keys(8, 48),
            RATE,
        ),
        (
            "8 voices +1..+8 st low-pass",
            sampler,
            low_pass,
            vec![looped(0)],
            keys(8, 61),
            RATE,
        ),
        (
            "8 voices +24..+31 st",
            sampler,
            &[],
            vec![looped(0)],
            keys(8, 84),
            RATE,
        ),
        (
            "8 voices always in the fade of a loop",
            sampler,
            &[],
            vec![short],
            keys(8, 61),
            RATE,
        ),
        (
            "8 notes with 2 layers",
            sampler,
            &[],
            layers(),
            keys(8, 61),
            RATE,
        ),
        (
            "32 voices +1..+32 st",
            sampler,
            &[],
            vec![looped(0)],
            keys(32, 61),
            RATE,
        ),
        (
            "64 voices -32..+31 st",
            sampler,
            &[],
            vec![looped(0)],
            keys(64, 28),
            RATE,
        ),
        (
            "64 voices +12..+75 st",
            sampler,
            &[],
            vec![at(looped(0), 36)],
            keys(64, 48),
            RATE,
        ),
        (
            "8 voices +1..+8 st at 96 kHz",
            sampler,
            &[],
            vec![looped(0)],
            keys(8, 61),
            96000.,
        ),
        (
            "8 voices +1..+8 st at 192 kHz",
            sampler,
            &[],
            vec![looped(0)],
            keys(8, 61),
            192000.,
        ),
        (
            "8 voices half of the time in the fade of a loop",
            sampler,
            &[(2047, 40.)],
            vec![half],
            keys(8, 61),
            RATE,
        ),
        (
            "8 voices Sample Rate 26000",
            sampler,
            &[(2052, 26000.)],
            vec![looped(0)],
            keys(8, 61),
            RATE,
        ),
        (
            "8 voices 24 dB, 3 envelopes, 2 LFOs",
            sampler,
            moving,
            vec![looped(0)],
            keys(8, 61),
            RATE,
        ),
        (
            "8 voices 24 dB, 3 envelopes, 2 LFOs, Drive",
            sampler,
            driven,
            vec![looped(0)],
            keys(8, 61),
            RATE,
        ),
        (
            "Synth default 8 voices",
            Instrument::Synth,
            &[],
            vec![],
            keys(8, 48),
            RATE,
        ),
    ];
    for (name, kind, values, samples, events, rate) in cases {
        for block in [64, 256, 1024] {
            let (mut p, _) = create(kind, rate, values, apart(samples.clone()));
            render(&mut *p, 1024, block, &events);
            let frames = 8192;
            let (mut l, mut r) = (vec![0f32; block], vec![0f32; block]);
            let mut times = Vec::new();
            let mut frame = 1024;
            for _ in 0..41 {
                let start = Instant::now();
                for _ in 0..frames / block {
                    p.process(&song(frame, rate), &[], start, &mut l, &mut r);
                    frame += block;
                }
                times.push(start.elapsed().as_nanos() as f64 / frames as f64);
            }
            assert!(events.is_empty() || l.iter().any(|v| *v != 0.));
            times.sort_by(f64::total_cmp);
            row(
                "cost",
                &format!("{name} block {block} fastest"),
                times[0],
                "ns/frame",
            );
            row(
                "cost",
                &format!("{name} block {block} median"),
                times[20],
                "ns/frame",
            );
            row(
                "cost",
                &format!("{name} block {block} slow"),
                times[37],
                "ns/frame",
            );
        }
    }
}

/// The most that one block costs, when 16 of 64 notes have to make room at once.
#[test]
#[ignore = "measures"]
fn loudest_block() {
    let mut zone = noise(480_000, 7);
    zone.0.zone.sustain = Some((0, 480_000));
    let block = 64;
    let mut worst = Vec::new();
    for _ in 0..20 {
        let (mut p, _) = create(Instrument::Sampler, RATE, &[], vec![zone.clone()]);
        let first: Vec<_> = (0..64).map(|i| on(0, 28 + i, 0.8)).collect();
        render(&mut *p, 1024, block, &first);
        let more: Vec<_> = (0..16).map(|i| on(0, 92 - i, 0.8)).collect();
        let (mut l, mut r) = (vec![0f32; block], vec![0f32; block]);
        let most = (0..4).map(|i| {
            let events = if i == 0 { &more[..] } else { &[] };
            let start = Instant::now();
            p.process(&song(1024 + i * block, RATE), events, start, &mut l, &mut r);
            start.elapsed().as_nanos() as f64 / block as f64
        });
        worst.push(most.fold(0., f64::max));
    }
    worst.sort_by(f64::total_cmp);
    row(
        "cost",
        "64 voices, 16 new at once, block 64",
        worst[10],
        "ns/frame",
    );
}

#[test]
#[ignore = "measures"]
fn interpolation() {
    for (st, root, cents) in [
        (0, 60, 50.),
        (1, 60, 0.),
        (7, 60, 0.),
        (12, 60, 0.),
        (19, 60, 0.),
        (24, 60, 0.),
        (30, 60, 0.),
        (36, 60, 0.),
        (48, 60, 0.),
        (-5, 60, 0.),
        (-12, 60, 0.),
        (-24, 60, 0.),
    ] {
        for hz in [100., 1000., 5000., 10000., 15000., 18000., 20000., 22000.] {
            let mut s = tone(hz, 48000 * 8, 0.5);
            s.0.zone.root = root;
            s.0.zone.cents = cents;
            let shift = f64::from(st) + cents / 100.;
            let ratio = 2f64.powf(shift / 12.);
            let need = 20000;
            let x = play(
                &[],
                vec![s],
                need,
                &[on(0, (i32::from(root) + st) as u8, 1.)],
            );
            let x = &x[1000..];
            let out = hz * ratio;
            let case = format!("{shift:+} st, {hz} Hz in the file, {out:.0} Hz heard");
            if out < 24000. {
                let (level, rest) = fit(x, out, RATE);
                row("interpolation level", &case, db(level / 0.5), "dB");
                row(
                    "interpolation error",
                    &case,
                    db(rest / (0.5 / 2f64.sqrt())),
                    "dB",
                );
            } else {
                row(
                    "alias of what lies above 24 kHz",
                    &case,
                    db(rms(x) / (0.5 / 2f64.sqrt())),
                    "dB",
                );
            }
        }
    }
    // A bright tone, as in a real sample.
    let bright = sample(48000 * 24, |i| {
        let t = 220. * i as f64 / 48000.;
        let v: f64 = (1..=90)
            .map(|k| (TAU * t * f64::from(k)).sin() / f64::from(k))
            .sum();
        [v * 0.3; 2]
    });
    for st in [7i32, 12, 19, 24, 30, 36, 48, -12] {
        let x = play(
            &[],
            vec![bright.clone()],
            70000,
            &[on(0, (60 + st) as u8, 1.)],
        );
        let power = spectrum(&x[2000..2000 + 65536]);
        let base = 220. * 2f64.powf(f64::from(st) / 12.) * 65536. / RATE;
        let total: f64 = power.iter().sum();
        let (mut rest, mut worst) = (0., (0f64, 0));
        let top = power.iter().copied().fold(0., f64::max);
        for (i, p) in power.iter().enumerate().skip(8) {
            let k = (i as f64 / base).round().max(1.);
            if (i as f64 - k * base).abs() > 8. && (i as f64) < 65536. * 20000. / RATE {
                rest += p;
                if *p > worst.0 {
                    worst = (*p, i);
                }
            }
        }
        let case = format!("sawtooth 220 Hz to 19.8 kHz, {st:+} st, below 20 kHz");
        row("inharmonic sum", &case, 10. * (rest / total).log10(), "dB");
        row(
            "inharmonic worst",
            &case,
            10. * (worst.0 / top).log10(),
            "dB",
        );
        row(
            "inharmonic worst at",
            &case,
            worst.1 as f64 * RATE / 65536.,
            "Hz",
        );
    }
}

#[test]
#[ignore = "measures"]
fn velocity_and_pan() {
    let level = |values: &[(u16, f64)], velocity: f64| {
        let x = play(
            values,
            vec![tone(1000., 48000, 0.5)],
            12000,
            &[on(0, 60, (velocity / 127.) as f32)],
        );
        db(rms(&x[4800..9600]) / (0.5 / 2f64.sqrt()))
    };
    for velocity in [1., 16., 32., 48., 64., 80., 96., 112., 127.] {
        row(
            "velocity to level",
            &format!("default 65 %, velocity {velocity}"),
            level(&[], velocity),
            "dB",
        );
        row(
            "velocity to level",
            &format!("100 %, velocity {velocity}"),
            level(&[(2005, 100.)], velocity),
            "dB",
        );
    }
    for pan in [-1., -0.5, 0., 0.5, 1.] {
        let mut s = tone(1000., 48000, 0.5);
        s.0.zone.pan = pan;
        let (mut p, _) = create(Instrument::Sampler, RATE, &[], vec![s]);
        let [l, r] = render(&mut *p, 9600, 256, &[on(0, 60, 1.)]);
        for (side, x) in [("left", l), ("right", r)] {
            row(
                "pan of a zone",
                &format!("{pan}, {side}"),
                db(rms(&x[4800..]) / (0.5 / 2f64.sqrt())),
                "dB",
            );
        }
    }
}

#[test]
#[ignore = "measures"]
fn filter() {
    let level = |values: &[(u16, f64)], hz: f64| {
        let x = play(
            values,
            vec![tone(hz, 48000 * 2, 0.25)],
            48000,
            &[on(0, 60, 1.)],
        );
        db(fit(&x[24000..], hz, RATE).0 / 0.25)
    };
    let points = [
        50., 100., 250., 500., 700., 850., 1000., 1200., 1500., 2000., 4000., 8000., 16000.,
    ];
    for (mode, name) in [(0., "low"), (1., "band"), (2., "high")] {
        for resonance in [0., 15., 50., 100.] {
            for hz in points {
                let values = [
                    (2000, mode),
                    (2001, 1000.),
                    (2002, resonance),
                    (2003, 0.),
                    (2004, 0.),
                ];
                row(
                    "filter at 1 kHz",
                    &format!("{name} pass, resonance {resonance}, {hz} Hz"),
                    level(&values, hz),
                    "dB",
                );
            }
        }
    }
    for cutoff in [8000., 12000., 16000., 20080.] {
        for hz in [1000., 4000., 8000., 12000., 16000., 20000.] {
            let values = [
                (2000, 0.),
                (2001, cutoff),
                (2002, 15.),
                (2003, 0.),
                (2004, 0.),
            ];
            let damping: f64 = 1.65 - 0.0155 * 15.;
            let w: f64 = hz / cutoff;
            let analog = -10. * ((1. - w * w).powi(2) + (damping * w).powi(2)).log10();
            let case = format!("low pass at {cutoff} Hz, {hz} Hz");
            let found = level(&values, hz);
            row("filter near the top", &case, found, "dB");
            row(
                "filter near the top against analog",
                &case,
                found - analog,
                "dB",
            );
        }
    }
    // Is there anything nonlinear in it?
    let loud = play(
        &[
            (2000, 0.),
            (2001, 1000.),
            (2002, 100.),
            (2003, 0.),
            (2004, 0.),
        ],
        vec![tone(1000., 96000, 1.)],
        48000,
        &[on(0, 60, 1.)],
    );
    let (level, rest) = fit(&loud[36000..], 1000., RATE);
    row(
        "filter resonance 100 at full scale",
        "level",
        db(level),
        "dBFS",
    );
    row(
        "filter resonance 100 at full scale",
        "distortion",
        db(rest / level),
        "dB",
    );
}

#[test]
#[ignore = "measures"]
fn envelope() {
    let flat = || sample(480_000, |_| [0.5; 2]);
    let x = play(
        &[(2006, 100.), (2007, 400.), (2008, 50.), (2009, 500.)],
        vec![flat()],
        120_000,
        &[on(0, 60, 1.), off(48000, 60)],
    );
    let at = |ms: f64| db(x[(ms * 48.) as usize] / 0.5);
    for ms in [10., 25., 50., 75., 99.] {
        row(
            "envelope attack 100 ms",
            &format!("after {ms} ms"),
            at(ms),
            "dB",
        );
    }
    for ms in [100., 150., 200., 300., 400., 500.] {
        row(
            "envelope decay 400 ms to 50 %",
            &format!("after {ms} ms"),
            at(100. + ms),
            "dB",
        );
    }
    for part in [10., 25., 50., 75., 90., 95., 99.] {
        row(
            "envelope release 500 ms from 50 %",
            &format!("after {part} % of it"),
            at(1000. + 5. * part) - at(999.),
            "dB",
        );
    }
    let default = play(&[], vec![flat()], 80000, &[on(0, 60, 1.), off(24000, 60)]);
    row(
        "envelope default",
        "level of the first frame",
        db(default[0] / 0.5),
        "dB",
    );
    let last = default.iter().rposition(|v| *v != 0.).unwrap();
    row(
        "envelope default",
        "silent after note off",
        (last + 1 - 24000) as f64 / 48.,
        "ms",
    );
}

#[test]
#[ignore = "measures"]
fn loops() {
    // One second as a loop, with one mark in it. How long is a turn?
    for fade in [0u64, 480, 2400, 4800, 24000] {
        let mut s = sample(96000, |i| [if i == 45000 { 0.9 } else { 0. }; 2]);
        s.0.zone.sustain = Some((24000, 72000));
        s.0.zone.crossfade = fade;
        let x = play(&[], vec![s], 48000 * 9, &[on(0, 60, 1.)]);
        let marks: Vec<_> = x
            .iter()
            .enumerate()
            .filter(|(_, v)| v.abs() > 0.4)
            .map(|(i, _)| i)
            .collect();
        let turns = marks.len() - 1;
        let turn = (marks[turns] - marks[0]) as f64 / turns as f64;
        let case = format!("loop of 48000 frames, crossfade {fade} frames");
        row("loop length heard", &case, turn, "frames");
        row(
            "loop runs ahead in 16 turns",
            &case,
            16. * (48000. - turn) / 48.,
            "ms",
        );
    }
    // Level in the middle of the fade, over many different noises.
    for (name, seeds) in [("noise", 40u32)] {
        let (mut middle, mut outside) = (0., 0.);
        for seed in 1..=seeds {
            let mut s = noise(96000, seed.wrapping_mul(2654435761));
            s.0.zone.sustain = Some((24000, 72000));
            s.0.zone.crossfade = 19200;
            let x = play(&[], vec![s], 96000, &[on(0, 60, 1.)]);
            // The fade begins at 52800 and ends at 72000.
            middle += x[61200..63600].iter().map(|v| v * v).sum::<f64>();
            outside += x[45000..47400].iter().map(|v| v * v).sum::<f64>();
        }
        row(
            "loop crossfade 400 ms",
            &format!("{name}, level in the middle"),
            10. * (middle / outside).log10(),
            "dB",
        );
    }
    // A tone whose loop holds a whole number of cycles is perfect without a fade.
    for fade in [0u64, 480, 1000, 2000] {
        let mut s = tone(440., 96000, 0.5);
        s.0.zone.sustain = Some((48000, 52800));
        s.0.zone.crossfade = fade;
        let x = play(&[], vec![s], 96000, &[on(0, 60, 1.)]);
        let (level, rest) = fit(&x[60000..90000], 440., RATE);
        let case = format!("440 Hz, loop of 44 cycles, crossfade {fade} frames");
        row("looped tone level", &case, db(level / 0.5), "dB");
        row(
            "looped tone error",
            &case,
            db(rest / (level / 2f64.sqrt())),
            "dB",
        );
        let parts = x[60000..90000].as_chunks::<218>().0.iter();
        let parts: Vec<_> = parts.map(|x| rms(x)).collect();
        let (lo, hi) = parts
            .iter()
            .fold((f64::MAX, 0f64), |(a, b), v| (a.min(*v), b.max(*v)));
        row("looped tone wobble", &case, db(hi / lo), "dB");
    }
    // The pitch of a single cycle of 200 frames, 240 Hz, with a fade.
    for fade in [0u64, 20, 50, 100] {
        let mut s = tone(240., 9600, 0.5);
        s.0.zone.sustain = Some((4800, 5000));
        s.0.zone.crossfade = fade;
        let x = play(&[], vec![s], 96000, &[on(0, 60, 1.)]);
        // The turn that fits best to itself.
        let part = &x[20000..60000];
        let turn = (80..=230)
            .min_by(|a, b| {
                let far = |n: usize| {
                    (0..30000)
                        .map(|i| (part[i] - part[i + n]).powi(2))
                        .sum::<f64>()
                };
                far(*a).total_cmp(&far(*b))
            })
            .unwrap();
        row(
            "pitch of a loop of one cycle",
            &format!("crossfade {fade} of 200 frames, turn of {turn} frames"),
            1200. * (200. / turn as f64).log2(),
            "cents",
        );
    }
    // The same with the usual way: what lies before the loop is faded in, and the
    // loop keeps its length.
    let source = |i: f64| 0.5 * (TAU * 440. * i / 48000.).sin();
    let (a, b, fade) = (48000., 52800., 1000.);
    let mut at = 0.;
    let usual: Vec<f64> = (0..96000)
        .map(|_| {
            let into = (at - (b - fade)) / fade;
            let mut v = source(at);
            if into >= 0. {
                v += (source(at - (b - a)) - v) * into;
            }
            at += 1.;
            if at >= b {
                at -= b - a;
            }
            v
        })
        .collect();
    let (level, rest) = fit(&usual[60000..90000], 440., RATE);
    row(
        "looped tone level",
        "fade with what lies before the loop, 1000 frames",
        db(level / 0.5),
        "dB",
    );
    row(
        "looped tone error",
        "fade with what lies before the loop, 1000 frames",
        db(rest / (level / 2f64.sqrt())),
        "dB",
    );
    // Without a fade and without whole cycles.
    let mut s = tone(100., 96000, 0.5);
    s.0.zone.sustain = Some((24000, 38520));
    let x = play(&[], vec![s], 96000, &[on(0, 60, 1.)]);
    row(
        "loop without a fade",
        "click above 2 kHz",
        db(click(&x, 30000)),
        "dBFS peak",
    );
}

#[test]
#[ignore = "measures"]
fn clicks() {
    // A bass tone of 60 Hz near its peak, and a silent sample that takes its place.
    let bass = || {
        let mut s = tone(60., 48000 * 2, 0.7);
        s.0.zone.keys = (60, 60);
        s
    };
    let silent = || {
        let mut s = sample(48000, |_| [0.; 2]);
        s.0.zone.keys = (62, 62);
        s.0.zone.root = 62;
        s
    };
    // 60 Hz has 800 frames for a cycle. 12200 is a peak.
    let at = 12200;
    let window = |x: &[f64]| db(click(x, 8000));
    let base = play(&[(2040, 1.)], vec![bass()], 24000, &[on(0, 60, 1.)]);
    row(
        "click above 2 kHz",
        "the tone alone",
        window(&base),
        "dBFS peak",
    );
    for ms in [2., 5., 10.] {
        let faded: Vec<_> = base
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let t = ((i as f64 - at as f64) / (ms * 48.)).clamp(0., 1.);
                v * (0.5 + 0.5 * (t * TAU / 2.).cos())
            })
            .collect();
        row(
            "click above 2 kHz",
            &format!("a cosine fade of {ms} ms for comparison"),
            window(&faded),
            "dBFS peak",
        );
    }
    let (mut a, mut b) = (bass(), silent());
    a.0.zone.choke = 1;
    b.0.zone.choke = 1;
    let x = play(
        &[(2040, 1.)],
        vec![a, b],
        24000,
        &[on(0, 60, 1.), on(at, 62, 1.)],
    );
    row(
        "click above 2 kHz",
        "choked by another zone",
        window(&x),
        "dBFS peak",
    );
    let x = play(
        &[(2040, 1.), (2015, 1.)],
        vec![bass(), silent()],
        24000,
        &[on(0, 60, 1.), on(at, 62, 1.)],
    );
    row("click above 2 kHz", "stolen voice", window(&x), "dBFS peak");
    let mut s = bass();
    s.0.zone.end = at as u64;
    let x = play(&[(2040, 1.)], vec![s], 24000, &[on(0, 60, 1.)]);
    row(
        "click above 2 kHz",
        "end of the zone at a peak",
        window(&x),
        "dBFS peak",
    );
    let mut s = bass();
    s.0.zone.start = 200;
    let x = play(&[(2040, 1.)], vec![s], 24000, &[on(9000, 60, 1.)]);
    row(
        "click above 2 kHz",
        "start of the zone at a peak",
        window(&x),
        "dBFS peak",
    );
    let x = play(
        &[(2009, 0.)],
        vec![bass()],
        24000,
        &[on(0, 60, 1.), off(at, 60)],
    );
    row(
        "click above 2 kHz",
        "note off with release 0",
        window(&x),
        "dBFS peak",
    );
    let x = play(&[], vec![bass()], 48000, &[on(0, 60, 1.), off(at, 60)]);
    row(
        "click above 2 kHz",
        "note off with the default release",
        window(&x),
        "dBFS peak",
    );
    // The key goes up in the middle of the fade of a loop: the two halves differ.
    let halves = || {
        let mut s = sample(96000, |i| [if i < 36000 { -0.5 } else { 0.5 }; 2]);
        s.0.zone.sustain = Some((24000, 72000));
        s.0.zone.crossfade = 12000;
        s
    };
    let x = play(&[], vec![halves()], 72000, &[on(0, 60, 1.)]);
    row(
        "click above 2 kHz",
        "in the fade of a loop, key held",
        db(click(&x[..70000], 62000)),
        "dBFS peak",
    );
    let x = play(&[], vec![halves()], 72000, &[on(0, 60, 1.), off(66000, 60)]);
    row(
        "click above 2 kHz",
        "in the fade of a loop, key up",
        db(click(&x[..70000], 62000)),
        "dBFS peak",
    );
    row(
        "step at key up in the fade of a loop",
        "frame before to frame after",
        x[66000] - x[65999],
        "of full scale",
    );
    let (mut p, c) = create(
        Instrument::Sampler,
        RATE,
        &[(2001, 300.), (2003, 0.), (2004, 0.)],
        vec![bass()],
    );
    let mut x = render(&mut *p, at, 256, &[on(0, 60, 1.)])[0].clone();
    c.set(2000, 2.);
    x.extend(&render(&mut *p, 12000, 256, &[])[0]);
    row(
        "click above 2 kHz",
        "filter switched from Off to High Pass",
        window(&x),
        "dBFS peak",
    );
    let (mut p, _) = create(Instrument::Sampler, RATE, &[(2040, 1.)], vec![bass()]);
    let mut x = render(&mut *p, at, 256, &[on(0, 60, 1.)])[0].clone();
    p.reset();
    x.extend(&render(&mut *p, 12000, 256, &[])[0]);
    row(
        "click above 2 kHz",
        "stop in One Shot",
        window(&x),
        "dBFS peak",
    );
    // The program can stop a device and make a new one, as it does for each change of a zone.
    let (mut p, _) = create(Instrument::Sampler, RATE, &[], vec![bass()]);
    let mut x = render(&mut *p, at, 256, &[on(0, 60, 1.)])[0].clone();
    let (mut p, _) = create(Instrument::Sampler, RATE, &[], vec![bass()]);
    x.extend(&render(&mut *p, 12000, 256, &[])[0]);
    row(
        "click above 2 kHz",
        "device replaced without a fade",
        window(&x),
        "dBFS peak",
    );
    row(
        "device replaced",
        "level of the held note afterwards",
        db(rms(&x[at + 100..])),
        "dBFS",
    );
}

#[test]
#[ignore = "measures"]
fn playing() {
    // Two layers of one key in one choke group.
    let layer = |hz: f64, choke| {
        let mut s = tone(hz, 48000, 0.4);
        s.0.zone.choke = choke;
        s
    };
    for choke in [0, 1] {
        let x = play(
            &[],
            vec![layer(300., choke), layer(1100., choke)],
            24000,
            &[on(0, 60, 1.)],
        );
        for hz in [300., 1100.] {
            row(
                "two layers on one key",
                &format!("choke group {choke}, layer of {hz} Hz"),
                db(fit(&x[4800..], hz, RATE).0 / 0.4),
                "dB",
            );
        }
    }
    // The same key twice, as a drum roll.
    let x = play(
        &[(2040, 1.)],
        vec![tone(1000., 96000, 0.25)],
        24000,
        &[on(0, 60, 1.), on(4800, 60, 1.)],
    );
    row(
        "same key twice in One Shot",
        "level of both against one",
        db(rms(&x[9600..]) / rms(&x[..4800])),
        "dB",
    );
    let rolled: Vec<_> = (0..8).map(|i| on(i * 6000, 60, 0.8)).collect();
    let hit = noise(3000, 5);
    let x = play(&[(2040, 1.)], vec![hit], 48000, &rolled);
    let same = (1..8).all(|i| x[i * 6000..i * 6000 + 3000] == x[..3000]);
    row(
        "eight equal hits",
        "are they the same in every sample (1 yes)",
        f64::from(same),
        "",
    );
    // What moves the sound?
    let held = |kind: Option<NoteKind>, values: &[(u16, f64)]| {
        let mut events = vec![];
        events.extend(kind.map(|k| event(0, 0, k)));
        events.push(on(10, 60, 1.));
        play(values, vec![tone(1000., 48000, 0.5)], 20000, &events)
    };
    let plain = held(None, &[]);
    for (name, kind) in [
        (
            "modulation wheel",
            NoteKind::Control {
                controller: 1,
                value: 1.,
            },
        ),
        (
            "expression",
            NoteKind::Control {
                controller: 11,
                value: 0.3,
            },
        ),
        ("channel pressure", NoteKind::Pressure(1.)),
        ("pitch bend", NoteKind::PitchBend(1.)),
    ] {
        let x = held(Some(kind), &[]);
        let change = x
            .iter()
            .zip(&plain)
            .fold(0f64, |m, (a, b)| m.max((a - b).abs()));
        row("largest difference", name, change, "of full scale");
    }
    // Two notes one after the other with one voice: does the pitch slide?
    let x = play(
        &[(2015, 1.)],
        vec![tone(500., 96000, 0.5)],
        48000,
        &[on(0, 60, 1.), on(12000, 72, 1.)],
    );
    let (level, _) = fit(&x[12100..12600], 1000., RATE);
    row(
        "one voice, second key an octave higher",
        "new pitch at once",
        db(level / 0.5),
        "dB",
    );
    // When is a mark in the file heard?
    for (st, key) in [(0, 60), (1, 61), (12, 72), (-12, 48)] {
        let s = sample(20000, |i| [if i == 4000 { 0.9 } else { 0. }; 2]);
        let x = play(&[], vec![s], 20000, &[on(0, key, 1.)]);
        let top = (0..x.len())
            .max_by(|a, b| x[*a].abs().total_cmp(&x[*b].abs()))
            .unwrap();
        let due = 4000. / 2f64.powf(f64::from(st) / 12.);
        row(
            "a mark in the file is late by",
            &format!("{st:+} st"),
            top as f64 - due,
            "frames",
        );
    }
    // Other sample rates.
    for rate in [44100., 96000., 192000.] {
        for hz in [1000., 15000.] {
            let (mut p, _) = create(
                Instrument::Sampler,
                rate,
                &[],
                vec![tone(hz, 48000 * 4, 0.5)],
            );
            let [x, _] = render(&mut *p, 40000, 256, &[on(0, 60, 1.)]);
            let (level, rest) = fit(&x[1000..], hz, rate);
            row(
                "other sample rates, level",
                &format!("{hz} Hz at {rate} Hz"),
                db(level / 0.5),
                "dB",
            );
            row(
                "other sample rates, error",
                &format!("{hz} Hz at {rate} Hz"),
                db(rest / level * 2f64.sqrt()),
                "dB",
            );
        }
    }
}
