use super::*;
use std::f64::consts::TAU;
use std::time::{Duration, Instant};

const RATE: usize = 48_000;
const SPEEDS: [f64; 6] = [0.25, 0.5, 0.75, 140. / 120., 2., 4.];

fn sine(i: usize, hz: f64) -> f32 {
    (TAU * hz * i as f64 / RATE as f64).sin() as f32
}

fn power(x: &[f32]) -> f64 {
    x.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / x.len() as f64
}

fn check(x: &[f32], speed: f64) -> Arc<[f32]> {
    let y = stretch(x, speed, |_| true).unwrap();
    assert_eq!(y.len(), 2 * ((x.len() / 2) as f64 / speed).round() as usize);
    assert!(y.iter().all(|s| s.is_finite()));
    assert_eq!(&y[..2], &[0., 0.]);
    assert_eq!(&y[y.len() - 2..], &[0., 0.]);
    let db = 10. * (power(&y) / power(x)).log10();
    assert!(db.abs() < 1., "at {speed}x: {db} dB");
    y
}

#[test]
fn two_pitches_stay_put() {
    let x: Vec<_> = (0..2 * RATE + 1)
        .flat_map(|i| [sine(i, 440.), sine(i, 660.)])
        .collect();
    for speed in SPEEDS {
        let y = check(&x, speed);
        for (channel, hz) in [(0, 440.), (1, 660.)] {
            let crossings: Vec<_> = (4096..y.len() / 2 - 4096)
                .filter(|i| {
                    let p = i * 2 + channel;
                    y[p - 2] < 0. && y[p] >= 0.
                })
                .collect();
            let period =
                (crossings.last().unwrap() - crossings[0]) as f64 / (crossings.len() - 1) as f64;
            let cents = 1200. * (RATE as f64 / period / hz).log2();
            assert!(cents.abs() < 5., "{hz} Hz at {speed}x: {cents} cents");
        }
    }
}

fn noise() -> impl FnMut() -> f32 {
    let mut seed = 7u32;
    move || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed as i32) as f32 / i32::MAX as f32
    }
}

#[test]
fn noise_keeps_its_level_and_stereo_phase() {
    let mut next = noise();
    let x: Vec<_> = (0..RATE)
        .flat_map(|_| {
            let v = next();
            [v, -v]
        })
        .collect();
    for speed in SPEEDS {
        let y = check(&x, speed);
        let error = y
            .as_chunks::<2>()
            .0
            .iter()
            .map(|f| (f[0] + f[1]).abs())
            .fold(0., f32::max);
        assert!(error < 1e-4, "{speed}x: {error}");
    }
}

fn clicks(frames: usize, speed: f64) {
    let mut x = vec![0.; frames * 2];
    let times = (0..frames - 5000).step_by(23997).chain([frames - 1]);
    for i in times.clone() {
        x[i * 2] = 0.4;
    }
    let y = check(&x, speed);
    let mut worst = 0;
    for i in times {
        let expected = (i as f64 / speed).round() as usize;
        let range = expected.saturating_sub(2500)..(expected + 2500).min(y.len() / 2);
        let peak = range
            .max_by(|a, b| y[a * 2].abs().total_cmp(&y[b * 2].abs()))
            .unwrap();
        assert!(y[peak * 2].abs() > 0.15, "missing click at {i} ({speed}x)");
        worst = worst.max(peak.abs_diff(expected));
        assert!(
            worst <= 2 * MS,
            "{i} at {speed}x: {peak} instead of {expected}"
        );
    }
    eprintln!("Worst click error at {speed:.3}x was {worst} frames");
    assert!(y.iter().skip(1).step_by(2).all(|&v| v == 0.));
}

#[test]
fn clicks_reach_both_ends_without_bleeding_into_the_other_channel() {
    for speed in SPEEDS {
        clicks(2 * RATE + 10321, speed);
    }
}

