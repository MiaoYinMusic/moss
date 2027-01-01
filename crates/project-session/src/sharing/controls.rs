//! What the window can ask about sharing.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Instant;

use moss_project_model::{ChangeId, Editor, FileHash, PersonId, ProjectFolder, TrackId};
use moss_sharing::Address;

use crate::playback_plan::Material;
use crate::recording;
use crate::{FileState, Session, SessionError, Setup};

use super::{Hand, RECORDING, file_transfers, invite, local_server, upload_receipts};

/// The connection, for the Share dialog.
#[derive(Clone, Default, PartialEq)]
pub struct SharingState {
    pub status: SharingStatus,
    /// How the server is reached now. None while offline or on this Mac.
    pub route: Option<moss_sharing::Route>,
    /// The checkbox, including any unconfirmed change. None hides it.
    pub listed: Option<bool>,
    pub listing_error: Option<String>,
    /// What the others paste into Join. `None` while the project is not shared.
    pub invite: Option<String>,
    /// The server runs in this copy of Moss. While it is closed, the others work
    /// on their own.
    pub is_host: bool,
    /// Changes that the server does not have yet.
    pub unsent: usize,
    /// Files still to check with the server or upload, including active transfers.
    /// None while the media folder is unchecked and no count is available.
    pub uploads: Option<usize>,
    /// Failed or skipped files and scan errors for the Share dialog.
    pub upload_errors: Vec<String>,
    /// Needed downloads waiting to retry after an error.
    pub downloads_to_retry: bool,
    /// The project leaves this Mac for the server in the settings.
    pub moving: bool,
    /// Why the project is still shared on this Mac, after Share Through Server.
    pub not_moved: Option<String>,
}

/// What a shared project with all its alternatives needs, and is not on this computer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MissingFiles {
    /// These can still come.
    pub coming: BTreeSet<FileHash>,
    /// The server does not have these, and nobody else is there who could send them.
    pub nobody: BTreeSet<FileHash>,
    /// Bytes received so far for each file on its way.
    pub received: BTreeMap<FileHash, u64>,
}

/// Where Share takes a project. [`Session::is_shared_from_here`] says whether others may
/// have an invitation for this Mac already.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ShareTarget {
    /// No server has been added. Then only copies of Moss on this Mac can join.
    #[default]
    NoServer,
    /// The last choice in the settings could not be saved, so Moss does not share anything.
    Unsaved,
    /// There are servers, but this Mac is chosen.
    ThisMac,
    Server {
        address: String,
        /// With its key, a project can be in the list of the server.
        has_list: bool,
    },
    /// It was shared through this server before. It goes back there, with the same
    /// invitation.
    Again { address: String },
    /// Another copy of Moss on this Mac shares it. It goes back there.
    AgainHere,
}

impl std::fmt::Debug for SharingState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharingState")
            .field("status", &self.status)
            .field("route", &self.route)
            .field("listed", &self.listed)
            .field("listing_error", &self.listing_error)
            .field("is_host", &self.is_host)
            .field("unsent", &self.unsent)
            .field("uploads", &self.uploads)
            .field("upload_errors", &self.upload_errors)
            .field("downloads_to_retry", &self.downloads_to_retry)
            .field("moving", &self.moving)
            .field("not_moved", &self.not_moved)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum SharingStatus {
    #[default]
    NotShared,
    Connecting,
    Connected,
    /// Tries again by itself. Everybody can go on working.
    Offline(String),
    /// It will not work like this. Says why and what to do.
    Refused(String),
}

