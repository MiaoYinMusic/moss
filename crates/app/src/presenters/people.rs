//! Presence changes often. Only read the log when history is open and stale.
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, UNIX_EPOCH};

use gpui::{App, Div, Entity, EntityId, Stateful, prelude::*, px};
use moss_project_model::{
    Alternative, Author, ChangeId, ChangeKind, Editor, HistoryEntry, PersonId, Project,
};
use moss_project_session::{
    CallState, CallStatus, Changed, FollowState, Job, JobKind, PersonState, Session, SessionError,
    ShareTarget, SharingState, SharingStatus,
};
use moss_ui_kit::words;

use crate::presenters::mixer_history::{self, Folds};
use crate::presenters::together::{Capsule, Shows, Together};
use crate::project_window::history_panel::{Fold, HistoryEvent, HistoryLine, HistoryPanel};
use crate::project_window::people_panel::{
    CallData, PeopleData, PeopleEvent, PeoplePanel, PersonData, Place, Transfer, TransferKind,
    VoiceData,
};
use crate::project_window::share_dialog::{self, ShareData, ShareDialog, ShareEvent, ShareState};
use crate::project_window::workspace::person_colour;
use crate::widgets::icons::Icon;
use crate::{widgets, widgets::theme};

const ONLY_HERE: &str = n!(concat!(
    "This project is shared on this ",
    computer!(),
    " only. To talk with people on other computers, click Share and share it through a server."
))
.0;

#[derive(Default)]
pub struct People {
    initialized: bool,
    agents: crate::agents::Status,
    panel: Option<EntityId>,
    dialog: Option<EntityId>,
    /// The panel, and the alternative that it shows.
    history: Option<(EntityId, ChangeId)>,
    history_len: usize,
    together: Option<Together>,
    /// Where everybody is. The tracks area shows only those who are in the same alternative.
    places: Vec<(PersonId, Option<ChangeId>)>,
    connection: String,
    target: ShareTarget,
    call: Option<CallState>,
    /// Who talks right now. This changes without anything else.
    talking: BTreeSet<PersonId>,
    tasks: HashMap<ChangeId, Vec<ChangeId>>,
}

impl People {
    /// Pass None for closed panels. Returns true when the bar or the tracks need redrawing.
    pub fn changed(
        &mut self,
        session: &Session,
        changed: &Changed,
        panel: Option<&Entity<PeoplePanel>>,
        history: Option<&Entity<HistoryPanel>>,
        dialog: Option<&Entity<ShareDialog>>,
        cx: &mut App,
    ) -> bool {
        let agents = cx.try_global::<crate::agents::Status>();
        let agents_changed = agents.is_some_and(|s| s != &self.agents);
        if let Some(s) = agents.filter(|_| agents_changed) {
            self.agents = s.clone();
        }
        let history_id = history.map(|h| (h.entity_id(), session.editor().alternative()));
        let is_new = history_id != self.history;
        // Not `seen`: the number that the server gives to my own edit adds no step.
        let history_len = session.editor().history_len();
        if let Some(view) = history
            && (is_new || !changed.project.is_empty() || history_len != self.history_len)
        {
            let lines = self.history_lines(session);
            view.update(cx, |p, cx| {
                if is_new {
                    p.go_to_top();
                }
                p.set_data(lines, cx);
            });
        }
        self.history = history_id;
        self.history_len = history_len;
        let panel_id = panel.map(|p| p.entity_id());
        let dialog_id = dialog.map(|d| d.entity_id());
        // The settings can change it while the dialog is open.
        let target = dialog.map(|_| session.share_target()).unwrap_or_default();
        // Only the panel shows it.
        let talking = panel.map(|_| session.talking()).unwrap_or_default();
        let refresh = !self.initialized
            || self.panel != panel_id
            || self.dialog != dialog_id
            || self.target != target
            || changed.sharing
            || changed.transport
            || changed.tracks
            || changed.jobs
            || !changed.files.is_empty()
            || !changed.project.is_empty();
        self.initialized = true;
        self.panel = panel_id;
        self.dialog = dialog_id;
        self.target.clone_from(&target);
        if !refresh {
            if let Some(panel) = panel
                && talking != self.talking
            {
                panel.update(cx, |p, cx| p.show_speakers(&talking, cx));
                self.talking = talking;
            }
            return agents_changed;
        }
        self.talking = talking;

        let people = session.people();
        let places = people.iter().map(|person| (person.id, person.alternative));
        let places: Vec<_> = places.collect();
        let (mut data, mut share) = presence(
            session.editor(),
            session.sharing(),
            people,
            session.follow_state(),
            session.jobs(),
        );
        data.is_stuck = panel.is_some() && session.check_leaving().is_err();
        if panel.is_some()
            && let Some((people, devices)) = session.playback_differences()
        {
            let devices = devices.join(t!(", " as list));
            let warning = t!(
                "Their version can play {devices} differently. Ask them to update Moss.",
                devices
            );
            data.playback_differences = Some((people, warning));
        }
        let call = call(session);
        if let Some(call) = call {
            for person in &mut data.people {
                person.voice = voice(call, &self.talking, person);
            }
            data.call = Some(CallData {
                on: (call.status != CallStatus::Unavailable)
                    .then_some(call.status != CallStatus::Left),
                problem: problem(call),
            });
        }
        let together = Together::of(session);
        data.together.clone_from(&together);
        let redraw = agents_changed
            || together != self.together
            || places != self.places
            || self.connection != data.connection
            || self.call.as_ref() != call;
        if redraw {
            self.together = together;
            self.places = places;
            self.connection.clone_from(&data.connection);
            self.call = call.cloned();
        }
        if let Some(panel) = panel {
            panel.update(cx, |p, cx| p.set_data(data, cx));
        }
        if let Some(dialog) = dialog {
            share.target = target;
            share.from_here = session.is_shared_from_here();
            share.by_invitation = session.is_by_invitation();
            if share.is_host && matches!(share.target, ShareTarget::Server { .. }) {
                share.missing = session.files_missing_to_move();
            }
            dialog.update(cx, |d, cx| d.set_data(share, cx));
        }
        redraw
    }

    /// None if the project is not shared.
    pub fn together(&self) -> Option<&Together> {
        self.together.as_ref()
    }

    /// What there is in the capsule of the people, if the project is shared.
    pub fn capsule(&self, has_microphone: bool) -> Option<Capsule> {
        Some(Capsule {
            others: self.together()?.others.len(),
            has_microphone,
            has_agent: !self.agents.connected.is_empty(),
        })
    }

