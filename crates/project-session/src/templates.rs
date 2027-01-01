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

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};

use moss_media_files::Store;
use moss_project_model::project_file::{FileId, id_at, rename_folder};
use moss_project_model::{
    Editor, FileHash, FolderError, FolderLock, Person, PersonId, ProjectFolder, Snapshot,
    bring_back, file_name,
};

use crate::session::{check_media_folder, settings_lost};
use crate::sounds::{SettingsWait, Task};
use crate::state::{TemporaryMedia, media_hash};
use crate::{Session, SessionError, SharingStatus};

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
        if name.is_empty() {
            return Err(SessionError::say("Enter a name for the template."));
        }
        if let Some(why) = file_name::problem(name) {
            return Err(SessionError::say(why));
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
        bring_back(&Self::folder(profile));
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
        all.sort_by_cached_key(|it| (sorting_key(&it.name), it.name.clone()));
        all
    }

    pub fn exists(&self) -> bool {
        id_of(&self.path).is_some()
    }

    /// What is there with this name, as it is written there: most disks take "rock" and "Rock"
    /// for the same name.
    pub fn existing(&self) -> Option<Self> {
        let id = id_of(&self.path)?;
        let mut all = Self::all(self.profile()).into_iter();
        let is_this = |it: &Self| id_of(&it.path) == Some(id);
        Some(all.find(is_this).unwrap_or_else(|| self.clone()))
    }

    fn profile(&self) -> &Path {
        self.path.ancestors().nth(2).unwrap_or(Path::new(""))
    }

    /// Nobody can open it as a project before this is dropped.
    pub fn keep_closed(&self) -> Result<FolderLock, SessionError> {
        ProjectFolder::keep_closed(&self.path).map_err(|error| self.explain(error))
    }

    /// What it would be with another name. Refuses a name that another one has.
    pub fn renamed(&self, name: &str) -> Result<Self, SessionError> {
        let new = Self::named(self.profile(), name)?;
        // It can also get other upper and lower case.
        if new.exists() && id_of(&new.path) != id_of(&self.path) {
            return Err(new.explain(FolderError::AlreadyExists(new.path.clone())));
        }
        Ok(new)
    }

    pub fn rename(&self, name: &str) -> Result<Self, SessionError> {
        let _turn = Turn::wait(self);
        let _closed = self.keep_closed()?;
        let new = self.renamed(name)?;
        // Windows moves no folder in which a file is open.
        #[cfg(windows)]
        drop(_closed);
        rename_folder(&self.path, &new.path)
            .map_err(|error| SessionError::Io("The template could not be renamed", error))?;
        Ok(new)
    }

    fn read(&self, person: PersonId) -> Result<Snapshot, SessionError> {
        let files = self.path.join("files");
        check_media_folder(&files)?;
        match files.symlink_metadata() {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(self.explain(FolderError::Damaged(files))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(self.explain(FolderError::Damaged(files)));
            }
            Err(error) => return Err(FolderError::Io(files, error).into()),
        }
        let snapshot = Snapshot::read(&self.path, person).map_err(|error| self.explain(error))?;
        snapshot.check_files(&files)?;
        Ok(snapshot)
    }

    /// Reads the template and keeps it locked until the new project is made or abandoned.
    /// If it is the open project, keep its lock and read its final state after it closes.
    pub fn prepare_begin(
        &self,
        me: Person,
        open: Option<Weak<FolderLock>>,
    ) -> Result<PreparedTemplate, SessionError> {
        let turn = Turn::wait(self);
        match ProjectFolder::log_file_id_at(&self.path) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let name = &self.name;
                return Err(SessionError::say(format!(
                    "The template “{name}” is not there any more."
                )));
            }
            Err(error) => return Err(FolderError::Io(self.path.clone(), error).into()),
        }
        let open = open.and_then(|lock| ProjectFolder::reuse_lock(&self.path, lock));
        let reread = open.is_some();
        let closed = match open {
            Some(lock) => lock,
            None => Arc::new(self.keep_closed()?),
        };
        let snapshot = self.read(me.id)?;
        Ok(PreparedTemplate {
            snapshot: (!reread).then_some(snapshot),
            template: self.clone(),
            me,
            _closed: closed,
            _turn: turn,
        })
    }

    /// Makes a new project at `path`, which gets its name from there. All of it belongs to
    /// `me`. Once written, the project stays on disk even if opening it fails. Blocks while
    /// somebody saves this template.
    pub fn begin(&self, path: &Path, me: Person) -> Result<Editor, SessionError> {
        self.prepare_begin(me, None)?.begin(path)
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
            FolderError::Damaged(_) | FolderError::NotAProject(_) if cfg!(windows) => {
                format!(
                    "The template “{name}” is damaged. Move it to the Recycle Bin \
                     and save a new one."
                )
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

/// A snapshot with the lock that keeps its source files in place.
pub struct PreparedTemplate {
    snapshot: Option<Snapshot>,
    template: Template,
    me: Person,
    _closed: Arc<FolderLock>,
    _turn: Turn,
}

impl PreparedTemplate {
    /// If this uses the open project's lock, call it after closing that project.
    /// Once written, the new project stays on disk even if opening it fails.
    pub fn begin(self, path: &Path) -> Result<Editor, SessionError> {
        self.begin_with(path, |_| {})
    }

    fn begin_with(
        self,
        path: &Path,
        after_publish: impl FnOnce(&Path),
    ) -> Result<Editor, SessionError> {
        let snapshot = match self.snapshot {
            Some(snapshot) => snapshot,
            None => self.template.read(self.me.id)?,
        };
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let files = self.template.path.join("files");
        snapshot.write(path, &name, "New from Template", &files, false)?;
        after_publish(path);
        Session::prepare_open(path, self.me).map(|(editor, _)| editor)
    }
}

fn id_of(path: &Path) -> Option<FileId> {
    id_at(path).ok()
}

/// As in the Finder, "Rock 9" comes before "rock 10": a number with more digits is larger.
pub(crate) fn sorting_key(name: &str) -> String {
    let mut key = String::new();
    let mut rest = name;
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        let (text, number) = rest.split_at(start);
        let end = number.find(|c: char| !c.is_ascii_digit());
        let (number, after) = number.split_at(end.unwrap_or(number.len()));
        let number = number.trim_start_matches('0');
        key += &format!("{}{:03}{number}", text.to_lowercase(), number.len());
        rest = after;
    }
    key + &rest.to_lowercase()
}

/// The templates that this Moss is saving, reading or renaming.
static IN_USE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
static FREED: Condvar = Condvar::new();

/// Which copy of each template somebody has wanted last, see [`TemplateCopy::choose`].
static CHOSEN: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());

