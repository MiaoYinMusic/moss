//! Positions, tempos and signatures as people read and type them.

use std::fmt;

use moss_project_model::{
    Bars, Bpm, MAX_TIME, SAMPLE_RATE, TICKS_PER_SHOWN_TICK, TempoMap, Ticks, TimeSignature,
};

use crate::timeline::grid::division_in;

/// Bar, beat, division and tick, all counted from one, as Logic Pro shows them.
/// A division that does not fit into the beat is cut short by the next beat. One that does not
/// even [fit](crate::timeline::grid::fits) the signature is as long as a beat, so it is always 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub bar: i64,
    pub beat: i64,
    pub division: i64,
    pub tick: i64,
}

impl Position {
    /// `division` is the length of a division, as it was chosen.
    pub fn of(tick: Ticks, bars: &Bars, division: Ticks) -> Self {
        let tick = tick.max(0);
        let bar = bars.at(tick);
        let division = division_in(division, bar.signature);
        let beat = bar.signature.beat_length();
        let in_bar = tick - bar.start;
        let in_beat = in_bar % beat;
        Self {
            bar: bar.index + 1,
            beat: in_bar / beat + 1,
            division: in_beat / division + 1,
            tick: in_beat % division / TICKS_PER_SHOWN_TICK + 1,
        }
    }

    pub fn to_ticks(self, bars: &Bars, division: Ticks) -> Ticks {
        let bar = bars.get(self.bar - 1);
        bar.start
            + (self.beat - 1) * bar.signature.beat_length()
            + (self.division - 1) * division_in(division, bar.signature)
            + (self.tick - 1) * TICKS_PER_SHOWN_TICK
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            bar,
            beat,
            division,
            tick,
        } = self;
        write!(f, "{bar} {beat} {division} {tick}")
    }
}

