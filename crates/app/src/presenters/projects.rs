//! Profile data and project folders. File panel and chooser glue is below.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use moss_project_model::{
    Editor, FolderError, FolderLock, Person, ProjectFolder, file_name, project_file,
};
use moss_project_session::{
    InterruptedRecording, Others, Session, SessionError, Setup, SharedCopy, Template,
};
use moss_ui_kit::words;
use serde::{Deserialize, Serialize};

use crate::file_dialogs::{self, Wanted};
use crate::project_window::history_panel::local_time;
use crate::start_window::{Recent, StartData, StartEvent, StartWindow, check_invite};

/// All of them together. A disk that works answers at once, also on a busy computer.
const RECENT_PATH_WAIT: Duration = Duration::from_secs(1);

struct PathAnswer<T> {
    value: Mutex<Option<Option<T>>>,
    ready: Condvar,
}

type PendingReads<T> = Arc<Mutex<HashMap<PathBuf, Arc<PathAnswer<T>>>>>;

#[cfg(test)]
type BeforeProbe = dyn Fn(&Path) + Send + Sync;

#[derive(Clone)]
pub struct ProjectStore {
    pub profile: PathBuf,
    /// Where new projects go unless the user chooses another folder.
    pub projects: PathBuf,
    /// A folder that a test or a script has instead of the Trash of this Mac.
    pub trash: Option<PathBuf>,
    recent_reads: PendingReads<RecentDetails>,
    folder_ids: PendingReads<project_file::FileId>,
    #[cfg(test)]
    pub(crate) recent_path_wait: Duration,
    #[cfg(test)]
    before_probe: Option<Arc<BeforeProbe>>,
}

/// Where this is, whatever links lead there, written as everybody writes it. Windows alone would
/// put `\\?\` before it.
pub fn real_path(path: &Path) -> std::io::Result<PathBuf> {
    let path = path.canonicalize()?;
    #[cfg(windows)]
    let path = dunce::simplified(&path).to_owned();
    Ok(path)
}

#[derive(Default, Serialize, Deserialize)]
struct List {
    reopen_last: bool,
    entries: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    path: PathBuf,
    opened: u64,
    shared_with: Vec<String>,
}

#[derive(Clone)]
struct RecentDetails {
    id: Option<String>,
    shared: Option<SharedCopy>,
    can_trash: bool,
}

impl Entry {
    fn for_session(session: &Session) -> Option<Self> {
        let path = session.path()?;
        let shared_with = session
            .project()
            .people()
            .filter(|p| p.id != session.editor().me())
            .map(|p| p.name.clone())
            .collect();
        Some(Self {
            path,
            opened: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            shared_with,
        })
    }

    fn recent(self, details: Option<RecentDetails>) -> Recent {
        let missing = details.is_none();
        let can_trash = details.as_ref().is_some_and(|it| it.can_trash);
        let (id, shared) = details.map(|it| (it.id, it.shared)).unwrap_or_default();
        let name = name_of(&self.path);
        let when = UNIX_EPOCH
            .checked_add(Duration::from_secs(self.opened))
            .map(|time| {
                let (day, clock) = local_time(time);
                format!("{day} · {clock}")
            })
            .unwrap_or_default();
        Recent {
            id,
            shared,
            can_trash,
            path: self.path,
            name,
            when,
            shared_with: self.shared_with,
            missing,
        }
    }
}

/// Share a pending disk call across refreshes. A call can outlive any of its callers.
fn read_path<T: Send + 'static>(
    pending: &PendingReads<T>,
    path: PathBuf,
    read: impl FnOnce(&Path) -> Option<T> + Send + 'static,
) -> Option<Arc<PathAnswer<T>>> {
    let mut reads = pending.lock().unwrap();
    if let Some(answer) = reads.get(&path) {
        return Some(answer.clone());
    }
    let answer = Arc::new(PathAnswer {
        value: Mutex::new(None),
        ready: Condvar::new(),
    });
    let (pending, requested, result) = (pending.clone(), path.clone(), answer.clone());
    std::thread::Builder::new()
        .spawn(move || {
            let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(&requested)))
                .unwrap_or_default();
            let mut reads = pending.lock().unwrap();
            *result.value.lock().unwrap() = Some(value);
            reads.remove(&requested);
            result.ready.notify_all();
        })
        .ok()?;
    reads.insert(path, answer.clone());
    Some(answer)
}

fn read_paths<T: Clone + Send + 'static>(
    pending: &PendingReads<T>,
    paths: impl IntoIterator<Item = PathBuf>,
    wait: Duration,
    read: impl Fn(&Path) -> Option<T> + Send + Sync + 'static,
) -> HashMap<PathBuf, T> {
    let deadline = Instant::now() + wait;
    let read = Arc::new(read);
    let reads: Vec<_> = paths
        .into_iter()
        .filter_map(|path| {
            let read = read.clone();
            let answer = read_path(pending, path.clone(), move |path| read(path))?;
            Some((path, answer))
        })
        .collect();
    reads
        .into_iter()
        .filter_map(|(path, answer)| {
            let (result, _) = answer
                .ready
                .wait_timeout_while(
                    answer.value.lock().unwrap(),
                    deadline.saturating_duration_since(Instant::now()),
                    |it| it.is_none(),
                )
                .unwrap();
            Some((path, result.as_ref()?.clone()?))
        })
        .collect()
}

