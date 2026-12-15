//! The song's key signatures and chord track.
use super::{Act, Action, action};
use crate::{
    Problem,
    names::Thing,
    stage::Stage,
    words::{Length, Position, position},
};
use moss_model::{Chord, ChordSpan, KeySignature, MAX_TIME, Ticks};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::ops::Range;

const GROUP: &str = "Song";
pub(super) const ACTIONS: &[Action] = &[
    action::<Key>("set_key", GROUP, r#"{"at":"1","key":"Am"}"#),
    action::<Add>("add_chord", GROUP, r#"{"at":"2","chord":"D7/F#"}"#),
    action::<Change>(
        "set_chord",
        GROUP,
        r#"{"chord":"h1","symbol":"Am7","at":"3","length":"2 beats"}"#,
    ),
    action::<Write>(
        "write_chords",
        GROUP,
        r#"{"at":"1","until":"5","chords":[["1","Am7"],["2","D7/F#"],["3","Gmaj7"]]}"#,
    ),
    action::<Copy>(
        "copy_chords",
        GROUP,
        r#"{"from":"1","until":"3","to":"5","times":2}"#,
    ),
    action::<Delete>("delete_chords", GROUP, r#"{"from":"1","until":"2"}"#),
];

/// Set a key signature such as Am or Bb major. Use "remove" to delete a change.
/// Return the resulting key and the number of chords transposed.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Key {
    at: Position,
    key: String,
    /// If true, transpose chords starting here up to the next key change. Defaults to false.
    #[serde(default)]
    transpose_chords: bool,
}
impl Act for Key {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let at = self.at.read(s.bars())?;
        let key = if self.key == "remove" {
            None
        } else {
            Some(KeySignature::parse(&self.key).ok_or_else(|| {
                Problem::new("Give a key such as Am or Bb major, or write remove.")
            })?)
        };
        let before = s.project().keys().at(at);
        s.editor.set_key(at, key, self.transpose_chords)?;
        let keys = s.project().keys();
        let after = keys.at(at);
        let moved = if self.transpose_chords && before.distance_to(after) != 0 {
            let end = keys.next_after(at).unwrap_or(MAX_TIME);
            let chords = s.project().chords();
            chords.partition_point(|c| c.start < end) - chords.partition_point(|c| c.start < at)
        } else {
            0
        };
        Ok(json!({"key":after.to_string(),"chords":moved}))
    }
}

fn symbol(text: &str) -> Result<Chord, Problem> {
    Chord::parse(text)
        .ok_or_else(|| Problem::new(format!("Cannot read “{text}”. Try Am7, D7/F# or Bbmaj7.")))
}

fn chord(s: &Stage, name: &str) -> Result<ChordSpan, Problem> {
    if let Some(Thing::Chord(id)) = s.find(name)
        && let Some(c) = s.project().chords().iter().find(|c| c.id == id)
    {
        return Ok(*c);
    }
    Err(Problem::new(
        "Read chords and choose a short name such as h1.",
    ))
}

/// Add a chord such as Am7 or D7/F#. Cut back chords it covers.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Add {
    at: Position,
    chord: String,
    /// Defaults to one bar or the next chord, keeping the length of a chord starting here.
    length: Option<Length>,
    r#as: Option<String>,
}
impl Act for Add {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let at = self.at.read(s.bars())?;
        let length = self.length.map(|l| l.read(at, s.bars())).transpose()?;
        let id = s.editor.add_chord(at, length, symbol(&self.chord)?)?;
        Ok(json!({"chord":s.made(Thing::Chord(id),self.r#as.as_deref())?}))
    }
}

/// Change the symbol, position or length of one chord.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Change {
    /// Short name from read chords, such as h1.
    chord: String,
    symbol: Option<String>,
    at: Option<Position>,
    length: Option<Length>,
}
impl Act for Change {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let c = chord(s, &self.chord)?;
        let at = self.at.map_or(Ok(c.start), |p| p.read(s.bars()))?;
        let length = self.length.map_or(Ok(c.length), |l| l.read(at, s.bars()))?;
        if let Some(text) = self.symbol {
            s.editor.set_chord(c.id, symbol(&text)?)?;
        }
        // Cover only the final span, even when moving and shortening together.
        s.editor.resize_chord(c.id, at, at + length)?;
        Ok(json!({"chord":s.name_of(Thing::Chord(c.id))}))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
enum Row {
    UntilNext(Position, String),
    Timed(Position, String, Length),
}

/// Replace a span of the chord track with a progression. Use N.C. for silence.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Write {
    /// Start of the span to replace.
    #[serde(alias = "from")]
    at: Position,
    /// [position, symbol] or [position, symbol, length] in song order.
    /// Without a length, hold until the next row. The last row fills the span.
    chords: Vec<Row>,
    /// Exclusive end. Defaults to the last row's end or the end of its bar.
    until: Option<Position>,
}
impl Act for Write {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let bars = s.bars();
        let from = self.at.read(bars)?;
        let mut rows = Vec::new();
        for row in self.chords {
            let (p, text, length) = match row {
                Row::UntilNext(p, text) => (p, text, None),
                Row::Timed(p, text, l) => (p, text, Some(l)),
            };
            let at = p.read(bars)?;
            let end = length
                .map(|l| l.read(at, bars).map(|n| at + n))
                .transpose()?;
            let chord = if text.trim().eq_ignore_ascii_case("N.C.") {
                None
            } else {
                Some(symbol(&text)?)
            };
            rows.push((at, end, chord));
        }
        let Some(&(last, end, _)) = rows.last() else {
            return Err(Problem::new(
                "Give at least one chord or use delete_chords.",
            ));
        };
        let until = match self.until {
            Some(p) => p.read(bars)?,
            None => end.unwrap_or_else(|| bars.at(last).end),
        };
        let mut chords = Vec::new();
        for (i, &(at, end, chord)) in rows.iter().enumerate() {
            let next = rows.get(i + 1).map_or(until, |row| row.0);
            let end = end.unwrap_or(next);
            if at < from || at >= next || end > next {
                return Err(Problem::new(
                    "Place rows in order inside the span without overlap.",
                ));
            }
            if let Some(chord) = chord {
                chords.push((at, end - at, chord));
            }
        }
        replace(s, from..until, &chords)
    }
}

fn replace(
    s: &mut Stage,
    span: Range<Ticks>,
    chords: &[(Ticks, Ticks, Chord)],
) -> Result<Value, Problem> {
    s.editor.write_chords(span.clone(), chords)?;
    Ok(json!({
        "chords":chords.len(),
        "from":position(span.start,s.bars()),
        "until":position(span.end,s.bars())
    }))
}

fn range(s: &Stage, from: Position, until: Position) -> Result<Range<Ticks>, Problem> {
    let span = from.read(s.bars())?..until.read(s.bars())?;
    if span.is_empty() {
        return Err(Problem::new("Choose an end after the start."));
    }
    Ok(span)
}

fn inside<'a>(s: &'a Stage, span: &Range<Ticks>) -> &'a [ChordSpan] {
    let list = s.project().chords();
    &list[list.partition_point(|c| c.end() <= span.start)
        ..list.partition_point(|c| c.start < span.end)]
}

