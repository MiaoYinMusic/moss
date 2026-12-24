//! Templates: songs that others begin from.
//!
//! ```text
//!  Session ── copy_for ──► TemplateCopy ── write, on a worker ──► Templates/Rock.moss
//!                                                                        │
//!                                 Song.moss, a new project ◄── begin ────┘
//! ```
//!
//! They lie in the profile, and are ordinary project folders with only what their song was
//! when somebody saved them. `template.rs` in the project model says what that is.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, PoisonError};

use moss_media_files::Store;
use moss_project_model::{Editor, FolderError, Person, ProjectFolder, Snapshot};

use crate::session::check_media_folder;
use crate::sounds::Task;
use crate::state::media_hash;
use crate::{Session, SessionError};

const FOLDER: &str = "Templates";
const ENDING: &str = ".moss";
/// In bytes. A disk allows 255, with the ending.
const MAX_NAME: usize = 200;

/// A place for a template. Its folder has its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    pub name: String,
    pub path: PathBuf,
}

/// These read or write the disk. Only [`Self::folder`] and [`Self::named`] do not.
impl Template {
    /// Where the templates of a profile are. It is there after the first has been saved.
    pub fn folder(profile: &Path) -> PathBuf {
        profile.join(FOLDER)
    }

    /// The one with this name, which need not be there. Refuses what cannot be the name of
    /// a folder that people see.
    pub fn named(profile: &Path, name: &str) -> Result<Self, SessionError> {
        let name = name.trim();
        let name = name.strip_suffix(ENDING).unwrap_or(name).trim();
        if name.is_empty() || name.contains(['/', ':']) || name.chars().any(char::is_control) {
            return Err(SessionError::say(
                "Enter a template name without a slash or colon.",
            ));
        }
        if name.starts_with('.') {
            return Err(SessionError::say(
                "Enter a template name that does not begin with a period.",
            ));
        }
        if name.len() > MAX_NAME {
            return Err(SessionError::say("Enter a shorter template name."));
        }
        Ok(Self {
            path: Self::folder(profile).join(format!("{name}{ENDING}")),
            name: name.to_owned(),
        })
    }

    /// Those that are there, sorted by name.
    pub fn all(profile: &Path) -> Vec<Self> {
        let entries = fs::read_dir(Self::folder(profile)).into_iter().flatten();
        let template = |entry: io::Result<fs::DirEntry>| {
            let path = entry.ok()?.path();
            let name = path.file_name()?.to_str()?.strip_suffix(ENDING)?;
            // What a crash has left is hidden.
            let is_shown = !name.starts_with('.') && path.join("changes.log").is_file();
            is_shown.then(|| Self {
                name: name.to_owned(),
                path: path.clone(),
            })
        };
        let mut all: Vec<_> = entries.filter_map(template).collect();
        all.sort_by_cached_key(|it| (it.name.to_lowercase(), it.name.clone()));
        all
    }

    pub fn exists(&self) -> bool {
        self.path.symlink_metadata().is_ok()
    }

    /// Nobody can open it as a project before this is dropped.
    pub fn keep_closed(&self) -> Result<File, SessionError> {
        ProjectFolder::keep_closed(&self.path).map_err(|error| self.explain(error))
    }

    /// What it would be with another name. Refuses a name that another one has.
    pub fn renamed(&self, name: &str) -> Result<Self, SessionError> {
        let profile = self.path.ancestors().nth(2).unwrap_or(Path::new(""));
        let new = Self::named(profile, name)?;
        let id = |path: &Path| path.symlink_metadata().map(|it| (it.dev(), it.ino())).ok();
        // Most disks take "rock" and "Rock" for the same name.
        if new.exists() && id(&new.path) != id(&self.path) {
            return Err(new.explain(FolderError::AlreadyExists(new.path.clone())));
        }
        Ok(new)
    }

    pub fn rename(&self, name: &str) -> Result<Self, SessionError> {
        let _turn = Turn::wait(self);
        let _closed = self.keep_closed()?;
        let new = self.renamed(name)?;
        fs::rename(&self.path, &new.path)
            .map_err(|error| SessionError::Io("The template could not be renamed", error))?;
        Ok(new)
    }

    /// Makes a new project at `path`, which gets its name from there. All of it belongs to
    /// `me`. After an error, nothing is there. Blocks while somebody saves this template.
    pub fn begin(&self, path: &Path, me: Person) -> Result<Editor, SessionError> {
        let _turn = Turn::wait(self);
        // Otherwise another Moss could exchange it while this reads one file after the other.
        let _closed = self.keep_closed()?;
        let files = self.path.join("files");
        check_media_folder(&files)?;
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let snapshot = Snapshot::read(&self.path, me.id).map_err(|error| self.explain(error))?;
        snapshot.write(path, &name, "New from Template", &files, false)?;
        match Session::prepare_open(path, me) {
            Ok((editor, _)) => Ok(editor),
            Err(error) => {
                fs::remove_dir_all(path).ok();
                Err(error)
            }
        }
    }

