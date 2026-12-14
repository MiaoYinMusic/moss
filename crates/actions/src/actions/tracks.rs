//! Tracks and their strips in the mixer.

use moss_model::{MAX_VOLUME_DB, MIN_VOLUME_DB, TrackKind};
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

/// Set the volume, pan or mute of a track, a bus or "Stereo Out". What is left out stays.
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
        Ok(json!({ "track": stage.name_of(Thing::Track(track.id)) }))
    }
}
