//! Presence changes often. Only read the log when history is open and stale.
use std::collections::HashMap;
use std::time::{Duration, UNIX_EPOCH};

use gpui::{App, Div, Entity, EntityId, Stateful, prelude::*, px};
use moss_model::{ChangeId, ChangeKind, Project};
use moss_session::{
    Changed, FollowState, Job, JobKind, PersonState, Session, SessionError, SharingState,
    SharingStatus,
};

use crate::history_panel::{HistoryEvent, HistoryLine, HistoryPanel};
use crate::people_panel::{
    PeopleData, PeopleEvent, PeoplePanel, PersonData, Transfer, TransferKind,
};
use crate::share_dialog::{self, ShareData, ShareDialog, ShareEvent, ShareState};
use crate::workspace::person_colour;
use crate::{theme, ui};

/// The button that switches Play together on takes no more than this.
pub const TOGETHER: f32 = 116.0;

#[derive(Default)]
pub struct People {
    initialized: bool,
    agents: super::agents::Status,
    panel: Option<EntityId>,
    dialog: Option<EntityId>,
    history: Option<EntityId>,
    seen: u64,
    online: Vec<PersonData>,
    connection: String,
    tasks: HashMap<ChangeId, Vec<ChangeId>>,
}

impl People {
    /// Pass None for closed panels. Returns true when the bar needs redrawing.
    pub fn changed(
        &mut self,
        session: &Session,
        changed: &Changed,
        panel: Option<&Entity<PeoplePanel>>,
        history: Option<&Entity<HistoryPanel>>,
        dialog: Option<&Entity<ShareDialog>>,
        cx: &mut App,
    ) -> bool {
        let agents = cx.try_global::<super::agents::Status>();
        let agents_changed = agents.is_some_and(|s| s != &self.agents);
        if let Some(s) = agents.filter(|_| agents_changed) {
            self.agents = s.clone();
        }
        let history_id = history.map(|h| h.entity_id());
        let seen = session.editor().seen();
        if let Some(view) = history
            && (history_id != self.history || !changed.project.is_empty() || seen != self.seen)
        {
            let lines = self.history_lines(session);
            view.update(cx, |p, cx| p.set_data(lines, cx));
        }
        self.history = history_id;
        self.seen = seen;
        let panel_id = panel.map(|p| p.entity_id());
        let dialog_id = dialog.map(|d| d.entity_id());
        let refresh = !self.initialized
            || self.panel != panel_id
            || self.dialog != dialog_id
            || changed.sharing
            || changed.transport
            || changed.tracks
            || changed.jobs
            || !changed.project.is_empty();
        self.initialized = true;
        self.panel = panel_id;
        self.dialog = dialog_id;
        if !refresh {
            return agents_changed;
        }

        let (data, share) = presence(
            session.project(),
            session.sharing(),
            session.people(),
            session.follow_state(),
            session.jobs(),
        );
        let online = share
            .people
            .iter()
            .filter(|p| p.online && share.state != ShareState::NotShared)
            .cloned()
            .collect::<Vec<_>>();
        let redraw = agents_changed || online != self.online || self.connection != data.connection;
        if redraw {
            self.online = online;
            self.connection.clone_from(&data.connection);
        }
        if let Some(panel) = panel {
            panel.update(cx, |p, cx| p.set_data(data, cx));
        }
        if let Some(dialog) = dialog {
            dialog.update(cx, |d, cx| d.set_data(share, cx));
        }
        redraw
    }

    /// Beside the share button, if the project is shared. Those who play together
    /// are invited to be joined by name.
    pub fn together_button(&self, session: &Session) -> Option<Stateful<Div>> {
        if session.sharing().status == SharingStatus::NotShared {
            return None;
        }
        let is_on = session.follow_state().is_following;
        let other = self.online.iter().find(|p| p.together && !p.you);
        let is_invited = other.is_some() && !is_on;
        let follow = session.follow_state();
        let leader = match follow.leader {
            Some(id) if id == session.editor().me() => "You started it. ".to_owned(),
            Some(id) => session
                .project()
                .person(id)
                .map_or_else(String::new, |leader| {
                    format!("{} started it. ", leader.name)
                }),
            None => String::new(),
        };
        let (label, tip) = match (other, is_on) {
            (Some(other), false) => (
                format!("Join {}", short(&other.name)),
                format!("Play what {} plays", other.name),
            ),
            (Some(_), true) => (
                "Play together".to_owned(),
                format!(
                    "{leader}Whoever presses Play or Stop does it for everybody. \
                    Click to play alone"
                ),
            ),
            (None, true) => (
                "Play together".to_owned(),
                "Nobody else plays together with you at the moment".to_owned(),
            ),
            (None, false) => (
                "Play together".to_owned(),
                "Everybody in this project hears what any of you plays".to_owned(),
            ),
        };
        let button = ui::bar_text("play-together", label, is_on.then(theme::accent))
            .max_w(px(TOGETHER))
            .overflow_hidden()
            .when(is_invited, |button| button.text_color(theme::accent()))
            .tooltip(ui::tip(tip));
        Some(button)
    }

