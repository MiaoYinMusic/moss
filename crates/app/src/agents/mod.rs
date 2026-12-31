//! Per-project permissions and action runners. Calls of agents reach the session only in
//! Workspace::tick.
pub(crate) mod plugins;

pub(crate) mod mcp;
mod tools;
mod wire;

use crate::{
    piano_roll::PianoRoll, project_window::workspace::Selection, timeline::Timeline,
    timeline::global_tracks::Selected,
};
use gpui::{App, Entity, Global, WeakEntity};
use moss_actions::{ActionRunner, Pointing, SharedRunnerState, Waiting};
use moss_project_model::{ChangeId, ClipId, NoteId};
use moss_project_session::Session;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::{Duration, Instant};
use wire::{Peer, Reply, Request, Server};

/// Clients give up on a tool after a minute. Until then an agent should not have to
/// ask again and again. One asked 1,588 times while it mixed 24 bars.
const WAIT_FOR_JOB: Duration = Duration::from_secs(25);

#[derive(Default, Clone, PartialEq)]
pub struct Status {
    pub plugin: Option<plugins::Question>,
    pub declined_plugins: bool,
    pub connected: Vec<(u64, String)>,
    pub asking: Option<(u64, String)>,
    pub working: Option<String>,
    pub problem: Option<String>,
}
impl Global for Status {}

#[derive(Default)]
pub struct Agents {
    pub(crate) plugins: plugins::Queue,
    shared: SharedRunnerState,
    server: Option<Server>,
    problem: Option<String>,
    allowed: BTreeSet<String>,
    clients: VecDeque<Client>,
    views: Option<(WeakEntity<PianoRoll>, WeakEntity<Timeline>)>,
    next: u64,
}
struct Client {
    id: u64,
    name: String,
    approved: bool,
    peer: Peer,
    desk: ActionRunner,
    calls: VecDeque<Call>,
    jobs: BTreeMap<u64, Job>,
    recent: Option<(Instant, String)>,
}
struct Job {
    /// For the window.
    label: String,
    state: Value,
}
struct Call {
    key: u64,
    tool: String,
    args: Value,
    // "selected" must not follow a later click while waiting for analysis.
    pointing: Option<Pointing>,
    /// What the agent knew when it sent this, or else what was open. It can read another one
    /// while this waits.
    alternative: ChangeId,
    waiting: Waiting,
    measurement: Option<Value>,
    received: Instant,
    progress: u64,
    next: Instant,
}

impl Agents {
    pub fn attach(&mut self, roll: &Entity<PianoRoll>, timeline: &Entity<Timeline>) {
        self.views = Some((roll.downgrade(), timeline.downgrade()));
    }
    fn pointing(&self, s: &Session, selection: &Selection, cx: &App) -> Pointing {
        let mut p = Pointing {
            tracks: {
                let mut tracks = s.selected_tracks();
                tracks.sort_by_key(|id| Some(*id) != s.selected_track());
                tracks
            },
            regions: selection.regions.clone(),
            playhead: s.playhead().round() as i64,
            cycle: s.transport().cycle,
            cycle_is_on: s.transport().cycle_is_on,
            ..Default::default()
        };
        if let Some((roll, timeline)) = &self.views {
            if let Some(view) = roll.upgrade() {
                let roll = view.read(cx);
                if let Some(c) = roll.content()
                    && !roll.selection().is_empty()
                    && p.regions.contains(&ClipId::from_raw(c.id))
                {
                    p.notes = Some((
                        ClipId::from_raw(c.id),
                        roll.selection()
                            .iter()
                            .copied()
                            .map(NoteId::from_raw)
                            .collect(),
                    ));
                }
            }
            if let Some(view) = timeline.upgrade() {
                let timeline = view.read(cx);
                match &timeline.globals.selected {
                    Selected::Sections(ids) => p.sections.extend(ids),
                    Selected::Markers(ids) => p.markers.extend(ids),
                    Selected::Chords(ids) => p.chords.extend(ids),
                    _ => {}
                }
                let lanes = &timeline.automation;
                if let Some(track) = selection.track
                    && lanes.is_shown
                    && lanes.has_selection()
                {
                    for of in s.project().automated(track) {
                        let ids: Vec<_> = s
                            .project()
                            .points(of)
                            .iter()
                            .filter(|v| lanes.is_selected(of, v.id))
                            .map(|v| v.id)
                            .collect();
                        if !ids.is_empty() {
                            p.automation = Some((of, ids));
                            break;
                        }
                    }
                }
            }
        }
        p
    }
    pub fn stop(&mut self, s: &mut Session) {
        self.server = None;
        self.problem = None;
        self.allowed.clear();
        self.shared.cancel_jobs(s, None);
        self.plugins.cancel_active();
        for mut c in self.clients.drain(..) {
            c.close(
                s,
                "Agents are off or the project closed. Open the project and check Settings → Agents.",
            );
        }
    }

    pub fn access(&mut self, s: &mut Session, id: u64, allow: bool) {
        let Some(i) = self.clients.iter().position(|c| c.id == id) else {
            return;
        };
        if allow {
            let name = self.clients[i].name.clone();
            for c in &mut self.clients {
                if c.name == name {
                    c.approved = true;
                }
            }
            self.allowed.insert(name);
        } else {
            let name = self.clients[i].name.clone();
            self.allowed.remove(&name);
            self.shared.cancel_jobs(s, Some(&name));
            self.clients.retain_mut(|c| {
                if c.name != name {
                    return true;
                }
                c.close(
                    s,
                    "Access was declined or disconnected. Ask the person before connecting again.",
                );
                false
            });
        }
    }

