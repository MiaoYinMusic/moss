//! Moss replaces itself with the newest release.
//!
//! It looks for one every hour, downloads it and checks it while one goes on
//! working. The new version takes the place of the old one when Moss quits:
//! plug-in processes are started from the same file, and must be of the same
//! version as the Moss that talks to them.

mod bundle;
mod notes;
#[cfg(test)]
mod notes_tests;
mod release;
#[cfg(test)]
pub mod tests;
mod window;

#[cfg(feature = "drive")]
pub use window::show_offer;

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{App, AppContext, Global};
use moss_ui_kit::words;

use self::bundle::Bundle;
use self::release::{Problem, SIGNER, Source, Staged};
pub use self::release::{REPOSITORY, Version, page};
pub(crate) use self::window::{MIN_SIZE, NotesWindow};
use crate::application;

/// Where the program is inside of Moss.app.
const PROGRAM: &str = "Contents/MacOS/moss";
/// The commit that a release was built from. Moss that somebody has built for
/// themselves has none, and leaves it to them to build a newer one.
pub const RELEASE: Option<&str> = option_env!("MOSS_RELEASE");

/// Opening the project comes first.
const FIRST_LOOK: Duration = Duration::from_secs(5);
const INTERVAL: Duration = Duration::from_secs(60 * 60);

struct Updates {
    source: Source,
    bundle: Bundle,
    is_busy: bool,
    /// Moss > Check for Updates was chosen, and the answer is not there yet.
    is_awaited: bool,
    ready: Option<Staged>,
    /// The user has said yes, whatever the settings are.
    is_wanted: bool,
    /// What went wrong the last time. It is said only once.
    problem: Option<String>,
    /// For the next project that is opened.
    news: Vec<String>,
    installed_notes: String,
    show_notes: bool,
}

impl Global for Updates {}

/// Moss was started from its app, so it can open itself again.
struct Restart {
    bundle: Bundle,
    /// The options for the next Moss, if it is to be opened at once.
    options: Option<Vec<OsString>>,
    /// The next one is of the same version, unless somebody wants the update that is ready.
    is_same: bool,
}

impl Global for Restart {}

impl Restart {
    fn new(bundle: Bundle) -> Self {
        Self {
            bundle,
            options: None,
            is_same: false,
        }
    }
}

impl Updates {
    fn new(source: Source, bundle: Bundle) -> Self {
        let mut updates = Self {
            source,
            bundle,
            is_busy: false,
            is_awaited: false,
            ready: None,
            is_wanted: false,
            problem: None,
            news: Vec::new(),
            installed_notes: String::new(),
            show_notes: false,
        };
        updates.look_back();
        updates
    }

    /// What has become of the version that the last Moss has downloaded.
    fn look_back(&mut self) {
        let report = self.report();
        if let Ok(problem) = fs::read_to_string(&report) {
            self.news.push(problem);
            let _ = fs::remove_file(report);
        }
        // The installed record goes away with the old app. Keep the notes for the menu.
        let saved = self.source.folder.with_file_name("Release Notes.txt");
        let current = Version::current();
        let record = fs::read_to_string(&saved).ok();
        let previous = record
            .as_deref()
            .and_then(|text| text.split_once('\n'))
            .filter(|(version, _)| Version::parse(version) == Some(current));
        let installed = self.source.installed();
        let staged = self.source.staged();
        // Another profile may have installed the same release.
        if let Some(release) = installed
            .iter()
            .chain(&staged)
            .find(|release| release.version == current)
        {
            self.installed_notes = release.notes.clone();
            self.show_notes = previous.is_none();
            if self.show_notes {
                (self.news).push(n!(
                    "Moss was updated to version {version}.",
                    version = current
                ));
            }
            if let Err(error) = fs::write(saved, format!("{current}\n{}", self.installed_notes)) {
                eprintln!("Could not save the release notes. {error}");
            }
        } else if let Some((_, notes)) = previous {
            self.installed_notes = notes.to_owned();
        }
        self.ready = staged.filter(|release| release.version > current);
        // The old version may be there. The new one works, or nobody would be here.
        if self.ready.is_none()
            && let Err(error) = self.source.clear()
        {
            eprintln!("The old version could not be deleted. {error}");
        }
    }

    /// Why the new version could not be installed, for the next start.
    fn report(&self) -> PathBuf {
        self.source.folder.join("problem.txt")
    }

