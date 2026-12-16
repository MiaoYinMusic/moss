//! Take folders share their choices with copies of the folder.
use super::{Act, Action, action};
use crate::{
    Problem,
    names::{List, Row, Thing},
    stage::{Regions, Stage, TrackRef},
};
use moss_model::{Choice, Clip, ClipTarget, TrackKind};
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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
                s.leave_out(&chosen, c, e.to_string())?;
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
        if let Some(c) = s.editor.project().clip(folder)
            && let Some(f) = s.editor.project().takes_of(c)
        {
            s.names.show(
                s.editor,
                c,
                List::Take,
                true,
                f.takes
                    .iter()
                    .enumerate()
                    .map(|(i, t)| (i + 1, Row::Id(t.id.into()))),
            );
        }
        Ok(json!({"region":region,"packed":names,"takes":ids.len()}))
    }
}

/// Unpack take folders, leaving the alternatives muted on the same track or on new tracks.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Unpack {
    regions: Regions,
    #[serde(default)]
    new_tracks: bool,
}
impl Act for Unpack {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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

pub(super) fn choice(
    s: &mut Stage,
    c: &Clip,
    take: Option<usize>,
    comp: Option<usize>,
) -> Result<Choice, Problem> {
    let id = s.name_of(Thing::Region(c.id));
    let f = s.project().takes_of(c).ok_or_else(|| {
        Problem::new(format!(
            "{id}: choose a take folder or use pack_takes first."
        ))
    })?;
    match (take, comp) {
        (Some(n), None) => {
            let rows: Vec<_> = f.takes.iter().map(|t| Row::Id(t.id.into())).collect();
            let i = s
                .names
                .resolve_numbers(s.editor, c, List::Take, [n], &rows)?[0];
            let value = Choice::Take(f.takes[i].id);
            s.names.show_choice(s.editor, c, List::Take);
            Some(value)
        }
        (None, Some(n)) => {
            let rows: Vec<_> = f.comps.iter().map(|t| Row::Id(t.id.into())).collect();
            let i = s
                .names
                .resolve_numbers(s.editor, c, List::Comp, [n], &rows)?[0];
            let value = Choice::Comp(f.comps[i].id);
            s.names.show_choice(s.editor, c, List::Comp);
            Some(value)
        }
        _ => None,
    }
    .ok_or_else(|| {
        Problem::new(format!(
            "{id}: read takes and choose one take or comp number from 1."
        ))
    })
}

/// Rename or delete a take or comp in every copy of this folder. Read takes again after deletion.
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let c = s.region(&self.region)?;
        let id = s.name_of(Thing::Region(c.id));
        let target = choice(s, &c, self.take, self.comp)?;
        let edit = match (&self.name, self.delete) {
            (Some(name), false) => s.editor.rename_take(target, name),
            (None, true) => s.editor.delete_take(target),
            _ => return Err(Problem::new(format!("{id}: give name or delete:true."))),
        };
        edit.map_err(|e| {
            let mut problem = Problem::new(format!("{id}: {e}"));
            if let moss_model::EditError::Locked { owner_name, .. } = e {
                problem.owner = Some(owner_name);
            }
            problem
        })?;
        let name = if self.delete {
            None
        } else {
            s.project().takes_of(&c).map(|f| f.name_of(target))
        };
        Ok(json!({"region":id,"take":self.take,"comp":self.comp,"deleted":self.delete,"name":name}))
    }
}
