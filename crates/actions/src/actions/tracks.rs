//! Tracks and their strips in the mixer.

use crate::musical_input::{check, colour};
use moss_project_model::{Automated, Field, FlexMode, SendId, TrackId};
use moss_project_model::{ClipTarget, MAX_VOLUME_DB, MIN_VOLUME_DB, Tap, TrackKind};
use moss_project_session::{Instrument, Session};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

use super::{Act, Action, action, wave_synth::with_instruments};
use crate::Problem;
use crate::action_context::{ActionContext, TrackRef};
use crate::short_ids::Thing;

const GROUP: &str = "Tracks and mixer";

pub(super) const ACTIONS: &[Action] = &[
    action::<AddTrack>(
        "add_track",
        GROUP,
        r#"{"kind": "instrument", "name": "Pad", "as": "pad"}"#,
    ),
    action::<SetStrip>(
        "set_strip",
        GROUP,
        r##"{"track":"t1","volume_db":-6,"colour":"#3A7BD5"}"##,
    ),
    action::<SetOutput>("set_output", GROUP, r#"{"tracks":["Bass"],"to":"Room"}"#),
    action::<Solo>("solo_tracks", GROUP, r#"{"tracks":["Clicks"],"on":true}"#),
    action::<Arm>("arm_tracks", GROUP, r#"{"tracks":["Bass"],"on":true}"#),
    action::<Inputs>(
        "set_track_inputs",
        GROUP,
        r#"{"tracks":["Clicks"],"first":1}"#,
    ),
    action::<Monitor>(
        "monitor_tracks",
        GROUP,
        r#"{"tracks":["Clicks"],"on":true}"#,
    ),
    action::<Freeze>("freeze_track", GROUP, r#"{"track":"Clicks"}"#),
    action::<Unfreeze>("unfreeze_track", GROUP, r#"{"track":"Clicks"}"#),
    action::<Output>("add_output_bus", GROUP, r#"{"track":"Organ","all":true}"#),
    action::<RemoveOutput>("remove_output_bus", GROUP, r#"{"track":"Organ"}"#),
    action::<DeleteTrack>("delete_track", GROUP, r#"{"track":"t1"}"#),
    action::<DuplicateTrack>("duplicate_track", GROUP, r#"{"track":"t1","content":true}"#),
    action::<CreateStack>(
        "create_track_stack",
        GROUP,
        r#"{"tracks":["t1"],"kind":"folder","name":"Keys"}"#,
    ),
    action::<FlattenStack>("flatten_track_stack", GROUP, r#"{"track":"Layers"}"#),
    action::<ConvertStack>("convert_folder_stack", GROUP, r#"{"track":"Layers"}"#),
    action::<MoveTracks>("move_tracks", GROUP, r#"{"tracks":["t1"]}"#),
    action::<Group>(
        "group_into_bus",
        GROUP,
        r#"{"tracks":["t1"],"name":"Keys"}"#,
    ),
    action::<AddSend>(
        "add_send",
        GROUP,
        r#"{"track":"t1","to":"Room","level_db":-12}"#,
    ),
    action::<SetSend>(
        "set_send",
        GROUP,
        r#"{"send":"b1","level_db":-8,"tap":"pre_fader"}"#,
    ),
    action::<RemoveSend>("remove_send", GROUP, r#"{"send":"b1"}"#),
];

/// Add a track below all others, or a bus at the right of the mixer.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AddTrack {
    kind: Kind,
    /// On instrument tracks, Synth, Drums or Sampler. Omit for an empty track. Returns slot.
    instrument: Option<String>,
    /// Optional alias for the instrument slot in later actions.
    slot_as: Option<String>,
    /// Name from read presets, including ones the person saved.
    preset: Option<String>,
    /// Initial knob values in the units shown by read knobs.
    knobs: Option<super::effects::Knobs>,
    name: String,
    /// A name for it in the later actions of this request.
    r#as: Option<String>,
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Kind {
    /// For notes. Add an instrument to it before it can be heard.
    Instrument,
    /// For recordings and audio files.
    Audio,
    /// Other tracks and sends go into it.
    Bus,
}

/// Rename, colour, route the output or set the volume, pan or mute of a track, a bus or "Stereo Out". What is left out stays.
/// A fader that has automation follows its curve instead.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetStrip {
    /// Give one track or a list of tracks.
    track: Option<TrackRef>,
    #[schemars(length(min = 1))]
    tracks: Option<Vec<TrackRef>>,
    /// In decibels, from -96 (silent) to 6.
    #[schemars(range(min = -96, max = 6))]
    volume_db: Option<f64>,
    /// Add dB to each named fader instead of setting volume_db.
    volume_by_db: Option<f64>,
    /// From -100 (left) to 100 (right).
    #[schemars(range(min = -100, max = 100))]
    pan: Option<f64>,
    /// Add pan points to each strip instead of setting pan.
    pan_by: Option<f64>,
    mute: Option<bool>,
    name: Option<String>,
    /// #RRGGBB or auto.
    colour: Option<String>,
    /// Bus, Stereo Out or No Output (sends and side chains still work).
    output: Option<TrackRef>,
    /// Audio only. Use pitch, slicing, polyphonic or off. Slicing and polyphonic
    /// suspend Reverse. plays_forward names the affected regions.
    flex: Option<String>,
    /// Include group members according to read groups. Defaults to true.
    take_along: Option<bool>,
    /// Set true to move only this strip.
    #[serde(default)]
    alone: bool,
    /// Show a bus or Stereo Out in the tracks area.
    shown: Option<bool>,
    /// Enable or disable automation on the named strips. Collaborators share this setting.
    automation: Option<bool>,
}

impl Act for AddTrack {
    fn act(self, stage: &mut ActionContext) -> Result<Value, Problem> {
        let kind = match self.kind {
            Kind::Instrument => TrackKind::Instrument,
            Kind::Audio => TrackKind::Audio,
            Kind::Bus => TrackKind::Bus,
        };
        let track = stage.editor.add_track(kind, &self.name, None)?;
        let name = stage.made(Thing::Track(track), self.r#as.as_deref())?;
        let mut answer = json!({"track":name});
        if let Some(instrument) = self.instrument {
            let Some(kind) = Instrument::known()
                .iter()
                .find(|i| i.name().eq_ignore_ascii_case(&instrument))
            else {
                return Err(Problem::new(with_instruments(
                    "Choose Synth, Drums or Sampler. For an installed instrument use add_effect.",
                )));
            };
            let device = moss_project_model::Device::Instrument {
                number: kind.number(),
                name: kind.name().into(),
            };
            let slot = stage.editor.add_slot(track, device, None, None)?;
            super::effects::apply(
                stage,
                slot,
                self.preset.as_deref(),
                self.knobs.as_ref(),
                true,
            )?;
            answer["slot"] = json!(stage.made(Thing::Slot(slot), self.slot_as.as_deref())?);
        } else if self.knobs.is_some() || self.slot_as.is_some() || self.preset.is_some() {
            return Err(Problem::new(with_instruments(
                "Give instrument as Synth, Drums or Sampler first.",
            )));
        }
        Ok(answer)
    }
}

impl Act for SetStrip {
    fn act(self, stage: &mut ActionContext) -> Result<Value, Problem> {
        let tracks = stage.targets(self.track, self.tracks)?;
        let linked = link(self.alone, self.take_along)?;
        let mut moved = BTreeSet::new();
        let volume = Change::read(
            self.volume_db,
            self.volume_by_db,
            "volume_db",
            "volume_by_db",
        )?;
        let pan = Change::read(self.pan, self.pan_by, "pan", "pan_by")?;
        if self.flex.is_none()
            && self.name.is_none()
            && self.colour.is_none()
            && self.output.is_none()
            && self.shown.is_none()
            && self.automation.is_none()
            && volume.is_none()
            && pan.is_none()
            && self.mute.is_none()
        {
            return Err(Problem::new(
                "choose a strip setting such as volume_db, pan or mute",
            ));
        }
        let target = self
            .output
            .map(|output| destination(stage, output))
            .transpose()?;
        if let Some(name) = &self.name {
            if name.trim().is_empty() {
                return Err(Problem::new("Give a non-empty track name or omit name."));
            }
            if tracks.contains(&TrackId::OUTPUT) {
                return Err(Problem::new(
                    "Choose tracks other than Stereo Out to rename.",
                ));
            }
            Session::rename_tracks_in(stage.editor, &tracks, name)?;
        }
        if let Some(text) = self.colour {
            let colour = colour(&text)?;
            for id in strips(stage, &tracks, Field::GROUP_COLOUR, linked).into_keys() {
                if stage
                    .project()
                    .track(id)
                    .is_some_and(|t| t.colour != colour)
                {
                    stage.editor.set_track_colour(id, colour)?;
                    moved.insert(id);
                }
            }
        }
        if let Some(target) = target {
            route(stage, &tracks, target)?;
        }
        let mut forwards = Vec::new();
        if let Some(mode) = self.flex {
            let mode = match mode.to_ascii_lowercase().as_str() {
                "pitch" => Some(FlexMode::Pitch),
                "slicing" => Some(FlexMode::Slicing),
                "polyphonic" => Some(FlexMode::Polyphonic),
                "off" => None,
                _ => {
                    return Err(Problem::new(
                        "Choose pitch, slicing, polyphonic or off for Flex.",
                    ));
                }
            };
            if tracks.iter().any(|&id| {
                stage
                    .project()
                    .track(id)
                    .is_none_or(|t| t.kind != TrackKind::Audio)
            }) {
                return Err(Problem::new("Choose audio tracks for Flex."));
            }
            let modes = tracks.iter().map(|&id| (id, mode)).collect::<Vec<_>>();
            let now = |p: &moss_project_model::Project| -> Vec<_> {
                p.strips_in_order().iter().map(|t| (t.id, t.flex)).collect()
            };
            let before = now(stage.project());
            if !FlexMode::allows_reverse(mode) {
                forwards.extend(stage.project().clips().filter(|c| c.reversed).map(|c| c.id));
            }
            (stage.editor).with_groups(linked, &Default::default(), |e| {
                Session::set_flex_modes_in(e, &modes)
            })?;
            let after = now(stage.project());
            let changed = after.iter().zip(&before).filter(|(a, b)| a != b);
            moved.extend(changed.map(|((id, _), _)| id));
        }
        if let Some(shown) = self.shown {
            stage.editor.show_in_tracks(&tracks, shown)?;
        }
        if let Some(on) = self.automation {
            stage.editor.ignore_automation(&tracks, !on)?;
        }
        if let Some(change) = volume {
            if let Change::Set(volume) = change
                && !(MIN_VOLUME_DB..=MAX_VOLUME_DB).contains(&volume)
            {
                return Err(Problem::new(format!(
                    "“volume_db” must be from {MIN_VOLUME_DB} to {MAX_VOLUME_DB}, not {volume}"
                )));
            }
            faders(
                stage,
                &tracks,
                Automated::Volume,
                Field::GROUP_VOLUME,
                change,
                linked,
                &mut moved,
            )?;
        }
        if let Some(change) = pan {
            if let Change::Set(pan) = change
                && !(-100.0..=100.0).contains(&pan)
            {
                return Err(Problem::new(format!(
                    "“pan” must be from -100 to 100, not {pan}"
                )));
            }
            faders(
                stage,
                &tracks,
                Automated::Pan,
                Field::GROUP_PAN,
                match change {
                    Change::Set(v) => Change::Set(v / 100.),
                    Change::By(v) => Change::By(v / 100.),
                },
                linked,
                &mut moved,
            )?;
        }
        if let Some(mute) = self.mute {
            faders(
                stage,
                &tracks,
                Automated::Mute,
                Field::GROUP_MUTE,
                Change::Set(f64::from(mute)),
                linked,
                &mut moved,
            )?;
        }
        moved.retain(|id| !tracks.contains(id));
        let named = stage.track_names(&tracks);
        let others = stage.track_names(&moved.iter().copied().collect::<Vec<_>>());
        let mut result = json!({"track":named[0],"tracks":named,"moved_with":others});
        forwards.retain(|&id| stage.project().clip(id).is_some_and(|c| !c.reversed));
        if !forwards.is_empty() {
            result["plays_forward"] = json!(stage.region_names(&forwards));
        }
        let all: Vec<_> = tracks.iter().chain(&moved).copied().collect();
        let ids = stage.track_names(&all);
        let after: Vec<_> = all
            .iter()
            .map(|&id| {
                stage
                    .project()
                    .track(id)
                    .ok_or_else(|| Problem::new("Choose a current strip."))
            })
            .collect::<Result<_, _>>()?;
        let single = ids.len() == 1;
        if single || volume.is_some() {
            result["volume_db"] = values(&ids, after.iter().map(|t| json!(t.volume_db)));
        }
        if single || pan.is_some() {
            result["pan"] = values(
                &ids,
                after
                    .iter()
                    .map(|t| json!(crate::musical_input::percent(t.pan))),
            );
        }
        if single || self.mute.is_some() {
            result["mute"] = values(&ids, after.iter().map(|t| json!(t.muted)));
        }
        if single || self.name.is_some() {
            result["name"] = json!(after[0].name);
        }
        Ok(result)
    }
}

/// Delete tracks and their regions. Deleting a stack deletes every subtrack too (listed in tracks).
/// Use flatten_track_stack to keep them. Surviving inputs return to their enclosing summing stack
/// or Stereo Out. See outputs for rerouting, lost_sends and lost_side_chains for disconnections.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DeleteTrack {
    /// Give one track or a list of tracks.
    track: Option<TrackRef>,
    #[schemars(length(min = 1))]
    tracks: Option<Vec<TrackRef>>,
}
impl Act for DeleteTrack {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let tracks = s.targets(self.track, self.tracks)?;
        let mut names = s.track_names(&tracks);
        for name in affected(s, &tracks) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let mut affected = names.clone();
        let p = s.project();
        let before: Vec<_> = p
            .strips_in_order()
            .into_iter()
            .map(|t| {
                let sends = p.sends(t.id).to_vec();
                let chains = p
                    .slots(t.id)
                    .iter()
                    .filter_map(|slot| Some((slot.id, slot.side_chain?)))
                    .collect::<Vec<_>>();
                (t.id, t.output, sends, chains)
            })
            .collect();
        s.editor.delete_tracks(&tracks)?;
        let mut outputs = json!({});
        let mut lost_sends = Vec::new();
        let mut lost_side_chains = Vec::new();
        for (id, old, sends, chains) in before {
            let Some(output) = s.project().track(id).map(|t| t.output) else {
                continue;
            };
            let lost = lost_sends.len() + lost_side_chains.len();
            if output != old {
                let to = output.map(|to| s.name_of(Thing::Track(to)));
                outputs[s.name_of(Thing::Track(id))] = json!(to);
            }
            for send in sends {
                if s.project().send(send.id).is_none() {
                    lost_sends.push(json!({"track":s.name_of(Thing::Track(id)),"send":s.name_of(Thing::Send(send.id)),"to":s.name_of(Thing::Track(send.to))}));
                }
            }
            for (slot, from) in chains {
                if s.project()
                    .slot(slot)
                    .and_then(|slot| slot.side_chain)
                    .is_none()
                {
                    lost_side_chains.push(json!({"track":s.name_of(Thing::Track(id)),"slot":s.name_of(Thing::Slot(slot)),"from":s.name_of(Thing::Track(from))}));
                }
            }
            if output != old || lost != lost_sends.len() + lost_side_chains.len() {
                affected.push(s.name_of(Thing::Track(id)));
            }
        }
        Ok(
            json!({"deleted":names[0],"tracks":names,"affected":affected,"outputs":outputs,
            "lost_sends":lost_sends,"lost_side_chains":lost_side_chains}),
        )
    }
}

/// Duplicate a track with its settings, installed plug-ins, sends and automation.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DuplicateTrack {
    /// Give one track or a list of tracks.
    track: Option<TrackRef>,
    #[schemars(length(min = 1))]
    tracks: Option<Vec<TrackRef>>,
    /// Also copy the regions independently.
    #[serde(default)]
    content: bool,
    name: Option<String>,
    /// Alias for the first duplicate.
    r#as: Option<String>,
}
impl Act for DuplicateTrack {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let ids = s.targets(self.track, self.tracks)?;
        let installed = |d: &moss_project_model::Device| {
            !d.needs_update()
                && d.plugin_key().is_none_or(|key| {
                    s.catalog
                        .plugins
                        .iter()
                        .any(|known| known.plugin_key() == Some(key))
                })
        };
        let mut roots = s.project().track_roots(&ids);
        roots.sort_by_key(|id| ids.iter().position(|t| t == id));
        let originals = s.project().with_subtracks(&roots);
        for slot in originals.iter().flat_map(|&t| s.editor.project().slots(t)) {
            if !installed(&slot.device) {
                let reason = if slot.device.needs_update() {
                    "This slot needs a newer Moss."
                } else {
                    concat!(
                        "Plug-in unavailable on this ",
                        moss_project_session::computer!(),
                        "."
                    )
                };
                s.left_out.push(json!({
                    "slot":s.names.of(Thing::Slot(slot.id)), "reason":reason
                }));
            }
        }
        let copies =
            Session::duplicate_tracks_in(s.editor, &ids, |_, slot| installed(&slot.device))?;
        if let Some(name) = self.name {
            Session::rename_tracks_in(s.editor, &copies, &name)?;
        }
        let mut regions = vec![];
        if self.content {
            let project = s.project();
            let targets: Vec<_> = roots
                .iter()
                .zip(&copies)
                .flat_map(|(&old, &new)| {
                    let subtracks = project.with_subtracks(&[new]);
                    project.with_subtracks(&[old]).into_iter().zip(subtracks)
                })
                .flat_map(|(id, track)| {
                    s.project().clips_on(id).map(move |c| ClipTarget {
                        clip: c.id,
                        track,
                        start: c.start,
                    })
                })
                .collect();
            regions = s.editor.copy_clips(&targets, false)?;
        }
        let name = s.made(Thing::Track(copies[0]), self.r#as.as_deref())?;
        Ok(
            json!({"track":name,"tracks":s.track_names(&copies),"affected":affected(s,&copies),"regions":s.region_names(&regions)}),
        )
    }
}

fn affected(s: &mut ActionContext, ids: &[TrackId]) -> Vec<String> {
    s.project()
        .with_subtracks(ids)
        .into_iter()
        .map(|id| s.name_of(Thing::Track(id)))
        .collect()
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Stack {
    Folder,
    Summing,
}

/// Put tracks under a remote folder fader or a routed summing bus.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CreateStack {
    #[schemars(length(min = 1))]
    tracks: Vec<TrackRef>,
    kind: Stack,
    name: Option<String>,
    /// #RRGGBB or auto.
    colour: Option<String>,
    r#as: Option<String>,
}
impl Act for CreateStack {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let ids = s.tracks(&self.tracks)?;
        let kind = match self.kind {
            Stack::Folder => moss_project_model::StackKind::Folder,
            Stack::Summing => moss_project_model::StackKind::Summing,
        };
        let name = self.name.as_deref().unwrap_or_default();
        let id = s.editor.create_track_stack(&ids, kind, name)?;
        if let Some(text) = self.colour {
            s.editor.set_track_colour(id, colour(&text)?)?;
        }
        Ok(
            json!({"track":s.made(Thing::Track(id),self.r#as.as_deref())?,"affected":affected(s,&[id])}),
        )
    }
}

/// Promote the children. Keep a summing bus if it is still needed.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct FlattenStack {
    track: TrackRef,
}
impl Act for FlattenStack {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let id = s.track(&self.track)?.id;
        let affected = affected(s, &[id]);
        s.editor.flatten_track_stack(id)?;
        Ok(json!({"affected":affected,"kept_bus":s.project().track(id).is_some()}))
    }
}

/// Replace a folder by a summing bus. With sends, move the folder fader and mute
/// into the child strips so that their sends keep the same balance.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ConvertStack {
    track: TrackRef,
    r#as: Option<String>,
}
impl Act for ConvertStack {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let id = s.track(&self.track)?.id;
        let bus = s.editor.convert_folder_stack(id)?;
        Ok(
            json!({"track":s.made(Thing::Track(bus),self.r#as.as_deref())?,"deleted":s.name_of(Thing::Track(id)),"affected":affected(s,&[bus])}),
        )
    }
}

fn route(s: &mut ActionContext, tracks: &[TrackId], to: Option<TrackId>) -> Result<(), Problem> {
    if tracks.iter().any(|&id| {
        id == TrackId::OUTPUT
            || s.project()
                .track(id)
                .is_some_and(|t| t.kind == TrackKind::Folder)
            || to.is_some_and(|bus| id == bus || s.project().would_cycle(id, bus))
    }) {
        return Err(Problem::new(
            "Choose tracks with sound other than Stereo Out, and an output without feedback.",
        ));
    }
    Ok(Session::set_track_outputs_in(s.editor, tracks, to)?)
}

fn destination(s: &mut ActionContext, to: TrackRef) -> Result<Option<TrackId>, Problem> {
    if to.0.eq_ignore_ascii_case("No Output") {
        Ok(None)
    } else {
        Ok(Some(s.track(&to)?.id))
    }
}

/// Route the named strips to a bus, Stereo Out or No Output.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetOutput {
    track: Option<TrackRef>,
    #[schemars(length(min = 1))]
    tracks: Option<Vec<TrackRef>>,
    to: TrackRef,
}
impl Act for SetOutput {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let tracks = s.targets(self.track, self.tracks)?;
        let to = destination(s, self.to)?;
        route(s, &tracks, to)?;
        Ok(json!({"tracks":s.track_names(&tracks),"to":to.map(|id|s.name_of(Thing::Track(id)))}))
    }
}

#[doc = concat!(
    "Solo tracks on this ",
    moss_project_session::computer!(),
    " only. Send alone. Omit tracks with on:false to clear all solos."
)]
/// A single-track measure ignores solo. Measuring the mix follows solo.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Solo {
    #[schemars(length(min = 1))]
    tracks: Option<Vec<TrackRef>>,
    on: bool,
    /// Ignore solo links in mix groups.
    #[serde(default)]
    alone: bool,
}
impl Act for Solo {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let tracks = match self.tracks {
            Some(tracks) => s.tracks(&tracks)?,
            None if !self.on => Vec::new(),
            None => {
                return Err(Problem::new(
                    "Choose tracks to solo, or use on:false to clear all solos.",
                ));
            }
        };
        if tracks.contains(&TrackId::OUTPUT) {
            let output = s.name_of(Thing::Track(TrackId::OUTPUT));
            return Err(Problem::new(format!(
                "{output} is the main output. Choose tracks or buses to solo."
            )));
        }
        *s.work = Some(crate::jobs::Work::Local(
            tracks,
            crate::jobs::Local::Solo {
                on: self.on,
                linked: !self.alone,
            },
        ));
        Ok(json!({"local":true}))
    }
}

#[doc = concat!(
    "Arm or disarm tracks on this ",
    moss_project_session::computer!(),
    ". Send alone or at the end of a request. Does not start"
)]
/// recording.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Arm {
    #[schemars(length(min = 1))]
    tracks: Vec<TrackRef>,
    on: bool,
    take_along: Option<bool>,
    #[serde(default)]
    alone: bool,
}

impl Act for Arm {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let tracks = s.tracks(&self.tracks)?;
        for &id in &tracks {
            if s.project().stack_kind(id).is_some() {
                continue;
            }
            if !s.project().track(id).is_some_and(|t| t.kind.has_clips())
                || s.project()
                    .instrument(id)
                    .is_some_and(|i| s.editor.slot_locked_by(i.id).is_some())
            {
                return Err(Problem::new("Choose audio tracks or instruments you own."));
            }
        }
        *s.work = Some(crate::jobs::Work::Local(
            tracks,
            crate::jobs::Local::Arm {
                on: self.on,
                linked: link(self.alone, self.take_along)?,
            },
        ));
        Ok(json!({"local":true}))
    }
}

#[doc = concat!(
    "Let the person hear the inputs of audio tracks on this ",
    moss_project_session::computer!(),
    ", or stop that. Send alone or"
)]
/// at the end of a request.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Monitor {
    #[schemars(length(min = 1))]
    tracks: Vec<TrackRef>,
    on: bool,
}