/// Somebody who works on this project.
#[derive(Clone, Debug, PartialEq)]
pub struct PersonState {
    pub id: PersonId,
    pub name: String,
    /// 0xRRGGBB
    pub colour: Option<u32>,
    pub is_me: bool,
    pub is_online: bool,
    /// One of their steps does not fit together with one of somebody else, and only their Moss
    /// can take it back. That has to wait until they are there and do not record.
    pub has_to_take_back: bool,
    /// The rest is only known of people who are online.
    ///
    /// Where they are, and where all of this happens. A new alternative can arrive here a moment
    /// after its people. Tracks have the same ids in all of them.
    pub alternative: Option<ChangeId>,
    /// Their Moss cannot go to another one.
    pub knows_only_main: bool,
    pub selected_track: Option<TrackId>,
    /// The track they are recording on. The instrument, if there is one.
    pub recording: Option<TrackId>,
    /// An audio track that they are recording at the same time.
    pub also_recording: Option<TrackId>,
    pub is_playing: bool,
    /// Plays together with the others who do.
    pub is_following: bool,
    /// In ticks, some times a second.
    pub playhead: Option<f64>,
    /// The numbers of a device that they hold.
    pub hand: Option<Hand>,
}

/// Listening together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FollowState {
    /// This computer plays what the room plays.
    pub is_following: bool,
    /// A recording is for oneself, and so is what plays on after it if that would start the
    /// others. This computer goes back into the room afterwards.
    pub comes_back: bool,
    /// The others play already. This computer begins with the next command, for example
    /// after a recording.
    pub waits: bool,
    /// Who has started or stopped it last.
    pub leader: Option<PersonId>,
}

/// Identity of a recent copy. Leaving a project keeps the history on disk.
#[derive(Clone)]
pub struct SharedCopy {
    pub server: String,
    pub project: moss_sharing::Id,
    /// Who works in it. Two profiles on one Mac can each have a copy.
    pub person: PersonId,
    pub left: bool,
}

impl SharedCopy {
    /// Recheck the chooser's entry before opening can repair or write the folder.
    pub fn check(
        path: &Path,
        invite: &moss_sharing::Invite,
        left: bool,
    ) -> Result<(), SessionError> {
        if Session::shared_project(path).is_some_and(|copy| {
            copy.project == invite.project
                && copy.left == left
                && copy
                    .server
                    .eq_ignore_ascii_case(&invite.address.to_string())
        }) && path.join("changes.log").is_file()
        {
            return Ok(());
        }
        Err(SessionError::say(
            "This folder now holds another project. Choose a session again from the refreshed list.",
        ))
    }
}

/// What a closed copy of a shared project says about the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Others {
    /// Whether they can get what is in this copy.
    pub sent: Sent,
    /// Nobody else has ever worked on the project, as far as this copy knows.
    pub is_alone: bool,
    /// They connect through this Mac.
    pub is_host: bool,
    /// They connect through a server that keeps a copy, and not to somebody's Moss.
    pub on_server: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    All,
    /// The server has not confirmed some changes or files.
    NotAll,
    /// Nothing on the disk says it.
    Unknown,
}

/// Only an explicit, checked Join can grant permission without prompting.
pub struct PreparedJoin {
    pub(super) editor: Editor,
    pub(super) created: bool,
}

impl PreparedJoin {
    pub(super) fn remember(self, invitation: &moss_sharing::Invite) -> Result<Self, SessionError> {
        let created = self.created;
        let editor = self.finish(|mut editor| {
            if let Some(folder) = editor.folder_mut() {
                invite::remember(folder, invitation)?;
            }
            Ok(editor)
        })?;
        Ok(Self { editor, created })
    }

    fn finish<T>(
        self,
        finish: impl FnOnce(Editor) -> Result<T, SessionError>,
    ) -> Result<T, SessionError> {
        if self.created {
            self.editor.finish_creation(finish)
        } else {
            finish(self.editor)
        }
    }
}

impl Session {
    /// The saved server awaiting a decision. The project stays offline until then.
    pub fn pending_connection(&self) -> Option<String> {
        self.sharing
            .pending
            .as_ref()
            .map(|invite| invite.address.to_string())
    }

