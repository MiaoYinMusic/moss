//! The Plug-ins tab and the shared, per-app library behind it.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    App, ClickEvent, Context, DismissEvent, Div, Entity, FocusHandle, Global, MouseDownEvent,
    Pixels, Point, ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window,
    div, prelude::*, px, relative, uniform_list,
};
use moss_plugin_host::{BundleState, Format, PluginLibrary, ScanError, ScanProgress};
use moss_project_session::PluginFavorites;
use moss_ui_kit::words::{self, Text};

use crate::favorites::{self, FavoritesMenu, Named, Subject};
use crate::mixer::plugin_menu::{PluginCatalog, matches_query};
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::{
    agents::plugins::{self, Home},
    widgets::{self, theme},
};

const REMOVE_BUNDLE: Text = if cfg!(windows) {
    n!("Move Bundle to Recycle Bin")
} else {
    n!("Move Bundle to Trash")
};

struct Installed(Result<Entity<PluginLibrary>, String>);
impl Global for Installed {}

struct HomeError(String);
impl Global for HomeError {}

pub(crate) fn show_skipped(skipped: &[PathBuf], cx: &mut App) {
    if skipped.is_empty() {
        if cx.try_global::<HomeError>().is_some() {
            cx.remove_global::<HomeError>();
        }
    } else {
        let paths = skipped
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>();
        cx.set_global(HomeError(t!(
            "Skipped {files}. Check permissions or add the original bundle again.",
            files = paths.join(t!(", " as list))
        )));
    }
}

/// Observe this entity for scan results and changes made in Settings.
pub fn library(cx: &App) -> Option<Entity<PluginLibrary>> {
    cx.try_global::<Installed>()?.0.as_ref().ok().cloned()
}

/// The list is kept in the profile in `folder`.
pub fn install(args: &crate::args::Args, folder: &Path, cx: &mut App) {
    // Measurements, tests and screenshots must never trigger licence windows.
    if args.bench || cfg!(test) {
        return;
    }
    #[cfg(feature = "capture")]
    if args.capture.is_some() {
        return;
    }
    let file = folder.join("plugins.cache");
    let folders = moss_plugin_host::default_plugin_dirs();
    // A script gets only the plug-ins of the folders that it names.
    #[cfg(feature = "drive")]
    let folders = if cx.has_global::<crate::drive::Script>() {
        let folders = std::env::var_os("MOSS_DRIVE_PLUGINS").unwrap_or_default();
        std::env::split_paths(&folders).collect()
    } else {
        folders
    };
    #[cfg(feature = "drive")]
    let opening = if cx.has_global::<crate::drive::Script>() {
        PluginLibrary::open_for_script(
            &file,
            folders,
            std::env::var_os("MOSS_DRIVE_APPLE_AU").as_deref() == Some(std::ffi::OsStr::new("1")),
        )
    } else {
        PluginLibrary::open(&file, folders)
    };
    #[cfg(not(feature = "drive"))]
    let opening = PluginLibrary::open(&file, folders);
    match opening {
        Ok(mut library) => {
            match Home::open(folder.join("Plug-ins")) {
                Ok(home) => {
                    show_skipped(&home.skipped(), cx);
                    home.refresh(&mut library);
                    cx.set_global(home);
                }
                Err(e) => {
                    let error = words::say(&e.to_string());
                    cx.set_global(HomeError(t!(
                        "Check the Plug-ins folder in this profile. {error}",
                        error
                    )));
                }
            }
            share(library, cx)
        }
        Err(e) => cx.set_global(Installed(Err(t!(
            "Cannot open the plug-in library. Check permissions on {file} and reopen Moss. {error}",
            file = file.display(),
            error = words::say(&e.to_string())
        )))),
    }
}

pub(crate) fn share(library: PluginLibrary, cx: &mut App) {
    let library = cx.new(|_| library);
    cx.set_global(Installed(Ok(library.clone())));
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            library.update(cx, |library, cx| {
                if library.poll() {
                    cx.notify();
                }
            });
            cx.update(plugins::finish_checks);
        }
    })
    .detach();
}

