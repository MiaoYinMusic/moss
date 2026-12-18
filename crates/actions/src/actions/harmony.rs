//! The song's key signatures and chord track.
use super::{Act, Action, action};
use crate::{
    Problem,
    action_context::ActionContext,
    musical_input::{Length, Position, position},
    short_ids::Thing,
};
use moss_project_model::{Chord, ChordSpan, KeySignature, MAX_TIME, Ticks};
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
        r#"{"from":"1","to":"5","chords":[["1","Am7"],["2","D7/F#"],["3","Gmaj7"]]}"#,
    ),
    action::<Copy>(
        "copy_chords",
        GROUP,
        r#"{"from":"1","to":"3","at":"5","times":2}"#,
    ),
    action::<Delete>("delete_chords", GROUP, r#"{"from":"1","to":"2"}"#),
];

/// Set the key signature from here up to the next one, such as Am or Bb major. Notes and
/// recordings stay as they are. Use "remove" to delete a change.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Key {
    at: Position,
    key: String,
    /// Also transpose the chords of the chord track from the key before. Defaults to false.
    #[serde(default)]
    transpose_chords: bool,
}
impl Act for Key {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let at = self.at.read(s.bars())?;
        let key = if self.key == "remove" {
            None
        } else {
            Some(KeySignature::parse(&self.key).ok_or_else(|| {
                Problem::new(format!(
                    "There is no key signature “{}”. Give one with up to 7 sharps or flats such as Am, F# minor or Bb major, or write remove.",
                    self.key
                ))
            })?)
        };
        let keys = s.project().keys();
        if key.is_none() && (at == 0 || keys.starting_at(at).is_none()) {
            return Err(Problem::new(match at {
                0 => "Set another key at 1 instead, or undo the step that has set it.".to_owned(),
                _ => format!(
                    "No key change at {}. Read keys and choose an existing change.",
                    self.at.0
                ),
            }));
        }
        let before = keys.chosen_at(at);
        if self.transpose_chords && before.is_none() {
            return Err(Problem::new(format!(
                "Nobody has set a key at {}, so it is unknown from which one to transpose. First set_key with the key of the chords that are there, or leave out transpose_chords.",
                self.at.0
            )));
        }
        s.editor.set_key(at, key, self.transpose_chords)?;
        let (p, bars) = (s.project(), s.bars());
        let keys = p.keys();
        let after = keys.chosen_at(at);
        let end = keys.next_after(at);
        let name = after.map_or("not set".to_owned(), |key| key.to_string());
        let mut answer = json!({"at":position(at,bars),"key":name});
        if let Some(end) = end {
            answer["to"] = json!(position(end, bars));
        }
        if let (true, Some(before)) = (self.transpose_chords, before) {
            let moved = before.distance_to(after.unwrap_or_default()) != 0;
            let chords = p.chords().iter().filter(|c| c.start >= at);
            let chords = chords.filter(|c| moved && c.start < end.unwrap_or(MAX_TIME));
            answer["chords_transposed"] = json!(chords.count());
        }
        Ok(answer)
    }
}

fn symbol(text: &str) -> Result<Chord, Problem> {
    Chord::parse(text)
        .ok_or_else(|| Problem::new(format!("Cannot read “{text}”. Try Am7, D7/F# or Bbmaj7.")))
}