impl Act for Monitor {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let tracks = audio_tracks(s, &self.tracks)?;
        *s.work = Some(crate::jobs::Work::Local(
            tracks,
            crate::jobs::Local::Monitor(self.on),
        ));
        Ok(json!({"local":true}))
    }
}

/// Let tracks play a file of their sound in front of the fader, so that their plug-ins need
#[doc = concat!(
    "no processor on this ",
    moss_project_session::computer!(),
    ". For a stack, freeze the tracks in it. Fader, pan, mute, solo and"
)]
/// sends stay live. Everything else of a frozen track refuses edits until unfreeze_track.
/// Send alone and poll job.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Freeze {
    track: Option<TrackRef>,
    #[schemars(length(min = 1))]
    tracks: Option<Vec<TrackRef>>,
}

impl Act for Freeze {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let tracks = s.targets(self.track, self.tracks)?;
        *s.work = Some(crate::jobs::Work::Freeze(tracks));
        Ok(json!({"local":true}))
    }
}

#[doc = concat!(
    "Delete the files of frozen tracks on this ",
    moss_project_session::computer!(),
    ", so that they play live and can be edited"
)]
/// again. For a stack, unfreeze the tracks in it. Send alone, before the edits.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Unfreeze {
    track: Option<TrackRef>,
    #[schemars(length(min = 1))]
    tracks: Option<Vec<TrackRef>>,
}

