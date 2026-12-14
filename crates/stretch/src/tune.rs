//! Changes the pitch of single notes and nothing else: not their length, not the
//! colour of the voice, not what lies between them.
//!
//! A voice is a row of pulses, and its colour is the shape of each. So every
//! period gets a mark, two periods around a mark are cut out with soft edges,
//! and these grains are laid down again closer together or further apart.

use std::ops::Range;
use std::sync::Arc;

use super::pitch::{HOP, centre, mono, runs};
use super::{MS, allocate, finite};

/// What is different about a note. Frames of the file, and cents.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tune {
    pub from: u64,
    pub to: u64,
    /// -2400 to 2400.
    pub shift: f32,
    /// In addition at the first frame, and nothing in the middle any more.
    pub drift_in: f32,
    pub drift_out: f32,
    /// 1 as it was sung, 0 straight, at most 4.
    pub vibrato: f32,
    /// In dB.
    pub gain: f32,
    /// How far the colour of the voice moves. 0 keeps it at every pitch.
    pub formant: f32,
}

impl Tune {
    pub fn new(from: u64, to: u64) -> Self {
        Self {
            from,
            to,
            shift: 0.0,
            drift_in: 0.0,
            drift_out: 0.0,
            vibrato: 1.0,
            gain: 0.0,
            formant: 0.0,
        }
    }

    fn is_valid(&self, frames: u64) -> bool {
        let within = |x: f32, most: f32| x.abs() <= most;
        self.from < self.to
            && self.to <= frames
            && within(self.shift, 2400.0)
            && within(self.drift_in, 1200.0)
            && within(self.drift_out, 1200.0)
            && (0.0..=4.0).contains(&self.vibrato)
            && (-96.0..=24.0).contains(&self.gain)
            && within(self.formant, 1200.0)
    }

    fn bends(&self) -> bool {
        self.shift != 0.0
            || self.drift_in != 0.0
            || self.drift_out != 0.0
            || self.vibrato != 1.0
            || self.formant != 0.0
    }

    fn hops(&self, count: usize) -> Range<usize> {
        let hop = |frame: u64| (frame as usize).div_ceil(HOP).min(count);
        hop(self.from)..hop(self.to)
    }
}

/// Interleaved stereo at 48 kHz, as long as before. `curve` is what
/// [`pitch`](super::pitch) has found in the same samples; `tunes` are sorted and
/// do not overlap. Returns None on cancellation or if an argument is wrong.
///
/// Frames outside edited notes stay at their original positions and levels.
pub fn tune(
    samples: &[f32],
    curve: &[f32],
    tunes: &[Tune],
    mut progress: impl FnMut(f32) -> bool,
) -> Option<Arc<[f32]>> {
    let frames = samples.len() / 2;
    let in_order = tunes.windows(2).all(|pair| pair[0].to <= pair[1].from);
    let is_valid = samples.len().is_multiple_of(2)
        && curve.len() == frames / HOP
        && in_order
        && tunes.iter().all(|tune| tune.is_valid(frames as u64));
    if !is_valid || !progress(0.0) {
        return None;
    }
    let mut result = allocate(frames, samples, &mut |p| progress(0.1 * p))?;
    let out = Arc::get_mut(&mut result)?;
    if tunes.iter().any(Tune::bends) {
        let mono = mono(samples);
        let kernel = Kernel::new();
        let bends = Bends::new(curve, tunes);
        let all = runs(curve);
        let mut regions: Vec<Range<usize>> = Vec::new();
        for note in tunes.iter().filter(|n| n.bends()) {
            if let Some(last) = regions.last_mut()
                && last.end == note.from as usize
            {
                last.end = note.to as usize;
            } else {
                regions.push(note.from as usize..note.to as usize);
            }
        }
        for (i, run) in all.iter().enumerate() {
            if !progress(0.1 + 0.85 * i as f32 / all.len() as f32) {
                return None;
            }
            if run.clone().any(|hop| bends.is_bent(hop)) {
                let marks = marks(&mono, curve, run);
                // Only touching edits share a pulse train. A dry neighbour
                // must start on its original sample, even in a single breath.
                let first = regions.partition_point(|r| r.end <= run.start * HOP);
                for r in regions[first..]
                    .iter()
                    .take_while(|r| r.start < run.end * HOP)
                {
                    let begin = marks.partition_point(|&m| m < r.start as f64);
                    let end = marks.partition_point(|&m| m < r.end as f64);
                    bend(samples, out, &marks[begin..end], run, &bends, &kernel);
                }
            }
        }
    }
    for group in tunes.chunk_by(|a, b| a.to == b.from && a.gain != 0. && b.gain != 0.) {
        if group[0].gain != 0. {
            apply_gain(out, group);
            if !progress(0.97) {
                return None;
            }
        }
    }
    progress(1.0).then_some(result)
}

