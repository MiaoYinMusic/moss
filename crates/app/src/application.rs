//! What lives as long as Moss runs, and the one project that is open in it.
//!
//! Projects are opened and closed here. The old session lets go of the keyboards
//! and the sound card before the next session starts.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AsyncApp, Bounds, Context, Entity, Global, Menu, Pixels, Point, Size,
    Task, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions, div, point, prelude::*, px,
    size,
};
use moss_project_model::{
    Alternative, ChangeId, Editor, FileHash, ProjectFolder, demo, project_file::FileId,
};
use moss_project_session::{
    Keyboards, Others, Output, PersonState, PluginHost, PreparedTemplate, Profile, Sent, Session,
    Setup, SharedCopy, SystemPlugins, Template, TemplateCopy,
};
use moss_ui_kit::words::{self, Text};

use crate::args::Args;
use crate::benchmark::Bench;
use crate::file_dialogs::{self, Wanted};
use crate::interface_size::{self, InterfaceSize, window_buttons};
use crate::presenters::devices::SessionDevices;
use crate::presenters::library::Library;
use crate::presenters::projects::{self, Outcome, ProjectStore};
use crate::project_window::ProjectWindow;
use crate::project_window::layout::{BELOW_TITLE_ROW, MENUS_HEIGHT, SavedWindow};
use crate::project_window::missing_files::{self, Patience};
use crate::project_window::workspace::Workspace;
use crate::settings::Settings;
use crate::start_window::{self, StartData, StartEvent, StartWindow};
use crate::{
    commands, macos, settings::plugins_tab, settings_window, updates, widgets, widgets::theme,
};

pub const DEMO_SEED: u64 = 7;
pub const WINDOW: Size<Pixels> = size(px(1440.0), px(860.0 + BELOW_TITLE_ROW));
pub const MIN_WINDOW: Size<Pixels> = size(px(1120.0), px(480.0 + BELOW_TITLE_ROW));
const START_WINDOW: Size<Pixels> = size(px(976.0), px(640.0 + MENUS_HEIGHT));
pub const MIN_START_WINDOW: Size<Pixels> = size(px(800.0), px(470.0 + MENUS_HEIGHT));
/// Where macOS has its three buttons in the window of a project.
pub const BUTTONS: (f32, f32) = (13.0, 7.0);
/// How often Moss looks for files that the Finder has passed on.
const REQUESTS_INTERVAL: Duration = Duration::from_millis(200);
/// How often it asks whether the system wants less motion.
const MOTION_INTERVAL: Duration = Duration::from_millis(500);

/// Set once, before the first window.
pub struct Application {
    args: Args,
    profile: Rc<Profile>,
    plugins: Rc<dyn PluginHost>,
    keyboards: Rc<Keyboards>,
    output: Output,
    devices: Rc<SessionDevices>,
    settings: Entity<Settings>,
    library: Rc<Library>,
    store: ProjectStore,
    /// What File > Open Recent shows.
    recent: Vec<PathBuf>,
    /// What File > New from Template shows.
    templates: Vec<Template>,
    /// What File > Project Alternatives shows, and which one is open.
    alternatives: Vec<(bool, Alternative)>,
    /// The names of those that are not written yet.
    saving: Vec<String>,
    copying: Option<SavingAs>,
    project: Option<(WindowHandle<ProjectWindow>, Entity<Workspace>)>,
    start: Option<(WindowHandle<StartWindow>, Entity<StartWindow>)>,
    profile_notice: Option<String>,
    /// A project or window is being opened.
    is_busy: bool,
    /// Closing drops the continuation, even if the disk call has yet to return.
    checking: Option<Task<()>>,
    /// The latest menu request made during an open.
    pending_open: Option<PendingOpen>,
    /// The window with a question that must be answered before leaving, see [`is_asking`].
    asking: Option<AnyWindowHandle>,
}

impl Global for Application {}

type AfterSaveAs = Box<dyn FnOnce(&mut App)>;

#[derive(Default)]
struct SavingAs {
    after: Option<AfterSaveAs>,
}

enum PendingOpen {
    Chooser { to_join: bool },
    Project(StartEvent),
    Template(Template),
}

/// What the Finder wants to have opened. GPUI passes it on outside of the app's
/// event loop.
#[derive(Clone, Default)]
pub struct OpenRequests(Arc<Mutex<Vec<String>>>);

impl OpenRequests {
    pub fn add(&self, urls: Vec<String>) {
        let mut waiting = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.extend(urls);
    }

    /// The last one, because only one project is open at a time.
    fn take(&self) -> Option<PathBuf> {
        let mut waiting = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let urls = std::mem::take(&mut *waiting);
        urls.iter().rev().find_map(|url| path_of(url))
    }
}

/// The path in `file:///Users/jo/My%20Song.moss/`.
fn path_of(url: &str) -> Option<PathBuf> {
    let mut bytes = url.strip_prefix("file://")?.bytes();
    let mut path = Vec::new();
    while let Some(byte) = bytes.next() {
        path.push(match byte {
            b'%' => {
                let digits = [bytes.next()?, bytes.next()?];
                u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()?
            }
            byte => byte,
        });
    }
    let path = String::from_utf8(path).ok()?;
    // In `file:///C:/Music`, the last slash is not part of the path.
    let path = match cfg!(windows) {
        true => path.strip_prefix('/').unwrap_or(&path),
        false => &path,
    };
    // Without the slash at the end that folders have.
    Some(Path::new(path).components().collect())
}

/// What Moss is made of. Tests bring their own.
pub struct Parts {
    pub profile: Rc<Profile>,
    pub keyboards: Rc<Keyboards>,
    pub plugins: Rc<dyn PluginHost>,
    /// The same as `plugins`, if they are the real ones. Gets what is installed.
    pub system: Rc<SystemPlugins>,
    pub output: Output,
    /// Where the profile is, and new projects.
    pub store: ProjectStore,
}

impl Parts {
    /// The real ones, with the profile in `folder`. The string says what was
    /// repaired or could not be read there.
    pub fn open(args: &Args, folder: &Path) -> Result<(Self, Option<String>), String> {
        let (profile, repaired) = Profile::open(folder).map_err(|error| error.to_string())?;
        let problems = [repaired, profile.plugin_favorites().problem()];
        let problems: Vec<_> = problems.into_iter().flatten().collect();
        let notice = (!problems.is_empty()).then(|| problems.join(" "));
        let extra_root_pem = args
            .server_root
            .as_ref()
            .map(std::fs::read)
            .transpose()
            .map_err(|e| {
                // The log gets it, too.
                n!(
                    "Check the sharing certificate file given with --server-root. {error}",
                    error = e
                )
            })?;
        profile.set_tls_options(moss_sharing::TlsOptions {
            extra_root_pem,
            resolve: args.server_resolve.clone(),
        });
        // Before any plugin: the first in a process to use CoreMIDI decides who
        // hears of new devices.
        let keyboards = Rc::new(Keyboards::open());
        let system = Rc::new(SystemPlugins::default());
        let parts = Self {
            store: ProjectStore::in_music(folder.to_owned()),
            output: Output::Device { muted: args.mute },
            plugins: system.clone(),
            profile: Rc::new(profile),
            keyboards,
            system,
        };
        Ok((parts, notice))
    }
}

pub fn install(args: Args, parts: Parts, cx: &mut App) {
    let Parts {
        profile,
        keyboards,
        plugins,
        system,
        output,
        store,
    } = parts;
    commands::bind_keys(cx);
    commands::listen(cx);

    let devices = Rc::new(SessionDevices::new(profile.clone(), keyboards.clone()));
    let settings = settings_window::install(store.profile.clone(), devices.clone(), cx);
    interface_size::follow(&settings, cx);
    let mut overlapping = commands::Overlapping::of(settings.read(cx));
    let menus = commands::app_menus(&[], &[], &[], None, overlapping);
    set_menus(menus, cx);
    cx.observe(&settings, move |settings, cx| {
        let now = commands::Overlapping::of(settings.read(cx));
        if std::mem::replace(&mut overlapping, now) != now {
            // For the check mark.
            refresh_recent(cx);
        }
    })
    .detach();
    crate::favorites::install(profile.clone(), cx);
    crate::effect_panel::install_presets(&profile, cx);
    plugins_tab::install(&args, &store.profile, cx);
    let library = Rc::new(Library::new(system, cx));
    cx.set_global(Application {
        args,
        profile,
        plugins,
        keyboards,
        output,
        devices,
        settings,
        library,
        store,
        recent: Vec::new(),
        templates: Vec::new(),
        alternatives: Vec::new(),
        saving: Vec::new(),
        copying: None,
        project: None,
        start: None,
        profile_notice: None,
        is_busy: false,
        checking: None,
        pending_open: None,
        asking: None,
    });
    // Quitting ends in `exit`, which runs no Rust destructors.
    cx.on_app_quit(|cx| {
        if let Err(error) = close_session(cx) {
            eprintln!("{error}");
        }
        if let Some(library) = plugins_tab::library(cx)
            && let Err(error) = library.update(cx, |library, _| library.stop())
        {
            eprintln!("Could not save the plug-in scan queue. {error}");
        }
        updates::at_quit(cx);
        #[cfg(debug_assertions)]
        eprintln!(
            "allocations on the audio thread: {}",
            moss_audio_engine::allocation_violations()
        );
        async {}
    })
    .detach();
}

/// Lets what moves in the windows follow the setting of the system, also when that changes.
pub fn follow_reduce_motion(says: impl Fn() -> bool + 'static, cx: &mut App) {
    cx.set_reduce_motion(says());
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(MOTION_INTERVAL).await;
            cx.update(|cx| cx.set_reduce_motion(says()));
        }
    })
    .detach();
}

/// Opens what was asked for on the command line or in the Finder, or else the
/// last project or the start window. `notice` is about the profile.
pub fn start(requests: OpenRequests, notice: Option<String>, cx: &mut App) {
    cx.global_mut::<Application>().profile_notice = notice;
    let program = cx.global::<Application>();
    let (store, setup) = (program.store.clone(), program.setup(cx));
    let path = requests.take().or(program.args.project.clone());
    if program.args.demo || program.args.bench {
        show_demo(cx);
    } else if let Some(path) = path {
        perform(StartEvent::Open { path }, cx);
    } else {
        let outcome = projects::startup(&store, setup, cx);
        cx.global_mut::<Application>().is_busy = true;
        cx.spawn(async move |cx| {
            let outcome = outcome.await;
            cx.update(|cx| {
                cx.global_mut::<Application>().is_busy = false;
                match outcome {
                    Ok(Outcome::Opened { session, notices }) => show(*session, notices, cx),
                    Ok(Outcome::Updated(data)) => show_chooser(Some(data), None, false, cx),
                    Ok(_) => show_start(None, cx),
                    Err(problem) => show_start(Some(problem), cx),
                }
            });
        })
        .detach();
    }
    refresh_recent(cx);
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(REQUESTS_INTERVAL).await;
            cx.update(|cx| {
                if cx.global::<Application>().is_opening() || is_asking(cx) {
                    return;
                }
                match cx.global_mut::<Application>().pending_open.take() {
                    Some(PendingOpen::Chooser { to_join }) => show_chooser(None, None, to_join, cx),
                    Some(PendingOpen::Project(event)) => perform(event, cx),
                    Some(PendingOpen::Template(template)) => new_from_template(template, cx),
                    None => {
                        if let Some(path) = requests.take() {
                            perform(StartEvent::Open { path }, cx);
                        }
                    }
                }
            });
        }
    })
    .detach();
}

impl Application {
    fn is_opening(&self) -> bool {
        self.is_busy || self.checking.is_some() || self.copying.is_some()
    }

    /// Forgets the song that is being looked at, and the one chosen meanwhile.
    fn open_nothing(&mut self) {
        self.checking = None;
        self.pending_open = None;
    }

    fn setup(&self, cx: &App) -> Setup {
        let mut preferences = self.settings.read(cx).preferences();
        if let Some(frames) = self.args.buffer_frames {
            preferences.buffer_frames = frames;
        }
        Setup {
            profile: self.profile.clone(),
            plugins: self.plugins.clone(),
            keyboards: self.keyboards.clone(),
            preferences,
            output: self.output,
        }
    }

    /// The name of a second Moss on this Mac, for the titles of its windows.
    fn name(&self) -> Option<String> {
        let folder = self.args.profile.as_ref()?;
        Some(folder.file_name()?.to_string_lossy().into_owned())
    }
}

/// The open project, if there is one.
pub fn project(cx: &App) -> Option<&Entity<Workspace>> {
    let (_, workspace) = cx.try_global::<Application>()?.project.as_ref()?;
    (!workspace.read(cx).is_closed()).then_some(workspace)
}

/// The title of the window of `workspace`.
pub fn title(workspace: &Workspace, cx: &App) -> String {
    let name = cx.try_global::<Application>().and_then(Application::name);
    title_with(name, &song_title(workspace.session()))
}

/// The same without the alternative, which has a tab beside it.
pub fn song_name(workspace: &Workspace, cx: &App) -> String {
    let name = cx.try_global::<Application>().and_then(Application::name);
    title_with(name, workspace.session().project().name())
}

/// “Song – Slow”, and only the name of the song while Main is open.
fn song_title(session: &Session) -> String {
    let (name, editor) = (session.project().name(), session.editor());
    match editor.alternative() {
        ChangeId::MAIN => name.to_owned(),
        _ => format!("{name} – {}", editor.alternative_name()),
    }
}

/// For File > Project Alternatives.
pub fn show_alternatives(workspace: &Entity<Workspace>, cx: &mut App) {
    if !cx.has_global::<Application>() {
        return;
    }
    let workspace = workspace.read(cx);
    let mut alternatives = Vec::new();
    if !workspace.is_closed() {
        let session = workspace.session();
        let open = session.editor().alternative();
        let all = session.alternatives().into_iter();
        alternatives.extend(all.map(|it| (it.id == open, it)));
    }
    let program = cx.global_mut::<Application>();
    if program.alternatives != alternatives {
        program.alternatives = alternatives;
        refresh_menus(cx);
    }
}

/// The same for the start window.
pub fn start_title(cx: &App) -> String {
    let name = cx.try_global::<Application>().and_then(Application::name);
    title_with(name, "Moss")
}

fn title_with(name: Option<String>, title: &str) -> String {
    match name {
        Some(name) => format!("{title} — {name}"),
        None => title.to_owned(),
    }
}

/// Whether the user lets Moss look for new versions.
pub fn updates_by_itself(cx: &App) -> bool {
    let program = cx.global::<Application>();
    program.settings.read(cx).update_by_itself
}

/// The one that can show a message or a question.
fn front_window(cx: &App) -> Option<AnyWindowHandle> {
    let program = cx.global::<Application>();
    let start = program.start.as_ref().map(|start| start.0.into());
    start.or_else(|| program.project.as_ref().map(|open| open.0.into()))
}

/// Asks in the window that is in front. Returns the index of the button, or `None`
/// if there is no window.
pub fn ask(
    message: &str,
    detail: &str,
    buttons: &'static [Text],
    cx: &mut App,
) -> Task<Option<usize>> {
    let Some(window) = front_window(cx) else {
        return Task::ready(None);
    };
    let detail = (!detail.is_empty()).then_some(detail);
    let answer = window.update(cx, |_, window, cx| {
        file_dialogs::ask(message, detail, buttons, window, cx)
    });
    answer.unwrap_or_else(|_| Task::ready(None))
}

pub fn tell_in_dialog(message: &str, detail: &str, cx: &mut App) {
    ask(message, detail, &[n!("OK")], cx).detach();
}

// ---- the start window ----------------------------------------------------------

/// `problem` says why the last wish could not be fulfilled.
pub fn show_start(problem: Option<String>, cx: &mut App) {
    show_chooser(None, problem, false, cx);
}

pub fn join_with_invite(cx: &mut App) {
    show_chooser(None, None, true, cx);
}

fn show_chooser(data: Option<StartData>, problem: Option<String>, to_join: bool, cx: &mut App) {
    let program = cx.global::<Application>();
    if let Some((window, view)) = program.start.clone() {
        let has_project = program.project.is_some();
        let _ = window.update(cx, |view, window, cx| {
            view.set_project_open(has_project, cx);
            if to_join {
                view.show_join(window, cx);
            }
            window.activate_window();
        });
        if let Some(problem) = problem {
            view.update(cx, |view, cx| view.set_error(problem, cx));
        }
        return;
    }
    let program = cx.global_mut::<Application>();
    if program.is_opening() {
        if data.is_none() && problem.is_none() {
            program.pending_open = Some(PendingOpen::Chooser { to_join });
        }
        return;
    }
    program.is_busy = true;
    let store = program.store.clone();
    let folder = store.projects.clone();
    cx.spawn(async move |cx| {
        let data = match data {
            Some(data) => Ok(data),
            None => {
                cx.background_spawn(async move { store.start_data(None) })
                    .await
            }
        };
        let (data, problem) = match data {
            Ok(data) => (data, problem),
            // Without the list one can still make a project, or choose one.
            Err(error) => {
                let problem = match problem {
                    Some(problem) if problem != error => format!("{problem} {error}"),
                    _ => error,
                };
                (StartData::without_recents(folder), Some(problem))
            }
        };
        let opening = cx.update(|cx| open_start(data, problem, to_join, cx));
        let opened = opening.await;
        cx.update(|cx| {
            let view = opened.and_then(|window| Ok((window, window.entity(cx)?)));
            let program = cx.global_mut::<Application>();
            program.is_busy = false;
            match view {
                Ok(start) => {
                    program.start = Some(start);
                    updates::welcome(cx);
                }
                Err(error) => {
                    eprintln!("Moss could not open its window. {error}");
                    // Without a menu bar, nobody could end it.
                    #[cfg(not(target_os = "macos"))]
                    if cx.windows().is_empty() {
                        std::process::exit(1);
                    }
                }
            }
        });
    })
    .detach();
}

fn open_start(
    data: StartData,
    problem: Option<String>,
    to_join: bool,
    cx: &mut App,
) -> gpui::Task<gpui::Result<WindowHandle<StartWindow>>> {
    let program = cx.global::<Application>();
    let has_project = program.project.is_some();
    let profile = program.profile.clone();
    let options = WindowOptions {
        window_bounds: Some(interface_size::centered(START_WINDOW, cx)),
        window_min_size: Some(MIN_START_WINDOW),
        // Its toolbar is in the title bar of a Mac. On Windows it would replace the title bar
        // together with the button that closes the window.
        titlebar: Some(TitlebarOptions {
            title: Some(start_title(cx).into()),
            appears_transparent: cfg!(target_os = "macos"),
            traffic_light_position: Some(window_buttons(start_window::BUTTONS, cx)),
        }),
        // Otherwise macOS 27 waits for a second click before it passes one on.
        app_owns_titlebar_drag: true,
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        #[cfg(all(target_os = "linux", not(test)))]
        check_first_window(window, cx);
        macos::colour_title_bar(window, theme::bar());
        let start = cx.new(|cx| {
            StartWindow::new(data, has_project, window, cx).with_profile(profile, window, cx)
        });
        if to_join {
            start.update(cx, |start, cx| start.show_join(window, cx));
        }
        cx.subscribe(&start, |_, event: &StartEvent, cx| {
            let event = event.clone();
            // Opening a project may close the window that has just said this.
            cx.defer(|cx| perform_event(event, false, cx));
        })
        .detach();
        window.on_window_should_close(cx, |_, cx| {
            cx.defer(|cx| perform(StartEvent::Close, cx));
            false
        });
        let notice = cx
            .global_mut::<Application>()
            .profile_notice
            .take()
            .map(|notice| words::say(&notice));
        let problem = match (problem, notice) {
            (Some(problem), Some(notice)) => Some(format!("{problem} {notice}")),
            (problem, notice) => problem.or(notice),
        };
        if let Some(problem) = problem {
            start.update(cx, |start, cx| start.set_error(problem, cx));
        }
        start
    })
}

/// Whichever window opens first shows whether this desktop can draw Moss.
#[cfg(all(target_os = "linux", not(test)))]
fn check_first_window(window: &gpui::Window, cx: &App) {
    // Hidden scripted runs draw without a GPU on purpose.
    #[cfg(feature = "drive")]
    if cx.has_global::<crate::drive::Hidden>() {
        return;
    }
    #[cfg(not(feature = "drive"))]
    let _ = cx;
    macos::require_vulkan_gpu(window);
}

fn close_start(cx: &mut App) {
    if let Some((window, _)) = cx.global_mut::<Application>().start.take() {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
}

/// Carries out what was chosen in the start window, in the File menu or in the
/// Finder.
pub fn perform(event: StartEvent, cx: &mut App) {
    perform_event(event, true, cx);
}

fn perform_event(event: StartEvent, queue_if_busy: bool, cx: &mut App) {
    if cx.global::<Application>().is_opening()
        && matches!(
            event,
            StartEvent::OpenPanel
                | StartEvent::New { .. }
                | StartEvent::FromTemplate { .. }
                | StartEvent::Open { .. }
                | StartEvent::Join { .. }
                | StartEvent::OpenSession { .. }
        )
    {
        if queue_if_busy {
            cx.global_mut::<Application>().pending_open = Some(PendingOpen::Project(event));
        }
        return;
    }
    if let Some((_, view)) = cx.global::<Application>().start.clone() {
        view.update(cx, |view, cx| view.begin(&event, cx));
    }
    match event {
        StartEvent::Close => {
            let program = cx.global_mut::<Application>();
            program.open_nothing();
            if program.project.is_none() && !program.is_busy {
                return ask_to_end(Leaving::Quit, cx, end);
            }
            close_start(cx);
        }
        StartEvent::OpenPanel => {
            let paths = file_dialogs::open(Wanted::Project, cx);
            cx.spawn(async move |cx| {
                let paths = paths.await;
                cx.update(|cx| match paths {
                    Ok(mut paths) => {
                        if let Some(path) = paths.pop() {
                            perform(StartEvent::Open { path }, cx);
                        }
                    }
                    Err(problem) => tell(problem, cx),
                });
            })
            .detach();
        }
        StartEvent::FromTemplate {
            template,
            folder,
            name,
        } => prepare_template(template, folder, name, cx),
        StartEvent::New { .. }
        | StartEvent::Open { .. }
        | StartEvent::OpenSession { left: false, .. }
        | StartEvent::Join { .. } => {
            check_on_worker(
                move || {
                    let checked = check(&event);
                    (event, checked)
                },
                |(event, checked), cx| match checked {
                    Ok(log_file_id) => open_project(event, log_file_id, cx),
                    Err(problem) if matches!(event, StartEvent::OpenSession { .. }) => {
                        show_session_error(problem, cx);
                    }
                    Err(problem) => tell(problem, cx),
                },
                cx,
            );
        }
        StartEvent::OpenSession { left: true, .. } => open_project(event, None, cx),
        StartEvent::TrashTemplate(ref template) => {
            let name = &template.name;
            let question = t!("Move the template “{name}” to the Trash?", name);
            let detail = t!("Projects that began with it stay as they are.");
            let buttons = &[n!("Move to Trash"), n!("Cancel")];
            let answer = ask(&question, detail, buttons, cx);
            cx.spawn(async move |cx| {
                if answer.await == Some(0) {
                    cx.update(|cx| change_start(event, cx));
                }
            })
            .detach();
        }
        StartEvent::TrashProject { ref path, ref id } => {
            let store = cx.global::<Application>().store.clone();
            let (name, path, id) = (projects::name_of(path), path.clone(), id.clone());
            let look = move || {
                let (store, path, id) = (store.clone(), path.clone(), id.clone());
                async move { store.before_trash(&path, id.as_deref()) }
            };
            cx.spawn(async move |cx| {
                let mut told = None;
                loop {
                    let others = match cx.background_spawn(look()).await {
                        Ok(others) => others,
                        Err(problem) => return cx.update(|cx| tell_about_list(problem, cx)),
                    };
                    // Another Moss can have worked on it while the question waited.
                    if told == Some(others) {
                        return cx.update(|cx| change_start(event, cx));
                    }
                    let answer = cx.update(|cx| ask_before_trash(&name, others, cx));
                    if answer.await != Some(0) {
                        return;
                    }
                    told = Some(others);
                }
            })
            .detach();
        }
        StartEvent::ChooseFolder
        | StartEvent::Forget { .. }
        | StartEvent::ReopenLast(_)
        | StartEvent::RenameTemplate { .. } => change_start(event, cx),
    }
}

fn ask_before_trash(name: &str, others: Option<Others>, cx: &mut App) -> Task<Option<usize>> {
    let question = t!("Move the project “{name}” to the Trash?", name);
    let buttons = &[n!("Move to Trash"), n!("Cancel")];
    ask(&question, &detail_before_trash(others), buttons, cx)
}

/// What could be lost comes first.
fn detail_before_trash(others: Option<Others>) -> String {
    let warning = others.and_then(|it| match it.sent {
        _ if it.is_alone && it.is_host => None,
        Sent::NotAll => Some(t!(
            "Some changes or files in this copy may not have been sent yet. If so, only you have \
             them."
        )),
        Sent::Unknown => Some(t!(
            "Moss cannot tell whether the others have all changes and files of this copy."
        )),
        Sent::All => None,
    });
    let alone = others.filter(|it| it.is_alone).map(|it| match () {
        () if it.is_host => t!("Nobody else has joined this project. Only you have it."),
        () if it.on_server => t!(
            "Moss knows of nobody else who has this project. The server keeps a copy. Unless that \
             is in the session list, only the invitation opens it, so copy the invitation first."
        ),
        // Somebody else may share it, or its invitation is gone.
        () => t!("Moss knows of nobody else who has this project."),
    });
    let recordings =
        t!("All its recordings go with it. Until you empty the Trash, you can put it back.");
    let copies = others.filter(|it| !it.is_alone).map(|it| match () {
        () if it.is_host => t!("The others keep their copies. Moss keeps its shared copy too."),
        () if it.on_server => {
            t!("The copies of the others and the one on the server stay as they are.")
        }
        () => t!("The copies of the others stay as they are."),
    });
    let lines = [warning, alone, Some(recordings), copies];
    let lines: Vec<_> = lines.into_iter().flatten().collect();
    lines.join("\n\n")
}

/// The list may be older than what is wrong.
fn tell_about_list(problem: String, cx: &mut App) {
    if let Some((_, view)) = cx.global::<Application>().start.clone() {
        view.update(cx, |view, cx| {
            view.set_error(problem, cx);
            view.look_for_songs(cx);
        });
    }
}

/// Shows a problem where the user is: in the start window, or else in the project.
fn tell(problem: String, cx: &mut App) {
    let program = cx.global::<Application>();
    match (&program.start, &program.project) {
        (None, Some((_, workspace))) => {
            let workspace = workspace.clone();
            workspace.update(cx, |w, cx| w.complain(problem, cx));
        }
        _ => show_start(Some(problem), cx),
    }
}

/// Says there what Moss does, or has done.
fn note(text: String, cx: &mut App) {
    let program = cx.global::<Application>();
    if let Some((_, view)) = program.start.clone() {
        view.update(cx, |view, cx| view.set_note(words::say(&text), cx));
    } else if let Some((_, workspace)) = program.project.clone() {
        workspace.update(cx, |w, cx| {
            w.notices.tell(text);
            cx.notify();
        });
    }
}

fn check_on_worker<T: Send + 'static>(
    check: impl FnOnce() -> T + Send + 'static,
    then: impl FnOnce(T, &mut App) + 'static,
    cx: &mut App,
) {
    let task = cx.spawn(async move |cx| {
        let result = cx.background_spawn(async move { check() }).await;
        // Give a question about the open project time to be answered. A question in the
        // chooser alone goes away when the new project opens.
        while cx.update(|cx| project(cx).is_some() && is_asking(cx)) {
            cx.background_executor().timer(REQUESTS_INTERVAL).await;
        }
        cx.update(|cx| {
            cx.global_mut::<Application>().checking = None;
            then(result, cx);
        });
    });
    cx.global_mut::<Application>().checking = Some(task);
}

/// Finds the usual mistakes before the open project is closed for nothing.
fn check(event: &StartEvent) -> Result<Option<FileId>, String> {
    match event {
        StartEvent::New { folder, name } | StartEvent::Join { folder, name, .. } => {
            ProjectStore::destination(folder, name).map(|_| None)
        }
        StartEvent::Open { path }
        | StartEvent::OpenSession {
            path, left: false, ..
        } => {
            if let StartEvent::OpenSession { invite, .. } = event {
                SharedCopy::check(path, invite, false)
                    .map_err(|error| words::say(&error.to_string()))?;
            }
            match ProjectFolder::log_file_id_at(path) {
                Ok(id) => Ok(Some(id)),
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    let name = path.file_name().unwrap_or(path.as_os_str()).display();
                    Err(t!(
                        "“{name}” is not a Moss project. Choose a folder that ends in .moss.",
                        name
                    ))
                }
                Err(error) => {
                    let error = words::say(&error.to_string());
                    Err(t!(
                        "Moss couldn’t check {path}. Choose another folder. {error}",
                        path = path.display(),
                        error
                    ))
                }
            }
        }
        _ => Ok(None),
    }
}

