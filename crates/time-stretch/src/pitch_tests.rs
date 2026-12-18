//! Verify pitch detection and correction.

use std::f64::consts::{PI, TAU};

use super::pitch::{HOP, Pitch, Sung, pitch};
use super::pitch_correction::{Tune, tune};

const RATE: f64 = 48_000.0;

fn hz(cents: f64) -> f64 {
    440.0 * ((cents - 6900.0) / 1200.0).exp2()
}

/// A tone of a song: seconds, cents, cents of vibrato. `None` is a breath.
type Tone = (f64, Option<f64>, f64);

/// A voice that sings "ah": pulses through three resonances, and some breath.
/// Tones that follow each other directly are bound with a glide of 40 ms.
fn sing(tones: &[Tone]) -> Vec<f32> {
    const VOWEL: [(f64, f64, f64); 3] = [(700., 90., 1.), (1220., 110., 0.5), (2600., 160., 0.25)];
    let mut seed = 5u32;
    let mut memory = [[0f64; 2]; 3];
    let (mut phase, mut now, mut loud) = (0.0, None::<f64>, 0.0);
    let mut out = Vec::new();
    for (seconds, cents, vibrato) in tones {
        for i in 0..(seconds * RATE) as usize {
            let t = i as f64 / RATE;
            let shake = vibrato * (TAU * 5.7 * t).sin();
            if let Some(cents) = cents {
                let before = now.unwrap_or(*cents);
                now = Some(before + (cents - before) / (0.012 * RATE));
            }
            let aim = f64::from(cents.is_some() && t < seconds - 0.02);
            loud += (aim - loud) / (0.008 * RATE);
            let step = hz(now.unwrap_or(6000.0) + shake) / RATE;
            phase += step;
            let mut pulse = 0.0;
            if phase >= 1.0 {
                phase -= 1.0;
            }
            // A soft pulse, so that the place between two frames counts.
            let x = phase / step;
            if x < 12.0 {
                pulse = (PI * x / 12.0).sin().powi(2);
            }
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = f64::from(seed as i32) / f64::from(i32::MAX);
            let source = (pulse + 0.004 * noise) * loud;
            let mut sum = 0.0;
            for ((f, width, gain), m) in VOWEL.iter().zip(&mut memory) {
                let r = (-PI * width / RATE).exp();
                let y = source + 2.0 * r * (TAU * f / RATE).cos() * m[0] - r * r * m[1];
                *m = [y, m[0]];
                sum += gain * y * (1.0 - r);
            }
            if cents.is_none() && t > 0.1 {
                now = None;
            }
            let x = (0.9 * sum) as f32;
            out.extend([x, 0.8 * x]);
        }
    }
    out
}

fn found(x: &[f32]) -> Pitch {
    pitch(x, |_| true).unwrap()
}

fn assert_tones(notes: &[Sung], tones: &[(f64, f64)], cents: f32) {
    assert_eq!(notes.len(), tones.len(), "{notes:?}");
    for (note, (start, tone)) in notes.iter().zip(tones) {
        let apart = note.cents - *tone as f32;
        assert!(apart.abs() < cents, "{apart} cents from {tone}: {notes:?}");
        let late = note.from as f64 / RATE - start;
        assert!(late.abs() < 0.04, "{late} s late: {notes:?}");
    }
}

#[test]
fn finds_every_tone_of_a_song() {
    let song = [
        (0.2, None, 0.),
        (0.5, Some(5700.), 0.),
        (0.4, Some(5900.), 0.),
        (0.4, Some(6030.), 0.),
        (0.9, Some(6400.), 60.),
        (0.2, None, 0.),
        (0.3, Some(6900.), 0.),
        (0.3, Some(6900.), 0.),
        (0.5, Some(5200.), 30.),
    ];
    let x = sing(&song);
    let pitch = found(&x);
    let tones = [
        (0.2, 5700.),
        (0.7, 5900.),
        (1.1, 6030.),
        (1.5, 6400.),
        (2.6, 6900.),
        (2.9, 6900.),
        (3.2, 5200.),
    ];
    assert_tones(&pitch.notes, &tones, 8.0);
    assert_eq!(pitch.curve.len(), x.len() / 2 / HOP);
}

#[test]
fn hears_low_and_high_voices_at_the_right_octave() {
    for cents in [3350., 4100., 5000., 7700., 8400.] {
        let x = sing(&[(0.1, None, 0.), (1.0, Some(cents), 25.)]);
        let notes = found(&x).notes;
        assert_tones(&notes, &[(0.1, cents)], 6.0);
    }
}