impl Act for Unfreeze {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let tracks = s.targets(self.track, self.tracks)?;
        *s.work = Some(crate::jobs::Work::Unfreeze(tracks));
        Ok(json!({"local":true}))
    }
}

fn audio_tracks(s: &mut ActionContext, tracks: &[TrackRef]) -> Result<Vec<TrackId>, Problem> {
    let tracks = s.tracks(tracks)?;
    let is_audio = |&id| (s.project().track(id)).is_some_and(|t| t.kind == TrackKind::Audio);
    if !tracks.iter().all(is_audio) {
        return Err(Problem::new("Choose only audio tracks for inputs."));
    }
    Ok(tracks)
}

#[doc = concat!(
    "Assign consecutive audio inputs in track order on this ",
    moss_project_session::computer!(),
    ". Send alone or at the end of"
)]
/// a request.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Inputs {
    #[schemars(length(min = 1))]
    tracks: Vec<TrackRef>,
    /// First input channel, counting from 1.
    #[schemars(range(min = 1, max = 65535))]
    first: u16,
    /// Assign consecutive pairs instead of single channels.
    #[serde(default)]
    stereo: bool,
}

impl Act for Inputs {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let tracks = audio_tracks(s, &self.tracks)?;
        let first = self
            .first
            .checked_sub(1)
            .ok_or_else(|| Problem::new("Inputs start at 1."))?;
        *s.work = Some(crate::jobs::Work::Local(
            tracks,
            crate::jobs::Local::Inputs(moss_project_model::InputChannels {
                first,
                stereo: self.stereo,
            }),
        ));
        Ok(json!({"local":true}))
    }
}

