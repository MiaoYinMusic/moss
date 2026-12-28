//! Write a phrase in one edit, including chords and drum parts.
use super::events::VELOCITY;
use super::{Act, Action, action};
use crate::{
    Problem,
    action_context::{ActionContext, TrackRef},
    list_numbers::List,
    musical_input::{Length, Pitch, Position},
    short_ids::Thing,
};
use moss_project_model::{Bars, Clip, NewNote, Ticks, TrackKind};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const GROUP: &str = "Notes";
pub(super) const ACTIONS: &[Action] = &[
    action::<AddRegion>(
        "add_region",
        GROUP,
        r#"{"track":"t1","at":"5","length":"2 bars","relative":true,"notes":[["1","2 beats",["C3","Eb3","G3"],90]],"repeat_bars":2}"#,
    ),
    action::<AddNotes>(
        "add_notes",
        GROUP,
        r#"{"region":"r1","drums":{"kick":"X...x...x...x...","closed hat":"..x...x...x...x."}}"#,
    ),
];

/// Add a MIDI region to an instrument track, optionally with notes and drums.
/// Notes keep their full length. The result lists notes crossing the end in past_end, counted from 1 in read region order.
#[derive(Deserialize, JsonSchema)]
struct AddRegion {
    track: TrackRef,
    at: Position,
    length: Length,
    name: Option<String>,
    r#as: Option<String>,
    #[serde(flatten)]
    phrase: Phrase,
}

