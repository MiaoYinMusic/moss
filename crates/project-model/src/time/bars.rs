//! Translate ticks into bars and beats.

use crate::{TICKS_PER_SHOWN_TICK, TICKS_PER_WHOLE, Ticks, TimeSignature, Weight};

/// The time signatures of a project, and the bar lines that follow from them.
///
/// A signature is stored with the time at which it starts, like everything
/// else. It always opens a new bar. Its neighbours may be edited later, by
/// somebody else even, so that it no longer falls on a bar line of the signature
/// before it. The bar that it interrupts is then shorter.
#[derive(Clone, Debug, PartialEq)]
pub struct Bars {
    /// Sorted by start. The first one starts at zero.
    sections: Vec<Section>,
}

/// A stretch with one time signature.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Section {
    start: Ticks,
    signature: TimeSignature,
    first_bar: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bar {
    /// Counted from zero.
    pub index: i64,
    pub start: Ticks,
    pub end: Ticks,
    pub signature: TimeSignature,
}

/// All the bars from one time signature to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stretch {
    pub start: Ticks,
    /// The length of a bar. The last one can be shorter.
    pub bar: Ticks,
    /// [`Ticks::MAX`] if no other signature comes.
    pub end: Ticks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Beat {
    pub start: Ticks,
    pub weight: Weight,
}

impl Default for Bars {
    fn default() -> Self {
        Self {
            sections: vec![Section {
                start: 0,
                signature: TimeSignature::default(),
                first_bar: 0,
            }],
        }
    }
}

impl Bars {
    /// Every signature with the time at which it starts.
    pub fn signatures(&self) -> impl ExactSizeIterator<Item = (Ticks, TimeSignature)> {
        self.sections.iter().map(|s| (s.start, s.signature))
    }

    pub(crate) fn signatures_from(
        &self,
        start: Ticks,
    ) -> impl ExactSizeIterator<Item = (Ticks, TimeSignature)> {
        let first = self.sections.partition_point(|s| s.start < start);
        self.sections[first..]
            .iter()
            .map(|s| (s.start, s.signature))
    }

    /// Keep the initial signature and all changes before `end`.
    pub fn before(&self, end: Ticks) -> Self {
        let end = self.sections.partition_point(|s| s.start < end).max(1);
        Self {
            sections: self.sections[..end].to_vec(),
        }
    }

    /// The signature that starts exactly at `start`.
    pub fn signature_at(&self, start: Ticks) -> Option<TimeSignature> {
        let found = self.sections.binary_search_by_key(&start, |s| s.start);
        found.ok().map(|i| self.sections[i].signature)
    }

    /// The bar around `tick`, which also begins there if `tick` is a bar line.
    /// Times before zero belong to the first bar.
    pub fn at(&self, tick: Ticks) -> Bar {
        let tick = tick.max(0);
        let next = self.sections.partition_point(|s| s.start <= tick);
        let section = self.sections[next - 1];
        self.bar_in(
            next,
            (tick - section.start) / section.signature.bar_length(),
        )
    }

    /// A place in the song as bar.beat.sixteenth.tick, all counted from 1 as in the control bar,
    /// without what is 1 at the end: `17` or `17.3`.
    pub fn position(&self, tick: Ticks) -> String {
        const SIXTEENTH: Ticks = TICKS_PER_WHOLE / 16;
        let tick = tick.max(0);
        let bar = self.at(tick);
        let beat = bar.signature.beat_length();
        let in_beat = (tick - bar.start) % beat;
        let parts = [
            bar.index,
            (tick - bar.start) / beat,
            in_beat / SIXTEENTH,
            in_beat % SIXTEENTH / TICKS_PER_SHOWN_TICK,
        ];
        let fraction = in_beat % TICKS_PER_SHOWN_TICK;
        let shown = match fraction {
            0 => parts
                .iter()
                .rposition(|p| *p != 0)
                .map_or(1, |last| last + 1),
            _ => parts.len(),
        };
        let mut text: Vec<_> = parts[..shown]
            .iter()
            .map(|part| (part + 1).to_string())
            .collect();
        if fraction > 0 {
            // A sixteenth of a tick is 0.0625, so these digits are exact.
            let decimal = (fraction as f64 / TICKS_PER_SHOWN_TICK as f64).to_string();
            text.push(decimal.trim_start_matches("0.").to_owned());
        }
        text.join(".")
    }

