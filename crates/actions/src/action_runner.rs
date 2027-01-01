//! Run the requests of one agent, remember what its list numbers mean, and undo its steps.

use std::cell::{RefCell, RefMut};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

use moss_project_model::{
    Agent, ChangeId, ChangeKind, ClipId, EditError, HistoryEntry, LeftOut, NewNote, Project,
    TrackId, TrackKind,
};
use moss_project_session::Session;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::action_context::{ActionContext, Pointing};
use crate::collaborator_changes::{ANSWER_OVERHEAD_BYTES, with_sharing};
use crate::jobs::{Jobs, Local, Work};
use crate::list_numbers::{ListNumbers, Numbering};
use crate::queries::{StepNumber, is_step, person};
use crate::short_ids::{ShortIds, Thing};
use crate::{Problem, actions};

/// More than this is no plan but a mistake.
const MOST_ACTIONS: usize = 500;
/// Leave room for the envelope and for what others did.
const ANSWER_REPORT_BYTES: usize = crate::MAX_ANSWER_BYTES - ANSWER_OVERHEAD_BYTES;
/// Enough for a short status once the edits have already been committed.
const LOCAL_REPORT_BYTES: usize = 128;
/// Answers that are kept for a request that comes a second time.
const REMEMBERED: usize = 100;
/// What an undo in part names of what it left.
const LEFT_OUT: usize = 100;
/// Steps that a refused undo names, and how long it looks for them. The window waits
/// meanwhile, and with 60,000 notes each try takes a good part of a second.
const IN_THE_WAY: usize = 30;
const SEARCH: Duration = Duration::from_millis(250);

/// Several actions that are one step in the history.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// What the history says, such as "Swing the whole song". In the language of the person.
    pub label: String,
    /// Carried out in this order, all or none. Only what prepares a recording on this Mac
    /// comes after that, see [`Last`]. Each is an object with "do" and the parameters of
    /// that action. An action that makes something can give it a name with
    /// "as", and later actions of the request can use that name.
    pub actions: Vec<Value>,
    /// Reuse only for a retry with the same label and actions.
    pub id: Option<String>,
}

/// What prepares a recording on this Mac at the end of a request, by the place in it.
#[derive(Default)]
struct Last(Vec<(usize, Vec<TrackId>, Local)>);

impl Last {
    /// Everything else that is no edit has to come alone.
    fn take(&mut self, request: &Request, at: usize, work: Option<Work>) -> Result<(), Problem> {
        let name = |at: usize| request.actions[at]["do"].as_str().unwrap_or_default();
        let why = match work {
            Some(Work::Local(tracks, local)) if local.may_follow_edits() => {
                self.0.push((at, tracks, local));
                return Ok(());
            }
            Some(_) => "send this action alone".to_owned(),
            None => match self.0.first() {
                Some((first, ..)) => format!("put this before {}", name(*first)),
                None => return Ok(()),
            },
        };
        let text = format!("action {}: {}: {why}", at + 1, name(at));
        Err(Problem::new(text))
    }

    /// The edits are made by now, so `done` tells what goes wrong. The first failure is
    /// the end, because the rest builds on it.
    fn run(
        self,
        done: &mut Value,
        mut answer_bytes: usize,
        mut prepare: impl FnMut(&[TrackId], Local, &mut Value) -> Result<(), Problem>,
    ) {
        let mut failed = None;
        for (at, tracks, local) in self.0 {
            let report = &mut done[at];
            let result = match failed {
                Some(number) => Err(Problem::new(format!(
                    "not done, because action {number} has failed"
                ))),
                None => prepare(&tracks, local, report),
            };
            if let Err(problem) = result {
                report["error"] = json!(problem.text);
                failed.get_or_insert(at + 1);
            }
            answer_bytes -= LOCAL_REPORT_BYTES;
            let size = report.to_string().len() + 1;
            if answer_bytes + size <= ANSWER_REPORT_BYTES {
                answer_bytes += size;
            } else {
                *report = json!({"local":true,"truncated":true});
                if failed.is_some() {
                    report["error"] =
                        json!("Could not prepare the tracks. Read their current settings.");
                }
                answer_bytes += report.to_string().len() + 1;
            }
        }
    }
}

