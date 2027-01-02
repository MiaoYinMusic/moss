//! Eight beats of levels, with a separate cached picture for each beat.

use super::drawing::Shape;
use super::family::live::Picture;
use super::parts::Frame;
use super::{Pos, Rect};
use gpui::point;
use std::rc::Rc;

const BEATS: usize = 8;
pub(super) const COLUMNS: usize = 100;
const WIDTH: usize = BEATS * COLUMNS;
/// In beats. A quick song and a late picture stay below it.
const JUMP: f64 = 0.5;

#[derive(Clone, Copy)]
struct Column<const N: usize> {
    levels: [f32; N],
    pass: u64,
}

#[derive(Clone)]
struct Beat<const N: usize> {
    columns: [Option<Column<N>>; COLUMNS],
    revision: u64,
    last_revision: u64,
    pass: u64,
}

impl<const N: usize> Default for Beat<N> {
    fn default() -> Self {
        Self {
            columns: [None; COLUMNS],
            revision: 0,
            last_revision: 0,
            pass: 0,
        }
    }
}

#[derive(Default)]
pub(super) struct History<const N: usize> {
    beats: [Rc<Beat<N>>; BEATS],
    beat: Option<f64>,
    pass: u64,
    revision: u64,
    resting: bool,
}

fn column(beat: f64) -> f64 {
    (beat * COLUMNS as f64).floor()
}

fn slot(column: f64) -> usize {
    column.rem_euclid(WIDTH as f64) as usize
}

impl<const N: usize> History<N> {
    /// `beat` is the place in the song that these levels belong to, in beats. The levels have the
    /// unit of the picture's axis, because only there the line between two of them is straight.
    /// Returns true when a picture changes.
    pub fn add(&mut self, beat: f64, levels: [f32; N]) -> bool {
        let to = column(beat);
        if !to.is_finite() {
            return false;
        }
        let before = (self.resting, self.revision);
        self.resting = false;
        if let Some(last) = self.beat {
            let from = column(last);
            let previous = slot(from);
            if to <= from && from - to <= 2. {
                self.write(previous, levels);
                self.beat = Some(last.max(beat));
                return before != (self.resting, self.revision);
            }
            if to > from && beat - last < JUMP {
                self.go_on(previous, (to - from) as usize, levels);
                self.beat = Some(beat);
                return before != (self.resting, self.revision);
            }
            self.pass += 1;
        }
        self.beat = Some(beat);
        self.write(slot(to), levels);
        before != (self.resting, self.revision)
    }

    /// Readings come less often than columns. A straight line joins them, not a stair.
    fn go_on(&mut self, previous: usize, steps: usize, levels: [f32; N]) {
        let last = self.beats[previous / COLUMNS].columns[previous % COLUMNS];
        let last = last.expect("the head has a column").levels;
        for step in 1..=steps {
            let index = (previous + step) % WIDTH;
            if index == 0 {
                // The next pass begins at the left, without a gap on either side.
                self.pass += 1;
            }
            let way = step as f32 / steps as f32;
            let between = |n: usize| last[n] * (1. - way) + levels[n] * way;
            self.write(index, std::array::from_fn(between));
        }
    }

    fn write(&mut self, index: usize, mut levels: [f32; N]) {
        let beat = &mut self.beats[index / COLUMNS];
        let index = index % COLUMNS;
        if let Some(old) = beat.columns[index].filter(|old| old.pass == self.pass) {
            for (level, old) in levels.iter_mut().zip(old.levels) {
                *level = level.max(old);
            }
            if levels == old.levels {
                return;
            }
        }
        self.revision += 1;
        let beat = Rc::make_mut(beat);
        beat.columns[index] = Some(Column {
            levels,
            pass: self.pass,
        });
        beat.pass = self.pass;
        beat.revision = self.revision;
        if index == COLUMNS - 1 {
            beat.last_revision = self.revision;
        }
    }

    /// The next levels were not heard behind the last ones, because the song has jumped. No line
    /// joins them, however near they are.
    pub fn leave(&mut self) {
        if self.beat.take().is_some() {
            self.pass += 1;
        }
    }

    /// The song stands still. The picture stays, quieter.
    /// Returns true the first time the song comes to rest.
    pub fn rest(&mut self) -> bool {
        !std::mem::replace(&mut self.resting, true)
    }

