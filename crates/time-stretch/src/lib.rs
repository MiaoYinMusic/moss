//! Pitch-preserving time stretch on a worker thread.

use std::ffi::{c_int, c_void};
use std::sync::Arc;

mod pitch;
mod pitch_correction;
mod time_mapping;
mod transients;
pub use pitch::{HOP, Pitch, Sung, pitch, steady_pitch};
pub use pitch_correction::{Tune, tune};
pub use time_mapping::{warp, warp_at};
pub use transients::{Transient, method_for, transients};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Method {
    Slicing,
    Polyphonic,
}

/// A frame of the file and its position before applying the global speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Point {
    pub frame: i64,
    pub heard_at: i64,
}

unsafe extern "C" {
    fn moss_seek(
        data: *const f32,
        frames: usize,
        speed: f64,
        semitones: f32,
        ahead: *mut c_int,
    ) -> *mut c_void;
    fn moss_process(
        state: *mut c_void,
        data: *const f32,
        frames: usize,
        take: c_int,
        out: *mut f32,
        count: c_int,
    ) -> bool;
    fn moss_free(state: *mut c_void);
}

struct Stretch(*mut c_void);

impl Drop for Stretch {
    fn drop(&mut self) {
        // SAFETY: This is the sole owner of the state returned by moss_seek.
        unsafe { moss_free(self.0) }
    }
}

const BLOCK: usize = 4096;
const MS: usize = 48;

// Initialize in blocks so even allocating a long silent file can be cancelled.
fn allocate(
    length: usize,
    source: &[f32],
    progress: &mut impl FnMut(f32) -> bool,
) -> Option<Arc<[f32]>> {
    let mut result = Arc::new_uninit_slice(length.checked_mul(2)?);
    let mut done = 0;
    for block in Arc::get_mut(&mut result)?.chunks_mut(2 * BLOCK) {
        let n = block.len();
        if source.is_empty() {
            for x in block.iter_mut() {
                x.write(0.);
            }
        } else {
            for (out, &x) in block.iter_mut().zip(&source[done..done + n]) {
                out.write(finite(x));
            }
        }
        done += block.len();
        if !progress(done as f32 / (2 * length) as f32) {
            return None;
        }
    }
    // SAFETY: Both paths write each element of every block.
    Some(unsafe { result.assume_init() })
}

/// Interleaved stereo at 48 kHz. Returns exactly round(frames / speed) frames.
/// Returns None on cancellation (progress returns false), incomplete stereo
/// frames, speeds outside 0.25..=4.0, or a failure in Signalsmith.
pub fn stretch(
    samples: &[f32],
    speed: f64,
    progress: impl FnMut(f32) -> bool,
) -> Option<Arc<[f32]>> {
    process(samples, speed, 0., progress)
}

/// Shift any recording, keeping its length and compensating formants.
pub fn transpose(
    samples: &[f32],
    semitones: f32,
    progress: impl FnMut(f32) -> bool,
) -> Option<Arc<[f32]>> {
    if !(-25.0..=25.0).contains(&semitones) {
        return None;
    }
    process(samples, 1., semitones, progress)
}

fn process(
    samples: &[f32],
    speed: f64,
    semitones: f32,
    mut progress: impl FnMut(f32) -> bool,
) -> Option<Arc<[f32]>> {
    if !(0.25..=4.0).contains(&speed) || !samples.len().is_multiple_of(2) || !progress(0.0) {
        return None;
    }
    let frames = samples.len() / 2;
    let length = (frames as f64 / speed).round() as usize;
    if length == 0 {
        return progress(1.0).then(Arc::default);
    }
    if speed == 1. && semitones == 0. {
        return allocate(length, samples, &mut progress);
    }
    let mut ahead = 0;
    // SAFETY: The input spans frames stereo pairs. The call writes ahead
    // and copies its lookahead without retaining either pointer.
    let state = unsafe { moss_seek(samples.as_ptr(), frames, speed, semitones, &mut ahead) };
    if state.is_null() {
        return None;
    }
    let state = Stretch(state);
    // Write straight into the allocation the engine will share. A whole-file
    // copy at the end could hold up cancellation for a long time.
    let mut result = Arc::new_uninit_slice(length * 2);
    let output = Arc::get_mut(&mut result)?;
    let mut pos = 0;
    let mut used = 0;
    for block in output.chunks_mut(2 * BLOCK) {
        let count = block.len() / 2;
        pos += count;
        // Round absolute positions so fractional hops never accumulate.
        let end = (pos as f64 * speed).round() as usize;
        let input = &samples[(used + ahead as usize).min(frames) * 2..];
        // SAFETY: The unique state reads the remaining stereo pairs, padding
        // with zeros through the tail. On success it writes both channels of
        // every frame in this block. Both counts are bounded by 4 * BLOCK.
        let ok = unsafe {
            moss_process(
                state.0,
                input.as_ptr(),
                input.len() / 2,
                (end - used) as c_int,
                block.as_mut_ptr().cast(),
                count as c_int,
            )
        };
        if !ok || !progress(0.95 * pos as f32 / length as f32) {
            return None;
        }
        used = end;
    }
    // SAFETY: Every block above was completely initialized.
    let mut result = unsafe { result.assume_init() };
    let output = Arc::get_mut(&mut result)?;
    let frame = |i: usize| (i as f64 / speed).round() as usize;
    let before = attacks(samples, output, frame, true, &mut |p| {
        progress(0.95 + 0.02 * p)
    })?;
    finish(output, before, &mut progress)?;
    Some(result)
}

