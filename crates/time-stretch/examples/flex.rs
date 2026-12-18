//! Compare how both stretch methods affect the timing of drum hits and the pitch of a bass.
//!
//! Offline only. Run with --release --example flex -- <wav-directory>.
use moss_time_stretch::{Method, Point, method_for, transients, warp};
use std::f32::consts::TAU;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::time::Instant;

const MS: usize = 48;
const RATE: usize = 1000 * MS;
const STEPS: usize = 8 * 16;
const PER_MINUTE: usize = 95 * 4;
const TEN: usize = 10 * MS;
const BASS: f32 = 110.;

fn step(n: usize) -> usize {
    (n * RATE * 60 + PER_MINUTE / 2) / PER_MINUTE
}

// Start half a sixteenth before the downbeat to leave room for early hits.
fn grid(n: usize) -> usize {
    ((2 * n + 1) * RATE * 60 + PER_MINUTE) / (2 * PER_MINUTE)
}

struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        self.0 as i32 as f32 / 2147483648.
    }
}

struct Hit {
    at: usize,
    target: usize,
    // Keep each instrument's attack separate for locating overlapping hits.
    attack: Vec<f32>,
}

enum Drum {
    Kick,
    Snare,
    Hat,
    Crash,
}

fn drums() -> (Vec<f32>, Vec<Hit>) {
    let mut audio = vec![0.; 2 * step(STEPS)];
    let mut hits = Vec::new();
    let mut jitter = Noise(514);
    let mut noise = Noise(802);
    for i in 0..STEPS {
        let mut add = |drum, gain: f32| {
            let at = grid(i) + (25. * MS as f32 * (1. + jitter.next())).round() as usize - 25 * MS;
            let (duration, pan) = match drum {
                Drum::Kick => (300, 0.),
                Drum::Snare => (190, -0.12),
                Drum::Hat => (85, 0.32),
                Drum::Crash => (2400, -0.42),
            };
            let mut attack = Vec::new();
            let mut prev = 0.;
            for (j, pair) in audio[2 * at..]
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .take(duration * MS)
                .enumerate()
            {
                let t = j as f32 / RATE as f32;
                let x = noise.next();
                let hp = x - prev;
                prev = x;
                let s = gain
                    * match drum {
                        Drum::Kick => {
                            let phase = TAU * (53. * t + 2. * (1. - (-80. * t).exp()));
                            phase.sin() * (-19. * t).exp() + 0.36 * x * (-220. * t).exp()
                        }
                        Drum::Snare => (x + 0.6 * (TAU * 190. * t).sin()) * (-29. * t).exp(),
                        Drum::Hat => hp * (-78. * t).exp(),
                        Drum::Crash => (hp + 0.25 * (TAU * 3531. * t).sin()) * (-2.4 * t).exp(),
                    };
                pair[0] += s * (1. - pan);
                pair[1] += s * (1. + pan);
                if j < TEN {
                    attack.push(s);
                }
            }
            hits.push(Hit {
                at,
                target: grid(i),
                attack,
            });
        };
        add(Drum::Hat, if i % 2 == 0 { 0.105 } else { 0.07 });
        match i % 16 {
            0 | 6 | 8 | 11 => add(Drum::Kick, 0.43),
            4 | 12 => add(Drum::Snare, 0.29),
            3 | 14 => add(Drum::Snare, 0.046),
            _ => {}
        }
        if i % 64 == 0 {
            add(Drum::Crash, 0.065);
        }
    }
    hits.sort_by_key(|h| h.at);
    (audio, hits)
}

fn add_bed(audio: &mut [f32]) {
    for (i, pair) in audio.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let t = std::f64::consts::TAU * i as f64 / RATE as f64;
        let tone = |hz: f32| (t * f64::from(hz)).sin() as f32;
        let bass = 0.14 * tone(BASS) + 0.035 * tone(2. * BASS);
        let pad = 0.028 * (tone(277.18) + tone(329.63));
        pair[0] += bass + pad + 0.032 * tone(439.);
        pair[1] += bass + pad + 0.032 * tone(441.);
    }
}