    /// Beside the halves for playing together, if people elsewhere can be in the project.
    pub fn microphone_button(&self, session: &Session) -> Option<Stateful<Div>> {
        let call = call(session)?;
        let is_on = call.microphone;
        let tip = match problem(call) {
            Some(problem) => problem,
            None if is_on && call.status == CallStatus::Connecting => {
                t!("Connecting. The others do not hear you yet")
            }
            None if is_on && call.callers.is_empty() => {
                t!("Your microphone is on, but nobody else is in the call")
            }
            None if is_on => t!("The others hear you. Click to switch your microphone off"),
            None => t!("Talk with the others. Wear headphones. Your microphone is off"),
        };
        let (shape, color) = match is_on {
            true => (Icon::Microphone, theme::text()),
            false => (Icon::MicrophoneOff, theme::text_dim()),
        };
        let lit = is_on.then(|| match call.status {
            CallStatus::Ready => theme::accent(),
            _ => theme::cycle(),
        });
        let button = widgets::bar_icon("call-microphone", t!("Microphone"), shape, color, lit);
        Some(button.tooltip(widgets::tip(tip)))
    }

    /// The bar of a shared project, with whoever this says.
    #[cfg(test)]
    pub fn pretend(&mut self, together: Together) {
        self.together = Some(together);
    }

    #[cfg(test)]
    pub fn pretend_agent(&mut self) {
        self.agents.connected = vec![(1, "Agent".to_owned())];
    }

    #[cfg(test)]
    pub fn pretend_work(&mut self, label: &str) {
        self.agents.working = Some(label.to_owned());
    }

    pub fn share_button(&self, capsule: Option<&Capsule>, shows: Shows) -> Stateful<Div> {
        let is_wide = matches!(shows, Shows::All | Shows::ShareFaces);
        let sign = self.agents.sign(!is_wide);
        let online = self.together().map_or_else(Vec::new, Together::online);
        // Nobody can be here yet, so this is what to do about it.
        let invite = match online.is_empty() {
            true => theme::accent(),
            false => theme::text(),
        };
        let button = match capsule {
            None => share_dialog::share_button(sign.is_none(), Some(invite), &[]),
            Some(capsule) => {
                // The sign of the agents takes the place of the word, or of the icon.
                let has_word = shows == Shows::All && sign.is_none();
                let online = match shows {
                    Shows::ShareFaces => &online[..],
                    _ => &[],
                };
                let has_icon = match shows {
                    Shows::All => !has_word,
                    Shows::ShareFaces => online.is_empty(),
                    _ => sign.is_none(),
                };
                share_dialog::share_button(has_word, has_icon.then_some(invite), online)
                    .w(px(capsule.share_width(shows)))
                    .px_0()
                    .gap_0()
                    .justify_center()
            }
        };
        button
            .relative()
            .children(sign)
            .tooltip(widgets::tip(self.connection.clone()))
    }

    /// The question of an agent, or what one does right now, which begins at `top` in the
    /// window. It hangs from the Share button.
    pub fn agent_popup(&self, top: f32) -> Option<Div> {
        self.agents.popup(top)
    }

    pub fn agent_asks(&self) -> bool {
        self.agents.asks()
    }

    pub fn people_event(&self, session: &mut Session, event: &PeopleEvent) {
        match *event {
            // This is for the window.
            PeopleEvent::GoThere(_) => {}
            PeopleEvent::SetTogether(on) => session.follow(on),
            PeopleEvent::HearCall(on) => session.set_hears_call(on),
            PeopleEvent::SetVolume { person, db } => {
                session.set_voice_volume(PersonId::from_bytes(person), db);
            }
        }
    }

    /// Close is handled by the window. Copy stays in the dialog so a stale
    /// invitation never has to be stored by the window.
    pub fn share_event(&self, session: &mut Session, event: &ShareEvent) -> Result<(), String> {
        match event {
            // The others get the sounds of the plugins as they are saved.
            ShareEvent::Share => session.save().and_then(|()| session.begin_share()),
            ShareEvent::SetListed(listed) => session.set_listed(*listed),
            ShareEvent::Retry => session.begin_share(),
            ShareEvent::StopSharing => session.stop_sharing(),
            ShareEvent::MoveToServer { listed, without } => {
                (session.save()).and_then(|()| session.move_to_server(*listed, *without))
            }
            ShareEvent::Close | ShareEvent::Join | ShareEvent::ChooseServer => Ok(()),
        }
        .map_err(|e| e.to_string())
    }

    pub fn history_event(
        &mut self,
        session: &mut Session,
        event: &HistoryEvent,
    ) -> Result<(), String> {
        match *event {
            HistoryEvent::GoBackTo { id } => {
                session.edit(|e| e.go_back_to(ChangeId::from_bytes(id)))
            }
            HistoryEvent::Undo { id } => {
                let id = ChangeId::from_bytes(id);
                let ids = self
                    .tasks
                    .get(&id)
                    .map_or(std::slice::from_ref(&id), Vec::as_slice);
                session.undo_changes(ids)
            }
            HistoryEvent::UndoPart { id } => session.undo_changes(&[ChangeId::from_bytes(id)]),
        }
        .map_err(|e| SessionError::from(e).to_string())
    }

    pub(super) fn history_lines(&mut self, session: &Session) -> Vec<HistoryLine> {
        self.tasks.clear();
        let editor = session.editor();
        let history = session.history();
        let conflicts = if history.iter().any(|e| e.author.person != editor.me()) {
            editor.conflicts()
        } else {
            Default::default()
        };
        let given = labels_of_agents(&history);
        let edits = editor.mixer_edits();
        let Folds { folded, hidden } = mixer_history::fold(&history, &edits, &conflicts);
        // The steps behind the newest one of each fold.
        let parts = folded.iter().flat_map(|(newest, fold)| {
            let older = fold.steps.iter().filter(move |id| *id != newest);
            older.map(move |id| (*id, *newest))
        });
        let parts: HashMap<ChangeId, ChangeId> = parts.collect();
        let mut shown_below: HashMap<ChangeId, Vec<HistoryLine>> = HashMap::new();
        let mut lines: Vec<HistoryLine> = Vec::with_capacity(history.len());
        let mut groups: HashMap<_, usize> = HashMap::new();
        // Reverse server order, including changes made in the same millisecond.
        for entry in history.into_iter().rev() {
            if hidden.contains(&entry.id) {
                continue;
            }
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
            let given = given.get(&entry.id);
            // An agent says in its own words what a whole task has done.
            let own = edits
                .get(&entry.id)
                .filter(|_| entry.author.agent.is_none());
            let switched = own.and_then(|it| mixer_history::label_of_switches(&entry.label, it));
            let own = own.map(|edits| mixer_history::detail(editor, edits));
            let mut line = HistoryLine {
                id: entry.id.to_bytes(),
                person: PersonData {
                    id: id.to_bytes(),
                    name: author_name(editor, &entry.author),
                    colour,
                    you,
                    place: None,
                    status: String::new(),
                    online: false,
                    together: false,
                    has_to_take_back: false,
                    voice: None,
                },
                label: match entry.label.as_str() {
                    _ if saved => n!("Saved Project").0.into(),
                    "Introduce" => n!("Set Name and Color").0.into(),
                    // Up to version 0.2.11. This is only for the check of the languages.
                    "Move Regions" => n!("Move Regions").0.into(),
                    // The same, until all devices of Moss had presets.
                    "Load Instrument Preset" => n!("Load Instrument Preset").0.into(),
                    "Load MIDI FX Preset" => n!("Load MIDI FX Preset").0.into(),
                    _ => match given {
                        Some(given) => words::label(&entry.label, given),
                        None => switched.unwrap_or(entry.label),
                    },
                },
                time: UNIX_EPOCH + Duration::from_millis(entry.unix_ms),
                undone: entry.is_undone,
                conflict,
                saved,
                can_undo: undoable,
                by_agent: given.is_some(),
                detail: own,
                fold: None,
            };
            if let Some(newest) = parts.get(&entry.id) {
                line.fold = Some(Fold::Part {
                    of: folded_id(&folded[newest]),
                });
                shown_below.entry(*newest).or_default().push(line);
                continue;
            }
            if let Some(fold) = folded.get(&entry.id) {
                let part = HistoryLine {
                    fold: Some(Fold::Part {
                        of: folded_id(fold),
                    }),
                    ..line.clone()
                };
                shown_below.entry(entry.id).or_default().push(part);
                line.detail = Some(mixer_history::detail(editor, &fold.edits));
                line.fold = Some(Fold::Whole {
                    id: folded_id(fold),
                    steps: fold.steps.len(),
                });
                if undoable {
                    self.tasks.insert(entry.id, fold.steps.clone());
                }
            }
            lines.push(line);
        }
        if shown_below.is_empty() {
            return lines;
        }
        let below = |line: HistoryLine| {
            let parts = shown_below.remove(&ChangeId::from_bytes(line.id));
            std::iter::once(line).chain(parts.into_iter().flatten())
        };
        lines.into_iter().flat_map(below).collect()
    }
}

