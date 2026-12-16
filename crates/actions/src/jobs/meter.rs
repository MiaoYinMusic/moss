//! Pack left and right into a single complex FFT. Adding the powers of
//! opposite bins cancels the cross term, even with opposite channel polarity.
use moss_session::{SAMPLE_RATE, Session};
use serde_json::{Value, json};
use std::f64::consts::TAU;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Bins of 6 Hz, so a bass at 55 Hz and a bass drum at 80 Hz stay apart.
const N: usize = 8192;
const EDGES: [usize; 7] = [0, 60, 120, 500, 2000, 8000, 24000];

struct Meter {
    levels: moss_session::LevelMeter,
    count: usize,
    /// Half a block from before, then what is new.
    recent: Vec<(f64, f64)>,
    block: Vec<(f64, f64)>,
    bands: [f64; EDGES.len() - 1],
    roots: Vec<(f64, f64)>,
    /// Half a sine. Its squares add up to one where two blocks overlap by half,
    /// so no sound counts more or less for its place in a block.
    window: Vec<f64>,
}
impl Meter {
    fn new() -> Self {
        let roots = (0..N / 2)
            .map(|i| (-TAU * i as f64 / N as f64).sin_cos())
            .collect();
        Self {
            levels: Default::default(),
            count: 0,
            recent: vec![(0., 0.); N / 2],
            block: Vec::with_capacity(N),
            bands: [0.; EDGES.len() - 1],
            roots,
            window: (0..N)
                .map(|i| (TAU / 2. * (i as f64 + 0.5) / N as f64).sin())
                .collect(),
        }
    }
    fn add(&mut self, samples: &[f32]) {
        for pair in samples.as_chunks::<2>().0 {
            let (l, r) = (f64::from(pair[0]), f64::from(pair[1]));
            self.levels.add(l, r);
            self.count += 1;
            self.recent.push((l, r));
            if self.recent.len() == N {
                self.analyze();
            }
        }
    }
    fn analyze(&mut self) {
        let windowed = self.recent.iter().zip(&self.window);
        self.block
            .extend(windowed.map(|(&(l, r), w)| (l * w, r * w)));
        self.recent.drain(..N / 2);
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
            let band = EDGES[1..EDGES.len() - 1].partition_point(|edge| *edge <= hz);
            self.bands[band] += (x * x + y * y) / N as f64;
        }
    }
    fn finish(&mut self) -> Value {
        if self.count > 0 {
            // The last half block still needs its second window.
            while self.recent.len() > N / 2 || self.recent.iter().any(|s| *s != (0., 0.)) {
                self.recent.resize(N, (0., 0.));
                self.analyze();
            }
        }
        let db = |x: f64| (x > 0.).then(|| (200. * x.log10()).round() / 10.);
        let frames = std::mem::take(&mut self.count);
        let rms = |e: f64| db((e / (2 * frames.max(1)) as f64).sqrt());
        let levels = self.levels.finish_interval();
        let round = |v: f64| v.is_finite().then(|| (v * 10.).round() / 10.);
        json!({
            "frames":frames, "peak_dbfs":round(levels.peak_dbfs),
            "true_peak_dbtp":round(levels.true_peak_dbtp), "rms_dbfs":db(levels.rms),
            "loudness_lufs": round(levels.loudness_lufs),
            "band_edges_hz":EDGES, "bands_dbfs":std::mem::take(&mut self.bands).map(rms)
        })
    }
}