    /// The bars with the same signature around `tick`. Times before zero belong to the first
    /// ones. Does not allocate.
    pub(crate) fn stretch(&self, tick: Ticks) -> Stretch {
        let next = self.sections.partition_point(|s| s.start <= tick.max(0));
        let section = self.sections[next - 1];
        Stretch {
            start: section.start,
            bar: section.signature.bar_length(),
            end: self.sections.get(next).map_or(Ticks::MAX, |s| s.start),
        }
    }

    /// The bar with this index. There is no last bar.
    pub fn get(&self, index: i64) -> Bar {
        let index = index.max(0);
        let next = self.sections.partition_point(|s| s.first_bar <= index);
        self.bar_in(next, index - self.sections[next - 1].first_bar)
    }

    /// The `n`th bar of the section before the one at `next`.
    fn bar_in(&self, next: usize, n: i64) -> Bar {
        let section = self.sections[next - 1];
        let start = section.start + n * section.signature.bar_length();
        let end = start + section.signature.bar_length();
        Bar {
            index: section.first_bar + n,
            start,
            end: self.sections.get(next).map_or(end, |s| end.min(s.start)),
            signature: section.signature,
        }
    }

    /// The first beat at or after `tick`. Does not allocate, so the audio thread
    /// may call it.
    pub fn next_beat(&self, tick: f64) -> Beat {
        let bar = self.at(tick.floor() as Ticks);
        let length = bar.signature.beat_length();
        let beat = ((tick - bar.start as f64) / length as f64).ceil() as Ticks;
        let beat = beat.max(0);
        let start = bar.start + beat * length;
        if start < bar.end {
            let weight = bar.signature.weight(beat);
            Beat { start, weight }
        } else {
            Beat {
                start: bar.end,
                weight: Weight::Strong,
            }
        }
    }