struct Row {
    path: PathBuf,
    /// None before a bundle has been scanned, like `kind`.
    key: Option<String>,
    name: String,
    maker: String,
    format: &'static str,
    kind: Option<Text>,
    state: Text,
    enabled: bool,
    comes_with_moss: bool,
    warning: bool,
    can_retry: bool,
    detail: String,
}

fn bundle_format(path: &Path) -> Format {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("clap"))
    {
        Format::Clap
    } else {
        Format::Vst3
    }
}

fn rows(library: &PluginLibrary, query: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    let query = query.trim().to_lowercase();
    for bundle in library.bundles() {
        add_rows(
            &mut rows,
            &bundle.path,
            bundle.state(),
            bundle.classes(),
            &query,
        );
    }
    for (p, _, _) in &library.profile {
        add_rows(
            &mut rows,
            &p.path,
            &BundleState::Ready(vec![]),
            std::slice::from_ref(p),
            &query,
        );
    }
    rows.sort_by_cached_key(|r| r.name.to_lowercase());
    rows
}

/// Those that come with Moss. Nobody has to install them or can switch them off.
fn moss_rows(query: &str) -> Vec<Row> {
    let query = query.trim().to_lowercase();
    let choices = PluginCatalog::default().choices.into_iter();
    let mut rows: Vec<_> = choices
        .filter(|choice| matches_query(choice, &query))
        .map(|choice| Row {
            // Only tells the rows apart.
            path: PathBuf::from(&choice.key),
            key: Some(choice.key),
            name: choice.name,
            maker: choice.vendor,
            format: "—",
            kind: Some(if choice.midi.is_some() {
                n!("MIDI FX")
            } else if choice.instrument {
                n!("Instrument")
            } else {
                n!("Audio FX")
            }),
            state: n!("Ready"),
            enabled: true,
            comes_with_moss: true,
            warning: false,
            can_retry: false,
            detail: t!("Comes with Moss.").into(),
        })
        .collect();
    rows.sort_by_cached_key(|row| row.name.to_lowercase());
    rows
}

fn add_rows(
    rows: &mut Vec<Row>,
    path: &Path,
    status: &BundleState,
    classes: &[moss_plugin_host::PluginInfo],
    query: &str,
) {
    use BundleState::*;
    let file = path.file_stem().unwrap_or_default().to_string_lossy();
    let state = match status {
        Ready(_) => n!("Ready"),
        Waiting => n!("Waiting"),
        Scanning => n!("Scanning…"),
        SwitchedOff => n!("Off"),
        NeedsAttention { reason } => match reason {
            ScanError::TimedOut => n!("⚠ Licence window?"),
            ScanError::Crashed(_) => n!("Crashed"),
            ScanError::WrongArchitecture => n!("Incompatible"),
            ScanError::Failed(_) => n!("Needs Attention"),
        },
    };

    for index in 0..classes.len().max(1) {
        let class = classes.get(index);
        let name = class.map_or(file.as_ref(), |p| &p.name);
        let maker = class.map_or("—", |p| &p.vendor);
        let kind = class.map(|p| match p.is_instrument() {
            true => n!("Instrument"),
            false => n!("Audio FX"),
        });
        let standard = class.map_or_else(|| bundle_format(path), |p| p.id.format);
        let format = standard.name();
        // The words of Moss in both languages.
        let shown = kind.into_iter().chain([state]);
        let shown: String = shown
            .flat_map(|word| [" ", word.0, " ", word.look_up()])
            .collect();
        let text = format!("{name} {maker} {file} {format}{shown}").to_lowercase();
        if !query.split_whitespace().all(|word| text.contains(word)) {
            continue;
        }
        let detail = match status {
            NeedsAttention {
                reason: ScanError::TimedOut,
            } => t!("Timed out. Check the licence and choose Scan Again.").into(),
            NeedsAttention { reason } => words::say(&reason.to_string()),
            _ if standard == Format::AudioUnit => {
                t!("Audio Units · Updated automatically by macOS").into()
            }
            _ if classes.len() > 1 => t!(
                "{file}   ·   Switching affects all {count} plug-ins in this bundle.",
                file = path.file_name().unwrap_or_default().to_string_lossy(),
                count = classes.len()
            ),
            _ => path.display().to_string(),
        };
        rows.push(Row {
            path: path.to_owned(),
            key: class.map(|p| p.id.to_string()),
            name: name.to_owned(),
            maker: maker.to_owned(),
            format: if standard == Format::AudioUnit {
                "AU"
            } else {
                format
            },
            kind,
            state,
            detail,
            enabled: status != &SwitchedOff,
            comes_with_moss: false,
            warning: matches!(status, NeedsAttention { .. }),
            can_retry: standard != Format::AudioUnit && !matches!(status, Scanning | SwitchedOff),
        });
    }
}

