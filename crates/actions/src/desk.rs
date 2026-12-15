//! Where requests come in.

use std::collections::{BTreeMap, BTreeSet};

use moss_model::{EditError, HistoryEntry};
use moss_session::Session;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::names::Names;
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

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// "done" lists effects and omissions. Edits include a "step" for [`Desk::undo`].
    /// Renders include a "job" for [`Desk::job`].
    Done(Value),
    /// Something is still being loaded or looked at. Nothing has changed. Call
    /// [`Desk::perform`] again with the same request after the next ticks.
    NotYet(String),
}

/// The place where one agent works on one project.
pub struct Desk {
    agent: String,
    names: Names,
    pub(crate) jobs: crate::jobs::Jobs,
    answered: Vec<(Request, Value, u64)>,
    // Two clients can give the same display name. Each can undo only its own work.
    steps: BTreeSet<u64>,
    pub(crate) parameter_steps: BTreeMap<u64, moss_model::SlotId>,
}

impl Desk {
    /// `agent` is the name that the history shows.
    pub fn new(agent: impl Into<String>) -> Self {
        Self {
            agent: agent.into(),
            names: Names::default(),
            jobs: Default::default(),
            answered: Vec::new(),
            steps: BTreeSet::new(),
            parameter_steps: BTreeMap::new(),
        }
    }

    pub(crate) fn names(&mut self) -> &mut Names {
        &mut self.names
    }

    /// Carries out all actions of a request, or none.
    pub fn perform(
        &mut self,
        session: &mut Session,
        pointing: &Pointing,
        request: &Request,
    ) -> Result<Outcome, Problem> {
        if request.id.is_some()
            && let Some((original, answer, _)) =
                self.answered.iter().find(|(r, _, _)| r.id == request.id)
        {
            if original != request {
                return Err(Problem::new(
                    "This id was used for another request. Choose a new id.",
                ));
            }
            return Ok(Outcome::Done(answer.clone()));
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
        let by = session.agent_edit(&self.agent, &request.label);
        let step = by.agent.task;
        let mut names = self.names.clone();
        let mut new = BTreeMap::new();
        let mut reports = Vec::with_capacity(request.actions.len());
        let mut problem = None;
        let catalog = if request.actions.iter().any(|a| {
            matches!(
                a.get("do").and_then(Value::as_str),
                Some(
                    "duplicate_track"
                        | "add_effect"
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
                    && let Some(clip) = before.clips().find(|c| {
                        c.kind == moss_model::TrackKind::Instrument
                            && before.notes(c.source) != editor.project().notes(c.source)
                    })
                {
                    let id = names.of(crate::names::Thing::Region(clip.id));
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
            (Some(problem), _) => {
                self.names.keep_existing(names, session.project());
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
                        self.parameter_steps.insert(step, slot);
                        // A live plug-in can refuse. Only a confirmed state appears in history.
                        answer["pending_step"] = json!(step);
                        self.steps.insert(step);
                    }
                } else if session.editor().unsent().any(|entry| {
                    entry.author.person == session.editor().me()
                        && entry.author.agent.as_ref().is_some_and(|a| a.task == step)
                }) {
                    answer["step"] = json!(step);
                }
                if answer.get("step").is_some() || answer.get("job").is_some() {
                    self.steps.insert(step);
                }
                self.names = names;
                if request.id.is_some() {
                    self.answered.push((request.clone(), answer.clone(), step));
                    let old = self.answered.len().saturating_sub(REMEMBERED);
                    self.answered.drain(..old);
                }
                Ok(Outcome::Done(answer))
            }
        }
    }

    /// Takes back one request by this agent for the current person. Fails if somebody
    /// else has built on it.
    pub fn undo(&mut self, session: &mut Session, step: u64) -> Result<(), Problem> {
        if !self.steps.contains(&step) {
            return Err(Problem::new("Choose a step made on this connection."));
        }
        let me = session.editor().me();
        let history = session.history();
        let is_it = |entry: &&HistoryEntry| {
            let agent = entry.author.agent.as_ref();
            entry.author.person == me
                && !entry.is_undone
                && agent.is_some_and(|agent| agent.task == step && agent.name == self.agent)
        };
        let ids: Vec<_> = history.iter().filter(is_it).map(|entry| entry.id).collect();
        if ids.is_empty() {
            return Err(Problem::new(format!(
                "there is no step {step} that could be undone. The history tells what there is"
            )));
        }
        if let Some(&slot) = self.parameter_steps.get(&step)
            && session.plugin_parameters(slot).is_some()
            && !session
                .prepare_parameter_edit(slot)
                .map_err(|e| Problem::new(e.to_string()))?
        {
            return Err(Problem::new(
                "Wait for the latest plug-in settings to be saved before undoing.",
            ));
        }
        let by = session.agent_edit(&self.agent, "Undo");
        session.edit(|editor| editor.undo_agent_changes(&ids, by.agent, step))?;
        self.answered.retain(|(_, _, task)| *task != step);
        Ok(())
    }
}