/// These methods do disk I/O. Call on a worker.
impl ProjectStore {
    pub fn new(profile: PathBuf, projects: PathBuf, trash: Option<PathBuf>) -> Self {
        Self {
            profile,
            projects,
            trash,
            recent_reads: PendingReads::default(),
            folder_ids: PendingReads::default(),
            #[cfg(test)]
            recent_path_wait: RECENT_PATH_WAIT,
            #[cfg(test)]
            before_probe: None,
        }
    }

    pub fn in_music(profile: PathBuf) -> Self {
        let home = std::env::home_dir().unwrap_or_default();
        Self::new(profile, home.join("Music/Moss"), None)
    }

    #[cfg(test)]
    pub(crate) fn before_probe(&mut self, before: impl Fn(&Path) + Send + Sync + 'static) {
        self.before_probe = Some(Arc::new(before));
    }

    fn list(&self) -> Result<List, String> {
        let path = self.profile.join("recent-v1");
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(List::default()),
            Err(e) => {
                return Err(t!(
                    "Moss couldn’t read {path}. Check the folder permissions. {error}",
                    path = path.display(),
                    error = e
                ));
            }
        };
        postcard::from_bytes(&bytes).map_err(|_| {
            t!(
                "The recent projects list is damaged. Move {path} aside to start a new list.",
                path = path.display()
            )
        })
    }

    fn update(&self, change: impl FnOnce(&mut List)) -> Result<(), String> {
        // The profile lock excludes other processes. Two windows can still
        // finish opening at the same time on different workers.
        static WRITER: Mutex<()> = Mutex::new(());
        let _guard = WRITER
            .lock()
            .map_err(|_| t!("Reopen Moss to update recent projects."))?;
        let mut list = self.list()?;
        change(&mut list);
        list.entries.truncate(20);
        let bytes = postcard::to_stdvec(&list).map_err(|_| {
            t!("Moss couldn’t remember this folder. Choose a folder with a Unicode name.")
        })?;
        let temp = self.profile.join("recent-v1.tmp");
        fs::write(&temp, bytes)
            .and_then(|()| project_file::replace(&temp, &self.profile.join("recent-v1")))
            .map_err(|e| {
                t!(
                    "Moss couldn’t save recent projects. Check permissions on {path}. {error}",
                    path = self.profile.display(),
                    error = e
                )
            })
    }

    fn remember(&self, mut entry: Entry) -> Result<(), String> {
        entry.path = real_path(&entry.path).unwrap_or(entry.path);
        self.update(|list| {
            let spellings = self.other_spellings(&entry.path, &list.entries);
            list.entries
                .retain(|e| e.path != entry.path && !spellings.contains(&e.path));
            list.entries.insert(0, entry);
        })
    }

    /// A change in spelling can name the same folder on a case-insensitive disk.
    fn other_spellings(&self, path: &Path, entries: &[Entry]) -> HashSet<PathBuf> {
        let Some(spelling) = path.to_str().map(str::to_lowercase) else {
            return HashSet::new();
        };
        let variants: HashSet<_> = entries
            .iter()
            .filter(|it| {
                it.path.as_path() != path
                    && it
                        .path
                        .to_str()
                        .is_some_and(|it| it.to_lowercase() == spelling)
            })
            .map(|it| it.path.clone())
            .collect();
        if variants.is_empty() {
            return variants;
        }
        let ids = read_paths(
            &self.folder_ids,
            variants.into_iter().chain([path.to_owned()]),
            RECENT_PATH_WAIT,
            |path| project_file::id_at(&real_path(path).ok()?).ok(),
        );
        let Some(id) = ids.get(path).copied() else {
            return HashSet::new();
        };
        ids.into_iter()
            .filter(|(candidate, other)| candidate.as_path() != path && *other == id)
            .map(|(path, _)| path)
            .collect()
    }

    pub fn forget(&self, path: &Path) -> Result<(), String> {
        self.update(|list| list.entries.retain(|e| e.path != path))
    }

    /// What to say of the others before a project goes to the Trash, if it was shared. Fails if
    /// it cannot go there.
    pub fn before_trash(&self, path: &Path, id: Option<&str>) -> Result<Option<Others>, String> {
        let _closed = Self::keep_closed(path, id)?;
        Ok(Session::others(path, &self.profile))
    }

    /// Nobody can open the project before this is dropped. Fails if it is open, or not the one
    /// that had this id in the list.
    fn keep_closed(path: &Path, id: Option<&str>) -> Result<FolderLock, String> {
        let name = short(&name_of(path));
        if ProjectFolder::local_id_at(path).ok().as_deref() != id {
            return Err(t!(
                "“{name}” has been moved or replaced. Moss has left everything as it is.",
                name
            ));
        }
        let closed = ProjectFolder::check(path).and_then(|()| ProjectFolder::keep_closed(path));
        closed.map_err(|error| match error {
            FolderError::NotAProject(_) => t!(
                "“{name}” is damaged or not a Moss project. Moss has left the folder as it is.",
                name
            ),
            FolderError::InUse(_) => t!("“{name}” is open. Close it and try again.", name),
            other => sentence(other),
        })
    }

    fn can_trash(&self, path: &Path) -> bool {
        self.trash.is_some() || crate::macos::can_trash(path)
    }

    pub fn can_trash_templates(&self) -> bool {
        self.can_trash(&Template::folder(&self.profile))
    }

    /// Whatever goes wrong, the folder stays where it is. Call it on the main thread.
    fn move_to_trash(&self, path: &Path) -> Result<(), String> {
        let moved = match &self.trash {
            None => crate::macos::trash(path),
            Some(trash) => fs::create_dir_all(trash)
                .and_then(|()| fs::rename(path, trash.join(path.file_name().unwrap_or_default())))
                .map_err(|error| error.to_string()),
        };
        moved.map_err(|error| {
            let (name, error) = (short(&name_of(path)), words::say(&error));
            t!("“{name}” is still where it was. {error}", name, error)
        })
    }

    pub fn set_reopen_last(&self, on: bool) -> Result<(), String> {
        self.update(|list| list.reopen_last = on)
    }

    pub fn start_data(&self, folder: Option<PathBuf>) -> Result<StartData, String> {
        let list = self.list()?;
        let paths = list.entries.iter().map(|it| it.path.clone());
        let details = self.recent_details(paths);
        let recents = list
            .entries
            .into_iter()
            .map(|it| {
                let details = details.get(&it.path).cloned();
                it.recent(details)
            })
            .collect();
        let mut data = match folder {
            Some(folder) => StartData::in_folder(recents, folder),
            None => StartData::in_folder(recents, self.projects.clone()),
        }
        .map_err(|e| t!("Choose another project folder. {error}", error = e))?;
        data.is_first = !self.profile.join("recent-v1").exists();
        data.reopen_last = list.reopen_last;
        data.copies = self.copies(&data.recents);
        data.templates = Template::all(&self.profile);
        data.can_trash_templates = self.can_trash_templates();
        Ok(data)
    }

    fn recent_details(
        &self,
        paths: impl IntoIterator<Item = PathBuf>,
    ) -> HashMap<PathBuf, RecentDetails> {
        let store = self.clone();
        #[cfg(test)]
        let wait = self.recent_path_wait;
        #[cfg(not(test))]
        let wait = RECENT_PATH_WAIT;
        read_paths(&self.recent_reads, paths, wait, move |path| {
            #[cfg(test)]
            if let Some(before) = &store.before_probe {
                before(path);
            }
            path.join("changes.log").is_file().then(|| RecentDetails {
                id: ProjectFolder::local_id_at(path).ok(),
                shared: Session::shared_project(path),
                can_trash: store.can_trash(path),
            })
        })
    }

    /// Whether a disk has not answered yet about a song of the list.
    pub fn waits_for_recents(&self) -> bool {
        !self.recent_reads.lock().unwrap().is_empty()
    }

    pub fn recent_is_available(&self, path: &Path) -> bool {
        self.recent_details([path.to_owned()]).contains_key(path)
    }

    /// The shared projects of the usual folder that are not among `recents`.
    fn copies(&self, recents: &[Recent]) -> Vec<(PathBuf, SharedCopy)> {
        // As in the list.
        let folder = real_path(&self.projects);
        let entries = folder.and_then(fs::read_dir).into_iter().flatten();
        let paths = entries.filter_map(|entry| Some(entry.ok()?.path()));
        let others = paths.filter(|path| {
            path.extension().is_some_and(|it| it == "moss")
                && recents.iter().all(|it| it.path != *path)
                && path.join("changes.log").is_file()
        });
        let copies = others.filter_map(|path| Some((Session::shared_project(&path)?, path)));
        copies.map(|(copy, path)| (path, copy)).collect()
    }

    /// Leave room for a suffix and .moss, even for names from other clients.
    pub fn copy_name(folder: &Path, title: &str) -> Result<String, String> {
        let clean = file_name::cleaned(title, ' ');
        let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
        let clean = clean.trim_end_matches(".moss").trim_matches([' ', '.']);
        let clean = clean[..clean.floor_char_boundary(220)].trim_end();
        let base = if clean.is_empty() { "Untitled" } else { clean };
        let mut name = base.to_owned();
        let mut number = 1_u64;
        loop {
            match fs::symlink_metadata(folder.join(format!("{name}.moss"))) {
                Ok(_) => {
                    number += 1;
                    name = format!("{base} {number}");
                }
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(name),
                Err(e) => return Err(t!("Choose another project folder. {error}", error = e)),
            }
        }
    }

    pub fn destination(folder: &Path, name: &str) -> Result<PathBuf, String> {
        let name = name.trim();
        let name = name.strip_suffix(".moss").unwrap_or(name).trim();
        if matches!(name, "" | "." | "..") {
            return Err(t!("Enter a name.").into());
        }
        if let Some(why) = file_name::problem(name) {
            return Err(words::say(why));
        }
        let path = folder.join(format!("{name}.moss"));
        fs::create_dir_all(folder)
            .map_err(|e| t!("Choose a writable project folder. {error}", error = e))?;
        // Include broken symlinks. The model's create_dir is the final,
        // atomic check in case a second window picked the same name.
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                // The whole of it is in the field.
                let name = short(name);
                Err(t!(
                    "“{name}” already exists here. Choose another name.",
                    name
                ))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(path),
            Err(e) => Err(t!(
                "Moss couldn’t check {path}. Choose another folder. {error}",
                path = path.display(),
                error = e
            )),
        }
    }

    /// Load and lock the editor on a worker before Session::with_editor.
    pub fn open(path: &Path, me: Person) -> Result<(Editor, Option<String>), String> {
        if path.extension().is_none_or(|ext| ext != "moss") || !path.is_dir() {
            return Err(t!("Choose a project folder ending in .moss.").into());
        }
        Session::prepare_open(path, me).map_err(sentence)
    }

    pub fn create(folder: &Path, name: &str, me: Person) -> Result<Editor, String> {
        let path = Self::destination(folder, name)?;
        let editor = Editor::create(&path, me).map_err(sentence)?;
        editor.finish_creation(|mut editor| {
            if let Some(name) = path.file_stem().and_then(|n| n.to_str()) {
                editor.rename_project(name).map_err(sentence)?;
            }
            Ok(editor)
        })
    }
}