/// Copy chords and gaps from a span, replacing the destination.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Copy {
    from: Position,
    /// Exclusive end of the source.
    until: Position,
    to: Position,
    /// Consecutive copies, 1 to 500. Defaults to one.
    times: Option<u16>,
}
impl Act for Copy {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let span = range(s, self.from, self.until)?;
        let to = self.to.read(s.bars())?;
        let times = self.times.unwrap_or(1);
        if !(1..=500).contains(&times) {
            return Err(Problem::new("Choose 1 to 500 copies at a time."));
        }
        let source = inside(s, &span);
        let length = span.end - span.start;
        let end = to + length * i64::from(times);
        if end > MAX_TIME || source.len() * usize::from(times) > moss_session::MAX_CHANGE / 16 {
            return Err(Problem::new("Copy a shorter span or make fewer copies."));
        }
        // Read once before replacing, since source and destination can overlap.
        let mut chords = Vec::new();
        for i in 0..times {
            let by = to - span.start + i64::from(i) * length;
            for c in source {
                let at = c.start.max(span.start);
                chords.push((at + by, c.end().min(span.end) - at, c.chord));
            }
        }
        replace(s, to..end, &chords)
    }
}

/// Delete named chords or cut only the part inside a span.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Delete {
    /// Short names such as ["h1","h2"]. Omit when giving from and until.
    #[serde(alias = "ids")]
    chords: Option<Vec<String>>,
    from: Option<Position>,
    /// Exclusive end of the cut.
    until: Option<Position>,
}
impl Act for Delete {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let count = match (self.chords, self.from, self.until) {
            (Some(names), None, None) if !names.is_empty() => {
                let mut ids = names
                    .iter()
                    .map(|n| chord(s, n).map(|c| c.id))
                    .collect::<Result<Vec<_>, _>>()?;
                ids.sort_unstable();
                ids.dedup();
                s.editor.delete_chords(&ids)?;
                ids.len()
            }
            (None, Some(from), Some(until)) => {
                let span = range(s, from, until)?;
                let count = inside(s, &span).len();
                s.editor.write_chords(span, &[])?;
                count
            }
            _ => {
                return Err(Problem::new(
                    "Give a list of chords or both from and until.",
                ));
            }
        };
        Ok(json!({"deleted":count}))
    }
}