    /// Adds, changes or removes the signature that starts at `start`. Returns
    /// what was there before.
    ///
    /// To change a project, use [`Editor::set_signature`](crate::Editor::set_signature).
    ///
    /// # Panics
    ///
    /// If `start` is negative, or if the signature at zero would be removed.
    pub fn set(&mut self, start: Ticks, signature: Option<TimeSignature>) -> Option<TimeSignature> {
        assert!(start > 0 || (start == 0 && signature.is_some()));
        let found = self.sections.binary_search_by_key(&start, |s| s.start);
        let old = found.ok().map(|i| self.sections[i].signature);
        match (found, signature) {
            (Ok(i), Some(signature)) => self.sections[i].signature = signature,
            (Ok(i), None) => drop(self.sections.remove(i)),
            (Err(i), Some(signature)) => self.sections.insert(
                i,
                Section {
                    start,
                    signature,
                    first_bar: 0,
                },
            ),
            (Err(_), None) => {}
        }
        for i in 1..self.sections.len() {
            let before = self.sections[i - 1];
            let length = self.sections[i].start - before.start;
            let bar = before.signature.bar_length();
            // Counts a bar that is cut short, too.
            self.sections[i].first_bar = before.first_bar + (length + bar - 1) / bar;
        }
        old
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Weight::{Medium, Strong, Weak};
    use crate::{TICKS_PER_SHOWN_TICK, TICKS_PER_WHOLE};

    const BAR: Ticks = TICKS_PER_WHOLE;
    /// As long as the ticks that people see.
    const T: Ticks = TICKS_PER_SHOWN_TICK;

    fn signature(beats: u8, unit: u8) -> TimeSignature {
        TimeSignature::new(beats, unit).unwrap()
    }

    fn bars(changes: &[(Ticks, u8, u8)]) -> Bars {
        let mut bars = Bars::default();
        for &(start, beats, unit) in changes {
            bars.set(start, Some(signature(beats, unit)));
        }
        bars
    }

    /// `(start, length)` of the first bars.
    fn layout(bars: &Bars, count: i64) -> Vec<(Ticks, Ticks)> {
        (0..count)
            .map(|i| bars.get(i))
            .map(|bar| (bar.start, bar.end - bar.start))
            .collect()
    }

    #[test]
    fn a_signature_changes_the_bars_after_it() {
        let bars = bars(&[(2 * BAR, 7, 8), (2 * BAR + 2 * 3_360 * T, 3, 4)]);
        assert_eq!(
            layout(&bars, 6),
            [
                (0, BAR),
                (BAR, BAR),
                (2 * BAR, 3_360 * T),
                (2 * BAR + 3_360 * T, 3_360 * T),
                (2 * BAR + 6_720 * T, 2_880 * T),
                (2 * BAR + 6_720 * T + 2_880 * T, 2_880 * T),
            ]
        );
    }

    #[test]
    fn a_signature_off_the_bar_line_cuts_the_bar_before_it_short() {
        // The second change was on a bar line until the first one became 7/8.
        let bars = bars(&[(0, 7, 8), (2 * BAR, 4, 4)]);
        assert_eq!(
            layout(&bars, 4),
            [
                (0, 3_360 * T),
                (3_360 * T, 3_360 * T),
                (6_720 * T, 2 * BAR - 6_720 * T),
                (2 * BAR, BAR),
            ]
        );
    }

    #[test]
    fn looking_up_by_time_and_by_index_agree() {
        let bars = bars(&[(0, 7, 8), (2 * BAR, 4, 4), (5 * BAR, 5, 16)]);
        for tick in (0..8 * BAR).step_by(960) {
            let bar = bars.at(tick);
            assert!(bar.start <= tick && tick < bar.end, "{tick}: {bar:?}");
            assert_eq!(bars.get(bar.index), bar);
        }
        assert_eq!(bars.at(-5), bars.get(0));
        assert_eq!(bars.get(-5), bars.get(0));
    }

    #[test]
    fn beats_follow_the_unit_and_start_again_at_every_bar() {
        let bars = bars(&[(0, 3, 8), (1_800 * T, 2, 4)]);
        let mut beats = Vec::new();
        let mut from = 0.0;
        while beats.len() < 8 {
            let beat = bars.next_beat(from);
            beats.push((beat.start, beat.weight));
            from = beat.start as f64 + 0.5;
        }
        assert_eq!(
            beats,
            [
                (0, Strong),
                (480 * T, Medium),
                (960 * T, Medium),
                (1_440 * T, Strong),
                (1_800 * T, Strong),
                (2_760 * T, Medium),
                (3_720 * T, Strong),
                (4_680 * T, Medium),
            ]
        );
        assert_eq!(bars.next_beat((480 * T) as f64).start, 480 * T);
        assert_eq!(bars.next_beat((480 * T) as f64 + 0.001).start, 960 * T);
    }

    #[test]
    fn six_eight_has_two_groups_and_counts_again_where_a_new_signature_cuts_it_short() {
        // The second bar of 6/8 ends after its fifth beat, and 9/8 begins.
        let bars = bars(&[(0, 6, 8), (11 * 480 * T, 9, 8)]);
        let mut from = 0.0;
        let weights: Vec<_> = (0..21)
            .map(|n| {
                let beat = bars.next_beat(from);
                assert_eq!(beat.start, n * 480 * T);
                from = beat.start as f64 + 0.5;
                beat.weight
            })
            .collect();
        assert_eq!(
            weights,
            [
                &[Strong, Weak, Weak, Medium, Weak, Weak][..],
                &[Strong, Weak, Weak, Medium, Weak],
                &[
                    Strong, Weak, Weak, Medium, Weak, Weak, Medium, Weak, Weak, Strong
                ],
            ]
            .concat()
        );
        // From the middle of a bar on, as a cycle can begin there.
        assert_eq!(bars.next_beat((2 * 480 * T) as f64 + 1.0).weight, Medium);
    }

    #[test]
    fn removing_a_signature_restores_the_bars() {
        let before = bars(&[(2 * BAR, 7, 8)]);
        let mut after = before.clone();
        assert_eq!(after.set(BAR, Some(signature(3, 4))), None);
        assert_ne!(after, before);
        assert_eq!(after.set(BAR, None), Some(signature(3, 4)));
        assert_eq!(after, before);
        assert_eq!(after.set(BAR, None), None);
    }
}
