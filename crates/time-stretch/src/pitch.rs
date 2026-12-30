//! Finds the notes in a recording of one voice: singing, a bass, a horn.

use std::ops::Range;
use std::sync::Arc;

use super::{BLOCK, finite};

/// The curve has a value for every 5 ms.
pub const HOP: usize = 240;

const RATE: f64 = 48_000.0;
const LOWEST: f64 = 55.0;
const HIGHEST: f64 = 1500.0;

/// The search runs on every fourth frame, behind a low-pass.
const COARSE: usize = 4;
const WINDOW: usize = 300;
const CANDIDATES: usize = 6;

// All in parts of a perfect repetition, which costs nothing.
const NO_PITCH: f32 = 0.48;
const PER_OCTAVE: f32 = 0.03;
const JUMP_PER_OCTAVE: f32 = 0.5;
const CHANGE_OF_VOICE: f32 = 0.14;

/// What a further note costs, against the squared cents of every value by which
/// it lies closer to the curve.
const PER_NOTE: f64 = 90_000.0;
/// 50 ms.
const SHORTEST: usize = 10;
/// 20 s.
const LONGEST: usize = 4000;

/// A note as it was sung or played.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sung {
    pub from: u64,
    pub to: u64,
    /// Key 60 is 6000.
    pub cents: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pitch {
    /// In cents, one value for every [`HOP`] frames from frame 0 on. Not a
    /// number where the sound has no pitch.
    pub curve: Arc<[f32]>,
    /// Sorted, without overlaps.
    pub notes: Arc<[Sung]>,
}

/// Interleaved stereo at 48 kHz. Returns None for incomplete stereo frames or
/// cancellation. Chords and drums have no notes here.
pub fn pitch(samples: &[f32], mut progress: impl FnMut(f32) -> bool) -> Option<Pitch> {
    if !samples.len().is_multiple_of(2) || !progress(0.0) {
        return None;
    }
    let mono = mono(samples);
    let smooth = low_pass(&mono, &mut |p| progress(0.1 * p))?;
    let curve = curve(&smooth, &mut |p| progress(0.1 + 0.8 * p))?;
    let level = levels(&mono, &curve);
    let notes = notes(&curve, &level, samples.len() as u64 / 2, &mut |p| {
        progress(0.9 + 0.1 * p)
    })?;
    progress(1.0).then(|| Pitch {
        curve: curve.into(),
        notes: notes.into(),
    })
}

/// The one pitch of a sample that a sampler can play on all keys, in cents as in [`Sung`]. It
/// can be as low as 27.5 Hz. None for drums, chords, melodies and a deep vibrato.
pub fn steady_pitch(samples: &[f32], mut progress: impl FnMut(f32) -> bool) -> Option<f64> {
    /// From here on the search below finds it with more care.
    const LOW: f64 = 4500.0;
    if !samples.len().is_multiple_of(2) || !progress(0.0) {
        return None;
    }
    let smooth = low_pass(&mono(samples), &mut |p| progress(0.1 * p))?;
    // The search begins at 55 Hz. At twice the speed, a lower tone is an octave higher.
    let fast: Vec<f32> = smooth.iter().step_by(2).copied().collect();
    let low = steady(&curve(&fast, &mut |p| progress(0.1 + 0.3 * p))?, &fast);
    let low = low.map(|cents| cents - 1200.0).filter(|cents| *cents < LOW);
    if low.is_some() {
        return low;
    }
    let curve = curve(&smooth, &mut |p| progress(0.4 + 0.6 * p))?;
    steady(&curve, &smooth)
}

/// The middle of a curve that stays where it is while one can hear the sound.
fn steady(curve: &[f32], sound: &[f32]) -> Option<f64> {
    let (parts, _) = sound.as_chunks::<HOP>();
    let loud = || parts.iter().map(|part| dot(part, part));
    // 50 dB under the loudest part.
    let least = 1e-5 * loud().fold(0f32, f32::max);
    let heard = || (curve.iter().zip(loud())).filter(|(_, loud)| *loud > least);
    let mut found: Vec<f32> = heard().map(|(cents, _)| *cents).collect();
    let count = found.len();
    found.retain(|cents| !cents.is_nan());
    if found.len() < SHORTEST || found.len() * 10 < count * 6 {
        return None;
    }
    found.sort_unstable_by(f32::total_cmp);
    let [low, middle, high] = [1, 2, 3].map(|part| found[(found.len() - 1) * part / 4]);
    (high - low <= 50.0).then_some(middle.into())
}

