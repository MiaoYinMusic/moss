//! Track curves and region-backed instrument parameters share one address.
use super::{
    Act, Action, action,
    effects::{self, Param},
};
use crate::{
    Problem,
    action_context::{ActionContext, TrackRef},
    musical_input::{Position, check, percent, position},
    short_ids::Thing,
};
use moss_effects::Parameter;
use moss_project_model::{Automated, Bend, MAX_VOLUME_DB, MIN_VOLUME_DB, Point, Ticks, TrackKind};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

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
/// Use read knobs for names and units on instruments, MIDI effects and audio effects. Plug-in values are normalized (0 to 1).
/// On instrument tracks plug-in curves live in regions and belong to the instrument owner.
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
    knob: Option<(moss_project_model::Device, &'static Parameter)>,
}
impl Target {
    fn lane(self, s: &mut ActionContext) -> Result<Lane, Problem> {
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
                let p = effects::knob(&slot.device, &knob)?;
                if p.fixed {
                    return Err(Problem::new(format!(
                        "No curve can move {}, because it changes the latency. Set it with knobs.",
                        p.name
                    )));
                }
                let fixed = p.to_unit(slot.knobs.get(&p.id).copied().unwrap_or(p.default));
                return Ok(Lane {
                    of: Automated::Knob(slot.id, p.id),
                    fixed,
                    knob: Some((slot.device.clone(), p)),
                });
            }
            Target::Parameter { slot, parameter } => {
                let slot = s.slot(&slot)?;
                if slot.device.has_knobs() {
                    return Err(Problem::new(
                        "Use knob for a built-in effect or instrument. See read knobs.",
                    ));
                }
                // Then the plug-in does not run, and nobody knows its parameters.
                s.editor.check_not_frozen([slot.track])?;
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
                        ..Problem::new(format!(
                            "Ask {who} to edit the instrument’s parameter curves."
                        ))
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
    fn plain(&self, s: &ActionContext, value: f64) -> Value {
        if let Some((_, knob)) = &self.knob
            && knob.needs_text()
        {
            let plain = knob.from_unit(value);
            return if knob.to_unit(plain) == value {
                json!(knob.text(plain))
            } else {
                json!({"raw":value})
            };
        }
        match self.of {
            Automated::Pan(_) => json!(percent(value)),
            Automated::Mute(_) => json!(value >= 0.5),
            Automated::Knob(slot, id) => json!(moss_project_session::Session::knob_in(
                s.project(),
                slot,
                id,
                Some(value)
            )),
            _ => json!(value),
        }
    }

    // Range deletion draws guards to preserve the sound outside the cut.
    // The previous write may already have put both guards there.
    fn release(
        &self,
        s: &mut ActionContext,
        old: &[Point],
        range: std::ops::Range<Ticks>,
    ) -> Result<(), Problem> {
        let of = self.of;
        let points = s.project().points(of);
        let Some(first) = points.first() else {
            return Ok(());
        };
        let old: BTreeSet<_> = old
            .iter()
            .filter(|p| !s.editor.is_automation_guard(p, &range))
            .map(|p| p.id)
            .collect();
        if (points.iter()).any(|p| p.value != first.value || old.contains(&p.id)) {
            return Ok(());
        }
        let value = first.value;
        let is_heard = s.project().heard_curve(of).is_some();
        match of {
            // An external plug-in owns its value, which is not always known here.
            Automated::Parameter(..) | Automated::Tempo => return Ok(()),
            _ if !is_heard || value == self.fixed => {}
            Automated::Pan(id) => s.editor.set_pan(id, value)?,
            Automated::Volume(id) => s.editor.set_volume(id, value)?,
            Automated::Mute(id) => s.editor.mute_tracks(&[id], value >= 0.5)?,
            Automated::Level(id) => s.editor.set_send_level(id, value)?,
            Automated::Knob(slot, id) => {
                let plain =
                    moss_project_session::Session::knob_in(s.project(), slot, id, Some(value));
                s.editor.turn_knobs(slot, &[(id, plain)])?;
            }
        }
        let ids = points.iter().map(|p| p.id).collect::<Vec<_>>();
        s.editor.delete_points(of, &ids)?;
        Ok(())
    }

    fn value(&self, s: &ActionContext, v: &Value) -> Result<f64, Problem> {
        if v.as_object().is_some_and(|o| o.len() == 1)
            && let Some(raw) = v["raw"].as_f64()
        {
            if let Some((_, knob)) = &self.knob {
                let raw = check(raw, 0., 1., "knob travel")?;
                if raw > s.editor.end_of(self.of) {
                    return Err(Problem::new(format!(
                        "{}: this position is past the last known choice. Use a newer Moss.",
                        effects::title(knob)
                    )));
                }
                return Ok(raw);
            }
            if matches!(self.of, Automated::Pan(_)) {
                return check(raw, -1., 1., "pan position");
            }
        }
        if let Some((e, p)) = &self.knob {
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
            Automated::Parameter(..) => check(number("")?, 0., 1., "normalized plug-in value"),
            _ => check(number("db")?, MIN_VOLUME_DB, MAX_VOLUME_DB, "level in dB"),
        }
    }
}

// Region parameters are source events. A bounded song edit must never
// change another pass, even if the request starts in the second pass.
fn check_repeats(s: &mut ActionContext, of: Automated, a: Ticks, b: Ticks) -> Result<(), Problem> {
    if let Automated::Parameter(slot, _) = of
        && let Some(t) = s.project().track_of(of)
        && s.project()
            .track(t)
            .is_some_and(|t| t.kind == TrackKind::Instrument)
        && let Some(c) = s.editor.project().clips_on(t).find(|c| {
            !c.muted
                && c.sound_from == t
                && c.repeats_until > c.end()
                && c.start < b
                && c.repeats_until > a
        })
    {
        let region = s.names.of(Thing::Region(c.id));
        let slot = s.names.of(Thing::Slot(slot));
        return Err(Problem::new(format!(
            "{region} repeats the same {slot} curve. Set loop_until to off and use copy_regions for independent passes."
        )));
    }
    Ok(())
}

#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
enum Row {
    Straight(Position, Value),
    Bent(Position, Value, f64),
}

/// Ride a fader, pan, mute, send or effect over part of the song. Choose one shape.
/// Lines between points are straight in control travel. A bend makes one a curve. Mute steps fade over 4 ms after the point.
/// Return to the old curve unless keep_last is true. A volume of -96 dB is silent immediately.
/// A raw position past the last known item of a list needs a newer Moss.
/// For region parameters, turn loops into independent copies first.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Write {
    target: Target,
    from: Position,
    /// End excluded. A point at to lands 1/16 of a tick earlier. At a jump here the return replaces the second value unless keep_last is true.
    to: Position,
    /// Hold the final value until the next later point, or through the rest of the song.
    #[serde(default)]
    keep_last: bool,
    /// [song position, value] or [song position, value, bend] in order. Two values at one position make a jump.
    /// Bend shapes the line to the next point, from -1 (moves late) over 0 (straight) to 1 (moves early). Mute takes none.
    /// To copy read automation, use exact instead of value when present (raw knob travel 0 to 1 or pan -1 to 1), and its bend.
    #[schemars(length(min = 1))]
    points: Option<Vec<Row>>,
    /// [first value, last value] in the units of the target.
    line: Option<[Value; 2]>,
    /// One constant value.
    hold: Option<Value>,
}
fn straight(ends: [(Ticks, f64); 2]) -> Vec<(Ticks, f64, Bend)> {
    ends.map(|(t, value)| (t, value, Bend::STRAIGHT)).into()
}