    /// The last thing that this Moss does: the next one is the new version.
    fn change_places(&self, staged: &Staged) -> Result<(), String> {
        // Another Moss, with another profile, may have installed one already.
        let installed = self.source.version_of(&self.bundle.0);
        if installed.is_some_and(|version| version >= staged.version) {
            return Ok(());
        }
        // It may have been here for days.
        self.source.check_again(staged).map_err(|problem| {
            // It is downloaded again then.
            let _ = self.source.clear();
            problem.text().to_owned()
        })?;
        (self.bundle.swap_with(&staged.app))
            .and_then(|()| self.source.mark_installed())
            .map_err(|error| error.to_string())
    }
}

/// Only for a Moss that was started from its app. What somebody has built can open itself again,
/// but only a release updates itself.
pub fn install(profile: &Path, cx: &mut App) {
    let Some(bundle) = Bundle::current() else {
        return;
    };
    cx.set_global(Restart::new(bundle.clone()));
    if RELEASE.is_none() {
        return;
    }
    let source = Source {
        folder: profile.join("Updates"),
        signer: SIGNER,
        #[cfg(test)]
        server: None,
    };
    cx.set_global(Updates::new(source, bundle));
    cx.spawn(async move |cx| {
        cx.background_executor().timer(FIRST_LOOK).await;
        loop {
            cx.update(|cx| {
                if application::updates_by_itself(cx) {
                    look(cx);
                }
            });
            cx.background_executor().timer(INTERVAL).await;
        }
    })
    .detach();
}

/// The version that Moss changes to when it quits.
pub fn ready(cx: &App) -> Option<Version> {
    Some(cx.try_global::<Updates>()?.ready.as_ref()?.version)
}

/// What happened while no project was open to say it in.
pub fn take_news(cx: &mut App) -> Vec<String> {
    match cx.has_global::<Updates>() {
        true => std::mem::take(&mut cx.global_mut::<Updates>().news),
        false => Vec::new(),
    }
}

/// Moss > Check for Updates.
pub fn check(cx: &mut App) {
    if !cx.has_global::<Updates>() {
        let detail = t!(
            "It was built from source and does not update itself. The releases are on \
             github.com/{repository}/releases.",
            repository = REPOSITORY
        );
        let message = t!("This is Moss {version}.", version = Version::current());
        return application::tell_in_dialog(&message, &detail, cx);
    }
    if ready(cx).is_some() {
        return offer(cx);
    }
    cx.global_mut::<Updates>().is_awaited = true;
    look(cx);
}

/// Looks for a new version without saying anything if there is none.
pub fn look(cx: &mut App) {
    let updates = cx.global_mut::<Updates>();
    if std::mem::replace(&mut updates.is_busy, true) {
        return;
    }
    let (source, bundle) = (updates.source.clone(), updates.bundle.clone());
    let ready = updates.ready.clone();
    cx.spawn(async move |cx| {
        let newest = cx.background_spawn({
            let source = source.clone();
            async move { source.newest() }
        });
        let release = match newest.await {
            Ok(release) if release.version > Version::current() => release,
            Ok(_) => return cx.update(|cx| finish(Ok(None), cx)),
            Err(problem) => return cx.update(|cx| finish(Err(problem), cx)),
        };
        // Otherwise it is even newer, or was replaced because something was wrong.
        if ready.as_ref().is_some_and(|ready| ready.is(&release)) {
            return cx.update(|cx| finish(Ok(ready), cx));
        }
        if let Some(obstacle) = bundle.obstacle() {
            let is_out = n!("Moss {version} is out.", version = release.version);
            let text = format!("{is_out} {obstacle}");
            return cx.update(|cx| finish(Err(Problem::Lasting(text)), cx));
        }
        cx.update(|cx| {
            if cx.global::<Updates>().is_awaited {
                let text = n!(
                    "Moss downloads version {version}.",
                    version = release.version
                );
                say(text, cx);
            }
        });
        let staged = cx.background_spawn(async move { source.fetch(&release) });
        let staged = staged.await;
        cx.update(|cx| finish(staged.map(Some), cx));
    })
    .detach();
}

