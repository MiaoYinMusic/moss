//! Visible note numbers and MIDI controller steps.
use super::{Act, Action, action};
use crate::{
    Problem,
    stage::{Regions, Stage},
    words::{Length, Pitch, Position, check},
};
use moss_model::{Clip, ControlKind, Note, Ticks, TrackKind};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const GROUP: &str = "Notes";
pub(super) const ACTIONS: &[Action] = &[
    action::<Change>(
        "change_notes",
        GROUP,
        r#"{"regions":"r1","choose":{"numbers":[1]},"velocity":88,"length":"1/8"}"#,
    ),
    action::<Delete>(
        "delete_notes",
        GROUP,
        r#"{"regions":"r1","choose":{"from":"1","to":"1.2"}}"#,
    ),
    action::<Transpose>("transpose", GROUP, r#"{"regions":"r1","semitones":12}"#),
    action::<Legato>("legato", GROUP, r#"{"regions":"r1"}"#),
    action::<Speed>(
        "change_speed",
        GROUP,
        r#"{"regions":"r1","speed":"double"}"#,
    ),
    action::<Write>(
        "write_controller",
        GROUP,
        r#"{"region":"r1","controller":"pedal","from":"1","to":"1.3","points":[["1",1]]}"#,
    ),
    action::<Erase>(
        "delete_controller",
        GROUP,
        r#"{"region":"r1","controller":"modulation","from":"1","to":"2"}"#,
    ),
];

/// Match note starts in song time. All filters apply together.
#[derive(Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
struct Choose {
    from: Option<Position>,
    /// Exclusive.
    to: Option<Position>,
    /// Inclusive low and high pitches.
    pitch: Option<[Pitch; 2]>,
    /// Inclusive, from 1 through 127.
    velocity: Option<[u8; 2]>,
    /// Visible notes counted from 1 in read order. Name one region.
    numbers: Option<BTreeSet<usize>>,
}
fn edit(
    s: &mut Stage,
    regions: &Regions,
    choose: Option<Choose>,
    change_label: Option<&str>,
    mut change: impl FnMut(&Clip, &mut [Note]) -> Result<(), Problem>,
) -> Result<Value, Problem> {
    let chosen = s.regions(regions)?;
    let q = choose.unwrap_or_default();
    let from = q.from.map_or(Ok(0), |p| p.read(s.bars()))?;
    let to = q.to.map_or(Ok(Ticks::MAX), |p| p.read(s.bars()))?;
    let (lo, hi) = match q.pitch {
        Some([a, b]) => (a.read()?, b.read()?),
        None => (0, 127),
    };
    let [min, max] = q.velocity.unwrap_or([1, 127]);
    if from >= to || lo > hi || min > max || min == 0 || max > 127 {
        return Err(Problem::new(
            "give increasing ranges with velocity 1 to 127",
        ));
    }
    let mut seen = BTreeSet::new();
    let mut count = 0;
    let mut without_match = Vec::new();
    let mut edits = Vec::new();
    let mut shared = 0;
    for c in &chosen.clips {
        if c.kind != TrackKind::Instrument {
            s.leave_out(&chosen, c, "choose a MIDI region for notes".into())?;
            continue;
        }
        if let Some(owner) = s.editor.notes_locked_by(c.source) {
            s.locked_notes(&chosen, c, owner)?;
            continue;
        }
        let notes = s.project().notes(c.source);
        let shown = notes
            .iter()
            .filter(|n| (c.source_start..c.source_end).contains(&n.start));
        if let Some(ids) = &q.numbers
            && (chosen.clips.len() != 1
                || ids.is_empty()
                || ids.contains(&0)
                || ids.last().is_some_and(|i| *i > shown.clone().count()))
        {
            return Err(Problem::new(
                "read one region and choose note numbers from 1 through its last visible note",
            ));
        }
        let mut picked: Vec<_> = shown
            .enumerate()
            .filter(|(i, n)| {
                q.numbers.as_ref().is_none_or(|ns| ns.contains(&(i + 1)))
                    && (from..to).contains(&c.to_timeline(n.start))
                    && (lo..=hi).contains(&n.key)
                    && (min..=max).contains(&n.velocity)
            })
            .map(|(_, n)| *n)
            .collect();
        if picked.is_empty() {
            without_match.push(c.id);
            continue;
        }
        let before = picked.len();
        picked.retain(|n| !seen.contains(&n.id));
        shared += before - picked.len();
        if picked.is_empty() {
            continue;
        }
        if let Err(e) = change(c, &mut picked) {
            s.leave_out(&chosen, c, e.text)?;
            continue;
        }
        seen.extend(picked.iter().map(|n| n.id));
        count += picked.len();
        edits.push((c.source, picked));
    }
    if count == 0 {
        return Err(Problem::new("no notes match. Widen the range"));
    }
    // Match aliases against the same notes, even for deletion or a change
    // to the very value the filter tests.
    for (source, picked) in edits {
        if let Some(label) = change_label {
            s.editor.change_notes(source, &picked, label)?;
        } else {
            let ids: Vec<_> = picked.iter().map(|n| n.id).collect();
            s.editor.delete_notes(source, &ids)?;
        }
    }
    let mut answer = json!({"notes":count,"shared_notes_counted_once":shared});
    if !without_match.is_empty() {
        answer["without_match"] = json!(s.region_names(&without_match));
    }
    Ok(answer)
}

/// Change pitch, start or length. Choose one velocity edit. add_velocity keeps differences until clipped, scale_velocity uses percent, velocity sets all alike.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Change {
    regions: Regions,
    choose: Option<Choose>,
    pitch: Option<Pitch>,
    start: Option<Position>,
    length: Option<Length>,
    velocity: Option<u8>,
    /// Add an integer from -126 to 126, limited per note to 1–127.
    add_velocity: Option<i16>,
    scale_velocity: Option<f64>,
}
impl Act for Change {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let bars = s.bars().clone();
        let velocities = [
            self.velocity.is_some(),
            self.scale_velocity.is_some(),
            self.add_velocity.is_some(),
        ]
        .into_iter()
        .filter(|&set| set)
        .count();
        if velocities > 1 {
            return Err(Problem::new(
                "choose only one of velocity, add_velocity or scale_velocity",
            ));
        }
        if velocities == 0 && self.pitch.is_none() && self.start.is_none() && self.length.is_none()
        {
            return Err(Problem::new(
                "give a pitch, start, length or velocity to change",
            ));
        }
        let pitch = self.pitch.map(|p| p.read()).transpose()?;
        let start = self.start.map(|p| p.read(&bars)).transpose()?;
        if let Some(v) = self.velocity {
            check(v.into(), 1., 127., "velocity")?;
        }
        if let Some(v) = self.add_velocity {
            check(v.into(), -126., 126., "add_velocity")?;
        }
        if let Some(v) = self.scale_velocity {
            check(v, 0., 12700., "scale_velocity")?;
        }
        edit(
            s,
            &self.regions,
            self.choose,
            Some("Change Notes"),
            |c, notes| {
                for n in notes {
                    if let Some(k) = pitch {
                        n.key = k;
                    }
                    if let Some(at) = start {
                        if !(c.start..c.end()).contains(&at) {
                            return Err(Problem::new("choose a start inside the region"));
                        }
                        n.start = c.to_source(at);
                    }
                    if let Some(l) = &self.length {
                        n.length = l.read(c.to_timeline(n.start), &bars)?;
                    }
                    if let Some(v) = self.velocity {
                        n.velocity = v;
                    }
                    if let Some(v) = self.add_velocity {
                        n.velocity = (i16::from(n.velocity) + v).clamp(1, 127) as u8;
                    }
                    if let Some(v) = self.scale_velocity {
                        n.velocity =
                            (f64::from(n.velocity) * v / 100.).round().clamp(1., 127.) as u8;
                    }
                }
                Ok(())
            },
        )
    }
}

