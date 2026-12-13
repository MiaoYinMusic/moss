//! Profile data and project folders. File panel and chooser glue is below.
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use moss_model::{Editor, Person};
use moss_session::{InterruptedRecording, Session, SessionError, Setup};
use serde::{Deserialize, Serialize};

use crate::history_panel::local_time;
use crate::start_window::{Recent, StartData, StartEvent, StartWindow, check_invite};

#[derive(Clone)]
pub struct ProjectStore {
    pub profile: PathBuf,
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

    fn recent(self) -> Recent {
        let missing = !self.path.join("changes.log").is_file();
        let name = self
            .path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let when = UNIX_EPOCH
            .checked_add(Duration::from_secs(self.opened))
            .map(|time| {
                let (day, clock) = local_time(time);
                format!("{day} · {clock}")
            })
            .unwrap_or_default();
        Recent {
            path: self.path,
            name,
            when,
            shared_with: self.shared_with,
            missing,
        }
    }
}

/// These methods do disk I/O. Call on a worker.
impl ProjectStore {
    fn list(&self) -> Result<List, String> {
        let path = self.profile.join("recent-v1");
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(List::default()),
            Err(e) => {
                return Err(format!(
                    "Moss couldn’t read {}. Check the folder permissions. {e}",
                    path.display()
                ));
            }
        };
        postcard::from_bytes(&bytes).map_err(|_| {
            format!(
                "The recent projects list is damaged. Move {} aside to start a new list.",
                path.display()
            )
        })
    }

    fn update(&self, change: impl FnOnce(&mut List)) -> Result<(), String> {
        // The profile lock excludes other processes. Two windows can still
        // finish opening at the same time on different workers.
        static WRITER: Mutex<()> = Mutex::new(());
        let _guard = WRITER
            .lock()
            .map_err(|_| "Reopen Moss to update recent projects.")?;
        let mut list = self.list()?;
        change(&mut list);
        let bytes = postcard::to_stdvec(&list).map_err(
            |_| "Moss couldn’t remember this folder. Choose a folder with a Unicode name.",
        )?;
        let temp = self.profile.join("recent-v1.tmp");
        fs::write(&temp, bytes)
            .and_then(|()| fs::rename(&temp, self.profile.join("recent-v1")))
            .map_err(|e| {
                format!(
                    "Moss couldn’t save recent projects. Check permissions on {}. {e}",
                    self.profile.display()
                )
            })
    }

    fn remember(&self, mut entry: Entry) -> Result<(), String> {
        entry.path = entry.path.canonicalize().unwrap_or(entry.path);
        self.update(|list| {
            list.entries.retain(|e| e.path != entry.path);
            list.entries.insert(0, entry);
            list.entries.truncate(20);
        })
    }

    pub fn forget(&self, path: &Path) -> Result<(), String> {
        self.update(|list| list.entries.retain(|e| e.path != path))
    }

    pub fn set_reopen_last(&self, on: bool) -> Result<(), String> {
        self.update(|list| list.reopen_last = on)
    }

    pub fn start_data(&self, folder: Option<PathBuf>) -> Result<StartData, String> {
        let list = self.list()?;
        let recents = list.entries.into_iter().map(Entry::recent).collect();
        let mut data = match folder {
            Some(folder) => StartData::in_folder(recents, folder),
            None => StartData::in_music(recents),
        }
        .map_err(|e| format!("Choose another project folder. {e}"))?;
        data.reopen_last = list.reopen_last;
        Ok(data)
    }

    pub fn destination(folder: &Path, name: &str) -> Result<PathBuf, String> {
        let name = name.trim();
        let name = name.strip_suffix(".moss").unwrap_or(name).trim();
        if matches!(name, "" | "." | "..")
            || name.contains(['/', ':'])
            || name.chars().any(char::is_control)
        {
            return Err("Enter a project name without a slash or colon.".into());
        }
        let path = folder.join(format!("{name}.moss"));
        fs::create_dir_all(folder).map_err(|e| format!("Choose a writable project folder. {e}"))?;
        // Include broken symlinks. The model's create_dir is the final,
        // atomic check in case a second window picked the same name.
        match fs::symlink_metadata(&path) {
            Ok(_) => Err(format!(
                "{} already exists. Choose another name.",
                path.display()
            )),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(path),
            Err(e) => Err(format!(
                "Moss couldn’t check {}. Choose another folder. {e}",
                path.display()
            )),
        }
    }

    /// Load and lock the editor on a worker before Session::with_editor.
    pub fn open(path: &Path, me: Person) -> Result<(Editor, Option<String>), String> {
        if path.extension().is_none_or(|ext| ext != "moss") || !path.is_dir() {
            return Err("Choose a project folder ending in .moss.".into());
        }
        let (mut editor, notice) = Editor::open(path, me.clone()).map_err(sentence)?;
        if editor.me() == me.id && editor.project().person(me.id) != Some(&me) {
            editor.introduce(&me).map_err(sentence)?;
        }
        Ok((editor, notice))
    }

    pub fn create(folder: &Path, name: &str, me: Person) -> Result<Editor, String> {
        let path = Self::destination(folder, name)?;
        let mut editor = Editor::create(&path, me).map_err(sentence)?;
        if let Some(name) = path.file_stem().and_then(|n| n.to_str()) {
            editor.rename_project(name).map_err(sentence)?;
        }
        Ok(editor)
    }
}

