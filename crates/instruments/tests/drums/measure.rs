//! What one can say of a sound with numbers.

use std::f64::consts::TAU;

pub type Sides = [Vec<f32>; 2];

pub fn db(x: f64) -> f64 {
    20. * x.max(1e-15).log10()
}

pub fn energy(x: &[f32]) -> f64 {
    x.iter().map(|x| f64::from(*x).powi(2)).sum()
}

pub fn rms(x: &[f32]) -> f64 {
    (energy(x) / x.len().max(1) as f64).sqrt()
}

pub fn peak(sides: &Sides) -> f64 {
    let most = sides.iter().flatten().fold(0_f32, |m, x| m.max(x.abs()));
    db(most.into())
}

/// Behind the filters of ITU-R BS.1770-4, for 48 kHz.
fn weighted(x: &[f32]) -> Vec<f64> {
    let filter = |x: Vec<f64>, [b0, b1, b2, a1, a2]: [f64; 5]| -> Vec<f64> {
        let [mut s1, mut s2] = [0.; 2];
        let next = |x: f64| {
            let y = b0 * x + s1;
            s1 = b1 * x - a1 * y + s2;
            s2 = b2 * x - a2 * y;
            y
        };
        x.into_iter().map(next).collect()
    };
    let shelf = [
        1.53512485958697,
        -2.69169618940638,
        1.19839281085285,
        -1.69065929318241,
        0.73248077421585,
    ];
    let high = [1., -2., 1., -1.99004745483398, 0.99007225036621];
    let x = x.iter().map(|x| f64::from(*x)).collect();
    filter(filter(x, shelf), high)
}

fn powers(sides: &Sides, window: usize, hop: usize) -> Vec<f64> {
    let [l, r] = sides.each_ref().map(|side| weighted(side));
    let power = |from: usize| -> f64 {
        let part = l[from..from + window].iter().chain(&r[from..from + window]);
        part.map(|x| x * x).sum::<f64>() / window as f64
    };
    (0..=l.len() - window).step_by(hop).map(power).collect()
}

fn units(power: f64) -> f64 {
    -0.691 + 10. * power.max(1e-20).log10()
}

/// The first 400 ms of one hit, in LUFS.
pub fn loudness(sides: &Sides) -> f64 {
    units(powers(sides, 19200, usize::MAX)[0])
}

/// Of music, with both gates.
pub fn programme(sides: &Sides) -> f64 {
    let mean = |x: &[f64]| x.iter().sum::<f64>() / x.len().max(1) as f64;
    let mut parts = powers(sides, 19200, 4800);
    parts.retain(|power| units(*power) > -70.);
    let least = units(mean(&parts)) - 10.;
    parts.retain(|power| units(*power) > least);
    units(mean(&parts))
}

/// Real and imaginary parts, in place.
pub fn transform(x: &mut [[f64; 2]]) {
    let n = x.len();
    if n == 1 {
        return;
    }
    let [mut even, mut odd]: [Vec<_>; 2] =
        [0, 1].map(|first| x.iter().skip(first).step_by(2).copied().collect());
    transform(&mut even);
    transform(&mut odd);
    for (k, (a, b)) in even.iter().zip(&odd).enumerate() {
        let (s, c) = (-TAU * k as f64 / n as f64).sin_cos();
        let b = [b[0] * c - b[1] * s, b[0] * s + b[1] * c];
        x[k] = [a[0] + b[0], a[1] + b[1]];
        x[k + n / 2] = [a[0] - b[0], a[1] - b[1]];
    }
}

/// The power of each line, so that a sine of 1 has the power 1, and how many Hertz are between two
/// lines. The window only falls, because a hit begins with what is most of it.
pub fn spectrum(x: &[f32], rate: f64) -> (Vec<f64>, f64) {
    let n = x.len().next_power_of_two();
    let (mut wave, length) = (vec![[0.; 2]; n], x.len() as f64);
    let mut sum = 0.;
    for (i, x) in x.iter().enumerate() {
        let window = 0.5 + 0.5 * (0.5 * TAU * (i as f64 + 0.5) / length).cos();
        sum += window;
        wave[i][0] = f64::from(*x) * window;
    }
    transform(&mut wave);
    let power = |[a, b]: &[f64; 2]| (a * a + b * b) * (2. / sum).powi(2);
    (wave[..n / 2].iter().map(power).collect(), rate / n as f64)
}