    /// Remember the answer for this project and server in this profile.
    pub fn answer_connection(&mut self, allow: bool) -> Result<(), SessionError> {
        let Some(invite) = self.sharing.pending.take() else {
            return Ok(());
        };
        self.core.profile.remember_connection(&invite, allow)?;
        if allow {
            self.sharing.resume(&mut self.core, invite)?;
        }
        Ok(())
    }

    /// Shares on this Mac or waits for the configured server to accept the project. The invitation
    /// is in [`Session::sharing`] when this returns; files follow.
    ///
    /// A project that was shared before goes on with the same people and the same
    /// invitation. Save As makes one that can be shared with others. One that was shared
    /// on this Mac goes to the chosen server, if there is one: see
    /// [`Session::move_to_server`].
    pub fn share(&mut self) -> Result<(), SessionError> {
        self.sharing.share(&mut self.core)
    }

    /// As in [`Session::share`], but finish a new share in subsequent
    /// ticks. The invitation appears only after the server accepts the project.
    /// When connected, retry failed transfers without reconnecting.
    pub fn begin_share(&mut self) -> Result<(), SessionError> {
        self.sharing.begin_share(&mut self.core)
    }

    /// Takes a project that is shared on this Mac to the chosen server. Like
    /// [`Session::begin_share`], this goes on in the next ticks.
    ///
    /// The folder and the history stay, but the invitation is a new one. Those who joined
    /// on this Mac need it, too, and what they have not sent yet stays in their copies.
    /// If the server does not take the project, it is shared as before, and
    /// [`SharingState::not_moved`] says why.
    ///
    /// It takes along all files that the others have sent, also those that only its history
    /// needs. `without` is how many of them may be missing, for somebody who has seen
    /// [`Session::files_missing_to_move`] and does not want to wait.
    pub fn move_to_server(&mut self, listed: bool, without: usize) -> Result<(), SessionError> {
        (self.sharing).move_to_server(&mut self.core, listed, without)?;
        if self.has_pending_recording() {
            self.sharing.stay(&mut self.core, RECORDING.into());
        }
        Ok(())
    }

    /// Under which number the project is shared, also if the server has not accepted it yet.
    pub fn shared_as(&self) -> Option<moss_sharing::Id> {
        self.sharing.shared_as()
    }

    /// Whether the project is shared from this Mac, or was the last time. Then
    /// [`Session::begin_share`] takes it to the chosen server, with a new invitation.
    pub fn is_shared_from_here(&self) -> bool {
        self.sharing.is_from_here(&self.core)
    }

    /// What [`Session::move_to_server`] would have to wait for now. What only the history
    /// needs is among it when it has not come in time once. `None` until somebody has looked into
    /// the other alternatives. What is new there counts two seconds later.
    pub fn files_missing_to_move(&self) -> Option<usize> {
        self.sharing.count_missing_to_move(&self.core)
    }

    /// Whether the last choice was to keep the project out of the list of its server.
    pub fn is_by_invitation(&self) -> bool {
        self.sharing.is_by_invitation()
    }

    pub fn share_target(&self) -> ShareTarget {
        match self.sharing.belongs_to(&self.core) {
            Some(moss_sharing::Address::Local(_)) => return ShareTarget::AgainHere,
            Some(address) => {
                let address = address.to_string();
                return ShareTarget::Again { address };
            }
            None => {}
        }
        let profile = &self.core.profile;
        if profile.server_unsaved() {
            return ShareTarget::Unsaved;
        }
        match profile.chosen_server() {
            Some(server) => ShareTarget::Server {
                address: server.address().to_string(),
                has_list: server.link().is_some(),
            },
            None if profile.servers().is_empty() => ShareTarget::NoServer,
            None => ShareTarget::ThisMac,
        }
    }

    /// The reason in [`SharingState::not_moved`] has been read.
    pub fn forget_not_moved(&mut self) {
        self.core.changed.sharing |= self.sharing.state.not_moved.take().is_some();
    }