#[test]
fn clap_rows_show_the_format_and_allow_retry_even_after_a_failed_scan() {
    let path = Path::new("Echo.CLAP");
    let mut rows = Vec::new();
    let failed = BundleState::NeedsAttention {
        reason: ScanError::TimedOut,
    };
    add_rows(&mut rows, path, &failed, &[], "echo clap");
    let row = rows.pop().unwrap();
    assert_eq!(row.format, "CLAP");
    assert!(row.warning && row.can_retry && row.detail.contains("Scan Again"));
    let plugin = moss_plugin_host::PluginInfo {
        path: path.into(),
        id: moss_plugin_host::PluginId::clap("test.echo"),
        clap_id: "test.echo".into(),
        name: "Delay".into(),
        vendor: "Test".into(),
        version: "1".into(),
        categories: "Fx".into(),
    };
    let classes = [plugin.clone(), plugin];
    add_rows(
        &mut rows,
        path,
        &BundleState::Ready(classes.to_vec()),
        &classes,
        "delay clap",
    );
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|r| r.format == "CLAP" && r.can_retry && r.detail.contains("Echo.CLAP"))
    );
    rows.clear();
    add_rows(&mut rows, path, &BundleState::SwitchedOff, &classes, "clap");
    assert!(!rows[0].can_retry);
    assert_eq!(bundle_format(Path::new("Echo.vst3")), Format::Vst3);
}

/// Which plug-ins the table shows.
#[derive(Clone, PartialEq)]
enum Shown {
    Installed,
    Moss,
    Favorites,
    Group(String),
}

impl Shown {
    /// The keys of the favorites or of a group.
    fn keys<'a>(&self, favorites: &'a PluginFavorites) -> Option<Vec<&'a str>> {
        match self {
            Self::Installed | Self::Moss => None,
            Self::Favorites => Some(favorites.starred().collect()),
            Self::Group(name) => Some(favorites.group(name).ok()?.plugins().collect()),
        }
    }
}

/// What the right button or the button for the groups has opened.
struct Menu {
    /// The key of the plug-in that it is about.
    plugin: Option<String>,
    at: Point<Pixels>,
    view: Entity<FavoritesMenu>,
    back: Option<FocusHandle>,
    _events: [Subscription; 2],
}

pub struct PluginsTab {
    search: Entity<TextField>,
    shown: Shown,
    /// Whether the list of what can be shown is open.
    is_choosing: bool,
    menu: Option<Menu>,
    /// How many are in what is shown, and how many of them are not available: not
    /// installed, or not scanned.
    count: (usize, usize),
    rows: Vec<Row>,
    /// Keys that stay among the favorites without a star until the table shows
    /// something else.
    kept: BTreeSet<String>,
    selected: Option<PathBuf>,
    scroll: UniformListScrollHandle,
    error: Option<String>,
}

