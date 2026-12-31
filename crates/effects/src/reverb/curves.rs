//! What a window draws of a Reverb, worked out from the same numbers as its sound.

use super::diffusion::{crosses, mixes};
use super::spaces::{OUTPUT_SIGNS, SPACES, Space, TAPS};
use super::{Bands, LINES, Tail, half_energy, knob, near_and_far, pre_delay, warped};
use crate::Effect;
use moss_sound_kit::sample_rate_or_default;
use std::array::from_fn;
use std::f64::consts::{LN_10, TAU};

/// The times of a Reverb after a sound in the middle.
#[derive(Clone, Debug, PartialEq)]
pub struct Echoes {
    pub pre_ms: f64,
    /// When the first sound arrives on average, also in a space without single reflections.
    pub arrives_ms: f64,
    /// Milliseconds and gain of each single reflection, for the left and for the right ear.
    /// All gains are 0 in a space that has none.
    pub first: [[(f64, f64); 2 * TAPS]; 2],
    /// Where the first sound of the tail comes.
    pub tail_from_ms: f64,
    /// The energy of the first sound and of the tail before Wet, against the energy that
    /// goes in.
    pub early_db: f64,
    pub late_db: f64,
}

fn all(values: &dyn Fn(u16) -> f64) -> ([f64; knob::COUNT], &'static Space, f64) {
    let v: [f64; knob::COUNT] = from_fn(|i| {
        let parameter = &Effect::Reverb.parameters()[i];
        parameter.clamp(values(parameter.id))
    });
    (v, &SPACES[v[knob::TYPE] as usize], v[knob::SIZE] * 0.01)
}

/// What cubic reading leaves of a frequency, in the mean over all points between two samples.
fn cubic_power(hertz: f64, rate: f64) -> f64 {
    let step = TAU * hertz / rate;
    let power = |u: f64| {
        let weights = [
            -u * (u - 1.) * (u - 2.) / 6.,
            (u + 1.) * (u - 1.) * (u - 2.) / 2.,
            -(u + 1.) * u * (u - 2.) / 2.,
            (u + 1.) * u * (u - 1.) / 6.,
        ];
        let (mut re, mut im) = (0., 0.);
        for (i, weight) in weights.into_iter().enumerate() {
            let (sin, cos) = (step * (i as f64 - 1.)).sin_cos();
            re += weight * cos;
            im -= weight * sin;
        }
        re * re + im * im
    };
    (0..16).map(|i| power(f64::from(i) / 16.)).sum::<f64>() / 16.
}

/// |b0 + b1 z⁻¹|² / |1 + a1 z⁻¹|²
fn power([b0, b1, a1]: [f64; 3], cos: f64) -> f64 {
    let of = |a: f64, b: f64| a * a + b * b + 2. * a * b * cos;
    of(b0, b1) / of(1., a1)
}

/// The seconds until this frequency has lost 60 dB.
pub fn reverb_decay(values: &dyn Fn(u16) -> f64, hertz: f64) -> f64 {
    let (v, space, size) = all(values);
    let rate = 48000.;
    let hertz = hertz.clamp(1., 0.48 * rate);
    let tail = Tail::new(space, size, &Bands::new(space, &v, rate), &v, rate);
    let cos = (TAU * hertz / rate).cos();
    let blurred = 1. - cubic_power(hertz, rate);
    let climbs = (v[knob::SHIMMER] / 80.).min(0.5);
    let lines: [(f64, f64); LINES] = from_fn(|i| {
        let (gain, low, high) = tail.shelves[i];
        let kept = 1. - blurred * tail.depth[i].min(1.);
        // What climbs is lost for this frequency.
        let kept = if i < 2 { kept * (1. - climbs) } else { kept };
        (
            tail.lines[i],
            gain * gain * power(low, cos) * power(high, cos) * kept,
        )
    });
    // A tail that dies away as e^(−s·t) comes back through each line of L seconds e^(s·L)
    // louder. In balance with what the lines lose, all of them together keep it as it is.
    let grows = |s: f64| {
        let sum: f64 = lines
            .iter()
            .map(|(time, kept)| kept * (s * time).exp())
            .sum();
        sum > lines.len() as f64
    };
    let (mut slow, mut fast) = (0., 2000.);
    for _ in 0..40 {
        let middle = (slow + fast) / 2.;
        if grows(middle) {
            fast = middle;
        } else {
            slow = middle;
        }
    }
    6. * LN_10 / fast
}

/// What both cuts do to the wet sound, in decibels.
pub fn reverb_cuts(values: &dyn Fn(u16) -> f64, sample_rate: f64, hertz: f64) -> f64 {
    let (v, ..) = all(values);
    let rate = sample_rate_or_default(sample_rate);
    let at = |i: usize| (warped(hertz, rate) / warped(v[i], rate)).powi(4);
    let (low, high) = (at(knob::LOW_CUT), at(knob::HIGH_CUT));
    10. * (low / (1. + low) / (1. + high)).max(1e-30).log10()
}

