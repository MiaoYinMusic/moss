//! Part C: several people in one project.
//!
//! ```text
//!  Editor ── changes ──► client ──► server ──► the clients of the others
//!  Store  ◄─ files ────►   │          │
//!  Engine ◄─ room ─────►   │          └── local host or remote relay
//! ```
//!
//! * `controls.rs`: what the window calls.
//! * `invite.rs`: reads invitations, and keeps them with the project.
//! * `local_server.rs`: the server in this process.
//! * `file_transfers.rs`: sends and fetches recordings, renders and settings.
//! * `settling.rs`: takes back what has crossed in an alternative that is closed here.
//! * `presence.rs`: who is there, and what they are doing.
//! * `shared_playback.rs`: listening together.
//!
//! This file has the connection and the changes. They are safe in the project's own
//! log before they go out, and the server numbers them. So a lost connection or a
//! crash at any moment only means that some of them are sent or received again.

mod controls;
mod file_transfers;
mod invite;
mod local_server;
mod pace;
mod presence;
mod settling;
mod shared_playback;
mod take_backs;
mod upload_receipts;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use moss_project_model::{
    Change, ChangeError, ChangeId, Editor, FileHash, PersonId, Ticks, TrackId,
};
use moss_sharing::{Address, Client, ClientConfig, Event, Invite, MAX_CHANGE};

pub use controls::{
    FollowState, MissingFiles, Others, PersonState, PreparedJoin, Sent, ShareTarget, SharedCopy,
    SharingState, SharingStatus,
};

use crate::plugin_ownership::Belongings;
use crate::state::{Core, media_hash};
use crate::{FileState, Job, Notice, Offer, Profile, SessionError};
use file_transfers::Files;
use local_server::{Closed, Hosted, LocalServer};
pub use presence::Hand;
use presence::People;
use settling::{Settling, Told};
pub(crate) use shared_playback::lead;
use shared_playback::{AfterRecording, SharedPlayback};
use take_backs::TakeBacks;

/// After an error that has ended the client.
const RETRY: Duration = Duration::from_secs(5);

/// After so long without a change, the history of the others has arrived.
const QUIET: Duration = Duration::from_secs(2);

/// If more changes than this come in one tick, others probably follow. The server sends up to
/// 64 at once.
const MANY_CHANGES: usize = 32;

/// How long the editor waits for more of them.
const COLLECTING: Duration = Duration::from_millis(500);

/// How long a project that closes waits for the server to confirm the last edits.
/// They are safe without that, too.
const FAREWELL: Duration = Duration::from_millis(500);

/// How long a server has to take a new project.
const CREATION: Duration = Duration::from_secs(10);

/// The same for the server in this copy of Moss. It is there, but a busy disk can take long to
/// confirm the new files.
const CREATION_HERE: Duration = Duration::from_secs(30);

/// How long a project that is to go to a server may wait for what the others have sent.
const CATCHING_UP: Duration = Duration::from_secs(10);

/// How often it looks whether that is here. It reads folders for that.
const LOOKING: Duration = Duration::from_millis(100);

/// Gives the others time to reconnect and send their status and edits. The longest pause between
/// two tries of a client is 5 seconds, before time for the connection itself.
const COMING_BACK: Duration = Duration::from_secs(6);

const NOT_UP_TO_DATE: &str = "Not everything has arrived from the others yet. Wait a moment, and \
    try again.";

const RECORDING: &str = "Stop recording first.";

const STILL_CROSSED: &str = "Somebody who is recording has made an edit that does not fit \
    together with another one. Wait until they stop, and try again.";

const NO_SERVER: &str = "Choose a server in Settings → Sharing first.";

const OTHER_SERVER: &str = "Another choice has been made in Settings → Sharing.";

const LOCAL_START_FAILED: &str = concat!(
    "Moss could not start sharing on this ",
    crate::computer!(),
    ". Try again."
);

#[derive(Default)]
pub(crate) struct Sharing {
    state: SharingState,
    // A former invitation must never pick up the default for a new share.
    previously_shared: bool,
    /// The invitation from before, while the project is not shared.
    former: Option<Invite>,
    invitation_only: bool,
    listed_on_server: bool,
    listing_wish: Option<bool>,
    /// That has not been sent yet, see [`Sharing::list_new`].
    lists_soon: bool,
    /// Somebody has asked for it, so it may also go out after a new connection.
    lists_again: bool,
    route_at: Option<Instant>,
    // Only needed when Share Again replaces the client with a new one.
    retry_unlisting: bool,
    invite: Option<Invite>,
    // Kept separate so ticks and automatic retries cannot send anything yet.
    pending: Option<Invite>,
    /// A new project is not shared until the first welcome.
    creating: Option<Creation>,
    moving: Option<Move>,
    /// Keeps this project available on the server inside Moss.
    host: Option<Hosted>,
    /// See [`COMING_BACK`].
    back_at: Option<Instant>,
    /// It connects again by itself after an interruption.
    client: Option<Client>,
    /// Another one for each client, see [`Sharing::calls_through`].
    pub(crate) client_number: u64,
    /// When to make another client, after an error.
    retry_at: Option<Instant>,
    /// When it connected, or the last change of others came in.
    heard_at: Option<Instant>,
    /// The song may still be on its way, see [`Sharing::check_arrived`].
    is_arriving: bool,
    /// After a long time without a connection, changes come in hundreds of parts. The editor
    /// compares each part with everything that was done here meanwhile, which takes nearly as
    /// long as for all of them. So they wait here, as if the connection were slower, until
    /// this time.
    waiting: Vec<(u64, moss_sharing::Change)>,
    waiting_until: Option<Instant>,
    /// My changes that the server has not numbered yet.
    unsent: BTreeSet<ChangeId>,
    // Cancel can be followed by another Close before the next tick.
    pending_settings: bool,
    files: Files,
    settling: Settling,
    people: People,
    take_backs: TakeBacks,
    room: SharedPlayback,
}

/// A project on this Mac that goes to the chosen server, as soon as it can.
struct Move {
    /// The server that the person has agreed to.
    to: Address,
    /// Whether the local share was active before the move started.
    was_shared: bool,
    listed: bool,
    without: usize,
    look_at: Instant,
    until: Instant,
    looked_late: bool,
}

struct Creation {
    from: Option<From>,
    until: Instant,
    arrived: Arc<OnceLock<Instant>>,
    queued: Vec<Event>,
}

/// A project that leaves the server on this Mac. Until the new server has it, nobody can
/// work on it there: what comes in now would be lost.
struct From {
    closed: Closed,
    invite: Invite,
    /// If the new server does not take it, it goes on being shared on this Mac.
    was_shared: bool,
}

impl Creation {
    fn new(client: &Client, until: Instant, from: Option<From>) -> Self {
        let arrived = Arc::new(OnceLock::new());
        let first = arrived.clone();
        let ui = std::thread::current().id();
        // The first client event is the welcome or the connection error.
        // Ignore the synchronous wake from set_waker itself.
        client.set_waker(move || {
            if first.get().is_none() && std::thread::current().id() != ui {
                first.get_or_init(Instant::now);
            }
        });
        // A fast reply can precede registration. Keep it for the first tick.
        let queued = client.poll();
        if !queued.is_empty() {
            arrived.get_or_init(Instant::now);
        }
        Self {
            from,
            until,
            arrived,
            queued,
        }
    }

    fn poll(&mut self, client: &Client) -> Option<Vec<Event>> {
        let polled_at = Instant::now();
        let events = if self.queued.is_empty() {
            client.poll()
        } else {
            std::mem::take(&mut self.queued)
        };
        // A busy window can tick long after the server has answered.
        let arrived = self.arrived.get().copied().unwrap_or(polled_at);
        (arrived < self.until).then_some(events)
    }
}

