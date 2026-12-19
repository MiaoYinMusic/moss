//! Check stretch quality and cancellation.

use super::*;
use std::f64::consts::TAU;
use std::time::{Duration, Instant};

#[path = "../../test-support/timing.rs"]
mod timing;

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
fn transpose_keeps_the_file_clock_and_can_be_cancelled() {
    let input: Vec<_> = (0..RATE + 1)
        .flat_map(|i| [sine(i, 330.), sine(i, 440.)])
        .collect();
    assert!(transpose(&input, 0., |_| true).unwrap().as_ref() == input);
    for semitones in [-25., 3.25, 25.] {
        let output = transpose(&input, semitones, |_| true).unwrap();
        assert_eq!(output.len(), input.len());
        assert!(output.iter().all(|s| s.is_finite()));
        assert!(power(&output) > 0.01);
        assert!(transpose(&input, semitones, |p| p < 0.25).is_none());
    }
    for bad in [f32::NAN, -25.1, 25.1] {
        assert!(transpose(&input, bad, |_| true).is_none());
    }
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

const METHODS: [Method; 2] = [Method::Slicing, Method::Polyphonic];

fn point(frame: i64, heard_at: i64) -> Point {
    Point { frame, heard_at }
}

fn render(audio: &[f32], points: &[Point], speed: f64, method: Method) -> Arc<[f32]> {
    let mut last = 0.;
    let y = warp(audio, points, speed, method, |p| {
        assert!((last..=1.).contains(&p), "{last} -> {p}");
        last = p;
        true
    })
    .unwrap();
    assert_eq!(last, 1.);
    assert_eq!(
        y.len(),
        2 * ((audio.len() / 2) as f64 / speed).round() as usize
    );
    assert!(y.iter().all(|x| x.is_finite()));
    y
}

fn same(a: &[f32], b: &[f32]) {
    assert_eq!(a.len(), b.len());
    assert!(a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits()));
}

#[test]
fn unchanged_and_shifted_frames_are_exact() {
    let mut next = noise();
    let mut audio: Vec<_> = (0..2 * RATE).map(|_| next()).collect();
    audio[1] = -0.;
    for method in METHODS {
        for points in [
            &[][..],
            &[point(1, 1), point(17000, 17000)],
            &[point(i64::MIN, i64::MIN), point(i64::MAX, i64::MAX)],
        ] {
            same(&audio, &render(&audio, points, 1., method));
        }
        for marker in [point(-5, 2), point(100000, 100007)] {
            let y = render(&audio, &[marker], 1., method);
            same(&y[..14], &[0.; 14]);
            same(&y[14..], &audio[..audio.len() - 14]);
        }
        let y = render(&audio, &[point(900, 897)], 1., method);
        same(&y[..y.len() - 6], &audio[6..]);
        same(&y[y.len() - 6..], &[0.; 6]);
        let y = render(
            &audio,
            &[
                point(4000, 4000),
                point(8000, 9000),
                point(16000, 17000),
                point(19000, 19000),
            ],
            1.,
            method,
        );
        same(&y[..8000], &audio[..8000]);
        same(&y[18000..34000], &audio[16000..32000]);
        same(&y[38000..], &audio[38000..]);
    }
    for speed in [1., 1.17] {
        same(
            &stretch(&audio, speed, |_| true).unwrap(),
            &render(&audio, &[], speed, Method::Polyphonic),
        );
    }
}

#[test]
fn no_sound_and_short_files() {
    for method in METHODS {
        for frames in [0, 1, 2, 47, 49, 11512] {
            let x = vec![0.; 2 * frames];
            assert!(transients(&x, |_| true).unwrap().is_empty());
            for speed in [0.25, 1., 4.] {
                let y = render(&x, &[point(-12, -2), point(10, 16)], speed, method);
                assert!(y.iter().all(|&v| v == 0.));
            }
        }
        for p in [point(i64::MIN, i64::MAX), point(i64::MAX, i64::MIN)] {
            let y = render(&[1., -1.], &[p], 1., method);
            assert_eq!(&*y, &[0., 0.]);
        }
        let x = [f32::INFINITY, 0.5, f32::NAN, -0.5].repeat(7000);
        render(
            &x,
            &[point(500, 200), point(600, 7200), point(13000, 7201)],
            1.,
            method,
        );
    }
}

