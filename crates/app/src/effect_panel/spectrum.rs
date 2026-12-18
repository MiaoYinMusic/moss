//! Calculate frequency spectra for display.

use super::*;
use std::{
    f64::consts::TAU,
    time::{Duration, Instant},
};

const N: usize = 4096;
const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 30 + 1);
const FLOOR: f32 = -90.;

pub(super) struct Spectrum {
    last: Option<Instant>,
    bins: Vec<(f64, f64)>,
    db: Vec<f32>,
}

impl Default for Spectrum {
    fn default() -> Self {
        Self {
            last: None,
            bins: vec![(0., 0.); N],
            db: vec![FLOOR; eq::WIDTH + 1],
        }
    }
}

impl Spectrum {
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

    fn column(&self, x: usize, rate: f64) -> f32 {
        let center = eq::hz(x as f64) * N as f64 / rate;
        if center > N as f64 / 2. {
            return FLOOR;
        }
        let lower = center.floor() as usize;
        let first = (eq::hz(x as f64 - 0.5) * N as f64 / rate).ceil() as usize;
        let last = (eq::hz(x as f64 + 0.5) * N as f64 / rate) as usize;
        let mut peak = self.magnitude(lower) * (1. - center.fract())
            + self.magnitude(lower + 1) * center.fract();
        for i in first..=last.min(N / 2) {
            peak = peak.max(self.magnitude(i));
        }
        (20. * peak.log10() as f32).clamp(FLOOR, 0.)
    }

    pub(super) fn update(
        &mut self,
        sound: &[f32],
        rate: f64,
        now: Instant,
        cx: &mut Context<Self>,
    ) {
        let elapsed = self.last.map_or(FRAME, |last| now.duration_since(last));
        if elapsed < FRAME {
            return;
        }
        self.last = Some(now);
        self.transform(sound);
        let mut changed = false;
        for x in 0..self.db.len() {
            let next = self
                .column(x, rate)
                .max(self.db[x] - 24. * elapsed.as_secs_f32());
            changed |= next != self.db[x];
            self.db[x] = next;
        }
        if changed {
            cx.notify();
        }
    }
}

impl Render for Spectrum {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let db = self.db.clone();
        canvas(
            |_, _, _| (),
            move |b, _, w, _| {
                let points = std::iter::once(b.bottom_left())
                    .chain(db.iter().enumerate().map(|(x, &v)| {
                        point(
                            b.left() + px(x as f32),
                            b.top() + b.size.height * (v / FLOOR),
                        )
                    }))
                    .chain(std::iter::once(b.bottom_right()));
                paint::path(w, points, 0., theme::mute().opacity(0.22));
            },
        )
        .size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn peak_frequency_frame_limit_and_release(cx: &mut gpui::TestAppContext) {
        let s = cx.new(|_| Spectrum::default());
        let wave: Vec<_> = (0..N)
            .map(|i| (TAU * i as f64 / 32.).sin() as f32)
            .collect();
        let now = Instant::now();
        s.update(cx, |s, cx| {
            s.update(&wave, 48000., now, cx);
            let (x, &peak) =
                s.db.iter()
                    .enumerate()
                    .max_by(|a, b| a.1.total_cmp(b.1))
                    .unwrap();
            assert!((eq::hz(x as f64) - 1500.).abs() < 10.);
            assert!(peak > -1.);
            s.update(&[], 48000., now + Duration::from_millis(30), cx);
            assert_eq!(s.db[x], peak);
            s.update(&[], 48000., now + Duration::from_millis(500), cx);
            assert!((s.db[x] - peak + 12.).abs() < 0.01);
            s.update(&[], 48000., now + Duration::from_secs(5), cx);
            assert!(s.db.iter().all(|v| *v == FLOOR));
        });
    }
}
