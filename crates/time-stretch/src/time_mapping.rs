//! Map audio spans through Flex markers.

use super::{
    Arc, BLOCK, MS, Method, Point, Stretch, allocate, attacks, finite, moss_process, moss_seek,
    stretch, transients,
};

#[derive(Clone, Copy)]
struct Knot {
    frame: usize,
    out: f64,
    /// Not merely an edge of the file.
    marked: bool,
}

// Include the intersections with the file edges, even if both markers are
// outside. Form the weighted sum before converting to floating point so
// opposite shifts near the limits of i64 don't lose the low bits.
fn edge(points: &[Point], frame: usize, output: impl Fn(f64) -> f64) -> Knot {
    let i = points.partition_point(|p| p.frame < frame as i64);
    let x = frame as i128;
    let position = match (points[..i].last(), points.get(i)) {
        (Some(a), Some(b)) => {
            let left = i128::from(b.frame) - x;
            let right = x - i128::from(a.frame);
            (i128::from(a.heard_at) * left + i128::from(b.heard_at) * right) as f64
                / (left + right) as f64
        }
        (Some(p), None) | (None, Some(p)) => {
            (x + i128::from(p.heard_at) - i128::from(p.frame)) as f64
        }
        _ => frame as f64,
    };
    Knot {
        frame,
        out: output(position),
        marked: points.get(i).is_some_and(|p| p.frame == frame as i64),
    }
}

#[derive(Clone, Copy)]
struct Span {
    a: Knot,
    b: Knot,
    // Interpolate on the absolute output clock. Subtracting the origin
    // first can round a hit exactly halfway between frames the other way.
    origin: f64,
}

impl Span {
    fn out_at(self, frame: usize) -> f64 {
        let fraction = (frame - self.a.frame) as f64 / (self.b.frame - self.a.frame) as f64;
        self.a.out + (self.b.out - self.a.out) * fraction
    }

    // Where the slicer puts an attack. Close to a marker it is the one that
    // the marker holds, as another microphone has heard it, or one of a flam.
    // It keeps its distance there. Further away the map holds exactly, and
    // what lies between stays in its order.
    fn cut_at(self, frame: usize, several: bool) -> f64 {
        let recorded = (self.b.frame - self.a.frame) as f64;
        let heard = self.b.out - self.a.out;
        // When the two protected intervals overlap, keep the offset to the
        // nearer marker as far as the available output permits.
        let near = if several && heard < recorded {
            // Leave room between cuts. Otherwise both attacks can land on
            // the midpoint and the first one will have no samples to play.
            heard / 4.
        } else {
            recorded.min(heard) / 2.
        };
        let near = near.min(EDGE as f64);
        let ratio = heard / recorded;
        let far = (2. * near / ratio.min(1.)).min(recorded / 2.);
        let at = |distance: f64| {
            if distance <= near {
                distance
            } else if distance < far {
                near + (distance - near) / (far - near) * (far * ratio - near)
            } else {
                distance * ratio
            }
        };
        let from_a = (frame - self.a.frame) as f64;
        let to_b = (self.b.frame - frame) as f64;
        if self.a.marked && from_a < far {
            self.a.out + at(from_a)
        } else if self.b.marked && to_b < far {
            self.b.out - at(to_b)
        } else {
            self.out_at(frame)
        }
    }

    fn dry(self) -> bool {
        self.b.out - self.a.out == (self.b.frame - self.a.frame) as f64
    }

    // Clip on the output clock. No work or storage for off-screen time,
    // however far the first or last marker was dragged.
    fn clip(self, length: usize) -> ((usize, usize), (usize, usize)) {
        let at = |k: Knot| {
            let y = k.out.clamp(self.origin, self.origin + length as f64);
            let x = if y == k.out {
                k.frame
            } else {
                let ratio = (y - self.a.out) / (self.b.out - self.a.out);
                self.a.frame
                    + ((self.b.frame - self.a.frame) as f64 * ratio.clamp(0., 1.)).round() as usize
            };
            (x, (y.round() - self.origin) as usize)
        };
        (at(self.a), at(self.b))
    }
}

