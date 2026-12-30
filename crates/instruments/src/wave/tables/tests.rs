//! Check the frames of the wave tables, and that they are the same on every system.

use super::*;

#[test]
fn a_cycle_goes_around_at_both_ends() {
    let table = build(0).unwrap();
    for level in 0..LEVELS {
        for frame in [0, FRAMES - 1] {
            let cycle = table.cycle(level, frame);
            let n = size(level);
            assert_eq!(cycle.len(), n + 3);
            assert_eq!(cycle[0], cycle[n], "{level}");
            assert_eq!(cycle[1..3], cycle[n + 1..], "{level}");
        }
    }
}

#[test]
fn a_table_is_built_once_and_an_unknown_one_never() {
    assert!(ready(NAMES.len()).is_none() && build(NAMES.len()).is_none());
    let table = build(NAMES.len() - 1).unwrap();
    assert!(std::ptr::eq(ready(NAMES.len() - 1).unwrap(), table));
}

#[test]
fn a_table_is_made_of_its_harmonics() {
    // From a sine to a saw.
    let table = Table::new(|position| {
        std::array::from_fn(|k| match k {
            0 => [0.; 2],
            1 => [0., 1.],
            _ => [0., position / k as f64],
        })
    });
    let harmonic = |level, frame, k: usize| {
        let cycle = &table.cycle(level, frame)[1..=size(level)];
        let mut wave: Vec<_> = cycle.iter().map(|x| [f64::from(*x), 0.]).collect();
        transform(&mut wave, -1.);
        -2. * wave[k][1] / size(level) as f64
    };
    for level in 0..LEVELS {
        let (first, top) = (harmonic(level, 63, 1), harmonics(level));
        let is_near = |k: usize, wanted: f64| {
            let there = harmonic(level, 63, k) / first;
            assert!((there - wanted).abs() < 1e-6, "{level} {k}: {there}");
        };
        is_near(top, 1. / top as f64);
        is_near(top + 1, 0.);
        assert!((harmonic(level, 0, 1) - 0.5f64.sqrt()).abs() < 1e-6);
        assert!((table.steep(level, 0) - 0.5f32.sqrt()).abs() < 1e-3);
    }
    let cycle = &table.cycle(0, 63)[1..=size(0)];
    let power: f32 = cycle.iter().map(|x| x * x).sum();
    assert!(((power / size(0) as f32).sqrt() - 0.5).abs() < 1e-3);
}

/// The loudness of a frame, and its constant part.
fn measured(cycle: &[f32]) -> (f64, f64) {
    let cycle = &cycle[1..cycle.len() - 2];
    let sum = |f: fn(f64) -> f64| cycle.iter().map(|x| f(f64::from(*x))).sum::<f64>();
    let n = cycle.len() as f64;
    ((sum(|x| x * x) / n).sqrt(), sum(|x| x) / n)
}

