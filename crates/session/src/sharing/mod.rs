//! Part C: several people in one project.
//!
//! ```text
//!  Editor ── changes ──► client ──► server ──► the clients of the others
//!  Store  ◄─ files ────►   │          │
//!  Engine ◄─ room ─────►   │          └── inside the Moss that shares (`host.rs`)
//! ```
//!
//! * `api.rs`: what the window calls.
//! * `invite.rs`: reads invitations, and keeps them with the project.
//! * `host.rs`: the server in this process.
//! * `files.rs`: sends and fetches recordings, renders and settings.
//! * `people.rs`: who is there, and what they are doing.
//! * `room.rs`: listening together.
//!
//! This file has the connection and the changes. They are safe in the project's own
//! log before they go out, and the server numbers them. So a lost connection or a
//! crash at any moment only means that some of them are sent or received again.

mod api;
mod files;
mod host;
mod invite;
mod people;
mod room;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use moss_model::{Change, ChangeError, ChangeId, FileHash, PersonId, Ticks, TrackId};
use moss_sync::{Client, ClientConfig, Event, Invite, MAX_CHANGE};

pub use api::{FollowState, PersonState, SharingState, SharingStatus};

use crate::ownership::Belongings;
use crate::state::{Core, media_hash};
use crate::{FileState, Job, SessionError, Setup};
use files::Files;
use host::Host;
use people::People;
use room::Room;

/// After an error that has ended the client.
const RETRY: Duration = Duration::from_secs(5);

/// How long a project that closes waits for the server to confirm the last edits.
/// They are safe without that, too.
const FAREWELL: Duration = Duration::from_millis(500);

const UNREACHABLE: &str = "The copy of Moss that shares this project does not answer. You can \
    go on working. Moss tries again by itself, and then everybody gets what is new.";

#[derive(Default)]
pub(crate) struct Sharing {
    state: SharingState,
    invite: Option<Invite>,
    /// The server, if it runs here.
    host: Option<Arc<Host>>,
    /// It connects again by itself after an interruption.
    client: Option<Client>,
    /// When to make another client, after an error.
    retry_at: Option<Instant>,
    /// My changes that the server has not numbered yet.
    unsent: BTreeSet<ChangeId>,
    files: Files,
    people: People,
    room: Room,
}

impl Sharing {
    /// Once, when the project is there. If it is shared, starts the server again
    /// if it ran here, and connects.
    pub fn open(&mut self, core: &mut Core) {
        let invite = core.editor.folder().map(|folder| &folder.local().invite);
        let Some(Some(text)) = invite else { return };
        match invite::read(text) {
            Ok(invite) => {
                self.invite = Some(invite);
                self.connect(core);
            }
            Err(error) => self.state.status = SharingStatus::Refused(error.to_string()),
        }
        core.changed.sharing = true;
    }

    /// Makes a folder at `path` and gets ready to fill it with the project of the
    /// invitation. `Session::join` opens it afterwards.
    ///
    /// Waits for the answer of the server, so that a wrong invitation leaves nothing
    /// behind. If `path` is a copy of the same project, that one is used.
    pub fn prepare_join(invite: &str, path: &Path, setup: &Setup) -> Result<(), SessionError> {
        invite::prepare_join(invite, path, setup)
    }

    // ---- the connection -----------------------------------------------------

    /// Makes a new client. It gets everything that is waiting.
    fn connect(&mut self, core: &mut Core) {
        self.disconnect(core);
        self.state.status = match self.try_connect(core) {
            Ok(()) => SharingStatus::Connecting,
            Err(error) => {
                self.retry_at = Some(Instant::now() + RETRY);
                SharingStatus::Offline(error.to_string())
            }
        };
    }

    fn try_connect(&mut self, core: &mut Core) -> Result<(), SessionError> {
        let Some(mut invite) = self.invite.clone() else {
            return Ok(());
        };
        if host::is_host_of(&core.profile, &invite.project) {
            let host = Host::start(&core.profile)?;
            if host.address() != invite.address {
                invite.address = host.address();
                if let Some(folder) = core.editor.folder_mut() {
                    invite::remember(folder, &invite)?;
                }
                core.notice(
                    "Another program uses the port of this shared project, so it has a new \
                     invitation. Send that to the others. They join with it, and choose the \
                     copy that they have.",
                );
                self.invite = Some(invite.clone());
            }
            self.host = Some(host);
        }
        self.state.is_host = self.host.is_some();
        self.state.invite = Some(invite.to_string());

        let me = core.editor.me();
        let person = core.editor.project().person(me);
        let client = Client::connect(ClientConfig {
            address: invite.address,
            project: invite.project,
            secret: invite.secret,
            person: me.to_bytes(),
            name: person.map(|me| me.name.clone()).unwrap_or_default(),
            colour: person.and_then(|me| me.colour).unwrap_or_default(),
            seen: core.editor.seen(),
        });
        // The client keeps them until it is connected. Those that the next tick would
        // send are among them.
        drop(core.editor.take_outgoing());
        let unsent: Vec<_> = core.editor.unsent().cloned().collect();
        self.client = Some(client);
        self.unsent.clear();
        self.files.start_again();
        self.send_changes(core, unsent);
        Ok(())
    }

