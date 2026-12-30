//! What a file says about itself when it comes into a Sampler: its pitch and where it begins.

use moss_project_model::{FileHash, SAMPLE_RATE, Zone};
use moss_time_stretch::{steady_pitch, transients};

/// In seconds. A longer file is no sample of one sound.
const LONGEST: f64 = 30.;

/// All of the file, on the key and with the cents that play it in tune. Its silence in front
/// goes if there is one hit. Its end stays, because a bar can end with a rest.
pub(super) fn zone(file: FileHash, samples: &[f32], mut progress: impl FnMut(f32) -> bool) -> Zone {
    let frames = samples.len() / 2;
    let mut zone = Zone::new(file, frames as u64);
    if frames as f64 > LONGEST * SAMPLE_RATE {
        return zone;
    }
    if let Some(cents) = steady_pitch(samples, |p| progress(0.7 * p)) {
        tune(&mut zone, cents);
    }
    let hits = transients(samples, |p| progress(0.7 + 0.3 * p));
    if hits.is_some_and(|hits| hits.len() == 1) {
        zone.start = start(samples);
    }
    zone
}

/// The nearest key plays it, exactly on that pitch. Key 60 is 6000 cents.
pub(super) fn tune(zone: &mut Zone, cents: f64) {
    let root = (cents * 0.01).round();
    zone.root = root as u8;
    zone.cents = root * 100. - cents;
}

