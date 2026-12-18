//! Link channel strips without using the window's selection or local switches.
use super::{Act, Action, action};
use crate::{
    Problem,
    action_context::{ActionContext, TrackRef},
    musical_input::colour,
    short_ids::{ShortIds, Thing},
};
use moss_project_model::{Field, ObjectId, Project, TrackId};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const GROUP: &str = "Groups";
pub(super) const ACTIONS: &[Action] = &[
    action::<Add>(
        "add_group",
        GROUP,
        r##"{"name":"Band","tracks":["t1","t2"],"colour":"#377FBB","settings":{"pan":true}}"##,
    ),
    action::<Set>(
        "set_group",
        GROUP,
        r#"{"group":"g1","name":"Rhythm","tracks":["t1"],"settings":{"mute":false}}"#,
    ),
    action::<Remove>("remove_group", GROUP, r#"{"group":"g1"}"#),
];

const LINKS: [(&str, Field); 17] = [
    ("volume", Field::GROUP_VOLUME),
    ("mute", Field::GROUP_MUTE),
    ("pan", Field::GROUP_PAN),
    ("colour", Field::GROUP_COLOUR),
    ("region_selection", Field::GROUP_REGION_SELECTION),
    ("quantize_locked", Field::GROUP_QUANTIZE_LOCKED),
    ("solo", Field::GROUP_SOLO),
    ("record_enable", Field::GROUP_RECORD_ENABLE),
    ("automation_mode", Field::GROUP_AUTOMATION_MODE),
    ("send_1", Field::GROUP_SENDS[0]),
    ("send_2", Field::GROUP_SENDS[1]),
    ("send_3", Field::GROUP_SENDS[2]),
    ("send_4", Field::GROUP_SENDS[3]),
    ("send_5", Field::GROUP_SENDS[4]),
    ("send_6", Field::GROUP_SENDS[5]),
    ("send_7", Field::GROUP_SENDS[6]),
    ("send_8", Field::GROUP_SENDS[7]),
];

pub(crate) fn describe(p: &Project, names: &mut ShortIds, id: ObjectId) -> Value {
    let Some(g) = p.group(id) else {
        return Value::Null;
    };
    let settings = LINKS
        .map(|(name, field)| (name, g.links(field)))
        .into_iter()
        .collect::<BTreeMap<_, _>>();
    let tracks = p
        .group_members(id)
        .map(|t| names.of(Thing::Track(t)))
        .collect::<Vec<_>>();
    json!({"group":names.of(Thing::Group(id)),"name":g.name,"colour":format!("#{:06X}",g.colour),"tracks":tracks,"settings":settings})
}

/// Create a mixer group. Volume, mute and region selection are linked by default.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Add {
    name: String,
    tracks: Option<Vec<TrackRef>>,
    /// #RRGGBB. Defaults to blue.
    colour: Option<String>,
    /// Switches by name. Use volume, mute, pan, send_1 through send_8, colour, region_selection, quantize_locked, solo, record_enable, automation_mode.
    #[serde(default)]
    settings: BTreeMap<String, bool>,
    r#as: Option<String>,
}
/// Rename, colour, replace members or change individual switches of a mixer group.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Set {
    /// Short ID from read groups.
    group: String,
    name: Option<String>,
    /// #RRGGBB.
    colour: Option<String>,
    /// Complete new membership. An empty list clears it.
    tracks: Option<Vec<TrackRef>>,
    /// Switches by name. Use volume, mute, pan, send_1 through send_8, colour, region_selection, quantize_locked, solo, record_enable, automation_mode.
    #[serde(default)]
    settings: BTreeMap<String, bool>,
}
/// Delete a mixer group while keeping its strips and their settings.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Remove {
    group: String,
}

fn group(s: &ActionContext, name: &str) -> Result<ObjectId, Problem> {
    match s.find(name)? {
        Some(Thing::Group(id)) => Ok(id),
        _ => Err(Problem::new("Read groups and choose a group such as g1.")),
    }
}
fn rgb(value: &str) -> Result<u32, Problem> {
    colour(value)?.ok_or_else(|| Problem::new("Choose a group colour as #RRGGBB."))
}
fn settings(
    s: &mut ActionContext,
    id: ObjectId,
    settings: BTreeMap<String, bool>,
) -> Result<(), Problem> {
    for (key, on) in settings {
        let Some((_, field)) = LINKS.iter().find(|(name, _)| *name == key) else {
            return Err(Problem::new(format!(
                "Read groups and choose a setting such as volume or quantize_locked instead of {key}."
            )));
        };
        s.editor.set_group_setting(id, *field, on)?;
    }
    Ok(())
}

impl Act for Add {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let members = match self.tracks {
            Some(v) if !v.is_empty() => s.tracks(&v)?,
            _ => vec![],
        };
        let id = s.editor.add_group(
            &self.name,
            self.colour
                .as_deref()
                .map(rgb)
                .transpose()?
                .unwrap_or(0x377fbb),
            &members,
        )?;
        s.made(Thing::Group(id), self.r#as.as_deref())?;
        settings(s, id, self.settings)?;
        Ok(describe(s.editor.project(), s.names, id))
    }
}
impl Act for Set {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let id = group(s, &self.group)?;
        if self.tracks.is_none()
            && self.name.is_none()
            && self.colour.is_none()
            && self.settings.is_empty()
        {
            return Err(Problem::new("Give tracks, name, colour or settings."));
        }
        if let Some(v) = self.tracks {
            let members = if v.is_empty() { vec![] } else { s.tracks(&v)? };
            let remove = s
                .project()
                .group_members(id)
                .filter(|t| !members.contains(t))
                .collect::<Vec<_>>();
            s.editor.set_group_membership(id, &remove, false)?;
            s.editor.set_group_membership(id, &members, true)?;
        }
        if let Some(n) = self.name {
            s.editor.rename_group(id, &n)?;
        }
        settings(s, id, self.settings)?;
        if let Some(c) = self.colour {
            s.editor.set_group_colour(id, rgb(&c)?)?;
        }
        Ok(describe(s.editor.project(), s.names, id))
    }
}
impl Act for Remove {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let id = group(s, &self.group)?;
        s.editor.delete_group(id)?;
        Ok(json!({"removed":s.name_of(Thing::Group(id))}))
    }
}

pub(crate) fn solo(
    session: &mut moss_project_session::Session,
    tracks: &[TrackId],
    on: bool,
    linked: bool,
    names: &mut ShortIds,
    report: &mut Value,
) {
    let mut targets = std::collections::BTreeSet::new();
    if tracks.is_empty() {
        targets.extend(session.project().strips_in_order().iter().map(|t| t.id));
    } else {
        targets.extend(tracks);
        if linked {
            for &id in tracks {
                targets.extend(session.project().linked_tracks(id, Field::GROUP_SOLO));
            }
        }
    }
    targets.retain(|&id| id != TrackId::OUTPUT && session.track_state(id).soloed != on);
    session.solo_strips(&targets, on);
    let mut state = |id| json!({"track":names.of(Thing::Track(id)),"soloed":on});
    if tracks.is_empty() {
        report["tracks"] = targets.into_iter().map(state).collect();
        report["moved_with"] = json!([]);
    } else {
        report["tracks"] = tracks
            .iter()
            .copied()
            .filter(|id| targets.remove(id))
            .map(&mut state)
            .collect();
        report["moved_with"] = targets.into_iter().map(state).collect();
    }
}
