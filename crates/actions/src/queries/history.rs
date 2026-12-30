//! What was done, by whom, and what of it can be undone.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use moss_project_model::{HistoryEntry, PersonId};
use moss_project_session::Session;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{MOST, continuation, controller, target};
use crate::musical_input::position;
use crate::short_ids::Thing;
use crate::{ActionRunner, Problem};

/// Entries of one answer, if it says nothing else.
pub(super) const SHOWN: usize = 20;
/// Trying an undo takes some milliseconds in a long song. The window waits meanwhile.
const TRIALS: Duration = Duration::from_millis(50);

/// Everybody's agents count their own steps.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(untagged)]
pub enum StepNumber {
    /// Of this person.
    Here(u64),
    /// Of somebody else, such as "Ben 96".
    Other(String),
}

impl StepNumber {
    /// Also if an agent writes its own number as a text.
    pub(crate) fn own(&self) -> Option<u64> {
        match self {
            Self::Here(step) => Some(*step),
            Self::Other(text) => text.trim().parse().ok(),
        }
    }
}

/// Their name, with a number if somebody else has the same one.
pub(crate) fn person(s: &Session, id: PersonId) -> String {
    let name = s.editor().name_of(id);
    let people = s.project().people();
    let mut same: Vec<_> = (people.filter(|p| p.name == name)).map(|p| p.id).collect();
    same.sort_unstable();
    let place = same.iter().position(|&other| other == id);
    match place.filter(|_| same.len() > 1) {
        Some(i) => format!("{name} ({})", i + 1),
        None => name,
    }
}

fn is_record(h: &HistoryEntry) -> bool {
    h.is_take_back()
}

/// After redo, the original step is active again.
fn step_of(s: &Session, h: &HistoryEntry) -> Option<StepNumber> {
    let agent = h.author.agent.as_ref().filter(|_| !is_record(h))?;
    Some(match h.author.person == s.editor().me() {
        true => StepNumber::Here(agent.task),
        false => StepNumber::Other(format!("{} {}", person(s, h.author.person), agent.task)),
    })
}

/// Whether this entry belongs to a step as [`step_of`] calls it.
pub(crate) fn is_step(s: &Session, h: &HistoryEntry, step: &StepNumber) -> bool {
    let task = h.author.agent.as_ref().map(|agent| agent.task);
    match step.own() {
        Some(step) => task == Some(step) && h.author.person == s.editor().me() && !is_record(h),
        // Only for a few of them the name has to be put together.
        None => {
            let number = |text: &str| text.rsplit_once(' ')?.1.parse().ok();
            matches!(step, StepNumber::Other(text) if task.is_some() && number(text) == task)
                && step_of(s, h).as_ref() == Some(step)
        }
    }
}

impl ActionRunner {
    pub(super) fn history_page(&mut self, s: &mut Session, skip: usize, limit: usize) -> Value {
        let history = s.history();
        let parameters = self.parameter_steps(s, &history);
        let saved = |task| {
            let step = StepNumber::Here(task);
            history.iter().any(|h| is_step(s, h, &step))
        };
        let pending: Vec<_> = (parameters.iter().rev().skip(skip).take(limit))
            .map(|(&task, &slot)| {
                // Of several parameters, the first ones can be there already.
                if s.parameter_edit_pending(slot, task) {
                    json!({"pending_step":task,"finished":false})
                } else if saved(task) {
                    json!({"pending_step":task,"finished":true,"step":task})
                } else {
                    json!({"pending_step":task,"finished":true,"step":null,"reason":"No separate agent state was saved. Check the plug-in and history before retrying."})
                }
            })
            .collect();

        let start = Instant::now();
        // A step can have several entries.
        let mut tried = BTreeMap::new();
        let mut items = Vec::new();
        // One parameter request can save several successive plug-in states.
        // Keep the last row, but use every entry when undoing the step.
        let mut seen = std::collections::BTreeSet::new();
        let visible: Vec<_> = history
            .iter()
            .rev()
            .filter(|h| {
                let Some(agent) = h.author.agent.as_ref() else {
                    return true;
                };
                is_record(h)
                    || s.editor().parameter_slot(h.id).is_none()
                    || seen.insert((h.author.person, agent.task))
            })
            .collect();
        let more = visible.len().saturating_sub(skip.saturating_add(limit));
        for h in visible.into_iter().skip(skip).take(limit) {
            let mut row = json!({
                "label": h.label, "person": person(s, h.author.person),
                "agent": h.author.agent.as_ref().map(|agent| &agent.name),
                "step": step_of(s, h), "undone": h.is_undone, "unix_ms": h.unix_ms
            });
            let own = step_of(s, h)
                .and_then(|step| step.own())
                .filter(|_| !h.is_undone);
            let undoable = match own.map(|step| (step, tried.get(&step).copied())) {
                None => Some(false),
                Some((_, Some(before))) => Some(before),
                Some((step, None)) if start.elapsed() < TRIALS => {
                    let can = self.can_undo(s, &history, step);
                    tried.insert(step, can);
                    Some(can)
                }
                Some(_) => None,
            };
            if let Some(undoable) = undoable {
                row["undoable"] = json!(undoable);
            }
            items.push(row);
        }
        let mut result = json!({"items":items,"parameter_steps":pending});
        continuation(&mut result, skip, limit, more);
        result
    }

