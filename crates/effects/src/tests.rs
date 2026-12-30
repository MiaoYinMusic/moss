//! Check effect responses and side chains.

use super::*;
use moss_audio_engine::{AudioThreadGuard, CheckedAllocator, allocation_violations};
use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};

mod dynamics;
mod eq;
mod gain;
pub mod music;
mod old_eq;

#[global_allocator]
static ALLOCATOR: CheckedAllocator = CheckedAllocator;

pub const RATE: f64 = 48000.;
pub const TRANSPORT: Transport = Transport {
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
/// The song plays and has come to this frame.
fn at(frame: usize) -> Transport {
    Transport {
        position_samples: frame as i64,
        ..TRANSPORT
    }
}

fn settings(glide: usize) -> Settings {
    Settings {
        rate: RATE,
        bpm: 120.,
        playing: true,
        glide,
        is_other: false,
    }
}

/// The song begins at the place of `t` and plays on.
fn process(p: &mut dyn AudioProcessor, t: &Transport, l: &mut [f32], r: &mut [f32]) {
    let deadline = Instant::now();
    let mut t = *t;
    for (left, right) in l.chunks_mut(512).zip(r.chunks_mut(512)) {
        p.process(&t, &[], deadline, left, right);
        t.position_samples += left.len() as i64;
    }
}
fn render(p: &mut dyn AudioProcessor, x: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let mut left = x.to_vec();
    let mut right = x.to_vec();
    process(p, &TRANSPORT, &mut left, &mut right);
    (left, right)
}
fn impulse(n: usize) -> Vec<f32> {
    let mut x = vec![0.; n];
    x[0] = 1.;
    x
}
/// Of a Delay, and as they came in.
const ONLY_ECHOES: [(u16, f64); 4] = [(6, 20.), (7, 20000.), (10, 0.), (11, 100.)];

pub fn noise(n: usize) -> Vec<f32> {
    let mut seed = 1234_u32;
    (0..n)
        .map(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed as i32) as f32 / 2147483648.
        })
        .collect()
}
pub fn event(offset: u32, id: u32, value: f32) -> NoteEvent {
    NoteEvent {
        offset,
        key: 0,
        kind: NoteKind::Parameter { id, value },
    }
}

/// A side chain that is silent, or that nobody listens to, does not keep an effect awake.
#[test]
fn an_effect_sleeps_beside_a_side_chain() {
    struct Ticks(Arc<AtomicU64>, bool);
    impl Dsp for Ticks {
        fn configure(&mut self, _: &[f64], _: Settings) {}
        fn tick(&mut self, x: Frame) -> Frame {
            self.0.fetch_add(1, Relaxed);
            x
        }
        fn reset(&mut self) {}
        fn hears_key(&self) -> bool {
            self.1
        }
    }
    for (is_heard, key, sleeps) in [(true, 0., true), (true, 0.5, false), (false, 0.5, true)] {
        let ticks = Arc::<AtomicU64>::default();
        let shared = create(Effect::Eq, RATE, &[]).1.0;
        let mut device = processor(&shared, RATE, Ticks(ticks.clone(), is_heard));
        let mut play = |blocks: usize| {
            ticks.store(0, Relaxed);
            for _ in 0..blocks {
                device.side_chain(&[key; 512], &[key; 512]);
                process(&mut *device, &TRANSPORT, &mut [0.; 512], &mut [0.; 512]);
            }
            ticks.load(Relaxed)
        };
        play(20);
        assert_eq!(play(10) == 0, sleeps, "heard {is_heard}, key {key}");
    }
}

/// An effect that counts its frames, and that stays awake if it may not rest.
struct Watched<D> {
    dsp: D,
    may_rest: bool,
    frames: Arc<AtomicU64>,
}

impl<D: Dsp> Dsp for Watched<D> {
    fn begin(&mut self, song: Option<i64>) {
        self.dsp.begin(song);
    }
    fn wake(&mut self, song: Option<i64>) {
        self.dsp.wake(song);
    }
    fn show(&mut self, frames: usize) {
        self.dsp.show(frames);
    }
    fn configure(&mut self, v: &[f64], s: Settings) {
        self.dsp.configure(v, s);
    }
    fn tick(&mut self, x: Frame) -> Frame {
        self.frames.fetch_add(1, Relaxed);
        self.dsp.tick(x)
    }
    fn keyed(&mut self, x: Frame, key: Frame) -> Frame {
        self.frames.fetch_add(1, Relaxed);
        self.dsp.keyed(x, key)
    }
    fn hears_key(&self) -> bool {
        self.dsp.hears_key()
    }
    fn reset(&mut self) {
        self.dsp.reset();
    }
    fn at_rest(&self) -> bool {
        self.may_rest && self.dsp.at_rest()
    }
    fn seen(&mut self) -> Seen {
        self.dsp.seen()
    }
}

/// The track and its side chain pause together and come back. Nobody can hear whether the effect
/// has slept. The maxima of a Compressor fall every 16 frames of those that it has heard, so it
/// can let go a few frames earlier or later.
#[test]
fn an_effect_that_has_slept_beside_its_side_chain_sounds_the_same() {
    const SECOND: usize = RATE as usize;
    let sound = noise(SECOND / 2);
    let play = |effect: Effect, knobs: &[(u16, f64)], may_rest: bool| {
        let shared = create(effect, RATE, knobs).1.0;
        let frames = Arc::<AtomicU64>::default();
        macro_rules! watched {
            ($dsp:expr) => {
                processor(
                    &shared,
                    RATE,
                    Watched {
                        dsp: $dsp,
                        may_rest,
                        frames: frames.clone(),
                    },
                )
            };
        }
        let mut device = match effect {
            Effect::Compressor => watched!(crate::dynamics::Compressor::new(RATE, Arc::default())),
            Effect::Gate => watched!(crate::dynamics::Gate::new(RATE)),
            _ => watched!(crate::eq::Eq::new(RATE, shared.eq.clone())),
        };
        let mut heard = vec![];
        // Not a whole number of blocks, so the key comes back within one.
        for start in (0..11 * SECOND + 512).step_by(512) {
            let place = |i: usize| (start + i) % (10 * SECOND + 100);
            let block = |loud: f32| -> [f32; 512] {
                std::array::from_fn(|i| loud * sound.get(place(i)).copied().unwrap_or(0.))
            };
            let (mut l, mut r, key) = (block(0.5), block(0.3), block(0.8));
            device.side_chain(&key, &key);
            process(&mut *device, &at(start), &mut l, &mut r);
            heard.extend(l.into_iter().chain(r));
        }
        (heard, frames.load(Relaxed))
    };
    for (effect, most) in [
        (Effect::Compressor, 2e-5),
        (Effect::Gate, 0.),
        (Effect::Eq, 0.),
    ] {
        let mut has_slept = false;
        for (index, preset) in effect.presets().iter().enumerate() {
            let knobs = effect.preset(index).unwrap();
            let (awake, all) = play(effect, &knobs, false);
            let (rested, some) = play(effect, &knobs, true);
            let off = awake.iter().zip(&rested).map(|(a, b)| (a - b).abs());
            let off = off.fold(0., f32::max);
            assert!(off <= most, "{effect:?}, {}: {off:e}", preset.name);
            has_slept |= some < all;
        }
        assert!(has_slept, "{effect:?}");
    }
}