fn sentence(e: impl Into<SessionError>) -> String {
    e.into().to_string()
}

use gpui::{App, Entity, PathPromptOptions, PromptLevel, Task, Window, prelude::*};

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
    dispatch(store, event, folder, setup, Session::join, cx)
}

fn dispatch(
    store: &ProjectStore,
    event: &StartEvent,
    folder: Option<PathBuf>,
    setup: Setup,
    join: fn(&str, &Path, Setup) -> Result<Session, SessionError>,
    cx: &App,
) -> Task<Result<Outcome, String>> {
    let store = store.clone();
    let event = event.clone();
    let prompt = matches!(event, StartEvent::OpenPanel | StartEvent::ChooseFolder).then(|| {
        cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                if event == StartEvent::OpenPanel {
                    "Open .moss Project"
                } else {
                    "Choose Folder"
                }
                .into(),
            ),
        })
    });
    cx.spawn(async move |cx| {
        let me = setup.profile.me().clone();
        let mut notices = Vec::new();
        let event = if let Some(prompt) = prompt {
            let Some(path) = prompt
                .await
                .map_err(|_| "Try opening the folder panel again.")?
                .map_err(|e| format!("Choose a folder again. {e}"))?
                .and_then(|mut p| p.pop())
            else {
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
            StartEvent::New { folder, name } => {
                let editor = cx
                    .background_spawn(async move { ProjectStore::create(&folder, &name, me) })
                    .await?;
                Session::with_editor(editor, setup)
            }
            StartEvent::Open { path } => {
                let (editor, notice) = cx
                    .background_spawn(async move { ProjectStore::open(&path, me) })
                    .await?;
                notices.extend(notice);
                Session::with_editor(editor, setup)
            }
            StartEvent::Join {
                invite,
                folder,
                name,
            } => {
                check_invite(&invite)?;
                let path = cx
                    .background_spawn(async move { ProjectStore::destination(&folder, &name) })
                    .await?;
                join(&invite, &path, setup)
            }
            StartEvent::OpenPanel | StartEvent::ChooseFolder => return Ok(Outcome::Cancelled),
        }
        .map_err(sentence)?;
        if let Some(entry) = Entry::for_session(&session)
            && let Err(warning) = cx
                .background_spawn(async move { store.remember(entry) })
                .await
        {
            notices.push(warning);
        }
        Ok(Outcome::Opened {
            session: Box::new(session),
            notices,
        })
    })
}

/// The window must keep its session available to tick while the panel is open.
pub fn save_as_panel(session: &Session, cx: &App) -> Task<Result<Option<PathBuf>, String>> {
    let dir = session
        .path()
        .and_then(|p| p.parent().map(Path::to_owned))
        .or_else(|| std::env::home_dir().map(|p| p.join("Music/Moss")))
        .unwrap_or_default();
    let prompt = cx.prompt_for_new_path(
        &dir,
        Some(&format!("{} Copy.moss", session.project().name())),
    );
    cx.background_spawn(async move {
        let path = prompt
            .await
            .map_err(|_| "Try Save As again.")?
            .map_err(|e| format!("Choose another folder. {e}"))?;
        path.map(|p| {
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("Enter a project name.")?;
            ProjectStore::destination(p.parent().ok_or("Choose a project folder.")?, name)
        })
        .transpose()
    })
}