    fn disconnect(&mut self, core: &mut Core) {
        (self.client, self.retry_at) = (None, None);
        self.people.forget();
        self.room.connection_lost(core);
        core.changed.sharing = true;
    }

    /// Ends the client after something that will not get better by itself soon.
    fn give_up(&mut self, core: &mut Core, status: SharingStatus) {
        self.disconnect(core);
        self.state.status = status;
    }

    fn is_connected(&self) -> bool {
        self.state.status == SharingStatus::Connected
    }

    // ---- what comes in ------------------------------------------------------

    /// First in each tick: changes of others go into `core.editor`, files that have
    /// arrived into `core.store`. Both can be in there when this returns. In the
    /// room, the transport follows.
    pub fn receive(&mut self, core: &mut Core) {
        if self.retry_at.is_some_and(|at| Instant::now() >= at) {
            self.connect(core);
        }
        let events = self.client.as_ref().map(Client::poll).unwrap_or_default();
        for event in events {
            self.handle(core, event);
            if self.client.is_none() {
                // What follows builds on what could not be done. It comes again.
                break;
            }
        }
        if let Some(client) = connected(&self.client, &self.state) {
            let now = SystemTime::now().duration_since(UNIX_EPOCH);
            let now = now.map_or(0, |now| now.as_micros() as i64);
            let correction = client.server_time_us().saturating_sub(now) / 1_000;
            core.editor.set_clock_correction(correction);
        }
        self.files.collect(core);
        if !core.transport.recording {
            self.come_back(core);
        }
        let is_connected = self.is_connected();
        self.room.tick(core, self.client.as_ref(), is_connected);
    }

    fn handle(&mut self, core: &mut Core, event: Event) {
        match event {
            Event::Connected => {
                self.state.status = SharingStatus::Connected;
                core.changed.sharing = true;
            }
            Event::Disconnected { reason } => {
                self.people.forget();
                self.room.connection_lost(core);
                let why = format!("{UNREACHABLE} ({reason})");
                self.state.status = SharingStatus::Offline(why);
                core.changed.sharing = true;
            }
            Event::Refused { reason } => {
                let why = invite::refusal(&reason);
                self.give_up(core, SharingStatus::Refused(why));
            }
            Event::Changes(changes) => self.take_changes(core, changes),
            // My own changes also come back among the others, with their numbers.
            Event::Acknowledged { .. } => {}
            Event::People(people) => {
                if self.people.set(people, core.editor.me()) {
                    core.notice(
                        "Someone is using an older version of Moss. Ask them to update before \
                         using new features, or their copy will stop syncing until they update.",
                    );
                }
                core.changed.sharing = true;
                if self.people.is_called() {
                    self.answer_call(core);
                }
            }
            Event::Room(command) => {
                if let Some(client) = &self.client {
                    self.room.handle(core, client, command);
                }
            }
            file => self.files.handle(core, file),
        }
    }

    /// In the order of the server, with those that were made here.
    fn take_changes(&mut self, core: &mut Core, changes: Vec<(u64, moss_sync::Change)>) {
        let mut problem = None;
        let mut readable = Vec::with_capacity(changes.len());
        for (number, change) in changes {
            match Change::from_bytes(&change.bytes) {
                Ok(change) => readable.push((number, change)),
                Err(error) => {
                    problem = Some(error);
                    break;
                }
            }
        }
        for (_, change) in &readable {
            core.changed.sharing |= self.unsent.remove(&change.id);
        }
        let tempo = core.editor.project().tempo().clone();
        let mine = Belongings::of_me(core);
        let received = core.editor.receive(readable);
        mine.tell_what_is_gone(core);
        let new_tempo = core.editor.project().tempo();
        if *new_tempo != tempo {
            let now = self.client.as_ref().map(Client::server_time_us);
            self.room.others_have_set(&tempo, new_tempo.clone(), now);
        }
        self.files.look_again();
        if let Err(error) = received {
            self.give_up(
                core,
                SharingStatus::Offline(SessionError::from(error).to_string()),
            );
            self.retry_at = Some(Instant::now() + RETRY);
        } else if let Some(error) = problem {
            // To leave one out would make another project of it.
            let why = match error {
                ChangeError::TooNew => {
                    "Somebody works on this project with a newer version \
                    of Moss. Update Moss to go on together. Until then, you can work on your \
                    own copy."
                }
                ChangeError::Damaged => {
                    "A change of somebody else is damaged, so this copy \
                    gets nothing more from the others. Whoever has the complete project can \
                    choose Save As, and share the new copy."
                }
            };
            self.give_up(core, SharingStatus::Refused(why.into()));
        }
    }

