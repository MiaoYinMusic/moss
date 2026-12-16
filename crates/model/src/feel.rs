//! Where the beginnings of notes and the hits of recordings should be: on a grid
//! that can swing, near those of another track, or with its groove.
//!
//! Nothing here changes a project. [`Editor::retime`](crate::Editor::retime) takes
//! what these compute. Times are ticks of the timeline, with fractions because
//! recordings are not bound to ticks.

use crate::{Bars, Ticks};

/// A grid in which the second of every two steps can come later or earlier. The
/// pairs are counted from each bar line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwingGrid {
    step: Ticks,
    beats: Option<f64>,
    /// Where the second step begins, as a part of the pair.
    swing: f64,
}

/// What a track does again and again: how far from the grid it plays at each step
/// of one or more bars, and how loud.
#[derive(Clone, Debug, PartialEq)]
pub struct Groove {
    grid: SwingGrid,
    stride: Ticks,
    bars: i64,
    steps: Vec<Option<GrooveStep>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GrooveStep {
    /// In ticks. Negative: before the grid line.
    pub late: f64,
    /// From 0 to 1.
    pub strength: f64,
}

/// Something that begins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Onset {
    pub at: f64,
    /// From 0 to 1: the velocity of a note, or how clear a hit is.
    pub strength: f64,
}

impl SwingGrid {
    pub const STRAIGHT: f64 = 0.5;

    /// `swing` is 0.5 for a straight grid, 2/3 for triplets and 0.75 for dotted
    /// notes. `None` if the step or the swing makes no sense.
    pub fn new(step: Ticks, swing: f64) -> Option<Self> {
        let is_possible = (1..=crate::MAX_TIME).contains(&step) && (0.25..=0.75).contains(&swing);
        is_possible.then_some(Self {
            step,
            swing,
            beats: None,
        })
    }

    /// Q-Swing accepts the window's full range, including extreme ratios.
    pub(crate) fn for_quantize(step: Ticks, swing: f64) -> Option<Self> {
        ((1..=crate::MAX_TIME).contains(&step) && (0.01..=0.99).contains(&swing)).then_some(Self {
            step,
            swing,
            beats: None,
        })
    }

    /// Recompute a beat grid in each meter, including inside a recording.
    pub fn in_beats(mut self, beats: f64) -> Option<Self> {
        self.beats = Some(beats);
        (beats.is_finite() && beats > 0.).then_some(self)
    }

    fn step_in(&self, signature: crate::TimeSignature) -> Ticks {
        self.beats.map_or(self.step, |n| {
            (n * signature.beat_length() as f64)
                .round()
                .clamp(1., crate::MAX_TIME as f64) as Ticks
        })
    }

    /// The grid line nearest to `at`, of two the later one. A bar line is always one.
    pub fn nearest(&self, bars: &Bars, at: f64) -> f64 {
        let bar = bars.at(at.floor() as Ticks);
        let (start, end) = (bar.start as f64, bar.end as f64);
        let pair = 2.0 * self.step_in(bar.signature) as f64;
        let first = start + ((at - start) / pair).floor() * pair;
        // As in `bend`, an odd step at the end of a bar is straight.
        let swing = if first + pair > end {
            Self::STRAIGHT
        } else {
            self.swing
        };
        let nearest = |a: f64, b: f64| {
            if (b - at).abs() <= (a - at).abs() {
                b
            } else {
                a
            }
        };
        let lines = [first + pair * swing, first + pair].map(|line| line.min(end));
        lines.into_iter().fold(first, nearest)
    }

    /// Bends time, so that what was straight swings. What lay between two grid
    /// lines stays between them, and nothing changes its place in the order.
    pub fn bend(&self, bars: &Bars, at: f64) -> f64 {
        let straight = Self {
            swing: Self::STRAIGHT,
            ..*self
        };
        self.bend_from(&straight, bars, at)
    }

    /// The same for music that swings already, as much as `now` says.
    pub fn bend_from(&self, now: &Self, bars: &Bars, at: f64) -> f64 {
        let bar = bars.at(at.floor() as Ticks);
        let pair = 2.0 * self.step_in(bar.signature) as f64;
        let into = at - bar.start as f64;
        let first = (into / pair).floor() * pair;
        // What is left of an odd bar, or of one that a new signature cuts short,
        // has no second step to move.
        if into < 0.0 || first + pair > (bar.end - bar.start) as f64 + 0.5 {
            return at;
        }
        let part = (into - first) / pair;
        let bent = if part < now.swing {
            part / now.swing * self.swing
        } else {
            1.0 - (1.0 - part) / (1.0 - now.swing) * (1.0 - self.swing)
        };
        bar.start as f64 + first + bent * pair
    }
}

