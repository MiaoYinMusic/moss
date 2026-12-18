//! Positions, lengths and pitches as agents write and read them: in the words of the
//! control bar and the piano roll, never in ticks.

use moss_project_model::{
    Bars, MAX_TIME, Project, TICKS_PER_SHOWN_TICK, TICKS_PER_WHOLE, TempoMap, Ticks,
};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::Problem;

const SIXTEENTH: Ticks = TICKS_PER_WHOLE / 16;

/// A place in the song as bar.beat.sixteenth.tick, all counted from 1: "17", "17.3" or
/// "17.3.2.120". A sixteenth has 240 ticks. The tick may have a decimal fraction.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Position(pub String);

/// "2 bars", "3 beats", a note value such as "1/16", "1/8T" (triplet) or "1/4." (dotted),
/// "120 ticks" (960 to a quarter note), or "30 ms" at the tempo there.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Length(pub String);

/// A pitch such as "C3" (the middle C), "F#2" or "Bb4", or a MIDI key number.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Pitch {
    Name(String),
    Key(#[schemars(range(max = 127))] u8),
}

impl Position {
    pub fn read(&self, bars: &Bars) -> Result<Ticks, Problem> {
        let wrong = || {
            Problem::new(format!(
                "“{}” is no position. Write bar.beat.sixteenth.tick counted from 1, such as “17” or “17.3.2.120”",
                self.0
            ))
        };
        let text = self.0.trim();
        let (whole, fraction) = match text.rsplit_once('.') {
            Some((whole, digits))
                if whole.split(['.', ' ']).filter(|p| !p.is_empty()).count() == 4 =>
            {
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(wrong());
                }
                let part = text[whole.len()..].parse::<f64>().map_err(|_| wrong())?;
                (whole, (part * TICKS_PER_SHOWN_TICK as f64).round() as Ticks)
            }
            _ => (text, 0),
        };
        let too_large = || {
            Problem::new(format!(
                "“{}” is too large. The last position is {}.",
                self.0,
                position(MAX_TIME, bars)
            ))
        };
        let parts = whole.split(['.', ' ']).filter(|part| !part.is_empty());
        let mut numbers = Vec::new();
        for part in parts {
            if !part.bytes().all(|b| b.is_ascii_digit()) || numbers.len() == 4 {
                return Err(wrong());
            }
            let n = part.parse::<i64>().map_err(|_| too_large())?;
            if n == 0 {
                return Err(wrong());
            }
            if n > MAX_TIME {
                return Err(too_large());
            }
            numbers.push(n);
        }
        if numbers.is_empty() {
            return Err(wrong());
        }
        let part = |i: usize| numbers.get(i).map_or(0, |n| n - 1);
        let bar = bars.get(part(0));
        let tick = bar.start
            + part(1) * bar.signature.beat_length()
            + part(2) * SIXTEENTH
            + part(3) * TICKS_PER_SHOWN_TICK
            + fraction;
        if tick > MAX_TIME {
            return Err(too_large());
        }
        let beat = bar.signature.beat_length();
        let within = part(3) * TICKS_PER_SHOWN_TICK + fraction;
        let reason = if within >= SIXTEENTH {
            "ticks run from 1 up to but excluding 241".into()
        } else if part(2) * SIXTEENTH + within >= beat {
            format!(
                "a beat in {} lasts {} ticks",
                bar.signature,
                beat / TICKS_PER_SHOWN_TICK
            )
        } else if tick >= bar.end {
            let beats = (bar.end - bar.start) as f64 / beat as f64;
            format!(
                "bar {} has {beats} beats. For the next bar write {}",
                bar.index + 1,
                bar.index + 2
            )
        } else {
            return Ok(tick);
        };
        Err(Problem::new(format!(
            "“{}” is outside its unit because {reason}. For that position write {}.",
            self.0,
            position(tick, bars)
        )))
    }
}

