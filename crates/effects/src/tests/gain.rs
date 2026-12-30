//! Check what a Gain does with the sides, the lows and an offset.

use super::*;

fn play(knobs: &[(u16, f64)], l: &[f32], r: &[f32]) -> [Vec<f32>; 2] {
    let (mut p, _) = create(Effect::Gain, RATE, knobs);
    let (mut l, mut r) = (l.to_vec(), r.to_vec());
    process(&mut *p, &TRANSPORT, &mut l, &mut r);
    [l, r]
}

#[test]
fn a_gain_chooses_channels_and_levels_of_middle_and_sides() {
    let (l, r) = (0.5, -0.25);
    let (mid, side) = (0.125, 0.375);
    let half = db(-6.) as f32;
    for (knobs, wanted) in [
        (&[(7, 1.)][..], [l, l]),
        (&[(7, 2.)], [r, r]),
        (&[(7, 1.), (3, 1.)], [l, l]),
        (&[(7, 2.), (5, 1.)], [r, -r]),
        (&[(7, 1.), (1, 100.)], [0., l]),
        (&[(8, -96.)], [side, -side]),
        (&[(9, -96.)], [mid, mid]),
        (&[(8, -6.)], [half * mid + side, half * mid - side]),
        (&[(9, -6.)], [mid + half * side, mid - half * side]),
        (&[(9, -6.), (6, 1.)], [mid - half * side, mid + half * side]),
    ] {
        let [found_l, found_r] = play(knobs, &[l], &[r]);
        for (found, wanted) in [found_l[0], found_r[0]].into_iter().zip(wanted) {
            assert!((found - wanted).abs() < 1e-7, "{knobs:?}: {found} {wanted}");
        }
    }
}

#[test]
fn bass_mono_takes_the_lows_from_the_sides_only() {
    let n = 48000;
    for (hz, wanted) in [(120., -3.), (60., -7.), (30., -12.3), (4000., 0.)] {
        let x: Vec<f32> = (0..n)
            .map(|i| (0.5 * (TAU * hz * i as f64 / RATE).sin()) as f32)
            .collect();
        let minus: Vec<f32> = x.iter().map(|v| -v).collect();
        let [l, r] = play(&[(10, 120.)], &x, &minus);
        let level = |x: &[f32]| {
            x[n / 2..]
                .iter()
                .map(|v| f64::from(*v).powi(2))
                .sum::<f64>()
        };
        let found = 10. * (level(&l) / level(&x)).log10();
        assert!((found - wanted).abs() < 0.2, "{hz} Hz: {found}");
        assert!(l.iter().zip(&r).all(|(l, r)| *l == -r));
        // What is only in the middle does not change, and the sum of both sides neither.
        let [l, r] = play(&[(10, 120.)], &x, &x);
        assert!(l == x && r == x);
        let quiet = vec![0.; n];
        let [l, r] = play(&[(10, 120.)], &x, &quiet);
        let sum = l.iter().zip(&r).map(|(l, r)| l + r);
        assert!(sum.zip(&x).all(|(sum, x)| (sum - x).abs() < 1e-7));
    }
}

/// The filter is another way through the device, so everything else must stay as it was.
#[test]
fn filters_keep_every_other_knob_true() {
    let l = noise(4096);
    let mut r = l.clone();
    r.reverse();
    let mut bass = 0.;
    let step = pole(120., RATE);
    let (mono_l, mono_r): (Vec<_>, Vec<_>) = l
        .iter()
        .zip(&r)
        .map(|(&l, &r)| {
            let (l, r) = (f64::from(l), f64::from(r));
            bass += step * ((l - r) * 0.5 - bass);
            ((l - bass) as f32, (r + bass) as f32)
        })
        .unzip();
    for bits in 0..64 {
        let mut knobs: Vec<(u16, f64)> =
            (0..4).map(|i| (3 + i, f64::from(bits >> i & 1))).collect();
        let channel = f64::from(bits >> 4 & 3).min(2.);
        knobs.extend([(7, channel), (1, 30.), (2, 150.), (9, 4.)]);
        let (a, b) = if channel == 0. {
            (&mono_l, &mono_r)
        } else {
            (&l, &r)
        };
        let plain = play(&knobs, a, b);
        knobs.push((10, 120.));
        let filtered = play(&knobs, &l, &r);
        for (a, b) in plain.iter().flatten().zip(filtered.iter().flatten()) {
            assert!((a - b).abs() < 2e-5, "{knobs:?}: {a} {b}");
        }
    }
}