fn voice() -> (Vec<f32>, Vec<usize>) {
    let mut audio = vec![0.; 2 * step(STEPS)];
    let mut notes = Vec::new();
    let mut noise = Noise(17);
    for n in 0..32 {
        let at = grid(4 * n);
        notes.push(at);
        let hz = [196., 220., 247., 294., 262., 247., 220., 165.][n % 8];
        let mut phase = 0.;
        let consonant = n % 3 == 0;
        for (i, pair) in audio[2 * at..]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .take(540 * MS)
            .enumerate()
        {
            let t = i as f32 / RATE as f32;
            phase += TAU * hz * (1. + 0.009 * (TAU * 5.4 * t).sin()) / RATE as f32;
            let vowel = phase.sin()
                + 0.43 * (2. * phase).sin()
                + 0.3 * (4. * phase).sin()
                + 0.12 * (9. * phase).sin();
            let env = (t / 0.047).min(1.).min((0.54 - t) / 0.09);
            let burst = if consonant {
                0.095 * noise.next() * (-85. * t).exp()
            } else {
                0.
            };
            let s = 0.23 * env * vowel + burst;
            pair.copy_from_slice(&[s, 0.94 * s]);
        }
    }
    (audio, notes)
}

fn mono(pair: &[f32]) -> f32 {
    (pair[0] + pair[1]) * 0.5
}

fn detect(name: &str, audio: &[f32]) -> io::Result<Vec<usize>> {
    let hits = transients(audio, |_| true)
        .ok_or_else(|| io::Error::other("Supply complete stereo frames"))?;
    println!("{name} selects {:?}", method_for(audio, &hits));
    Ok(hits.into_iter().map(|h| h.frame as usize).collect())
}

fn point(frame: usize, heard_at: usize) -> Point {
    Point {
        frame: frame as i64,
        heard_at: heard_at as i64,
    }
}

// Preserve the spacing of flams that fall in one grid cell.
fn quantize(found: &[usize], frames: usize) -> Vec<Point> {
    let mut map = vec![point(0, 0)];
    let mut last = 0;
    for &p in found {
        let q = grid(p * PER_MINUTE / (RATE * 60));
        // A sustained bed can already be sounding at frame zero.
        if p > MS && q > last && q < frames {
            map.push(point(p, q));
            last = q;
        }
    }
    map.push(point(frames, frames));
    map
}

fn render(audio: &[f32], map: &[Point], method: Method) -> io::Result<std::sync::Arc<[f32]>> {
    warp(audio, map, 1., method, |_| true)
        .ok_or_else(|| io::Error::other("Check the marker order and stereo frame count"))
}

fn stats(mut values: Vec<f32>) -> [f32; 3] {
    if values.is_empty() {
        return [f32::NAN; 3];
    }
    values.sort_unstable_by(f32::total_cmp);
    let n = values.len();
    [
        0.5 * (values[(n - 1) / 2] + values[n / 2]),
        values[(95 * n).div_ceil(100) - 1],
        values[n - 1],
    ]
}

fn ms(frames: usize) -> f32 {
    frames as f32 / MS as f32
}

fn detection(name: &str, truth: &[usize], found: &[usize]) {
    // Match the closest pairs first, without counting one event twice.
    let mut pairs = Vec::new();
    for (i, &p) in truth.iter().enumerate() {
        for (j, &q) in found.iter().enumerate() {
            if p.abs_diff(q) <= 30 * MS {
                pairs.push((p.abs_diff(q), i, j));
            }
        }
    }
    pairs.sort_unstable();
    let mut used = vec![false; truth.len()];
    let mut taken = vec![false; found.len()];
    let mut errors = Vec::new();
    for (d, i, j) in pairs {
        if !used[i] && !taken[j] {
            used[i] = true;
            taken[j] = true;
            errors.push(ms(d));
        }
    }
    let n = errors.len();
    println!(
        "{name}: matched {n} missed {} false {} | abs ms {:.3?}",
        truth.len() - n,
        found.len() - n,
        stats(errors)
    );
}