/// Windows and most Macs take "rock" and "Rock" for the same name, and Linux does not.
fn key_of(template: &Template) -> String {
    let path = template.path.to_string_lossy();
    match cfg!(target_os = "linux") {
        true => path.into_owned(),
        false => path.to_lowercase(),
    }
}

/// One after the other uses a template. The lock of its folder cannot wait, because a window
/// can hold that for hours.
struct Turn(String);

impl Turn {
    fn wait(template: &Template) -> Self {
        let path = key_of(template);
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
    /// Names the plug-ins that did not give their last settings. It has older ones of them.
    pub lost_settings: String,
    /// The folder of the project that has its files.
    files: PathBuf,
    _temporary: Option<Arc<TemporaryMedia>>,
    /// The same folder.
    store: Store,
    /// Those that the others were still sending. Moss gets them as long as this copy is there.
    awaited: Arc<BTreeSet<FileHash>>,
    /// See [`Self::choose`].
    number: Option<u64>,
}

impl TemplateCopy {
    pub fn name(&self) -> &str {
        &self.template.name
    }

    /// How many files were missing when the snapshot was taken.
    pub fn initially_missing(&self) -> usize {
        self.awaited.len()
    }

    /// How many files of the others have not arrived yet, and would be silent for good. Reads
    /// the folder: do not ask in every frame.
    pub fn missing(&self) -> usize {
        self.check_missing()().map_or(self.awaited.len(), |files| files.len())
    }

    /// Reads the source folder on a worker to find the files the template still waits for.
    pub fn check_missing(
        &self,
    ) -> impl FnOnce() -> Result<BTreeSet<FileHash>, SessionError> + Send + use<> {
        let (store, awaited) = (self.store.clone(), self.awaited.clone());
        move || {
            if awaited.is_empty() {
                return Ok(BTreeSet::new());
            }
            let here = store.list()?;
            Ok(awaited
                .iter()
                .copied()
                .filter(|file| here.binary_search(&media_hash(*file)).is_err())
                .collect())
        }
    }

    /// Somebody wants this copy now. All older ones for the same template are outdated then:
    /// one that has waited for files must not take the place of a newer one.
    pub fn choose(&mut self) {
        let mut chosen = CHOSEN.lock().unwrap_or_else(PoisonError::into_inner);
        let last = chosen.entry(key_of(&self.template)).or_default();
        *last += 1;
        self.number = Some(*last);
    }

