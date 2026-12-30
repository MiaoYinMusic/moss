//! Which part of the song a bounce takes, apart from the window that asks for it.

use moss_project_model::{Bars, TICKS_PER_WHOLE, TempoMap, Ticks};
use moss_project_session::{NamedRange, NamedRanges};

use crate::musical_time::{Position, parse_position};
use crate::song_picture::clock_text;

const DIVISION: Ticks = TICKS_PER_WHOLE / 16;
/// In the order of the buttons. If two ranges are the same, the first one is lit.
pub const NAMES: [NamedRange; 3] = [NamedRange::Song, NamedRange::Cycle, NamedRange::Regions];

/// What somebody has chosen. Only the proposal, a click or an arrow key among the buttons gives
/// a name, and such a range follows the song. Typed and dragged positions get none, also if
/// they fit one, or the next edit of a friend would move them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    Named(NamedRange),
    Ticks(Ticks, Ticks),
}

impl Range {
    /// Where it is now. `None` if it is empty or not there.
    pub fn place(self, named: &NamedRanges) -> Option<(Ticks, Ticks)> {
        match self {
            Self::Named(name) => named.get(name),
            Self::Ticks(start, end) => (start < end).then_some((start, end)),
        }
    }

    /// The button that is lit.
    pub fn lit(self, named: &NamedRanges) -> Option<NamedRange> {
        let place = self.place(named)?;
        match self {
            Self::Named(name) => Some(name),
            Self::Ticks(..) => (NAMES.into_iter()).find(|&name| named.get(name) == Some(place)),
        }
    }

    /// After an edit. A name that is gone leaves the place where it was. So do regions that got
    /// shorter: somebody may have split one, and its second half has another ID.
    pub fn followed(self, old: &NamedRanges, new: &NamedRanges) -> Self {
        let length = |(start, end): (Ticks, Ticks)| end - start;
        let is_regions = self == Self::Named(NamedRange::Regions);
        match (self.place(old), self.place(new)) {
            (Some(old), new) if new.is_none_or(|new| is_regions && length(new) < length(old)) => {
                Self::Ticks(old.0, old.1)
            }
            _ => self,
        }
    }
}

/// One of its ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

impl Edge {
    pub const BOTH: [Self; 2] = [Self::Start, Self::End];

    pub fn other(self) -> Self {
        match self {
            Self::Start => Self::End,
            Self::End => Self::Start,
        }
    }

    /// Goes to a bar line, but never as far as the other one. If there is none between them, it
    /// stays where it is.
    pub fn moved(self, (start, end): (Ticks, Ticks), to: Ticks, bars: &Bars) -> (Ticks, Ticks) {
        match self {
            Self::Start => (to.clamp(0, bars.at(end - 1).start.max(start)), end),
            Self::End => (start, to.max(bars.at(start).end.min(end))),
        }
    }

    pub fn of(self, (start, end): (Ticks, Ticks)) -> Ticks {
        match self {
            Self::Start => start,
            Self::End => end,
        }
    }
}

pub fn text_of(tick: Ticks, bars: &Bars) -> String {
    Position::of(tick, bars, DIVISION).to_string()
}

/// What a field says. A recording ends between two shown ticks. If the text is what Moss has
/// written for one of the `exact` ones, that is meant, or what rings on behind it would be cut.
pub fn read(text: &str, exact: &[Ticks], bars: &Bars, bpm: &TempoMap) -> Option<Ticks> {
    let mut exact = exact.iter().copied();
    exact
        .find(|&tick| text == text_of(tick, bars))
        .or_else(|| parse_position(text, bars, DIVISION, bpm))
}

/// For a range that the fields do not say, or that is not there.
pub const UNKNOWN: &str = "—";

pub fn length_text(seconds: f64) -> String {
    match seconds < 1.0 {
        true => "< 0:01".into(),
        false => clock_text(seconds.round() as u64),
    }
}

