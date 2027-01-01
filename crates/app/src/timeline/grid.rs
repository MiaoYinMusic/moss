//! The grid: which lines are drawn, and what things snap to.

use gpui::Modifiers;
use moss_project_model::{
    Bar, Bars, MAX_TIME, TICKS_PER_SHOWN_TICK, TICKS_PER_WHOLE, Ticks, TimeSignature,
};
use moss_ui_kit::words::Text;
use serde::{Deserialize, Serialize};

use crate::timeline::SIDEWAYS;

/// Lines never get closer than this, in logical pixels.
const MIN_LINE_PX: f64 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Snap {
    /// The finest lines that are drawn.
    Smart,
    Bar,
    Beat,
    Division,
}

impl Snap {
    pub const ALL: [Self; 4] = [Self::Smart, Self::Bar, Self::Beat, Self::Division];

    pub fn label(self) -> Text {
        match self {
            Self::Smart => n!("Smart"),
            Self::Bar => n!("Bar"),
            Self::Beat => n!("Beat"),
            Self::Division => n!("Division"),
        }
    }
}

/// Divisions of a whole note to choose from: 16 means sixteenth notes. Those
/// with a factor of three are triplets.
pub const DIVISIONS: [u8; 12] = [4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 128, 192];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grid {
    pub snap: Snap,
    /// Whether to snap at all.
    pub is_on: bool,
    /// One of [`DIVISIONS`].
    pub division: u8,
}