#[test]
fn a_preset_is_for_one_of_the_categories() {
    for &effect in Effect::ALL {
        for preset in effect.presets() {
            let is_known = preset.category.map(|it| crate::CATEGORIES.contains(&it));
            let expected = (effect != Effect::Gain).then_some(true);
            assert_eq!(is_known, expected, "{effect:?}, {}", preset.name);
        }
    }
}

#[test]
fn a_preset_names_only_numbers_that_its_effect_has() {
    for &effect in Effect::ALL {
        for (index, preset) in effect.presets().iter().enumerate() {
            let all = effect.preset(index).unwrap();
            assert_eq!(all.len(), effect.parameters().len());
            for (i, (id, value)) in preset.knobs.iter().enumerate() {
                let name = preset.name;
                let knob = effect.parameter(*id);
                let knob = knob.unwrap_or_else(|| panic!("{name}: {id}"));
                assert_eq!(knob.clamp(*value), *value, "{name}: {id}");
                assert!(all.contains(&(*id, *value)), "{name}: {id}");
                let is_twice = preset.knobs[..i].iter().any(|(other, _)| other == id);
                assert!(!is_twice, "{name}: {id}");
            }
            assert!(!preset.good_for.is_empty());
        }
        assert_eq!(effect.preset(effect.presets().len()), None);
    }
}

#[test]
fn catalog_and_knob_laws() {
    for (i, &effect) in Effect::ALL.iter().enumerate() {
        assert_eq!(Effect::from_number(i as u16), Some(effect));
        let params = effect.parameters();
        for (j, p) in params.iter().enumerate() {
            assert!(!params[..j].iter().any(|q| q.id == p.id));
            assert_eq!(effect.parameter(p.id), Some(p));
            assert_eq!(p.clamp(p.default), p.default);
            assert_eq!(p.clamp(f64::NAN), p.default);
            assert_eq!(p.from_unit(f64::NAN), p.default);
            assert!(p.parse("NaN").is_none() && p.parse("∞").is_none());
            let tolerance = if let Kind::Range {
                unit,
                min,
                mid,
                max,
            } = p.kind
            {
                assert_eq!(p.clamp(f64::INFINITY), max);
                assert_eq!(p.clamp(f64::NEG_INFINITY), min);
                assert!((p.to_unit(mid) - 0.5).abs() < 1e-12);
                match unit {
                    Unit::Decibels | Unit::Percent => 0.05,
                    Unit::Factor => 0.0005,
                    Unit::Hertz => 0.5,
                    _ => 0.005,
                }
            } else {
                0.
            };
            let mut prev = f64::NEG_INFINITY;
            for k in 0..=256 {
                let pos = k as f64 / 256.;
                let x = p.from_unit(pos);
                assert!(x >= prev || !p.positions.is_empty());
                prev = x;
                let u = p.to_unit(x);
                assert!((0.0..=1.).contains(&u));
                if matches!(p.kind, Kind::Range { .. }) {
                    assert!((u - pos).abs() < 1e-10);
                }
                let shown = p.text(x);
                if !p.knows(x) {
                    continue;
                }
                let back = p.parse(&shown).unwrap();
                let tol = if matches!(
                    p.kind,
                    Kind::Range {
                        unit: Unit::Hertz,
                        ..
                    }
                ) && x < 1000.
                {
                    0.05
                } else {
                    tolerance
                };
                assert!((back - x).abs() <= tol + 1e-9, "{p:?} {x} {shown}");
            }
        }
    }
    assert_eq!(Effect::from_number(7), None);
}

#[test]
fn manual_takeover_history_and_meters() {
    let (mut p, c) = create(Effect::Gain, RATE, &[(0, -6.), (0, 0.), (88, 12.)]);
    assert_eq!(c.recent(&mut []), 0);
    let mut x = [1.; 512];
    p.process(
        &TRANSPORT,
        &[event(20, 65536, 1.), event(45, 0, 0.)],
        Instant::now(),
        &mut x,
        &mut [0.; 512],
    );
    assert_eq!(&x[..45], &[1.; 45]);
    assert!((x[45] - (1. - 1. / 960.)).abs() < 1e-7);
    assert_eq!(c.get(0), 0.);
    assert_eq!(c.heard(0), -96.);
    let mut recent = [0.; 13];
    assert_eq!(c.recent(&mut recent), 13);
    assert_eq!(recent, std::array::from_fn(|i| x[499 + i] * 0.5));
    assert_eq!(c.meters().input, [1., 0.]);
    assert_eq!(c.meters().output, [1., 0.]);
    assert_eq!(render(&mut *p, &[1.; 960]).0[959], 0.);
    c.clone().set(0, 0.);
    assert_eq!(render(&mut *p, &[1.; 960]).0[959], 1.);
    assert_eq!(c.heard(0), 0.);
    let data = noise(20000);
    render(&mut *p, &data);
    assert_eq!(c.recent(&mut recent), 13);
    assert_eq!(recent, data[19987..]);
    render(&mut *p, &vec![0.; 48001]);
    assert_eq!(c.recent(&mut recent), 0);
    drop(p);
    c.set(0, -120.);
    assert_eq!(c.get(0), -96.);
}