/// Where a project is that has left the list. Join does not find each shared one without it.
fn place_of_forgotten(path: &Path, open: Option<&Path>, store: &ProjectStore) -> Option<String> {
    let is_open =
        open.is_some_and(|it| projects::real_path(it).is_ok_and(|it| it.as_path() == path));
    let folder = path
        .parent()
        .filter(|_| !is_open && store.recent_is_available(path))?;
    let name = projects::short(&projects::name_of(path));
    let folder = start_window::shown(folder);
    Some(t!(
        "“{name}” is off the list, but not deleted. Open it again from {folder}.",
        name,
        folder
    ))
}

/// For the lists and choices inside the start window.
fn change_start(event: StartEvent, cx: &mut App) {
    let program = cx.global::<Application>();
    let Some((window, view)) = program.start.clone() else {
        return;
    };
    // The handle that knows its view would hold it while the outcome changes it.
    let window = AnyWindowHandle::from(window);
    let folder = view.read(cx).folder().to_owned();
    let setup = program.setup(cx);
    let store = program.store.clone();
    let outcome = projects::start_event(&store, &event, Some(folder), setup, cx);
    cx.spawn(async move |cx| {
        let outcome = outcome.await;
        let place = match (&event, &outcome) {
            (StartEvent::Forget { path }, Ok(_)) => {
                let path = path.clone();
                let open = cx.update(|cx| project(cx).and_then(|it| it.read(cx).session().path()));
                cx.background_spawn(
                    async move { place_of_forgotten(&path, open.as_deref(), &store) },
                )
                .await
            }
            _ => None,
        };
        cx.update(|cx| {
            // The window may have been closed meanwhile.
            let _ = window.update(cx, |_, window, cx| match outcome {
                Ok(outcome) => {
                    outcome.apply(&view, window, cx);
                    if let Some(place) = place {
                        view.update(cx, |view, cx| view.set_note(place, cx));
                    }
                }
                Err(problem) => tell_about_list(problem, cx),
            });
            refresh_recent(cx);
        });
    })
    .detach();
}

fn set_menus(menus: Vec<Menu>, cx: &App) {
    cx.set_menus(menus);
    let windows = t!("Window");
    if windows != "Window" {
        macos::list_windows_in(windows);
    }
}

/// The menus, with File > Open Recent and New from Template.
pub fn refresh_recent(cx: &mut App) {
    let store = cx.global::<Application>().store.clone();
    let lists = cx.background_spawn(async move {
        let templates = Template::all(&store.profile);
        let can_trash = store.can_trash_templates();
        (store.start_data(None), templates, can_trash)
    });
    cx.spawn(async move |cx| {
        let (data, templates, can_trash) = lists.await;
        cx.update(|cx| {
            let program = cx.global_mut::<Application>();
            // The start window says what is wrong with the list. The other menus still change.
            if let Ok(data) = data {
                let there = data.recents.into_iter().filter(|recent| !recent.missing);
                program.recent = there.map(|recent| recent.path).collect();
            }
            program.templates = templates.clone();
            let start = program.start.as_ref().map(|start| start.1.clone());
            refresh_menus(cx);
            if let Some(start) = start {
                start.update(cx, |start, cx| {
                    start.set_templates(templates, can_trash, cx)
                });
            }
        });
    })
    .detach();
}

/// See [`ProjectStore::waits_for_recents`].
pub fn waits_for_recents(cx: &App) -> bool {
    (cx.try_global::<Application>()).is_some_and(|program| program.store.waits_for_recents())
}

/// What the start window shows, as it is now.
pub fn start_data(cx: &App) -> Option<gpui::Task<Result<StartData, String>>> {
    let store = cx.try_global::<Application>()?.store.clone();
    Some(cx.background_spawn(async move { store.start_data(None) }))
}

/// Puts the project at the top of the recent ones.
pub fn remember(session: &Session, cx: &App) {
    let Some(program) = cx.try_global::<Application>() else {
        return;
    };
    let remembered = projects::remember(&program.store, session, cx);
    cx.spawn(async move |cx| {
        // Only the list would be out of date. The project itself is safe.
        let _ = remembered.await;
        cx.update(refresh_recent);
    })
    .detach();
}

pub fn save_project_as(
    document: Entity<Workspace>,
    path: &Path,
    without: &BTreeSet<FileHash>,
    cx: &mut App,
) {
    if project(cx) != Some(&document) || cx.global::<Application>().is_opening() {
        return;
    }
    let write = document.update(cx, |w, cx| {
        w.change(cx, |session| {
            let shared_as = session.shared_as();
            let write = session.prepare_save_as(path, without);
            write.map(|write| (write, shared_as))
        })
    });
    let Some((write, shared_as)) = write else {
        return;
    };
    let (path, without) = (path.to_owned(), without.clone());
    cx.global_mut::<Application>().copying = Some(SavingAs::default());
    document.update(cx, |w, cx| {
        w.saving_as = true;
        cx.notify();
    });
    cx.spawn(async move |cx| {
        let written = cx.background_spawn(async move { write() }).await;
        let saved = match written {
            Ok(mut copy) => {
                let finish = |w: &mut Workspace, cx: &mut Context<Workspace>| {
                    (!w.is_closed()).then(|| w.change(cx, |s| s.finish_save_as(&mut copy)))?
                };
                let saved = cx.update(|cx| document.update(cx, finish));
                // It makes room for the next one.
                cx.background_spawn(async move { drop(copy) }).await;
                let again = |w: &mut Workspace, cx: &mut Context<Workspace>| {
                    // Somebody has edited the song meanwhile, and can go on with that for ever.
                    let save =
                        |s: &mut Session| s.save_as_without(&path, &without, shared_as.as_ref());
                    (!w.is_closed()).then(|| w.change(cx, save))?
                };
                let saved = match saved {
                    Some(false) => cx.update(|cx| document.update(cx, again)).is_some(),
                    saved => saved.is_some(),
                };
                if saved {
                    cx.update(|cx| remember(document.read(cx).session(), cx));
                }
                saved
            }
            Err(problem) => {
                cx.update(|cx| {
                    if !document.read(cx).is_closed() {
                        document.update(cx, |w, cx| w.complain(problem, cx));
                    }
                });
                false
            }
        };
        cx.update(|cx| {
            document.update(cx, |w, cx| {
                w.saving_as = false;
                cx.notify();
            });
            let program = cx.global_mut::<Application>();
            let copying = program.copying.take().unwrap();
            if !saved {
                program.pending_open = None;
            } else if let Some(then) = copying.after {
                then(cx);
            }
        });
    })
    .detach();
}

fn after_save_as(cx: &mut App, then: impl FnOnce(&mut App) + 'static) -> bool {
    let Some(copying) = cx.global_mut::<Application>().copying.as_mut() else {
        return false;
    };
    copying.after = Some(Box::new(then));
    true
}

// ---- templates -----------------------------------------------------------------

/// How often a copy that waits for files looks whether they are here.
pub const FILES_EVERY: Duration = Duration::from_millis(500);

/// File > New from Template: where New… would make a project, and with the same name.
pub fn new_from_template(template: Template, cx: &mut App) {
    let program = cx.global_mut::<Application>();
    if program.is_opening() {
        program.pending_open = Some(PendingOpen::Template(template));
        return;
    }
    let folder = program.store.projects.clone();
    let origin = TemplateOrigin::current(cx);
    check_on_worker(
        move || StartData::in_folder(Vec::new(), folder),
        move |place, cx| {
            if !origin.is_current(cx) {
                return;
            }
            match place {
                Ok(place) => perform(
                    StartEvent::FromTemplate {
                        template,
                        folder: place.default_folder,
                        name: place.suggested_name,
                    },
                    cx,
                ),
                Err(error) => {
                    let error = words::say(&error.to_string());
                    tell(t!("Choose another project folder. {error}", error), cx);
                }
            }
        },
        cx,
    );
}

/// Opens their folder, also before there is one of them.
pub fn show_templates(cx: &mut App) {
    let folder = Template::folder(&cx.global::<Application>().store.profile);
    match std::fs::create_dir_all(&folder) {
        Ok(()) => cx.open_with_system(&folder),
        Err(error) => {
            let problem = t!(
                "Moss could not make the folder for templates. {error}",
                error
            );
            cx.defer(|cx| tell(problem, cx));
        }
    }
}

/// Somebody may have changed their folder, for example in the Finder.
pub fn look_for_templates(cx: &mut App) {
    let Some(program) = cx.try_global::<Application>() else {
        return;
    };
    let profile = program.store.profile.clone();
    let templates = cx.background_spawn(async move { Template::all(&profile) });
    cx.spawn(async move |cx| {
        let templates = templates.await;
        cx.update(|cx| {
            if cx.global::<Application>().templates != templates {
                refresh_recent(cx);
            }
        });
    })
    .detach();
}

/// Writes it while `document` goes on, and says there when it is done. With `wait`, the files
/// of the others come first. An older copy that still waits for them gives up.
pub fn save_template(
    mut copy: TemplateCopy,
    replace: bool,
    wait: bool,
    document: Entity<Workspace>,
    cx: &mut App,
) {
    copy.choose();
    let (name, lost_settings) = (copy.name().to_owned(), copy.lost_settings.clone());
    cx.global_mut::<Application>().saving.push(name.clone());
    cx.spawn(async move |cx| {
        let ready = if wait {
            wait_for_template(&copy, &document, cx).await
        } else {
            Ok(true)
        };
        let saved = match ready {
            _ if copy.is_outdated() => None,
            Ok(false) => None,
            Ok(true) => {
                cx.update(|cx| {
                    document.update(cx, |w, cx| {
                        w.templates_writing += 1;
                        cx.notify();
                    });
                });
                let written = cx.background_spawn(async move { copy.write(replace) });
                let saved = written.await.transpose();
                cx.update(|cx| {
                    document.update(cx, |w, cx| {
                        w.templates_writing -= 1;
                        cx.notify();
                    });
                });
                saved.map(|result| result.map_err(|error| words::say(&error.to_string())))
            }
            Err(why) => Some(Err(t!(
                "The template “{name}” was not saved. {why}",
                name,
                why
            ))),
        };
        cx.update(|cx| {
            let saving = &mut cx.global_mut::<Application>().saving;
            if let Some(place) = saving.iter().position(|it| *it == name) {
                saving.remove(place);
            }
            look_for_templates(cx);
        });
        let Some(saved) = saved else { return };
        // Between two windows, nobody would see it.
        while cx.update(|cx| front_window(cx).is_none()) {
            cx.background_executor().timer(FILES_EVERY).await;
        }
        cx.update(|cx| {
            let is_closed = document.read(cx).is_closed();
            match saved {
                Ok(_) => {
                    let told = n!("Saved the template “{name}”.", name = name);
                    let told = with_lost_settings(told, &lost_settings);
                    if is_closed {
                        note(told, cx);
                    } else {
                        document.update(cx, |w, cx| {
                            w.notices.tell(told);
                            cx.notify();
                        });
                    }
                }
                Err(problem) if is_closed => tell(problem, cx),
                Err(problem) => document.update(cx, |w, cx| w.complain(problem, cx)),
            }
        });
    })
    .detach();
}

/// The template is saved, but it has older settings of these plug-ins.
pub fn with_lost_settings(told: String, lost: &str) -> String {
    match lost {
        "" => told,
        _ => format!("{told} {lost}"),
    }
}

async fn wait_for_template(
    copy: &TemplateCopy,
    document: &Entity<Workspace>,
    cx: &mut AsyncApp,
) -> Result<bool, String> {
    let mut patience = Patience::new();
    loop {
        cx.background_executor().timer(FILES_EVERY).await;
        if copy.is_outdated() {
            return Ok(false);
        }
        let check = copy.check_missing();
        let missing = cx.background_spawn(async move { check() }).await;
        if copy.is_outdated() {
            return Ok(false);
        }
        let missing = missing.map_err(|error| words::say(&error.to_string()))?;
        if missing.is_empty() {
            return Ok(true);
        }
        let answer = cx.update(|cx| -> Result<_, String> {
            let workspace = document.read(cx);
            if workspace.is_closed() {
                return Err(
                    t!("The project was closed before all files of the others were here.").into(),
                );
            }
            let session = workspace.session();
            if !session.can_complete(copy) {
                return Err(t!("Not all files of the others can arrive any more. \
                     Save it again to go without them.")
                .into());
            }
            let stalled = patience.ends(&missing, session.received_files());
            if !stalled || session.transport().recording || is_asking(cx) {
                return Ok(None);
            }
            let program = cx.global::<Application>();
            let Some((window, open)) = &program.project else {
                return Ok(None);
            };
            if open != document || program.start.is_some() || program.is_opening() {
                return Ok(None);
            }
            let window = *window;
            let answer = window.update(cx, |_, window, cx| {
                (!file_dialogs::is_asking(window, cx) && !window.has_active_prompt()).then(|| {
                    missing_files::ask_again(
                        missing.len(),
                        missing_files::template_detail(),
                        window,
                        cx,
                    )
                })
            });
            let Ok(Some(answer)) = answer else {
                return Ok(None);
            };
            let window = window.into();
            cx.global_mut::<Application>().asking = Some(window);
            Ok(Some((window, answer)))
        })?;
        if let Some((window, answer)) = answer {
            let answer = answer.await;
            cx.update(|cx| {
                let asking = &mut cx.global_mut::<Application>().asking;
                if *asking == Some(window) {
                    *asking = None;
                }
            });
            match answer {
                Some(0) => patience.wait_longer(),
                Some(1) => return Ok(true),
                _ => return Ok(false),
            }
        }
    }
}

// ---- the project ---------------------------------------------------------------

fn open_project(event: StartEvent, log_file_id: Option<FileId>, cx: &mut App) {
    if let Some(open) = project(cx) {
        let session = open.read(cx).session();
        let same_folder = session
            .editor()
            .folder()
            .filter(|folder| Some(folder.log_file_id()) == log_file_id);
        let is_same = match (&event, same_folder) {
            (StartEvent::Open { .. }, Some(_)) => true,
            (
                StartEvent::OpenSession {
                    invite,
                    left: false,
                    ..
                },
                Some(folder),
            ) => {
                let same_invite = folder
                    .local()
                    .invite
                    .as_deref()
                    .is_some_and(|saved| saved.eq_ignore_ascii_case(&invite.to_string()));
                if !same_invite {
                    let problem = t!("Sharing has changed. Choose a session again.").to_owned();
                    return show_session_error(problem, cx);
                }
                true
            }
            (StartEvent::Join { invite, .. }, _) => {
                // Closing our own project to join it would stop the server we need.
                session.sharing().invite.as_deref() == Some(invite.trim())
            }
            _ => false,
        };
        if is_same {
            close_start(cx);
            return activate_project(cx);
        }
        if let StartEvent::Open { path } = event {
            let open = open.clone();
            return check_leaving(Leaving::Close, None, cx, |approved, cx| {
                prepare_replacement(path, open, approved, cx);
            });
        }
        ask_to_leave(Leaving::Close, cx, |cx| {
            replace_project(Replacement::Event(event), cx);
        });
    } else {
        replace_project(Replacement::Event(event), cx);
    }
}

/// Another song can be locked by another copy of Moss, or damaged. So this one goes on until
/// the next one is there.
fn prepare_replacement(
    path: PathBuf,
    open: Entity<Workspace>,
    approved: Option<LeaveQuestion>,
    cx: &mut App,
) {
    let from = open.read(cx).session().path();
    let me = cx.global::<Application>().profile.me().clone();
    check_on_worker(
        move || ProjectStore::open(&path, me),
        move |prepared, cx| {
            // Save As can keep the window and put another project in it.
            if project(cx) != Some(&open) || open.read(cx).session().path() != from {
                return;
            }
            match prepared {
                Ok(next) => check_leaving(Leaving::Close, approved, cx, |_, cx| {
                    replace_project(Replacement::Prepared(Box::new(next)), cx);
                }),
                Err(problem) => tell(problem, cx),
            }
        },
        cx,
    );
}

enum Replacement {
    Event(StartEvent),
    /// It is open and locked already.
    Prepared(Box<(Editor, Option<String>)>),
    Template {
        prepared: Box<PreparedTemplate>,
        path: PathBuf,
        progress: String,
    },
}

/// Save As and switching alternatives can leave the same window open.
#[derive(PartialEq)]
struct TemplateOrigin {
    project: Option<(Entity<Workspace>, Option<FileId>, ChangeId)>,
    chooser: Option<AnyWindowHandle>,
}

impl TemplateOrigin {
    fn current(cx: &App) -> Self {
        let project = project(cx).map(|open| {
            let editor = open.read(cx).session().editor();
            let log = editor.folder().map(ProjectFolder::log_file_id);
            (open.clone(), log, editor.alternative())
        });
        let chooser = cx
            .global::<Application>()
            .start
            .as_ref()
            .map(|(window, _)| AnyWindowHandle::from(*window));
        Self { project, chooser }
    }

    fn is_current(&self, cx: &App) -> bool {
        *self == Self::current(cx)
    }
}

fn prepare_template(template: Template, folder: PathBuf, name: String, cx: &mut App) {
    let origin = TemplateOrigin::current(cx);
    let open_lock = project(cx)
        .and_then(|open| open.read(cx).session().editor().folder())
        .map(ProjectFolder::open_lock);
    let me = cx.global::<Application>().profile.me().clone();
    check_on_worker(
        move || {
            let path = ProjectStore::destination(&folder, &name)?;
            let progress = t!(
                "Making “{name}” from the template “{template}”…",
                name,
                template = &template.name
            );
            let prepared = template
                .prepare_begin(me, open_lock)
                .map_err(projects::sentence)?;
            Ok(Replacement::Template {
                prepared: Box::new(prepared),
                path,
                progress,
            })
        },
        move |checked, cx| {
            if !origin.is_current(cx) {
                return;
            }
            let next = match checked {
                Ok(next) => next,
                Err(problem) => return tell(problem, cx),
            };
            let window = cx.global::<Application>().project.as_ref().map(|it| it.0);
            let Some(window) = window else {
                return replace_project(next, cx);
            };
            let asking = window
                .update(cx, |_, window, cx| {
                    file_dialogs::is_asking(window, cx) || window.has_active_prompt()
                })
                .unwrap_or(true);
            if !asking {
                ask_to_leave(Leaving::Close, cx, move |cx| {
                    if origin.is_current(cx) && !cx.global::<Application>().is_opening() {
                        replace_project(next, cx);
                    }
                });
            }
        },
        cx,
    );
}

fn replace_project(next: Replacement, cx: &mut App) {
    if std::mem::replace(&mut cx.global_mut::<Application>().is_busy, true) {
        return;
    }
    let lost = match close_window(cx) {
        Ok(lost) => lost,
        Err(problem) => {
            cx.global_mut::<Application>().is_busy = false;
            return show_start(Some(problem), cx);
        }
    };
    if let Replacement::Template { progress, .. } = &next {
        note(progress.clone(), cx);
    }
    let program = cx.global::<Application>();
    let setup = program.setup(cx);
    let from_sessions = matches!(next, Replacement::Event(StartEvent::OpenSession { .. }));
    let outcome = match next {
        Replacement::Event(event) => projects::start_event(&program.store, &event, None, setup, cx),
        Replacement::Prepared(opened) => {
            let store = program.store.clone();
            cx.spawn(async move |cx| projects::start_open(store, *opened, setup, cx).await)
        }
        Replacement::Template { prepared, path, .. } => {
            let store = program.store.clone();
            let editor = cx
                .background_spawn(async move { prepared.begin(&path).map_err(projects::sentence) });
            cx.spawn(async move |cx| {
                projects::start_open(store, (editor.await?, None), setup, cx).await
            })
        }
    };
    cx.spawn(async move |cx| {
        let outcome = outcome.await.map_err(|problem| match &lost {
            Some(lost) => format!("{problem} {lost}"),
            None => problem,
        });
        cx.update(|cx| {
            cx.global_mut::<Application>().is_busy = false;
            match outcome {
                Ok(Outcome::Opened {
                    session,
                    mut notices,
                }) => {
                    notices.extend(lost);
                    show(*session, notices, cx);
                }
                Ok(_) => {}
                Err(problem) if from_sessions => show_session_error(problem, cx),
                Err(problem) => show_start(Some(problem), cx),
            }
        });
    })
    .detach();
}

fn show_session_error(problem: String, cx: &mut App) {
    // Refresh both the local identities and the server lists.
    close_start(cx);
    show_chooser(None, Some(problem), true, cx);
}

fn refresh_menus(cx: &App) {
    let program = cx.global::<Application>();
    let menus = commands::app_menus(
        &program.recent,
        &program.templates,
        &program.alternatives,
        updates::ready(cx),
        commands::Overlapping::of(program.settings.read(cx)),
    );
    set_menus(menus, cx);
}

fn show_demo(cx: &mut App) {
    let program = cx.global::<Application>();
    let editor = demo::editor(program.args.clips, DEMO_SEED);
    match Session::with_editor(editor, program.setup(cx)) {
        Ok(session) => show(session, Vec::new(), cx),
        Err(error) => show_start(Some(words::say(&error.to_string())), cx),
    }
}

/// Opens the window of a project. The start window goes away.
fn show(session: Session, mut notices: Vec<String>, cx: &mut App) {
    notices.extend(updates::take_news(cx));
    #[cfg(feature = "drive")]
    let session = crate::drive::without_microphone(session, cx);
    let program = cx.global_mut::<Application>();
    program.is_busy = true;
    let args = program.args.clone();
    let (library, devices) = (program.library.clone(), program.devices.clone());
    let title = title_with(program.name(), &song_title(&session));
    let saved =
        SavedWindow::read(session.window_state()).map(|w| w.with_extra(session.window_extra()));
    let placement = saved.as_ref().and_then(|saved| {
        let bounds = saved.bounds?;
        let displays = cx.displays().into_iter().map(|d| {
            let uuid = saved
                .display
                .and_then(|_| d.uuid().ok())
                .map(|uuid| uuid.into_bytes());
            (d.id(), uuid, d.bounds(), d.visible_bounds())
        });
        place(bounds, saved.display, displays, &interface_size::of(cx))
    });
    let (window_bounds, display_id) = match placement {
        Some((bounds, display)) => (bounds, Some(display)),
        None => (interface_size::centered(WINDOW, cx), None),
    };
    let options = WindowOptions {
        window_bounds: Some(window_bounds),
        display_id,
        titlebar: Some(title_bar(title, window_buttons(BUTTONS, cx))),
        // Otherwise macOS 27 waits for a second click before it passes one on.
        app_owns_titlebar_drag: true,
        window_min_size: Some(MIN_WINDOW),
        // GPUI otherwise slows a window without focus to 30 fps, and this one
        // loses focus whenever a plugin editor is used.
        inactive_frame_interval: None,
        ..Default::default()
    };
    let opening = cx.open_window(options, move |window, cx| {
        #[cfg(all(target_os = "linux", not(test)))]
        check_first_window(window, cx);
        macos::colour_title_bar(window, theme::bar());
        macos::draw_loop_pointer();
        notices.extend(cx.global_mut::<Application>().profile_notice.take());
        let is_demo = session.path().is_none();
        let document = cx.new(|_| {
            let mut workspace = match is_demo {
                true => Workspace::demo(session),
                false => Workspace::new(session),
            };
            for notice in notices {
                workspace.notices.tell(notice);
            }
            workspace
        });
        devices.attach(&document);
        window.on_window_should_close(cx, |_, cx| {
            cx.defer(close_project);
            false
        });
        #[cfg(feature = "capture")]
        if let Some((path, after)) = args.capture.clone() {
            crate::capture(path, after, window, cx);
        }
        let bench = args.bench.then(|| Bench::new(None));
        cx.new(|cx| {
            let mut shell = ProjectWindow::new(document, &library, saved, bench, window, cx);
            shell
                .document
                .update(cx, |w, _| w.agents.attach(&shell.roll, &shell.timeline));
            if args.play {
                shell.play_or_stop(cx);
            }
            shell
        })
    });
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| {
            let opened = opened.and_then(|window| {
                let document = window.read(cx)?.document.clone();
                Ok((window, document))
            });
            let program = cx.global_mut::<Application>();
            program.is_busy = false;
            match opened {
                Ok(project) => {
                    let workspace = project.1.clone();
                    program.project = Some(project);
                    show_alternatives(&workspace, cx);
                }
                Err(error) => {
                    let problem = window_open_failed(error);
                    return show_start(Some(problem), cx);
                }
            }
            close_start(cx);
            refresh_recent(cx);
            activate_project(cx);
            updates::welcome(cx);
        });
    })
    .detach();
}

fn window_open_failed(error: impl std::fmt::Display) -> String {
    if cfg!(target_os = "macos") {
        t!("macOS could not open the window. {error}", error)
    } else {
        t!("The window could not be opened. {error}", error)
    }
}

fn activate_project(cx: &mut App) {
    if let Some((window, _)) = cx.global::<Application>().project.clone() {
        let _ = window.update(cx, |_, window, _| window.activate_window());
    }
}

/// The row with the alternatives is the title bar of a Mac, inside the content of the window. A
/// bar above it would make the window higher each time it comes back: GPUI tells the size of the
/// whole window, and takes it for that of the content.
pub(crate) fn title_bar(title: String, buttons: Point<Pixels>) -> TitlebarOptions {
    TitlebarOptions {
        title: Some(title.into()),
        appears_transparent: cfg!(target_os = "macos"),
        traffic_light_position: Some(buttons),
    }
}

/// Where the window was, unless that display is gone. It is remembered in points of the system, so
/// that it has the same place when the interface has another size.
fn place<D>(
    [x, y, width, height]: [f32; 4],
    saved_display: Option<[u8; 16]>,
    displays: impl IntoIterator<Item = (D, Option<[u8; 16]>, Bounds<Pixels>, Bounds<Pixels>)>,
    factor: &InterfaceSize,
) -> Option<(WindowBounds, D)> {
    let bounds = Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
    let title = point(bounds.center().x, bounds.top() + px(10.0));
    let mut on_screen = displays
        .into_iter()
        .filter(|(_, _, bounds, _)| bounds.contains(&title));
    let first = on_screen.next()?;
    // On macOS, the same title coordinates can fit more than one display.
    let (display, _, _, visible) = if saved_display.is_some() && first.1 != saved_display {
        on_screen
            .find(|(_, uuid, _, _)| *uuid == saved_display)
            .unwrap_or(first)
    } else {
        first
    };
    let mut bounds = bounds.map(|v| factor.to_moss(v));
    let needed = bounds.size.max(&MIN_WINDOW);
    if factor.factor() > 1.0 && needed != bounds.size {
        // It is from a time when everything needed less room.
        let screen = visible.map(|v| factor.to_moss(v));
        let last = screen.bottom_right() - point(needed.width, needed.height);
        bounds = Bounds::new(bounds.origin.min(&last).max(&screen.origin), needed);
    }
    Some((WindowBounds::Windowed(bounds), display))
}

/// File > Close, and the red button. Shows the start window instead.
pub fn close_project(cx: &mut App) {
    if after_save_as(cx, close_project) {
        return;
    }
    ask_to_leave(Leaving::Close, cx, |cx| {
        let program = cx.global_mut::<Application>();
        if program.project.is_some() && !program.is_busy {
            program.open_nothing();
            let told = close_window(cx).unwrap_or_else(Some);
            show_start(told, cx);
        }
    });
}

/// What makes Moss leave a project.
#[derive(Clone, Copy)]
pub(crate) enum Leaving {
    Close,
    Quit,
    Restart,
    SaveAs,
}

impl Leaving {
    /// The first one does it.
    fn buttons(self) -> &'static [Text] {
        match self {
            Self::Close => &[n!("Close"), n!("Cancel")],
            Self::Quit => &[n!("Quit"), n!("Cancel")],
            Self::Restart => &[n!("Restart"), n!("Cancel")],
            Self::SaveAs => &[n!("Save As"), n!("Cancel")],
        }
    }

    /// The end of the question.
    fn anyway(self) -> &'static str {
        match self {
            Self::Close => t!("Close anyway?"),
            Self::Quit => t!("Quit anyway?"),
            Self::Restart => t!("Restart anyway?"),
            Self::SaveAs => t!("Save As anyway?"),
        }
    }
}

/// Ask before disconnecting other people or interrupting a server upload.
pub(crate) fn ask_to_leave(leaving: Leaving, cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
    check_leaving(leaving, None, cx, |_, cx| then(cx));
}