    pub fn tick(&mut self, s: &mut Session, selection: &Selection, cx: &mut App) {
        let Some(folder) = crate::settings_window::agent_profile(cx) else {
            if self.server.is_some() || self.problem.is_some() {
                self.stop(s);
            }
            // A plug-in that changed since the person allowed it asks without agents too.
            let status = Status {
                plugin: self.plugins.changed(s, cx),
                declined_plugins: self.plugins.has_declines(cx),
                ..Default::default()
            };
            if cx
                .try_global::<Status>()
                .map_or(status != Status::default(), |v| v != &status)
            {
                cx.set_global(status);
            }
            return;
        };
        if self.server.is_none() && self.problem.is_none() {
            match Server::open(folder) {
                Ok(server) => self.server = Some(server),
                Err(e) => {
                    self.problem = Some(t!(
                        "Check the Agents folder in this profile, then switch agents off and on. {error}",
                        error = e
                    ))
                }
            }
        }
        if let Some(server) = &mut self.server
            && let Some((name, peer)) = server.accept()
        {
            if self.clients.len() < 16 {
                self.next += 1;
                self.plugins.reconnect(&name);
                let approved = self.allowed.contains(&name);
                self.clients.push_back(Client::new(
                    self.next,
                    name,
                    peer,
                    approved,
                    self.shared.clone(),
                ));
            } else {
                peer.reply(Reply::Closed(
                    "Disconnect an agent in Settings first.".into(),
                ));
            }
        }
        // Drain cancellations and disconnects before choosing one call for this tick.
        self.clients.retain_mut(|c| c.receive(s));
        for _ in 0..self.clients.len() {
            let Some(mut c) = self.clients.pop_front() else {
                break;
            };
            if c.approved
                && let Some(i) = c.calls.iter().position(|call| c.is_ready(call))
                && let Some(mut call) = c.calls.remove(i)
            {
                call.pointing
                    .get_or_insert_with(|| match call.tool.as_str() {
                        "look" | "read" | "do" => self.pointing(s, selection, cx),
                        _ => Pointing::default(),
                    });
                if call.tool == "plugin" {
                    let answer = mcp::check_arguments("plugin", &call.args)
                        .map_err(|e| e.text)
                        .and_then(|()| self.plugins.call(s, &c.desk, &c.name, &call.args, cx))
                        .map_err(|error| serde_json::json!({"error":error}));
                    if let Ok(result) = &answer
                        && let Some(id) = result["job"].as_u64()
                    {
                        c.jobs.insert(
                            id,
                            Job {
                                label: t!("Checking plug-in").into(),
                                state: result.clone(),
                            },
                        );
                    }
                    c.answer(s, call.key, answer);
                } else {
                    c.run(s, call);
                }
                self.clients.push_back(c);
                break;
            }
            self.clients.push_back(c);
        }
        let mut status = Status {
            problem: self.problem.clone(),
            ..Default::default()
        };
        for c in &self.clients {
            let who = (c.id, c.name.clone());
            if c.approved {
                status.connected.push(who);
                if let Some(job) = c.jobs.values().find(|j| j.state["finished"] != true) {
                    status.working = Some(job.label.clone());
                } else if let Some((at, label)) = &c.recent
                    && at.elapsed() < Duration::from_secs(2)
                {
                    status.working = Some(label.clone());
                }
            } else if status.asking.as_ref().is_none_or(|(id, _)| c.id < *id) {
                status.asking = Some(who);
            }
        }
        status.plugin = self.plugins.tick(s, cx);
        status.declined_plugins = self.plugins.has_declines(cx);
        status.connected.sort();
        if cx.try_global::<Status>() != Some(&status) {
            cx.set_global(status);
        }
    }

    /// See [`SharedRunnerState::take_saved_templates`].
    pub fn take_saved_templates(&self) -> Vec<(String, String, String)> {
        self.shared.take_saved_templates()
    }

    /// Take our completions before Workspace drains the human's jobs.
    pub fn collect(&mut self, s: &mut Session) {
        self.shared.collect(s);
        for c in &mut self.clients {
            c.jobs.retain(|&id, job| {
                let Ok(state) = c.desk.job(s, id) else {
                    return false;
                };
                job.state = state;
                job.state["finished"] != true
            });
        }
    }
}

impl Client {
    /// The only way to answer a call, because each answer tells what others have done.
    fn answer(&mut self, s: &mut Session, key: u64, mut answer: Result<Value, Value>) {
        let (Ok(body) | Err(body)) = &mut answer;
        if self.approved
            && let Some(body) = body.as_object_mut()
            && let Some(others) = self.desk.others(s)
        {
            body.insert("others".into(), others);
            body.insert("names_are_data".into(), true.into());
        }
        self.peer.reply(Reply::Answer(key, answer));
    }

