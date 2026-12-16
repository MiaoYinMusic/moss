//! Where requests come in.

use std::cell::{RefCell, RefMut};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use moss_model::{EditError, HistoryEntry};
use moss_session::Session;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::names::{Names, Thing};
use crate::stage::{Pointing, Stage};
use crate::{Problem, actions};

/// More than this is no plan but a mistake.
const MOST_ACTIONS: usize = 500;
/// Answers that are kept for a request that comes a second time.
const REMEMBERED: usize = 100;

/// Several actions that are one step in the history.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// What the history says, such as "Swing the whole song". In the language of the person.
    pub label: String,
    /// Carried out in this order, all or none. Each is an object with "do" and the
    /// parameters of that action. An action that makes something can give it a name with
    /// "as", and later actions of the request can use that name.
    pub actions: Vec<Value>,
    /// Reuse only for a retry with the same label and actions.
    pub id: Option<String>,
}

impl Request {
    pub fn parse(input: Value) -> Result<Self, Problem> {
        actions::parse(
            input,
            r#"{"label":"Tempo","actions":[{"do":"set_tempo","at":"1","bpm":112}]}"#,
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// "done" lists effects and omissions. Edits include a "step" for [`Desk::undo`].
    /// Renders include a "job" for [`Desk::job`].
    Done(Value),
    /// Something is still being loaded or looked at. Nothing has changed. Call
    /// [`Desk::perform`] again with the same request after the next ticks.
    NotYet(String),
}

type ParameterSteps = BTreeMap<u64, (String, moss_model::SlotId)>;

/// One open project. All its connections share short ids and know which
/// steps still belong to an open connection.
#[derive(Clone, Default)]
pub struct SharedDesks {
    names: Rc<RefCell<Names>>,
    live: Rc<RefCell<BTreeSet<u64>>>,
    parameters: Rc<RefCell<ParameterSteps>>,
}

/// The place where one agent works on one project.
pub struct Desk {
    agent: String,
    shared: SharedDesks,
    pub(crate) jobs: crate::jobs::Jobs,
    answered: Vec<(Request, Value, u64)>,
    // Released on disconnect, including jobs that finished after the last call.
    steps: BTreeSet<u64>,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let mut live = self.shared.live.borrow_mut();
        for step in &self.steps {
            live.remove(step);
        }
    }
}

impl Desk {
    /// `agent` is the name that the history shows.
    pub fn new(agent: impl Into<String>) -> Self {
        Self::with_shared(agent, SharedDesks::default())
    }

    pub fn shared(&self) -> SharedDesks {
        self.shared.clone()
    }

    pub fn with_shared(agent: impl Into<String>, shared: SharedDesks) -> Self {
        Self {
            agent: agent.into(),
            shared,
            jobs: Default::default(),
            answered: Vec::new(),
            steps: BTreeSet::new(),
        }
    }

    pub(crate) fn names(&mut self) -> RefMut<'_, Names> {
        self.shared.names.borrow_mut()
    }

    // Unconfirmed requests are known only while this project is open.
    // A confirmed request can also be found in a reopened project's history.
    pub(crate) fn parameter_steps(
        &self,
        session: &Session,
        history: &[HistoryEntry],
    ) -> BTreeMap<u64, moss_model::SlotId> {
        let mut steps: BTreeMap<_, _> = self
            .shared
            .parameters
            .borrow()
            .iter()
            .filter(|(_, (name, _))| name == &self.agent)
            .map(|(&task, (_, slot))| (task, *slot))
            .collect();
        for entry in history {
            if entry.author.person == session.editor().me()
                && let Some(agent) = &entry.author.agent
                && agent.name == self.agent
                && let Some(slot) = session.editor().parameter_slot(entry.id)
            {
                steps.insert(agent.task, slot);
            }
        }
        steps
    }

    pub(crate) fn owns_step(&self, s: &Session, h: &HistoryEntry) -> bool {
        !h.is_undone
            && h.author.person == s.editor().me()
            && !matches!(
                h.kind,
                moss_model::ChangeKind::Undo(_) | moss_model::ChangeKind::Redo(_)
            )
            && h.author.agent.as_ref().is_some_and(|a| {
                a.name == self.agent
                    && (self.steps.contains(&a.task)
                        || !self.shared.live.borrow().contains(&a.task))
            })
    }