/// The distance between two bar lines, keeping the offset into the
/// starting bar. The fractional part belongs to the bar reached last.
fn bar_ticks(at: Ticks, count: f64, bars: &Bars) -> Ticks {
    let first = bars.at(at);
    // Bound the index before multiplying by a bar length in Bars::get.
    // Going backwards, half a bar from a bar line uses the preceding bar.
    let whole = count.floor();
    let index = first.index + (whole as i64).clamp(-MAX_TIME, MAX_TIME);
    let last = bars.get(index);
    let length = last.end - last.start;
    // Bars::get stops at zero. Keep distances before the song negative.
    let start = last.start + index.min(0) * length;
    start - first.start + ((count - whole) * length as f64).round() as Ticks
}

impl Length {
    /// How far it leads from `at`. Bars, beats and time are not equally long everywhere.
    pub fn read(&self, at: Ticks, project: &Project) -> Result<Ticks, Problem> {
        Ok(self.steps(at, project.bars(), project.tempo())?(1))
    }

    /// As [`read`](Self::read), or back from there with a minus, such as "-30 ms".
    pub(crate) fn read_signed(&self, at: Ticks, project: &Project) -> Result<Ticks, Problem> {
        match self.0.trim().strip_prefix('-') {
            Some(rest) => {
                let steps = Length(rest.into());
                Ok(steps.steps(at, project.bars(), project.tempo())?(-1))
            }
            None => self.read(at, project),
        }
    }

    /// Whether it is given in milliseconds, which makes no grid.
    pub(crate) fn is_time(&self) -> bool {
        self.0.trim().ends_with("ms")
    }

    /// How far this many of them in a row lead from `at`, also back. Time and parts of
    /// bars are rounded only once.
    pub(crate) fn steps<'a>(
        &self,
        at: Ticks,
        bars: &'a Bars,
        tempo: &'a TempoMap,
    ) -> Result<impl Fn(i64) -> Ticks + use<'a>, Problem> {
        enum Unit {
            Bars(f64),
            Milliseconds(f64),
            Ticks(Ticks),
        }
        let wrong = || {
            Problem::new(format!(
                "“{}” is no length. Write “2 bars”, “3 beats”, “1/16”, “1/8T”, “1/4.”, “120 ticks” or “30 ms”",
                self.0
            ))
        };
        let text = self.0.trim();
        let digits = text.trim_start_matches(|c: char| c.is_ascii_digit() || ".,/".contains(c));
        let (number, unit) = text.split_at(text.len() - digits.len());
        let count = || number.parse::<f64>().map_err(|_| wrong());
        let ticks = |count: f64, one: Ticks| Unit::Ticks((count * one as f64).round() as Ticks);
        let length = match unit.trim() {
            "ms" => Unit::Milliseconds(count()?),
            "bar" | "bars" => Unit::Bars(count()?),
            "beat" | "beats" => ticks(count()?, bars.at(at).signature.beat_length()),
            "tick" | "ticks" => ticks(count()?, TICKS_PER_SHOWN_TICK),
            "" | "T" | "t" if number.contains('/') => {
                let value = number.trim_end_matches('.');
                let (over, under) = value.split_once('/').ok_or_else(wrong)?;
                let over: Ticks = over.parse().map_err(|_| wrong())?;
                let under: Ticks = under.parse().map_err(|_| wrong())?;
                if !(1..=64).contains(&over) || !(1..=128).contains(&under) {
                    return Err(wrong());
                }
                let length = over * TICKS_PER_WHOLE / under;
                Unit::Ticks(match (unit.trim(), number.ends_with('.')) {
                    ("", false) => length,
                    ("", true) => length * 3 / 2,
                    (_, false) => length * 2 / 3,
                    _ => return Err(wrong()),
                })
            }
            _ => return Err(wrong()),
        };
        let steps = move |n: i64| match length {
            Unit::Bars(count) => bar_ticks(at, count * n as f64, bars),
            Unit::Milliseconds(ms) => {
                tempo.ticks_for_seconds(at, ms * n as f64 / 1000.).round() as Ticks
            }
            Unit::Ticks(ticks) => ticks.saturating_mul(n),
        };
        if steps(1) > MAX_TIME {
            return Err(Problem::new(format!(
                "“{}” is too large. Choose a shorter length. The song ends at most at {}.",
                self.0,
                position(MAX_TIME, bars)
            )));
        }
        (1..=MAX_TIME)
            .contains(&steps(1))
            .then_some(steps)
            .ok_or_else(wrong)
    }
}