/// Add notes or drum patterns to an existing instrument region.
#[derive(Deserialize, JsonSchema)]
struct AddNotes {
    region: String,
    #[serde(flatten)]
    phrase: Phrase,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Phrase {
    /// [position, length, pitch or chord, velocity 1–127]. Middle C is C3.
    #[serde(default)]
    #[schemars(with = "Vec<Entry>")]
    notes: Vec<Value>,
    /// Use 1 for the region start. Count actual song bars, keeping the
    /// start's offset from the bar line, then count beats in that bar's meter.
    #[serde(default)]
    relative: bool,
    /// Repeat this many bars including the first. Start all notes in the first bar and fit all repeats inside the region.
    #[schemars(range(min = 1, max = u32::MAX))]
    repeat_bars: Option<u32>,
    /// Built-in pad names from read strip or General MIDI names to steps from the region start. Dot rests, x hits, X accents.
    #[serde(default)]
    drums: BTreeMap<String, String>,
    /// Drum step and note length. Defaults to 1/16.
    step: Option<Length>,
}
#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
enum Keys {
    One(Pitch),
    Chord(#[schemars(length(min = 1))] Vec<Pitch>),
}
#[derive(Deserialize, JsonSchema)]
struct Velocity(#[schemars(range(min = VELOCITY.0, max = VELOCITY.1))] u8);
type Entry = (Position, Length, Keys, Velocity);

fn read_entry(row: &Value) -> Result<Entry, Problem> {
    let Some([pos, len, keys, velocity]) = row.as_array().map(Vec::as_slice) else {
        let count = row.as_array().map_or(0, Vec::len);
        return Err(Problem::new(format!(
            "found {count} fields. Give four [position, length, pitch or chord, velocity 1 to 127]"
        )));
    };
    Ok((
        Position::deserialize(pos)
            .map_err(|_| Problem::new("write the position as a string such as “1.2”"))?,
        Length::deserialize(len)
            .map_err(|_| Problem::new("write the length as a string such as “1/8”"))?,
        Keys::deserialize(keys).map_err(|_| {
            Problem::new("give a pitch such as C3 or 60, or a list of pitches for a chord")
        })?,
        Velocity::deserialize(velocity)
            .map_err(|_| Problem::new("give an integer velocity from 1 to 127"))?,
    ))
}

impl Act for AddRegion {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let t = s.track(&self.track)?;
        if t.kind != TrackKind::Instrument {
            return Err(Problem::new("choose an instrument track for a MIDI region"));
        }
        if let Some(owner) = s
            .project()
            .instrument(t.id)
            .and_then(|slot| s.editor.slot_locked_by(slot.id))
        {
            let name = s.editor.name_of(owner);
            let text = format!(
                "This instrument belongs to {name}. Add the region on an instrument track of your own, or use take_over if this {computer} has the plug-in.",
                computer = moss_project_session::computer!()
            );
            return Err(Problem {
                owner: Some(name),
                ..Problem::new(text)
            });
        }
        let start = self.at.read(s.bars())?;
        let length = self.length.read(start, s.project())?;
        let id =
            s.editor
                .add_midi_clip(t.id, start, length, self.name.as_deref().unwrap_or(&t.name))?;
        let name = s.made(Thing::Region(id), self.r#as.as_deref())?;
        let c = s
            .project()
            .clip(id)
            .cloned()
            .ok_or_else(|| Problem::new("choose a shorter region"))?;
        let n = self.phrase.write(s, &c)?;
        let mut answer = json!({"region":name,"notes":n});
        let tails: Vec<_> = s
            .project()
            .notes(c.source)
            .iter()
            .enumerate()
            .filter_map(|(i, note)| (note.end() > c.source_end).then_some(i))
            .collect();
        if !tails.is_empty() {
            // trim_right cannot cut a region shorter than one displayed tick.
            if length < moss_project_model::TICKS_PER_SHOWN_TICK {
                return Err(Problem::new(
                    "give at least one tick for a region that cuts off a note",
                ));
            }
            // At the project limit the longer source can temporarily move the
            // whole region back. Trim to the original edge in source time.
            let grown = s
                .project()
                .clip(id)
                .ok_or(moss_project_model::EditError::NoSuchClip(id))?;
            let end = grown.to_timeline(c.source_end);
            s.editor.trim_right(&[(id, end)])?;
            answer["past_end"] = json!(s.tell(id, List::Note, &tails)?);
        }
        Ok(answer)
    }
}
impl Act for AddNotes {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let c = s.region(&self.region)?;
        let before = super::events::Linked::new(s, [c.id]);
        let name = s.name_of(Thing::Region(c.id));
        let n = self.phrase.write(s, &c).map_err(|e| Problem {
            text: format!("{name}: {e}"),
            ..e
        })?;
        if n == 0 {
            return Err(Problem::new("give at least one note or drum hit"));
        }
        let mut answer = json!({"region":name,"notes":n});
        before.report(s, &mut answer);
        Ok(answer)
    }
}

impl Phrase {
    fn write(self, s: &mut ActionContext, c: &Clip) -> Result<usize, Problem> {
        let project = s.project();
        let bars = project.bars();
        let first = bars.at(c.start);
        let signature = first.signature;
        let offset = |pass| bars.get(first.index + pass).start - first.start;
        let mut local = Bars::default();
        local.set(0, Some(signature));
        if self.relative {
            for (at, meter) in bars.signatures().filter(|(at, _)| *at > first.start) {
                local.set(at - first.start, Some(meter));
            }
        }
        let count = i64::from(self.repeat_bars.unwrap_or(1));
        if count == 0 || self.repeat_bars.is_some() && offset(count) > c.length {
            return Err(Problem::new(
                "choose a positive repeat_bars that fits in the region",
            ));
        }
        let mut notes = Vec::with_capacity(self.notes.len());
        let mut add =
            |at: Ticks, duration: &Length, key: u8, velocity: u8| -> Result<(), Problem> {
                if !(c.start..c.end()).contains(&at)
                    || self.repeat_bars.is_some() && at >= c.start + offset(1)
                {
                    return Err(Problem::new(
                        "start inside the region, in its first bar for repeats, \
                         or use relative:true to count from its start",
                    ));
                }
                if !(VELOCITY.0..=VELOCITY.1).contains(&velocity) {
                    return Err(Problem::new("give a velocity from 1 to 127"));
                }
                // Even the object id alone would exceed the sharing limit.
                if notes.len() + count as usize > moss_project_session::MAX_CHANGE / 16 {
                    return Err(Problem::new(
                        "too large to share. Write fewer bars in several parts",
                    ));
                }
                for pass in 0..count {
                    let bar = bars.get(first.index + pass);
                    let tick = at + (bar.start - first.start);
                    if self.repeat_bars.is_some() {
                        let room = bar.end - bar.start;
                        if c.start - first.start >= room {
                            return Err(Problem::new(
                                "start the region on a bar line so the shorter bar can repeat",
                            ));
                        }
                        if at - first.start >= room {
                            return Err(Problem::new(
                                "move this note earlier to fit the shorter repeated bar",
                            ));
                        }
                    }
                    let start = c.to_source(tick);
                    let length = duration.read(tick, project)?;
                    if start < 0 || start + length > moss_project_model::MAX_TIME {
                        return Err(Problem::new("choose a note inside the source time limits"));
                    }
                    notes.push(NewNote {
                        hold: Default::default(),
                        start,
                        length,
                        key,
                        velocity,
                    });
                }
                Ok(())
            };
        for (i, row) in self.notes.into_iter().enumerate() {
            let mut entry = || {
                let (pos, len, keys, Velocity(vel)) = read_entry(&row)?;
                let at = if self.relative {
                    c.start + pos.read(&local)?
                } else {
                    pos.read(bars)?
                };
                match keys {
                    Keys::One(k) => add(at, &len, k.read()?, vel)?,
                    Keys::Chord(keys) => {
                        if keys.is_empty() {
                            return Err(Problem::new("give at least one pitch in a chord"));
                        }
                        for k in keys {
                            add(at, &len, k.read()?, vel)?;
                        }
                    }
                }
                Ok(())
            };
            entry().map_err(|e| Problem::new(format!("note {} {row}: {e}", i + 1)))?;
        }
        let duration = self.step.unwrap_or_else(|| Length("1/16".into()));
        let steps = duration.steps(c.start, bars, project.tempo())?;
        // Each beat is one of the time signature at its place.
        let is_in_beats = duration.0.contains("beat");
        let kit = matches!(project.instrument(c.sound_from).map(|slot| &slot.device),
            Some(moss_project_model::Device::Instrument { number, .. })
                if *number == moss_project_session::Instrument::Drums.number());
        for (drum, pattern) in self.drums {
            let key = drum_key(&drum, kit)?;
            if kit
                && !moss_project_session::PADS.iter().any(|(k, _)| *k == key)
                // General MIDI aliases also played by the built-in kit.
                && !matches!(key, 35 | 43 | 47 | 48 | 53 | 57 | 59 | 70)
            {
                return Err(Problem::new(format!(
                    "Drums has no {drum} pad. Read strip and use one of its pads."
                )));
            }
            let mut at = c.start;
            for (i, hit) in pattern.chars().filter(|c| !c.is_whitespace()).enumerate() {
                if i > 0 {
                    at = match is_in_beats {
                        true => at.saturating_add(duration.read(at, project)?),
                        false => c.start.saturating_add(steps(i as i64)),
                    };
                }
                let velocity = match hit {
                    '.' => continue,
                    'x' => 90,
                    'X' => 120,
                    _ => {
                        return Err(Problem::new(format!(
                            "{drum} step {}: use ., x or X",
                            i + 1
                        )));
                    }
                };
                add(at, &duration, key, velocity)
                    .map_err(|e| Problem::new(format!("{drum} step {}: {e}", i + 1)))?;
            }
        }
        drop(steps);
        if !notes.is_empty() {
            s.editor.add_notes(c.source, &notes)?;
        }
        Ok(notes.len())
    }
}
fn drum_key(name: &str, kit: bool) -> Result<u8, Problem> {
    // The built-in Low Tom pad is 41. General MIDI calls 45 Low Tom.
    let name = name.trim().to_lowercase().replace('-', " ");
    let pad = moss_project_session::PADS
        .iter()
        .find(|(_, pad)| pad.eq_ignore_ascii_case(&name))
        .map(|&(key, _)| key);
    if kit && let Some(key) = pad {
        return Ok(key);
    }
    // General MIDI percussion, keys 35 through 81, with the shorter spellings.
    const NAMES: &[&[&str]] = &[
        &["acoustic bass drum"],
        &["bass drum 1", "bass drum"],
        &["side stick", "sidestick"],
        &["acoustic snare"],
        &["hand clap", "handclap"],
        &["electric snare"],
        &["low floor tom"],
        &["closed hi hat", "closed hihat", "hat"],
        &["high floor tom"],
        &["pedal hi hat", "pedal hihat"],
        &["low tom"],
        &["open hi hat", "open hihat"],
        &["low mid tom"],
        &["hi mid tom", "high mid tom"],
        &["crash cymbal 1"],
        &["high tom"],
        &["ride cymbal 1"],
        &["chinese cymbal"],
        &["ride bell"],
        &["tambourine"],
        &["splash cymbal", "splash"],
        &["cowbell"],
        &["crash cymbal 2", "crash 2"],
        &["vibraslap", "vibra slap"],
        &["ride cymbal 2", "ride 2"],
        &["hi bongo", "high bongo"],
        &["low bongo"],
        &["mute hi conga", "mute high conga"],
        &["open hi conga", "open high conga"],
        &["low conga"],
        &["high timbale", "hi timbale"],
        &["low timbale"],
        &["high agogo", "hi agogo"],
        &["low agogo"],
        &["cabasa"],
        &["maracas"],
        &["short whistle"],
        &["long whistle"],
        &["short guiro"],
        &["long guiro"],
        &["claves"],
        &["hi wood block", "high wood block"],
        &["low wood block"],
        &["mute cuica"],
        &["open cuica"],
        &["mute triangle"],
        &["open triangle"],
    ];
    NAMES
        .iter()
        .position(|names| names.contains(&name.as_str()))
        .map(|i| 35 + i as u8)
        .or(pad)
        .ok_or_else(|| {
            Problem::new(format!(
                "unknown drum {name}. Try kick, snare, clap, closed hat, open hat, crash or ride"
            ))
        })
}