// Smooth the gain over 5 ms on either side of a cut. A moving average
// also covers several very short notes without introducing extra steps.
fn apply_gain(out: &mut [f32], group: &[Tune]) {
    const RADIUS: usize = 5 * MS;
    const WIDTH: usize = 2 * RADIUS + 1;
    let first = &group[0];
    let last = &group[group.len() - 1];
    let factor = |note: &Tune| 10f64.powf(f64::from(note.gain) / 20.);
    let levels = group
        .iter()
        .flat_map(|n| std::iter::repeat_n(factor(n), (n.to - n.from) as usize));
    let mut window = std::iter::repeat_n(factor(first), RADIUS)
        .chain(levels)
        .chain(std::iter::repeat(factor(last)));
    let leaving = window.clone();
    let mut sum = window.by_ref().take(WIDTH).sum::<f64>();
    let part = &mut out[2 * first.from as usize..2 * last.to as usize];
    let end = part.len() / 2 - 1;
    let frames = part.as_chunks_mut::<2>().0;
    for (i, (frame, (old, new))) in frames.iter_mut().zip(leaving.zip(window)).enumerate() {
        // Fade to unity entirely inside the edited interval.
        let mix = i.min(end - i).min(RADIUS) as f64 / RADIUS as f64;
        let gain = (1. + (sum / WIDTH as f64 - 1.) * mix) as f32;
        for x in frame {
            *x *= gain;
        }
        sum += new - old;
    }
}

/// For every value of the curve: what changes there, in cents.
struct Bends {
    pitch: Vec<f32>,
    formant: Vec<f32>,
}

impl Bends {
    fn new(curve: &[f32], tunes: &[Tune]) -> Self {
        let mut offset = vec![0f32; curve.len()];
        let mut formant = vec![0f32; curve.len()];
        let mut vibrato = vec![0f32; curve.len()];
        let mut around = vec![0f32; curve.len()];
        for tune in tunes.iter().filter(|tune| tune.bends()) {
            let part = tune.hops(curve.len());
            let length = (part.len() as f32 - 1.0).max(1.0);
            for (i, hop) in part.clone().enumerate() {
                let x = i as f32 / length;
                let (left, right) = ((1.0 - 2.0 * x).max(0.0), (2.0 * x - 1.0).max(0.0));
                // Level where it meets the middle.
                let drift = tune.drift_in * left * left + tune.drift_out * right * right;
                offset[hop] = tune.shift + drift;
                formant[hop] = tune.formant;
                vibrato[hop] = tune.vibrato - 1.0;
            }
            if tune.vibrato != 1.0 {
                shake(curve, &part, &mut around[part.clone()]);
            }
        }
        for run in runs(curve) {
            for values in [&mut offset, &mut formant, &mut vibrato] {
                soften(&mut values[run.clone()]);
            }
        }
        let pitch = (offset.iter().zip(&vibrato).zip(&around))
            .map(|((offset, vibrato), around)| offset + vibrato * around)
            .collect();
        Self { pitch, formant }
    }