impl Act for Write {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let lane = self.target.lane(s)?;
        let (a, b) = (self.from.read(s.bars())?, self.to.read(s.bars())?);
        if b <= a {
            return Err(Problem::new("choose an end after the start"));
        }
        check_repeats(s, lane.of, a, b)?;
        let read = |field: &str, v: &Value| {
            lane.value(s, v).map_err(|e| Problem {
                text: format!("{field}: {}", e.text),
                ..e
            })
        };
        let points = match (self.points, self.line, self.hold) {
            (Some(list), None, None) if !list.is_empty() => {
                let mut points: Vec<(Ticks, f64, Bend)> = Vec::new();
                for row in list {
                    let (p, v, bend) = match row {
                        Row::Straight(p, v) => (p, v, 0.),
                        Row::Bent(p, v, bend) => (p, v, check(bend, -1., 1., "bend")?),
                    };
                    let t = p.read(s.bars())?;
                    if !(a..=b).contains(&t)
                        || points.last().is_some_and(|prev| prev.0 > t)
                        || points.len() >= 2 && points[points.len() - 2].0 == t
                    {
                        return Err(Problem::new(
                            "Give points in time order inside the range, at most two at one position.",
                        ));
                    }
                    let bend = Bend::new(bend).unwrap_or_default();
                    points.push((t, read("points", &v)?, bend));
                }
                // At the excluded end the second value is the return to
                // the old curve. Keep the incoming value on the last tick.
                if points.last().is_some_and(|p| p.0 == b) {
                    if !self.keep_last && points.len() >= 2 && points[points.len() - 2].0 == b {
                        points.pop();
                    }
                    for p in points.iter_mut().rev().take_while(|p| p.0 == b) {
                        p.0 = b - 1;
                    }
                }
                points
            }
            (None, Some([first, last]), None) => {
                straight([(a, read("line", &first)?), (b - 1, read("line", &last)?)])
            }
            (None, None, Some(value)) => {
                let value = read("hold", &value)?;
                straight([(a, value), (b - 1, value)])
            }
            _ => return Err(Problem::new("give points, line or hold, just one")),
        };
        s.editor
            .write_lines(lane.of, a..b, &points, lane.fixed, self.keep_last)?;
        let total = s.project().points(lane.of).len();
        let mut result = json!({"points_on_curve":total});
        if let Automated::Parameter(..) = lane.of
            && let Some(track) = s.project().track_of(lane.of)
            && s.project()
                .track(track)
                .is_some_and(|t| t.kind == TrackKind::Instrument)
        {
            let mut covered = a;
            let mut spans: Vec<_> = s
                .project()
                .clips_on(track)
                .filter(|c| !c.muted && c.pinned.is_none() && c.sound_from == track)
                .map(|c| (c.start.max(c.start - c.source_start), c.repeats_until))
                .collect();
            spans.sort_unstable();
            for (from, to) in spans {
                if from > covered {
                    break;
                }
                covered = covered.max(to);
            }
            if covered < b {
                result["remarks"] = json!([format!(
                    "Automation was written only inside MIDI regions. The first gap starts at {}.",
                    position(covered, s.bars())
                )]);
                return Ok(result);
            }
        }
        if let Some(&(_, last, _)) = points.last()
            && let Some(curve) = s.project().curve(lane.of)
        {
            let at_end = curve.at(b as f64);
            if (at_end - last).abs() > 1e-12 {
                let mut returns = lane
                    .knob
                    .as_ref()
                    .and_then(|(_, knob)| effects::list_automation_value(knob, at_end))
                    .unwrap_or_else(|| json!({"value":lane.plain(s,at_end)}));
                returns["at"] = json!(position(b, s.bars()));
                result["returns_to"] = returns;
            }
        }
        Ok(result)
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
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let lane = self.target.lane(s)?;
        let of = lane.of;
        let range = match (self.from, self.to) {
            (None, None) => None,
            (Some(a), Some(b)) => {
                let range = a.read(s.bars())?..b.read(s.bars())?;
                if range.is_empty() {
                    return Err(Problem::new("choose an end after the start"));
                }
                check_repeats(s, of, range.start, range.end)?;
                Some(range)
            }
            _ => return Err(Problem::new("give both from and to or omit both")),
        };
        if let Automated::Parameter(slot, parameter) = of
            && let Some(track) = s.project().track_of(of)
            && s.project()
                .track(track)
                .is_some_and(|t| t.kind == TrackKind::Instrument)
            && let Some(kind) = s.project().parameter_kind(slot, parameter)
        {
            for c in s
                .editor
                .project()
                .clips_on(track)
                .filter(|c| c.sound_from == track)
            {
                if let Some(owner) = s.editor.notes_locked_by(c.source)
                    && s.editor.project().controls(c.source).iter().any(|event| {
                        event.kind == kind
                            && range.as_ref().is_none_or(|r| {
                                !c.muted
                                    && (c.source_start..c.source_end).contains(&event.tick)
                                    && r.contains(&c.to_timeline(event.tick))
                            })
                    })
                {
                    s.left_out.push(json!({"region":s.names.of(Thing::Region(c.id)), "name":c.name,
                        "owner":s.editor.name_of(owner),"reason":"Ask the owner to delete these parameter points."}));
                }
            }
        }
        let deleted = if let Some(range) = range {
            let old = s.project().points(of);
            let deleted = s
                .editor
                .delete_automation_range(of, range.clone(), lane.fixed)?;
            if deleted > 0 {
                lane.release(s, &old, range)?;
            }
            deleted
        } else {
            let old = s.project().points(of).len();
            s.editor.delete_automation(&[of])?;
            old.saturating_sub(s.project().points(of).len())
        };
        Ok(json!({"deleted":deleted,"points_on_curve":s.project().points(of).len()}))
    }
}

/// Thin out redundant points to simplify an automation curve.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Thin {
    target: Target,
    /// Maximum difference from 0 to 100 percent of full travel.
    #[schemars(range(min = 0, max = 100))]
    tolerance: f64,
}
impl Act for Thin {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let of = self.target.lane(s)?.of;
        check(self.tolerance, 0., 100., "tolerance in percent")?;
        let removed =
            moss_project_session::thin_automation(s.editor, &[of], self.tolerance / 100.)?;
        Ok(json!({"removed":removed}))
    }
}