#[test]
fn invalid_and_cancelled() {
    let x = vec![0.1; 2 * RATE];
    assert!(transients(&x[1..], |_| true).is_none());
    for method in METHODS {
        for speed in [0., -1., 0.2, 4.1, f64::INFINITY, f64::NAN] {
            assert!(warp(&x, &[point(0, 0)], speed, method, |_| true).is_none());
        }
        assert!(warp(&x[1..], &[], 1., method, |_| true).is_none());
        for p in [point(0, 3), point(2, 0), point(2, -1), point(-1, 1)] {
            assert!(warp(&x, &[point(0, 0), p], 1., method, |_| true).is_none());
        }
        for stop in [0., 0.02, 0.25, 0.7, 0.95, 1.] {
            let mut stopped = false;
            let mut cancel = |p| {
                assert!(!stopped);
                stopped = p >= stop;
                !stopped
            };
            assert!(
                warp(
                    &x,
                    &[point(5000, 15000), point(40000, 40000)],
                    0.9,
                    method,
                    &mut cancel
                )
                .is_none()
            );
            assert!(stopped);
            assert!(transients(&x, |p| p < stop).is_none());
        }
    }
}

#[test]
fn random_short_maps_and_extreme_ratios_finish() {
    timing::check(render_extreme_ratios);
}

fn render_extreme_ratios() -> bool {
    let mut seed = 7u32;
    let mut draw = |n| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed % n) as i64
    };
    let time = Instant::now();
    for i in 0..256 {
        let frames = draw(2000) + 1;
        let x: Vec<_> = (0..frames)
            .flat_map(|j| [sine(j as usize, 415.); 2])
            .collect();
        let mut a = -draw(200);
        let mut b = -draw(200);
        let mut map = vec![point(a, b)];
        for _ in 0..9 {
            a += 1 + draw(450);
            b += 1 + draw(if i % 3 == 0 { 3 } else { 500 });
            map.push(point(a, b));
        }
        for method in METHODS {
            render(&x, &map, SPEEDS[i % SPEEDS.len()], method);
        }
    }
    for method in METHODS {
        let x = vec![0.3; RATE * 2];
        for map in [
            [point(0, 0), point(1, 47000), point(48000, 47001)],
            [point(0, i64::MIN), point(10000, 10), point(11000, i64::MAX)],
            [point(0, 0), point(45000, 1), point(48000, 48000)],
        ] {
            render(&x, &map, 1., method);
        }
    }
    let elapsed = time.elapsed();
    assert!(elapsed < Duration::from_secs(60));
    elapsed < Duration::from_secs(12)
}

#[test]
fn stronger_attack_wins_and_quiet_hits_survive() {
    let mut x = vec![0.; 2 * RATE];
    for (at, amp) in [
        (0, 0.45),
        (2200, 0.1),
        (2800, 0.9),
        (4240, 0.2),
        (16532, 0.09),
        (RATE - 1, 0.8),
    ] {
        x[2 * at] = amp;
        x[2 * at + 1] = -amp;
    }
    let hits = transients(&x, |_| true).unwrap();
    assert_eq!(
        hits.iter().map(|h| h.frame).collect::<Vec<_>>(),
        [0, 2800, 4240, 16532, 47999]
    );
    assert_eq!(hits[1].strength, 1.);
    assert!(hits.iter().all(|h| h.strength > 0. && h.strength <= 1.));
    assert!(hits[2].strength > hits[3].strength);
}