    pub fn is_outdated(&self) -> bool {
        let chosen = CHOSEN.lock().unwrap_or_else(PoisonError::into_inner);
        (self.number).is_some_and(|number| chosen.get(&key_of(&self.template)) != Some(&number))
    }

    /// Blocks while it copies. A template of this name stays as it is unless `replace` is set,
    /// and in any case after an error. Returns `None` if a newer copy was chosen before its turn.
    pub fn write(self, replace: bool) -> Result<Option<Template>, SessionError> {
        self.write_if(replace, || true)
    }

    fn write_if(
        mut self,
        replace: bool,
        publish: impl FnOnce() -> bool,
    ) -> Result<Option<Template>, SessionError> {
        if self.number.is_none() {
            self.choose();
        }
        let _turn = Turn::wait(&self.template);
        if self.is_outdated() {
            return Ok(None);
        }
        let Template { name, path } = &self.template;
        let folder = path.parent().unwrap_or(Path::new(""));
        fs::create_dir_all(folder).map_err(|error| {
            SessionError::Io("Moss could not make the folder for templates", error)
        })?;
        (self.snapshot)
            .write_if(
                path,
                name,
                "Save as Template",
                &self.files,
                replace,
                publish,
            )
            .map_err(|error| self.template.explain(error))?;
        Ok(Some(self.template))
    }
}

/// A template that is being written while the project goes on.
pub struct SavingTemplate {
    task: Task<Option<Template>>,
    /// See [`TemplateCopy::lost_settings`].
    pub lost_settings: String,
}

#[cfg(debug_assertions)]
type PublishHook = Box<dyn FnMut(bool) + Send>;

#[cfg(debug_assertions)]
thread_local! {
    static ON_PUBLISH: std::cell::RefCell<Option<PublishHook>> = const { std::cell::RefCell::new(None) };
}

impl SavingTemplate {
    pub fn start(mut copy: TemplateCopy, replace: bool) -> Self {
        copy.choose();
        #[cfg(debug_assertions)]
        let mut hook = ON_PUBLISH.with(|hook| hook.borrow_mut().take());
        let lost_settings = copy.lost_settings.clone();
        let task = Task::start(move |signals| {
            copy.write_if(replace, || {
                #[cfg(debug_assertions)]
                if let Some(hook) = &mut hook {
                    hook(false);
                }
                if !signals.begin_finishing() {
                    return false;
                }
                #[cfg(debug_assertions)]
                if let Some(hook) = &mut hook {
                    hook(true);
                }
                true
            })
        });
        Self {
            task,
            lost_settings,
        }
    }

    /// Lets tests pause the next save's worker before publication (`false`) or just after
    /// it has begun (`true`).
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn on_publish(hook: impl FnMut(bool) + Send + 'static) {
        ON_PUBLISH.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    }

    /// Returns whether cancellation won before the worker began publishing the folder.
    pub fn cancel(&self) -> bool {
        self.task.cancel()
    }