/// The oldest step. A fold keeps it when it grows.
fn folded_id(fold: &mixer_history::Fold) -> [u8; 16] {
    fold.steps[0].to_bytes()
}

/// An agent chooses its own words, and nobody translates them. Undo, Redo and Keep are words of
/// Moss around them, whoever did that.
fn labels_of_agents(history: &[HistoryEntry]) -> HashMap<ChangeId, String> {
    let mut labels: HashMap<ChangeId, String> = HashMap::new();
    for entry in history {
        let label = match &entry.kind {
            ChangeKind::Undo(ids) => ids.iter().find_map(|id| labels.get(id)).cloned(),
            // The others are what it has crossed.
            ChangeKind::Kept(ids) => ids.first().and_then(|id| labels.get(id)).cloned(),
            ChangeKind::Redo(id) => labels.get(id).cloned(),
            ChangeKind::GoBack(_) | ChangeKind::Save | ChangeKind::Automatic => None,
            _ => entry.author.agent.is_some().then(|| entry.label.clone()),
        };
        labels.extend(label.map(|label| (entry.id, label)));
    }
    labels
}

/// Those of [`labels_of_agents`] that stand in this message, the longest first. Not if a person
/// has done something with that label, as the message can be about this one.
pub fn labels_in(session: &Session, message: &str) -> Vec<String> {
    if words::is_english() || !message.contains('”') {
        return Vec::new();
    }
    labels_among(&session.history(), message)
}

fn labels_among(history: &[HistoryEntry], message: &str) -> Vec<String> {
    let given = labels_of_agents(history);
    let others = history.iter().filter(|it| !given.contains_key(&it.id));
    let others: HashSet<_> = others.map(|it| it.label.as_str()).collect();
    let labels = (given.values())
        .filter(|it| message.contains(&format!("{it}”")) && !others.contains(it.as_str()));
    let labels: BTreeSet<_> = labels.cloned().collect();
    let mut labels: Vec<_> = labels.into_iter().collect();
    labels.sort_by_key(|label| std::cmp::Reverse(label.len()));
    labels
}

/// As [`Editor::author_name`], in the language of the window.
fn author_name(editor: &Editor, author: &Author) -> String {
    let who = match editor.project().person(author.person) {
        _ if author.person == editor.me() => t!("You" as who),
        Some(person) if !person.name.is_empty() => &person.name,
        _ => t!("somebody else" as who),
    };
    match &author.agent {
        Some(agent) => t!("{agent}, for {who}", agent = agent.name, who),
        None => who.to_owned(),
    }
}

/// The first name, for a button.
pub fn short(name: &str) -> String {
    let first = name.split_whitespace().next().unwrap_or("");
    match first.char_indices().nth(11) {
        Some((end, _)) => format!("{}…", &first[..end]),
        None => first.to_owned(),
    }
}

/// None while they are offline.
fn place(state: &PersonState, all: &[Alternative], open: ChangeId) -> Option<Place> {
    let id = state.alternative.filter(|_| state.is_online)?;
    let is_here = id == open;
    if state.knows_only_main {
        return Some(Place::OnlyMain { is_here });
    }
    Some(match all.iter().find(|it| it.id == id).cloned() {
        Some(it) if is_here => Place::Here(it),
        Some(it) => Place::There(it),
        None => Place::Arriving,
    })
}

pub fn person(project: &Project, state: PersonState, place: Option<Place>) -> PersonData {
    // Another alternative has tracks with the same ids, and maybe with other names.
    let is_here = place.as_ref().is_none_or(Place::is_here);
    let name = |id| {
        project
            .track(id)
            .map(|t| t.name.as_str())
            .unwrap_or(t!("a track"))
    };
    let mut status = match (state.recording, state.is_playing, state.is_following) {
        (Some(_), ..) if !is_here => t!("Recording" as status).to_owned(),
        (Some(track), ..) => match state.also_recording {
            Some(other) => t!(
                "Recording on {track} and {other}",
                track = name(track),
                other = name(other)
            ),
            None => t!("Recording on {track}", track = name(track)),
        },
        (_, true, true) => t!("Playing together").to_owned(),
        (_, true, false) => t!("Playing alone").to_owned(),
        (_, false, true) => t!("Play Together is on").to_owned(),
        (_, false, false) => String::new(),
    };
    if let Some(track) = state.selected_track.filter(|_| is_here)
        && state.recording != Some(track)
    {
        if !status.is_empty() {
            status.push_str(" · ");
        }
        status.push_str(&t!("{track} selected", track = name(track)));
    }
    PersonData {
        id: state.id.to_bytes(),
        name: state.name,
        colour: person_colour(project, state.id, state.colour),
        you: state.is_me,
        place,
        status,
        online: state.is_online,
        together: state.is_following,
        has_to_take_back: state.has_to_take_back,
        voice: None,
    }
}

/// The call, if people elsewhere can be in the project. On one Mac, they sit beside each
/// other, and there is none.
pub fn call(session: &Session) -> Option<&CallState> {
    let call = session.call();
    let is_there = !matches!(call.status, CallStatus::NotShared | CallStatus::OnlyHere);
    (session.sharing().invite.is_some() && is_there).then_some(call)
}

/// Why nobody can talk, for the window.
fn problem(call: &CallState) -> Option<&'static str> {
    (call.status.problem()).map(|problem| words::text("", problem))
}