    /// Files that have come into the store since the last call.
    pub fn take_arrived(&mut self) -> Vec<FileHash> {
        self.files.take_arrived()
    }

    // ---- what goes out ------------------------------------------------------

    /// The tracks of the instrument and the voice that I am recording, for the others to
    /// see.
    pub fn show_recording(&mut self, tracks: [Option<TrackId>; 2]) {
        self.people.recording = tracks;
    }

    /// Last in each tick: the changes of this computer since the last call, files
    /// that are needed here, and what others can see of me. Without a connection,
    /// the changes wait in the editor.
    pub fn send(&mut self, core: &mut Core, changes: Vec<Change>, missing: &[FileHash]) {
        if !self.is_shared() {
            return;
        }
        if !changes.is_empty() {
            self.files.look_again();
            self.send_changes(core, changes);
        }
        if let Some(client) = connected(&self.client, &self.state) {
            self.files.tick(core, client, missing);
            self.people.tell(core, client, self.room.is_following());
        }
        if self.state.unsent != self.unsent.len() {
            self.state.unsent = self.unsent.len();
            core.changed.sharing = true;
        }
    }

    fn send_changes(&mut self, core: &mut Core, changes: Vec<Change>) {
        for change in changes {
            self.unsent.insert(change.id);
            let Some(client) = &self.client else { continue };
            let bytes = change.to_bytes();
            let size = bytes.len();
            let sent = client.send(moss_sync::Change {
                id: change.id.to_bytes(),
                author: change.author.person.to_bytes(),
                bytes,
            });
            if sent.is_err() && size > MAX_CHANGE {
                core.notice(format!(
                    "“{}” is too large to be shared, so the others do not get it. Undo it, and \
                     do it again in several smaller steps.",
                    change.label
                ));
            }
        }
    }

    // ---- beginning and ending -----------------------------------------------

