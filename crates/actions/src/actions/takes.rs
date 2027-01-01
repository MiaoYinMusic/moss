//! Take folders share their choices with copies of the folder.
use super::{Act, Action, action};
use crate::{
    ActionRunner, Problem,
    action_context::{ActionContext, Regions, TrackRef},
    list_numbers::List,
    short_ids::Thing,
};
use moss_project_model::{Agent, Choice, Clip, ClipId, ClipTarget, TakeId, TrackKind};
use moss_project_session::Session;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

const GROUP: &str = "Regions";
pub(super) const ACTIONS: &[Action] = &[
    action::<Pack>("pack_takes", GROUP, r#"{"regions":["r3","r6"]}"#),
    action::<Unpack>(
        "unpack_takes",
        GROUP,
        r#"{"regions":"r4","new_tracks":true}"#,
    ),
    action::<Edit>(
        "edit_take",
        GROUP,
        r#"{"region":"r4","take":1,"name":"Soft"}"#,
    ),
];

/// Pack recordings on one track into a take folder. Give track to gather parallel recordings there first.
/// Take 1 is the region made or imported first. The answer lists packed by take number.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Pack {
    regions: Regions,
    track: Option<TrackRef>,
    r#as: Option<String>,
}

impl Act for Pack {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let chosen = s.regions(&self.regions)?;
        let track = self.track.map(|t| s.track(&t)).transpose()?;
        let mut ids = Vec::new();
        let mut targets = Vec::new();
        if let Some(t) = &track
            && t.kind != TrackKind::Audio
        {
            let id = s.name_of(Thing::Track(t.id));
            return Err(Problem::new(format!(
                "{id}: choose an audio track to gather takes."
            )));
        }
        let mut base = None;
        for c in &chosen.clips {
            if let Err(e) = c.check_take_settings(base.unwrap_or(c)) {
                let why = match base {
                    Some(other) => format!(
                        "{e}. The first recording is {}.",
                        s.name_of(Thing::Region(other.id))
                    ),
                    None => e.to_string(),
                };
                s.leave_out(&chosen, c, why)?;
                continue;
            }
            let first = base.get_or_insert(c);
            let dest = track.as_ref().map_or(first.track, |t| t.id);
            if track.is_none() && c.track != dest {
                s.leave_out(
                    &chosen,
                    c,
                    "Give track to gather recordings from several tracks.".into(),
                )?;
                continue;
            }
            if c.track != dest {
                targets.push(ClipTarget {
                    clip: c.id,
                    track: dest,
                    start: c.start,
                });
            }
            ids.push(c.id);
        }
        s.editor.sort_as_takes(&mut ids);
        let names = s.region_names(&ids);
        if ids.len() < 2 {
            if !chosen.is_named {
                for c in &chosen.clips {
                    if ids.contains(&c.id) {
                        s.leave_out(
                            &chosen,
                            c,
                            "Choose at least two compatible recordings.".into(),
                        )?;
                    }
                }
                return Ok(json!({"regions":[]}));
            }
            return Err(Problem::new(format!(
                "{}: choose at least two recordings.",
                names.join(", ")
            )));
        }
        let folder = s
            .editor
            .group("Pack Take Folder", |e| {
                if !targets.is_empty() {
                    e.move_clips(&targets)?;
                }
                e.pack_takes(&ids)
            })
            .map_err(|e| Problem::new(format!("{}: {e}", names.join(", "))))?;
        let region = s.made(Thing::Region(folder), self.r#as.as_deref())?;
        let all: Vec<_> = (0..ids.len()).collect();
        s.tell(folder, List::Take, &all)?;
        Ok(json!({"region":region,"packed":names,"takes":ids.len()}))
    }
}

/// Unpack take folders, leaving the other takes muted on the same track or, for audio, on new tracks.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Unpack {
    regions: Regions,
    #[serde(default)]
    new_tracks: bool,
}
impl Act for Unpack {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let mut tracks = Vec::new();
        let mut answer = super::regions::each(s, &self.regions, |s, c| {
            if c.chosen.is_none() {
                return Err(Problem::new(
                    "Choose a take folder or use pack_takes first.",
                ));
            }
            let ids = s.editor.unpack_takes(c.id, self.new_tracks)?;
            tracks.extend(
                ids.iter()
                    .filter_map(|id| s.project().clip(*id).map(|c| c.track)),
            );
            Ok(ids)
        })?;
        answer["tracks"] = json!(s.track_names(&tracks));
        Ok(answer)
    }
}

