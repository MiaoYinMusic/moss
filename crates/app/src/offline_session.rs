//! A session without a sound card, keyboards or plugins, for measurements and
//! pictures.

use std::path::PathBuf;
use std::rc::Rc;

use moss_project_model::Editor;
use moss_project_session::{
    Keyboards, Output, Preferences, Profile, Session, Setup, SystemPlugins,
};

/// Its folder is gone when this is dropped, so keep it longer than the session.
pub struct TempProfile(PathBuf);

impl TempProfile {
    pub fn new() -> Result<Self, String> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("moss-offline-{}-{number}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            match std::fs::create_dir(&folder) {
                Ok(()) => return Ok(Self(folder)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.to_string()),
            }
        }
    }

    #[cfg(feature = "capture")]
    pub fn folder(&self) -> &std::path::Path {
        &self.0
    }

    pub fn session(&self, editor: Editor) -> Result<Session, String> {
        let (profile, _) = Profile::open(&self.0).map_err(|error| error.to_string())?;
        let setup = Setup {
            profile: Rc::new(profile),
            plugins: Rc::new(SystemPlugins::default()),
            keyboards: Rc::new(Keyboards::none()),
            preferences: Preferences::default(),
            output: Output::Offline,
            only_main: false,
        };
        Session::with_editor(editor, setup).map_err(|error| error.to_string())
    }
}

impl Drop for TempProfile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