// A phase vocoder can spread an isolated attack across a whole analysis
// window. After a quiet gap, keep the first few milliseconds at their
// original pitch and position and crossfade back into the stretched sound.
fn attacks(
    input: &[f32],
    output: &mut [f32],
    frame: impl Fn(usize) -> usize,
    fade_edges: bool,
    progress: &mut impl FnMut(f32) -> bool,
) -> Option<f64> {
    let mut energy = 0.0;
    let mut quiet = 0;
    let mut index = 0;
    let mut after_attack = 0;
    for block in input.chunks(2 * BLOCK) {
        for pair in block.as_chunks::<2>().0 {
            let [l, r] = [finite(pair[0]), finite(pair[1])];
            energy += f64::from(l).powi(2) + f64::from(r).powi(2);
            if l.abs().max(r.abs()) < 1e-6 {
                quiet += 1;
            } else {
                if quiet >= 10 * MS || (index == quiet && fade_edges) {
                    // A one-frame impulse precisely at either edge would
                    // disappear in the fade. Move it just inside instead.
                    let dry = &input[index * 2..];
                    let mut at = frame(index);
                    if fade_edges
                        && at < MS
                        && dry.iter().skip(2).take(2 * MS).all(|s| s.abs() < 1e-6)
                    {
                        at = MS;
                    }
                    let margin = if fade_edges { MS + 1 } else { 1 };
                    at = at.min((output.len() / 2).saturating_sub(margin));
                    let from = frame(index - quiet).max(after_attack).min(at);
                    silence(&mut output[from * 2..at * 2]);
                    attack(dry, &mut output[at * 2..]);
                    after_attack = at + 1;
                }
                quiet = 0;
            }
            index += 1;
        }
        if !progress((2 * index) as f32 / input.len() as f32) {
            return None;
        }
    }
    if !fade_edges && quiet == index {
        // Even a silent span can pick up its neighbour through the window.
        for block in output.chunks_mut(2 * BLOCK) {
            block.fill(0.);
            if !progress(1.) {
                return None;
            }
        }
    } else if quiet >= 10 * MS {
        silence(&mut output[frame(index - quiet).max(after_attack) * 2..]);
    }
    Some(energy / input.len() as f64)
}

// Only the ends of a long gap can contain ringing from neighbouring windows.
fn silence(gap: &mut [f32]) {
    const RING: usize = 4 * BLOCK;
    for (i, x) in gap.iter_mut().take(2 * MS).enumerate() {
        *x *= 1.0 - (i / 2) as f32 / MS as f32;
    }
    if gap.len() > 2 * MS {
        let end = gap.len();
        gap[2 * MS..end.min(RING)].fill(0.);
        gap[end.saturating_sub(RING).max(2 * MS)..].fill(0.);
    }
}

fn attack(source: &[f32], output: &mut [f32]) {
    for (i, (x, dry)) in output.iter_mut().zip(source).take(2 * 10 * MS).enumerate() {
        let wet = (i / 2).saturating_sub(5 * MS) as f32 / (5 * MS) as f32;
        *x = finite(wet * *x + (1. - wet) * finite(*dry));
    }
}

fn finite(x: f32) -> f32 {
    if x.is_finite() { x } else { 0.0 }
}

// Noise and dense chords can lose energy when overlapping windows cancel.
// Match the file's mean square with one gain, preserving the stereo image.
fn finish(output: &mut [f32], before: f64, progress: &mut impl FnMut(f32) -> bool) -> Option<()> {
    let mut energy = 0.0;
    let length = output.len() / 2;
    let mut index = 0;
    for block in output.chunks_mut(2 * BLOCK) {
        for frame in block.as_chunks_mut::<2>().0 {
            let edge = index.min(length - 1 - index).min(MS) as f32 / MS as f32;
            for x in frame {
                *x = finite(*x) * edge;
                energy += f64::from(*x).powi(2);
            }
            index += 1;
        }
        if !progress(0.97 + 0.01 * index as f32 / length as f32) {
            return None;
        }
    }
    let after = energy / output.len() as f64;
    let gain = if after > 0.0 {
        (before / after).sqrt().min(2.0) as f32
    } else {
        1.0
    };
    let mut done = 0;
    for block in output.chunks_mut(2 * BLOCK) {
        for x in &mut *block {
            *x = finite(*x * gain);
        }
        done += block.len() / 2;
        if !progress(0.98 + 0.02 * done as f32 / length as f32) {
            return None;
        }
    }
    Some(())
}

#[cfg(test)]
mod pitch_tests;
#[cfg(test)]
mod tests;