pub fn size_text(bytes: f64) -> String {
    let tenths = |unit: f64| (10.0 * bytes / unit).round() / 10.0;
    let size = match (bytes / 1e3).round().max(1.0) {
        kb if kb < 1e3 => format!("{kb} KB"),
        _ if tenths(1e6) < 1e3 => format!("{:.1} MB", tenths(1e6)),
        _ => format!("{:.1} GB", tenths(1e9)),
    };
    t!("about {size}", size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::Rig;
    use moss_project_model::{ClipId, TICKS_PER_WHOLE as BAR, TrackKind};

    /// The whole song has eight bars, and a region from 3 to 5 is selected.
    fn song() -> (Rig, ClipId) {
        let mut rig = Rig::new("Anna");
        let clip = rig.edit(|e| {
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            e.add_midi_clip(track, 7 * BAR, BAR, "")?;
            e.add_midi_clip(track, 2 * BAR, 2 * BAR, "")
        });
        (rig, clip.unwrap())
    }

    #[test]
    fn positions_light_the_range_that_fits() {
        let (rig, clip) = song();
        let of = |cycle| NamedRanges::of(rig.project(), cycle, &[clip]);
        let named = of(Some((4 * BAR, 6 * BAR)));
        let lit = |range: Range| range.lit(&named);
        assert_eq!(lit(Range::Ticks(0, 8 * BAR)), Some(NamedRange::Song));
        assert_eq!(lit(Range::Ticks(4 * BAR, 6 * BAR)), Some(NamedRange::Cycle));
        assert_eq!(
            lit(Range::Ticks(2 * BAR, 4 * BAR)),
            Some(NamedRange::Regions)
        );
        assert_eq!(lit(Range::Ticks(2 * BAR, 4 * BAR + 1)), None);

        // The cycle is the whole song: what somebody has clicked, or else the first one.
        let named = of(Some((0, 8 * BAR)));
        for name in [NamedRange::Song, NamedRange::Cycle] {
            assert_eq!(Range::Named(name).lit(&named), Some(name));
        }
        assert_eq!(Range::Ticks(0, 8 * BAR).lit(&named), Some(NamedRange::Song));

        // Nothing is as empty as a range that is not there.
        let nothing = NamedRanges::default();
        for range in [Range::Ticks(0, 0), Range::Named(NamedRange::Song)] {
            assert_eq!((range.place(&nothing), range.lit(&nothing)), (None, None));
        }
    }

    #[test]
    fn lengths_and_sizes_are_short() {
        for (seconds, text) in [
            (0.0, "< 0:01"),
            (0.99, "< 0:01"),
            (19.98, "0:20"),
            (61.2, "1:01"),
            (3_600.0, "1:00:00"),
        ] {
            assert_eq!(length_text(seconds), text);
        }
        for (bytes, text) in [
            (12.0, "about 1 KB"),
            (640_400.0, "about 640 KB"),
            (999_700.0, "about 1.0 MB"),
            (5_760_000.0, "about 5.8 MB"),
            (999_940_000.0, "about 999.9 MB"),
            (999_970_000.0, "about 1.0 GB"),
            (1_382_400_000.0, "about 1.4 GB"),
        ] {
            assert_eq!(size_text(bytes), text);
        }
    }

    #[test]
    fn edges_never_meet() {
        let bars = Bars::default();
        let range = (2 * BAR, 4 * BAR);
        let start = |to| Edge::Start.moved(range, to, &bars);
        let end = |to| Edge::End.moved(range, to, &bars);
        assert_eq!(start(9 * BAR), (3 * BAR, 4 * BAR));
        assert_eq!(start(-BAR), (0, 4 * BAR));
        assert_eq!(end(0), (2 * BAR, 3 * BAR));
        assert_eq!(end(9 * BAR), (2 * BAR, 9 * BAR));
        // A song of half a bar has no other bar line.
        let half = (0, BAR / 2);
        assert_eq!(Edge::Start.moved(half, BAR, &bars), half);
        assert_eq!(Edge::End.moved(half, 0, &bars), half);
        // Without a bar line on that side an edge stays, and never goes to the other side.
        let inside = (BAR / 4, BAR / 2);
        assert_eq!(Edge::Start.moved(inside, BAR, &bars), inside);
        assert_eq!(Edge::Start.moved(inside, 0, &bars), (0, BAR / 2));
        assert_eq!(Edge::End.moved(inside, 0, &bars), inside);
        assert_eq!(Edge::End.moved(inside, BAR, &bars), (BAR / 4, BAR));
    }

    #[test]
    fn only_a_name_follows_the_song() {
        let (rig, clip) = song();
        let of = |cycle, regions: &[ClipId]| NamedRanges::of(rig.project(), Some(cycle), regions);
        let old = of((2 * BAR, 4 * BAR), &[clip]);
        let new = of((BAR, 3 * BAR), &[]);
        let follow = |range: Range| range.followed(&old, &new).place(&new);
        assert_eq!(
            follow(Range::Named(NamedRange::Cycle)),
            Some((BAR, 3 * BAR))
        );
        let typed = Range::Ticks(2 * BAR, 4 * BAR);
        assert_eq!(follow(typed), Some((2 * BAR, 4 * BAR)));
        // The regions are gone, and it stays where it was, without a name.
        let left = Range::Named(NamedRange::Regions).followed(&old, &new);
        assert_eq!(left, typed);
        // An empty song has always been the whole song.
        let empty = NamedRanges::default();
        let song = Range::Named(NamedRange::Song).followed(&empty, &new);
        assert_eq!(song.place(&new), Some((0, 8 * BAR)));
    }

    #[test]
    fn the_end_of_a_recording_is_not_rounded_down() {
        let (bars, bpm) = (Bars::default(), &TempoMap::default());
        let end = 2 * BAR + 7_331;
        let text = text_of(end, &bars);
        assert_ne!(read(&text, &[], &bars, bpm), Some(end));
        assert_eq!(read(&text, &[0, end], &bars, bpm), Some(end));
        assert_eq!(read("2", &[end], &bars, bpm), Some(BAR));
        assert_eq!(read("2 x", &[end], &bars, bpm), None);
    }
}