/// Delete matching notes, keeping the regions and controllers.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Delete {
    regions: Regions,
    choose: Option<Choose>,
}
impl Act for Delete {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        edit(s, &self.regions, self.choose, None, |_, _| Ok(()))
    }
}

/// Transpose notes up or down by a number of semitones. An octave is 12.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Transpose {
    regions: Regions,
    choose: Option<Choose>,
    semitones: i16,
}
impl Act for Transpose {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        edit(
            s,
            &self.regions,
            self.choose,
            Some("Transpose Notes"),
            |_, notes| {
                for n in notes {
                    let k = i32::from(n.key) + i32::from(self.semitones);
                    if !(0..=127).contains(&k) {
                        return Err(Problem::new(
                            "transpose by fewer semitones to stay within keys 0 to 127",
                        ));
                    }
                    n.key = k as u8;
                }
                Ok(())
            },
        )
    }
}

/// Make notes legato. Extend each chord to the next start and the last to the region end.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Legato {
    regions: Regions,
    choose: Option<Choose>,
}
impl Act for Legato {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        edit(s, &self.regions, self.choose, Some("Legato"), |c, notes| {
            let mut end = c.source_end;
            for chord in notes.chunk_by_mut(|a, b| a.start == b.start).rev() {
                let start = chord[0].start;
                for n in chord {
                    n.length = end - start;
                }
                end = start;
            }
            Ok(())
        })
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Rate {
    Half,
    Double,
}
/// Double speed or give notes a half time feel from the region start. Extend the region first if needed.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Speed {
    regions: Regions,
    choose: Option<Choose>,
    speed: Rate,
}
impl Act for Speed {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let scale = |x| match self.speed {
            Rate::Double => x / 2,
            Rate::Half => x * 2,
        };
        edit(
            s,
            &self.regions,
            self.choose,
            Some("Change Speed"),
            |c, notes| {
                for n in notes {
                    n.start = c.source_start + scale(n.start - c.source_start);
                    n.length = scale(n.length).max(1);
                    if n.start >= c.source_end {
                        return Err(Problem::new(
                            "extend the region first so the slower notes fit",
                        ));
                    }
                }
                Ok(())
            },
        )
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
enum Controller {
    Name(String),
    Number(u8),
}
fn lane(
    s: &Stage,
    region: &str,
    cc: Controller,
    a: Position,
    b: Position,
) -> Result<(Clip, ControlKind, std::ops::Range<Ticks>), Problem> {
    let c = s.region(region)?;
    let kind = match cc {
        Controller::Number(n @ 0..=127) => ControlKind::Controller(n),
        Controller::Name(n) if n == "pitch bend" || n == "pitch_bend" => ControlKind::PitchBend,
        Controller::Name(n) if n == "pedal" || n == "sustain pedal" => ControlKind::Controller(64),
        Controller::Name(n) if n == "modulation" => ControlKind::Controller(1),
        _ => {
            return Err(Problem::new(
                "choose pitch bend, pedal, modulation or a controller from 0 to 127",
            ));
        }
    };
    let (a, b) = (a.read(s.bars())?, b.read(s.bars())?);
    if a >= b || a < c.start || b > c.end() {
        return Err(Problem::new("choose an increasing range inside the region"));
    }
    let range = c.to_source(a)..c.to_source(b);
    Ok((c, kind, range))
}
/// Draw pitch bend (-1 to 1), pedal, modulation or a MIDI CC (0 to 1).
/// Steps hold until the next point. Song positions, end excluded.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Write {
    region: String,
    controller: Controller,
    from: Position,
    to: Position,
    points: Vec<(Position, f64)>,
}
impl Act for Write {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let (c, kind, range) = lane(s, &self.region, self.controller, self.from, self.to)?;
        if self.points.is_empty() {
            return Err(Problem::new("give at least one [position, value]"));
        }
        let mut points = Vec::new();
        for (at, v) in self.points {
            points.push((c.to_source(at.read(s.bars())?), v));
        }
        s.editor
            .draw_controls(c.source, kind, range.clone(), &points)?;
        let kept = s
            .project()
            .controls(c.source)
            .iter()
            .filter(|p| p.kind == kind && range.contains(&p.tick))
            .count();
        Ok(json!({"points":kept}))
    }
}

/// Delete events of one MIDI controller in a song range, end excluded.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Erase {
    region: String,
    controller: Controller,
    from: Position,
    to: Position,
}
impl Act for Erase {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let (c, kind, range) = lane(s, &self.region, self.controller, self.from, self.to)?;
        let ids: Vec<_> = s
            .project()
            .controls(c.source)
            .iter()
            .filter(|p| p.kind == kind && range.contains(&p.tick))
            .map(|p| p.id)
            .collect();
        s.editor.delete_controls(c.source, &ids)?;
        Ok(json!({"deleted":ids.len()}))
    }
}