/// Render a strictly increasing map of 48 kHz stereo frames, then apply
/// global speed (0.25 to 4). Outside the markers the map only shifts.
/// Returns round(input frames / speed) frames, padded or trimmed at either
/// end. Returns None on cancellation, invalid arguments or vocoder failure.
/// Like stretch, this belongs on a worker thread.
pub fn warp(
    samples: &[f32],
    points: &[Point],
    speed: f64,
    method: Method,
    progress: impl FnMut(f32) -> bool,
) -> Option<Arc<[f32]>> {
    warp_at(samples, points, 0, speed, method, progress)
}

/// Like [`warp`] for a slice beginning at file frame `start`. Both sides
/// of each point are relative to the slice. Round on the file clock so
/// that trimming a region at a fractional tempo cannot move a hit.
pub fn warp_at(
    samples: &[f32],
    points: &[Point],
    start: usize,
    speed: f64,
    method: Method,
    mut progress: impl FnMut(f32) -> bool,
) -> Option<Arc<[f32]>> {
    if start == 0 && points.is_empty() && (method == Method::Polyphonic || speed == 1.) {
        return stretch(samples, speed, progress);
    }
    if !(0.25..=4.).contains(&speed) || !samples.len().is_multiple_of(2) || !progress(0.) {
        return None;
    }
    for (i, pair) in points.windows(2).enumerate() {
        if pair[0].frame >= pair[1].frame
            || pair[0].heard_at >= pair[1].heard_at
            || (i % BLOCK == 0 && !progress(0.))
        {
            return None;
        }
    }
    let frames = samples.len() / 2;
    let origin = (start as f64 / speed).round();
    let output = |frame: f64| (start as f64 + frame) / speed;
    let length = (output(frames as f64).round() - origin) as usize;
    if length == 0 {
        return progress(1.).then(Arc::default);
    }
    let first = edge(points, 0, output);
    let last = edge(points, frames, output);
    let inner = &points[points.partition_point(|p| p.frame <= 0)
        ..points.partition_point(|p| p.frame < frames as i64)];
    let spans = || {
        let mut a = first;
        inner
            .iter()
            .map(|p| Knot {
                frame: p.frame as usize,
                out: output(p.heard_at as f64),
                marked: true,
            })
            .chain([last])
            .map(move |b| {
                let span = Span { a, b, origin };
                a = b;
                span
            })
    };
    let mut result = allocate(length, &[], &mut |p| progress(0.05 * p))?;
    let out = Arc::get_mut(&mut result)?;
    let mut vocoder = None;
    for span in spans() {
        let ((start, from), (end, to)) = span.clip(length);
        let mut poll = |p: f32| {
            progress(
                (0.05
                    + 0.9 * (from as f64 + f64::from(p.clamp(0., 1.)) * (to - from) as f64)
                        / length as f64) as f32,
            )
        };
        if !poll(0.) {
            return None;
        }
        if span.dry() {
            drain(&mut vocoder, samples, out, &mut poll)?;
            if to > from {
                copy(
                    &samples[2 * start..2 * end],
                    &mut out[2 * from..2 * to],
                    &mut poll,
                )?;
            }
        } else if method == Method::Slicing {
            if to > from {
                slice(span, samples, out, &mut poll)?;
            }
        } else if to > from || (span.a.out >= origin && span.b.out <= origin + length as f64) {
            if vocoder.is_none() {
                vocoder = Some(Vocoder::new(samples, start, from)?);
            }
            vocoder
                .as_mut()?
                .process(samples, out, end, to, &mut poll)?;
        }
    }
    drain(&mut vocoder, samples, out, &mut |_| progress(0.95))?;
    if method == Method::Polyphonic {
        restore(samples, out, spans(), &mut progress)?;
    }
    progress(1.).then_some(result)
}

fn copy(src: &[f32], out: &mut [f32], poll: &mut impl FnMut(f32) -> bool) -> Option<()> {
    let length = out.len();
    for (i, block) in out.chunks_mut(2 * BLOCK).enumerate() {
        let at = i * 2 * BLOCK;
        for (x, &s) in block.iter_mut().zip(&src[at..]) {
            *x = finite(s);
        }
        if !poll((at + block.len()) as f32 / length as f32) {
            return None;
        }
    }
    Some(())
}