/// Reads a musical position such as "5", "5 3" or "5.3.1.120", or a time such
/// as "1:02.5". What is left out at the end is the beginning of the rest.
pub fn parse_position(text: &str, bars: &Bars, division: Ticks, tempo: &TempoMap) -> Option<Ticks> {
    if text.contains([':', '：']) {
        return parse_time(text, tempo);
    }
    // Also keeps the products below from overflowing.
    let number = |part: &str| part.parse().ok().filter(|n| (1..=MAX_TIME).contains(n));
    let mut parts = text
        .split(|c: char| c.is_whitespace() || ".,。，".contains(c))
        .filter(|part| !part.is_empty())
        .map(number);
    let position = Position {
        bar: parts.next()??,
        beat: parts.next().unwrap_or(Some(1))?,
        division: parts.next().unwrap_or(Some(1))?,
        tick: parts.next().unwrap_or(Some(1))?,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(position.to_ticks(bars, division).min(MAX_TIME))
}

/// Reads "minutes:seconds" or "hours:minutes:seconds". The seconds may have
/// decimals.
fn parse_time(text: &str, tempo: &TempoMap) -> Option<Ticks> {
    let text = text.replace('：', ":").replace('。', ".");
    let parts: Vec<_> = text.trim().split(':').collect();
    let (seconds, whole) = parts.split_last()?;
    if whole.len() > 2 {
        return None;
    }
    let mut total = 0.0;
    for part in whole {
        total = (total + f64::from(part.parse::<u32>().ok()?)) * 60.0;
    }
    let seconds: f64 = seconds.parse().ok()?;
    if !(0.0..60.0).contains(&seconds) {
        return None;
    }
    let ticks = tempo.tick_at((total + seconds) * SAMPLE_RATE);
    Some((ticks.round() as Ticks).min(MAX_TIME))
}

/// "hours:minutes:seconds.milliseconds"
pub fn time_text(tick: f64, tempo: &TempoMap) -> String {
    let millis = (tempo.frames_at(tick.max(0.0)) / SAMPLE_RATE * 1e3).round() as u64;
    let (seconds, millis) = (millis / 1_000, millis % 1_000);
    format!(
        "{}:{:02}:{:02}.{millis:03}",
        seconds / 3_600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// With as many digits after the point as it has, but at most two.
pub fn bpm_text(bpm: Bpm) -> String {
    short_number(bpm.get())
}

pub fn short_number(number: f64) -> String {
    let text = format!("{number:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

pub fn parse_tempo(text: &str) -> Option<Bpm> {
    let bpm: f64 = text.trim().replace('。', ".").parse().ok()?;
    // `Bpm` would silently take the nearest tempo it allows.
    Bpm::new(bpm).filter(|valid| valid.get() == bpm)
}

/// Reads a signature such as "7/8" or "7 8".
pub fn parse_signature(text: &str) -> Option<TimeSignature> {
    let mut parts = text
        .split(|c: char| c.is_whitespace() || "/／、".contains(c))
        .filter(|part| !part.is_empty());
    let beats = parts.next()?.parse().ok()?;
    let unit = parts.next()?.parse().ok()?;
    match parts.next() {
        None => TimeSignature::new(beats, unit),
        Some(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use moss_project_model::TICKS_PER_QUARTER;
    const SIXTEENTH: Ticks = TICKS_PER_QUARTER / 4;
    const T: Ticks = TICKS_PER_SHOWN_TICK;

    /// Two bars of 4/4, then 7/8.
    fn bars() -> Bars {
        let mut bars = Bars::default();
        bars.set(7_680 * T, TimeSignature::new(7, 8));
        bars
    }

    #[test]
    fn positions_count_from_one_and_follow_the_signature() {
        let text = |tick| Position::of(tick, &bars(), SIXTEENTH).to_string();
        assert_eq!(text(0), "1 1 1 1");
        assert_eq!(text(-5), "1 1 1 1");
        assert_eq!(text((3_840 + 2 * 960 + 250) * T), "2 3 2 11");
        // An eighth note has two sixteenths.
        assert_eq!(text((7_680 + 6 * 480 + 240) * T), "3 7 2 1");
        assert_eq!(text((7_680 + 7 * 480) * T), "4 1 1 1");
    }

    /// Quarter and eighth triplets have no lines in 6/8, so there is nothing to count.
    #[test]
    fn a_division_that_does_not_fit_is_always_the_first() {
        let mut bars = Bars::default();
        bars.set(0, TimeSignature::new(6, 8));
        for division in [640 * T, 320 * T] {
            let text = |tick| Position::of(tick, &bars, division).to_string();
            assert_eq!(text((480 + 400) * T), "1 2 1 401");
            assert_eq!(text(4 * 480 * T), "1 5 1 1");
            // Typed, the second one is the next beat.
            let typed = |text| parse_position(text, &bars, division, &TempoMap::default());
            assert_eq!(typed("1 2 1 401"), Some((480 + 400) * T));
            assert_eq!(typed("1 2 2 1"), Some(2 * 480 * T));
        }
        // Sixteenth triplets have some.
        let text = Position::of((480 + 400) * T, &bars, 160 * T).to_string();
        assert_eq!(text, "1 2 3 81");
    }

    #[test]
    fn positions_survive_a_round_trip() {
        for division in [SIXTEENTH, 320 * T, 20 * T, 960 * T] {
            for tick in (0..20_000).step_by(7).map(|tick| tick * T) {
                let position = Position::of(tick, &bars(), division);
                assert_eq!(position.to_ticks(&bars(), division), tick);
            }
        }
    }

    #[test]
    fn reads_typed_positions_and_times() {
        let parse = |text| parse_position(text, &bars(), SIXTEENTH, &TempoMap::default());
        assert_eq!(parse("2"), Some(3_840 * T));
        assert_eq!(parse("3 2"), Some((7_680 + 480) * T));
        assert_eq!(parse(" 2.3.2.11 "), Some((3_840 + 2 * 960 + 250) * T));
        assert_eq!(parse("2。3，2"), Some((3_840 + 2 * 960 + 240) * T));
        // One second is two quarters.
        assert_eq!(parse("0:01.5"), Some(2_880 * T));
        assert_eq!(parse("1：00：00"), Some(3_600 * 1_920 * T));
        assert_eq!(parse("99999999"), Some(MAX_TIME));
        assert_eq!(parse("99999999:00:00"), Some(MAX_TIME));
        for wrong in [
            "",
            "x",
            "0",
            "-1",
            "1 0",
            "1 1 1 1 1",
            "1:60",
            "1:2:3:4",
            ":",
        ] {
            assert_eq!(parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn reads_tempos_and_signatures() {
        assert_eq!(parse_tempo("97.5").map(Bpm::get), Some(97.5));
        for wrong in ["", "fast", "5", "1000", "NaN"] {
            assert_eq!(parse_tempo(wrong), None, "{wrong}");
        }
        let seven_eight = TimeSignature::new(7, 8);
        for text in ["7/8", "7 8", " 7 / 8 ", "7／8"] {
            assert_eq!(parse_signature(text), seven_eight, "{text}");
        }
        for wrong in ["", "7", "7/5", "0/4", "7/8/9", "300/4"] {
            assert_eq!(parse_signature(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn times_have_milliseconds() {
        let bpm = &TempoMap::default();
        assert_eq!(time_text(0.0, bpm), "0:00:00.000");
        assert_eq!(
            time_text(2.0 * 3_725.5 * TICKS_PER_QUARTER as f64, bpm),
            "1:02:05.500"
        );
    }
}