impl Pitch {
    pub fn read(&self) -> Result<u8, Problem> {
        let wrong = |text: &str| {
            Problem::new(format!(
                "“{text}” is no pitch. Write “C3” for the middle C, or 0 to 127"
            ))
        };
        let name = match self {
            Self::Key(key) if *key < 128 => return Ok(*key),
            Self::Key(key) => return Err(wrong(&key.to_string())),
            Self::Name(name) => name,
        };
        let mut letters = name.trim().chars();
        let step = match letters.next().map(|letter| letter.to_ascii_uppercase()) {
            Some('C') => 0,
            Some('D') => 2,
            Some('E') => 4,
            Some('F') => 5,
            Some('G') => 7,
            Some('A') => 9,
            Some('B') => 11,
            _ => return Err(wrong(name)),
        };
        let mut rest = letters.as_str();
        let mut accidental = 0;
        for (signs, by) in [(['#', '♯'], 1), (['b', '♭'], -1)] {
            while let Some(after) = rest.strip_prefix(signs) {
                accidental += by;
                rest = after;
            }
        }
        let octave: i32 = rest.parse().map_err(|_| wrong(name))?;
        let key = octave
            .checked_add(2)
            .and_then(|octave| octave.checked_mul(12))
            .and_then(|key| key.checked_add(step)?.checked_add(accidental));
        let key = key.and_then(|key| u8::try_from(key).ok());
        key.filter(|key| *key < 128).ok_or_else(|| wrong(name))
    }
}

/// As [`Position`] reads it, without what is 1 at the end.
pub fn position(tick: Ticks, bars: &Bars) -> String {
    let tick = tick.max(0);
    let bar = bars.at(tick);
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

/// As [`Length`] reads it.
pub fn length(ticks: Ticks, at: Ticks, bars: &Bars) -> String {
    let first = bars.at(at);
    let beat = first.signature.beat_length();
    let count = |n: Ticks, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    let last = bars.at(at + ticks);
    if ticks > 0 && at == first.start && at + ticks == last.start {
        return count(last.index - first.index, "bar");
    }
    if ticks > 0 && ticks % beat == 0 {
        return count(ticks / beat, "beat");
    }
    for under in [2, 4, 8, 16, 32, 64] {
        let value = TICKS_PER_WHOLE / under;
        for (length, sign) in [(value, ""), (value * 3 / 2, "."), (value * 2 / 3, "T")] {
            if ticks == length {
                return format!("1/{under}{sign}");
            }
        }
    }
    let shown = ticks as f64 / TICKS_PER_SHOWN_TICK as f64;
    format!("{shown} tick{}", if shown == 1. { "" } else { "s" })
}

pub fn pitch(key: u8) -> String {
    let names = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    format!(
        "{}{}",
        names[usize::from(key % 12)],
        i16::from(key) / 12 - 2
    )
}

pub fn colour(text: &str) -> Result<Option<u32>, Problem> {
    match text.trim().to_ascii_lowercase().as_str() {
        "auto" | "default" => return Ok(None),
        "red" => return Ok(Some(0xe66767)),
        "orange" => return Ok(Some(0xe38a43)),
        "yellow" => return Ok(Some(0xd7b44e)),
        "green" => return Ok(Some(0x5ba675)),
        "blue" => return Ok(Some(0x5288d8)),
        "purple" => return Ok(Some(0x9874d9)),
        "pink" => return Ok(Some(0xd467a3)),
        _ => {}
    }
    let hex = text.trim().trim_start_matches('#');
    if hex.len() == 6 && hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Ok(u32::from_str_radix(hex, 16).ok());
    }
    Err(Problem::new(
        "Use #RRGGBB, red, orange, yellow, green, blue, purple, pink or default.",
    ))
}

/// JSON stores numbers as f64. Widening a controller directly would print
/// extra digits that never appeared in the f32 setting.
pub(crate) fn amount(value: f32) -> f64 {
    value.to_string().parse().unwrap_or(f64::from(value))
}