#[cfg(test)]
#[test]
fn large_local_reports_leave_room_for_the_step_and_other_results() {
    let mut answer = json!({
        "step":7,"done":[{"track":"t1"},{"local":true},{"local":true},{"local":true}]
    });
    let mut last = Last::default();
    for at in 1..=3 {
        last.0.push((
            at,
            Vec::new(),
            Local::Arm {
                on: true,
                linked: true,
            },
        ));
    }
    let used = ANSWER_REPORT_BYTES - 64;
    let moved: Vec<_> = (3..23)
        .map(|n| json!({"track":format!("t{n}"),"armed":true}))
        .collect();
    let mut replies = [
        Ok(json!([{"track":"t2","armed":true}])),
        Ok(json!(moved)),
        Err(Problem::new("Could not arm ".repeat(100))),
    ]
    .into_iter();
    last.run(&mut answer["done"], used, |_, _, report| {
        report["moved_with"] = replies.next().unwrap()?;
        Ok(())
    });
    assert_eq!(answer["step"], 7);
    assert_eq!(answer["done"][0]["track"], "t1");
    assert_eq!(answer["done"][1]["moved_with"][0]["track"], "t2");
    assert_eq!(answer["done"][2], json!({"local":true,"truncated":true}));
    assert_eq!(answer["done"][3]["truncated"], true);
    assert!(answer["done"][3]["error"].is_string());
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
    /// "done" lists effects and omissions. Edits include a "step" for [`ActionRunner::undo`].
    /// Renders include a "job" for [`ActionRunner::job`].
    Done(Value),
    /// Something is still being loaded or looked at. Nothing has changed. Call
    /// [`ActionRunner::perform_waiting`] with the same request after the next ticks.
    NotYet(String),
}

/// One for each request that may have to wait. The connection can read a list again
/// meanwhile, and whoever sent the request did not know the new numbers.
#[derive(Default)]
pub struct Waiting(Option<ListNumbers>);

/// Which step to take back. A number stands for a whole step.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Undo {
    pub step: Option<StepNumber>,
    /// Undo all of these in one step, newest first.
    pub steps: Option<Vec<StepNumber>>,
    /// Keep what later work depends on.
    #[serde(default)]
    pub partly: bool,
    /// Only these actions of the step, by their place in the request, from 1.
    pub actions: Option<Vec<usize>>,
}

/// What of the steps goes.
#[derive(Clone, Copy)]
enum Part<'a> {
    All,
    /// All that nothing later depends on.
    Safe,
    /// These actions of the first step.
    Actions(&'a [usize]),
}

impl Undo {
    pub fn parse(input: Value) -> Result<Self, Problem> {
        actions::parse(input, r#"{"step":2}"#)
    }
}

impl From<u64> for Undo {
    fn from(step: u64) -> Self {
        Self {
            step: Some(StepNumber::Here(step)),
            steps: None,
            partly: false,
            actions: None,
        }
    }
}

struct Answer {
    person: moss_project_model::PersonId,
    /// In another one, the same request is another edit.
    alternative: ChangeId,
    agent: String,
    request: Request,
    value: Value,
    task: u64,
}

type ParameterSteps = BTreeMap<u64, (String, moss_project_model::SlotId)>;

/// One open project. All its connections share short ids and know which
/// steps still belong to an open connection.
#[derive(Clone, Default)]
pub struct SharedRunnerState {
    pub(crate) names: Rc<RefCell<ShortIds>>,
    pub(crate) jobs: Rc<RefCell<crate::jobs::Jobs>>,
    answered: Rc<RefCell<VecDeque<Rc<Answer>>>>,
    pub(crate) live: Rc<RefCell<BTreeSet<u64>>>,
    parameters: Rc<RefCell<ParameterSteps>>,
    previous: Rc<RefCell<BTreeMap<String, BTreeSet<crate::list_numbers::Key>>>>,
}

/// The place where one agent works on one project. Every connection has its own, so that
/// what it was told is never mixed up with what another one was told.
pub struct ActionRunner {
    pub(crate) agent: String,
    pub(crate) shared: SharedRunnerState,
    // A replay also binds this id to its content on this connection.
    answered: VecDeque<Rc<Answer>>,
    // Released on disconnect, including jobs that finished after the last call.
    pub(crate) steps: BTreeSet<u64>,
    /// What “note 3” means to it.
    pub(crate) numbers: ListNumbers,
    /// The alternative that it has read last. It cannot edit another one.
    alternative: Option<ChangeId>,
    /// How much of the history of each alternative it has heard of, see [`Self::others`].
    pub(crate) told: BTreeMap<ChangeId, usize>,
}

/// Its name, if the window shows several.
pub(crate) fn open_alternative(session: &Session) -> Option<String> {
    let has_several = session.alternatives().len() > 1;
    has_several.then(|| session.editor().alternative_name())
}

/// Whether what an agent has read last is still open. One that has read nothing knows Main if the
/// window shows only that.
fn is_open(session: &Session, known: Option<ChangeId>) -> bool {
    match known {
        Some(known) => known == session.editor().alternative(),
        None => session.alternatives().len() == 1,
    }
}

impl Drop for ActionRunner {
    fn drop(&mut self) {
        self.shared
            .previous
            .borrow_mut()
            .entry(self.agent.clone())
            .or_default()
            .extend(self.numbers.keys());
        let mut live = self.shared.live.borrow_mut();
        for step in &self.steps {
            live.remove(step);
        }
    }
}

impl ActionRunner {
    /// `agent` is the name that the history shows.
    pub fn new(agent: impl Into<String>) -> Self {
        Self::with_shared(agent, SharedRunnerState::default())
    }