    /// Choose before sharing, or change the listing for everybody.
    /// A new share can publish only on its creation connection. Repeating
    /// that choice could override someone else's removal. Moss retries
    /// removal on reconnect until the server confirms it.
    pub fn set_listed(&mut self, listed: bool) -> Result<(), SessionError> {
        self.sharing.set_listed(&mut self.core, listed)
    }

    /// Identify a recent copy without locking it or replaying its history.
    pub fn shared_project(path: &Path) -> Option<SharedCopy> {
        invite::shared_project(path)
    }

    /// This only reads the disk, without opening the copy or asking its server. `None` if it
    /// was never shared.
    pub fn others(path: &Path, profile: &Path) -> Option<Others> {
        let changes = ProjectFolder::is_confirmed(path);
        let invite = invite::of_folder(path).map(|(_, invite)| invite);
        if invite.is_none() && !matches!(changes, Ok(Some(_))) {
            return None;
        }
        let changes = changes.ok().map(|it| it == Some(true));
        let files = file_transfers::all_in(&path.join("files")).ok();
        let files = files.zip(invite.as_ref());
        let files = files.and_then(|(it, invite)| upload_receipts::has_all(profile, invite, &it));
        let recordings = recording::is_left_in(path).map(|it| !it);
        let on_server =
            (invite.as_ref()).is_some_and(|it| matches!(it.address, Address::Tls { .. }));
        // The server on this Mac does not write down who has fetched what.
        let is_host = invite.is_some_and(|it| {
            matches!(it.address, Address::Local(_))
                && local_server::is_host_of(profile, &it.project)
        });
        let others = (!is_host).then_some(true);
        let glance = ProjectFolder::glance_at_main(path);
        let all = [changes, files, recordings, others];
        let sent = match () {
            () if all.contains(&Some(false)) => Sent::NotAll,
            () if all.contains(&None) => Sent::Unknown,
            () => Sent::All,
        };
        let is_alone = glance.is_ok_and(|it| {
            let me = it.local.map(|local| local.person);
            !it.is_damaged && it.project.people().all(|person| Some(person.id) == me)
        });
        Some(Others {
            sent,
            is_alone,
            is_host,
            on_server,
        })
    }

    /// Ends the connection. Everybody keeps a copy of the project.
    pub fn stop_sharing(&mut self) -> Result<(), SessionError> {
        // Nobody is heard any more while the last edits go out.
        self.call.close(&mut self.core, &mut self.recording);
        self.finish_copies();
        self.sharing.stop_sharing(&mut self.core)
    }

    /// Makes a copy of a shared project at `path` and opens it. It is empty at
    /// first, and fills up in the next ticks.
    ///
    /// With a new invitation to the same project, `path` can also be the copy that
    /// is there already and not open. A wrong invitation leaves nothing behind.
    /// Waits up to 3 seconds locally or 10 seconds for a remote server.
    pub fn join(invite: &str, path: &Path, setup: Setup) -> Result<Self, SessionError> {
        let editor = Self::prepare_join(
            invite,
            path,
            setup.profile.me().clone(),
            setup.profile.tls_options(),
        )?;
        Self::finish_join(editor, setup)
    }

    /// Run the network and disk work of [`Session::join`] on a worker, then
    /// pass the result to [`Session::finish_join`] on the UI thread.
    pub fn prepare_join(
        text: &str,
        path: &Path,
        me: moss_project_model::Person,
        tls: moss_sharing::TlsOptions,
    ) -> Result<PreparedJoin, SessionError> {
        invite::prepare_join(&invite::read(text)?, path, me, tls, false)
    }

    /// Rejoin a copy selected from the session list. Run on a worker.
    pub fn prepare_rejoin(
        invite: &moss_sharing::Invite,
        path: &Path,
        me: moss_project_model::Person,
        tls: moss_sharing::TlsOptions,
    ) -> Result<PreparedJoin, SessionError> {
        invite::prepare_join(invite, path, me, tls, true)
    }