impl Groove {
    pub const MAX_BARS: i64 = 16;

    /// Reads the groove of what is played, `bars` bars long. Of several onsets at
    /// one step of different bars, the middle one counts, so that a fill does not
    /// spoil it. `None` if nothing is played or the length makes no sense.
    pub fn of(onsets: &[Onset], time: &Bars, step: Ticks, bars: i64) -> Option<Self> {
        let grid = SwingGrid::new(step, SwingGrid::STRAIGHT)?;
        Self::on_grid(onsets, time, grid, bars)
    }

    pub fn on_grid(onsets: &[Onset], time: &Bars, grid: SwingGrid, bars: i64) -> Option<Self> {
        if !(1..=Self::MAX_BARS).contains(&bars) || onsets.is_empty() {
            return None;
        }
        // Give every bar of the pattern the same space. Otherwise a shorter
        // second bar can overwrite the end of the first one.
        let stride = time
            .signatures()
            .map(|(_, signature)| {
                let step = grid.step_in(signature);
                (signature.bar_length() + step - 1) / step
            })
            .max()?;
        let count = usize::try_from(stride * bars).ok()?;
        let mut groove = Self {
            grid,
            stride,
            bars,
            steps: Vec::new(),
        };
        let mut found: Vec<Vec<Onset>> = vec![Vec::new(); count.min(1 << 14)];
        for onset in onsets {
            let line = grid.nearest(time, onset.at);
            if let Some(there) = found.get_mut(groove.index(time, line)) {
                let at = onset.at - line;
                there.push(Onset { at, ..*onset });
            }
        }
        let steps = found.into_iter().map(|there| {
            (!there.is_empty()).then(|| GrooveStep {
                late: middle(there.iter().map(|onset| onset.at)),
                strength: middle(there.iter().map(|onset| onset.strength)),
            })
        });
        groove.steps = steps.collect();
        Some(groove)
    }

    pub fn step(&self) -> Ticks {
        self.grid.step
    }

    /// The same index for extraction, playback and reporting.
    pub fn index(&self, time: &Bars, line: f64) -> usize {
        let tick = line.round().max(0.) as Ticks;
        let bar = time.at(tick);
        let step = self.grid.step_in(bar.signature);
        ((bar.index % self.bars) * self.stride + (tick - bar.start) / step) as usize
    }

    /// From the first step of the first bar. `None` where nothing is played.
    pub fn steps(&self) -> &[Option<GrooveStep>] {
        &self.steps
    }

    /// Where an onset goes, and how loud this groove is there. Where the groove
    /// plays nothing, that is the grid line itself.
    pub fn place(&self, time: &Bars, at: f64) -> (f64, Option<f64>) {
        let grid = self.grid;
        // The nearest grid line is not always the right one: a very late step can be
        // nearer to the next line.
        let nearest = grid.nearest(time, at);
        // The last interval can be shorter than a step, e.g. quarters in 7/8.
        let tick = nearest as Ticks;
        let left = time.at((tick - 1).max(0));
        let right = time.at(tick);
        let step = grid.step_in(left.signature);
        let previous = left.start + (tick - left.start - 1).max(0) / step * step;
        let next = (tick + grid.step_in(right.signature)).min(right.end);
        let places = [previous as f64, nearest, next as f64].map(|line| {
            let step = self.index(time, line);
            let step = self.steps.get(step).copied().flatten();
            (
                line + step.map_or(0.0, |step| step.late),
                step.map(|step| step.strength),
            )
        });
        let distance = |place: &(f64, Option<f64>)| (place.0 - at).abs();
        let nearest = places
            .into_iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)));
        nearest.unwrap_or((at, None))
    }
}

fn middle(values: impl Iterator<Item = f64>) -> f64 {
    let mut values: Vec<f64> = values.collect();
    values.sort_unstable_by(f64::total_cmp);
    let half = values.len() / 2;
    match values.len() % 2 {
        _ if values.is_empty() => 0.0,
        1 => values[half],
        _ => (values[half - 1] + values[half]) / 2.0,
    }
}

/// Pairs of times, growing in both: what was at the first is wanted at the second.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Anchors(Vec<(f64, f64)>);