    /// The write head, from 0 to 1 of the whole width, once something was added.
    pub fn head(&self) -> Option<f32> {
        self.beat
            .map(|beat| slot(column(beat)) as f32 / WIDTH as f32)
    }

    /// The highest level of a channel in all that one still sees, also of the pass before.
    pub fn highest(&self, channel: usize) -> Option<f32> {
        let columns = self.beats.iter().flat_map(|beat| beat.columns.iter());
        let levels = columns.flatten().map(|column| column.levels[channel]);
        levels.reduce(f32::max)
    }

    /// Always eight, from left to right.
    pub fn pieces(
        &self,
        (x, y, width, height): Frame,
        of: &[f64],
        draw: impl Fn(&Piece<N>, Rect) -> Vec<Shape> + Clone + 'static,
    ) -> Vec<Picture> {
        // Between two whole points there is no seam.
        let edge = |n: usize| (x + n as f32 * width / BEATS as f32).round();
        self.beats
            .iter()
            .enumerate()
            .map(|(number, beat)| {
                let before = number.checked_sub(1).map(|n| &self.beats[n]);
                // A pass change dims only pieces that had a bright column.
                let revision = beat.revision as f64;
                let revision = if beat.pass == self.pass {
                    revision
                } else {
                    -revision
                };
                let last = before.map_or(0., |beat| beat.last_revision as f64);
                let mut numbers = vec![revision, f64::from(u8::from(self.resting)), last];
                numbers.extend(
                    of.iter()
                        .map(|&n| if n.is_nan() { f64::INFINITY } else { n }),
                );
                let piece = Piece {
                    number,
                    resting: self.resting,
                    pass: self.pass,
                    beat: Rc::clone(beat),
                    before: before.cloned(),
                };
                let draw = draw.clone();
                Picture {
                    at: (edge(number), y, edge(number + 1) - edge(number), height),
                    of: numbers,
                    draw: Box::new(move |b| draw(&piece, b)),
                }
            })
            .collect()
    }
}

pub(super) struct Piece<const N: usize> {
    #[cfg_attr(not(any(test, feature = "capture")), expect(dead_code))]
    pub number: usize,
    pub resting: bool,
    pass: u64,
    beat: Rc<Beat<N>>,
    before: Option<Rc<Beat<N>>>,
}

impl<const N: usize> Piece<N> {
    pub fn runs(&self) -> Vec<Run<N>> {
        let columns = &self.beat.columns;
        let before = self.before.as_ref().and_then(|b| b.columns[COLUMNS - 1]);
        let mut start = 0;
        let mut runs = Vec::new();
        for group in columns.chunk_by(|a, b| a.map(|c| c.pass) == b.map(|c| c.pass)) {
            if let Some(first) = group[0] {
                let mut points = Vec::new();
                if start == 0
                    && let Some(last) = before.filter(|last| last.pass == first.pass)
                {
                    points.push((-1. / COLUMNS as f32, last.levels));
                }
                points.extend(
                    group
                        .iter()
                        .flatten()
                        .enumerate()
                        .map(|(n, c)| ((start + n) as f32 / COLUMNS as f32, c.levels)),
                );
                runs.push(Run {
                    is_now: first.pass == self.pass,
                    columns: points,
                });
            }
            start += group.len();
        }
        runs
    }
}

pub(super) struct Run<const N: usize> {
    pub is_now: bool,
    pub columns: Vec<(f32, [f32; N])>,
}

