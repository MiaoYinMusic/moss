//! Regions of notes.

use moss_model::{NewNote, TrackKind};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Act, Action, action};
use crate::Problem;
use crate::names::Thing;
use crate::stage::{Stage, TrackRef};
use crate::words::{Length, Pitch, Position};

const GROUP: &str = "Notes";

pub(super) const ACTIONS: &[Action] = &[action::<AddRegion>(
    "add_region",
    GROUP,
    r#"{"track": "t1", "at": "1", "length": "2 bars", "name": "Chords",
        "notes": [["1", "2 beats", "C3", 90], ["1", "2 beats", "Eb3", 84], ["1.3", "1/8", "G3", 70]]}"#,
)];

/// Add a region with notes to an instrument track.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AddRegion {
    track: TrackRef,
    /// Where it begins.
    at: Position,
    length: Length,
    name: Option<String>,
    /// Each note is [position, length, pitch, velocity]. Positions are those of the song,
    /// not of the region. The velocity is 1 to 127.
    notes: Vec<(Position, Length, Pitch, u8)>,
    /// A name for it in the later actions of this request.
    r#as: Option<String>,
}

impl Act for AddRegion {
    fn act(self, stage: &mut Stage) -> Result<Value, Problem> {
        let track = stage.track(&self.track)?;
        if track.kind != TrackKind::Instrument {
            return Err(Problem::new(format!(
                "“{}” is not an instrument track",
                track.name
            )));
        }
        let bars = stage.bars().clone();
        let at = self.at.read(&bars)?;
        let length = self.length.read(at, &bars)?;
        let name = self.name.as_deref().unwrap_or(&track.name);
        let id = stage.editor.add_midi_clip(track.id, at, length, name)?;
        let clip = stage.project().clip(id).cloned();
        let clip = clip.ok_or_else(|| Problem::new("the region could not be made"))?;
        let mut notes = Vec::with_capacity(self.notes.len());
        for (number, (position, length, pitch, velocity)) in self.notes.iter().enumerate() {
            let in_note =
                |problem: Problem| Problem::new(format!("note {}: {}", number + 1, problem.text));
            let start = position.read(&bars).map_err(in_note)?;
            if !(clip.start..clip.end()).contains(&start) {
                return Err(in_note(Problem::new("it begins outside of the region")));
            }
            notes.push(NewNote {
                start: clip.to_source(start),
                length: length.read(start, &bars).map_err(in_note)?,
                key: pitch.read().map_err(in_note)?,
                velocity: *velocity,
            });
        }
        if !notes.is_empty() {
            stage.editor.add_notes(clip.source, &notes)?;
        }
        let name = stage.made(Thing::Region(id), self.r#as.as_deref())?;
        Ok(json!({ "region": name, "notes": notes.len() }))
    }
}