impl PluginsTab {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextField::new(t!("Search Plug-ins"), cx));
        cx.subscribe(&search, |this, _, event, cx| {
            if let TextFieldEvent::Changed = event {
                this.kept.clear();
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                this.refresh(cx);
            }
        })
        .detach();
        if let Some(library) = library(cx) {
            cx.observe(&library, |this, _, cx| this.refresh(cx))
                .detach();
        }
        if let Some(favorites) = favorites::shared(cx) {
            cx.observe(&favorites, |this, _, cx| {
                // The pointer is on a star, and a second click has to take the first one
                // back.
                if this.shown == Shown::Favorites {
                    let keys = this.rows.iter().filter_map(|row| row.key.clone());
                    this.kept = keys.collect();
                }
                this.refresh(cx);
            })
            .detach();
        }
        let mut tab = Self {
            search,
            shown: Shown::Installed,
            is_choosing: false,
            menu: None,
            count: (0, 0),
            rows: vec![],
            kept: BTreeSet::new(),
            selected: None,
            scroll: UniformListScrollHandle::default(),
            error: None,
        };
        tab.refresh(cx);
        tab
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(library) = library(cx) {
            let favorites = favorites::current(cx);
            if let Shown::Group(name) = &mut self.shown {
                match favorites.group(name) {
                    // Somebody may have changed only upper and lower case.
                    Ok(group) => *name = group.name().to_owned(),
                    Err(_) => self.shown = Shown::Installed,
                }
            }
            let query = self.search.read(cx).text();
            let library = library.read(cx);
            self.rows = match self.shown {
                Shown::Installed => rows(library, query),
                Shown::Moss => moss_rows(query),
                Shown::Favorites | Shown::Group(_) => {
                    let mut all = rows(library, query);
                    all.extend(moss_rows(query));
                    all.sort_by_cached_key(|row| row.name.to_lowercase());
                    all
                }
            };
            if let Some(keys) = self.shown.keys(&favorites) {
                let is_shown = |key: &str| keys.contains(&key) || self.kept.contains(key);
                self.rows
                    .retain(|row| row.key.as_deref().is_some_and(is_shown));
                let known = rows(library, "").into_iter().chain(moss_rows(""));
                let known: BTreeSet<_> = known.filter_map(|row| row.key).collect();
                let gone = keys.iter().filter(|key| !known.contains(**key)).count();
                self.count = (keys.len(), gone);
            }
            if let Some(home) = cx.try_global::<Home>() {
                for row in &mut self.rows {
                    if let Some(agent) = home.added_by(&row.path) {
                        row.maker = t!("Added by {agent}", agent);
                        row.detail = format!("{} · {}", row.maker, row.path.display());
                        row.can_retry = false;
                    }
                    if let Some((state, detail)) = home.blocked(&row.path) {
                        row.state = state;
                        row.warning = true;
                        row.detail = detail.look_up().into();
                    }
                }
            }
            if self.selected_row().is_none() {
                self.selected = None;
            }
            cx.notify();
        }
    }

    #[cfg(all(test, unix))]
    pub(crate) fn shown(&self) -> Vec<(&str, &str)> {
        let rows = self.rows.iter();
        rows.map(|row| (row.state.0, row.detail.as_str())).collect()
    }

    fn selected_row(&self) -> Option<&Row> {
        self.rows
            .iter()
            .find(|row| Some(&row.path) == self.selected.as_ref())
    }

    /// The plug-in that the menu is about, or else all of the selected bundle.
    fn is_marked(&self, row: &Row) -> bool {
        match self.menu.as_ref().and_then(|menu| menu.plugin.as_ref()) {
            Some(plugin) => row.key.as_ref() == Some(plugin),
            None => Some(&row.path) == self.selected.as_ref(),
        }
    }

    #[cfg(test)]
    pub(crate) fn marked(&self) -> Vec<&str> {
        let rows = self.rows.iter().filter(|row| self.is_marked(row));
        rows.map(|row| row.name.as_str()).collect()
    }

    /// How many plug-ins there are in what the table shows, or how far the scan is.
    pub(crate) fn status(&self, library: &PluginLibrary) -> String {
        let progress = library.progress();
        let plugins = |count: usize| t!(count, "{n} plug-in" | "{n} plug-ins");
        if matches!(self.shown, Shown::Favorites | Shown::Group(_)) {
            match self.count {
                (all, 0) => plugins(all),
                (all, gone) => t!(
                    all,
                    "{n} plug-in, {gone} not available" | "{n} plug-ins, {gone} not available",
                    gone
                ),
            }
        } else if self.shown == Shown::Moss {
            plugins(moss_rows("").len())
        } else if progress.other_copy {
            t!("Scanning in another copy of Moss…").into()
        } else if progress.done < progress.total {
            let ScanProgress { done, total, .. } = progress;
            match progress.paused {
                true => t!("Paused   {done} of {total} bundles", done, total),
                false => t!("Scanning   {done} of {total} bundles", done, total),
            }
        } else {
            let count = library.plugins().len();
            t!(count, "{n} plug-in available" | "{n} plug-ins available")
        }
    }

    /// Escape closes this list before the window. The menu closes itself.
    pub fn close_list(&mut self, cx: &mut Context<Self>) -> bool {
        cx.notify();
        std::mem::take(&mut self.is_choosing)
    }

    pub fn has_menu(&self) -> bool {
        self.menu.is_some()
    }

    fn show(&mut self, shown: Shown, cx: &mut Context<Self>) {
        self.shown = shown;
        self.kept.clear();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.refresh(cx);
    }

    fn open_menu(
        &mut self,
        subject: Subject,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let back = window.focused(cx);
        let is_about_groups = matches!(subject, Subject::Groups(_));
        let plugin = match &subject {
            Subject::Plugin(key) => Some(key.clone()),
            _ => None,
        };
        let view = cx.new(|cx| FavoritesMenu::new(subject, window, cx));
        let events = [
            cx.subscribe_in(&view, window, |this, _, _: &DismissEvent, window, cx| {
                this.close_menu(window, cx)
            }),
            cx.subscribe(&view, move |this, _, Named(name), cx| {
                if is_about_groups {
                    this.show(Shown::Group(name.clone()), cx);
                }
            }),
        ];
        self.error = None;
        self.menu = Some(Menu {
            plugin,
            at,
            view,
            back,
            _events: events,
        });
        cx.notify();
    }

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(back) = self.menu.take().and_then(|menu| menu.back) {
            back.focus(window, cx);
        }
        cx.notify();
    }

    /// What the table shows, and a button for its group and for new ones.
    fn choice(&self, cx: &Context<Self>) -> Div {
        let mut choices = vec![
            (Shown::Installed, t!("Installed").to_owned()),
            (Shown::Moss, "Moss".into()),
            (Shown::Favorites, t!("Favorites").into()),
        ];
        let favorites = favorites::current(cx);
        let groups = favorites.groups().iter().map(|group| group.name());
        choices.extend(groups.map(|name| (Shown::Group(name.into()), name.into())));
        let list = widgets::popup(
            "shown-plugins",
            choices,
            &self.shown,
            self.is_choosing,
            None,
            cx.listener(|this, choice: &Option<Shown>, _, cx| {
                this.is_choosing = !this.is_choosing;
                if let Some(shown) = choice {
                    this.show(shown.clone(), cx);
                }
                cx.notify();
            }),
        );
        let group = match &self.shown {
            Shown::Group(name) => Some(name.clone()),
            _ => None,
        };
        let edit = widgets::button("edit-plugin-groups", t!("Groups…")).on_click(cx.listener(
            move |this, event: &ClickEvent, window, cx| {
                this.open_menu(Subject::Groups(group.clone()), event.position(), window, cx);
            },
        ));
        div()
            .flex()
            .gap_2()
            .child(div().w(px(130.)).child(list))
            .child(edit)
    }

    fn change(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut PluginLibrary) -> io::Result<()>,
    ) {
        if let Some(library) = library(cx) {
            self.error = library.update(cx, |library, cx| {
                let result = edit(library);
                cx.notify();
                result.err().map(|error| {
                    let error = words::say(&error.to_string());
                    t!("Couldn’t update the plug-in library. {error}", error)
                })
            });
            cx.notify();
        }
    }

    fn row(&self, i: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let row = &self.rows[i];
        let selected = self.is_marked(row);
        let path = row.path.clone();
        let enabled = row.enabled;
        let check = widgets::checkbox(format!("use-{i}"), enabled)
            .w(px(30.))
            .flex_none()
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.selected = Some(path.clone());
                this.change(cx, |library| library.set_enabled(&path, !enabled));
            }));
        let mut tip = format!("{}   ·   {}\n{}", row.name, row.maker, row.detail);
        if row.warning {
            tip.push_str(&format!("\n{}", row.path.display()));
        }
        let path = row.path.clone();
        let name = SharedString::from(format!("plugin-line-{i}"));
        let star = row.key.clone().map(|key| {
            let is_on = favorites::current(cx).is_starred(&key);
            let toggle = cx.listener(move |this, _, _, cx| {
                let error = favorites::toggle_star(&key, cx).err();
                this.error = error.map(|error| words::say(&error));
                cx.notify();
            });
            favorites::star(&row.name, is_on, selected, 14., name.clone(), None, toggle)
        });
        let key = row.key.clone();
        line()
            .group(name)
            .id((SharedString::from(path.to_string_lossy().into_owned()), i))
            .debug_selector(|| format!("plugin-{i}"))
            .bg(if selected {
                theme::track(0).title
            } else if i.is_multiple_of(2) {
                theme::lane()
            } else {
                theme::lane_alternate()
            })
            .when(!selected, |line| {
                line.hover(|s| s.bg(theme::control_hover()))
            })
            .when(!enabled && !selected, |line| {
                line.text_color(theme::text_dim())
            })
            .on_click(cx.listener({
                let path = path.clone();
                move |this, _, _, cx| {
                    this.selected = Some(path.clone());
                    cx.notify();
                }
            }))
            .on_any_mouse_down(
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if widgets::wants_menu(event)
                        && let Some(key) = &key
                    {
                        this.open_menu(Subject::Plugin(key.clone()), event.position, window, cx);
                    }
                }),
            )
            .tooltip(move |_, cx| cx.new(|_| widgets::Tip(tip.clone())).into())
            .when_else(
                row.comes_with_moss
                    || cx
                        .try_global::<Home>()
                        .is_some_and(|home| home.added_by(&row.path).is_some()),
                |line| line.child(div().w(px(30.)).flex_none()),
                |line| line.child(check),
            )
            .child(name_cell().child(row.name.clone()))
            .child(maker_cell().child(row.maker.clone()))
            .child(format_cell().child(row.format))
            .child(kind_cell().child(row.kind.map_or("—", Text::look_up)))
            .child(
                state_cell()
                    .when(row.warning, |d| d.text_color(theme::cycle()))
                    .child(row.state.look_up()),
            )
            .child(star_cell().children(star))
    }

    /// What to do next if no plug-in is selected.
    fn advice(&self, progress: ScanProgress, cx: &App) -> &'static str {
        let is_empty = self.rows.is_empty();
        let has_none = is_empty && self.search.read(cx).text().trim().is_empty();
        match self.shown {
            Shown::Favorites if has_none => {
                t!("Choose Installed or Moss above, then click the star of a plug-in to add it.")
            }
            Shown::Group(_) if has_none => {
                t!("Choose Installed or Moss above, then right-click a plug-in to add it.")
            }
            _ if progress.total == 0 => t!("After installing a plug-in, scan for new plug-ins."),
            _ if is_empty => t!("Try a different name or maker."),
            _ => t!("Select a plug-in to see its location or scan it again."),
        }
    }

    fn footer(&self, progress: ScanProgress, cx: &Context<Self>) -> Div {
        let selected = self.selected_row();
        let retry = match selected {
            Some(row)
                if cx
                    .try_global::<Home>()
                    .is_some_and(|home| home.added_by(&row.path).is_some())
                    && row.path.parent().is_some_and(crate::macos::can_trash) =>
            {
                let folder = row.path.parent().unwrap().to_owned();
                widgets::button("remove-plugin", REMOVE_BUNDLE.look_up()).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let error = plugins::remove(&folder, cx).err();
                        this.error = error.map(|error| words::say(&error));
                        cx.notify();
                    },
                ))
            }
            Some(row) if row.can_retry && !progress.other_copy => {
                let path = row.path.clone();
                widgets::button("scan-again", t!("Scan Again")).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.change(cx, |library| library.rescan(std::slice::from_ref(&path)));
                    },
                ))
            }
            _ => widgets::placeholder("scan-again", t!("Scan Again")),
        };
        let label = t!("Scan New and Failed Plug-ins");
        let all = if progress.scanning == 0 && !progress.other_copy {
            widgets::button("scan-failed", label).on_click(cx.listener(|this, _, _, cx| {
                this.change(cx, PluginLibrary::scan_new_and_failed);
            }))
        } else {
            widgets::placeholder("scan-failed", label)
        };
        let detail = selected.map_or_else(|| self.advice(progress, cx), |row| row.detail.as_str());
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(theme::text_dim())
                    .truncate()
                    .child(detail.to_owned()),
            )
            .child(div().flex().justify_between().child(retry).child(all))
    }
}