    /// How many people the share button has to show.
    #[cfg(test)]
    pub fn pretend_online(&mut self, names: &[&str]) {
        let person = |name: &&str| PersonData {
            id: [0; 16],
            name: (*name).to_owned(),
            colour: theme::accent(),
            you: false,
            status: String::new(),
            online: true,
            together: true,
        };
        self.online = names.iter().map(person).collect();
    }

    pub fn online(&self) -> usize {
        self.online.len()
    }

    pub fn share_button(&self, has_word: bool) -> Stateful<Div> {
        let tip = self.connection.clone();
        let sign = self.agents.sign();
        share_dialog::share_button(&self.online, has_word && sign.is_none())
            .relative()
            .children(sign)
            .children(self.agents.popup())
            .tooltip(ui::tip(tip))
    }

    pub fn people_event(&self, session: &mut Session, event: &PeopleEvent) {
        let &PeopleEvent::SetTogether(on) = event;
        session.follow(on);
    }

    /// Close is handled by the window. Copy stays in the dialog so a stale
    /// invitation never has to be stored by the window.
    pub fn share_event(&self, session: &mut Session, event: &ShareEvent) -> Result<(), String> {
        match event {
            // The others get the sounds of the plugins as they are saved.
            ShareEvent::Share => session.save().and_then(|()| session.share()),
            ShareEvent::StopSharing => session.stop_sharing(),
            ShareEvent::Close => Ok(()),
        }
        .map_err(|e| e.to_string())
    }

    /// Save makes a log entry without changing any track. Call this after
    /// Cmd-S, then changed even if the next tick has no dirty flags.
    pub fn saved(&mut self) {
        self.history = None;
    }

    pub fn history_event(
        &mut self,
        session: &mut Session,
        event: &HistoryEvent,
    ) -> Result<(), String> {
        session
            .edit(|e| match *event {
                HistoryEvent::GoBackTo { id } => e.go_back_to(ChangeId::from_bytes(id)),
                HistoryEvent::Undo { id } => {
                    let id = ChangeId::from_bytes(id);
                    let ids = self
                        .tasks
                        .get(&id)
                        .map_or(std::slice::from_ref(&id), Vec::as_slice);
                    e.undo_changes(ids)
                }
            })
            .map_err(|e| SessionError::from(e).to_string())?;
        self.history = None;
        Ok(())
    }

    fn history_lines(&mut self, session: &Session) -> Vec<HistoryLine> {
        self.tasks.clear();
        let editor = session.editor();
        let history = session.history();
        let conflicts = if history.iter().any(|e| e.author.person != editor.me()) {
            editor.conflicts()
        } else {
            Default::default()
        };
        let mut lines: Vec<HistoryLine> = Vec::with_capacity(history.len());
        let mut groups: HashMap<_, usize> = HashMap::new();
        // Reverse server order, including changes made in the same millisecond.
        for entry in history.into_iter().rev() {
            let id = entry.author.person;
            let you = id == editor.me();
            let conflict = conflicts.contains(&entry.id);
            let edit = matches!(
                entry.kind,
                ChangeKind::Edit | ChangeKind::Mixer | ChangeKind::Plugin | ChangeKind::GoBack(_)
            );
            let undoable = you && !entry.is_undone && edit;
            if let Some(agent) = &entry.author.agent
                && edit
            {
                let key = (id, agent.name.clone(), agent.task);
                if let Some(&index) = groups.get(&key) {
                    let line = &mut lines[index];
                    line.conflict |= conflict;
                    line.undone &= entry.is_undone;
                    line.can_undo |= undoable;
                    if undoable {
                        self.tasks
                            .entry(ChangeId::from_bytes(line.id))
                            .or_default()
                            .push(entry.id);
                    }
                    continue;
                }
                groups.insert(key, lines.len());
                if undoable {
                    self.tasks.insert(entry.id, vec![entry.id]);
                }
            }
            let chosen = session.project().person(id).and_then(|p| p.colour);
            let colour = person_colour(session.project(), id, chosen);
            let saved = entry.kind == ChangeKind::Save;
            lines.push(HistoryLine {
                id: entry.id.to_bytes(),
                person: PersonData {
                    id: id.to_bytes(),
                    name: editor.author_name(&entry.author),
                    colour,
                    you,
                    status: String::new(),
                    online: false,
                    together: false,
                },
                label: match entry.label.as_str() {
                    _ if saved => "Saved Project".into(),
                    "Introduce" => "Set Name and Color".into(),
                    _ => entry.label,
                },
                time: UNIX_EPOCH + Duration::from_millis(entry.unix_ms),
                undone: entry.is_undone,
                conflict,
                saved,
                can_undo: undoable,
            });
        }
        lines
    }
}