impl Sharing {
    /// Once, when the project is there. If it is shared, starts the server again
    /// if it ran here, and connects.
    pub fn open(&mut self, core: &mut Core) {
        self.former = core.editor.folder().and_then(invite::last_known);
        self.previously_shared = core.editor.seen() > 0 || self.former.is_some();
        self.new_listing(core);
        // Moss has stopped in the moment in which the project moved.
        if let Some(folder) = core.editor.folder()
            && let Some(old) = invite::left_behind(folder)
            && (!is_from_here(core, &old)
                || (invite::flush(folder).is_ok()
                    && local_server::retire(&core.profile, &old.project).is_ok()))
        {
            invite::forget_former(folder);
        }
        let invite = core.editor.folder().map(|folder| &folder.local().invite);
        let Some(Some(text)) = invite else { return };
        // One of my own can have no number either, when it has just gone to this server.
        self.is_arriving = core.editor.seen() > 0 || core.editor.project().track_count() == 0;
        match invite::read(text) {
            Ok(invite) => match core.profile.connection(&invite) {
                Some(true) => {
                    self.invite = Some(invite);
                    self.connect(core);
                }
                None => self.pending = Some(invite),
                Some(false) => {}
            },
            Err(error) => self.state.status = SharingStatus::Refused(error.to_string()),
        }
        core.changed.sharing = true;
    }

    fn new_listing(&mut self, core: &mut Core) {
        if self.invite.is_none() {
            // On another server, a project that was shared on this Mac is a new one.
            let is_new = !self.previously_shared || self.would_move(core);
            let listed = (is_new && core.profile.has_server_key()).then_some(!self.invitation_only);
            core.changed.sharing |= self.state.listed != listed;
            self.state.listed = listed;
        }
    }

    fn set_listed(&mut self, core: &mut Core, listed: bool) -> Result<(), SessionError> {
        self.new_listing(core);
        if self.invite.is_none() && self.state.listed.is_some() {
            self.invitation_only = !listed;
            self.new_listing(core);
            return Ok(());
        }
        let Some(client) = connected(&self.client, &self.state)
            .filter(|client| client.can_list() && self.state.listed.is_some())
        else {
            return Err(SessionError::say(
                "Connect to a server with a session list first.",
            ));
        };
        let has_to_wait = listed && core.editor.awaits_numbers();
        if !has_to_wait {
            client
                .set_listed(listed.then(|| listing_name(core)))
                .map_err(|e| SessionError::say(e.to_string()))?;
        }
        self.retry_unlisting = false;
        self.lists_soon = has_to_wait;
        self.lists_again = has_to_wait;
        self.listing_wish = Some(listed);
        self.state.listed = Some(listed);
        self.state.listing_error = None;
        core.changed.sharing = true;
        Ok(())
    }

    // ---- the connection -----------------------------------------------------

    /// Makes a new client. It gets everything that is waiting.
    pub fn connect(&mut self, core: &mut Core) {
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
        if matches!(invite.address, Address::Local(_))
            && local_server::is_host_of(core.profile.folder(), &invite.project)
        {
            let (host, started) = LocalServer::start(&core.profile)?;
            if Address::Local(host.address()) != invite.address {
                invite.address = host.address().into();
                if self.moving.as_ref().is_none_or(|it| it.was_shared)
                    && let Some(folder) = core.editor.folder_mut()
                {
                    invite::remember(folder, &invite)?;
                    core.notice(
                        "Another program uses the port of this shared project, so it has a new \
                         invitation. Send that to the others. They join with it, and choose the \
                         copy that they have.",
                    );
                }
                self.invite = Some(invite.clone());
            }
            self.host = Some(host.host_project(invite.project)?);
            if started {
                self.back_at = Some(Instant::now() + COMING_BACK);
            }
        }
        self.state.is_host = self.host.is_some();
        self.state.invite = Some(invite.to_string());

        self.retry_unlisting = self.listing_wish == Some(false);
        self.client = Some(Client::join(Self::config(core, &invite)));
        self.client_number = next_number();
        self.start_files(core, &invite);
        self.settling.project_changed();
        self.catch_up(core);
        Ok(())
    }

    fn config(core: &Core, invite: &Invite) -> ClientConfig {
        let me = core.editor.me();
        let person = core.editor.project().person(me);
        ClientConfig {
            address: invite.address.clone(),
            key: None,
            tls: core.profile.tls_options(),
            project: invite.project,
            secret: invite.secret,
            person: me.to_bytes(),
            name: person.map(|me| me.name.clone()).unwrap_or_default(),
            colour: person.and_then(|me| me.colour).unwrap_or_default(),
            seen: core.editor.seen(),
        }
    }

    fn start_files(&mut self, core: &Core, invite: &Invite) {
        let log = upload_receipts::Log::for_guest(core.profile.folder(), invite);
        self.files.start_again(log);
        self.state.uploads = None;
    }

    /// What is new since the last tick goes at the end of this one, or later: it can still wait
    /// for the disk.
    fn catch_up(&mut self, core: &mut Core) {
        let new: BTreeSet<_> = core.editor.outgoing().iter().map(|it| it.id).collect();
        let unsent = core.editor.unsent().filter(|it| !new.contains(&it.id));
        let unsent: Vec<_> = unsent.cloned().collect();
        if let Some(folder) = core.editor.folder().filter(|_| !unsent.is_empty()) {
            // While nobody else had the song, or before a crash, nobody has asked the disk for
            // these. If it refuses, they go all the same, as after two seconds of an edit.
            folder.flush_later().run().ok();
        }
        // The client keeps them until it is connected.
        self.unsent.clear();
        self.send_changes(core, unsent);
        self.state.unsent = self.unsent.len();
    }

    fn disconnect(&mut self, core: &mut Core) {
        // The next client asks for what the editor does not have.
        self.take_waiting(core);
        (self.client, self.retry_at) = (None, None);
        self.state.listed = None;
        if self.listing_wish == Some(true) {
            self.listing_wish = None;
        }
        self.people.forget(Instant::now());
        self.room.connection_lost(core);
        core.changed.sharing = true;
    }

    /// Ends the client after something that will not get better by itself soon.
    fn give_up(&mut self, core: &mut Core, status: SharingStatus) {
        self.disconnect(core);
        self.state.status = status;
    }

    /// The client for the call, with a number that tells it from the ones before. Not for a
    /// project that the server has not accepted yet, and never for one on this Mac only.
    pub fn calls_through(&self, core: &Core) -> Option<(u64, &Client)> {
        let client = self.client.as_ref().filter(|_| self.creating.is_none())?;
        (!self.is_only_here(core)).then_some((self.client_number, client))
    }

    /// Shared by a copy of Moss on this Mac, this one or another. Its people sit beside each
    /// other, so it has no call.
    pub fn is_only_here(&self, core: &Core) -> bool {
        let Some(invite) = &self.invite else {
            return false;
        };
        // Whatever the settings say, the server is inside this copy.
        self.host.is_some() || is_only_here(core, invite)
    }

    fn is_connected(&self) -> bool {
        self.state.status == SharingStatus::Connected
    }

    // ---- what comes in ------------------------------------------------------

    /// First in each tick: changes of others go into `core.editor`, files that have
    /// arrived into `core.store`. Both can be in there when this returns. In the
    /// room, the transport follows. Returns whether it had a start scheduled this tick.
    pub fn receive(&mut self, core: &mut Core) -> bool {
        self.new_listing(core);
        self.follow_route(core);
        if self.retry_at.is_some_and(|at| Instant::now() >= at) {
            self.connect(core);
        }
        let events = match (&self.client, &mut self.creating, &self.invite) {
            (Some(client), Some(creation), Some(invite)) => match creation.poll(client) {
                Some(events) => events,
                None => {
                    let reason = match invite.address {
                        Address::Local(_) => LOCAL_START_FAILED.into(),
                        Address::Tls { .. } => invite.address.unreachable(),
                    };
                    self.creation_failed(core, reason);
                    return false;
                }
            },
            (Some(client), _, _) => client.poll(),
            _ => Vec::new(),
        };
        self.hear(core, events);
        self.set_clock(core);
        self.files.collect(core);
        if !core.transport.recording {
            self.come_back(core, Instant::now());
        }
        if let (Some(client), Some(others)) = (&self.client, self.others_play(core)) {
            self.room.decide(core, client, &self.people, others);
        }
        let can_tell_tempo = self.is_connected() && core.editor.has_joined();
        self.room.tick(core, self.client.as_ref(), can_tell_tempo)
    }

