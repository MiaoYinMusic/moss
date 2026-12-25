//! Global lanes and the arrangement.
use super::{Act, Action, action};
use crate::{
    Problem,
    action_context::ActionContext,
    musical_input::{Length, Position, check, colour},
    short_ids::Thing,
};
use moss_project_model::{Automated, Bpm, SongSectionId, TimeSignature};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

const GROUP: &str = "Song";
pub(super) const ACTIONS: &[Action] = &[
    action::<Rename>("rename_song", GROUP, r#"{"name":"December"}"#),
    action::<Tempo>("set_tempo", GROUP, r#"{"at":"3","bpm":108}"#),
    action::<Map>(
        "write_tempo",
        GROUP,
        r#"{"changes":[{"at":"1","bpm":100,"bend":0},{"at":"5","bpm":130}]}"#,
    ),
    action::<EditChange>(
        "edit_change",
        GROUP,
        r#"{"kind":"tempo","at":"8","to":"9"}"#,
    ),
    action::<Signature>("set_signature", GROUP, r#"{"at":"3","signature":"6/8"}"#),
    action::<AddMarker>("add_marker", GROUP, r#"{"at":"3","name":"Solo"}"#),
    action::<Marker>(
        "set_marker",
        GROUP,
        r#"{"marker":"m1","name":"Break","at":"2"}"#,
    ),
    action::<DeleteMarker>("delete_marker", GROUP, r#"{"marker":"m1"}"#),
    action::<AddSection>(
        "add_section",
        GROUP,
        r#"{"name":"Outro","length":"4 bars"}"#,
    ),
    action::<Section>(
        "set_section",
        GROUP,
        r#"{"section":"a1","name":"Chorus","length":"3 bars"}"#,
    ),
    action::<Split>("split_section", GROUP, r#"{"section":"a1","at":"2"}"#),
    action::<Move>(
        "move_sections",
        GROUP,
        r#"{"sections":["a2"],"before":"a1"}"#,
    ),
    action::<Copy>("copy_sections", GROUP, r#"{"sections":["a1"]}"#),
    action::<Clear>("clear_sections", GROUP, r#"{"sections":["a1"]}"#),
    action::<Remove>("remove_sections", GROUP, r#"{"sections":["a1"]}"#),
];

/// Change the title of this song in the project.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Rename {
    name: String,
}
impl Act for Rename {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        s.editor.rename_project(&self.name)?;
        Ok(json!({"name":s.project().name()}))
    }
}

/// Set one tempo point at a song position. Omitting bend keeps the ramp through this point.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Tempo {
    at: Position,
    /// Quarter notes per minute, 20 to 400.
    #[schemars(range(min = 20, max = 400))]
    bpm: f64,
    /// Ramp towards the next point. Zero is linear. Range -1 to 1.
    #[schemars(range(min = -1, max = 1))]
    bend: Option<f64>,
}
impl Act for Tempo {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let at = self.at.read(s.bars())?;
        let bpm = Bpm::new(check(self.bpm, Bpm::MIN, Bpm::MAX, "bpm")?)
            .ok_or_else(|| Problem::new("Give a finite tempo."))?;
        let id = s.editor.add_tempo_point(at, Some(bpm))?;
        if let Some(bend) = self.bend {
            let bend = Some(check(bend, -1., 1., "bend")?);
            if let Some(id) = id {
                s.editor.bend_points(Automated::Tempo, &[id], bend)?;
            } else {
                s.editor.bend_tempo_start(bend)?;
            }
        }
        Ok(
            json!({"tempos":1,"at":self.at.0,"bpm":self.bpm,"bend":s.project().tempo_point_at(at).bend}),
        )
    }
}
/// Write a tempo map with ramps. Replace existing points between the first and last changes inclusive.
/// Playback steps through a ramp every sixteenth note from its start. At a sixteenth or less it jumps at the end.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Map {
    #[schemars(length(min = 1))]
    changes: Vec<Tempo>,
}
impl Act for Map {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let mut changes = vec![];
        if self.changes.is_empty() {
            return Err(Problem::new("give at least one tempo change"));
        }
        for change in self.changes {
            let tick = change.at.read(s.bars())?;
            if changes.last().is_some_and(|&(t, _, _)| t >= tick) {
                return Err(Problem::new("write tempo changes in increasing order"));
            }
            let value = check(change.bpm, Bpm::MIN, Bpm::MAX, "bpm")?;
            let bpm = Bpm::new(value).ok_or_else(|| Problem::new("give a finite tempo"))?;
            if let Some(bend) = change.bend {
                check(bend, -1., 1., "bend")?;
            }
            changes.push((tick, bpm, change.bend));
        }
        s.editor.write_tempo(&changes)?;
        Ok(json!({"tempos":changes.len()}))
    }
}

/// Set a time signature such as 3/4 or 7/8 here. Use "remove" to delete a change.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Signature {
    at: Position,
    signature: String,
}
impl Act for Signature {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let at = self.at.read(s.bars())?;
        let sig = if self.signature == "remove" {
            None
        } else {
            let parse = || {
                let (n, d) = self.signature.split_once('/')?;
                TimeSignature::new(n.parse().ok()?, d.parse().ok()?)
            };
            Some(parse().ok_or_else(|| {
                Problem::new("use 1 to 99 beats over 1, 2, 4, 8, 16 or 32, such as 6/8")
            })?)
        };
        if sig.is_none() && s.bars().signature_at(at).is_none() {
            return Err(Problem::new(format!(
                "No signature change at {}. Read signatures and choose an existing change.",
                self.at.0
            )));
        }
        let bar = s.bars().at(at);
        let length = crate::musical_input::length(at - bar.start, bar.start, s.bars());
        s.editor.set_signature(at, sig)?;
        let mut answer = json!({"signature":s.bars().at(at).signature.to_string()});
        if at > bar.start && s.bars().at(at).start == at {
            answer["shortened_bar"] = json!({"bar":bar.index+1,"length":length});
            answer["later_bars_renumbered"] = json!(true);
        }
        Ok(answer)
    }
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Lane {
    Tempo,
    Signature,
    Key,
}

/// Move or delete one tempo, time signature or key signature change. Give to or delete:true.
/// For a signature, to is the bar number that it has after the move.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct EditChange {
    kind: Lane,
    at: Position,
    to: Option<Position>,
    #[serde(default)]
    delete: bool,
}
impl Act for EditChange {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let from = self.at.read(s.bars())?;
        // As in the window, a signature moves over the bar lines that are there
        // without it.
        let mut bars = s.bars().clone();
        if from > 0 && matches!(self.kind, Lane::Signature) {
            bars.set(from, None);
        }
        let to = self.to.map(|p| p.read(&bars)).transpose()?;
        let kind = match self.kind {
            Lane::Tempo => "tempo",
            Lane::Signature => "signature",
            Lane::Key => "key",
        };
        let problem = |why: &str| Problem::new(format!("{kind} at {}: {why}", self.at.0));
        if self.delete == to.is_some() {
            return Err(problem("Give to or delete:true."));
        }
        if from == 0 || to == Some(0) {
            return Err(problem(
                "Change the starting value in place. Choose a later position to move or delete a change.",
            ));
        }
        let exists = |at| match self.kind {
            Lane::Signature => s.bars().signature_at(at).is_some(),
            Lane::Key => s.project().keys().starting_at(at).is_some(),
            Lane::Tempo => s.project().tempo_point_at(at).tick == at,
        };
        if !exists(from) {
            return Err(problem(
                "No change here. Read the lane and choose an existing change.",
            ));
        }
        if to.is_some_and(|t| t != from && exists(t)) {
            return Err(problem(
                "The destination has a change. Choose a free position.",
            ));
        }
        match self.kind {
            Lane::Signature => {
                if let Some(t) = to {
                    s.editor.move_signature(from, t)?;
                } else {
                    s.editor.set_signature(from, None)?;
                }
            }
            Lane::Key => match to {
                Some(t) => s.editor.move_key(from, t)?,
                None => s.editor.set_key(from, None, false)?,
            },
            Lane::Tempo => {
                let tempo = s.project().tempo_point_at(from);
                let id = tempo
                    .id
                    .ok_or_else(|| problem("Read tempo and choose a later change."))?;
                if let Some(tick) = to {
                    let lane = Automated::Tempo;
                    let point = moss_project_model::Point {
                        id,
                        tick,
                        value: tempo.bpm.get(),
                        bend: Default::default(),
                    };
                    if !s.editor.passed_points(lane, &[point]).is_empty() {
                        return Err(problem(
                            "Dragging this far would erase another tempo. Choose a nearer position.",
                        ));
                    }
                    s.editor.move_points(lane, &[point])?;
                } else {
                    s.editor.delete_points(Automated::Tempo, &[id])?;
                }
            }
        }
        Ok(
            json!({"kind":kind,"from":self.at.0,"to":to.map(|t|crate::musical_input::position(t,s.bars())),"deleted":self.delete}),
        )
    }
}