/// Unit conversions can add a digit or two. Choose the shortest decimal
/// that the writer maps back to this setting.
pub(crate) fn input_value(plain: f64, matches: impl Fn(f64) -> bool) -> f64 {
    if plain.fract() == 0. && matches(plain) {
        return plain;
    }
    // Seventeen significant digits distinguish all finite f64 values.
    for digits in 0..=16 {
        if let Ok(v) = format!("{plain:.digits$e}").parse::<f64>()
            && matches(v)
        {
            return v;
        }
    }
    plain
}

/// Remove signed zero and arithmetic noise next to short decimals. Leave
/// genuinely precise values alone so a read can still be written back.
pub(crate) fn tidy(v: f64) -> f64 {
    let short = (v * 1e6).round() / 1e6;
    if (short - v).abs() <= 4. * f64::EPSILON * v.abs().max(1.) {
        short + 0.
    } else {
        v
    }
}

pub(crate) fn percent(value: f64) -> f64 {
    let p = value * 100.;
    input_value(p, |v| v / 100. == value)
}

pub(crate) fn seconds(frames: u64, end: u64) -> f64 {
    let exact = frames as f64 / moss_project_model::SAMPLE_RATE;
    // At 48 kHz five decimal places already resolve half a frame.
    // The last frame must also pass the file length check before rounding.
    for scale in [1., 10., 100., 1000., 10000., 100000.] {
        let scaled = exact * scale;
        let value = if frames == end {
            scaled.floor()
        } else {
            scaled.round()
        } / scale;
        if (value * moss_project_model::SAMPLE_RATE).round() as u64 == frames {
            return value;
        }
    }
    exact
}