/// Reorder tracks in the given order before another track or at the bottom.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MoveTracks {
    /// Parent folder or bus. Null moves to the top level.
    #[serde(default, deserialize_with = "super::nullable")]
    stack: Option<Option<TrackRef>>,
    #[schemars(length(min = 1))]
    tracks: Vec<TrackRef>,
    before: Option<TrackRef>,
}
impl Act for MoveTracks {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let ids = s.tracks(&self.tracks)?;
        let before = self.before.map(|t| s.track(&t)).transpose()?.map(|t| t.id);
        if let Some(parent) = self.stack {
            let parent = parent.map(|t| s.track(&t)).transpose()?.map(|t| t.id);
            s.editor.move_tracks_to(&ids, parent, before)?;
        } else {
            s.editor.move_tracks(&ids, before)?;
        }
        Ok(json!({"tracks":ids.len(),"affected":affected(s,&ids)}))
    }
}

/// Route tracks into a new bus to share effects and a fader.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Group {
    #[schemars(length(min = 1))]
    tracks: Vec<TrackRef>,
    name: String,
    r#as: Option<String>,
}
impl Act for Group {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let ids = s.tracks(&self.tracks)?;
        let bus = s.editor.group_into_bus(&ids, &self.name)?;
        Ok(json!({"track":s.made(Thing::Track(bus),self.r#as.as_deref())?,"routed":ids.len()}))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Where {
    PreFader,
    PostFader,
    PostPan,
}
impl From<Where> for Tap {
    fn from(w: Where) -> Self {
        match w {
            Where::PreFader => Self::PreFader,
            Where::PostFader => Self::PostFader,
            Where::PostPan => Self::PostPan,
        }
    }
}

/// Send some of a track to a bus, after pan unless specified. Silent until turned up.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AddSend {
    /// Give one track or a list of tracks.
    track: Option<TrackRef>,
    #[schemars(length(min = 1))]
    tracks: Option<Vec<TrackRef>>,
    to: TrackRef,
    /// -96 to +6 dB.
    #[schemars(range(min = -96, max = 6))]
    level_db: Option<f64>,
    tap: Option<Where>,
    /// Alias for the first send.
    r#as: Option<String>,
    /// Include strips linked at this send position. Defaults to true.
    take_along: Option<bool>,
    /// Ignore links for this action.
    #[serde(default)]
    alone: bool,
}
impl Act for AddSend {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let tracks = s.targets(self.track, self.tracks)?;
        let linked = link(self.alone, self.take_along)?;
        let to = s.track(&self.to)?.id;
        let level = self
            .level_db
            .map(|db| check(db, MIN_VOLUME_DB, MAX_VOLUME_DB, "level_db"))
            .transpose()?;
        let tap = self.tap.map(Tap::from);
        let mut targets = tracks.clone();
        let mut partners = BTreeSet::new();
        for &track in &tracks {
            check_send(s, track, to)?;
            let slot = s.project().sends(track).len();
            if linked && let Some(&field) = Field::GROUP_SENDS.get(slot) {
                for id in s.project().linked_tracks(track, field) {
                    if !tracks.contains(&id)
                        && partners.insert(id)
                        && s.project().sends(id).len() == slot
                    {
                        targets.push(id);
                    }
                }
            }
        }
        let (_, added) = Session::add_sends_in(s.editor, &targets, Some(to), false)?;
        if !added
            .iter()
            .take(tracks.len())
            .map(|s| s.0)
            .eq(tracks.iter().copied())
        {
            return Err(Problem::new(
                "Choose tracks with room for a send that can reach this bus.",
            ));
        }
        let mut moved = vec![];
        for &(track, id) in &added {
            if let Some(db) = level {
                s.editor.set_send_level(id, db)?;
            }
            if let Some(tap) = tap {
                s.editor.set_send_tap(id, tap)?;
            }
            if !tracks.contains(&track) {
                moved.push(track);
            }
        }
        for track in partners {
            if !added.iter().any(|s| s.0 == track) {
                let name = s.name_of(Thing::Track(track));
                let reason = if check_send(s, track, to).is_err() {
                    "The linked send would cause feedback."
                } else {
                    "The linked send slot is unavailable."
                };
                s.left_out.push(json!({"track":name,"reason":reason}));
            }
        }
        s.made(Thing::Send(added[0].1), self.r#as.as_deref())?;
        send_report(s, &added.iter().map(|a| a.1).collect::<Vec<_>>(), &moved)
    }
}

fn check_send(s: &ActionContext, track: TrackId, to: TrackId) -> Result<(), Problem> {
    if track == to || s.project().would_cycle(track, to) {
        return Err(Problem::new(
            "This send would cause feedback. Choose another bus.",
        ));
    }
    Ok(())
}

fn send_report(s: &mut ActionContext, ids: &[SendId], moved: &[TrackId]) -> Result<Value, Problem> {
    let mut names = Vec::new();
    let mut sends = Vec::new();
    let mut buses = Vec::new();
    for &id in ids {
        let send = *s
            .project()
            .send(id)
            .ok_or_else(|| Problem::new("Read the strip and choose a send."))?;
        names.push(s.name_of(Thing::Send(id)));
        buses.push(json!(s.name_of(Thing::Track(send.to))));
        sends.push(send);
    }
    Ok(json!({
        "send":names[0],"sends":names,
        "to":common(&names,buses),
        "level_db":values(&names,sends.iter().map(|b|json!(b.level_db))),
        "bypassed":common(&names,sends.iter().map(|b|json!(b.bypassed)).collect()),
        "tap":common(&names,sends.iter().map(|b|json!(match b.tap {Tap::PreFader=>"pre_fader",Tap::PostFader=>"post_fader",Tap::PostPan=>"post_pan"})).collect()),
        "moved_with":s.track_names(moved)
    }))
}

/// Change the target bus, level, tap or bypass of an existing send.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetSend {
    send: Option<String>,
    #[schemars(length(min = 1))]
    sends: Option<Vec<String>>,
    /// With send, edit its position on these strips.
    #[schemars(length(min = 1))]
    tracks: Option<Vec<TrackRef>>,
    /// Add dB to each send instead of setting level_db.
    level_by_db: Option<f64>,
    to: Option<TrackRef>,
    /// -96 to +6 dB.
    #[schemars(range(min = -96, max = 6))]
    level_db: Option<f64>,
    tap: Option<Where>,
    bypass: Option<bool>,
    /// Include strips linked at this send position. Defaults to true.
    take_along: Option<bool>,
    /// Ignore links for this action.
    #[serde(default)]
    alone: bool,
}
fn named_sends(
    s: &mut ActionContext,
    send: Option<String>,
    sends: Option<Vec<String>>,
    tracks: Option<Vec<TrackRef>>,
) -> Result<Vec<SendId>, Problem> {
    let names = match (send, sends, tracks) {
        (Some(name), None, None) => vec![name],
        (None, Some(ids), None) if !ids.is_empty() => ids,
        (Some(name), None, Some(tracks)) => {
            let id = s.send(&name)?;
            let missing = || Problem::new("Choose strips with a send at that position.");
            let send = s.project().send(id).ok_or_else(missing)?;
            let pos = s
                .project()
                .sends(send.track)
                .iter()
                .position(|b| b.id == id)
                .ok_or_else(missing)?;
            return s
                .tracks(&tracks)?
                .into_iter()
                .map(|t| {
                    s.project()
                        .sends(t)
                        .get(pos)
                        .map(|b| b.id)
                        .ok_or_else(missing)
                })
                .collect();
        }
        _ => return Err(Problem::new("Give send or a list of sends.")),
    };
    let mut seen = BTreeSet::new();
    names
        .iter()
        .map(|name| {
            let id = s.send(name)?;
            if !seen.insert(id) {
                return Err(Problem::new("Choose each send once."));
            }
            Ok(id)
        })
        .collect()
}

impl Act for SetSend {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let mut ids = named_sends(s, self.send, self.sends, self.tracks)?;
        let linked = link(self.alone, self.take_along)?;
        let to = self.to.map(|t| s.track(&t).map(|t| t.id)).transpose()?;
        let level = Change::read(self.level_db, self.level_by_db, "level_db", "level_by_db")?;
        if let Some(db) = self.level_db {
            check(db, MIN_VOLUME_DB, MAX_VOLUME_DB, "level_db")?;
        }
        let tap = self.tap.map(Tap::from);
        let mut seen: BTreeSet<_> = ids.iter().copied().collect();
        let mut edits = Vec::new();
        for &id in &ids {
            let group = s
                .editor
                .with_groups(linked, &BTreeSet::new(), |e| e.linked_sends(id))?;
            let lead = group[0];
            for send in group {
                if send.id == id || seen.insert(send.id) {
                    edits.push((send, lead));
                }
            }
        }
        let mut moved = BTreeSet::new();
        for (send, lead) in edits {
            let id = send.id;
            let named = id == lead.id;
            if let Some(to) = to {
                check_send(s, send.track, to)?;
                s.editor.set_send_target(id, to)?;
            }
            if let Some(tap) = tap {
                s.editor.set_send_tap(id, tap)?;
            }
            if let Some(bypass) = self.bypass {
                s.editor.bypass_send(id, bypass)?;
            }
            if let Some(change) = level {
                let target = Automated::Level(id);
                if s.project().heard_curve(target).is_some() {
                    let name = s.name_of(Thing::Send(id));
                    if named {
                        return Err(Problem::new(format!(
                            "{name} follows automation. Use write_automation."
                        )));
                    }
                    s.left_out
                        .push(json!({"send":name,"reason":"Send level follows automation."}));
                } else {
                    let of = Automated::Level(lead.id);
                    let next = change.next(of, lead.level_db, target, send.level_db);
                    if next != send.level_db {
                        s.editor.set_send_level(id, next)?;
                    }
                }
            }
            if !named && s.project().send(id) != Some(&send) {
                moved.insert(send.track);
                ids.push(id);
            }
        }
        send_report(s, &ids, &moved.into_iter().collect::<Vec<_>>())
    }
}

/// Remove one send while keeping the bus and other sends.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RemoveSend {
    send: String,
    /// Include strips linked at this send position. Defaults to true.
    take_along: Option<bool>,
    /// Ignore links for this action.
    #[serde(default)]
    alone: bool,
}
impl Act for RemoveSend {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let id = s.send(&self.send)?;
        let linked = link(self.alone, self.take_along)?;
        let sends = s.editor.with_groups(linked, &BTreeSet::new(), |e| {
            let sends = e.linked_sends(id)?;
            e.remove_send(id)?;
            Ok::<_, moss_project_model::EditError>(sends)
        })?;
        let moved = sends[1..].iter().map(|s| s.track).collect::<Vec<_>>();
        Ok(json!({"removed":s.name_of(Thing::Send(id)),"moved_with":s.track_names(&moved)}))
    }
}