// A matched filter on first differences suppresses the sustained bed. Search
// the actual mix, not the time map. Reject weak matches rather than reporting
// the lag of an unrelated noise peak as a hit.
fn locate(diff: &[f32], hit: &Hit, target: usize) -> Option<usize> {
    let template: Vec<_> = hit.attack.windows(2).map(|w| w[1] - w[0]).collect();
    let power: f32 = template.iter().map(|x| x * x).sum();
    let mut best = 0.;
    let mut at = None;
    let start = target.saturating_sub(70 * MS);
    let end = (target + 70 * MS).min(diff.len() - template.len());
    let mut energy: f32 = diff[start..start + template.len()]
        .iter()
        .map(|x| x * x)
        .sum();
    for pos in start..=end {
        let mut dot = 0.;
        for (&a, &b) in template.iter().zip(&diff[pos..]) {
            dot += a * b;
        }
        let score = dot / (power * energy.max(0.04 * power)).sqrt();
        if score > best {
            best = score;
            at = Some(pos);
        }
        if pos < end {
            energy += diff[pos + template.len()].powi(2) - diff[pos].powi(2);
        }
    }
    at.filter(|_| best >= 0.28)
}

fn db(power: f32) -> f32 {
    10. * power.max(1e-12).log10()
}

fn level(audio: &[f32], at: usize) -> (f32, f32) {
    let mut peak = 0f32;
    let mut energy = 0.;
    for &s in &audio[2 * at..2 * (at + TEN)] {
        peak = peak.max(s.abs());
        energy += s * s;
    }
    (peak, energy)
}

// Estimate the local spectral peak around the known bass fundamental.
// Use the unedited mix as a control for interference from the drums.
fn pitch(audio: &[f32]) -> [f32; 3] {
    let size = 180 * MS;
    let kernels: [_; 17] = std::array::from_fn(|bin| {
        let hz = BASS + 2. * (bin as f32 - 8.);
        (0..size)
            .map(|i| {
                let w = 0.5 - 0.5 * (TAU * i as f32 / size as f32).cos();
                let (s, c) = (TAU * hz * i as f32 / RATE as f32).sin_cos();
                (s * w, c * w)
            })
            .collect::<Vec<_>>()
    });
    let mut errors = Vec::new();
    let mut total = 0;
    for win in audio.windows(2 * size).step_by(2 * 20 * MS) {
        total += 1;
        let bins = kernels.each_ref().map(|k| {
            let (mut re, mut im) = (0., 0.);
            for (&(s, c), pair) in k.iter().zip(win.as_chunks::<2>().0) {
                let x = mono(pair);
                re += x * c;
                im += x * s;
            }
            db(re * re + im * im)
        });
        let mut peak = 0;
        for i in 1..bins.len() {
            if bins[i] > bins[peak] {
                peak = i;
            }
        }
        // Interpolate the maximum in log power. Flag out-of-band windows
        // instead of assigning them a pitch at the search limit.
        if peak == 0 || peak == bins.len() - 1 {
            continue;
        }
        let (l, m, r) = (bins[peak - 1], bins[peak], bins[peak + 1]);
        let offset = 2. * (peak as f32 - 8.) + (r - l) / (2. * m - l - r);
        errors.push(1200. * ((BASS + offset) / BASS).log2().abs());
    }
    println!("  bass windows {}/{total}", errors.len());
    stats(errors)
}

fn differences(audio: &[f32]) -> Vec<f32> {
    audio
        .windows(4)
        .step_by(2)
        .map(|w| mono(&w[2..]) - mono(w))
        .collect()
}

