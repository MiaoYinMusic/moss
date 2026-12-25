//! What is heard of an audio track, in a form that can be compared before and after an
//! edit. Nothing here predicts what an edit does: playback works out the whole track, and
//! this says how loud each piece of a file is in it from frame to frame.

use std::ops::Range;

use super::AudioSpan;
use crate::project::takes::SEAM_MS;
use crate::{Clip, FadeType, Project, SAMPLE_RATE, Ticks, TrackId};

/// As long as the edge of a cut takes, see `CUT_SECONDS` of the engine.
const CUT_MS: f64 = 2.;
/// Nobody hears a smaller difference of the level: 60 dB below the sound itself.
const UNHEARD: f32 = 0.001;

/// A piece of a file with all that moves its level. Times are in frames of the song.
#[derive(Debug)]
pub(crate) struct Heard {
    pub is_selected: bool,
    pub span: AudioSpan,
    /// What playback makes one sound of. `span` is a part of it.
    whole: AudioSpan,
    /// Its sound began before it, so that it needs a short fade there.
    is_cut: bool,
    /// With both handles, and with the short fade behind a cut.
    range: Range<f64>,
    fades: Vec<Ramp>,
}

#[derive(Debug, PartialEq)]
struct Ramp {
    range: Range<f64>,
    kind: FadeType,
    curve: i8,
    is_incoming: bool,
}

impl Ramp {
    fn short(from: f64, frames: f64, is_incoming: bool) -> Self {
        Self {
            range: from..from + frames,
            kind: FadeType::Out,
            curve: 0,
            is_incoming,
        }
    }

    fn level(&self, frame: f64) -> f32 {
        let length = self.range.end - self.range.start;
        if length <= 0. {
            return 1.;
        }
        let part = |frames: f64| (frames / length) as f32;
        if self.kind == FadeType::Out && !self.is_incoming {
            // Its curve is that of a fade in, seen from the end.
            return self
                .kind
                .gain(part(self.range.end - frame), self.curve, true);
        }
        let into = part(frame - self.range.start);
        self.kind.gain(into, self.curve, self.is_incoming)
    }
}

impl Heard {
    /// Without the gain of its region.
    fn level(&self, frame: f64) -> f32 {
        match self.range.contains(&frame) {
            true => self.fades.iter().map(|fade| fade.level(frame)).product(),
            false => 0.,
        }
    }

    /// Whether the same part of the same file sounds at the same place, just as loud.
    fn is_same(&self, other: &Self) -> bool {
        let (a, b) = (&self.span, &other.span);
        (a.file, a.start, a.end, a.reversed) == (b.file, b.start, b.end, b.reversed)
            && (a.gain_db, a.speed, &a.flex, &a.pitch) == (b.gain_db, b.speed, &b.flex, &b.pitch)
            // The cut through a stretched region lies on a tick, not on a frame.
            && a.start_frame().abs_diff(b.start_frame()) <= 2
            && (self.fades == other.fades && self.range == other.range
                || moments([self, other].into_iter())
                    .all(|frame| (self.level(frame) - other.level(frame)).abs() < UNHEARD))
    }
}

/// Moments all over the time in which something is heard of these. The level moves
/// evenly from one edge to the next, so a few are enough.
fn moments<'a>(pieces: impl Iterator<Item = &'a Heard>) -> impl Iterator<Item = f64> {
    let ranges = pieces.flat_map(|p| p.fades.iter().map(|f| &f.range).chain([&p.range]));
    let mut edges: Vec<_> = ranges.flat_map(|r| [r.start, r.end]).collect();
    edges.sort_by(f64::total_cmp);
    let pairs: Vec<_> = edges.windows(2).map(|w| (w[0], w[1])).collect();
    // Less than half a frame is not heard.
    let pairs = pairs.into_iter().filter(|(a, b)| b - a > 0.5);
    pairs.flat_map(|(a, b)| (0..8).map(move |i| a + (b - a) * (f64::from(i) + 0.5) / 8.))
}