#[test]
fn gain_matrix_and_rapid_edits() {
    for (id, expected) in [
        (1, [0., -0.5]),
        (2, [1.75, -1.25]),
        (3, [0.25, 0.25]),
        (4, [-1., -0.5]),
        (5, [1., 0.5]),
        (6, [-0.5, 1.]),
    ] {
        let (mut p, _) = create(
            Effect::Gain,
            RATE,
            &[(id, if id == 2 { 200. } else { 100. })],
        );
        let (mut l, mut r) = ([1.], [-0.5]);
        process(&mut *p, &TRANSPORT, &mut l, &mut r);
        assert_eq!([l[0], r[0]], expected);
    }
    let (mut p, c) = create(Effect::Gain, RATE, &[]);
    let mut prev = render(&mut *p, &[1.]).0[0];
    for i in 0..80 {
        c.set(4, (i % 2) as f64);
        c.set(0, if i % 3 == 0 { -96. } else { 0. });
        for x in render(&mut *p, &[1.; 137]).0 {
            // Both endpoints lie in [-1,1], with 960 steps plus f32 rounding.
            assert!((x - prev).abs() <= 2. / 960. + f32::EPSILON);
            prev = x;
        }
    }
}

fn response(signal: &[f32], hz: f64, rate: f64) -> f64 {
    let (mut re, mut im) = (0., 0.);
    for (i, &sample) in signal.iter().enumerate() {
        let (s, c) = (TAU * hz * i as f64 / rate).sin_cos();
        re += f64::from(sample) * c;
        im += f64::from(sample) * s;
    }
    20. * re.hypot(im).log10()
}

fn analogue(band: u16, r: f64, q: f64, gain: f64) -> f64 {
    let a = db(gain * 0.5);
    let power = |w: f64, d: f64| (w * w - r * r).powi(2) + (w * r / d).powi(2);
    let low = power(a.sqrt(), q) / power(1. / a.sqrt(), q);
    let ratio = match band {
        1 => r.powi(4) / power(1., q),
        8 => 1. / power(1., q),
        2 => low,
        7 => a.powi(4) / low,
        _ => power(1., q / a) / power(1., q * a),
    };
    10. * ratio.log10()
}

#[test]
fn eq_impulse_matches_analogue_and_panel() {
    let input = noise(4000);
    let (mut p, _) = create(Effect::Eq, RATE, &[]);
    assert_eq!(render(&mut *p, &input).0, input);
    for rate in [44100., 48000., 96000.] {
        for band in 1..=8 {
            let id = band * 100;
            let q = if (3..=6).contains(&band) {
                1.3
            } else {
                FRAC_1_SQRT_2
            };
            let gain = if band == 1 || band == 8 {
                0.
            } else if band % 2 == 0 {
                12.
            } else {
                -12.
            };
            for center in [800., 10000., 15000., 18000.] {
                let (mut p, c) = create(
                    Effect::Eq,
                    rate,
                    &[(id, 1.), (id + 1, center), (id + 2, gain), (id + 3, q)],
                );
                let ir = render(&mut *p, &impulse(4096)).0;
                let curve = EqCurve::new(|i| c.get(i), rate);
                for hz in [
                    center * 0.25,
                    center * 0.8,
                    center,
                    center * 1.1,
                    rate * 0.46,
                    rate * 0.49,
                ] {
                    let want = analogue(band, hz / center, q, gain);
                    let panel = curve.sum(EqChannels::Stereo, hz);
                    let actual = response(&ir, hz, rate);
                    assert!(
                        (actual - panel).abs() < 0.003,
                        "band {band} {center} hz {hz} actual {actual} panel {panel}"
                    );
                    assert!(
                        (actual - want).abs() < 1.,
                        "band {band} rate {rate} center {center} hz {hz} actual {actual} want {want}"
                    );
                }
            }
        }
    }
}

#[test]
fn cuts_follow_butterworth_slopes() {
    for band in [100, 800] {
        for choice in 0..=2 {
            let (mut p, _) = create(
                Effect::Eq,
                RATE,
                &[(band, 1.), (band + 1, 1000.), (band + 2, choice as f64)],
            );
            let ir = render(&mut *p, &impulse(4096)).0;
            for r in [0.5, 1., 2.] {
                let ratio: f64 = if band == 100 { 1. / r } else { r };
                let want = -10. * (1. + ratio.powi(4 << choice)).log10();
                assert!((response(&ir, r * 1000., RATE) - want).abs() < 0.05);
            }
        }
    }
}

#[test]
fn delay_times_and_tempo_changes() {
    for (sync, note, ms, location) in [
        (1., 9., 1., 8000),
        (1., 14., 1., 36000),
        (1., 1., 1., 1500),
        (0., 0., 1., 48),
        (0., 0., 2000., 96000),
    ] {
        let (mut p, _) = create(
            Effect::Delay,
            RATE,
            &[&[(0, sync), (1, note), (2, ms), (3, 0.)][..], &ONLY_ECHOES].concat(),
        );
        let mut x = impulse(location + 512);
        let (l, r) = render(&mut *p, &x);
        x.rotate_right(location);
        assert!(l == x && r == x, "expected a single echo at {location}");
    }
    let (mut p, _) = create(
        Effect::Delay,
        RATE,
        &[&[(3, 0.)][..], &ONLY_ECHOES].concat(),
    );
    render(&mut *p, &[0.; 80]);
    let (mut l, mut r) = (impulse(25000), impulse(25000));
    process(
        &mut *p,
        &Transport {
            bpm: 60.,
            ..TRANSPORT
        },
        &mut l,
        &mut r,
    );
    assert_eq!(l[24000], 1.);
    assert_eq!(l[12000], 0.);
}

#[test]
fn stopping_the_song_does_not_move_a_synced_delays_modulation() {
    let echo = |middle: &Transport| {
        let (mut p, _) = create(
            Effect::Delay,
            RATE,
            &[(0, 1.), (1, 0.), (3, 0.), (8, 100.), (10, 0.), (11, 100.)],
        );
        let (mut l, mut r) = ([0.; 4096], [0.; 4096]);
        process(&mut *p, &TRANSPORT, &mut l, &mut r);
        process(&mut *p, middle, &mut l, &mut r);
        render(&mut *p, &impulse(2048))
    };
    let stopped = Transport {
        playing: false,
        ..TRANSPORT
    };
    let playing = echo(&TRANSPORT);
    assert!(playing.0.iter().any(|&x| x != 0.));
    assert!(echo(&stopped) == playing);
}