/// Mark a place in the song with a name.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AddMarker {
    at: Position,
    name: String,
    r#as: Option<String>,
}
impl Act for AddMarker {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let at = self.at.read(s.bars())?;
        let id = s.editor.add_marker(at, &self.name)?;
        Ok(json!({"marker":s.made(Thing::Marker(id),self.r#as.as_deref())?}))
    }
}
fn marker(s: &ActionContext, name: &str) -> Result<moss_project_model::Marker, Problem> {
    let found = s.find(name)?;
    let mut matches = s.project().markers().iter().filter(|m| match found {
        Some(Thing::Marker(id)) => m.id == id,
        Some(_) => false,
        None => m.name.eq_ignore_ascii_case(name.trim()),
    });
    if let Some(m) = matches.next()
        && matches.next().is_none()
    {
        return Ok(m.clone());
    }
    Err(Problem::new(format!(
        "Cannot identify one marker “{name}”. Read markers and choose an id such as m1."
    )))
}
/// Move, rename or colour a marker without moving the music.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Marker {
    marker: String,
    at: Option<Position>,
    name: Option<String>,
    /// #RRGGBB, red, orange, yellow, green, blue, purple, pink or default.
    colour: Option<String>,
}
impl Act for Marker {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let m = marker(s, &self.marker)?;
        if let Some(p) = self.at {
            let by = p.read(s.bars())? - m.tick;
            s.editor.move_markers(&[m.id], by)?;
        }
        if let Some(n) = self.name {
            s.editor.rename_marker(m.id, &n)?;
        }
        if let Some(c) = self.colour {
            s.editor.colour_markers(&[m.id], colour(&c)?)?;
        }
        Ok(json!({"marker":s.name_of(Thing::Marker(m.id))}))
    }
}
/// Delete a marker from the song ruler.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DeleteMarker {
    marker: String,
}
impl Act for DeleteMarker {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let m = marker(s, &self.marker)?;
        s.editor.delete_markers(&[m.id])?;
        Ok(json!({"deleted":s.name_of(Thing::Marker(m.id))}))
    }
}