/// In English, for a notice.
pub fn call_problem(session: &Session) -> Option<&'static str> {
    match call(session) {
        Some(call) => call.status.problem(),
        // Only who shares it here can take it to a server.
        None if session.sharing().is_host => Some(ONLY_HERE),
        None if session.call().status == CallStatus::OnlyHere => CallStatus::OnlyHere.problem(),
        None => CallStatus::NotShared.problem(),
    }
}

fn voice(call: &CallState, talking: &BTreeSet<PersonId>, person: &PersonData) -> Option<VoiceData> {
    if !person.online {
        return None;
    }
    let id = PersonId::from_bytes(person.id);
    let (microphone, volume_db) = if person.you {
        (call.status == CallStatus::Ready).then_some((call.microphone, 0.0))
    } else {
        let caller = call.callers.iter().find(|caller| caller.person == id);
        caller.map(|caller| (caller.microphone, caller.volume_db))
    }?;
    Some(VoiceData {
        microphone,
        talking: talking.contains(&id),
        volume_db,
    })
}

fn presence(
    editor: &Editor,
    sharing: &SharingState,
    people: Vec<PersonState>,
    follow: FollowState,
    jobs: Vec<Job>,
) -> (PeopleData, ShareData) {
    let project = editor.project();
    let state = match &sharing.status {
        SharingStatus::NotShared => ShareState::NotShared,
        SharingStatus::Connecting => ShareState::Connecting,
        SharingStatus::Connected => ShareState::Connected,
        SharingStatus::Offline(reason) => ShareState::Offline {
            reason: words::say(reason),
        },
        SharingStatus::Refused(reason) => ShareState::Refused {
            reason: words::say(reason),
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
    // While everybody is in Main, there is nothing to say about it.
    let is_outside = |p: &PersonState| p.is_online && p.alternative != Some(ChangeId::MAIN);
    let alternatives = (people.iter().any(is_outside)).then(|| editor.alternatives());
    let people = people.into_iter().map(|p| {
        let all = alternatives.as_deref();
        let place = all.and_then(|all| place(&p, all, editor.alternative()));
        person(project, p, place)
    });
    let people: Vec<_> = people.collect();
    let share = ShareData {
        state,
        route: sharing.route,
        unsent: sharing.unsent,
        uploads: sharing.uploads,
        upload_errors: (sharing.upload_errors.iter())
            .map(|error| words::say(error))
            .collect(),
        downloads_to_retry: sharing.downloads_to_retry,
        invite: sharing.invite.clone(),
        people: people.clone(),
        is_host: sharing.is_host,
        listed: sharing.listed,
        listing_error: sharing.listing_error.as_deref().map(words::say),
        moving: sharing.moving,
        not_moved: (sharing.not_moved.as_deref())
            .map(|reason| words::say(&share_dialog::not_moved(reason))),
        ..ShareData::default()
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
            together: None,
            started_by,
            connection: share.connection(),
            call: None,
            is_stuck: false,
            playback_differences: None,
            transfers,
        },
        share,
    )
}

/// Anna shares a project through a server, and Ben is in the call with her.
#[cfg(test)]
pub(crate) fn in_a_call() -> [super::support::Rig; 2] {
    in_a_call_through(&super::test_server::TestServer::start())
}

#[cfg(test)]
pub(crate) fn in_a_call_through(
    server: &std::rc::Rc<super::test_server::TestServer>,
) -> [super::support::Rig; 2] {
    use super::support::{Rig, until};
    let (mut anna, mut ben) = (Rig::new("Anna"), Rig::without_project("Ben"));
    anna.use_server(server);
    ben.use_server(server);
    anna.share().unwrap();
    anna.until("the invitation", |s| s.sharing().unsent == 0);
    let invite = anna.sharing().invite.clone().unwrap();
    ben.join(&invite);
    // The call has a connection of its own, and can be faster than the project.
    until([&mut anna, &mut ben], "Ben sees Anna", |[_, ben]| {
        let callers = &ben.call().callers;
        let is_there = |id| ben.people().iter().any(|p| p.id == id && p.is_online);
        ben.call().status == CallStatus::Ready
            && callers.len() == 1
            && is_there(callers[0].person)
            && ben.editor().name_of(callers[0].person) == "Anna"
    });
    [anna, ben]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::Rig;
    use crate::widgets::theme;
    use gpui::{Hsla, TestAppContext, px, rgb, size};
    use moss_project_model::{Agent, EditError, Editor, Person, PersonId, TrackKind, UndoScope};

    #[test]
    fn offline_people_and_older_clients_have_no_voice_controls() {
        let mut person = crate::project_window::people_panel::person(1);
        let id = PersonId::from_bytes(person.id);
        let mut call = CallState {
            status: CallStatus::Ready,
            ..Default::default()
        };
        let talking = BTreeSet::from([id]);
        assert!(voice(&call, &talking, &person).is_none());
        call.callers.push(moss_project_session::Caller {
            person: id,
            microphone: true,
            volume_db: -6.,
        });
        assert!(voice(&call, &talking, &person).unwrap().talking);
        person.online = false;
        assert!(voice(&call, &talking, &person).is_none());
    }

    #[test]
    fn two_copies_of_moss_on_one_mac_show_no_call_on_either_side() {
        use crate::presenters::support::until;
        let (mut anna, mut ben) = (Rig::new("Anna"), Rig::without_project("Ben"));
        anna.share().unwrap();
        anna.until("the invitation", |s| {
            s.sharing().status == SharingStatus::Connected && s.sharing().unsent == 0
        });
        ben.join(&anna.sharing().invite.clone().unwrap());
        until([&mut anna, &mut ben], "both are there", |rigs| {
            let online = |rig: &Rig| rig.people().iter().filter(|p| p.is_online).count();
            rigs.iter().all(|rig| online(rig) == 2)
        });
        let people = People::default();
        for rig in [&anna, &ben] {
            let name = rig.profile.me().name.clone();
            assert!(people.microphone_button(rig).is_none(), "{name}");
            assert!(call(rig).is_none(), "{name}");
            assert_eq!(rig.call().status, CallStatus::OnlyHere, "{name}");
            assert!(rig.call().callers.is_empty(), "{name}");
            let problem = call_problem(rig).unwrap_or_default();
            let only_here = concat!("on this ", computer!(), " only");
            assert!(problem.contains(only_here), "{name}: {problem}");
        }
        // Only Anna can take it to a server.
        assert_eq!(call_problem(&anna), Some(ONLY_HERE));
        assert_eq!(call_problem(&ben), CallStatus::OnlyHere.problem());
    }

    #[test]
    fn a_long_name_still_fits_into_the_button() {
        assert_eq!(short("Anna B."), "Anna");
        assert_eq!(short("妙音"), "妙音");
        assert_eq!(short("Bartholomew"), "Bartholomew");
        assert_eq!(short("Bartholomews"), "Bartholomew…");
        assert_eq!(short(""), "");
    }

    #[gpui::test]
    fn the_bar_is_drawn_again_for_its_microphone_and_not_for_every_word(cx: &mut TestAppContext) {
        use crate::presenters::support::{LIMIT, TICK};
        let server = crate::presenters::test_server::TestServer::start();
        let [mut anna, mut ben] = in_a_call_through(&server);
        let [mut her_voice, _his] = [&mut anna, &mut ben].map(|it| it.use_offline_input(1));
        let mut bridge = People::default();
        let mut redraws = |ben: &Rig, changed: &Changed| {
            cx.update(|cx| bridge.changed(ben, changed, None, None, None, cx))
        };
        let news = || Changed {
            sharing: true,
            ..Changed::default()
        };
        anna.set_microphone(true).unwrap();
        ben.until("Ben sees it", |s| s.call().callers[0].microphone);
        assert!(redraws(&ben, &news()));
        let started = std::time::Instant::now();
        while ben.talking().is_empty() {
            assert!(started.elapsed() < LIMIT);
            anna.tick();
            let at = anna.host_time();
            let frames = anna.let_pass(TICK).len() / 2;
            let tone = (0..frames).map(|i| (i as f32 * 0.02).sin() * 0.3);
            her_voice.feed(&tone.collect::<Vec<_>>(), at);
            ben.tick();
            ben.let_pass(TICK);
            std::thread::sleep(TICK);
        }
        assert!(!redraws(&ben, &Changed::default()));

        // While the line is away, nothing else tells that the microphone is on.
        server.stop();
        ben.until("the server is away", |s| {
            s.call().status == CallStatus::Connecting
        });
        redraws(&ben, &news());
        for on in [true, false] {
            ben.set_microphone(on).unwrap();
            let changed = ben.tick();
            assert_eq!(ben.call().microphone, on);
            assert!(redraws(&ben, &changed), "{on}");
        }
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

    fn relay_project() -> (Rig, moss_sharing::Server, moss_sharing::test_relay::Relay) {
        let mut rig = Rig::new("Lee");
        let server = moss_sharing::Server::start(rig.folder().join("relay"), 0).unwrap();
        let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
        rig.profile.set_tls_options(relay.options());
        rig.profile
            .set_server(&relay.address().to_string(), "")
            .unwrap();
        rig.share().unwrap();
        rig.until("edits sent", |s| s.sharing().unsent == 0);
        rig.close();
        (rig, server, relay)
    }

    #[gpui::test]
    fn try_again_reconnects_without_writing_history(cx: &mut TestAppContext) {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let (mut rig, _server, relay) = relay_project();
        let mut untrusted = relay.options();
        untrusted.extra_root_pem = None;
        rig.profile.set_tls_options(untrusted);
        rig.open();
        rig.until("refused", |s| {
            matches!(s.sharing().status, SharingStatus::Refused(_))
        });
        rig.profile.set_tls_options(relay.options());
        let before = rig.history().len();
        let (dialog, cx) = cx.add_window_view(ShareDialog::new);
        let mut events = cx.events(&dialog);
        let mut bridge = People::default();
        cx.update(|_, cx| bridge.changed(&rig, &Changed::default(), None, None, Some(&dialog), cx));
        cx.run_until_parked();
        let button = cx.debug_bounds("retry-share").unwrap().center();
        cx.simulate_click(button, Default::default());
        bridge
            .share_event(&mut rig, &events.try_recv().unwrap())
            .unwrap();
        assert_eq!(rig.history().len(), before);
        rig.until("reconnected", |s| {
            s.sharing().status == SharingStatus::Connected
        });
    }

    #[gpui::test]
    fn relay_invite_waits_for_the_scan_and_both_uploads(cx: &mut TestAppContext) {
        if !moss_sharing::test_relay::available() {
            return;
        }
        use moss_media_files::{Format, write_wav};
        use std::fs;

        let (mut rig, _server, _relay) = relay_project();
        let store = moss_media_files::Store::open(rig.song().join("files")).unwrap();
        let recordings = [12_000, 48_000].map(|frames| {
            let path = rig.folder().join(format!("{frames}.wav"));
            write_wav(&path, &vec![0.25; frames], 48_000., 1, Format::Float32).unwrap();
            (store.put_file(&path).unwrap(), path)
        });
        let project = fs::read_dir(rig.folder().join("relay"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.is_dir())
            .unwrap();
        rig.open();
        assert_eq!(rig.sharing().unsent, 0);
        let (dialog, cx) = cx.add_window_view(ShareDialog::new);
        let mut bridge = People::default();
        let mut refresh = |rig: &Rig| {
            let changed = rig.changes.last().unwrap();
            cx.update(|_, cx| bridge.changed(rig, changed, None, None, Some(&dialog), cx));
            cx.run_until_parked();
            cx.debug_bounds("copy-invite").is_some()
        };
        assert_eq!(rig.sharing().uploads, None);
        assert!(!refresh(&rig), "the first scan has not returned");
        let mut remaining = Vec::new();
        crate::presenters::support::until([&mut rig], "Copy", |[rig]| {
            let visible = refresh(rig);
            if rig.jobs().iter().any(|job| job.kind == JobKind::Sending) {
                remaining.push(rig.sharing().uploads.unwrap());
                assert!(!visible);
            }
            if visible {
                for (hash, path) in &recordings {
                    let published = fs::read(project.join(hash.to_string())).unwrap();
                    assert!(published == fs::read(path).unwrap());
                }
            }
            visible
        });
        remaining.dedup();
        assert_eq!(remaining, [2, 1]);
        assert_eq!(rig.sharing().uploads, Some(0));
    }

    #[gpui::test]
    fn copy_remains_available_with_an_explanation_for_a_refused_file(cx: &mut TestAppContext) {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let (mut rig, _server, _relay) = relay_project();
        let store = moss_media_files::Store::open(rig.song().join("files")).unwrap();
        let hash = store.put_bytes(b"original", "wav").unwrap();
        let file = format!("{hash}.wav");
        let path = store.path(&hash).unwrap();
        std::fs::write(&path, b"damaged").unwrap();
        rig.open();
        crate::presenters::support::until([&mut rig], "checksum refusal", |[rig]| {
            rig.notices().concat().contains("checksum")
        });
        let (dialog, cx) = cx.add_window_view(ShareDialog::new);
        let mut bridge = People::default();
        cx.update(|_, cx| bridge.changed(&rig, &Changed::default(), None, None, Some(&dialog), cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("copy-invite").is_some());
        assert!(cx.debug_bounds("upload-errors").is_some());
        let errors = rig.sharing().upload_errors.join(" ");
        assert!(
            errors.contains(&file) && errors.contains("checksum"),
            "{errors}"
        );
        std::fs::write(path, b"original").unwrap();
        let before = rig.history().len();
        let mut events = cx.events(&dialog);
        let button = cx.debug_bounds("retry-share").unwrap().center();
        cx.simulate_click(button, Default::default());
        bridge
            .share_event(&mut rig, &events.try_recv().unwrap())
            .unwrap();
        assert_ne!(rig.sharing().uploads, Some(0));
        rig.until("corrected file sent", |s| {
            assert_eq!(s.sharing().status, SharingStatus::Connected);
            s.sharing().uploads == Some(0) && s.sharing().upload_errors.is_empty()
        });
        assert_eq!(rig.history().len(), before);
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

    #[gpui::test]
    fn an_echo_leaves_history_alone_but_a_remote_save_appears(cx: &mut TestAppContext) {
        use std::cell::Cell;
        use std::rc::Rc;

        let mut rig = Rig::new("Lee");
        let track = rig
            .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
            .unwrap();
        let mut remote = Editor::in_memory(Person {
            id: PersonId::generate(),
            name: "Anna".into(),
            colour: Some(0x3399ff),
        });
        let base: Vec<_> = (1..)
            .zip(rig.editor().unsent().chain(remote.unsent()).cloned())
            .collect();
        remote.receive(base.clone()).unwrap();
        rig.edit(|e| e.receive(base)).unwrap();

        let mut bridge = People::default();
        let (view, cx) = cx.add_window_view(|_, _| HistoryPanel::default());
        let changed = rig.tick();
        cx.update(|_, cx| bridge.changed(&rig, &changed, None, Some(&view), None, cx));
        let refreshes = Rc::new(Cell::new(0));
        let count = refreshes.clone();
        let _observer =
            cx.update(|_, cx| cx.observe(&view, move |_, _| count.set(count.get() + 1)));

        remote.rename_track(track, "Remote").unwrap();
        rig.edit(|e| e.rename_track(track, "Local")).unwrap();
        let next = rig.editor().seen() + 1;
        let incoming: Vec<_> = (next..).zip(remote.unsent().cloned()).collect();
        remote.receive(incoming.clone()).unwrap();
        rig.edit(|e| e.receive(incoming)).unwrap();
        let changed = rig.tick();
        cx.update(|_, cx| bridge.changed(&rig, &changed, None, Some(&view), None, cx));
        assert_eq!(refreshes.get(), 1);
        let seen = rig.editor().seen();
        let echo: Vec<_> = (seen + 1..).zip(rig.editor().unsent().cloned()).collect();
        assert_eq!(echo.len(), 1);
        cx.read(|cx| {
            let view = view.read(cx);
            assert_eq!(view.lines()[0].id, echo[0].1.id.to_bytes());
            assert!(view.lines()[0].conflict && view.lines()[1].conflict);
        });
        let history = rig.history();
        let conflicts = rig.editor().conflicts();
        remote.receive(echo.clone()).unwrap();
        rig.edit(|e| e.receive(echo)).unwrap();
        assert_eq!(rig.editor().seen(), seen + 1);
        assert_eq!(rig.history(), history);
        assert_eq!(rig.editor().conflicts(), conflicts);
        let changed = rig.tick();
        assert!(changed.project.is_empty());
        cx.update(|_, cx| bridge.changed(&rig, &changed, None, Some(&view), None, cx));
        assert_eq!(refreshes.get(), 1);

        remote.save().unwrap();
        let next = rig.editor().seen() + 1;
        rig.edit(|e| e.receive((next..).zip(remote.unsent().cloned())))
            .unwrap();
        let changed = rig.tick();
        assert!(changed.project.is_empty());
        cx.update(|_, cx| bridge.changed(&rig, &changed, None, Some(&view), None, cx));
        assert_eq!(refreshes.get(), 2);
        cx.read(|cx| {
            let save = &view.read(cx).lines()[0];
            assert!(save.saved && !save.person.you);
        });
    }

    #[gpui::test]
    fn the_author_picker_closes_when_history_is_reopened_or_the_song_changes(
        cx: &mut TestAppContext,
    ) {
        let mut rig = Rig::new("Anna");
        let mut bridge = People::default();
        let (view, cx) = cx.add_window_view(|_, _| HistoryPanel::default());
        let changed = rig.tick();
        cx.update(|_, cx| bridge.changed(&rig, &changed, None, Some(&view), None, cx));
        cx.simulate_resize(size(px(265.), px(600.)));

        let filter = cx.debug_bounds("filter").unwrap().center();
        cx.simulate_click(filter, Default::default());
        assert!(cx.debug_bounds("author-0").is_some());
        rig.new_alternative("Slow").unwrap();
        let changed = rig.tick();
        cx.update(|_, cx| bridge.changed(&rig, &changed, None, Some(&view), None, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("author-0").is_none());

        cx.simulate_click(filter, Default::default());
        assert!(cx.debug_bounds("author-0").is_some());
        cx.update(|_, cx| bridge.changed(&rig, &Changed::default(), None, None, None, cx));
        cx.update(|_, cx| bridge.changed(&rig, &Changed::default(), None, Some(&view), None, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("author-0").is_none());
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

    #[test]
    fn moves_in_the_mixer_name_their_track_and_share_a_line() {
        let mut rig = Rig::new("Anna");
        let add = |rig: &mut Rig, name| {
            (rig.edit(|e| e.add_track(TrackKind::Audio, name, None))).unwrap()
        };
        let (bass, drums) = (add(&mut rig, "Bass"), add(&mut rig, "Drums"));
        let mut people = People::default();
        // The label, the detail and the steps, without the parts of a fold.
        let shown = |people: &mut People, rig: &Rig| {
            let lines = people.history_lines(rig);
            let lines = lines
                .into_iter()
                .take_while(|it| it.label != "New Audio Track");
            let lines = lines.filter_map(|it| {
                let steps = match it.fold {
                    None => 1,
                    Some(Fold::Whole { steps, .. }) => steps,
                    Some(Fold::Part { .. }) => return None,
                };
                let detail = it.detail.unwrap_or_default();
                Some((it.label, format!("{} {}", detail.of, detail.value), steps))
            });
            lines.collect::<Vec<_>>()
        };
        let row = |label: &str, detail: &str, steps| (label.to_owned(), detail.to_owned(), steps);
        let edit = |rig: &mut Rig, edits: &dyn Fn(&mut Editor) -> Result<(), EditError>| {
            rig.edit(|e| edits(e)).unwrap();
        };
        // Listening to one track after the other leaves nothing behind.
        for track in [bass, drums] {
            edit(&mut rig, &|e| e.mute_tracks(&[track], true));
        }
        for track in [bass, drums] {
            edit(&mut rig, &|e| e.mute_tracks(&[track], false));
        }
        assert_eq!(shown(&mut people, &rig), []);
        edit(&mut rig, &|e| e.mute_tracks(&[drums], true));
        edit(&mut rig, &|e| e.set_volume(bass, -3.0));
        edit(&mut rig, &|e| e.set_volume(bass, -6.04));
        edit(&mut rig, &|e| e.set_pan(bass, 1.0));
        let mixed = [
            row("Change Pan", "Bass 0 → +63", 1),
            row("Change Volume", "Bass 0.0 → -6.0 dB", 2),
        ];
        let muted = row("Mute Track", "Drums ", 1);
        let lines = shown(&mut people, &rig);
        assert_eq!(lines[..2], mixed);
        assert_eq!(lines[2], muted);
        assert_eq!(lines.len(), 3);

        // Something else in between ends a fold.
        edit(&mut rig, &|e| e.rename_track(drums, "Kit"));
        edit(&mut rig, &|e| e.set_volume(bass, f64::NEG_INFINITY));
        let lines = shown(&mut people, &rig);
        assert_eq!(lines[0], row("Change Volume", "Bass -6.0 → −∞ dB", 1));
        assert_eq!(lines[1].0, "Rename Track");
        assert_eq!(lines[3], mixed[1]);
        assert_eq!(lines[4].1, muted.1.replace("Drums", "Kit"));

        // Undo takes back all of the line, or one part.
        let all = people.history_lines(&rig);
        let whole = |it: &&HistoryLine| {
            it.label == "Change Volume" && matches!(it.fold, Some(Fold::Whole { .. }))
        };
        let id = all.iter().find(whole).unwrap().id;
        edit(&mut rig, &|e| e.undo(UndoScope::Everything).map(drop));
        people.history_lines(&rig);
        (people.history_event(&mut rig, &HistoryEvent::UndoPart { id })).unwrap();
        assert_eq!(rig.project().track(bass).unwrap().volume_db, -3.0);
        edit(&mut rig, &|e| e.redo(UndoScope::Everything).map(drop));
        assert_eq!(rig.project().track(bass).unwrap().volume_db, -6.04);
        people.history_lines(&rig);
        (people.history_event(&mut rig, &HistoryEvent::Undo { id })).unwrap();
        assert_eq!(rig.project().track(bass).unwrap().volume_db, 0.0);
        let lines = shown(&mut people, &rig);
        assert_eq!(lines[0], row("Undo Change Volume", "Bass -6.0 → 0.0 dB", 1));

        let send = rig.edit(|e| e.add_send_to_new_bus(bass, "Reverb"));
        let (send, _) = send.unwrap();
        for level in [-20.0, -12.0] {
            edit(&mut rig, &|e| e.set_send_level(send, level));
        }
        let lines = shown(&mut people, &rig);
        let detail = "Bass to Reverb -∞ → -12.0 dB".replace("-∞", "−∞");
        assert_eq!(lines[0], row("Change Send Level", &detail, 2));
    }

    /// The window of a device says which knob it is. The line names the device and no track, also
    /// for a send and a fader whose track has been renamed since.
    #[test]
    fn steps_in_devices_keep_their_own_names_between_moves_in_the_mixer() {
        use moss_project_session::{Effect, FactoryDevice, MidiEffect};
        let mut rig = Rig::new("Anna");
        let keys = rig.edit(|e| e.add_track(TrackKind::Instrument, "Keys", None));
        let keys = keys.unwrap();
        let volume = |rig: &mut Rig, db| rig.edit(|e| e.set_volume(keys, db)).unwrap();
        volume(&mut rig, -3.0);
        for (device, knob) in [
            (FactoryDevice::Fx(Effect::Eq), 0),
            (FactoryDevice::Midi(MidiEffect::Chord), 3012),
        ] {
            let slot = match device {
                FactoryDevice::Fx(effect) => rig.insert_effect(keys, effect, None),
                FactoryDevice::Midi(effect) => rig.insert_midi_effect(keys, effect, None),
                FactoryDevice::Instrument(_) => unreachable!(),
            };
            let slot = slot.unwrap();
            rig.edit(|e| e.turn_knobs(slot, &[(knob, Some(3.0))]))
                .unwrap();
            let presets = rig.instrument_presets().all(device);
            let preset = (presets.iter()).find(|it| !it.knobs().is_empty()).unwrap();
            rig.load_instrument_preset(slot, preset).unwrap();
            volume(&mut rig, -6.0);
            volume(&mut rig, -3.0);
        }
        rig.edit(|e| e.rename_track(keys, "Piano")).unwrap();
        let lines = People::default().history_lines(&rig);
        let shown = lines.iter().filter_map(|it| {
            let detail = it.detail.as_ref();
            let detail = detail.map(|it| format!("{} {}", it.of, it.value));
            let is_part = matches!(it.fold, Some(Fold::Part { .. }));
            (!is_part).then_some((it.label.as_str(), detail.unwrap_or_default()))
        });
        let moved = |value: &str| ("Change Volume", format!("Piano {value}"));
        let plain = |label| (label, String::new());
        let expected = [
            plain("Rename Track"),
            moved("-3.0 dB"),
            plain("Load Preset"),
            plain("Change Chord"),
            plain("Add Chord"),
            moved("-3.0 dB"),
            plain("Load Preset"),
            plain("Change EQ"),
            plain("Add EQ"),
            moved("0.0 → -3.0 dB"),
        ];
        assert_eq!(shown.take(10).collect::<Vec<_>>(), expected);
    }

    /// Nobody translates it, also not in the undo of a person.
    #[test]
    fn the_history_knows_which_words_an_agent_chose() {
        let mut rig = Rig::new("Anna");
        let track = (rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))).unwrap();
        rig.edit(|e| {
            e.set_agent(Some(Agent {
                task: 1,
                name: "Claude".into(),
            }));
            e.group("Move Region", |e| e.rename_track(track, "Lead"))?;
            e.set_agent(None);
            Ok(())
        })
        .unwrap();
        let mut people = People::default();
        let id = people.history_lines(&rig)[0].id;
        (people.history_event(&mut rig, &HistoryEvent::Undo { id })).unwrap();
        let lines = people.history_lines(&rig);
        let lines = (lines.iter()).map(|line| (line.label.as_str(), line.by_agent));
        let expected = [
            ("Undo Move Region", true),
            ("Move Region", true),
            ("New Audio Track", false),
        ];
        assert_eq!(lines.take(3).collect::<Vec<_>>(), expected);
    }

    /// An agent can call its change by the last word of what a person did, or as Moss calls that.
    #[test]
    fn what_a_person_did_is_not_taken_for_the_words_of_an_agent() {
        let person = PersonId::generate();
        let agent = Agent {
            task: 1,
            name: "Claude".into(),
        };
        let id = |n: u128| ChangeId::from_bytes(n.to_be_bytes());
        let entry = |n, kind, label: &str, agent: Option<&Agent>| HistoryEntry {
            id: id(n),
            author: Author {
                person,
                agent: agent.cloned(),
            },
            kind,
            label: label.into(),
            is_undone: false,
            unix_ms: 0,
            made_in: ChangeId::MAIN,
        };
        let history = [
            entry(1, ChangeKind::Edit, "Rename Track", None),
            entry(2, ChangeKind::Edit, "Track", Some(&agent)),
            entry(
                3,
                ChangeKind::Kept(vec![id(1), id(2)]),
                "Keep Rename Track",
                None,
            ),
            entry(4, ChangeKind::Kept(vec![id(2), id(1)]), "Keep Track", None),
            entry(5, ChangeKind::Edit, "Rename Track", Some(&agent)),
        ];
        let given = [(2, "Track"), (4, "Track"), (5, "Rename Track")];
        let given = given.map(|(n, label)| (id(n), label.to_owned()));
        assert_eq!(labels_of_agents(&history), HashMap::from(given));
        let message = "“Undo Track” is not possible: Ann did “Rename Track”.";
        assert_eq!(labels_among(&history, message), ["Track"]);
    }

    #[test]
    fn room_data() {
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
            ..SharingState::default()
        };
        let person = PersonState {
            id,
            name: "Anna".into(),
            colour: Some(0x123456),
            is_me: false,
            is_online: true,
            has_to_take_back: false,
            alternative: Some(ChangeId::MAIN),
            knows_only_main: false,
            selected_track: Some(keys),
            recording: Some(vocals),
            also_recording: None,
            is_playing: true,
            is_following: false,
            playhead: Some(20.),
            hand: None,
        };
        let (data, share) = presence(
            rig.editor(),
            &state,
            vec![person.clone()],
            FollowState {
                is_following: true,
                leader: Some(id),
                ..FollowState::default()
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
        let both = super::person(rig.project(), both, None);
        assert_eq!(both.status, "Recording on Keys and Vocals");
        assert_eq!(data.people[0].colour, Hsla::from(rgb(0x123456)));
        assert_eq!(data.connection, share.connection());
        assert!(data.connection.contains("2 changes waiting"));
    }

    /// One line for each place where somebody can be.
    #[test]
    fn the_list_says_where_somebody_is_and_who_can_go_there() {
        let id = |n: u128| ChangeId::from_bytes(n.to_be_bytes());
        let long = "Ä".repeat(64);
        let alternative = |id, name: &str| Alternative {
            id,
            name: name.into(),
            is_gone: false,
            needs_update: false,
        };
        let main = ChangeId::MAIN;
        let all = [
            alternative(main, "Main"),
            alternative(id(1), "Slow"),
            Alternative {
                is_gone: true,
                ..alternative(id(2), "Gone")
            },
            Alternative {
                needs_update: true,
                ..alternative(id(3), "New")
            },
            alternative(id(4), &long),
        ];
        let rig = Rig::new("Sam");
        let me = rig.people().remove(0);
        let deleted = Some("It has been deleted.");
        let newer = Some("Update Moss to open “New”.");
        let old = "Only in Main, with an older version of Moss";
        let in_long = format!("In “{long}”");
        // Where they are, whether they know only Main, what is open here, what the list says of
        // it, why there is no way there, and the way.
        let cases = [
            (main, false, main, "In Main", None, None),
            (main, false, id(1), "In Main", None, Some(main)),
            (id(1), false, id(1), "In “Slow”", None, None),
            (id(1), false, main, "In “Slow”", None, Some(id(1))),
            (id(2), false, main, "In “Gone”", deleted, None),
            (id(2), false, id(2), "In “Gone”", None, None),
            (id(3), false, main, "In “New”", newer, None),
            (id(4), false, main, &in_long, None, Some(id(4))),
            (
                id(5),
                false,
                main,
                "In an alternative that is still arriving",
                None,
                None,
            ),
            (main, true, main, old, None, None),
            (main, true, id(1), old, None, Some(main)),
        ];
        for (at, knows_only_main, open, words, why_not, way) in cases {
            let state = PersonState {
                is_online: true,
                alternative: Some(at),
                knows_only_main,
                ..me.clone()
            };
            let place = place(&state, &all, open).unwrap();
            assert_eq!((place.words().as_str(), place.way()), (words, way));
            assert_eq!(place.why_not().as_deref(), why_not, "{words}");
            assert_eq!(place.is_here(), at == open, "{words}");
        }
        let offline = PersonState {
            is_online: false,
            alternative: None,
            ..me
        };
        assert_eq!(place(&offline, &all, main), None);
    }

    /// The tracks have the same ids in all alternatives, but not the same names.
    #[test]
    fn tracks_are_named_only_for_those_who_are_here() {
        let mut rig = Rig::new("Sam");
        let keys = |e: &mut Editor| e.add_track(TrackKind::Instrument, "Keys", None);
        let keys = rig.edit(keys).unwrap();
        let slow = rig.new_alternative("Slow").unwrap();
        let mut me = rig.people().remove(0);
        me.is_online = true;
        let ben = PersonState {
            id: PersonId::from_raw(2),
            is_me: false,
            selected_track: Some(keys),
            ..me.clone()
        };
        let recording = |track| PersonState {
            recording: Some(track),
            ..ben.clone()
        };
        let at = |place, person: PersonState| PersonState {
            alternative: Some(place),
            ..person
        };
        let status = |rig: &Rig, people: Vec<PersonState>| {
            let (sharing, follow) = Default::default();
            let (data, _) = presence(rig.editor(), &sharing, people, follow, vec![]);
            let ben = data.people.into_iter().last().unwrap();
            (ben.place.map(|place| place.words()), ben.status)
        };
        let (here, there) = (Some("In “Slow”".into()), Some("In Main".into()));
        assert_eq!(
            status(&rig, vec![me.clone(), at(slow, ben.clone())]),
            (here.clone(), "Keys selected".into())
        );
        assert_eq!(
            status(&rig, vec![me.clone(), at(slow, recording(keys))]),
            (here, "Recording on Keys".into())
        );
        let main = ChangeId::MAIN;
        assert_eq!(
            status(&rig, vec![me.clone(), at(main, ben.clone())]),
            (there.clone(), String::new())
        );
        assert_eq!(
            status(&rig, vec![me.clone(), at(main, recording(keys))]),
            (there, "Recording".into())
        );
        // I am in Main as well, or not connected, so nobody is anywhere else.
        rig.open_alternative(main).unwrap();
        for (is_online, place) in [(true, main), (false, slow)] {
            let me = PersonState {
                is_online,
                ..at(place, me.clone())
            };
            let expected = (None, "Keys selected".into());
            assert_eq!(status(&rig, vec![me, at(main, ben.clone())]), expected);
        }
    }

    /// It is them that everybody waits for.
    #[test]
    fn somebody_offline_can_still_have_a_step_to_take_back() {
        let rig = Rig::new("Sam");
        let me = rig.people().remove(0);
        for has_to_take_back in [false, true] {
            let state = PersonState {
                is_me: false,
                is_online: false,
                has_to_take_back,
                ..me.clone()
            };
            let person = super::person(rig.project(), state, None);
            assert!(!person.online);
            assert_eq!(person.has_to_take_back, has_to_take_back);
        }
    }

    /// The words are those of the control bar.
    #[test]
    fn the_list_says_who_plays_together() {
        let rig = Rig::new("Sam");
        let me = rig.people().remove(0);
        for (is_playing, is_following, status) in [
            (true, true, "Playing together"),
            (true, false, "Playing alone"),
            (false, true, "Play Together is on"),
            (false, false, ""),
        ] {
            let state = PersonState {
                selected_track: None,
                is_playing,
                is_following,
                ..me.clone()
            };
            assert_eq!(super::person(rig.project(), state, None).status, status);
        }
    }
}