/// Only for a destination returned by save_as_panel. Session::save_as itself
/// is synchronous and must run on the session's main thread.
pub fn save_as(
    store: &ProjectStore,
    session: &mut Session,
    path: &Path,
    cx: &App,
) -> Result<Task<Result<(), String>>, String> {
    session.save_as(path).map_err(sentence)?;
    Ok(remember(store, session, cx))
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
    pub fn apply(self, session: &mut Session) -> Result<(), String> {
        match self {
            Self::Recover(path) => session.recover_recording(&path),
            Self::Discard(path) => session.discard_recording(&path),
            Self::Later => Ok(()),
        }
        .map_err(sentence)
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
    let message = format!("Moss stopped while recording “{}”.", take.track);
    let detail = format!(
        "{day} at {time} · {:.1} seconds. Recover this recording where it started?",
        take.seconds
    );
    let answer = window.prompt(
        PromptLevel::Warning,
        &message,
        Some(&detail),
        &["Recover", "Later", "Discard"],
        cx,
    );
    let path = take.path.clone();
    cx.spawn(async move |_| match answer.await {
        Ok(0) => Recovery::Recover(path),
        Ok(2) => Recovery::Discard(path),
        _ => Recovery::Later,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::support::Rig;
    use gpui::{TestAppContext, VisualTestContext, px, size};

    fn store(rig: &Rig) -> ProjectStore {
        ProjectStore {
            profile: rig.profile.folder().to_owned(),
        }
    }

    fn click(cx: &mut VisualTestContext, name: &'static str) {
        let p = cx.debug_bounds(name).unwrap().center();
        cx.simulate_click(p, Default::default());
    }

    #[gpui::test]
    async fn choose_a_folder_create_reopen_and_refuse_a_second_window(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Jo");
        let store = store(&rig);
        let data = store.start_data(Some(rig.folder().to_owned())).unwrap();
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
        cx.simulate_keystrokes("cmd-a");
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
        cx.update(|cx| save_as(&store, &mut rig, &path, cx))
            .unwrap()
            .await
            .unwrap();
        assert_eq!(rig.path(), Some(path));
        assert!(rig.song().is_dir());
        fs::rename(rig.song(), rig.folder().join("Moved.moss")).unwrap();
        let data = store.start_data(Some(rig.folder().to_owned())).unwrap();
        assert_eq!(data.recents.len(), 2);
        assert!(data.recents[1].missing && !data.recents[0].missing);
        let (view, cx) = cx.add_window_view(|window, cx| StartWindow::new(data, true, window, cx));
        let mut events = cx.events(&view);
        cx.simulate_resize(size(px(640.), px(500.)));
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
        assert!(ProjectStore::open(rig.folder(), rig.profile.me().clone()).is_err());
        let path = store.profile.join("recent-v1");
        fs::write(&path, b"bad data").unwrap();
        assert!(store.set_reopen_last(true).is_err());
        assert_eq!(fs::read(path).unwrap(), b"bad data");
        assert!(rig.song().join("changes.log").is_file());
    }

    #[gpui::test]
    async fn join_passes_the_full_invite_and_a_fresh_copy_path(cx: &mut TestAppContext) {
        fn invite() -> String {
            format!(
                "moss://127.0.0.1:4050/{}/{}",
                "ab".repeat(16),
                "cd".repeat(32)
            )
        }
        fn join(link: &str, path: &Path, setup: Setup) -> Result<Session, SessionError> {
            assert_eq!(link, invite());
            assert!(path.ends_with("Duet.moss") && !path.exists());
            Session::create(path, setup)
        }
        let rig = Rig::without_project("Sam");
        let store = store(&rig);
        let data = store.start_data(Some(rig.folder().to_owned())).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| StartWindow::new(data, false, window, cx));
        let mut events = cx.events(&view);
        cx.simulate_resize(size(px(610.), px(500.)));
        click(cx, "join-invite");
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(invite()));
        cx.simulate_keystrokes("cmd-v enter");
        cx.simulate_input("Duet");
        click(cx, "choose-project");
        let event = events.try_recv().unwrap();
        let result = cx
            .update(|_, cx| dispatch(&store, &event, None, rig.setup(), join, cx))
            .await
            .unwrap();
        assert!(matches!(result, Outcome::Opened { .. }));
        assert!(
            cx.update(|_, cx| dispatch(&store, &event, None, rig.setup(), join, cx))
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
}