fn measure(name: &str, audio: &[f32], out: &[f32], hits: &[Hit], bass: bool) {
    let diff = differences(out);
    let mut timing = Vec::new();
    let mut single = Vec::new();
    let mut peaks = Vec::new();
    let mut energies = Vec::new();
    let mut pre = Vec::new();
    for hit in hits {
        let Some(p) = locate(&diff, hit, hit.target) else {
            continue;
        };
        if p < TEN || p + TEN > out.len() / 2 {
            continue;
        }
        let error = ms(p.abs_diff(hit.target));
        timing.push(error);
        if hits.iter().filter(|h| h.target == hit.target).count() == 1 {
            single.push(error);
        }
        let (peak, energy) = level(audio, hit.at);
        let (new_peak, new_energy) = level(out, p);
        peaks.push(2. * db(peak / new_peak));
        energies.push(db(energy / new_energy));
        // Subtract existing tails and normalize excess to the dry attack.
        // A quiet lead-in can be exactly zero, so never divide by it.
        let excess = level(out, p - TEN).1 - level(audio, hit.at - TEN).1;
        pre.push(db(excess / energy));
    }
    println!(
        "{name}: located {} | abs ms {:.3?} | peak loss {:.2?} energy loss {:.2?} pre excess {:.2?} dB",
        timing.len(),
        stats(timing),
        stats(peaks),
        stats(energies),
        stats(pre)
    );
    println!(
        "  single-hit cells {} | abs ms {:.3?}",
        single.len(),
        stats(single)
    );
    if bass {
        println!("  abs cents {:.2?}", pitch(out));
    }
}