#[test]
fn drums_pad_voice_and_mix() {
    let mut next = noise();
    let mut voice = Vec::new();
    let mut pad = Vec::new();
    let mut drums = Vec::new();
    let mut mix = Vec::new();
    for i in 0..2 * RATE {
        let t = (i % 12000) as f32 / RATE as f32;
        let hit = 0.45 * next() * (-60. * t).exp();
        let bed = 0.2 * sine(i, 110.) + 0.15 * sine(i, 277.);
        let vowel =
            (TAU * i as f64 * 220. / RATE as f64 + 0.4 * f64::from(sine(i, 5.))).sin() as f32;
        drums.extend([hit; 2]);
        pad.extend([bed; 2]);
        voice.extend([vowel * 0.2; 2]);
        mix.extend([hit + bed; 2]);
    }
    for (x, expected, max) in [
        (drums, Method::Slicing, 8),
        (pad, Method::Polyphonic, 1),
        (voice, Method::Polyphonic, 1),
        (mix, Method::Polyphonic, 9),
    ] {
        let marks = transients(&x, |_| true).unwrap();
        assert!(
            marks.len() <= max,
            "{} markers for {expected:?}",
            marks.len()
        );
        assert_eq!(method_for(&x, &marks), expected);
    }
}

#[test]
fn moved_attack_lands_on_the_marker_only_its_neighbours_change() {
    let mut x: Vec<_> = (0..RATE).flat_map(|i| [0.05 * sine(i, 217.); 2]).collect();
    x[2 * 21000] = 1.;
    let map = [
        point(12000, 12000),
        point(21000, 23880),
        point(32000, 32000),
    ];
    for method in METHODS {
        for speed in [1., 0.75, 1.6] {
            let y = render(&x, &map, speed, method);
            let at = (23880. / speed).round() as usize;
            let peak = (0..y.len() / 2)
                .max_by(|a, b| y[2 * a].abs().total_cmp(&y[2 * b].abs()))
                .unwrap();
            assert!(
                peak.abs_diff(at) <= 2 * MS,
                "{method:?} {speed} {peak} vs {at}"
            );
            assert!(y[2 * peak] > 0.7);
            if speed == 1. {
                same(&x[..24000], &y[..24000]);
                same(&x[64000..], &y[64000..]);
            }
            same(&y, &render(&x, &map, speed, method));
        }
    }
}

#[test]
fn slicing_moves_unmarked_hits_and_extends_only_the_tail() {
    let mut x = vec![0.; 2 * RATE];
    for at in [2400, 14400] {
        x[2 * at] = 1.;
        for i in 1..12000 {
            x[2 * (at + i)] = 0.08 * sine(i, 270.);
        }
    }
    let y = render(&x, &[], 0.75, Method::Slicing);
    assert_eq!(y[6400], 1.);
    assert_eq!(y[38400], 1.);
    same(&x[4800..6800], &y[6400..8400]);
    let gap = &y[30400..37800];
    assert!(power(gap) > 0.00001);
    assert!(power(&gap[..1000]) > 3. * power(&gap[5000..6000]));
    assert!(gap.iter().all(|v| v.abs() <= 0.08));
    let fast = render(&x, &[], 2., Method::Slicing);
    assert_eq!(fast[14400], 1.);
}

fn largest_step(x: &[f32]) -> f32 {
    x.windows(3)
        .step_by(2)
        .map(|v| (v[2] - v[0]).abs())
        .fold(0., f32::max)
}

#[test]
fn sustained_pitch_stereo_and_joins() {
    let map = [
        point(12000, 12000),
        point(60000, 73531),
        point(120000, 120000),
    ];
    for hz in [110., 440.] {
        let x: Vec<_> = (0..3 * RATE).flat_map(|i| [sine(i, hz); 2]).collect();
        for method in METHODS {
            let y = render(&x, &map, 1., method);
            assert!(
                y.as_chunks::<2>()
                    .0
                    .iter()
                    .all(|p| (p[0] - p[1]).abs() < 1e-4)
            );
            let step = largest_step(&y) / largest_step(&x);
            eprintln!("{method:?} {hz} Hz step {step}");
            assert!(step < 1.6);
            for (start, end) in [(18000, 54000), (80000, 110000)] {
                let crossings: Vec<_> = (start..end)
                    .filter(|i| y[2 * i - 2] < 0. && y[2 * i] >= 0.)
                    .collect();
                let period = (crossings.last().unwrap() - crossings[0]) as f64
                    / (crossings.len() - 1) as f64;
                let cents = 1200. * (RATE as f64 / period / hz).log2();
                assert!(cents.abs() < 5., "{method:?} {hz} Hz {cents} cents");
            }
            for i in [12000, 120000] {
                let rms = power(&y[2 * (i - 240)..2 * (i + 240)]).sqrt();
                assert!((0.55..0.85).contains(&rms));
            }
        }
    }
}