/// Both channels, or the louder one if they cancel each other.
pub(crate) fn mono(samples: &[f32]) -> Vec<f32> {
    let frames = || samples.as_chunks::<2>().0.iter().map(|f| f.map(finite));
    let mut energy = [0.0; 3];
    for [l, r] in frames() {
        for (sum, x) in energy.iter_mut().zip([l, r, 0.5 * (l + r)]) {
            *sum += f64::from(x).powi(2);
        }
    }
    let [left, right, middle] = energy;
    if middle > 0.1 * left.max(right) {
        frames().map(|[l, r]| 0.5 * (l + r)).collect()
    } else {
        let channel = usize::from(right > left);
        frames().map(|f| f[channel]).collect()
    }
}

fn low_pass(x: &[f32], progress: &mut impl FnMut(f32) -> bool) -> Option<Vec<f32>> {
    const HALF: usize = 32;
    let mut kernel = [0f32; 2 * HALF + 1];
    for (i, k) in kernel.iter_mut().enumerate() {
        let t = i as f64 - HALF as f64;
        let angle = std::f64::consts::TAU * 2500.0 / RATE * t;
        let sinc = if t == 0.0 { 1.0 } else { angle.sin() / angle };
        let window = 0.5 + 0.5 * (std::f64::consts::PI * t / (HALF + 1) as f64).cos();
        *k = (sinc * window) as f32;
    }
    let sum: f32 = kernel.iter().sum();
    kernel.iter_mut().for_each(|k| *k /= sum);
    let mut padded = vec![0f32; x.len() + 2 * HALF];
    padded[HALF..HALF + x.len()].copy_from_slice(x);
    let mut out = Vec::with_capacity(x.len());
    for (i, window) in padded.windows(2 * HALF + 1).enumerate() {
        if i % (16 * BLOCK) == 0 && !progress(i as f32 / x.len() as f32) {
            return None;
        }
        out.push(dot(window, &kernel));
    }
    out.truncate(x.len());
    Some(out)
}

/// In lanes, so that the compiler may add up many at once.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let ((a, rest_a), (b, rest_b)) = (a.as_chunks::<8>(), b.as_chunks::<8>());
    let mut sums = [0f32; 8];
    for (a, b) in a.iter().zip(b) {
        for (sum, (a, b)) in sums.iter_mut().zip(a.iter().zip(b)) {
            *sum += a * b;
        }
    }
    let rest: f32 = rest_a.iter().zip(rest_b).map(|(a, b)| a * b).sum();
    sums.iter().sum::<f32>() + rest
}

/// How alike the sound around `at` is after `lag`: 1 if it repeats exactly.
fn likeness(x: &[f32], at: isize, window: usize, lag: usize) -> f32 {
    let start = at - ((window + lag) / 2) as isize;
    // At the edges of the file the window moves inside.
    let last = x.len() as isize - (window + lag) as isize;
    if last < 0 {
        return 0.0;
    }
    let start = start.clamp(0, last) as usize;
    let (a, b) = (&x[start..start + window], &x[start + lag..][..window]);
    let energy = dot(a, a) + dot(b, b);
    if energy > 1e-9 * window as f32 {
        2.0 * dot(a, b) / energy
    } else {
        0.0
    }
}

/// How far the peak lies from the middle one of three neighbours.
pub(crate) fn peak([a, b, c]: [f32; 3]) -> f64 {
    let curvature = a - 2.0 * b + c;
    if curvature >= 0.0 {
        return 0.0;
    }
    f64::from(0.5 * (a - c) / curvature).clamp(-0.5, 0.5)
}

#[derive(Clone, Copy, Default)]
struct Candidate {
    lag: f32,
    octave: f32,
    cost: f32,
}

