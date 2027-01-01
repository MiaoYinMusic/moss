//! Describe project operation failures.

use std::fmt;
use std::io;

use moss_audio_engine::EngineError;
use moss_media_files::MediaError;
use moss_plugin_host::file_limit_message;
use moss_project_model::{EditError, FolderError};

/// Why something did not work. Its `Display` is a sentence for the user, with
/// what to do about it.
#[derive(Debug)]
pub enum SessionError {
    Edit(EditError),
    Folder(FolderError),
    Engine(EngineError),
    Media(MediaError),
    /// What could not be done, such as "The recording could not be saved", and
    /// what the system says.
    Io(&'static str, io::Error),
    /// A render was refused because a collaborator's current sound was missing.
    Late(String),
    /// A whole sentence.
    Say(String),
}

impl SessionError {
    pub(crate) fn say(text: impl Into<String>) -> Self {
        Self::Say(text.into())
    }
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Edit(EditError::Disk(error)) if let Some(why) = file_limit_message(error) => {
                format!("The change could not be saved. {why}")
            }
            Self::Folder(FolderError::Io(path, error))
                if let Some(why) = file_limit_message(error) =>
            {
                format!("Moss could not use {}. {why}", path.display())
            }
            Self::Media(MediaError::Io(error)) if let Some(why) = file_limit_message(error) => {
                why.to_owned()
            }
            Self::Io(what, error) if let Some(why) = file_limit_message(error) => {
                format!("{what}. {why}")
            }
            Self::Edit(error) => error.to_string(),
            Self::Folder(error) => error.to_string(),
            Self::Engine(error) => error.to_string(),
            Self::Media(error) => error.to_string(),
            Self::Io(what, error) => format!("{what}: {error}"),
            Self::Late(text) | Self::Say(text) => text.clone(),
        };
        f.write_str(&sentence(&text))
    }
}

/// The crates below write what comes after a colon. Alone in a window, it starts
/// with a capital letter and ends with a full stop.
fn sentence(text: &str) -> String {
    let mut rest = text.trim().chars();
    let mut sentence: String = match rest.next() {
        Some(first) => first.to_uppercase().chain(rest).collect(),
        None => return String::new(),
    };
    if !sentence.ends_with(['.', '!', '?', '…']) {
        sentence.push('.');
    }
    sentence
}

impl std::error::Error for SessionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Edit(error) => Some(error),
            Self::Folder(error) => Some(error),
            Self::Engine(error) => Some(error),
            Self::Media(error) => Some(error),
            Self::Io(_, error) => Some(error),
            Self::Late(_) | Self::Say(_) => None,
        }
    }
}

macro_rules! from {
    ($($error:ident => $variant:ident),*) => { $(
        impl From<$error> for SessionError {
            fn from(error: $error) -> Self {
                Self::$variant(error)
            }
        }
    )* };
}

from!(EditError => Edit, FolderError => Folder, EngineError => Engine, MediaError => Media);
from!(String => Say);

impl From<&str> for SessionError {
    fn from(text: &str) -> Self {
        Self::say(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_at_the_file_limit_does_not_blame_disk_space() {
        // EMFILE, and ERROR_TOO_MANY_OPEN_FILES.
        let full = || io::Error::from_raw_os_error(if cfg!(windows) { 4 } else { 24 });
        for error in [
            SessionError::Edit(EditError::Disk(full())),
            SessionError::Folder(FolderError::Io("Song".into(), full())),
            SessionError::Media(MediaError::Io(full())),
            SessionError::Io("The project could not be saved", full()),
        ] {
            let message = error.to_string();
            let why = file_limit_message(&full()).unwrap();
            assert!(message.contains(why), "{message}");
            assert!(!message.contains("free space"), "{message}");
        }
    }

    #[test]
    fn an_error_is_a_sentence() {
        let error = SessionError::from(EditError::NothingToUndo);
        assert_eq!(error.to_string(), "There is nothing to undo.");
        assert_eq!(SessionError::say("Really?").to_string(), "Really?");
        let error = SessionError::Io("the disk is full", io::Error::other("no space"));
        assert_eq!(error.to_string(), "The disk is full: no space.");
    }
}