#[test]
fn bass_mono_near_zero_leaves_no_offset_in_silence() {
    let mut device = crate::gain::Gain::default();
    let mut values: Vec<_> = Effect::Gain
        .parameters()
        .iter()
        .map(|p| p.default)
        .collect();
    let mut settings = Settings {
        rate: RATE,
        bpm: 120.,
        glide: 0,
    };
    values[10] = 120.;
    device.configure(&values, settings);
    let second = RATE as usize;
    // End near the zero crossing of the separate 5 Hz offset filter.
    let note = |i| [(TAU * 31.5 * i as f64 / RATE + 1.415).sin(), 0.];
    for i in 0..second / 2 {
        device.tick(note(i));
    }
    values[10] = 0.0001;
    settings.glide = 960;
    device.configure(&values, settings);
    for i in second / 2..second {
        device.tick(note(i));
    }
    assert!(!device.at_rest());
    for _ in 0..2 * second {
        device.tick([0.; 2]);
    }
    assert_eq!(device.tick([0.; 2]), [0.; 2]);
    assert!(device.at_rest());
}

#[test]
fn a_dc_filter_takes_an_offset_away_and_comes_without_a_click() {
    let (mut p, c) = create(Effect::Gain, RATE, &[]);
    let x: Vec<f32> = (0..96000)
        .map(|i| 0.1 + (0.3 * (TAU * 1000. * f64::from(i) / RATE).sin()) as f32)
        .collect();
    let mean = |x: &[f32]| x.iter().sum::<f32>() / x.len() as f32;
    let before = render(&mut *p, &x[..48000]).0;
    assert_eq!(before, x[..48000]);
    c.set(11, 1.);
    let after = render(&mut *p, &x[48000..]).0;
    assert!(mean(&after[..48]) > 0.09);
    assert!(mean(&after[9600..]).abs() < 3e-3);
    assert!(mean(&after[24000..]).abs() < 1e-4);
    let mut prev = before[47999];
    for v in after {
        assert!((v - prev).abs() < 0.3 * (TAU / 48.) as f32 + 0.001);
        prev = v;
    }
    // Switched off, the bits are those of the input again.
    c.set(11, 0.);
    c.set(10, 0.);
    let y = render(&mut *p, &x[..4800]).0;
    assert_eq!(y[960..], x[960..4800]);
}

#[test]
fn a_window_sees_both_sides_of_a_gain() {
    let (mut p, c) = create(Effect::Gain, RATE, &[]);
    let (mut l, mut r) = ([0f32; 256], [0f32; 256]);
    assert_eq!(c.recent_pair(&mut l, &mut r), 0);
    let mut x = noise(512);
    let mut y: Vec<f32> = x.iter().rev().map(|v| v * 0.5).collect();
    let wanted = (x[256..].to_vec(), y[256..].to_vec());
    process(&mut *p, &TRANSPORT, &mut x, &mut y);
    assert_eq!(c.recent_pair(&mut l, &mut r), 256);
    let far = |a: &[f32], b: &[f32]| a.iter().zip(b).any(|(a, b)| (a - b).abs() > 1e-6);
    assert!(!far(&l, &wanted.0) && !far(&r, &wanted.1));
    let (mut p, c) = create(Effect::Eq, RATE, &[]);
    c.recent_pair(&mut l, &mut r);
    process(&mut *p, &TRANSPORT, &mut x, &mut y);
    assert_eq!(c.recent_pair(&mut l, &mut r), 0);
}