// The recipes use only what is exact in IEEE 754, and the sine and the powers of the kit.
#[test]
fn tables_are_the_same_everywhere() {
    let wrong: Vec<_> = (0..NAMES.len())
        .map(|number| {
            let table = build(number).unwrap();
            let numbers = table.samples.iter().chain(table.steep.iter().flatten());
            numbers.fold(0xcbf29ce484222325_u64, |hash, x| {
                (hash ^ u64::from(x.to_bits())).wrapping_mul(0x100000001b3)
            })
        })
        .enumerate()
        .filter(|(number, hash)| HASHES[*number] != *hash)
        .map(|(number, hash)| format!("{} {hash:#018x}", NAMES[number]))
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const HASHES: [u64; NAMES.len()] = [
    0x02a33958b2f3be38, // Basic Shapes
    0x2f673f6f65fdbd67, // Pulse Width
    0x53a87f8669908672, // Soft Saw
    0xda449e269016298c, // Hollow
    0xa97834e0d6292dce, // Octave Saw
    0xe7e51b48f23e0a03, // Fifth Saw
    0x9204eb964302336a, // Round Pulse
    0x6fe486aa7ee6e9f1, // Double Pulse
    0x37e8d0529eacdb57, // Warm Clip
    0x557cb86b2a19807a, // Sync Saw
    0xfe376b7912bf9521, // Sync Square
    0x7f3d07eb08c975c4, // Sync Sine
    0xff52ea0cb80f30cd, // Sync Pulse
    0xbeb19e593acb2813, // FM 1:1
    0x5ae44b24a14763f8, // FM 1:2
    0xa5dd7acf6221b426, // FM 1:3
    0xdf5ab8829924f33f, // FM 1:4
    0xb1089a7561b789bb, // FM 2:1
    0x7efcc6f88867f240, // FM Feedback
    0x6f00392a0e7b8264, // Phase Saw
    0xb2c12eb91e550cee, // Phase Pulse
    0xfc052dcd3a2fd790, // Phase Peak
    0x66a613124db418dc, // Vowels
    0xe085faba6ac9fb41, // Choir
    0xb92aafea68649ebf, // Low Voice
    0xbc4ac81b34f22e35, // Mouth
    0x7820870389a20958, // Glass
    0xabe976f3c2832b4d, // Bell Groups
    0x55d37abd6d9d8f00, // Bars
    0x4c1952e65f8348b5, // Comb Rise
    0xcf30146fcf1d450a, // Stretched
    0xa88fbf1641ae22c7, // Gong
    0xa9f97d2ba131791e, // Bow
    0xfd8abf37cae66fe0, // Growl
    0xfdeb3d045c020c26, // Drawbars
    0x7dd3825ffb9578d3, // Odd and Even
    0x8d52014d7f1c07e1, // Moving Harmonic
    0xafa6262986163e1b, // Tilt
    0x007ae3aef1a97af2, // Folded Sine
    0xe34953d5a1ccb3e3, // Grain
];

#[test]
fn frames_are_equally_loud_and_have_no_constant_part() {
    for (number, name) in NAMES.iter().enumerate() {
        let table = build(number).unwrap();
        for frame in 0..FRAMES {
            for level in 0..LEVELS {
                let (_, constant) = measured(table.cycle(level, frame));
                assert!(constant.abs() < 1e-6, "{name} {frame} {level}: {constant}");
            }
            let (loud, _) = measured(table.cycle(0, frame));
            assert!((loud - 0.5).abs() < 1e-5, "{name} {frame}: {loud}");
            // The keys at the top of a piano have room for eight harmonics, and need a sound.
            let (high, _) = measured(table.cycle(6, frame));
            assert!(high > 0.1, "{name} {frame}: {high}");
        }
    }
}

#[test]
fn a_level_has_no_partial_above_its_own() {
    for (number, name) in NAMES.iter().enumerate() {
        let table = build(number).unwrap();
        for level in 0..LEVELS {
            for frame in [0, 21, 42, 63] {
                let n = size(level);
                let cycle = &table.cycle(level, frame)[1..=n];
                let mut wave: Vec<_> = cycle.iter().map(|x| [f64::from(*x), 0.]).collect();
                transform(&mut wave, -1.);
                for (k, [a, b]) in wave
                    .iter()
                    .enumerate()
                    .take(n / 2)
                    .skip(1 + harmonics(level))
                {
                    let loud = 2. * (a * a + b * b).sqrt() / n as f64;
                    assert!(loud < 1e-6, "{name} {frame} {level}, harmonic {k}: {loud}");
                }
            }
        }
    }
}

#[test]
fn neighbouring_frames_do_not_cancel() {
    for (number, name) in NAMES.iter().enumerate() {
        let table = build(number).unwrap();
        for frame in 0..FRAMES - 1 {
            let [a, b] = [frame, frame + 1].map(|frame| table.cycle(0, frame));
            let between: Vec<_> = a.iter().zip(b).map(|(a, b)| 0.5 * (a + b)).collect();
            let (loud, _) = measured(&between);
            // Not quieter than -3 dB against the two.
            assert!(loud > 0.5 * 0.5_f64.sqrt(), "{name} {frame}: {loud}");
        }
    }
}