fn line() -> Div {
    div()
        .flex()
        .items_center()
        .w_full()
        .h(px(27.))
        .px_2()
        .gap_1()
        .flex_none()
}
fn name_cell() -> Div {
    div().flex_1().min_w_0().truncate()
}
fn maker_cell() -> Div {
    div().w(relative(0.19)).flex_none().truncate()
}
fn format_cell() -> Div {
    div().w(px(52.)).flex_none().truncate()
}
fn kind_cell() -> Div {
    div().w(px(80.)).flex_none().truncate()
}
fn state_cell() -> Div {
    div().w(px(124.)).flex_none().truncate()
}
fn star_cell() -> Div {
    div().w(px(20.)).flex_none()
}

impl Render for PluginsTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(library) = library(cx) else {
            let error = cx
                .try_global::<Installed>()
                .and_then(|installed| installed.0.as_ref().err());
            return div().text_color(theme::cycle()).child(
                error
                    .cloned()
                    .unwrap_or_else(|| t!("Plug-in library unavailable.").into()),
            );
        };
        let library = library.read(cx);
        let progress = library.progress();
        let status = self.status(library);
        let error = (self.error.clone())
            .or_else(|| library.error().map(words::say))
            .or_else(|| cx.try_global::<HomeError>().map(|error| error.0.clone()))
            .or_else(|| favorites::problem(cx).map(|error| words::say(&error)));
        let nothing = match self.shown {
            _ if !self.search.read(cx).text().trim().is_empty() => t!("No matching plug-ins."),
            Shown::Installed if progress.total == 0 => t!("No plug-ins installed."),
            Shown::Installed | Shown::Moss => t!("No matching plug-ins."),
            _ if self.count.0 > 0 => t!("None of these plug-ins is available."),
            Shown::Favorites => t!("No favorites."),
            Shown::Group(_) => t!("Nothing in this group."),
        };
        let list = uniform_list(
            "library",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range.map(|i| this.row(i, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        // At the default size show eleven complete rows, or ten with the warning.
        let height =
            (window.viewport_size().height - px(207.) - px(if progress.paused { 27. } else { 0. }))
                .max(px(108.));
        let table = div()
            .rounded_md()
            .border_1()
            .border_color(theme::border())
            .overflow_hidden()
            .bg(theme::lane())
            .child(
                line()
                    .bg(theme::control())
                    .text_xs()
                    .child(div().w(px(30.)).flex_none().child(t!("Use")))
                    .child(name_cell().child(t!("Name")))
                    .child(maker_cell().child(t!("Maker")))
                    .child(format_cell().child(t!("Format")))
                    .child(kind_cell().child(t!("Kind")))
                    .child(state_cell().child(t!("State")))
                    .child(star_cell()),
            )
            .child(
                div()
                    .h(height)
                    .when(!self.rows.is_empty(), |d| d.child(list))
                    .when(self.rows.is_empty(), |d| {
                        d.flex()
                            .items_center()
                            .justify_center()
                            .debug_selector(|| "empty-plugins".into())
                            .child(nothing)
                    }),
            );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(13.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(self.search.clone()))
                    .child(self.choice(cx))
                    .child(
                        div()
                            .w(px(170.))
                            .flex_none()
                            .text_right()
                            .truncate()
                            .text_xs()
                            .text_color(theme::text_dim())
                            .child(widgets::text("plugin-count", status)),
                    ),
            )
            .when(progress.paused, |d| {
                d.child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_color(theme::cycle())
                                .child(t!("Some plug-ins are waiting for a licence window.")),
                        )
                        .child(widgets::button("continue-scan", t!("Continue")).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.change(cx, PluginLibrary::resume);
                            }),
                        )),
                )
            })
            .child(table)
            .child(self.footer(progress, cx))
            .when_some(error, |d, e| {
                d.child(div().text_color(theme::cycle()).child(e))
            })
            .when_some(self.menu.as_ref(), |d, menu| {
                let view = cx.weak_entity();
                d.child(widgets::popup_at(
                    menu.at,
                    menu.view.clone(),
                    move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.close_menu(window, cx));
                    },
                ))
            })
    }
}

