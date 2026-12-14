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
    track: TrackRef,
    /// In decibels, from -96 (silent) to 6.
    volume_db: Option<f64>,
    /// From -100 (left) to 100 (right).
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
    /// Turn automation on or off for everyone.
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
            super::effects::apply(stage, slot, self.preset, self.knobs, true)?;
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
        let track = stage.track(&self.track)?;
        if self.alone && self.take_along == Some(true) {
            return Err(Problem::new("Use alone or take_along, not both."));
        }
        let linked = !self.alone && self.take_along.unwrap_or(true);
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
        if let Some(name) = self.name {
            stage.editor.rename_track(track.id, &name)?;
        }
        if let Some(text) = self.colour {
            let colour = colour(&text)?;
            for id in members(stage, track.id, Field::GROUP_COLOUR, linked) {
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
        if let Some(output) = self.output {
            let target = if output.0.eq_ignore_ascii_case("No Output") {
                None
            } else {
                Some(stage.track(&output)?.id)
            };
            stage.editor.set_output(&[track.id], target)?;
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
            stage.editor.set_track_flex(track.id, mode)?;
        }
        if let Some(shown) = self.shown {
            stage.editor.show_in_tracks(&[track.id], shown)?;
        }
        if let Some(on) = self.automation {
            stage.editor.ignore_automation(&[track.id], !on)?;
        }
        if let Some(volume) = self.volume_db {
            if !(MIN_VOLUME_DB..=MAX_VOLUME_DB).contains(&volume) {
                return Err(Problem::new(format!(
                    "“volume_db” must be from {MIN_VOLUME_DB} to {MAX_VOLUME_DB}, not {volume}"
                )));
            }
            faders(
                stage,
                track.id,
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
                track.id,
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
                track.id,
                Automated::Mute,
                Field::GROUP_MUTE,
                f64::from(mute),
                linked,
                &mut moved,
            )?;
        }
        let after = stage
            .project()
            .track(track.id)
            .ok_or_else(|| Problem::new("choose a current strip"))?;
        let mut result = json!({"volume_db":after.volume_db,"pan":after.pan*100.,"mute":after.muted,"name":after.name});
        result["track"] = json!(stage.name_of(Thing::Track(track.id)));
        moved.remove(&track.id);
        result["moved_with"] = moved
            .into_iter()
            .map(|id| json!(stage.name_of(Thing::Track(id))))
            .collect();
        Ok(result)
    }
}

/// Delete a track and its regions. Outputs to a deleted bus return to Stereo Out.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DeleteTrack {
    track: TrackRef,
}
impl Act for DeleteTrack {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let id = s.track(&self.track)?.id;
        let affected = affected(s, &[id]);
        s.editor.delete_tracks(&[id])?;
        Ok(json!({"deleted":s.name_of(Thing::Track(id)),"affected":affected}))
    }
}