#[test]
fn ping_pong_and_runaway_feedback() {
    let (mut p, controls) = create(
        Effect::Delay,
        RATE,
        &[
            (0, 0.),
            (2, 10.),
            (3, 100.),
            (4, 1.),
            (6, 20.),
            (7, 20000.),
            (10, 0.),
            (11, 100.),
        ],
    );
    let quiet: Vec<_> = impulse(1500).iter().map(|x| 0.25 * x).collect();
    let (l, r) = render(&mut *p, &quiet);
    // With so much feedback, each round turns the phases of the highest tones a little.
    let near = |sound: &[f32], at: usize| {
        let near = sound[at - 4..at + 5].iter();
        near.fold(0_f32, |most, x| most.max(x.abs()))
    };
    for (at, [here, there], least) in [
        (480, [&l, &r], 0.14),
        (960, [&r, &l], 0.11),
        (1440, [&l, &r], 0.1),
    ] {
        let (peak, other) = (near(here, at), near(there, at));
        assert!(peak > least && other < 0.001, "{at}: {peak} {other}");
    }
    controls.set(3, 110.);
    let [mut most, mut last] = [0_f32; 2];
    for block in 0..5625 {
        let mut x = [0.; 512];
        let mut y = [0.; 512];
        process(&mut *p, &TRANSPORT, &mut x, &mut y);
        for sample in x.into_iter().chain(y) {
            most = most.max(sample.abs());
            if block >= 5500 {
                last = last.max(sample.abs());
            }
        }
    }
    println!("runaway: at most {most:.2}, and {last:.2} after a minute");
    // Without cuts, every tone up to the highest runs away here at once. That is the worst case.
    assert!(most < 1.7);
    assert!(
        last > 0.3,
        "test must keep the feedback oscillating, got {last}"
    );
}

// Independent 8x reconstruction with an 80-tap Hann-windowed sinc.
fn reconstructed_peak(x: &[f32]) -> f64 {
    let mut peak = 0_f64;
    for phase in 1..8 {
        let kernel: [f64; 80] = std::array::from_fn(|i| {
            let t = PI * (i as f64 - 39. - phase as f64 / 8.);
            t.sin() / t * 0.5 * (1. + (t / 40.).cos())
        });
        for samples in x.windows(80) {
            let y = samples
                .iter()
                .zip(&kernel)
                .map(|(&a, &b)| f64::from(a) * b)
                .sum::<f64>();
            peak = peak.max(y.abs());
        }
    }
    peak
}

#[test]
fn limiter_leaves_only_the_eightfold_true_peak_margin() {
    for ceiling in [0., -1., -6., -12.] {
        let (mut p, _controls) = create(Effect::Limiter, 48000., &[(1, ceiling)]);
        let input: Vec<_> = (0..4800)
            .map(|i| (TAU * i as f64 / 48.).sin() as f32)
            .collect();
        let y = render(&mut *p, &input).0;
        let peak = y[2400..].iter().map(|x| x.abs()).fold(0_f32, f32::max);
        let margin = ceiling - 20. * f64::from(peak).log10();
        assert!((0.175..0.19).contains(&margin), "{ceiling}: {margin}");
    }
}

#[test]
fn limiter_latency_and_true_peaks() {
    for rate in [44100., 48000., 96000.] {
        let (mut p, c) = create(Effect::Limiter, rate, &[(1, -3.)]);
        let latency = (rate * 0.002).round() as usize;
        assert_eq!(p.latency() as usize, latency);
        let mut quiet = impulse(512);
        quiet[0] = 0.1;
        assert_eq!(render(&mut *p, &quiet).0[latency], 0.1);
        for freq in [
            0., 0.087, 0.125, 0.25, 0.375, 0.457, 0.475, 0.487, 0.49, -1.,
        ] {
            p.silence();
            let mut input = noise(4800);
            for (i, x) in input.iter_mut().enumerate() {
                *x = if freq == 0. {
                    *x * 10.
                } else if freq < 0. {
                    if i % 32 < 16 { 10. } else { -10. }
                } else {
                    (10. * (TAU * freq * i as f64 + PI / 4.).sin()) as f32
                };
            }
            input.extend([0.; 400]);
            let y = render(&mut *p, &input).0;
            let peak = y.iter().map(|&v| v.abs()).fold(0_f32, f32::max);
            assert!(f64::from(peak) <= db(-3.));
            assert!(c.meters().reduction > 15.);
            // The meter uses a shorter filter than the detector.
            for window in y.windows(12) {
                for phase in TRUE_PEAK_PHASES {
                    let sample: f64 = window
                        .iter()
                        .zip(phase)
                        .map(|(&x, c)| f64::from(x) * c)
                        .sum();
                    assert!(sample.abs() <= db(-3.), "{rate} {freq} meter peak {sample}");
                }
            }
            let tp = 20. * reconstructed_peak(&y).log10();
            assert!((-5.0..=-3.0).contains(&tp), "{rate} {freq} peak {tp} dB");
        }
    }
}

fn preset(effect: Effect) -> &'static [(u16, f64)] {
    match effect {
        Effect::Gain => &[(0, -3.), (2, 150.)],
        Effect::Eq => &[
            (100, 1.),
            (202, 3.),
            (302, -4.),
            (402, 6.),
            (502, 2.),
            (602, -5.),
            (702, 4.),
            (800, 1.),
        ],
        Effect::Delay => &[(0, 0.), (2, 12.), (8, 20.)],
        Effect::Gate => &[(0, -18.), (5, 48.), (21, 1.)],
        Effect::Compressor => &[(10, 1.), (20, 1.)],
        Effect::Reverb => &[(3, 0.)],
        Effect::Limiter => &[(0, 12.)],
    }
}