    fn is_bent(&self, hop: usize) -> bool {
        self.pitch[hop] != 0.0 || self.formant[hop] != 0.0
    }

    /// Pitch and formant at a frame, if there is anything to change.
    fn at(&self, frame: f64, run: &Range<usize>) -> Option<(f64, f64)> {
        let last = run.end - 1;
        let x = (frame / HOP as f64).clamp(run.start as f64, last as f64);
        let i = x as usize;
        let next = (i + 1).min(last);
        if !self.is_bent(i) && !self.is_bent(next) {
            return None;
        }
        let between = |values: &[f32]| {
            let (a, b) = (f64::from(values[i]), f64::from(values[next]));
            a + (b - a) * x.fract()
        };
        Some((between(&self.pitch), between(&self.formant)))
    }
}

/// Lets a step take 20 ms.
fn soften(values: &mut [f32]) {
    let old = values.to_vec();
    for (i, value) in values.iter_mut().enumerate() {
        let part = &old[i.saturating_sub(2)..(i + 3).min(old.len())];
        if part.iter().any(|x| *x != part[0]) {
            *value = part.iter().sum::<f32>() / part.len() as f32;
        }
    }
}

/// What in this part of the curve is faster than a drift: vibrato, and the small
/// uncertainty of every voice. Taken against straight lines through 320 ms.
fn shake(curve: &[f32], part: &Range<usize>, out: &mut [f32]) {
    const HALF: isize = 32;
    let centre = f64::from(centre(curve, part));
    for (i, out) in out.iter_mut().enumerate() {
        let own = curve[part.start + i];
        if own.is_nan() {
            continue;
        }
        // Near the ends the window stays inside: half of one would take a part
        // of the vibrato for a drift.
        let middle = (i as isize).min(part.len() as isize - 1 - HALF).max(HALF);
        let here = (i as isize - middle) as f64 / HALF as f64;
        let mut sums = [0f64; 5];
        for d in -HALF..=HALF {
            let Some(y) = curve[part.clone()].get((middle + d) as usize) else {
                continue;
            };
            let y = f64::from(*y);
            // The way from one tone to the next is no vibrato.
            if y.is_nan() || (y - centre).abs() > 250.0 {
                continue;
            }
            let d = d as f64 / HALF as f64;
            let w = 0.5 + 0.5 * (std::f64::consts::PI * d * 0.97).cos();
            let d = d - here;
            for (sum, x) in sums.iter_mut().zip([1.0, d, d * d, y, d * y]) {
                *sum += w * x;
            }
        }
        let [n, x, xx, y, xy] = sums;
        let room = n * xx - x * x;
        if room > 1e-3 * n * n {
            *out = (f64::from(own) - (xx * y - x * xy) / room) as f32;
        } else if n > 0.0 {
            *out = (f64::from(own) - y / n) as f32;
        }
    }
}

/// One mark for every period of a run, always at the same place of the pulse.
fn marks(mono: &[f32], curve: &[f32], run: &Range<usize>) -> Vec<f64> {
    let period = |frame: f64| {
        let hop = (frame / HOP as f64).round().max(0.0) as usize;
        let cents = f64::from(curve[hop.clamp(run.start, run.end - 1)]);
        48_000.0 / (440.0 * ((cents - 6900.0) / 1200.0).exp2())
    };
    let first = ((run.start * HOP) as f64 - 0.5 * HOP as f64).max(0.0);
    let last = ((run.end * HOP) as f64 - 0.5 * HOP as f64).min(mono.len() as f64 - 1.0);
    // Begin at the strongest pulse, where it is clearest.
    let strongest = (first as usize..=last as usize)
        .max_by(|&a, &b| finite(mono[a]).abs().total_cmp(&finite(mono[b]).abs()));
    let Some(strongest) = strongest else {
        return Vec::new();
    };
    let walk = |sign: f64| {
        let mut marks = Vec::new();
        let mut at = strongest as f64;
        loop {
            let next = follow(mono, at, sign * period(at + 0.5 * sign * period(at)));
            if next < first || next > last {
                return marks;
            }
            marks.push(next);
            at = next;
        }
    };
    let mut marks = walk(-1.0);
    marks.reverse();
    marks.push(strongest as f64);
    marks.extend(walk(1.0));
    marks
}