    /// Dates edits by the client's last measurement, which follows changes to the clock.
    /// Until the first measurement, only the saved correction is available.
    fn set_clock(&self, core: &mut Core) {
        let Some(invite) = self.invite.as_ref().or(self.former.as_ref()) else {
            return;
        };
        let client = self.client.as_ref();
        let measured = client.and_then(Client::clock_correction);
        // Without a round trip, the answer has waited behind something large. And a server in
        // a copy of Moss on this Mac has the same clock.
        if let Some(correction) = measured
            && client.and_then(Client::rtt_us).is_some()
            && !self.is_only_here(core)
        {
            core.profile.remember_clock(&invite.address, correction);
        }
        let correction = measured.or_else(|| core.profile.clock_correction(&invite.address));
        if let Some(correction) = correction {
            core.editor.set_clock_correction(correction.now());
        }
    }

    /// What has come in one tick.
    fn hear(&mut self, core: &mut Core, events: Vec<Event>) {
        let changes = events.iter().map(|event| match event {
            Event::Changes(changes) => changes.len(),
            _ => 0,
        });
        if changes.sum::<usize>() > MANY_CHANGES {
            self.waiting_until
                .get_or_insert_with(|| Instant::now() + COLLECTING);
        }
        for event in events {
            let was_creating = self.creating.is_some();
            self.handle(core, event);
            // What follows builds on what could not be done. It comes again. Or it is from
            // a server that has not taken the project, which has another client now.
            if self.client.is_none()
                || (was_creating && self.creating.is_none() && !self.is_connected())
            {
                break;
            }
        }
        if self.waiting_until.is_some_and(|at| {
            let now = Instant::now();
            now >= at || self.moving.as_ref().is_some_and(|it| now >= it.until)
        }) {
            self.take_waiting(core);
        }
    }

    fn take_waiting(&mut self, core: &mut Core) {
        self.waiting_until = None;
        let waiting = std::mem::take(&mut self.waiting);
        if !waiting.is_empty() {
            self.take_changes(core, waiting);
        }
    }

    /// A connection can start through the entrance and become direct, or go back.
    fn follow_route(&mut self, core: &mut Core) {
        let now = Instant::now();
        if self.route_at.is_some_and(|at| now < at) {
            return;
        }
        self.route_at = Some(now + Duration::from_millis(500));
        let route = self.client.as_ref().and_then(Client::route);
        core.changed.sharing |= self.state.route != route;
        self.state.route = route;
    }

    fn creation_failed(&mut self, core: &mut Core, reason: String) {
        let from = self.creating.take().and_then(|creation| creation.from);
        // With this, the server on this Mac lets the others in again.
        let back = from.and_then(|from| from.was_shared.then_some(from.invite));
        let still_wanted = self.files.still_wanted();
        *self = Self {
            invitation_only: self.invitation_only,
            previously_shared: self.previously_shared,
            former: self.former.take(),
            ..Self::default()
        };
        core.changed.sharing = true;
        if let Some(invite) = back {
            self.invite = Some(invite);
            self.files.fetch_too(still_wanted);
            self.connect(core);
            self.back_at = Some(Instant::now() + COMING_BACK);
            return self.stay(core, reason);
        }
        self.new_listing(core);
        self.state.status = SharingStatus::Refused(reason);
    }

    /// The server has made room for the project. From now on, it belongs there.
    fn settle_in(&mut self, core: &mut Core) -> Result<(), SessionError> {
        if let Some(invite) = &self.invite {
            core.profile.remember_connection(invite, true)?;
        }
        let creation = self.creating.as_mut();
        let from = creation.and_then(|creation| creation.from.as_ref());
        if let Some(from) = from {
            if let Some(folder) = core.editor.folder() {
                invite::keep_former(folder, &from.invite)?;
            }
            // If Moss stops after this, the project is still shared on this Mac, and the
            // server there says the numbers again.
            core.editor.leave_server()?;
        }
        if let (Some(folder), Some(invite)) = (core.editor.folder_mut(), &self.invite) {
            invite::remember(folder, invite)?;
            self.state.invite = Some(invite.to_string());
        }
        self.state.moving = false;
        // What has been left behind is not there.
        self.files.fetch_too(BTreeSet::new());
        let from = self.creating.take().and_then(|creation| creation.from);
        // If any of this fails, the next start does it.
        if let (Some(from), Some(folder)) = (from, core.editor.folder())
            && invite::flush(folder).is_ok()
            && from.closed.retire().is_ok()
        {
            invite::forget_former(folder);
        }
        Ok(())
    }

    fn handle(&mut self, core: &mut Core, event: Event) {
        self.handle_at(core, event, Instant::now());
    }

    fn handle_at(&mut self, core: &mut Core, event: Event, now: Instant) {
        if self.creating.is_some() {
            match event {
                Event::Connected => {
                    if let Err(error) = self.settle_in(core) {
                        return self.creation_failed(core, error.to_string());
                    }
                    self.previously_shared = true;
                    self.former = None;
                    self.catch_up(core);
                    // Publish only after the invitation is safe on disk. The
                    // client waits for a snapshot before sending the request.
                    self.list_new(core);
                }
                Event::Disconnected { reason } if self.state.is_host => {
                    return self.creation_failed(core, format!("{LOCAL_START_FAILED} {reason}"));
                }
                Event::Disconnected { reason } | Event::Refused { reason } => {
                    return self.creation_failed(core, reason);
                }
                _ => return,
            }
        }
        match event {
            Event::Connected => {
                self.heard_at = Some(now);
                self.files.connected();
                let listeners_may_return = self.people.connected(now);
                if self.room.after_recording != AfterRecording::StaysOut && listeners_may_return {
                    self.room.keep_playback_private = true;
                }
                self.state.status = SharingStatus::Connected;
                if let Some(client) = &self.client
                    && self.room.play_to_restore(core).is_some()
                {
                    client.probe_room();
                }
                core.changed.sharing = true;
            }
            Event::RoomEmpty { generation } => {
                if let Some(client) = connected(&self.client, &self.state)
                    && let Some(play) = self.room.play_to_restore(core)
                {
                    client.restore_room(generation, play);
                }
            }
            Event::Listed(name) => {
                // A copy hosted in Moss also speaks the protocol but has no list.
                // On loopback only a saved server link identifies a session list.
                if self.through_server()
                    && let Some(client) = &self.client
                    && (client.is_remote()
                        || self.invite.as_ref().is_some_and(|invite| {
                            core.profile
                                .servers()
                                .iter()
                                .any(|s| s.address() == &invite.address)
                        }))
                {
                    self.listed_on_server = name.is_some();
                    if self.retry_unlisting && client.can_list() {
                        match client.set_listed(None) {
                            Ok(()) => self.retry_unlisting = false,
                            Err(error) => self.state.listing_error = Some(error.to_string()),
                        }
                    } else if !self.retry_unlisting
                        && self.listing_wish == Some(self.listed_on_server)
                        && !client.unlisting_pending()
                    {
                        self.listing_wish = None;
                        self.state.listing_error = None;
                    }
                    self.state.listed = Some(if self.state.listing_error.is_some() {
                        self.listed_on_server
                    } else {
                        self.listing_wish.unwrap_or(self.listed_on_server)
                    });
                    core.changed.sharing = true;
                }
            }
            Event::ListingFailed { reason } => {
                if self.listing_wish == Some(true) {
                    self.listing_wish = None;
                }
                self.state.listed = Some(self.listed_on_server);
                self.state.listing_error = Some(reason);
                core.changed.sharing = true;
            }
            Event::Disconnected { reason } => {
                self.state.listed = None;
                if self.listing_wish == Some(true) {
                    self.listing_wish = None;
                    self.lists_soon = false;
                }
                self.people.forget(now);
                self.room.connection_lost(core);
                let why = if self.through_server() {
                    format!(
                        "The sharing server disconnected. You can go on working. Moss will try again automatically. {reason}"
                    )
                } else {
                    format!(
                        "The copy of Moss that shares this project does not answer. You can go on working. Moss tries again by itself, and then everybody gets what is new. ({reason})"
                    )
                };
                self.state.status = SharingStatus::Offline(why);
                core.changed.sharing = true;
            }
            Event::Refused { reason } => {
                let why = invite::refusal(&reason);
                self.give_up(core, SharingStatus::Refused(why));
            }
            Event::ChangesPaused { reason } => core.notice(reason),
            Event::Changes(changes) => {
                self.heard_at = Some(now);
                match self.waiting_until {
                    Some(_) => self.waiting.extend(changes),
                    None => self.take_changes(core, changes),
                }
            }
            // My own changes also come back among the others, with their numbers.
            Event::Acknowledged { .. } => {}
            Event::People(people) => {
                if self.people.set(people, core.editor.me(), now) {
                    core.notice(
                        "Someone is using an older version of Moss. Ask them to update before \
                         using new features, or their copy will stop syncing until they update.",
                    );
                }
                core.changed.sharing = true;
                if let Some(person) = self.people.called_by(core.editor.alternative()) {
                    self.answer_call(core, person);
                }
            }
            Event::Room(command) => {
                if let Some(client) = &self.client {
                    match self.others_play(core) {
                        Some(_) => self.room.handle(core, client, command),
                        None => self.room.handle_repeated(core, client, command),
                    }
                }
            }
            file => self.files.handle(core, file),
        }
    }

