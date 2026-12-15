//! Per-project permissions and desks. Only Workspace::tick borrows the session.
pub(crate) mod mcp;
mod tools;
mod wire;

use crate::{globals::Selected, piano_roll::PianoRoll, timeline::Timeline, workspace::Selection};
use gpui::{App, Entity, Global, WeakEntity};
use moss_actions::{Desk, Pointing};
use moss_model::{ClipId, NoteId};
use moss_session::Session;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::{Duration, Instant};
use wire::{Peer, Reply, Request, Server};

/// Clients give up on a tool after a minute. Until then an agent should not have to
/// ask again and again. One asked 1,588 times while it mixed 24 bars.
const WAIT_FOR_JOB: Duration = Duration::from_secs(25);

#[derive(Default, Clone, PartialEq)]
pub struct Status {
    pub connected: Vec<(u64, String)>,
    pub asking: Option<(u64, String)>,
    pub working: Option<String>,
    pub problem: Option<String>,
}
impl Global for Status {}

#[derive(Default)]
pub struct Agents {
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
    desk: Desk,
    calls: VecDeque<Call>,
    jobs: BTreeMap<u64, Job>,
    recent: Option<(Instant, String)>,
}
struct Job {
    label: String,
    state: Value,
}
struct Call {
    key: u64,
    tool: String,
    args: Value,
    // "selected" must not follow a later click while waiting for analysis.
    pointing: Option<Pointing>,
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
        for c in self.clients.drain(..) {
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
        } else if let Some(c) = self.clients.remove(i) {
            self.allowed.remove(&c.name);
            c.close(
                s,
                "Access was declined or disconnected. Ask the person before connecting again.",
            );
        }
    }

    pub fn tick(&mut self, s: &mut Session, selection: &Selection, cx: &mut App) {
        let Some(folder) = crate::settings_window::agent_profile(cx) else {
            if self.server.is_some() || self.problem.is_some() {
                self.stop(s);
            }
            if cx
                .try_global::<Status>()
                .is_some_and(|v| v != &Status::default())
            {
                cx.set_global(Status::default());
            }
            return;
        };
        if self.server.is_none() && self.problem.is_none() {
            match Server::open(folder) {
                Ok(server) => self.server = Some(server),
                Err(e) => {
                    self.problem = Some(format!(
                        "Check the Agents folder in this profile, then switch agents off and on. {e}"
                    ))
                }
            }
        }
        if let Some(server) = &mut self.server
            && let Some((name, peer)) = server.accept()
        {
            if self.clients.len() < 16 {
                self.next += 1;
                let approved = self.allowed.contains(&name);
                self.clients
                    .push_back(Client::new(self.next, name, peer, approved));
            } else {
                peer.reply(Reply::Closed(
                    "Disconnect an agent in Settings first.".into(),
                ));
            }
        }
        // Drain cancellations and disconnects before choosing one call for this tick.
        self.clients.retain_mut(|c| {
            if c.receive() {
                true
            } else {
                c.cancel_jobs(s);
                false
            }
        });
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
                c.run(s, call);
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
        status.connected.sort();
        if cx.try_global::<Status>() != Some(&status) {
            cx.set_global(status);
        }
    }

    /// Take our completions before Workspace drains the human's jobs.
    pub fn collect(&mut self, s: &mut Session) {
        for c in &mut self.clients {
            for (&id, job) in &mut c.jobs {
                if job.state["finished"] != true {
                    job.state = c.desk.job(s, id).unwrap_or_else(
                        |e| serde_json::json!({"job":id,"finished":true,"error":e.text}),
                    );
                }
            }
        }
    }
}