/// The place about `step` away from a mark that looks most like it.
fn follow(mono: &[f32], mark: f64, step: f64) -> f64 {
    let from = mark.round() as isize;
    let half = (0.75 * step.abs()) as isize;
    let reach = (0.1 * step.abs()).ceil() as isize + 1;
    let expected = (mark + step).round() as isize;
    let get = |i: isize| mono.get(i as usize).map_or(0.0, |x| finite(*x));
    let alike = |to: isize| {
        let (mut product, mut energy) = (0f32, 1e-9f32);
        for i in -half..=half {
            let (a, b) = (get(from + i), get(to + i));
            product += a * b;
            energy += a * a + b * b;
        }
        product / energy
    };
    let values: Vec<f32> = (expected - reach..=expected + reach).map(alike).collect();
    let best = (1..values.len() - 1)
        .filter(|&i| values[i] >= values[i - 1] && values[i] >= values[i + 1])
        .max_by(|&a, &b| values[a].total_cmp(&values[b]));
    let Some(i) = best.filter(|&i| values[i] > 0.2) else {
        return mark + step;
    };
    let near = [values[i - 1], values[i], values[i + 1]];
    let exact = (expected - reach + i as isize) as f64 + super::pitch::peak(near);
    // From the rounded mark to the rounded place: put the fraction back.
    exact + (mark - from as f64)
}

/// Keep the first and last pulse in phase with the recording. Simply
/// crossfading to a dry note can cancel a voice half a period out of phase.
fn bend(
    samples: &[f32],
    out: &mut [f32],
    marks: &[f64],
    run: &Range<usize>,
    bends: &Bends,
    kernel: &Kernel,
) {
    if marks.len() < 3 {
        return;
    }
    let start = marks[0];
    let end = marks[marks.len() - 1];
    let settings = |at: f64| {
        let (cents, formant) = bends.at(at, run).unwrap_or_default();
        let distance = (at - start).min(end - at);
        let amount = 1. - f64::from(fade(distance / (20 * MS) as f64));
        (
            (amount * cents / 1200.).exp2(),
            (amount * formant / 1200.).exp2(),
        )
    };
    let mut pulses = vec![start];
    let mut at = start;
    loop {
        let next = at + period_at(marks, at) / settings(at).0;
        if next >= end {
            if next - end < end - at {
                pulses.push(next);
            }
            break;
        }
        pulses.push(next);
        at = next;
    }
    if pulses.len() < 3 {
        return;
    }
    // Distribute the fractional period over the phrase. The slope of
    // the correction vanishes at both ends, so the pitch meets the dry voice.
    let last = pulses[pulses.len() - 1];
    let range = start.ceil() as usize..end.ceil() as usize;
    out[2 * range.start..2 * range.end].fill(0.);
    let mut near = 0;
    for at in pulses {
        let t = (at - start) / (last - start);
        let at = at + (end - last) * t * t * (3. - 2. * t);
        while near + 1 < marks.len() && marks[near + 1] - at <= at - marks[near] {
            near += 1;
        }
        let gap = |i: usize| marks[i + 1] - marks[i];
        let (ratio, speed) = settings(at);
        let grain = Grain {
            from: marks[near],
            to: at,
            left: gap(near.saturating_sub(1)),
            right: gap(near.min(marks.len() - 2)),
            gain: ratio.sqrt().recip() as f32,
            speed,
        };
        grain.add(samples, out, kernel, &range);
    }
}

