//! Track curves and region-backed instrument parameters share one address.
use super::{
    Act, Action, action,
    effects::{self, Param},
};
use crate::{
    Problem,
    stage::{Stage, TrackRef},
    words::{Position, check},
};
use moss_effects::{Effect, Parameter};
use moss_model::{Automated, MAX_VOLUME_DB, MIN_VOLUME_DB, TrackKind};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

const GROUP: &str = "Automation";
pub(super) const ACTIONS: &[Action] = &[
    action::<Write>(
        "write_automation",
        GROUP,
        r#"{"target":{"track":"t1","control":"volume"},"from":"1","to":"2","line":["-6 dB","-24 dB"]}"#,
    ),
    action::<Delete>(
        "delete_automation",
        GROUP,
        r#"{"target":{"track":"t1","control":"pan"}}"#,
    ),
    action::<Thin>(
        "thin_automation",
        GROUP,
        r#"{"target":{"track":"t1","control":"pan"},"tolerance":1}"#,
    ),
];

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Control {
    Volume,
    Pan,
    Mute,
}

/// Volume and send level in dB, pan from -100 to 100, mute on/off.
/// Knobs use their own units. VST3 values are normalized (0 to 1).
/// On instrument tracks VST3 curves live in regions and belong to the instrument owner.
#[derive(Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
enum Target {
    Strip { track: TrackRef, control: Control },
    Send { send: String },
    Knob { slot: String, knob: String },
    Parameter { slot: String, parameter: Param },
}
struct Lane {
    of: Automated,
    fixed: f64,
    knob: Option<(Effect, &'static Parameter)>,
}
impl Target {
    fn lane(self, s: &mut Stage) -> Result<Lane, Problem> {
        let of = match self {
            Target::Strip { track, control } => {
                let id = s.track(&track)?.id;
                match control {
                    Control::Volume => Automated::Volume(id),
                    Control::Mute => Automated::Mute(id),
                    Control::Pan => Automated::Pan(id),
                }
            }
            Target::Send { send } => Automated::Level(s.send(&send)?),
            Target::Knob { slot, knob } => {
                let slot = s.slot(&slot)?;
                let e = slot
                    .device
                    .built_in()
                    .and_then(|d| Effect::from_number(d.effect))
                    .ok_or_else(|| {
                        Problem::new("choose a built-in effect or use parameter for a VST3")
                    })?;
                let p = effects::knob(e, &knob)?;
                let fixed = p.to_unit(slot.knobs.get(&p.id).copied().unwrap_or(p.default));
                return Ok(Lane {
                    of: Automated::Knob(slot.id, p.id),
                    fixed,
                    knob: Some((e, p)),
                });
            }
            Target::Parameter { slot, parameter } => {
                let slot = s.slot(&slot)?;
                let project = s.project();
                if project
                    .track(slot.track)
                    .is_some_and(|t| t.kind == TrackKind::Instrument)
                    && let Some(owner) = project
                        .instrument(slot.track)
                        .and_then(|i| s.editor.slot_locked_by(i.id))
                {
                    let who = project.person(owner).map_or("another person", |p| &p.name);
                    return Err(Problem {
                        owner: Some(who.to_owned()),
                        ..Problem::new("Ask the instrument owner to edit its parameter curves.")
                    });
                }
                let p = parameter.resolve(s, slot.id)?;
                if !p.can_automate {
                    return Err(Problem::new("choose an automatable parameter from read"));
                }
                let fixed = s
                    .catalog
                    .values
                    .get(&(slot.id, p.id))
                    .copied()
                    .unwrap_or(p.default_normalized);
                return Ok(Lane {
                    of: Automated::Parameter(slot.id, p.id),
                    fixed,
                    knob: None,
                });
            }
        };
        let fixed = s
            .project()
            .fixed_value(of)
            .ok_or_else(|| Problem::new("read the strip and choose a current control"))?;
        Ok(Lane {
            of,
            fixed,
            knob: None,
        })
    }
}
impl Lane {
    fn value(&self, v: &Value) -> Result<f64, Problem> {
        if let Some((e, p)) = self.knob {
            return Ok(p.to_unit(effects::plain(e, p, v)?));
        }
        let text = v
            .as_str()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
            .replace('−', "-");
        let number = |unit: &str| {
            v.as_f64()
                .or_else(|| text.strip_suffix(unit).unwrap_or(&text).trim().parse().ok())
                .ok_or_else(|| Problem::new(format!("write a number in {unit} units")))
        };
        match self.of {
            Automated::Mute(_) => match text.as_str() {
                "on" => Ok(1.),
                "off" => Ok(0.),
                _ => v
                    .as_bool()
                    .map(f64::from)
                    .or_else(|| v.as_f64().filter(|n| matches!(*n, 0. | 1.)))
                    .ok_or_else(|| Problem::new("set mute to on or off")),
            },
            Automated::Pan(_) => Ok(check(number("%")?, -100., 100., "pan")? / 100.),
            Automated::Parameter(..) => check(number("")?, 0., 1., "normalized VST3 value"),
            _ => check(number("db")?, MIN_VOLUME_DB, MAX_VOLUME_DB, "level in dB"),
        }
    }
}

/// Ride a fader, pan, mute, send or effect over part of the song. Choose one shape.
/// Keep the old curve outside the range. Mute always moves in steps.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Write {
    target: Target,
    from: Position,
    /// Return to the previous curve here.
    to: Position,
    /// [song position, value] pairs, in order.
    points: Option<Vec<(Position, Value)>>,
    /// [first value, last value] in the units of the target.
    line: Option<[Value; 2]>,
    /// One constant value.
    hold: Option<Value>,
}
impl Act for Write {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let lane = self.target.lane(s)?;
        let (a, b) = (self.from.read(s.bars())?, self.to.read(s.bars())?);
        if b <= a {
            return Err(Problem::new("choose an end after the start"));
        }
        let points = match (self.points, self.line, self.hold) {
            (Some(list), None, None) if !list.is_empty() => {
                let mut points = Vec::new();
                for (p, v) in list {
                    let t = p.read(s.bars())?;
                    if !(a..=b).contains(&t)
                        || points.last().is_some_and(|&(prev, _)| prev >= t.min(b - 1))
                    {
                        return Err(Problem::new("give increasing points inside the range"));
                    }
                    points.push((t.min(b - 1), lane.value(&v)?));
                }
                points
            }
            (None, Some([first, last]), None) => {
                vec![(a, lane.value(&first)?), (b - 1, lane.value(&last)?)]
            }
            (None, None, Some(value)) => {
                vec![(a, lane.value(&value)?), (b - 1, lane.value(&value)?)]
            }
            _ => return Err(Problem::new("give points, line or hold, just one")),
        };
        s.editor
            .write_automation(lane.of, a..b, &points, lane.fixed)?;
        let total = s.project().points(lane.of).len();
        Ok(json!({"points_on_curve":total}))
    }
}