    pub fn share(&mut self, core: &mut Core) -> Result<(), SessionError> {
        if self.is_shared() {
            return Ok(());
        }
        let Some(folder) = core.editor.folder() else {
            return Err(SessionError::say(
                "Save the project first. Then it can be shared.",
            ));
        };
        let invite = match invite::last_known(folder) {
            // The same people can go on with it.
            Some(invite) => invite,
            None if core.editor.seen() > 0 => {
                return Err(SessionError::say(
                    "This project was shared before, and its invitation is lost. Choose Save \
                     As, and share the new copy.",
                ));
            }
            None => {
                let host = Host::start(&core.profile)?;
                let invite = Invite::new(host.address())
                    .map_err(|error| SessionError::Io("The project could not be shared", error))?;
                host::make_room_for(&core.profile, &invite.project)?;
                self.host = Some(host);
                invite
            }
        };
        if let Some(folder) = core.editor.folder_mut() {
            invite::remember(folder, &invite)?;
        }
        self.invite = Some(invite);
        self.connect(core);
        // Somebody may use the invitation at once, and before this client has been
        // there, the server does not know the project. It takes a few milliseconds.
        let start = Instant::now();
        while self.state.is_host && !self.is_connected() && start.elapsed() < FAREWELL {
            self.receive(core);
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    pub fn stop_sharing(&mut self, core: &mut Core) -> Result<(), SessionError> {
        if let Some(folder) = core.editor.folder_mut() {
            invite::retire(folder)?;
        }
        self.room.leave(core);
        self.close();
        core.changed.sharing = true;
        core.changed.jobs = true;
        Ok(())
    }

    /// The project closes, or is copied with Save As and the copy is not shared.
    /// Afterwards, this is as new.
    pub fn close(&mut self) {
        // What arrives now is not for the editor: after Save As, that has another
        // project. It comes again when this one is opened.
        let start = Instant::now();
        while let Some(client) = connected(&self.client, &self.state)
            && !self.unsent.is_empty()
            && start.elapsed() < FAREWELL
        {
            for event in client.poll() {
                if let Event::Acknowledged { id, .. } = event {
                    self.unsent.remove(&ChangeId::from_bytes(id));
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        *self = Self::default();
    }

    // ---- questions ----------------------------------------------------------

    pub fn state(&self) -> &SharingState {
        &self.state
    }

    /// Files that the project needs and the store does not have, if there is somebody
    /// who can send them.
    pub fn count_missing(&self, core: &Core) -> usize {
        if !self.is_shared() {
            return 0;
        }
        let here: BTreeSet<_> = core.store.list().unwrap_or_default().into_iter().collect();
        let needed = files::files_of(core.editor.project());
        let is_missing = |file: &&FileHash| !here.contains(&media_hash(**file));
        needed.iter().filter(is_missing).count()
    }

    pub fn is_shared(&self) -> bool {
        self.state.status != SharingStatus::NotShared
    }

    /// Those who are there now, without me.
    pub fn online(&self) -> BTreeSet<PersonId> {
        self.people.online()
    }

    pub(super) fn people(&self, core: &Core) -> Vec<PersonState> {
        (self.people).list(core, self.is_connected(), self.room.is_following())
    }

    /// A file that is on its way.
    pub fn progress(&self, file: FileHash) -> Option<FileState> {
        connected(&self.client, &self.state)?;
        self.files.progress(file, self.people.online().is_empty())
    }

    /// Sending and receiving.
    pub fn jobs(&self) -> Vec<Job> {
        match self.is_connected() {
            true => self.files.jobs(),
            false => Vec::new(),
        }
    }

    // ---- the room -----------------------------------------------------------

    /// I have pressed the button.
    pub fn follow(&mut self, core: &mut Core, on: bool) {
        if core.transport.recording {
            self.room.comes_back = on;
            return;
        }
        if on != self.room.is_following() {
            self.people.call(on);
        }
        self.enter_room(core, on);
    }

    /// Somebody else has pressed it. Whoever plays or records alone is not disturbed.
    fn answer_call(&mut self, core: &mut Core) {
        if core.transport.recording {
            self.room.comes_back = true;
        } else if !core.transport.playing {
            self.enter_room(core, true);
        }
    }

    fn enter_room(&mut self, core: &mut Core, on: bool) {
        let client = connected(&self.client, &self.state);
        let somebody_plays = self.people.somebody_follows();
        self.room.follow(core, client, somebody_plays, on);
    }

    pub fn follow_state(&self) -> FollowState {
        FollowState {
            is_following: self.room.is_following(),
            leader: self.room.leader(),
        }
    }

    /// I have pressed play. Returns `true` if the room takes care of it, and starts
    /// it for everybody a moment later. With `false`, only this computer plays.
    pub fn play(&mut self, core: &mut Core, from: Ticks) -> bool {
        let client = connected(&self.client, &self.state);
        self.room.play(core, client, from)
    }

    pub fn stop(&mut self, core: &mut Core) -> bool {
        let client = connected(&self.client, &self.state);
        self.room.stop(core, client)
    }

    pub fn seek(&mut self, core: &mut Core, tick: Ticks) -> bool {
        let client = connected(&self.client, &self.state);
        self.room.seek(core, client, tick)
    }

    /// The tempo or the cycle are different, so that the position in the room is
    /// computed differently from now on.
    pub fn song_changed(&mut self, core: &mut Core) {
        let client = connected(&self.client, &self.state);
        self.room.song_changed(core, client);
    }

    /// A recording begins. What the others do does not matter until it ends.
    pub fn leave_for_recording(&mut self, core: &mut Core) {
        let was_following = self.room.is_following();
        self.room.leave(core);
        self.room.comes_back = was_following;
    }

    /// The recording has ended, or did not begin.
    pub fn come_back(&mut self, core: &mut Core) {
        if std::mem::take(&mut self.room.comes_back) {
            match core.transport.playing {
                true => self.enter_room(core, true),
                // Who has just pressed stop does not want to hear something else now.
                false => self.room.wait(core),
            }
        }
    }
}

/// The client, if what it is told now arrives now. Commands for the room that it
/// keeps until later would do harm.
fn connected<'a>(client: &'a Option<Client>, state: &SharingState) -> Option<&'a Client> {
    (client.as_ref()).filter(|_| state.status == SharingStatus::Connected)
}

#[cfg(test)]
mod tests;