fn curve(smooth: &[f32], progress: &mut impl FnMut(f32) -> bool) -> Option<Vec<f32>> {
    let coarse: Vec<f32> = smooth.iter().step_by(COARSE).copied().collect();
    let count = smooth.len() / HOP;
    let rate = RATE / COARSE as f64;
    let shortest = (rate / HIGHEST).floor() as usize;
    let longest = (rate / LOWEST).ceil() as usize;
    let mut similar = vec![0f32; longest + 2];
    let mut steps = Vec::with_capacity(count);
    // The last entry of a step means that there is no pitch.
    let mut costs = [0f32; CANDIDATES + 1];
    let mut before: [Candidate; CANDIDATES] = Default::default();
    let mut known = 0;
    let mut choices: Vec<([Candidate; CANDIDATES], u8)> = Vec::with_capacity(count);
    for hop in 0..count {
        if hop % 100 == 0 && !progress(0.9 * hop as f32 / count as f32) {
            return None;
        }
        let at = (hop * HOP / COARSE) as isize;
        for (lag, value) in similar.iter_mut().enumerate().skip(shortest - 1) {
            *value = likeness(&coarse, at, WINDOW, lag);
        }
        let mut now: [Candidate; CANDIDATES] = Default::default();
        let mut found = 0;
        for lag in shortest..=longest {
            let near = [similar[lag - 1], similar[lag], similar[lag + 1]];
            if near[1] < 0.35 || near[1] < near[0] || near[1] <= near[2] {
                continue;
            }
            let exact = lag as f64 + peak(near);
            let octave = (exact / shortest as f64).log2() as f32;
            let candidate = Candidate {
                lag: exact as f32,
                octave,
                cost: 1.0 - near[1] + PER_OCTAVE * octave,
            };
            if found < CANDIDATES {
                now[found] = candidate;
                found += 1;
            } else if let Some(worst) = (now.iter_mut()).max_by(|a, b| a.cost.total_cmp(&b.cost))
                && worst.cost > candidate.cost
            {
                *worst = candidate;
            }
        }
        let mut next = [f32::INFINITY; CANDIDATES + 1];
        let mut from = [0u8; CANDIDATES + 1];
        for (to, total) in next.iter_mut().enumerate() {
            if to < CANDIDATES && to >= found {
                continue;
            }
            let own = if to == CANDIDATES {
                NO_PITCH
            } else {
                now[to].cost
            };
            for (i, cost) in costs.iter().enumerate() {
                if i < CANDIDATES && i >= known {
                    continue;
                }
                let way = match (i == CANDIDATES, to == CANDIDATES) {
                    (true, true) => 0.0,
                    (false, false) => JUMP_PER_OCTAVE * (now[to].octave - before[i].octave).abs(),
                    _ => CHANGE_OF_VOICE,
                };
                if cost + way + own < *total {
                    *total = cost + way + own;
                    from[to] = i as u8;
                }
            }
        }
        // Keep the sums small, or a long file would lose the last digits.
        let least = next.iter().copied().fold(f32::INFINITY, f32::min);
        costs = next.map(|cost| cost - least);
        steps.push(from);
        choices.push((now, found as u8));
        (before, known) = (now, found);
    }
    let mut curve = vec![f32::NAN; count];
    let mut state = (0..=CANDIDATES)
        .filter(|&i| i < known || i == CANDIDATES)
        .min_by(|&a, &b| costs[a].total_cmp(&costs[b]))?;
    for hop in (0..count).rev() {
        if state < CANDIDATES {
            curve[hop] = cents(smooth, hop * HOP, f64::from(choices[hop].0[state].lag));
        }
        state = usize::from(steps[hop][state]);
    }
    // One or two values alone are no voice.
    for run in runs(&curve) {
        if run.len() < 4 {
            curve[run].fill(f32::NAN);
        }
    }
    progress(1.0).then_some(curve)
}

/// Looks again on every frame near the period that the search has found.
fn cents(smooth: &[f32], at: usize, lag: f64) -> f32 {
    let middle = (lag * COARSE as f64).round() as usize;
    let reach = COARSE + 2;
    let first = middle.saturating_sub(reach).max(2);
    let window = WINDOW * COARSE;
    let values: Vec<f32> = (first..=middle + reach)
        .map(|lag| likeness(smooth, at as isize, window, lag))
        .collect();
    let best = (1..values.len() - 1)
        .filter(|&i| values[i] >= values[i - 1] && values[i] >= values[i + 1])
        .max_by(|&a, &b| values[a].total_cmp(&values[b]));
    let period = match best {
        Some(i) => (first + i) as f64 + peak([values[i - 1], values[i], values[i + 1]]),
        None => lag * COARSE as f64,
    };
    (6900.0 + 1200.0 * (RATE / period / 440.0).log2()) as f32
}

/// The longest pieces of the curve without a gap.
pub(crate) fn runs(curve: &[f32]) -> Vec<Range<usize>> {
    let mut runs = Vec::new();
    let mut start = None;
    for (i, value) in curve.iter().enumerate() {
        match (start, value.is_nan()) {
            (None, false) => start = Some(i),
            (Some(from), true) => {
                runs.push(from..i);
                start = None;
            }
            _ => {}
        }
    }
    runs.extend(start.map(|from| from..curve.len()));
    runs
}

