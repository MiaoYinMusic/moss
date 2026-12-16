//! Tracks and their strips in the mixer.

use crate::words::{check, colour};
use moss_model::{Automated, Field, FlexMode, TrackId};
use moss_model::{ClipTarget, MAX_VOLUME_DB, MIN_VOLUME_DB, Tap, TrackKind};
use moss_session::{Instrument, Session};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

use super::{Act, Action, action};
use crate::Problem;
use crate::names::Thing;
use crate::stage::{Stage, TrackRef};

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
    /// Built-in preset name. See read presets.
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
    /// From -100 (left) to 100 (right).
    #[schemars(range(min = -100, max = 100))]
    pan: Option<f64>,
    mute: Option<bool>,
    name: Option<String>,
    /// #RRGGBB or auto.
    colour: Option<String>,
    /// Bus, Stereo Out or No Output (sends and side chains still work).
    output: Option<TrackRef>,
    /// Audio only. Use pitch, slicing, polyphonic or off.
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
    fn act(self, stage: &mut Stage) -> Result<Value, Problem> {
        let kind = match self.kind {
            Kind::Instrument => TrackKind::Instrument,
            Kind::Audio => TrackKind::Audio,
            Kind::Bus => TrackKind::Bus,
        };
        let track = stage.editor.add_track(kind, &self.name, None)?;
        let name = stage.made(Thing::Track(track), self.r#as.as_deref())?;
        let mut answer = json!({"track":name});
        if let Some(instrument) = self.instrument {
            let Some(kind) = Instrument::ALL
                .into_iter()
                .find(|i| i.name().eq_ignore_ascii_case(&instrument))
            else {
                return Err(Problem::new(
                    "Choose Synth, Drums or Sampler. For an installed instrument use add_effect.",
                ));
            };
            let device = moss_model::Device::Instrument {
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
            return Err(Problem::new(
                "Give instrument as Synth, Drums or Sampler first.",
            ));
        }
        Ok(answer)
    }
}

impl Act for SetStrip {
    fn act(self, stage: &mut Stage) -> Result<Value, Problem> {
        let tracks = stage.targets(self.track, self.tracks)?;
        let lead = tracks[0];
        let linked = link(self.alone, self.take_along)?;
        let mut moved = BTreeSet::new();
        if self.flex.is_none()
            && self.name.is_none()
            && self.colour.is_none()
            && self.output.is_none()
            && self.shown.is_none()
            && self.automation.is_none()
            && self.volume_db.is_none()
            && self.pan.is_none()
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
        if let Some(name) = self.name {
            if tracks.contains(&TrackId::OUTPUT) {
                return Err(Problem::new(
                    "Choose tracks other than Stereo Out to rename.",
                ));
            }
            Session::rename_tracks_in(stage.editor, &tracks, &name)?;
        }
        if let Some(text) = self.colour {
            let colour = colour(&text)?;
            for id in strips(stage, &tracks, Field::GROUP_COLOUR, linked) {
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
            let now = |p: &moss_model::Project| -> Vec<_> {
                p.strips_in_order().iter().map(|t| (t.id, t.flex)).collect()
            };
            let before = now(stage.project());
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
        if let Some(volume) = self.volume_db {
            if !(MIN_VOLUME_DB..=MAX_VOLUME_DB).contains(&volume) {
                return Err(Problem::new(format!(
                    "“volume_db” must be from {MIN_VOLUME_DB} to {MAX_VOLUME_DB}, not {volume}"
                )));
            }
            faders(
                stage,
                &tracks,
                Automated::Volume,
                Field::GROUP_VOLUME,
                volume,
                linked,
                &mut moved,
            )?;
        }
        if let Some(pan) = self.pan {
            if !(-100.0..=100.0).contains(&pan) {
                return Err(Problem::new(format!(
                    "“pan” must be from -100 to 100, not {pan}"
                )));
            }
            faders(
                stage,
                &tracks,
                Automated::Pan,
                Field::GROUP_PAN,
                pan / 100.,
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
                f64::from(mute),
                linked,
                &mut moved,
            )?;
        }
        let after = stage
            .project()
            .track(lead)
            .ok_or_else(|| Problem::new("choose a current strip"))?;
        let mut result = json!({"volume_db":after.volume_db,"pan":crate::words::percent(after.pan),"mute":after.muted,"name":after.name});
        result["track"] = json!(stage.name_of(Thing::Track(lead)));
        result["tracks"] = json!(stage.track_names(&tracks));
        moved.retain(|id| !tracks.contains(id));
        result["moved_with"] = moved
            .into_iter()
            .map(|id| json!(stage.name_of(Thing::Track(id))))
            .collect();
        Ok(result)
    }
}

/// Delete tracks and their regions. Strips feeding a deleted bus return to their enclosing summing stack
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let tracks = s.targets(self.track, self.tracks)?;
        let mut affected = affected(s, &tracks);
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
        let names = s.track_names(&tracks);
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let ids = s.targets(self.track, self.tracks)?;
        let installed = |d: &moss_model::Device| {
            d.class().is_none()
                || s.catalog
                    .plugins
                    .iter()
                    .any(|known| known.class() == d.class())
        };
        let mut roots = s.project().track_roots(&ids);
        roots.sort_by_key(|id| ids.iter().position(|t| t == id));
        let originals = s.project().with_subtracks(&roots);
        for slot in originals.iter().flat_map(|&t| s.editor.project().slots(t)) {
            if !installed(&slot.device) {
                s.left_out.push(json!({
                    "slot":s.names.of(Thing::Slot(slot.id)), "reason":"Plug-in unavailable on this Mac."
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

fn affected(s: &mut Stage, ids: &[TrackId]) -> Vec<String> {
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
    r#as: Option<String>,
}
impl Act for CreateStack {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let ids = s.tracks(&self.tracks)?;
        let kind = match self.kind {
            Stack::Folder => moss_model::StackKind::Folder,
            Stack::Summing => moss_model::StackKind::Summing,
        };
        let id =
            s.editor
                .create_track_stack(&ids, kind, self.name.as_deref().unwrap_or_default())?;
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let id = s.track(&self.track)?.id;
        let affected = affected(s, &[id]);
        s.editor.flatten_track_stack(id)?;
        Ok(json!({"affected":affected,"kept_bus":s.project().track(id).is_some()}))
    }
}

/// Replace a folder by a summing bus and route its children into it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ConvertStack {
    track: TrackRef,
    r#as: Option<String>,
}
impl Act for ConvertStack {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let id = s.track(&self.track)?.id;
        let bus = s.editor.convert_folder_stack(id)?;
        Ok(
            json!({"track":s.made(Thing::Track(bus),self.r#as.as_deref())?,"deleted":s.name_of(Thing::Track(id)),"affected":affected(s,&[bus])}),
        )
    }
}

fn route(s: &mut Stage, tracks: &[TrackId], to: Option<TrackId>) -> Result<(), Problem> {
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

fn destination(s: &mut Stage, to: TrackRef) -> Result<Option<TrackId>, Problem> {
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let tracks = s.targets(self.track, self.tracks)?;
        let to = destination(s, self.to)?;
        route(s, &tracks, to)?;
        Ok(json!({"tracks":s.track_names(&tracks),"to":to.map(|id|s.name_of(Thing::Track(id)))}))
    }
}

/// Solo tracks on this Mac only. Send alone. Omit tracks with on:false to clear all solos.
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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

/// Arm or disarm tracks on this Mac. Send alone. Does not start recording.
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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

/// Assign consecutive audio inputs in track order on this Mac. Send alone.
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let tracks = s.tracks(&self.tracks)?;
        if tracks.iter().any(|&id| {
            s.project()
                .track(id)
                .is_none_or(|t| t.kind != TrackKind::Audio)
        }) {
            return Err(Problem::new("Choose only audio tracks for inputs."));
        }
        let first = self
            .first
            .checked_sub(1)
            .ok_or_else(|| Problem::new("Inputs start at 1."))?;
        *s.work = Some(crate::jobs::Work::Local(
            tracks,
            crate::jobs::Local::Inputs(moss_model::InputChannels {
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let tracks = s.targets(self.track, self.tracks)?;
        let linked = link(self.alone, self.take_along)?;
        let to = s.track(&self.to)?.id;
        let level = self
            .level_db
            .map(|db| check(db, MIN_VOLUME_DB, MAX_VOLUME_DB, "level_db"))
            .transpose()?;
        let tap = self.tap.map(Tap::from);
        let lead = tracks[0];
        let slot = s.project().sends(lead).len();
        let (_, added) = Session::add_sends_in(s.editor, &tracks, Some(to), linked)?;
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
        let mut sends = vec![];
        let mut moved = vec![];
        for &(track, id) in &added {
            if let Some(db) = level {
                s.editor.set_send_level(id, db)?;
            }
            if let Some(tap) = tap {
                s.editor.set_send_tap(id, tap)?;
            }
            sends.push(s.name_of(Thing::Send(id)));
            if !tracks.contains(&track) {
                moved.push(track);
            }
        }
        if linked && let Some(&field) = Field::GROUP_SENDS.get(slot) {
            for track in s.project().linked_tracks(lead, field) {
                if !added.iter().any(|s| s.0 == track) {
                    let name = s.name_of(Thing::Track(track));
                    s.left_out.push(json!({"track":name,"reason":"The linked slot is not the next free send, or it cannot reach this bus."}));
                }
            }
        }
        let lead = added[0].1;
        s.made(Thing::Send(lead), self.r#as.as_deref())?;
        let mut result = send_report(s, lead, &moved)?;
        result["sends"] = json!(sends);
        Ok(result)
    }
}

fn send_report(s: &mut Stage, id: moss_model::SendId, moved: &[TrackId]) -> Result<Value, Problem> {
    let send = *s
        .project()
        .send(id)
        .ok_or_else(|| Problem::new("Read the strip and choose a send."))?;
    Ok(json!({
        "send":s.name_of(Thing::Send(id)), "to":s.name_of(Thing::Track(send.to)),
        "level_db":send.level_db,"bypassed":send.bypassed,
        "tap":match send.tap {Tap::PreFader=>"pre_fader",Tap::PostFader=>"post_fader",Tap::PostPan=>"post_pan"},
        "moved_with":s.track_names(moved)
    }))
}

/// Change the target bus, level, tap or bypass of an existing send.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetSend {
    send: String,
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
impl Act for SetSend {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let id = s.send(&self.send)?;
        let linked = link(self.alone, self.take_along)?;
        let to = self.to.map(|t| s.track(&t).map(|t| t.id)).transpose()?;
        let level = self
            .level_db
            .map(|db| check(db, MIN_VOLUME_DB, MAX_VOLUME_DB, "level_db"))
            .transpose()?;
        let sends = s.editor.with_groups(linked, &BTreeSet::new(), |e| {
            let sends = e.linked_sends(id)?;
            if let Some(to) = to {
                e.set_send_target(id, to)?;
            }
            if let Some(tap) = self.tap {
                e.set_send_tap(id, tap.into())?;
            }
            if let Some(b) = self.bypass {
                e.bypass_send(id, b)?;
            }
            Ok::<_, moss_model::EditError>(sends)
        })?;
        let mut moved = Vec::new();
        for send in &sends {
            if let Some(db) = level {
                let target = Automated::Level(send.id);
                if s.project().heard_curve(target).is_some() {
                    if send.id == id {
                        return Err(Problem::new(
                            "This send follows automation. Use write_automation.",
                        ));
                    }
                    let name = s.name_of(Thing::Send(send.id));
                    s.left_out
                        .push(json!({"send":name,"reason":"Send level follows automation."}));
                } else {
                    let next = Session::linked_value(
                        Automated::Level(id),
                        target,
                        sends[0].level_db,
                        send.level_db,
                        db,
                    );
                    if next != send.level_db {
                        s.editor.set_send_level(send.id, next)?;
                    }
                }
            }
            if send.id != id && s.project().send(send.id) != Some(send) {
                moved.push(send.track);
            }
        }
        send_report(s, id, &moved)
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let id = s.send(&self.send)?;
        let linked = link(self.alone, self.take_along)?;
        let sends = s.editor.with_groups(linked, &BTreeSet::new(), |e| {
            let sends = e.linked_sends(id)?;
            e.remove_send(id)?;
            Ok::<_, moss_model::EditError>(sends)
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

fn strips(s: &Stage, tracks: &[TrackId], setting: Field, linked: bool) -> BTreeSet<TrackId> {
    let mut ids: BTreeSet<_> = tracks.iter().copied().collect();
    if linked {
        ids.extend(s.project().linked_tracks(tracks[0], setting));
    }
    ids
}

fn faders(
    s: &mut Stage,
    tracks: &[TrackId],
    control: fn(TrackId) -> Automated,
    setting: Field,
    value: f64,
    linked: bool,
    moved: &mut BTreeSet<TrackId>,
) -> Result<(), Problem> {
    let of = control(tracks[0]);
    let Some(start) = s.project().fixed_value(of) else {
        return Err(Problem::new("Choose a current strip."));
    };
    if s.project().heard_curve(of).is_some() {
        return Err(Problem::new(format!(
            "The {} of this strip follows its automation. Use write_automation, or turn the \
             automation of the strip off with “automation”: false.",
            match of {
                Automated::Volume(_) => "volume",
                Automated::Pan(_) => "pan",
                _ => "mute",
            }
        )));
    }
    for id in strips(s, tracks, setting, linked) {
        let target = control(id);
        if !tracks.contains(&id)
            && matches!(target, Automated::Pan(_))
            && s.project()
                .track(id)
                .is_some_and(|t| t.kind == TrackKind::Folder)
        {
            continue;
        }
        if s.project().heard_curve(target).is_some() {
            if tracks.contains(&id) {
                return Err(Problem::new(
                    "A selected fader follows automation. Use write_automation.",
                ));
            }
            let name = s.name_of(Thing::Track(id));
            s.left_out
                .push(json!({"track":name, "reason":"Fader follows automation."}));
            continue;
        }
        let Some(initial) = s.project().fixed_value(target) else {
            continue;
        };
        let next = Session::linked_value(of, target, start, initial, value);
        if initial == next {
            continue;
        }
        match target {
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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