impl<const N: usize> Run<N> {
    pub fn line(&self, n: usize, b: Rect, y: impl Fn(f32) -> f32) -> Vec<Pos> {
        self.columns
            .iter()
            .map(|(x, levels)| b.origin + point(b.size.width * *x, b.size.height * y(levels[n])))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{px, size};
    use std::cell::RefCell;

    const FRAME: Frame = (0., 0., 800., 50.);

    fn numbers<const N: usize>(history: &History<N>) -> Vec<Vec<f64>> {
        history
            .pieces(FRAME, &[7., f64::NAN], |_, _| Vec::new())
            .into_iter()
            .map(|picture| picture.of)
            .collect()
    }

    fn changed(before: &[Vec<f64>], after: &[Vec<f64>]) -> Vec<usize> {
        before
            .iter()
            .zip(after)
            .enumerate()
            .filter_map(|(n, (before, after))| (before != after).then_some(n))
            .collect()
    }

    fn read<const N: usize>(history: &History<N>, number: usize) -> (bool, Vec<Run<N>>) {
        let seen = Rc::new(RefCell::new(None));
        let output = Rc::clone(&seen);
        let pictures = history.pieces(FRAME, &[], move |piece, _| {
            assert_eq!(piece.number, number);
            output.replace(Some((piece.resting, piece.runs())));
            Vec::new()
        });
        let (x, y, w, h) = pictures[number].at;
        assert_eq!(pictures.len(), 8);
        assert_eq!(x, number as f32 * 100.);
        assert_eq!(w, 100.);
        let b = Rect::new(point(px(x), px(y)), size(px(w), px(h)));
        (pictures[number].draw)(b);
        seen.take().unwrap()
    }

    #[test]
    fn the_highest_level_goes_when_the_next_pass_writes_over_it() {
        let mut history = History::default();
        assert_eq!(history.highest(1), None);
        for (beat, level) in [(0., -20.), (0.01, 3.), (0.02, -20.)] {
            history.add(beat, [9., level]);
        }
        assert_eq!(history.highest(1), Some(3.));
        // It is still seen, as the pass before.
        history.add(8., [9., -12.]);
        assert_eq!(history.highest(1), Some(3.));
        history.add(8.01, [9., -12.]);
        assert_eq!(history.highest(1), Some(-12.));
    }

    #[test]
    fn only_the_piece_at_the_head_changes() {
        let mut history = History::default();
        history.add(2.011, [0.1]);
        let before = numbers(&history);
        history.add(2.021, [0.2]);
        let after = numbers(&history);
        assert_eq!(changed(&before, &after), [2]);
        assert_eq!(after[2][3], 7.);
        assert!(after.iter().flatten().all(|n| !n.is_nan()));
        assert_eq!(numbers(&history), after);
    }

    #[test]
    fn the_next_picture_changes_when_its_joining_column_changes() {
        let mut history = History::default();
        history.add(0.991, [0.1]);
        let before = numbers(&history);
        history.add(0.995, [0.2]);
        let after = numbers(&history);
        assert_eq!(changed(&before, &after), [0, 1]);
        assert_eq!(before[1][0], after[1][0]);
        assert_ne!(before[1][2], after[1][2]);
    }

    #[test]
    fn the_largest_level_stays_in_each_column_even_if_the_clock_slips_back() {
        let mut history = History::default();
        history.add(0.251, [0.9, 0.1]);
        history.add(0.255, [0.1, 0.7]);
        history.add(0.231, [0.4, 0.8]);
        assert_eq!(history.head(), Some(25. / 800.));
        let (_, runs) = read(&history, 0);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].columns, [(0.25, [0.9, 0.8])]);
        let before = numbers(&history);
        history.add(0.258, [0.5, 0.6]);
        assert_eq!(numbers(&history), before);
    }

    #[test]
    fn a_jump_dims_older_columns_and_leaves_a_gap() {
        let mut history = History::default();
        history.add(0.25, [0.8]);
        history.add(1.011, [0.7]);
        let before = numbers(&history);
        history.add(1.601, [0.2]);
        assert_eq!(changed(&before, &numbers(&history)), [1]);
        assert!(!read(&history, 0).1[0].is_now);
        let (_, runs) = read(&history, 1);
        assert_eq!(runs.len(), 2);
        assert!(!runs[0].is_now);
        assert!(runs[1].is_now);
        assert_eq!(runs[1].columns, [(0.60, [0.2])]);
    }

    #[test]
    fn no_line_joins_levels_on_both_sides_of_a_short_jump() {
        let mut history = History::default();
        history.add(0.25, [0.9]);
        history.leave();
        // Nothing was heard since, so this is no other jump.
        history.leave();
        history.add(0.35, [0.3]);
        let (_, runs) = read(&history, 0);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].columns, [(0.25, [0.9])]);
        assert_eq!(runs[1].columns, [(0.35, [0.3])]);
        assert!(!runs[0].is_now && runs[1].is_now);
    }

    #[test]
    fn half_a_beat_and_a_larger_backward_slip_start_new_passes() {
        let mut history = History::default();
        history.add(0.25, [0.9]);
        history.add(0.75, [0.7]);
        let (_, runs) = read(&history, 0);
        assert_eq!(runs.len(), 2);
        assert!(!runs[0].is_now && runs[1].is_now);
        history.add(0.25, [0.3]);
        let (_, runs) = read(&history, 0);
        assert_eq!(runs[0].columns, [(0.25, [0.3])]);
        assert!(runs[0].is_now && !runs[1].is_now);
    }

    #[test]
    fn the_previous_pass_stays_ahead_of_the_head_after_wrapping() {
        let mut history = History::default();
        history.add(0.001, [0.1]);
        history.add(0.041, [0.4]);
        for n in 1..80 {
            history.add(0.041 + f64::from(n) * 0.1, [0.5]);
        }
        history.add(7.971, [0.7]);
        history.add(8.001, [0.2]);
        assert_eq!(history.head(), Some(0.));
        let (_, runs) = read(&history, 0);
        assert_eq!(runs.len(), 2);
        assert!(runs[0].is_now);
        assert_eq!(runs[0].columns, [(0., [0.2])]);
        assert!(!runs[1].is_now);
        assert_eq!(runs[1].columns[0].0, 0.01);
        let (_, last) = read(&history, 7);
        assert!(!last[0].is_now);
        // Nothing of an older pass is left behind the head.
        let (_, [end]) = *last[0].columns.last().unwrap();
        assert!(0.2 < end && end < 0.7, "{end}");
    }

    #[test]
    fn a_line_and_not_a_stair_joins_two_readings() {
        let mut history = History::default();
        history.add(0.011, [0.]);
        history.add(0.051, [0.5]);
        let (_, runs) = read(&history, 0);
        assert_eq!(runs.len(), 1);
        let columns = [(0.01, 0.), (0.02, 0.125), (0.03, 0.25), (0.04, 0.375)];
        let columns = columns.map(|(x, level)| (x, [level]));
        assert_eq!(runs[0].columns[..4], columns);
        assert_eq!(runs[0].columns[4..], [(0.05, [0.5])]);
    }

    #[test]
    fn lines_join_across_pieces_within_a_pass() {
        let mut history = History::default();
        history.add(0.981, [0., 0.4]);
        history.add(1.011, [0.2, 0.6]);
        let (_, left) = read(&history, 0);
        let (_, right) = read(&history, 1);
        let b = Rect::new(Pos::default(), size(px(100.), px(50.)));
        let next = Rect::new(point(px(100.), px(0.)), b.size);
        let left = left[0].line(1, b, |level| 1. - level);
        let right = right[0].line(1, next, |level| 1. - level);
        assert_eq!(left.last(), right.first());
        assert_eq!(right[0].x, px(99.));
        assert_eq!(right[1].x, px(100.));
        history.add(0.981, [0.3, 0.8]);
        history.add(0.991, [0.4, 0.9]);
        assert_eq!(read(&history, 1).1[0].columns[0].0, 0.);
    }

    #[test]
    fn resting_refreshes_each_picture_once_and_play_resumes_the_pass() {
        let mut history = History::default();
        history.add(0.081, [0.1]);
        let playing = numbers(&history);
        history.rest();
        let resting = numbers(&history);
        assert_eq!(changed(&playing, &resting), [0, 1, 2, 3, 4, 5, 6, 7]);
        assert!(read(&history, 0).0);
        history.rest();
        assert_eq!(numbers(&history), resting);
        history.add(0.075, [0.1]);
        assert_eq!(numbers(&history), playing);
        assert!(!read(&history, 0).0);
        history.add(0.091, [0.4]);
        let (_, runs) = read(&history, 0);
        assert_eq!(runs.len(), 1);
        assert!(runs[0].is_now);
        assert_eq!(runs[0].columns, [(0.08, [0.1]), (0.09, [0.4])]);
    }

    #[test]
    fn neighbors_meet_at_a_whole_point_whatever_the_width_is() {
        let history = History::<1>::default();
        let pictures = history.pieces((68., 52., 594., 144.), &[], |_, _| Vec::new());
        assert_eq!(pictures[0].at.0, 68.);
        for pair in pictures.windows(2) {
            let [left, right] = [pair[0].at, pair[1].at];
            assert_eq!(left.0 + left.2, right.0);
            assert_eq!(right.0.fract(), 0.);
        }
        assert_eq!(pictures[7].at.0 + pictures[7].at.2, 68. + 594.);
    }
}