pub(super) fn measure(
    paths: &[PathBuf],
    plan: &super::measure::Plan,
    progress: &AtomicUsize,
) -> Result<Value, String> {
    if paths.len() != plan.names.len() || paths.len() != plan.lead_frames.len() {
        return Err("A track render is missing. Measure the tracks again.".into());
    }
    let mut columns = vec![
        "track",
        "from",
        "to",
        "peak_dbfs",
        "rms_dbfs",
        "loudness_lufs",
        "bands_dbfs",
    ];
    if plan.windows.first().is_some_and(|w| w.hit.is_some()) {
        columns.extend(["seconds", "strength"]);
    }
    let mut rows = Vec::new();
    let mut remarks = plan.remarks.clone();
    for (i, path) in paths.iter().enumerate() {
        let mut meter = Meter::new();
        let lead = plan.lead_frames[i];
        let mut silent = Vec::new();
        let mut cursor = 0;
        let mut windows = plan.windows.iter().peekable();
        Session::read_render(path, |chunk, fraction| {
            if progress.load(Relaxed) == usize::MAX {
                return false;
            }
            let end = cursor + chunk.len() / 2;
            let mut samples = chunk;
            while cursor < end
                && let Some(window) = windows.peek()
            {
                let range = window.frames.start + lead..window.frames.end + lead;
                if cursor < range.start {
                    // Run the filters through the lead-in and the gaps between hits.
                    let n = range.start.min(end) - cursor;
                    for &[l, r] in samples[..2 * n].as_chunks::<2>().0 {
                        meter.levels.add(l.into(), r.into());
                    }
                    cursor += n;
                    samples = &samples[2 * n..];
                    if cursor == range.start {
                        meter.levels.finish_interval();
                    }
                    continue;
                }
                let n = range.end.min(end) - cursor;
                meter.add(&samples[..2 * n]);
                cursor += n;
                samples = &samples[2 * n..];
                if cursor == range.end {
                    let levels = meter.finish();
                    if levels["peak_dbfs"].is_null() {
                        silent.push((rows.len() + 1).to_string());
                    }
                    if plan.table {
                        let mut row =
                            vec![json!(plan.names[i]), json!(window.from), json!(window.to)];
                        row.extend(columns[3..7].iter().map(|&key| levels[key].clone()));
                        if let Some((seconds, strength)) = window.hit {
                            row.extend([
                                json!((seconds * 1e6).round() / 1e6),
                                json!((strength * 1000.).round() / 1000.),
                            ]);
                        }
                        rows.push(Value::Array(row));
                    } else {
                        rows.push(levels);
                    }
                    windows.next();
                }
            }
            progress.fetch_max(
                ((i as f64 + fraction) * 100. / paths.len() as f64) as usize,
                Relaxed,
            );
            true
        })?;
        if progress.load(Relaxed) == usize::MAX {
            return Err("Cancelled".into());
        }
        if silent.len() == plan.windows.len() {
            remarks
                .entry("No sound in the measured range.".into())
                .or_default()
                .push(plan.names[i].clone());
        } else if !silent.is_empty() {
            remarks
                .entry("Silent rows.".into())
                .or_default()
                .extend(silent);
        }
        if windows.peek().is_some() {
            return Err("The render ended early. Measure a shorter range.".into());
        }
    }
    let mut answer = if plan.table {
        json!({"columns":columns,"rows":rows,"band_edges_hz":EDGES})
    } else {
        rows.pop().ok_or("Choose a longer range to measure.")?
    };
    answer["remarks"] = remarks
        .into_iter()
        .map(|(message, ids)| json!(format!("{} — {message}", ids.join(", "))))
        .collect();
    Ok(answer)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sine(hz: f64, frames: usize) -> Value {
        let mut meter = Meter::new();
        for i in 0..frames {
            let x = (TAU * hz * i as f64 / SAMPLE_RATE).sin() as f32;
            meter.add(&[x, x]);
        }
        meter.finish()
    }
    #[test]
    fn bass_and_bass_drum_are_separate() {
        // A quarter note at 120 BPM.
        for (hz, band) in [(41., 0), (50., 0), (70., 1), (82., 1), (140., 2)] {
            let r = sine(hz, 24_000);
            assert_eq!(
                r["band_edges_hz"],
                json!([0, 60, 120, 500, 2000, 8000, 24000])
            );
            for (i, level) in r["bands_dbfs"].as_array().unwrap().iter().enumerate() {
                let level = level.as_f64().unwrap_or(-200.);
                if i == band {
                    assert!((level + 3.).abs() < 0.2, "{hz} Hz: {r}");
                } else {
                    assert!(level < -18., "{hz} Hz: {r}");
                }
            }
        }
    }
    #[test]
    fn a_click_counts_the_same_wherever_it_is() {
        for place in [0, 1, N / 2 - 1, N / 2, N - 1, N, 3 * N / 2 + 7] {
            let mut meter = Meter::new();
            for i in 0..2 * N {
                let x = if i == place { 1. } else { 0. };
                meter.add(&[x, x]);
            }
            let r = meter.finish();
            let sum: f64 = (r["bands_dbfs"].as_array().unwrap().iter())
                .map(|db| 10f64.powf(db.as_f64().unwrap() / 10.))
                .sum();
            let whole = r["rms_dbfs"].as_f64().unwrap();
            assert!((10. * sum.log10() - whole).abs() < 0.1, "{place}: {r}");
        }
    }
    #[test]
    fn stereo_sine_keeps_its_energy() {
        let mut meter = Meter::new();
        for i in 0..2 * N {
            let x = (TAU * 160. * i as f64 / N as f64).sin() as f32;
            meter.add(&[x, -x]);
        }
        let result = meter.finish();
        assert_eq!(result["peak_dbfs"], 0.);
        assert_eq!(result["rms_dbfs"], -3.);
        assert_eq!(result["bands_dbfs"][3], -3.);
        assert!(Meter::new().finish()["rms_dbfs"].is_null());
    }
}