    fn explain(&self, error: FolderError) -> SessionError {
        let name = &self.name;
        SessionError::Say(match error {
            FolderError::AlreadyExists(_) => {
                format!("There is already a template named “{name}”. Choose another name.")
            }
            FolderError::InUse(_) => {
                format!("The template “{name}” is open as a project. Close it and try again.")
            }
            FolderError::Damaged(_) | FolderError::NotAProject(_) => format!(
                "The template “{name}” is damaged. Move it to the Trash and save a new one."
            ),
            FolderError::TooNew => format!(
                "The template “{name}” comes from a newer version of Moss. Update Moss and try again."
            ),
            other => return other.into(),
        })
    }
}

/// The templates that this Moss is saving, reading or renaming.
static IN_USE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
static FREED: Condvar = Condvar::new();

/// One after the other uses a template. The lock of its folder cannot wait, because a window
/// can hold that for hours.
struct Turn(String);

impl Turn {
    fn wait(template: &Template) -> Self {
        // Most disks take "rock" and "Rock" for the same name.
        let path = template.path.to_string_lossy().to_lowercase();
        let in_use = IN_USE.lock().unwrap_or_else(PoisonError::into_inner);
        let in_use = FREED.wait_while(in_use, |all| all.contains(&path));
        let mut in_use = in_use.unwrap_or_else(PoisonError::into_inner);
        in_use.insert(path.clone());
        Self(path)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut in_use = IN_USE.lock().unwrap_or_else(PoisonError::into_inner);
        in_use.remove(&self.0);
        FREED.notify_all();
    }
}

/// What a project was in one moment. The project can go on while a worker writes this.
pub struct TemplateCopy {
    template: Template,
    snapshot: Snapshot,
    /// The folder of the project that has its files.
    files: PathBuf,
    /// The same, if others can still send some.
    awaited: Option<Store>,
}

impl TemplateCopy {
    pub fn name(&self) -> &str {
        &self.template.name
    }

    /// How many files of the others have not arrived yet, and would be silent for good. Reads
    /// the folder: do not ask in every frame.
    pub fn missing(&self) -> usize {
        let Some(store) = &self.awaited else {
            return 0;
        };
        let here = store.list().unwrap_or_default();
        let is_missing = |file: &&_| here.binary_search(&media_hash(**file)).is_err();
        self.snapshot.files().iter().filter(is_missing).count()
    }

    /// Blocks while it copies. A template of this name stays as it is unless `replace` is set,
    /// and in any case after an error.
    pub fn write(self, replace: bool) -> Result<Template, SessionError> {
        let _turn = Turn::wait(&self.template);
        let Template { name, path } = &self.template;
        let folder = path.parent().unwrap_or(Path::new(""));
        fs::create_dir_all(folder).map_err(|error| {
            SessionError::Io("Moss could not make the folder for templates", error)
        })?;
        (self.snapshot)
            .write(path, name, "Save as Template", &self.files, replace)
            .map_err(|error| self.template.explain(error))?;
        Ok(self.template)
    }
}

/// A template that is being written while the project goes on.
pub struct SavingTemplate(Task<Template>);

impl SavingTemplate {
    pub fn start(copy: TemplateCopy, replace: bool) -> Self {
        Self(Task::start(move |_| copy.write(replace)))
    }

    /// The result, once it is there. Do not ask again afterwards.
    pub fn poll(&self) -> Option<Result<Template, SessionError>> {
        self.0.poll()
    }
}

impl Session {
    /// Those in the profile. Reads the folder.
    pub fn templates(&self) -> Vec<Template> {
        Template::all(self.core.profile.folder())
    }

    /// The one with this name in the profile, see [`Template::named`].
    pub fn template(&self, name: &str) -> Result<Template, SessionError> {
        Template::named(self.core.profile.folder(), name)
    }

    /// Takes the project as it is now for a template. Nothing in the project changes, except
    /// that it gets the last settings of its plug-ins, which can take a moment.
    ///
    /// Refuses during a recording, and while Moss still writes one.
    pub fn copy_for(&mut self, template: &Template) -> Result<TemplateCopy, SessionError> {
        self.check_recordings()?;
        if self.recording.is_finishing() {
            return Err(SessionError::say(crate::session::STILL_WRITING));
        }
        self.finish_settings(false);
        let snapshot = self.core.editor.snapshot()?;
        let folder = self.core.editor.folder().map(|folder| folder.files());
        let files = folder.or(self.temporary.clone()).unwrap_or_default();
        check_media_folder(&files)?;
        Ok(TemplateCopy {
            template: template.clone(),
            snapshot,
            files,
            awaited: (self.sharing.is_shared()).then(|| self.core.store.clone()),
        })
    }
}
