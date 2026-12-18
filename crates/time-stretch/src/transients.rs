//! Detect transients and recommend stretch methods.

use super::{MS, Method, finite};

/// A peak in the sound where something is struck.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transient {
    /// Just before the attack, so a cut here keeps its leading edge.
    pub frame: u64,
    /// Relative to the strongest attack in the file (0 to 1).
    pub strength: f32,
}

#[derive(Clone, Copy, Default)]
struct Level {
    high: f64,
    full: f64,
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
    past: &[Level; 12],
    now: Level,
    next: Level,
) -> Option<Transient> {
    let high = past.iter().map(|l| l.high).sum::<f64>() / 12.;
    let full = past.iter().map(|l| l.full).sum::<f64>() / 12.;
    let rise = (now.high + next.high) * 0.5;
    let power = (now.full + next.full) * 0.5;
    // A short baseline also catches a quiet hit in a fast decay.
    let last_four = (1..=4).map(|i| past[(at / MS + 12 - i) % 12]);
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
        frame: start as u64,
        strength: energy.sqrt().min(f32::MAX as f64) as f32,
    })
}

/// Interleaved stereo at 48 kHz. Sorted by frame, at least 30 ms apart.
/// Returns None for incomplete stereo frames or cancellation.
pub fn transients(samples: &[f32], progress: impl FnMut(f32) -> bool) -> Option<Vec<Transient>> {
    detect(samples, 30 * MS, progress)
}

fn detect(
    samples: &[f32],
    spacing: usize,
    mut progress: impl FnMut(f32) -> bool,
) -> Option<Vec<Transient>> {
    let (audio, remainder) = samples.as_chunks::<2>();
    if !remainder.is_empty() || !progress(0.) {
        return None;
    }
    let mut found: Vec<Transient> = Vec::new();
    let mut past = [Level::default(); 12];
    let mut now = level(audio, 0);
    let mut strongest = 0f32;
    for (i, at) in (0..audio.len()).step_by(MS).enumerate() {
        if i % 80 == 0 && !progress(0.95 * at as f32 / audio.len() as f32) {
            return None;
        }
        let next = level(audio, at + MS);
        let candidate = onset(audio, at, &past, now, next);
        past[i % 12] = now;
        now = next;
        let Some(hit) = candidate else {
            continue;
        };
        strongest = strongest.max(hit.strength);
        // Backtracking to a quiet onset can put this candidate slightly
        // before the previous one. Check spacing again after replacement.
        while let Some(last) = found.last()
            && hit.frame < last.frame + spacing as u64
            && hit.strength > last.strength
        {
            found.pop();
        }
        if found
            .last()
            .is_none_or(|last| hit.frame >= last.frame + spacing as u64)
        {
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
pub fn method_for(samples: &[f32], transients: &[Transient]) -> Method {
    if transients.is_empty() || !samples.len().is_multiple_of(2) {
        return Method::Polyphonic;
    }
    let mut total = 0.;
    let mut attacks = 0.;
    let mut hits = transients.iter().peekable();
    let mut until = 0;
    for (i, chunk) in samples.chunks(2 * MS).enumerate() {
        while let Some(hit) = hits.next_if(|hit| hit.frame < ((i + 1) * MS) as u64) {
            until = hit.frame + (30 * MS) as u64;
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