#[test]
fn a_wide_vibrato_is_one_tone_and_a_run_is_many() {
    let wide = sing(&[
        (0.4, Some(6000.), 0.),
        (1.5, Some(6000.), 150.),
        (0.5, Some(6400.), 0.),
    ]);
    assert_tones(
        &found(&wide).notes,
        &[(0.0, 6000.), (0.4, 6000.), (1.9, 6400.)],
        25.0,
    );
    // A chromatic run, eight tones in a second.
    let run: Vec<_> = (0..8)
        .map(|i| (0.125, Some(6000. + 100. * f64::from(i)), 0.))
        .collect();
    let tones: Vec<_> = (0..8u8)
        .map(f64::from)
        .map(|i| (0.125 * i, 6000. + 100. * i))
        .collect();
    assert_tones(&found(&sing(&run)).notes, &tones, 12.0);
}

#[test]
fn noise_and_silence_have_no_notes() {
    let mut seed = 9u32;
    let noise: Vec<f32> = (0..96_000)
        .map(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed as i32 as f32 / i32::MAX as f32
        })
        .collect();
    assert_eq!(&*found(&noise).notes, []);
    assert_eq!(&*found(&vec![0.0; 96_000]).notes, []);
    assert_eq!(&*found(&[]).notes, []);
    assert!(pitch(&[0.0], |_| true).is_none());
    let mut calls = 0;
    let stop = |_| {
        calls += 1;
        calls < 5
    };
    assert!(pitch(&noise, stop).is_none());
}

#[test]
fn a_voice_on_one_side_or_out_of_phase_is_heard() {
    let x = sing(&[(0.8, Some(6000.), 0.)]);
    for sides in [[1.0, 0.0], [1.0, -1.25]] {
        let mut y = x.clone();
        for frame in y.as_chunks_mut::<2>().0 {
            *frame = [frame[0] * sides[0], frame[1] * sides[1]];
        }
        assert_tones(&found(&y).notes, &[(0.0, 6000.)], 5.0);
    }
}

fn song() -> (Vec<f32>, Pitch) {
    let x = sing(&[
        (0.2, None, 0.),
        (0.6, Some(5700.), 0.),
        (0.8, Some(6010.), 45.),
        (0.5, Some(5900.), 0.),
        (0.3, None, 0.),
        (0.5, Some(5500.), 0.),
    ]);
    let pitch = found(&x);
    assert_eq!(pitch.notes.len(), 4, "{:?}", pitch.notes);
    (x, pitch)
}

fn of(note: &Sung) -> Tune {
    Tune::new(note.from, note.to)
}

fn power(x: &[f32]) -> f64 {
    x.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / x.len() as f64
}

#[test]
fn nothing_to_change_changes_nothing() {
    let (x, pitch) = song();
    let same: Vec<_> = pitch.notes.iter().map(of).collect();
    assert_eq!(&*tune(&x, &pitch.curve, &same, |_| true).unwrap(), &*x);
    assert_eq!(&*tune(&x, &pitch.curve, &[], |_| true).unwrap(), &*x);
}

#[test]
fn a_note_moves_to_another_pitch_and_the_others_stay() {
    let (x, pitch) = song();
    for shift in [-1200., -500., -90., -13., 25., 100., 700., 1200.] {
        let notes = &pitch.notes;
        let change = Tune {
            shift,
            ..of(&notes[1])
        };
        let y = tune(&x, &pitch.curve, &[change], |_| true).unwrap();
        assert_eq!(y.len(), x.len());
        let after = found(&y).notes;
        assert_eq!(after.len(), 4, "{shift}: {after:?}");
        for (i, (old, new)) in notes.iter().zip(after.iter()).enumerate() {
            let aim = old.cents + if i == 1 { shift } else { 0.0 };
            let off = new.cents - aim;
            assert!(off.abs() < 5.0, "note {i} at {shift}: {off} cents off");
            assert!(new.from.abs_diff(old.from) <= 2400, "{shift}: {after:?}");
        }
        let start = notes[1].from as usize * 2;
        let end = notes[1].to as usize * 2;
        assert!(x[..start] == y[..start], "{shift}");
        assert!(x[end..] == y[end..], "{shift}");
        let part = notes[1].from as usize * 2..notes[1].to as usize * 2;
        let db = 10.0 * (power(&y[part.clone()]) / power(&x[part])).log10();
        assert!(db.abs() < 1.5, "{shift}: {db} dB");
    }
}