/// In dB, measured over two periods, or a low voice would seem to tremble.
fn levels(mono: &[f32], curve: &[f32]) -> Vec<f32> {
    let half = |cents: f32| {
        let period = RATE / (440.0 * ((f64::from(cents) - 6900.0) / 1200.0).exp2());
        (period.round() as usize).max(HOP)
    };
    (curve.iter().enumerate())
        .map(|(hop, cents)| {
            let half = if cents.is_nan() { HOP } else { half(*cents) };
            let at = hop * HOP;
            let part = &mono[at.saturating_sub(half)..(at + half).min(mono.len())];
            10.0 * (dot(part, part) / part.len().max(1) as f32 + 1e-10).log10()
        })
        .collect()
}

/// A run of the curve, where a gap of up to 35 ms is a consonant in a tone.
fn phrases(curve: &[f32]) -> Vec<Range<usize>> {
    let mut phrases: Vec<Range<usize>> = Vec::new();
    for run in runs(curve) {
        if let Some(last) = phrases.last_mut()
            && run.start - last.end <= 7
            && (curve[last.end - 1] - curve[run.start]).abs() < 80.0
        {
            last.end = run.end;
        } else {
            phrases.push(run);
        }
    }
    phrases
}

/// Where the same tone begins again: a dip in the level, or a sudden rise.
fn strokes(phrase: &Range<usize>, level: &[f32]) -> Vec<usize> {
    let mut cuts = vec![phrase.start];
    let highest = |range: Range<usize>| level[range].iter().copied().fold(f32::MIN, f32::max);
    for i in phrase.start + SHORTEST..phrase.end.saturating_sub(SHORTEST) {
        let before = highest(i.saturating_sub(30).max(phrase.start)..i);
        let after = highest(i + 1..(i + 31).min(phrase.end));
        let lowest = level[i - 3..i].iter().chain(&level[i + 1..i + 4]);
        let dips = lowest.clone().all(|x| *x >= level[i]) && before.min(after) > level[i] + 9.0;
        let recent = level[i - 8..i].iter().sum::<f32>() / 8.0;
        let rises = level[i + 2] > recent + 6.0 && level[i + 2] > highest(i - 8..i) + 4.0;
        if (dips || rises) && i >= cuts[cuts.len() - 1] + SHORTEST {
            cuts.push(i);
        }
    }
    cuts.push(phrase.end);
    cuts
}

fn notes(
    curve: &[f32],
    level: &[f32],
    frames: u64,
    progress: &mut impl FnMut(f32) -> bool,
) -> Option<Vec<Sung>> {
    let mut notes = Vec::new();
    for phrase in phrases(curve) {
        if !progress(phrase.start as f32 / curve.len() as f32) {
            return None;
        }
        for piece in strokes(&phrase, level).windows(2) {
            let mut parts = tones(curve, piece[0]..piece[1], progress)?;
            settle(curve, &mut parts);
            notes.extend(parts.into_iter().map(|part| Sung {
                from: (part.start * HOP) as u64,
                to: ((part.end * HOP) as u64).min(frames),
                cents: centre(curve, &part),
            }));
        }
    }
    Some(notes)
}

/// Cuts a piece into tones: few of them, each close to the curve.
fn tones(
    curve: &[f32],
    piece: Range<usize>,
    progress: &mut impl FnMut(f32) -> bool,
) -> Option<Vec<Range<usize>>> {
    let values = &curve[piece.clone()];
    if values.iter().filter(|x| !x.is_nan()).count() < SHORTEST {
        return Some(Vec::new());
    }
    // Sums over everything before, so that each tone is measured at once.
    let mut sums = Vec::with_capacity(values.len() + 1);
    let mut sum = [0f64; 3];
    sums.push(sum);
    for value in values {
        if !value.is_nan() {
            // Near zero for the sake of the last digits.
            let x = f64::from(*value) - 6000.0;
            sum = [sum[0] + 1.0, sum[1] + x, sum[2] + x * x];
        }
        sums.push(sum);
    }
    let spread = |from: usize, to: usize| {
        let [count, x, xx] = std::array::from_fn(|i| sums[to][i] - sums[from][i]);
        if count > 0.0 {
            (xx - x * x / count).max(0.0)
        } else {
            0.0
        }
    };
    let mut best = vec![(f64::INFINITY, 0usize); values.len() + 1];
    best[0] = (0.0, 0);
    for to in SHORTEST..=values.len() {
        if to % 1000 == 0 && !progress((piece.start + to) as f32 / curve.len() as f32) {
            return None;
        }
        for from in to.saturating_sub(LONGEST)..=to - SHORTEST {
            let cost = best[from].0 + PER_NOTE + spread(from, to);
            if cost < best[to].0 {
                best[to] = (cost, from);
            }
        }
    }
    let mut parts = Vec::new();
    let mut end = values.len();
    while end > 0 {
        let start = best[end].1;
        parts.push(piece.start + start..piece.start + end);
        end = start;
    }
    parts.reverse();
    Some(parts)
}

