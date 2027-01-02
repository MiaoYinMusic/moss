//! Project chooser. No project is opened or created here, only read. The owner shows
//! the system panel on OpenPanel and supplies fresh recents after Forget.

use gpui::{
    App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla,
    KeyDownEvent, LineFragment, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle,
    SharedString, Stateful, Window, div, linear_color_stop, linear_gradient, prelude::*, px,
    relative,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::commands::as_mac;
use crate::presenters::projects::ProjectStore;
use crate::project_window::people_panel::PersonData;
use crate::project_window::workspace::free_colour;
use crate::song_picture::{self, Picture, Stamp};
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::widgets::{Editor, Floating, MenuKeys, MenuLine, Menus};
use crate::{widgets, widgets::theme};
use moss_project_model::{PersonId, file_name};
use moss_project_session::{Profile, SavedServer, SharedCopy, Template};
use moss_sharing::{Invite, ListedSession, ServerLink};
use moss_ui_kit::words::{self, Text};
use std::rc::Rc;
use std::time::Duration;
use waves::Waves;

pub use frame::BUTTONS;

mod frame;
mod join;
mod new_project;
mod online;
mod recents;
#[cfg(feature = "capture")]
mod samples;
mod stage;
mod waves;
mod welcome;

pub struct Recent {
    pub path: PathBuf,
    /// See [`moss_project_model::ProjectFolder::local_id_at`].
    pub id: Option<String>,
    pub name: String,
    pub when: String,
    pub shared_with: Vec<String>,
    pub missing: bool,
    /// Not every system has a Trash for every disk.
    pub can_trash: bool,
    pub shared: Option<SharedCopy>,
}

pub struct StartData {
    pub recents: Vec<Recent>,
    /// The shared projects of the usual folder that are not among the recent ones any more.
    pub copies: Vec<(PathBuf, SharedCopy)>,
    pub templates: Vec<Template>,
    pub can_trash_templates: bool,
    pub reopen_last: bool,
    pub default_folder: PathBuf,
    pub suggested_name: String,
    /// Nothing was ever opened with this profile.
    pub is_first: bool,
}

impl StartData {
    /// The first project from `place` on that is still there, else the newest one. If all are
    /// gone, one of them still says so.
    fn next_from(&self, place: usize) -> Option<PathBuf> {
        let mut there = self.recents.iter().filter(|it| !it.missing);
        let next = self.recents.iter().skip(place).find(|it| !it.missing);
        let next = next.or_else(|| there.next()).or(self.recents.first());
        next.map(|it| it.path.clone())
    }

    /// When even the list of recent projects cannot be read.
    pub fn without_recents(default_folder: PathBuf) -> Self {
        Self {
            recents: Vec::new(),
            copies: Vec::new(),
            templates: Vec::new(),
            can_trash_templates: false,
            reopen_last: false,
            default_folder,
            suggested_name: "Untitled".into(),
            is_first: false,
        }
    }

    pub fn in_folder(recents: Vec<Recent>, default_folder: PathBuf) -> std::io::Result<Self> {
        let mut number = 1;
        let suggested_name = loop {
            let name = format!("Untitled {number}");
            if !default_folder.join(format!("{name}.moss")).try_exists()? {
                break name;
            }
            number += 1;
        };
        Ok(Self {
            recents,
            copies: Vec::new(),
            templates: Vec::new(),
            can_trash_templates: false,
            reopen_last: false,
            default_folder,
            suggested_name,
            is_first: false,
        })
    }
}

// An invite contains a secret. Don't include it in debug output.
#[derive(Clone, PartialEq, Eq)]
pub enum StartEvent {
    New {
        folder: PathBuf,
        name: String,
    },
    /// A new project that begins with everything in the template.
    FromTemplate {
        template: Template,
        folder: PathBuf,
        name: String,
    },
    RenameTemplate {
        template: Template,
        name: String,
    },
    TrashTemplate(Template),
    /// The one that had this id in the list, and no other that is there now.
    TrashProject {
        path: PathBuf,
        id: Option<String>,
    },
    Open {
        path: PathBuf,
    },
    OpenSession {
        path: PathBuf,
        invite: Invite,
        left: bool,
    },
    OpenPanel,
    ChooseFolder,
    ReopenLast(bool),
    Join {
        invite: String,
        folder: PathBuf,
        name: String,
    },
    Forget {
        path: PathBuf,
    },
    Close,
}

impl StartEvent {
    /// Whether it is about the new project or a template, and not about a song.
    fn is_about_new(&self) -> bool {
        matches!(
            self,
            Self::New { .. }
                | Self::FromTemplate { .. }
                | Self::RenameTemplate { .. }
                | Self::TrashTemplate(_)
                | Self::ChooseFolder
        )
    }
}

/// What the right button was pressed on.
#[derive(Clone)]
enum Subject {
    Template(Template),
    /// Where a recent project is.
    Project(PathBuf),
}

type SessionKey = (String, moss_sharing::Id);

struct Group {
    server: SavedServer,
    sessions: Vec<ListedSession>,
    error: Option<String>,
    request: Option<gpui::Task<()>>,
}

impl Group {
    fn new(server: SavedServer) -> Self {
        Self {
            server,
            sessions: Vec::new(),
            error: None,
            request: None,
        }
    }

    fn address(&self) -> String {
        self.server.address().to_string().to_ascii_lowercase()
    }

    fn key(&self, song: &ListedSession) -> SessionKey {
        (self.address(), song.project)
    }
}

enum Page {
    New,
    Join(Step),
}

enum Step {
    /// An invitation or a server link is asked for.
    Link,
    /// This one is chosen in the list.
    Session(SessionKey),
    /// The copy that the invitation makes gets its name.
    Copy {
        invite: Invite,
        /// Of the session, if the list has it.
        title: Option<String>,
        name: Entity<TextField>,
        /// What the field had at first.
        suggested: String,
    },
}

/// The pause before the disks are asked again that have not answered.
pub const LOOK_AGAIN: Duration = Duration::from_secs(2);

pub struct StartWindow {
    profile: Option<Rc<Profile>>,
    groups: Vec<Group>,
    _refresh: Option<gpui::Task<()>>,
    data: StartData,
    project_open: bool,
    /// Has the keys while they are for a list and not for a field.
    focus: FocusHandle,
    page: Page,
    /// What a new project begins with. `None` is empty.
    template: Option<Template>,
    /// The recent project that ⌘↩ opens.
    stage: Option<PathBuf>,
    /// Checks a server link or looks for the name of a copy, until there is another step.
    work: Option<gpui::Task<()>>,
    /// Of songs and templates, or why there is none. What is not in it is not read yet.
    pictures: HashMap<PathBuf, Result<Rc<Picture>, SharedString>>,
    /// When each of them was changed last, as far as nobody has changed it since.
    stamps: HashMap<PathBuf, Stamp>,
    /// Fills `pictures`.
    reading: Option<gpui::Task<()>>,
    /// Looks whether a song or a template has changed.
    looking: Option<gpui::Task<()>>,
    /// Reads the list of songs again.
    listing: Option<gpui::Task<()>>,
    /// Waits to ask for songs again whose disk has not answered.
    again: Option<gpui::Task<()>>,
    /// Of the song on the stage.
    waves: Option<Waves>,
    scroll: ScrollHandle,
    template_scroll: ScrollHandle,
    /// The open menu, and where the pointer was.
    menu: Option<(Subject, Point<Pixels>)>,
    menu_keys: MenuKeys,
    renaming: Option<(Template, Editor)>,
    /// The last one that got another name, before and after that.
    renamed: Option<[Template; 2]>,
    name: Entity<TextField>,
    invite: Entity<TextField>,
    /// Why the last wish could not be fulfilled, and what to do.
    error: Option<SharedString>,
    /// Whether that wish was about the new project, and so where the reason is read.
    is_about_new: bool,
    /// What Moss does or has done, until there is something else to say.
    note: Option<SharedString>,
}

impl EventEmitter<StartEvent> for StartWindow {}

impl StartWindow {
    pub fn new(
        data: StartData,
        project_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            let mut field = TextField::with_value(data.suggested_name.clone(), cx);
            field.set_tall(31.);
            field
        });
        let invite = cx.new(|cx| {
            let mut field = TextField::new(t!("Paste a link"), cx);
            field.set_sensitive(true);
            field.set_tall(33.);
            field
        });
        for field in [&name, &invite] {
            Self::listen(field, window, cx);
        }
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                return;
            }
            this.refresh_sessions(cx);
            crate::application::look_for_templates(cx);
            this.look_for_songs(cx);
        })
        .detach();
        let mut size = window.viewport_size();
        cx.observe_window_bounds(window, move |this, window, cx| {
            let before = std::mem::replace(&mut size, window.viewport_size());
            if before != size && this.is_in_list(window) {
                this.scroll_to_chosen();
                cx.notify();
            }
        })
        .detach();
        name.focus_handle(cx).focus(window, cx);
        let mut this = Self {
            profile: None,
            groups: Vec::new(),
            _refresh: None,
            stage: data.next_from(0),
            data,
            project_open,
            focus: cx.focus_handle(),
            page: Page::New,
            template: None,
            work: None,
            pictures: HashMap::new(),
            stamps: HashMap::new(),
            reading: None,
            looking: None,
            listing: None,
            again: None,
            waves: None,
            scroll: ScrollHandle::new(),
            template_scroll: ScrollHandle::new(),
            menu: None,
            menu_keys: MenuKeys::default(),
            renaming: None,
            renamed: None,
            name,
            invite,
            error: None,
            is_about_new: false,
            note: None,
        };
        this.read_pictures(cx);
        this.look_again_if_waiting(cx);
        this
    }

    fn listen(field: &Entity<TextField>, window: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(
            field,
            window,
            |this, field, event, window, cx| match event {
                TextFieldEvent::Confirmed => this.confirm(window, cx),
                TextFieldEvent::Cancelled => this.go_back(window, cx),
                // The name of a new project can also change while another field is here.
                TextFieldEvent::Changed if this.field() == field => {
                    this.work = None;
                    this.error = None;
                    cx.notify();
                }
                _ => {}
            },
        )
        .detach();
    }

    /// Asks the servers of the profile now and then every ten seconds, while the window is
    /// active.
    pub fn with_profile(
        mut self,
        profile: Rc<Profile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        self.profile = Some(profile);
        self.refresh_sessions(cx);
        self._refresh = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                let pause = cx.background_executor().timer(Duration::from_secs(10));
                pause.await;
                let refresh = this.update_in(cx, |this, window, cx| {
                    if window.is_window_active() {
                        this.refresh_sessions(cx);
                    }
                });
                if refresh.is_err() {
                    break;
                }
            }
        }));
        self
    }

    pub fn folder(&self) -> &std::path::Path {
        &self.data.default_folder
    }

    #[cfg(test)]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    #[cfg(test)]
    pub fn data(&self) -> &StartData {
        &self.data
    }

    /// In the language of the window. A name in it can look like a text of Moss.
    pub fn set_error(&mut self, error: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(error.into());
        self.note = None;
        cx.notify();
    }

    #[cfg(test)]
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    pub fn set_note(&mut self, note: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(note.into());
        cx.notify();
    }

    /// Moss begins with this now. The next error is about it.
    pub fn begin(&mut self, wish: &StartEvent, cx: &mut Context<Self>) {
        self.is_about_new = wish.is_about_new();
        self.error = None;
        self.note = None;
        cx.notify();
    }

    /// The new project cannot be made as it is.
    fn refuse(&mut self, why: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.is_about_new = true;
        self.set_error(why, cx);
    }

    /// Without one, there is nothing to go back to.
    pub fn set_project_open(&mut self, is_open: bool, cx: &mut Context<Self>) {
        self.project_open = is_open;
        cx.notify();
    }

    pub fn set_reopen_last(&mut self, on: bool, cx: &mut Context<Self>) {
        self.data.reopen_last = on;
        cx.notify();
    }

    pub fn set_data(&mut self, data: StartData, window: &mut Window, cx: &mut Context<Self>) {
        // It can have begun before this.
        self.listing = None;
        if self.name.read(cx).text() == self.data.suggested_name {
            let suggested = data.suggested_name.clone();
            (self.name).update(cx, |field, cx| field.set_value(suggested, true, cx));
        }
        let is_moved = data.default_folder != self.data.default_folder;
        self.template = self.kept(&data.templates);
        let place = self.place_on_stage();
        self.data = data;
        self.keep_stage(place);
        self.let_go();
        if is_moved {
            self.suggest_again(window, cx);
        }
        self.read_pictures(cx);
        self.look_again_if_waiting(cx);
        self.give_keys(self.is_in_list(window), window, cx);
    }

    /// Another folder can have other names that are free, or that are taken.
    fn suggest_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Page::Join(Step::Copy {
            invite,
            title,
            name,
            suggested,
        }) = &self.page
        else {
            return;
        };
        if name.read(cx).text() == suggested {
            self.suggest_copy(invite.clone(), title.clone(), window, cx);
        }
    }

    /// Somebody may have renamed or removed a song, or no longer shares it.
    pub fn look_for_songs(&mut self, cx: &mut Context<Self>) {
        let Some(data) = crate::application::start_data(cx) else {
            self.look_for_changes(cx);
            return;
        };
        self.listing = Some(cx.spawn(async move |this, cx| {
            let Ok(data) = data.await else { return };
            let _ = this.update(cx, |this, cx| this.set_songs(data, cx));
        }));
    }

    /// All else stays as it is.
    fn set_songs(&mut self, data: StartData, cx: &mut Context<Self>) {
        let place = self.place_on_stage();
        self.data.recents = data.recents;
        self.data.copies = data.copies;
        self.keep_stage(place);
        self.let_go();
        self.read_pictures(cx);
        self.look_for_changes(cx);
        self.read_waves(cx);
        self.look_again_if_waiting(cx);
        cx.notify();
    }

    /// A sleeping disk needs some seconds, and then its songs are there.
    fn look_again_if_waiting(&mut self, cx: &mut Context<Self>) {
        self.again = crate::application::waits_for_recents(cx).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LOOK_AGAIN).await;
                let _ = this.update(cx, |this, cx| this.look_for_songs(cx));
            })
        });
    }

    /// Of songs that have left the lists or no longer answer.
    fn let_go(&mut self) {
        let listed: HashSet<_> = Self::picture_paths(&self.data).collect();
        self.pictures.retain(|path, _| listed.contains(path));
        self.stamps.retain(|path, _| listed.contains(path));
        // A song that is left only as a copy from a server has no menu.
        let has_menu = |path: &Path| self.data.recents.iter().any(|it| it.path == *path);
        if matches!(&self.menu, Some((Subject::Project(path), _)) if !has_menu(path)) {
            self.menu = None;
            self.menu_keys.reset();
        }
    }

    fn picture_paths(data: &StartData) -> impl Iterator<Item = &PathBuf> {
        let recents = data
            .recents
            .iter()
            .filter(|it| !it.missing)
            .map(|it| &it.path);
        let copies = data.copies.iter().map(|it| &it.0);
        let templates = data.templates.iter().map(|it| &it.path);
        recents.chain(copies).chain(templates)
    }

    /// The next one has moved up to the `place` of a song that is gone.
    fn keep_stage(&mut self, place: Option<usize>) {
        if self.place_on_stage().is_none() {
            self.stage = self.data.next_from(place.unwrap_or(0));
        }
    }

    /// See [`Self::set_songs`].
    pub fn set_templates(
        &mut self,
        templates: Vec<Template>,
        can_trash: bool,
        cx: &mut Context<Self>,
    ) {
        self.template = self.kept(&templates);
        self.data.templates = templates;
        self.data.can_trash_templates = can_trash;
        self.read_pictures(cx);
        cx.notify();
    }

    /// The chosen template if it is in the new list, perhaps with its new name.
    fn kept(&self, new: &[Template]) -> Option<Template> {
        let template = self.template.as_ref()?;
        let renamed = match &self.renamed {
            Some([old, new]) if old == template => new,
            _ => template,
        };
        let there = [template, renamed].into_iter().find(|it| new.contains(it));
        there.cloned()
    }

    /// One after the other. A large song needs a lot of memory while it is read.
    fn read_pictures(&mut self, cx: &mut Context<Self>) {
        if self.reading.as_ref().is_some_and(|it| !it.is_ready()) {
            return;
        }
        self.reading = Some(cx.spawn(async move |this, cx| {
            while let Ok(Some(path)) =
                this.read_with(cx, |this, _| this.unread().map(Path::to_owned))
            {
                let song = path.clone();
                let picture = cx.background_spawn(async move {
                    (song_picture::stamp(&song), Picture::read(&song))
                });
                let (stamp, picture) = picture.await;
                let _ = this.update(cx, |this, cx| {
                    if !Self::picture_paths(&this.data).any(|it| it == &path) {
                        return;
                    }
                    if this.waves.as_ref().is_some_and(|it| it.song == path) {
                        // Those of what it was before.
                        this.waves = None;
                    }
                    this.stamps.insert(path.clone(), stamp);
                    this.pictures.insert(path, picture.map(Rc::new));
                    this.read_waves(cx);
                    cx.notify();
                });
            }
        }));
    }

    /// The song on the stage first, then the lists, then the templates.
    fn unread(&self) -> Option<&Path> {
        let stage = self.song_on_stage().into_iter();
        let recents = self.data.recents.iter().filter(|it| !it.missing);
        let recents = recents.map(|it| it.path.as_path());
        // Nobody sees those of the sessions before.
        let sessions = matches!(self.page, Page::Join(_)).then(|| self.sessions());
        let sessions = sessions.into_iter().flatten();
        let copies = sessions.filter_map(|(group, song)| self.local_copy(&group.key(song)));
        let copies = copies.map(|it| it.0);
        let templates = self.data.templates.iter().map(|it| it.path.as_path());
        let mut all = stage.chain(recents).chain(copies).chain(templates);
        all.find(|path| !self.stamps.contains_key(*path))
    }

    /// Reads those again that somebody has changed, perhaps in another program. Until then the
    /// old pictures stay.
    fn look_for_changes(&mut self, cx: &mut Context<Self>) {
        let known = self.stamps.clone();
        let changed = cx.background_spawn(async move {
            let changed = known
                .into_iter()
                .filter(|(path, stamp)| song_picture::stamp(path) != *stamp);
            changed.map(|(path, _)| path).collect::<Vec<_>>()
        });
        self.looking = Some(cx.spawn(async move |this, cx| {
            let changed = changed.await;
            let _ = this.update(cx, |this, cx| {
                for path in changed {
                    this.stamps.remove(&path);
                }
                this.read_pictures(cx);
            });
        }));
    }

    /// The one whose arrangement is shown, if it is on this Mac.
    fn song_on_stage(&self) -> Option<&Path> {
        if matches!(self.page, Page::New) {
            let recent = &self.data.recents[self.place_on_stage()?];
            return (!recent.missing).then_some(recent.path.as_path());
        }
        let (group, song) = self.session_on_stage()?;
        Some(self.local_copy(&group.key(song))?.0)
    }

    fn place_on_stage(&self) -> Option<usize> {
        let stage = self.stage.as_ref()?;
        self.data.recents.iter().position(|it| it.path == *stage)
    }

    fn show_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scroll = ScrollHandle::new();
        self.turn_to(Page::New, window, cx);
    }

    /// Asks for an invitation or a server link, and lists the sessions of the servers.
    pub fn show_join(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.page, Page::New) {
            self.scroll = ScrollHandle::new();
        }
        self.turn_to(Page::Join(Step::Link), window, cx);
        self.refresh_sessions(cx);
    }

    fn turn_to(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let in_list = matches!(page, Page::Join(Step::Session(_)));
        self.page = page;
        self.work = None;
        self.read_pictures(cx);
        self.give_keys(in_list, window, cx);
    }

    /// One step back, and out of the window if there is something behind it.
    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.page {
            Page::Join(Step::Copy { .. }) => self.show_join(window, cx),
            Page::Join(_) => self.show_new(window, cx),
            Page::New if self.project_open => cx.emit(StartEvent::Close),
            Page::New => {}
        }
    }

    /// The one that can be typed in now.
    fn field(&self) -> &Entity<TextField> {
        match &self.page {
            Page::New => &self.name,
            Page::Join(Step::Copy { name, .. }) => name,
            Page::Join(_) => &self.invite,
        }
    }

    /// Whether the keys are for the list of songs or sessions, and not for a field.
    fn is_in_list(&self, window: &Window) -> bool {
        let is_chosen = match &self.page {
            Page::New => self.stage.is_some(),
            Page::Join(step) => matches!(step, Step::Session(_)),
        };
        is_chosen && self.focus.is_focused(window)
    }

    fn give_keys(&mut self, to_list: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.read_waves(cx);
        if to_list {
            self.scroll_to_chosen();
            self.focus.focus(window, cx);
        } else {
            self.field().focus_handle(cx).focus(window, cx);
            self.template_scroll.scroll_to_item(self.template_place());
        }
        cx.notify();
    }

    fn scroll_to_chosen(&self) {
        let place = match self.chosen_session() {
            Some(key) => self.place_of_session(key),
            None => self.place_on_stage(),
        };
        if let Some(i) = place {
            self.scroll.scroll_to_item(i);
        }
    }

    /// What Return does now.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.page {
            Page::New if self.is_in_list(window) => self.open_stage(cx),
            Page::New => self.create(cx),
            Page::Join(Step::Link) => self.follow_link(window, cx),
            Page::Join(Step::Session(key)) => self.open_session(&key.clone(), window, cx),
            Page::Join(Step::Copy { invite, name, .. }) => {
                let (invite, name) = (invite.to_string(), name.clone());
                if let Some(name) = self.folder_name(&name, cx) {
                    let folder = self.data.default_folder.clone();
                    cx.emit(StartEvent::Join {
                        invite,
                        folder,
                        name,
                    });
                }
            }
        }
    }

    fn open_stage(&self, cx: &mut Context<Self>) {
        let recent = self.place_on_stage().map(|i| &self.data.recents[i]);
        if let Some(recent) = recent.filter(|it| !it.missing) {
            let path = recent.path.clone();
            cx.emit(StartEvent::Open { path });
        }
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.folder_name(&self.name.clone(), cx) else {
            return;
        };
        let folder = self.data.default_folder.clone();
        cx.emit(match self.template.clone() {
            Some(template) => StartEvent::FromTemplate {
                template,
                folder,
                name,
            },
            None => StartEvent::New { folder, name },
        });
    }

    /// What is in the field, if a folder can have that name.
    fn folder_name(&mut self, field: &Entity<TextField>, cx: &mut Context<Self>) -> Option<String> {
        let name = field.read(cx).text().trim().to_owned();
        let why = match name.as_str() {
            "" | "." | ".." => t!("Enter a name.").to_owned(),
            _ => match file_name::problem(&name) {
                Some(why) => words::say(why),
                None => return Some(name),
            },
        };
        self.refuse(why, cx);
        None
    }

    fn follow_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_checking() {
            return;
        }
        self.turn_to(Page::Join(Step::Link), window, cx);
        let text = self.invite.read(cx).text().trim().to_owned();
        let why = match text.parse() {
            Ok(invite) => return self.follow_invite(invite, window, cx),
            Err(why) => why,
        };
        // The next paste replaces it.
        let all = &crate::widgets::text_field::SelectAll;
        self.invite
            .focus_handle(cx)
            .dispatch_action(all, window, cx);
        if text.starts_with("moss+server://") {
            self.add_link(text.parse(), cx);
        } else if text.starts_with("moss") {
            self.set_error(words::say(why), cx);
        } else {
            self.set_error(t!("Paste an invitation or a server link."), cx);
        }
    }

    /// One to a session of the list does what the button of that session does.
    fn follow_invite(&mut self, invite: Invite, window: &mut Window, cx: &mut Context<Self>) {
        let server = invite.address.to_string().to_ascii_lowercase();
        let key = (server, invite.project);
        if !self.sessions().any(|(group, song)| group.key(song) == key) {
            return self.suggest_copy(invite, None, window, cx);
        }
        self.turn_to(Page::Join(Step::Session(key.clone())), window, cx);
        // Who has left it reads first what the button does.
        if !self.local_copy(&key).is_some_and(|(_, left)| left) {
            self.open_session(&key, window, cx);
        }
    }

    /// Asks for the name of the copy, with one that is free. It is that of the session, if
    /// that is known.
    fn suggest_copy(
        &mut self,
        invite: Invite,
        title: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(title) = title else {
            let name = self.data.suggested_name.clone();
            return self.name_copy(invite, None, name, window, cx);
        };
        let folder = self.data.default_folder.clone();
        self.work = Some(cx.spawn_in(window, async move |this, cx| {
            let name = cx.background_spawn({
                let title = title.clone();
                async move { ProjectStore::copy_name(&folder, &title) }
            });
            let name = name.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.work = None;
                match name {
                    Ok(name) => this.name_copy(invite, Some(title), name, window, cx),
                    Err(reason) => this.set_error(reason, cx),
                }
            });
        }));
    }

    fn name_copy(
        &mut self,
        invite: Invite,
        title: Option<String>,
        suggested: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = cx.new(|cx| {
            let mut field = TextField::with_value(suggested.clone(), cx);
            field.set_tall(31.);
            field
        });
        Self::listen(&name, window, cx);
        let step = Step::Copy {
            invite,
            title,
            name,
            suggested,
        };
        self.turn_to(Page::Join(step), window, cx);
    }

    fn is_checking(&self) -> bool {
        self.work.is_some() && matches!(self.page, Page::Join(Step::Link))
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(target_os = "macos"))]
        if crate::app_menu::has_taken_key(cx) {
            return cx.stop_propagation();
        }
        if widgets::is_window_system_key(&event.keystroke) {
            return;
        }
        if self.menu_key(event, window, cx) {
            return cx.stop_propagation();
        }
        if self.renaming.is_some() {
            return;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = as_mac(event.keystroke.modifiers);
        if modifiers == gpui::Modifiers::command() {
            match key {
                "w" => cx.emit(StartEvent::Close),
                // In the field it would create a project.
                "enter" if matches!(self.page, Page::New) => {
                    if self.name.read(cx).is_composing() {
                        return;
                    }
                    if !widgets::is_held(event, cx) {
                        self.open_stage(cx);
                    }
                }
                "j" if matches!(self.page, Page::New) => self.show_join(window, cx),
                _ => return,
            }
            return cx.stop_propagation();
        }
        if !cfg!(target_os = "macos") && modifiers.control {
            return;
        }
        // Only these leave the field, and not that of a copy. Editing and confirmation belong
        // to it, including the input method's candidate list.
        let leaves = modifiers == Default::default()
            && matches!(key, "down" | "up" | "tab")
            && !matches!(self.page, Page::Join(Step::Copy { .. }));
        if modifiers.platform || (self.field().focus_handle(cx).is_focused(window) && !leaves) {
            return;
        }
        match key {
            "escape" if !widgets::is_held(event, cx) => self.go_back(window, cx),
            "enter" if !widgets::is_held(event, cx) => self.confirm(window, cx),
            "escape" | "enter" => {}
            "down" | "up" => match &self.page {
                Page::New => self.browse(key == "down", window, cx),
                Page::Join(_) => self.browse_sessions(key == "down", window, cx),
            },
            "tab" => self.change_side(window, cx),
            "home" | "end" | "pageup" | "pagedown" => self.leap(key, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// From the field to the list, and back.
    fn change_side(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let to_list = !self.is_in_list(window);
        if matches!(self.page, Page::New) {
            return self.give_keys(to_list && self.stage.is_some(), window, cx);
        }
        let first = self.sessions().next().map(|(group, song)| group.key(song));
        let step = first.filter(|_| to_list).map(Step::Session);
        self.turn_to(Page::Join(step.unwrap_or(Step::Link)), window, cx);
    }

    /// To an end of the list that has the keys, or by as many rows as it shows.
    fn leap(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_in_list(window) {
            return;
        }
        let row = match self.page {
            Page::New => recents::ROW,
            Page::Join(_) => join::ROW,
        };
        let page = (f32::from(self.scroll.bounds().size.height) / row).max(1.) as isize;
        let by = match key {
            "home" => isize::MIN,
            "end" => isize::MAX,
            "pageup" => -page,
            _ => page,
        };
        let from = |place: Option<usize>, count: usize| {
            let place = place.unwrap_or_default().saturating_add_signed(by);
            place.min(count.saturating_sub(1))
        };
        if matches!(self.page, Page::New) {
            let place = from(self.place_on_stage(), self.data.recents.len());
            self.stage = self.data.recents.get(place).map(|it| it.path.clone());
            return self.give_keys(true, window, cx);
        }
        let keys: Vec<_> = self.sessions().map(|(g, s)| g.key(s)).collect();
        let place = keys
            .iter()
            .position(|key| Some(key) == self.chosen_session());
        if let Some(key) = keys.get(from(place, keys.len())) {
            self.turn_to(Page::Join(Step::Session(key.clone())), window, cx);
        }
    }

    /// From the empty project through the templates to the song on the stage, and on from there.
    fn browse(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_in_list(window) {
            let place = self.place_on_stage().unwrap_or_default();
            if !down && place == 0 {
                return self.give_keys(false, window, cx);
            }
            let next = if down { place + 1 } else { place - 1 };
            if let Some(recent) = self.data.recents.get(next) {
                self.stage = Some(recent.path.clone());
            }
            return self.give_keys(true, window, cx);
        }
        let place = self.template_place();
        if down && place == self.data.templates.len() {
            if self.stage.is_none() {
                self.stage = self.data.recents.first().map(|it| it.path.clone());
            }
            return self.give_keys(self.stage.is_some(), window, cx);
        }
        let next = if down {
            place + 1
        } else {
            place.saturating_sub(1)
        };
        let template = next.checked_sub(1).map(|i| &self.data.templates[i]);
        self.template = template.cloned();
        self.give_keys(false, window, cx);
    }

    /// Where the chosen one is in the list, which begins with the empty project.
    fn template_place(&self) -> usize {
        let mut templates = self.data.templates.iter();
        let place = templates.position(|it| Some(it) == self.template.as_ref());
        place.map_or(0, |i| i + 1)
    }

    /// What went wrong with the form, or what Moss does or has done.
    fn message(&self, width: f32, window: &Window) -> Option<Stateful<Div>> {
        if let Some(error) = self.error.as_ref().filter(|_| !self.is_about_song()) {
            let error = message("start-error", error, width, window);
            return Some(error.text_color(theme::alarm()));
        }
        let note = message("start-note", self.note.as_ref()?, width, window);
        Some(note.text_color(theme::text_dim()))
    }

    /// Whether the error is read on the stage.
    fn is_about_song(&self) -> bool {
        !self.is_about_new && matches!(self.page, Page::New)
    }

    pub(crate) fn shows_menu(&self) -> bool {
        self.menu.is_some()
    }

    fn open_menu(&self, cx: &Context<Self>) -> Option<Div> {
        let (_, at) = self.menu.as_ref()?;
        let list = div()
            .p_1()
            .floating()
            .occlude()
            .text_color(theme::text())
            .children(self.menu_rows(cx));
        let close = cx.listener(|this, _: &MouseDownEvent, window, cx| this.close_menu(window, cx));
        Some(widgets::popup_at(*at, list, close))
    }

    /// Chooses the subject, too, as the Finder does.
    fn open_menu_of(
        &mut self,
        subject: &Subject,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if widgets::wants_menu(event) {
            // The focus stays where the next lines put it.
            window.prevent_default();
            match subject {
                Subject::Template(template) => self.template = Some(template.clone()),
                Subject::Project(path) => self.stage = Some(path.clone()),
            }
            self.give_keys(matches!(subject, Subject::Project(_)), window, cx);
            self.menu = Some((subject.clone(), event.position));
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn project_menu(&mut self, cx: &mut Context<Self>) {
        let Some(i) = self.place_on_stage() else {
            return;
        };
        let Some(row) = self.scroll.bounds_for_item(i) else {
            return;
        };
        let at = row.center() + self.scroll.offset();
        let at = crate::app_menu::menu_position(at, self.scroll.bounds());
        let subject = Subject::Project(self.data.recents[i].path.clone());
        self.menu = Some((subject, at));
        cx.notify();
    }

    /// Its line becomes a field.
    fn rename(&mut self, template: Template, window: &mut Window, cx: &mut Context<Self>) {
        let renamed = template.clone();
        let accept = move |this: &mut Self, name: &str, cx: &mut Context<Self>| {
            if name == renamed.name {
                return true;
            }
            // The field stays open. Otherwise the next name would be that of a new project.
            match renamed.renamed(name) {
                Ok(new) => this.renamed = Some([renamed.clone(), new]),
                Err(problem) => {
                    this.refuse(words::say(&problem.to_string()), cx);
                    return false;
                }
            }
            cx.emit(StartEvent::RenameTemplate {
                template: renamed.clone(),
                name: name.to_owned(),
            });
            true
        };
        let name = template.name.clone();
        let editor = Editor::open(name, window, cx, accept, |this| {
            this.renaming = None;
            this.error = None;
        });
        cx.subscribe(&editor.field, |this, _, event, cx| {
            if matches!(event, TextFieldEvent::Changed) {
                this.error = None;
                cx.notify();
            }
        })
        .detach();
        self.renaming = Some((template, editor));
    }
}

pub(crate) const SHOW: Text = if cfg!(target_os = "macos") {
    n!("Show in Finder")
} else if cfg!(windows) {
    n!("Show in File Explorer")
} else {
    n!("Show in Files")
};

/// What the right button opens on a template or a recent project.
impl Menus for StartWindow {
    fn menu_lines(&self, _: &App) -> Vec<MenuLine<Self>> {
        match &self.menu {
            Some((Subject::Template(template), _)) => {
                Self::template_lines(template.clone(), self.data.can_trash_templates)
            }
            Some((Subject::Project(path), _)) => {
                let mut recents = self.data.recents.iter();
                let recent = recents.find(|it| it.path == *path);
                recent.map(Self::project_lines).unwrap_or_default()
            }
            None => Vec::new(),
        }
    }

    fn menu_keys(&self) -> &MenuKeys {
        &self.menu_keys
    }

    fn close_menu(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.menu_keys.reset();
        cx.notify();
    }
}

impl StartWindow {
    fn template_lines(template: Template, can_trash: bool) -> Vec<MenuLine<Self>> {
        let (renamed, shown) = (template.clone(), template.path.clone());
        let mut lines = vec![
            MenuLine::new(
                "template-new",
                t!("New Project from Template"),
                false,
                |this: &mut Self, _, cx| {
                    this.menu = None;
                    this.create(cx);
                },
            ),
            MenuLine::new(
                "template-rename",
                t!("Rename…"),
                false,
                move |this: &mut Self, window, cx| {
                    this.menu = None;
                    this.rename(renamed.clone(), window, cx);
                },
            ),
            Self::show_line("template-show", shown),
        ];
        if can_trash {
            lines.push(MenuLine::new(
                "template-trash",
                t!("Move to Trash…"),
                false,
                move |this: &mut Self, _, cx| {
                    this.menu = None;
                    cx.emit(StartEvent::TrashTemplate(template.clone()));
                },
            ));
        }
        lines
    }

    /// Nothing but the list knows a missing one.
    fn project_lines(recent: &Recent) -> Vec<MenuLine<Self>> {
        let (path, id) = (recent.path.clone(), recent.id.clone());
        let forgotten = path.clone();
        let forget = MenuLine::new(
            "project-forget",
            t!("Remove from List"),
            false,
            move |this: &mut Self, _, cx| {
                this.menu = None;
                let path = forgotten.clone();
                cx.emit(StartEvent::Forget { path });
            },
        );
        if recent.missing {
            return vec![forget];
        }
        let show = Self::show_line("project-show", path.clone());
        if !recent.can_trash {
            return vec![show, forget];
        }
        let mut trash = MenuLine::new(
            "project-trash",
            t!("Move to Trash…"),
            false,
            move |this: &mut Self, _, cx| {
                this.menu = None;
                let (path, id) = (path.clone(), id.clone());
                cx.emit(StartEvent::TrashProject { path, id });
            },
        );
        trash.is_apart = true;
        vec![show, forget, trash]
    }

    fn show_line(id: &'static str, path: PathBuf) -> MenuLine<Self> {
        MenuLine::new(id, SHOW.look_up(), false, move |this: &mut Self, _, cx| {
            this.menu = None;
            cx.reveal_path(&path);
        })
    }

    fn add_link(&mut self, link: Result<ServerLink, &'static str>, cx: &mut Context<Self>) {
        let link = match link {
            Ok(link) => link,
            Err(reason) => return self.set_error(words::say(reason), cx),
        };
        let Some(profile) = self.profile.clone() else {
            return self.set_error(t!("Open a Moss profile to add a server."), cx);
        };
        let server = SavedServer::from(link);
        let tls = profile.tls_options();
        self.error = None;
        self.work = Some(cx.spawn(async move |this, cx| {
            let checked = cx
                .background_spawn(async move {
                    let checked = server.check(&tls);
                    checked.map(|()| server).map_err(|e| said_by_server(&e))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.work = None;
                let added = checked.and_then(|server| {
                    let added = profile.add_server(server);
                    added.map_err(|error| words::say(&error.to_string()))
                });
                match added {
                    Ok(()) => {
                        this.invite
                            .update(cx, |field, cx| field.set_value(String::new(), false, cx));
                        this.refresh_sessions(cx);
                    }
                    Err(reason) => this.set_error(reason, cx),
                }
            });
        }));
        cx.notify();
    }

    fn refresh_sessions(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = &self.profile else { return };
        let mut old = std::mem::take(&mut self.groups);
        self.groups = profile
            .servers()
            .into_iter()
            .map(|server| match old.iter().position(|g| g.server == server) {
                Some(i) => old.remove(i),
                None => Group::new(server),
            })
            .collect();
        for i in 0..self.groups.len() {
            if self.asks(&self.groups[i].server) {
                self.fetch(i, cx);
            }
        }
        self.keep_session(cx);
        cx.notify();
    }

    fn fetch(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(profile) = &self.profile else { return };
        let group = &mut self.groups[index];
        if group.request.is_some() {
            return;
        }
        let Some(link) = group.server.link() else {
            return;
        };
        let tls = profile.tls_options();
        // Each blocking probe has its own worker, even on a single-thread executor.
        let (send, receive) = std::sync::mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("Moss sessions".into())
            .spawn(move || {
                let result = moss_sharing::list_sessions(&link, &tls);
                let result = result.map_err(|e| said_by_server(&e));
                let _ = send.send(result);
            });
        if let Err(error) = worker {
            group.error = Some(t!("Couldn’t check this server. {error}", error));
            return;
        }
        group.error = None;
        let server = group.server.clone();
        group.request = Some(cx.spawn(async move |this, cx| {
            use std::sync::mpsc::TryRecvError;
            let result = loop {
                match receive.try_recv() {
                    Ok(result) => break result,
                    Err(TryRecvError::Disconnected) => {
                        break Err(t!("Couldn’t check this server.").into());
                    }
                    Err(TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(40))
                            .await
                    }
                }
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(group) = this.groups.iter_mut().find(|g| g.server == server) {
                    group.request = None;
                    match result {
                        Ok(mut songs) => {
                            songs.sort_by_key(|song| std::cmp::Reverse(song.changed));
                            group.sessions = songs;
                        }
                        Err(reason) => {
                            group.error = Some(reason);
                            group.sessions.clear();
                        }
                    }
                    this.keep_session(cx);
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn sessions(&self) -> impl Iterator<Item = (&Group, &ListedSession)> {
        self.groups
            .iter()
            .flat_map(|group| group.sessions.iter().map(move |song| (group, song)))
    }

    /// Nothing is chosen any more if it is gone from the list. The list stays where it is.
    fn keep_session(&mut self, cx: &mut Context<Self>) {
        let is_there = |(server, project): &SessionKey| {
            let mut groups = self.groups.iter().filter(|it| it.address() == *server);
            // As long as the server does not answer, nobody knows.
            groups.any(|it| {
                let is_open = it.error.is_some() || it.request.is_some();
                is_open || it.sessions.iter().any(|s| s.project == *project)
            })
        };
        if self.chosen_session().is_some_and(|key| !is_there(key)) {
            self.leave_session(cx);
        }
        // Another one can be on the stage now, or have come to this Mac.
        self.read_pictures(cx);
        self.read_waves(cx);
    }

    /// Back to the field for a link.
    fn leave_session(&mut self, cx: &mut Context<Self>) {
        if self.chosen_session().is_some() {
            self.page = Page::Join(Step::Link);
            self.work = None;
            self.read_waves(cx);
            cx.notify();
        }
    }

    fn chosen_session(&self) -> Option<&SessionKey> {
        match &self.page {
            Page::Join(Step::Session(key)) => Some(key),
            _ => None,
        }
    }

    /// Its place among all that is in the list.
    fn place_of_session(&self, key: &SessionKey) -> Option<usize> {
        let mut index = 0;
        for group in &self.groups {
            index += usize::from(self.groups.len() > 1);
            if let Some(i) = group.sessions.iter().position(|s| group.key(s) == *key) {
                return Some(index + i);
            }
            index += group.sessions.len().max(1);
        }
        None
    }

    /// Whether its row was drawn as a whole, or all but a rounding error.
    fn is_in_sight(&self, key: &SessionKey) -> bool {
        let row = self.place_of_session(key);
        let row = row.and_then(|i| self.scroll.bounds_for_item(i));
        let (list, moved) = (self.scroll.bounds(), self.scroll.offset().y);
        row.is_some_and(|row| {
            row.top() + moved > list.top() - px(1.) && row.bottom() + moved < list.bottom() + px(1.)
        })
    }

    fn browse_sessions(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let keys: Vec<_> = self.sessions().map(|(g, s)| g.key(s)).collect();
        let current = keys
            .iter()
            .position(|key| Some(key) == self.chosen_session());
        let next = match (current, down) {
            (None, true) => keys.first(),
            (Some(i), true) => keys.get((i + 1).min(keys.len() - 1)),
            (Some(i), false) => i.checked_sub(1).and_then(|i| keys.get(i)),
            _ => None,
        };
        let step = next.cloned().map_or(Step::Link, Step::Session);
        // A link is checked until something else is chosen.
        if current.is_some() || matches!(step, Step::Session(_)) {
            self.turn_to(Page::Join(step), window, cx);
        }
    }

    fn local_copy(&self, key: &SessionKey) -> Option<(&Path, bool)> {
        let recents = self.data.recents.iter().filter(|it| !it.missing);
        let recents = recents.filter_map(|it| Some((&it.path, it.shared.as_ref()?)));
        let me = self.profile.as_ref().map(|it| it.me().id);
        let others = self.data.copies.iter().map(|(path, copy)| (path, copy));
        let mine = others.filter(|(_, copy)| Some(copy.person) == me);
        let mut copies = recents.chain(mine);
        let copy = copies.find(|(_, it)| it.server == key.0 && it.project == key.1)?;
        Some((copy.0, copy.1.left))
    }

    fn open_session(&mut self, key: &SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some((group, song)) = self.sessions().find(|(g, s)| g.key(s) == *key) else {
            return;
        };
        let invite = Invite {
            address: group.server.address().clone(),
            project: song.project,
            secret: song.secret,
        };
        if let Some((path, left)) = self.local_copy(key) {
            if left && !self.is_in_sight(key) {
                // First one reads in its row what that does.
                self.scroll_to_chosen();
                return cx.notify();
            }
            return cx.emit(StartEvent::OpenSession {
                path: path.to_owned(),
                invite,
                left,
            });
        }
        let title = Some(song.name.clone());
        self.suggest_copy(invite, title, window, cx);
    }
}

/// In the language of the window. A server that refuses a key speaks to whoever shares a project
/// there.
fn said_by_server(error: &std::io::Error) -> String {
    let reason = error.to_string();
    match reason.contains("needs its server key") {
        true => {
            t!("The server key is not right. Ask the owner of the server for a new link.").into()
        }
        false => words::say(&reason),
    }
}

fn online_person(person: &moss_sharing::Person) -> PersonData {
    let colour = match person.colour {
        0 => free_colour(&[], PersonId::from_bytes(person.id)),
        colour => gpui::rgb(colour).into(),
    };
    PersonData {
        id: person.id,
        name: person.name.clone(),
        colour,
        you: false,
        place: None,
        online: true,
        together: false,
        has_to_take_back: false,
        voice: None,
        status: String::new(),
    }
}

/// Above a list or a form.
fn heading(text: &'static str) -> Div {
    div()
        .flex_none()
        .text_size(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

/// The color of text that is not the first one to be read.
fn soft() -> Hsla {
    gpui::rgb(0xc9cdcf).into()
}

fn dim(text: String) -> Div {
    div()
        .text_size(px(11.5))
        .text_color(gpui::rgb(0xacb0b2))
        .font_features(widgets::even_digits())
        .truncate()
        .child(text)
}

/// It never takes more than three lines, so there is always a place for it. The whole of it is
/// in a tip. `width` is what its place has.
fn message(id: &'static str, text: &SharedString, width: f32, window: &Window) -> Stateful<Div> {
    let tip = widgets::tip(text.to_string());
    let text = widgets::text(id, without_middle(text, width, window))
        .w_full()
        .text_size(px(MESSAGE_SIZE))
        .line_height(px(MESSAGE / 3.))
        .text_ellipsis()
        .line_clamp(3);
    text.id(id).tooltip(tip)
}

/// How high the place for a message is.
const MESSAGE: f32 = 42.;
const MESSAGE_SIZE: f32 = 11.5;
/// How wide its places are.
const ON_STAGE: f32 = 414.;
const BESIDE_CREATE: f32 = 181.;
const BELOW_LINK: f32 = 244.;

/// What does not fit into three lines of a message loses its middle, mostly the way to a file.
/// It begins with what went wrong, and ends with the reason, which gets two of them.
fn without_middle(text: &SharedString, width: f32, window: &Window) -> SharedString {
    let system = window.text_system();
    let mut wrapper = system.line_wrapper(widgets::font(), px(MESSAGE_SIZE));
    let mut fits = |text: &str| {
        let text = [LineFragment::text(text)];
        let breaks = wrapper.wrap_line(&text, px(width), Default::default());
        breaks.count() < 3
    };
    if fits(text) {
        return text.clone();
    }
    let letters: Vec<char> = text.chars().collect();
    let shortened = |kept: usize| {
        let (start, end) = (kept / 3, letters.len() - (kept - kept / 3));
        let [start, end] = [&letters[..start], &letters[end..]].map(String::from_iter);
        format!("{}…{}", start.trim_end(), end.trim_start())
    };
    let kept: Vec<usize> = (0..letters.len()).collect();
    let most = kept.partition_point(|kept| fits(&shortened(*kept)));
    shortened(most.saturating_sub(1)).into()
}

/// As one says it: without the way to the home folder. Windows has no sign for that folder.
pub fn shown(folder: &Path) -> String {
    let home = std::env::home_dir().unwrap_or_default();
    match folder.strip_prefix(&home) {
        Ok(rest) if cfg!(unix) && !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => folder.display().to_string(),
    }
}

/// Without enough room it loses the middle, and the whole of it is in a tip.
fn folder(path: &Path) -> Stateful<Div> {
    let whole = shown(path);
    let (way, name) = whole.split_at(whole.rfind(std::path::is_separator).unwrap_or(0));
    div()
        .id("folder")
        .min_w_0()
        .flex()
        .tooltip(widgets::tip(whole.clone()))
        .child(div().min_w_0().truncate().child(way.to_owned()))
        .child(
            div()
                .flex_none()
                .max_w_full()
                .truncate()
                .child(name.to_owned()),
        )
}

/// The one that goes on with what the window is about.
fn green_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    let green = |above, below| {
        linear_gradient(
            180.,
            linear_color_stop(gpui::rgb(above), 0.),
            linear_color_stop(gpui::rgb(below), 1.),
        )
    };
    widgets::frame(id, label)
        .rounded(px(7.))
        .bg(green(0x98d46b, 0x8cc860))
        .hover(move |style| style.bg(green(0xa6df7e, 0x98d66a)))
        .text_color(theme::on(theme::accent()))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
}

/// One of the smaller ones beside a text.
fn small_button(id: impl Into<SharedString>, label: &'static str) -> Stateful<Div> {
    widgets::button(id, label)
        .h(px(25.))
        .px(px(9.))
        .rounded(px(7.))
        .border_1()
        .border_color(gpui::white().opacity(0.05))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
}

pub(crate) fn check_invite(text: &str) -> Result<(), &'static str> {
    text.trim().parse::<moss_sharing::Invite>().map(|_| ())
}

impl StartWindow {
    fn new_page(&self, window: &Window, cx: &Context<Self>) -> Div {
        let below = div().flex_1().min_h_0().flex();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .line_height(relative(1.3))
            .child(self.stage(window, cx))
            .child(
                below
                    .child(self.recents(window, cx))
                    .child(self.new_project(window, cx)),
            )
    }
}

impl Render for StartWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.page {
            Page::New if self.is_first() => self.welcome(window, cx),
            Page::New => self.new_page(window, cx),
            Page::Join(_) => self.join_page(window, cx),
        };
        let keys = "TextField";
        #[cfg(not(target_os = "macos"))]
        let keys = if matches!(self.page, Page::New) && self.focus.is_focused(window) {
            "TextField StartSelection"
        } else {
            keys
        };
        let chooser = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::panel())
            .key_context(keys)
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key))
            .on_key_down(|event, _, cx| widgets::keep_key(&event.keystroke, cx))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(self.toolbar(cx))
            .child(page)
            .when(self.has_footer(cx), |it| it.child(self.footer(cx)));
        #[cfg(not(target_os = "macos"))]
        let chooser = crate::app_menu::above(chooser.on_action(cx.listener(
            |this, _: &crate::commands::OpenContextMenu, _, cx| {
                if this.menu.is_none() {
                    this.project_menu(cx);
                }
            },
        )));
        let window = div()
            .size_full()
            .font(widgets::font())
            .text_size(px(13.0))
            .text_color(theme::text())
            .child(chooser)
            .children(self.open_menu(cx));
        widgets::below_questions(window)
    }
}

/// --mute --show people --capture /path/to/people.png 0. Never opens a native
/// window. The fixtures don't need a document, audio device or plugin catalog.
#[cfg(feature = "capture")]
pub(crate) mod preview {
    use super::*;
    use crate::args::Args;
    use crate::musical_typing::MusicalTyping;
    use crate::presenters::together::{Me, Together};
    use crate::project_window::history_panel::{Detail, Fold, HistoryLine, HistoryPanel};
    use crate::project_window::people_panel::{
        CallData, PeopleData, PeoplePanel, PersonData, Transfer, TransferKind, VoiceData,
    };
    use crate::project_window::share_dialog::{
        ShareData, ShareDialog, ShareState, not_moved, share_button,
    };
    use gpui::{AnyView, App, HeadlessAppContext, size};
    use moss_project_session::ShareTarget;
    use std::{
        process::ExitCode,
        sync::Arc,
        time::{Duration, UNIX_EPOCH},
    };

    struct Preview {
        view: AnyView,
        /// Whether the button for sharing invites somebody, if it is there.
        invites: Option<bool>,
    }

    impl Render for Preview {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .size_full()
                .bg(theme::window())
                .text_color(theme::text())
                .text_size(px(13.0))
                .children(self.invites.map(|invites| {
                    let invite = invites.then(theme::accent);
                    div()
                        .flex()
                        .justify_end()
                        .p_2()
                        .child(share_button(true, invite, &[]))
                }))
                .child(self.view.clone())
        }
    }

    pub fn capture(name: &str, args: &Args) -> ExitCode {
        let Some((path, _)) = args.capture.as_ref().filter(|_| args.mute) else {
            eprintln!("Use --mute --show NAME --capture PATH 0.");
            return ExitCode::FAILURE;
        };
        let (width, height) = match name {
            "field" | "field-selection" => (352., 196.),
            "field-narrow" => (184., 196.),
            _ if name.starts_with("start") || name.starts_with("join") => {
                match name.ends_with("-narrow") {
                    true => (800., 470.),
                    false => (976., 640.),
                }
            }
            "people" | "history" | "history-hover" => (280., 540.),
            "people-empty" | "history-empty" | "people-narrow" | "history-narrow" => (202., 400.),
            "offline" | "refused" => (466., 480.),
            _ if name.starts_with("share") => (466., 480.),
            "roll" => (920., 340.),
            "roll-empty" | "roll-narrow" => (470., 300.),
            "typing" => (670., 248.),
            "typing-narrow" => (390., 300.),
            _ => {
                eprintln!(
                    "Choose start, join, share, share-new, offline, refused, people, history or typing."
                );
                return ExitCode::FAILURE;
            }
        };
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        let result = cx
            .open_window(size(px(width), px(height)), |window, cx| {
                let preview = build(name, window, cx);
                cx.new(|_| preview)
            })
            .and_then(|handle| {
                cx.run_until_parked();
                cx.update_window(handle.into(), |_, window, cx| {
                    if name == "history-hover" {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: gpui::point(px(55.), px(270.)),
                                pressed_button: None,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                    }
                    if name.trim_end_matches("-narrow") == "join-error" {
                        window.dispatch_keystroke(
                            gpui::Keystroke::parse("enter").expect("valid Return key"),
                            cx,
                        );
                    }
                    window.draw(cx).clear(cx);
                })?;
                Ok(cx.capture_screenshot(handle.into())?.save(path)?)
            });
        match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("Couldn't save the preview: {error}");
                ExitCode::FAILURE
            }
        }
    }

    fn build(name: &str, window: &mut Window, cx: &mut App) -> Preview {
        let people: Vec<_> = [
            ("Sam Lee", "Editing Bass"),
            ("Jamie Rivera", "Recording on Vocals"),
            (
                "Maximilian Reyes de la Cruz",
                "Arranging a very long passage",
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (name, status))| PersonData {
            id: [i as u8; 16],
            name: name.into(),
            colour: theme::track(i).wave,
            you: i == 0,
            place: None,
            online: i != 2,
            together: false,
            has_to_take_back: false,
            voice: None,
            status: status.into(),
        })
        .collect();
        let mut invites = None;
        let view: AnyView = match name {
            "field" | "field-selection" | "field-narrow" => {
                crate::widgets::text_field::preview(name, window, cx)
            }
            _ if name.starts_with("start") || name.starts_with("join") => {
                cx.new(|cx| samples::window(name, window, cx)).into()
            }
            "people" | "people-empty" | "people-narrow" => cx
                .new(|cx| {
                    let mut view = PeoplePanel::default();
                    if name != "people-empty" {
                        let mut people = people;
                        for (i, person) in people.iter_mut().enumerate().take(2) {
                            person.voice = Some(VoiceData {
                                microphone: true,
                                talking: i == 1,
                                volume_db: 0.,
                            });
                        }
                        view.set_data(
                            PeopleData {
                                is_stuck: false,
                                playback_differences: None,
                                people,
                                together: Some(Together::pretend(Me::Here, &["Jamie"], 1)),
                                call: Some(CallData {
                                    on: Some(true),
                                    problem: None,
                                }),
                                started_by: Some("Jamie Rivera".into()),
                                connection: "Connected · All changes sent".into(),
                                transfers: vec![
                                    Transfer {
                                        name: "Piano.wav".into(),
                                        kind: TransferKind::Sending,
                                        fraction: Some(0.43),
                                    },
                                    Transfer {
                                        name: "Lead".into(),
                                        kind: TransferKind::Rendering {
                                            current: 2,
                                            total: 3,
                                        },
                                        fraction: None,
                                    },
                                ],
                            },
                            cx,
                        );
                    }
                    view
                })
                .into(),
            "history" | "history-empty" | "history-narrow" | "history-hover" => cx
                .new(|cx| {
                    let mut view = HistoryPanel::default();
                    if name != "history-empty" {
                        let lines = (0..16)
                            .map(|i| HistoryLine {
                                id: [i as u8; 16],
                                person: people[i % 3].clone(),
                                label: [
                                    "Saved Project",
                                    "Recorded Vocals",
                                    "Changed tempo to 104 BPM",
                                    "Change Volume",
                                ][i % 4]
                                    .into(),
                                time: UNIX_EPOCH
                                    + Duration::from_secs(1797159600 - i as u64 * 18000),
                                undone: i == 1,
                                saved: i % 4 == 0,
                                conflict: i == 2,
                                can_undo: i % 4 != 0 && i % 3 == 0,
                                by_agent: false,
                                detail: (i % 4 == 3).then(|| Detail {
                                    of: "Bass".into(),
                                    value: "-6.0 → -3.5 dB".into(),
                                }),
                                fold: (i == 3).then_some(Fold::Whole {
                                    id: [3; 16],
                                    steps: 4,
                                }),
                            })
                            .collect();
                        view.set_data(lines, cx);
                    }
                    view
                })
                .into(),
            "roll" | "roll-empty" | "roll-narrow" => cx
                .new(|cx| {
                    use crate::piano_roll::{PianoRoll, RollContent, RollNote};
                    use moss_project_model::TICKS_PER_QUARTER as Q;
                    let mut roll = PianoRoll::new(cx);
                    if name != "roll-empty" {
                        roll.set_content(
                            Some(RollContent {
                                id: 1,
                                name: "Electric Piano · Last chorus with a long region name".into(),
                                color: theme::track(1).wave,
                                region: (5 * Q, 12 * Q),
                                offset: 4 * Q,
                                notes: (0..16)
                                    .map(|i| RollNote {
                                        hold: Default::default(),
                                        id: i as u128 + 1,
                                        start: i * Q / 2,
                                        length: Q / 2,
                                        key: [60, 64, 67, 71, 62, 65, 69, 72][i as usize % 8],
                                        velocity: 48 + i as u8 * 5,
                                    })
                                    .collect(),
                                controls: Default::default(),
                                before: Default::default(),
                                bars: Default::default(),
                                locked_by: (name == "roll-narrow")
                                    .then(|| "Maximilian Reyes de la Cruz".into()),
                            }),
                            cx,
                        );
                        roll.set_playhead(7.5 * Q as f64, true);
                    }
                    roll
                })
                .into(),
            "typing" | "typing-narrow" => cx.new(|cx| MusicalTyping::new(window, cx)).into(),
            _ => {
                let state = match name {
                    _ if name.ends_with("-new") => ShareState::NotShared,
                    "share-failed" => ShareState::Refused {
                        reason: "Could not reach studio.moss.test:8443. Check the server.".into(),
                    },
                    "offline" => ShareState::Offline {
                        reason: "The host disconnected.".into(),
                    },
                    "refused" | "share-refused" => ShareState::Refused {
                        reason: "The invite has expired.".into(),
                    },
                    _ => ShareState::Connected,
                };
                let remote = name.starts_with("share-server");
                let is_host = !remote
                    && state != ShareState::NotShared
                    && !matches!(name, "refused" | "share-guest" | "share-failed");
                let target = match name {
                    "share" | "share-new" | "offline" | "refused" => ShareTarget::NoServer,
                    "share-here" | "share-here-new" => ShareTarget::ThisMac,
                    "share-again-new" => ShareTarget::Again {
                        address: "studio.moss.test:8443".into(),
                    },
                    "share-again-here-new" => ShareTarget::AgainHere,
                    "share-unsaved-new" => ShareTarget::Unsaved,
                    _ => ShareTarget::Server {
                        address: "studio.moss.test:8443".into(),
                        has_list: true,
                    },
                };
                let is_new = state == ShareState::NotShared || name == "share-failed";
                let has_list = matches!(target, ShareTarget::Server { .. });
                let invite = (is_host || name == "share-guest").then(|| {
                    format!(
                        "moss://127.0.0.1:4050/{}/{}",
                        "a".repeat(32),
                        "0".repeat(64)
                    )
                });
                let invite = if name == "share-server" {
                    Some(format!(
                        "moss+tls://studio.moss.test:8443/{}/{}",
                        "a".repeat(32),
                        "0".repeat(64)
                    ))
                } else {
                    invite
                };
                invites = Some(state == ShareState::NotShared);
                cx.new(|cx| {
                    let mut dialog = ShareDialog::new(window, cx);
                    let people = if is_new { vec![] } else { people };
                    dialog.set_data(
                        ShareData {
                            state,
                            unsent: if name == "offline" { 4 } else { 0 },
                            uploads: Some(0),
                            upload_errors: vec![],
                            downloads_to_retry: false,
                            invite,
                            people,
                            is_host,
                            route: remote.then_some(moss_sharing::Route::Direct),
                            listed: (remote || (is_new && has_list)).then_some(true),
                            by_invitation: false,
                            listing_error: None,
                            target,
                            from_here: is_host || name == "share-moving-new",
                            moving: name == "share-on-its-way",
                            missing: Some(if name == "share-ask-files" { 2 } else { 0 }),
                            not_moved: (name == "share-not-moved").then(|| {
                                moss_ui_kit::words::say(&not_moved(
                                    "Could not reach studio.moss.test:8443. Check the server.",
                                ))
                            }),
                        },
                        cx,
                    );
                    if name.starts_with("share-ask") {
                        dialog.ask_to_move(cx);
                    }
                    dialog
                })
                .into()
            }
        };
        Preview { view, invites }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::Rig;
    use crate::project_window::layout::MENUS_HEIGHT;
    use gpui::{ClipboardItem, EntityInputHandler, TestAppContext, VisualTestContext, size};
    use std::path::Path;

    fn data() -> StartData {
        with_songs(&["Verse", "Chorus", "Bridge"])
    }

    /// “Chorus” is missing.
    fn with_songs(titles: &[&str]) -> StartData {
        let recents = titles.iter().map(|title| Recent {
            name: (*title).into(),
            path: Path::new("Music").join(title),
            id: None,
            missing: *title == "Chorus",
            can_trash: *title != "Chorus",
            shared: None,
            when: "Today".into(),
            shared_with: vec![],
        });
        StartData {
            recents: recents.collect(),
            copies: Vec::new(),
            templates: Vec::new(),
            can_trash_templates: true,
            reopen_last: false,
            default_folder: "Music".into(),
            suggested_name: "Untitled 3".into(),
            is_first: false,
        }
    }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let p = cx.debug_bounds(id).unwrap().center();
        cx.simulate_click(p, Default::default());
    }

    #[test]
    fn suggests_the_first_gap_without_creating_a_project() {
        let folder = std::env::temp_dir().join(format!("moss-start-{}", std::process::id()));
        // An earlier process with the same number may have left one behind.
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir(&folder).unwrap();
        for n in [1, 2, 4] {
            std::fs::create_dir(folder.join(format!("Untitled {n}.moss"))).unwrap();
        }
        let data = StartData::in_folder(vec![], folder.clone()).unwrap();
        assert_eq!(data.suggested_name, "Untitled 3");
        assert!(!folder.join("Untitled 3.moss").exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_missing_song_on_the_stage_is_not_read_for_its_picture(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            StartWindow::new(with_songs(&["Chorus"]), false, window, cx)
        });
        cx.read(|cx| {
            let start = view.read(cx);
            assert!(start.stage.is_some());
            assert!(start.unread().is_none());
        });
        cx.run_until_parked();
        assert!(cx.read(|cx| view.read(cx).pictures.is_empty()));
    }

    #[gpui::test]
    fn choose_forget_or_open_panel(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        let mut events = cx.events(&view);
        cx.simulate_resize(size(px(800.), px(470. + MENUS_HEIGHT)));
        cx.simulate_keystrokes("down down enter");
        assert!(events.try_recv().is_err());
        assert!(cx.debug_bounds("forget-1").is_none(), "it is on the stage");
        click(cx, "forget-stage");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::Forget { path }) if path == Path::new("Music/Chorus"))
        );
        cx.simulate_keystrokes("down enter");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::Open { path }) if path == Path::new("Music/Bridge"))
        );
        click(cx, "recent-0");
        click(cx, "open-stage");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::Open { path }) if path == Path::new("Music/Verse"))
        );
        click(cx, "open-panel");
        assert!(matches!(events.try_recv(), Ok(StartEvent::OpenPanel)));
        cx.simulate_keystrokes("escape");
        assert!(matches!(events.try_recv(), Ok(StartEvent::Close)));
        assert!(events.try_recv().is_err());
    }

    fn press(cx: &mut VisualTestContext, id: &'static str, button: MouseButton, clicks: usize) {
        let position = cx.debug_bounds(id).unwrap().center();
        cx.simulate_event(MouseDownEvent {
            position,
            button,
            click_count: clicks,
            ..Default::default()
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position,
            button,
            click_count: clicks,
            ..Default::default()
        });
    }

    fn template(name: &str) -> Template {
        Template {
            name: name.into(),
            path: Path::new("Templates").join(name),
        }
    }

    fn with_templates() -> StartData {
        StartData {
            templates: ["Band", "Rock"].map(template).into(),
            ..data()
        }
    }

    #[gpui::test]
    fn a_project_begins_from_the_chosen_template(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(with_templates(), true, window, cx));
        cx.simulate_resize(size(px(800.), px(470. + MENUS_HEIGHT)));
        let mut events = cx.events(&view);
        let mut begins = |name: &str, from: &str| {
            let event = events.try_recv();
            assert!(
                matches!(&event, Ok(StartEvent::FromTemplate { template, folder, name: new })
                    if template.name == from && new == name && folder == Path::new("Music")),
                "{name} from {from}"
            );
            assert!(events.try_recv().is_err());
        };
        cx.simulate_keystrokes("down enter");
        begins("Untitled 3", "Band");
        // The name can still be typed.
        cx.simulate_keystrokes("down");
        cx.simulate_input("Song");
        cx.simulate_keystrokes("enter");
        begins("Song", "Rock");
        press(cx, "template-0", MouseButton::Left, 2);
        begins("Song", "Band");
        press(cx, "template-1", MouseButton::Left, 1);
        click(cx, "choose-project");
        begins("Song", "Rock");
        press(cx, "template-0", MouseButton::Right, 1);
        click(cx, "template-new");
        begins("Song", "Band");

        let mut events = cx.events(&view);
        // The recent projects come next, and the first line is the empty project.
        cx.simulate_keystrokes("down down enter");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::Open { path }) if path == Path::new("Music/Verse"))
        );
        cx.simulate_keystrokes("up up up enter");
        assert!(matches!(events.try_recv(), Ok(StartEvent::New { name, .. }) if name == "Song"));
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn a_song_and_a_template_are_two_choices(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(with_templates(), true, window, cx));
        cx.simulate_resize(size(px(800.), px(600. + MENUS_HEIGHT)));
        let mut events = cx.events(&view);
        press(cx, "template-1", MouseButton::Left, 1);
        press(cx, "recent-2", MouseButton::Left, 1);
        click(cx, "choose-project");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::FromTemplate { template, .. })
                if template.name == "Rock")
        );
        // Return is for the list, and another template takes nothing from the stage.
        cx.simulate_keystrokes("enter");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::Open { path }) if path.ends_with("Bridge"))
        );
        click(cx, "template-empty");
        cx.simulate_keystrokes("enter");
        assert!(matches!(events.try_recv(), Ok(StartEvent::New { .. })));
        click(cx, "open-stage");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::Open { path }) if path.ends_with("Bridge"))
        );
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn a_forgotten_song_leaves_the_stage_to_the_next(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        let mut stage_with = |songs: &[&str]| {
            let new = with_songs(songs);
            cx.update(|window, cx| view.update(cx, |view, cx| view.set_data(new, window, cx)));
            let stage = cx.read(|cx| view.read(cx).stage.clone());
            stage.map(|it| it.display().to_string())
        };
        let music = |song: &str| Some(Path::new("Music").join(song).display().to_string());
        assert_eq!(stage_with(&["New", "Verse", "Bridge"]), music("Verse"));
        assert_eq!(stage_with(&["New", "Chorus", "Bridge"]), music("Bridge"));
        assert_eq!(stage_with(&["New", "Chorus"]), music("New"));
        // One that is missing is better than nothing. The stage says so.
        assert_eq!(stage_with(&["Chorus"]), music("Chorus"));
        assert_eq!(stage_with(&[]), None);
    }

    #[gpui::test]
    fn command_return_opens_the_song_and_creates_nothing(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(with_templates(), true, window, cx));
        cx.simulate_resize(size(px(800.), px(600. + MENUS_HEIGHT)));
        let mut events = cx.events(&view);
        let mut opens = |name: &str| {
            let event = events.try_recv();
            assert!(
                matches!(&event, Ok(StartEvent::Open { path }) if path.ends_with(name)),
                "{name}"
            );
            assert!(events.try_recv().is_err());
        };
        // The newest one, while the name has the keys.
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-enter"));
        opens("Verse");
        cx.simulate_input("Song");
        press(cx, "template-1", MouseButton::Left, 1);
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-enter"));
        opens("Verse");
        press(cx, "recent-2", MouseButton::Left, 1);
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-enter"));
        opens("Bridge");

        // A missing one stays closed.
        let mut events = cx.events(&view);
        cx.simulate_keystrokes(&crate::commands::pressed("up cmd-enter"));
        // A held key opens nothing, and the input method keeps the keys that are for it.
        cx.simulate_keystrokes("up up");
        let held = crate::commands::pressed_keystroke("cmd-enter");
        cx.simulate_event(KeyDownEvent {
            keystroke: held,
            is_held: true,
            prefer_character_input: false,
        });
        cx.update(|window, cx| {
            view.read(cx).name.clone().update(cx, |name, cx| {
                name.replace_and_mark_text_in_range(None, "ni", None, window, cx)
            });
        });
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-enter enter"));
        assert!(events.try_recv().is_err());
    }

    /// Songs that can be read, except “Chorus”.
    fn songs(rig: &Rig) -> StartData {
        let mut data = data();
        data.templates = with_templates().templates;
        let paths = data.recents.iter_mut().map(|it| &mut it.path);
        for path in paths.chain(data.templates.iter_mut().map(|it| &mut it.path)) {
            *path = rig.folder().join(&path);
            if !path.ends_with("Chorus") {
                std::fs::create_dir_all(&path).unwrap();
                let log = "changes.log";
                std::fs::copy(rig.song().join(log), path.join(log)).unwrap();
            }
        }
        data
    }

    #[gpui::test]
    fn each_song_is_read_once_and_the_one_on_the_stage_first(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sam");
        rig.close();
        let data = songs(&rig);
        let recents: Vec<_> = data.recents.iter().map(|it| it.path.clone()).collect();
        let templates: Vec<_> = data.templates.iter().map(|it| it.path.clone()).collect();
        let (view, cx) = cx.add_window_view(|window, cx| StartWindow::new(data, false, window, cx));
        cx.simulate_resize(size(px(800.), px(600. + MENUS_HEIGHT)));
        view.update(cx, |this, cx| {
            assert!(this.pictures.values().all(|it| it.is_ok()));
            assert_eq!(this.pictures.len(), 2 + templates.len());
            assert_eq!(this.unread(), None);
            this.stamps.clear();
            this.stage = Some(recents[2].clone());
            for path in [&recents[2], &recents[0]].into_iter().chain(&templates) {
                assert_eq!(this.unread(), Some(path.as_path()));
                this.stamps.insert(path.clone(), None);
                this.pictures
                    .insert(path.clone(), Err("Moss cannot read this.".into()));
            }
            assert_eq!(this.unread(), None);
            cx.notify();
        });
        // A row without a picture is as good as the others.
        click(cx, "recent-0");
        view.read_with(cx, |this, _| {
            assert_eq!(this.stage, Some(recents[0].clone()))
        });
    }

    #[gpui::test]
    fn a_song_that_is_read_slowly_holds_up_nothing(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut view = StartWindow::new(data(), false, window, cx);
            view.pictures.clear();
            view.reading = Some(cx.spawn(async |_, _| std::future::pending().await));
            view
        });
        cx.simulate_resize(size(px(800.), px(470. + MENUS_HEIGHT)));
        let events = Rc::new(std::cell::RefCell::new(Vec::new()));
        cx.update(|_, cx| {
            let events = events.clone();
            cx.subscribe(&view, move |_, event: &StartEvent, _| {
                events.borrow_mut().push(event.clone())
            })
            .detach();
        });
        click(cx, "choose-project");
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-enter"));
        view.read_with(cx, |this, _| assert!(this.pictures.is_empty()));
        assert!(matches!(
            &events.borrow()[..],
            [StartEvent::New { .. }, StartEvent::Open { .. }]
        ));
    }

    #[gpui::test]
    fn a_song_can_go_while_it_is_read_and_others_can_come(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sam");
        rig.close();
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), false, window, cx));
        // It goes before its picture is read, a little later each time, and at last after that.
        for steps in 0.. {
            let (mut before, mut after) = (songs(&rig), songs(&rig));
            before.recents.truncate(1);
            let gone = after.recents.remove(0).path;
            let last = after.recents[1].path.clone();
            view.update_in(cx, |this, window, cx| {
                *this = StartWindow::new(before, false, window, cx);
            });
            for _ in 0..steps {
                cx.executor().tick();
            }
            let is_read = cx.read(|cx| view.read(cx).pictures.contains_key(&gone));
            std::fs::remove_dir_all(&gone).unwrap();
            view.update_in(cx, |this, window, cx| this.set_data(after, window, cx));
            cx.run_until_parked();
            view.read_with(cx, |this, _| {
                assert_eq!(this.stage.as_ref(), Some(&last));
                assert!(!this.pictures.contains_key(&gone));
                assert!(this.pictures[&last].is_ok());
                assert_eq!(this.unread(), None);
            });
            if is_read {
                assert!(steps > 1, "nothing was on its way");
                break;
            }
        }
        click(cx, "recent-1");
    }

    #[gpui::test]
    fn the_right_button_opens_the_menu_of_a_template(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(with_templates(), true, window, cx));
        cx.simulate_resize(size(px(800.), px(470. + MENUS_HEIGHT)));
        let mut events = cx.events(&view);
        press(cx, "template-1", MouseButton::Right, 1);
        // Escape is for the menu, and not for the window.
        cx.simulate_keystrokes("escape");
        assert!(cx.debug_bounds("template-trash").is_none());
        assert!(events.try_recv().is_err());

        press(cx, "template-1", MouseButton::Right, 1);
        click(cx, "template-trash");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::TrashTemplate(it)) if it.name == "Rock")
        );

        press(cx, "template-1", MouseButton::Right, 1);
        click(cx, "template-rename");
        cx.simulate_keystrokes("escape");
        assert!(events.try_recv().is_err(), "the window stays open");
        press(cx, "template-1", MouseButton::Right, 1);
        cx.simulate_keystrokes("down down enter");
        cx.simulate_input("Metal");
        cx.simulate_keystrokes("enter");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::RenameTemplate { template, name })
                if template.name == "Rock" && name == "Metal")
        );
        // Then the name of the project has the keys again.
        cx.simulate_input("Song");
        cx.simulate_keystrokes("enter");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::FromTemplate { name, .. }) if name == "Song")
        );
    }

    /// For example on Linux what lies on another disk than the home folder.
    #[gpui::test]
    fn what_cannot_go_to_the_trash_does_not_offer_it(cx: &mut TestAppContext) {
        for can_trash in [true, false] {
            let mut data = with_templates();
            data.can_trash_templates = can_trash;
            data.recents[0].can_trash = can_trash;
            let (_, cx) = cx.add_window_view(|window, cx| StartWindow::new(data, true, window, cx));
            cx.simulate_resize(size(px(976.), px(640. + MENUS_HEIGHT)));
            for (place, [show, trash]) in [
                ("recent-0", ["project-show", "project-trash"]),
                ("template-1", ["template-show", "template-trash"]),
            ] {
                press(cx, place, MouseButton::Right, 1);
                assert!(cx.debug_bounds(show).is_some());
                assert_eq!(cx.debug_bounds(trash).is_some(), can_trash, "{trash}");
                cx.simulate_keystrokes("escape");
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    fn the_menu_key_opens_the_chosen_project_menu_but_does_nothing_in_the_name(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::commands::bind_keys);
        let (_, cx) = cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        cx.simulate_resize(size(px(976.), px(640. + MENUS_HEIGHT)));
        cx.simulate_keystrokes("menu");
        assert!(cx.debug_bounds("project-show").is_none());
        click(cx, "recent-2");
        let focus = cx.update(|window, cx| window.focused(cx));
        cx.simulate_keystrokes("shift-f10");
        assert!(cx.debug_bounds("project-show").is_some());
        assert!(cx.debug_bounds("project-trash").is_some());
        cx.simulate_keystrokes("down escape");
        assert!(cx.debug_bounds("project-show").is_none());
        assert_eq!(cx.update(|window, cx| window.focused(cx)), focus);
    }

    #[gpui::test]
    fn the_project_menu_hides_the_folder_tooltip(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        cx.simulate_resize(size(px(976.), px(640. + MENUS_HEIGHT)));
        let go_to = |cx: &mut VisualTestContext, name: &'static str| {
            let place = cx.debug_bounds(name).unwrap().center();
            cx.simulate_mouse_move(place, None, Default::default());
        };
        let rest = |cx: &mut VisualTestContext| {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
        };
        // It is on its way when the menu opens. A press takes away one that is there already.
        go_to(cx, "recent-folder-2");
        press(cx, "recent-folder-2", MouseButton::Right, 1);
        rest(cx);
        assert!(cx.debug_bounds("project-forget").is_some());
        assert!(cx.debug_bounds("Music").is_none());

        cx.simulate_keystrokes("escape");
        assert!(cx.debug_bounds("project-forget").is_none());
        go_to(cx, "recent-name-2");
        go_to(cx, "recent-folder-2");
        rest(cx);
        assert!(cx.debug_bounds("Music").is_some());
    }

    #[gpui::test]
    fn the_right_button_opens_the_menu_of_a_project(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        cx.simulate_resize(size(px(976.), px(640. + MENUS_HEIGHT)));
        let mut events = cx.events(&view);
        let stage = |cx: &VisualTestContext| cx.read(|cx| view.read(cx).stage.clone());
        press(cx, "recent-2", MouseButton::Right, 1);
        assert_eq!(stage(cx), Some("Music/Bridge".into()));
        // Escape is for the menu, and not for the window.
        cx.simulate_keystrokes("escape");
        assert!(cx.debug_bounds("project-trash").is_none());
        assert!(events.try_recv().is_err(), "nothing has opened");

        press(cx, "recent-2", MouseButton::Right, 1);
        let [show, forget, trash] =
            ["project-show", "project-forget", "project-trash"].map(|id| cx.debug_bounds(id));
        let gap = trash.unwrap().top() - forget.unwrap().bottom();
        assert!(gap > forget.unwrap().top() - show.unwrap().bottom() + px(4.));
        click(cx, "project-forget");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::Forget { path }) if path == Path::new("Music/Bridge"))
        );
        press(cx, "recent-2", MouseButton::Right, 1);
        cx.simulate_keystrokes("up enter");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::TrashProject { path, .. }) if path == Path::new("Music/Bridge"))
        );

        // Nothing but the list knows the missing one.
        press(cx, "recent-1", MouseButton::Right, 1);
        for id in ["project-show", "project-trash"] {
            assert!(cx.debug_bounds(id).is_none(), "{id}");
        }
        cx.simulate_keystrokes("down enter");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::Forget { path }) if path == Path::new("Music/Chorus"))
        );

        // The picture on the stage has it, too.
        click(cx, "recent-0");
        let position = cx.debug_bounds("stage").unwrap().center();
        crate::ui_tests::context_click(cx, position);
        assert!(cx.debug_bounds("project-trash").is_some());
        cx.simulate_keystrokes("up");
        view.update_in(cx, |this, window, cx| {
            this.set_data(with_songs(&["Bridge"]), window, cx);
        });
        assert!(
            cx.debug_bounds("project-trash").is_none(),
            "it is gone from the list"
        );
        press(cx, "recent-0", MouseButton::Right, 1);
        cx.simulate_keystrokes("enter");
        assert!(events.try_recv().is_err(), "the next menu has no line yet");
        // Off the list, but still there as a copy from a server.
        view.update_in(cx, |this, window, cx| {
            let copy = SharedCopy {
                server: "b.test:443".into(),
                project: [1; 16],
                person: PersonId::from_raw(1),
                left: false,
            };
            let mut data = with_songs(&[]);
            data.copies = vec![("Music/Bridge".into(), copy)];
            this.set_data(data, window, cx);
            assert!(this.menu.is_none());
        });
    }

    #[gpui::test]
    fn a_refused_name_of_a_template_is_typed_again(cx: &mut TestAppContext) {
        let rig = crate::presenters::support::Rig::without_project("Ann");
        let template = |name| Template::named(rig.profile.folder(), name).unwrap();
        let templates = ["Band", "Rock"].map(template);
        std::fs::create_dir_all(&templates[0].path).unwrap();
        let data = StartData {
            templates: templates.into(),
            ..data()
        };
        let (view, cx) = cx.add_window_view(|window, cx| StartWindow::new(data, true, window, cx));
        cx.simulate_resize(size(px(800.), px(470. + MENUS_HEIGHT)));
        let mut events = cx.events(&view);
        press(cx, "template-1", MouseButton::Right, 1);
        click(cx, "template-rename");
        for (name, problem) in [
            ("Band", "already a template named “Band”"),
            ("a/b", "without a slash"),
            (".hidden", "period"),
        ] {
            cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
            cx.simulate_input(name);
            cx.simulate_keystrokes("enter");
            let told = cx.read(|cx| view.read(cx).error().unwrap_or_default().to_owned());
            assert!(told.contains(problem), "{told}");
            cx.run_until_parked();
            let [list, tile] = ["templates", "template-1"].map(|id| cx.debug_bounds(id).unwrap());
            assert!(tile.bottom() <= list.bottom(), "{tile:?} in {list:?}");
            assert!(cx.debug_bounds("return-creates").is_none());
            assert!(events.try_recv().is_err());
        }
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
        cx.simulate_input("Metal");
        cx.simulate_keystrokes("enter");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::RenameTemplate { template, name })
                if template.name == "Rock" && name == "Metal")
        );
        assert!(events.try_recv().is_err(), "no project begins");
        assert!(cx.read(|cx| view.read(cx).error().is_none()));

        // Another one has come meanwhile. The one with the new name stays selected.
        let new = StartData {
            templates: ["Band", "Jazz", "Metal"].map(template).into(),
            ..with_templates()
        };
        cx.update(|window, cx| view.update(cx, |view, cx| view.set_data(new, window, cx)));
        cx.simulate_keystrokes("enter");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::FromTemplate { template, .. })
                if template.name == "Metal")
        );
    }

    #[gpui::test]
    fn the_message_about_a_name_goes_with_the_next_letter(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(with_templates(), true, window, cx));
        cx.simulate_resize(size(px(800.), px(470. + MENUS_HEIGHT)));
        press(cx, "template-1", MouseButton::Right, 1);
        click(cx, "template-rename");
        cx.simulate_input("a/b");
        cx.simulate_keystrokes("enter");
        assert!(cx.read(|cx| view.read(cx).error().is_some()));
        cx.simulate_input("c");
        assert!(cx.read(|cx| view.read(cx).error().is_none()));
    }

    #[gpui::test]
    fn a_third_of_a_row_shows_that_a_list_goes_on(cx: &mut TestAppContext) {
        let many = StartData {
            templates: (0..40).map(|i| template(&i.to_string())).collect(),
            ..with_songs(&["Verse"; 40])
        };
        let (_, cx) = cx.add_window_view(|window, cx| StartWindow::new(many, true, window, cx));
        for height in [470., 640., 1200.] {
            cx.simulate_resize(size(px(800.), px(height + MENUS_HEIGHT)));
            // The templates have two columns.
            for (list, first, below) in [
                ("recents", "recent-0", "recent-1"),
                ("templates", "template-empty", "template-1"),
            ] {
                let [list, first, below] =
                    [list, first, below].map(|id| cx.debug_bounds(id).unwrap());
                let distance = below.top() - first.top();
                let rows = (list.bottom() - first.top()) / distance;
                let part = rows.fract() * (distance / first.size.height);
                assert!((0.3..0.4).contains(&part), "{rows} at {height}");
                assert!(rows > height / 640., "{rows} at {height}");
            }
        }
    }

    fn picture(people: &[&str], bpm: &[f64], tracks: usize) -> Picture {
        use moss_project_model::{Bpm, Editor, KeySignature, Person, TICKS_PER_WHOLE, TrackKind};
        let mut song = Editor::in_memory(Person {
            id: PersonId::from_raw(1),
            name: "Sam".into(),
            colour: None,
        });
        for _ in 0..tracks {
            let track = song.add_track(TrackKind::Instrument, "Keys", None).unwrap();
            song.add_midi_clip(track, 0, 90 * TICKS_PER_WHOLE, "")
                .unwrap();
        }
        song.set_key(0, KeySignature::new(-5, true), false).unwrap();
        for (i, bpm) in bpm.iter().enumerate() {
            let bpm = Bpm::new(*bpm);
            let place = i as i64 * TICKS_PER_WHOLE;
            song.add_tempo_point(place, bpm).unwrap();
        }
        let people = people.iter().zip(2..).map(|(name, id)| {
            online_person(&moss_sharing::Person {
                id: [id; 16],
                name: (*name).into(),
                colour: 0,
                status: Vec::new(),
            })
        });
        Picture {
            people: people.collect(),
            ..Picture::of(song.project(), None)
        }
    }

    /// Everything there is to say about it is long.
    fn with_a_long_song(cx: &mut TestAppContext) -> (Entity<StartWindow>, &mut VisualTestContext) {
        const NAME: &str = "Rehearsal Recording from the Old Theatre, Second Evening";
        cx.add_window_view(|window, cx| {
            let mut data = with_songs(&[NAME]);
            data.recents[0].when = "Dec 24, 2026 · 10:30".into();
            let mut view = StartWindow::new(data, true, window, cx);
            let people = ["Anna", "Ben", "Maximilian Reyes de la Cruz"];
            let picture = Rc::new(picture(&people, &[92.5, 180.5], 12));
            let song = view.data.recents[0].path.clone();
            view.stamps.insert(song.clone(), None);
            view.pictures.insert(song, Ok(picture));
            view
        })
    }

    #[gpui::test]
    fn what_is_long_stays_on_the_stage(cx: &mut TestAppContext) {
        let (_, cx) = with_a_long_song(cx);
        for (width, height) in [(976., 640.), (800., 470.), (800., 640.), (1440., 900.)] {
            cx.simulate_resize(size(px(width), px(height + MENUS_HEIGHT)));
            let [stage, about, button, facts, name] =
                ["stage", "about", "open-stage", "facts", "stage-name"]
                    .map(|id| cx.debug_bounds(id).unwrap());
            assert!(
                facts.size.height < px(17.),
                "{facts:?} at {width} x {height}"
            );
            let margin = px(6.);
            assert!(
                about.top() >= stage.top() + margin,
                "{about:?} in {stage:?}"
            );
            assert!(
                button.bottom() + margin <= stage.bottom(),
                "{button:?} in {stage:?}"
            );
            assert!(name.right() <= about.right());
        }
        assert!(cx.debug_bounds("about").unwrap().size.width > px(400.));
    }

    #[gpui::test]
    fn the_name_of_a_song_has_most_of_a_narrow_row(cx: &mut TestAppContext) {
        let (_, cx) = with_a_long_song(cx);
        cx.simulate_resize(size(px(800.), px(470. + MENUS_HEIGHT)));
        let name = cx.debug_bounds("recent-name-0").unwrap();
        assert!(name.size.width >= px(150.), "{name:?}");
    }

    #[gpui::test]
    fn a_long_date_is_not_cut_off(cx: &mut TestAppContext) {
        let (view, cx) = with_a_long_song(cx);
        cx.simulate_resize(size(px(976.), px(640. + MENUS_HEIGHT)));
        let width = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.debug_bounds("recent-when-0").unwrap().size.width
        };
        let english = width(cx);
        view.update(cx, |view, cx| {
            view.data.recents[0].when = "2026年12月24日 · 10:30, and longer".into();
            cx.notify();
        });
        assert!(width(cx) > english, "{english:?}");
    }

    #[gpui::test]
    fn a_message_moves_nothing(cx: &mut TestAppContext) {
        let long = "Moss couldn’t save recent projects. Check permissions on the folder of the                     profile, or choose another one, and then open this project again. The disk                     says that it is full.";
        let (view, cx) = with_a_long_song(cx);
        for (width, height) in [(976., 640.), (800., 470.)] {
            cx.simulate_resize(size(px(width), px(height + MENUS_HEIGHT)));
            for is_about_new in [true, false] {
                let ids = [
                    "stage",
                    "open-stage",
                    "templates",
                    "text-field",
                    "project-folder",
                ];
                let places = |cx: &mut VisualTestContext| {
                    cx.run_until_parked();
                    ids.map(|id| cx.debug_bounds(id).unwrap())
                };
                let before = places(cx);
                view.update(cx, |view, cx| {
                    view.is_about_new = is_about_new;
                    view.set_error(long, cx);
                });
                assert_eq!(places(cx), before);
                let error = cx.debug_bounds("start-error").unwrap();
                let place = match is_about_new {
                    true => cx.debug_bounds("new-project-form").unwrap(),
                    false => cx.debug_bounds("stage").unwrap(),
                };
                assert!(place.contains(&error.origin), "{error:?} in {place:?}");
                assert!(
                    place.contains(&error.bottom_right()),
                    "{error:?} in {place:?}"
                );
                for id in ids.into_iter().chain(["choose-project"]) {
                    let other = cx.debug_bounds(id).unwrap();
                    let is_apart = id == "stage" || !other.intersects(&error);
                    assert!(is_apart, "{error:?} is on {id} {other:?}");
                }
                view.update(cx, |view, cx| view.begin(&StartEvent::Close, cx));
            }
        }
    }

    #[gpui::test]
    fn a_long_error_always_says_its_reason(cx: &mut TestAppContext) {
        let (_, cx) = with_a_long_song(cx);
        let reason = ": Permission denied (os error 13)";
        for folders in [0, 1, 5, 30] {
            let way = "/Another Folder".repeat(folders);
            let error = SharedString::from(format!("cannot use {way}/Song.moss{reason}"));
            for width in [BESIDE_CREATE, BELOW_LINK, ON_STAGE] {
                let shown = cx.update(|window, _| without_middle(&error, width, window));
                assert!(shown.starts_with("cannot use /"), "{shown}");
                assert!(shown.ends_with(reason), "{shown}");
                assert!(shown == error || shown.contains('…'), "{shown}");
                // Twice is not shorter.
                let again = cx.update(|window, _| without_middle(&shown, width, window));
                assert_eq!(again, shown);
            }
        }
    }

    #[gpui::test]
    fn a_message_knows_how_wide_its_place_is(cx: &mut TestAppContext) {
        let (view, cx) = with_a_long_song(cx);
        let long = "cannot use /Another Folder/Song.moss: Permission denied. ".repeat(9);
        for (width, height) in [(976., 640.), (800., 470.), (1440., 900.)] {
            cx.simulate_resize(size(px(width), px(height + MENUS_HEIGHT)));
            let is_as_wide = |place: f32, cx: &mut VisualTestContext| {
                view.update(cx, |view, cx| view.set_error(long.clone(), cx));
                cx.run_until_parked();
                let shown = cx.debug_bounds("start-error").unwrap();
                assert_eq!(shown.size.width, px(place), "at {width} x {height}");
            };
            view.update(cx, |view, cx| {
                let path = view.data.recents[0].path.clone();
                view.begin(&StartEvent::Open { path }, cx);
            });
            is_as_wide(ON_STAGE, cx);
            view.update(cx, |view, _| view.is_about_new = true);
            is_as_wide(BESIDE_CREATE, cx);
            view.update_in(cx, |view, window, cx| view.show_join(window, cx));
            is_as_wide(BELOW_LINK, cx);
            view.update_in(cx, |view, window, cx| view.show_new(window, cx));
        }
    }

    #[gpui::test]
    fn an_error_is_read_only_once(cx: &mut TestAppContext) {
        let (view, cx) = with_a_long_song(cx);
        view.update(cx, |view, cx| {
            let song = view.data.recents[0].path.clone();
            view.pictures
                .insert(song.clone(), Err("Update Moss.".into()));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("stage-problem").is_some());
        view.update(cx, |view, cx| {
            let path = view.data.recents[0].path.clone();
            view.begin(&StartEvent::Open { path }, cx);
            view.set_error("Update Moss.", cx);
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("stage-problem").is_none());
        assert!(cx.debug_bounds("start-error").is_some());
    }

    #[gpui::test]
    fn the_message_says_what_to_type(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        let mut events = cx.events(&view);
        let mut says = |text: &str, cx: &mut VisualTestContext| {
            cx.simulate_keystrokes(&crate::commands::pressed("cmd-a backspace"));
            cx.simulate_input(text);
            cx.simulate_keystrokes("enter");
            assert!(events.try_recv().is_err());
            cx.read(|cx| view.read(cx).error().unwrap_or_default().to_owned())
        };
        assert_eq!(says("", cx), "Enter a name.");
        assert_eq!(Some(&*says("a/b", cx)), file_name::problem("a/b"));
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-j"));
        for text in ["", "https://moss.test"] {
            assert_eq!(says(text, cx), "Paste an invitation or a server link.");
        }
        assert!(says("moss://a.test", cx).starts_with("This invitation is not complete."));
    }

    #[gpui::test]
    fn a_resized_window_still_shows_the_chosen_song(cx: &mut TestAppContext) {
        let songs: Vec<_> = (0..12).map(|i| format!("Song {i}")).collect();
        let songs: Vec<_> = songs.iter().map(|it| it.as_str()).collect();
        let (_, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(with_songs(&songs), true, window, cx));
        cx.simulate_resize(size(px(976.), px(1000. + MENUS_HEIGHT)));
        click(cx, "recent-10");
        cx.simulate_resize(size(px(976.), px(640. + MENUS_HEIGHT)));
        cx.run_until_parked();
        let [list, row] = ["recents", "recent-10"].map(|id| cx.debug_bounds(id).unwrap());
        assert!(
            row.top() >= list.top() && row.bottom() <= list.bottom(),
            "{row:?} in {list:?}"
        );
    }

    #[gpui::test]
    fn what_has_changed_is_read_again(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sam");
        let song = rig.song();
        rig.close();
        let mut data = with_songs(&["Song"]);
        data.recents[0].path = song.clone();
        let (view, cx) = cx.add_window_view(|window, cx| StartWindow::new(data, false, window, cx));
        let tracks = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.read(|cx| view.read(cx).pictures[&song].as_ref().unwrap().tracks)
        };
        assert_eq!(tracks(cx), 0);
        rig.open();
        rig.edit(|e| e.add_track(moss_project_model::TrackKind::Audio, "Voice", None))
            .unwrap();
        rig.close();
        assert_eq!(tracks(cx), 0);
        cx.deactivate_window();
        cx.update(|window, _| window.activate_window());
        assert_eq!(tracks(cx), 1);
    }

    #[gpui::test]
    fn return_stands_on_the_button_that_it_presses(cx: &mut TestAppContext) {
        let (_, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(with_templates(), true, window, cx));
        cx.simulate_resize(size(px(800.), px(470. + MENUS_HEIGHT)));
        let is_on_create = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.debug_bounds("return-creates").is_some()
        };
        assert!(is_on_create(cx));
        click(cx, "recent-0");
        assert!(!is_on_create(cx));
        click(cx, "template-1");
        assert!(is_on_create(cx));
    }

    #[gpui::test]
    fn all_of_it_is_in_reach_in_the_smallest_window(cx: &mut TestAppContext) {
        let songs: Vec<_> = (0..20).map(|i| format!("Song {i}")).collect();
        let songs: Vec<_> = songs.iter().map(|it| it.as_str()).collect();
        let data = StartData {
            templates: (0..8).map(|i| template(&i.to_string())).collect(),
            ..with_songs(&songs)
        };
        let (view, cx) = cx.add_window_view(|window, cx| StartWindow::new(data, true, window, cx));
        for (width, height, stage) in [(976., 640., 230.), (800., 470., 120.), (1600., 1200., 230.)]
        {
            cx.simulate_resize(size(px(width), px(height + MENUS_HEIGHT)));
            view.update(cx, |view, cx| view.set_error("Choose another name.", cx));
            cx.run_until_parked();
            assert_eq!(cx.debug_bounds("stage").unwrap().size.height, px(stage));
            let footer = cx.debug_bounds("start-footer").unwrap();
            assert_eq!(footer.bottom(), px(height + MENUS_HEIGHT));
            for id in [
                "open-panel",
                "join-invite",
                "open-stage",
                "recent-0",
                "template-empty",
                "template-0",
                "text-field",
                "project-folder",
                "start-error",
                "choose-project",
            ] {
                let place = cx.debug_bounds(id).unwrap();
                assert!(
                    place.bottom() <= footer.top() && place.right() <= px(width),
                    "{id} is at {place:?} with {width} x {height}"
                );
            }
        }
    }

    #[gpui::test]
    fn a_missing_song_on_the_stage_can_only_be_removed(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        let mut events = cx.events(&view);
        cx.simulate_keystrokes(&crate::commands::pressed("down down enter cmd-enter"));
        assert!(cx.debug_bounds("open-stage").is_none());
        assert!(events.try_recv().is_err());
        click(cx, "forget-stage");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::Forget { path }) if path.ends_with("Chorus"))
        );
    }

    /// Presses on `start`, or on the empty toolbar, and moves within the toolbar. GPUI has
    /// no windows to move in a test, and says so with a panic.
    #[cfg(target_os = "macos")]
    fn drag_into_the_toolbar(start: Option<&'static str>, cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        let bar = cx.debug_bounds("start-toolbar").unwrap();
        let empty = gpui::point(bar.left() + px(120.), bar.center().y);
        let start = start.map_or(empty, |start| cx.debug_bounds(start).unwrap().center());
        cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
        cx.simulate_mouse_move(empty, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(empty, MouseButton::Left, Default::default());
        cx.simulate_mouse_move(empty, None, Default::default());
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    #[should_panic(expected = "not implemented")]
    fn the_toolbar_moves_the_window(cx: &mut TestAppContext) {
        drag_into_the_toolbar(None, cx);
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn a_press_on_a_button_or_a_field_moves_no_window(cx: &mut TestAppContext) {
        drag_into_the_toolbar(Some("join-invite"), cx);
        drag_into_the_toolbar(Some("text-field"), cx);
    }

    #[gpui::test]
    fn a_click_chooses_a_missing_song_as_a_key_does(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        let mut events = cx.events(&view);
        press(cx, "recent-1", MouseButton::Left, 2);
        view.read_with(cx, |it, _| {
            assert!(it.stage.as_ref().is_some_and(|it| it.ends_with("Chorus")))
        });
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn a_double_click_on_join_does_not_go_back(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        let is_join =
            |cx: &mut VisualTestContext| cx.read(|cx| matches!(view.read(cx).page, Page::Join(_)));
        press(cx, "join-invite", MouseButton::Left, 1);
        cx.run_until_parked();
        press(cx, "new-project", MouseButton::Left, 2);
        assert!(is_join(cx));
        press(cx, "new-project", MouseButton::Left, 1);
        cx.run_until_parked();
        press(cx, "join-invite", MouseButton::Left, 2);
        assert!(!is_join(cx));
    }

    #[gpui::test]
    fn join_and_the_way_back_need_no_pointer(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        let mut events = cx.events(&view);
        let invite = format!(
            "moss://127.0.0.1:4050/{}/{}",
            "ab".repeat(16),
            "cd".repeat(32)
        );
        let there = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            ["choose-project", "continue-link", "back-to-invite"]
                .map(|id| cx.debug_bounds(id).is_some())
        };
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-j"));
        assert_eq!(there(cx), [false, true, false]);
        cx.write_to_clipboard(ClipboardItem::new_string(invite));
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-v enter"));
        assert_eq!(there(cx), [true, false, true]);
        cx.simulate_keystrokes("escape");
        assert_eq!(there(cx), [false, true, false]);
        cx.simulate_keystrokes("escape");
        assert_eq!(there(cx), [true, false, false]);
        assert!(events.try_recv().is_err(), "the window stays open");
        cx.simulate_keystrokes("escape");
        assert!(matches!(events.try_recv(), Ok(StartEvent::Close)));
    }

    #[gpui::test]
    fn the_keys_reach_every_song(cx: &mut TestAppContext) {
        let songs: Vec<_> = (0..40).map(|i| format!("Song {i}")).collect();
        let songs: Vec<_> = songs.iter().map(|it| it.as_str()).collect();
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(with_songs(&songs), true, window, cx));
        cx.simulate_resize(size(px(976.), px(640. + MENUS_HEIGHT)));
        let place = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            let place = cx.read(|cx| view.read(cx).place_on_stage().unwrap());
            let id: &'static str = format!("recent-{place}").leak();
            let list = cx.debug_bounds("recents").unwrap();
            let row = cx.debug_bounds(id).unwrap();
            assert!(row.top() >= list.top() && row.bottom() <= list.bottom());
            place
        };
        // In the field they are for its text.
        cx.simulate_keystrokes("end pagedown");
        assert_eq!(place(cx), 0);
        cx.simulate_keystrokes("tab pagedown");
        assert_eq!(place(cx), 6);
        cx.simulate_keystrokes("pagedown pageup end");
        assert_eq!(place(cx), 39);
        cx.simulate_keystrokes("pagedown");
        assert_eq!(place(cx), 39);
        cx.simulate_keystrokes("home");
        assert_eq!(place(cx), 0);
        cx.simulate_keystrokes("tab");
        cx.simulate_input("Duet");
        assert!(cx.read(|cx| view.read(cx).name.read(cx).text().ends_with("Duet")));
    }

    #[gpui::test]
    fn a_check_goes_on_until_the_link_changes(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        click(cx, "join-invite");
        view.update(cx, |view, cx| {
            view.work = Some(cx.spawn(async |_, _| std::future::pending().await));
        });
        let is_checking = |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).is_checking());
        cx.simulate_keystrokes("up down");
        assert!(is_checking(cx), "there is no session to go to");
        let new = StartData {
            suggested_name: "Untitled 4".into(),
            ..data()
        };
        cx.update(|window, cx| view.update(cx, |view, cx| view.set_data(new, window, cx)));
        cx.run_until_parked();
        assert!(is_checking(cx), "the name of a new project is not the link");
        cx.simulate_input("m");
        assert!(!is_checking(cx));
    }

    #[gpui::test]
    fn command_w_closes_and_command_arrows_do_not_browse(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        let mut events = cx.events(&view);
        cx.simulate_resize(size(px(425.), px(420. + MENUS_HEIGHT)));
        cx.simulate_keystrokes(&crate::commands::pressed("down cmd-down enter"));
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::Open { path }) if path == Path::new("Music/Verse"))
        );
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-w"));
        assert!(matches!(events.try_recv(), Ok(StartEvent::Close)));
        assert!(events.try_recv().is_err());
    }

    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    fn altgr_and_super_do_not_open_a_project(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        let mut events = cx.events(&view);
        cx.simulate_resize(size(px(425.), px(420. + MENUS_HEIGHT)));
        cx.simulate_keystrokes("down ctrl-alt-enter super-enter");
        assert!(events.try_recv().is_err());
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-enter"));
        assert!(matches!(events.try_recv(), Ok(StartEvent::Open { .. })));
    }

    #[gpui::test]
    fn default_name_and_no_escape_without_a_project(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), false, window, cx));
        let mut events = cx.events(&view);
        cx.simulate_keystrokes("escape enter");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::New { name, folder })
                if name == "Untitled 3" && folder == Path::new("Music"))
        );
        cx.simulate_input("test");
        cx.simulate_keystrokes("enter");
        assert!(matches!(events.try_recv(), Ok(StartEvent::New { name, .. }) if name == "test"));
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn paste_checks_the_invite_then_asks_for_a_safe_folder_name(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        let mut events = cx.events(&view);
        click(cx, "join-invite");
        let invite = format!(
            "moss://127.0.0.1:4050/{}/{}",
            "ab".repeat(16),
            "cd".repeat(32)
        );
        for bad in [
            "http://example.org".into(),
            "moss://127.0.0.1:4050/half".into(),
            invite.replace("127.0.0.1", "192.0.2.1"),
            invite.replace("4050", "0"),
        ] {
            cx.write_to_clipboard(ClipboardItem::new_string(bad));
            cx.simulate_keystrokes(&crate::commands::pressed("cmd-v enter"));
            assert!(cx.read(|cx| view.read(cx).error.is_some()));
            assert!(events.try_recv().is_err());
        }
        cx.write_to_clipboard(ClipboardItem::new_string(format!(" {invite}\n")));
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-v enter"));
        assert!(cx.debug_bounds("back-to-invite").is_some());
        assert!(events.try_recv().is_err());
        cx.simulate_input("../test");
        cx.simulate_keystrokes("enter");
        assert!(cx.read(|cx| view.read(cx).error.is_some()));
        assert!(events.try_recv().is_err());
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
        cx.simulate_input("duet");
        click(cx, "choose-project");
        assert!(
            events.try_recv().unwrap()
                == StartEvent::Join {
                    invite,
                    folder: "Music".into(),
                    name: "duet".into()
                }
        );
        assert!(events.try_recv().is_err());
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;
    use crate::presenters::projects::{self, Outcome, ProjectStore};
    use crate::presenters::support::Rig;
    use gpui::{ClipboardItem, MouseDownEvent, MouseUpEvent, TestAppContext, VisualTestContext};
    use std::time::Instant;

    pub(super) fn wait_for(
        view: &Entity<StartWindow>,
        cx: &mut VisualTestContext,
        ready: impl Fn(&StartWindow) -> bool,
    ) {
        let start = Instant::now();
        while !cx.read(|cx| ready(view.read(cx))) {
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "session list didn't update"
            );
            std::thread::sleep(Duration::from_millis(2));
            cx.executor().advance_clock(Duration::from_millis(40));
            cx.run_until_parked();
        }
    }

    fn double_click(cx: &mut VisualTestContext) {
        let position = cx.debug_bounds("session-0").unwrap().center();
        cx.simulate_event(MouseDownEvent {
            position,
            modifiers: Default::default(),
            button: MouseButton::Left,
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position,
            modifiers: Default::default(),
            button: MouseButton::Left,
            click_count: 2,
        });
    }

    #[gpui::test]
    async fn a_link_lists_joins_and_reopens_the_local_copy_while_another_server_is_silent(
        cx: &mut TestAppContext,
    ) {
        let mut owner = Rig::new("Jo");
        let server =
            moss_sharing::Server::start_with_key(owner.folder().join("server"), 0, Some([7; 32]))
                .unwrap();
        let link = ServerLink {
            address: server.address().into(),
            key: [7; 32],
        };
        owner.profile.add_server(link.clone().into()).unwrap();
        owner.share().unwrap();
        owner.until("listed", |s| {
            s.sharing().listed == Some(true)
                && s.sharing().unsent == 0
                && !moss_sharing::list_sessions(&link, &Default::default())
                    .unwrap()
                    .is_empty()
        });
        let rig = Rig::without_project("Sam");
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = silent.local_addr().unwrap();
        rig.profile
            .add_server(
                ServerLink {
                    address: address.into(),
                    key: [8; 32],
                }
                .into(),
            )
            .unwrap();
        let store = ProjectStore::new(
            rig.profile.folder().to_owned(),
            rig.folder().to_owned(),
            None,
        );
        std::fs::create_dir(rig.song()).unwrap();
        let data = store.start_data(None).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            StartWindow::new(data, false, window, cx).with_profile(rig.profile.clone(), window, cx)
        });
        let mut events = cx.events(&view);
        let tab = cx.debug_bounds("join-invite").unwrap().center();
        cx.simulate_click(tab, Default::default());
        for key in [[4; 32], link.key] {
            let value = ServerLink {
                address: link.address.clone(),
                key,
            };
            cx.write_to_clipboard(ClipboardItem::new_string(value.to_string()));
            cx.simulate_keystrokes(&crate::commands::pressed("cmd-a cmd-v enter"));
            cx.run_until_parked();
            if key != link.key {
                assert_eq!(rig.profile.servers().len(), 1);
                assert!(cx.read(|cx| {
                    view.read(cx)
                        .error()
                        .is_some_and(|e| !e.contains(&"04".repeat(32)))
                }));
            }
        }
        wait_for(&view, cx, |v| v.sessions().count() == 1);
        assert!(cx.read(|cx| view.read(cx).groups[0].request.is_some()));
        assert_eq!(rig.profile.server_address(), address.to_string());
        assert!(cx.read(|cx| view.read(cx).invite.read(cx).text().is_empty()));
        double_click(cx);
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| view.read(cx).field().read(cx).text().to_owned()),
            "Song 2"
        );
        cx.simulate_keystrokes("enter");
        let event = events.try_recv().unwrap();
        let result = cx
            .update(|_, cx| projects::start_event(&store, &event, None, rig.setup(), cx))
            .await
            .unwrap();
        let Outcome::Opened { session, .. } = result else {
            panic!("expected a join")
        };
        let copy = session.path().unwrap();
        assert_eq!(copy, rig.folder().join("Song 2.moss"));
        session.close().unwrap();
        let data = store.start_data(None).unwrap();
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.set_data(data, window, cx);
                v.show_join(window, cx);
            })
        });
        cx.simulate_keystrokes("down enter");
        let event = events.try_recv().unwrap();
        assert!(
            matches!(&event, StartEvent::OpenSession {path, left: false, ..} if path == &projects::real_path(&copy).unwrap())
        );
        assert!(cx.debug_bounds("rejoin-warning").is_none());
        let result = cx
            .update(|_, cx| projects::start_event(&store, &event, None, rig.setup(), cx))
            .await
            .unwrap();
        let Outcome::Opened { mut session, .. } = result else {
            panic!("expected to open the copy")
        };
        session.stop_sharing().unwrap();
        session.close().unwrap();
        let data = store.start_data(None).unwrap();
        cx.update(|window, cx| view.update(cx, |v, cx| v.set_data(data, window, cx)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("rejoin-warning").is_some());
        cx.simulate_keystrokes("up");
        assert!(cx.debug_bounds("rejoin-warning").is_none());
        cx.simulate_keystrokes("down enter");
        let event = events.try_recv().unwrap();
        assert!(
            matches!(&event, StartEvent::OpenSession {path, left: true, ..} if path == &projects::real_path(&copy).unwrap())
        );
        let result = cx
            .update(|_, cx| projects::start_event(&store, &event, None, rig.setup(), cx))
            .await
            .unwrap();
        let Outcome::Opened { session, .. } = result else {
            panic!("expected to rejoin")
        };
        assert_eq!(session.sharing().invite, owner.sharing().invite);
        drop(silent);
        wait_for(&view, cx, |v| v.groups[0].error.is_some());
        assert!(cx.debug_bounds("retry-sessions-0").is_some());
    }

    #[gpui::test]
    fn the_name_of_a_copy_keeps_the_keys(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            StartWindow::new(
                StartData::without_recents("Music".into()),
                false,
                window,
                cx,
            )
        });
        let mut events = cx.events(&view);
        let tab = cx.debug_bounds("join-invite").unwrap().center();
        cx.simulate_click(tab, Default::default());
        view.update(cx, |view, cx| {
            let mut group = Group::new(SavedServer::parse("a.test:443", &"ab".repeat(32)).unwrap());
            group.sessions.push(ListedSession {
                project: [1; 16],
                secret: [0; 32],
                name: "Low Tide".into(),
                people: Vec::new(),
                changed: 1,
            });
            view.groups = vec![group];
            cx.notify();
        });
        let invite = format!(
            "moss://127.0.0.1:4050/{}/{}",
            "ab".repeat(16),
            "cd".repeat(32)
        );
        cx.write_to_clipboard(ClipboardItem::new_string(invite.clone()));
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-v enter"));
        cx.simulate_input("Duet");
        cx.simulate_keystrokes("down enter");
        assert!(
            events.try_recv().unwrap()
                == StartEvent::Join {
                    invite,
                    folder: "Music".into(),
                    name: "Duet".into()
                }
        );
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn refresh_keeps_the_project_and_server_even_if_the_order_changes(cx: &mut TestAppContext) {
        let mut data = StartData::without_recents("Music".into());
        data.recents.push(Recent {
            name: "Local".into(),
            path: "Local.moss".into(),
            id: None,
            when: String::new(),
            missing: false,
            can_trash: true,
            shared_with: vec![],
            shared: Some(SharedCopy {
                server: "b.test:443".into(),
                project: [1; 16],
                person: PersonId::from_raw(1),
                left: false,
            }),
        });
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut view = StartWindow::new(data, false, window, cx);
            view.show_join(window, cx);
            view.groups = ["a.test:443", "b.test:443"]
                .map(|address| {
                    let mut group =
                        Group::new(SavedServer::parse(address, &"ab".repeat(32)).unwrap());
                    group.sessions = [1, 2]
                        .map(|id| ListedSession {
                            project: [id; 16],
                            secret: [0; 32],
                            name: "Same name".into(),
                            people: Vec::new(),
                            changed: 1,
                        })
                        .into();
                    group
                })
                .into();
            view
        });
        let mut events = cx.events(&view);
        cx.simulate_keystrokes("down down down");
        view.update(cx, |v, cx| {
            v.groups.reverse();
            v.groups[0].sessions.reverse();
            v.keep_session(cx);
            cx.notify();
        });
        cx.simulate_keystrokes("enter");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::OpenSession {path, left: false, ..}) if path == Path::new("Local.moss"))
        );
        view.update(cx, |v, cx| {
            v.groups[0].sessions.pop();
            v.keep_session(cx);
            assert!(v.chosen_session().is_none());
            cx.notify();
        });
        cx.simulate_keystrokes("enter");
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn the_servers_are_read_every_ten_seconds_only_while_active(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Sam");
        let (view, cx) = cx.add_window_view(|window, cx| {
            StartWindow::new(
                StartData::without_recents("Music".into()),
                false,
                window,
                cx,
            )
            .with_profile(rig.profile.clone(), window, cx)
        });
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert!(cx.update(|window, _| window.is_window_active()));
        let tab = cx.debug_bounds("join-invite").unwrap().center();
        cx.simulate_click(tab, Default::default());
        // Keyless addresses exercise the timer without starting a connection.
        rig.profile.set_server("first.test:443", "").unwrap();
        let advance = |cx: &mut VisualTestContext, secs| {
            cx.executor().advance_clock(Duration::from_secs(secs));
            cx.run_until_parked();
            cx.read(|cx| view.read(cx).groups.len())
        };
        assert_eq!(advance(cx, 9), 0);
        assert_eq!(advance(cx, 1), 1);
        cx.deactivate_window();
        rig.profile.set_server("second.test:443", "").unwrap();
        assert_eq!(advance(cx, 10), 1);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(advance(cx, 0), 2);
        let tab = cx.debug_bounds("new-project").unwrap().center();
        cx.simulate_click(tab, Default::default());
        rig.profile.set_server("third.test:443", "").unwrap();
        assert_eq!(advance(cx, 10), 3);
    }
}