#[test]
fn event_stream_is_independent_of_block_size() {
    let input = noise(18000);
    for &effect in Effect::ALL {
        let run = |block: usize| {
            let params = effect.parameters();
            let (mut p, _) = create(effect, RATE, preset(effect));
            let mut l = input.clone();
            let mut r = noise(l.len());
            r.reverse();
            let mut offset = 0;
            let mut n = 0;
            for (i, (left, right)) in l.chunks_mut(block).zip(r.chunks_mut(block)).enumerate() {
                let mut notes = Vec::new();
                while offset < i * block + left.len() {
                    notes.push(event(
                        (offset - i * block) as u32,
                        params[n % params.len()].id.into(),
                        ((n * 29) % 101) as f32 * 0.01,
                    ));
                    n += 1;
                    offset += 157;
                }
                p.process(&at(i * block), &notes, Instant::now(), left, right);
            }
            (l, r)
        };
        let reference = run(512);
        for size in [1, 31, 64, 213, 511] {
            let actual = run(size);
            assert!(reference == actual, "{effect:?} block {size}");
        }
    }
}

/// A file with float samples can hold anything. What is no sound any more must not stay in an
/// echo, or in a filter, for good.
#[test]
fn one_sample_beyond_all_measure_is_forgotten() {
    for &effect in Effect::ALL {
        let mut knobs = preset(effect).to_vec();
        if effect == Effect::Delay {
            knobs.push((13, 24.));
        }
        for bad in [1e7, 1e20, 1e38] {
            let (mut p, _) = create(effect, RATE, &knobs);
            let mut sound = vec![0.1; 48_000];
            render(&mut *p, &sound);
            sound[100] = bad;
            assert!(render(&mut *p, &sound).0.iter().all(|x| x.is_finite()));
            sound[100] = 0.1;
            let (mut usual, _) = create(effect, RATE, &knobs);
            let mut last = [vec![], vec![]];
            for _ in 0..8 {
                last = [&mut p, &mut usual].map(|p| render(&mut **p, &sound).0);
            }
            let [heard, wanted] = last.map(|sound| sound[47_999]);
            assert!(
                (heard - wanted).abs() < 0.02,
                "{effect:?} {bad}: {heard} {wanted}"
            );
        }
    }
}

/// A device with cells that only says which knob it has seen, and how often it was asked.
struct Teller<const LISTENS: bool> {
    level: f32,
    asked: f32,
    quiet_cells: usize,
}

impl<const LISTENS: bool> Dsp for Teller<LISTENS> {
    const CELL: usize = 64;
    fn configure(&mut self, v: &[f64], _: Settings) {
        self.level = v[1] as f32;
        self.asked += 1.;
    }
    fn tick(&mut self, _: Frame) -> Frame {
        unreachable!()
    }
    fn run(&mut self, clock: i64, l: &mut [f32], r: &mut [f32]) {
        assert!(clock % 64 + l.len() as i64 <= 64);
        self.quiet_cells = if l[0] == 0. { self.quiet_cells + 1 } else { 0 };
        l.fill(self.level);
        r.fill(self.asked);
    }
    fn listens_to_tempo(&self, _: &[f64]) -> bool {
        LISTENS
    }
    fn reset(&mut self) {
        self.quiet_cells = 0;
    }
    fn at_rest(&self) -> bool {
        self.quiet_cells >= 3
    }
}

fn teller<const LISTENS: bool>() -> (Box<dyn AudioProcessor>, Controls) {
    let (_, controls) = create(Effect::Gain, RATE, &[]);
    let dsp = Teller::<LISTENS> {
        level: 0.,
        asked: 0.,
        quiet_cells: 0,
    };
    (processor(&controls.0, RATE, dsp), controls)
}

#[test]
fn a_change_counts_from_the_next_cell_wherever_the_callback_cuts() {
    for size in [1, 31, 64, 100, 213, 512] {
        let (mut p, controls) = teller::<false>();
        let (mut l, mut r) = ([1.; 512], [1.; 512]);
        // Balance goes to the right a frame before a cell, on its first frame, and in it.
        let changes = [(127, 0.75), (128, 1.), (200, 0.5)];
        for (i, (l, r)) in l.chunks_mut(size).zip(r.chunks_mut(size)).enumerate() {
            let here = |at: &u32| at.checked_sub((i * size) as u32);
            let events: Vec<_> = changes
                .iter()
                .filter_map(|(at, value)| Some(event(here(at)?, 1, *value)))
                .filter(|event| (event.offset as usize) < l.len())
                .collect();
            p.process(&TRANSPORT, &events, Instant::now(), l, r);
        }
        assert_eq!(
            [l[0], l[127], l[128], l[255]],
            [0., 0., 100., 100.],
            "{size}"
        );
        assert_eq!([l[256], l[511]], [0.; 2], "{size}");
        assert_eq!([r[0], r[128], r[511]], [1., 2., 3.], "{size}");
        assert_eq!(controls.heard(1), 0.);
    }
}

/// A song with a curve of the tempo would keep all of its reverbs awake.
#[test]
fn a_ramp_of_the_tempo_wakes_only_who_listens() {
    fn asked<const LISTENS: bool>() -> f32 {
        let (mut p, _) = teller::<LISTENS>();
        let mut last = 0.;
        for i in 0..10 {
            let transport = Transport {
                bpm: 120. + f64::from(i),
                ..TRANSPORT
            };
            let mut r = [0.5; 64];
            p.process(&transport, &[], Instant::now(), &mut [0.5; 64], &mut r);
            last = r[63];
        }
        last
    }
    assert_eq!([asked::<false>(), asked::<true>()], [1., 10.]);
}

#[test]
fn a_device_with_cells_sleeps_until_the_first_sound() {
    let (mut p, controls) = teller::<false>();
    controls.set(1, 100.);
    let (mut l, mut r) = ([0.; 512], [0.; 512]);
    l[300] = 1.;
    p.process(&TRANSPORT, &[], Instant::now(), &mut l, &mut r);
    // Three cells of silence are the whole tail. What comes in the middle of a cell is heard.
    assert_eq!([l[191], l[192], l[255], l[300]], [100., 0., 0., 100.]);
}