const HALF: usize = BLOCK / 2;

struct Vocoder {
    state: Stretch,
    start: usize,
    input: usize,
    pos: usize,
}

impl Vocoder {
    fn new(samples: &[f32], input: usize, start: usize) -> Option<Self> {
        // The analysis window is centred on the marker. Supply real sound
        // on both sides; only pad if the file itself is too short.
        let mut lead = [0.; 2 * BLOCK];
        let left = input.min(HALF);
        let right = (samples.len() / 2 - input).min(HALF);
        lead[2 * (HALF - left)..2 * (HALF + right)]
            .copy_from_slice(&samples[2 * (input - left)..2 * (input + right)]);
        let mut ahead = 0;
        // SAFETY: seek copies BLOCK stereo pairs and writes the lookahead.
        let ptr = unsafe { moss_seek(lead.as_ptr(), BLOCK, 1., 0., &mut ahead) };
        if ptr.is_null() {
            return None;
        }
        let state = Stretch(ptr);
        (ahead as usize == BLOCK).then_some(Self {
            state,
            start,
            input,
            pos: start,
        })
    }

    fn process(
        &mut self,
        samples: &[f32],
        out: &mut [f32],
        end: usize,
        to: usize,
        poll: &mut impl FnMut(f32) -> bool,
    ) -> Option<()> {
        let (start, from) = (self.input, self.pos);
        let hop = if end > start {
            ((4 * BLOCK) as f64 * (to - from) as f64 / (end - start) as f64) as usize
        } else {
            BLOCK
        };
        let mut discard = [0.; 2 * HALF];
        while self.pos < to || self.input < end {
            let mut next = to.min(self.pos + hop.clamp(1, BLOCK));
            if self.pos < self.start + HALF {
                next = next.min(self.start + HALF);
            }
            let target = if next == to {
                end
            } else {
                start
                    + ((end - start) as f64 * (next - from) as f64 / (to - from) as f64).round()
                        as usize
            };
            // A steep segment can consume minutes in one output frame.
            // Bound the work in each call, including a zero-output hop.
            let take = (target - self.input).min(4 * BLOCK);
            let count = if self.input + take < target {
                0
            } else {
                next - self.pos
            };
            let dest = if self.pos < self.start + HALF {
                &mut discard[..2 * count]
            } else {
                let at = 2 * (self.pos - HALF);
                &mut out[at..at + 2 * count]
            };
            let src = &samples[2 * (self.input + HALF).min(samples.len() / 2)..];
            // SAFETY: Unique state, src has the supplied stereo length and
            // zero padding is handled by Input. dest holds count pairs.
            let ok = unsafe {
                moss_process(
                    self.state.0,
                    src.as_ptr(),
                    src.len() / 2,
                    take as i32,
                    dest.as_mut_ptr(),
                    count as i32,
                )
            };
            if !ok {
                return None;
            }
            for x in dest {
                *x = finite(*x);
            }
            self.input += take;
            self.pos += count;
            if !poll((self.pos - from) as f32 / (to - from).max(1) as f32) {
                return None;
            }
        }
        Some(())
    }
}

fn drain(
    vocoder: &mut Option<Vocoder>,
    samples: &[f32],
    out: &mut [f32],
    poll: &mut impl FnMut(f32) -> bool,
) -> Option<()> {
    if let Some(mut v) = vocoder.take() {
        v.process(samples, out, v.input + HALF, v.pos + HALF, &mut |_| {
            poll(0.)
        })?;
    }
    Some(())
}

