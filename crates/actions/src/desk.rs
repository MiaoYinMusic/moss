//! Where requests come in.

use std::collections::BTreeMap;

use moss_model::{Agent, EditError, HistoryEntry};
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
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct Request {
    /// What the history says, such as "Swing the whole song". In the language of the person.
    pub label: String,
    /// Carried out in this order, all or none. Each is an object with "do" and the
    /// parameters of that action. An action that makes something can give it a name with
    /// "as", and later actions of the request can use that name.
    pub actions: Vec<Value>,
    /// A number of your own. A request that comes again with the same one is not carried
    /// out twice.
    pub id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// "step", a number for [`Desk::undo`], and "done": for each action what it did, and
    /// what was left out and why.
    Done(Value),
    /// Something is still being loaded or looked at. Nothing has changed. Call
    /// [`Desk::perform`] again with the same request after the next ticks.
    NotYet(String),
}

/// The place where one agent works on one project.
pub struct Desk {
    agent: String,
    names: Names,
    answered: Vec<(String, Value)>,
}

impl Desk {
    /// `agent` is the name that the history shows.
    pub fn new(agent: impl Into<String>) -> Self {
        Self {
            agent: agent.into(),
            names: Names::default(),
            answered: Vec::new(),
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
        let known = |id: &String| self.answered.iter().find(|(other, _)| other == id);
        if let Some((_, answer)) = request.id.as_ref().and_then(known) {
            return Ok(Outcome::Done(answer.clone()));
        }
        if request.actions.is_empty() || request.actions.len() > MOST_ACTIONS {
            return Err(Problem::new(format!(
                "a request has 1 to {MOST_ACTIONS} actions, not {}",
                request.actions.len()
            )));
        }
        let agent = Agent {
            task: next_task(session),
            name: self.agent.clone(),
        };
        let step = agent.task;
        // What was named in a request that fails is not there.
        let mut names = self.names.clone();
        let mut new = BTreeMap::new();
        let mut reports = Vec::with_capacity(request.actions.len());
        let mut problem = None;
        let result = session.edit_with_hits(|editor, hits| {
            editor.set_agent(Some(agent));
            let done = editor.group_within(moss_session::MAX_CHANGE, &request.label, |editor| {
                for (number, action) in request.actions.iter().enumerate() {
                    let mut stage = Stage {
                        editor,
                        names: &mut names,
                        pointing,
                        hits,
                        new: &mut new,
                        left_out: Vec::new(),
                    };
                    match actions::run(action, &mut stage) {
                        Ok(mut report) => {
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
                Ok(())
            });
            editor.set_agent(None);
            done
        });
        match (problem, result) {
            (Some(problem), _) if problem.is_early => Ok(Outcome::NotYet(problem.text)),
            (Some(problem), _) => Err(problem),
            (None, Err(error)) => Err(error.into()),
            (None, Ok(())) => {
                self.names = names;
                let answer = json!({ "step": step, "done": reports });
                if let Some(id) = &request.id {
                    self.answered.push((id.clone(), answer.clone()));
                    let old = self.answered.len().saturating_sub(REMEMBERED);
                    self.answered.drain(..old);
                }
                Ok(Outcome::Done(answer))
            }
        }
    }

    /// Takes back what one request of an agent of this person has done. Fails if somebody
    /// else has built on it.
    pub fn undo(&mut self, session: &mut Session, step: u64) -> Result<(), Problem> {
        let me = session.editor().me();
        let history = session.history();
        let is_it = |entry: &&HistoryEntry| {
            let agent = entry.author.agent.as_ref();
            entry.author.person == me
                && !entry.is_undone
                && agent.is_some_and(|agent| agent.task == step)
        };
        let ids: Vec<_> = history.iter().filter(is_it).map(|entry| entry.id).collect();
        if ids.is_empty() {
            return Err(Problem::new(format!(
                "there is no step {step} that could be undone. The history tells what there is"
            )));
        }
        Ok(session.edit(|editor| editor.undo_changes(&ids))?)
    }
}

/// Also after Moss has been opened again, no two requests of a person have the same one.
fn next_task(session: &Session) -> u64 {
    let me = session.editor().me();
    let history = session.history().into_iter();
    let mine = history.filter(|entry| entry.author.person == me);
    let tasks = mine.filter_map(|entry| entry.author.agent.map(|agent| agent.task));
    tasks.max().unwrap_or(0) + 1
}