    /// In the order of the server, with those that were made here.
    fn take_changes(&mut self, core: &mut Core, changes: Vec<(u64, moss_sharing::Change)>) {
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
        let alternatives = core.editor.alternatives();
        let closed = core.editor.closed_changes();
        let could_go_on = core.editor.check_alternative().is_ok();
        let open = core.editor.alternative();
        let was_deleted = core.editor.alternative_deleted_by(open).is_some();
        let had_joined = core.editor.has_joined();
        let received = core.editor.receive(readable);
        core.changed.project.other |= core.editor.alternatives() != alternatives;
        core.changed.alternatives |= core.editor.closed_changes() > closed;
        if let Err(why) = core.editor.check_alternative()
            && could_go_on
        {
            core.notice(why);
        }
        let deleted_by = core.editor.alternative_deleted_by(open);
        if let Some(who) = deleted_by.filter(|_| !was_deleted) {
            let (who, alternative) = (core.editor.name_of(who), core.editor.alternative_name());
            let text =
                format!("{who} deleted “{alternative}”. You are still in it and can keep working.");
            core.notice(Notice::offering(text, Offer::RestoreAlternative(open)));
        }
        mine.tell_what_is_gone(core);
        let new_tempo = core.editor.project().tempo();
        // The room plays Main. Another alternative has a tempo of its own.
        if *new_tempo != tempo && core.editor.alternative() == ChangeId::MAIN {
            // A tempo point from initial replay is part of the room's tempo map.
            let now = self
                .client
                .as_ref()
                .filter(|_| had_joined)
                .map(Client::server_time_us);
            self.room.others_have_set(&tempo, new_tempo.clone(), now);
        }
        self.files.project_changed();
        self.settling.project_changed();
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

    /// Once in a tick, after the open alternative: takes back what has crossed in the closed ones,
    /// and returns what the authors here should know of one of them. Never waits.
    pub fn settle_elsewhere(&mut self, core: &mut Core, is_recording: bool) -> Option<Told> {
        // After Stop Sharing, no number comes any more.
        if !self.is_shared() {
            return None;
        }
        #[cfg(test)]
        if core.is_older {
            return None;
        }
        (self.settling).go_on(core, is_recording, self.moving.is_some())
    }

    /// The same for all of them, before the song goes on in a copy where nobody would do it any
    /// more. Waits for the disk.
    pub fn settle_all_elsewhere(&mut self, core: &mut Core) -> Vec<Told> {
        self.settling.finish(core)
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

    /// The numbers of a device that I hold, for the others to see.
    pub fn show_hand(&mut self, core: &Core, hand: Hand) {
        self.people.show_hand(hand, core.editor.alternative());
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
            // Until Welcome, only scan locally. catch_up sends the entire backlog.
            if self.creating.is_none() {
                self.send_changes(core, changes);
            }
        }
        if self.creating.is_none() {
            self.list_new(core);
        }
        let client = connected(&self.client, &self.state);
        self.files.tick(core, client, Some(missing));
        // Also without a line, because the next greeting repeats what was told last.
        if let Some(client) = &self.client {
            self.people.tell(core, client, self.room.is_following());
        }
        if let Some(errors) = self.files.take_errors() {
            core.changed.sharing |= self.state.upload_errors != errors;
            self.state.upload_errors = errors;
        }
        let downloads_to_retry = self.files.has_downloads_to_retry(missing);
        core.changed.sharing |= self.state.downloads_to_retry != downloads_to_retry;
        self.state.downloads_to_retry = downloads_to_retry;
        let uploads = self.files.uploads();
        // With those that still wait for the disk here.
        let unsent = self.unsent.len() + core.editor.outgoing().len();
        if unsent == 0 && uploads == Some(0) && self.state.upload_errors.is_empty() {
            self.pending_settings = false;
        }
        if self.state.unsent != unsent || self.state.uploads != uploads {
            self.state.uploads = uploads;
            self.state.unsent = unsent;
            core.changed.sharing = true;
        }
    }

    /// Puts a new project into the list of its server. One that was on a server before waits
    /// until the new one has numbered what it had there. The invitation appears even later, so
    /// nobody can work on it in between.
    fn list_new(&mut self, core: &mut Core) {
        if !self.lists_soon || core.editor.awaits_numbers() {
            return;
        }
        self.lists_soon = false;
        if self.listing_wish == Some(true)
            && let Some(client) = &self.client
            && let Err(error) = match self.lists_again {
                true => client.set_listed(Some(listing_name(core))),
                false => client.set_initial_listing(listing_name(core)),
            }
        {
            self.listing_wish = None;
            self.state.listing_error = Some(error.to_string());
            core.changed.sharing = true;
        }
    }

    fn send_changes(&mut self, core: &mut Core, changes: Vec<Change>) {
        for change in changes {
            self.unsent.insert(change.id);
            let Some(client) = &self.client else { continue };
            let bytes = change.to_bytes();
            let size = bytes.len();
            let sent = client.send(moss_sharing::Change {
                id: change.id.to_bytes(),
                author: change.author.person.to_bytes(),
                bytes,
            });
            if sent.is_err() && size > MAX_CHANGE {
                // Nobody has to wait for what will never go.
                self.unsent.remove(&change.id);
                core.notice(too_large(core, &change));
            }
        }
    }

    // ---- beginning and ending -----------------------------------------------

    pub fn share(&mut self, core: &mut Core) -> Result<(), SessionError> {
        self.begin_share(core)?;
        if self.pending.is_some() {
            return Err(SessionError::say(
                "Confirm the sharing server in the project window first.",
            ));
        }
        self.wait_for_creation(core)
    }

    fn wait_for_creation(&mut self, core: &mut Core) -> Result<(), SessionError> {
        while self.creating.is_some() {
            self.receive(core);
            std::thread::sleep(Duration::from_millis(1));
        }
        if self.invite.is_none()
            && let SharingStatus::Refused(reason) = &self.state.status
        {
            return Err(SessionError::say(reason.clone()));
        }
        Ok(())
    }

    pub fn begin_share(&mut self, core: &mut Core) -> Result<(), SessionError> {
        let timeout = match core.profile.chosen_server() {
            Some(_) => CREATION,
            None => CREATION_HERE,
        };
        self.begin_share_with_timeout(core, timeout)
    }

    fn begin_share_with_timeout(
        &mut self,
        core: &mut Core,
        timeout: Duration,
    ) -> Result<(), SessionError> {
        if self.invite.is_some() {
            self.files.retry_downloads();
            if !self.state.upload_errors.is_empty() {
                self.files.retry_uploads();
                self.state.uploads = self.files.uploads();
                core.changed.sharing = true;
            }
            if matches!(
                self.state.status,
                SharingStatus::Refused(_) | SharingStatus::Offline(_)
            ) {
                self.connect(core);
            }
            return Ok(());
        }
        let Some(folder) = core.editor.folder() else {
            return Err(SessionError::say(
                "Save the project first. Then it can be shared.",
            ));
        };
        let mut from = None;
        match invite::last_known(folder) {
            Some(invite) if goes_to_server(core, &invite) => {
                // Since Stop Sharing, nobody knows the rendered sounds of other alternatives, or
                // what has crossed there.
                let is_complete = core.editor.is_settled()
                    && self.knows_elsewhere(core)
                    && self.missing_to_move(core, Some(&invite)).is_empty();
                let closed = match is_complete {
                    true => close_here(core, &invite)?,
                    false => None,
                };
                let Some(closed) = closed else {
                    // Catch up for the move without saving an active local share.
                    self.move_soon(core, !self.invitation_only, 0)?;
                    self.invite = Some(invite);
                    self.connect(core);
                    return Ok(());
                };
                from = Some(From {
                    closed,
                    invite,
                    was_shared: false,
                });
            }
            // The same people can go on with it.
            Some(invite) if core.profile.connection(&invite) != Some(true) => {
                self.pending = Some(invite);
                core.changed.sharing = true;
                return Ok(());
            }
            Some(invite) => return self.resume(core, invite),
            None if core.editor.seen() > 0 => {
                return Err(SessionError::say(
                    "This project was shared before, and its invitation is lost. Choose Save \
                     As, and share the new copy.",
                ));
            }
            None => {}
        }
        self.create(core, timeout, from)
    }

    /// A project that is shared on this Mac goes to the chosen server, in its folder and
    /// with its history. The server gives it a new invitation. `listed` is whether
    /// everybody with the server's link can see it. `without` is how many files may be
    /// missing.
    ///
    /// It goes as soon as everything that the others have sent is here, and after a start of the
    /// server here, not before they have had the time to come back. Until the new server has
    /// taken it, nothing changes: if that fails, the project is shared on this Mac as before,
    /// and [`SharingState::not_moved`] says why.
    pub fn move_to_server(
        &mut self,
        core: &mut Core,
        listed: bool,
        without: usize,
    ) -> Result<(), SessionError> {
        let is_shared_here = (self.invite.as_ref())
            .is_some_and(|invite| self.creating.is_none() && is_from_here(core, invite));
        if !is_shared_here {
            return Err(SessionError::say(concat!(
                "This project is not shared on this ",
                crate::computer!(),
                "."
            )));
        }
        self.move_soon(core, listed, without)
    }

    fn move_soon(
        &mut self,
        core: &mut Core,
        listed: bool,
        without: usize,
    ) -> Result<(), SessionError> {
        let server = core.profile.chosen_server();
        let server = server.ok_or_else(|| SessionError::say(NO_SERVER))?;
        let now = Instant::now();
        self.moving = Some(Move {
            to: server.address().clone(),
            was_shared: core
                .editor
                .folder()
                .is_some_and(|folder| folder.local().invite.is_some()),
            listed,
            without,
            look_at: now,
            until: now + CATCHING_UP,
            looked_late: false,
        });
        self.settling.move_soon();
        self.invitation_only = !listed;
        self.state.moving = true;
        self.state.not_moved = None;
        core.changed.sharing = true;
        Ok(())
    }

    /// Runs after the tick has received and settled the others' edits.
    pub fn move_on(&mut self, core: &mut Core) {
        let (Some(invite), Some(it)) = (&self.invite, &mut self.moving) else {
            return;
        };
        let now = Instant::now();
        if now < it.look_at {
            return;
        }
        it.look_at = now + LOOKING;
        let (is_late, without) = (now >= it.until, it.without);
        // The question was about that server, and This Mac would only get it again.
        let server = core.profile.chosen_server();
        if server.is_none_or(|server| *server.address() != it.to) {
            return self.stay(core, OTHER_SERVER.into());
        }
        // The thread says it soon, and before that the project does not leave.
        if is_late || self.knows_elsewhere(core) {
            let missing = self.missing_to_move(core, Some(invite));
            self.files.fetch_too(missing);
        }
        let missing = self.files.still_wanted().len().saturating_sub(without);
        let reason = match self.waits_for(core, missing, is_late) {
            Some(reason) => reason,
            None => match close_here(core, invite) {
                Ok(Some(closed)) => return self.leave(core, closed),
                Ok(None) => NOT_UP_TO_DATE.into(),
                Err(error) => return self.stay(core, error.to_string()),
            },
        };
        let refused = matches!(self.state.status, SharingStatus::Refused(_));
        // A change may still be on its way from the source or waiting to be sent.
        if is_late
            && !refused
            && reason == NOT_UP_TO_DATE
            && let Some(it) = &mut self.moving
            && !it.looked_late
        {
            it.looked_late = true;
        } else if is_late || refused {
            self.stay(core, reason);
        }
    }

    /// Why this copy has not got everything yet that the others have sent. `missing` is how
    /// many files it waits for.
    fn waits_for(&self, core: &Core, missing: usize, is_late: bool) -> Option<String> {
        match &self.state.status {
            SharingStatus::Connected => {}
            SharingStatus::Offline(reason) | SharingStatus::Refused(reason) => {
                return Some(reason.clone());
            }
            SharingStatus::Connecting | SharingStatus::NotShared => {
                return Some(NOT_UP_TO_DATE.into());
            }
        }
        if core.transport.recording {
            return Some(RECORDING.into());
        }
        if !is_late && !self.knows_elsewhere(core) {
            return Some(NOT_UP_TO_DATE.into());
        }
        // What is too large for any server never gets a number.
        let can_go = |change: &Change| change.to_bytes().len() <= MAX_CHANGE;
        // What others have done while the server was away, nobody knows here before they are back.
        if self.back_at.is_some_and(|at| Instant::now() < at)
            || !self.waiting.is_empty()
            || !core.editor.is_settled()
            || core.editor.unsent().any(can_go)
        {
            return Some(NOT_UP_TO_DATE.into());
        }
        // On the new server, nobody would do it any more. What others do in the open one is only
        // known after a look, and in a busy song, each edit asks for another.
        if !self.settling.left(core, !is_late).is_empty() {
            let failure = self.settling.failure();
            return Some(failure.unwrap_or(NOT_UP_TO_DATE).into());
        }
        // Who is not there now would do that only in the copy that they have. The others do it
        // soon, or when they have recorded. If not, there is nothing to take back.
        let online = self.people.online();
        let is_there = |person| !is_late && online.contains(&person);
        let records = |person| self.people.is_recording(person);
        let mut awaited = core.editor.awaited().into_iter();
        if awaited.any(|person| is_there(person) || records(person)) {
            return Some(STILL_CROSSED.into());
        }
        let open = core.editor.alternative();
        for (id, awaited) in self.settling.awaited() {
            // Up to 0.2.14, Moss never does it outside Main.
            let does_it = |person| id == ChangeId::MAIN || !self.people.knows_only_main(person);
            let mut awaited = awaited.iter().copied();
            let busy = awaited.find(|it| is_there(*it) || records(*it) && does_it(*it));
            if let Some(person) = busy {
                return Some(match id == open {
                    true => STILL_CROSSED.into(),
                    false => still_crossed_in(core, id, person),
                });
            }
        }
        match missing {
            0 => None,
            1 => Some("One file has not arrived from the others yet.".into()),
            missing => Some(format!(
                "{missing} files have not arrived from the others yet."
            )),
        }
    }

    fn leave(&mut self, core: &mut Core, closed: Closed) {
        let (Some(invite), Some(it)) = (self.invite.clone(), self.moving.take()) else {
            return;
        };
        self.room.leave(core);
        core.restore_own_cycle();
        self.disconnect(core);
        let still_wanted = self.files.still_wanted();
        *self = Self {
            previously_shared: true,
            former: self.former.take(),
            invitation_only: !it.listed,
            ..Self::default()
        };
        self.files.fetch_too(still_wanted);
        let from = From {
            closed,
            invite: invite.clone(),
            was_shared: it.was_shared,
        };
        if let Err(error) = self.create(core, CREATION, Some(from)) {
            if it.was_shared {
                self.invite = Some(invite);
                self.connect(core);
                self.back_at = Some(Instant::now() + COMING_BACK);
                self.stay(core, error.to_string());
            } else {
                self.creation_failed(core, error.to_string());
            }
        }
    }

    fn stay(&mut self, core: &mut Core, reason: String) {
        if self.moving.as_ref().is_some_and(|it| !it.was_shared) {
            self.room.leave(core);
            if !core.transport.recording {
                core.restore_own_cycle();
            }
            return self.creation_failed(core, reason);
        }
        self.moving = None;
        self.state.moving = false;
        self.state.not_moved = Some(reason);
        core.changed.sharing = true;
    }

    /// Whether Share takes the project from this Mac to the chosen server.
    fn would_move(&self, core: &Core) -> bool {
        (self.former.as_ref()).is_some_and(|invite| goes_to_server(core, invite))
    }

    /// Whether it is shared from this Mac, or was the last time.
    pub fn is_from_here(&self, core: &Core) -> bool {
        (self.invite.as_ref().or(self.former.as_ref()))
            .is_some_and(|invite| is_from_here(core, invite))
    }

    /// The server of a project that is not shared at the moment, unless it is the one in
    /// this copy of Moss.
    pub fn belongs_to(&self, core: &Core) -> Option<&Address> {
        let former = self.former.as_ref().filter(|_| self.invite.is_none())?;
        (!is_from_here(core, former)).then_some(&former.address)
    }

    fn create(
        &mut self,
        core: &mut Core,
        timeout: Duration,
        from: Option<From>,
    ) -> Result<(), SessionError> {
        if core.profile.server_unsaved() {
            return Err(SessionError::say(concat!(
                "Sharing settings are not saved. In Settings → Sharing, enter a valid server or select This ",
                crate::computer!(Title),
                " only."
            )));
        }
        if from.is_some() && core.profile.chosen_server().is_none() {
            return Err(SessionError::say(NO_SERVER));
        }
        let (address, key, host) = if let Some(server) = core.profile.chosen_server() {
            (
                server.address().clone(),
                server.link().map(|link| link.key),
                None,
            )
        } else {
            let (host, _) = LocalServer::start(&core.profile)?;
            (host.address().into(), None, Some(host))
        };
        let invite = Invite::new(address)
            .map_err(|error| SessionError::Io("The project could not be shared", error))?;
        self.host = match host {
            Some(host) => {
                local_server::make_room_for(&core.profile, &invite.project)?;
                Some(host.host_project(invite.project)?)
            }
            None => None,
        };
        let until = Instant::now() + timeout;
        let client = Client::create_until(
            ClientConfig {
                key,
                // Nobody has seen anything of it there.
                seen: 0,
                ..Self::config(core, &invite)
            },
            until,
        );
        // Joining, resuming and reconnecting never inherit this default.
        self.lists_soon = key.is_some() && !self.invitation_only;
        self.lists_again = false;
        self.listing_wish = self.lists_soon.then_some(true);
        self.state.listed = None;
        self.state.moving = from.is_some();
        self.start_files(core, &invite);
        self.creating = Some(Creation::new(&client, until, from));
        self.client = Some(client);
        self.client_number = next_number();
        self.invite = Some(invite);
        self.state.is_host = self.host.is_some();
        self.state.status = SharingStatus::Connecting;
        core.changed.sharing = true;
        Ok(())
    }

    fn resume(&mut self, core: &mut Core, invite: Invite) -> Result<(), SessionError> {
        if let Some(folder) = core.editor.folder_mut() {
            invite::remember(folder, &invite)?;
        }
        self.invite = Some(invite);
        self.connect(core);
        Ok(())
    }

    pub fn stop_sharing(&mut self, core: &mut Core) -> Result<(), SessionError> {
        if let Some(folder) = core.editor.folder_mut() {
            invite::retire(folder)?;
        }
        self.take_waiting(core);
        self.send_rest(core);
        self.room.leave(core);
        if !core.transport.recording {
            core.restore_own_cycle();
        }
        self.close(None);
        // Not the invitation of a server that has not taken the project yet.
        self.former = core.editor.folder().and_then(invite::last_known);
        self.previously_shared = true;
        core.changed.sharing = true;
        core.changed.jobs = true;
        Ok(())
    }

    /// Before [`close`](Self::close): also a take that the others should only get when the disk
    /// has it.
    pub fn send_rest(&mut self, core: &mut Core) {
        let changes = core.editor.take_outgoing();
        self.send(core, changes, &[]);
    }

    /// The same after Save As, when `core` has the copy already. These are of the original.
    pub fn send_last(&mut self, core: &mut Core, changes: Vec<Change>) {
        if self.is_shared() && self.creating.is_none() {
            self.send_changes(core, changes);
        }
    }

    /// The project closes, or is copied with Save As and the copy is not shared.
    /// Afterwards, this is as new.
    pub fn close(&mut self, original: Option<&mut Core>) {
        // What arrives now is not for the editor: after Save As, that has another
        // project. It comes again when this one is opened.
        // Shutdown can produce a settings file in the very last edit. Keep
        // collecting the scan and advancing uploads within the same deadline.
        let mut original = original.filter(|_| self.through_server());
        let start = Instant::now();
        while let Some(client) = connected(&self.client, &self.state)
            && (!self.unsent.is_empty()
                || (client.can_list() && self.listing_wish.is_some() && !self.lists_soon)
                || (original.is_some() && self.files.uploads() != Some(0)))
            && start.elapsed() < FAREWELL
        {
            for event in client.poll() {
                if let Event::Acknowledged { id, number } = event {
                    let id = ChangeId::from_bytes(id);
                    self.unsent.remove(&id);
                    if let Some(core) = original.as_deref_mut() {
                        // If the disk refuses it, the server says it again the next time.
                        let _ = core.editor.acknowledged(id, number);
                    }
                } else if let Event::Listed(name) = event {
                    if self.listing_wish == Some(name.is_some()) && !client.unlisting_pending() {
                        self.listing_wish = None;
                    }
                } else if matches!(event, Event::ListingFailed { .. }) {
                    self.listing_wish = None;
                } else if let Some(core) = original.as_deref_mut() {
                    self.files.handle(core, event);
                }
            }
            if let Some(core) = original.as_deref_mut() {
                self.files.collect(core);
                self.files.tick(core, Some(client), None);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        *self = Self::default();
    }

    // ---- questions ----------------------------------------------------------

    pub fn state(&self) -> &SharingState {
        &self.state
    }

    /// Files that the open song needs and the store does not have, if there is somebody
    /// who can send them.
    pub fn missing(&self, core: &Core) -> BTreeSet<FileHash> {
        match self.is_shared() {
            true => not_here(core, self.files_of_the_open_one(core)),
            false => BTreeSet::new(),
        }
    }

    /// The server has them, or gets them from whoever has sent that they exist. So they come even
    /// if the song does not need them any more.
    pub fn fetch_for_copy(&mut self, files: &Arc<BTreeSet<FileHash>>) {
        self.files.fetch_for_copy(files);
    }

    /// Whether they can still come. Not after Stop Sharing, and not on another server: the others
    /// stay behind with what they have not sent.
    pub fn fetches_for_copy(&self, files: &Arc<BTreeSet<FileHash>>) -> bool {
        self.files.fetches_for_copy(files)
    }

    /// With what the effects of others make of it.
    fn files_of_the_open_one(&self, core: &Core) -> Vec<FileHash> {
        let mut files = file_transfers::files_of(core.editor.project());
        files.extend(self.files.unheard());
        files
    }

    /// The same for all alternatives: a copy has all of them.
    pub fn missing_in_all(&self, core: &Core) -> BTreeSet<FileHash> {
        match self.is_shared() || self.previously_shared {
            true => self.missing_to_move(core, None),
            false => BTreeSet::new(),
        }
    }

    /// The same, sorted by whether they can still come. The server says when it does not have a
    /// file, but whoever is there can be sending it: all upload what they have, the small files
    /// first.
    pub fn missing_files(&self, core: &Core) -> MissingFiles {
        // An offline share can still receive files after reconnecting.
        let is_alone = self.people.nobody_else_is_online();
        let missing = self.missing_in_all(core).into_iter();
        let (nobody, coming): (_, BTreeSet<_>) =
            missing.partition(|file| !self.is_shared() || is_alone && self.files.is_absent(*file));
        let received = self
            .files
            .received()
            .filter(|(file, _)| coming.contains(file))
            .collect();
        MissingFiles {
            coming,
            nobody,
            received,
        }
    }

    /// The same for a project that goes from this Mac to a server, with those that have not
    /// come the last time that it tried. Of the other alternatives, it is what the thread has said
    /// the last time, and `None` before that: the window asks after each edit of others.
    pub fn count_missing_to_move(&self, core: &Core) -> Option<usize> {
        let mut files = self.files_of_the_open_one(core);
        if core.editor.alternatives().len() > 1 {
            files.extend(self.files.all_elsewhere()?);
        }
        let mut missing = not_here(core, files);
        missing.extend(self.files.still_wanted());
        Some(missing.len())
    }

    /// Files that the project needs to go to a server, and that are not here. Those of the other
    /// alternatives are among them: what somebody still sends would never arrive. With the
    /// invitation to this Mac, also the others that the server here has got: an undo can bring
    /// back what they are for.
    pub fn missing_to_move(&self, core: &Core, at: Option<&Invite>) -> BTreeSet<FileHash> {
        let mut files = self.files_of_the_open_one(core);
        files.extend(self.files.read_elsewhere(core));
        files.extend(
            at.iter()
                .flat_map(|it| local_server::files_of(&core.profile, &it.project)),
        );
        not_here(core, files)
    }

    /// Whether the thread has said what the other alternatives need now, if there are any.
    fn knows_elsewhere(&self, core: &Core) -> bool {
        let open = core.editor.alternative();
        self.files.knows_elsewhere(open) || core.editor.alternatives().len() == 1
    }

    /// What was chosen the last time for a project that goes to a server: that it is not in
    /// the list there.
    pub fn is_by_invitation(&self) -> bool {
        self.invitation_only
    }

    fn through_server(&self) -> bool {
        self.is_shared() && !self.state.is_host
    }

    pub fn is_shared(&self) -> bool {
        self.invite.is_some()
    }

    /// Whether what others did is probably all here. What Moss writes by itself
    /// is newer than any of it, and must not win against a person.
    pub fn is_quiet(&self) -> bool {
        match self.is_shared() || self.previously_shared {
            true => self.is_connected() && self.heard_at.is_some_and(|at| at.elapsed() >= QUIET),
            false => true,
        }
    }

    /// An alternative that begins with a part of the song has only that for ever. A line that is
    /// quiet can also stand still.
    pub fn check_arrived(&self, core: &Core) -> Result<(), SessionError> {
        match self.is_arriving && self.is_shared() && !core.editor.has_joined() {
            true => Err(SessionError::say(NOT_UP_TO_DATE)),
            false => Ok(()),
        }
    }

    /// Those who are in the alternative that is open here, without me.
    pub fn here(&self, core: &Core) -> BTreeSet<PersonId> {
        self.people.here(core.editor.alternative())
    }

    /// The others who are there now, and where.
    pub fn elsewhere(&self, core: &Core) -> BTreeMap<PersonId, ChangeId> {
        self.people.elsewhere(core.editor.alternative())
    }

    pub(super) fn hands<'a>(&'a self, core: &'a Core) -> impl Iterator<Item = (Hand, &'a str)> {
        self.people.hands(core)
    }

    pub(super) fn people(&self, core: &Core) -> Vec<PersonState> {
        let mut people = (self.people).list(core, self.is_connected(), self.room.is_following());
        for person in &mut people {
            person.has_to_take_back = self.take_backs.people.contains(&person.id);
        }
        people
    }

    /// A file that is on its way.
    pub fn progress(&self, file: FileHash, is_missed: bool) -> Option<FileState> {
        connected(&self.client, &self.state)?;
        let is_alone = self.people.online().is_empty();
        self.files.progress(file, is_missed, is_alone)
    }

    /// Sending and receiving.
    pub fn jobs(&self) -> Vec<Job> {
        match self.is_connected() {
            true => self.files.jobs(),
            false => Vec::new(),
        }
    }

    // ---- the room -----------------------------------------------------------

    /// I have pressed the button, or go to another alternative. The room plays only Main, so
    /// nobody gets in from anywhere else.
    pub fn follow(&mut self, core: &mut Core, on: bool) {
        let on = on && core.editor.alternative() == ChangeId::MAIN;
        if core.transport.recording {
            self.room.after_recording = match on {
                true => AfterRecording::ComesBack,
                false => AfterRecording::StaysOut,
            };
            if !on {
                // If somebody brings me in later, it was not this press.
                self.people.call(false);
                self.room.keep_playback_private = false;
            }
            core.changed.sharing = true;
            return;
        }
        let after = std::mem::take(&mut self.room.after_recording);
        self.room.keep_playback_private = false;
        if on != self.room.is_following() || after != AfterRecording::StaysOut {
            self.people.call(on);
            core.changed.sharing = true;
        }
        self.enter_room(core, on);
    }

    /// Somebody else has pressed it. Whoever plays or records alone is not disturbed, and whoever
    /// [comes back](Self::come_back) after a recording needs nobody for that.
    fn answer_call(&mut self, core: &mut Core, person: PersonId) {
        if self.room.after_recording != AfterRecording::StaysOut {
            return;
        }
        if core.transport.recording {
            self.room.after_recording = AfterRecording::BroughtInBy(person);
        } else if !core.transport.playing && !self.room.is_following() {
            self.enter_room(core, true);
            core.changed.brought_in = Some(person);
        }
    }

    fn enter_room(&mut self, core: &mut Core, on: bool) {
        let client = connected(&self.client, &self.state);
        let others = self.others_play(core);
        self.room.follow(core, client, &self.people, others, on);
    }

    /// Whether somebody else plays in the room. `None` until the server has said who is there and
    /// what time it is: by a wrong clock, an old command can look new.
    ///
    /// Whoever stands still here only goes where somebody is. Whoever plays must not take anybody
    /// away, wherever they are.
    fn others_play(&self, core: &Core) -> Option<bool> {
        let client = self.client.as_ref().filter(|client| client.knows_time())?;
        let is_there = |tick| core.transport.playing || self.room.leads_to(core, client, tick);
        let mut others = self.people.followers(core.editor.alternative());
        self.people.is_known().then(|| others.any(is_there))
    }

    pub fn follow_state(&self, core: &Core) -> FollowState {
        let is_following = self.room.is_following();
        let somebody_plays = self.others_play(core).is_some()
            && self.people.somebody_follows(core.editor.alternative());
        // The last command stays when everybody who played is gone.
        let others_play = somebody_plays && self.room.plays_without_me();
        FollowState {
            is_following,
            comes_back: self.room.after_recording != AfterRecording::StaysOut,
            waits: is_following && others_play,
            leader: self.room.leader(),
        }
    }

    /// I have pressed play. Returns `true` if the room takes care of it, and starts
    /// it for everybody a moment later. With `false`, only this computer plays.
    pub fn play(&mut self, core: &mut Core, from: Ticks) -> bool {
        let client = connected(&self.client, &self.state);
        self.room.play(core, client, from)
    }

    /// Play was pressed here, and the room has not answered yet.
    pub fn has_asked_to_play(&self) -> bool {
        self.room.asked().is_some()
    }

    pub fn stop(&mut self, core: &mut Core) -> bool {
        let client = connected(&self.client, &self.state);
        self.room.stop(core, client)
    }

    pub fn seek(&mut self, core: &mut Core, tick: Ticks) -> bool {
        let client = connected(&self.client, &self.state);
        self.room.seek(core, client, &self.people, tick)
    }

    /// A start can need the held tempo as soon as it is requested or when the room receives it.
    pub fn begins_with_listeners(&self, core: &Core, starts: bool) -> bool {
        self.is_connected()
            && self.room.is_following()
            && (starts || self.room.begins())
            && core.editor.is_written()
            && self.people.has_listener(core.editor.alternative())
    }

    /// Call it in each tick, when the edits that go to the others now are out of the editor.
    /// The room hears of the new tempo only together with the edit.
    pub fn look_at_time(&mut self, core: &mut Core, held: Option<ChangeId>, time_changed: bool) {
        let before = std::mem::replace(&mut self.room.waits_for, held);
        if before != held || time_changed {
            self.song_changed(core);
        }
    }

    /// The tempo or the cycle are different, so that the position in the room is
    /// computed differently from now on.
    pub fn song_changed(&mut self, core: &mut Core) {
        let client = connected(&self.client, &self.state);
        self.room.song_changed(core, client);
    }

    /// A recording begins. What the others do does not matter until it ends.
    pub fn leave_for_recording(&mut self, core: &mut Core) {
        // Still out if the last one plays on.
        let after = match self.room.is_following() {
            true => AfterRecording::ComesBack,
            false => self.room.after_recording,
        };
        let keep_playback_private = self.room.keep_playback_private;
        self.room.leave(core);
        self.room.after_recording = after;
        self.room.keep_playback_private = keep_playback_private;
    }

    pub fn recording_ended(&self, core: &mut Core) {
        if self.room.after_recording == AfterRecording::StaysOut && !self.room.is_following() {
            core.restore_own_cycle();
        }
    }

    /// Return after recording when I stop, the room plays or I can bring my playback in safely.
    /// Check again each tick because the room and the tempo edit can still be on their way.
    pub fn come_back(&mut self, core: &mut Core, now: Instant) {
        let after = self.room.after_recording;
        if after == AfterRecording::StaysOut {
            return;
        }
        let client = connected(&self.client, &self.state);
        let others_play = self.others_play(core);
        let room_plays = (client.zip(others_play)).is_some_and(|(client, others_play)| {
            self.room.plays(client, &self.people, others_play)
        });
        let can_bring_playback = !self.room.keep_playback_private
            && self.room.waits_for.is_none()
            && self.people.nobody_else_is_there(now);
        if core.transport.playing
            && (client.is_none() || others_play.is_none() || !(room_plays || can_bring_playback))
        {
            return;
        }
        self.room.after_recording = AfterRecording::StaysOut;
        self.room.keep_playback_private = false;
        match core.transport.playing {
            // With the answer from above: asked again, the clock could say something else.
            true => self
                .room
                .follow(core, client, &self.people, Some(room_plays), true),
            // Who has just pressed stop does not want to hear something else now.
            false => self.room.wait(core),
        }
        if let AfterRecording::BroughtInBy(person) = after {
            core.changed.brought_in = Some(person);
        }
    }
}

/// Applies the saved correction before the first edit if the start time still matches.
pub(crate) fn recall_clock(editor: &mut Editor, profile: &Profile) {
    let invite = editor.folder().and_then(invite::last_known);
    let correction = invite.and_then(|invite| profile.clock_correction(&invite.address));
    if let Some(correction) = correction {
        editor.set_clock_correction(correction.now());
    }
}

/// A moss:// invitation is for the server inside a copy of Moss on this Mac, unless a
/// server in the settings has its address. A server on 127.0.0.1 can be added with its key.
fn is_only_here(core: &Core, invite: &Invite) -> bool {
    matches!(invite.address, Address::Local(_)) && !core.profile.has_server(&invite.address)
}

fn is_from_here(core: &Core, invite: &Invite) -> bool {
    matches!(invite.address, Address::Local(_))
        && local_server::is_host_of(core.profile.folder(), &invite.project)
}

/// [`STILL_CROSSED`] in a closed alternative.
fn still_crossed_in(core: &Core, id: ChangeId, person: PersonId) -> String {
    let who = core.editor.name_of(person);
    if id == ChangeId::MAIN {
        return format!(
            "{who} is recording, and has made an edit in Main that does not fit together \
             with another one. Wait until they stop, and try again."
        );
    }
    let alternative = core.alternative_name(id);
    format!(
        "{who} is recording, and has made an edit in “{alternative}” that does not fit together \
         with another one. Wait until they stop, and try again."
    )
}

/// Closes the project on this Mac, if everything that the others have sent is in this copy.
fn close_here(core: &Core, invite: &Invite) -> Result<Option<Closed>, SessionError> {
    let (host, _) = LocalServer::start(&core.profile)?;
    let seen = core.editor.seen();
    // Do not disconnect anybody for nothing.
    if (host.count_changes(&invite.project)).is_some_and(|count| count != seen) {
        return Ok(None);
    }
    let closed = host.close_project(&invite.project).map_err(|error| {
        SessionError::Io(
            concat!(
                "Moss could not stop sharing the project on this ",
                crate::computer!()
            ),
            error,
        )
    })?;
    // Something can have come in between.
    Ok((closed.changes() == seen).then_some(closed))
}

/// Undo in one alternative takes a step back only there.
fn too_large(core: &Core, change: &Change) -> String {
    let label = change.step_label();
    let mut have_it = core.editor.alternatives_with(change);
    have_it.retain(|it| !it.is_gone);
    if have_it.iter().all(|it| it.id == core.editor.alternative()) {
        return format!(
            "“{label}” is too large to be shared, so the others do not get it. Undo it, and do it \
             again in several smaller steps."
        );
    }
    // Main last, so that the language files need no other list than that of names.
    have_it.sort_by_key(|it| it.id == ChangeId::MAIN);
    let names = have_it.into_iter().map(|it| match it.id {
        ChangeId::MAIN => "Main".to_owned(),
        _ => format!("“{}”", it.name),
    });
    let items = names.collect::<Vec<_>>().join(", ");
    format!(
        "“{label}” is too large to be shared, so the others do not get it. Undo it in each \
         alternative that has it ({items}), and do it again in several smaller steps."
    )
}

fn not_here(core: &Core, files: Vec<FileHash>) -> BTreeSet<FileHash> {
    let here: BTreeSet<_> = core.store.list().unwrap_or_default().into_iter().collect();
    let missing = files.into_iter();
    missing
        .filter(|file| !here.contains(&media_hash(*file)))
        .collect()
}

/// With This Mac chosen, or no server yet, it stays here.
fn goes_to_server(core: &Core, invite: &Invite) -> bool {
    core.profile.chosen_server().is_some() && is_from_here(core, invite)
}

fn listing_name(core: &Core) -> String {
    let name = core
        .editor
        .folder()
        .and_then(|f| f.path().file_name())
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    let name = name.strip_suffix(".moss").unwrap_or(&name);
    let clean: String = name.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim();
    let clean = clean[..clean.floor_char_boundary(moss_sharing::MAX_NAME)].trim_end();
    if clean.is_empty() {
        "Untitled".into()
    } else {
        clean.into()
    }
}

fn next_number() -> u64 {
    static NUMBERS: AtomicU64 = AtomicU64::new(1);
    NUMBERS.fetch_add(1, Ordering::Relaxed)
}

/// The client, if what it is told now arrives now. Commands for the room that it
/// keeps until later would do harm.
fn connected<'a>(client: &'a Option<Client>, state: &SharingState) -> Option<&'a Client> {
    (client.as_ref()).filter(|_| state.status == SharingStatus::Connected)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[test]
fn the_initial_snapshot_keeps_the_publication_checked_until_confirmed() {
    let mut rig = crate::support::Rig::new("Anna");
    let server =
        moss_sharing::Server::start_with_key(rig.folder().join("relay"), 0, Some([7; 32])).unwrap();
    rig.profile
        .add_server(
            moss_sharing::ServerLink {
                address: server.address().into(),
                key: [7; 32],
            }
            .into(),
        )
        .unwrap();
    let session: &mut crate::Session = &mut rig;
    session.begin_share().unwrap();
    let sharing = &mut session.sharing;
    // Deliver one event at a time, as if the server paused after the snapshot.
    let client = sharing.client.as_ref().unwrap();
    let creation = sharing.creating.as_mut().unwrap();
    let start = Instant::now();
    while creation.poll(client).unwrap().is_empty() {
        assert!(start.elapsed() < crate::support::LIMIT, "no snapshot");
        std::thread::sleep(Duration::from_millis(1));
    }
    sharing.handle(&mut session.core, Event::Connected);
    assert_eq!(sharing.state.listed, None);
    sharing.handle(&mut session.core, Event::Listed(None));
    assert_eq!(sharing.state.listed, Some(true));
    sharing.handle(&mut session.core, Event::Listed(Some("Song".into())));
    assert_eq!(sharing.state.listed, Some(true));
    assert_eq!(sharing.listing_wish, None);
    sharing.handle(&mut session.core, Event::Listed(None));
    assert_eq!(sharing.state.listed, Some(false));
}