fn link(alone: bool, take_along: Option<bool>) -> Result<bool, Problem> {
    if alone && take_along == Some(true) {
        return Err(Problem::new("Use alone or take_along, not both."));
    }
    Ok(!alone && take_along.unwrap_or(true))
}

fn values(ids: &[String], mut values: impl Iterator<Item = Value>) -> Value {
    if ids.len() == 1 {
        values.next().unwrap_or_default()
    } else {
        Value::Object(ids.iter().cloned().zip(values).collect())
    }
}

/// One value for all if they agree.
fn common(ids: &[String], all: Vec<Value>) -> Value {
    let count = if all.iter().all(|v| *v == all[0]) {
        1
    } else {
        ids.len()
    };
    values(&ids[..count], all.into_iter())
}

#[derive(Clone, Copy)]
enum Change {
    Set(f64),
    By(f64),
}

impl Change {
    fn read(
        set: Option<f64>,
        by: Option<f64>,
        absolute: &str,
        relative: &str,
    ) -> Result<Option<Self>, Problem> {
        match (set, by) {
            (Some(_), Some(_)) => Err(Problem::new(format!("Choose {absolute} or {relative}."))),
            (Some(v), _) => Ok(Some(Self::Set(v))),
            (_, Some(v)) => Ok(Some(Self::By(v))),
            _ => Ok(None),
        }
    }