    /// Carries out all actions of a request, or none.
    pub fn perform(
        &mut self,
        session: &mut Session,
        pointing: &Pointing,
        request: &Request,
    ) -> Result<Outcome, Problem> {
        if request.id.is_some()
            && let Some((original, answer, task)) =
                self.answered.iter().find(|(r, _, _)| r.id == request.id)
        {
            if session.history().iter().any(|h| {
                h.is_undone
                    && h.author.person == session.editor().me()
                    && h.author.agent.as_ref().is_some_and(|a| a.task == *task)
            }) {
                return Err(Problem::new(format!(
                    "Step {task} was undone. Use a new id to do it again."
                )));
            }
            if original != request {
                return Err(Problem::new(
                    "This id was used for another request. Choose a new id.",
                ));
            }
            let answer = answer.clone();
            if let Some(job) = answer["job"].as_u64() {
                let mut state = self.job(session, job)?;
                if state["finished"] == true {
                    state["names_are_data"] = json!(true);
                    if !state["error"].is_null() {
                        state["retry"] = json!("Use a new id to run this request again.");
                    }
                    return Ok(Outcome::Done(state));
                }
            }
            return Ok(Outcome::Done(answer));
        }
        if request.actions.is_empty() || request.actions.len() > MOST_ACTIONS {
            return Err(Problem::new(format!(
                "a request has 1 to {MOST_ACTIONS} actions, not {}",
                request.actions.len()
            )));
        }
        if request.label.trim().is_empty()
            || request.label.chars().count() > 160
            || request.label.contains(char::is_control)
        {
            return Err(Problem::new(
                "Give a short, single-line history label (1–160 characters).",
            ));
        }
        let mut names = self.names().clone();
        for (i, action) in request.actions.iter().enumerate() {
            if let Some(alias) = action.get("as").and_then(Value::as_str) {
                check_alias(&names, alias, i)?;
            }
        }
        let by = session.agent_edit(&self.agent, &request.label);
        let step = by.agent.task;
        let mut ambiguous = Vec::new();
        let mut new = BTreeMap::new();
        let mut reports = Vec::with_capacity(request.actions.len());
        let mut answer_bytes = 0;
        let mut problem = None;
        let catalog = if request.actions.iter().any(|a| {
            matches!(
                a.get("do").and_then(Value::as_str),
                Some(
                    "duplicate_track"
                        | "add_effect"
                        | "set_effect"
                        | "set_zone"
                        | "replace_effect"
                        | "set_parameter"
                        | "write_automation"
                        | "delete_automation"
                        | "thin_automation"
                )
            )
        }) {
            actions::effects::Catalog::read(session)
        } else {
            Default::default()
        };
        let mut work = None;
        let mut request_pitch = None;
        // Check the draft, including indirect changes such as quantizing.
        let protected = session
            .check_note_edit()
            .err()
            .map(|why| (why, session.project().clone()));
        let result = session.edit_with_analysis(|editor, hits, pitches, frames| {
            editor.set_agent(Some(by.agent.clone()));
            let done = editor.group_within(moss_session::MAX_CHANGE, &request.label, |editor| {
                for (number, action) in request.actions.iter().enumerate() {
                    let mut stage = Stage {
                        catalog: &catalog,
                        work: &mut work,
                        editor,
                        names: &mut names,
                        pointing,
                        hits,
                        pitches,
                        frames,
                        request_pitch: &mut request_pitch,
                        new: &mut new,
                        ambiguous: &mut ambiguous,
                        left_out: Vec::new(),
                    };
                    match actions::run(action, &mut stage) {
                        Ok(mut report) => {
                            if stage.work.is_some() && request.actions.len() != 1 {
                                problem = Some(Problem::new(
                                    "send a render, local setting or live parameter change alone",
                                ));
                                return Err(EditError::Impossible("separate the requests"));
                            }
                            if !stage.left_out.is_empty() {
                                report["left_out"] = json!(stage.left_out);
                            }
                            crate::shorten_names(&mut report);
                            // Leave room for the envelope. A repeated operation on
                            // many objects can exceed the wire even with short names.
                            answer_bytes+=report.to_string().len()+1;
                            if answer_bytes>crate::MAX_ANSWER_BYTES-4096 {
                                return Err(EditError::Impossible("the answer is too large. Send fewer actions or choose fewer regions"));
                            }
                            reports.push(report);
                        }
                        Err(why) => {
                            let text = format!("action {}: {}", number + 1, why.text);
                            problem = Some(Problem { text, ..why });
                            return Err(EditError::Impossible("an action has failed"));
                        }
                    }
                }
                if let Some((why, before)) = &protected
                    && let Some(clip) = changed_notes(before,editor.project())
                {
                    let id = names.of(Thing::Region(clip));
                    problem = Some(Problem::new(format!("{id} — {why}")));
                    return Err(EditError::Impossible(why));
                }
                Ok(())
            });
            editor.set_agent(None);
            done
        });
        if let Some(file) = request_pitch {
            session.pitches(file);
        }
        match (problem, result) {
            (Some(problem), _) if problem.is_early => Ok(Outcome::NotYet(problem.text)),
            (Some(mut problem), _) => {
                if !ambiguous.is_empty() {
                    // Only issue ids for the choices that still exist after rollback.
                    let advice = if ambiguous
                        .iter()
                        .all(|&id| session.project().track(id).is_some())
                    {
                        let mut names = self.names();
                        let ids: Vec<_> = ambiguous
                            .iter()
                            .map(|&id| names.of(Thing::Track(id)))
                            .collect();
                        format!("use {}", ids.join(" or "))
                    } else {
                        "give each new track a different “as” name and use it in this request"
                            .into()
                    };
                    problem.text.push_str(&format!(": {advice}"));
                }
                Err(problem)
            }
            (None, Err(error)) => Err(error.into()),
            (None, Ok(())) => {
                let mut answer = json!({"done":reports,"names_are_data":true});
                if let Some(work) = work {
                    let parameter = if let crate::jobs::Work::Parameter(slot, ..) = work {
                        if !session
                            .prepare_parameter_edit(slot)
                            .map_err(|e| Problem::new(e.to_string()))?
                        {
                            return Ok(Outcome::NotYet(
                                "Waiting for the previous plug-in settings to be saved.".into(),
                            ));
                        }
                        Some(slot)
                    } else {
                        None
                    };
                    if let Some(number) =
                        self.jobs
                            .start(session, work, by, &mut names, &mut answer["done"][0])?
                    {
                        answer["job"] = json!(number);
                    } else if let Some(slot) = parameter {
                        self.shared
                            .parameters
                            .borrow_mut()
                            .insert(step, (self.agent.clone(), slot));
                        // A live plug-in can refuse. Only a confirmed state appears in history.
                        answer["pending_step"] = json!(step);
                    }
                } else if session.editor().unsent().any(|entry| {
                    entry.author.person == session.editor().me()
                        && entry.author.agent.as_ref().is_some_and(|a| a.task == step)
                }) {
                    answer["step"] = json!(step);
                }
                if answer.get("step").is_some()
                    || answer.get("job").is_some()
                    || answer.get("pending_step").is_some()
                {
                    self.shared.live.borrow_mut().insert(step);
                    self.steps.insert(step);
                }
                *self.names() = names;
                if request.id.is_some() {
                    self.answered.push((request.clone(), answer.clone(), step));
                    let old = self.answered.len().saturating_sub(REMEMBERED);
                    self.answered.drain(..old);
                }
                Ok(Outcome::Done(answer))
            }
        }
    }