    pub(super) fn step_details(
        &mut self,
        s: &Session,
        step: &StepNumber,
        skip: usize,
    ) -> Result<Value, Problem> {
        use moss_project_model::HistoryObject as H;
        let history = s.history();
        let ids: Vec<_> = (history.iter().filter(|h| is_step(s, h, step)))
            .map(|h| h.id)
            .collect();
        if ids.is_empty() {
            let step = match step {
                StepNumber::Here(step) => step.to_string(),
                StepNumber::Other(step) => format!("“{step}”"),
            };
            return Err(Problem::new(format!(
                "There is no step {step}. Choose a step from read history."
            )));
        }
        let mut names = self.names();
        let at = |t| position(t, s.project().bars());
        let mut answer = json!({"step":step});
        let mut counts = BTreeMap::new();
        let mut more = 0;
        for kind in [
            "tracks",
            "regions",
            "effects",
            "curves",
            "tempo",
            "signatures",
            "keys",
            "chords",
            "markers",
            "sections",
            "sends",
            "groups",
            "zones",
            "project",
        ] {
            answer[kind] = json!([]);
        }
        // What Moss has added to a step since belongs to none of its actions.
        if let [id] = ids[..] {
            let actions = s.editor().actions_of(id);
            more = actions.len().saturating_sub(skip.saturating_add(MOST));
            let rows = actions.iter().enumerate().skip(skip).take(MOST);
            let rows = rows.map(|(i, action)| {
                let mut row = names.row_of(&action.things);
                row["action"] = json!(i + 1);
                row["do"] = json!(action.name);
                if action.is_undone {
                    row["undone"] = json!(true);
                }
                if let Some(ids) = row["ids"].as_array_mut()
                    && ids.len() > SHOWN
                {
                    let hidden = ids.len() - SHOWN;
                    ids.truncate(SHOWN);
                    row["more_ids"] = json!(hidden);
                }
                row
            });
            if !actions.is_empty() {
                answer["actions"] = rows.collect();
            }
        }
        for (object, writes) in s.editor().history_writes(&ids) {
            let (kind, thing) = Thing::history_object(object);
            let count = counts.entry(kind).or_insert(0usize);
            *count += 1;
            if *count <= skip {
                continue;
            }
            if *count - skip > MOST {
                more = more.max(*count - skip - MOST);
                continue;
            }
            let mut fields: Vec<_> = writes.fields.into_iter().map(field_name).collect();
            let mut row = json!({});
            if let Some(thing) = thing {
                row["id"] = json!(names.of(thing));
            }
            match object {
                H::Region(_) => {
                    if writes.added + writes.changed + writes.removed > 0 {
                        fields.push("notes".into());
                    }
                    row["notes"] = json!({"added":writes.added,"changed":writes.changed,"removed":writes.removed});
                }
                H::Curve(of) => {
                    let track = s
                        .project()
                        .track_of(of)
                        .map(|id| names.of(Thing::Track(id)))
                        .unwrap_or_default();
                    row["target"] = target(s, &mut names, &track, of);
                }
                H::Controller(clip, k) => {
                    row["target"] =
                        json!({"region":names.of(Thing::Region(clip)),"controller":controller(k)})
                }
                H::Signature(t) | H::Key(t) => row["at"] = json!(at(t)),
                _ => {}
            }
            if let Some((first, last)) = writes.range {
                if matches!(object, H::Tempo(_)) {
                    row["at"] = json!(at(first));
                } else {
                    row["from"] = json!(at(first));
                    row["to"] = json!(at(last));
                }
            }
            row["fields"] = json!(fields);
            if let Some(rows) = answer[kind].as_array_mut() {
                rows.push(row);
            }
        }
        continuation(&mut answer, skip, MOST, more);
        Ok(answer)
    }
}