    pub fn finish_join(join: PreparedJoin, setup: Setup) -> Result<Self, SessionError> {
        join.finish(|editor| {
            if let Some(text) = editor.folder().and_then(|f| f.local().invite.as_deref()) {
                setup
                    .profile
                    .remember_connection(&invite::read(text)?, true)?;
            }
            Self::with_editor(editor, setup)
        })
    }

    /// Another process hosts this share, including a server on loopback.
    /// Includes a new server share still waiting for its invitation.
    pub fn sharing_through_server(&self) -> bool {
        self.sharing.through_server()
    }

    /// Capture deferred plug-in edits before Close, Quit or Save As. Returns
    /// the reason to ask before disconnecting from the sharing server.
    pub fn prepare_to_disconnect(&mut self) -> Option<String> {
        let removing = self.sharing.listing_wish == Some(false);
        let warning = "This project is still in the server's session list.";
        if !self.sharing_through_server() {
            return removing.then(|| warning.to_owned());
        }
        self.sharing.pending_settings |= self.finish_open_plugin_settings(false);
        let sharing = self.sharing();
        let mut pending = Vec::new();
        if removing {
            pending.push(warning.to_owned());
        }
        if sharing.invite.is_none() {
            pending.push("Moss is still starting the share.".to_owned());
        }
        if self.sharing.pending_settings {
            pending.push(
                "The latest plug-in settings files and their edits may not reach the server."
                    .to_owned(),
            );
        }
        if self.has_pending_recording() {
            pending.push("The current recording hasn’t reached the server.".to_owned());
        }
        if self
            .jobs()
            .iter()
            .any(|job| job.kind == crate::JobKind::Importing)
        {
            pending.push("Files being imported haven’t reached the server.".to_owned());
        }
        // An edit can precede the next tick that sends it.
        if !self.sharing.pending_settings
            && (sharing.unsent > 0 || self.editor().unsent().next().is_some())
        {
            pending.push("Some changes haven’t reached the server.".to_owned());
        }
        match sharing.uploads {
            Some(0) => {}
            Some(1) => pending.push("Moss still needs to check or upload 1 file.".to_owned()),
            Some(count) => pending.push(format!(
                "Moss still needs to check or upload {count} files."
            )),
            None if pending.is_empty() => {
                // Even a text edit schedules a rescan. An empty folder has
                // nothing to upload while the worker catches up.
                let empty = self.editor().folder().is_some_and(|folder| {
                    std::fs::read_dir(folder.files()).is_ok_and(|mut files| files.next().is_none())
                });
                if !empty {
                    pending.push("Moss hasn’t finished checking files for upload.".to_owned());
                }
            }
            None => {}
        }
        (!pending.is_empty()).then(|| pending.join(" "))
    }

    pub fn sharing(&self) -> &SharingState {
        self.sharing.state()
    }

    /// Fetches this file that the song does not need, behind those that it needs, in place
    /// of the last one asked for. If nobody can send it now, it comes when somebody can.
    pub fn fetch_file(&mut self, file: Option<FileHash>) {
        self.request_file(file, false);
    }

    /// The one that an edit waits for comes whatever the list asks for.
    pub(crate) fn request_file(&mut self, file: Option<FileHash>, for_edit: bool) {
        let file = file.filter(|&file| self.sharing.is_shared() && !self.sounds.is_here(file));
        self.sharing.files.request(&mut self.core, file, for_edit);
    }

    /// Whether it can be asked for. That its author still has it is a guess.
    pub fn is_with_others(&self, file: FileHash) -> bool {
        self.sharing.is_shared()
            && self.file_state(file) == FileState::Missing
            && !self.sharing.files.is_absent(file)
    }