/// The middle of the power between 20 Hz and 20 kHz.
pub fn centroid(x: &[f32], rate: f64) -> f64 {
    let (power, step) = spectrum(x, rate);
    let lines = power.iter().enumerate().map(|(i, p)| (i as f64 * step, p));
    let lines = lines.filter(|(hertz, _)| (20. ..20000.).contains(hertz));
    let (a, b) = lines.fold((0., 0.), |(a, b), (hertz, p)| (a + hertz * p, b + p));
    a / b.max(1e-30)
}

/// The part of the power over so many Hertz, in decibels.
pub fn above(x: &[f32], hertz: f64, rate: f64) -> f64 {
    let (power, step) = spectrum(x, rate);
    let from = (hertz / step) as usize;
    let sum = |lines: &[f64]| lines.iter().sum::<f64>();
    10. * (sum(&power[from..]) / sum(&power).max(1e-30))
        .max(1e-12)
        .log10()
}

/// How loud the part up to so many Hertz is, in decibels.
pub fn below(x: &[f32], hertz: f64, rate: f64) -> f64 {
    let (power, step) = spectrum(x, rate);
    10. * power[..(hertz / step) as usize]
        .iter()
        .sum::<f64>()
        .max(1e-30)
        .log10()
}

/// Behind two filters with 12 dB in an octave.
pub fn high(x: &[f32], hertz: f64, rate: f64) -> Vec<f32> {
    let w = (0.5 * TAU * hertz / rate).tan();
    [0.541, 1.307].into_iter().fold(x.to_vec(), |x, quality| {
        let norm = 1. / (1. + w / quality + w * w);
        let (a1, a2) = (2. * (w * w - 1.) * norm, (1. - w / quality + w * w) * norm);
        let [mut s1, mut s2] = [0.; 2];
        let next = |x: f32| {
            let y = f64::from(x) * norm + s1;
            s1 = -2. * norm * f64::from(x) - a1 * y + s2;
            s2 = norm * f64::from(x) - a2 * y;
            y as f32
        };
        x.into_iter().map(next).collect()
    })
}

/// How much softer a sound is on a small speaker, in LU.
pub fn lost_on_a_small_speaker(sides: &Sides) -> f64 {
    loudness(sides) - loudness(&sides.each_ref().map(|side| high(side, 250., 48000.)))
}

/// The strongest line in each part of so many Hertz, as a power.
pub fn lines(x: &[f32], part: f64, rate: f64) -> Vec<f64> {
    // After Fredric Harris, On the use of windows (1978): what is further than four lines away is
    // under -92 dB.
    let n = x.len();
    let mut wave = vec![[0.; 2]; n.next_power_of_two()];
    for (i, x) in x.iter().enumerate() {
        let place = TAU * (i as f64 + 0.5) / n as f64;
        let window = 0.35875 - 0.48829 * place.cos() + 0.14128 * (2. * place).cos()
            - 0.01168 * (3. * place).cos();
        wave[i][0] = f64::from(*x) * window * 2. / (0.35875 * n as f64);
    }
    transform(&mut wave);
    let (half, step) = (wave.len() / 2, rate / wave.len() as f64);
    let mut parts = vec![0_f64; (half as f64 * step / part) as usize + 1];
    for (i, [a, b]) in wave[..half].iter().enumerate() {
        let most = &mut parts[(i as f64 * step / part) as usize];
        *most = most.max(a * a + b * b);
    }
    parts
}