    /// Where `target` goes when the named `of` moves, which can be itself.
    fn next(self, of: Automated, start: f64, target: Automated, initial: f64) -> f64 {
        let value = match self {
            Self::Set(value) => value,
            Self::By(delta) => of.limit(start + delta),
        };
        // Set to silence, a fader takes its group along. A nudge that ends
        // there has gone a way like any other.
        if matches!(self, Self::By(_)) && target != of && value <= MIN_VOLUME_DB {
            return target.limit(initial + (value - start));
        }
        Session::linked_value(of, target, start, initial, value)
    }
}

// Reserve every named strip before following links. For overlapping groups
// the first named member wins, and a follower never relays a move.
fn strips(
    s: &ActionContext,
    tracks: &[TrackId],
    setting: Field,
    linked: bool,
) -> BTreeMap<TrackId, TrackId> {
    let mut ids: BTreeMap<_, _> = tracks.iter().map(|&id| (id, id)).collect();
    if linked {
        for &lead in tracks {
            for id in s.project().linked_tracks(lead, setting) {
                ids.entry(id).or_insert(lead);
            }
        }
    }
    ids
}

fn faders(
    s: &mut ActionContext,
    tracks: &[TrackId],
    control: fn(TrackId) -> Automated,
    setting: Field,
    change: Change,
    linked: bool,
    moved: &mut BTreeSet<TrackId>,
) -> Result<(), Problem> {
    let mut edits = Vec::new();
    for (id, lead) in strips(s, tracks, setting, linked) {
        let target = control(id);
        if id != lead
            && matches!(target, Automated::Pan(_))
            && s.project()
                .track(id)
                .is_some_and(|t| t.kind == TrackKind::Folder)
        {
            continue;
        }
        if s.project().heard_curve(target).is_some() {
            let name = s.name_of(Thing::Track(id));
            if id == lead {
                return Err(Problem::new(format!(
                    "{name} follows automation. Use write_automation, delete_automation without from/to to free this control, or set “automation”: false for the whole strip."
                )));
            }
            s.left_out
                .push(json!({"track":name,"reason":"Fader follows automation."}));
            continue;
        }
        let fixed = |id| {
            s.project()
                .fixed_value(control(id))
                .ok_or_else(|| Problem::new("Choose a current strip."))
        };
        let (start, initial) = (fixed(lead)?, fixed(id)?);
        let next = change.next(control(lead), start, target, initial);
        if initial != next {
            edits.push((id, next));
        }
    }
    for (id, next) in edits {
        match control(id) {
            Automated::Pan(_) => s.editor.set_pan(id, next)?,
            Automated::Volume(_) => s.editor.set_volume(id, next)?,
            _ => s.editor.mute_tracks(&[id], next >= 0.5)?,
        }
        moved.insert(id);
    }
    Ok(())
}