pub fn check(value: f64, low: f64, high: f64, name: &str) -> Result<f64, Problem> {
    if (low..=high).contains(&value) {
        Ok(value)
    } else {
        Err(Problem::new(format!("set {name} between {low} and {high}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moss_project_model::{
        Bpm, Clock, Editor, Person, PersonId, TICKS_PER_QUARTER, TimeSignature,
    };

    fn at(text: &str, bars: &Bars) -> Option<Ticks> {
        Position(text.into()).read(bars).ok()
    }

    fn long(text: &str) -> Option<Ticks> {
        Length(text.into()).read(0, &Project::default()).ok()
    }

    fn song(change: impl FnOnce(&mut Editor)) -> Project {
        let person = Person {
            id: PersonId::from_raw(1),
            name: "Anna".into(),
            colour: None,
        };
        let mut editor = Editor::with_session(person, 1, Clock::fixed(1000));
        change(&mut editor);
        editor.project().clone()
    }

    #[test]
    fn positions_are_those_of_the_control_bar() {
        let mut bars = Bars::default();
        bars.set(4 * TICKS_PER_WHOLE, TimeSignature::new(6, 8));
        for (text, tick) in [
            ("1", 0),
            ("2.3", TICKS_PER_WHOLE * 3 / 2),
            ("1.1.2.121", SIXTEENTH + 120 * TICKS_PER_SHOWN_TICK),
            ("6.4", 4 * TICKS_PER_WHOLE + 9 * TICKS_PER_WHOLE / 8),
        ] {
            assert_eq!(at(text, &bars), Some(tick), "{text}");
            assert_eq!(position(tick, &bars), text);
        }
        for wrong in [
            "",
            "0",
            "1.0",
            "one",
            "1.2.3.4.5.6",
            "-3",
            "99999999999999999999",
        ] {
            assert_eq!(at(wrong, &bars), None, "{wrong}");
        }
    }

    #[test]
    fn every_tick_survives_writing_and_reading() {
        let p = song(|e| {
            for (tick, beats, unit) in [
                (TICKS_PER_WHOLE, 6, 8),
                // This signature cuts a bar short.
                (2 * TICKS_PER_WHOLE, 7, 32),
                (3 * TICKS_PER_WHOLE + 1, 3, 4),
            ] {
                e.set_signature(tick, TimeSignature::new(beats, unit))
                    .unwrap();
            }
        });
        let bars = p.bars();
        for tick in 0..4 * TICKS_PER_WHOLE {
            let text = position(tick, bars);
            assert_eq!(at(&text, bars), Some(tick), "{text}");
            let text = length(tick + 1, tick / 2, bars);
            let read = Length(text.clone()).read(tick / 2, &p).ok();
            assert_eq!(read, Some(tick + 1), "{text} at {}", tick / 2);
        }
        for (text, tick) in [
            ("1.1.1.1.0625", 1),
            ("1.1.1.1.5", 8),
            ("1.4.4.240.9375", TICKS_PER_WHOLE - 1),
        ] {
            assert_eq!(position(tick, bars), text);
        }
        // Rounded like the ticks of a length, up to the next tick.
        assert_eq!(at("1.1.1.1.97", bars), Some(TICKS_PER_SHOWN_TICK));
        for wrong in ["1.1.1.1+15/16", "1.1.1.1.5e1", "1.1.1.1.-5"] {
            assert_eq!(at(wrong, bars), None, "{wrong}");
        }
    }

    #[test]
    fn lengths_have_words_for_what_musicians_say() {
        let bars = Bars::default();
        for (text, ticks) in [
            ("2 bars", 2 * TICKS_PER_WHOLE),
            ("1 beat", TICKS_PER_QUARTER),
            ("1/16", SIXTEENTH),
            ("1/8T", TICKS_PER_QUARTER / 3),
            ("1/4.", TICKS_PER_QUARTER * 3 / 2),
            ("7 ticks", 7 * TICKS_PER_SHOWN_TICK),
        ] {
            assert_eq!(long(text), Some(ticks), "{text}");
            assert_eq!(length(ticks, 0, &bars), text);
        }
        assert_eq!(long("1.5 beats"), Some(TICKS_PER_QUARTER * 3 / 2));
        assert_eq!(long("3/16"), Some(3 * SIXTEENTH));
        for wrong in [
            "",
            "4",
            "1/0",
            "0 bars",
            "-1 bar",
            "1/8.T",
            "a bar",
            "1//2",
            "ms",
            "0 ms",
            "-30 ms",
            "30 m",
            "1/8 ms",
            "99999999999 ms",
        ] {
            assert_eq!(long(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn milliseconds_follow_the_tempo_from_where_they_begin() {
        const BAR: Ticks = TICKS_PER_WHOLE;
        // A beat takes 500 ms in the first bar and 1000 ms after it.
        let p = song(|e| {
            let bpm = |n| Bpm::new(n).unwrap();
            e.write_tempo(&[(0, bpm(120.), None), (BAR, bpm(60.), None)])
                .unwrap();
        });
        let beat = TICKS_PER_QUARTER;
        for (text, at, ticks) in [
            ("500 ms", 0, beat),
            ("500ms", BAR, beat / 2),
            // Half of it lies on each side of the change.
            ("1000 ms", BAR - beat, beat + beat / 2),
            ("-500 ms", BAR - beat, -beat),
            ("-1000 ms", BAR + beat / 2, -beat / 2 - beat),
            ("-1 beat", BAR, -beat),
            ("62.5 ms", 0, beat / 8),
        ] {
            let read = Length(text.into()).read_signed(at, &p);
            assert_eq!(read.ok(), Some(ticks), "{text} at {at}");
        }
        // A seventh of a beat is no whole tick, but seven of them are a beat.
        let seventh = Length("71.4285714286 ms".into());
        let steps = seventh.steps(0, p.bars(), p.tempo()).unwrap();
        assert_ne!(steps(1) * 7, beat);
        assert_eq!((steps(7), steps(28), steps(-7)), (beat, BAR, -beat));
    }

    #[test]
    fn the_middle_c_is_c3() {
        let read = |name: &str| Pitch::Name(name.into()).read().ok();
        assert_eq!(
            (read("C3"), read("c-2"), read("G8")),
            (Some(60), Some(0), Some(127))
        );
        assert_eq!(
            (read("Bb2"), read("F#3"), read("B♯2")),
            (Some(58), Some(66), Some(60))
        );
        assert_eq!(
            (read("H3"), read("C"), read("G#8"), read("")),
            (None, None, None, None)
        );
        for key in 0..128 {
            assert_eq!(read(&pitch(key)), Some(key));
        }
        assert!(Pitch::Key(128).read().is_err());
    }
}
