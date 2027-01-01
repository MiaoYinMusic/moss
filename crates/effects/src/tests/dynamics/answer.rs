//! The example of a window against the device that plays.

use super::{CHARACTERS, Compressor, Gate, HARD, Knobs, OPTO, RATE, TAU, TRANSPORT, near, process};
use crate::{Effect, Slice, answer, compressor_curve, create, db};

/// The filters of the detector, Listen and Delta.
const OFF: [u16; 4] = [12, 21, 23, 28];
const LOOKAHEAD: u16 = 26;

fn values(effect: Effect, knobs: Knobs<'_>) -> impl Fn(u16) -> f64 + '_ {
    move |id| {
        knobs
            .iter()
            .find(|knob| knob.0 == id)
            .map_or_else(|| effect.parameter(id).unwrap().default, |knob| knob.1)
    }
}

fn seconds(frame: usize) -> f64 {
    frame as f64 / RATE
}

#[test]
fn every_dynamics_example_matches_its_played_preset() {
    let frames = [0, 479, 480, 486, 527, 800, 2500, 4320, 5503, 7686, 10577];
    let times = frames.map(seconds);
    let input = |t| {
        if t < 0.01 {
            f64::NEG_INFINITY
        } else if (0.01..0.09).contains(&t) || (0.15..0.18).contains(&t) {
            -6.
        } else {
            -65.
        }
    };
    for effect in [Compressor, Gate, Effect::Limiter] {
        for (index, preset) in effect.presets().iter().enumerate() {
            let mut knobs = effect.preset(index).unwrap();
            let shown = answer(effect, &values(effect, &knobs), RATE, &times, &input, None);
            for (id, value) in &mut knobs {
                if OFF.contains(id) {
                    *value = 0.;
                }
            }
            let (mut device, _) = create(effect, RATE, &knobs);
            let late = device.latency() as usize;
            let (mut left, mut right): (Vec<_>, Vec<_>) = (0..=*frames.last().unwrap() + late)
                .map(|frame| {
                    let (sine, cosine) = (TAU * (frame % 48) as f64 / 48.).sin_cos();
                    let gain = db(input(seconds(frame)));
                    ((gain * sine) as f32, (gain * cosine) as f32)
                })
                .unzip();
            process(&mut *device, &TRANSPORT, &mut left, &mut right);
            assert_eq!(shown.len(), times.len());
            for (sample, frame) in shown.iter().zip(frames) {
                let at = frame + late;
                let played = f64::from(left[at]).hypot(f64::from(right[at]));
                near(sample.output.into(), played, 2e-6, preset.name);
            }
        }
    }
}

#[test]
fn a_steady_example_reaches_the_curve_for_each_character() {
    let input = -6.;
    for character in CHARACTERS {
        for rms in [0.0_f64, 1.] {
            let knobs = [(10, rms), (11, 0.), (20, character)];
            let values = values(Compressor, &knobs);
            let steady = answer(Compressor, &values, RATE, &[1.], &|_| input, None)[0];
            // RMS averages half of the envelope power, and Opto always uses some RMS.
            let rms = if character == OPTO {
                rms.max(0.65)
            } else {
                rms
            };
            let detected = input + 10. * (1. - 0.5 * rms).log10();
            let expected = input + compressor_curve(&values, detected) - detected;
            near(
                20. * f64::from(steady.level).log10(),
                detected,
                0.05,
                "detector",
            );
            near(
                20. * f64::from(steady.output).log10(),
                expected,
                0.05,
                "output",
            );
        }
    }
}

#[test]
fn a_duck_example_lowers_a_steady_sound_and_then_lets_it_go() {
    let knobs = [(0, -20.), (2, 0.1), (3, 0.), (4, 20.), (5, 12.), (24, 1.)];
    let input = |_| -10.;
    let key = |t| {
        if (0.1..0.3).contains(&t) {
            -6.
        } else {
            f64::NEG_INFINITY
        }
    };
    let [before, during, after_key, releasing, after]: [Slice; 5] = answer(
        Gate,
        &values(Gate, &knobs),
        RATE,
        &[0., seconds(9606), 0.3, 0.335, 0.5],
        &input,
        Some(&key),
    )
    .try_into()
    .unwrap();
    for (sample, reduction) in [before, during, after_key, after]
        .into_iter()
        .zip([0., 12., 12., 0.])
    {
        near(sample.reduction.into(), reduction, 1e-3, "reduction");
        near(sample.output.into(), db(-10. - reduction), 1e-6, "output");
    }
    near(
        during.level.into(),
        db(-6.) / 2_f64.sqrt(),
        1e-6,
        "key peak",
    );
    assert_eq!(after_key.level, 0.);
    assert!((1. ..11.).contains(&releasing.reduction));
    near(
        releasing.reduction.into(),
        20. * f64::from(releasing.input / releasing.output).log10(),
        1e-4,
        "releasing",
    );
}

#[test]
fn lookahead_reduces_before_the_hit_and_keeps_the_sound_aligned() {
    let knobs = [HARD[0], HARD[1], (3, 0.1), (LOOKAHEAD, 2.)];
    let input = |t| {
        if (0.1..0.12).contains(&t) {
            -6.
        } else {
            f64::NEG_INFINITY
        }
    };
    let times = [4320, 4656, 4799, 4800, 5759, 5760].map(seconds);
    let shown = answer(
        Compressor,
        &values(Compressor, &knobs),
        RATE,
        &times,
        &input,
        None,
    );
    assert_eq!(shown[0].reduction, 0.);
    assert!(shown[1].reduction > 1. && shown[1].level > 0.3);
    for (sample, active) in shown.iter().zip([false, false, false, true, true, false]) {
        assert_eq!(sample.input > 0., active);
        assert_eq!(sample.output > 0., active);
    }
}

#[test]
fn only_a_compressor_gate_and_limiter_have_an_example() {
    for &effect in Effect::ALL {
        let shown = answer(effect, &values(effect, &[]), RATE, &[0.], &|_| 0., None);
        let has_one = matches!(effect, Effect::Compressor | Effect::Gate | Effect::Limiter);
        assert_eq!(shown.len(), usize::from(has_one), "{effect:?}");
    }
}

/// A choice between two others is the nearer one, as in the device.
#[test]
fn an_example_takes_odd_values_as_the_device_does() {
    let hit = |t| if t >= 0.05 { -6. } else { f64::NEG_INFINITY };
    let times: Vec<_> = (2300..2600).map(seconds).collect();
    let shown = |effect, lookahead| {
        let knobs = [(LOOKAHEAD, lookahead)];
        let slices = answer(effect, &values(effect, &knobs), RATE, &times, &hit, None);
        slices.iter().map(|slice| slice.output).collect::<Vec<_>>()
    };
    for (odd, usual) in [(1.6, 2.), (3., 2.), (-1., 0.)] {
        assert_eq!(shown(Gate, odd), shown(Gate, usual), "{odd}");
    }
    for (odd, usual) in [(0.6, 1.), (9., 1.), (-1., 0.)] {
        assert_eq!(
            shown(Effect::Limiter, odd),
            shown(Effect::Limiter, usual),
            "{odd}"
        );
    }
}

#[test]
fn an_example_at_a_lower_rate_shows_the_same() {
    // Not right at a hit, where one frame more or less is much.
    let times: Vec<_> = (0..100).map(|i| f64::from(i) * 0.005 + 0.004).collect();
    let input = |t| if (0.1..0.2).contains(&t) { -6. } else { -50. };
    for effect in [Compressor, Gate] {
        let shown = |rate| answer(effect, &values(effect, &[]), rate, &times, &input, None);
        for (i, (high, low)) in shown(RATE).iter().zip(shown(12_000.)).enumerate() {
            let what = format!("{effect:?}, {} ms", i * 5 + 4);
            near(low.reduction.into(), high.reduction.into(), 0.5, &what);
        }
    }
}

#[test]
#[ignore = "run with --release -- --ignored --nocapture"]
fn time_of_an_example() {
    let times: Vec<_> = (0..=300).map(|i| f64::from(i) * 0.01).collect();
    for effect in [Compressor, Gate] {
        for rate in [RATE, 12_000.] {
            let start = std::time::Instant::now();
            let input = |t: f64| if t % 0.5 < 0.1 { -6. } else { -40. };
            answer(effect, &values(effect, &[]), rate, &times, &input, None);
            println!("{effect:?}, 3 s at {rate} Hz: {:?}", start.elapsed());
        }
    }
}
