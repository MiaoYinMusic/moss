//! Pack left and right into a single complex FFT. Adding the powers of
//! opposite bins cancels the cross term, even with opposite channel polarity.
use moss_session::{SAMPLE_RATE, Session};
use serde_json::{Value, json};
use std::f64::consts::TAU;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const N: usize = 2048;
const EDGES: [usize; 6] = [0, 120, 500, 2000, 8000, 24000];

struct Meter {
    levels: moss_session::LevelMeter,
    count: usize,
    block: Vec<(f64, f64)>,
    bands: [f64; 5],
    roots: Vec<(f64, f64)>,
}
impl Meter {
    fn new() -> Self {
        let roots = (0..N / 2)
            .map(|i| (-TAU * i as f64 / N as f64).sin_cos())
            .collect();
        Self {
            levels: Default::default(),
            count: 0,
            block: Vec::with_capacity(N),
            bands: [0.; 5],
            roots,
        }
    }
    fn add(&mut self, samples: &[f32]) {
        for pair in samples.as_chunks::<2>().0 {
            let (l, r) = (f64::from(pair[0]), f64::from(pair[1]));
            self.levels.add(l, r);
            self.count += 1;
            self.block.push((l, r));
            if self.block.len() == N {
                self.analyze();
            }
        }
    }
    fn analyze(&mut self) {
        self.block.resize(N, (0., 0.));
        for i in 0..N {
            let j = i.reverse_bits() >> (usize::BITS - N.ilog2());
            if i < j {
                self.block.swap(i, j);
            }
        }
        let mut width = 2;
        while width <= N {
            for group in self.block.chunks_exact_mut(width) {
                let (left, right) = group.split_at_mut(width / 2);
                for (i, (a, b)) in left.iter_mut().zip(right).enumerate() {
                    let (sin, cos) = self.roots[i * N / width];
                    let (x, y) = (b.0 * cos - b.1 * sin, b.1 * cos + b.0 * sin);
                    *b = (a.0 - x, a.1 - y);
                    *a = (a.0 + x, a.1 + y);
                }
            }
            width *= 2;
        }
        for (i, (x, y)) in self.block.drain(..).enumerate() {
            let hz = i.min(N - i) * SAMPLE_RATE as usize / N;
            let band = EDGES[1..5].partition_point(|edge| *edge <= hz);
            self.bands[band] += (x * x + y * y) / N as f64;
        }
    }
    fn finish(mut self) -> Value {
        if !self.block.is_empty() {
            self.analyze();
        }
        let db = |x: f64| (x > 0.).then(|| (200. * x.log10()).round() / 10.);
        let rms = |e: f64| db((e / (2 * self.count.max(1)) as f64).sqrt());
        let levels = self.levels.finish();
        let round = |v: f64| v.is_finite().then(|| (v * 10.).round() / 10.);
        json!({
            "frames":self.count, "peak_dbfs":round(levels.peak_dbfs), "rms_dbfs":db(levels.rms),
            "loudness_lufs": round(levels.loudness_lufs),
            "band_edges_hz":EDGES, "bands_dbfs":self.bands.map(rms)
        })
    }
}

pub(super) fn measure(path: &Path, frames: usize, progress: &AtomicUsize) -> Result<Value, String> {
    let mut meter = Meter::new();
    Session::read_render(path, |chunk, fraction| {
        if progress.load(Relaxed) == usize::MAX {
            return false;
        }
        // The full mix renderer includes a tail. Only meter the requested time.
        let n = chunk.len().min(2 * frames.saturating_sub(meter.count));
        meter.add(&chunk[..n]);
        progress.fetch_max((fraction * 100.) as usize, Relaxed);
        true
    })?;
    if progress.load(Relaxed) == usize::MAX {
        return Err("Cancelled".into());
    }
    Ok(meter.finish())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stereo_sine_keeps_its_energy() {
        let mut meter = Meter::new();
        for i in 0..2 * N {
            let x = (TAU * 40. * i as f64 / N as f64).sin() as f32;
            meter.add(&[x, -x]);
        }
        let result = meter.finish();
        assert_eq!(result["peak_dbfs"], 0.);
        assert_eq!(result["rms_dbfs"], -3.);
        assert_eq!(result["bands_dbfs"][2], -3.);
        assert!(Meter::new().finish()["rms_dbfs"].is_null());
    }
}
