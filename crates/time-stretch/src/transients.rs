//! Detect transients and recommend stretch methods.

use super::{MS, Method, finite};

/// A new sound stands out against the mean of so many milliseconds.
const BASELINE_MS: usize = 12;
/// What is so much stronger after such a pause (14 dB) is a hit of its own, although the quiet note
/// in front of it still rings. Less is the next stroke of a clap, which stays in one piece.
const PAUSE_MS: usize = 5;
const MUCH_STRONGER: f32 = 5.;
/// What rises for longer has no clear start. It is also less than the 20 ms
/// within which a Flex marker holds a hit, so an older marker still does.
const MAX_ATTACK_LEAD: usize = 15 * MS;

/// A peak in the sound where something is struck.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transient {
    /// Just before the attack begins to rise, so a cut here keeps it whole.
    pub frame: u64,
    /// Just before its strongest moment, at most 15 ms later. Up to 0.2.14, Moss
    /// has put its markers and cuts here.
    pub loudest: u64,
    /// Relative to the strongest attack in the file (0 to 1).
    pub strength: f32,
}

impl Transient {
    /// Where it counts in a region with these edges. If one of them cuts through the attack, that
    /// is the loudest moment, so only one side has it. Up to 0.2.14, Moss has cut regions there,
    /// and they keep their first hit.
    pub fn place_between(&self, edges: &[i64]) -> i64 {
        let (frame, loudest) = (self.frame as i64, self.loudest as i64);
        let cuts = |&edge: &i64| frame < edge && edge <= loudest;
        if edges.iter().any(cuts) {
            loudest
        } else {
            frame
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Level {
    high: f64,
    full: f64,
}

impl Level {
    fn max(self, other: Self) -> Self {
        Self {
            high: self.high.max(other.high),
            full: self.full.max(other.full),
        }
    }
}

/// The attack that goes on at the moment, from its first candidate. Noise can
/// lead into the body of a drum for 10 ms, with a stronger candidate in each.
struct Rise {
    start: u64,
    last: usize,
    strongest: f32,
    /// The loudest before it, so that the cycles of a low note do not count as the hit.
    floor: Level,
    peak: Level,
    quiet: usize,
    still: usize,
    has_paused: bool,
    /// Where it went on after its last pause, and how strong it was before.
    again: (u64, f32),
}

impl Rise {
    fn has_fallen(&mut self, now: Level) -> bool {
        // By 1 dB: the noise of a drum that rings goes up and down by less.
        if now.high > 1.25 * self.peak.high || now.full > 1.25 * self.peak.full {
            self.still = 0;
        } else {
            self.still += 1;
        }
        self.has_paused |= self.still >= PAUSE_MS;
        self.peak = self.peak.max(now);
        let is_down = |now: f64, floor: f64, peak: f64| now - floor <= 0.25 * (peak - floor);
        if is_down(now.high, self.floor.high, self.peak.high)
            && is_down(now.full, self.floor.full, self.peak.full)
        {
            self.quiet += 1;
        } else {
            self.quiet = 0;
        }
        self.quiet >= 4
    }

    fn go_on(&mut self, i: usize, hit: &Transient) {
        if self.has_paused {
            self.again = (hit.frame, self.strongest);
            (self.has_paused, self.still) = (false, 0);
        }
        if hit.strength > MUCH_STRONGER * self.again.1 {
            self.start = self.again.0;
        }
        self.strongest = self.strongest.max(hit.strength);
        self.last = i;
    }
}

fn level(audio: &[[f32; 2]], at: usize) -> Level {
    let mut sum = Level::default();
    if at >= audio.len() {
        return sum;
    }
    let mut previous = if at == 0 {
        [0.; 2]
    } else {
        audio[at - 1].map(finite)
    };
    for pair in audio.iter().skip(at).take(MS) {
        for ch in 0..2 {
            let x = finite(pair[ch]);
            sum.high += (f64::from(x) - f64::from(previous[ch])).powi(2);
            sum.full += f64::from(x).powi(2);
            previous[ch] = x;
        }
    }
    sum.high /= (2 * MS) as f64;
    sum.full /= (2 * MS) as f64;
    sum
}

// Look for a sudden rise in brightness over the preceding 12 ms. Measuring
// both channels separately also finds a hit hidden by phase cancellation.
fn onset(
    audio: &[[f32; 2]],
    at: usize,
    past: &[Level; BASELINE_MS],
    now: Level,
    next: Level,
) -> Option<Transient> {
    let high = past.iter().map(|l| l.high).sum::<f64>() / BASELINE_MS as f64;
    let full = past.iter().map(|l| l.full).sum::<f64>() / BASELINE_MS as f64;
    let rise = (now.high + next.high) * 0.5;
    let power = (now.full + next.full) * 0.5;
    // A short baseline also catches a quiet hit in a fast decay.
    let last_four = (1..=4).map(|i| past[(at / MS + BASELINE_MS - i) % BASELINE_MS]);
    let recent = last_four.clone().map(|v| v.high).sum::<f64>() / 4.;
    // A quiet snare under a fading hi-hat can raise the lower band alone.
    // Subtract the energy of the half-difference to estimate that band.
    let body = last_four.map(|v| v.full - v.high * 0.25).sum::<f64>() / 4.;
    let ghost = full < 0.003
        && power < 0.008
        && rise > recent * 0.9
        && power - rise * 0.25 > 3. * body + 0.00015
        && rise > 0.0002;
    let sharp = ghost
        || (high < 1e-8 && rise > 0.000001)
        || rise > 2.6 * high + 0.000035
        || (rise > 0.0001 + 2.7 * recent && rise > high * 0.5);
    // Let a soft vowel build up, but don't follow each cycle of vibrato.
    if !sharp && !(full < 0.00005 && power > 0.0001 + 10. * full) {
        return None;
    }
    let threshold = if sharp {
        (8. * high.min(rise / 3.) + 0.014 * rise).sqrt()
    } else {
        0.003
    };
    let edge = (at.saturating_sub(MS)..(at + 2 * MS).min(audio.len())).find(|&i| {
        (0..2).any(|c| {
            let prev = if sharp && i > 0 {
                finite(audio[i - 1][c])
            } else {
                0.
            };
            f64::from((finite(audio[i][c]) - prev).abs()) > threshold
        })
    })?;
    // A clean impulse needs no lead-in. Back up slightly in noise,
    // or to the first audible frame of a vowel emerging from silence.
    let jump = edge > 0
        && (0..2).any(|c| {
            let step = (audio[edge][c] - audio[edge - 1][c]).abs();
            f64::from(step) > 12. * high.sqrt() && step > 0.5
        });
    let lead = if !sharp {
        8 * MS
    } else if jump {
        0
    } else {
        MS / 4
    };
    let mut start = edge;
    while start > edge.saturating_sub(lead) && audio[start - 1].iter().any(|s| s.abs() > 1e-6) {
        start -= 1;
    }
    let energy = (rise - high).max(0.1 * rise) + (power - full).max(0.);
    Some(Transient {
        // Where there is noise and no silence, the lead of a soft sound says nothing.
        frame: if sharp { start } else { edge } as u64,
        loudest: start as u64,
        strength: energy.sqrt().min(f32::MAX as f64) as f32,
    })
}

/// Find attacks in interleaved stereo at 48 kHz. Hits are sorted by frame
/// and at least 30 ms apart.
/// Returns None for incomplete stereo frames or cancellation.
pub fn transients(samples: &[f32], progress: impl FnMut(f32) -> bool) -> Option<Vec<Transient>> {
    detect(samples, (30 * MS) as u64, progress)
}

fn detect(
    samples: &[f32],
    spacing: u64,
    mut progress: impl FnMut(f32) -> bool,
) -> Option<Vec<Transient>> {
    let (audio, remainder) = samples.as_chunks::<2>();
    if !remainder.is_empty() || !progress(0.) {
        return None;
    }
    let mut found: Vec<Transient> = Vec::new();
    let mut past = [Level::default(); BASELINE_MS];
    let mut next = level(audio, 0);
    let mut rise: Option<Rise> = None;
    let mut strongest = 0f32;
    for (i, at) in (0..audio.len()).step_by(MS).enumerate() {
        if i % 80 == 0 && !progress(0.95 * at as f32 / audio.len() as f32) {
            return None;
        }
        let now = next;
        next = level(audio, at + MS);
        if let Some(active) = &mut rise
            && (i - active.last >= BASELINE_MS || active.has_fallen(now))
        {
            rise = None;
        }
        let candidate = onset(audio, at, &past, now, next);
        let floor = past.into_iter().fold(Level::default(), Level::max);
        past[i % BASELINE_MS] = now;
        let Some(mut hit) = candidate else {
            continue;
        };
        let active = rise.get_or_insert(Rise {
            start: hit.frame,
            last: i,
            strongest: 0.,
            floor,
            peak: now.max(floor),
            quiet: 0,
            still: 0,
            has_paused: false,
            again: (hit.frame, 0.),
        });
        active.go_on(i, &hit);
        strongest = strongest.max(hit.strength);
        // Choose the same hits even when their cuts move. Check spacing
        // again after replacement because candidates can go back in time.
        while let Some(last) = found.last()
            && hit.loudest < last.loudest + spacing
            && hit.strength > last.strength
        {
            found.pop();
        }
        if found
            .last()
            .is_none_or(|last| hit.loudest >= last.loudest + spacing)
        {
            hit.frame = hit.loudest;
            if hit.loudest.saturating_sub(active.start) <= MAX_ATTACK_LEAD as u64 {
                hit.frame = hit.loudest.min(active.start);
            }
            if let Some(last) = found.last() {
                hit.frame = hit.frame.max(last.frame + spacing);
            }
            found.push(hit);
        }
    }
    let count = found.len();
    for (i, block) in found.chunks_mut(1024).enumerate() {
        if !progress(0.95 + 0.05 * (i * 1024) as f32 / count as f32) {
            return None;
        }
        for hit in block {
            hit.strength /= strongest;
        }
    }
    progress(1.).then_some(found)
}

/// Choose Slicing for struck sounds with little sustain. A pitched bed
/// carries energy between attacks even when drums dominate the peaks.
/// Measure from the loudest candidate so moving the cut keeps the same choice.
pub fn method_for(samples: &[f32], transients: &[Transient]) -> Method {
    if transients.is_empty() || !samples.len().is_multiple_of(2) {
        return Method::Polyphonic;
    }
    let mut total = 0.;
    let mut attacks = 0.;
    let mut hits = transients.iter().peekable();
    let mut until = 0;
    for (i, chunk) in samples.chunks(2 * MS).enumerate() {
        while let Some(hit) = hits.next_if(|hit| hit.loudest < ((i + 1) * MS) as u64) {
            until = hit.loudest + (30 * MS) as u64;
        }
        let power = chunk
            .iter()
            .map(|&x| f64::from(finite(x)).powi(2))
            .sum::<f64>();
        total += power;
        if ((i * MS) as u64) < until {
            attacks += power;
        }
    }
    if attacks > 0.58 * total {
        Method::Slicing
    } else {
        Method::Polyphonic
    }
}