#[test]
fn realtime_reset_silence_and_bad_inputs() {
    let before = allocation_violations();
    for &effect in Effect::ALL {
        let (mut p, c) = create(effect, RATE, preset(effect));
        c.recent(&mut []);
        let mut l = [0.1; 512];
        l[1] = f32::NAN;
        l[2] = f32::INFINITY;
        let mut r = l;
        let deadline = Instant::now();
        let events = [event(31, effect.parameters()[0].id.into(), 0.7)];
        {
            let _guard = AudioThreadGuard::enter();
            p.process(&TRANSPORT, &events, deadline, &mut l, &mut r);
        }
        assert!(l.iter().chain(&r).all(|x| x.is_finite()));
        let y = render(&mut *p, &[0.1; 512]).0;
        assert!(y.iter().any(|x| x.abs() > 0.00001), "{effect:?}");
        {
            let _guard = AudioThreadGuard::enter();
            p.silence();
            l.fill(0.);
            r.fill(0.);
            for _ in 0..40 {
                p.process(&TRANSPORT, &[], deadline, &mut l, &mut r);
                assert!(l.iter().chain(&r).all(|x| *x == 0.));
            }
        }
    }
    assert_eq!(allocation_violations(), before);
}

#[test]
#[ignore = "run with --release -- --ignored --nocapture"]
fn cost_per_stereo_second() {
    let input = noise(48000);
    for &effect in Effect::ALL {
        let (mut p, _) = create(effect, RATE, preset(effect));
        let mut x = input.clone();
        let mut y = input.clone();
        process(&mut *p, &TRANSPORT, &mut x, &mut y);
        let mut elapsed = std::time::Duration::ZERO;
        for _ in 0..24 {
            x.copy_from_slice(&input);
            y.copy_from_slice(&input);
            let start = Instant::now();
            process(&mut *p, &TRANSPORT, &mut x, &mut y);
            elapsed += start.elapsed();
            std::hint::black_box((&x, &y));
        }
        let ms = elapsed.as_secs_f64() * 1000. / 24.;
        p.silence();
        x.fill(0.);
        y.fill(0.);
        process(&mut *p, &TRANSPORT, &mut x, &mut y);
        let start = Instant::now();
        for _ in 0..24 {
            process(&mut *p, &TRANSPORT, &mut x, &mut y);
        }
        let idle = start.elapsed().as_secs_f64() * 1000. / 24.;
        eprintln!(
            "{effect:?} {ms:.3} ms ({:.3}% of a core), silent {idle:.3} ms",
            ms * 0.1
        );
    }
}

#[test]
fn upper_bells_are_not_cramped() {
    for gain in [-24., -12., 6., 12., 24.] {
        for center in [10000., 14000., 16000., 18000.] {
            for q in [0.1, 0.5, 1., 2., 4., 10., 100.] {
                let (_, c) = create(Effect::Eq, RATE, &[(301, center), (302, gain), (303, q)]);
                let curve = EqCurve::new(|id| c.get(id), RATE);
                for hz in [center, center * 0.8, center * 1.10, 20000., 22000., 23000.] {
                    let panel = curve.band(2, hz);
                    let want = analogue(3, hz / center, q, gain);
                    assert!(
                        (panel - want).abs() < 1.,
                        "{center} {gain} Q {q} at {hz} Hz {panel} vs {want}"
                    );
                }
            }
        }
    }
}

#[test]
fn tails_reach_silence_and_wake_again() {
    for &effect in Effect::ALL {
        let (mut p, _) = create(effect, RATE, preset(effect));
        let (mut l, mut r) = ([0.; 512], [0.; 512]);
        l[0] = 1.;
        r[0] = 1.;
        process(&mut *p, &TRANSPORT, &mut l, &mut r);
        let mut energy = 0.;
        for _ in 0..1500 {
            l.fill(0.);
            r.fill(0.);
            process(&mut *p, &TRANSPORT, &mut l, &mut r);
            energy += l.iter().map(|x| x * x).sum::<f32>();
        }
        if matches!(effect, Effect::Reverb | Effect::Delay) {
            assert!(energy > 1e-5);
        }
        assert!(l.iter().chain(&r).all(|&v| v == 0.), "{effect:?}");
        l[0] = 0.5;
        process(&mut *p, &TRANSPORT, &mut l, &mut r);
        assert!(l.iter().any(|v| v.abs() > 1e-6), "{effect:?}");
    }
}

#[test]
fn changing_taps_and_level_controls_are_continuous() {
    // A 100 Hz sine of amplitude 0.5 changes by at most pi*f/rate per
    // frame. A crossfade between two such taps adds at most 1/960.
    let (mut p, c) = create(
        Effect::Delay,
        RATE,
        &[&[(0, 0.), (2, 5.), (3, 0.)][..], &ONLY_ECHOES].concat(),
    );
    let mut prev = 0.;
    for block in 0..120 {
        if block > 20 {
            c.set(2, if block % 2 == 0 { 5. } else { 20. });
        }
        let x: [f32; 271] = std::array::from_fn(|i| {
            (0.5 * (TAU * 100. * (block * 271 + i) as f64 / RATE).sin()) as f32
        });
        for sample in render(&mut *p, &x).0 {
            assert!((sample - prev).abs() <= (PI * 100. / RATE + 1. / 960.) as f32 + 1e-6);
            prev = sample;
        }
    }
    // Unit DC, maximum change no more than the linear gain range per ramp.
    for (effect, id, lo, hi, range) in [
        (Effect::Eq, 0, -24., 24., 16.),
        (Effect::Reverb, 10, 0., 100., 1.),
        (Effect::Compressor, 8, 0., 100., 1.),
    ] {
        let (mut p, c) = create(effect, RATE, &[(11, 0.)]);
        let mut prev = render(&mut *p, &[1.; 16000]).0[15999];
        for i in 0..60 {
            c.set(id, if i % 2 == 0 { lo } else { hi });
            for sample in render(&mut *p, &[1.; 119]).0 {
                assert!(
                    (sample - prev).abs() <= range / 960. + 2e-6,
                    "{effect:?} {sample} {prev}"
                );
                prev = sample;
            }
        }
    }
}