#[test]
fn silence_short_inputs_and_bad_samples() {
    for frames in [0, 1, 10, 100, 4000, 20000] {
        let x = vec![0.; frames * 2];
        for speed in [0.25, 4.] {
            let y = stretch(&x, speed, |_| true).unwrap();
            assert_eq!(y.len(), 2 * (frames as f64 / speed).round() as usize);
            assert!(y.iter().all(|&v| v == 0.));
        }
    }
    let x = [f32::NAN, f32::INFINITY, 0.5, -0.5].repeat(3000);
    assert!(
        stretch(&x, 1.2, |_| true)
            .unwrap()
            .iter()
            .all(|s| s.is_finite())
    );
    for s in [0., 0.249, 4.001, f64::NAN, f64::INFINITY] {
        assert!(stretch(&x, s, |_| true).is_none());
    }
    assert!(stretch(&x[1..], 0.5, |_| true).is_none());
}

#[test]
fn progress_stops_at_cancellation() {
    let x = vec![0.1; 2 * RATE];
    for stop in [0., 0.4, 0.96, 0.99, 1.] {
        let mut last = None;
        let y = stretch(&x, 0.75, |p| {
            if let Some(old) = last {
                assert!(old < stop && old <= p);
            }
            last = Some(p);
            p < stop
        });
        assert!(y.is_none());
        assert!(last.unwrap() >= stop);
    }
}

#[test]
#[ignore = "ten minutes of stereo"]
fn ten_minutes() {
    clicks(600 * RATE + 10000, 140. / 120.);
}

#[test]
#[ignore = "five minutes of stereo"]
fn five_minutes() {
    let x: Vec<_> = (0..300 * RATE)
        .flat_map(|i| [sine(i, 440.), sine(i, 660.)])
        .collect();
    let start = Instant::now();
    let mut previous = start;
    let mut longest = Duration::ZERO;
    let y = stretch(&x, 0.75, |_| {
        let now = Instant::now();
        longest = longest.max(now - previous);
        previous = now;
        true
    })
    .unwrap();
    eprintln!(
        "5 minutes to {} seconds in {:?}, longest progress interval {longest:?}",
        y.len() / 2 / RATE,
        start.elapsed()
    );
    drop(y);

    // Request cancellation just after a poll, including the cost of
    // releasing a nearly complete output file.
    let mut cancel = None;
    let cancelled = stretch(&x, 0.75, |p| {
        if cancel.is_some() {
            return false;
        }
        if p >= 0.9 {
            cancel = Some(Instant::now());
        }
        true
    });
    assert!(cancelled.is_none());
    eprintln!("Cancellation took {:?}", cancel.unwrap().elapsed());
}

// Compare RMS in corresponding 20 ms slices of the original performance.
fn envelope_error(x: &[f32], y: &[f32]) -> f64 {
    let mut error = 0.;
    let mut total = 0.;
    for i in 0..100 {
        let rms = |v: &[f32]| {
            let at = |j| 2 * (v.len() / 2 * j / 100);
            power(&v[at(i)..at(i + 1)]).sqrt()
        };
        error += (rms(x) - rms(y)).powi(2);
        total += rms(x).powi(2);
    }
    (error / total).sqrt()
}

#[test]
fn musical_envelopes() {
    let mut next = noise();
    let mut drums = Vec::new();
    let mut voice = Vec::new();
    let mut chord = Vec::new();
    for i in 0..2 * RATE {
        let t = (i % (RATE / 2)) as f32 / RATE as f32;
        let kick = sine(i, 70.) * (-24. * t).exp();
        let snare = next() * (-40. * t).exp();
        drums.extend([0.5 * (kick + snare); 2]);
        let vowel = sine(i, 160.) + 0.6 * sine(i, 640.) + 0.4 * sine(i, 1280.);
        voice.extend([0.4 * vowel * (0.6 + 0.4 * sine(i, 3.)); 2]);
        chord.extend([0.25 * (sine(i, 220.) + sine(i, 277.18) + sine(i, 329.63)); 2]);
    }
    for (name, x) in [("drums", drums), ("voice", voice), ("chord", chord)] {
        for speed in [90. / 120., 140. / 120.] {
            let y = check(&x, speed);
            let error = envelope_error(&x, &y);
            eprintln!(
                "{name} at {speed:.3}x, relative RMS envelope error {:.2}%",
                100. * error
            );
            assert!(error < 0.25);
        }
    }
}
