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
    Beat,
    Division,
}

impl Grid {
    pub fn division_length(&self) -> Ticks {
        TICKS_PER_WHOLE / Ticks::from(self.division)
    }

    /// Nudging and quantizing need a single interval even when Smart shows
    /// both beats and divisions that don't coincide.
    pub fn step(&self, signature: TimeSignature, ticks_per_px: f64) -> Ticks {
        let beat = signature.beat_length();
        let division = self.division_length();
        match self.snap {
            Snap::Bar => signature.bar_length(),
            Snap::Beat => beat,
            Snap::Division => division,
            Snap::Smart => [beat, division]
                .into_iter()
                .filter(|step| is_visible(*step, ticks_per_px))
                .min()
                .unwrap_or_else(|| {
                    signature.bar_length() * bars_between(signature, MIN_LINE_PX, ticks_per_px)
                }),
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
            let mut step = self.division_length();
            while step % (2 * TICKS_PER_SHOWN_TICK) == 0 && is_visible(step / 2, ticks_per_px) {
                step /= 2;
            }
            return nearest(step);
        }
        let (beat, division) = (bar.signature.beat_length(), self.division_length());
        match self.snap {
            Snap::Bar => nearest(bar.signature.bar_length()),
            Snap::Beat => nearest(beat),
            Snap::Division => nearest(division),
            Snap::Smart => [beat, division]
                .into_iter()
                .filter(|step| is_visible(*step, ticks_per_px))
                .map(nearest)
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
            let beat = bar.signature.beat_length();
            let mut inside = |step: Ticks, line: Line| {
                if is_visible(step, ticks_per_px) {
                    let offsets = (1..).map(|n| n * step);
                    for offset in offsets.take_while(|offset| bar.start + offset < bar.end) {
                        if line == Line::Beat || offset % beat != 0 {
                            draw(bar.start + offset, line);
                        }
                    }
                }
            };
            inside(self.division_length(), Line::Division);
            inside(beat, Line::Beat);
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