impl ActionRunner {
    /// Resolve a take as in edit_take, without making an edit or a history step.
    pub fn resolve_take(
        &self,
        session: &mut Session,
        region: &str,
        number: usize,
    ) -> Result<(ClipId, TakeId), Problem> {
        self.check_alternative(session, self.alternative())?;
        let by = Agent {
            name: self.agent.clone(),
            task: 0,
        };
        let mut names = self.shared.names.borrow_mut();
        names.name_conflicts(session.project());
        let presets = session.instrument_presets();
        session.edit_with_analysis(|editor, hits, pitches, frames| {
            // Messages call the person by name, not "You".
            editor.set_agent(Some(by));
            let mut s = ActionContext {
                editor,
                hits,
                pitches,
                frames,
                names: &mut names,
                known: &self.numbers,
                sent_with: None,
                numbers: &mut Default::default(),
                catalog: &Default::default(),
                presets: &presets,
                work: &mut None,
                pointing: &Default::default(),
                request_pitch: &mut None,
                request_overview: &mut None,
                lost_files: &Default::default(),
                aliases: &Default::default(),
                new: &mut Default::default(),
                ambiguous: &mut Vec::new(),
                left_out: Vec::new(),
            };
            let chosen = s
                .region(region)
                .and_then(|clip| Ok((clip.id, choice(&mut s, &clip, Some(number), None)?)));
            editor.set_agent(None);
            let (clip, Choice::Take(take)) = chosen? else {
                unreachable!("only a take number was given")
            };
            Ok((clip, take))
        })
    }
}

pub(super) fn choice(
    s: &mut ActionContext,
    c: &Clip,
    take: Option<usize>,
    comp: Option<usize>,
) -> Result<Choice, Problem> {
    let id = s.name_of(Thing::Region(c.id));
    if c.chosen.is_none() {
        return Err(Problem::new(format!(
            "{id}: choose a take folder or use pack_takes first."
        )));
    }
    let (list, n) = match (take, comp) {
        (Some(n), None) => (List::Take, n),
        (None, Some(n)) => (List::Comp, n),
        _ => {
            return Err(Problem::new(format!(
                "{id}: read takes and choose one take or comp number from 1."
            )));
        }
    };
    let place = s.numbered(c, list, [n])?;
    let chosen = (place.first().zip(s.project().takes_of(c))).and_then(|(&i, f)| match list {
        List::Comp => f.comps.get(i).map(|comp| Choice::Comp(comp.id)),
        _ => f.takes.get(i).map(|take| Choice::Take(take.id)),
    });
    chosen.ok_or_else(|| Problem::new(format!("{id}: read takes again.")))
}

/// Rename or delete a take or comp in every copy of this folder.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Edit {
    region: String,
    #[schemars(range(min = 1))]
    take: Option<usize>,
    #[schemars(range(min = 1))]
    comp: Option<usize>,
    /// Empty restores the default name.
    name: Option<String>,
    #[serde(default)]
    delete: bool,
}
impl Act for Edit {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let c = s.region(&self.region)?;
        let id = s.name_of(Thing::Region(c.id));
        let target = choice(s, &c, self.take, self.comp)?;
        let mut changed = Vec::new();
        if self.delete
            && let Choice::Take(take) = target
            && let Some(folder) = s.project().takes_of(&c)
        {
            for (i, comp) in folder.comps.iter().enumerate() {
                if comp.parts.iter().any(|part| part.take == take) {
                    changed.push(i);
                }
            }
        }
        let before = super::regions::Played::new(s);
        let edit = match (&self.name, self.delete) {
            (Some(name), false) => s.editor.rename_take(target, name),
            (None, true) => s.editor.delete_take(target),
            _ => return Err(Problem::new(format!("{id}: give name or delete:true."))),
        };
        edit.map_err(|e| {
            let mut problem = Problem::new(format!("{id}: {e}"));
            if let moss_project_model::EditError::Locked { owner_name, .. } = e {
                problem.owner = Some(owner_name);
            }
            problem
        })?;
        let name = if self.delete {
            None
        } else {
            s.project().takes_of(&c).map(|f| f.name_of(target))
        };
        let mut answer = json!({"region":id,"take":self.take,"comp":self.comp,"deleted":self.delete,"name":name});
        if !changed.is_empty() {
            answer["changed_comps"] = json!(s.tell(c.id, List::Comp, &changed)?);
        }
        let moved = before.moved_with(s, &c);
        if !moved.is_empty() {
            answer["moved_with"] = json!(moved);
        }
        Ok(answer)
    }
}