/// The first name, for a button.
fn short(name: &str) -> String {
    let first = name.split_whitespace().next().unwrap_or("");
    match first.char_indices().nth(11) {
        Some((end, _)) => format!("{}…", &first[..end]),
        None => first.to_owned(),
    }
}

fn person(project: &Project, state: PersonState) -> PersonData {
    let name = |id| {
        project
            .track(id)
            .map(|t| t.name.as_str())
            .unwrap_or("a track")
    };
    let mut status = match (state.recording, state.is_playing, state.is_following) {
        (Some(track), ..) => match state.also_recording {
            Some(other) => format!("Recording on {} and {}", name(track), name(other)),
            None => format!("Recording on {}", name(track)),
        },
        (_, true, true) => "Playing together".to_owned(),
        (_, true, false) => "Playing alone".to_owned(),
        (_, false, true) => "Play together is on".to_owned(),
        (_, false, false) => String::new(),
    };
    if let Some(track) = state.selected_track
        && state.recording != Some(track)
    {
        if !status.is_empty() {
            status.push_str(" · ");
        }
        status.push_str(name(track));
        status.push_str(" selected");
    }
    PersonData {
        id: state.id.to_bytes(),
        name: state.name,
        colour: person_colour(project, state.id, state.colour),
        you: state.is_me,
        status,
        online: state.is_online,
        together: state.is_following,
    }
}