/// What is shorter than 120 ms may belong to its neighbours.
const SHORT: usize = 24;

/// A glide on the way to the next tone is none of its own, nor is a half of a wide
/// vibrato, nor what had to be cut only because it was long.
fn settle(curve: &[f32], parts: &mut Vec<Range<usize>>) {
    let pitch = |part: &Range<usize>| centre(curve, part);
    let mut i = 0;
    while i + 2 < parts.len() {
        // Up and down and up again, not far and not for long.
        let way = |k: usize| pitch(&parts[k + 1]) - pitch(&parts[k]);
        let swings = |k: &usize| {
            let (now, next) = (way(*k - 1), way(*k));
            parts[*k].len() < SHORT && now * next < 0.0 && now.abs().max(next.abs()) < 300.0
        };
        let end = (i + 1..parts.len() - 1).take_while(swings).last();
        // One turn alone is an ornament.
        if let Some(last) = end.filter(|last| last - i >= 2) {
            parts[i].end = parts[last + 1].end;
            parts.drain(i + 1..=last + 1);
        }
        i += 1;
    }
    let mut i = 1;
    while i + 1 < parts.len() {
        let part = parts[i].clone();
        let (before, after) = (pitch(&parts[i - 1]), pitch(&parts[i + 1]));
        let own = pitch(&part);
        let rise = curve[part.end - 1] - curve[part.start];
        let is_between = (before < own) == (own < after);
        let glides = (after - before) * rise > 0.0 && rise.abs() > 0.4 * (after - before).abs();
        if part.len() >= SHORT || !is_between {
            i += 1;
        } else if glides {
            let half = 0.5 * (before + after);
            let is_over = |i: &usize| (curve[*i] >= half) == (after > before);
            let cut = part.clone().find(is_over).unwrap_or(part.end);
            parts[i - 1].end = cut;
            parts[i + 1].start = cut;
            parts.remove(i);
        } else if (own - before).abs().min((own - after).abs()) < 80.0 {
            if (own - before).abs() < (own - after).abs() {
                parts[i - 1].end = part.end;
            } else {
                parts[i + 1].start = part.start;
            }
            parts.remove(i);
        } else {
            i += 1;
        }
    }
    // A voice slides into its first tone, and falls out of the last.
    let leads = |part: &Range<usize>, next: &Range<usize>, way: f32| {
        let rise = way * (curve[part.end - 1] - curve[part.start]);
        let rest = way * (pitch(next) - pitch(part));
        part.len() < SHORT && rest > 0.0 && rise > 0.4 * rest
    };
    if let [first, second, ..] = &parts[..]
        && leads(first, second, 1.0)
    {
        parts[1].start = first.start;
        parts.remove(0);
    }
    if let [.., second, last] = &parts[..]
        && leads(last, second, -1.0)
    {
        let end = last.end;
        parts.pop();
        parts.last_mut().expect("there were two").end = end;
    }
    let mut i = 1;
    while i < parts.len() {
        if (pitch(&parts[i - 1]) - pitch(&parts[i])).abs() < 35.0 {
            parts[i - 1].end = parts[i].end;
            parts.remove(i);
        } else {
            i += 1;
        }
    }
}

/// The pitch that one hears: the average without the way in and out.
pub(crate) fn centre(curve: &[f32], part: &Range<usize>) -> f32 {
    let edge = part.len() / 8;
    let mut values: Vec<f32> = curve[part.start + edge..part.end - edge]
        .iter()
        .copied()
        .filter(|x| !x.is_nan())
        .collect();
    if values.is_empty() {
        values.extend(curve[part.clone()].iter().filter(|x| !x.is_nan()));
    }
    values.sort_unstable_by(f32::total_cmp);
    let Some(&middle) = values.get(values.len() / 2) else {
        return f32::NAN;
    };
    let near = values.iter().filter(|x| (**x - middle).abs() < 150.0);
    near.clone().sum::<f32>() / near.count() as f32
}
