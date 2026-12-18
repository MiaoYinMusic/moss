//! Pack left and right into a single complex FFT. Adding the powers of
//! opposite bins cancels the cross term, even with opposite channel polarity.
use super::measure::{Plan, Window};
use moss_project_session::{JobId, SAMPLE_RATE, Session, SessionError};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::f64::consts::TAU;
use std::sync::mpsc;

/// Bins of 6 Hz, so a bass at 55 Hz and a bass drum at 80 Hz stay apart.
const N: usize = 8192;
const EDGES: [usize; 7] = [0, 60, 120, 500, 2000, 8000, 24000];

struct Meter {
    levels: moss_project_session::LevelMeter,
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

pub(super) struct Results {
    names: Vec<String>,
    table: bool,
    pub remarks: BTreeMap<String, Vec<String>>,
    tracks: mpsc::Receiver<Vec<(Window, Value)>>,
}

pub(super) fn start(
    session: &mut Session,
    mut plan: Box<Plan>,
) -> Result<(JobId, Results), SessionError> {
    let (send, tracks) = mpsc::channel();
    let results = Results {
        names: plan.names.clone(),
        table: plan.table,
        remarks: std::mem::take(&mut plan.remarks),
        tracks,
    };
    let ids = std::mem::take(&mut plan.tracks);
    let id = session.render_measurements(&ids, plan.range, move |editor, analysis| {
        if !plan.resolve_hits(editor, analysis).map_err(|e| e.text)? {
            return Ok(None);
        }
        let windows = plan.windows.clone();
        let send = send.clone();
        Ok(Some(
            move |audio: &[f32], lead, progress: &dyn Fn(f32) -> bool| {
                let rows = measure(audio, lead, windows, progress)?;
                send.send(rows).map_err(|_| "Cancelled".into())
            },
        ))
    })?;
    Ok((id, results))
}

fn measure(
    audio: &[f32],
    lead: usize,
    windows: Vec<Window>,
    progress: &dyn Fn(f32) -> bool,
) -> Result<Vec<(Window, Value)>, String> {
    let mut meter = Meter::new();
    let mut cursor = 0;
    let mut rows = Vec::new();
    for window in windows {
        let start = 2 * (lead + window.frames.start);
        let end = 2 * (lead + window.frames.end);
        if end > audio.len() || start < cursor || end < start {
            return Err("The render ended early. Measure a shorter range.".into());
        }
        // Keep filter history across the lead-in, gaps between hits and adjacent rows.
        let gap = start > cursor;
        for chunk in audio[cursor..start].chunks(N) {
            if !progress(cursor as f32 / audio.len() as f32) {
                return Err("Cancelled".into());
            }
            for &[l, r] in chunk.as_chunks::<2>().0 {
                meter.levels.add(l.into(), r.into());
            }
            cursor += chunk.len();
        }
        if gap {
            meter.levels.finish_interval();
        }
        for chunk in audio[start..end].chunks(N) {
            if !progress(cursor as f32 / audio.len() as f32) {
                return Err("Cancelled".into());
            }
            meter.add(chunk);
            cursor += chunk.len();
        }
        rows.push((window, meter.finish()));
    }
    Ok(rows)
}

impl Results {
    pub fn finish(self) -> Result<Value, String> {
        let mut columns = vec![
            "track",
            "from",
            "to",
            "peak_dbfs",
            "rms_dbfs",
            "loudness_lufs",
            "bands_dbfs",
        ];
        let mut rows = Vec::new();
        let mut remarks = self.remarks;
        for name in self.names {
            let mut silent = Vec::new();
            let windows = self
                .tracks
                .try_recv()
                .map_err(|_| "A track render is missing. Measure the tracks again.")?;
            let count = windows.len();
            for (window, levels) in windows {
                if levels["peak_dbfs"].is_null() {
                    silent.push((rows.len() + 1).to_string());
                }
                if self.table {
                    let mut row = vec![json!(name), json!(window.from), json!(window.to)];
                    row.extend(columns[3..7].iter().map(|&key| levels[key].clone()));
                    if let Some((seconds, strength)) = window.hit {
                        if rows.is_empty() {
                            columns.extend(["seconds", "strength"]);
                        }
                        row.extend([
                            json!((seconds * 1e6).round() / 1e6),
                            json!((strength * 1000.).round() / 1000.),
                        ]);
                    }
                    rows.push(Value::Array(row));
                } else {
                    rows.push(levels);
                }
            }
            if silent.len() == count {
                remarks
                    .entry("No sound in the measured range.".into())
                    .or_default()
                    .push(name);
            } else if !silent.is_empty() {
                remarks
                    .entry("Silent rows.".into())
                    .or_default()
                    .extend(silent);
            }
        }
        let mut answer = if self.table {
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