impl Anchors {
    /// Takes onsets to those of a reference that are not further away than `within` gives
    /// for their place. Each goes to the one nearest to it, and of two that want the same
    /// one, only the nearer goes there.
    pub fn toward(onsets: &[f64], reference: &[f64], within: impl Fn(f64) -> f64) -> Self {
        let mut reference = reference.to_vec();
        reference.sort_unstable_by(f64::total_cmp);
        let mut onsets = onsets.to_vec();
        onsets.sort_unstable_by(f64::total_cmp);
        let mut pairs: Vec<(f64, f64)> = Vec::new();
        for at in onsets {
            let next = reference.partition_point(|there| *there < at);
            let around = [next.checked_sub(1), Some(next)];
            let around = around
                .into_iter()
                .flatten()
                .filter_map(|i| reference.get(i));
            let nearest = around.min_by(|a, b| (*a - at).abs().total_cmp(&(*b - at).abs()));
            let Some(&there) = nearest.filter(|there| (*there - at).abs() <= within(at)) else {
                continue;
            };
            match pairs.last_mut() {
                // The notes of a chord go together.
                Some(last) if last.0 == at => {}
                Some(last) if last.1 == there => {
                    if (there - at).abs() < (there - last.0).abs() {
                        *last = (at, there);
                    }
                }
                _ => pairs.push((at, there)),
            }
        }
        Self(pairs)
    }

    pub fn pairs(&self) -> &[(f64, f64)] {
        &self.0
    }

    /// Hold each region edge still unless the onset there has a match.
    pub fn place_in(&self, at: f64, start: f64, end: f64) -> f64 {
        let next = self.0.partition_point(|p| p.0 <= at);
        let (x0, y0) = next
            .checked_sub(1)
            .map(|i| self.0[i])
            .filter(|p| p.0 >= start)
            .unwrap_or((start, start));
        let (x1, y1) = self
            .0
            .get(next)
            .copied()
            .filter(|p| p.0 < end)
            .unwrap_or((end, end));
        if x0 >= x1 {
            return at;
        }
        y0 + (at - x0) * (y1 - y0) / (x1 - x0)
    }

    /// What lies between two of them moves in proportion, so that nothing changes
    /// its place in the order. What is before the first or behind the last moves
    /// as far as that one.
    pub fn place(&self, at: f64) -> f64 {
        let next = self.0.partition_point(|pair| pair.0 <= at);
        let before = next.checked_sub(1).map(|i| self.0[i]);
        match (before, self.0.get(next).copied()) {
            (None, None) => at,
            (Some((from, to)), None) | (None, Some((from, to))) => at + to - from,
            (Some((x0, y0)), Some((x1, y1))) => y0 + (at - x0) * (y1 - y0) / (x1 - x0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TICKS_PER_QUARTER, TimeSignature};

    const BEAT: f64 = TICKS_PER_QUARTER as f64;
    const SIXTEENTH: Ticks = TICKS_PER_QUARTER / 4;
    const EIGHTH: Ticks = TICKS_PER_QUARTER / 2;

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} is not {b}");
    }

    fn onsets(at: &[f64]) -> Vec<Onset> {
        at.iter()
            .map(|at| Onset {
                at: *at,
                strength: 0.5,
            })
            .collect()
    }

    #[test]
    fn the_second_of_two_steps_swings() {
        let (bars, grid) = (Bars::default(), SwingGrid::new(EIGHTH, 2.0 / 3.0).unwrap());
        for (at, line) in [
            (0.1, 0.0),
            (0.45, 2.0 / 3.0),
            (0.7, 2.0 / 3.0),
            (0.9, 1.0),
            (3.95, 4.0),
            (5.6, 5.0 + 2.0 / 3.0),
        ] {
            near(grid.nearest(&bars, at * BEAT), line * BEAT);
        }
        let straight = SwingGrid::new(EIGHTH, 0.5).unwrap();
        near(straight.nearest(&bars, 0.4 * BEAT), 0.5 * BEAT);
        assert!(SwingGrid::new(0, 0.5).is_none() && SwingGrid::new(EIGHTH, 0.9).is_none());
    }

    #[test]
    fn bending_keeps_the_order_and_can_be_taken_back() {
        let (bars, grid) = (Bars::default(), SwingGrid::new(SIXTEENTH, 0.62).unwrap());
        near(grid.bend(&bars, 0.25 * BEAT), 0.31 * BEAT);
        near(grid.bend(&bars, 3.0 * BEAT), 3.0 * BEAT);
        let straight = SwingGrid::new(SIXTEENTH, 0.5).unwrap();
        let mut last = -1.0;
        for step in 0..1000 {
            let at = f64::from(step) * 97.3;
            let bent = grid.bend(&bars, at);
            assert!(bent > last);
            near(straight.bend_from(&grid, &bars, bent), at);
            last = bent;
        }
    }