/// How strong 400 Hz around this are, in dB.
fn band(x: &[f32], middle: f64) -> f64 {
    const SIZE: usize = 4096;
    let mut sum = 0.0;
    for bin in -17..=17 {
        let f = middle + f64::from(bin) * RATE / SIZE as f64;
        for part in x.as_chunks::<2>().0.as_chunks::<SIZE>().0 {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, frame) in part.iter().enumerate() {
                let window = 0.5 - 0.5 * (TAU * i as f64 / SIZE as f64).cos();
                let (sin, cos) = (TAU * f * i as f64 / RATE).sin_cos();
                re += f64::from(frame[0]) * window * cos;
                im += f64::from(frame[0]) * window * sin;
            }
            sum += re * re + im * im;
        }
    }
    10.0 * (sum + 1e-20).log10()
}

#[test]
fn the_colour_of_the_voice_stays_or_moves_as_told() {
    let x = sing(&[(1.5, Some(5000.), 20.)]);
    let pitch = found(&x);
    let note = pitch.notes[0];
    let colour = |x: &[f32]| {
        let inner = &x[2 * 9600..x.len() - 2 * 9600];
        // The valley between the second and the third resonance.
        let valley = band(inner, 1900.0);
        (band(inner, 700.0) - valley, band(inner, 2600.0) - valley)
    };
    let before = colour(&x);
    let shifted = Tune {
        shift: 500.0,
        ..of(&note)
    };
    let after = colour(&tune(&x, &pitch.curve, &[shifted], |_| true).unwrap());
    assert!((before.0 - after.0).abs() < 4.0, "{before:?} {after:?}");
    assert!((before.1 - after.1).abs() < 4.0, "{before:?} {after:?}");
    // 2600 Hz comes down to about 1900 Hz, and the pitch stays.
    let darker = Tune {
        formant: -540.0,
        ..of(&note)
    };
    let y = tune(&x, &pitch.curve, &[darker], |_| true).unwrap();
    let after = colour(&y);
    assert!(after.1 < before.1 - 8.0, "{before:?} {after:?}");
    assert!((found(&y).notes[0].cents - note.cents).abs() < 5.0);
}

#[test]
fn vibrato_and_drift_change_the_curve() {
    let x = sing(&[(1.6, Some(6000.), 60.)]);
    let pitch = found(&x);
    let note = pitch.notes[0];
    let spread = |pitch: &Pitch| {
        let inner = &pitch.curve[40..pitch.curve.len() - 40];
        let range = |f: fn(f32, f32) -> f32| inner.iter().copied().reduce(f).unwrap();
        range(f32::max) - range(f32::min)
    };
    let old = spread(&pitch);
    assert!((100.0..130.0).contains(&old), "{old}");
    for (vibrato, least, most) in [(0.0, 0.0, 14.0), (0.5, 45.0, 70.0), (2.0, 200.0, 260.0)] {
        let change = Tune {
            vibrato,
            ..of(&note)
        };
        let y = tune(&x, &pitch.curve, &[change], |_| true).unwrap();
        let new = spread(&found(&y));
        assert!((least..=most).contains(&new), "{vibrato}: {new} cents");
    }
    let change = Tune {
        vibrato: 0.0,
        drift_in: -200.0,
        drift_out: 100.0,
        ..of(&note)
    };
    let y = tune(&x, &pitch.curve, &[change], |_| true).unwrap();
    let curve = found(&y).curve;
    let last = curve.len() - 12;
    assert!((5780.0..5840.0).contains(&curve[6]), "{}", curve[6]);
    assert!((6060.0..6110.0).contains(&curve[last]), "{}", curve[last]);
    assert!((curve[curve.len() / 2] - 6000.0).abs() < 15.0);
}

#[test]
fn the_level_of_one_note_changes() {
    let (x, pitch) = song();
    let change = Tune {
        gain: -12.0,
        ..of(&pitch.notes[3])
    };
    let y = tune(&x, &pitch.curve, &[change], |_| true).unwrap();
    let at = pitch.notes[3].from as usize;
    assert_eq!(x[..2 * at], y[..2 * at]);
    let part = 2 * (at + 2400)..2 * (at + 9600);
    let db = 10.0 * (power(&y[part.clone()]) / power(&x[part])).log10();
    assert!((db + 12.0).abs() < 0.01, "{db} dB");
}

#[test]
fn wrong_arguments_and_cancellation_give_nothing() {
    let (x, pitch) = song();
    let notes = &pitch.notes;
    let run = |tunes: &[Tune]| tune(&x, &pitch.curve, tunes, |_| true).is_none();
    let fine = Tune {
        shift: 100.0,
        ..of(&notes[1])
    };
    assert!(!run(&[fine]));
    assert!(run(&[fine, of(&notes[0])]));
    assert!(run(&[Tune {
        shift: 2401.0,
        ..fine
    }]));
    assert!(run(&[Tune {
        shift: f32::NAN,
        ..fine
    }]));
    assert!(run(&[Tune {
        vibrato: -0.1,
        ..fine
    }]));
    assert!(run(&[Tune {
        to: x.len() as u64,
        ..fine
    }]));
    assert!(tune(&x, &pitch.curve[1..], &[fine], |_| true).is_none());
    for most in [0, 1, 3] {
        let mut calls = 0;
        let stop = |_| {
            calls += 1;
            calls <= most
        };
        assert!(tune(&x, &pitch.curve, &[fine], stop).is_none());
    }
}

