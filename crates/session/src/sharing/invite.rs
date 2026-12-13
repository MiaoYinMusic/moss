//! Invitations: reading one, asking its server whether it is right, and keeping it
//! with the project.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use moss_model::{Editor, FolderError, ProjectFolder};
use moss_sync::{Client, ClientConfig, Event, Invite};

use crate::{SessionError, Setup};

const NOT_SAVED: &str = "The invitation could not be saved with the project";

/// Where a project that is not shared any more keeps its invitation. The numbers
/// in its history are those of that server, so it can only go back there.
const FORMER: &str = "former-invitation";

/// The server runs on this Mac and only has to look at its disk.
const PATIENCE: Duration = Duration::from_secs(3);

/// What people paste. It comes out of a message, so with spaces or a line break.
pub(super) fn read(text: &str) -> Result<Invite, SessionError> {
    let invite: Invite = text.trim().parse().map_err(|_| {
        SessionError::say(
            "This invitation is not complete. Copy all of it, from moss:// to the end, and \
             paste it again.",
        )
    })?;
    // The protocol is not encrypted yet, and the invitation contains the secret.
    if !invite.address.ip().is_loopback() {
        return Err(SessionError::say(
            "This invitation is from another computer. For now, Moss can only share with a \
             second copy of Moss on the same Mac.",
        ));
    }
    Ok(invite)
}

/// Waits until the server has said whether it knows the project and the secret is
/// right. Nobody sees this visit, and the server does not make a project of it.
fn check(invite: &Invite) -> Result<(), SessionError> {
    let client = Client::connect(ClientConfig {
        address: invite.address,
        project: invite.project,
        secret: invite.secret,
        person: [0; 16],
        name: String::new(),
        colour: 0,
        // More than any project has. So the server refuses in any case, and only
        // the reason is different.
        seen: u64::MAX,
    });
    let start = Instant::now();
    while start.elapsed() < PATIENCE {
        for event in client.poll() {
            match event {
                Event::Refused { reason } if reason.starts_with("The server is missing") => {
                    return Ok(());
                }
                Event::Refused { reason } => return Err(SessionError::Say(refusal(&reason))),
                Event::Disconnected { .. } => return Err(nobody_there(invite)),
                _ => {}
            }
        }
        thread::sleep(Duration::from_millis(1));
    }
    Err(nobody_there(invite))
}

/// What the user can do when the server says no.
pub(super) fn refusal(reason: &str) -> String {
    match reason {
        _ if reason.starts_with("Cannot join") => "This invitation is not valid, or not any \
            more. Ask for a new one."
            .into(),
        _ if reason.starts_with("The server is missing") => "The server has lost a part of this \
            project, but this copy is complete. Choose Save As, and share the new copy with \
            everybody."
            .into(),
        _ => reason.to_owned(),
    }
}

fn nobody_there(invite: &Invite) -> SessionError {
    SessionError::Say(format!(
        "The copy of Moss that shares this project does not answer at {}. Open the project \
         there, and then join again.",
        invite.address
    ))
}

/// See [`super::Sharing::prepare_join`].
pub(super) fn prepare_join(text: &str, path: &Path, setup: &Setup) -> Result<(), SessionError> {
    let invite = read(text)?;
    check(&invite)?;
    let me = setup.profile.me().clone();
    let mut editor = match Editor::create(path, me.clone()) {
        // Somebody who was here before, with a new invitation: the port is another
        // one. What they have done since is in this copy only.
        Err(FolderError::AlreadyExists(taken)) => {
            let (editor, _) = Editor::open(path, me).map_err(|error| match error {
                FolderError::InUse(_) => error,
                _ => FolderError::AlreadyExists(taken.clone()),
            })?;
            let known = editor.folder().and_then(last_known);
            if known.map(|known| known.project) != Some(invite.project) {
                return Err(FolderError::AlreadyExists(taken).into());
            }
            editor
        }
        made => made?,
    };
    match editor.folder_mut() {
        Some(folder) => remember(folder, &invite),
        None => Ok(()),
    }
}

/// With this, the project is shared the next time that it is opened.
pub(super) fn remember(folder: &mut ProjectFolder, invite: &Invite) -> Result<(), SessionError> {
    let text = invite.to_string();
    let saved = folder.update_local(|local| local.invite = Some(text));
    saved.map_err(|error| SessionError::Io(NOT_SAVED, error))
}

/// The project is not shared any more, but it can be again: see [`last_known`].
pub(super) fn retire(folder: &mut ProjectFolder) -> Result<(), SessionError> {
    let Some(text) = folder.local().invite.clone() else {
        return Ok(());
    };
    fs::write(former(folder), text)
        .and_then(|()| folder.update_local(|local| local.invite = None))
        .map_err(|error| SessionError::Io(NOT_SAVED, error))
}

/// The invitation with which this project is shared, or was the last time.
pub(super) fn last_known(folder: &ProjectFolder) -> Option<Invite> {
    let former = || fs::read_to_string(former(folder)).ok();
    let text = folder.local().invite.clone().or_else(former)?;
    read(&text).ok()
}

fn former(folder: &ProjectFolder) -> PathBuf {
    folder.path().join(FORMER)
}