type LeaveQuestion = (String, Cow<'static, str>);

/// Does not ask again what somebody has just approved.
fn check_leaving(
    leaving: Leaving,
    approved: Option<LeaveQuestion>,
    cx: &mut App,
    then: impl FnOnce(Option<LeaveQuestion>, &mut App) + 'static,
) {
    if is_asking(cx) {
        return;
    }
    let question = project(cx).cloned().and_then(|workspace| {
        workspace.update(cx, |w, _| leave_question(w.session_mut(), leaving))
    });
    if question == approved {
        return then(question, cx);
    }
    let window = cx
        .global::<Application>()
        .project
        .as_ref()
        .map(|open| open.0);
    let (Some((message, detail)), Some(window)) = (question.as_ref(), window) else {
        return then(None, cx);
    };
    let answer = window.update(cx, |_, window, cx| {
        file_dialogs::ask(message, Some(detail), leaving.buttons(), window, cx)
    });
    let Ok(answer) = answer else { return };
    after(answer, window.into(), cx, move |cx| then(question, cx));
}

/// A question goes away with its window, and macOS never says so. Nobody can answer it then.
pub(crate) fn is_asking(cx: &App) -> bool {
    let asking = cx.global::<Application>().asking;
    asking.is_some_and(|window| cx.windows().contains(&window))
}

/// Goes on with the first button. There is only one question at a time.
fn after(
    answer: Task<Option<usize>>,
    window: AnyWindowHandle,
    cx: &mut App,
    then: impl FnOnce(&mut App) + 'static,
) {
    cx.global_mut::<Application>().asking = Some(window);
    cx.spawn(async move |cx| {
        let answer = answer.await;
        cx.update(|cx| {
            cx.global_mut::<Application>().asking = None;
            if answer == Some(0) {
                then(cx);
            }
        });
    })
    .detach();
}

/// The same before Moss ends, which would also lose a template that is not written yet.
fn ask_to_end(leaving: Leaving, cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
    let name = cx.global::<Application>().saving.first();
    let (Some(name), Some(window)) = (name, front_window(cx)) else {
        return ask_to_leave(leaving, cx, then);
    };
    if is_asking(cx) {
        return;
    }
    let question = t!(
        "The template “{name}” is not saved yet. {anyway}",
        name,
        anyway = leaving.anyway()
    );
    let detail = t!(
        "Moss is still copying it or waiting for files of the others. \
         It tells you when the template is saved."
    );
    let answer = ask(&question, detail, leaving.buttons(), cx);
    after(answer, window, cx, move |cx| {
        ask_to_leave(leaving, cx, then)
    });
}

fn leave_question(session: &mut Session, leaving: Leaving) -> Option<LeaveQuestion> {
    if session.sharing().is_host {
        let detail = t!(
            "Moss connects them from this {computer}. Until you open the project again, \
             everybody works on a copy of their own. Then all changes come together.",
            computer = computer!()
        );
        return Some((who_is_left(&session.people())?, detail.into()));
    }
    let pending = session.prepare_to_disconnect()?;
    let sharing = session.sharing();
    let detail = if sharing.invite.is_none() {
        t!("Choose Share again when you reopen this project.")
    } else if matches!(
        sharing.status,
        moss_project_session::SharingStatus::Refused(_)
    ) {
        t!("The server refused the connection. Open Share to see why and reconnect.")
    } else {
        t!("Moss will resume syncing when you reopen this project and connect to the server.")
    };
    let (pending, anyway) = (words::say(&pending), leaving.anyway());
    Some((t!("{pending} {anyway}", pending, anyway), detail.into()))
}

fn who_is_left(people: &[PersonState]) -> Option<String> {
    let names: Vec<_> = people
        .iter()
        .filter(|person| person.is_online && !person.is_me)
        .map(|person| match person.name.as_str() {
            "" => t!("Somebody" as who),
            name => name,
        })
        .collect();
    Some(match names.len() {
        0 => return None,
        count @ (1 | 2) => t!(
            count,
            "{names} is still working on this project."
                | "{names} are still working on this project.",
            names = words::listed(&names)
        ),
        count => t!(
            "{names} and {more} more are still working on this project.",
            names = names[..2].join(t!(", " as list)),
            more = count - 2
        ),
    })
}

/// Closes the project, and then its window. The error says what could not be saved. Otherwise
/// the song is whole, and there can be something to say about its plug-ins. Both are in the
/// language of the window.
fn close_window(cx: &mut App) -> Result<Option<String>, String> {
    let result = close_session(cx);
    if let Some((window, _)) = cx.global_mut::<Application>().project.take() {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
    result
}

fn close_session(cx: &mut App) -> Result<Option<String>, String> {
    let Some((window, workspace)) = cx.global::<Application>().project.clone() else {
        return Ok(None);
    };
    if workspace.read(cx).is_closed() {
        return Ok(None);
    }
    // Fails if the window is gone already, and then there is nothing to keep.
    let _ = window.update(cx, |shell, window, cx| shell.put_away(window, cx));
    // The list also shows who works on it, and that is known best now.
    remember(workspace.read(cx).session(), cx);
    cx.set_global(crate::agents::Status::default());
    let result = workspace.update(cx, |workspace, _| workspace.close());
    show_alternatives(&workspace, cx);
    match result {
        Ok(told) => Ok(told.map(|told| words::say(&told))),
        Err(error) => Err(words::say(&error.to_string())),
    }
}

/// Moss > Quit, also from a plugin window.
pub fn quit(cx: &mut App) {
    if after_save_as(cx, quit) {
        return;
    }
    ask_to_end(Leaving::Quit, cx, quit_now);
}

/// Quits, and opens the same project in the new version.
pub fn update(cx: &mut App) {
    restart_as(true, cx);
}

/// Quits, and opens the same project again. Only an update changes the version.
pub fn restart(cx: &mut App) {
    restart_as(false, cx);
}

fn restart_as(is_update: bool, cx: &mut App) {
    if after_save_as(cx, move |cx| restart_as(is_update, cx)) {
        return;
    }
    ask_to_end(Leaving::Restart, cx, move |cx| {
        let path = project(cx).and_then(|workspace| workspace.read(cx).session().path());
        let options = cx.global::<Application>().args.for_restart(path);
        updates::restart_with(options, is_update, cx);
        quit_now(cx);
    });
}

pub fn quit_now(cx: &mut App) {
    let program = cx.global_mut::<Application>();
    program.open_nothing();
    let (Ok(Some(problem)) | Err(problem)) = close_session(cx) else {
        return end(cx);
    };
    let Some((window, _)) = cx.global::<Application>().project.clone() else {
        return end(cx);
    };
    let answer = window.update(cx, |_, window, cx| {
        file_dialogs::ask(&problem, None, &[n!("Quit")], window, cx)
    });
    cx.spawn(async move |cx| {
        if let Ok(answer) = answer {
            // Whatever the answer is, there is nothing left to save.
            let _ = answer.await;
        }
        cx.update(end);
    })
    .detach();
}

fn end(cx: &mut App) {
    // For a hidden script there is no macOS that ends anything.
    #[cfg(feature = "drive")]
    crate::drive::end(cx);
    cx.quit();
}

/// For when Moss cannot even start. Returns after the window was closed. `size` is what the
/// settings say, if they can be read.
pub fn explain(problem: String, size: u16) {
    const SIZE: Size<Pixels> = gpui::size(px(480.0), px(150.0));
    struct Explanation(String);
    impl gpui::Render for Explanation {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div()
                .size_full()
                .p_4()
                .flex()
                .flex_col()
                .justify_between()
                .bg(theme::panel())
                .font(widgets::font())
                .text_color(theme::text())
                .text_size(px(13.0))
                .child(self.0.clone())
                .child(
                    div().flex().justify_end().child(
                        widgets::button("explanation-quit", t!("Quit"))
                            .px_4()
                            .on_click(|_, _, cx| cx.quit()),
                    ),
                )
        }
    }
    let problem = words::say(&problem);
    let size_of_all = InterfaceSize::default();
    interface_size::application(&size_of_all)
        .with_quit_mode(gpui::QuitMode::LastWindowClosed)
        .run(move |cx| {
            size_of_all.set(interface_size::factor(size, cx));
            cx.set_global(size_of_all);
            let options = WindowOptions {
                window_bounds: Some(interface_size::centered(SIZE, cx)),
                is_resizable: false,
                titlebar: Some(TitlebarOptions {
                    title: Some("Moss".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            cx.open_window(options, |_, cx| cx.new(|_| Explanation(problem)))
                .detach_and_log_err(cx);
            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::ffi::OsString;

    use gpui::TestAppContext;

    use super::*;
    use crate::presenters::support::{LIMIT, Rig, alternatives_of_ben};
    use crate::updates::tests::Place;

    const PROFILE_NOTICE: &str = "The profile was damaged, and Moss has made a new one. In projects \
                                 that you have shared, you are now another person. The old file is \
                                 profile-1.damaged.";

    /// Moss as it is after the start, without a sound card.
    fn begin(rig: &Rig, arguments: &[&str], cx: &mut TestAppContext) -> OpenRequests {
        begin_with_store(
            rig,
            arguments,
            store_for(rig),
            OpenRequests::default(),
            None,
            cx,
        )
    }

    fn store_for(rig: &Rig) -> ProjectStore {
        ProjectStore::new(
            rig.profile.folder().to_owned(),
            rig.folder().to_owned(),
            Some(rig.folder().join("Trash")),
        )
    }

    fn begin_with_store(
        rig: &Rig,
        arguments: &[&str],
        store: ProjectStore,
        requests: OpenRequests,
        notice: Option<&str>,
        cx: &mut TestAppContext,
    ) -> OpenRequests {
        let parts = Parts {
            profile: rig.profile.clone(),
            keyboards: rig.keyboards.clone(),
            plugins: rig.plugins.clone(),
            system: Rc::default(),
            output: Output::Offline,
            store,
        };
        let args = Args::parse(arguments.iter().map(OsString::from)).unwrap();
        cx.update(|cx| {
            install(args, parts, cx);
            start(requests.clone(), notice.map(str::to_owned), cx);
        });
        cx.run_until_parked();
        requests
    }

    fn perform_and_wait(event: StartEvent, cx: &mut TestAppContext) {
        cx.update(|cx| perform(event, cx));
        cx.run_until_parked();
    }

    fn new_project(rig: &Rig, name: &str, cx: &mut TestAppContext) {
        new_project_in(rig.folder(), name, cx);
    }

    fn new_project_in(folder: &Path, name: &str, cx: &mut TestAppContext) {
        let event = StartEvent::New {
            folder: folder.to_owned(),
            name: name.into(),
        };
        perform_and_wait(event, cx);
    }

    fn open_project_name(cx: &mut TestAppContext) -> Option<String> {
        cx.update(|cx| Some(project(cx)?.read(cx).project().name().to_owned()))
    }

    /// The names in the list of the start window, if it is open.
    fn start_window(cx: &mut TestAppContext) -> Option<WindowHandle<StartWindow>> {
        cx.update(|cx| {
            cx.global::<Application>()
                .start
                .as_ref()
                .map(|start| start.0)
        })
    }

    #[test]
    fn a_window_error_names_macos_only_on_a_mac() {
        let expected = if cfg!(target_os = "macos") {
            "macOS could not open the window. No display."
        } else {
            "The window could not be opened. No display."
        };
        assert_eq!(window_open_failed("No display."), expected);
    }

    #[gpui::test]
    fn reduce_motion_follows_the_system(cx: &mut TestAppContext) {
        let system = Rc::new(Cell::new(true));
        let says = system.clone();
        cx.update(|cx| follow_reduce_motion(move || says.get(), cx));
        for is_on in [true, false, true] {
            system.set(is_on);
            cx.executor().advance_clock(MOTION_INTERVAL);
            cx.run_until_parked();
            assert_eq!(cx.update(|cx| cx.reduce_motion()), is_on);
        }
    }

    #[cfg(not(windows))]
    fn choose_size(percent: u16, cx: &mut TestAppContext) {
        cx.update(|cx| settings_window::change_settings(cx, |s| s.interface_size = percent))
            .unwrap();
        cx.run_until_parked();
    }

    /// Inside, by the title of the window. Rounded, because the factors are.
    #[cfg(not(windows))]
    fn sizes(cx: &mut TestAppContext) -> Vec<(String, f32, f32)> {
        let windows = cx.windows();
        let sizes = windows.into_iter().map(|window| {
            let of = |_, window: &mut gpui::Window, _: &mut App| {
                let size = window.viewport_size();
                let [width, height] =
                    [size.width, size.height].map(|v| (f32::from(v) * 100.0).round() / 100.0);
                (window.window_title(), width, height)
            };
            cx.update_window(window, of).unwrap()
        });
        let mut sizes: Vec<_> = sizes.collect();
        sizes.sort_by(|a, b| a.0.cmp(&b.0));
        sizes
    }

    #[cfg(not(windows))]
    #[gpui::test]
    fn a_new_size_of_the_interface_reaches_every_open_window(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &["--demo"], cx);
        cx.update(settings_window::open);
        cx.run_until_parked();
        let before = sizes(cx);
        let [song, settings] = &before[..] else {
            panic!("{before:?}")
        };
        assert_eq!((song.1, settings.1), (1440., 720.));

        choose_size(125, cx);
        let larger = sizes(cx);
        // As large on the screen, so there is less inside. The settings keep what they show.
        assert_eq!(larger[0], (song.0.clone(), 1440. / 1.25, song.2 / 1.25));
        assert_eq!(larger[1], *settings);

        // Less than the smallest window of a song. It grows on the screen.
        choose_size(150, cx);
        let least: Size<f32> = MIN_WINDOW.map(f32::from);
        let height = (song.2 / 1.5).max(least.height);
        assert_eq!(sizes(cx)[0], (song.0.clone(), least.width, height));
        assert_eq!(sizes(cx)[1], *settings);

        // A window that opens now is as large inside as at any other time.
        cx.update(close_project);
        cx.run_until_parked();
        let start = |cx: &mut TestAppContext| {
            let start = sizes(cx).into_iter().find(|it| it.1 != 720.).unwrap();
            (start.1, start.2)
        };
        assert_eq!(start(cx), (976., 640. + MENUS_HEIGHT));
        // It keeps what it shows, too.
        choose_size(110, cx);
        assert_eq!(start(cx), (976., 640. + MENUS_HEIGHT));
    }

    #[cfg(not(windows))]
    #[gpui::test]
    fn a_window_that_leaves_full_screen_has_room_for_a_larger_song(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &["--demo"], cx);
        let window = cx.windows()[0];
        let toggle = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, _| window.toggle_fullscreen())
                .unwrap();
            cx.run_until_parked();
        };
        let wait = |cx: &mut TestAppContext| {
            cx.executor().advance_clock(Duration::from_secs(5));
            cx.run_until_parked();
        };
        toggle(cx);
        choose_size(150, cx);
        wait(cx);
        let inside = |cx: &mut TestAppContext| (sizes(cx)[0].1, sizes(cx)[0].2);
        assert_eq!(inside(cx).0, 1440. / 1.5, "the system has it");
        toggle(cx);
        wait(cx);
        let least: Size<f32> = MIN_WINDOW.map(f32::from);
        assert_eq!(inside(cx).0, least.width);
        assert!(inside(cx).1 >= least.height);
    }

    #[cfg(not(windows))]
    #[gpui::test]
    fn another_setting_leaves_the_size_of_the_interface_alone(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &["--demo"], cx);
        choose_size(150, cx);
        let before = sizes(cx);
        // The Dock has taken room.
        cx.update(|cx| cx.set_global(interface_size::Screen(size(px(1500.), px(1000.)))));
        cx.update(|cx| settings_window::change_settings(cx, |s| s.new_track_details ^= true))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| interface_size::running(cx)), 150);
        assert_eq!(sizes(cx), before);
        // A new choice counts with the room that is there now.
        choose_size(175, cx);
        assert_eq!(cx.update(|cx| interface_size::running(cx)), 125);
    }

    #[cfg(not(windows))]
    #[gpui::test]
    fn a_window_comes_back_as_large_on_the_screen_as_it_was(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        choose_size(150, cx);
        cx.update(|cx| {
            let place = |bounds, cx: &App| {
                let displays = cx
                    .displays()
                    .into_iter()
                    .map(|d| (d.id(), None, d.bounds(), d.visible_bounds()));
                let (bounds, _) = place(bounds, None, displays, &interface_size::of(cx)).unwrap();
                let bounds = bounds.get_bounds();
                let (at, size) = (bounds.origin, bounds.size);
                [at.x, at.y, size.width, size.height].map(f32::from)
            };
            let saved = [90., 60., 1800., 900.];
            assert_eq!(place(saved, cx), [60., 40., 1200., 600.]);
            let least: Size<f32> = MIN_WINDOW.map(f32::from);
            let small = [90., 60., 1200., 600.];
            assert_eq!(place(small, cx), [60., 40., least.width, least.height]);
            // The screen has 1920 points.
            let at_the_right = [700., 60., 1200., 600.];
            let left = 1920. / 1.5 - least.width;
            assert_eq!(
                place(at_the_right, cx),
                [left, 40., least.width, least.height]
            );
            interface_size::of(cx).set(1.0);
            assert_eq!(place(saved, cx), saved);
            assert_eq!(place(small, cx), small);
        });
    }

    #[cfg(not(windows))]
    #[gpui::test]
    fn a_window_is_remembered_in_points_of_the_system(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        choose_size(150, cx);
        new_project(&rig, "Song", cx);
        let saved = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let session = project(cx).unwrap().read(cx).session();
                SavedWindow::read(session.window_state()).unwrap().bounds
            })
        };
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.resize(size(px(1200.), px(620.)));
            window.bounds_changed(cx);
        })
        .unwrap();
        cx.update(close_project);
        cx.run_until_parked();
        let path = rig.folder().join("Song.moss");
        let event = StartEvent::Open { path };
        perform_and_wait(event, cx);
        let [_, _, width, height] = saved(cx).unwrap();
        assert_eq!((width, height), (1800., 930.));
    }

    #[gpui::test]
    fn quit_no_longer_exposes_the_closed_project(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        cx.update(quit_now);
        assert_eq!(open_project_name(cx), None);
    }

    #[gpui::test]
    fn quitting_saves_the_unfinished_plug_in_scan(cx: &mut TestAppContext) {
        use moss_plugin_host::{BundleState, PluginLibrary};

        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        let folder = rig.folder().join("plug-ins");
        std::fs::create_dir_all(folder.join("Keys.clap")).unwrap();
        let cache = rig.folder().join("plugins.cache");
        let (_release, wait) = std::sync::mpsc::channel::<()>();
        let wait = Mutex::new(wait);
        let library = PluginLibrary::open_with_scanner(&cache, vec![folder.clone()], move |_| {
            let _ = wait.lock().unwrap().recv();
            Ok(vec![])
        })
        .unwrap();
        assert_eq!(library.bundles()[0].state(), &BundleState::Scanning);
        cx.update(|cx| {
            plugins_tab::share(library, cx);
            cx.shutdown();
        });

        let library =
            PluginLibrary::open_with_scanner(cache, vec![folder], |_| Ok(vec![])).unwrap();
        assert!(matches!(
            library.bundles()[0].state(),
            BundleState::Waiting | BundleState::Scanning
        ));
    }

    #[gpui::test]
    fn a_project_is_made_closed_and_opened_again(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        let requests = begin_with_store(
            &rig,
            &[],
            store_for(&rig),
            OpenRequests::default(),
            Some(PROFILE_NOTICE),
            cx,
        );
        assert_eq!(start_error(cx), PROFILE_NOTICE);
        new_project(&rig, "One", cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("One"));
        assert!(start_window(cx).is_none(), "it goes when a project is open");
        assert_eq!(profile_notices(cx), 0);

        cx.update(close_project);
        cx.run_until_parked();
        assert_eq!(open_project_name(cx), None);
        assert!(start_window(cx).is_some());
        assert_eq!(cx.windows().len(), 1);

        // From the Finder.
        let url = format!("file://{}/One.moss/", rig.folder().display());
        requests.add(vec![url]);
        cx.executor().advance_clock(REQUESTS_INTERVAL);
        cx.run_until_parked();
        assert_eq!(open_project_name(cx).as_deref(), Some("One"));
        assert_eq!(cx.windows().len(), 1);
    }

    #[test]
    fn a_project_returns_to_the_display_with_its_title_bar() {
        let primary = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let factor = InterfaceSize::default();
        for (x, y) in [(1920.0, 0.0), (-1920.0, 0.0), (0.0, -1080.0)] {
            let secondary = Bounds::new(point(px(x), px(y)), primary.size);
            let saved = [x + 160.0, y + 90.0, 1440.0, 860.0];
            let displays = [(1, None, primary, primary), (2, None, secondary, secondary)];
            let (bounds, display) = place(saved, None, displays, &factor).unwrap();
            assert_eq!(display, 2);
            let Bounds { origin, size } = bounds.get_bounds();
            assert_eq!(
                [origin.x, origin.y, size.width, size.height].map(f32::from),
                saved
            );
        }
    }

    #[test]
    fn a_project_returns_to_its_display_when_displays_share_an_origin() {
        let screen = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let saved = [160.0, 90.0, 1440.0, 860.0];
        let primary = (1, Some([1; 16]), screen, screen);
        let secondary = (2, Some([2; 16]), screen, screen);
        let factor = InterfaceSize::default();
        let (_, display) = place(saved, secondary.1, [primary, secondary], &factor).unwrap();
        assert_eq!(display, 2);
        let (_, display) = place(saved, secondary.1, [primary], &factor).unwrap();
        assert_eq!(display, 1);
    }

    #[test]
    fn a_project_uses_default_placement_when_its_title_bar_is_offscreen() {
        let primary = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let displays = [(1, None, primary, primary)];
        let factor = InterfaceSize::default();
        for saved in [[2080.0, 90.0, 1440.0, 860.0], [160.0, -20.0, 1440.0, 860.0]] {
            assert!(place(saved, None, displays, &factor).is_none());
        }
        let (_, display) = place([160.0, 90.0, 1440.0, 860.0], None, displays, &factor).unwrap();
        assert_eq!(display, 1);
    }

    #[gpui::test]
    fn a_song_from_the_file_manager_shows_the_profile_warning_once(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Ann");
        rig.close();
        let requests = OpenRequests::default();
        requests.add(vec![format!("file://{}/", rig.song().display())]);
        begin_with_store(
            &rig,
            &[],
            store_for(&rig),
            requests,
            Some(PROFILE_NOTICE),
            cx,
        );

        assert_eq!(open_project_name(cx).as_deref(), Some("Song"));
        assert!(start_window(cx).is_none());
        assert_eq!(profile_notices(cx), 1);
        assert_eq!(newest_notice(cx), PROFILE_NOTICE);

        cx.update(close_project);
        cx.run_until_parked();
        assert_eq!(start_error(cx), "");
        perform_and_wait(StartEvent::Open { path: rig.song() }, cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("Song"));
        assert_eq!(profile_notices(cx), 0);
    }

    #[gpui::test]
    async fn a_failed_reopen_shows_the_profile_warning_with_the_open_error(
        cx: &mut TestAppContext,
    ) {
        let rig = Rig::new("Ann");
        let mut store = store_for(&rig);
        store.recent_path_wait = LIMIT;
        cx.update(|cx| projects::remember(&store, &rig, cx))
            .await
            .unwrap();
        store.set_reopen_last(true).unwrap();
        begin_with_store(
            &rig,
            &[],
            store,
            OpenRequests::default(),
            Some(PROFILE_NOTICE),
            cx,
        );

        assert_eq!(open_project_name(cx), None);
        let error = start_error(cx);
        assert!(
            error.contains("“Song” is open in another copy of Moss"),
            "{error}"
        );
        assert!(error.contains(PROFILE_NOTICE), "{error}");
    }

    #[gpui::test]
    fn the_demo_shows_the_profile_warning(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin_with_store(
            &rig,
            &["--demo", "--clips", "0"],
            store_for(&rig),
            OpenRequests::default(),
            Some(PROFILE_NOTICE),
            cx,
        );
        assert_eq!(newest_notice(cx), PROFILE_NOTICE);
    }

    #[gpui::test]
    fn a_request_from_the_file_manager_waits_for_the_window_to_open(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Ann");
        rig.close();
        let requests = begin(&rig, &[], cx);

        cx.update(|cx| cx.global_mut::<Application>().is_busy = true);
        requests.add(vec![format!("file://{}/", rig.song().display())]);
        cx.executor().advance_clock(REQUESTS_INTERVAL);
        cx.run_until_parked();
        assert_eq!(open_project_name(cx), None);

        cx.update(|cx| cx.global_mut::<Application>().is_busy = false);
        cx.executor().advance_clock(REQUESTS_INTERVAL);
        cx.run_until_parked();
        assert_eq!(open_project_name(cx).as_deref(), Some("Song"));
    }

    #[gpui::test]
    fn an_open_from_the_menu_waits_for_the_window_to_open(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Ann");
        rig.close();
        begin(&rig, &[], cx);

        cx.update(|cx| cx.global_mut::<Application>().is_busy = true);
        cx.update(|cx| cx.dispatch_action(&commands::OpenRecent { path: rig.song() }));
        cx.run_until_parked();
        assert_eq!(open_project_name(cx), None);

        cx.update(|cx| cx.global_mut::<Application>().is_busy = false);
        cx.executor().advance_clock(REQUESTS_INTERVAL);
        cx.run_until_parked();
        assert_eq!(open_project_name(cx).as_deref(), Some("Song"));
    }

    #[gpui::test]
    fn choosing_the_open_song_from_recent_keeps_its_window(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        let songs = rig.folder().join("Songs");
        let link = rig.folder().join("Music");
        std::fs::create_dir(&songs).unwrap();
        if !crate::links::symlink(&songs, &link) {
            return;
        }
        begin(&rig, &[], cx);
        let given = link.join("Song.moss");
        new_project_in(&link, "Song", cx);
        let open = cx.update(|cx| {
            let open = project(cx).unwrap().clone();
            assert_eq!(open.read(cx).session().path().as_ref(), Some(&given));
            open
        });
        let until = std::time::Instant::now() + Duration::from_secs(30);
        let path = loop {
            if let Some(path) = cx.update(|cx| cx.global::<Application>().recent.first().cloned()) {
                break path;
            }
            assert!(
                std::time::Instant::now() < until,
                "the song is missing from Open Recent"
            );
            cx.update(refresh_recent);
            cx.run_until_parked();
        };
        assert_eq!(path, projects::real_path(&given).unwrap());
        assert_ne!(path, given);

        cx.update(|cx| show_start(None, cx));
        cx.run_until_parked();
        assert!(start_window(cx).is_some());
        cx.update(|cx| cx.dispatch_action(&commands::OpenRecent { path }));
        cx.run_until_parked();
        assert!(start_window(cx).is_none());
        assert!(cx.update(|cx| project(cx) == Some(&open)));
    }

    #[gpui::test]
    fn a_link_with_another_name_keeps_the_open_song(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Ann");
        rig.close();
        let path = rig.folder().join("Alias.moss");
        if !crate::links::symlink(&rig.song(), &path) {
            return;
        }
        begin(&rig, &[], cx);
        perform_and_wait(StartEvent::Open { path: rig.song() }, cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());

        perform_and_wait(StartEvent::Open { path }, cx);
        assert!(cx.update(|cx| project(cx) == Some(&open)));
    }

    #[cfg(unix)]
    #[gpui::test]
    fn moving_a_link_does_not_change_which_song_is_open(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        let [songs, elsewhere, link] =
            ["Songs", "Elsewhere", "Music"].map(|name| rig.folder().join(name));
        std::fs::create_dir(&songs).unwrap();
        std::fs::create_dir(&elsewhere).unwrap();
        assert!(crate::links::symlink(&songs, &link));
        begin(&rig, &[], cx);
        new_project_in(&link, "Song", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        std::fs::remove_file(&link).unwrap();
        assert!(crate::links::symlink(&elsewhere, &link));

        let path = songs.join("Song.moss");
        perform_and_wait(StartEvent::Open { path }, cx);
        std::fs::remove_file(&link).unwrap();
        assert!(crate::links::symlink(&songs, &link));
        assert!(cx.update(|cx| project(cx) == Some(&open)));
    }

    #[gpui::test]
    fn another_song_with_the_same_name_can_be_opened(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        let other = rig.folder().join("Other");
        begin(&rig, &[], cx);
        new_project_in(&other, "Song", cx);
        new_project(&rig, "Song", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        let path = other.join("Song.moss");

        perform_and_wait(StartEvent::Open { path: path.clone() }, cx);
        cx.update(|cx| {
            let next = project(cx).unwrap();
            assert!(next != &open);
            assert_eq!(next.read(cx).session().path(), Some(path));
        });
    }

    #[gpui::test]
    fn new_from_the_menu_waits_for_the_project_window(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "One", cx);
        cx.update(|cx| {
            cx.global_mut::<Application>().is_busy = true;
            show_start(None, cx);
        });
        assert!(start_window(cx).is_none());

        cx.update(|cx| cx.global_mut::<Application>().is_busy = false);
        cx.executor().advance_clock(REQUESTS_INTERVAL);
        cx.run_until_parked();
        assert!(start_window(cx).is_some());
    }

    fn silence_recent(store: &mut ProjectStore) -> std::sync::mpsc::Sender<()> {
        let (release, waiting) = std::sync::mpsc::channel::<()>();
        let waiting = Mutex::new(waiting);
        let until = std::time::Instant::now() + Duration::from_secs(30);
        store.before_probe(move |path| {
            if path.ends_with("Song.moss") {
                let _ = waiting
                    .lock()
                    .unwrap()
                    .recv_timeout(until.saturating_duration_since(std::time::Instant::now()));
            }
        });
        release
    }

    #[gpui::test]
    async fn a_silent_recent_does_not_keep_the_start_window_or_a_song_closed(
        cx: &mut TestAppContext,
    ) {
        let mut rig = Rig::new("Ann");
        let mut store = ProjectStore::new(
            rig.profile.folder().to_owned(),
            rig.folder().to_owned(),
            Some(rig.folder().join("Trash")),
        );
        let earlier_path = rig.folder().join("Earlier.moss");
        let earlier = Session::create(&earlier_path, rig.setup()).unwrap();
        cx.update(|cx| projects::remember(&store, &earlier, cx))
            .await
            .unwrap();
        earlier.close().unwrap();
        cx.update(|cx| projects::remember(&store, &rig, cx))
            .await
            .unwrap();
        store.set_reopen_last(true).unwrap();
        rig.close();

        let release = silence_recent(&mut store);
        begin_with_store(&rig, &[], store, OpenRequests::default(), None, cx);
        let song_is_missing = |name: &str, cx: &mut TestAppContext| {
            start_window(cx)
                .unwrap()
                .read_with(cx, |start, _| {
                    start
                        .data()
                        .recents
                        .iter()
                        .find(|it| it.name == name)
                        .unwrap()
                        .missing
                })
                .unwrap()
        };
        assert!(song_is_missing("Song", cx));
        new_project(&rig, "One", cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("One"));
        new_project(&rig, "Two", cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("Two"));
        perform_and_wait(StartEvent::Open { path: earlier_path }, cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("Earlier"));

        cx.update(close_project);
        cx.run_until_parked();
        assert!(song_is_missing("Song", cx));
        drop(release);
        let until = std::time::Instant::now() + Duration::from_secs(30);
        while song_is_missing("Song", cx) || song_is_missing("Earlier", cx) {
            assert!(
                std::time::Instant::now() < until,
                "the local songs did not come back"
            );
            // The window looks again by itself.
            cx.executor().advance_clock(start_window::LOOK_AGAIN);
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    async fn a_silent_recent_can_be_removed_from_the_list(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Ann");
        let mut store = ProjectStore::new(
            rig.profile.folder().to_owned(),
            rig.folder().join("Projects"),
            Some(rig.folder().join("Trash")),
        );
        cx.update(|cx| projects::remember(&store, &rig, cx))
            .await
            .unwrap();
        rig.close();
        let release = silence_recent(&mut store);
        begin_with_store(&rig, &[], store, OpenRequests::default(), None, cx);
        let path = projects::real_path(&rig.song()).unwrap();
        perform_and_wait(StartEvent::Forget { path }, cx);
        assert!(recents(cx).is_empty());
        assert_eq!(start_note(cx), None);
        drop(release);
        assert!(rig.song().is_dir());
    }

    #[gpui::test]
    fn the_next_timed_save_remembers_the_window_after_a_failed_write(cx: &mut TestAppContext) {
        window_returns_after_failed_save(true, cx);
    }

    #[gpui::test]
    fn closing_remembers_the_window_after_a_failed_write(cx: &mut TestAppContext) {
        window_returns_after_failed_save(false, cx);
    }

    fn window_returns_after_failed_save(retry_on_tick: bool, cx: &mut TestAppContext) {
        use std::fs;

        let rig = Rig::without_project("Anna");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let window = cx.update(|cx| cx.global::<Application>().project.as_ref().unwrap().0);
        let advance = |cx: &mut TestAppContext, time: Duration| {
            cx.executor().advance_clock(time);
            cx.run_until_parked();
        };
        let layout = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let window = cx.global::<Application>().project.as_ref().unwrap().0;
                window
                    .update(cx, |shell, window, cx| {
                        let Bounds { origin, size } = window.window_bounds().get_bounds();
                        let bounds = [origin.x, origin.y, size.width, size.height].map(f32::from);
                        let timeline = shell.timeline.read(cx);
                        (bounds, timeline.viewport.ticks_per_px(), timeline.view())
                    })
                    .unwrap()
            })
        };
        let path = rig.song();
        let saved_layout = || {
            let local = moss_project_model::ProjectFolder::glance(&path)
                .unwrap()
                .local
                .unwrap();
            SavedWindow::read(&local.window)
                .unwrap()
                .with_extra(&local.window_extra)
        };
        advance(cx, Duration::from_secs(1));
        let (old_bounds, old_zoom, old_view) = layout(cx);
        let baseline = saved_layout();
        assert_eq!(baseline.bounds, Some(old_bounds));
        assert_eq!(baseline.view, old_view);

        cx.update(|cx| {
            window.update(cx, |shell, window, cx| {
                window.resize(size(px(1280.0), px(680.0)));
                window.bounds_changed(cx);
                shell
                    .timeline
                    .update(cx, |timeline, cx| timeline.zoom_by(2.0, cx));
            })
        })
        .unwrap();
        let (bounds, zoom, view) = layout(cx);
        assert_ne!(bounds[2..], old_bounds[2..]);
        assert_ne!(zoom, old_zoom);

        // The finished file cannot replace a directory. Keep the last good file beside it.
        let local = path.join("local");
        let kept = local.with_file_name("local-before-refusal");
        fs::rename(&local, &kept).unwrap();
        fs::create_dir(&local).unwrap();
        advance(cx, Duration::from_secs(1));
        assert!(newest_notice(cx).starts_with("The window could not be remembered"));
        let open = cx.update(|cx| project(cx).unwrap().clone());
        open.update(cx, |w, _| w.notices.tell("Something else."));
        advance(cx, Duration::from_secs(1));
        assert_eq!(newest_notice(cx), "Something else.", "it is told once");
        fs::remove_dir(&local).unwrap();
        fs::rename(&kept, &local).unwrap();

        advance(cx, Duration::from_millis(500));
        assert_eq!(saved_layout(), baseline, "the next save is not due yet");
        if retry_on_tick {
            advance(cx, Duration::from_secs(1));
            let saved = saved_layout();
            assert_eq!(saved.bounds, Some(bounds), "before closing");
            assert_eq!(saved.view, view, "before closing");

            // The same window is refused once more, after another one was saved.
            let resize = |cx: &mut TestAppContext, width, height| {
                cx.update(|cx| {
                    window.update(cx, |shell, window, cx| {
                        window.resize(size(px(width), px(height)));
                        window.bounds_changed(cx);
                        shell.timeline.update(cx, |_, cx| cx.notify());
                    })
                })
                .unwrap();
                advance(cx, Duration::from_secs(1));
            };
            resize(cx, 1300.0, 700.0);
            assert_ne!(saved_layout().bounds, Some(bounds));
            fs::rename(&local, &kept).unwrap();
            fs::create_dir(&local).unwrap();
            resize(cx, 1280.0, 680.0);
            let told = newest_notice(cx);
            fs::remove_dir(&local).unwrap();
            fs::rename(&kept, &local).unwrap();
            assert!(
                told.starts_with("The window could not be remembered"),
                "{told}"
            );
        }
        cx.update(close_project);
        cx.run_until_parked();
        assert_eq!(open_project_name(cx), None);
        perform_and_wait(StartEvent::Open { path }, cx);
        let (reopened_bounds, reopened_zoom, _) = layout(cx);
        cx.update(close_project);
        cx.run_until_parked();
        assert_eq!((reopened_bounds, reopened_zoom), (bounds, zoom));
    }

    /// What has a check mark in Record > Overlapping Audio Recordings.
    fn checked(cx: &mut TestAppContext) -> Vec<String> {
        checked_in(commands::OVERLAPPING_AUDIO.0, cx)
    }

    fn checked_in(submenu: &str, cx: &mut TestAppContext) -> Vec<String> {
        use gpui::OwnedMenuItem::{Action, Submenu};
        let menus = cx.update(|cx| cx.get_menus()).unwrap();
        let record = menus.into_iter().find(|menu| menu.name == "Record");
        let choices = record
            .unwrap()
            .items
            .into_iter()
            .find_map(|item| match item {
                Submenu(menu) if menu.name == submenu => Some(menu.items),
                _ => None,
            });
        let choices = choices.unwrap();
        assert_eq!(choices.len(), 2);
        let checked = choices.into_iter().filter_map(|item| match item {
            Action { name, checked, .. } => checked.then_some(name),
            _ => None,
        });
        checked.collect()
    }

    #[gpui::test]
    fn the_way_to_record_is_checked_in_the_menu_and_kept_after_a_restart(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        assert_eq!(checked(cx), ["Take Folder"]);
        new_project(&rig, "One", cx);
        let new_region = moss_project_model::OverlappingAudio::NewRegion;
        // As an agent does it, and as the menu does it.
        let project = cx.update(|cx| project(cx).unwrap().clone());
        project.update(cx, |w, _| w.session_mut().set_overlapping_audio(new_region));
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        assert_eq!(checked(cx), ["New Region"]);
        cx.update(|cx| {
            settings_window::change_settings(cx, |s| s.overlapping_audio = Default::default())
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(checked(cx), ["Take Folder"]);
        cx.update(|cx| settings_window::change_settings(cx, |s| s.overlapping_audio = new_region))
            .unwrap();
        cx.update(close_project);
        cx.run_until_parked();

        begin(&rig, &[], cx);
        assert_eq!(checked(cx), ["New Region"]);
        // Notes have a choice of their own.
        let midi = commands::OVERLAPPING_MIDI.0;
        assert_eq!(checked_in(midi, cx), ["Merge"]);
        let takes = moss_project_model::OverlappingMidi::TakeFolder;
        cx.update(|cx| settings_window::change_settings(cx, |s| s.overlapping_midi = takes))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(checked_in(midi, cx), ["Take Folder"]);
        new_project(&rig, "Two", cx);
        let next = cx.update(|cx| {
            let session = super::project(cx).unwrap().read(cx).session();
            session.preferences().overlapping_audio
        });
        assert_eq!(next, new_region);
    }

    #[gpui::test]
    fn the_menus_follow_the_way_to_record_without_the_list_of_projects(cx: &mut TestAppContext) {
        use gpui::OwnedMenuItem::{Action, Submenu};

        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "One", cx);
        let listed = |cx: &mut TestAppContext| {
            let menus = cx.update(|cx| cx.get_menus()).unwrap();
            let file = menus.iter().find(|menu| menu.name == "File").unwrap();
            file.items.iter().any(|item| match item {
                Submenu(menu) if menu.name == "Open Recent" => menu
                    .items
                    .iter()
                    .any(|item| matches!(item, Action { name, .. } if name == "One")),
                _ => false,
            })
        };
        assert!(listed(cx));
        assert_eq!(checked(cx), ["Take Folder"]);
        std::fs::write(rig.profile.folder().join("recent-v1"), b"broken").unwrap();

        let new_region = moss_project_model::OverlappingAudio::NewRegion;
        let project = cx.update(|cx| project(cx).unwrap().clone());
        project.update(cx, |w, _| w.session_mut().set_overlapping_audio(new_region));
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        assert_eq!(checked(cx), ["New Region"]);
        assert!(listed(cx));
    }

    /// The window comes without the list then, and gets the templates a moment later.
    #[gpui::test]
    fn templates_can_go_to_the_trash_when_the_list_is_damaged(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        let rock = template(&rig, "Rock").path;
        std::fs::create_dir_all(&rock).unwrap();
        std::fs::write(rock.join("changes.log"), b"").unwrap();
        std::fs::write(rig.profile.folder().join("recent-v1"), b"broken").unwrap();
        begin_with_store(
            &rig,
            &[],
            store_for(&rig),
            OpenRequests::default(),
            Some(PROFILE_NOTICE),
            cx,
        );
        let error = start_error(cx);
        assert_eq!(
            error.matches("The recent projects list is damaged").count(),
            1
        );
        assert!(error.contains(PROFILE_NOTICE), "{error}");
        cx.update(refresh_recent);
        cx.run_until_parked();
        let templates = |start: &StartWindow, _: &App| {
            let data = start.data();
            (data.templates.len(), data.can_trash_templates)
        };
        let window = start_window(cx).unwrap();
        assert_eq!(window.read_with(cx, templates).unwrap(), (1, true));
    }

    #[gpui::test]
    fn the_start_window_takes_every_choice(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "One", cx);
        cx.update(close_project);
        cx.run_until_parked();
        let start = |cx: &mut TestAppContext| {
            let window = start_window(cx).unwrap();
            let data = |start: &StartWindow, _: &App| {
                (start.data().reopen_last, start.data().recents.len())
            };
            window.read_with(cx, data)
        };
        assert_eq!(start(cx).unwrap(), (false, 1));
        perform_and_wait(StartEvent::ReopenLast(true), cx);
        assert_eq!(start(cx).unwrap(), (true, 1));
        let listed = |start: &StartWindow, _: &App| start.data().recents[0].path.clone();
        let path = start_window(cx).unwrap().read_with(cx, listed).unwrap();
        perform_and_wait(StartEvent::Forget { path }, cx);
        assert_eq!(start(cx).unwrap(), (true, 0));
        perform_and_wait(StartEvent::ChooseFolder, cx);
        let folder = rig.folder().to_owned();
        cx.simulate_path_prompt_response(|_| Some(vec![folder]));
        cx.run_until_parked();
        assert!(start(cx).is_ok());
    }

    #[gpui::test]
    fn the_next_project_takes_the_place_of_the_open_one(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "One", cx);
        new_project(&rig, "Two", cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("Two"));
        assert_eq!(cx.windows().len(), 1);
        // The first one is free again.
        let path = rig.folder().join("One.moss");
        let (session, _) = Session::open(&path, rig.setup()).unwrap();
        session.close().unwrap();
    }

    #[gpui::test]
    fn opening_a_locked_project_keeps_playback_running(cx: &mut TestAppContext) {
        open_a_locked_project_during_playback(false, cx);
    }

    #[gpui::test]
    fn opening_a_locked_project_keeps_recording_running(cx: &mut TestAppContext) {
        open_a_locked_project_during_playback(true, cx);
    }

    fn open_a_locked_project_during_playback(recording: bool, cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        let other = Rig::new("Ben");
        begin(&rig, &[], cx);
        new_project(&rig, "One", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        let window = cx.update(|cx| cx.global::<Application>().project.as_ref().unwrap().0);
        let _input = open.update(cx, |w, _| {
            let s = w.session_mut();
            s.play();
            recording.then(|| {
                let track = s
                    .edit(|e| e.add_track(moss_project_model::TrackKind::Audio, "Voice", None))
                    .unwrap();
                let mut input = s.use_offline_input(1);
                s.arm_track(track, true);
                s.record().unwrap();
                let time = s.host_time();
                let frames = s.advance(Duration::from_millis(10)).len() / 2;
                input.feed(&vec![0.25; frames], time);
                assert!(s.transport().recording);
                input
            })
        });

        cx.update(|cx| cx.dispatch_action(&commands::Open));
        cx.run_until_parked();
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| Some(vec![other.song()]));
        cx.run_until_parked();

        assert!(cx.update(|cx| project(cx) == Some(&open)));
        assert_eq!(cx.windows(), vec![AnyWindowHandle::from(window)]);
        assert!(
            newest_notice(cx)
                .contains("“Song” is open in another copy of Moss; close it there first")
        );
        cx.update(|cx| {
            let transport = open.read(cx).session().transport();
            assert!(transport.playing);
            assert_eq!(transport.recording, recording);
        });
        cx.update(close_project);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_current_project_stays_open_until_the_next_one_is_ready(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        let mut other = Rig::new("Ben");
        other.close();
        let log = other.song().join("changes.log");
        let mut bytes = std::fs::read(&log).unwrap();
        bytes.push(1);
        std::fs::write(&log, bytes).unwrap();
        begin(&rig, &[], cx);
        new_project(&rig, "One", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        let window = cx.update(|cx| cx.global::<Application>().project.as_ref().unwrap().0);
        cx.update(|cx| {
            open.update(cx, |w, _| w.session_mut().play());
            prepare_replacement(other.song(), open.clone(), None, cx);
            assert!(project(cx) == Some(&open));
            assert!(open.read(cx).session().transport().playing);
        });
        cx.run_until_parked();

        assert_eq!(open_project_name(cx).as_deref(), Some("Song"));
        assert!(cx.update(|cx| open.read(cx).is_closed()));
        assert!(!cx.windows().contains(&window.into()));
        assert_eq!(cx.windows().len(), 1);
        assert!(newest_notice(cx).contains("The end of the project was damaged"));
        let path = rig.folder().join("One.moss");
        let (session, _) = Session::open(&path, rig.setup()).unwrap();
        session.close().unwrap();
        cx.update(close_window).unwrap();
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_prepared_project_is_released_if_the_current_one_closes(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        let mut other = Rig::new("Ben");
        other.close();
        begin(&rig, &[], cx);
        new_project(&rig, "One", cx);

        cx.update(|cx| {
            let open = project(cx).unwrap().clone();
            prepare_replacement(other.song(), open, None, cx);
            close_project(cx);
            assert!(project(cx).is_none());
        });
        cx.run_until_parked();

        assert_eq!(open_project_name(cx), None);
        assert!(start_window(cx).is_some());
        assert!(moss_project_model::ProjectFolder::keep_closed(&other.song()).is_ok());
    }

    #[gpui::test]
    fn saving_as_while_another_project_opens_keeps_the_copy_open(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        let mut other = Rig::new("Ben");
        other.close();
        begin(&rig, &[], cx);
        new_project(&rig, "One", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        let copy = rig.folder().join("Copy.moss");
        cx.update(|cx| {
            prepare_replacement(other.song(), open.clone(), None, cx);
            open.update(cx, |w, _| w.session_mut().save_as(&copy).unwrap());
        });
        cx.run_until_parked();

        assert_eq!(open_project_name(cx).as_deref(), Some("Copy"));
        assert!(cx.update(|cx| project(cx) == Some(&open)));
        assert!(moss_project_model::ProjectFolder::keep_closed(&other.song()).is_ok());
        cx.update(close_project);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn opening_somebody_elses_relay_asks_once(cx: &mut TestAppContext) {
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
        owner.close();
        let visitor = Rig::without_project("Ben");
        visitor.profile.set_tls_options(relay.options());
        begin(&visitor, &[], cx);
        let open = StartEvent::Open { path: owner.song() };
        perform_and_wait(open.clone(), cx);
        assert_eq!(
            cx.pending_prompt().unwrap().0,
            format!("This project connects to {}. Connect?", relay.address())
        );
        cx.simulate_prompt_answer("Stay Offline");
        cx.run_until_parked();
        cx.update(close_project);
        cx.run_until_parked();
        perform_and_wait(open, cx);
        assert!(!cx.has_pending_prompt());
        assert!(cx.update(|cx| {
            project(cx)
                .unwrap()
                .read(cx)
                .session()
                .sharing()
                .invite
                .is_none()
        }));
    }

    fn shared_project(
        cx: &mut TestAppContext,
    ) -> (
        Rig,
        moss_sharing::Server,
        moss_sharing::test_relay::Relay,
        Entity<Workspace>,
    ) {
        let rig = Rig::without_project("Ann");
        let server = moss_sharing::Server::start(rig.folder().join("relay"), 0).unwrap();
        let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
        rig.profile.set_tls_options(relay.options());
        rig.profile
            .set_server(&relay.address().to_string(), "")
            .unwrap();
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        open.update(cx, |w, cx| {
            w.with_session(cx, |session| {
                session.begin_share().unwrap();
                let (_, detail) = leave_question(session, Leaving::Close).unwrap();
                assert!(detail.contains("Choose Share again"));
            })
        });
        crate::presenters::support::until([], "edits and files sent", |_| {
            open.update(cx, |w, cx| {
                w.tick(cx);
                let state = w.session().sharing();
                state.invite.is_some() && state.unsent == 0 && state.uploads == Some(0)
            })
        });
        (rig, server, relay, open)
    }

    #[test]
    fn relay_close_checks_recording_before_and_after_stop_and_pending_imports() {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let mut rig = Rig::new("Ann");
        let server = moss_sharing::Server::start(rig.folder().join("relay"), 0).unwrap();
        let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
        rig.profile.set_tls_options(relay.options());
        rig.profile
            .set_server(&relay.address().to_string(), "")
            .unwrap();
        let track = rig
            .edit(|e| e.add_track(moss_project_model::TrackKind::Audio, "Voice", None))
            .unwrap();
        let _input = rig.use_offline_input(1);
        rig.arm_track(track, true);
        rig.share().unwrap();
        crate::presenters::support::until([&mut rig], "synchronized", |[s]| {
            leave_question(s, Leaving::Close).is_none()
        });
        rig.record().unwrap();
        let active = leave_question(&mut rig, Leaving::Close);
        rig.stop();
        let finishing = leave_question(&mut rig, Leaving::Quit);
        rig.cancel_recording();
        assert!(leave_question(&mut rig, Leaving::Close).is_none());
        let path = rig.folder().join("voice.wav");
        moss_media_files::write_wav(
            &path,
            &[0.25; 256],
            48_000.,
            1,
            moss_media_files::Format::Float32,
        )
        .unwrap();
        rig.import_audio(&path, None, 0).unwrap();
        let importing = leave_question(&mut rig, Leaving::Close);
        assert!(
            active.is_some() && finishing.is_some() && importing.is_some(),
            "active {active:?}, finishing {finishing:?}, import {importing:?}"
        );
    }

    #[gpui::test]
    fn close_asks_about_the_take_it_will_finish(cx: &mut TestAppContext) {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let (rig, _server, _relay, open) = shared_project(cx);
        let mut input = open.update(cx, |w, _| {
            let s = w.session_mut();
            let track = s
                .edit(|e| e.add_track(moss_project_model::TrackKind::Audio, "Voice", None))
                .unwrap();
            let input = s.use_offline_input(1);
            s.arm_track(track, true);
            s.set_preferences(moss_project_session::Preferences {
                count_in_bars: 0,
                ..Default::default()
            })
            .unwrap();
            input
        });
        crate::presenters::support::until([], "track sent", |_| {
            open.update(cx, |w, cx| {
                w.tick(cx);
                leave_question(w.session_mut(), Leaving::Close).is_none()
            })
        });
        open.update(cx, |w, _| {
            let s = w.session_mut();
            s.record().unwrap();
            for _ in 0..20 {
                s.tick();
                let time = s.host_time();
                let frames = s.advance(Duration::from_millis(10)).len() / 2;
                input.feed(&vec![0.25; frames], time);
            }
            s.stop();
            // No tick before Close. The writer still has to commit the take.
            assert!(s.project().clips().next().is_none());
        });
        cx.update(close_project);
        let question = cx.pending_prompt().expect("finishing recording").0;
        assert!(question.contains("recording") && question.contains("Close"));
        cx.simulate_prompt_answer("Close");
        cx.run_until_parked();
        assert!(open_project_name(cx).is_none());
        let (session, _) = Session::open(&rig.folder().join("Song.moss"), rig.setup()).unwrap();
        assert_eq!(session.project().clips().count(), 1);
        session.close().unwrap();
    }

    #[test]
    fn raising_the_quota_and_reopening_counts_the_resumed_upload() {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let mut rig = Rig::new("Ann");
        let root = rig.folder().join("relay");
        let server =
            moss_sharing::Server::start_with_project_limit(&root, 0, None, 1_000_000, 0, 16_384)
                .unwrap();
        let address = server.address();
        let relay = moss_sharing::test_relay::Relay::broadband(address);
        rig.profile.set_tls_options(relay.options());
        rig.profile
            .set_server(&relay.address().to_string(), "")
            .unwrap();
        let store = moss_media_files::Store::open(rig.song().join("files")).unwrap();
        store
            .put_bytes(&vec![7; 2 * moss_sharing::CHUNK_SIZE], "wav")
            .unwrap();
        rig.share().unwrap();
        rig.until("quota refusal", |s| !s.sharing().upload_errors.is_empty());
        assert!(rig.sharing().upload_errors[0].contains("space"));
        rig.close();
        drop(server);
        let _raised = moss_sharing::Server::start(&root, address).unwrap();
        // Not the whole file, or it could be there before the first look.
        relay.let_up(3 * moss_sharing::CHUNK_SIZE as u64 / 2);
        rig.open();
        rig.until("resumed", |s| {
            assert_ne!(s.sharing().uploads, Some(0));
            s.jobs().iter().any(|j| {
                j.kind == moss_project_session::JobKind::Sending
                    && j.fraction.is_some_and(|f| f > 0.0)
            })
        });
        assert!(rig.sharing().upload_errors.is_empty());
        assert_eq!(rig.sharing().uploads, Some(1));
        assert!(
            leave_question(&mut rig, Leaving::Close)
                .unwrap()
                .0
                .contains("1 file")
        );
        relay.let_up(u64::MAX);
        crate::presenters::support::until([&mut rig], "sent", |[s]| {
            leave_question(s, Leaving::Close).is_none()
        });
    }

    #[gpui::test]
    fn restored_server_gets_missing_recordings_before_copy_or_close(cx: &mut TestAppContext) {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let mut rig = Rig::new("Ann");
        let root = rig.folder().join("relay");
        let mut server = moss_sharing::Server::start(&root, 0).unwrap();
        let address = server.address();
        let relay = moss_sharing::test_relay::Relay::start(address, false);
        rig.profile.set_tls_options(relay.options());
        rig.profile
            .set_server(&relay.address().to_string(), "")
            .unwrap();
        let store = moss_media_files::Store::open(rig.song().join("files")).unwrap();
        let takes = [1, 2, 3].map(|n| store.put_bytes(&[n; 256], "wav").unwrap());
        rig.share().unwrap();
        crate::presenters::support::until([&mut rig], "sent", |[s]| {
            leave_question(s, Leaving::Close).is_none()
        });
        let project = std::fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|p| p.is_dir())
            .unwrap();
        let (dialog, cx) =
            cx.add_window_view(crate::project_window::share_dialog::ShareDialog::new);
        let mut bridge = crate::presenters::people::People::default();
        let mut can_copy = |rig: &Rig| {
            cx.update(|_, cx| {
                bridge.changed(
                    rig,
                    rig.changes.last().unwrap(),
                    None,
                    None,
                    Some(&dialog),
                    cx,
                )
            });
            cx.run_until_parked();
            cx.debug_bounds("copy-invite").is_some()
        };
        assert!(can_copy(&rig));
        for reopen in [true, false] {
            if reopen {
                rig.close();
            }
            drop(server);
            if !reopen {
                rig.until("offline", |s| {
                    matches!(
                        s.sharing().status,
                        moss_project_session::SharingStatus::Offline(_)
                    )
                });
            }
            for hash in &takes[..2] {
                std::fs::remove_file(project.join(hash.to_string())).unwrap();
            }
            server = moss_sharing::Server::start(&root, address).unwrap();
            if reopen {
                rig.open();
            }
            let mut counts = Vec::new();
            crate::presenters::support::until([&mut rig], "rechecked", |[rig]| {
                let copy = can_copy(rig);
                if rig.sharing().status != moss_project_session::SharingStatus::Connected {
                    return false;
                }
                let done = rig.sharing().uploads == Some(0);
                assert_eq!(copy, done, "reopen={reopen}");
                assert_eq!(leave_question(rig, Leaving::Close).is_none(), done);
                if let Some(n) = rig.sharing().uploads {
                    counts.push(n);
                }
                done
            });
            counts.dedup();
            assert_eq!(counts, [3, 2, 1, 0], "reopen={reopen}");
            for (i, hash) in takes.iter().enumerate() {
                assert_eq!(
                    std::fs::read(project.join(hash.to_string())).unwrap(),
                    [i as u8 + 1; 256]
                );
            }
        }
    }

    #[test]
    fn closing_ignores_current_refusals_but_warns_about_unchecked_receipts_offline() {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let mut rig = Rig::new("Ann");
        let server = moss_sharing::Server::start(rig.folder().join("relay"), 0).unwrap();
        let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
        rig.profile.set_tls_options(relay.options());
        rig.profile
            .set_server(&relay.address().to_string(), "")
            .unwrap();
        let file = format!("{}.wav", moss_project_model::FileHash([11; 32]));
        std::fs::write(rig.song().join("files").join(file), b"damaged").unwrap();
        rig.share().unwrap();
        rig.until("refusal", |s| {
            !s.sharing().upload_errors.is_empty() && s.sharing().unsent == 0
        });
        assert!(leave_question(&mut rig, Leaving::Close).is_none());
        rig.close();
        let mut untrusted = relay.options();
        untrusted.extra_root_pem = None;
        rig.profile.set_tls_options(untrusted);
        rig.open();
        rig.until("refused and scanned", |s| {
            matches!(
                s.sharing().status,
                moss_project_session::SharingStatus::Refused(_)
            ) && s.sharing().uploads.is_some()
        });
        assert!(
            leave_question(&mut rig, Leaving::Close)
                .unwrap()
                .0
                .contains("1 file")
        );
        rig.save().unwrap();
        let (question, detail) = leave_question(&mut rig, Leaving::Quit).unwrap();
        assert!(question.contains("changes") && detail.contains("Open Share"));
    }

    #[gpui::test]
    fn closing_waits_for_consent_when_only_files_are_left(cx: &mut TestAppContext) {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let (_rig, _server, _relay, open) = shared_project(cx);
        open.update(cx, |w, cx| {
            w.with_session(cx, |s| {
                s.stop_sharing().unwrap();
                let store =
                    moss_media_files::Store::open(s.editor().folder().unwrap().files()).unwrap();
                store.put_bytes(b"one", "wav").unwrap();
                store.put_bytes(b"two", "wav").unwrap();
                s.begin_share().unwrap();
            })
        });
        crate::presenters::support::until([], "uploading", |_| {
            open.update(cx, |w, cx| {
                w.tick(cx);
                let s = w.session();
                assert_eq!(s.sharing().unsent, 0);
                s.jobs()
                    .iter()
                    .any(|j| j.kind == moss_project_session::JobKind::Sending)
            })
        });
        cx.update(close_project);
        assert!(
            cx.pending_prompt()
                .expect("files pending")
                .0
                .contains("2 files")
        );
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert!(cx.update(|cx| project(cx) == Some(&open)));
        crate::presenters::support::until([], "uploaded", |_| {
            open.update(cx, |w, cx| {
                w.tick(cx);
                w.session().sharing().uploads == Some(0)
            })
        });
        cx.update(close_project);
        assert!(!cx.has_pending_prompt());
        assert!(cx.update(|cx| project(cx).is_none()));
    }

    #[gpui::test]
    fn save_as_asks_before_leaving_the_original_on_the_server(cx: &mut TestAppContext) {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let (rig, _server, _relay, open) = shared_project(cx);
        let window = cx.update(|cx| cx.global::<Application>().project.as_ref().unwrap().0);
        for answer in ["Cancel", "Save As"] {
            open.update(cx, |w, _| w.session_mut().save().unwrap());
            window.update(cx, ProjectWindow::save_as).unwrap();
            cx.simulate_new_path_selection(|dir| Some(dir.join("Copy")));
            cx.run_until_parked();
            let question = cx.pending_prompt().expect("pending changes").0;
            assert!(
                question.contains("change") && question.contains("Save As"),
                "{question}"
            );
            cx.simulate_prompt_answer(answer);
            cx.run_until_parked();
            let copy = rig.folder().join("Copy.moss");
            let cancelled = answer == "Cancel";
            assert_eq!(copy.exists(), !cancelled);
            open.update(cx, |w, _| {
                assert_eq!(w.session().sharing_through_server(), cancelled);
                assert_eq!(
                    w.session().path(),
                    Some(if cancelled { rig.song() } else { copy })
                );
            });
        }
    }

    fn add_ready_gain(open: &Entity<Workspace>, cx: &mut TestAppContext) {
        let slot = open.update(cx, |w, _| {
            let s = w.session_mut();
            let track = s
                .edit(|e| e.add_track(moss_project_model::TrackKind::Audio, "Voice", None))
                .unwrap();
            s.insert_plugin(track, crate::presenters::support::effect(), None)
                .unwrap()
        });
        crate::presenters::support::until([], "the plug-in is ready", |_| {
            open.update(cx, |w, cx| {
                w.tick(cx);
                let is_saved = w.project().slot(slot).is_some_and(|it| it.state.is_some());
                is_saved
                    && w.session().slot_state(slot).status
                        == moss_project_session::SlotStatus::Ready
            })
        });
    }

    /// The window of the song is gone by then. The song is whole, so nothing else has to wait.
    #[gpui::test]
    fn a_plugin_that_lost_settings_is_named_and_stops_nothing(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Next", cx);
        for way in ["open", "close", "quit"] {
            new_project(&rig, way, cx);
            let open = cx.update(|cx| project(cx).unwrap().clone());
            add_ready_gain(&open, cx);
            let plugin = rig.plugin();
            plugin.keeps_settings.set(true);
            plugin.turn_knob(99);
            drop(plugin);
            cx.update(|cx| match way {
                "close" => close_project(cx),
                "quit" => quit_now(cx),
                _ => perform(
                    StartEvent::Open {
                        path: rig.folder().join("Next.moss"),
                    },
                    cx,
                ),
            });
            cx.run_until_parked();
            let lost = format!(
                "Moss did not get the last settings of “Fake Gain” on “Voice”. Open “{way}” again \
                 and check the sound."
            );
            let next = (way == "open").then_some("Next");
            assert_eq!(open_project_name(cx).as_deref(), next, "{way}");
            match way {
                "open" => assert_eq!(newest_notice(cx), lost),
                "close" => assert_eq!(start_error(cx), lost),
                "quit" => assert_eq!(cx.pending_prompt().map(|it| it.0), Some(lost)),
                _ => unreachable!(),
            }
        }
    }

    #[gpui::test]
    fn close_and_quit_capture_the_last_plugin_turn_before_asking(cx: &mut TestAppContext) {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let (rig, _server, _relay, open) = shared_project(cx);
        let slot = open.update(cx, |w, _| {
            let s = w.session_mut();
            let track = s
                .edit(|e| e.add_track(moss_project_model::TrackKind::Audio, "Voice", None))
                .unwrap();
            s.insert_plugin(track, crate::presenters::support::effect(), None)
                .unwrap()
        });
        for (action, leaving, knob) in [
            (close_project as fn(&mut App), Leaving::Close, 17),
            (quit, Leaving::Quit, 29),
        ] {
            crate::presenters::support::until([], "plug-in and server ready", |_| {
                open.update(cx, |w, cx| {
                    w.tick(cx);
                    w.session().slot_state(slot).status == moss_project_session::SlotStatus::Ready
                        && leave_question(w.session_mut(), leaving).is_none()
                })
            });
            rig.plugin().turn_knob(knob);
            cx.update(action);
            let question = cx.pending_prompt().expect("plug-in settings pending").0;
            assert!(
                question.contains("plug-in settings") && question.contains(leaving.anyway()),
                "{question}"
            );
            open.update(cx, |w, _| {
                let hash = w
                    .project()
                    .slot(slot)
                    .unwrap()
                    .state
                    .expect("captured before asking");
                let store = moss_media_files::Store::open(rig.song().join("files")).unwrap();
                let bytes =
                    std::fs::read(store.path(&moss_media_files::Hash(hash.0)).unwrap()).unwrap();
                assert_eq!(bytes[1], knob);
            });
            cx.simulate_prompt_answer("Cancel");
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn closing_or_quitting_asks_about_unsent_relay_edits(cx: &mut TestAppContext) {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let (_rig, _server, _relay, open) = shared_project(cx);
        for (action, label) in [(close_project as fn(&mut App), "Close"), (quit, "Quit")] {
            open.update(cx, |w, cx| {
                w.with_session(cx, |session| session.save().unwrap())
            });
            cx.update(action);
            let question = cx.pending_prompt().expect("pending changes").0;
            assert!(
                question.contains("change") && question.contains(label),
                "{question}"
            );
            cx.simulate_prompt_answer("Cancel");
            cx.run_until_parked();
            assert!(cx.update(|cx| project(cx) == Some(&open)));
        }
    }

    #[gpui::test]
    fn cancelling_the_switch_leaves_both_projects_as_they_were(cx: &mut TestAppContext) {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let (_rig, _server, _relay, open) = shared_project(cx);
        let mut other = Rig::new("Ben");
        other.close();
        let path = other.song();
        let local = path.join("local");
        let before = std::fs::read(&local).unwrap();
        open.update(cx, |w, _| w.session_mut().save().unwrap());

        perform_and_wait(StartEvent::Open { path }, cx);
        let question = cx.pending_prompt().expect("pending changes").0;
        assert!(question.contains("change") && question.contains("Close"));
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();

        assert!(cx.update(|cx| project(cx) == Some(&open)));
        assert_eq!(std::fs::read(local).unwrap(), before);
        cx.update(close_window).unwrap();
        cx.run_until_parked();
    }

    #[gpui::test]
    fn switching_projects_asks_about_a_recording_started_while_opening(cx: &mut TestAppContext) {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let (_rig, _server, _relay, open) = shared_project(cx);
        let mut other = Rig::new("Ben");
        other.close();

        let _input = cx.update(|cx| {
            prepare_replacement(other.song(), open.clone(), None, cx);
            open.update(cx, |w, _| {
                let s = w.session_mut();
                let track = s
                    .edit(|e| e.add_track(moss_project_model::TrackKind::Audio, "Voice", None))
                    .unwrap();
                let input = s.use_offline_input(1);
                s.arm_track(track, true);
                s.play();
                s.record().unwrap();
                input
            })
        });
        cx.run_until_parked();

        let question = cx.pending_prompt().expect("pending recording").0;
        assert!(question.contains("recording") && question.contains("Close"));
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert!(cx.update(|cx| {
            project(cx) == Some(&open) && open.read(cx).session().transport().recording
        }));
        assert!(moss_project_model::ProjectFolder::keep_closed(&other.song()).is_ok());
        cx.update(close_window).unwrap();
        cx.run_until_parked();
    }

    #[gpui::test]
    fn joining_the_open_project_keeps_its_server_running(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        let invite = open.update(cx, |w, cx| {
            w.with_session(cx, |session| {
                session.share().unwrap();
                session.sharing().invite.clone().unwrap()
            })
        });
        perform_and_wait(
            StartEvent::Join {
                invite: format!("  {invite}\n"),
                folder: rig.folder().to_owned(),
                name: "Second copy".into(),
            },
            cx,
        );
        assert!(cx.update(|cx| project(cx) == Some(&open)));
        assert!(!rig.folder().join("Second copy.moss").exists());
    }

    #[gpui::test]
    fn opening_the_same_shared_copy_keeps_its_server_running(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        let music = rig.folder().join("Music");
        let folder = rig.folder().join("Songs");
        std::fs::create_dir(&folder).unwrap();
        if !crate::links::symlink(&folder, &music) {
            return;
        }
        begin(&rig, &[], cx);
        new_project_in(&music, "Song", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        let invite = open.update(cx, |w, cx| {
            w.with_session(cx, |session| {
                session.share().unwrap();
                session.sharing().invite.as_ref().unwrap().parse().unwrap()
            })
        });

        perform_and_wait(
            StartEvent::OpenSession {
                path: folder.join("Song.moss"),
                invite,
                left: false,
            },
            cx,
        );
        assert!(!cx.has_pending_prompt());
        assert!(cx.update(|cx| {
            project(cx) == Some(&open) && open.read(cx).session().sharing().is_host
        }));
        cx.update(close_project);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn choosing_the_open_session_ignores_the_case_of_the_server_name(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        let path = rig.song();
        let mut invite = moss_sharing::Invite {
            address: "Relay.moss.test:8443".parse().unwrap(),
            project: [1; 16],
            secret: [2; 32],
        };
        {
            let me = rig.profile.me().clone();
            let mut editor = moss_project_model::Editor::create(&path, me).unwrap();
            editor
                .folder_mut()
                .unwrap()
                .update_local(|local| local.invite = Some(invite.to_string()))
                .unwrap();
        }
        begin(&rig, &[], cx);
        perform_and_wait(StartEvent::Open { path: path.clone() }, cx);
        cx.simulate_prompt_answer("Stay Offline");
        cx.run_until_parked();
        let open = cx.update(|cx| project(cx).unwrap().clone());
        cx.update(join_with_invite);
        cx.run_until_parked();
        assert!(start_window(cx).is_some());

        invite.address = "relay.moss.test:8443".parse().unwrap();
        perform_and_wait(
            StartEvent::OpenSession {
                path,
                invite,
                left: false,
            },
            cx,
        );
        assert!(start_window(cx).is_none());
        assert!(cx.update(|cx| project(cx) == Some(&open)));
    }

    #[gpui::test]
    fn a_stale_session_choice_keeps_the_open_project(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Other", cx);
        new_project(&rig, "Song", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        let invite = open.update(cx, |w, cx| {
            w.with_session(cx, |session| {
                session.share().unwrap();
                session.sharing().invite.clone().unwrap()
            })
        });

        for name in ["Gone.moss", "Other.moss"] {
            cx.update(join_with_invite);
            cx.run_until_parked();
            let chooser = start_window(cx).unwrap();
            perform_and_wait(
                StartEvent::OpenSession {
                    path: rig.folder().join(name),
                    invite: invite.parse().unwrap(),
                    left: false,
                },
                cx,
            );
            assert!(cx.update(|cx| {
                project(cx) == Some(&open) && open.read(cx).session().sharing().is_host
            }));
            assert!(start_window(cx).unwrap() != chooser);
            assert!(start_error(cx).contains("This folder now holds another project."));
        }
        cx.update(close_project);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn stopping_sharing_during_an_open_check_keeps_the_project(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        let invite = open.update(cx, |w, cx| {
            w.with_session(cx, |session| {
                session.share().unwrap();
                session.sharing().invite.as_ref().unwrap().parse().unwrap()
            })
        });
        let event = StartEvent::OpenSession {
            path: rig.song(),
            invite,
            left: false,
        };
        let id = check(&event).unwrap();
        assert!(id.is_some());
        open.update(cx, |w, cx| {
            w.with_session(cx, |session| session.stop_sharing().unwrap());
        });

        cx.update(|cx| open_project(event, id, cx));
        cx.run_until_parked();
        assert!(cx.update(|cx| project(cx) == Some(&open)));
        assert_eq!(
            start_error(cx),
            "Sharing has changed. Choose a session again."
        );
    }

    fn newest_notice(cx: &mut TestAppContext) -> String {
        cx.update(|cx| {
            let workspace = project(cx).unwrap().read(cx);
            let notice = workspace.notices.newest_first().next();
            notice.map(|n| n.text.to_string()).unwrap_or_default()
        })
    }

    fn profile_notices(cx: &mut TestAppContext) -> usize {
        cx.update(|cx| {
            let workspace = project(cx).unwrap().read(cx);
            workspace
                .notices
                .newest_first()
                .filter(|notice| notice.text.as_ref() == PROFILE_NOTICE)
                .count()
        })
    }

    #[gpui::test]
    fn an_update_that_moss_finds_by_itself_is_installed_at_the_end(cx: &mut TestAppContext) {
        let (rig, place) = (Rig::without_project("Ann"), Place::new());
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        cx.update(|cx| {
            place.install(cx);
            updates::look(cx);
        });
        cx.run_until_parked();
        let notice = newest_notice(cx);
        assert!(notice.contains("Moss 99.1.0 is ready"), "{notice}");
        assert!(!cx.has_pending_prompt(), "it must not interrupt anybody");
        assert_eq!(place.installed_version(), "Moss 0.0.1 (abc1234)");
        cx.update(|cx| updates::at_quit(cx));
        assert_eq!(place.installed_version(), "Moss 99.1.0 (abc1234)");
    }

    #[gpui::test]
    fn who_does_not_want_updates_gets_one_only_after_asking(cx: &mut TestAppContext) {
        let (rig, place) = (Rig::without_project("Ann"), Place::new());
        begin(&rig, &[], cx);
        cx.update(|cx| {
            settings_window::change_settings(cx, |s| s.update_by_itself = false).unwrap();
            place.install(cx);
            updates::look(cx);
        });
        cx.run_until_parked();
        cx.update(|cx| updates::at_quit(cx));
        assert_eq!(place.installed_version(), "Moss 0.0.1 (abc1234)");

        // The start window is the only one.
        cx.update(updates::check);
        cx.run_until_parked();
        updates::tests::assert_offer(cx, "Louder.\n\nFaster.");
        updates::tests::click(cx, "later");
        cx.run_until_parked();
        cx.update(|cx| updates::at_quit(cx));
        assert_eq!(place.installed_version(), "Moss 99.1.0 (abc1234)");
    }

    #[gpui::test]
    fn closing_the_offer_or_pressing_escape_decides_nothing(cx: &mut TestAppContext) {
        let (rig, place) = (Rig::without_project("Ann"), Place::new());
        begin(&rig, &[], cx);
        let notes = include_str!("../../../scripts/ui-tests/notes-027.md");
        cx.update(|cx| {
            settings_window::change_settings(cx, |s| s.update_by_itself = false).unwrap();
            place.stage_with_notes(notes, cx);
        });
        for escape in [false, true] {
            cx.update(updates::check);
            cx.run_until_parked();
            let handle = updates::tests::assert_offer(cx, notes);
            if escape {
                cx.simulate_keystrokes(handle, "escape");
            } else {
                handle
                    .update(cx, |_, window, _| window.remove_window())
                    .unwrap();
            }
            cx.run_until_parked();
            assert!(!cx.windows().contains(&handle));
            assert!(cx.update(Place::take_restart).is_none());
            cx.update(|cx| updates::at_quit(cx));
            assert_eq!(place.installed_version(), "Moss 0.0.1 (abc1234)");
        }
    }

    #[cfg(feature = "drive")]
    #[gpui::test]
    fn the_driver_answers_all_update_buttons_by_name(cx: &mut TestAppContext) {
        let (rig, place) = (Rig::without_project("Ann"), Place::new());
        begin(&rig, &[], cx);
        cx.update(|cx| {
            settings_window::change_settings(cx, |s| s.update_by_itself = false).unwrap();
            place.stage_with_notes("New", cx);
        });
        for button in ["OK", "When I Quit", "Restart Now"] {
            cx.update(|cx| {
                crate::drive::choose(button, cx);
                if button == "OK" {
                    updates::whats_new(cx);
                } else {
                    updates::check(cx);
                }
            });
            cx.run_until_parked();
            if button == "Restart Now" {
                assert!(cx.update(Place::take_restart).is_some());
            } else {
                assert_eq!(cx.windows().len(), 1);
                assert!(cx.update(Place::take_restart).is_none());
                assert_eq!(cx.update(updates::tests::wanted), button == "When I Quit");
            }
        }
    }

    #[gpui::test]
    fn a_restart_opens_the_same_project_again(cx: &mut TestAppContext) {
        let (rig, place) = (Rig::without_project("Ann"), Place::new());
        begin(&rig, &["--mute"], cx);
        new_project(&rig, "Song", cx);
        cx.update(|cx| {
            place.install(cx);
            updates::check(cx);
        });
        cx.run_until_parked();
        assert!(newest_notice(cx).contains("downloads version 99.1.0"));
        let offer = updates::tests::assert_offer(cx, "Louder.\n\nFaster.");
        cx.simulate_keystrokes(offer, "enter");
        cx.run_until_parked();
        assert_eq!(open_project_name(cx), None, "it is closed and saved");
        let song = rig.folder().join("Song.moss").into_os_string();
        let options = cx.update(Place::take_restart).unwrap();
        assert_eq!(options, ["--mute".into(), song]);
    }

    #[gpui::test]
    fn a_restart_for_the_language_leaves_a_waiting_update_alone(cx: &mut TestAppContext) {
        let (rig, place) = (Rig::without_project("Ann"), Place::new());
        begin(&rig, &["--mute"], cx);
        new_project(&rig, "Song", cx);
        cx.update(|cx| {
            assert!(updates_by_itself(cx));
            place.stage_with_notes("Louder.", cx);
            restart(cx);
        });
        cx.run_until_parked();
        assert_eq!(open_project_name(cx), None, "it is closed and saved");
        let song = rig.folder().join("Song.moss").into_os_string();
        let options = cx.update(Place::take_restart).unwrap();
        assert_eq!(options, ["--mute".into(), song]);
        cx.update(|cx| updates::at_quit(cx));
        assert_eq!(place.installed_version(), "Moss 0.0.1 (abc1234)");
        // The next Moss has it, and changes to it when it quits.
        cx.update(|cx| {
            place.reopen(cx);
            assert_eq!(updates::ready(cx).unwrap().to_string(), "99.1.0");
            updates::at_quit(cx);
        });
        assert_eq!(place.installed_version(), "Moss 99.1.0 (abc1234)");
    }

    #[gpui::test]
    fn a_restart_for_the_language_keeps_the_promise_of_an_update(cx: &mut TestAppContext) {
        let (rig, place) = (Rig::without_project("Ann"), Place::new());
        begin(&rig, &[], cx);
        cx.update(|cx| {
            settings_window::change_settings(cx, |s| s.update_by_itself = false).unwrap();
            place.stage_with_notes("Louder.", cx);
            updates::check(cx);
        });
        cx.run_until_parked();
        updates::tests::click(cx, "later");
        cx.run_until_parked();
        cx.update(restart);
        cx.run_until_parked();
        assert!(cx.update(Place::take_restart).is_some());
        cx.update(|cx| updates::at_quit(cx));
        assert_eq!(place.installed_version(), "Moss 99.1.0 (abc1234)");
    }

    #[gpui::test]
    fn what_nobody_can_open_again_only_quits(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        cx.update(|cx| {
            assert!(!updates::can_restart(cx));
            restart(cx);
        });
        cx.run_until_parked();
        assert_eq!(open_project_name(cx), None);
        cx.update(|cx| updates::at_quit(cx));
    }

    #[gpui::test]
    fn a_manual_check_joins_the_automatic_one(cx: &mut TestAppContext) {
        let (rig, place) = (Rig::without_project("Ann"), Place::new());
        begin(&rig, &[], cx);
        cx.update(|cx| {
            place.install(cx);
            updates::look(cx);
            updates::check(cx);
        });
        cx.run_until_parked();
        assert_eq!(place.log(), ["latest", "file"]);
        updates::tests::assert_offer(cx, "Louder.\n\nFaster.");
        updates::tests::click(cx, "later");
        cx.run_until_parked();
        assert!(!cx.has_pending_prompt());
        assert_eq!(place.installed_version(), "Moss 0.0.1 (abc1234)");
    }

    #[gpui::test]
    fn restart_after_save_as_reopens_the_edited_copy_with_its_profile(cx: &mut TestAppContext) {
        let (rig, place) = (Rig::without_project("Ann"), Place::new());
        let profile = rig.profile.folder().to_str().unwrap();
        begin(&rig, &["--profile", profile, "--mute"], cx);
        new_project(&rig, "Original", cx);
        let copy = rig.folder().join("冬 & Spring.moss");
        cx.update(|cx| {
            let open = project(cx).unwrap().clone();
            open.update(cx, |w, cx| {
                w.with_session(cx, |session| {
                    session.save_as(&copy).unwrap();
                    session.edit(|e| e.rename_project("After Save As")).unwrap();
                })
            });
            place.install(cx);
            updates::check(cx);
        });
        cx.run_until_parked();
        updates::tests::click(cx, "accept");
        cx.run_until_parked();
        let args = Args::parse(cx.update(Place::take_restart).unwrap().into_iter()).unwrap();
        assert_eq!(args.profile.as_deref(), Some(rig.profile.folder()));
        assert!(args.mute);
        assert_eq!(args.project.as_ref(), Some(&copy));
        let (session, repair) = Session::open(&copy, rig.setup()).unwrap();
        assert_eq!(repair, None);
        assert_eq!(session.project().name(), "After Save As");
    }

    #[gpui::test]
    fn cancelling_a_restart_keeps_the_shared_project_open(cx: &mut TestAppContext) {
        let (rig, place) = (Rig::without_project("Ann"), Place::new());
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        let invite = open.update(cx, |w, cx| {
            w.with_session(cx, |session| {
                session.share().unwrap();
                session.sharing().invite.clone().unwrap()
            })
        });
        let mut ben = Rig::without_project("Ben");
        ben.join(&invite);
        crate::presenters::support::until([&mut ben], "Ben is online", |_| {
            open.update(cx, |w, cx| {
                w.tick(cx);
                w.session()
                    .people()
                    .iter()
                    .any(|p| p.is_online && p.name == "Ben")
            })
        });
        cx.update(|cx| {
            place.install(cx);
            updates::check(cx);
        });
        cx.run_until_parked();
        updates::tests::click(cx, "accept");
        cx.run_until_parked();
        // For another language, Moss asks the same.
        for is_for_the_language in [false, true] {
            if is_for_the_language {
                cx.update(restart);
                cx.run_until_parked();
            }
            let question = cx.pending_prompt().unwrap().0;
            assert!(question.contains("Ben"), "{question}");
            cx.simulate_prompt_answer("Cancel");
            cx.run_until_parked();
            assert!(cx.update(Place::take_restart).is_none());
        }
        assert!(
            cx.update(|cx| project(cx) == Some(&open) && open.read(cx).session().sharing().is_host)
        );
        assert_eq!(place.installed_version(), "Moss 0.0.1 (abc1234)");
    }

    #[gpui::test]
    fn quitting_or_restarting_keeps_commands_from_the_shared_song(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Anna");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        let invite = open.update(cx, |w, cx| {
            w.with_session(cx, |session| {
                session.share().unwrap();
                session.sharing().invite.clone().unwrap()
            })
        });
        let mut ben = Rig::without_project("Ben");
        ben.join(&invite);
        crate::presenters::support::until([&mut ben], "Ben is online", |_| {
            open.update(cx, |w, cx| {
                w.tick(cx);
                w.session()
                    .people()
                    .iter()
                    .any(|p| p.is_online && p.name == "Ben")
            })
        });

        let mut window = in_project_window(cx);
        let shortcut = commands::pressed("alt-cmd-s");
        for leave in [quit as fn(&mut App), restart] {
            let before = tracks(cx);
            cx.update(leave);
            cx.run_until_parked();
            assert!(cx.pending_prompt().unwrap().0.contains("Ben"));
            window.update(|window, cx| window.simulate_next_frame(cx));
            window.simulate_keystrokes(&shortcut);
            window.dispatch_action(commands::NewAudio);
            assert_eq!(tracks(cx), before);

            cx.simulate_prompt_answer("Cancel");
            cx.run_until_parked();
            window.update(|window, cx| window.simulate_next_frame(cx));
            window.simulate_keystrokes(&shortcut);
            assert_eq!(tracks(cx).len(), before.len() + 1);
        }
    }

    #[gpui::test]
    fn an_open_offer_follows_automatic_checks(cx: &mut TestAppContext) {
        let (rig, place) = (Rig::without_project("Ann"), Place::new());
        begin(&rig, &[], cx);
        cx.update(|cx| {
            place.stage_with_notes("First", cx);
            updates::check(cx);
        });
        cx.run_until_parked();
        updates::tests::assert_offer(cx, "First");
        place.replace_release("99.2.0");
        cx.update(updates::look);
        cx.run_until_parked();
        assert_eq!(
            updates::tests::notes_title(cx).as_deref(),
            Some("Moss 99.2.0 is ready.")
        );
        place.take_release_back();
        cx.update(updates::look);
        cx.run_until_parked();
        assert!(updates::tests::notes_title(cx).is_none());
    }

    #[gpui::test]
    fn a_republished_version_uses_the_new_digest(cx: &mut TestAppContext) {
        let (rig, place) = (Rig::without_project("Ann"), Place::new());
        begin(&rig, &[], cx);
        cx.update(|cx| {
            place.install(cx);
            updates::look(cx);
        });
        cx.run_until_parked();
        place.replace_release("99.1.0");
        cx.update(updates::look);
        cx.run_until_parked();
        cx.update(|cx| updates::at_quit(cx));
        assert_eq!(place.installed_version(), "Moss 99.1.0 (def5678)");
    }

    #[gpui::test]
    fn a_release_that_was_taken_back_is_not_installed(cx: &mut TestAppContext) {
        let (rig, place) = (Rig::without_project("Ann"), Place::new());
        begin(&rig, &[], cx);
        cx.update(|cx| {
            place.install(cx);
            updates::look(cx);
        });
        cx.run_until_parked();
        assert!(cx.update(|cx| updates::ready(cx)).is_some());
        place.take_release_back();
        cx.update(updates::look);
        cx.run_until_parked();
        assert!(cx.update(|cx| updates::ready(cx)).is_none());
        cx.update(|cx| updates::at_quit(cx));
        assert_eq!(place.installed_version(), "Moss 0.0.1 (abc1234)");
    }

    #[gpui::test]
    fn switching_off_updates_during_a_check_must_not_promise_installation(cx: &mut TestAppContext) {
        let (rig, place) = (Rig::without_project("Ann"), Place::new());
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        cx.update(|cx| {
            place.install(cx);
            updates::look(cx);
            settings_window::change_settings(cx, |s| s.update_by_itself = false).unwrap();
        });
        cx.run_until_parked();
        let notice = newest_notice(cx);
        cx.update(|cx| updates::at_quit(cx));
        assert_eq!(place.installed_version(), "Moss 0.0.1 (abc1234)");
        assert!(!notice.contains("You get it when you quit"), "{notice}");
    }

    #[gpui::test]
    fn an_open_reports_a_missing_project_after_the_check(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "One", cx);
        let before = newest_notice(cx);

        let path = rig.folder().join("Gone.moss");
        cx.update(|cx| {
            perform(StartEvent::Open { path }, cx);
            let workspace = project(cx).unwrap().read(cx);
            let notice = workspace.notices.newest_first().next();
            assert_eq!(
                notice.map(|n| n.text.as_ref()).unwrap_or_default(),
                before.as_str()
            );
        });

        cx.run_until_parked();
        assert!(newest_notice(cx).contains("“Gone.moss” is not a Moss project"));
        assert_eq!(open_project_name(cx).as_deref(), Some("One"));
        assert!(start_window(cx).is_none());
    }

    #[gpui::test]
    fn create_reports_a_taken_name_after_the_check(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "One", cx);
        cx.update(|cx| show_start(None, cx));
        cx.run_until_parked();

        let event = StartEvent::New {
            folder: rig.folder().to_owned(),
            name: "One".into(),
        };
        let window = start_window(cx).unwrap();
        cx.update(|cx| {
            perform_event(event, false, cx);
            assert!(window.read(cx).unwrap().error().is_none());
        });

        cx.run_until_parked();
        assert!(start_error(cx).contains("“One” already exists here"));
        assert_eq!(open_project_name(cx).as_deref(), Some("One"));
    }

    #[gpui::test]
    fn an_open_from_the_menu_waits_for_the_previous_check(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "One", cx);
        cx.update(|cx| {
            let path = rig.folder().join("First.moss");
            perform(StartEvent::Open { path }, cx);
            let path = rig.folder().join("Second.moss");
            cx.dispatch_action(&commands::OpenRecent { path });
        });
        cx.run_until_parked();
        assert!(newest_notice(cx).contains("“First.moss” is not a Moss project"));

        cx.executor().advance_clock(REQUESTS_INTERVAL);
        cx.run_until_parked();
        assert!(newest_notice(cx).contains("“Second.moss” is not a Moss project"));
        assert_eq!(open_project_name(cx).as_deref(), Some("One"));
    }

    #[gpui::test]
    fn closing_the_chooser_cancels_a_create_that_is_still_being_checked(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "One", cx);
        cx.update(|cx| show_start(None, cx));
        cx.run_until_parked();

        cx.update(|cx| {
            let event = StartEvent::New {
                folder: rig.folder().to_owned(),
                name: "Two".into(),
            };
            perform_event(event, false, cx);
            perform_event(StartEvent::Close, false, cx);
        });
        cx.run_until_parked();
        assert_eq!(open_project_name(cx).as_deref(), Some("One"));
        assert!(start_window(cx).is_none());
        assert!(!rig.folder().join("Two.moss").exists());
    }

    #[gpui::test]
    fn closing_the_project_cancels_an_open_that_is_still_being_checked(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Two", cx);
        new_project(&rig, "One", cx);

        cx.update(|cx| {
            let path = rig.folder().join("Two.moss");
            perform(StartEvent::Open { path }, cx);
            close_project(cx);
        });
        cx.run_until_parked();
        assert_eq!(open_project_name(cx), None);
        assert!(start_window(cx).is_some());
    }

    #[gpui::test]
    fn closing_also_forgets_what_was_chosen_during_a_check(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        for name in ["Three", "Two", "One"] {
            new_project(&rig, name, cx);
        }
        let choose_two_songs = |cx: &mut App| {
            for name in ["Two.moss", "Three.moss"] {
                let path = rig.folder().join(name);
                perform(StartEvent::Open { path }, cx);
            }
        };

        cx.update(|cx| show_start(None, cx));
        cx.run_until_parked();
        cx.update(|cx| {
            choose_two_songs(cx);
            perform(StartEvent::Close, cx);
        });
        cx.executor().advance_clock(REQUESTS_INTERVAL);
        cx.run_until_parked();
        assert_eq!(open_project_name(cx).as_deref(), Some("One"));

        cx.update(|cx| {
            choose_two_songs(cx);
            close_project(cx);
        });
        cx.executor().advance_clock(REQUESTS_INTERVAL);
        cx.run_until_parked();
        assert_eq!(open_project_name(cx), None);
        assert!(start_window(cx).is_some());
    }

    #[gpui::test]
    fn closing_the_only_chooser_can_ask_to_quit_during_a_check(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);

        cx.update(|cx| {
            cx.global_mut::<Application>().saving.push("Rock".into());
            let event = StartEvent::New {
                folder: rig.folder().to_owned(),
                name: "One".into(),
            };
            perform_event(event, false, cx);
            perform_event(StartEvent::Close, false, cx);
        });
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(open_project_name(cx), None);
        assert!(start_window(cx).is_some());
        assert!(!rig.folder().join("One.moss").exists());
    }

    #[gpui::test]
    fn cancelling_quit_lets_an_open_that_was_being_checked_finish(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Two", cx);
        new_project(&rig, "One", cx);

        cx.update(|cx| {
            let path = rig.folder().join("Two.moss");
            perform(StartEvent::Open { path }, cx);
            cx.global_mut::<Application>().saving.push("Rock".into());
            quit(cx);
        });
        assert!(cx.has_pending_prompt());
        cx.run_until_parked();
        assert_eq!(open_project_name(cx).as_deref(), Some("One"));

        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        cx.executor().advance_clock(REQUESTS_INTERVAL);
        cx.run_until_parked();
        assert_eq!(open_project_name(cx).as_deref(), Some("Two"));
    }

    #[gpui::test]
    fn what_cannot_be_opened_does_not_close_the_open_project(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "One", cx);
        for path in ["Nothing.moss", "One"] {
            let path = rig.folder().join(path);
            perform_and_wait(StartEvent::Open { path }, cx);
        }
        // This name is taken.
        new_project(&rig, "One", cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("One"));
        let problems = cx.update(|cx| {
            let workspace = project(cx).unwrap().read(cx);
            workspace.notices.newest_first().count()
        });
        assert_eq!(problems, 3);
        assert!(start_window(cx).is_none());
    }

    #[gpui::test]
    fn a_damaged_project_is_reported_in_the_open_project(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        let path = rig.folder().join("Damaged.moss");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("changes.log"), "no song").unwrap();

        perform_and_wait(StartEvent::Open { path }, cx);

        assert!(cx.update(|cx| project(cx) == Some(&open)));
        assert!(start_window(cx).is_none());
        assert!(newest_notice(cx).contains("“Damaged” is not a Moss project"));
        cx.update(close_window).unwrap();
        cx.run_until_parked();
    }

    /// What File > New from Template shows above its line, in brackets if it is grey.
    fn templates_in_menu(cx: &mut TestAppContext) -> Vec<String> {
        in_file_menu("New from Template", cx)
    }

    /// The items of a menu in there, up to the first line.
    fn in_file_menu(menu: &str, cx: &mut TestAppContext) -> Vec<String> {
        let wanted = menu;
        use gpui::OwnedMenuItem::{Action, Submenu};
        let menus = cx.update(|cx| cx.get_menus()).unwrap();
        let file = menus.into_iter().find(|menu| menu.name == "File").unwrap();
        let menu = file.items.into_iter().find_map(|item| match item {
            Submenu(menu) if menu.name == wanted => Some(menu),
            _ => None,
        });
        let name = |item| match item {
            Action {
                name,
                disabled,
                checked,
                ..
            } => Some(match (disabled, checked) {
                (true, _) => format!("({name})"),
                (_, true) => format!("✓ {name}"),
                _ => name,
            }),
            _ => None,
        };
        menu.unwrap().items.into_iter().map_while(name).collect()
    }

    fn template(rig: &Rig, name: &str) -> Template {
        Template::named(rig.profile.folder(), name).unwrap()
    }

    fn begin_from(template: &Template, cx: &mut TestAppContext) {
        let template = template.clone();
        cx.update(|cx| cx.dispatch_action(&commands::NewFromTemplate { template }));
        cx.run_until_parked();
    }

    fn in_project_window(cx: &mut TestAppContext) -> gpui::VisualTestContext {
        let window = cx.update(|cx| cx.global::<Application>().project.as_ref().unwrap().0);
        gpui::VisualTestContext::from_window(window.into(), cx)
    }

    fn add_track(name: &str, cx: &mut TestAppContext) {
        let document = cx.update(|cx| project(cx).unwrap().clone());
        document.update(cx, |w, cx| {
            let kind = moss_project_model::TrackKind::Instrument;
            w.edit(cx, |e| e.add_track(kind, name, None)).unwrap();
        });
    }

    fn tracks(cx: &mut TestAppContext) -> Vec<String> {
        cx.update(|cx| {
            let project = project(cx).unwrap().read(cx).project();
            let tracks = project.strips_in_order().into_iter();
            tracks
                .filter(|t| t.id != moss_project_model::TrackId::OUTPUT)
                .map(|t| t.name.clone())
                .collect()
        })
    }

    fn start_error(cx: &mut TestAppContext) -> String {
        let window = start_window(cx).expect("the start window");
        let error = cx.update(|cx| window.read(cx).unwrap().error().map(str::to_owned));
        error.unwrap_or_default()
    }

    #[gpui::test]
    fn a_project_is_saved_as_a_template_and_others_begin_from_it(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        assert_eq!(templates_in_menu(cx), ["(No Templates)"]);
        new_project(&rig, "Song", cx);
        add_track("Organ", cx);
        let mut window = in_project_window(cx);
        window.dispatch_action(commands::SaveAsTemplate);
        window.simulate_input("a/b");
        window.simulate_keystrokes("enter");
        assert!(window.debug_bounds("template").is_some(), "no such name");
        window.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
        window.simulate_input("Rock");
        window.simulate_keystrokes("enter");
        window.run_until_parked();
        assert!(window.debug_bounds("template").is_none());
        assert_eq!(newest_notice(cx), "Saved the template “Rock”.");
        assert_eq!(templates_in_menu(cx), ["Rock"]);
        assert_eq!(open_project_name(cx).as_deref(), Some("Song"));

        // The same name asks first. Most disks take this for the same.
        add_track("Bass", cx);
        window.dispatch_action(commands::SaveAsTemplate);
        window.simulate_input(match template(&rig, "ROCK").exists() {
            true => "ROCK",
            false => "Rock",
        });
        window.simulate_keystrokes("enter");
        let question = cx.pending_prompt().expect("a question").0;
        assert_eq!(question, "Replace the template “Rock”?");
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        window.simulate_keystrokes("enter");
        cx.simulate_prompt_answer("Replace");
        cx.run_until_parked();
        assert!(window.debug_bounds("template").is_none());
        assert_eq!(newest_notice(cx), "Saved the template “Rock”.");
        add_track("Not in the template", cx);

        begin_from(&template(&rig, "Rock"), cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("Untitled 1"));
        assert_eq!(tracks(cx), ["Organ", "Bass"]);
        assert!(rig.folder().join("Untitled 1.moss").is_dir());
        assert!(start_window(cx).is_none());
        begin_from(&template(&rig, "Rock"), cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("Untitled 2"));

        // Also while the template itself is the open project, which is closed first.
        let path = Template::folder(rig.profile.folder())
            .join("..")
            .join("Templates")
            .join("Rock.moss");
        perform_and_wait(StartEvent::Open { path }, cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("Rock"));
        add_track("Piano", cx);
        begin_from(&template(&rig, "Rock"), cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("Untitled 3"));
        assert_eq!(tracks(cx), ["Organ", "Bass", "Piano"]);
    }

    #[gpui::test]
    fn a_locked_template_keeps_the_current_song_playing(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        let other = Rig::without_project("Ben");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        save_as_template("Rock", &[], cx);
        cx.run_until_parked();
        let rock = template(&rig, "Rock");
        let (locked, _) = Session::prepare_open(&rock.path, other.profile.me().clone()).unwrap();
        let open = cx.update(|cx| project(cx).unwrap().clone());
        let windows = cx.windows();
        open.update(cx, |w, _| w.session_mut().play());

        begin_from(&rock, cx);

        let problem = "The template “Rock” is open as a project. Close it and try again.";
        assert!(cx.update(|cx| project(cx) == Some(&open)));
        assert!(cx.update(|cx| open.read(cx).session().transport().playing));
        assert_eq!(cx.windows(), windows);
        assert_eq!(newest_notice(cx), problem);
        assert!(!rig.folder().join("Untitled 1.moss").exists());

        cx.update(|cx| show_start(None, cx));
        cx.run_until_parked();
        let start = start_window(cx).unwrap();
        perform_and_wait(
            StartEvent::FromTemplate {
                template: rock.clone(),
                folder: rig.folder().to_owned(),
                name: "Two".into(),
            },
            cx,
        );
        assert_eq!(
            start_window(cx).map(AnyWindowHandle::from),
            Some(AnyWindowHandle::from(start))
        );
        assert_eq!(start_error(cx), problem);
        assert!(cx.update(|cx| project(cx) == Some(&open)));
        assert!(!rig.folder().join("Two.moss").exists());

        drop(locked);
        begin_from(&rock, cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("Untitled 1"));
        assert!(start_window(cx).is_none());
    }

    #[gpui::test]
    fn saving_as_while_a_template_is_checked_keeps_the_copy_open(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        save_as_template("Rock", &[], cx);
        cx.run_until_parked();
        let rock = template(&rig, "Rock");
        let open = cx.update(|cx| project(cx).unwrap().clone());
        let copy = rig.folder().join("Copy.moss");
        cx.update(|cx| {
            perform(
                StartEvent::FromTemplate {
                    template: rock.clone(),
                    folder: rig.folder().to_owned(),
                    name: "One".into(),
                },
                cx,
            );
            assert!(project(cx) == Some(&open));
            open.update(cx, |w, _| w.session_mut().save_as(&copy).unwrap());
        });
        cx.run_until_parked();

        assert!(cx.update(|cx| project(cx) == Some(&open)));
        assert_eq!(open_project_name(cx).as_deref(), Some("Copy"));
        assert!(rock.keep_closed().is_ok());
        assert!(!rig.folder().join("One.moss").exists());
    }

    #[gpui::test]
    fn cancelling_the_start_window_abandons_the_template(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        save_as_template("Rock", &[], cx);
        cx.run_until_parked();
        let rock = template(&rig, "Rock");
        let open = cx.update(|cx| project(cx).unwrap().clone());
        cx.update(|cx| show_start(None, cx));
        cx.run_until_parked();
        assert!(start_window(cx).is_some());

        cx.update(|cx| {
            perform(
                StartEvent::FromTemplate {
                    template: rock.clone(),
                    folder: rig.folder().to_owned(),
                    name: "One".into(),
                },
                cx,
            );
            perform(StartEvent::Close, cx);
        });
        cx.run_until_parked();

        assert!(start_window(cx).is_none());
        assert!(cx.update(|cx| project(cx) == Some(&open)));
        assert!(rock.keep_closed().is_ok());
        assert!(!rig.folder().join("One.moss").exists());
    }

    #[gpui::test]
    fn a_template_check_leaves_a_project_question_open(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        save_as_template("Rock", &[], cx);
        cx.run_until_parked();
        let rock = template(&rig, "Rock");
        let open = cx.update(|cx| project(cx).unwrap().clone());
        let answer = cx.update(|cx| {
            perform(
                StartEvent::FromTemplate {
                    template: rock.clone(),
                    folder: rig.folder().to_owned(),
                    name: "One".into(),
                },
                cx,
            );
            let window = cx.global::<Application>().project.as_ref().unwrap().0;
            window
                .update(cx, |_, window, cx| {
                    file_dialogs::ask("A question", None, &[n!("Cancel")], window, cx)
                })
                .unwrap()
        });
        cx.run_until_parked();

        assert!(cx.has_pending_prompt());
        assert!(cx.update(|cx| project(cx) == Some(&open)));
        assert!(rock.keep_closed().is_ok());
        assert!(!rig.folder().join("One.moss").exists());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        drop(answer);
        assert!(!cx.has_pending_prompt());
    }

    #[gpui::test]
    fn changing_alternatives_while_a_template_is_checked_keeps_the_alternative_open(
        cx: &mut TestAppContext,
    ) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        save_as_template("Rock", &[], cx);
        cx.run_until_parked();
        let rock = template(&rig, "Rock");
        let open = cx.update(|cx| project(cx).unwrap().clone());
        let alternative = cx.update(|cx| {
            new_from_template(rock.clone(), cx);
            assert!(project(cx) == Some(&open));
            open.update(cx, |w, _| w.session_mut().new_alternative("Slow").unwrap())
        });
        cx.run_until_parked();

        assert!(cx.update(|cx| project(cx) == Some(&open)));
        assert_eq!(
            cx.update(|cx| open.read(cx).session().editor().alternative()),
            alternative
        );
        assert!(rock.keep_closed().is_ok());
        assert!(!rig.folder().join("Untitled 1.moss").exists());
    }

    #[gpui::test]
    fn a_template_with_an_unusable_recording_keeps_the_song_open(cx: &mut TestAppContext) {
        use std::fs;

        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        open.update(cx, |w, cx| {
            w.edit(cx, |e| {
                e.add_track(moss_project_model::TrackKind::Audio, "Voice", None)
            })
            .unwrap();
        });
        let files = moss_media_files::Store::open(rig.folder().join("Song.moss/files")).unwrap();
        let file = arrive(&files);
        add_take(file, cx);
        save_as_template("Rock", &[], cx);
        cx.run_until_parked();
        let rock = template(&rig, "Rock");
        let copied = rock.path.join("files").join(format!("{file}.wav"));
        fs::remove_file(&copied).unwrap();
        fs::create_dir(&copied).unwrap();

        begin_from(&rock, cx);

        assert!(cx.update(|cx| project(cx) == Some(&open)));
        assert!(newest_notice(cx).contains("regular file"));
        assert!(!rig.folder().join("Untitled 1.moss").exists());

        fs::remove_dir(&copied).unwrap();
        begin_from(&rock, cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("Untitled 1"));
    }

    fn title_of_window(cx: &mut TestAppContext) -> String {
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        in_project_window(cx).window_title().unwrap_or_else(|| {
            // The window has opened with this one, and nobody has set another.
            cx.update(|cx| title(project(cx).unwrap().read(cx), cx))
        })
    }

    /// The title of the window, and File > Project Alternatives.
    fn alternatives(cx: &mut TestAppContext) -> (String, Vec<String>) {
        let title = title_of_window(cx);
        (title, in_file_menu("Project Alternatives", cx))
    }

    fn shown(title: &str, menu: &[&str]) -> (String, Vec<String>) {
        (
            title.into(),
            menu.iter().map(|name| (*name).into()).collect(),
        )
    }

    #[gpui::test]
    fn the_file_menu_and_the_title_show_the_alternatives(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        let no_song = ["New Alternative…", "Edit Alternatives…"];
        assert_eq!(in_file_menu("Project Alternatives", cx), no_song);
        new_project(&rig, "Low Tide", cx);
        assert_eq!(alternatives(cx), shown("Low Tide", &["✓ Main"]));

        let mut window = in_project_window(cx);
        window.dispatch_action(commands::NewAlternative);
        window.simulate_keystrokes(&crate::commands::pressed("cmd-a backspace enter"));
        assert!(window.debug_bounds("new-alternative").is_some(), "no name");
        window.simulate_input("Slow");
        window.simulate_keystrokes("enter");
        assert!(window.debug_bounds("new-alternative").is_none());
        assert_eq!(
            alternatives(cx),
            shown("Low Tide – Slow", &["Main", "✓ Slow"])
        );
        add_track("Pad", cx);

        let main = commands::OpenAlternative { id: ChangeId::MAIN };
        window.dispatch_action(main);
        assert_eq!(alternatives(cx), shown("Low Tide", &["✓ Main", "Slow"]));
        assert!(tracks(cx).is_empty());

        // It opens as it was left.
        let slow = cx.update(|cx| {
            let session = project(cx).unwrap().read(cx).session();
            session.editor().alternatives()[1].id
        });
        window.dispatch_action(commands::OpenAlternative { id: slow });
        let path = rig.folder().join("Low Tide.moss");
        cx.update(close_project);
        cx.run_until_parked();
        assert_eq!(in_file_menu("Project Alternatives", cx), no_song);
        perform_and_wait(StartEvent::Open { path }, cx);
        let expected = shown("Low Tide – Slow", &["Main", "✓ Slow"]);
        assert_eq!(alternatives(cx), expected);
        assert_eq!(tracks(cx), ["Pad"]);

        // The same in a shared song, also with those of somebody else.
        let document = cx.update(|cx| project(cx).unwrap().clone());
        document.update(cx, |w, _| w.session_mut().share().unwrap());
        assert_eq!(alternatives(cx), expected);
        new_project(&rig, "Together", cx);
        let document = cx.update(|cx| project(cx).unwrap().clone());
        document.update(cx, |w, _| w.session_mut().share().unwrap());
        document.update(cx, |w, cx| {
            let new = alternatives_of_ben(w.session().editor(), rig.folder());
            w.edit(cx, |e| e.receive(new)).unwrap();
        });
        cx.run_until_parked();
        assert_eq!(alternatives(cx), shown("Together", &["✓ Main", "Slow"]));
    }

    #[gpui::test]
    fn another_person_changes_the_tabs_title_and_file_menu(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Anna");
        begin(&rig, &[], cx);
        new_project(&rig, "Low Tide", cx);
        let document = cx.update(|cx| project(cx).unwrap().clone());
        let (slow, mut ben) = document.update(cx, |w, _| {
            let anna = w.session_mut();
            let slow = anna.new_alternative("Slow").unwrap();
            (slow, crate::ui_tests::alternatives::join_ben(anna))
        });
        let mut window = in_project_window(cx);
        let tab = "alternative-tab-1";
        assert_eq!(
            alternatives(cx),
            shown("Low Tide – Slow", &["Main", "✓ Slow"])
        );
        let width = window.debug_bounds(tab).unwrap().size.width;
        let wait = |ben: &mut Rig, cx: &mut TestAppContext, name: &str, gone: bool| {
            use crate::presenters::support::attempts;
            let has_name = |session: &Session| {
                session
                    .alternatives()
                    .get(1)
                    .is_some_and(|it| it.name == name && it.is_gone == gone)
            };
            for () in attempts() {
                ben.tick();
                title_of_window(cx);
                if has_name(ben) && document.read_with(cx, |w, _| has_name(w.session())) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            panic!("waited for too long: {name}, deleted: {gone}");
        };
        wait(&mut ben, cx, "Slow", false);
        ben.rename_alternative(slow, "The Longer Take").unwrap();
        wait(&mut ben, cx, "The Longer Take", false);
        let renamed = shown("Low Tide – The Longer Take", &["Main", "✓ The Longer Take"]);
        assert_eq!(alternatives(cx), renamed);
        assert!(window.debug_bounds(tab).unwrap().size.width > width);

        window.dispatch_action(commands::OpenAlternative { id: ChangeId::MAIN });
        assert_eq!(
            alternatives(cx),
            shown("Low Tide", &["✓ Main", "The Longer Take"])
        );
        ben.delete_alternative(slow).unwrap();
        wait(&mut ben, cx, "The Longer Take", true);
        assert_eq!(alternatives(cx), shown("Low Tide", &["✓ Main"]));
        assert!(window.debug_bounds(tab).is_none());
    }

    #[gpui::test]
    fn the_list_renames_deletes_and_brings_back(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Low Tide", cx);
        let document = cx.update(|cx| project(cx).unwrap().clone());
        document.update(cx, |w, _| {
            for name in ["Slow", "Short"] {
                w.session_mut().new_alternative(name).unwrap();
            }
        });
        let mut window = in_project_window(cx);
        let click = |window: &mut gpui::VisualTestContext, name: &'static str| {
            let at = window.debug_bounds(name).expect(name).center();
            window.simulate_click(at, Default::default());
        };
        window.dispatch_action(commands::EditAlternatives);
        // Neither Main nor the open one can go, and Main has its name for ever.
        click(&mut window, "alternative-delete-2");
        for name in ["alternative-rename-0", "alternative-delete-0"] {
            assert!(window.debug_bounds(name).is_none());
        }
        click(&mut window, "alternative-0");
        window.simulate_keystrokes("backspace");
        let all = ["Main", "Slow", "✓ Short"];
        assert_eq!(alternatives(cx), shown("Low Tide – Short", &all));

        window.simulate_keystrokes("down");
        click(&mut window, "alternative-rename-1");
        window.simulate_keystrokes(&crate::commands::pressed("cmd-a backspace enter"));
        window.simulate_input("Slower");
        window.simulate_keystrokes("enter");
        let all = ["Main", "Slower", "✓ Short"];
        assert_eq!(alternatives(cx), shown("Low Tide – Short", &all));
        assert!(window.debug_bounds("alternatives-deleted").is_none());
        window.simulate_keystrokes("backspace");
        let rest = ["Main", "✓ Short"];
        assert_eq!(alternatives(cx), shown("Low Tide – Short", &rest));
        assert!(window.debug_bounds("alternative-1").is_none());
        click(&mut window, "alternatives-deleted");
        click(&mut window, "alternative-restore-1");
        assert_eq!(alternatives(cx), shown("Low Tide – Short", &all));
        window.simulate_keystrokes("enter");
        assert!(window.debug_bounds("edit-alternatives").is_none());
    }

    /// It comes from somebody else.
    fn arrive(files: &moss_media_files::Store) -> moss_media_files::Hash {
        files.put_bytes(b"of somebody else", "wav").unwrap()
    }

    /// The shared project “Song” has one region, whose file is not here yet.
    fn song_that_waits(rig: &Rig, cx: &mut TestAppContext) -> moss_media_files::Store {
        new_project(rig, "Song", cx);
        let files = rig.folder().join("Song.moss/files");
        let files = moss_media_files::Store::open(files).unwrap();
        let file = arrive(&files);
        std::fs::remove_file(files.path(&file).unwrap()).unwrap();
        let document = cx.update(|cx| project(cx).unwrap().clone());
        document.update(cx, |w, cx| {
            let kind = moss_project_model::TrackKind::Audio;
            w.edit(cx, |e| e.add_track(kind, "Voice", None)).unwrap();
        });
        add_take(file, cx);
        document.update(cx, |w, _| w.session_mut().share().unwrap());
        files
    }

    /// A region of this file on the first track.
    fn add_take(file: moss_media_files::Hash, cx: &mut TestAppContext) {
        let recording = moss_project_model::NewRecording {
            file: moss_project_model::FileHash(file.0),
            frames: 1_000,
            beat_zero: 0,
            bpm: None,
            follow_tempo: false,
        };
        let document = cx.update(|cx| project(cx).unwrap().clone());
        document.update(cx, |w, cx| {
            w.edit(cx, |e| {
                let track = e.project().tracks_in_order()[0].id;
                e.add_recording(track, recording, 0, 0, "Take")
            })
            .unwrap();
        });
    }

    /// Goes through the dialog, with these answers to its questions.
    fn save_as_template(name: &str, answers: &[&str], cx: &mut TestAppContext) {
        let mut window = in_project_window(cx);
        window.dispatch_action(commands::SaveAsTemplate);
        window.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
        window.simulate_input(name);
        window.simulate_keystrokes("enter");
        for answer in answers {
            cx.simulate_prompt_answer(answer);
            cx.run_until_parked();
        }
        assert!(!cx.has_pending_prompt());
        template_dialog_closes(cx);
    }

    /// It can wait for a plug-in, by the real clock.
    fn template_dialog_closes(cx: &mut TestAppContext) {
        let mut window = in_project_window(cx);
        let until = std::time::Instant::now() + Duration::from_secs(30);
        while window.debug_bounds("template").is_some() {
            assert!(std::time::Instant::now() < until, "the dialog stays");
            std::thread::sleep(Duration::from_millis(1));
            cx.executor().advance_clock(Duration::from_millis(50));
            cx.run_until_parked();
        }
    }

    fn gain_settings(project: &moss_project_model::Project) -> moss_project_model::FileHash {
        let voice = project
            .tracks_in_order()
            .into_iter()
            .find(|track| track.name == "Voice")
            .unwrap();
        project.slots(voice.id)[0].state.unwrap()
    }

    #[gpui::test]
    fn a_template_names_a_plugin_that_does_not_give_its_settings(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        add_ready_gain(&open, cx);
        let before = cx.update(|cx| gain_settings(open.read(cx).project()));
        let plugin = rig.plugin();
        plugin.keeps_settings.set(true);
        plugin.turn_knob(99);

        save_as_template("Rock", &[], cx);
        cx.run_until_parked();
        plugin.keeps_settings.set(false);

        let next = template(&rig, "Rock")
            .begin(&rig.folder().join("Next.moss"), rig.profile.me().clone())
            .unwrap();
        assert_eq!(gain_settings(next.project()), before);
        assert_eq!(
            newest_notice(cx),
            "Saved the template “Rock”. Moss did not get the last settings of “Fake Gain” on \
             “Voice”."
        );
    }

    #[gpui::test]
    fn the_window_goes_on_while_a_template_waits_for_a_plugin(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        add_ready_gain(&open, cx);
        let before = cx.update(|cx| gain_settings(open.read(cx).project()));
        let plugin = rig.plugin();
        plugin.keeps_settings.set(true);
        plugin.turn_knob(99);
        let saved = || -> Vec<_> {
            let all = Template::all(rig.profile.folder()).into_iter();
            all.map(|template| template.name).collect()
        };
        let mut window = in_project_window(cx);
        window.dispatch_action(commands::SaveAsTemplate);
        window.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
        window.simulate_input("Rock");
        window.simulate_keystrokes("enter");
        assert!(window.debug_bounds("template").is_some(), "it waits");

        // Another name takes the order back.
        window.simulate_input("s");
        plugin.keeps_settings.set(false);
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert!(saved().is_empty());

        plugin.keeps_settings.set(true);
        plugin.turn_knob(98);
        window.simulate_keystrokes("enter");
        assert!(window.debug_bounds("template").is_some(), "it waits again");
        plugin.keeps_settings.set(false);
        template_dialog_closes(cx);
        cx.run_until_parked();
        assert_eq!(saved(), ["Rocks"]);
        let next = template(&rig, "Rocks")
            .begin(&rig.folder().join("Next.moss"), rig.profile.me().clone())
            .unwrap();
        let now = cx.update(|cx| gain_settings(open.read(cx).project()));
        assert_ne!(now, before);
        assert_eq!(gain_settings(next.project()), now);
        assert_eq!(newest_notice(cx), "Saved the template “Rocks”.");
    }

    #[gpui::test]
    fn a_template_gives_the_usual_notice_when_the_plugin_answers(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        add_ready_gain(&open, cx);
        let before = cx.update(|cx| gain_settings(open.read(cx).project()));
        rig.plugin().turn_knob(99);

        save_as_template("Rock", &[], cx);
        cx.run_until_parked();

        let next = template(&rig, "Rock")
            .begin(&rig.folder().join("Next.moss"), rig.profile.me().clone())
            .unwrap();
        let saved = gain_settings(next.project());
        assert_ne!(saved, before);
        assert_eq!(
            saved,
            cx.update(|cx| gain_settings(open.read(cx).project()))
        );
        assert_eq!(newest_notice(cx), "Saved the template “Rock”.");
    }

    fn wait_for_files(cx: &mut TestAppContext) {
        cx.executor().advance_clock(FILES_EVERY);
        cx.run_until_parked();
    }

    fn unsaved_templates(cx: &mut TestAppContext) -> Vec<String> {
        cx.update(|cx| cx.global::<Application>().saving.clone())
    }

    #[gpui::test]
    fn the_window_does_not_announce_a_copy_superseded_before_its_turn(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        add_track("Organ", cx);
        let rock = template(&rig, "Rock");
        let document = cx.update(|cx| project(cx).unwrap().clone());
        let older = document.update(cx, |w, _| w.session_mut().copy_for(&rock).unwrap());
        add_track("Bass", cx);
        let newer = document.update(cx, |w, _| w.session_mut().copy_for(&rock).unwrap());
        let before = newest_notice(cx);
        cx.update(|cx| save_template(older, true, false, document, cx));
        // The first step only hands the copy to a worker.
        assert!(cx.executor().tick());
        drop(newer.write(true).unwrap());
        cx.run_until_parked();

        assert!(unsaved_templates(cx).is_empty());
        assert_eq!(newest_notice(cx), before);
        let written = moss_project_model::ProjectFolder::glance(&rock.path).unwrap();
        assert!(!written.is_damaged);
        assert_eq!(written.project.track_count(), 2);
    }

    #[gpui::test]
    fn a_newer_template_ends_the_wait_of_an_older_one(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        let files = song_that_waits(&rig, cx);
        save_as_template("Rock", &["Save Anyway"], cx);
        save_as_template("Rock", &["Replace", "Wait"], cx);
        // Whoever changes their mind does not end the wait.
        let mut window = in_project_window(cx);
        window.dispatch_action(commands::SaveAsTemplate);
        window.simulate_input("Rock");
        window.simulate_keystrokes("enter");
        for answer in ["Replace", "Cancel"] {
            cx.simulate_prompt_answer(answer);
            cx.run_until_parked();
        }
        window.simulate_keystrokes("escape");
        wait_for_files(cx);
        assert_eq!(unsaved_templates(cx), ["Rock"]);
        add_track("Newer", cx);
        save_as_template("Rock", &["Replace", "Save Anyway"], cx);
        assert_eq!(newest_notice(cx), "Saved the template “Rock”.");
        wait_for_files(cx);
        assert!(unsaved_templates(cx).is_empty(), "nobody is asked any more");

        // The last of two that wait is the one that is saved.
        save_as_template("Pop", &["Wait"], cx);
        add_track("Last", cx);
        save_as_template("Pop", &["Wait"], cx);
        wait_for_files(cx);
        assert_eq!(unsaved_templates(cx), ["Pop"]);
        arrive(&files);
        wait_for_files(cx);
        assert!(unsaved_templates(cx).is_empty());
        begin_from(&template(&rig, "Rock"), cx);
        assert_eq!(tracks(cx), ["Voice", "Newer"]);
        begin_from(&template(&rig, "Pop"), cx);
        assert_eq!(tracks(cx), ["Voice", "Newer", "Last"]);
    }

    #[gpui::test]
    fn a_template_does_not_wait_for_what_cannot_come(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        song_that_waits(&rig, cx);
        let document = cx.update(|cx| project(cx).unwrap().clone());
        let is_given_up = |name: &str, cx: &mut TestAppContext| {
            assert_eq!(unsaved_templates(cx), [name]);
            wait_for_files(cx);
            let expected = format!(
                "The template “{name}” was not saved. Not all files of the others can arrive \
                 any more. Save it again to go without them."
            );
            assert_eq!(newest_notice(cx), expected);
            assert!(unsaved_templates(cx).is_empty());
            assert!(!template(&rig, name).exists());
        };
        save_as_template("Moved", &["Wait"], cx);
        let elsewhere = rig.folder().join("Elsewhere.moss");
        document.update(cx, |w, _| {
            let session = w.session_mut();
            session.save_as_confirmed(&elsewhere, true).unwrap();
            session.share().unwrap();
        });
        is_given_up("Moved", cx);
        save_as_template("Alone", &["Wait"], cx);
        document.update(cx, |w, _| w.session_mut().stop_sharing().unwrap());
        is_given_up("Alone", cx);
        // Now nobody is asked.
        save_as_template("Alone", &[], cx);
        assert_eq!(newest_notice(cx), "Saved the template “Alone”.");
    }

    /// Chooses Save As… until a question or the copy is there, and gives the question.
    fn save_as(name: &'static str, cx: &mut TestAppContext) -> Option<String> {
        let window = cx.update(|cx| cx.global::<Application>().project.as_ref().unwrap().0);
        window.update(cx, ProjectWindow::save_as).unwrap();
        cx.simulate_new_path_selection(move |folder| Some(folder.join(name)));
        cx.run_until_parked();
        cx.pending_prompt().map(|(question, _)| question)
    }

    #[gpui::test]
    fn closing_during_save_as_waits_for_the_copy(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        add_track("Voice", cx);
        let path = rig.folder().join("Copy.moss");
        cx.update(|cx| {
            let document = project(cx).unwrap().clone();
            save_project_as(document.clone(), &path, &BTreeSet::new(), cx);
            assert!(document.read(cx).saving_as);
            close_project(cx);
            assert!(!document.read(cx).is_closed());
        });
        cx.run_until_parked();
        assert!(path.join("changes.log").is_file());
        assert!(rig.folder().join("Song.moss").join("changes.log").is_file());
        assert!(start_window(cx).is_some());
        assert_eq!(open_project_name(cx), None);
        perform_and_wait(StartEvent::Open { path }, cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("Copy"));
        assert!(tracks(cx).iter().any(|name| name == "Voice"));
    }

    #[gpui::test]
    fn an_edit_during_save_as_does_not_hold_it_up(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let path = rig.folder().join("Copy.moss");
        cx.update(|cx| {
            let document = project(cx).unwrap().clone();
            save_project_as(document, &path, &BTreeSet::new(), cx);
        });
        add_track("Later", cx);
        cx.run_until_parked();
        assert_eq!(open_project_name(cx).as_deref(), Some("Copy"));
        assert!(tracks(cx).iter().any(|name| name == "Later"));
        cx.update(close_project);
        cx.run_until_parked();
        perform_and_wait(StartEvent::Open { path }, cx);
        assert!(tracks(cx).iter().any(|name| name == "Later"));
    }

    #[gpui::test]
    fn closing_during_a_failed_save_as_keeps_the_song_open(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let path = rig.folder().join("Taken.moss");
        std::fs::create_dir(&path).unwrap();
        let file = path.join("Keep");
        std::fs::write(&file, b"belongs to somebody else").unwrap();
        cx.update(|cx| {
            let document = project(cx).unwrap().clone();
            save_project_as(document.clone(), &path, &BTreeSet::new(), cx);
            assert!(document.read(cx).saving_as);
            close_project(cx);
            assert!(!document.read(cx).is_closed());
        });
        cx.run_until_parked();
        assert_eq!(open_project_name(cx).as_deref(), Some("Song"));
        assert!(newest_notice(cx).contains("exists already"));
        assert_eq!(
            std::fs::read(file).unwrap().as_slice(),
            b"belongs to somebody else"
        );
    }

    /// Lets this much time pass for the wait. No file comes meanwhile.
    fn look_for_files(seconds: u32, cx: &mut TestAppContext) -> Option<String> {
        for _ in 0..seconds * 2 {
            wait_for_files(cx);
        }
        cx.pending_prompt().map(|(question, _)| question)
    }

    /// Somebody else who is there in “Song”.
    fn ben(cx: &mut TestAppContext) -> Rig {
        let document = cx.update(|cx| project(cx).unwrap().clone());
        let invite = document.update(cx, |w, _| w.session().sharing().invite.clone().unwrap());
        let mut ben = Rig::without_project("Ben");
        ben.join(&invite);
        crate::presenters::support::until([&mut ben], "Ben is there", |_| {
            document.update(cx, |w, cx| {
                w.tick(cx);
                let people = w.session().people();
                people
                    .iter()
                    .any(|person| person.is_online && !person.is_me)
            })
        });
        ben
    }

    const ON_ITS_WAY: &str = "A file of the others is still on its way.";
    const NOBODY: &str = "Nobody who is here has 1 file of this song.";
    const NOT_COMING: &str = "1 file of this song has not come. Perhaps nobody who is here has it.";
    const BEN_STAYS: &str = "Ben is still working on this project.";

    #[gpui::test]
    fn a_template_asks_again_and_can_be_saved_without_the_file(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        song_that_waits(&rig, cx);
        let _ben = ben(cx);
        let mut window = in_project_window(cx);
        window.dispatch_action(commands::SaveAsTemplate);
        window.simulate_keystrokes("enter");
        assert_eq!(cx.pending_prompt().expect("a question").0, ON_ITS_WAY);
        cx.simulate_prompt_answer("Wait");
        cx.run_until_parked();
        assert!(window.debug_bounds("template").is_none());
        let song = template(&rig, "Song");
        add_track("Later", cx);
        assert_eq!(look_for_files(29, cx), None);
        wait_for_files(cx);
        assert!(!cx.has_pending_prompt());
        wait_for_files(cx);
        assert_eq!(
            cx.pending_prompt().expect("the second question").0,
            NOT_COMING
        );
        cx.simulate_prompt_answer("Wait");
        assert_eq!(look_for_files(56, cx), None);
        let document = cx.update(|cx| project(cx).unwrap().clone());
        let _input = document.update(cx, |w, _| {
            let session = w.session_mut();
            let input = session.use_offline_input(1);
            session.arm_track(session.project().tracks_in_order()[0].id, true);
            session.record().unwrap();
            input
        });
        assert_eq!(look_for_files(8, cx), None);
        document.update(cx, |w, _| {
            w.session_mut().stop();
            w.session_mut().cancel_recording();
        });
        assert_eq!(look_for_files(1, cx).as_deref(), Some(NOT_COMING));
        assert!(!song.exists());
        cx.simulate_prompt_answer("Save Without It");
        cx.run_until_parked();
        assert_eq!(newest_notice(cx), "Saved the template “Song”.");
        assert_eq!(song.path.join("files").read_dir().unwrap().count(), 0);
        let saved = ProjectFolder::glance(&song.path).unwrap();
        assert!(!saved.is_damaged);
        assert_eq!(saved.project.tracks_in_order().len(), 1);
        assert_eq!(saved.project.clips().count(), 1);
    }

    #[gpui::test]
    fn a_template_waits_longer_when_one_of_its_files_arrives(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        let files = song_that_waits(&rig, cx);
        add_take(moss_media_files::Hash([1; 32]), cx);
        let _ben = ben(cx);
        save_as_template("Rock", &["Wait"], cx);
        assert_eq!(look_for_files(28, cx), None);
        let arrived = arrive(&files);
        assert_eq!(look_for_files(28, cx), None);
        assert_eq!(look_for_files(4, cx).as_deref(), Some(NOT_COMING));
        cx.simulate_prompt_answer("Save Without It");
        cx.run_until_parked();
        let rock = template(&rig, "Rock");
        let copied = moss_media_files::Store::existing(&rock.path.join("files")).unwrap();
        assert_eq!(copied.list().unwrap(), [arrived]);
    }

    #[gpui::test]
    fn cancelling_the_wait_leaves_the_previous_template(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        song_that_waits(&rig, cx);
        let _ben = ben(cx);
        save_as_template("Rock", &["Save Anyway"], cx);
        add_track("Later", cx);
        add_take(moss_media_files::Hash([1; 32]), cx);
        save_as_template("Rock", &["Replace", "Wait"], cx);
        assert_eq!(look_for_files(28, cx), None);
        cx.update(quit);
        assert_eq!(
            look_for_files(4, cx).as_deref(),
            Some("The template “Rock” is not saved yet. Quit anyway?")
        );
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(
            look_for_files(1, cx).as_deref(),
            Some("2 files of this song have not come. Perhaps nobody who is here has them.")
        );
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert!(unsaved_templates(cx).is_empty());
        let rock = template(&rig, "Rock");
        let saved = ProjectFolder::glance(&rock.path).unwrap();
        assert!(!saved.is_damaged);
        assert_eq!(saved.project.tracks_in_order().len(), 1);
    }

    #[gpui::test]
    fn a_template_waits_for_the_open_question_before_asking_again(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        song_that_waits(&rig, cx);
        save_as_template("Rock", &["Wait"], cx);
        let mut window = in_project_window(cx);
        window.update(|window, cx| {
            cx.set_prompt_builder(file_dialogs::question);
            file_dialogs::ask(
                "Another question?",
                None,
                &[n!("OK"), n!("Cancel")],
                window,
                cx,
            )
            .detach();
            assert!(window.has_active_prompt());
        });
        let _ = look_for_files(32, cx);
        assert!(window.debug_bounds("answer-1").is_some());
        assert!(window.debug_bounds("answer-2").is_none());
        window.simulate_keystrokes("escape");
        window.simulate_event(gpui::KeyUpEvent {
            keystroke: commands::pressed_keystroke("escape"),
        });
        cx.run_until_parked();
        wait_for_files(cx);
        assert!(window.debug_bounds("answer-2").is_some());
        window.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(unsaved_templates(cx).is_empty());
        assert!(!template(&rig, "Rock").exists());
    }

    #[gpui::test]
    fn an_unreadable_source_ends_a_waiting_template(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        song_that_waits(&rig, cx);
        save_as_template("Rock", &["Wait"], cx);
        let files = rig.folder().join("Song.moss/files");
        std::fs::remove_dir(&files).unwrap();
        std::fs::write(&files, b"Not a directory").unwrap();
        wait_for_files(cx);
        assert!(unsaved_templates(cx).is_empty());
        assert!(!template(&rig, "Rock").exists());
        assert!(cx.update(|cx| {
            let workspace = project(cx).unwrap().read(cx);
            workspace.notices.newest_first().any(|notice| {
                notice
                    .text
                    .starts_with("The template “Rock” was not saved.")
            })
        }));
    }

    #[gpui::test]
    fn save_as_says_that_nobody_has_a_file(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        song_that_waits(&rig, cx);
        let document = cx.update(|cx| project(cx).unwrap().clone());
        crate::presenters::support::until([], "the server has said so", |_| {
            document.update(cx, |w, cx| {
                w.tick(cx);
                !w.session().missing_files().nobody.is_empty()
            })
        });
        for (answer, copy) in [("Cancel", "First"), ("Save Without It", "Second")] {
            assert_eq!(save_as(copy, cx).as_deref(), Some(NOBODY));
            cx.simulate_prompt_answer(answer);
            assert_eq!(look_for_files(1, cx), None);
            let copy = rig.folder().join(copy).with_extension("moss");
            assert_eq!(copy.exists(), answer != "Cancel");
        }
    }

    /// Ben does not have it either, but Moss cannot know that.
    #[gpui::test]
    fn save_as_asks_again_when_nothing_comes(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        let files = song_that_waits(&rig, cx);
        let ben = ben(cx);
        assert_eq!(save_as("First", cx).as_deref(), Some(ON_ITS_WAY));
        cx.simulate_prompt_answer("Wait");
        assert_eq!(look_for_files(28, cx), None);
        assert_eq!(look_for_files(4, cx).as_deref(), Some(NOT_COMING));
        // From then on, half as often.
        cx.simulate_prompt_answer("Wait");
        assert_eq!(look_for_files(56, cx), None);
        assert_eq!(look_for_files(8, cx).as_deref(), Some(NOT_COMING));
        cx.simulate_prompt_answer("Wait");
        // Nobody answers during a recording.
        let document = cx.update(|cx| project(cx).unwrap().clone());
        let _input = document.update(cx, |w, _| {
            let s = w.session_mut();
            let input = s.use_offline_input(1);
            s.arm_track(s.project().tracks_in_order()[0].id, true);
            s.record().unwrap();
            input
        });
        assert_eq!(look_for_files(130, cx), None);
        document.update(cx, |w, _| {
            w.session_mut().stop();
            w.session_mut().cancel_recording();
        });
        assert_eq!(look_for_files(1, cx).as_deref(), Some(NOT_COMING));
        cx.simulate_prompt_answer("Wait");
        let copy = rig.folder().join("First.moss");
        assert!(!copy.exists());
        arrive(&files);
        assert_eq!(look_for_files(1, cx).as_deref(), Some(BEN_STAYS));
        cx.simulate_prompt_answer("Save As");
        cx.run_until_parked();
        assert!(copy.join("files").read_dir().unwrap().next().is_some());
        drop(ben);
    }

    /// Whoever wants the copy now has said so only of the files that were missing then. They
    /// must not wait for the others without a word.
    #[gpui::test]
    fn save_as_asks_at_once_about_one_more_file(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        song_that_waits(&rig, cx);
        let ben = ben(cx);
        let copy = rig.folder().join("Copy.moss");
        assert_eq!(save_as("Copy", cx).as_deref(), Some(ON_ITS_WAY));
        add_take(moss_media_files::Hash([1; 32]), cx);
        cx.simulate_prompt_answer("Save Anyway");
        assert_eq!(look_for_files(1, cx).as_deref(), Some(ON_ITS_WAY));
        cx.simulate_prompt_answer("Save Anyway");
        assert_eq!(look_for_files(1, cx).as_deref(), Some(BEN_STAYS));
        // This question can be open for a long time, too.
        add_take(moss_media_files::Hash([2; 32]), cx);
        cx.simulate_prompt_answer("Save As");
        cx.run_until_parked();
        let refused = "3 files of this project have not arrived from the others yet";
        assert!(newest_notice(cx).starts_with(refused));
        assert!(!copy.exists());
        drop(ben);
    }

    /// Nobody has one of the files, and the server still has to send the other one.
    #[gpui::test]
    fn save_as_asks_about_both_kinds_of_files(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        let files = song_that_waits(&rig, cx);
        let sent = files.put_bytes(b"one more", "wav").unwrap();
        add_take(sent, cx);
        let document = cx.update(|cx| project(cx).unwrap().clone());
        crate::presenters::support::until([], "the server has one", |_| {
            document.update(cx, |w, cx| {
                w.tick(cx);
                let is_sent = w.session().sharing().uploads == Some(0);
                is_sent && !w.session().missing_files().nobody.is_empty()
            })
        });
        std::fs::remove_file(files.path(&sent).unwrap()).unwrap();
        let answers = ["Cancel", "Wait", "Save Anyway"];
        for (answer, copy) in answers.into_iter().zip(["First", "Second", "Third"]) {
            assert_eq!(save_as(copy, cx).as_deref(), Some(NOBODY));
            cx.simulate_prompt_answer("Save Without It");
            cx.run_until_parked();
            let question = cx.pending_prompt().map(|(question, _)| question);
            assert_eq!(question.as_deref(), Some(ON_ITS_WAY), "{answer}");
            cx.simulate_prompt_answer(answer);
            assert_eq!(look_for_files(1, cx), None);
            let copy = rig.folder().join(copy).with_extension("moss");
            assert_eq!(copy.exists(), answer == "Save Anyway");
        }
    }

    /// Whoever has chosen to wait takes the copy for made, whatever they do meanwhile.
    #[gpui::test]
    fn a_copy_that_waits_is_made_although_somebody_asks_to_close(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        let files = song_that_waits(&rig, cx);
        let ben = ben(cx);
        assert_eq!(save_as("Copy", cx).as_deref(), Some(ON_ITS_WAY));
        cx.simulate_prompt_answer("Wait");
        assert_eq!(look_for_files(1, cx), None);
        cx.update(close_project);
        assert_eq!(look_for_files(1, cx).as_deref(), Some(BEN_STAYS));
        arrive(&files);
        assert_eq!(look_for_files(2, cx).as_deref(), Some(BEN_STAYS));
        cx.simulate_prompt_answer("Cancel");
        assert_eq!(look_for_files(1, cx).as_deref(), Some(BEN_STAYS));
        cx.simulate_prompt_answer("Save As");
        cx.run_until_parked();
        let copy = rig.folder().join("Copy.moss");
        assert!(copy.join("files").read_dir().unwrap().next().is_some());
        drop(ben);
    }

    #[gpui::test]
    fn a_copy_that_waits_asks_after_stop_sharing(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        song_that_waits(&rig, cx);
        let ben = ben(cx);
        let document = cx.update(|cx| project(cx).unwrap().clone());
        let copy = |name| rig.folder().join(name).with_extension("moss");
        assert_eq!(save_as("First", cx).as_deref(), Some(ON_ITS_WAY));
        cx.simulate_prompt_answer("Wait");
        assert_eq!(look_for_files(1, cx), None);
        document.update(cx, |w, _| w.session_mut().stop_sharing().unwrap());
        assert_eq!(look_for_files(1, cx).as_deref(), Some(NOBODY));
        assert!(!copy("First").exists());
        cx.simulate_prompt_answer("Save Without It");
        assert_eq!(look_for_files(1, cx), None);
        assert!(copy("First").exists());
        drop(ben);
    }

    /// They have waited for one file only, so after this answer they take the copy for made.
    #[gpui::test]
    fn a_copy_that_goes_without_a_file_does_not_wait_for_a_new_one(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        song_that_waits(&rig, cx);
        let ben = ben(cx);
        assert_eq!(save_as("Copy", cx).as_deref(), Some(ON_ITS_WAY));
        cx.simulate_prompt_answer("Wait");
        assert_eq!(look_for_files(1, cx), None);
        drop(ben);
        let document = cx.update(|cx| project(cx).unwrap().clone());
        crate::presenters::support::until([], "Ben is gone", |_| {
            document.update(cx, |w, cx| {
                w.tick(cx);
                !w.session().missing_files().nobody.is_empty()
            })
        });
        assert_eq!(look_for_files(1, cx).as_deref(), Some(NOBODY));
        add_take(moss_media_files::Hash([1; 32]), cx);
        cx.simulate_prompt_answer("Save Without It");
        cx.run_until_parked();
        let question = cx.pending_prompt().map(|(question, _)| question);
        assert_eq!(question.as_deref(), Some(ON_ITS_WAY));
        cx.simulate_prompt_answer("Save Anyway");
        assert_eq!(look_for_files(1, cx), None);
        assert!(rig.folder().join("Copy.moss").exists());
    }

    #[gpui::test]
    fn a_template_waits_on_for_what_has_been_deleted_since(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        let files = song_that_waits(&rig, cx);
        save_as_template("Rock", &["Wait"], cx);
        let document = cx.update(|cx| project(cx).unwrap().clone());
        document.update(cx, |w, cx| {
            let clip = w.project().clips().next().unwrap().id;
            w.edit(cx, |e| e.delete_clips(&[clip])).unwrap();
        });
        wait_for_files(cx);
        assert_eq!(unsaved_templates(cx), ["Rock"]);
        arrive(&files);
        wait_for_files(cx);
        assert_eq!(newest_notice(cx), "Saved the template “Rock”.");
        let files = template(&rig, "Rock").path.join("files");
        assert_eq!(files.read_dir().unwrap().count(), 1);
    }

    #[gpui::test]
    fn a_template_can_wait_for_the_files_of_the_others(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        let files = song_that_waits(&rig, cx);
        let document = cx.update(|cx| project(cx).unwrap().clone());
        let mut window = in_project_window(cx);
        window.dispatch_action(commands::SaveAsTemplate);
        window.simulate_keystrokes("enter");
        let question = cx.pending_prompt().expect("a question").0;
        assert_eq!(question, "A file of the others is still on its way.");
        cx.simulate_prompt_answer("Wait");
        cx.run_until_parked();
        assert!(window.debug_bounds("template").is_none(), "one can go on");
        // It has what was there when it was saved.
        add_track("Later", cx);
        cx.executor().advance_clock(FILES_EVERY * 3);
        cx.run_until_parked();
        let song = template(&rig, "Song");
        assert!(!song.exists());
        for (action, label) in [(quit as fn(&mut App), "Quit"), (restart, "Restart")] {
            cx.update(action);
            let question = cx.pending_prompt().expect("a question").0;
            let expected = format!("The template “Song” is not saved yet. {label} anyway?");
            assert_eq!(question, expected);
            cx.simulate_prompt_answer("Cancel");
            cx.run_until_parked();
            assert_eq!(open_project_name(cx).as_deref(), Some("Song"));
        }
        arrive(&files);
        wait_for_files(cx);
        assert!(song.path.join("files").read_dir().unwrap().next().is_some());
        assert_eq!(templates_in_menu(cx), ["Song"]);

        // Without the project, nobody sends them.
        std::fs::remove_file(files.path(&arrive(&files)).unwrap()).unwrap();
        save_as_template("Rock", &["Wait"], cx);
        document
            .update(cx, |w, _| w.session_mut().stop_sharing())
            .unwrap();
        begin_from(&song, cx);
        assert_eq!(tracks(cx), ["Voice"]);
        wait_for_files(cx);
        assert!(!template(&rig, "Rock").exists());
        let notice = newest_notice(cx);
        assert!(notice.contains("“Rock” was not saved"), "{notice}");
    }

    #[gpui::test]
    fn moss_asks_before_it_ends_without_a_template(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        let is_saving = |cx: &mut TestAppContext| {
            cx.update(|cx| cx.global_mut::<Application>().saving = vec!["Rock".into()]);
        };
        // The start window ends Moss, too.
        is_saving(cx);
        perform_and_wait(StartEvent::Close, cx);
        let question = cx.pending_prompt().expect("a question").0;
        assert_eq!(
            question,
            "The template “Rock” is not saved yet. Quit anyway?"
        );
        // Only once.
        cx.update(quit);
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert!(!cx.has_pending_prompt());
        cx.update(|cx| cx.global_mut::<Application>().saving.clear());
        new_project(&rig, "Song", cx);
        // Without one, nobody is asked.
        cx.update(close_project);
        cx.run_until_parked();
        new_project(&rig, "Next", cx);
        is_saving(cx);
        cx.update(quit);
        cx.simulate_prompt_answer("Quit");
        cx.run_until_parked();
        assert_eq!(open_project_name(cx), None);
    }

    #[gpui::test]
    fn a_damaged_template_says_so_and_makes_no_project(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        // One that is gone does not even close the project.
        begin_from(&template(&rig, "Rock"), cx);
        assert_eq!(
            newest_notice(cx),
            "The template “Rock” is not there any more."
        );
        assert_eq!(open_project_name(cx).as_deref(), Some("Song"));
        let rock = template(&rig, "Rock").path;
        std::fs::create_dir_all(&rock).unwrap();
        std::fs::write(rock.join("changes.log"), b"nothing").unwrap();
        begin_from(&template(&rig, "Rock"), cx);
        let error = newest_notice(cx);
        assert!(error.contains("“Rock” is damaged"), "{error}");
        assert_eq!(open_project_name(cx).as_deref(), Some("Song"));
        // The same from the start window, which goes back to the project.
        cx.update(|cx| show_start(None, cx));
        cx.run_until_parked();
        begin_from(&template(&rig, "Rock"), cx);
        let error = start_error(cx);
        assert!(error.contains("“Rock” is damaged"), "{error}");
        perform_and_wait(StartEvent::Close, cx);
        assert!(start_window(cx).is_none());
        assert_eq!(open_project_name(cx).as_deref(), Some("Song"));
        assert!(!rig.folder().join("Untitled 1.moss").exists());

        // The same with any other project, until there is nothing to go back to.
        cx.update(|cx| show_start(None, cx));
        cx.run_until_parked();
        perform_and_wait(StartEvent::Open { path: rock.clone() }, cx);
        assert!(!start_error(cx).is_empty());
        assert_eq!(open_project_name(cx).as_deref(), Some("Song"));
        perform_and_wait(StartEvent::Close, cx);
        assert!(start_window(cx).is_none());
        cx.update(close_project);
        cx.run_until_parked();
        perform_and_wait(StartEvent::Open { path: rock }, cx);
        assert!(!start_error(cx).is_empty());
        assert_eq!(open_project_name(cx), None);
        let window = start_window(cx).unwrap();
        let mut window = gpui::VisualTestContext::from_window(window.into(), cx);
        assert!(window.debug_bounds("cancel-start").is_none());
        window.simulate_keystrokes("escape");
        assert!(start_window(cx).is_some() && !cx.has_pending_prompt());
    }

    fn start_note(cx: &mut TestAppContext) -> Option<String> {
        let window = start_window(cx).expect("the start window");
        cx.update(|cx| window.read(cx).unwrap().note().map(str::to_owned))
    }

    #[gpui::test]
    fn the_template_warning_reaches_the_start_window_after_close(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let document = cx.update(|cx| project(cx).unwrap().clone());
        add_ready_gain(&document, cx);
        let plugin = rig.plugin();
        plugin.keeps_settings.set(true);
        plugin.turn_knob(99);

        document.update(cx, |w, cx| {
            let rock = template(&rig, "Rock");
            let copy = w
                .with_session(cx, |session| session.copy_for(&rock))
                .unwrap();
            save_template(copy, false, false, document.clone(), cx);
        });
        // Asked again when the project closes, it answers. The template is older than that.
        plugin.keeps_settings.set(false);
        cx.update(close_project);
        cx.run_until_parked();
        wait_for_files(cx);

        assert!(template(&rig, "Rock").exists());
        assert_eq!(start_error(cx), "");
        assert_eq!(
            start_note(cx).as_deref(),
            Some(
                "Saved the template “Rock”. Moss did not get the last settings of “Fake Gain” on \
                 “Voice”."
            )
        );
    }

    #[gpui::test]
    fn a_project_stays_open_while_a_template_is_checked(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        save_as_template("Rock", &[], cx);
        cx.run_until_parked();
        let rock = template(&rig, "Rock");
        cx.update(|cx| {
            new_from_template(rock.clone(), cx);
            assert!(project(cx).is_some());
            std::fs::create_dir(rig.folder().join("Untitled 1.moss")).unwrap();
        });
        cx.run_until_parked();
        assert_eq!(open_project_name(cx).as_deref(), Some("Untitled 2"));

        cx.update(|cx| show_start(None, cx));
        cx.run_until_parked();
        let making = Rc::new(Cell::new(false));
        let heard = making.clone();
        cx.update(|cx| {
            let view = cx.global::<Application>().start.as_ref().unwrap().1.clone();
            cx.observe(&view, move |view, cx| {
                if view.read(cx).note() == Some("Making “Two” from the template “Rock”…")
                {
                    heard.set(true);
                }
            })
            .detach();
            let event = StartEvent::FromTemplate {
                template: rock,
                folder: rig.folder().to_owned(),
                name: "Two".into(),
            };
            perform_event(event, false, cx);
            assert!(project(cx).is_some());
        });
        cx.run_until_parked();
        assert!(making.get());
        assert_eq!(open_project_name(cx).as_deref(), Some("Two"));
        assert!(start_window(cx).is_none());

        // Who has closed a project still hears that its template is saved.
        let document = cx.update(|cx| project(cx).unwrap().clone());
        document.update(cx, |w, cx| {
            let jazz = template(&rig, "Jazz");
            let copy = w.with_session(cx, |session| session.copy_for(&jazz));
            save_template(copy.unwrap(), false, false, document.clone(), cx);
        });
        cx.update(close_project);
        cx.run_until_parked();
        wait_for_files(cx);
        let told = "Saved the template “Jazz”.";
        assert_eq!(start_note(cx).as_deref(), Some(told));
    }

    #[gpui::test]
    fn a_template_requested_while_busy_gets_the_next_free_name(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        save_as_template("Rock", &[], cx);
        cx.update(|cx| cx.global_mut::<Application>().is_busy = true);
        begin_from(&template(&rig, "Rock"), cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("Song"));
        std::fs::create_dir(rig.folder().join("Untitled 1.moss")).unwrap();

        cx.update(|cx| cx.global_mut::<Application>().is_busy = false);
        cx.executor().advance_clock(REQUESTS_INTERVAL);
        cx.run_until_parked();
        assert_eq!(open_project_name(cx).as_deref(), Some("Untitled 2"));
    }

    #[gpui::test]
    fn a_question_ends_with_its_window(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        cx.update(close_project);
        cx.run_until_parked();
        cx.update(|cx| {
            let path = rig.folder().join("Song.moss");
            perform(StartEvent::Open { path }, cx);
            cx.global_mut::<Application>().saving = vec!["Rock".into()];
            quit(cx);
        });
        assert!(cx.has_pending_prompt());
        // Nobody has answered, and the start window goes when the project opens.
        cx.run_until_parked();
        assert_eq!(open_project_name(cx).as_deref(), Some("Song"));
        assert!(start_window(cx).is_none());
        cx.update(close_project);
        cx.run_until_parked();
        assert_eq!(open_project_name(cx), None);
    }

    #[gpui::test]
    fn the_share_dialog_does_not_cover_that_of_a_template(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let mut window = in_project_window(cx);
        window.dispatch_action(commands::Share);
        window.dispatch_action(commands::SaveAsTemplate);
        window.dispatch_action(commands::Bounce);
        assert!(window.debug_bounds("template").is_none());
        let project = cx.update(|cx| cx.global::<Application>().project.as_ref().unwrap().0);
        let is_open = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let shell = project.read(cx).unwrap();
                [shell.share_dialog.is_some(), shell.bounce_dialog.is_some()]
            })
        };
        assert_eq!(is_open(cx), [true, false]);
    }

    #[gpui::test]
    fn templates_are_renamed_and_removed_in_the_start_window(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        let document = cx.update(|cx| project(cx).unwrap().clone());
        document.update(cx, |w, cx| {
            w.with_session(cx, |session| {
                for name in ["Rock", "Jazz"] {
                    let copy = session.copy_for(&template(&rig, name)).unwrap();
                    copy.write(false).unwrap().unwrap();
                }
            });
        });
        // The menu finds out when somebody comes back from another program.
        cx.update(look_for_templates);
        cx.run_until_parked();
        assert_eq!(templates_in_menu(cx), ["Jazz", "Rock"]);
        cx.update(close_project);
        cx.run_until_parked();
        let in_window = |cx: &mut TestAppContext| -> Vec<String> {
            let window = start_window(cx).unwrap();
            cx.update(|cx| {
                let templates = &window.read(cx).unwrap().data().templates;
                templates.iter().map(|it| it.name.clone()).collect()
            })
        };
        assert_eq!(in_window(cx), ["Jazz", "Rock"]);

        let rename = |to: &str| StartEvent::RenameTemplate {
            template: template(&rig, "Rock"),
            name: to.into(),
        };
        perform_and_wait(rename("Jazz"), cx);
        let error = start_error(cx);
        assert_eq!(
            error,
            "There is already a template named “Jazz”. Choose another name."
        );
        perform_and_wait(rename("Blues"), cx);
        assert_eq!(in_window(cx), ["Blues", "Jazz"]);
        assert_eq!(templates_in_menu(cx), ["Blues", "Jazz"]);

        // Nothing here may reach the Trash of whoever runs this test.
        let blues = template(&rig, "Blues");
        let trash = || StartEvent::TrashTemplate(template(&rig, "Blues"));
        perform_and_wait(trash(), cx);
        let question = cx.pending_prompt().expect("a question").0;
        assert_eq!(question, "Move the template “Blues” to the Trash?");
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        let _open = blues.keep_closed().unwrap();
        perform_and_wait(trash(), cx);
        cx.simulate_prompt_answer("Move to Trash");
        cx.run_until_parked();
        let error = start_error(cx);
        assert!(error.contains("“Blues” is open as a project"), "{error}");
        assert_eq!(in_window(cx), ["Blues", "Jazz"]);
    }

    /// What the start window lists.
    fn recents(cx: &mut TestAppContext) -> Vec<String> {
        let window = start_window(cx).unwrap();
        cx.update(|cx| {
            let recents = &window.read(cx).unwrap().data().recents;
            recents.iter().map(|it| it.name.clone()).collect()
        })
    }

    /// As the menu in the start window does it.
    fn trash(name: &str, cx: &mut TestAppContext) {
        let window = start_window(cx).unwrap();
        let event = cx.update(|cx| {
            let recents = &window.read(cx).unwrap().data().recents;
            let recent = recents.iter().find(|it| it.name == name).unwrap();
            StartEvent::TrashProject {
                path: recent.path.clone(),
                id: recent.id.clone(),
            }
        });
        perform_and_wait(event, cx);
    }

    #[gpui::test]
    fn a_project_goes_to_the_trash_after_one_question(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        for name in ["One", "Two"] {
            new_project(&rig, name, cx);
            cx.update(close_project);
            cx.run_until_parked();
        }
        let path = rig.folder().join("One.moss");
        let in_trash = rig.folder().join("Trash/One.moss");
        trash("One", cx);
        let (question, detail) = cx.pending_prompt().expect("a question");
        assert_eq!(question, "Move the project “One” to the Trash?");
        assert_eq!(
            detail,
            "All its recordings go with it. Until you empty the Trash, you can put it back."
        );
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert!(path.is_dir());

        // Another Moss opens it while the question waits.
        trash("One", cx);
        let (other, _) = Session::open(&path, rig.setup()).unwrap();
        cx.simulate_prompt_answer("Move to Trash");
        cx.run_until_parked();
        assert_eq!(start_error(cx), "“One” is open. Close it and try again.");
        assert!(path.is_dir());
        trash("One", cx);
        assert!(cx.pending_prompt().is_none(), "it is open already");
        other.close().unwrap();

        // Another project has come to the same place.
        trash("One", cx);
        let moved = rig.folder().join("Moved.moss");
        std::fs::rename(&path, &moved).unwrap();
        std::fs::rename(rig.folder().join("Two.moss"), &path).unwrap();
        cx.simulate_prompt_answer("Move to Trash");
        cx.run_until_parked();
        assert_eq!(
            start_error(cx),
            "“One” has been moved or replaced. Moss has left everything as it is."
        );
        assert!(path.is_dir() && moved.is_dir());
        std::fs::rename(&path, rig.folder().join("Two.moss")).unwrap();
        std::fs::rename(&moved, &path).unwrap();
        // As when the window comes to the front.
        let window = start_window(cx).unwrap();
        window
            .update(cx, |view, _, cx| view.look_for_songs(cx))
            .unwrap();
        cx.run_until_parked();

        // Nobody can tell any more what is in there.
        let log = std::fs::read(path.join("changes.log")).unwrap();
        std::fs::write(path.join("changes.log"), b"").unwrap();
        trash("One", cx);
        assert_eq!(
            start_error(cx),
            "“One” is damaged or not a Moss project. Moss has left the folder as it is."
        );
        std::fs::write(path.join("changes.log"), log).unwrap();

        // The Trash refuses.
        std::fs::write(rig.folder().join("Trash"), b"no folder").unwrap();
        trash("One", cx);
        cx.simulate_prompt_answer("Move to Trash");
        cx.run_until_parked();
        let error = start_error(cx);
        assert!(
            error.starts_with("“One” is still where it was. "),
            "{error}"
        );
        assert!(path.is_dir());
        assert_eq!(recents(cx), ["Two", "One"]);
        std::fs::remove_file(rig.folder().join("Trash")).unwrap();

        trash("One", cx);
        cx.simulate_prompt_answer("Move to Trash");
        cx.run_until_parked();
        assert_eq!(start_error(cx), "");
        assert!(!path.exists() && in_trash.join("changes.log").is_file());
        assert_eq!(recents(cx), ["Two"]);

        // It can be put back.
        std::fs::rename(&in_trash, &path).unwrap();
        perform_and_wait(StartEvent::Open { path }, cx);
        assert_eq!(open_project_name(cx).as_deref(), Some("One"));
    }

    /// What stands below the question whether the song of the rig goes to the Trash.
    fn asked_before_trash(rig: &Rig, cx: &mut TestAppContext) -> String {
        let path = rig.song();
        let id = moss_project_model::ProjectFolder::local_id_at(&path).ok();
        perform_and_wait(StartEvent::TrashProject { path, id }, cx);
        cx.pending_prompt().expect("a question").1
    }

    const RECORDINGS: &str =
        "All its recordings go with it. Until you empty the Trash, you can put it back.";

    #[gpui::test]
    fn the_question_about_a_shared_project_says_what_only_this_copy_has(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Ann");
        rig.share().unwrap();
        rig.until("shared", |s| s.sharing().unsent == 0);
        rig.close();
        begin(&rig, &[], cx);
        let ask = |rig: &Rig, cx: &mut TestAppContext| {
            let detail = asked_before_trash(rig, cx);
            cx.simulate_prompt_answer("Cancel");
            cx.run_until_parked();
            detail
        };
        let alone = "Nobody else has joined this project. Only you have it.";
        assert_eq!(ask(&rig, cx), format!("{alone}\n\n{RECORDINGS}"));

        // Ben does not get the last track.
        rig.open();
        let invite = rig.sharing().invite.clone().unwrap();
        let mut ben = Rig::without_project("Ben");
        ben.join(&invite);
        crate::presenters::support::until([&mut rig, &mut ben], "Ben is there", |[rig, _]| {
            rig.project().people().len() == 2
        });
        ben.close();
        rig.edit(|e| e.add_track(moss_project_model::TrackKind::Instrument, "Keys", None))
            .unwrap();
        rig.until("the server on this Mac has it", |s| s.sharing().unsent == 0);
        rig.close();
        let unknown =
            "Moss cannot tell whether the others have all changes and files of this copy.";
        let rest = format!(
            "{RECORDINGS}\n\nThe others keep their copies. Moss keeps its shared copy too."
        );
        assert_eq!(ask(&rig, cx), format!("{unknown}\n\n{rest}"));

        // Something new is there when the answer comes, so the question comes again.
        asked_before_trash(&rig, cx);
        let unfinished = rig.song().join("unfinished");
        std::fs::create_dir_all(&unfinished).unwrap();
        std::fs::write(unfinished.join("take.caf"), b"cut off").unwrap();
        cx.simulate_prompt_answer("Move to Trash");
        cx.run_until_parked();
        let only_here = "Some changes or files in this copy may not have been sent yet. If so, \
                         only you have them.";
        let (_, detail) = cx.pending_prompt().expect("the question again");
        assert_eq!(detail, format!("{only_here}\n\n{rest}"));

        // Then the page Join has no copy of it either, and it can be joined again.
        let copies = |cx: &mut TestAppContext| {
            let window = start_window(cx).unwrap();
            window
                .read_with(cx, |start, _| start.data().copies.len())
                .unwrap()
        };
        assert_eq!(copies(cx), 1);
        cx.simulate_prompt_answer("Move to Trash");
        cx.run_until_parked();
        assert_eq!(copies(cx), 0);
        let in_trash = rig.folder().join("Trash/Song.moss");
        assert!(in_trash.join("unfinished/take.caf").is_file());
        assert!(
            Session::others(&in_trash, rig.profile.folder())
                .unwrap()
                .is_host
        );
    }

    #[gpui::test]
    fn who_joined_a_song_without_a_server_reads_nothing_about_one(cx: &mut TestAppContext) {
        let mut ann = Rig::new("Ann");
        ann.share().unwrap();
        let mut ben = Rig::without_project("Ben");
        ben.join(&ann.sharing().invite.clone().unwrap());
        crate::presenters::support::until([&mut ann, &mut ben], "both know Ben", |[ann, ben]| {
            ann.project().people().len() == 2 && ben.sharing().unsent == 0
        });
        ben.close();
        begin(&ben, &[], cx);
        let detail = format!("{RECORDINGS}\n\nThe copies of the others stay as they are.");
        assert_eq!(asked_before_trash(&ben, cx), detail);
    }

    /// Without the invitation, this copy cannot tell who shares the song. Nobody else may have it.
    #[gpui::test]
    fn nobody_reads_about_other_copies_if_moss_knows_of_none(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Ann");
        rig.share().unwrap();
        rig.until("shared", |s| s.sharing().unsent == 0);
        rig.stop_sharing().unwrap();
        rig.close();
        std::fs::remove_file(rig.song().join("former-invitation")).unwrap();
        begin(&rig, &[], cx);
        let unknown =
            "Moss cannot tell whether the others have all changes and files of this copy.";
        let detail = format!("Moss knows of nobody else who has this project.\n\n{RECORDINGS}");
        assert_eq!(
            asked_before_trash(&rig, cx),
            format!("{unknown}\n\n{detail}")
        );
        // The folder of the song is on another computer, or a guest left before anything came.
        let elsewhere = Others {
            sent: Sent::All,
            is_alone: true,
            is_host: false,
            on_server: false,
        };
        assert_eq!(detail_before_trash(Some(elsewhere)), detail);
    }

    #[gpui::test]
    fn the_question_about_a_project_on_a_server_thinks_of_the_invitation(cx: &mut TestAppContext) {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let (rig, _server, relay, open) = shared_project(cx);
        let invite = open.update(cx, |w, _| w.session().sharing().invite.clone().unwrap());
        cx.update(close_project);
        cx.run_until_parked();
        // Nobody could reach the copy on the server any more.
        let alone = "Moss knows of nobody else who has this project. The server keeps a copy. \
                     Unless that is in the session list, only the invitation opens it, so copy \
                     the invitation first.";
        assert_eq!(
            asked_before_trash(&rig, cx),
            format!("{alone}\n\n{RECORDINGS}")
        );
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();

        let mut ben = Rig::without_project("Ben");
        ben.profile.set_tls_options(relay.options());
        ben.join(&invite);
        ben.until("Ben has said who he is", |s| {
            s.project().people().len() == 2 && s.sharing().unsent == 0
        });
        perform_and_wait(StartEvent::Open { path: rig.song() }, cx);
        let open = cx.update(|cx| project(cx).unwrap().clone());
        crate::presenters::support::until([], "Ann knows Ben", |_| {
            open.update(cx, |w, cx| {
                w.tick(cx);
                let sharing = w.session().sharing();
                let is_sent = sharing.unsent == 0 && sharing.uploads == Some(0);
                is_sent && w.session().project().people().len() == 2
            })
        });
        cx.update(close_project);
        cx.run_until_parked();
        let others = "The copies of the others and the one on the server stay as they are.";
        assert_eq!(
            asked_before_trash(&rig, cx),
            format!("{RECORDINGS}\n\n{others}")
        );
    }

    /// Perhaps only upper and lower case are new, which the disk of a Mac takes for the same.
    #[gpui::test]
    fn a_renamed_project_is_in_the_list_once(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "song", cx);
        cx.update(close_project);
        cx.run_until_parked();
        let [old, path] = ["song.moss", "Song.moss"].map(|name| rig.folder().join(name));
        std::fs::rename(&old, &path).unwrap();
        if !old.exists() {
            assert!(crate::links::symlink(&path, &old));
        }
        perform_and_wait(StartEvent::Open { path }, cx);
        cx.update(close_project);
        cx.run_until_parked();
        assert_eq!(recents(cx), ["Song"]);
    }

    #[gpui::test]
    fn a_list_that_cannot_be_saved_does_not_hide_where_the_project_is(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        cx.update(close_project);
        cx.run_until_parked();
        trash("Song", cx);
        std::fs::create_dir(rig.profile.folder().join("recent-v1.tmp")).unwrap();
        cx.simulate_prompt_answer("Move to Trash");
        cx.run_until_parked();
        let error = start_error(cx);
        assert!(error.starts_with("“Song” is in the Trash. "), "{error}");
        assert!(rig.folder().join("Trash/Song.moss").is_dir());
    }

    #[gpui::test]
    fn a_project_that_left_the_list_stays_and_the_window_says_where(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        new_project(&rig, "Song", cx);
        cx.update(close_project);
        cx.run_until_parked();
        // As the list has it, without links.
        let path = rig.folder().canonicalize().unwrap().join("Song.moss");
        let forget = || StartEvent::Forget { path: path.clone() };
        perform_and_wait(forget(), cx);
        assert!(recents(cx).is_empty() && path.is_dir());
        let note = start_note(cx).unwrap();
        let folder = start_window::shown(path.parent().unwrap());
        assert_eq!(
            note,
            format!("“Song” is off the list, but not deleted. Open it again from {folder}.")
        );

        // Nobody has to look for one that is gone.
        std::fs::rename(&path, rig.folder().join("Moved.moss")).unwrap();
        perform_and_wait(forget(), cx);
        assert_eq!(start_note(cx), None);

        // Or for the one that is open behind the window.
        std::fs::rename(rig.folder().join("Moved.moss"), &path).unwrap();
        perform_and_wait(StartEvent::Open { path: path.clone() }, cx);
        cx.update(|cx| show_start(None, cx));
        cx.run_until_parked();
        assert_eq!(recents(cx), ["Song"]);
        perform_and_wait(forget(), cx);
        assert!(recents(cx).is_empty());
        assert_eq!(start_note(cx), None);
    }

    /// There are three short lines for the note.
    #[gpui::test]
    fn a_long_name_leaves_room_for_what_the_note_says(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        let long = "A song with quite a long name that somebody typed while the coffee was hot";
        new_project(&rig, long, cx);
        cx.update(close_project);
        cx.run_until_parked();
        let path = rig.folder().canonicalize().unwrap();
        let path = path.join(format!("{long}.moss"));
        perform_and_wait(StartEvent::Forget { path }, cx);
        let note = start_note(cx).unwrap();
        let begin = "“A song with quite a long name that someb…” is off the list, but not deleted.";
        assert!(note.starts_with(begin), "{note}");
    }

    #[gpui::test]
    fn a_song_that_left_the_list_does_not_come_back(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        begin(&rig, &[], cx);
        let names = ["A", "B", "C", "D", "E", "F"];
        for name in names {
            new_project(&rig, name, cx);
            cx.update(close_project);
            cx.run_until_parked();
        }
        let store = cx.update(|cx| cx.global::<Application>().store.clone());
        let window = start_window(cx).unwrap();
        let cx = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        let view = window.root(cx).unwrap();
        // Moss reads the list when the window comes to the front. Each time the song goes a
        // little later, and at last when the old list is read but not shown yet.
        for (steps, name) in names.into_iter().enumerate() {
            cx.deactivate_window();
            cx.update(|window, _| window.activate_window());
            for _ in 0..steps {
                cx.executor().tick();
            }
            let songs = store.start_data(None).unwrap().recents;
            let song = songs.iter().find(|it| it.name == name).unwrap();
            store.forget(&song.path).unwrap();
            let new = store.start_data(None).unwrap();
            view.update_in(cx, |view, window, cx| view.set_data(new, window, cx));
            cx.run_until_parked();
            let there = cx.read(|cx| view.read(cx).data().recents.len());
            assert_eq!(there, names.len() - steps - 1, "after {steps} steps");
        }
    }

    #[gpui::test]
    fn a_replaced_session_copy_is_never_opened_or_repaired(cx: &mut TestAppContext) {
        use std::fs;
        use std::io::Write;
        let mut owner = Rig::new("Al");
        owner.share().unwrap();
        let text = owner.sharing().invite.clone().unwrap();
        let mut rig = Rig::without_project("Ben");
        rig.join(&text);
        rig.close();
        begin(&rig, &[], cx);
        let path = rig.song();
        fs::rename(&path, rig.folder().join("Moved.moss")).unwrap();
        let mut replacement = Session::create(&path, rig.setup()).unwrap();
        replacement.share().unwrap();
        replacement.close().unwrap();
        for left in [false, true] {
            if left {
                rig.open();
                rig.stop_sharing().unwrap();
                rig.close();
            }
            let log = path.join("changes.log");
            fs::OpenOptions::new()
                .append(true)
                .open(&log)
                .unwrap()
                .write_all(&[1])
                .unwrap();
            let before = fs::read(&log).unwrap();
            let local = fs::read(path.join("local")).unwrap();
            let chooser = start_window(cx).unwrap();
            perform_and_wait(
                StartEvent::OpenSession {
                    path: path.clone(),
                    invite: text.parse().unwrap(),
                    left,
                },
                cx,
            );
            assert_eq!(fs::read(&log).unwrap(), before);
            assert_eq!(fs::read(path.join("local")).unwrap(), local);
            assert_eq!(open_project_name(cx), None);
            let refreshed = start_window(cx).unwrap();
            assert!(refreshed != chooser);
            assert!(cx.update(|cx| {
                refreshed
                    .read(cx)
                    .unwrap()
                    .error()
                    .is_some_and(|e| e.contains("This folder now holds another project."))
            }));
            fs::OpenOptions::new()
                .write(true)
                .open(log)
                .unwrap()
                .set_len(before.len() as u64 - 1)
                .unwrap();
        }
    }

    #[gpui::test]
    fn a_path_that_fails_at_the_start_shows_why(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        let path = rig.folder().join("Gone.moss");
        begin_with_store(
            &rig,
            &[path.to_str().unwrap()],
            store_for(&rig),
            OpenRequests::default(),
            Some(PROFILE_NOTICE),
            cx,
        );
        let error = start_error(cx);
        assert!(
            error.contains("“Gone.moss” is not a Moss project"),
            "{error}"
        );
        assert!(error.contains(PROFILE_NOTICE), "{error}");
    }

    #[gpui::test]
    fn a_damaged_recent_list_does_not_hide_a_startup_open_error(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Ann");
        let path = rig.folder().join("Gone.moss");
        std::fs::write(rig.profile.folder().join("recent-v1"), b"broken").unwrap();
        begin_with_store(
            &rig,
            &[path.to_str().unwrap()],
            store_for(&rig),
            OpenRequests::default(),
            Some(PROFILE_NOTICE),
            cx,
        );

        let error = start_error(cx);
        assert!(
            error.contains("“Gone.moss” is not a Moss project"),
            "{error}"
        );
        assert!(
            error.contains("The recent projects list is damaged"),
            "{error}"
        );
        assert!(error.contains(PROFILE_NOTICE), "{error}");
    }

    #[test]
    fn paths_from_the_finder_may_have_spaces_and_other_letters() {
        let root = if cfg!(windows) { "C:/" } else { "/" };
        let path = |url: &str| path_of(&format!("file:///{}{url}", root.trim_start_matches('/')));
        let there = |path: &str| Some(PathBuf::from(format!("{root}{path}")));
        assert_eq!(
            path("Users/jo/My%20Song.moss/"),
            there("Users/jo/My Song.moss")
        );
        assert_eq!(path("%E9%9D%92%E8%8B%94.moss"), there("青苔.moss"));
        assert_eq!(path_of("moss://invite"), None);
        assert_eq!(path("a%2"), None);
        let requests = OpenRequests::default();
        requests.add(vec!["file:///a.moss".into(), "moss://x".into()]);
        assert_eq!(requests.take(), path_of("file:///a.moss"));
        assert_eq!(requests.take(), None);
    }

    #[test]
    fn every_question_ends_with_its_button() {
        for leaving in [
            Leaving::Close,
            Leaving::Quit,
            Leaving::Restart,
            Leaving::SaveAs,
        ] {
            let button = leaving.buttons()[0].0;
            assert_eq!(leaving.anyway(), format!("{button} anyway?"));
        }
    }

    #[test]
    fn the_question_names_who_is_left() {
        let person = |id, name: &str, is_online, is_me| PersonState {
            id: moss_project_model::PersonId::from_raw(id),
            name: name.into(),
            colour: None,
            is_me,
            is_online,
            has_to_take_back: false,
            alternative: is_online.then_some(ChangeId::MAIN),
            knows_only_main: false,
            selected_track: None,
            recording: None,
            also_recording: None,
            is_playing: false,
            is_following: false,
            playhead: None,
            hand: None,
        };
        let mut people = vec![person(1, "Me", true, true), person(2, "Gone", false, false)];
        assert_eq!(who_is_left(&people), None);
        let mut ask = |name| {
            people.push(person(3, name, true, false));
            who_is_left(&people).unwrap()
        };
        assert!(ask("Ann").starts_with("Ann is"));
        assert!(ask("").starts_with("Ann and Somebody are"));
        assert!(ask("Cy").starts_with("Ann, Somebody and 1 more are"));
    }
}