/// The result is the version that can be installed, if there is a newer one.
fn finish(result: Result<Option<Staged>, Problem>, cx: &mut App) {
    let updates = cx.global_mut::<Updates>();
    updates.is_busy = false;
    let is_awaited = std::mem::take(&mut updates.is_awaited);
    match result {
        Ok(Some(staged)) => {
            let version = staged.version;
            let is_new = updates.ready.as_ref() != Some(&staged);
            updates.ready = Some(staged);
            updates.problem = None;
            show_what_is_ready(cx);
            if is_new && !is_awaited {
                window::refresh_offer(cx);
            }
            if is_awaited {
                offer(cx);
            } else if is_new && application::updates_by_itself(cx) {
                let text = n!(
                    "Moss {version} is ready. You get it when you quit, or at once with \
                     Moss > Update to Moss {version}.",
                    version = version
                );
                say(text, cx);
            }
        }
        Ok(None) => {
            updates.problem = None;
            // Somebody has taken it back.
            if updates.ready.take().is_some() {
                let _ = updates.source.clear();
                show_what_is_ready(cx);
                window::refresh_offer(cx);
            }
            if is_awaited {
                let version = Version::current();
                let message = t!("Moss {version} is the newest version.", version);
                application::tell_in_dialog(&message, "", cx);
            }
        }
        Err(problem) => {
            let text = problem.text().to_owned();
            let is_new = updates.problem.as_ref() != Some(&text);
            if is_awaited {
                updates.problem = Some(text.clone());
                let detail = words::say(&text);
                application::tell_in_dialog(t!("Moss could not be updated."), &detail, cx);
            } else if is_new && matches!(problem, Problem::Lasting(_)) {
                updates.problem = Some(text.clone());
                say(text, cx);
            }
        }
    }
}

/// In the menu and in the start window.
fn show_what_is_ready(cx: &mut App) {
    application::refresh_recent(cx);
    cx.refresh_windows();
}

/// In the project, or in the next one that is opened. The text is in English.
fn say(text: String, cx: &mut App) {
    match application::project(cx).cloned() {
        Some(workspace) => workspace.update(cx, |workspace, cx| {
            workspace.notices.tell(text);
            cx.notify();
        }),
        None => cx.global_mut::<Updates>().news.push(text),
    }
}

fn offer(cx: &mut App) {
    if let Some(staged) = cx.global::<Updates>().ready.clone() {
        window::show_offer(staged.version, &staged.notes, cx);
    }
}

/// After the first project or start window has opened.
pub fn welcome(cx: &mut App) {
    if cx.has_global::<Updates>() && std::mem::take(&mut cx.global_mut::<Updates>().show_notes) {
        whats_new(cx);
    }
}

pub fn whats_new(cx: &mut App) {
    let notes = cx
        .try_global::<Updates>()
        .map(|u| u.installed_notes.as_str())
        .unwrap_or_default();
    let blocks = notes::parse(notes);
    window::open(None, blocks, cx);
}

/// Whether Moss can open itself again. Otherwise somebody has to do it.
pub fn can_restart(cx: &App) -> bool {
    let restart = cx.try_global::<Restart>();
    restart.is_some_and(|it| !it.bundle.is_translocated())
}

/// Opens Moss again with these options after it has quit, in the new version or in the same.
pub fn restart_with(options: Vec<OsString>, is_update: bool, cx: &mut App) {
    if is_update && cx.has_global::<Updates>() {
        cx.global_mut::<Updates>().is_wanted = true;
    }
    if cx.has_global::<Restart>() {
        let restart = cx.global_mut::<Restart>();
        restart.options = Some(options);
        restart.is_same = !is_update;
    }
}

/// The last thing that Moss does, when no plug-in runs any more.
pub fn at_quit(cx: &App) {
    let restart = cx.try_global::<Restart>();
    let is_same = restart.is_some_and(|it| it.is_same);
    if let Some(updates) = cx.try_global::<Updates>()
        && (updates.is_wanted || !is_same && application::updates_by_itself(cx))
    {
        install_what_is_ready(updates);
    }
    if let Some(restart) = restart
        && let Some(options) = &restart.options
        && let Err(error) = restart.bundle.open_after_exit(options)
    {
        eprintln!("Moss could not open itself again. {error}");
    }
}

fn install_what_is_ready(updates: &Updates) {
    if let Some(staged) = &updates.ready
        && let Err(problem) = updates.change_places(staged)
    {
        // In English, as the next Moss can have another language.
        let failed = n!(
            "Moss {version} could not be installed.",
            version = staged.version
        );
        let problem = format!("{failed} {problem}");
        eprintln!("{problem}");
        let _ = fs::create_dir_all(&updates.source.folder);
        let _ = fs::write(updates.report(), problem);
    }
}
