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
        let name = format!("moss-offline-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        Ok(Self(folder))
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