/// Give an instrument output its own bus. Defaults to the first free pair shown by read strip.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Output {
    track: TrackRef,
    /// Count pairs from 1. Pair 1 stays on the instrument.
    #[schemars(range(min = 2, max = 16))]
    pair: Option<u8>,
    /// Connect every free pair instead of one.
    #[serde(default)]
    all: bool,
    /// Alias for the first bus.
    r#as: Option<String>,
}
impl Act for Output {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        if self.all && self.pair.is_some() {
            return Err(Problem::new("Give pair or all, not both."));
        }
        let t = s.track(&self.track)?.id;
        let inst = s
            .project()
            .instrument(t)
            .ok_or_else(|| Problem::new("Choose a multi-output instrument."))?;
        let mask = s.project().output_mask(t);
        let mut buses = vec![];
        for i in 1..inst.output_names.len() as u8 {
            if mask & (1 << i) != 0 || self.pair.is_some_and(|p| p != i + 1) {
                continue;
            }
            let bus = s.editor.add_output_pair(t, Some(i))?;
            let name = s.made(
                Thing::Track(bus),
                if buses.is_empty() {
                    self.r#as.as_deref()
                } else {
                    None
                },
            )?;
            buses.push(name);
            if !self.all {
                break;
            }
        }
        if buses.is_empty() {
            return Err(Problem::new(
                "Read strip and choose a free output pair after the first.",
            ));
        }
        Ok(json!({"tracks":buses}))
    }
}

/// Remove an instrument's highest connected output bus, a numbered pair or all extra pairs.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RemoveOutput {
    track: TrackRef,
    /// Pair number from read strip, starting at 2.
    #[schemars(range(min = 2, max = 16))]
    pair: Option<u8>,
    #[serde(default)]
    all: bool,
}
impl Act for RemoveOutput {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        if self.all && self.pair.is_some() {
            return Err(Problem::new("Give pair or all, not both."));
        }
        let t = s.track(&self.track)?.id;
        let ids =
            s.editor
                .remove_output_pairs(t, self.pair.map(|p| p.saturating_sub(1)), self.all)?;
        Ok(
            json!({"removed":ids.into_iter().map(|id|s.name_of(Thing::Track(id))).collect::<Vec<_>>()}),
        )
    }
}