fn largest_step(samples: &[f32]) -> f32 {
    samples
        .windows(3)
        .map(|w| (w[2] - w[0]).abs())
        .fold(0., f32::max)
}

#[test]
fn touching_gains_have_no_swell_at_the_cut() {
    let x = sing(&[(1., Some(5535.), 0.)]);
    let curve = found(&x).curve;
    let quiet = Tune {
        gain: -20.,
        ..Tune::new(0, 48000)
    };
    let whole = tune(&x, &curve, &[quiet], |_| true).unwrap();
    // A cut within the fade must not restart or shorten it.
    for cut in [1, 120, 47950] {
        let split = tune(
            &x,
            &curve,
            &[Tune { to: cut, ..quiet }, Tune { from: cut, ..quiet }],
            |_| true,
        )
        .unwrap();
        assert!(split == whole, "cut at {cut}");
    }
    let cut = 24017;
    for gain in [-20., -14., 0.] {
        let y = tune(
            &x,
            &curve,
            &[
                Tune { to: cut, ..quiet },
                Tune {
                    from: cut,
                    gain,
                    ..quiet
                },
            ],
            |_| true,
        )
        .unwrap();
        let edge = cut as usize;
        let near = 2 * (edge - HOP)..2 * (edge + HOP);
        assert!(largest_step(&y[near.clone()]) <= largest_step(&x[near]) * 1.1);
        for i in [edge - HOP, edge - HOP / 2, edge] {
            let w = 2 * i..2 * (i + HOP);
            let db = 10. * (power(&y[w.clone()]) / power(&x[w])).log10();
            assert!(
                (-20.01..=f64::from(gain) + 0.01).contains(&db),
                "{gain}, {i}: {db} dB"
            );
        }
        if gain == -20. {
            assert!(whole == y);
        }
        if gain == 0. {
            assert!(y[2 * edge..] == x[2 * edge..]);
        }
    }
}

#[test]
fn touching_pitch_edits_leave_dry_samples_in_place() {
    let x = sing(&[(1., Some(5535.), 0.)]);
    let curve = found(&x).curve;
    let edge = 24017;
    let left = Tune::new(0, edge as u64);
    let right = Tune::new(edge as u64, 48000);
    for pair in [
        [
            Tune {
                shift: 175.,
                ..left
            },
            right,
        ],
        [
            left,
            Tune {
                shift: -180.,
                ..right
            },
        ],
        [
            Tune {
                drift_out: 150.,
                ..left
            },
            right,
        ],
        [
            left,
            Tune {
                drift_in: -200.,
                ..right
            },
        ],
        [
            Tune {
                drift_in: -200.,
                ..left
            },
            Tune {
                drift_out: 150.,
                ..right
            },
        ],
        [
            Tune {
                shift: 120.,
                ..left
            },
            Tune {
                shift: -100.,
                ..right
            },
        ],
    ] {
        let y = tune(&x, &curve, &pair, |_| true).unwrap();
        let near = 2 * (edge - 4 * HOP)..2 * (edge + 4 * HOP);
        let ratio = largest_step(&y[near.clone()]) / largest_step(&x[near]);
        let measured = found(&y).curve;
        let border = edge / HOP;
        let jump = measured[border - 5..=border + 5]
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0., f32::max);
        assert!(
            jump < 85.
                && measured[border - 5..=border + 5]
                    .iter()
                    .all(|v| v.is_finite()),
            "{pair:?}, pitch step {jump}"
        );
        assert!(ratio < 1.4, "{pair:?}, step ratio {ratio}");
        for i in (edge - 4 * HOP..=edge + 3 * HOP).step_by(HOP / 2) {
            let w = 2 * i..2 * (i + HOP);
            let db = 10. * (power(&y[w.clone()]) / power(&x[w])).log10();
            assert!(db.abs() < 2.5, "{pair:?}, {i}: {db} dB");
        }
        if pair[0] == left {
            assert!(x[..2 * edge] == y[..2 * edge]);
        }
        if pair[1] == right {
            assert!(x[2 * edge..] == y[2 * edge..]);
        }
    }
}