#[test]
#[ignore = "five minutes of stereo"]
fn sparse_edit_progress() {
    let n = 300 * RATE;
    let x = vec![0.1; 2 * n];
    let at = (n / 2) as i64;
    let map = [
        point(at - 9000, at - 9000),
        point(at, at + 2880),
        point(at + 9000, at + 9000),
    ];
    for method in METHODS {
        let start = Instant::now();
        let mut last = start;
        let mut gap = Duration::ZERO;
        let y = warp(&x, &map, 1., method, |_| {
            let now = Instant::now();
            gap = gap.max(now - last);
            last = now;
            true
        })
        .unwrap();
        eprintln!("{method:?} {:?}, max interval {gap:?}", start.elapsed());
        assert!(gap < Duration::from_millis(100));
        same(&x[..n - 18000], &y[..n - 18000]);
        same(&x[n + 18000..], &y[n + 18000..]);
    }
}

#[test]
fn an_attack_at_a_marker_survives_steep_changes() {
    let mut x = vec![0.; 2 * RATE];
    x[2 * 22000] = 1.;
    for method in METHODS {
        for (before, after) in [
            (16000, 1000),
            (1000, 16000),
            (96, 672),
            (672, 96),
            (32, 4),
            (4, 32),
        ] {
            let map = [
                point(22000 - before, 21000 - after),
                point(22000, 21000),
                point(22000 + before, 21000 + after),
            ];
            let y = render(&x, &map, 1., method);
            let at = (0..RATE)
                .max_by(|a, b| y[2 * a].abs().total_cmp(&y[2 * b].abs()))
                .unwrap();
            assert!(
                at.abs_diff(21000) <= 2 * MS && y[42000] > 0.6,
                "{method:?} {before}/{after}, peak at {at}, marker {}",
                y[42000]
            );
            assert!(y.iter().skip(1).step_by(2).all(|&v| v == 0.));
        }
    }
}

#[test]
fn isolated_unmarked_impulse_survives_compression() {
    let mut x = vec![0.; 2 * RATE];
    x[40000] = 1.;
    let y = render(
        &x,
        &[point(4000, 4000), point(36000, 8000)],
        1.,
        Method::Polyphonic,
    );
    assert_eq!(y[12000], 1.);
    assert!(y[10000..12000].iter().all(|v| v.abs() < 0.01));
}

/// One marker map for several microphones: each has heard the hits a little
/// earlier or later than the one that the markers come from.
#[test]
fn microphones_with_one_map_keep_their_distance() {
    let map = [
        point(12000, 12000),
        point(24000, 25800),
        point(36000, 36600),
        point(48000, 48000),
    ];
    for delay in [-720, -90, 0, 90, 720i64] {
        let mut x = vec![0.; 4 * RATE];
        for hit in &map[1..3] {
            let at = (hit.frame + delay) as usize;
            for i in 0..4000 {
                x[2 * (at + i)] = 0.8 * (-(i as f32) / 700.).exp() * sine(i, 900.).signum();
            }
        }
        for speed in [1., 0.8] {
            let y = render(&x, &map, speed, Method::Slicing);
            let mut from = 0;
            for hit in &map[1..3] {
                let marker = (hit.heard_at as f64 / speed).round() as i64;
                let wanted = (marker + delay) as usize;
                let quiet = y[2 * from..2 * (wanted - 400)].chunks(2);
                assert!(quiet.skip(6000).all(|v| v[0].abs() < 0.2), "{delay}");
                let at = (wanted - 400..wanted + 400)
                    .find(|&i| y[2 * i].abs() > 0.5)
                    .unwrap();
                assert_eq!(at, wanted, "{delay} at {speed}");
                from = at;
            }
        }
    }
}