fn field_name(field: moss_project_model::Field) -> String {
    use moss_project_model::Field as F;
    match field {
        F::BIRTH => "added",
        F::DELETED => "deleted",
        F::NAME => "name",
        F::COLOUR => "colour",
        F::BPM => "bpm",
        F::SIGNATURE => "signature",
        F::KEY_SIGNATURE => "key_signature",
        F::CHORD => "chord",
        F::ORDER => "order",
        F::VOLUME => "volume_db",
        F::PAN => "pan",
        F::MUTED => "muted",
        F::FLEX => "flex",
        F::OUTPUT => "output",
        F::SHOWN => "shown",
        F::IGNORES_AUTOMATION => "ignores_automation",
        F::STACK => "stack",
        F::STRIP => "strip",
        F::BYPASSED => "bypassed",
        F::STATE => "state",
        F::OWNER => "owner",
        F::SIDE_CHAIN => "side_chain",
        F::INPUT => "input",
        F::INPUT_SLOT => "input_slot",
        F::OUTPUT_NAMES => "output_names",
        F::PLACEMENT => "placement",
        F::LEFT => "left",
        F::RIGHT => "right",
        F::LOOP => "loop_until",
        F::GAIN => "gain_db",
        F::FADE_IN => "fade_in_ms",
        F::FADE_OUT => "fade_out_ms",
        F::FOLLOW_TEMPO => "follow_tempo",
        F::VERSION => "version",
        F::SOURCE => "source",
        F::TAKE => "take",
        F::LENGTH => "length",
        F::START => "start",
        F::KEY => "key",
        F::VELOCITY => "velocity",
        F::AMOUNT => "amount",
        F::BEND | F::LINE_BEND => "bend",
        F::TEMPO => "tempo",
        F::SEND_TO => "to",
        F::LEVEL => "level_db",
        F::TAP => "tap",
        F::FADE_IN_BEFORE => "fade_in_before",
        F::FADE_OUT_AFTER => "fade_out_after",
        F::LAYER_OFFSET => "layer_offset",
        F::LEFT_FRACTION => "left_fraction",
        F::RIGHT_FRACTION => "right_fraction",
        F::PASS_LENGTH => "pass_length",
        F::FADE_IN_CURVE => "fade_in_curve",
        F::FADE_OUT_CURVE => "fade_out_curve",
        F::FADE_TYPE => "fade_type",
        F::COMP_SEAM => "comp_seam",
        F::CROSS_LENGTH => "cross_length",
        F::REVERSE => "reverse",
        F::STRETCH => "stretch_percent",
        F::TRANSPOSE => "transpose",
        F::FINE_TUNE => "fine_tune",
        F::ZONE | F::TURN => "zone",
        F::TURN_OF => "round_robin_of",
        F::LOOP_BOUNCE => "back_and_forth",
        F::LOOP_RELEASE => "loop_in_release",
        F::SHIFT => "shift",
        F::DRIFT_IN => "drift_in",
        F::DRIFT_OUT => "drift_out",
        F::VIBRATO => "vibrato",
        F::NOTE_GAIN => "note_gain",
        F::FORMANT => "formant",
        F::PITCH_PART => "pitch_part",
        F::PITCH_END => "pitch_end",
        F::GROUP_VOLUME => "group_volume",
        F::GROUP_MUTE => "group_mute",
        F::GROUP_PAN => "group_pan",
        F::GROUP_COLOUR => "group_colour",
        F::GROUP_REGION_SELECTION => "group_region_selection",
        F::GROUP_QUANTIZE_LOCKED => "group_quantize_locked",
        F::GROUP_SOLO => "group_solo",
        F::GROUP_RECORD_ENABLE => "group_record_enable",
        F::GROUP_AUTOMATION_MODE => "group_automation_mode",
        f if F::GROUP_SENDS.contains(&f) => "group_sends",
        f if F::MACRO_NAMES.contains(&f) => "macro_name",
        F::PRESET => "preset",
        f if f.0 >= 1000 => return format!("knob {}", f.0 - 1000),
        _ => return format!("field {}", field.0),
    }
    .into()
}