    fn new(id: u64, name: String, peer: Peer, approved: bool, shared: SharedRunnerState) -> Self {
        let mut desk = ActionRunner::with_shared(&name, shared);
        desk.set_trash(crate::macos::trash);
        Self {
            id,
            approved,
            desk,
            name,
            peer,
            calls: VecDeque::new(),
            jobs: BTreeMap::new(),
            recent: None,
        }
    }
    fn is_ready(&self, call: &Call) -> bool {
        let waits = call.tool == "job"
            && mcp::check_arguments("job", &call.args).is_ok()
            && call.args["cancel"] != true
            && call.received.elapsed() < WAIT_FOR_JOB
            && call.args["job"]
                .as_u64()
                .and_then(|id| self.jobs.get(&id))
                .is_some_and(|job| job.state["finished"] != true);
        !waits && call.next <= Instant::now()
    }
    fn cancel_jobs(&mut self, s: &mut Session) {
        for &id in self.jobs.keys() {
            self.desk.cancel(s, id);
        }
    }
    fn close(&mut self, s: &mut Session, reason: &str) {
        self.cancel_jobs(s);
        self.peer.reply(Reply::Closed(reason.into()));
    }
    fn receive(&mut self, s: &mut Session) -> bool {
        if !self.peer.alive() {
            return false;
        }
        for _ in 0..32 {
            let Ok(msg) = self.peer.input.try_recv() else {
                break;
            };
            match msg {
                Request::Hello { .. } => return false,
                Request::Cancel(key) => self.calls.retain(|call| {
                    if call.key == key
                        && call.measurement.is_some()
                        && let Some(id) = call.args["job"].as_u64()
                    {
                        self.desk.cancel(s, id);
                    }
                    call.key != key
                }),
                Request::Call {
                    key,
                    tool,
                    args,
                    received_ms,
                } => {
                    if self.calls.len() >= 16 || !args.is_object() {
                        self.answer(s, key, Err(serde_json::json!({"error":"Wait for an outstanding call to finish, then send an object."})));
                        continue;
                    }
                    let now = Instant::now();
                    let waited = Duration::from_millis(wire::now_ms().saturating_sub(received_ms))
                        .min(WAIT_FOR_JOB);
                    self.calls.push_back(Call {
                        key,
                        tool,
                        args,
                        pointing: None,
                        alternative: (self.desk.alternative())
                            .unwrap_or_else(|| s.editor().alternative()),
                        waiting: Waiting::default(),
                        measurement: None,
                        received: now.checked_sub(waited).unwrap_or(now),
                        progress: 0,
                        next: now,
                    });
                }
            }
        }
        self.peer.alive()
    }
    fn run(&mut self, s: &mut Session, mut call: Call) {
        let key = call.key;
        let label = call.args["label"]
            .as_str()
            .unwrap_or(&call.tool)
            .chars()
            .take(160)
            .collect::<String>();
        if matches!(call.tool.as_str(), "do" | "measure") {
            self.recent = Some((Instant::now(), label.clone()));
        }
        if call.progress == 0 {
            self.peer
                .reply(Reply::Progress(key, 0, n!("Working in Moss").0.into()));
            if matches!(call.tool.as_str(), "do" | "measure") {
                // Show the label and let the window paint before starting an edit.
                call.progress = 1;
                self.calls.push_front(call);
                return;
            }
        }
        let p = call.pointing.get_or_insert_default();
        let is_edit = matches!(call.tool.as_str(), "do" | "measure" | "undo");
        let result = match is_edit {
            true => self.desk.check_alternative(s, Some(call.alternative)),
            false => Ok(()),
        };
        let waiting = &mut call.waiting;
        match result.and_then(|()| self.execute_waiting(s, p, &call.tool, &call.args, waiting)) {
            Ok(result) => {
                if let Some(id) = result["job"].as_u64()
                    && result["finished"] != true
                    && call.args["cancel"] != true
                    && let std::collections::btree_map::Entry::Vacant(entry) = self.jobs.entry(id)
                {
                    let (label, state) = match call.tool.as_str() {
                        "job" => (t!("Working in Moss").into(), result.clone()),
                        _ => (
                            label,
                            serde_json::json!({"job":id,"finished":false,"queued":true}),
                        ),
                    };
                    entry.insert(Job { label, state });
                    // A new connection can be waiting for a job started on the old one.
                    if call.tool == "job" && call.received.elapsed() < WAIT_FOR_JOB {
                        self.calls.push_front(call);
                        return;
                    }
                    if call.tool == "measure" {
                        // Wait on the same queue as job. Keep the submission for timeout.
                        call.tool = "job".into();
                        call.args = serde_json::json!({"job":id});
                        call.measurement = Some(result);
                        self.calls.push_front(call);
                        return;
                    }
                }
                let answer = match call.measurement {
                    Some(queued) if result["finished"] != true => Ok(queued),
                    _ if result["finished"] == true && result["error"].is_string() => Err(result),
                    Some(_) => Ok(result["result"].clone()),
                    None => Ok(result),
                };
                self.answer(s, key, answer);
            }
            Err(e) if e.is_early && call.received.elapsed() < Duration::from_secs(120) => {
                call.progress += 1;
                if call.progress <= 2 || call.progress % 10 == 1 {
                    self.peer.reply(Reply::Progress(key, call.progress, e.text));
                }
                call.next = Instant::now() + Duration::from_millis(100);
                self.calls.push_front(call);
            }
            Err(e) => {
                let mut error =
                    serde_json::json!({"error":e.text,"owner":e.owner,"names_are_data":true});
                if !e.frozen.is_empty() {
                    error["frozen"] = serde_json::json!(self.desk.ids_of(&e.frozen));
                }
                if call.tool == "transport" {
                    error["audition"] = self.desk.audition(s);
                }
                if matches!(call.tool.as_str(), "do" | "undo" | "look")
                    || (call.tool == "read" && call.args["kind"] == "project")
                {
                    error = moss_actions::with_sharing(s, error);
                }
                self.answer(s, key, Err(error));
            }
        }
    }
}

pub fn access(cx: &mut App, id: u64, allow: bool) {
    if let Some(w) = crate::application::project(cx).cloned() {
        w.update(cx, |w, cx| {
            w.agent_access(id, allow);
            cx.notify();
        });
    }
}

impl Status {
    /// On the Share button. Where there is room for nothing but this, a click on it is for
    /// sharing.
    pub fn sign(&self, is_only_this: bool) -> Option<gpui::Stateful<gpui::Div>> {
        use gpui::{prelude::*, px};
        let (_, name) = self.connected.first()?;
        let agents = match self.connected.len() {
            1 => name.clone(),
            count => t!(count, "{n} agent" | "{n} agents"),
        };
        let sign = crate::widgets::button("agents-sign", "AI")
            .rounded_full()
            .text_xs()
            .text_color(crate::widgets::theme::accent())
            .px(px(6.));
        if is_only_this {
            return Some(sign.tooltip(crate::widgets::tip(t!("{agents} · Share", agents))));
        }
        let tip = crate::widgets::tip(t!("{agents} · Open Agents settings", agents));
        Some(sign.tooltip(tip).on_click(|_, _, cx| {
            cx.stop_propagation();
            cx.defer(crate::settings_window::open_agents);
        }))
    }

    /// A question waits for an answer.
    pub fn asks(&self) -> bool {
        self.asking.is_some() || self.plugin.is_some()
    }