    /// The result, once it is there. Do not ask again afterwards.
    pub fn poll(&self) -> Option<Result<Option<Template>, SessionError>> {
        self.task.poll()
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

    fn check_copy(&self) -> Result<(), SessionError> {
        self.check_recordings()?;
        if self.recording.is_finishing() {
            return Err(SessionError::say(crate::session::STILL_WRITING));
        }
        Ok(())
    }

    /// Asks the plug-ins for settings that the project does not have yet. Go on with the ticks
    /// while [`awaits_settings`](Self::awaits_settings), and then call
    /// [`copy_now`](Self::copy_now). There is nothing to wait for without a `SettingsWait`.
    ///
    /// Refuses what `copy_now` refuses.
    pub fn ask_for_settings(&mut self) -> Result<Option<SettingsWait>, SessionError> {
        self.check_copy()?;
        Ok(self.request_settings())
    }

    /// Like [`copy_now`](Self::copy_now), but it stands still until the plug-ins have given
    /// their last settings, for 10 seconds at most.
    pub fn copy_for(&mut self, template: &Template) -> Result<TemplateCopy, SessionError> {
        self.check_copy()?;
        self.finish_settings(false);
        self.copy_now(template)
    }

    /// Takes the project as it is now for a template. Nothing in the project changes.
    ///
    /// Refuses during a recording, and while Moss still writes one.
    pub fn copy_now(&mut self, template: &Template) -> Result<TemplateCopy, SessionError> {
        self.check_copy()?;
        let lost = self.sounds.unsaved_plugins();
        let lost: Vec<_> = lost
            .map(|(plugin, track)| settings_lost(plugin, track))
            .collect();
        let snapshot = self.core.editor.snapshot()?;
        let files = self.files();
        check_media_folder(&files)?;
        // The snapshot also has files that nobody hears and nobody sends, such as the renders
        // of other takes. A copy that waits for these would wait for good.
        let mut awaited = self.sharing.missing(&self.core);
        awaited.retain(|file| snapshot.files().contains(file));
        let awaited = Arc::new(awaited);
        self.sharing.fetch_for_copy(&awaited);
        Ok(TemplateCopy {
            template: template.clone(),
            snapshot,
            lost_settings: lost.join(" "),
            files,
            _temporary: self.core.temporary.clone(),
            store: self.core.store.clone(),
            awaited,
            number: None,
        })
    }

    /// Whether the files that `copy` waits for can still come, also those that the project does
    /// not need any more. They do not if sharing has ended here, or goes on through another server,
    /// or if the server refuses this copy.
    pub fn can_complete(&self, copy: &TemplateCopy) -> bool {
        if matches!(self.sharing().status, SharingStatus::Refused(_)) {
            return false;
        }
        // After Save As, they would come to another folder.
        self.sharing.fetches_for_copy(&copy.awaited) && copy.files == self.files()
    }

    fn files(&self) -> PathBuf {
        let folder = self.core.editor.folder().map(|folder| folder.files());
        folder
            .or_else(|| self.core.temporary.as_ref().map(|media| media.path.clone()))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use moss_project_model::TrackKind;

    use super::*;
    use crate::support::{Rig, TempFolder, effect};

    #[test]
    fn a_template_can_copy_untitled_media_after_the_song_closes() {
        let mut rig = Rig::untitled("Anna");
        let settings = rig.core.store.put_bytes(b"Gain settings", "bin").unwrap();
        let track = rig
            .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        rig.edit(|e| e.add_slot(track, effect().into(), None, Some(FileHash(settings.0))))
            .unwrap();
        let rock = rig.template("Rock").unwrap();
        let copy = rig.copy_for(&rock).unwrap();
        let source = rig.core.temporary.as_ref().unwrap().path.clone();
        rig.close();

        assert!(source.is_dir());
        let written = std::thread::spawn(move || copy.write(false))
            .join()
            .unwrap()
            .unwrap();
        assert_eq!(written, Some(rock.clone()));
        assert!(
            Store::open(rock.path.join("files"))
                .unwrap()
                .contains(&settings)
        );
        assert!(!source.exists());
    }

    #[test]
    fn a_song_stays_when_somebody_else_opens_it_first() {
        let folder = TempFolder::new("begin-from-template");
        let [anna, ben] = ["Anna", "Ben"].map(|name| Person {
            id: PersonId::generate(),
            name: name.to_owned(),
            colour: None,
        });
        let mut source = Editor::in_memory(anna.clone());
        let track = source.add_track(TrackKind::Audio, "Voice", None).unwrap();
        let settings: &[u8] = b"Gain settings";
        let files = folder.path().join("files");
        let store = Store::open(&files).unwrap();
        let state = FileHash(store.put_bytes(settings, "bin").unwrap().0);
        source
            .add_slot(track, effect().into(), None, Some(state))
            .unwrap();
        let rock = Template::named(folder.path(), "Rock").unwrap();
        fs::create_dir(Template::folder(folder.path())).unwrap();
        source
            .snapshot()
            .unwrap()
            .write(&rock.path, &rock.name, "Save as Template", &files, false)
            .unwrap();
        let song = folder.path().join("New.moss");
        let copied = song.join("files").join(format!("{state}.bin"));
        let mut owner = None;
        let prepared = rock.prepare_begin(anna, None).unwrap();
        let begun = prepared.begin_with(&song, |path| {
            assert_eq!(fs::read(&copied).unwrap().as_slice(), settings);
            let (mut open, _) = Session::prepare_open(path, ben.clone()).unwrap();
            open.rename_track(track, "Lead").unwrap();
            open.save().unwrap();
            owner = Some(open);
        });

        assert!(
            matches!(begun, Err(SessionError::Folder(FolderError::InUse(path))) if path == song)
        );
        assert!(song.is_dir());
        assert_eq!(fs::read(copied).unwrap().as_slice(), settings);
        drop(owner.unwrap());
        let (reopened, _) = Session::prepare_open(&song, ben).unwrap();
        assert_eq!(reopened.project().track(track).unwrap().name, "Lead");
    }
}