/// The part of the power that the eight strongest tones have, from 0 to 1. Metal that rings is
/// not a chord.
pub fn share_of_tones(x: &[f32], rate: f64) -> f64 {
    // It comes and goes softly.
    let way = |i: usize| TAU * (i as f64 + 0.5) / x.len() as f64;
    let soft = (x.iter().enumerate()).map(|(i, x)| x * (0.5 - 0.5 * (0.5 * way(i)).cos()) as f32);
    let (power, step) = spectrum(&soft.collect::<Vec<_>>(), rate);
    let mut parts = vec![0.; (power.len() as f64 * step / 10.) as usize + 1];
    for (i, power) in power.iter().enumerate() {
        parts[(i as f64 * step / 10.) as usize] += power;
    }
    let all: f64 = parts.iter().sum();
    let mut tones = 0.;
    for _ in 0..8 {
        let most = (0..parts.len()).max_by(|a, b| parts[*a].total_cmp(&parts[*b]));
        let near = most.unwrap().saturating_sub(1)..(most.unwrap() + 2).min(parts.len());
        for part in &mut parts[near] {
            tones += std::mem::take(part);
        }
    }
    tones / all
}

/// The highest value between the samples too, in decibels.
pub fn true_peak(sides: &Sides) -> f64 {
    const NEAR: usize = 16;
    let weights = [1, 2, 3].map(|part| -> [f64; 2 * NEAR] {
        std::array::from_fn(|n| {
            let away = n as f64 - (NEAR - 1) as f64 - f64::from(part) / 4.;
            let turn = 0.5 * TAU * away;
            turn.sin() / turn * (0.5 + 0.5 * (turn / NEAR as f64).cos())
        })
    });
    let between = |x: &[f32]| {
        let each = weights.iter().map(|weights| -> f64 {
            let parts = weights.iter().zip(x).map(|(w, x)| w * f64::from(*x));
            parts.sum::<f64>().abs()
        });
        each.fold(0., f64::max)
    };
    let most = (sides.iter().flat_map(|side| side.windows(2 * NEAR))).map(between);
    db(most.fold(0., f64::max)).max(peak(sides))
}

/// Seconds from the loudest 5 ms until everything later is softer by so many decibels.
pub fn falls(x: &[f32], by: f64, rate: f64) -> f64 {
    let levels: Vec<_> = x.chunks((rate * 0.005) as usize).map(rms).collect();
    let top = levels.iter().copied().fold(0., f64::max);
    let first = levels.iter().position(|level| *level == top).unwrap();
    let least = top * 10_f64.powf(-by / 20.);
    let last = levels.iter().rposition(|level| *level > least).unwrap();
    (last - first) as f64 * 0.005
}

/// The pitch of a tone, from the places where it goes up through zero.
pub fn pitch(x: &[f32], rate: f64) -> f64 {
    let ups: Vec<_> = (x.windows(2).enumerate())
        .filter(|(_, w)| w[0] < 0. && w[1] >= 0.)
        .map(|(i, w)| i as f64 + f64::from(-w[0] / (w[1] - w[0])))
        .collect();
    (ups.len() - 1) as f64 * rate / (ups[ups.len() - 1] - ups[0])
}

/// How loud the difference of two sounds is against the first, when both are as loud.
pub fn difference(a: &[f32], b: &[f32]) -> f64 {
    let gain = rms(a) / rms(b).max(1e-15);
    let rest = a
        .iter()
        .zip(b)
        .map(|(a, b)| f64::from(*a) - f64::from(*b) * gain);
    db((rest.map(|x| x * x).sum::<f64>() / energy(a).max(1e-30)).sqrt())
}

pub fn louder(sides: &Sides) -> &[f32] {
    let [l, r] = sides;
    if energy(l) >= energy(r) { l } else { r }
}

/// Numbers that have to lie in a range. In the end it says all that do not, because a sound that
/// is changed often moves several.
#[derive(Default)]
pub struct Rows(Vec<String>);

impl Rows {
    pub fn near(&mut self, what: &str, x: f64, range: std::ops::RangeInclusive<f64>) {
        if !range.contains(&x) {
            self.0.push(format!("{what}: {x:.3} is not in {range:?}"));
        }
    }
}

impl Drop for Rows {
    fn drop(&mut self) {
        assert!(
            self.0.is_empty() || std::thread::panicking(),
            "{:#?}",
            self.0
        );
    }
}