/// 2 ms before one can hear something, in frames.
fn start(samples: &[f32]) -> u64 {
    let peak = samples.iter().fold(0f32, |most, x| most.max(x.abs()));
    // 50 dB under it.
    let least = peak * 0.00316;
    let first = samples.iter().position(|x| x.abs() > least).unwrap_or(0);
    (first / 2).saturating_sub(96) as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    fn look(seconds: f64, f: impl Fn(f64) -> f64) -> Zone {
        let frames = (seconds * SAMPLE_RATE) as usize;
        let samples: Vec<_> = (0..frames)
            .flat_map(|i| [f(i as f64 / SAMPLE_RATE) as f32; 2])
            .collect();
        zone(FileHash([1; 32]), &samples, |_| true)
    }

    fn is_untouched(zone: Zone) -> bool {
        zone == Zone::new(zone.file, zone.end)
    }

    /// From -1 to 1, the same for the same place.
    fn noise(t: f64) -> f64 {
        let mut x = (t * SAMPLE_RATE).round() as u32;
        x = (x ^ (x >> 16)).wrapping_mul(0x45d9_f3b5);
        x = (x ^ (x >> 16)).wrapping_mul(0x45d9_f3b5);
        f64::from((x ^ (x >> 16)) as i32) / 2147483648.
    }

    /// Overtones like those of a string that is plucked.
    fn string(hz: f64, t: f64) -> f64 {
        let part = |n: f64| (TAU * hz * n * t).sin() / n * (-t * n).exp();
        0.4 * (1..=8).map(|n| part(f64::from(n))).sum::<f64>()
    }

    #[test]
    fn a_sample_with_a_pitch_is_in_tune_on_its_key() {
        let mut wrong = Vec::new();
        for i in 0..20 {
            // From 30 Hz to 1 kHz, beside the keys.
            let hz = 30. * (1000f64 / 30.).powf(f64::from(i) / 19.);
            let key = 69. + 12. * (hz / 440.).log2();
            for is_sine in [true, false] {
                let zone = look(2., |t| match is_sine {
                    true => 0.6 * (TAU * hz * t).sin() * (-2. * t).exp(),
                    false => string(hz, t),
                });
                let heard = f64::from(zone.root) - zone.cents * 0.01;
                if zone.root != key.round() as u8 || (heard - key).abs() > 0.05 {
                    wrong.push(format!("{hz:.1} Hz: {key:.2}, found {heard:.2}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn drums_and_melodies_keep_their_keys() {
        let burst = |t: f64, fall: f64| noise(t) * (-t * fall).exp();
        // A drum falls over a wide range before it stays.
        let sweep = |low: f64, high: f64, fall: f64, t: f64| {
            (TAU * (low * t + (high - low) / fall * (1. - (-t * fall).exp()))).sin()
        };
        let drums: [(&str, &dyn Fn(f64) -> f64); 10] = [
            ("snare", &|t| {
                0.5 * burst(t, 18.) + 0.4 * sweep(180., 330., 40., t) * (-t * 30.).exp()
            }),
            ("closed hi-hat", &|t| 0.5 * burst(t, 70.)),
            ("open hi-hat", &|t| 0.5 * burst(t, 9.)),
            ("clap", &|t| {
                // Several hands after each other, and never the same noise.
                let since = if t < 0.033 { t % 0.011 } else { t - 0.022 };
                0.6 * noise(t) * (-since * 60.).exp()
            }),
            ("short kick", &|t| {
                0.9 * sweep(45., 400., 25., t) * (-t * 25.).exp()
            }),
            ("hard kick", &|t| {
                0.9 * sweep(50., 900., 18., t) * (-t * 20.).exp()
            }),
            ("shaker", &|t| {
                0.4 * noise(t) * (t * 40.).min(1.) * (-t * 20.).exp()
            }),
            ("crash", &|t| 0.5 * burst(t, 2.)),
            ("rim", &|t| 0.7 * burst(t, 150.) + 0.4 * burst(t + 1., 90.)),
            ("falling tom", &|t| {
                0.8 * sweep(70., 240., 6., t) * (-t * 7.).exp()
            }),
        ];
        for (name, drum) in drums {
            let zone = look(0.8, drum);
            assert_eq!((zone.root, zone.cents, zone.end), (60, 0., 38400), "{name}");
        }
        for steps in [
            [0, 2, 4, 5],
            [0, 7, 12, 7],
            [0, 1, 0, 1],
            [0, 4, 7, 11],
            [0, 5, 3, 8],
        ] {
            let zone = look(2., |t| {
                let step = steps[(t * 2.) as usize % 4];
                string(220. * (f64::from(step) / 12.).exp2(), t % 0.5)
            });
            assert_eq!((zone.root, zone.cents), (60, 0.), "{steps:?}");
        }
    }

    /// A bar of drums at so many beats in a minute, without a hit on some sixteenths.
    fn bar(bpm: f64, hits: &[usize]) -> Zone {
        let sixteenth = 15. / bpm;
        look(16. * sixteenth, |t| {
            let step = (t / sixteenth) as usize;
            let last = hits.iter().rev().find(|hit| **hit <= step);
            let Some(last) = last else { return 0. };
            let since = t - *last as f64 * sixteenth;
            0.6 * noise(t) * (-since * 40.).exp()
        })
    }

    #[test]
    fn a_bar_stays_as_long_as_it_is() {
        // Also if it begins or ends with a rest.
        for hits in [&[0, 4, 8, 12][..], &[0, 3, 6, 8], &[4, 8, 10]] {
            assert!(is_untouched(bar(120., hits)), "{hits:?}");
        }
    }

    #[test]
    fn silence_in_front_of_one_hit_goes() {
        let zone = look(1., |t| match t - 0.25 {
            since if since >= 0. => 0.8 * noise(t) * (-since * 30.).exp(),
            _ => 1e-4 * noise(t),
        });
        assert!((11900..=11930).contains(&zone.start), "{}", zone.start);
        assert_eq!(zone.end, 48000);
        // A tone that comes slowly begins where it began.
        let zone = look(2., |t| (t * 0.5).min(0.5) * (TAU * 220. * t).sin());
        assert_eq!((zone.start, zone.root), (0, 57));
    }

    #[test]
    fn a_long_file_and_silence_stay_as_they_are() {
        assert!(is_untouched(look(31., |t| 0.5 * (TAU * 110. * t).sin())));
        assert!(is_untouched(look(1., |_| 0.)));
        assert!(is_untouched(look(0.001, |t| t)));
    }
}