    /// In the Share button. What an agent does right now begins at `top` in the window.
    pub fn popup(&self, top: f32) -> Option<gpui::Div> {
        use crate::widgets::{self, Floating};
        use gpui::{Anchor, FontWeight, anchored, deferred, div, prelude::*, px};
        let panel = div()
            .floating()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .text_color(crate::widgets::theme::text())
            .text_size(px(13.))
            .whitespace_normal();
        let panel = if let Some((id, name)) = &self.asking {
            let id = *id;
            let title = t!("{name} wants to work in this project", name);
            let note = t!(
                "This local client can read and edit the song, import files, save or replace \
                 templates and change your favorite plug-ins. Allow only a client you just started."
            );
            let decline =
                widgets::button("agent-decline", t!("Not Now")).on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    access(cx, id, false);
                });
            let allow = widgets::primary("agent-allow", t!("Allow")).on_click(move |_, _, cx| {
                cx.stop_propagation();
                access(cx, id, true);
            });
            panel
                .occlude()
                .w(px(360.))
                .child(widgets::text("agent-question", title).font_weight(FontWeight::SEMIBOLD))
                .child(
                    div()
                        .text_color(crate::widgets::theme::text_dim())
                        .child(note),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(decline)
                        .child(allow),
                )
        } else if let Some(question) = &self.plugin {
            let file = question.path.file_name()?.to_string_lossy();
            let (title, ask) = if question.changed {
                (
                    t!("{file} has changed since you allowed it", file),
                    t!(
                        "{agent} added it. Its files are no longer those that you allowed. Allow Moss to load them?",
                        agent = question.agent
                    ),
                )
            } else {
                (
                    t!("{agent} wants to add {file}", agent = question.agent, file),
                    t!("Allow this agent to add builds from this path? \
                        Later builds from this path are installed without asking again.")
                    .into(),
                )
            };
            let choice = |id: &'static str, label: &'static str, yes| {
                let question = question.clone();
                widgets::button(id, label).on_click(move |event, _, cx| {
                    cx.stop_propagation();
                    if matches!(event, gpui::ClickEvent::Mouse(_))
                        && let Some(w) = crate::application::project(cx).cloned()
                    {
                        w.update(cx, |w, cx| {
                            w.agents.plugins.answer(&question, yes, cx);
                            cx.notify()
                        });
                    }
                })
            };
            panel
                .occlude()
                .w(px(400.))
                .child(widgets::text("plugin-question", title).font_weight(FontWeight::SEMIBOLD))
                .child(div().child(question.path.display().to_string()))
                .child(t!(
                    "A plug-in is a program that can read and change everything you can."
                ))
                .child(ask)
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(choice("plugin-no", t!("Decline"), false))
                        .child(choice("plugin-yes", t!("Allow"), true)),
                )
        } else {
            let label = self.working.as_ref()?;
            panel
                .max_w(px(360.))
                .p_2()
                .child(widgets::text("agent-working", label.clone()))
        };
        let at = anchored()
            .anchor(Anchor::TopRight)
            .snap_to_window()
            .child(panel);
        Some(
            div()
                .absolute()
                // What it does comes up again and again. Show it over the lanes,
                // where it hides no buttons and clicks go through it.
                .top(px(if self.asks() { 42. } else { top - 12. }))
                .right_0()
                .child(deferred(at).priority(3)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// What a connection gets for one call.
    fn ask(
        c: &mut Client,
        other: &mut impl std::io::BufRead,
        s: &mut Session,
        tool: &str,
        args: Value,
    ) -> Value {
        let call = Call {
            key: 1,
            tool: tool.into(),
            args,
            pointing: None,
            alternative: s.editor().alternative(),
            waiting: Waiting::default(),
            measurement: None,
            received: Instant::now(),
            progress: 1,
            next: Instant::now(),
        };
        c.run(s, call);
        let bytes = wire::line(other, wire::MAX).unwrap().unwrap();
        let Reply::Answer(1, answer) = serde_json::from_slice(&bytes).unwrap() else {
            panic!()
        };
        answer.unwrap_or_else(|e| e)
    }

    /// A call as it arrives, and then waits until it is its turn.
    fn sent(
        c: &mut Client,
        writer: &mut impl std::io::Write,
        s: &mut Session,
        call: &Value,
    ) -> Call {
        let (tool, args) = (call[0].as_str().unwrap().into(), call[1].clone());
        let received_ms = wire::now_ms();
        let call = Request::Call {
            key: 1,
            tool,
            args,
            received_ms,
        };
        wire::send(writer, &call).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while c.calls.is_empty() {
            assert!(c.receive(s) && Instant::now() < deadline);
            std::thread::yield_now();
        }
        let mut call = c.calls.pop_front().unwrap();
        call.progress = 1;
        call
    }

    /// While a request waits for something, the agent can already read what is open then.
    #[test]
    fn a_call_is_for_the_alternative_that_was_open_when_it_was_sent() {
        let mut rig = crate::presenters::support::Rig::new("Anna");
        let slow = rig.new_alternative("Slow").unwrap();
        let add = json!({"label":"Pad","actions":[{"do":"add_track","name":"Pad","kind":"audio"}]});
        for call in [json!(["do", add]), json!(["undo", {"step":1}])] {
            for (has_looked, is_late) in [(true, false), (false, false), (true, true)] {
                let (peer, other) = wire::UnixStream::pair().unwrap();
                let mut writer = other.try_clone().unwrap();
                let mut reader = std::io::BufReader::new(other);
                let peer = Peer::start(peer).unwrap();
                let shared = SharedRunnerState::default();
                let mut client = Client::new(1, "Band".into(), peer, true, shared);
                rig.open_alternative(slow).unwrap();
                if has_looked {
                    ask(&mut client, &mut reader, &mut rig, "look", json!({}));
                }
                if is_late {
                    // Sent after that, but the agent does not know it yet.
                    rig.open_alternative(ChangeId::MAIN).unwrap();
                }
                let waiting = sent(&mut client, &mut writer, &mut rig, &call);
                rig.open_alternative(ChangeId::MAIN).unwrap();
                ask(&mut client, &mut reader, &mut rig, "look", json!({}));
                client.run(&mut rig, waiting);
                let bytes = wire::line(&mut reader, wire::MAX).unwrap().unwrap();
                let Reply::Answer(1, Err(body)) = serde_json::from_slice(&bytes).unwrap() else {
                    panic!("{call} went to the other alternative, looked before: {has_looked}")
                };
                let why = body["error"].as_str().unwrap();
                assert!(
                    why.starts_with("The window shows the alternative “Main” now"),
                    "{why}"
                );
                assert!(rig.project().tracks_in_order().is_empty());
            }
        }
    }

    /// Nothing has happened there meanwhile, so the agent still knows what it edits.
    #[test]
    fn a_call_can_wait_until_the_person_is_back() {
        let mut rig = crate::presenters::support::Rig::new("Anna");
        let slow = rig.new_alternative("Slow").unwrap();
        let (peer, other) = wire::UnixStream::pair().unwrap();
        let mut writer = other.try_clone().unwrap();
        let mut reader = std::io::BufReader::new(other);
        let peer = Peer::start(peer).unwrap();
        let mut client = Client::new(1, "Band".into(), peer, true, SharedRunnerState::default());
        ask(&mut client, &mut reader, &mut rig, "look", json!({}));
        let add = json!({"label":"Pad","actions":[{"do":"add_track","name":"Pad","kind":"audio"}]});
        let waiting = sent(&mut client, &mut writer, &mut rig, &json!(["do", add]));
        rig.open_alternative(ChangeId::MAIN).unwrap();
        rig.open_alternative(slow).unwrap();
        client.run(&mut rig, waiting);
        assert_eq!(rig.project().tracks_in_order().len(), 1);
    }

    #[test]
    fn every_answer_tells_once_what_others_have_done() {
        let mut rig = crate::presenters::support::Rig::new("Anna");
        let shared = SharedRunnerState::default();
        let [mut a, mut b] = [1, 2].map(|id| {
            let (peer, other) = wire::UnixStream::pair().unwrap();
            let wait = Some(Duration::from_secs(30));
            other.set_read_timeout(wait).unwrap();
            let peer = Peer::start(peer).unwrap();
            let client = Client::new(id, "Band".into(), peer, true, shared.clone());
            (client, std::io::BufReader::new(other))
        });
        let s = &mut rig;
        let mut a = |s: &mut Session, tool: &str, args| ask(&mut a.0, &mut a.1, s, tool, args);
        let mut b = |s: &mut Session, tool: &str, args| ask(&mut b.0, &mut b.1, s, tool, args);
        let add = |name: &str| json!({"label":name,"actions":[{"do":"add_track","name":name,"kind":"audio"}]});
        assert!(b(s, "look", json!({})).get("others").is_none());
        let step = a(s, "do", add("Guitar"))["step"].clone();
        for i in 0..6 {
            s.edit(|e| {
                e.add_track(
                    moss_project_model::TrackKind::Audio,
                    &format!("Mic {i}"),
                    None,
                )
            })
            .unwrap();
        }
        // Each of the tools, and refusals too. Its own step is no news, but the other one's is.
        let refused = a(s, "job", json!({}));
        assert!(refused["error"].is_string());
        assert_eq!(refused["others"]["more"], 1);
        let rows = refused["others"]["rows"].as_array().unwrap();
        assert_eq!((rows.len(), &rows[0][0]), (5, &json!("Anna")));
        let tracks = a(s, "look", json!({}))["tracks"].take();
        assert_eq!(rows[4][2], json!([tracks[6]["id"]]));
        let rows = b(s, "transport", json!({"action":"stop"}))["others"].take();
        assert_eq!(rows["more"], 2);
        let refused = b(s, "transport", json!({"action":"audition_take"}));
        assert!(refused["error"].is_string());
        assert_eq!(refused.get("audition"), Some(&Value::Null));

        s.undo(moss_project_model::UndoScope::Everything).unwrap();
        let found = a(s, "find_actions", json!({}));
        assert_eq!(found["names_are_data"], true);
        let label = found["others"]["rows"][0][1].as_str().unwrap();
        assert!(label.starts_with("Undo"), "{label}");

        let undone = a(s, "undo", json!({"step":step,"partly":true}));
        assert_eq!(undone["label"], "Guitar");
        assert!(undone.get("others").is_none());
        assert!(a(s, "look", json!({})).get("others").is_none());
        let rows = b(s, "read", json!({"kind":"history"}))["others"].take();
        assert_eq!(
            rows["rows"][1].as_array().unwrap()[..2],
            ["Band, for Anna", "Undo Guitar"]
        );
        assert_eq!(rows["more"], 0);
    }

    #[test]
    fn a_full_queue_preserves_the_other_calls_and_time_already_waited() {
        let mut rig = crate::presenters::support::Rig::new("Anna");
        let (peer, mut other) = wire::UnixStream::pair().unwrap();
        let mut client = Client::new(
            1,
            "Codex".into(),
            Peer::start(peer).unwrap(),
            true,
            SharedRunnerState::default(),
        );
        client.jobs.insert(
            1,
            Job {
                label: "Mix".into(),
                state: json!({"finished":false}),
            },
        );
        for key in 1..=16 {
            wire::send(
                &mut other,
                &json!({"Call":{"key":key,"tool":"job","args":{"job":1},"received_ms":1}}),
            )
            .unwrap();
        }
        wire::send(&mut other, &Request::Cancel(16)).unwrap();
        // A complete burst, including a cancellation, before the first tick.
        wire::send(
            &mut other,
            &Request::Call {
                key: 17,
                tool: "look".into(),
                args: json!({}),
                received_ms: wire::now_ms(),
            },
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while !client.calls.iter().any(|c| c.key == 17) {
            assert!(client.receive(&mut rig) && Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(client.calls.pop_back().unwrap().key, 17);
        assert_eq!(client.calls.len(), 15);
        assert!(client.is_ready(&client.calls[0]));
    }

    #[test]
    fn errors_before_approval_carry_no_project_news() {
        let mut rig = crate::presenters::support::Rig::new("Anna");
        let (peer, other) = wire::UnixStream::pair().unwrap();
        other
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut c = Client::new(
            1,
            "Band".into(),
            Peer::start(peer).unwrap(),
            false,
            SharedRunnerState::default(),
        );
        let mut reader = std::io::BufReader::new(other);
        for key in 1..=2 {
            rig.edit(|e| e.add_track(moss_project_model::TrackKind::Audio, "Private", None))
                .unwrap();
            c.answer(&mut rig, key, Err(json!({"error":"Wait"})));
            let bytes = wire::line(&mut reader, wire::MAX).unwrap().unwrap();
            let Reply::Answer(_, Err(body)) = serde_json::from_slice(&bytes).unwrap() else {
                panic!("expected an error");
            };
            assert_eq!(body, json!({"error":"Wait"}));
        }
    }

    #[test]
    fn declining_access_closes_all_connections_using_that_name() {
        let mut agents = Agents::default();
        let mut rig = crate::presenters::support::Rig::new("Anna");
        for (id, name) in [(1, "Band"), (2, "Band"), (3, "Other")] {
            let (peer, _other) = wire::UnixStream::pair().unwrap();
            agents.clients.push_back(Client::new(
                id,
                name.into(),
                Peer::start(peer).unwrap(),
                true,
                agents.shared.clone(),
            ));
            agents.allowed.insert(name.to_owned());
        }
        agents.access(&mut rig, 1, false);
        assert!(!agents.allowed.contains("Band"));
        assert_eq!(agents.clients.len(), 1);
        assert_eq!(agents.clients[0].name, "Other");
    }

    #[test]
    fn queued_jobs_and_failures_have_distinct_wire_answers() {
        let mut rig = crate::presenters::support::Rig::new("Anna");
        let (peer, other) = wire::UnixStream::pair().unwrap();
        other
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut c = Client::new(
            1,
            "Band".into(),
            Peer::start(peer).unwrap(),
            true,
            SharedRunnerState::default(),
        );
        let mut reader = std::io::BufReader::new(other);
        let queued = ask(
            &mut c,
            &mut reader,
            &mut rig,
            "do",
            json!({"label":"Measure","actions":[{"do":"measure","from":"1","to":"2"}]}),
        );
        let id = queued["job"].as_u64().unwrap();
        let waiting = ask(&mut c, &mut reader, &mut rig, "job", json!({"job":id}));
        assert_eq!(waiting["queued"], true);
        assert!(waiting.get("progress").is_none());
        // On reconnect there is no local job state. The first job call must still wait.
        c.jobs.clear();
        c.run(
            &mut rig,
            Call {
                key: 2,
                tool: "job".into(),
                args: json!({"job":id}),
                pointing: None,
                alternative: ChangeId::MAIN,
                waiting: Waiting::default(),
                measurement: None,
                received: Instant::now(),
                progress: 1,
                next: Instant::now(),
            },
        );
        let pending = c.calls.pop_front().expect("keep waiting after reconnect");
        assert!(!c.is_ready(&pending));
        c.jobs.get_mut(&id).unwrap().state = json!({"job":id,"finished":true,"error":"Cancelled"});
        c.run(&mut rig, pending);
        let bytes = wire::line(&mut reader, wire::MAX).unwrap().unwrap();
        let Reply::Answer(2, Err(body)) = serde_json::from_slice(&bytes).unwrap() else {
            panic!("a failed job is a tool error")
        };
        assert_eq!(body["error"], "Cancelled");
        c.cancel_jobs(&mut rig);
    }

    #[gpui::test]
    fn pointing_in_the_global_tracks_needs_no_selected_track(cx: &mut gpui::TestAppContext) {
        use crate::{presenters::support::Rig, project_window::workspace::Workspace};
        use gpui::AppContext;
        use moss_project_model::{Chord, TICKS_PER_QUARTER};

        let rig = Rig::without_project("Anna");
        let mut session = Session::create(&rig.song(), rig.setup()).unwrap();
        let (section, marker, chord) = session
            .edit(|e| {
                let section = e.add_song_section("Verse", 4 * TICKS_PER_QUARTER)?;
                let marker = e.add_marker(0, "Start")?;
                let chord = e.add_chord(0, None, Chord::parse("Am").unwrap())?;
                Ok((section, marker, chord))
            })
            .unwrap();
        let document = cx.new(|_| Workspace::new(session));
        let catalog = cx.new(|_| std::rc::Rc::default());
        let timeline = cx.new(|cx| Timeline::new(document.clone(), catalog, None, cx));
        let roll = cx.new(PianoRoll::new);
        let mut agents = Agents::default();
        agents.attach(&roll, &timeline);
        let mut pointing = |selected| {
            timeline.update(cx, |t, cx| t.select_global(selected, cx));
            cx.read(|cx| {
                let w = document.read(cx);
                agents.pointing(w.session(), &Selection::default(), cx)
            })
        };
        assert_eq!(
            pointing(Selected::Sections([section].into())).sections,
            [section]
        );
        assert_eq!(
            pointing(Selected::Markers([marker].into())).markers,
            [marker]
        );
        let p = pointing(Selected::Chords([chord].into()));
        assert_eq!(p.chords, [chord]);
        assert!(p.markers.is_empty() && p.sections.is_empty());
    }

    #[gpui::test]
    fn the_window_names_a_plugin_that_did_not_answer_when_an_agent_saved_a_template(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{presenters::support::Rig, project_window::workspace::Workspace};
        use gpui::AppContext;

        let rig = Rig::without_project("Anna");
        let session = Session::create(&rig.song(), rig.setup()).unwrap();
        let document = cx.new(|_| Workspace::new(session));
        document.update(cx, |w, cx| {
            let s = w.session_mut();
            let track = s
                .edit(|e| e.add_track(moss_project_model::TrackKind::Audio, "Voice", None))
                .unwrap();
            let slot = s
                .insert_plugin(track, crate::presenters::support::effect(), None)
                .unwrap();
            crate::presenters::support::until([], "the plug-in is ready", |_| {
                w.tick(cx);
                let is_saved = w.project().slot(slot).is_some_and(|it| it.state.is_some());
                is_saved
                    && w.session().slot_state(slot).status
                        == moss_project_session::SlotStatus::Ready
            });
            let plugin = rig.plugin();
            plugin.keeps_settings.set(true);
            plugin.turn_knob(99);
            let (peer, other) = wire::UnixStream::pair().unwrap();
            let wait = Duration::from_secs(30);
            other.set_read_timeout(Some(wait)).unwrap();
            let peer = Peer::start(peer).unwrap();
            let mut client = Client::new(1, "Band".into(), peer, true, w.agents.shared.clone());
            let mut reader = std::io::BufReader::new(other);
            let save = json!({"label":"Save","actions":[{"do":"save_template","name":"Rock"}]});
            let queued = ask(&mut client, &mut reader, w.session_mut(), "do", save);
            assert!(queued["job"].is_u64(), "{queued}");
            let saved = "Band saved the template “Rock”.";
            crate::presenters::support::until([], "the template is saved", |_| {
                w.tick(cx);
                w.notices
                    .banner()
                    .is_some_and(|it| it.text.starts_with(saved))
            });
            plugin.keeps_settings.set(false);
            let told = &w.notices.banner().unwrap().text;
            assert_eq!(
                told,
                "Band saved the template “Rock”. Moss did not get the last settings of “Fake Gain” \
                 on “Voice”."
            );
            assert!(w.session().template("Rock").unwrap().exists());
            let id = queued["job"].as_u64().unwrap();
            let answer = client.desk.job(w.session_mut(), id).unwrap();
            assert_eq!(
                answer["result"]["remarks"],
                json!(["Moss did not get the last settings of “Fake Gain” on “Voice”."]),
                "{answer}"
            );
        });
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn only_the_agent_copy_that_was_written_reports_a_save(cx: &mut gpui::TestAppContext) {
        use crate::{presenters::support::Rig, project_window::workspace::Workspace};
        use gpui::AppContext;
        use moss_project_model::{ProjectFolder, TrackKind};
        use moss_project_session::SavingTemplate;
        use std::{io::BufReader, sync::mpsc};

        let rig = Rig::without_project("Anna");
        let mut session = Session::create(&rig.song(), rig.setup()).unwrap();
        let track = session
            .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        let template = session.template("Rock").unwrap();
        let document = cx.new(|_| Workspace::new(session));
        document.update(cx, |w, cx| {
            let (peer, other) = wire::UnixStream::pair().unwrap();
            let wait = Duration::from_secs(30);
            other.set_read_timeout(Some(wait)).unwrap();
            let peer = Peer::start(peer).unwrap();
            let shared = w.agents.shared.clone();
            let mut client = Client::new(1, "Band".into(), peer, true, shared.clone());
            let mut reader = BufReader::new(other);
            // The first save has its turn until both others are chosen.
            let (ready, reached) = mpsc::channel();
            let (resume, gate) = mpsc::channel();
            SavingTemplate::on_publish(move |begun| {
                assert!(!begun, "it is cancelled before");
                ready.send(()).unwrap();
                gate.recv_timeout(wait).unwrap();
            });
            let mut save = |w: &mut Workspace, track_name: &str| {
                w.session_mut()
                    .edit(|e| e.rename_track(track, track_name))
                    .unwrap();
                let save = json!({
                    "label":"Save", "actions":[{"do":"save_template","name":"Rock","replace":true}]
                });
                let queued = ask(&mut client, &mut reader, w.session_mut(), "do", save);
                queued["job"].as_u64().unwrap()
            };
            let first = save(w, "Lead");
            reached.recv_timeout(wait).unwrap();
            let older = save(w, "Low");
            let newer = save(w, "Harmony");
            let cancel = json!({"job":first,"cancel":true});
            let cancelled = ask(&mut client, &mut reader, w.session_mut(), "job", cancel);
            assert_eq!(cancelled["error"], "Cancelled");
            resume.send(()).unwrap();

            let mut desk = ActionRunner::with_shared("Band", shared);
            let mut finish = |w: &mut Workspace, job| {
                let deadline = Instant::now() + wait;
                loop {
                    let answer = desk.job(w.session_mut(), job).unwrap();
                    if answer["finished"] == true {
                        return answer;
                    }
                    assert!(Instant::now() < deadline, "the template takes too long");
                    std::thread::yield_now();
                }
            };
            let skipped = finish(w, older);
            assert_eq!(
                skipped["error"],
                "A newer save request superseded this one."
            );
            assert!(skipped["result"].is_null());
            let written = finish(w, newer);
            assert_eq!(written["result"], json!({"template":"Rock"}));
            assert!(written["error"].is_null());
            w.tick(cx);
            let notices: Vec<_> = w.notices.newest_first().map(|n| n.text.clone()).collect();
            assert_eq!(notices, ["Band saved the template “Rock”."]);
            let saved = ProjectFolder::glance(&template.path).unwrap();
            assert!(!saved.is_damaged);
            assert_eq!(saved.project.track(track).unwrap().name, "Harmony");
            w.close().unwrap();
        });
    }

    #[cfg(debug_assertions)]
    #[derive(Clone, Copy)]
    enum CancelTemplate {
        Disconnect,
        Job,
        Publishing,
        StagingLost,
    }

    #[cfg(debug_assertions)]
    fn cancel_template_save(cx: &mut gpui::TestAppContext, how: CancelTemplate) {
        use crate::{presenters::support::Rig, project_window::workspace::Workspace};
        use gpui::AppContext;
        use moss_project_model::TrackKind;
        use moss_project_session::SavingTemplate;
        use std::sync::mpsc;

        let rig = Rig::without_project("Anna");
        let mut session = Session::create(&rig.song(), rig.setup()).unwrap();
        let track = session
            .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        let template = session.template("Rock").unwrap();
        let initial = session.copy_for(&template).unwrap();
        initial.write(false).unwrap().unwrap();
        session.edit(|e| e.rename_track(track, "Lead")).unwrap();
        let document = cx.new(|_| Workspace::new(session));
        document.update(cx, |w, cx| {
            let (peer, other) = wire::UnixStream::pair().unwrap();
            let wait = Duration::from_secs(30);
            other.set_read_timeout(Some(wait)).unwrap();
            let shared = w.agents.shared.clone();
            let mut client = Client::new(
                1,
                "Band".into(),
                Peer::start(peer).unwrap(),
                true,
                shared.clone(),
            );
            let mut reader = std::io::BufReader::new(other);
            let (ready, reached) = mpsc::channel();
            let (resume, gate) = mpsc::channel();
            let publishing = matches!(
                how,
                CancelTemplate::Publishing | CancelTemplate::StagingLost
            );
            SavingTemplate::on_publish(move |started| {
                if started == publishing {
                    ready.send(()).unwrap();
                    gate.recv_timeout(wait).unwrap();
                }
            });
            let save = json!({
                "label": "Save", "actions": [{"do":"save_template","name":"Rock","replace":true}]
            });
            let queued = ask(&mut client, &mut reader, w.session_mut(), "do", save);
            let job = queued["job"].as_u64().unwrap();
            reached.recv_timeout(wait).unwrap();

            let folder = template.path.parent().unwrap();
            if matches!(how, CancelTemplate::StagingLost) {
                let staged = std::fs::read_dir(folder)
                    .unwrap()
                    .map(Result::unwrap)
                    .find(|entry| {
                        entry
                            .file_name()
                            .to_string_lossy()
                            .starts_with(".moss-unfinished-")
                    })
                    .unwrap();
                moss_project_model::project_file::rename_folder(
                    &staged.path(),
                    &rig.folder().join("Staged.moss"),
                )
                .unwrap();
            }
            let cancel = if matches!(how, CancelTemplate::Disconnect) {
                w.agents.clients.push_back(client);
                w.agent_access(1, false);
                assert!(w.agents.clients.is_empty());
                None
            } else {
                Some(ask(
                    &mut client,
                    &mut reader,
                    w.session_mut(),
                    "job",
                    json!({"job":job,"cancel":true}),
                ))
            };
            resume.send(()).unwrap();
            // The worker keeps the sender until staging has been cleaned up.
            assert_eq!(
                reached.recv_timeout(wait),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );

            let new = rig.song().with_file_name("New.moss");
            let song = template.begin(&new, rig.profile.me().clone()).unwrap();
            let expected = if matches!(how, CancelTemplate::Publishing) {
                "Lead"
            } else {
                "Voice"
            };
            assert_eq!(song.project().track(track).unwrap().name, expected);
            drop(song);
            assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1);

            let mut desk = ActionRunner::with_shared("Band", shared);
            let deadline = Instant::now() + wait;
            let result = loop {
                let reply = desk.job(w.session_mut(), job).unwrap();
                if reply["finished"] == true {
                    break reply;
                }
                assert!(Instant::now() < deadline, "the template takes too long");
                std::thread::yield_now();
            };
            w.tick(cx);
            if publishing {
                assert_eq!(cancel.unwrap()["finished"], false);
            } else if let Some(cancel) = cancel {
                assert_eq!(cancel["error"], "Cancelled");
            }
            match how {
                CancelTemplate::Disconnect | CancelTemplate::Job => {
                    assert_eq!(result["error"], "Cancelled");
                    assert!(w.notices.banner().is_none());
                }
                CancelTemplate::Publishing => {
                    assert_eq!(result["result"], json!({"template":"Rock"}));
                    assert_eq!(
                        w.notices.banner().unwrap().text,
                        "Band saved the template “Rock”."
                    );
                }
                CancelTemplate::StagingLost => {
                    assert!(result["error"].as_str().unwrap().starts_with("Cannot use "));
                    assert!(w.notices.banner().is_none());
                }
            }
            w.close().unwrap();
        });
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn disconnecting_an_agent_keeps_the_template_it_was_replacing(cx: &mut gpui::TestAppContext) {
        cancel_template_save(cx, CancelTemplate::Disconnect);
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn cancelling_a_job_keeps_the_template_it_was_replacing(cx: &mut gpui::TestAppContext) {
        cancel_template_save(cx, CancelTemplate::Job);
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn a_replacement_already_being_published_reports_success(cx: &mut gpui::TestAppContext) {
        cancel_template_save(cx, CancelTemplate::Publishing);
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn a_failed_replacement_after_a_late_cancel_reports_the_error_and_restores_the_template(
        cx: &mut gpui::TestAppContext,
    ) {
        cancel_template_save(cx, CancelTemplate::StagingLost);
    }

    #[test]
    fn a_job_answers_when_it_is_done_and_holds_up_nothing_else() {
        let (peer, _other) = wire::UnixStream::pair().unwrap();
        let mut client = Client::new(
            1,
            "Codex".into(),
            Peer::start(peer).unwrap(),
            true,
            SharedRunnerState::default(),
        );
        let state = |finished| Job {
            label: "Measure".into(),
            state: json!({"job": 1, "finished": finished}),
        };
        let call = |tool: &str, args, waited| Call {
            key: 1,
            tool: tool.into(),
            args,
            pointing: None,
            alternative: ChangeId::MAIN,
            waiting: Waiting::default(),
            measurement: None,
            received: Instant::now().checked_sub(waited).unwrap(),
            progress: 0,
            next: Instant::now(),
        };
        let now = Duration::ZERO;
        client.jobs.insert(1, state(false));
        assert!(!client.is_ready(&call("job", json!({"job":1}), now)));
        assert!(client.is_ready(&call("job", json!({"job":1,"cancel":"true"}), now)));
        assert!(client.is_ready(&call("look", json!({}), now)));
        assert!(client.is_ready(&call("job", json!({"job":1,"cancel":true}), now)));
        assert!(client.is_ready(&call("job", json!({"job":1}), WAIT_FOR_JOB)));
        // One that is not there gets its error at once.
        assert!(client.is_ready(&call("job", json!({"job":2}), now)));
        client.jobs.insert(1, state(true));
        assert!(client.is_ready(&call("job", json!({"job":1}), now)));
    }

    #[test]
    fn measure_waits_on_its_job_without_submitting_it_twice() {
        let mut rig = crate::presenters::support::Rig::new("Anna");
        let (peer, other) = wire::UnixStream::pair().unwrap();
        other
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut reader = std::io::BufReader::new(other);
        let mut reply = || {
            let bytes = wire::line(&mut reader, wire::MAX).unwrap().unwrap();
            let Reply::Answer(3, Ok(data)) = serde_json::from_slice(&bytes).unwrap() else {
                panic!(
                    "expected a measure answer, got {}",
                    String::from_utf8_lossy(&bytes)
                )
            };
            data
        };
        let mut c = Client::new(
            1,
            "Codex".into(),
            Peer::start(peer).unwrap(),
            true,
            SharedRunnerState::default(),
        );
        let measure = || Call {
            key: 3,
            tool: "measure".into(),
            args: json!({"from":"1","to":"2"}),
            pointing: None,
            alternative: ChangeId::MAIN,
            waiting: Waiting::default(),
            measurement: None,
            received: Instant::now(),
            progress: 1,
            next: Instant::now(),
        };
        c.run(&mut rig, measure());
        let mut call = c
            .calls
            .pop_front()
            .expect("keep the call until the job finishes");
        assert!(!c.is_ready(&call));
        call.received -= WAIT_FOR_JOB;
        assert!(c.is_ready(&call));
        c.run(&mut rig, call);
        assert_eq!(c.jobs.len(), 1);
        assert_eq!(reply()["job"], 1);
        c.cancel_jobs(&mut rig);
        c.run(&mut rig, measure());
        let call = c.calls.pop_front().unwrap();
        let mut agents = Agents::default();
        agents.clients.push_back(c);
        let deadline = Instant::now() + Duration::from_secs(30);
        while !agents.clients[0].is_ready(&call) {
            assert!(Instant::now() < deadline);
            rig.tick();
            agents.collect(&mut rig);
            std::thread::sleep(Duration::from_millis(2));
        }
        let c = &mut agents.clients[0];
        c.run(&mut rig, call);
        let result = reply();
        assert_eq!(result["frames"], 96000);
        assert!(result.get("job").is_none());
        assert_eq!(
            c.execute(&mut rig, &Pointing::default(), "job", &json!({"job":2}))
                .unwrap()["result"],
            result
        );
    }
}
