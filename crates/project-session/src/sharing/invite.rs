//! Invitations: reading one, asking its server whether it is right, and keeping it
//! with the project.

use moss_project_model::project_file;
use std::path::{Path, PathBuf};

use moss_project_model::{Editor, FolderError, Person, ProjectFolder};
use moss_sharing::{Address, Invite, TlsOptions};

use crate::SessionError;

const NOT_SAVED: &str = "The invitation could not be saved with the project";

/// Where a project that is not shared any more keeps its invitation. The numbers
/// in its history are those of that server, so it can only go back there.
const FORMER: &str = "former-invitation";

pub(super) fn read(text: &str) -> Result<Invite, SessionError> {
    text.trim().parse().map_err(SessionError::say)
}

/// What the user can do when the server says no.
pub(super) fn refusal(reason: &str) -> String {
    match reason {
        _ if reason.starts_with("Cannot join") => "This invitation is not valid, or not any \
            more. Ask for a new one."
            .into(),
        _ if reason.starts_with("The server is missing") => "The server is missing part of this \
            project's history. Stop using the old invitation. Compare everyone's copies for \
            missing edits and recordings that haven't arrived. In a verified copy, choose \
            File → Save As… and share the new project. Send a new invitation."
            .into(),
        _ => reason.to_owned(),
    }
}

pub(super) fn prepare_join(
    invite: &Invite,
    path: &Path,
    me: Person,
    tls: TlsOptions,
    rejoin: bool,
) -> Result<Editor, SessionError> {
    if rejoin {
        super::SharedCopy::check(path, invite, true)?;
    }
    crate::session::check_media_folder(&path.join("files"))?;
    invite.check(&tls).map_err(|error| {
        if matches!(invite.address, Address::Local(_)) && error.kind() != std::io::ErrorKind::InvalidData {
            return SessionError::say(format!(
                "The copy of Moss that shares this project does not answer at {}. Open the project there, and then join again.",
                invite.address
            ));
        }
        SessionError::say(refusal(&error.to_string()))
    })?;
    // The folder may have changed while the server answered.
    let mut editor = if rejoin {
        super::SharedCopy::check(path, invite, true)?;
        open_copy(path, me, invite, false)?
    } else {
        match Editor::create(path, me.clone()) {
            Err(FolderError::AlreadyExists(_)) => open_copy(path, me, invite, true)?,
            made => made?,
        }
    };
    if let Some(folder) = editor.folder_mut() {
        remember(folder, invite)?;
    }
    Ok(editor)
}

fn open_copy(
    path: &Path,
    me: Person,
    invite: &Invite,
    allow_port_change: bool,
) -> Result<Editor, SessionError> {
    let (editor, _) = Editor::open(path, me).map_err(|error| match error {
        FolderError::InUse(_) => error,
        _ => FolderError::AlreadyExists(path.to_owned()),
    })?;
    // Check the locked copy too. Only a pasted invitation can change the
    // local port. A different relay would number the same history again.
    let known = editor.folder().and_then(last_known);
    if !known.is_some_and(|known| {
        known.project == invite.project
            && (known
                .address
                .to_string()
                .eq_ignore_ascii_case(&invite.address.to_string())
                || (allow_port_change
                    && matches!(
                        (&known.address, &invite.address),
                        (Address::Local(_), Address::Local(_))
                    )))
    }) {
        return Err(FolderError::AlreadyExists(path.to_owned()).into());
    }
    if editor.has_own_alternatives() {
        return Err(SessionError::say(
            "Your copy of this song has alternatives, and Moss cannot share those yet. Move it \
             to another folder and join again, to get a new copy. What the others do not have yet \
             stays in the old one.",
        ));
    }
    // If Main is not open, the session says what to do. An import or a recording can wait here
    // that belongs to the open one.
    Ok(editor)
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
    project_file::write(&former(folder), text)
        .and_then(|()| folder.update_local(|local| local.invite = None))
        .map_err(|error| SessionError::Io(NOT_SAVED, error))
}

/// Before the project gets the invitation of another server: if Moss stops in between, the
/// next start finds the place that it has left.
pub(super) fn keep_former(folder: &ProjectFolder, invite: &Invite) -> Result<(), SessionError> {
    project_file::write(&former(folder), invite.to_string())
        .map_err(|error| SessionError::Io(NOT_SAVED, error))
}

/// After this, not even a power failure brings back the invitation from before. Without it, and
/// on Windows, that can happen after the server there has been told, perhaps on another disk.
pub(super) fn flush(folder: &ProjectFolder) -> std::io::Result<()> {
    for path in [former(folder), folder.path().join("local")] {
        project_file::sync(&path)?;
    }
    project_file::sync_folder(folder.path())
}

/// The server that the project has left for the one where it is now, if that has not been
/// told yet.
pub(super) fn left_behind(folder: &ProjectFolder) -> Option<Invite> {
    let now = read(folder.local().invite.as_deref()?).ok()?;
    let text = String::from_utf8(project_file::read(&former(folder)).ok()?).ok()?;
    read(&text).ok().filter(|old| old.project != now.project)
}

/// That server has been told.
pub(super) fn forget_former(folder: &ProjectFolder) {
    // If this fails, it is told again at the next start.
    let _ = std::fs::remove_file(former(folder));
}

/// The invitation with which this project is shared, or was the last time.
pub(super) fn last_known(folder: &ProjectFolder) -> Option<Invite> {
    let former = || String::from_utf8(project_file::read(&former(folder)).ok()?).ok();
    let text = folder.local().invite.clone().or_else(former)?;
    read(&text).ok()
}

fn former(folder: &ProjectFolder) -> PathBuf {
    folder.path().join(FORMER)
}

/// The same header and Local record as ProjectFolder. Ignore unknown formats
/// and never put the invitation secret into the recent projects list.
pub(super) fn shared_project(path: &Path) -> Option<super::SharedCopy> {
    let (local, invite) = of_folder(path)?;
    Some(super::SharedCopy {
        server: invite.address.to_string().to_ascii_lowercase(),
        project: invite.project,
        person: local.person,
        left: local.invite.is_none(),
    })
}

/// As [`last_known`], for a project that is not open.
pub(super) fn of_folder(path: &Path) -> Option<(moss_project_model::Local, Invite)> {
    use std::io::Read;
    let mut bytes = Vec::new();
    project_file::open(&path.join("local"))
        .ok()?
        .take(4 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    let bytes = bytes.strip_prefix(b"MOSSLOC\x01")?;
    let (local, _) = postcard::take_from_bytes::<moss_project_model::Local>(bytes).ok()?;
    let invite = match &local.invite {
        Some(text) => read(text).ok()?,
        None => {
            let mut text = String::new();
            project_file::open(&path.join(FORMER))
                .ok()?
                .take(1024)
                .read_to_string(&mut text)
                .ok()?;
            read(&text).ok()?
        }
    };
    Some((local, invite))
}