/// The period around a frame, without steps from mark to mark.
fn period_at(marks: &[f64], at: f64) -> f64 {
    let last = marks.len() - 2;
    let middle = |i: usize| 0.5 * (marks[i] + marks[i + 1]);
    let gap = |i: usize| marks[i + 1] - marks[i];
    let i = marks.partition_point(|m| *m <= at).clamp(1, last + 1) - 1;
    let other = if at < middle(i) {
        i.saturating_sub(1)
    } else {
        (i + 1).min(last)
    };
    if other == i {
        return gap(i);
    }
    let part = (at - middle(i)) / (middle(other) - middle(i));
    gap(i) + (gap(other) - gap(i)) * part.clamp(0.0, 1.0)
}

/// 1 at the mark, 0 a whole period away.
fn fade(x: f64) -> f32 {
    (0.5 + 0.5 * (std::f64::consts::PI * x.clamp(0.0, 1.0)).cos()) as f32
}

struct Grain {
    from: f64,
    to: f64,
    left: f64,
    right: f64,
    gain: f32,
    speed: f64,
}

impl Grain {
    fn add(&self, samples: &[f32], out: &mut [f32], kernel: &Kernel, range: &Range<usize>) {
        // Shorter by as much as it plays faster, so that it stays two periods.
        let (left, right) = (self.left / self.speed, self.right / self.speed);
        let first = (self.to - left).ceil().max(0.0) as usize;
        let last = ((self.to + right).floor() as usize).min(range.end - 1);
        for i in first.max(range.start)..=last {
            let t = i as f64 - self.to;
            let x = if t < 0.0 { -t / left } else { t / right };
            let gain = self.gain * fade(x);
            let frame = kernel.read(samples, self.from + t * self.speed);
            out[2 * i] += gain * frame[0];
            out[2 * i + 1] += gain * frame[1];
        }
    }
}

/// Reads the sound between two frames.
struct Kernel(Vec<[f32; 2 * Self::HALF]>);

impl Kernel {
    const HALF: usize = 12;
    const STEPS: usize = 512;

    fn new() -> Self {
        let sinc = |x: f64| {
            let angle = std::f64::consts::PI * x;
            if x == 0.0 { 1.0 } else { angle.sin() / angle }
        };
        let row = |step: usize| {
            let part = step as f64 / Self::STEPS as f64;
            let mut row = std::array::from_fn(|i| {
                let x = i as f64 - (Self::HALF - 1) as f64 - part;
                let window = (std::f64::consts::FRAC_PI_2 * x / Self::HALF as f64).cos();
                (sinc(x) * window * window) as f32
            });
            let sum: f32 = row.iter().sum();
            row.iter_mut().for_each(|x| *x /= sum);
            row
        };
        Self((0..=Self::STEPS).map(row).collect())
    }

    fn read(&self, samples: &[f32], at: f64) -> [f32; 2] {
        // What is moved by whole frames must not be read between two of them.
        let at = (at * 65_536.0).round() / 65_536.0;
        let whole = at.floor();
        let part = (at - whole) * Self::STEPS as f64;
        let (step, rest) = (part as usize, part.fract() as f32);
        let frame = |i: isize| {
            let i = 2 * i as usize;
            (samples.get(i..i + 2)).map_or([0.0; 2], |f| [finite(f[0]), finite(f[1])])
        };
        if step == 0 && rest < 1e-6 {
            return frame(whole as isize);
        }
        let (a, b) = (&self.0[step], &self.0[(step + 1).min(Self::STEPS)]);
        let mut sum = [0f32; 2];
        for i in 0..2 * Self::HALF {
            let weight = a[i] + (b[i] - a[i]) * rest;
            let [l, r] = frame(whole as isize + i as isize - (Self::HALF as isize - 1));
            sum[0] += weight * l;
            sum[1] += weight * r;
        }
        sum
    }
}