    pub fn shared(&self) -> SharedRunnerState {
        self.shared.clone()
    }

    pub fn with_shared(agent: impl Into<String>, shared: SharedRunnerState) -> Self {
        let agent = agent.into();
        let numbers = ListNumbers::starting(shared.previous.borrow().get(&agent));
        Self {
            agent,
            shared,
            answered: VecDeque::new(),
            steps: BTreeSet::new(),
            numbers,
            alternative: None,
            told: BTreeMap::new(),
        }
    }

    /// Before an answer that shows the song. Numbers of another alternative mean nothing here.
    pub(crate) fn begin_reading(&mut self, session: &Session) {
        let open = session.editor().alternative();
        if self.alternative.is_some_and(|known| known != open) {
            self.numbers.forget();
        }
    }

    /// The agent has seen the open alternative, so it may edit it. The answer names it if it
    /// was another one before.
    pub(crate) fn has_read(&mut self, session: &Session, answer: &mut Value) {
        let editor = session.editor();
        if !is_open(session, self.alternative.replace(editor.alternative())) {
            answer["alternative"] = json!(editor.alternative_name());
        }
    }

    /// What the agent knows. An edit that it sends now is meant for this alternative.
    pub fn alternative(&self) -> Option<ChangeId> {
        self.alternative
    }

    /// A person can have opened another alternative since the agent has read `known`.
    pub fn check_alternative(
        &self,
        session: &Session,
        known: Option<ChangeId>,
    ) -> Result<(), Problem> {
        if is_open(session, known) {
            return Ok(());
        }
        let name = session.editor().alternative_name();
        Err(Problem::new(format!(
            "The window shows the alternative “{name}” now, and nothing was changed. Look at it or \
             read it first, because it can differ from what you know."
        )))
    }

    pub(crate) fn names(&mut self) -> RefMut<'_, ShortIds> {
        self.shared.names.borrow_mut()
    }

    /// The ids by which an agent knows these tracks.
    pub fn ids_of(&mut self, tracks: &[TrackId]) -> Vec<String> {
        let mut names = self.names();
        let tracks = tracks.iter().map(|id| Thing::Track(*id));
        tracks.map(|track| names.of(track)).collect()
    }