/// Delete a whole automation curve or its points in a range, end excluded.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Delete {
    target: Target,
    from: Option<Position>,
    to: Option<Position>,
}
impl Act for Delete {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let of = self.target.lane(s)?.of;
        let old = s.project().points(of);
        match (self.from, self.to) {
            (None, None) => s.editor.delete_automation(&[of])?,
            (Some(a), Some(b)) => {
                let range = a.read(s.bars())?..b.read(s.bars())?;
                if range.is_empty() {
                    return Err(Problem::new("choose an end after the start"));
                }
                let ids: Vec<_> = old
                    .iter()
                    .filter(|p| range.contains(&p.tick))
                    .map(|p| p.id)
                    .collect();
                s.editor.delete_points(of, &ids)?;
            }
            _ => return Err(Problem::new("give both from and to or omit both")),
        }
        Ok(json!({"deleted":old.len().saturating_sub(s.project().points(of).len())}))
    }
}

/// Thin out redundant points to simplify an automation curve.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Thin {
    target: Target,
    /// Maximum difference in percent of full travel.
    tolerance: f64,
}
impl Act for Thin {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let of = self.target.lane(s)?.of;
        let removed = s.editor.thin_automation(&[of], self.tolerance / 100.)?;
        Ok(json!({"removed":removed}))
    }
}