impl Default for Grid {
    fn default() -> Self {
        Self {
            snap: Snap::Smart,
            is_on: true,
            division: 16,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    /// The bar with this index.
    Bar(i64),
    /// The first beat of a group, in signatures that have groups of beats, such as 6/8.
    Group,
    Beat,
    Division,
}

/// How long one of [`DIVISIONS`] is.
pub fn length(division: u8) -> Ticks {
    TICKS_PER_WHOLE / Ticks::from(division)
}

/// Whether a division of this length has its lines at even distances: on the beats, or as equal
/// parts of a group of beats. Without groups, equal parts of the bar are enough, so quarter
/// triplets fit 4/4, but neither 3/4 nor 6/8.
pub fn fits(division: Ticks, signature: TimeSignature) -> bool {
    let whole = match signature.beats_in_group() {
        1 => signature.bar_length(),
        _ => signature.group_length(),
    };
    division % signature.beat_length() == 0 || whole % division == 0
}

/// The next finer division that [fits](fits) and has all the places of this one.
pub fn finer(division: u8, signature: TimeSignature) -> Option<u8> {
    let holds_all = |it: &u8| *it > division && it.is_multiple_of(division);
    DIVISIONS
        .into_iter()
        .find(|it| holds_all(it) && fits(length(*it), signature))
}

/// The note value of one of [`DIVISIONS`].
pub fn note_value(division: u8) -> String {
    let triplet = match division {
        6 => t!("1/4 Triplet"),
        12 => t!("1/8 Triplet"),
        24 => t!("1/16 Triplet"),
        48 => t!("1/32 Triplet"),
        96 => t!("1/64 Triplet"),
        192 => t!("1/128 Triplet"),
        _ => return format!("1/{division}"),
    };
    triplet.to_owned()
}

/// How long a division is in this signature. One that does not [fit](fits) gives way to the
/// beats, as its own lines would lie at uneven distances between them.
pub fn division_in(division: Ticks, signature: TimeSignature) -> Ticks {
    match fits(division, signature) {
        true => division,
        false => signature.beat_length(),
    }
}

impl Grid {
    /// As it was chosen, whether or not it [fits](fits).
    pub fn division_length(&self) -> Ticks {
        length(self.division)
    }

    /// See [`division_in`].
    pub fn division_in(&self, signature: TimeSignature) -> Ticks {
        division_in(self.division_length(), signature)
    }

    /// What divides a bar at this zoom, beginning with the longest. These are the lines that are
    /// drawn, and what Smart snaps to.
    fn steps(
        &self,
        signature: TimeSignature,
        ticks_per_px: f64,
    ) -> impl Iterator<Item = (Ticks, Line)> + Clone + use<> {
        let (group, beat) = (signature.group_length(), signature.beat_length());
        let division = self.division_in(signature);
        // Without groups, or if the division lies on the beats, their lines would be the same.
        let group = (group != beat).then_some((group, Line::Group));
        let division = (division % beat != 0).then_some((division, Line::Division));
        [group, Some((beat, Line::Beat)), division]
            .into_iter()
            .flatten()
            .filter(move |(step, _)| is_visible(*step, ticks_per_px))
    }

    /// Nudging and quantizing need a single interval even when Smart shows
    /// both beats and divisions that don't coincide.
    pub fn step(&self, signature: TimeSignature, ticks_per_px: f64) -> Ticks {
        match self.snap {
            Snap::Bar => signature.bar_length(),
            Snap::Beat => signature.beat_length(),
            Snap::Division => self.division_in(signature),
            Snap::Smart => {
                let steps = self.steps(signature, ticks_per_px);
                steps.map(|(step, _)| step).min().unwrap_or_else(|| {
                    signature.bar_length() * bars_between(signature, MIN_LINE_PX, ticks_per_px)
                })
            }
        }
    }

    /// Whether things go to lines, and not where the pointer is.
    fn pulls(&self, modifiers: Modifiers) -> bool {
        match modifiers.control {
            true => !modifiers.shift,
            false => self.is_on,
        }
    }

    /// Whether a drag `way` pixels aside from its press is about the time. A hand that goes up
    /// or down, or that slips, does not mean the little way it goes aside, and the lines would
    /// pull at what nobody has moved. Without them, a drag that `was_aside` can end closer, too.
    pub fn goes_aside(&self, way: f32, modifiers: Modifiers, was_aside: &mut bool) -> bool {
        let is_far = way.abs() >= SIDEWAYS;
        *was_aside |= is_far;
        is_far || *was_aside && way != 0.0 && !self.pulls(modifiers)
    }

    /// The point to which `tick` snaps, at this zoom.
    ///
    /// While dragging, Control gives divisions, or parts of them as far as they
    /// can be told apart on screen, and Control-Shift gives single ticks, as they are shown.
    pub fn snap(&self, tick: f64, bars: &Bars, ticks_per_px: f64, modifiers: Modifiers) -> Ticks {
        let tick = tick.clamp(0.0, MAX_TIME as f64);
        let bar = bars.at(tick as Ticks);
        let nearest = |step: Ticks| {
            let in_bar = tick - bar.start as f64;
            let before = bar.start + (in_bar / step as f64) as Ticks * step;
            // The last step of a bar may be a short one.
            let after = (before + step).min(bar.end);
            if tick - (before as f64) < after as f64 - tick {
                before
            } else {
                after
            }
        };
        if !self.pulls(modifiers) {
            return nearest(TICKS_PER_SHOWN_TICK);
        }
        if modifiers.control {
            let mut step = self.division_in(bar.signature);
            while step % (2 * TICKS_PER_SHOWN_TICK) == 0 && is_visible(step / 2, ticks_per_px) {
                step /= 2;
            }
            return nearest(step);
        }
        match self.snap {
            Snap::Bar => nearest(bar.signature.bar_length()),
            Snap::Beat => nearest(bar.signature.beat_length()),
            Snap::Division => nearest(self.division_in(bar.signature)),
            Snap::Smart => (self.steps(bar.signature, ticks_per_px))
                .map(|(step, _)| nearest(step))
                .min_by(|a, b| {
                    (*a as f64 - tick)
                        .abs()
                        .total_cmp(&(*b as f64 - tick).abs())
                })
                .unwrap_or_else(|| {
                    let every = bars_between(bar.signature, MIN_LINE_PX, ticks_per_px);
                    let before = bar.index / every * every;
                    let [before, after] = [before, before + every].map(|i| bars.get(i).start);
                    if tick - (before as f64) < after as f64 - tick {
                        before
                    } else {
                        after
                    }
                }),
        }
    }

    /// Calls `draw` for every line in `from..to`, at this zoom. Zoomed out, only
    /// every second, fourth, eighth… bar gets one.
    pub fn lines(
        &self,
        bars: &Bars,
        ticks_per_px: f64,
        from: Ticks,
        to: Ticks,
        mut draw: impl FnMut(Ticks, Line),
    ) {
        let mut bar = bars.at(from);
        while bar.start < to {
            let every = bars_between(bar.signature, MIN_LINE_PX, ticks_per_px);
            if bar.index % every == 0 {
                draw(bar.start, Line::Bar(bar.index));
            }
            let steps = self.steps(bar.signature, ticks_per_px);
            for (i, (step, line)) in steps.clone().enumerate() {
                let offsets = (1..).map(|n| n * step);
                for offset in offsets.take_while(|offset| bar.start + offset < bar.end) {
                    let mut longer = steps.clone().take(i);
                    if longer.all(|(longer, _)| offset % longer != 0) {
                        draw(bar.start + offset, line);
                    }
                }
            }
            bar = bars.get((bar.index / every + 1) * every);
        }
    }
}

fn is_visible(step: Ticks, ticks_per_px: f64) -> bool {
    step as f64 >= MIN_LINE_PX * ticks_per_px
}

/// The distance, in bars, of lines that are at least `min_px` apart.
pub fn bars_between(signature: TimeSignature, min_px: f64, ticks_per_px: f64) -> i64 {
    let mut every = 1;
    while ((every * signature.bar_length()) as f64) < min_px * ticks_per_px {
        every *= 2;
    }
    every
}

/// Bars whose lines are at least `min_px` apart, until `end`.
pub fn bars_apart(
    bars: &Bars,
    end: Ticks,
    min_px: f64,
    ticks_per_px: f64,
) -> impl Iterator<Item = Bar> {
    let next = move |bar: &Bar| {
        let every = bars_between(bar.signature, min_px, ticks_per_px);
        Some(bars.get((bar.index / every + 1) * every))
    };
    std::iter::successors(Some(bars.get(0)), next).take_while(move |bar| bar.start < end)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BAR: Ticks = TICKS_PER_WHOLE;
    const T: Ticks = TICKS_PER_SHOWN_TICK;
    /// A bar of 7/8.
    const SHORT_BAR: Ticks = 3_360 * T;
    const NONE: Modifiers = Modifiers {
        control: false,
        alt: false,
        shift: false,
        platform: false,
        function: false,
    };
    const CONTROL: Modifiers = Modifiers {
        control: true,
        ..NONE
    };
    const CONTROL_SHIFT: Modifiers = Modifiers {
        shift: true,
        ..CONTROL
    };

    /// Two bars of 4/4, then 7/8, and from the middle of its second bar 3/4.
    fn bars() -> Bars {
        let mut bars = Bars::default();
        bars.set(2 * BAR, TimeSignature::new(7, 8));
        bars.set(
            2 * BAR + SHORT_BAR + SHORT_BAR / 2,
            TimeSignature::new(3, 4),
        );
        bars
    }

    fn grid(snap: Snap) -> Grid {
        Grid {
            snap,
            ..Grid::default()
        }
    }

    #[test]
    fn snaps_to_the_chosen_unit_counted_from_the_bar_line() {
        let at = |snap, tick: Ticks| grid(snap).snap(tick as f64, &bars(), 32.0 * T as f64, NONE);
        assert_eq!(at(Snap::Bar, BAR + 1_900 * T), BAR);
        assert_eq!(at(Snap::Bar, BAR + 1_950 * T), 2 * BAR);
        assert_eq!(at(Snap::Bar, 2 * BAR + 3_000 * T), 2 * BAR + SHORT_BAR);
        // The beat of 7/8 is an eighth note.
        assert_eq!(at(Snap::Beat, 2 * BAR + 500 * T), 2 * BAR + 480 * T);
        assert_eq!(at(Snap::Beat, 500 * T), 960 * T);
        assert_eq!(at(Snap::Division, 500 * T), 480 * T);
        // The bar that is cut short ends where the next one starts.
        assert_eq!(
            at(Snap::Beat, 2 * BAR + SHORT_BAR + 1_600 * T),
            2 * BAR + SHORT_BAR + SHORT_BAR / 2
        );
        assert_eq!(at(Snap::Bar, -100), 0);
    }

    #[test]
    fn smart_snapping_follows_the_zoom() {
        let at = |ticks_per_px| {
            let scale = T as f64;
            grid(Snap::Smart).snap(1_300.0 * scale, &bars(), ticks_per_px * scale, NONE)
        };
        assert_eq!(at(4.0), 1_200 * T);
        assert_eq!(at(50.0), 960 * T);
        assert_eq!(at(300.0), 0);
    }

    #[test]
    fn control_gives_finer_steps() {
        let at = |grid: Grid, tick, ticks_per_px, modifiers| {
            let scale = T as f64;
            grid.snap(tick * scale, &bars(), ticks_per_px * scale, modifiers)
        };
        let bar = grid(Snap::Bar);
        assert_eq!(at(bar, 1_290.0, 100.0, CONTROL), 1_200 * T);
        // 15 ticks are the finest part of a sixteenth that is halves only.
        assert_eq!(at(bar, 1_290.0, 3.0, CONTROL), 1_290 * T);
        assert_eq!(at(bar, 1_287.0, 1.0, CONTROL), 1_290 * T);
        assert_eq!(at(bar, 1_287.2, 100.0, CONTROL_SHIFT), 1_287 * T);
        let off = Grid {
            is_on: false,
            ..bar
        };
        assert_eq!(at(off, 1_287.2, 100.0, NONE), 1_287 * T);
        // Eighth triplets have no lines in 6/8, so it takes eighths and halves of them.
        let triplets = Grid {
            division: 12,
            ..bar
        };
        let in_six_eight = |ticks_per_px| {
            let bars = in_signature(6, 8);
            triplets.snap(650.0 * T as f64, &bars, ticks_per_px * T as f64, CONTROL)
        };
        assert_eq!(in_six_eight(30.0), 480 * T);
        assert_eq!(in_six_eight(10.0), 600 * T);
    }

    #[test]
    fn lines_never_crowd_and_are_what_smart_snapping_uses() {
        let bars = Bars::default();
        let mut ticks_per_px = T as f64;
        while ticks_per_px < 4_000.0 * T as f64 {
            for division in DIVISIONS {
                let grid = Grid {
                    division,
                    ..Grid::default()
                };
                let mut lines = Vec::new();
                grid.lines(&bars, ticks_per_px, 3 * BAR + 5, 40 * BAR, |tick, line| {
                    lines.push((tick, line));
                });
                for kind in [Line::Beat, Line::Division] {
                    let of_kind = lines.iter().filter(|(_, line)| *line == kind);
                    let ticks: Vec<_> = of_kind.map(|(tick, _)| *tick).collect();
                    assert!(
                        ticks
                            .windows(2)
                            .all(|w| (w[1] - w[0]) as f64 >= 10.0 * ticks_per_px)
                    );
                }
                for (tick, _) in lines {
                    let near = tick as f64 + ticks_per_px;
                    assert_eq!(grid.snap(near, &bars, ticks_per_px, NONE), tick);
                }
            }
            ticks_per_px *= 1.3;
        }
    }

    /// Whole songs in one signature.
    fn in_signature(beats: u8, unit: u8) -> Bars {
        let mut bars = Bars::default();
        bars.set(0, TimeSignature::new(beats, unit));
        bars
    }

    /// The lines of the first `count` bars, in the order of time.
    fn lines(bars: &Bars, division: u8, ticks_per_px: f64, count: i64) -> Vec<(Ticks, Line)> {
        let grid = Grid {
            division,
            ..Grid::default()
        };
        let mut lines = Vec::new();
        let end = bars.get(count).start;
        grid.lines(bars, ticks_per_px, 0, end, |tick, line| {
            lines.push((tick, line));
        });
        lines.sort_by_key(|(tick, _)| *tick);
        lines
    }

    #[test]
    fn six_eight_has_lines_of_its_own_for_the_groups() {
        let eighth = 480 * T;
        let at = |ticks_per_px: Ticks| {
            let ticks_per_px = (ticks_per_px * T) as f64;
            lines(&in_signature(6, 8), 16, ticks_per_px, 2)
        };
        let bar = [
            (0, Line::Bar(0)),
            (eighth, Line::Beat),
            (2 * eighth, Line::Beat),
            (3 * eighth, Line::Group),
            (4 * eighth, Line::Beat),
            (5 * eighth, Line::Beat),
            (6 * eighth, Line::Bar(1)),
        ];
        // An eighth has 16 pixels, then 5.
        assert_eq!(at(30)[..7], bar);
        assert_eq!(at(96), [bar[0], bar[3], bar[6], (9 * eighth, Line::Group)]);
        // Without groups there is no such line.
        for (beats, unit) in [(4, 4), (3, 4), (3, 8), (5, 8), (7, 8)] {
            let lines = lines(&in_signature(beats, unit), 16, 30.0 * T as f64, 2);
            assert!(lines.iter().all(|(_, line)| *line != Line::Group));
        }
    }

    #[test]
    fn the_lines_of_a_signature_with_groups_are_even_with_every_division() {
        for (beats, unit) in [(6, 8), (9, 8), (12, 8), (6, 16)] {
            let bars = in_signature(beats, unit);
            for division in DIVISIONS {
                let mut ticks_per_px = T as f64;
                while ticks_per_px < 4_000.0 * T as f64 {
                    let lines = lines(&bars, division, ticks_per_px, 4);
                    let ways = lines.windows(2).map(|two| two[1].0 - two[0].0);
                    let (least, most) = (ways.clone().min(), ways.max());
                    assert_eq!(least, most, "{beats}/{unit}, /{division}, {ticks_per_px}");
                    ticks_per_px *= 1.3;
                }
            }
        }
    }

    #[test]
    fn triplets_have_lines_only_where_they_fill_the_bar() {
        // A quarter has 96 pixels.
        let has_own = |division, beats, unit| {
            let lines = lines(&in_signature(beats, unit), division, 10.0 * T as f64, 1);
            lines.iter().any(|(_, line)| *line == Line::Division)
        };
        for (beats, unit) in [(4, 4), (2, 4), (6, 4), (4, 8)] {
            assert!(has_own(6, beats, unit) && has_own(12, beats, unit));
        }
        for (beats, unit) in [(6, 8), (9, 8), (12, 8), (3, 8), (5, 8), (7, 8)] {
            assert!(!has_own(6, beats, unit) && !has_own(12, beats, unit));
            assert!(has_own(24, beats, unit));
        }
        assert!(!has_own(6, 3, 4) && has_own(12, 3, 4));
        // The quarter triplets of 4/4, between its quarters.
        let ticks: Vec<_> = (lines(&Bars::default(), 6, 10.0 * T as f64, 1).iter())
            .map(|(tick, _)| tick / T)
            .collect();
        assert_eq!(ticks, [0, 640, 960, 1_280, 1_920, 2_560, 2_880, 3_200]);
    }

    #[test]
    fn a_finer_division_has_every_line_of_one_that_does_not_fit() {
        assert_eq!(finer(6, TimeSignature::new(6, 8).unwrap()), Some(24));
        assert_eq!(finer(6, TimeSignature::new(3, 4).unwrap()), Some(12));
        for unit in TimeSignature::UNITS {
            for beats in 1..=TimeSignature::MAX_BEATS {
                let signature = TimeSignature::new(beats, unit).unwrap();
                for division in DIVISIONS {
                    let is_found = finer(division, signature).is_some();
                    assert!(is_found || fits(length(division), signature));
                }
            }
        }
    }

    #[test]
    fn things_snap_to_every_line_and_to_no_other_place() {
        let signatures = [
            (4, 4),
            (3, 4),
            (6, 8),
            (12, 8),
            (3, 8),
            (7, 8),
            (4, 8),
            (6, 16),
        ];
        for ((beats, unit), division) in signatures.iter().flat_map(|it| DIVISIONS.map(|d| (it, d)))
        {
            // In the middle of the third bar, 6/8 begins.
            let mut bars = in_signature(*beats, *unit);
            bars.set(bars.get(2).start + 700 * T, TimeSignature::new(6, 8));
            // Until bars have less than ten pixels.
            let mut ticks_per_px = T as f64;
            while ticks_per_px < 140.0 * T as f64 {
                let lines = lines(&bars, division, ticks_per_px, 8);
                let check = |snap, tick: Ticks| {
                    let grid = Grid {
                        snap,
                        division,
                        is_on: true,
                    };
                    let at = grid.snap(tick as f64, &bars, ticks_per_px, NONE);
                    let is_line = lines.binary_search_by_key(&at, |(tick, _)| *tick).is_ok();
                    assert!(is_line, "{beats}/{unit}, {grid:?}, {ticks_per_px}: {tick}");
                };
                for (tick, _) in lines.iter().filter(|line| line.0 < bars.get(6).start) {
                    let at = Grid {
                        division,
                        ..Grid::default()
                    }
                    .snap(*tick as f64, &bars, ticks_per_px, NONE);
                    assert_eq!(at, *tick, "{beats}/{unit}, /{division}, {ticks_per_px}");
                }
                for tick in (0..bars.get(6).start).step_by(1_777) {
                    check(Snap::Smart, tick);
                    // Chosen by hand, these count at every zoom.
                    if is_visible(bars.at(tick).signature.beat_length(), ticks_per_px) {
                        check(Snap::Beat, tick);
                    }
                    let step = length(division).min(bars.at(tick).signature.beat_length());
                    if is_visible(step, ticks_per_px) {
                        check(Snap::Division, tick);
                    }
                }
                ticks_per_px *= 1.7;
            }
        }
    }

    #[test]
    fn zoomed_out_every_few_bars_get_a_line() {
        let mut seen = Vec::new();
        // A bar is four pixels wide.
        grid(Snap::Smart).lines(
            &Bars::default(),
            BAR as f64 / 4.0,
            5 * BAR,
            14 * BAR,
            |_, line| {
                seen.push(line);
            },
        );
        assert_eq!(seen, [Line::Bar(8), Line::Bar(12)]);
    }
}