    // Unconfirmed requests are known only while this project is open.
    // A confirmed request can also be found in a reopened project's history.
    pub(crate) fn parameter_steps(
        &self,
        session: &Session,
        history: &[HistoryEntry],
    ) -> BTreeMap<u64, moss_project_model::SlotId> {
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

    fn remember(&mut self, answer: Rc<Answer>) {
        if self.answered.len() == REMEMBERED {
            self.answered.pop_front();
        }
        self.answered.push_back(answer);
    }

    /// The answer to a request that came before, maybe on another connection. Nothing is
    /// carried out again, and the answer says so: a new conversation of the same agent can
    /// use the same id and words for “selected” and mean something else.
    fn repeated(
        &mut self,
        session: &mut Session,
        request: &Request,
    ) -> Result<Option<Value>, Problem> {
        if request.id.is_none() {
            return Ok(None);
        }
        let person = session.editor().me();
        let open = session.editor().alternative();
        let is_here = |a: &&Rc<Answer>| a.person == person && a.alternative == open;
        let mut here = self.answered.iter().filter(is_here);
        let saved = match here.find(|a| a.request.id == request.id).cloned() {
            Some(saved) if saved.request != *request => {
                return Err(Problem::new(
                    "This id was used for another request. Choose a new id.",
                ));
            }
            Some(saved) => saved,
            None => {
                let is_same =
                    |a: &&Rc<Answer>| is_here(a) && a.agent == self.agent && a.request == *request;
                let shared = self
                    .shared
                    .answered
                    .borrow()
                    .iter()
                    .rev()
                    .find(is_same)
                    .cloned();
                let Some(saved) = shared else {
                    return Ok(None);
                };
                self.remember(saved.clone());
                saved
            }
        };
        let task = saved.task;
        let is_undone = |h: &HistoryEntry| {
            let agent = h.author.agent.as_ref();
            h.is_undone && h.author.person == person && agent.is_some_and(|a| a.task == task)
        };
        let history = session.history();
        if history.iter().any(is_undone) {
            return Err(Problem::new(format!(
                "Step {task} was undone. Use a new id to do it again."
            )));
        }
        let mut answer = saved.value.clone();
        let mut repeated =
            "This id was carried out before and not again. Use a new id to do it again.";
        if let Some(job) = answer["job"].as_u64() {
            match self.job(session, job) {
                Ok(state) if state["finished"] == true => {
                    answer = state;
                    answer["names_are_data"] = json!(true);
                }
                Ok(_) => {}
                Err(_) => {
                    answer.as_object_mut().unwrap().remove("job");
                    if let Some(report) = answer["done"][0].as_object_mut() {
                        report.remove("queued");
                    }
                    let step = StepNumber::Here(task);
                    if history.iter().any(|h| is_step(session, h, &step)) {
                        answer["step"] = json!(task);
                        repeated = "This request was already carried out. Its job result is no longer kept.";
                    } else {
                        repeated = "This id was used before. Its job result is no longer kept. \
                                    Use read with kind \"history\" to check for project edits.";
                    }
                }
            }
        }
        answer["repeated"] = json!(repeated);
        Ok(Some(answer))
    }

    /// Carries out all actions of a request, or none.
    pub fn perform(
        &mut self,
        session: &mut Session,
        pointing: &Pointing,
        request: &Request,
    ) -> Result<Outcome, Problem> {
        self.perform_waiting(session, pointing, request, &mut Waiting::default())
    }

    /// Like [`Self::perform`], again and again until the request does not have to wait.
    pub fn perform_waiting(
        &mut self,
        session: &mut Session,
        pointing: &Pointing,
        request: &Request,
        waiting: &mut Waiting,
    ) -> Result<Outcome, Problem> {
        let outcome = self.attempt(session, pointing, request, waiting.0.as_ref());
        if matches!(outcome, Ok(Outcome::NotYet(_))) {
            waiting.0.get_or_insert_with(|| self.numbers.clone());
        }
        outcome
    }

    fn attempt(
        &mut self,
        session: &mut Session,
        pointing: &Pointing,
        request: &Request,
        sent_with: Option<&ListNumbers>,
    ) -> Result<Outcome, Problem> {
        if let Some(answer) = self.repeated(session, request)? {
            return Ok(Outcome::Done(with_sharing(session, answer)));
        }
        self.check_alternative(session, self.alternative)?;
        self.alternative = Some(session.editor().alternative());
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
        self.names().name_conflicts(session.project());
        let mut names = self.names().clone();
        let mut aliases = BTreeMap::new();
        for (i, action) in request.actions.iter().enumerate() {
            for alias in ["as", "slot_as"]
                .into_iter()
                .filter_map(|key| action.get(key).and_then(Value::as_str))
            {
                check_alias(&names, alias, i)?;
                aliases.insert(alias.trim().to_owned(), i + 1);
            }
        }
        let mut lost_files = BTreeSet::new();
        if request.actions.iter().any(|a| a["do"] == "add_audio") {
            if session.transport().recording {
                return Err(Problem::new("Stop recording before you add an audio file."));
            }
            // The edit below cannot ask the session who may have a file.
            lost_files.extend(
                session
                    .editor()
                    .audio_files()
                    .iter()
                    .map(|f| f.file)
                    .filter(|&file| {
                        session.file_state(file) == moss_project_session::FileState::Missing
                            && !session.is_with_others(file)
                    }),
            );
        }
        let by = session.agent_edit(&self.agent, &request.label);
        let step = by.agent.task;
        let mut ambiguous = Vec::new();
        let mut new = BTreeMap::new();
        let mut reports = Vec::with_capacity(request.actions.len());
        let mut answer_bytes = 0;
        let mut problem = None;
        let mut catalog = if request.actions.iter().any(|a| {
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
            ) || a["automation"] == true
        }) {
            actions::effects::Catalog::read(session)
        } else {
            Default::default()
        };
        if request
            .actions
            .iter()
            .any(|a| a["do"] == "set_region" && a["gain_db"].is_number())
        {
            use moss_project_session::SlotStatus;
            let project = session.project();
            catalog.live_instruments = project
                .tracks_in_order()
                .into_iter()
                .filter_map(|t| project.instrument(t.id))
                .filter(|i| {
                    matches!(
                        session.slot_state(i.id).status,
                        SlotStatus::Ready | SlotStatus::Late
                    )
                })
                .map(|i| i.id)
                .collect();
        }
        let mut work = None;
        let mut last = Last::default();
        let mut request_pitch = None;
        let mut request_overview = None;
        // Check the draft, including indirect changes such as quantizing.
        let protected = session
            .check_note_edit()
            .err()
            .map(|why| (why, session.project().clone()));
        let presets = session.instrument_presets();
        let result = session.edit_with_analysis(|editor, hits, pitches, frames| {
            editor.set_agent(Some(by.agent.clone()));
            let done = editor.group_within(moss_project_session::MAX_CHANGE, &request.label, |editor| {
                let mut numbers = Numbering::default();
                if request.actions.len() > 1 {
                    numbers.before = Some(editor.keep_project());
                }
                for (number, action) in request.actions.iter().enumerate() {
                    // Earlier actions can add, delete or rename a namesake.
                    if number > 0 {
                        names.name_conflicts(editor.project());
                    }
                    editor.begin_action(action["do"].as_str().unwrap_or_default());
                    let mut stage = ActionContext {
                        catalog: &catalog,
                        presets: &presets,
                        work: &mut work,
                        editor,
                        names: &mut names,
                        known: &self.numbers,
                        sent_with,
                        numbers: &mut numbers,
                        pointing,
                        hits,
                        pitches,
                        frames,
                        lost_files: &lost_files,
                        request_pitch: &mut request_pitch,
                        request_overview: &mut request_overview,
                        aliases: &aliases,
                        new: &mut new,
                        ambiguous: &mut ambiguous,
                        left_out: Vec::new(),
                    };
                    match actions::run(action, &mut stage) {
                        Ok(mut report) => {
                            if request.actions.len() > 1
                                && let Err(why) = last.take(request, number, stage.work.take())
                            {
                                problem = Some(why);
                                return Err(EditError::Impossible("separate the requests"));
                            }
                            if !stage.left_out.is_empty() {
                                report["left_out"] = json!(stage.left_out);
                            }
                            crate::tidy_reply(&mut report);
                            answer_bytes += if last.0.last().is_some_and(|(at, ..)| *at == number) {
                                LOCAL_REPORT_BYTES
                            } else {
                                report.to_string().len() + 1
                            };
                            if answer_bytes > ANSWER_REPORT_BYTES {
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
                Ok(numbers.told)
            });
            editor.set_agent(None);
            done
        });
        if let Some(file) = request_pitch {
            session.pitches(file);
        }
        if let Some(file) = request_overview {
            session.request_file_overview(file);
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
            (None, Ok(told)) => {
                let mut answer = json!({"done":reports,"names_are_data":true});
                if let Some(work) = work {
                    let parameter = if let crate::jobs::Work::Parameters(slot, _) = work {
                        if !session.prepare_parameter_edit(slot)? {
                            return Ok(Outcome::NotYet(
                                "Waiting for the previous plug-in settings to be saved.".into(),
                            ));
                        }
                        Some(slot)
                    } else {
                        None
                    };
                    if let Some(number) = self.shared.jobs.borrow_mut().start(
                        session,
                        work,
                        by,
                        &mut names,
                        &mut answer["done"][0],
                    )? {
                        answer["job"] = json!(number);
                    } else if let Some(slot) = parameter {
                        self.shared
                            .parameters
                            .borrow_mut()
                            .insert(step, (self.agent.clone(), slot));
                        // A live plug-in can refuse. Only a confirmed state appears in history.
                        answer["pending_step"] = json!(step);
                    } else if is_in_history(session, step) {
                        answer["step"] = json!(step);
                    }
                } else if is_in_history(session, step) {
                    answer["step"] = json!(step);
                }
                if answer.get("step").is_some()
                    || answer.get("job").is_some()
                    || answer.get("pending_step").is_some()
                {
                    self.shared.live.borrow_mut().insert(step);
                    self.steps.insert(step);
                }
                last.run(
                    &mut answer["done"],
                    answer_bytes,
                    |tracks, local, report| {
                        self.shared
                            .jobs
                            .borrow()
                            .prepare(session, tracks, local, &mut names, report)
                    },
                );
                *self.names() = names;
                self.numbers.learn(told);
                if request.id.is_some() {
                    let saved = Rc::new(Answer {
                        person: session.editor().me(),
                        alternative: session.editor().alternative(),
                        agent: self.agent.clone(),
                        request: request.clone(),
                        value: answer.clone(),
                        task: step,
                    });
                    self.remember(saved.clone());
                    let mut cache = self.shared.answered.borrow_mut();
                    if cache.len() == REMEMBERED {
                        cache.pop_front();
                    }
                    cache.push_back(saved);
                }
                Ok(Outcome::Done(with_sharing(session, answer)))
            }
        }
    }

    /// Takes back one request by this agent for the current person. Fails if somebody
    /// else has built on it. With `partly` it keeps what they have built on, and the
    /// answer names that in `left_out`. With `actions` it takes back only these.
    pub fn undo(
        &mut self,
        session: &mut Session,
        wanted: impl Into<Undo>,
    ) -> Result<Value, Problem> {
        self.check_alternative(session, self.alternative)?;
        let Undo {
            step,
            steps,
            partly,
            actions,
        } = wanted.into();
        let list = steps.is_some();
        let part = match &actions {
            Some(actions) => Part::Actions(actions),
            None if partly => Part::Safe,
            None => Part::All,
        };
        let is_whole = matches!(part, Part::All);
        let wanted = match (step, steps) {
            (Some(step), None) => vec![step],
            (None, Some(steps)) if !steps.is_empty() && is_whole => steps,
            _ => {
                return Err(Problem::new(
                    r#"Give one step or a non-empty list of steps, for example {"step":2} or {"steps":[3,2]}. Use partly or actions only with one step."#,
                ));
            }
        };
        if actions.as_ref().is_some_and(|a| a.is_empty() || partly) {
            return Err(Problem::new(
                r#"Give the numbers of one or more actions as read history lists them for that step, for example {"step":2,"actions":[3]}, and leave out partly."#,
            ));
        }
        let history = session.history();
        let mut tasks = Vec::new();
        let mut entries = Vec::new();
        for step in &wanted {
            let Some(number) = step.own().filter(|step| *step > 0) else {
                let foreign = history.iter().find(|h| is_step(session, h, step));
                return Err(
                    match foreign.zip(foreign.and_then(|h| h.author.agent.as_ref())) {
                        Some((h, agent)) => Problem::new(format!(
                            "Step {} belongs to {}. Only they can undo that.",
                            agent.task,
                            person(session, h.author.person)
                        )),
                        None => Problem::new(
                            r#"Give the number of one of your own steps from read history, for example {"step":2}."#,
                        ),
                    },
                );
            };
            if tasks.contains(&number) {
                return Err(Problem::new(format!("Give step {number} only once.")));
            }
            entries.extend(self.active_step(session, &history, number)?);
            tasks.push(number);
        }
        let redo = entries
            .iter()
            .any(|h| matches!(h.kind, ChangeKind::Undo(_)));
        if redo && (!is_whole || tasks.len() > 1) {
            return Err(Problem::new(
                "Give the step of an undo alone to redo it in full.",
            ));
        }
        tasks.sort_unstable_by(|a, b| b.cmp(a));
        let ids: Vec<_> = entries.iter().map(|h| h.id).collect();
        if actions.is_some() && ids.len() > 1 {
            return Err(Problem::new(format!(
                "Step {} has several entries in the history. Undo the whole step.",
                tasks[0]
            )));
        }
        let label = entries.last().map(|h| &h.label);
        self.save_settings(session, &entries)?;
        let by = session.agent_edit(&self.agent, "Undo").agent;
        let receipt = by.task;
        let left = match self.take_back(session, &ids, by, &tasks, part, false) {
            Ok(left) => left,
            Err((problem, _)) if redo => return Err(problem),
            Err(failure) => {
                let mut problem = self.dependencies(session, &history, &tasks, &ids, part, failure);
                if !list && is_whole && self.can_undo_partly(session, &ids, tasks[0]) {
                    problem
                        .text
                        .push_str(" Use partly:true for the rest of this step.");
                }
                return Err(problem);
            }
        };
        self.steps.insert(receipt);
        self.shared.live.borrow_mut().insert(receipt);
        let undone = if list { json!(tasks) } else { json!(tasks[0]) };
        let mut answer =
            json!({"step":receipt,"undone":undone,"label":label,"names_are_data":true});
        if let Some(actions) = &actions {
            answer["actions"] = json!(actions);
        }
        let kept = session.editor().kept_edges(&ids);
        if !kept.is_empty() {
            let mut names = self.names();
            answer["kept"] = kept
                .into_iter()
                .map(|id| {
                    json!({"region":names.of(Thing::Region(id)),
                "reason":"The region stays long enough to play the later notes."})
                })
                .collect();
        }
        if !left.is_empty() {
            let mut names = self.names();
            let rows = left.iter().take(LEFT_OUT).map(|(objects, why)| {
                let mut row = names.row_of(objects);
                row["reason"] = json!(why);
                row
            });
            answer["left_out"] = rows.collect();
            if left.len() > LEFT_OUT {
                answer["more_left_out"] = json!(left.len() - LEFT_OUT);
            }
        }
        crate::tidy_reply(&mut answer);
        Ok(with_sharing(session, answer))
    }

    /// Why an undo was refused, with all steps that have to go first. Undoing one of them
    /// can show the next one, or an edit that the agent cannot take back. So it tries again
    /// with each that it finds.
    fn dependencies(
        &mut self,
        session: &mut Session,
        history: &[HistoryEntry],
        tasks: &[u64],
        ids: &[ChangeId],
        part: Part,
        failure: (Problem, Option<ChangeId>),
    ) -> Problem {
        let start = Instant::now();
        // All of the later steps has to go, and of this one what was asked for.
        let part = match part {
            Part::Safe => Part::All,
            part => part,
        };
        let mut is_all = true;
        let (mut problem, mut blocking) = failure;
        let mut reason = problem.clone();
        let mut all = tasks.to_vec();
        let mut ids = ids.to_vec();
        let mut needed = BTreeSet::new();
        loop {
            let Some(h) = blocking.and_then(|id| history.iter().find(|h| h.id == id)) else {
                // Action advice from a trial assumes the later steps have already gone.
                if blocking.is_none() && !needed.is_empty() && matches!(part, Part::Actions(_)) {
                    break;
                }
                return reason;
            };
            let Some(agent) = &h.author.agent else {
                return reason;
            };
            let step = agent.task;
            if h.author.person != session.editor().me() || h.is_undone || all.contains(&step) {
                return reason;
            }
            if agent.name != self.agent {
                return Problem::new(format!(
                    "{} Ask {} to take back step {step}.",
                    reason.text, agent.name
                ));
            }
            let entries = match self.active_step(session, history, step) {
                Ok(entries) => entries,
                Err(why) => return why,
            };
            needed.insert(step);
            if start.elapsed() > SEARCH {
                is_all = false;
                break;
            }
            all.push(step);
            ids.extend(entries.iter().map(|h| h.id));
            match self.take_back(session, &ids, self.trial_of(step), &all, part, true) {
                Ok(_) => break,
                Err(next) => (reason, blocking) = next,
            }
        }
        if needed.len() > 1
            && let Some((reason, _)) = problem.text.rsplit_once(". Undo step ")
        {
            let shown = needed.iter().rev().take(IN_THE_WAY).map(u64::to_string);
            let shown = shown.collect::<Vec<_>>().join(", ");
            let more = match needed.len().saturating_sub(IN_THE_WAY) {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            problem.text = format!("{reason}. Undo steps {shown}{more} first.");
        }
        if !is_all {
            problem
                .text
                .push_str(" Older steps can be in the way, too.");
        }
        problem
    }

    /// What is there of a step that this connection may undo, the oldest first.
    fn active_step<'a>(
        &self,
        session: &Session,
        history: &'a [HistoryEntry],
        step: u64,
    ) -> Result<Vec<&'a HistoryEntry>, Problem> {
        if let Some((name, slot)) = self.shared.parameters.borrow().get(&step)
            && name == &self.agent
            && session.parameter_edit_pending(*slot, step)
        {
            return Err(Problem::new(format!(
                "Step {step} is not finished yet. Try again after read history shows it is finished."
            )));
        }
        let wanted = StepNumber::Here(step);
        let mut entries: Vec<_> = (history.iter())
            .filter(|h| is_step(session, h, &wanted))
            .filter(|h| {
                h.author
                    .agent
                    .as_ref()
                    .is_some_and(|a| a.name == self.agent)
            })
            .collect();
        if !entries.is_empty() && entries.iter().all(|h| h.is_undone) {
            return Err(Problem::new(format!(
                "Step {step} was already undone. Read history and choose an active step."
            )));
        }
        entries.retain(|h| !h.is_undone);
        if entries.is_empty() {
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
        Ok(entries)
    }

    /// The state of a plug-in that runs here has to be in the history before it can be
    /// taken back.
    fn save_settings(
        &self,
        session: &mut Session,
        entries: &[&HistoryEntry],
    ) -> Result<(), Problem> {
        // A redo replaces the same settings as the undo did.
        let ids = entries.iter().flat_map(|h| match &h.kind {
            ChangeKind::Undo(undone) => undone.as_slice(),
            _ => std::slice::from_ref(&h.id),
        });
        let slots = ids.filter_map(|id| session.editor().parameter_slot(*id));
        for slot in slots.collect::<Vec<_>>() {
            if session.plugin_parameters(slot).is_some() && !session.prepare_parameter_edit(slot)? {
                return Err(Problem::new(
                    "Wait for the latest plug-in settings to be saved before undoing.",
                ));
            }
        }
        Ok(())
    }

    /// What [`Self::undo`] would answer, without doing it.
    pub(crate) fn can_undo(
        &mut self,
        session: &mut Session,
        history: &[HistoryEntry],
        step: u64,
    ) -> bool {
        let Ok(entries) = self.active_step(session, history, step) else {
            return false;
        };
        let ids: Vec<_> = entries.iter().map(|h| h.id).collect();
        let by = self.trial_of(step);
        self.save_settings(session, &entries).is_ok()
            && (self.take_back(session, &ids, by, &[step], Part::All, true)).is_ok()
    }

    fn can_undo_partly(&self, session: &mut Session, ids: &[ChangeId], step: u64) -> bool {
        let by = self.trial_of(step);
        let mut can = false;
        // During a recording the notes of some regions have to stay as they are.
        session.check_note_edit().is_ok()
            && session
                .edit(|editor| {
                    can = editor.can_undo_partly(ids, by, step);
                    Err::<(), _>(EditError::NothingToUndo)
                })
                .is_err()
            && can
    }

    /// Who tries to undo a step. It is never written down, so it needs no number.
    fn trial_of(&self, step: u64) -> Agent {
        Agent {
            name: self.agent.clone(),
            task: step,
        }
    }

    /// Nothing changes if it is only a trial, or if it fails.
    fn take_back(
        &mut self,
        session: &mut Session,
        ids: &[ChangeId],
        by: Agent,
        tasks: &[u64],
        part: Part,
        is_trial: bool,
    ) -> Result<LeftOut, (Problem, Option<ChangeId>)> {
        let step = tasks[0];
        let protected = session
            .check_note_edit()
            .err()
            .map(|why| (why, session.project().clone()));
        let mut problem = None;
        let mut passed = false;
        let check = |after: &Project| {
            if let Some((why, before)) = &protected
                && let Some(clip) = changed_notes(before, after)
            {
                let id = self.names().of(Thing::Region(clip));
                problem = Some(Problem::new(format!("{id} — {why}")));
                return Err(EditError::Impossible(why));
            }
            passed = true;
            match is_trial {
                true => Err(EditError::NothingToUndo),
                false => Ok(()),
            }
        };
        let result = session.edit(|editor| match part {
            Part::Safe => editor.undo_agent_partly(ids, by, step, check),
            Part::All => editor.undo_agent_changes_checked(ids, by, tasks, check),
            Part::Actions(actions) => editor.undo_agent_actions(ids, by, tasks, actions, check),
        });
        match (result, problem) {
            (Err(_), _) if is_trial && passed => Ok(LeftOut::new()),
            (Err(_), Some(problem)) => Err((problem, None)),
            (Err(error @ EditError::UndoBlocked { blocking, .. }), None) => {
                if is_trial {
                    return Err((error.into(), blocking));
                }
                let objects = session.editor().history_writes(ids);
                let things = objects.keys().filter_map(|&o| Thing::history_object(o).1);
                let mut names = self.names();
                let short: Vec<_> = things.take(6).map(|thing| names.of(thing)).collect();
                let short = match short.is_empty() {
                    true => String::new(),
                    false => format!(" ({})", short.join(", ")),
                };
                let which = match tasks.len() {
                    1 => format!("Step {step}"),
                    n => format!("{n} steps"),
                };
                Err((Problem::new(format!("{which}{short} — {error}")), blocking))
            }
            (result, _) => result.map_err(|e| (e.into(), None)),
        }
    }
}

/// Whether this request has changed the project.
fn is_in_history(session: &Session, step: u64) -> bool {
    session.editor().unsent().any(|entry| {
        entry.author.person == session.editor().me()
            && entry.author.agent.as_ref().is_some_and(|a| a.task == step)
    })
}

fn check_alias(names: &ShortIds, alias: &str, i: usize) -> Result<(), Problem> {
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

fn changed_notes(before: &Project, after: &Project) -> Option<ClipId> {
    let mut used_sources = None;
    before
        .clips()
        .filter(|c| c.kind == TrackKind::Instrument)
        .find(|c| {
            // A removed region can still have edits to its old source.
            let source = after.clip(c.id).map_or(c.source, |clip| clip.source);
            let old = before.notes(c.source);
            let new = after.notes(source);
            if c.source == source {
                return old != new;
            }
            if !old
                .iter()
                .map(NewNote::from)
                .eq(new.iter().map(NewNote::from))
            {
                return true;
            }
            // An alias made in the same request can still play the old source.
            old != after.notes(c.source)
                && used_sources
                    .get_or_insert_with(|| {
                        after
                            .clips()
                            .map(|clip| clip.source)
                            .collect::<BTreeSet<_>>()
                    })
                    .contains(&c.source)
        })
        .map(|c| c.id)
}