// Wait for the vocoder to drain before touching the delayed output.
fn restore(
    samples: &[f32],
    out: &mut [f32],
    spans: impl Iterator<Item = Span>,
    progress: &mut impl FnMut(f32) -> bool,
) -> Option<()> {
    let length = out.len() / 2;
    let mut left = 0;
    let mut prev_end = 0;
    let mut prev_to = 0;
    for span in spans {
        let ((start, from), (end, to)) = span.clip(length);
        let mut poll = |p: f32| {
            let pos = from as f64 + f64::from(p) * (to - from) as f64;
            progress((0.95 + 0.05 * pos / length as f64) as f32)
        };
        if !poll(0.) {
            return None;
        }
        let n = if span.dry() {
            0
        } else {
            (end - start).min(to - from)
        };
        if n > 0 {
            // Round the absolute position once, just as for a marked hit.
            let frame = |i| {
                let at = (span.out_at(start + i).round() - span.origin) as usize;
                at.clamp(from, to) - from
            };
            attacks(
                &samples[2 * start..2 * end],
                &mut out[2 * from..2 * to],
                frame,
                false,
                &mut poll,
            )?;
        }
        let right = n.div_ceil(2).min(EDGE);
        if left + right > 0 {
            let centre = if right == 0 { prev_end } else { start };
            protect(
                &samples[2 * (centre - left)..2 * (centre + right)],
                &mut out[2 * (from - left)..2 * (from + right)],
                left,
            );
        }
        left = (n / 2).min(EDGE);
        prev_end = end;
        prev_to = to;
    }
    if left > 0 {
        protect(
            &samples[2 * (prev_end - left)..2 * prev_end],
            &mut out[2 * (prev_to - left)..2 * prev_to],
            left,
        );
    }
    Some(())
}

const EDGE: usize = 20 * MS;

// At copied borders crossfade the entire waveform, inside the edit. At
// internal markers restore just the attack: keep the vocoder's bass phase
// continuous by subtracting a centred 1 ms average from the correction.
fn protect(src: &[f32], out: &mut [f32], left: usize) {
    let n = src.len() / 2;
    let internal = left > 0 && left < n && src[..2 * left].iter().any(|x| x.abs() > 1e-6);
    for ch in 0..2 {
        let mut sum = [0f64; 2 * EDGE + 1];
        if internal {
            for i in 0..n {
                let j = 2 * i + ch;
                sum[i + 1] = sum[i] + f64::from(finite(src[j])) - f64::from(out[j]);
            }
        }
        for i in 0..n {
            let (distance, width) = if i < left {
                (left - 1 - i, left)
            } else {
                (i - left, n - left)
            };
            let wet = smooth(distance.saturating_sub(width / 2), width - width / 2);
            let j = 2 * i + ch;
            let mut dry = finite(src[j]);
            if internal {
                let a = i.saturating_sub(MS / 2);
                let b = n.min(i + MS / 2 + 1);
                dry -= ((sum[b] - sum[a]) / (b - a) as f64) as f32;
            }
            out[j] = blend(dry, out[j], wet);
        }
    }
}

fn smooth(i: usize, n: usize) -> f32 {
    let x = i as f32 / n as f32;
    x * x * (3. - 2. * x)
}

fn blend(a: f32, b: f32, mix: f32) -> f32 {
    finite(finite(a) * (1. - mix) + finite(b) * mix)
}

// Cut at the markers even if they aren't attacks. Look on both sides for
// competing transients, without scanning the rest of a long unedited take.
fn slice(
    span: Span,
    samples: &[f32],
    out: &mut [f32],
    poll: &mut impl FnMut(f32) -> bool,
) -> Option<()> {
    let a = span.a.frame;
    let b = span.b.frame;
    let left = a.saturating_sub(45 * MS) / MS * MS;
    let right = (b + 32 * MS).min(samples.len() / 2);
    let hits = transients(&samples[2 * left..2 * right], |p| poll(0.4 * p))?;
    let mut start = a;
    let mut from = (span.a.out.round() - span.origin) as i128;
    let cuts = hits
        .iter()
        .map(|h| left + h.frame as usize)
        .filter(|&x| x > a && x < b);
    let several = cuts.clone().nth(1).is_some();
    for end in cuts.chain([b]) {
        let at = if end == b {
            span.b.out
        } else {
            span.cut_at(end, several)
        };
        let to = (at.round() - span.origin) as i128;
        let len = (out.len() / 2) as i128;
        let lo = from.clamp(0, len);
        let hi = to.clamp(0, len);
        if hi > lo {
            let dest = &mut out[2 * lo as usize..2 * hi as usize];
            let input = &samples[2 * start..2 * end];
            let mut done = 0;
            let size = dest.len();
            for chunk in dest.chunks_mut(2 * BLOCK) {
                piece(input, chunk, lo - from + (done / 2) as i128, to - from);
                done += chunk.len();
                let pos = (start - a) as f32 + (end - start) as f32 * done as f32 / size as f32;
                if !poll(0.4 + 0.6 * pos / (b - a) as f32) {
                    return None;
                }
            }
        } else if !poll(0.4 + 0.6 * (end - a) as f32 / (b - a) as f32) {
            return None;
        }
        (start, from) = (end, to);
    }
    Some(())
}