fn presence(
    project: &Project,
    sharing: &SharingState,
    people: Vec<PersonState>,
    follow: FollowState,
    jobs: Vec<Job>,
) -> (PeopleData, ShareData) {
    let state = match &sharing.status {
        SharingStatus::NotShared => ShareState::NotShared,
        SharingStatus::Connecting => ShareState::Connecting,
        SharingStatus::Connected => ShareState::Connected,
        SharingStatus::Offline(reason) => ShareState::Offline {
            reason: reason.clone(),
        },
        SharingStatus::Refused(reason) => ShareState::Refused {
            reason: reason.clone(),
        },
    };
    let started_by = follow
        .leader
        .filter(|_| follow.is_following)
        .and_then(|id| {
            people
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.clone())
                .or_else(|| project.person(id).map(|p| p.name.clone()))
        });
    let people = people
        .into_iter()
        .map(|p| person(project, p))
        .collect::<Vec<_>>();
    let share = ShareData {
        state,
        unsent: sharing.unsent,
        invite: sharing.invite.clone(),
        people: people.clone(),
        is_host: sharing.is_host,
    };
    let total = jobs.iter().filter(|j| j.kind == JobKind::Rendering).count();
    let mut current = 0;
    let transfers = jobs
        .into_iter()
        .filter_map(|job| {
            let kind = match job.kind {
                JobKind::Sending => TransferKind::Sending,
                JobKind::Receiving => TransferKind::Receiving,
                JobKind::Rendering => {
                    current += 1;
                    TransferKind::Rendering { current, total }
                }
                _ => return None,
            };
            Some(Transfer {
                kind,
                name: job.name,
                fraction: job.fraction,
            })
        })
        .collect();
    (
        PeopleData {
            people,
            together: follow.is_following,
            started_by,
            connection: share.connection(),
            transfers,
        },
        share,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::support::Rig;
    use crate::theme;
    use gpui::{Hsla, TestAppContext, px, rgb, size};
    use moss_model::{Agent, Editor, Person, PersonId, TrackKind};

    #[test]
    fn a_long_name_still_fits_into_the_button() {
        assert_eq!(short("Xufei G."), "Xufei");
        assert_eq!(short("妙音"), "妙音");
        assert_eq!(short("Bartholomew"), "Bartholomew");
        assert_eq!(short("Bartholomews"), "Bartholomew…");
        assert_eq!(short(""), "");
    }

    #[gpui::test]
    fn undo_one_edit_then_restore_a_saved_state(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Anna");
        let track = rig
            .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
            .unwrap();
        rig.save().unwrap();
        rig.edit(|e| e.rename_track(track, "Synth")).unwrap();
        let mut bridge = People::default();
        let (view, cx) = cx.add_window_view(|_, _| HistoryPanel::default());
        let mut events = cx.events(&view);
        let changed = rig.tick();
        cx.update(|_, cx| bridge.changed(&rig, &changed, None, Some(&view), None, cx));
        cx.simulate_resize(size(px(265.), px(600.)));
        assert!(cx.read(|cx| view.read(cx).lines()[1].saved));
        let row = cx.debug_bounds("edit-0").unwrap();
        cx.simulate_mouse_move(row.center(), None, Default::default());
        let button = cx.debug_bounds("undo-edit-0").unwrap().center();
        cx.simulate_click(button, Default::default());
        bridge
            .history_event(&mut rig, &events.try_recv().unwrap())
            .unwrap();
        assert_eq!(rig.project().track(track).unwrap().name, "Keys");
        let changed = rig.tick();
        cx.update(|_, cx| bridge.changed(&rig, &changed, None, Some(&view), None, cx));
        assert!(cx.read(|cx| view.read(cx).lines()[1].undone));
        rig.edit(|e| e.rename_track(track, "Rhodes")).unwrap();
        let changed = rig.tick();
        cx.update(|_, cx| bridge.changed(&rig, &changed, None, Some(&view), None, cx));
        cx.run_until_parked();
        let row = cx.debug_bounds("edit-3").unwrap();
        cx.simulate_mouse_move(row.center(), None, Default::default());
        let button = cx.debug_bounds("restore-3").unwrap().center();
        cx.simulate_click(button, Default::default());
        bridge
            .history_event(&mut rig, &events.try_recv().unwrap())
            .unwrap();
        assert_eq!(rig.project().track(track).unwrap().name, "Keys");
        assert!(matches!(
            rig.history().last().unwrap().kind,
            ChangeKind::GoBack(_)
        ));
        rig.tick();
        rig.save().unwrap();
        bridge.saved();
        let changed = rig.tick();
        cx.update(|_, cx| bridge.changed(&rig, &changed, None, Some(&view), None, cx));
        assert!(cx.read(|cx| view.read(cx).lines()[0].saved));
    }

    #[test]
    fn people_without_a_colour_get_different_ones() {
        let mut rig = Rig::new("Lee");
        for number in 1..theme::TRACK_COLOURS {
            let person = Person {
                id: PersonId::from_raw(number as _),
                name: "Anna".into(),
                // Number 3 would get this one if it were free.
                colour: (number == 7).then(|| theme::person(3)),
            };
            rig.edit(|e| e.introduce(&person)).unwrap();
        }
        let project = rig.project();
        assert_eq!(project.people().len(), theme::TRACK_COLOURS);
        let colours: Vec<_> = (project.people())
            .map(|p| person_colour(project, p.id, p.colour).to_rgb())
            .map(|c| u32::from(c) >> 8)
            .collect();
        for (i, colour) in colours.iter().enumerate() {
            assert!(!colours[..i].contains(colour), "{colours:?}");
        }
        let third = person_colour(project, PersonId::from_raw(3), None);
        assert_ne!(third, theme::track(3).wave);
    }

    #[test]
    fn sharing_saves_first() {
        let mut rig = Rig::new("Lee");
        let is_saved = |rig: &Rig| rig.history().iter().any(|e| e.kind == ChangeKind::Save);
        assert!(!is_saved(&rig));
        let people = People::default();
        people.share_event(&mut rig, &ShareEvent::Share).unwrap();
        assert!(is_saved(&rig) && rig.sharing().is_host);
        people
            .share_event(&mut rig, &ShareEvent::StopSharing)
            .unwrap();
    }

    #[gpui::test]
    fn remote_agent_and_concurrent_change_marked_in_history(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Lee");
        let track = rig
            .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
            .unwrap();
        let mut remote = Editor::in_memory(Person {
            id: PersonId::generate(),
            name: "Anna".into(),
            colour: Some(0x3399ff),
        });
        let base: Vec<_> = (1..).zip(rig.editor().unsent().cloned()).collect();
        remote.receive(base.clone()).unwrap();
        rig.edit(|e| e.receive(base)).unwrap();
        remote.set_agent(Some(Agent {
            task: 17,
            name: "Claude".into(),
        }));
        remote.rename_track(track, "Remote").unwrap();
        remote.set_pan(track, 0.6).unwrap();
        let mut bridge = People::default();
        let (view, cx) = cx.add_window_view(|_, _| HistoryPanel::default());
        let changed = rig.tick();
        cx.update(|_, cx| bridge.changed(&rig, &changed, None, Some(&view), None, cx));
        rig.edit(|e| e.rename_track(track, "Local")).unwrap();
        rig.edit(|e| e.receive((10..).zip(remote.take_outgoing())))
            .unwrap();
        let changed = rig.tick();
        cx.update(|_, cx| bridge.changed(&rig, &changed, None, Some(&view), None, cx));
        let lines = cx.read(|cx| view.read(cx).lines().to_vec());
        let agents: Vec<_> = lines
            .iter()
            .filter(|l| l.person.name == "Claude, for Anna")
            .collect();
        assert_eq!(agents.len(), 1);
        assert!(agents[0].conflict && !agents[0].can_undo);
        assert_eq!(lines.iter().filter(|l| l.conflict).count(), 2);
        assert!(
            lines
                .iter()
                .any(|l| l.person.you && l.label == "Rename Track" && l.conflict)
        );
        assert!(
            lines
                .iter()
                .all(|l| l.label != "Set Name and Color" || !l.conflict)
        );
        let error = bridge
            .history_event(&mut rig, &HistoryEvent::Undo { id: agents[0].id })
            .unwrap_err();
        assert!(error.contains("own changes"));
    }

    #[test]
    fn one_agent_request_is_one_undo_even_with_two_edits() {
        let mut rig = Rig::new("Anna");
        let track = rig
            .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
            .unwrap();
        rig.edit(|e| {
            e.set_agent(Some(Agent {
                task: 1,
                name: "Claude".into(),
            }));
            e.rename_track(track, "Lead")?;
            e.set_pan(track, -0.8)?;
            e.set_agent(None);
            Ok(())
        })
        .unwrap();
        let mut bridge = People::default();
        let lines = bridge.history_lines(&rig);
        assert_eq!(lines[0].person.name, "Claude, for You");
        bridge
            .history_event(&mut rig, &HistoryEvent::Undo { id: lines[0].id })
            .unwrap();
        let result = rig.project().track(track).unwrap();
        assert_eq!((result.name.as_str(), result.pan), ("Keys", 0.));
    }

    #[gpui::test]
    fn room_data_and_one_switch(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sam");
        let vocals = rig
            .edit(|e| e.add_track(TrackKind::Audio, "Vocals", None))
            .unwrap();
        let keys = rig
            .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
            .unwrap();
        let id = PersonId::generate();
        let state = SharingState {
            status: SharingStatus::Offline("The host left.".into()),
            invite: Some("moss://loopback".into()),
            is_host: false,
            unsent: 2,
        };
        let person = PersonState {
            id,
            name: "Anna".into(),
            colour: Some(0x123456),
            is_me: false,
            is_online: true,
            selected_track: Some(keys),
            recording: Some(vocals),
            also_recording: None,
            is_playing: true,
            is_following: false,
            playhead: Some(20.),
        };
        let (data, share) = presence(
            rig.project(),
            &state,
            vec![person.clone()],
            FollowState {
                is_following: true,
                leader: Some(id),
            },
            vec![],
        );
        assert_eq!(data.started_by.as_deref(), Some("Anna"));
        assert_eq!(data.people[0].status, "Recording on Vocals · Keys selected");
        let both = PersonState {
            recording: Some(keys),
            also_recording: Some(vocals),
            ..person
        };
        let both = super::person(rig.project(), both);
        assert_eq!(both.status, "Recording on Keys and Vocals");
        assert_eq!(data.people[0].colour, Hsla::from(rgb(0x123456)));
        assert_eq!(data.connection, share.connection());
        assert!(data.connection.contains("2 changes waiting"));
        let (view, cx) = cx.add_window_view(|_, _| PeoplePanel::default());
        let mut events = cx.events(&view);
        view.update(cx, |v, cx| v.set_data(data, cx));
        cx.run_until_parked();
        let button = cx.debug_bounds("together").unwrap().center();
        cx.simulate_click(button, Default::default());
        assert_eq!(events.try_recv().unwrap(), PeopleEvent::SetTogether(false));
    }
}
