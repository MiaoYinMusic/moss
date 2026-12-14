//! Tracks and their strips in the mixer.

use crate::words::{check, colour};
use moss_model::{ClipTarget, MAX_VOLUME_DB, MIN_VOLUME_DB, Tap, TrackKind};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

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
        r#"{"track": "t1", "volume_db": -6, "pan": -20}"#,
    ),
    action::<DeleteTrack>("delete_track", GROUP, r#"{"track":"t1"}"#),
    action::<DuplicateTrack>("duplicate_track", GROUP, r#"{"track":"t1","content":true}"#),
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
    output: Option<TrackRef>,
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
        Ok(json!({ "track": name }))
    }
}

impl Act for SetStrip {
    fn act(self, stage: &mut Stage) -> Result<Value, Problem> {
        let track = stage.track(&self.track)?;
        if self.name.is_none()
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
            stage.editor.set_track_colour(track.id, colour(&text)?)?;
        }
        if let Some(output) = self.output {
            let target = stage.track(&output)?.id;
            stage.editor.set_output(&[track.id], target)?;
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
            stage.editor.set_volume(track.id, volume)?;
        }
        if let Some(pan) = self.pan {
            if !(-100.0..=100.0).contains(&pan) {
                return Err(Problem::new(format!(
                    "“pan” must be from -100 to 100, not {pan}"
                )));
            }
            stage.editor.set_pan(track.id, pan / 100.0)?;
        }
        if let Some(mute) = self.mute {
            stage.editor.mute_tracks(&[track.id], mute)?;
        }
        let after = stage
            .project()
            .track(track.id)
            .ok_or_else(|| Problem::new("choose a current strip"))?;
        let mut result = json!({"volume_db":after.volume_db,"pan":after.pan*100.,"mute":after.muted,"name":after.name});
        result["track"] = json!(stage.name_of(Thing::Track(track.id)));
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
        s.editor.delete_tracks(&[id])?;
        Ok(json!({"deleted":s.name_of(Thing::Track(id))}))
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
        for slot in s.editor.project().slots(id) {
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
            let targets: Vec<_> = s
                .project()
                .clips_on(id)
                .map(|c| ClipTarget {
                    clip: c.id,
                    track,
                    start: c.start,
                })
                .collect();
            regions = s.editor.copy_clips(&targets, false)?;
        }
        Ok(
            json!({"track":s.made(Thing::Track(track),self.r#as.as_deref())?,"regions":s.region_names(&regions)}),
        )
    }
}

/// Reorder tracks in the given order before another track or at the bottom.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MoveTracks {
    tracks: Vec<TrackRef>,
    before: Option<TrackRef>,
}
impl Act for MoveTracks {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let ids = s.tracks(&self.tracks)?;
        let before = self.before.map(|t| s.track(&t)).transpose()?.map(|t| t.id);
        s.editor.move_tracks(&ids, before)?;
        Ok(json!({"tracks":ids.len()}))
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