/// Duplicate a track with its settings, installed plug-ins, sends and automation.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DuplicateTrack {
    track: TrackRef,
    /// Also copy the regions independently.
    #[serde(default)]
    content: bool,
    name: Option<String>,
    r#as: Option<String>,
}
impl Act for DuplicateTrack {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let id = s.track(&self.track)?.id;
        let installed = |d: &moss_model::Device| {
            d.class().is_none()
                || s.catalog
                    .plugins
                    .iter()
                    .any(|known| known.class() == d.class())
        };
        let originals = s.project().with_subtracks(&[id]);
        for slot in originals.iter().flat_map(|&t| s.editor.project().slots(t)) {
            if !installed(&slot.device) {
                s.left_out.push(json!({
                    "slot":s.names.of(Thing::Slot(slot.id)), "reason":"Plug-in unavailable on this Mac."
                }));
            }
        }
        let track = s.editor.duplicate_track(id, installed)?;
        if let Some(name) = self.name {
            s.editor.rename_track(track, &name)?;
        }
        let mut regions = vec![];
        if self.content {
            let copies = s.project().with_subtracks(&[track]);
            let targets: Vec<_> = originals
                .into_iter()
                .zip(copies)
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
        Ok(
            json!({"track":s.made(Thing::Track(track),self.r#as.as_deref())?,"affected":affected(s,&[track]),"regions":s.region_names(&regions)}),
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

/// Reorder tracks in the given order before another track or at the bottom.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MoveTracks {
    /// Parent folder or bus. Null moves to the top level.
    #[serde(default, deserialize_with = "super::nullable")]
    stack: Option<Option<TrackRef>>,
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
    track: TrackRef,
    to: TrackRef,
    /// -96 to +6 dB.
    level_db: Option<f64>,
    tap: Option<Where>,
    r#as: Option<String>,
}
impl Act for AddSend {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let from = s.track(&self.track)?.id;
        let to = s.track(&self.to)?.id;
        let id = s.editor.add_send(from, to)?;
        let send = s.made(Thing::Send(id), self.r#as.as_deref())?;
        SetSend {
            send,
            to: None,
            level_db: self.level_db,
            tap: self.tap,
            bypass: None,
        }
        .act(s)
    }
}

/// Change the target bus, level, tap or bypass of an existing send.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetSend {
    send: String,
    to: Option<TrackRef>,
    /// -96 to +6 dB.
    level_db: Option<f64>,
    tap: Option<Where>,
    bypass: Option<bool>,
}
impl Act for SetSend {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let id = s.send(&self.send)?;
        if let Some(t) = self.to {
            let to = s.track(&t)?.id;
            s.editor.set_send_target(id, to)?;
        }
        if let Some(db) = self.level_db {
            s.editor
                .set_send_level(id, check(db, MIN_VOLUME_DB, MAX_VOLUME_DB, "level_db")?)?;
        }
        if let Some(tap) = self.tap {
            s.editor.set_send_tap(id, tap.into())?;
        }
        if let Some(b) = self.bypass {
            s.editor.bypass_send(id, b)?;
        }
        let send = s
            .project()
            .send(id)
            .ok_or_else(|| Problem::new("read the strip and choose a send"))?;
        let (to, level, bypassed) = (send.to, send.level_db, send.bypassed);
        Ok(json!({
            "send":s.name_of(Thing::Send(id)), "to":s.name_of(Thing::Track(to)),
            "level_db":level,"bypassed":bypassed
        }))
    }
}

/// Remove one send while keeping the bus and other sends.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RemoveSend {
    send: String,
}
impl Act for RemoveSend {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let id = s.send(&self.send)?;
        s.editor.remove_send(id)?;
        Ok(json!({"removed":s.name_of(Thing::Send(id))}))
    }
}

fn members(s: &Stage, lead: TrackId, setting: Field, linked: bool) -> BTreeSet<TrackId> {
    if linked {
        s.project().linked_tracks(lead, setting)
    } else {
        [lead].into()
    }
}

fn faders(
    s: &mut Stage,
    lead: TrackId,
    control: fn(TrackId) -> Automated,
    setting: Field,
    value: f64,
    linked: bool,
    moved: &mut BTreeSet<TrackId>,
) -> Result<(), Problem> {
    let of = control(lead);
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
    for id in members(s, lead, setting, linked) {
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
        let mut buses = s
            .project()
            .output_buses(t)
            .filter(|(i, _)| self.pair.is_none_or(|p| p == i + 1))
            .collect::<Vec<_>>();
        buses.sort_unstable_by_key(|v| std::cmp::Reverse(v.0));
        if !self.all {
            buses.truncate(1);
        }
        if buses.is_empty() {
            return Err(Problem::new(
                "Read strip and choose a connected output pair after the first.",
            ));
        }
        let ids = buses.into_iter().map(|(_, id)| id).collect::<Vec<_>>();
        s.editor.delete_tracks(&ids)?;
        Ok(
            json!({"removed":ids.into_iter().map(|id|s.name_of(Thing::Track(id))).collect::<Vec<_>>()}),
        )
    }
}