#[test]
fn compressor_link_detector_and_side_chain() {
    // A strong left channel ducks the quiet right only when linked.
    let tone = |gain: f64| -> Vec<f32> {
        (0..12000)
            .map(|i| (gain * (TAU * 1000. * i as f64 / RATE).sin()) as f32)
            .collect()
    };
    let ends = |x: &[f32]| x[11000..].iter().fold(0f32, |a, b| a.max(b.abs()));
    for link in [0., 100.] {
        let (mut p, _) = create(Effect::Compressor, RATE, &[(11, link)]);
        let (mut l, mut r) = (tone(1.), tone(0.01));
        process(&mut *p, &TRANSPORT, &mut l, &mut r);
        let expected = if link == 0. { 0.01 } else { 0.01 * ends(&l) };
        assert!((ends(&r) - expected).abs() < 1e-6);
    }
    // A sparse pulse train has much lower RMS than peak level.
    let pulses: Vec<f32> = (0..24000)
        .map(|i| if i % 48 == 0 { 1. } else { 0. })
        .collect();
    let amount = |detector| {
        let (mut p, c) = create(Effect::Compressor, RATE, &[(3, 0.1), (10, detector)]);
        render(&mut *p, &pulses);
        c.meters().reduction
    };
    assert!(amount(0.) > amount(1.) + 6.);
    let (mut p, c) = create(Effect::Compressor, RATE, &[(12, 1000.), (4, 10.)]);
    let low: Vec<f32> = (0..12000)
        .map(|i| 0.8 * (TAU * 50. * f64::from(i) / RATE).sin() as f32)
        .collect();
    assert_eq!(ends(&render(&mut *p, &low).0), 0.8);
    c.set(12, 0.);
    assert!(ends(&render(&mut *p, &low).0) < 0.3);
}

#[test]
fn delay_offset_and_longest_note() {
    let (mut p, _) = create(
        Effect::Delay,
        RATE,
        &[&[(5, 25.)][..], &ONLY_ECHOES].concat(),
    );
    let (l, r) = render(&mut *p, &impulse(13000));
    assert_eq!([l[9000], r[9000], r[12000]], [1., 0., 1.]);
    // A dotted whole note at the project minimum tempo is 18 seconds.
    let (mut p, _) = create(
        Effect::Delay,
        RATE,
        &[&[(1, 20.)][..], &ONLY_ECHOES].concat(),
    );
    let (mut l, mut r) = (impulse(864001), vec![0.; 864001]);
    process(
        &mut *p,
        &Transport {
            bpm: 20.,
            ..TRANSPORT
        },
        &mut l,
        &mut r,
    );
    assert_eq!(l[864000], 1.);
    assert!(l[..864000].iter().all(|&v| v == 0.));
}

#[test]
fn echoes_ring_on_after_a_jump() {
    for effect in [Effect::Delay, Effect::Reverb] {
        let (mut p, _) = create(effect, RATE, preset(effect));
        render(&mut *p, &noise(24_000));
        p.reset();
        let tail = render(&mut *p, &[0.0; 24_000]).0;
        assert!(tail.iter().any(|x| x.abs() > 0.001), "{effect:?}");
    }
}

#[test]
fn a_silenced_effect_plays_like_a_fresh_one_but_keeps_its_knobs() {
    let input = noise(18000);
    for &effect in Effect::ALL {
        let (mut p, c) = create(effect, RATE, preset(effect));
        let reference = render(&mut *p, &input);
        let parameter = &effect.parameters()[0];
        let first = parameter.id;
        p.process(
            &TRANSPORT,
            &[event(1, first.into(), 0.85)],
            Instant::now(),
            &mut [0.3; 217],
            &mut [0.7; 217],
        );
        p.silence();
        assert_eq!(c.heard(first), parameter.from_unit(0.85_f32.into()));
        c.set(first, c.get(first));
        assert!(render(&mut *p, &input) == reference, "{effect:?}");
    }
}