impl Client {
    fn new(id: u64, name: String, peer: Peer, approved: bool) -> Self {
        Self {
            id,
            approved,
            desk: Desk::new(&name),
            name,
            peer,
            calls: VecDeque::new(),
            jobs: BTreeMap::new(),
            recent: None,
        }
    }
    fn is_ready(&self, call: &Call) -> bool {
        let waits = call.tool == "job"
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
    fn close(mut self, s: &mut Session, reason: &str) {
        self.cancel_jobs(s);
        self.peer.reply(Reply::Closed(reason.into()));
    }
    fn receive(&mut self) -> bool {
        if !self.peer.alive() {
            return false;
        }
        for _ in 0..16 {
            let Ok(msg) = self.peer.input.try_recv() else {
                break;
            };
            match msg {
                Request::Hello { .. } => return false,
                Request::Cancel(key) => self.calls.retain(|call| call.key != key),
                Request::Call { key, tool, args } => {
                    if self.calls.len() >= 16 || !args.is_object() {
                        return false;
                    }
                    let now = Instant::now();
                    self.calls.push_back(Call {
                        key,
                        tool,
                        args,
                        pointing: None,
                        received: now,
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
                .reply(Reply::Progress(key, 0, "Working in Moss".into()));
            if matches!(call.tool.as_str(), "do" | "measure") {
                // Show the label and let the window paint before starting an edit.
                call.progress = 1;
                self.calls.push_front(call);
                return;
            }
        }
        let p = call.pointing.get_or_insert_default();
        match self.execute(s, p, &call.tool, &call.args) {
            Ok(result) => {
                if let Some(id) = result["job"].as_u64()
                    && call.tool != "job"
                {
                    self.jobs.entry(id).or_insert(Job {
                        label,
                        state: Value::Null,
                    });
                }
                self.peer.reply(Reply::Answer(key, Ok(result)));
            }
            Err(e) if e.is_early && call.received.elapsed() < Duration::from_secs(120) => {
                call.progress += 1;
                if call.progress <= 2 || call.progress % 10 == 1 {
                    self.peer.reply(Reply::Progress(key, call.progress, e.text));
                }
                call.next = Instant::now() + Duration::from_millis(100);
                self.calls.push_front(call);
            }
            Err(e) => self.peer.reply(Reply::Answer(
                key,
                Err(serde_json::json!({"error":e.text,"owner":e.owner,"names_are_data":true})),
            )),
        }
    }
}

pub fn access(cx: &mut App, id: u64, allow: bool) {
    if let Some(w) = crate::program::project(cx).cloned() {
        w.update(cx, |w, cx| {
            w.agent_access(id, allow);
            cx.notify();
        });
    }
}

impl Status {
    pub fn sign(&self) -> Option<gpui::Stateful<gpui::Div>> {
        use gpui::{prelude::*, px};
        let (_, name) = self.connected.first()?;
        let text = if self.connected.len() == 1 {
            name.clone()
        } else {
            format!("{} agents", self.connected.len())
        };
        Some(
            crate::ui::button("agents-sign", "AI")
                .rounded_full()
                .text_xs()
                .text_color(crate::theme::accent())
                .px(px(6.))
                .tooltip(crate::ui::tip(format!("{text} · Open Agents settings")))
                .on_click(|_, _, cx| {
                    cx.stop_propagation();
                    cx.defer(crate::settings_window::open_agents);
                }),
        )
    }

    pub fn popup(&self) -> Option<gpui::Div> {
        use crate::ui::{self, Floating};
        use gpui::{Anchor, FontWeight, anchored, deferred, div, prelude::*, px};
        let panel = div()
            .floating()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .text_color(crate::theme::text())
            .text_size(px(13.))
            .whitespace_normal();
        let panel = if let Some((id, name)) = &self.asking {
            let id = *id;
            let title = format!("{name} wants to work in this project");
            let note = "This local client can read and edit the song and import files. Allow only a client you just started.";
            let decline = ui::button("agent-decline", "Not Now").on_click(move |_, _, cx| {
                cx.stop_propagation();
                access(cx, id, false);
            });
            let allow = ui::primary("agent-allow", "Allow").on_click(move |_, _, cx| {
                cx.stop_propagation();
                access(cx, id, true);
            });
            panel
                .occlude()
                .w(px(360.))
                .child(ui::text("agent-question", title).font_weight(FontWeight::SEMIBOLD))
                .child(div().text_color(crate::theme::text_dim()).child(note))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(decline)
                        .child(allow),
                )
        } else {
            let label = self.working.as_ref()?;
            panel
                .max_w(px(360.))
                .p_2()
                .child(ui::text("agent-working", label.clone()))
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
                .top(px(if self.asking.is_some() { 42. } else { 118. }))
                .right_0()
                .child(deferred(at).priority(3)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[gpui::test]
    fn pointing_in_the_global_tracks_needs_no_selected_track(cx: &mut gpui::TestAppContext) {
        use crate::{bridge::support::Rig, workspace::Workspace};
        use gpui::AppContext;
        use moss_model::{Chord, TICKS_PER_QUARTER};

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
        let timeline = cx.new(|cx| Timeline::new(document.clone(), None, cx));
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

    #[test]
    fn a_job_answers_when_it_is_done_and_holds_up_nothing_else() {
        let (peer, _other) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut client = Client::new(1, "Codex".into(), Peer::start(peer).unwrap(), true);
        let state = |finished| Job {
            label: "Measure".into(),
            state: json!({"job": 1, "finished": finished}),
        };
        let call = |tool: &str, args, waited| Call {
            key: 1,
            tool: tool.into(),
            args,
            pointing: None,
            received: Instant::now().checked_sub(waited).unwrap(),
            progress: 0,
            next: Instant::now(),
        };
        let now = Duration::ZERO;
        client.jobs.insert(1, state(false));
        assert!(!client.is_ready(&call("job", json!({"job":1}), now)));
        assert!(client.is_ready(&call("look", json!({}), now)));
        assert!(client.is_ready(&call("job", json!({"job":1,"cancel":true}), now)));
        assert!(client.is_ready(&call("job", json!({"job":1}), WAIT_FOR_JOB)));
        // One that is not there gets its error at once.
        assert!(client.is_ready(&call("job", json!({"job":2}), now)));
        client.jobs.insert(1, state(true));
        assert!(client.is_ready(&call("job", json!({"job":1}), now)));
    }
}
