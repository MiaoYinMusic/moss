//! Parts that a reverb is for: many singers, many bows, a guitar alone, and hands on skins.

use super::*;

/// The chords of the song for four voices, from the lowest.
const SATB: [[i32; 4]; 4] = [
    [45, 57, 60, 64],
    [41, 57, 60, 65],
    [48, 55, 64, 67],
    [43, 55, 62, 67],
];

fn mix(to: &mut Sound, part: &Sound, pan: f64) {
    let sides = [1. - pan.max(0.), 1. + pan.min(0.)];
    for (to, from) in to.iter_mut().zip(part) {
        for ((to, from), side) in to.iter_mut().zip(from).zip(sides) {
            *to += from * side;
        }
    }
}

/// Four voices with two singers each, who are never quite together.
pub fn choir() -> Sound {
    let mut to = silence();
    for voice in 0..4 {
        for singer in 0..2 {
            let apart = f64::from(singer) - 0.5;
            let mut part = silence();
            for (i, chord) in SATB.into_iter().enumerate() {
                let mouths = if voice < 2 { LOW_VOICE } else { HIGH_VOICE };
                let vowel = [0, 3, 0, 4][i];
                let late = 0.03 + 0.05 * apart + 0.01 * voice as f64;
                let key = f64::from(chord[voice]) + 0.14 * apart;
                let mouth = mouths[vowel].map(|hz| hz * (1. + 0.05 * apart));
                syllable(&mut part, 2. * i as f64 + late, 1.8, key, mouth, 0.6, false);
            }
            mix(&mut to, &part, 0.9 * apart + 0.2 * (voice as f64 - 1.5));
        }
    }
    even(to)
}

/// Each note has five bows, each a little out of tune in its own way.
pub fn strings() -> Sound {
    let mut to = silence();
    let melody = [76, 72, 79, 74];
    for (i, chord) in SATB.into_iter().enumerate() {
        for (n, key) in chord.into_iter().chain([melody[i]]).enumerate() {
            for bow in 0..5 {
                let apart = f64::from(bow) / 2. - 1.;
                let mut saw = Oscillator(0.37 * f64::from(bow) + 0.11 * n as f64);
                let mut body = [Filter::new(2600., 0.7), Filter::new(480., 1.5)];
                let pitch = hz(key) * f64::exp2(7. * apart / 1200.);
                let pan = 0.35 * apart + 0.3 * (n as f64 - 2.) / 2.;
                add(&mut to, 2. * i as f64, 1.15, pan, |t| {
                    let trembles = 1. + 0.003 * (TAU * (5. + 0.3 * apart) * t).sin();
                    let x = body[0].tick(saw.saw(pitch * trembles))[0];
                    let x = x + 0.5 * body[1].tick(x)[1];
                    x * (t / 0.14).min(1.) * ((1.15 - t) / 0.22).min(1.)
                });
            }
        }
    }
    even(to)
}

/// A phrase with gaps, bent and distorted.
pub fn lead_guitar() -> Sound {
    let mut to = silence();
    for (beat, beats, key) in [
        (0., 0.9, 69.),
        (1., 0.45, 72.),
        (1.5, 1.9, 74.),
        (4., 0.45, 76.),
        (4.5, 0.45, 74.),
        (5., 1.6, 72.),
    ] {
        let mut saw = Oscillator(0.3);
        let mut speaker = [Filter::new(3800., 0.8), Filter::new(140., 0.7)];
        let seconds = beats * BEAT;
        add(&mut to, beat, seconds, 0., |t| {
            let bends = -1.5 * (-t / 0.05).exp();
            let trembles = 0.25 * ((t - 0.25) / 0.2).clamp(0., 1.) * (TAU * 5.8 * t).sin();
            let pitch = 440. * ((key - 69. + bends + trembles) / 12.).exp2();
            let x = (3. * saw.saw(pitch) * (-t / 0.9).exp()).tanh();
            let x = speaker[0].tick(x)[0];
            speaker[1].tick(x)[2] * (t / 0.003).min(1.)
        });
    }
    even(to)
}

/// Two congas, a shaker and claves.
pub fn percussion() -> Sound {
    let mut to = silence();
    for (beat, hz, loud) in [
        (0., 196., 1.),
        (0.75, 262., 0.6),
        (1.5, 262., 0.9),
        (2., 196., 0.7),
        (3., 262., 0.8),
        (3.5, 262., 0.6),
    ] {
        for bar in [0., 4.] {
            let (skin, mut noise) = (drum(1.3 * hz, hz, 0.006, 0.11), Noise(61));
            let mut hand = Filter::new(1800., 1.2);
            add(&mut to, bar + beat, 0.5, (hz - 230.) / 90., |t| {
                let slap = hand.tick(noise.next())[1] * (-t / 0.006).exp();
                loud * (skin(t) + 0.8 * slap)
            });
        }
    }
    for i in 0..16 {
        let (mut noise, mut high) = (Noise(200 + i), Filter::new(6000., 0.9));
        let loud = if i % 2 == 0 { 0.25 } else { 0.15 };
        add(&mut to, f64::from(i) * 0.5, 0.12, -0.5, |t| {
            loud * high.tick(noise.next())[1] * (PI * t / 0.12).sin()
        });
    }
    for beat in [0., 1.5, 3., 5., 6.] {
        let wood = drum(2500., 2480., 0.01, 0.025);
        add(&mut to, beat, 0.2, 0.5, |t| 0.5 * wood(t));
    }
    even(to)
}