/// Two short samples through these effects on a bus.
fn bounced(effects: Vec<Box<dyn AudioProcessor>>) -> moss_audio_engine::Rendered {
    use moss_audio_engine::{Plan, PlanClip, PlanTrack, render_offline};
    let clip = PlanClip {
        reversed: false,
        start: 0,
        end: 100,
        first_frame: 0,
        gain: 1.,
        samples: [0.5, 0.5].into(),
        fade_in: Default::default(),
        fade_out: Default::default(),
    };
    let plan = Plan {
        tracks: vec![
            PlanTrack {
                key: 1,
                clips: [clip].into(),
                output: Some(2),
                ..Default::default()
            },
            PlanTrack {
                key: 2,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let effects = effects.into_iter().enumerate();
    let effects = effects.map(|(i, effect)| (2, i + 1, effect)).collect();
    render_offline(&plan, effects, 0..100, RATE, |_| true)
}

#[test]
fn a_dotted_whole_note_on_a_wet_bus_survives_the_silence_before_it() {
    let (delay, _) = create(
        Effect::Delay,
        RATE,
        &[&[(1, 20.), (3, 0.)][..], &ONLY_ECHOES].concat(),
    );
    let rendered = bounced(vec![delay]);
    assert_eq!(rendered.samples.len() / 2, 144001);
    assert_eq!(rendered.samples[288000..], [0.5; 2]);
}

#[test]
fn a_bounce_waits_for_what_is_on_its_way_through_a_row_of_reverbs() {
    // Room, a quarter of Pre-Delay, no Diffusion, only the first reflections, only wet.
    let knobs = [
        (0, 0.),
        (16, 1.),
        (17, 13.),
        (8, 0.),
        (12, 0.),
        (10, 0.),
        (11, 100.),
    ];
    let row = [(); 5].map(|()| create(Effect::Reverb, RATE, &knobs).0);
    let rendered = bounced(row.into());
    // Half a second at 120 BPM in each of them.
    let after = &rendered.samples[(2 * 5 * 24_000).min(rendered.samples.len())..];
    assert!(after.iter().any(|x| x.abs() > 0.001), "it ended before");
}

#[test]
fn limiter_holds_between_samples_when_the_ceiling_comes_down() {
    // Quarter-rate tone with both peaks halfway between samples.
    for rate in [44100., 48000., 96000., 192000.] {
        let (mut p, controls) = create(Effect::Limiter, rate, &[(1, 0.)]);
        let input = [5., 5., -5., -5.].repeat(1200);
        render(&mut *p, &input);
        controls.set(1, -24.);
        let y = render(&mut *p, &input).0;
        let end = (rate * 0.020).round() as usize;
        assert!(y[end..].iter().all(|&x| f64::from(x.abs()) <= db(-24.)));
        // The first reconstruction is half a sample past the end of the glide.
        let peak = reconstructed_peak(&y[end - 39..end + 200]);
        assert!(peak <= db(-24.), "{rate} Hz: {} dB", 20. * peak.log10());
    }
}

#[test]
fn every_knob_can_cross_its_range_in_one_sample() {
    for rate in [44100., 48000., 88200., 96000., 176400., 192000.] {
        for &effect in Effect::ALL {
            let (mut processor, controls) = create(effect, rate, preset(effect));
            let mut events = vec![];
            for (i, param) in effect.parameters().iter().enumerate() {
                for (j, value) in [0., 1., 0., 1.].into_iter().enumerate() {
                    events.push(event((4 * i + j) as u32, param.id.into(), value));
                }
            }
            let mut peak = 0_f32;
            for block in 0..12 {
                let mut l = [0.0; 512];
                if block < 2 {
                    l[0] = 1000.;
                    l[1] = -1000.;
                }
                let mut r = l;
                let notes = if block == 0 { &events[..] } else { &[] };
                processor.process(&TRANSPORT, notes, Instant::now(), &mut l, &mut r);
                for x in l.into_iter().chain(r) {
                    assert!(x.is_finite());
                    peak = peak.max(x.abs());
                }
            }
            assert!(peak < 1_000_000., "{rate} {effect:?} peak {peak}");
            for p in effect.parameters() {
                let wanted = if p.fixed { p.default } else { p.from_unit(1.) };
                assert_eq!(controls.heard(p.id), wanted);
            }
        }
    }
}

#[test]
fn side_chain_listens_filters_and_returns_to_the_internal_detector() {
    for effect in [Effect::Gate, Effect::Compressor] {
        for mode in 0..=2 {
            let (mut p, _) = create(effect, RATE, &[(21, mode.into()), (22, 1500.), (23, 1.)]);
            // Longer than the filter rings.
            for _ in 0..4 {
                p.side_chain(&[0.25; 512], &[-0.5; 512]);
                render(&mut *p, &[0.; 512]);
            }
            let gain = if mode == 1 { 0. } else { 1. };
            p.side_chain(&[0.25; 512], &[-0.5; 512]);
            let (l, r) = render(&mut *p, &[0.; 512]);
            assert!((l[511] - gain * 0.25).abs() < 1e-6);
            assert!((r[511] + gain * 0.5).abs() < 1e-6);
            let (l, _) = render(&mut *p, &[0.5; 2048]);
            assert!((l[2047] - gain * 0.5).abs() < 1e-6);
        }
    }
}

#[test]
fn side_chain_gate_hold_hysteresis_and_range() {
    // A Hold of 2 ms lasts one period of the lowest notes.
    for (hold, frames) in [(2., 1200), (50., 2400)] {
        let (mut p, c) = create(
            Effect::Gate,
            RATE,
            &[(0, -20.), (1, 6.), (2, 0.1), (3, hold), (4, 1.), (5, 40.)],
        );
        let mut found = vec![];
        for block in 0..8 {
            let mut key = [0.; 512];
            if block == 0 {
                key[..60].fill(1.);
                key[60..140].fill(0.075);
            }
            p.side_chain(&key, &[0.; 512]);
            found.extend(render(&mut *p, &[1.; 512]).0);
        }
        let end = 139 + frames;
        assert!(found[end] > 0.999 && found[end + 1] < 1. && found[end + 24] < 0.8);
        assert!((found[4095] - 0.01).abs() < 0.004);
        assert!(c.meters().reduction > 35.);
    }
}

#[test]
fn side_chain_compression_uses_the_key_only_for_gain() {
    let (mut p, c) = create(Effect::Compressor, RATE, &[(3, 0.1)]);
    p.side_chain(&[1.; 512], &[0.; 512]);
    let (l, r) = render(&mut *p, &[0.01; 512]);
    assert!(l[511] > 0. && l[511] < 0.004 && l == r);
    assert!(c.meters().reduction > 10.);
}

// All seven effects use system math (for example exp2 for gain or exp
// for filter coefficients). These references are for Apple silicon macOS.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn effect_samples_match_at_every_block_size() {
    use Effect::*;
    let input = noise(32768);
    let mut wrong = Vec::new();
    for (effect, id, expected) in [
        (Gain, 0, [0xf3a65dbf4e2a63b2u64, 0x32275ebc034ec8fb]),
        (Eq, 402, [0x84e8b748d0175f3fu64, 0x72246fee7ece5293]),
        (Compressor, 0, [0x2cc2a341af9da1d4u64, 0xd5fc108861576c6c]),
        (Reverb, 11, [0x1cbd1a91dbf5ca51u64, 0xcd4163d8e1114b68]),
        (Delay, 3, [0xd9df449c22587595u64, 0xc32259bc27e6439c]),
        (Limiter, 0, [0x0caaef52cfbcd22du64, 0xcb8b5521107f3b63]),
        (Gate, 0, [0x49dbad2e9cef7b66u64, 0x28f96dfba67ba343]),
    ] {
        for (rate, reference) in [44100., 48000.].into_iter().zip(expected) {
            for block in [1, 64, 512] {
                let (mut p, controls) = create(effect, rate, &[]);
                let mut left = input.clone();
                let mut right = input.clone();
                right.reverse();
                for x in left[4608..12000].iter_mut().chain(&mut right[4608..12000]) {
                    *x *= 0.001;
                }
                let now = Instant::now();
                for (i, (l, r)) in left
                    .chunks_mut(block)
                    .zip(right.chunks_mut(block))
                    .enumerate()
                {
                    let start = i * block;
                    if start == 1536 {
                        controls.set(id, effect.parameter(id).unwrap().default);
                    }
                    let note = (start..start + l.len())
                        .contains(&777)
                        .then(|| event((777 - start) as u32, id.into(), 0.79));
                    p.process(&at(start), note.as_slice(), now, l, r);
                }
                let mut hash = 0xcbf29ce484222325_u64;
                for sample in left.into_iter().zip(right).flat_map(|(l, r)| [l, r]) {
                    for b in sample.to_bits().to_le_bytes() {
                        hash = (hash ^ u64::from(b)).wrapping_mul(0x100000001b3);
                    }
                }
                if hash != reference {
                    wrong.push(format!("{effect:?} at {rate} Hz, block {block}: {hash:#x}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