    /// Bytes received so far for each active download, including files fetched for copies.
    pub fn received_files(&self) -> impl Iterator<Item = (FileHash, u64)> + '_ {
        self.sharing.files.received()
    }

    /// Everybody who has ever worked on the project, me first, then those who are
    /// online.
    pub fn people(&self) -> Vec<PersonState> {
        self.sharing.people(&self.core)
    }

    /// Shows the others that the person here holds these numbers of a device, or has just turned
    /// them. Say it again and again while a hand is on them: it ends half a second after the last
    /// time, so nothing that closes, goes away or breaks can leave a hand behind. Nothing of it
    /// is in the song.
    pub fn show_hand(&mut self, hand: Hand) {
        self.sharing.show_hand(&self.core, hand);
    }

    /// For tests, also of other crates: from now on it is this time for the hand of this person,
    /// until the test says another one. So a slow computer lets no hand end too early.
    #[doc(hidden)]
    pub fn set_time_of_hands(&mut self, time: Instant) {
        self.sharing.set_time_of_hands(time);
    }

    /// The hands of the others in the open alternative, each with the name to show. If two hold
    /// the same number, the first one counts, which is the same for everybody.
    pub fn hands(&self) -> impl Iterator<Item = (Hand, &str)> {
        self.sharing.hands(&self.core)
    }

    /// Online collaborators and the distinct names of devices they play differently in Main.
    pub fn playback_differences(&self) -> Option<(Vec<PersonId>, Vec<&str>)> {
        if !self.sharing.is_connected() || self.editor().alternative() != ChangeId::MAIN {
            return None;
        }
        let people = &self.sharing.people;
        // Releases through 0.2.14 end their status before `elsewhere` and play the old algorithms.
        let older: Vec<_> = people
            .online()
            .into_iter()
            .filter(|&id| people.knows_only_main(id))
            .collect();
        if older.is_empty() {
            return None;
        }
        let names: BTreeSet<_> = self.project().devices_with_new_sound().collect();
        (!names.is_empty()).then(|| (older, names.into_iter().collect()))
    }

    /// Plays what the others play, and lets them hear what I play. Whoever presses
    /// play leads.
    ///
    /// Switching it on brings the others in, except for those who play or record
    /// something alone at the moment. Each of them can leave again. A recording is
    /// for oneself, and after it, this goes on. Switching it on meanwhile brings
    /// nobody in.
    pub fn follow(&mut self, on: bool) {
        self.end_audition();
        self.sharing.follow(&mut self.core, on);
    }

    pub fn follow_state(&self) -> FollowState {
        self.sharing.follow_state(&self.core)
    }
}

#[cfg(test)]
#[test]
fn loopback_uploads_warn_before_closing_even_without_a_saved_server() {
    use crate::support::Rig;
    let mut owner = Rig::new("Anna");
    let server =
        moss_sharing::Server::start_with_key(owner.folder().join("relay"), 0, Some([7; 32]))
            .unwrap();
    owner
        .profile
        .add_server(
            moss_sharing::ServerLink {
                address: server.address().into(),
                key: [7; 32],
            }
            .into(),
        )
        .unwrap();
    owner.begin_share().unwrap();
    assert!(owner.sharing_through_server());
    owner.until("invitation", |s| s.sharing().invite.is_some());
    let mut guest = Rig::without_project("Ben");
    guest.join(owner.sharing().invite.as_deref().unwrap());
    guest.until("caught up", |s| {
        s.sharing().unsent == 0 && s.sharing().uploads == Some(0)
    });
    guest.core.store.put_bytes(b"recording", "wav").unwrap();
    guest.sharing.files.look_again();
    guest.until("only audio left", |s| {
        s.sharing().uploads == Some(1) && s.sharing().unsent == 0
    });
    assert!(
        guest
            .prepare_to_disconnect()
            .unwrap()
            .contains("upload 1 file")
    );
    guest.until("audio sent", |s| s.sharing().uploads == Some(0));
    assert!(guest.prepare_to_disconnect().is_none());
}