/// Whether nobody hears a difference.
pub(crate) fn same_sound<'a>(
    a: impl IntoIterator<Item = &'a Heard>,
    b: impl IntoIterator<Item = &'a Heard>,
) -> bool {
    let (mut a, mut b) = (a.into_iter(), b.into_iter());
    loop {
        match (a.next(), b.next()) {
            (Some(a), Some(b)) if a.is_same(b) => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// Whether the `new` region can sound like all of the `old` ones. Its file holds what was
/// heard of them, divided by the level that playback gives to the new region. So it has to
/// be at least as loud there, or the file would need more than there is.
pub(crate) fn can_replace(new: &[&Heard], old: &[&Heard]) -> bool {
    old.iter().all(|old| {
        let near = new
            .iter()
            .filter(|n| n.range.start < old.range.end && old.range.start < n.range.end);
        let near: Vec<_> = near.copied().collect();
        let level = |frame| near.iter().map(|n| n.level(frame)).sum::<f32>();
        moments(near.iter().copied().chain([*old]))
            .filter(|frame| old.range.contains(frame))
            .all(|frame| old.level(frame) < level(frame) + UNHEARD)
    })
}

impl Project {
    /// The whole track as playback works it out, cut where the selected regions begin and
    /// end. Each side of such a cut keeps its part of a fade that goes on behind it.
    pub(crate) fn heard(
        &self,
        track: TrackId,
        is_there: impl Fn(&Clip) -> bool,
        selected: impl Fn(&Clip) -> bool,
    ) -> Vec<Heard> {
        let mut windows = Vec::new();
        let keep = |window: &AudioSpan| windows.push(window.clone());
        let mut whole = self.solve(self.clips_on(track), is_there, |_| true, keep);
        // What was set at cuts that nobody hears says nothing about the sound.
        whole.iter_mut().for_each(|span| span.joined.clear());
        let mut pieces: Vec<(usize, bool, AudioSpan)> = Vec::new();
        let mut i = 0;
        for window in windows {
            while whole[i].end <= window.start {
                i += 1;
            }
            let is_selected = self.clip(window.clip).is_some_and(&selected);
            match pieces.last_mut() {
                Some((at, was, piece)) if (*at, *was) == (i, is_selected) => piece.extend(&window),
                _ => pieces.push((i, is_selected, window)),
            }
        }
        for (i, _, piece) in &mut pieces {
            self.cut_out(&whole[*i], piece);
        }
        let span = |at: usize| pieces.get(at).map(|(.., span)| span);
        let heard = pieces.iter().enumerate().map(|(at, (i, is_selected, it))| {
            let before = at.checked_sub(1).and_then(span);
            let (range, fades, is_cut) = self.listen(it, before, span(at + 1));
            Heard {
                is_selected: *is_selected,
                span: it.clone(),
                whole: whole[*i].clone(),
                is_cut,
                range,
                fades,
            }
        });
        heard.collect()
    }

    /// What the selected regions sound like in the song, for a file that begins with the
    /// first of them, and how many frames it needs before the first and behind the last.
    /// Each part comes with the whole sound that playback cuts it from.
    pub fn sound_to_join(
        &self,
        track: TrackId,
        (start, end): (Ticks, Ticks),
        selected: impl Fn(&Clip) -> bool,
    ) -> (Vec<(AudioSpan, AudioSpan)>, [i64; 2]) {
        let mut heard = self.heard(track, |c| !c.muted, selected);
        heard.retain(|h| h.is_selected);
        let [start_at, end_at] = [start, end].map(|tick| self.tempo.frames_at(tick as f64));
        // A frame more, so that the new region has the same short fade at a cut.
        let head = match heard.first() {
            Some(h) if h.is_cut && h.span.start == start => {
                (start_at - h.range.start).ceil() as i64 + 1
            }
            _ => 0,
        };
        let last = heard.iter().map(|h| h.range.end).fold(end_at, f64::max);
        let tail = match last > end_at {
            true => (last - end_at).ceil() as i64 + 1,
            false => 0,
        };
        let parts = heard.into_iter().map(|h| (h.span, h.whole));
        (parts.collect(), [head, tail])
    }

    /// Gives a piece of a whole span its part of the fades.
    fn cut_out(&self, whole: &AudioSpan, piece: &mut AudioSpan) {
        let ms = |a, b| self.tempo.frames_between(a, b) * 1000. / SAMPLE_RATE;
        let reaches = |kind, length: f64, over: f64| match kind {
            FadeType::Out => over < length,
            _ => over < length / 2.,
        };
        (piece.speed, piece.flex) = (whole.speed, whole.flex.clone());
        piece.handles_ms = whole.handles_ms;

        let before = whole.fade_in_before_ms + ms(whole.start, piece.start);
        piece.seam_before = whole.seam_before && piece.start == whole.start;
        piece.cross_in = whole.cross_in;
        piece.fade_in_curve = whole.fade_in_curve;
        (piece.fade_in_ms, piece.fade_in_before_ms) = (whole.fade_in_ms, before);
        if before > 0. {
            piece.handles_ms[0] = f64::INFINITY;
        }
        // Less than half a frame is not heard.
        if !reaches(whole.cross_in, whole.fade_in_ms, before + 0.01) {
            (piece.cross_in, piece.fade_in_curve) = (FadeType::Out, 0);
            (piece.fade_in_ms, piece.fade_in_before_ms) = (0., 0.);
        }

        let after = whole.fade_out_after_ms + ms(piece.end, whole.end);
        piece.seam_after = whole.seam_after && piece.end == whole.end;
        piece.cross_out = whole.cross_out;
        piece.fade_out_curve = whole.fade_out_curve;
        (piece.fade_out_ms, piece.fade_out_after_ms) = (whole.fade_out_ms, after);
        if after > 0. {
            piece.handles_ms[1] = f64::INFINITY;
        }
        // The end of a cut lies behind it.
        if !reaches(whole.cross_out, whole.fade_out_ms, after - CUT_MS) {
            (piece.cross_out, piece.fade_out_curve) = (FadeType::Out, 0);
            (piece.fade_out_ms, piece.fade_out_after_ms) = (0., 0.);
        }
    }

    /// The level as `Placed` of the engine makes it, without a sample of the file: from
    /// where to where, all that moves it, and whether it begins with a cut.
    fn listen(
        &self,
        span: &AudioSpan,
        before: Option<&AudioSpan>,
        next: Option<&AudioSpan>,
    ) -> (Range<f64>, Vec<Ramp>, bool) {
        let frames = |ms: f64| ms / 1000. * SAMPLE_RATE;
        let [start, end] = [span.start, span.end].map(|tick| self.tempo.frames_at(tick as f64));
        let (head, tail) = self.material(span).unwrap_or_default();
        let tail = (tail - (end - start)).max(0.);
        let mut range = start..end;
        let mut fades = Vec::new();

        let crosses = span.cross_in != FadeType::Out && span.fade_in_ms > 0.;
        let half = if crosses {
            span.fade_in_frames() / 2
        } else {
            0
        };
        let handle = f64::from(half.min(span.handle_frames(true)));
        let is_open = crosses && !span.seam_before && span.fade_in_before_ms == 0.;
        let is_cut = is_open
            || span.seam_before
            || head > 0. && (span.fade_in_ms == 0. || span.fade_in_before_ms > 0.);
        if is_open {
            range.start -= handle.min(head);
            if handle < f64::from(half) {
                fades.push(Ramp::short(start - handle, frames(CUT_MS), true));
            }
        } else if span.seam_before {
            let seam = before.map(|b| self.seam(b, Some(span)));
            fades.push(Ramp::short(start, seam.unwrap_or(frames(SEAM_MS)), true));
        } else if is_cut {
            fades.push(Ramp::short(start, frames(CUT_MS), true));
        }
        if span.fade_in_ms > 0. {
            let from = start - f64::from(half) - frames(span.fade_in_before_ms);
            fades.push(Ramp {
                range: from..from + f64::from(span.fade_in_frames()),
                kind: span.cross_in,
                curve: span.fade_in_curve,
                is_incoming: true,
            });
        }

        let crosses = span.cross_out != FadeType::Out && span.fade_out_ms > 0.;
        let half = if crosses {
            span.fade_out_frames().div_ceil(2)
        } else {
            0
        };
        let handle = f64::from(half.min(span.handle_frames(false)));
        if crosses && !span.seam_after && span.fade_out_after_ms == 0. {
            let heard = (handle + frames(CUT_MS)).min(f64::from(half));
            range.end += heard.min(tail);
            if handle < f64::from(half) {
                fades.push(Ramp::short(end + handle, frames(CUT_MS), false));
            }
        } else if span.seam_after || span.fade_out_ms == 0. || span.fade_out_after_ms > 0. {
            let length = match span.seam_after {
                true => self.seam(span, next),
                false => frames(CUT_MS),
            };
            range.end += length.min(tail);
            fades.push(Ramp::short(end, length, false));
        }
        if span.fade_out_ms > 0. {
            let to = end + f64::from(half) + frames(span.fade_out_after_ms);
            fades.push(Ramp {
                range: to - f64::from(span.fade_out_frames())..to,
                kind: span.cross_out,
                curve: span.fade_out_curve,
                is_incoming: false,
            });
        }
        (range, fades, is_cut)
    }

    /// In frames. The old take can run out, or the next part can end before the seam does.
    fn seam(&self, span: &AudioSpan, next: Option<&AudioSpan>) -> f64 {
        let whole = SEAM_MS / 1000. * SAMPLE_RATE;
        let Some(next) = next.filter(|n| span.seam_after && n.seam_before && n.start == span.end)
        else {
            return whole;
        };
        let body = self.tempo.frames_between(span.start, span.end);
        let (_, tail) = self.material(span).unwrap_or_default();
        let next = self.tempo.frames_between(next.start, next.end);
        whole.min(next).min((tail - body).max(0.))
    }
}