fn chord(s: &ActionContext, name: &str) -> Result<ChordSpan, Problem> {
    if let Some(Thing::Chord(id)) = s.find(name)?
        && let Some(c) = s.project().chords().iter().find(|c| c.id == id)
    {
        return Ok(*c);
    }
    Err(Problem::new(format!(
        "“{name}” is no chord. Read chords and choose an id such as h1."
    )))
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
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let at = self.at.read(s.bars())?;
        let length = self.length.map(|l| l.read(at, s.project())).transpose()?;
        let id = s.editor.add_chord(at, length, symbol(&self.chord)?)?;
        Ok(json!({"chord":s.made(Thing::Chord(id),self.r#as.as_deref())?}))
    }
}

/// Change the symbol, position or length of one chord.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Change {
    /// Id from read chords, such as h1.
    chord: String,
    symbol: Option<String>,
    at: Option<Position>,
    length: Option<Length>,
}
impl Act for Change {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let c = chord(s, &self.chord)?;
        let at = self.at.map_or(Ok(c.start), |p| p.read(s.bars()))?;
        let length = self
            .length
            .map_or(Ok(c.length), |l| l.read(at, s.project()))?;
        if let Some(text) = self.symbol {
            s.editor.set_chord(c.id, symbol(&text)?)?;
        }
        s.editor.move_and_resize_chord(c.id, at, length)?;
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
    from: Position,
    /// [position, symbol] or [position, symbol, length] in song order.
    /// Without a length, hold until the next row. The last row fills the span.
    chords: Vec<Row>,
    /// Exclusive end. Defaults to the last row's end or the end of its bar.
    to: Option<Position>,
}
impl Act for Write {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let bars = s.bars();
        let from = self.from.read(bars)?;
        let mut rows = Vec::new();
        for row in self.chords {
            let (p, text, length) = match row {
                Row::UntilNext(p, text) => (p, text, None),
                Row::Timed(p, text, l) => (p, text, Some(l)),
            };
            let at = p.read(bars)?;
            let end = length
                .map(|l| l.read(at, s.project()).map(|n| at + n))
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
        let to = match self.to {
            Some(p) => p.read(bars)?,
            None => end.unwrap_or_else(|| bars.at(last).end),
        };
        let mut chords = Vec::new();
        for (i, &(at, end, chord)) in rows.iter().enumerate() {
            let next = rows.get(i + 1).map_or(to, |row| row.0);
            let end = end.unwrap_or(next);
            if at < from || at >= next || end > next {
                return Err(Problem::new(format!(
                    "The chord at {} does not fit in. Give rows in order, without overlap, from {} and before {}.",
                    position(at, bars),
                    position(from, bars),
                    position(to, bars)
                )));
            }
            if let Some(chord) = chord {
                chords.push((at, end - at, chord));
            }
        }
        replace(s, from..to, &chords)
    }
}

fn replace(
    s: &mut ActionContext,
    span: Range<Ticks>,
    chords: &[(Ticks, Ticks, Chord)],
) -> Result<Value, Problem> {
    s.editor.write_chords(span.clone(), chords)?;
    Ok(json!({
        "chords":chords.len(),
        "from":position(span.start,s.bars()),
        "to":position(span.end,s.bars())
    }))
}

fn range(s: &ActionContext, from: Position, to: Position) -> Result<Range<Ticks>, Problem> {
    let span = from.read(s.bars())?..to.read(s.bars())?;
    if span.is_empty() {
        return Err(Problem::new("Choose to after from."));
    }
    Ok(span)
}

fn inside<'a>(s: &'a ActionContext, span: &Range<Ticks>) -> &'a [ChordSpan] {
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
    to: Position,
    /// Where the first copy goes.
    at: Position,
    /// Consecutive copies, 1 to 500. Defaults to one.
    times: Option<u16>,
}
impl Act for Copy {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let span = range(s, self.from, self.to)?;
        let at = self.at.read(s.bars())?;
        let times = self.times.unwrap_or(1);
        if !(1..=500).contains(&times) {
            return Err(Problem::new("Choose 1 to 500 copies at a time."));
        }
        let source = inside(s, &span);
        let length = span.end - span.start;
        let end = at + length * i64::from(times);
        if end > MAX_TIME
            || source.len() * usize::from(times) > moss_project_session::MAX_CHANGE / 16
        {
            return Err(Problem::new("Copy a shorter span or make fewer copies."));
        }
        // Read once before replacing, since source and destination can overlap.
        let mut chords = Vec::new();
        for i in 0..times {
            let by = at - span.start + i64::from(i) * length;
            for c in source {
                let start = c.start.max(span.start);
                chords.push((start + by, c.end().min(span.end) - start, c.chord));
            }
        }
        replace(s, at..end, &chords)
    }
}

/// Delete named chords or cut only the part inside a span.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Delete {
    /// Ids such as ["h1","h2"]. Omit when giving from and to.
    chords: Option<Vec<String>>,
    from: Option<Position>,
    /// Exclusive end of the cut.
    to: Option<Position>,
}
impl Act for Delete {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let count = match (self.chords, self.from, self.to) {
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
            (None, Some(from), Some(to)) => {
                let span = range(s, from, to)?;
                let count = inside(s, &span).len();
                s.editor.write_chords(span, &[])?;
                count
            }
            _ => {
                return Err(Problem::new("Give a list of chords or both from and to."));
            }
        };
        Ok(json!({"deleted":count}))
    }
}