fn wav(dir: &Path, name: &str, audio: &[f32]) -> io::Result<()> {
    let mut w = BufWriter::new(File::create(dir.join(format!("{name}.wav")))?);
    let bytes = std::mem::size_of_val(audio) as u32;
    w.write_all(b"RIFF")?;
    w.write_all(&(bytes + 48).to_le_bytes())?;
    w.write_all(b"WAVEfmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&3u16.to_le_bytes())?;
    w.write_all(&2u16.to_le_bytes())?;
    w.write_all(&(RATE as u32).to_le_bytes())?;
    w.write_all(&(8 * RATE as u32).to_le_bytes())?;
    w.write_all(&8u16.to_le_bytes())?;
    w.write_all(&32u16.to_le_bytes())?;
    w.write_all(b"fact")?;
    w.write_all(&4u32.to_le_bytes())?;
    w.write_all(&(bytes / 8).to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&bytes.to_le_bytes())?;
    for s in audio {
        w.write_all(&s.to_le_bytes())?;
    }
    w.flush()
}

fn drag(name: &str, audio: &[f32], found: &[usize], hits: &[Hit], dir: &Path) -> io::Result<()> {
    let Some(&[a, b, c]) = found
        .windows(3)
        .filter(|w| {
            (110 * MS..210 * MS).contains(&(w[1] - w[0]))
                && (110 * MS..210 * MS).contains(&(w[2] - w[1]))
        })
        .min_by_key(|w| w[1].abs_diff(audio.len() / 4))
    else {
        return Err(io::Error::other("Choose a hit with room to move 60 ms"));
    };
    let hit = hits
        .iter()
        .min_by_key(|h| h.at.abs_diff(b))
        .ok_or_else(|| io::Error::other("Supply the drum hit times for the drag check"))?;
    let edit = [point(a, a), point(b, b + 60 * MS), point(c, c)];
    for method in [Method::Slicing, Method::Polyphonic] {
        let start = Instant::now();
        let out = render(audio, &edit, method)?;
        let elapsed = start.elapsed();
        let out = &out[..];
        let mut changed = 0;
        let mut peak = 0f32;
        for (i, (&x, &y)) in audio.iter().zip(out).enumerate() {
            if !(a..c).contains(&(i / 2)) && x.to_bits() != y.to_bits() {
                changed += 1;
                peak = peak.max((x - y).abs());
            }
        }
        let delta = locate(&differences(out), hit, b + 60 * MS)
            .map(|p| (p as f32 - hit.at as f32) / MS as f32);
        println!(
            "{name} drag {method:?} moved {delta:?} ms, outside {changed} samples, max {peak:.6}, took {elapsed:?}"
        );
        wav(dir, &format!("{name}-drag-{method:?}"), out)?;
    }
    Ok(())
}

// A marked attack is protected. An unmarked one in the middle of a long
// segment exposes the resolution of the vocoder at extreme rates.
fn slopes() -> io::Result<()> {
    let mut noise = Noise(32);
    println!("Polyphonic slope | noise level dB | unmarked impulse over quiet noise dB | error ms");
    for slope in [0.0625f64, 0.125, 0.25, 0.5, 0.75, 1., 1.5, 2., 4., 8., 16.] {
        let input = (24000. / slope.min(1.)) as usize;
        let output = (input as f64 * slope) as usize;
        let start = 6000;
        let map = [point(start, start), point(start + input, start + output)];
        let mut audio = vec![0.; 2 * (start + input.max(output) + 6000)];
        for pair in audio.as_chunks_mut::<2>().0 {
            pair[0] = noise.next() * 0.25;
        }
        let centre = start + input / 2;
        // Measure independently because stereo processing links the phases.
        let power = |x: &[f32], n: usize| {
            let middle = &x[2 * (start + 3000)..2 * (start + n - 3000)];
            middle.iter().map(|x| x * x).sum::<f32>() / middle.len() as f32
        };
        let out = render(&audio, &map, Method::Polyphonic)?;
        let change = db(power(&out, output) / power(&audio, input));
        // Keep a quiet bed so silent-gap recovery cannot mask a lost hit.
        for x in &mut audio {
            *x *= 0.001;
        }
        audio[2 * centre] = 1.;
        let click = render(&audio, &map, Method::Polyphonic)?;
        let (at, peak) = click
            .iter()
            .step_by(2)
            .map(|x| x.abs())
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .ok_or_else(|| io::Error::other("Provide a nonempty impulse probe"))?;
        if peak < 0.001 {
            println!("{slope:6.4} | {change:+6.2} | missing | -");
        } else {
            println!(
                "{slope:6.4} | {change:+6.2} | {:6.2} | {:6.2}",
                db(peak * peak),
                ms(at.abs_diff(start + output / 2))
            );
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let arg = std::env::args_os()
        .nth(1)
        .ok_or_else(|| io::Error::other("Pass the WAV output directory as the first argument"))?;
    let dir = Path::new(&arg);
    fs::create_dir_all(dir)?;
    slopes()?;
    let (mut audio, hits) = drums();
    let truth: Vec<_> = hits.iter().map(|h| h.at).collect();
    let (melody, notes) = voice();
    let mut pad = vec![0.; audio.len()];
    add_bed(&mut pad);
    println!("pad markers including start {}", detect("pad", &pad)?.len());
    println!("Statistics: median, p95, worst");
    detection("voice", &notes, &detect("voice", &melody)?);
    for (name, bass) in [("drums", false), ("mix", true)] {
        if bass {
            add_bed(&mut audio);
        }
        let found = detect(name, &audio)?;
        detection(name, &truth, &found);
        let map = quantize(&found, audio.len() / 2);
        println!("{} internal markers", map.len() - 2);
        let report = |method: &str, out: &[f32]| {
            measure(method, &audio, out, &hits, bass);
            wav(dir, &format!("{name}-{method}"), out)
        };
        report("input", &audio)?;
        for method in [Method::Slicing, Method::Polyphonic] {
            let start = Instant::now();
            let out = render(&audio, &map, method)?;
            println!("{method:?} quantize took {:?}", start.elapsed());
            report(&format!("quantized-{method:?}"), &out)?;
        }
        drag(name, &audio, &found, &hits, dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn measurements_find_actual_lag_and_pitch() {
        let mut noise = Noise(7);
        let hit = Hit {
            at: 1100,
            target: 1700,
            attack: (0..TEN).map(|_| noise.next()).collect(),
        };
        let mut audio = vec![0.; 2 * 6000];
        assert_eq!(locate(&differences(&audio), &hit, hit.target), None);
        for (i, &x) in hit.attack.iter().enumerate() {
            audio[2 * (2000 + i)] = x;
        }
        assert_eq!(locate(&differences(&audio), &hit, hit.target), Some(2000));
        let hz = BASS * 2f32.powf(50. / 1200.);
        let tone: Vec<_> = (0..RATE / 4)
            .flat_map(|i| [(TAU * hz * i as f32 / RATE as f32).sin(); 2])
            .collect();
        assert!((pitch(&tone)[0] - 50.).abs() < 1.);
    }
}