pub fn name_of(project: &Path) -> String {
    let name = project.file_stem().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// A message in the start window has three lines, and what matters is often at its end.
pub fn short(name: &str) -> String {
    match name.char_indices().nth(40) {
        Some((end, _)) => format!("{}…", name[..end].trim_end()),
        None => name.to_owned(),
    }
}

/// In the language of the window, like all errors here.
pub(crate) fn sentence(e: impl Into<SessionError>) -> String {
    words::say(&e.into().to_string())
}

use gpui::{App, AsyncApp, Entity, Task, Window, prelude::*};

/// The caller owns the opened session. Show notices even on a successful open.
pub enum Outcome {
    Opened {
        session: Box<Session>,
        notices: Vec<String>,
    },
    Updated(StartData),
    ReopenLast(bool),
    Cancelled,
    Close,
}

impl Outcome {
    /// Apply the result to the same chooser. Returns the other outcomes for
    /// the owner (install a session, dismiss, or leave the chooser alone).
    pub fn apply(self, view: &Entity<StartWindow>, window: &mut Window, cx: &mut App) -> Self {
        match self {
            Self::Updated(data) => view.update(cx, |v, cx| v.set_data(data, window, cx)),
            Self::ReopenLast(on) => view.update(cx, |v, cx| v.set_reopen_last(on, cx)),
            other => return other,
        }
        Self::Cancelled
    }
}

pub fn startup(store: &ProjectStore, setup: Setup, cx: &App) -> Task<Result<Outcome, String>> {
    let store = store.clone();
    cx.spawn(async move |cx| {
        let reader = store.clone();
        let data = cx
            .background_spawn(async move { reader.start_data(None) })
            .await?;
        if data.reopen_last
            && let Some(last) = data.recents.first().filter(|r| !r.missing)
        {
            return cx
                .update(|cx| {
                    start_event(
                        &store,
                        &StartEvent::Open {
                            path: last.path.clone(),
                        },
                        None,
                        setup,
                        cx,
                    )
                })
                .await;
        }
        Ok(Outcome::Updated(data))
    })
}

/// Pass the chooser's current folder so forgetting an entry preserves the
/// user's chosen location. OpenPanel also works without a chooser (Cmd-O).
pub fn start_event(
    store: &ProjectStore,
    event: &StartEvent,
    folder: Option<PathBuf>,
    setup: Setup,
    cx: &App,
) -> Task<Result<Outcome, String>> {
    let store = store.clone();
    let event = event.clone();
    let prompt = match event {
        StartEvent::OpenPanel => Some(file_dialogs::open(Wanted::Project, cx)),
        StartEvent::ChooseFolder => Some(file_dialogs::open(Wanted::Folder, cx)),
        _ => None,
    };
    cx.spawn(async move |cx| {
        let me = setup.profile.me().clone();
        let mut notices = Vec::new();
        let event = if let Some(prompt) = prompt {
            let Some(path) = prompt.await?.pop() else {
                return Ok(Outcome::Cancelled);
            };
            if event == StartEvent::ChooseFolder {
                return cx
                    .background_spawn(async move { store.start_data(Some(path)) })
                    .await
                    .map(Outcome::Updated);
            }
            StartEvent::Open { path }
        } else {
            event
        };
        let session = match event {
            StartEvent::Close => return Ok(Outcome::Close),
            StartEvent::Forget { path } => {
                return cx
                    .background_spawn(async move {
                        store.forget(&path)?;
                        store.start_data(folder)
                    })
                    .await
                    .map(Outcome::Updated);
            }
            StartEvent::ReopenLast(on) => {
                return cx
                    .background_spawn(async move { store.set_reopen_last(on) })
                    .await
                    .map(|()| Outcome::ReopenLast(on));
            }
            StartEvent::RenameTemplate { template, name } => {
                return cx
                    .background_spawn(async move {
                        template.rename(&name).map_err(sentence)?;
                        store.start_data(folder)
                    })
                    .await
                    .map(Outcome::Updated);
            }
            StartEvent::TrashTemplate(template) => {
                let _closed = template.keep_closed().map_err(sentence)?;
                store.move_to_trash(&template.path)?;
                return cx
                    .background_spawn(async move { store.start_data(folder) })
                    .await
                    .map(Outcome::Updated);
            }
            StartEvent::TrashProject { path, id } => {
                // Much can have happened since the question.
                let _closed = ProjectStore::keep_closed(&path, id.as_deref())?;
                store.move_to_trash(&path)?;
                return cx
                    .background_spawn(async move {
                        store.forget(&path).map_err(|error| {
                            let name = short(&name_of(&path));
                            t!("“{name}” is in the Trash. {error}", name, error)
                        })?;
                        store.start_data(folder)
                    })
                    .await
                    .map(Outcome::Updated);
            }
            StartEvent::New { folder, name } => {
                let editor = cx
                    .background_spawn(async move { ProjectStore::create(&folder, &name, me) })
                    .await?;
                editor.finish_creation(|editor| Session::with_editor(editor, setup))
            }
            StartEvent::FromTemplate {
                template,
                folder,
                name,
            } => {
                let editor = cx
                    .background_spawn(async move {
                        let path = ProjectStore::destination(&folder, &name)?;
                        template.begin(&path, me).map_err(sentence)
                    })
                    .await?;
                Session::with_editor(editor, setup)
            }
            StartEvent::Open { path } => {
                let prepared = cx
                    .background_spawn(async move { ProjectStore::open(&path, me) })
                    .await?;
                return start_open(store, prepared, setup, cx).await;
            }
            StartEvent::OpenSession {
                path,
                invite,
                left: false,
            } => {
                let (editor, notice) = cx
                    .background_spawn(async move {
                        moss_project_session::SharedCopy::check(&path, &invite, false)
                            .map_err(sentence)?;
                        ProjectStore::open(&path, me)
                    })
                    .await?;
                notices.extend(notice);
                Session::with_editor(editor, setup)
            }
            StartEvent::OpenSession {
                path,
                invite,
                left: true,
            } => {
                let tls = setup.profile.tls_options();
                let editor = cx
                    .background_spawn(async move {
                        Session::prepare_rejoin(&invite, &path, me, tls).map_err(sentence)
                    })
                    .await?;
                Session::finish_join(editor, setup)
            }
            StartEvent::Join {
                invite,
                folder,
                name,
            } => {
                check_invite(&invite).map_err(words::say)?;
                let tls = setup.profile.tls_options();
                let editor = cx
                    .background_spawn(async move {
                        let path = ProjectStore::destination(&folder, &name)?;
                        Session::prepare_join(&invite, &path, me, tls).map_err(sentence)
                    })
                    .await?;
                Session::finish_join(editor, setup)
            }
            StartEvent::OpenPanel | StartEvent::ChooseFolder => return Ok(Outcome::Cancelled),
        }
        .map_err(sentence)?;
        Ok(opened(store, session, notices, cx).await)
    })
}

pub async fn start_open(
    store: ProjectStore,
    (editor, notice): (Editor, Option<String>),
    setup: Setup,
    cx: &AsyncApp,
) -> Result<Outcome, String> {
    let session = Session::with_editor(editor, setup).map_err(sentence)?;
    Ok(opened(store, session, notice.into_iter().collect(), cx).await)
}

async fn opened(
    store: ProjectStore,
    session: Session,
    mut notices: Vec<String>,
    cx: &AsyncApp,
) -> Outcome {
    if let Some(entry) = Entry::for_session(&session)
        && let Err(warning) = cx
            .background_spawn(async move { store.remember(entry) })
            .await
    {
        notices.push(warning);
    }
    Outcome::Opened {
        session: Box::new(session),
        notices,
    }
}

/// The window must keep its session available to tick while the panel is open.
pub fn save_as_panel(session: &Session, cx: &App) -> Task<Result<Option<PathBuf>, String>> {
    let dir = session
        .path()
        .and_then(|p| p.parent().map(Path::to_owned))
        .or_else(|| std::env::home_dir().map(|p| p.join("Music/Moss")))
        .unwrap_or_default();
    let name = format!("{} Copy.moss", session.project().name());
    let path = file_dialogs::save(&dir, &name, cx);
    cx.background_spawn(async move {
        let path = path.await?;
        path.map(|p| {
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or(t!("Enter a project name."))?;
            ProjectStore::destination(p.parent().ok_or(t!("Choose a project folder."))?, name)
        })
        .transpose()
    })
}

/// Also useful on close, when the list of collaborators is known.
pub fn remember(store: &ProjectStore, session: &Session, cx: &App) -> Task<Result<(), String>> {
    let store = store.clone();
    let entry = Entry::for_session(session);
    cx.background_spawn(async move { entry.map_or(Ok(()), |e| store.remember(e)) })
}

#[derive(Debug, PartialEq, Eq)]
pub enum Recovery {
    Recover(PathBuf),
    Discard(PathBuf),
    Later,
}

impl Recovery {
    /// An error is in English, as the notice looks it up.
    pub fn apply(self, session: &mut Session) -> Result<(), SessionError> {
        match self {
            Self::Recover(path) => session.recover_recording(&path),
            Self::Discard(path) => session.discard_recording(&path),
            Self::Later => Ok(()),
        }
    }
}

/// After installing a project, prompt once per interrupted take. Apply the
/// answers only to this session. Dropping the task leaves the files alone.
pub fn offer_recordings(session: &Session, window: &Window, cx: &App) -> Task<Vec<Recovery>> {
    let takes = session.interrupted_recordings().to_vec();
    window.spawn(cx, async move |cx| {
        let mut answers = Vec::new();
        for take in takes {
            let Ok(answer) = cx.update(|window, cx| offer_recording(&take, window, cx)) else {
                break;
            };
            answers.push(answer.await);
        }
        answers
    })
}

fn offer_recording(
    take: &InterruptedRecording,
    window: &mut Window,
    cx: &mut App,
) -> Task<Recovery> {
    let (day, time) = local_time(take.when);
    let track = &take.track;
    let message = t!("Moss stopped while recording “{track}”.", track);
    let detail = t!(
        "{day} at {time} · {seconds} seconds. Recover this recording where it started?",
        day,
        time,
        seconds = format_args!("{:.1}", take.seconds)
    );
    let buttons = &[n!("Recover"), n!("Later"), n!("Discard")];
    let answer = file_dialogs::ask(&message, Some(&detail), buttons, window, cx);
    let path = take.path.clone();
    cx.spawn(async move |_| match answer.await {
        Some(0) => Recovery::Recover(path),
        Some(2) => Recovery::Discard(path),
        _ => Recovery::Later,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::Rig;
    use gpui::{TestAppContext, VisualTestContext, px, size};

    fn store(rig: &Rig) -> ProjectStore {
        ProjectStore::new(
            rig.profile.folder().to_owned(),
            rig.folder().to_owned(),
            Some(rig.folder().join("Trash")),
        )
    }

    fn click(cx: &mut VisualTestContext, name: &'static str) {
        let p = cx.debug_bounds(name).unwrap().center();
        cx.simulate_click(p, Default::default());
    }

    /// On Linux, shared memory is a disk of its own, where nobody has a home folder.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_start_window_knows_what_the_trash_does_not_reach() {
        use crate::presenters::support::TempFolder;

        let name = format!("moss-another-disk-{}", std::process::id());
        let elsewhere = TempFolder::take_over(Path::new("/dev/shm").join(name));
        let [path, profile] = ["Song.moss", "Profile"].map(|it| elsewhere.path().join(it));
        fs::create_dir_all(&path).unwrap();
        fs::create_dir_all(&profile).unwrap();
        fs::write(path.join("changes.log"), "").unwrap();
        // The real Trash. This only asks, and moves nothing.
        let store = ProjectStore::new(profile, elsewhere.path().to_owned(), None);
        let entry = Entry {
            path,
            opened: 0,
            shared_with: vec![],
        };
        store.remember(entry).unwrap();
        let data = store.start_data(None).unwrap();
        assert!(!data.recents[0].missing);
        assert!(!data.recents[0].can_trash && !data.can_trash_templates);
    }

    #[gpui::test]
    async fn choose_a_folder_create_reopen_and_refuse_a_second_window(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Jo");
        let store = store(&rig);
        assert!(store.start_data(None).unwrap().is_first);
        // From now on there is something to reopen.
        store.set_reopen_last(false).unwrap();
        let data = store.start_data(Some(rig.folder().to_owned())).unwrap();
        assert!(!data.is_first);
        let (view, cx) = cx.add_window_view(|window, cx| StartWindow::new(data, false, window, cx));
        let mut events = cx.events(&view);
        cx.simulate_resize(size(px(610.), px(510.)));
        click(cx, "project-folder");
        let task = cx.update(|_, cx| {
            start_event(&store, &events.try_recv().unwrap(), None, rig.setup(), cx)
        });
        let folder = rig.folder().join("Music/Moss");
        cx.simulate_path_prompt_response(|options| {
            assert!(options.directories && !options.files && !options.multiple);
            Some(vec![folder.clone()])
        });
        let outcome = task.await.unwrap();
        cx.update(|window, cx| outcome.apply(&view, window, cx));
        assert_eq!(cx.read(|cx| view.read(cx).folder().to_owned()), folder);
        click(cx, "reopen-last");
        let task = cx.update(|_, cx| {
            start_event(&store, &events.try_recv().unwrap(), None, rig.setup(), cx)
        });
        let outcome = task.await.unwrap();
        cx.update(|window, cx| outcome.apply(&view, window, cx));
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
        cx.simulate_input("Duet");
        click(cx, "choose-project");
        let event = events.try_recv().unwrap();
        let result = cx
            .update(|_, cx| start_event(&store, &event, None, rig.setup(), cx))
            .await
            .unwrap();
        let Outcome::Opened { session, notices } = result else {
            panic!("expected a project")
        };
        let path = folder.join("Duet.moss");
        assert_eq!(session.path(), Some(path.clone()));
        assert_eq!(session.project().name(), "Duet");
        assert!(notices.is_empty());
        assert!(
            cx.update(|_, cx| start_event(&store, &event, None, rig.setup(), cx))
                .await
                .err()
                .unwrap()
                .contains("already exists")
        );
        click(cx, "open-panel");
        let task = cx.update(|_, cx| {
            start_event(&store, &events.try_recv().unwrap(), None, rig.setup(), cx)
        });
        cx.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
        let message = task.await.err().unwrap();
        assert!(message.contains("open in another"), "{message}");
        session.close().unwrap();
        let result = cx
            .update(|_, cx| startup(&store, rig.setup(), cx))
            .await
            .unwrap();
        let Outcome::Opened { session, .. } = result else {
            panic!("expected automatic reopen")
        };
        assert_eq!(session.project().name(), "Duet");
        assert_eq!(store.start_data(None).unwrap().recents.len(), 1);
    }

    #[gpui::test]
    async fn save_as_keeps_original_missing_projects_can_be_forgotten(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Cleo");
        let store = store(&rig);
        cx.update(|cx| remember(&store, &rig, cx)).await.unwrap();
        let task = cx.update(|cx| save_as_panel(&rig, cx));
        cx.simulate_new_path_selection(|directory| Some(directory.join("Second Take")));
        let path = task.await.unwrap().unwrap();
        assert_eq!(path, rig.folder().join("Second Take.moss"));
        rig.save_as(&path).unwrap();
        cx.update(|cx| remember(&store, &rig, cx)).await.unwrap();
        assert_eq!(rig.path(), Some(path));
        assert!(rig.song().is_dir());
        fs::rename(rig.song(), rig.folder().join("Moved.moss")).unwrap();
        let data = store.start_data(Some(rig.folder().to_owned())).unwrap();
        assert_eq!(data.recents.len(), 2);
        assert!(data.recents[1].missing && !data.recents[0].missing);
        let (view, cx) = cx.add_window_view(|window, cx| StartWindow::new(data, true, window, cx));
        let mut events = cx.events(&view);
        cx.simulate_resize(size(px(976.), px(640.)));
        click(cx, "forget-1");
        let task = cx.update(|_, cx| {
            start_event(&store, &events.try_recv().unwrap(), None, rig.setup(), cx)
        });
        let Outcome::Updated(data) = task.await.unwrap() else {
            panic!("expected updated recents")
        };
        assert_eq!(data.recents.len(), 1);
        assert_eq!(data.recents[0].name, "Second Take");
        assert!(rig.folder().join("Moved.moss/changes.log").is_file());
    }

    #[test]
    fn names_and_malformed_recent_files_do_not_destroy_existing_data() {
        let rig = Rig::new("Sam");
        let store = store(&rig);
        for bad in ["../x", "", ":", "..", ".moss", "Song", "Song.moss"] {
            assert!(ProjectStore::destination(rig.folder(), bad).is_err());
        }
        // The message has three short lines in the start window, and the advice is at its end.
        let long = "Rehearsal Recording from the Old Theatre, second evening with everybody";
        fs::create_dir(rig.folder().join(format!("{long}.moss"))).unwrap();
        let why = ProjectStore::destination(rig.folder(), long).unwrap_err();
        assert!(why.starts_with("“Rehearsal Recording") && why.ends_with("Choose another name."));
        assert!(why.chars().count() < 90, "{why}");
        assert!(ProjectStore::open(rig.folder(), rig.profile.me().clone()).is_err());
        let path = store.profile.join("recent-v1");
        fs::write(&path, b"bad data").unwrap();
        assert!(store.set_reopen_last(true).is_err());
        assert_eq!(fs::read(path).unwrap(), b"bad data");
        assert!(rig.song().join("changes.log").is_file());
    }

    #[test]
    fn remembering_a_project_only_merges_its_own_case_variants() {
        let rig = Rig::without_project("Sam");
        let store = store(&rig);
        let folder = real_path(rig.folder()).unwrap();
        let old = folder.join("SONG.moss");
        let new = folder.join("Song.moss");
        let other = folder.join("Other.moss");
        let other_case = folder.join("OTHER.moss");
        let entry = |path: &Path| Entry {
            path: path.to_owned(),
            opened: 0,
            shared_with: Vec::new(),
        };
        fs::create_dir(&new).unwrap();
        let same_folder = old.is_dir();
        if !same_folder {
            fs::create_dir(&old).unwrap();
        }
        fs::create_dir(&other).unwrap();
        if !other_case.is_dir() && !crate::links::symlink(&other, &other_case) {
            return;
        }
        let list = List {
            reopen_last: false,
            entries: vec![entry(&old), entry(&other), entry(&other_case)],
        };
        fs::write(
            store.profile.join("recent-v1"),
            postcard::to_stdvec(&list).unwrap(),
        )
        .unwrap();

        store.remember(entry(&new)).unwrap();
        store.set_reopen_last(true).unwrap();
        let listed: Vec<_> = store
            .list()
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.path)
            .collect();
        let new = real_path(&new).unwrap();
        let expected = if same_folder {
            vec![new, other, other_case]
        } else {
            vec![new, old, other, other_case]
        };
        assert_eq!(listed, expected);
    }

    #[test]
    fn a_second_check_of_a_silent_path_waits_for_the_same_read() {
        let pending = PendingReads::default();
        let path = PathBuf::from("Song.moss");
        let (started, running) = std::sync::mpsc::channel();
        let (release, waiting) = std::sync::mpsc::channel::<()>();
        let first = read_path(&pending, path.clone(), move |_| {
            started.send(()).unwrap();
            let _ = waiting.recv();
            Some(1)
        })
        .unwrap();
        running.recv_timeout(Duration::from_secs(30)).unwrap();
        let second = read_path(&pending, path, |_| Some(2)).unwrap();
        drop(release);
        for answer in [first, second] {
            let (result, _) = answer
                .ready
                .wait_timeout_while(
                    answer.value.lock().unwrap(),
                    Duration::from_secs(30),
                    |it| it.is_none(),
                )
                .unwrap();
            assert_eq!(*result, Some(Some(1)));
        }
    }

    #[test]
    fn a_shared_project_is_known_without_the_list() {
        let mut rig = Rig::new("Sam");
        rig.share().unwrap();
        rig.close();
        let store = store(&rig);
        let paths =
            |data: &StartData| -> Vec<_> { data.copies.iter().map(|it| it.0.clone()).collect() };
        let song = real_path(&rig.song()).unwrap();
        // Nobody writes a path like this.
        assert!(!song.to_string_lossy().starts_with(r"\\?\"));
        let data = store.start_data(None).unwrap();
        assert_eq!(paths(&data), [song.as_path()]);
        assert!(!data.copies[0].1.left);
        let entry = Entry {
            path: song.clone(),
            opened: 0,
            shared_with: Vec::new(),
        };
        store.remember(entry).unwrap();
        let data = store.start_data(None).unwrap();
        assert_eq!(data.recents.len(), 1);
        assert!(data.copies.is_empty());

        // Nobody can open what is left of it, so it must not stand in the way of a new copy.
        store.forget(&song).unwrap();
        fs::remove_file(song.join("changes.log")).unwrap();
        assert!(store.start_data(None).unwrap().copies.is_empty());
    }

    #[gpui::test]
    async fn join_through_the_tls_relay_from_the_start_window(cx: &mut TestAppContext) {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let mut owner = Rig::new("Anna");
        let server = moss_sharing::Server::start(owner.folder().join("relay"), 0).unwrap();
        let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
        owner.profile.set_tls_options(relay.options());
        owner
            .profile
            .set_server(&relay.address().to_string(), "")
            .unwrap();
        owner.share().unwrap();
        owner.until("shared", |s| s.sharing().unsent == 0);
        let invite = owner.sharing().invite.clone().unwrap();
        let rig = Rig::without_project("Sam");
        rig.profile.set_tls_options(relay.options());
        let store = store(&rig);
        let data = store.start_data(Some(rig.folder().to_owned())).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| StartWindow::new(data, false, window, cx));
        let mut events = cx.events(&view);
        cx.simulate_resize(size(px(610.), px(500.)));
        click(cx, "join-invite");
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(invite.clone()));
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-v enter"));
        cx.simulate_input("Duet");
        click(cx, "choose-project");
        let event = events.try_recv().unwrap();
        let result = cx
            .update(|_, cx| start_event(&store, &event, None, rig.setup(), cx))
            .await
            .unwrap();
        let Outcome::Opened { mut session, .. } = result else {
            panic!("join failed")
        };
        assert_eq!(session.path(), Some(rig.folder().join("Duet.moss")));
        assert_eq!(session.sharing().invite.as_ref(), Some(&invite));
        let start = std::time::Instant::now();
        while session.project().name() != "Song" {
            session.tick();
            assert!(start.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            session.sharing().status,
            moss_project_session::SharingStatus::Connected
        );
        assert!(
            cx.update(|_, cx| start_event(&store, &event, None, rig.setup(), cx))
                .await
                .is_err()
        );
    }

    #[gpui::test]
    async fn recovery_answers_keep_the_exact_take(cx: &mut TestAppContext) {
        let rig = Rig::new("Sam");
        let take = InterruptedRecording {
            path: rig.folder().join("unfinished/take1"),
            when: UNIX_EPOCH,
            seconds: 25.,
            track: "Lead".into(),
        };
        let (_, cx) = cx.add_window_view(crate::musical_typing::MusicalTyping::new);
        for (answer, expected) in [
            ("Recover", Recovery::Recover(take.path.clone())),
            ("Discard", Recovery::Discard(take.path.clone())),
            ("Later", Recovery::Later),
        ] {
            let task = cx.update(|window, cx| offer_recording(&take, window, cx));
            cx.simulate_prompt_answer(answer);
            assert_eq!(task.await, expected);
        }
    }

    #[test]
    fn copy_names_are_safe_free_and_fit_in_one_component() {
        let rig = Rig::without_project("folder");
        let name = |text: &str| ProjectStore::copy_name(rig.folder(), text).unwrap();
        assert_eq!(name("../A:/\t🎹\n B.moss"), "A 🎹 B");
        assert_eq!(name("..:/"), "Untitled");
        assert_eq!(name(&"a".repeat(200)), "a".repeat(200));
        assert_eq!(name(&"🥁".repeat(200)), "🥁".repeat(55));
        std::fs::create_dir(rig.song()).unwrap();
        assert_eq!(name("Song.moss.moss"), "Song 2");
        // A link that leads nowhere is there, too.
        if crate::links::symlink(Path::new("absent"), &rig.folder().join("Song 2.moss")) {
            assert_eq!(name("Song"), "Song 3");
        }
    }
}
