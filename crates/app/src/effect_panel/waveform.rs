//! Window-local Sampler viewport and frame editing.
use super::*;
use gpui::ScrollEvent;
use moss_project_model::Zone;
use moss_project_session::sampler::room_for_fade;

#[path = "slices.rs"]
pub(in crate::effect_panel) mod slices;

pub(in crate::effect_panel) const WIDTH: f64 = 838.;

/// The part of a file that a window shows, `WIDTH` points wide.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::effect_panel) struct View {
    pub(in crate::effect_panel) first: f64,
    pub(in crate::effect_panel) span: f64,
    pub(in crate::effect_panel) frames: u64,
}

impl View {
    pub(in crate::effect_panel) fn whole(frames: u64) -> Self {
        Self {
            first: 0.,
            span: frames as f64,
            frames,
        }
    }
    pub(in crate::effect_panel) fn is_whole(self) -> bool {
        self.span >= self.frames as f64
    }
    /// How many points a frame is from the left end.
    pub(in crate::effect_panel) fn along(self, frame: f64) -> f32 {
        ((frame - self.first) * WIDTH / self.span) as f32
    }
    /// The frame that is so many points from there.
    pub(in crate::effect_panel) fn frame_at(self, x: f32) -> f64 {
        self.first + f64::from(x) * self.span / WIDTH
    }
    pub(in crate::effect_panel) fn pan(&mut self, first: f64) {
        self.first = first.clamp(0., self.frames as f64 - self.span);
    }
    pub(in crate::effect_panel) fn zoom(&mut self, fraction: f64, factor: f64) {
        let old = self.span;
        self.span = (old / factor.max(0.01)).max(100.).min(self.frames as f64);
        self.pan(self.first + (old - self.span) * fraction.clamp(0., 1.));
    }
}

/// Whether the wheel zooms. What a hand has begun goes on like that until it ends, also if the key
/// for it is up meanwhile.
#[derive(Clone, Copy, Default)]
pub(in crate::effect_panel) struct Wheel(Option<(std::time::Instant, bool)>);

impl Wheel {
    pub(in crate::effect_panel) fn zooms(&mut self, e: &ScrollEvent) -> bool {
        let zooms = match self.0 {
            Some((at, zooms))
                if at.elapsed().as_millis() < 150 && e.touch_phase != gpui::TouchPhase::Started =>
            {
                zooms
            }
            _ => widgets::wheel_zooms(e.modifiers),
        };
        self.0 = Some((std::time::Instant::now(), zooms));
        zooms
    }
}

pub(in crate::effect_panel) struct Trim;

impl Trim {
    /// Moves one end of a sample or its loop by so many frames.
    /// With `together`, the other end moves too.
    pub(in crate::effect_panel) fn moved(
        view: &ZoneView,
        end: usize,
        together: bool,
        delta: i64,
    ) -> Zone {
        let frames = view.frames();
        let mut z = view.zone;
        let shift = |n: u64| n.saturating_add_signed(delta);
        let pair = |a: u64, b: u64, low: u64, high: u64| {
            let length = b - a;
            let start = shift(a).clamp(low, high.saturating_sub(length).max(low));
            (start, start + length)
        };
        if together && matches!(end, 0 | 1) {
            let (start, end) = pair(z.start, z.end, 0, frames);
            z.sustain = z
                .sustain
                .map(|(a, b)| (start + (a - z.start), start + (b - z.start)));
            z.start = start;
            z.end = end;
        } else {
            let (mut a, mut b) = z.sustain.unwrap_or((z.start, z.end));
            match end {
                0 => z.start = shift(z.start).min(z.end - 1),
                1 => z.end = shift(z.end).min(frames).max(z.start + 1),
                2 | 3 if together => (a, b) = pair(a, b, z.start, z.end),
                2 => a = shift(a).clamp(z.start, b - 1),
                3 => b = shift(b).clamp(a + 1, z.end),
                _ => z.crossfade = z.crossfade.saturating_add_signed(delta.saturating_neg()),
            }
            if z.sustain.is_some() {
                a = a.clamp(z.start, z.end - 1);
                b = b.clamp(a + 1, z.end);
                z.crossfade = z.crossfade.min((b - a) / 2);
                if !view.has_old_loop() {
                    z.crossfade = z.crossfade.min(room_for_fade(frames, (a, b)));
                }
                z.sustain = Some((a, b));
            }
        }
        z
    }
}

/// The lowest and the highest sample of these frames.
pub(in crate::effect_panel) fn column(view: &ZoneView, from: f64, to: f64) -> (f32, f32) {
    if let Some(samples) = &view.samples
        && to - from < 256.
    {
        let start = (from as usize).min(samples.len() / 2);
        let end = (to.ceil() as usize).clamp(start, samples.len() / 2);
        return samples[start * 2..end * 2]
            .iter()
            .fold((0f32, 0f32), |(lo, hi), &s| (lo.min(s), hi.max(s)));
    }
    let Some(peaks) = &view.peaks else {
        return (0., 0.);
    };
    let ratio = peaks.frames() as f64 / view.frames() as f64;
    peaks.range(
        peaks.level_for(((to - from) * ratio) as usize),
        (from * ratio) as usize..(to * ratio).ceil() as usize,
    )
}

impl ZoneView {
    /// Of its whole file, or as many as one knows of it.
    pub(in crate::effect_panel) fn frames(&self) -> u64 {
        self.samples
            .as_ref()
            .map_or_else(
                || {
                    self.peaks
                        .as_ref()
                        .map_or(self.zone.end, |p| p.frames() as u64)
                },
                |data| data.len() as u64 / 2,
            )
            .max(self.zone.end)
    }
}