fn section(s: &ActionContext, name: &str) -> Result<SongSectionId, Problem> {
    if let Some(thing) = s.find(name)? {
        return match thing {
            Thing::Section(id) => Ok(id),
            _ => Err(Problem::new(format!(
                "{name} is not a section. Read sections and choose a section id."
            ))),
        };
    }
    let matches: Vec<_> = s
        .project()
        .song_sections()
        .iter()
        .filter(|p| p.name.eq_ignore_ascii_case(name.trim()))
        .collect();
    match matches.as_slice() {
        [one] => Ok(one.id),
        _ => Err(Problem::new(
            "read sections and use a single short name such as a1",
        )),
    }
}
fn sections(s: &ActionContext, names: &[String]) -> Result<Vec<SongSectionId>, Problem> {
    if names.is_empty() {
        return Err(Problem::new("choose at least one section"));
    }
    names.iter().map(|n| section(s, n)).collect()
}
/// Append a section such as a verse or chorus after the last section.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AddSection {
    name: String,
    length: Length,
    r#as: Option<String>,
}
impl Act for AddSection {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let start = s
            .project()
            .song_sections()
            .last()
            .map_or(0, |p| p.start + p.length);
        let length = self.length.read(start, s.project())?;
        let id = s.editor.add_song_section(&self.name, length)?;
        Ok(json!({"section":s.made(Thing::Section(id),self.r#as.as_deref())?}))
    }
}
/// Rename, resize or colour a section. The shared border moves without moving the music.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Section {
    section: String,
    name: Option<String>,
    length: Option<Length>,
    /// #RRGGBB, red, orange, yellow, green, blue, purple, pink or default.
    colour: Option<String>,
}
impl Act for Section {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let id = section(s, &self.section)?;
        if let Some(n) = self.name {
            s.editor.rename_song_section(id, &n)?;
        }
        if let Some(l) = self.length {
            let start = s
                .project()
                .song_sections()
                .iter()
                .find(|p| p.id == id)
                .map_or(0, |p| p.start);
            let length = l.read(start, s.project())?;
            s.editor.resize_song_section(id, length)?;
        }
        if let Some(c) = self.colour {
            s.editor.colour_song_sections(&[id], colour(&c)?)?;
        }
        Ok(json!({"section":s.name_of(Thing::Section(id))}))
    }
}
/// Split the section frame at a song position. Return the new right section.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Split {
    section: String,
    at: Position,
    r#as: Option<String>,
}
impl Act for Split {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let id = section(s, &self.section)?;
        let at = self.at.read(s.bars())?;
        let right = s.editor.split_song_section(id, at)?;
        Ok(json!({"section":s.made(Thing::Section(right),self.r#as.as_deref())?}))
    }
}
/// Move sections such as a bridge before another section or to the end with all music and global lanes.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Move {
    #[schemars(length(min = 1))]
    sections: Vec<String>,
    before: Option<String>,
}
impl Act for Move {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let ids = sections(s, &self.sections)?;
        let before = self.before.map(|n| section(s, &n)).transpose()?;
        s.editor.move_song_sections(&ids, before)?;
        Ok(json!({"moved":ids.len()}))
    }
}
/// Copy sections with their music and global lanes before another section or at the end.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Copy {
    #[schemars(length(min = 1))]
    sections: Vec<String>,
    before: Option<String>,
}
impl Act for Copy {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let ids = sections(s, &self.sections)?;
        let before = self.before.map(|n| section(s, &n)).transpose()?;
        let copies = s.editor.copy_song_sections(&ids, before)?;
        Ok(
            json!({"sections":copies.into_iter().map(|id|s.name_of(Thing::Section(id))).collect::<Vec<_>>()}),
        )
    }
}
/// Empty sections of regions. Keep their space and global lanes.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Clear {
    #[schemars(length(min = 1))]
    sections: Vec<String>,
}
impl Act for Clear {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let ids = sections(s, &self.sections)?;
        s.editor.clear_song_sections(&ids)?;
        Ok(json!({"cleared":ids.len()}))
    }
}
/// Remove sections including their music and close the gap.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Remove {
    #[schemars(length(min = 1))]
    sections: Vec<String>,
}
impl Act for Remove {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let mut ids = sections(s, &self.sections)?;
        ids.sort_unstable();
        ids.dedup();
        s.editor.remove_song_sections(&ids)?;
        Ok(json!({"removed":ids.len()}))
    }
}
