//! Calculate frequency spectra for display.

use std::{
    f64::consts::{LN_2, TAU},
    time::{Duration, Instant},
};

const N: usize = 4096;
const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 30 + 1);
const FALL: f32 = 24.; // Decibels in a second.

/// How loud the sound is at some frequencies, as one hears it over a short time.
pub(super) struct Spectrum {
    columns: Vec<f64>,
    floor: f32,
    octaves: f64,
    last: Option<Instant>,
    bins: Vec<(f64, f64)>,
    now: Vec<f32>,
    db: Vec<f32>,
}

impl Spectrum {
    /// Each column has the power in a band of `octaves` around its frequency in hertz.
    pub(super) fn new(columns: Vec<f64>, floor: f32, octaves: f64) -> Self {
        Self {
            now: vec![floor; columns.len()],
            db: vec![floor; columns.len()],
            columns,
            floor,
            octaves,
            last: None,
            bins: vec![(0., 0.); N],
        }
    }

    pub(super) fn db(&self) -> &[f32] {
        &self.db
    }

    /// The same without the slow fall, to find what has come in.
    pub(super) fn now(&self) -> &[f32] {
        &self.now
    }

    // The stretch library's FFT is private to its C++ implementation. This
    // fixed-size radix-2 transform runs only on the UI thread.
    fn transform(&mut self, sound: &[f32]) {
        let recent = &sound[sound.len().saturating_sub(N)..];
        for i in 0..N {
            let sample = recent
                .get(i)
                .copied()
                .filter(|s| s.is_finite())
                .unwrap_or(0.);
            let hann = 0.5 - 0.5 * (TAU * i as f64 / N as f64).cos();
            let index = i.reverse_bits() >> (usize::BITS - N.ilog2());
            self.bins[index] = (f64::from(sample) * hann, 0.);
        }
        for stage in 1..=N.ilog2() {
            let len = 1 << stage;
            let (sin, cos) = (-TAU / len as f64).sin_cos();
            for block in self.bins.chunks_exact_mut(len) {
                let (left, right) = block.split_at_mut(len / 2);
                let (mut re, mut im) = (1., 0.);
                for (a, b) in left.iter_mut().zip(right) {
                    let (x, y) = (re * b.0 - im * b.1, im * b.0 + re * b.1);
                    *b = (a.0 - x, a.1 - y);
                    *a = (a.0 + x, a.1 + y);
                    (re, im) = (re * cos - im * sin, im * cos + re * sin);
                }
            }
        }
    }

    fn magnitude(&self, index: usize) -> f64 {
        let (x, y) = self.bins[index];
        // Restore the negative-frequency half and the Hann window's coherent gain.
        x.hypot(y) * 4. / N as f64
    }

    /// The power in a bell of `octaves` around a column. A sine has its own level there, whatever
    /// its frequency is, because the bell is never narrower than what the window makes of a sine.
    fn power(&self, column: usize, octaves: f64, rate: f64) -> f64 {
        const HANN: f64 = 1.5; // Of the power of a sine the window makes so many bins.
        let center = self.columns[column] * N as f64 / rate;
        // Half as high at half the octaves to each side.
        let sigma = (center * octaves * LN_2 / 2.355).max(2.);
        let first = (center - 3. * sigma).max(1.) as usize;
        let last = ((center + 3. * sigma) as usize).min(N / 2);
        let power: f64 = (first..=last)
            .map(|i| {
                let far = (i as f64 - center) / sigma;
                self.magnitude(i).powi(2) * (-0.5 * far * far).exp()
            })
            .sum();
        (power / HANN).sqrt()
    }

    fn level(&self, column: usize, rate: f64) -> f32 {
        if self.columns[column] > rate / 2. {
            return self.floor;
        }
        let level = self.power(column, self.octaves, rate);
        (20. * level.log10() as f32).clamp(self.floor, 0.)
    }

    /// Returns whether it looks different now.
    pub(super) fn update(&mut self, sound: &[f32], rate: f64, now: Instant) -> bool {
        let elapsed = self.last.map_or(FRAME, |last| now.duration_since(last));
        if elapsed < FRAME {
            return false;
        }
        self.last = Some(now);
        self.transform(sound);
        let mut changed = false;
        for x in 0..self.db.len() {
            let fallen = self.db[x] - FALL * elapsed.as_secs_f32();
            self.now[x] = self.level(x, rate);
            let next = self.now[x].max(fallen);
            changed |= next != self.db[x];
            self.db[x] = next;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f64, peak: f64) -> Vec<f32> {
        let at = |i: usize| (TAU * hz * i as f64 / 48000.).sin() * peak;
        (0..N).map(|i| at(i) as f32).collect()
    }

    #[test]
    fn the_spectrum_shows_the_frequency_and_falls_between_frames() {
        let columns: Vec<_> = (1400..=1600).step_by(5).map(f64::from).collect();
        let mut s = Spectrum::new(columns.clone(), -90., 1. / 6.);
        let now = Instant::now();
        assert!(s.update(&sine(1500., 1.), 48000., now));
        let (x, &peak) = (s.db().iter().enumerate())
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        assert!((columns[x] - 1500.).abs() <= 15.);
        assert!(peak > -1.);
        assert!(!s.update(&[], 48000., now + Duration::from_millis(30)));
        assert_eq!(s.db()[x], peak);
        assert!(s.update(&[], 48000., now + Duration::from_millis(500)));
        assert!((s.db()[x] - peak + 12.).abs() < 0.01);
        assert!(s.update(&[], 48000., now + Duration::from_secs(5)));
        assert!(s.db().iter().all(|v| *v == -90.));
        assert!(!s.update(&[], 48000., now + Duration::from_secs(6)));
    }

    #[test]
    fn a_sine_has_the_same_level_at_every_frequency() {
        let columns = vec![20., 40., 1000., 16000., 20000.];
        for (at, hz) in [(1, 40.), (2, 1000.), (3, 16000.)] {
            let mut s = Spectrum::new(columns.clone(), -72., 1. / 6.);
            s.update(&sine(hz, 0.5), 48000., Instant::now());
            let level = s.db()[at];
            assert!((level + 6.02).abs() < 1., "{level} dB at {hz} Hz");
            let elsewhere = s.db()[if at == 3 { 2 } else { 3 }];
            assert_eq!(elsewhere, -72.);
        }
    }
}