fn piece(src: &[f32], dest: &mut [f32], offset: i128, length: i128) {
    let frames = src.len() / 2;
    // Reflect at most the last 40 ms. Exclude the leading attack even
    // when two adjacent cuts leave almost nothing to ring out.
    let tail = frames.saturating_sub(10 * MS).clamp(1, 40 * MS);
    let fade = (length / 2).min((frames / 2).min(6 * MS) as i128);
    for (i, pair) in dest.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let at = offset + i as i128;
        let remaining = length - at;
        let (index, gain) = if at < frames as i128 {
            (at as usize, 1.)
        } else {
            let gap = at - frames as i128;
            let phase = (gap % (2 * tail) as i128) as usize;
            let back = phase.min(2 * tail - 1 - phase);
            let gain = (-3. * gap as f32 / (150 * MS) as f32).exp();
            (frames - 1 - back, gain)
        };
        for ch in 0..2 {
            let x = finite(src[2 * index + ch]) * gain;
            // Approach the next cut along its original lead-in, entirely
            // before the attack. This also joins two phases of a held note.
            pair[ch] = if length != frames as i128 && remaining <= fade {
                let y = src[2 * (frames - remaining as usize) + ch];
                blend(y, x, smooth(remaining as usize - 1, fade as usize))
            } else {
                x
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_markers_keep_the_delay_to_the_nearer_microphone_hit() {
        let points = [
            Point {
                frame: 4000,
                heard_at: 4000,
            },
            Point {
                frame: 4800,
                heard_at: 5200,
            },
        ];
        for (at, wanted) in [(4300, 4300), (4500, 4900)] {
            let mut input = vec![0.; 2 * 12000];
            input[2 * at] = 1.;
            let out = warp(&input, &points, 1., Method::Slicing, |_| true).unwrap();
            assert_eq!(out[2 * wanted], 1., "attack at {at}");
        }
    }

    #[test]
    fn squeezing_a_long_span_keeps_separate_attacks() {
        let mut input = vec![0.; 2 * 12000];
        input[2 * 6000] = 1.;
        input[2 * 8400] = 1.;
        let points = [
            Point {
                frame: 4800,
                heard_at: 4800,
            },
            Point {
                frame: 9600,
                heard_at: 6000,
            },
        ];
        let out = warp(&input, &points, 1., Method::Slicing, |_| true).unwrap();
        assert_eq!(out.iter().filter(|x| **x == 1.).count(), 2);
    }

    #[test]
    fn an_explicit_marker_at_the_file_edge_holds_the_first_attack() {
        let mut input = vec![0.; 2 * 12000];
        input[2 * 480] = 1.;
        let points = [0, 4800].map(|frame| Point {
            frame,
            heard_at: frame * 3 / 2,
        });
        let out = warp(&input, &points, 1., Method::Slicing, |_| true).unwrap();
        assert_eq!(out[2 * 480], 1.);
    }

    #[test]
    fn an_unmarked_attack_rounds_once_at_the_output_rate() {
        let mut input = vec![0.; 2 * 12_000];
        input[2 * 3002] = 1.;
        let points = [1000, 11_000].map(|frame| Point {
            frame,
            heard_at: frame,
        });
        for method in [Method::Slicing, Method::Polyphonic] {
            let out = warp(&input, &points, 0.75, method, |_| true).unwrap();
            let at = (3002f64 / 0.75).round() as usize;
            assert_eq!(out[2 * at], 1., "{method:?}");
            assert_eq!(out[2 * at + 1], 0.);
        }
    }
}