/// The milliseconds of the shortest way through the diffusion and a line of the tail that one can
/// hear. In each of the three mixes a sound can change its line in four steps. The less Diffusion,
/// the quieter is what does, and what is 40 dB below the sound that never does is left out.
fn shortest_way(space: &Space, size: f64, diffusion: f64) -> f64 {
    const STEPS: i32 = 12;
    let [stays, changes] = mixes(diffusion).map(|x| x * x);
    let quieter = changes / stays;
    let most = (0..=STEPS).rev().find(|n| quieter.powi(*n) > 1e-4);
    let most = most.unwrap_or(0) as u32;
    let rate = 48000.;
    let lines = space.lines(size, rate).map(|it| it as f64 * 1000. / rate);
    let [first, second, third] = space.stages.map(|stage| stage.map(|ms| ms * size));
    // By the number of changes and the line where a sound is.
    let mut ways = [[f64::INFINITY; LINES]; STEPS as usize + 1];
    ways[0] = first;
    for next in [second, third, lines] {
        let mut longer = [[f64::INFINITY; LINES]; STEPS as usize + 1];
        for (n, ways) in (0..).zip(&ways) {
            for (from, way) in ways.iter().enumerate() {
                for (to, next) in next.iter().enumerate() {
                    let n = n + (from ^ to).count_ones();
                    if n <= most {
                        let shortest = &mut longer[n as usize][to];
                        *shortest = shortest.min(way + next);
                    }
                }
            }
        }
        ways = longer;
    }
    ways.into_iter().flatten().fold(f64::INFINITY, f64::min)
}

pub fn reverb_echoes(values: &dyn Fn(u16) -> f64, bpm: f64) -> Echoes {
    let (v, space, size) = all(values);
    let pre_ms = 1000. * pre_delay(&v, bpm.clamp(20., 400.));
    let first = from_fn(|to| {
        from_fn(|i| {
            space.reflections.map_or((pre_ms, 0.), |it| {
                let (ms, gain) = it[to][i / TAPS][i % TAPS];
                (pre_ms + ms * size, f64::from(gain * space.share()))
            })
        })
    });
    let [near, far] = near_and_far(space, v[knob::DISTANCE] * 0.01);
    let decibels = |power: f64| 10. * power.max(1e-30).log10();
    Echoes {
        pre_ms,
        arrives_ms: pre_ms + space.arrives * size,
        first,
        tail_from_ms: pre_ms + shortest_way(space, size, v[knob::DIFFUSION] * 0.01),
        early_db: decibels(near * near * space.first_energy()),
        late_db: decibels(far * far * half_energy(v[knob::DECAY])),
    }
}

/// The dense part of the first sound, after a sound in the middle: how much of it comes in each
/// of the first 20 pieces of 10 ms behind the Pre-Delay, in the mean of both ears. A single
/// reflection with such a gain in [`Echoes::first`] would bring the same energy. All are 0 in a
/// space that has only single reflections. It is an estimate: the energies of all ways are added
/// up, although two that arrive together can cancel each other, and the tone of the space and the
/// chirp of a Plate are not in it.
pub fn reverb_wash(values: &dyn Fn(u16) -> f64) -> [f64; 20] {
    let (v, space, size) = all(values);
    let mut energy = [0.; 20];
    if space.wash == 0. {
        return [0.; 20];
    }
    let mixes = mixes(v[knob::DIFFUSION] * 0.01);
    let crosses: [[f64; LINES]; LINES] = from_fn(|i| from_fn(|j| crosses(mixes, i, j)));
    let power = crosses.map(|line| line.map(|x| x * x));
    let [a, b, c] = &space.stages;
    // All that a line of the last stage gives to an ear comes at the same time.
    let heard: [f64; LINES] = from_fn(|k| {
        let ear = |ear: usize| {
            let lines = (ear..LINES).step_by(2);
            let sum: f64 = lines
                .map(|m| f64::from(OUTPUT_SIGNS[m]) * crosses[k][m])
                .sum();
            sum * sum
        };
        0.5 * (ear(0) + ear(1))
    });
    for (a, power_a) in a.iter().zip(&power) {
        for ((b, power_b), first) in b.iter().zip(&power).zip(power_a) {
            for ((c, second), heard) in c.iter().zip(power_b).zip(&heard) {
                if let Some(energy) = energy.get_mut(((a + b + c) * size / 10.) as usize) {
                    // Each line gets an eighth of the energy of its side.
                    *energy += first * second * heard / 8.;
                }
            }
        }
    }
    energy.map(|energy: f64| f64::from(space.wash) * energy.sqrt())
}
