//! Local receipts for a project on a server or in somebody else's Moss. Recheck them in the
//! background in case the server was restored from a backup. No invitation secrets on disk here.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use moss_project_model::{FileHash, project_file};
use moss_sharing::{Address, Invite};

use super::local_server;

pub(super) type History = HashMap<FileHash, Upload>;

#[derive(Clone, PartialEq)]
pub(super) enum Upload {
    Confirmed,
    Failed(String),
}

/// Whether the server has confirmed all these files. `None` if nobody writes that down, as for
/// a project that is shared from here: it says nothing about the others.
pub(super) fn has_all(profile: &Path, invite: &Invite, files: &[FileHash]) -> Option<bool> {
    if files.is_empty() {
        return Some(true);
    }
    let history = Log::for_guest(profile, invite)?.read().ok()?;
    // Without a server, Moss 0.2.13 did not write it down either.
    if history.is_empty() && matches!(invite.address, Address::Local(_)) {
        return None;
    }
    let is_there = |file| history.get(file) == Some(&Upload::Confirmed);
    Some(files.iter().all(is_there))
}

pub(super) struct Log {
    path: PathBuf,
    server: String,
}

impl Log {
    /// `None` for whoever shares the project from here, with the server in this Moss.
    pub fn for_guest(profile: &Path, invite: &Invite) -> Option<Self> {
        if matches!(invite.address, Address::Local(_))
            && local_server::is_host_of(profile, &invite.project)
        {
            return None;
        }
        let project = u128::from_be_bytes(invite.project);
        Some(Self {
            path: profile.join(format!("uploads-{project:032x}.txt")),
            server: invite.address.to_string().to_ascii_lowercase(),
        })
    }

    pub fn read(&self) -> io::Result<History> {
        let mut history = History::new();
        let file = match project_file::open(&self.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(history),
            other => other?,
        };
        for line in BufReader::new(file).lines() {
            let line = line?;
            let mut fields = line.splitn(3, ' ');
            if fields.next() != Some(&self.server) {
                continue;
            }
            let Some(hash) = fields.next().and_then(|s| s.parse().ok()) else {
                continue;
            };
            match fields.next() {
                Some("sent") => {
                    history.insert(hash, Upload::Confirmed);
                }
                Some("missing") => {
                    history.remove(&hash);
                }
                Some(text) if text.starts_with("failed ") => {
                    history.insert(hash, Upload::Failed(text[7..].to_owned()));
                }
                _ => {}
            }
        }
        Ok(history)
    }

    pub fn record(&self, hash: FileHash, outcome: Option<Upload>) -> io::Result<()> {
        let text = match outcome {
            Some(Upload::Confirmed) => "sent".into(),
            Some(Upload::Failed(reason)) => format!("failed {}", reason.replace(['\r', '\n'], " ")),
            None => "missing".into(),
        };
        let line = format!("{} {hash} {text}\n", self.server);
        project_file::append(&self.path)?.write_all(line.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::TempFolder;

    #[test]
    fn receipts_are_private_to_the_project_and_server() {
        let folder = TempFolder::new("receipts");
        let address = "relay.test:8443".parse::<Address>().unwrap();
        let mut invite = Invite::new(address.clone()).unwrap();
        let log = Log::for_guest(folder.path(), &invite).unwrap();
        let hash = FileHash([3; 32]);
        log.record(hash, Some(Upload::Confirmed)).unwrap();
        assert!(log.read().unwrap().contains_key(&hash));
        invite.address = "other.test:8443".parse().unwrap();
        assert!(
            Log::for_guest(folder.path(), &invite)
                .unwrap()
                .read()
                .unwrap()
                .is_empty()
        );
        invite.address = address;
        invite.project[0] ^= 1;
        assert!(
            Log::for_guest(folder.path(), &invite)
                .unwrap()
                .read()
                .unwrap()
                .is_empty()
        );
        log.record(hash, None).unwrap();
        assert!(!log.read().unwrap().contains_key(&hash));
    }
}