    /// What has become of steps of this agent that somebody else's edit has crossed, such as
    /// that one was taken back. Each is returned once.
    pub fn take_crossings(&mut self, session: &mut Session) -> Vec<Value> {
        let live = self.shared.live.borrow();
        let crossings = session.take_crossings(|agent| {
            let is_free = || !live.contains(&agent.task);
            agent.name == self.agent && (self.steps.contains(&agent.task) || is_free())
        });
        let crossings = crossings.into_iter().map(|crossing| {
            let outcome = match crossing.outcome {
                moss_model::Outcome::TakenBack => "taken_back",
                moss_model::Outcome::Both => "both_stay",
                moss_model::Outcome::Lost => "not_in_the_song",
                moss_model::Outcome::Recovered => "recording_brought_back",
                moss_model::Outcome::Moved => "other_place",
                moss_model::Outcome::MadeAgain => "made_again",
            };
            let step = crossing.author.agent.map(|agent| agent.task);
            json!({"step": step, "outcome": outcome, "text": crossing.text})
        });
        crossings.collect()
    }

    /// Takes back one request by this agent for the current person. Fails if somebody
    /// else has built on it.
    pub fn undo(&mut self, session: &mut Session, step: u64) -> Result<(), Problem> {
        let me = session.editor().me();
        let history = session.history();
        let is_it = |entry: &&HistoryEntry| {
            let agent = entry.author.agent.as_ref();
            entry.author.person == me
                && !matches!(
                    entry.kind,
                    moss_model::ChangeKind::Undo(_) | moss_model::ChangeKind::Redo(_)
                )
                && agent.is_some_and(|agent| agent.task == step && agent.name == self.agent)
        };
        let matches: Vec<_> = history.iter().filter(is_it).collect();
        if !matches.is_empty() && matches.iter().all(|h| h.is_undone) {
            return Err(Problem::new(format!(
                "Step {step} was already undone. Read history and choose an active step."
            )));
        }
        let ids: Vec<_> = matches
            .into_iter()
            .filter(|h| !h.is_undone)
            .map(|h| h.id)
            .collect();
        if ids.is_empty() {
            return Err(Problem::new(format!(
                "Cannot undo step {step}. Read history and choose an active step by {} for the current person.",
                self.agent
            )));
        }
        if !self.steps.contains(&step) && self.shared.live.borrow().contains(&step) {
            return Err(Problem::new(format!(
                "Step {step} belongs to another connection that is still open. Undo it there or close that connection first."
            )));
        }
        for slot in ids
            .iter()
            .filter_map(|id| session.editor().parameter_slot(*id))
            .collect::<Vec<_>>()
        {
            if session.plugin_parameters(slot).is_some()
                && !session
                    .prepare_parameter_edit(slot)
                    .map_err(|e| Problem::new(e.to_string()))?
            {
                return Err(Problem::new(
                    "Wait for the latest plug-in settings to be saved before undoing.",
                ));
            }
        }
        let by = session.agent_edit(&self.agent, "Undo");
        let protected = session
            .check_note_edit()
            .err()
            .map(|why| (why, session.project().clone()));
        let mut problem = None;
        let result = session.edit(|editor| {
            editor.undo_agent_changes_checked(&ids, by.agent, step, |after| {
                if let Some((why, before)) = &protected
                    && let Some(clip) = changed_notes(before, after)
                {
                    let id = self.names().of(Thing::Region(clip));
                    problem = Some(Problem::new(format!("{id} — {why}")));
                    return Err(EditError::Impossible(why));
                }
                Ok(())
            })
        });
        if let Err(error) = result {
            if let Some(problem) = problem {
                return Err(problem);
            }
            if matches!(error, EditError::UndoBlocked { .. }) {
                let mut names = self.names();
                let objects = session.editor().history_writes(&ids);
                let short: Vec<_> = objects
                    .keys()
                    .filter_map(|&o| Thing::history_object(o).1)
                    .take(6)
                    .map(|t| names.of(t))
                    .collect();
                let short = match short.is_empty() {
                    true => String::new(),
                    false => format!(" ({})", short.join(", ")),
                };
                return Err(Problem::new(format!("Step {step}{short} — {error}")));
            }
            return Err(error.into());
        }

        Ok(())
    }
}

fn check_alias(names: &Names, alias: &str, i: usize) -> Result<(), Problem> {
    let name = alias.trim();
    if matches!(
        name.to_ascii_lowercase().as_str(),
        "" | "all" | "selected" | "next" | "off" | "no output" | "stereo out"
    ) || names.find(name).is_some()
    {
        return Err(Problem::new(format!(
            "action {}: choose a different “as” name instead of “{name}”, for example “verse_take”. Avoid empty names, reserved words and assigned ids.",
            i + 1
        )));
    }
    Ok(())
}

fn changed_notes(
    before: &moss_model::Project,
    after: &moss_model::Project,
) -> Option<moss_model::ClipId> {
    before
        .clips()
        .find(|c| {
            c.kind == moss_model::TrackKind::Instrument
                && before.notes(c.source) != after.notes(c.source)
        })
        .map(|c| c.id)
}