    #[test]
    fn pairs_begin_at_each_bar_and_an_odd_step_is_left_alone() {
        let mut bars = Bars::default();
        bars.set(0, TimeSignature::new(7, 8));
        let grid = SwingGrid::new(EIGHTH, 0.7).unwrap();
        let eighth = EIGHTH as f64;
        near(grid.bend(&bars, 5.0 * eighth), 5.4 * eighth);
        near(grid.bend(&bars, 6.5 * eighth), 6.5 * eighth);
        near(grid.bend(&bars, 8.0 * eighth), 8.4 * eighth);
        near(grid.nearest(&bars, 6.8 * eighth), 7.0 * eighth);
        near(grid.nearest(&bars, 8.2 * eighth), 8.4 * eighth);
    }

    #[test]
    fn a_groove_is_read_and_put_on_something_else() {
        let bars = Bars::default();
        // Late on two and four, in eight bars, with one fill that is far off.
        let mut played = Vec::new();
        for bar in 0..8 {
            let start = f64::from(bar) * 4.0 * BEAT;
            played.extend([
                start,
                start + 1.0 * BEAT + 600.0,
                start + 3.0 * BEAT + 800.0,
            ]);
        }
        played[4] += 1500.0;
        let groove = Groove::of(&onsets(&played), &bars, SIXTEENTH, 1).unwrap();
        assert_eq!(groove.steps().len(), 16);
        let late = |step: usize| groove.steps()[step].map(|step| step.late);
        assert_eq!(
            (late(0), late(4), late(12)),
            (Some(0.0), Some(600.0), Some(800.0))
        );
        assert_eq!(late(2), None);
        near(
            groove.place(&bars, 21.0 * BEAT - 300.0).0,
            21.0 * BEAT + 600.0,
        );
        assert_eq!(groove.place(&bars, 22.0 * BEAT + 90.0), (22.0 * BEAT, None));
        assert!(Groove::of(&[], &bars, SIXTEENTH, 1).is_none());
    }

    #[test]
    fn groove_checks_both_sides_of_a_short_last_step() {
        let mut bars = Bars::default();
        bars.set(0, TimeSignature::new(7, 8));
        let edge = 3.5 * BEAT;
        // An early downbeat can be closer than beat seven and vice versa.
        for (played, target) in [
            (edge - 0.125 * BEAT, edge - 0.29 * BEAT),
            (edge - 0.375 * BEAT, edge - 0.21 * BEAT),
        ] {
            let groove = Groove::of(&onsets(&[played]), &bars, TICKS_PER_QUARTER, 1).unwrap();
            assert_eq!(groove.place(&bars, target), (played, Some(0.5)));
        }
    }

    #[test]
    fn a_groove_can_have_two_bars() {
        let bars = Bars::default();
        let played = onsets(&[0.0, 4.0 * BEAT + 500.0, 8.0 * BEAT, 12.0 * BEAT + 500.0]);
        let groove = Groove::of(&played, &bars, EIGHTH, 2).unwrap();
        assert_eq!(groove.steps().len(), 16);
        near(groove.place(&bars, 16.0 * BEAT + 50.0).0, 16.0 * BEAT);
        near(
            groove.place(&bars, 20.0 * BEAT + 50.0).0,
            20.0 * BEAT + 500.0,
        );
    }

    #[test]
    fn the_bass_goes_to_the_kick() {
        let kick = [0.0, 1000.0, 2000.0, 4000.0];
        let bass = [30.0, 900.0, 1070.0, 1500.0, 3100.0, 4040.0];
        let anchors = Anchors::toward(&bass, &kick, |_| 150.0);
        let expected = [(30.0, 0.0), (1070.0, 1000.0), (4040.0, 4000.0)];
        assert_eq!(anchors.pairs(), expected);
        near(anchors.place(30.0), 0.0);
        near(anchors.place(0.0), -30.0);
        near(anchors.place(550.0), 500.0);
        near(anchors.place(5000.0), 4960.0);
        let moved = bass.map(|at| anchors.place(at));
        assert!(moved.is_sorted());
        assert_eq!(Anchors::default().place(7.0), 7.0);
    }
}