#[cfg(any(test, feature = "capture"))]
pub mod preview {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::time::Instant;

    pub fn fixture(dir: &Path, empty: bool) -> io::Result<PluginLibrary> {
        if !empty {
            for name in ["Analog Tape", "Bright Room", "Dusty Keys"] {
                fs::create_dir_all(dir.join(format!("{name}.vst3")))?;
            }
            for (i, name) in [
                "A Great Big Modular Synthesizer with an Extra Long Name",
                "Air Chorus",
                "Bass Amp",
                "Concert Grand",
                "Dual Delay",
                "Electric Keys",
                "Flanger",
                "Gate",
                "Hall",
                "Limiter",
                "Marimba",
                "Organ",
                "Strings",
                "Vibes",
            ]
            .iter()
            .enumerate()
            {
                let path = dir.join(format!("{name}.vst3/Contents/Resources"));
                fs::create_dir_all(&path)?;
                let (vendor, kind) = if i.is_multiple_of(3) {
                    ("Quiet Instruments and Sound Design", "Instrument")
                } else {
                    ("Sundial", "Fx")
                };
                let json = format!(
                    r#"{{Classes: [{{
                    CID: '{:032x}', Category: 'Audio Module Class', Name: '{name}',
                    Vendor: '{vendor}', Version: '1', 'Sub Categories': ['{kind}']
                }}]}}"#,
                    i + 1
                );
                fs::write(path.join("moduleinfo.json"), json)?;
            }
        }
        let mut library =
            PluginLibrary::open_with_scanner(dir.join("cache"), vec![dir.to_owned()], |_| {
                Err(ScanError::TimedOut)
            })?;
        settle(&mut library)?;
        if !empty {
            library.set_enabled(&dir.join("Bass Amp.vst3"), false)?;
        }
        Ok(library)
    }

    pub fn settle(library: &mut PluginLibrary) -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while library.progress().scanning != 0 {
            if Instant::now() > deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            library.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    #[cfg(feature = "capture")]
    pub fn install(empty: bool, cx: &mut App) -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("moss-library-picture-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let library = fixture(&dir, empty);
        fs::remove_dir_all(&dir)?;
        share(library?, cx);
        Ok(())
    }
}
