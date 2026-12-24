//! Project chooser. No project is opened or created here, only read. The owner shows
//! the system panel on OpenPanel and supplies fresh recents after Forget.

use gpui::{
    App, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle, SharedString, Stateful, Window, div,
    prelude::*, px,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::presenters::projects::ProjectStore;
use crate::project_window::people_panel::PersonData;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::widgets::{Editor, Floating, MenuKeys, MenuLine, Menus};
use crate::{widgets, widgets::theme};
use moss_project_session::{Profile, SavedServer, SharedCopy, Template};
use moss_sharing::{Invite, ListedSession, ServerLink};
use picture::Picture;
use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

mod picture;

pub struct Recent {
    pub path: PathBuf,
    pub name: String,
    pub when: String,
    pub shared_with: Vec<String>,
    pub missing: bool,
    pub shared: Option<SharedCopy>,
}

pub struct StartData {
    pub recents: Vec<Recent>,
    pub templates: Vec<Template>,
    pub reopen_last: bool,
    pub default_folder: PathBuf,
    pub suggested_name: String,
}

impl StartData {
    /// The newest project that is still there, without those before `place`.
    fn first_from(&self, place: usize) -> Option<PathBuf> {
        let mut recents = self.recents.iter().skip(place);
        recents.find(|it| !it.missing).map(|it| it.path.clone())
    }

    /// When even the list of recent projects cannot be read.
    pub fn without_recents(default_folder: PathBuf) -> Self {
        Self {
            recents: Vec::new(),
            templates: Vec::new(),
            reopen_last: false,
            default_folder,
            suggested_name: "Untitled".into(),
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
            templates: Vec::new(),
            reopen_last: false,
            default_folder,
            suggested_name,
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

    fn key(&self, song: &ListedSession) -> SessionKey {
        (
            self.server.address().to_string().to_ascii_lowercase(),
            song.project,
        )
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
        name: Entity<TextField>,
    },
}

pub struct StartWindow {
    profile: Option<Rc<Profile>>,
    groups: Vec<Group>,
    refresh: Option<gpui::Task<()>>,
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
    /// Fills `pictures`.
    reading: Option<gpui::Task<()>>,
    scroll: ScrollHandle,
    template_scroll: ScrollHandle,
    /// The menu of a template, and where the pointer was.
    menu: Option<(Template, Point<Pixels>)>,
    menu_keys: MenuKeys,
    renaming: Option<(Template, Editor)>,
    /// The last one that got another name, before and after that.
    renamed: Option<[Template; 2]>,
    name: Entity<TextField>,
    invite: Entity<TextField>,
    error: Option<SharedString>,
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
        let name = cx.new(|cx| TextField::with_value(data.suggested_name.clone(), cx));
        let invite = cx.new(|cx| {
            let mut field = TextField::new("Paste an invitation or server link", cx);
            field.set_sensitive(true);
            field
        });
        for field in [&name, &invite] {
            Self::listen(field, window, cx);
        }
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                return;
            }
            if matches!(this.page, Page::Join(_)) {
                this.refresh_sessions(cx);
            }
            crate::application::look_for_templates(cx);
        })
        .detach();
        name.focus_handle(cx).focus(window, cx);
        let mut this = Self {
            profile: None,
            groups: Vec::new(),
            refresh: None,
            stage: data.first_from(0),
            data,
            project_open,
            focus: cx.focus_handle(),
            page: Page::New,
            template: None,
            work: None,
            pictures: HashMap::new(),
            reading: None,
            scroll: ScrollHandle::new(),
            template_scroll: ScrollHandle::new(),
            menu: None,
            menu_keys: MenuKeys::default(),
            renaming: None,
            renamed: None,
            name,
            invite,
            error: None,
            note: None,
        };
        this.read_pictures(cx);
        this
    }

    fn listen(field: &Entity<TextField>, window: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(field, window, |this, _, event, window, cx| match event {
            TextFieldEvent::Confirmed => this.confirm(window, cx),
            TextFieldEvent::Cancelled if this.project_open => cx.emit(StartEvent::Close),
            TextFieldEvent::Changed => {
                this.work = None;
                this.error = None;
                cx.notify();
            }
            _ => {}
        })
        .detach();
    }

    pub fn with_profile(mut self, profile: Rc<Profile>) -> Self {
        self.profile = Some(profile);
        self
    }

    pub fn folder(&self) -> &std::path::Path {
        &self.data.default_folder
    }

    /// Why the last wish could not be fulfilled, and what to do.
    #[cfg(test)]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    #[cfg(test)]
    pub fn data(&self) -> &StartData {
        &self.data
    }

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
        let mut names = vec![&self.name];
        if let Page::Join(Step::Copy { name, .. }) = &self.page {
            names.push(name);
        }
        for name in names {
            if name.read(cx).text() == self.data.suggested_name {
                let suggested = data.suggested_name.clone();
                name.update(cx, |field, cx| field.set_value(suggested, true, cx));
            }
        }
        self.template = self.kept(&data.templates);
        let place = self.place_on_stage();
        self.data = data;
        if self.place_on_stage().is_none() {
            // The next one has moved up to the place of the one that is gone.
            let next = self.data.first_from(place.unwrap_or(0));
            self.stage = next.or_else(|| self.data.first_from(0));
        }
        self.read_pictures(cx);
        self.give_keys(self.is_in_list(window), window, cx);
    }

    /// When they have changed meanwhile. All else stays as it is.
    pub fn set_templates(&mut self, templates: Vec<Template>, cx: &mut Context<Self>) {
        self.template = self.kept(&templates);
        self.data.templates = templates;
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

    /// One after the other, so that there is never more than one song in memory.
    fn read_pictures(&mut self, cx: &mut Context<Self>) {
        if self.reading.as_ref().is_some_and(|it| !it.is_ready()) {
            return;
        }
        self.reading = Some(cx.spawn(async move |this, cx| {
            while let Ok(Some(path)) =
                this.read_with(cx, |this, _| this.unread().map(Path::to_owned))
            {
                let song = path.clone();
                let picture = cx.background_spawn(async move { Picture::read(&song) });
                let picture = picture.await.map(Rc::new);
                let _ = this.update(cx, |this, cx| {
                    this.pictures.insert(path, picture);
                    cx.notify();
                });
            }
        }));
    }

    /// The song on the stage first, then the list, then the templates.
    fn unread(&self) -> Option<&Path> {
        let recents = self.data.recents.iter().filter(|it| !it.missing);
        let recents = recents.map(|it| &it.path);
        let templates = self.data.templates.iter().map(|it| &it.path);
        let mut all = self.stage.iter().chain(recents).chain(templates);
        let next = all.find(|path| !self.pictures.contains_key(*path));
        next.map(PathBuf::as_path)
    }

    fn place_on_stage(&self) -> Option<usize> {
        let stage = self.stage.as_ref()?;
        self.data.recents.iter().position(|it| it.path == *stage)
    }

    fn show_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh = None;
        self.scroll = ScrollHandle::new();
        self.turn_to(Page::New, window, cx);
    }

    /// Asks for an invitation or a server link, and lists the sessions of the servers.
    pub fn show_join(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.profile.is_some() {
            self.refresh_sessions(cx);
            self.refresh = Some(cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_secs(10))
                        .await;
                    if this
                        .update_in(cx, |this, window, cx| {
                            if window.is_window_active() {
                                this.refresh_sessions(cx);
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        if matches!(self.page, Page::New) {
            self.scroll = ScrollHandle::new();
        }
        self.turn_to(Page::Join(Step::Link), window, cx);
    }

    fn turn_to(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let in_list = matches!(page, Page::Join(Step::Session(_)));
        self.page = page;
        self.work = None;
        self.give_keys(in_list, window, cx);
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
        if to_list {
            match &self.page {
                Page::Join(Step::Session(key)) => self.scroll_to_session(key),
                _ => {
                    if let Some(i) = self.place_on_stage() {
                        self.scroll.scroll_to_item(i);
                    }
                }
            }
            self.focus.focus(window, cx);
        } else {
            self.field().focus_handle(cx).focus(window, cx);
            self.template_scroll.scroll_to_item(self.template_place());
        }
        cx.notify();
    }

    /// What Return does now.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.page {
            Page::New if self.is_in_list(window) => self.open_stage(cx),
            Page::New => self.create(cx),
            Page::Join(Step::Link) => self.follow_link(window, cx),
            Page::Join(Step::Session(key)) => self.open_session(&key.clone(), window, cx),
            Page::Join(Step::Copy { invite, name }) => {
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
        if matches!(name.as_str(), "" | "." | "..")
            || name.contains(['/', ':'])
            || name.chars().any(char::is_control)
        {
            self.error = Some("Enter a folder name without a slash or colon.".into());
            cx.notify();
            return None;
        }
        Some(name)
    }

    fn follow_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_checking() {
            return;
        }
        self.turn_to(Page::Join(Step::Link), window, cx);
        let text = self.invite.read(cx).text().trim().to_owned();
        let why = match text.parse() {
            Ok(invite) => {
                let name = self.data.suggested_name.clone();
                return self.name_copy(invite, name, window, cx);
            }
            Err(why) => why,
        };
        // The next paste replaces it.
        let all = &crate::widgets::text_field::SelectAll;
        self.invite
            .focus_handle(cx)
            .dispatch_action(all, window, cx);
        match text.starts_with("moss+server://") {
            true => self.add_link(text.parse(), cx),
            false => self.set_error(why, cx),
        }
    }

    fn name_copy(
        &mut self,
        invite: Invite,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = cx.new(|cx| TextField::with_value(name, cx));
        Self::listen(&name, window, cx);
        self.turn_to(Page::Join(Step::Copy { invite, name }), window, cx);
    }

    fn is_checking(&self) -> bool {
        self.work.is_some() && matches!(self.page, Page::Join(Step::Link))
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_key(event, window, cx) {
            return cx.stop_propagation();
        }
        if self.renaming.is_some() {
            return;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if modifiers == gpui::Modifiers::command() {
            match key {
                "w" => cx.emit(StartEvent::Close),
                // In the field it would create a project.
                "enter" if matches!(self.page, Page::New) => {
                    if self.name.read(cx).is_composing() {
                        return;
                    }
                    if !event.is_held {
                        self.open_stage(cx);
                    }
                }
                _ => return,
            }
            return cx.stop_propagation();
        }
        // Only up and down leave the field, and not that of a copy. Editing and confirmation
        // belong to it, including the input method's candidate list.
        let leaves = modifiers == Default::default()
            && matches!(key, "down" | "up")
            && !matches!(self.page, Page::Join(Step::Copy { .. }));
        if modifiers.platform || (self.field().focus_handle(cx).is_focused(window) && !leaves) {
            return;
        }
        match key {
            "escape" if self.project_open && !event.is_held => cx.emit(StartEvent::Close),
            "enter" if !event.is_held => self.confirm(window, cx),
            "escape" | "enter" => {}
            "down" | "up" => match &self.page {
                Page::New => self.browse(key == "down", window, cx),
                Page::Join(_) => self.browse_sessions(key == "down", window, cx),
            },
            _ => return,
        }
        cx.stop_propagation();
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

    fn recent(&self, i: usize, recent: &Recent, cx: &Context<Self>) -> impl IntoElement + use<> {
        let selected = self.stage.as_ref() == Some(&recent.path);
        let (path, chosen) = (recent.path.clone(), recent.path.clone());
        let folder = path.parent().map(shown).unwrap_or_default();
        let shared = if recent.shared_with.is_empty() {
            String::new()
        } else {
            format!("Shared with {}", recent.shared_with.join(", "))
        };
        let row = div()
            .id((gpui::SharedString::from(path.display().to_string()), i))
            .debug_selector(move || format!("recent-{i}"))
            .relative();
        widgets::findable(row, "recent", recent.name.clone())
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .h(px(54.))
            .rounded_md()
            .when(selected, |row| row.bg(theme::accent_soft()))
            .when(recent.missing, |row| row.text_color(theme::text_dim()))
            .child(self.picture(recent))
            .when(!recent.missing, |row| {
                row.cursor_pointer()
                    .when(!selected, |row| row.hover(|s| s.bg(theme::control())))
                    .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                        this.stage = Some(chosen.clone());
                        this.give_keys(true, window, cx);
                        if click.click_count() == 2 {
                            this.open_stage(cx);
                        }
                    }))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(recent.name.clone()))
                    .child(dim(folder)),
            )
            .child(
                div()
                    .min_w_0()
                    .max_w(px(170.))
                    .flex()
                    .flex_col()
                    .items_end()
                    .when(!recent.missing, |col| col.child(dim(recent.when.clone())))
                    .when(!shared.is_empty() && !recent.missing, |col| {
                        col.child(dim(shared).max_w_full())
                    }),
            )
            .when(recent.missing, |row| {
                row.child(
                    widgets::button(format!("forget-{i}"), "Remove from List")
                        .text_xs()
                        .text_color(theme::text())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(StartEvent::Forget { path: path.clone() })
                        })),
                )
            })
    }

    fn picture(&self, recent: &Recent) -> Div {
        let picture = self.pictures.get(&recent.path);
        let picture = picture.and_then(|it| it.as_ref().ok());
        let place = div()
            .flex_none()
            .w(px(68.))
            .h(px(31.))
            .mr_1()
            .rounded(px(picture::CORNER))
            .bg(theme::lcd())
            .overflow_hidden();
        if recent.missing {
            let sign = icon(Icon::MissingFile, 18., theme::text_dim());
            return place.flex().items_center().justify_center().child(sign);
        }
        place.children(picture.map(Picture::small))
    }

    fn form(&self, cx: &Context<Self>) -> Div {
        let (title, asking) = match self.page {
            Page::New => ("Name", false),
            Page::Join(Step::Copy { .. }) => ("Folder Name", false),
            Page::Join(_) => ("Link", true),
        };
        let hint = if self.is_checking() {
            "Checking the server…".into()
        } else if asking {
            "Use an invitation from Share Project or a link from the server owner.".into()
        } else {
            format!("Location  {}", shown(&self.data.default_folder))
        };
        let leave_session = cx.listener(|this, _: &MouseDownEvent, _, cx| {
            if this.chosen_session().is_some() {
                this.page = Page::Join(Step::Link);
                this.work = None;
                cx.notify();
            }
        });
        let field = div()
            .min_w_0()
            .flex_1()
            .on_mouse_down(MouseButton::Left, leave_session)
            .child(self.field().clone());
        let follow = widgets::button("continue-link", "Continue")
            .on_click(cx.listener(|this, _, window, cx| this.follow_link(window, cx)));
        let choose = widgets::button("project-folder", "Choose…")
            .text_xs()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(StartEvent::ChooseFolder)));
        let row = || div().flex().gap_2().items_center();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                row()
                    .child(div().flex_none().child(title))
                    .child(field)
                    .when(asking, |row| row.child(follow)),
            )
            .child(
                row()
                    .child(dim(hint).min_w_0().flex_1())
                    .when(!asking, |row| row.child(choose)),
            )
            .children(self.error.clone().map(|error| {
                let error = widgets::text("start-error", error);
                error.text_xs().text_color(theme::alarm())
            }))
            .children(self.note.clone().map(|note| {
                let note = widgets::text("start-note", note);
                note.text_xs().text_color(theme::text_dim())
            }))
    }
}

const TEMPLATE_HEIGHT: f32 = 26.;

/// How high the list is at most: about a fifth of the window. Half a row at its end shows that
/// it goes on.
fn templates_height(window: &Window) -> Pixels {
    let rows = window.viewport_size().height / px(5. * TEMPLATE_HEIGHT);
    px((rows.floor() + 0.5) * TEMPLATE_HEIGHT)
}

impl StartWindow {
    /// Nothing without a template.
    fn template_list(&self, window: &Window, cx: &Context<Self>) -> Option<Div> {
        let templates = &self.data.templates;
        if templates.is_empty() {
            return None;
        }
        let rows = std::iter::once(None).chain(templates.iter().map(Some));
        let list = div()
            .id("templates")
            .debug_selector(|| "templates".into())
            .track_scroll(&self.template_scroll)
            .max_h(templates_height(window))
            .overflow_y_scroll()
            .children(rows.map(|template| self.template_row(template, cx)));
        let section = div()
            .flex_none()
            .pt_2()
            .border_t_1()
            .border_color(theme::border())
            .child(div().pb_1().text_xs().child("Templates"))
            .child(list);
        Some(section)
    }

    /// `None` is the empty project.
    fn template_row(
        &self,
        template: Option<&Template>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let selected = self.template.as_ref() == template;
        let place = self
            .data
            .templates
            .iter()
            .position(|it| Some(it) == template);
        let selector = place.map_or("template-empty".into(), |i| format!("template-{i}"));
        let (id, name) = match template {
            Some(template) => ("template", template.name.clone()),
            None => ("template-empty", "Empty".into()),
        };
        let row = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(|| selector)
            .relative();
        let row = widgets::findable(row, id, name.clone())
            .flex()
            .items_center()
            .px_2()
            .h(px(TEMPLATE_HEIGHT))
            .rounded_md();
        if let Some((renamed, editor)) = &self.renaming
            && template == Some(renamed)
        {
            return row.child(div().flex_1().child(editor.field.clone()));
        }
        let clicked = template.cloned();
        let open_menu = |row: Stateful<Div>, template: Template| {
            row.on_any_mouse_down(
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if widgets::wants_menu(event) {
                        // The focus stays where the next lines put it.
                        window.prevent_default();
                        this.template = Some(template.clone());
                        this.give_keys(false, window, cx);
                        this.menu = Some((template.clone(), event.position));
                    }
                }),
            )
        };
        row.cursor_pointer()
            .when(selected, |row| row.bg(theme::accent_soft()))
            .when(!selected, |row| row.hover(|s| s.bg(theme::control())))
            .when_some(template.cloned(), open_menu)
            .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                this.template = clicked.clone();
                this.give_keys(false, window, cx);
                if click.click_count() == 2 {
                    this.create(cx);
                }
            }))
            .child(div().truncate().child(name))
    }

    fn template_menu(&self, cx: &Context<Self>) -> Option<Div> {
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
                    this.set_error(problem.to_string(), cx);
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

const SHOW: &str = match cfg!(target_os = "macos") {
    true => "Show in Finder",
    false => "Show in Files",
};

/// What the right button opens on a template.
impl Menus for StartWindow {
    fn menu_lines(&self, _: &App) -> Vec<MenuLine<Self>> {
        let Some((template, _)) = self.menu.clone() else {
            return Vec::new();
        };
        let (renamed, shown) = (template.clone(), template.path.clone());
        vec![
            MenuLine::new(
                "template-new",
                "New Project from Template",
                false,
                |this: &mut Self, _, cx| {
                    this.menu = None;
                    this.create(cx);
                },
            ),
            MenuLine::new(
                "template-rename",
                "Rename…",
                false,
                move |this: &mut Self, window, cx| {
                    this.menu = None;
                    this.rename(renamed.clone(), window, cx);
                },
            ),
            MenuLine::new(
                "template-show",
                SHOW,
                false,
                move |this: &mut Self, _, cx| {
                    this.menu = None;
                    cx.reveal_path(&shown);
                },
            ),
            MenuLine::new(
                "template-trash",
                "Move to Trash…",
                false,
                move |this: &mut Self, _, cx| {
                    this.menu = None;
                    cx.emit(StartEvent::TrashTemplate(template.clone()));
                },
            ),
        ]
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
    fn add_link(&mut self, link: Result<ServerLink, &'static str>, cx: &mut Context<Self>) {
        let link = match link {
            Ok(link) => link,
            Err(reason) => return self.set_error(reason, cx),
        };
        let Some(profile) = self.profile.clone() else {
            return self.set_error("Open a Moss profile to add a server.", cx);
        };
        let server = SavedServer::from(link);
        let tls = profile.tls_options();
        self.error = None;
        self.work = Some(cx.spawn(async move |this, cx| {
            let checked = cx
                .background_spawn(async move {
                    server
                        .check(&tls)
                        .map(|()| server)
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.work = None;
                match checked
                    .and_then(|server| profile.add_server(server).map_err(|e| e.to_string()))
                {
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
            self.fetch(i, cx);
        }
        self.keep_session();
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
                let result = moss_sharing::list_sessions(&link, &tls).map_err(|e| e.to_string());
                let _ = send.send(result);
            });
        if let Err(error) = worker {
            group.error = Some(format!("Couldn’t check this server. {error}"));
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
                        break Err("Couldn’t check this server.".into());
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
                    this.keep_session();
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

    /// Nothing is chosen any more if it is gone from the list.
    fn keep_session(&mut self) {
        let Page::Join(Step::Session(key)) = &self.page else {
            return;
        };
        if self.sessions().any(|(group, song)| group.key(song) == *key) {
            self.scroll_to_session(key);
        } else {
            self.page = Page::Join(Step::Link);
            self.work = None;
        }
    }

    fn chosen_session(&self) -> Option<&SessionKey> {
        match &self.page {
            Page::Join(Step::Session(key)) => Some(key),
            _ => None,
        }
    }

    fn scroll_to_session(&self, key: &SessionKey) {
        let mut index = 0;
        for group in &self.groups {
            index += usize::from(self.groups.len() > 1);
            if let Some(i) = group.sessions.iter().position(|s| group.key(s) == *key) {
                return self.scroll.scroll_to_item(index + i);
            }
            index += group.sessions.len().max(1);
        }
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
        self.turn_to(Page::Join(step), window, cx);
    }

    fn local_copy(&self, key: &SessionKey) -> Option<(&Path, bool)> {
        self.data.recents.iter().find_map(|recent| {
            let copy = recent.shared.as_ref()?;
            (!recent.missing && copy.server == key.0 && copy.project == key.1)
                .then_some((recent.path.as_path(), copy.left))
        })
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
            return cx.emit(StartEvent::OpenSession {
                path: path.to_owned(),
                invite,
                left,
            });
        }
        let title = song.name.clone();
        let folder = self.data.default_folder.clone();
        self.work = Some(cx.spawn_in(window, async move |this, cx| {
            let name = cx
                .background_spawn(async move { ProjectStore::copy_name(&folder, &title) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.work = None;
                match name {
                    Ok(name) => this.name_copy(invite, name, window, cx),
                    Err(reason) => this.set_error(reason, cx),
                }
            });
        }));
    }

    fn session_list(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let mut list = div()
            .id("sessions")
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        if self.groups.is_empty() {
            return list.child(dim("Paste a server link to see its sessions.".into()));
        }
        let mut row = 0;
        for (i, group) in self.groups.iter().enumerate() {
            if self.groups.len() > 1 {
                list = list.child(dim(group.server.address().to_string()).mt_2().mb_1());
            }
            if let Some(reason) = &group.error {
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .py_2()
                        .child(
                            div()
                                .flex_1()
                                .text_xs()
                                .text_color(theme::cycle())
                                .child(reason.clone()),
                        )
                        .child(
                            widgets::button(format!("retry-sessions-{i}"), "Try Again")
                                .on_click(cx.listener(move |this, _, _, cx| this.fetch(i, cx))),
                        ),
                );
            } else if group.sessions.is_empty() {
                let message = if group.server.link().is_none() {
                    "Add this server with a key to see its sessions."
                } else if group.request.is_some() {
                    "Loading sessions…"
                } else {
                    "No sessions on this server yet. Projects that are shared through it appear here."
                };
                list = list.child(
                    div()
                        .text_xs()
                        .text_color(theme::text_dim())
                        .py_2()
                        .child(message),
                );
            }
            for song in &group.sessions {
                list = list.child(self.session_row(row, group.key(song), song, cx));
                row += 1;
            }
        }
        list
    }

    fn session_row(
        &self,
        i: usize,
        key: SessionKey,
        song: &ListedSession,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let selected = self.chosen_session() == Some(&key);
        let local = self.local_copy(&key).map(|(_, left)| {
            if left {
                "On this Mac · Left"
            } else {
                "On this Mac"
            }
        });
        let mut detail = div().flex().items_center().gap_1().min_w_0();
        if song.people.is_empty() {
            if let Some(time) = UNIX_EPOCH.checked_add(Duration::from_secs(song.changed)) {
                let (day, clock) = crate::project_window::history_panel::local_time(time);
                detail = detail.child(dim(format!("{day} · {clock}")));
            }
        } else {
            for person in song.people.iter().take(3) {
                let badge = online_person(person).badge();
                detail = detail.child(badge);
            }
            let names = song
                .people
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            detail = detail.child(session_detail("session-people", names).min_w_0());
        }
        let row = div()
            .id(SharedString::from(format!(
                "{}-{:032x}",
                key.0,
                u128::from_be_bytes(key.1)
            )))
            .debug_selector(move || format!("session-{i}"))
            .relative();
        widgets::findable(row, "session", song.name.clone())
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .h(px(58.))
            .rounded_md()
            .cursor_pointer()
            .when(selected, |row| row.bg(theme::accent_soft()))
            .when(!selected, |row| row.hover(|s| s.bg(theme::control())))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(song.name.clone()))
                    .child(detail),
            )
            .children(local.map(|text| session_detail("session-local", text.into()).flex_none()))
            .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                this.turn_to(Page::Join(Step::Session(key.clone())), window, cx);
                if click.click_count() == 2 {
                    this.open_session(&key, window, cx);
                }
            }))
    }
}

fn online_person(person: &moss_sharing::Person) -> PersonData {
    let colour = if person.colour == 0 {
        theme::track(
            moss_project_model::PersonId::from_bytes(person.id).raw() as usize
                % theme::TRACK_COLOURS,
        )
        .wave
    } else {
        gpui::rgb(person.colour).into()
    };
    PersonData {
        id: person.id,
        name: person.name.clone(),
        colour,
        you: false,
        online: true,
        together: false,
        voice: None,
        status: String::new(),
    }
}

fn session_detail(_id: &'static str, text: String) -> Div {
    #[cfg(feature = "drive")]
    return widgets::findable(dim(text.clone()).relative(), _id, text);
    #[cfg(not(feature = "drive"))]
    dim(text)
}

fn dim(text: String) -> Div {
    div()
        .text_xs()
        .text_color(theme::text_dim())
        .truncate()
        .child(text)
}

/// As one says it: without the way to the home folder.
fn shown(folder: &Path) -> String {
    let home = std::env::home_dir().unwrap_or_default();
    match folder.strip_prefix(&home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => folder.display().to_string(),
    }
}

pub(crate) fn check_invite(text: &str) -> Result<(), &'static str> {
    text.trim().parse::<moss_sharing::Invite>().map(|_| ())
}

impl Render for StartWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on_new = matches!(self.page, Page::New);
        let session = self.chosen_session();
        let rejoin = session
            .and_then(|key| self.local_copy(key))
            .is_some_and(|(_, left)| left);
        let label = match &self.page {
            Page::New => Some("Create"),
            Page::Join(Step::Link) => None,
            Page::Join(Step::Session(_)) if rejoin => Some("Rejoin"),
            Page::Join(Step::Session(_)) => Some("Open"),
            Page::Join(Step::Copy { .. }) => Some("Join"),
        };
        let in_list = on_new && self.is_in_list(window);
        let stage = self.place_on_stage().filter(|_| on_new);
        let open = stage.map(|i| {
            if self.data.recents[i].missing {
                return widgets::placeholder("missing-project", "Missing");
            }
            // The one that Return presses is lit.
            widgets::toggle_in(theme::accent(), "open-stage", "Open", in_list)
                .on_click(cx.listener(|this, _, _, cx| this.open_stage(cx)))
        });
        let go_on = label.map(|label| {
            widgets::toggle_in(theme::accent(), "choose-project", label, !in_list)
                .min_w(px(80.))
                .on_click(cx.listener(|this, _, window, cx| match this.page {
                    Page::New => this.create(cx),
                    Page::Join(_) => this.confirm(window, cx),
                }))
        });
        let back = match &self.page {
            Page::New => widgets::button("join-invite", "Join")
                .on_click(cx.listener(|this, _, window, cx| this.show_join(window, cx))),
            Page::Join(Step::Copy { .. }) => widgets::button("back-to-invite", "Back")
                .on_click(cx.listener(|this, _, window, cx| this.show_join(window, cx))),
            Page::Join(_) => widgets::button("new-project", "Back")
                .on_click(cx.listener(|this, _, window, cx| this.show_new(window, cx))),
        };
        let update = crate::updates::ready(cx).map(|version| {
            widgets::button("update", format!("Update to Moss {version}…")).on_click(
                |_, window, cx| {
                    window.dispatch_action(Box::new(crate::commands::CheckForUpdates), cx);
                },
            )
        });
        let chooser = div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(theme::panel())
            .key_context("TextField")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key))
            .on_key_down(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .flex_wrap()
                    .child(
                        widgets::button("open-panel", "Open…")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(StartEvent::OpenPanel))),
                    )
                    .child(back),
            )
            .child(self.form(cx))
            .when(!on_new, |chooser| {
                chooser
                    .child(
                        div()
                            .pt_2()
                            .border_t_1()
                            .border_color(theme::border())
                            .text_xs()
                            .child("Sessions"),
                    )
                    .child(self.session_list(cx))
                    .when(rejoin, |chooser| {
                        chooser.child(
                            widgets::text(
                                "rejoin-warning",
                                "Rejoining will send changes made since you left to everyone.",
                            )
                            .flex_none()
                            .text_xs(),
                        )
                    })
            })
            .when(on_new, |chooser| {
                chooser
                    .children(self.template_list(window, cx))
                    .child(
                        div()
                            .pt_2()
                            .border_t_1()
                            .border_color(theme::border())
                            .text_xs()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child("Recent Projects")
                            .child(
                                widgets::toggle(
                                    "reopen-last",
                                    "Reopen Last Project",
                                    self.data.reopen_last,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        cx.emit(StartEvent::ReopenLast(!this.data.reopen_last))
                                    },
                                )),
                            ),
                    )
                    .child(
                        div()
                            .id("recents")
                            .track_scroll(&self.scroll)
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .when(self.data.recents.is_empty(), |list| {
                                list.child(dim("No recent projects.".into()))
                            })
                            .children(
                                self.data
                                    .recents
                                    .iter()
                                    .enumerate()
                                    .map(|(i, r)| self.recent(i, r, cx)),
                            ),
                    )
            })
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap_2()
                    .items_center()
                    .children(update)
                    .child(div().flex_1())
                    .when(self.project_open, |row| {
                        row.child(
                            widgets::button("cancel-start", "Cancel")
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(StartEvent::Close))),
                        )
                    })
                    .children(open)
                    .children(go_on),
            );
        div()
            .size_full()
            .text_size(px(13.0))
            .text_color(theme::text())
            .child(chooser)
            .children(self.template_menu(cx))
    }
}

/// --mute --show people --capture /path/to/people.png 0. Never opens a native
/// window. The fixtures don't need a document, audio device or plugin catalog.
#[cfg(feature = "capture")]
pub(crate) mod preview {
    use super::*;
    use crate::args::Args;
    use crate::musical_typing::MusicalTyping;
    use crate::project_window::history_panel::{HistoryLine, HistoryPanel};
    use crate::project_window::people_panel::{
        CallData, PeopleData, PeoplePanel, PersonData, Transfer, TransferKind, VoiceData,
    };
    use crate::project_window::share_dialog::{ShareData, ShareDialog, ShareState, share_button};
    use gpui::{AnyView, App, HeadlessAppContext, size};
    use moss_project_model::{Editor, Person, PersonId, Project, TICKS_PER_WHOLE, TrackKind};
    use moss_project_session::ShareTarget;
    use std::{
        process::ExitCode,
        sync::Arc,
        time::{Duration, UNIX_EPOCH},
    };

    struct Preview {
        view: AnyView,
        bar: Option<Vec<PersonData>>,
    }

    impl Render for Preview {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .size_full()
                .bg(theme::window())
                .text_color(theme::text())
                .text_size(px(13.0))
                .children(self.bar.as_ref().map(|people| {
                    div()
                        .flex()
                        .justify_end()
                        .p_2()
                        .child(share_button(people, true))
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
            "start" | "join" | "join-empty" | "join-failed" => (640., 500.),
            "start-empty" | "start-narrow" | "join-error" => (380., 420.),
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
                    if name == "join-error" {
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

    /// The colour of each track, and the first bar and the length of each region.
    type Tracks = &'static [(usize, &'static [(f32, f32)])];

    const SONGS: [Tracks; 2] = [
        &[
            (0, &[(2., 8.), (10., 8.), (18., 4.), (22., 8.)]),
            (1, &[(2., 4.), (6., 4.), (10., 8.), (18., 4.), (22., 8.)]),
            (2, &[(0., 2.), (2., 8.), (10., 8.), (22., 4.), (26., 6.)]),
            (3, &[(10., 4.), (14., 4.), (20., 2.), (22., 4.), (26., 4.)]),
            (4, &[(4., 6.), (10., 8.), (18., 4.), (22., 8.)]),
            (5, &[(2., 4.), (6., 3.6), (10., 8.), (22., 4.), (26., 3.6)]),
            (6, &[(7., 2.6), (12., 6.), (23., 3.), (26., 4.)]),
            (7, &[(0., 6.), (10., 8.), (18., 4.), (22., 8.), (30., 2.)]),
        ],
        &[
            (2, &[(0., 32.), (32., 32.)]),
            (7, &[(8., 48.)]),
            (3, &[(16., 24.), (40., 24.)]),
            (0, &[(0., 24.), (32., 32.)]),
        ],
    ];

    fn song(tracks: Tracks) -> Project {
        let me = Person {
            id: PersonId::from_raw(1),
            name: "Sam Lee".into(),
            colour: None,
        };
        let mut editor = Editor::in_memory(me);
        for (colour, regions) in tracks {
            let track = editor.add_track(TrackKind::Instrument, "Track", None);
            let track = track.expect("fixture track");
            let colour = Some(theme::person(*colour));
            (editor.set_track_colour(track, colour)).expect("fixture colour");
            for (start, length) in *regions {
                let ticks = |bars: f32| (f64::from(bars) * TICKS_PER_WHOLE as f64) as i64;
                let region = editor.add_midi_clip(track, ticks(*start), ticks(*length), "");
                region.expect("fixture region");
            }
        }
        editor.project().clone()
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
            online: i != 2,
            together: false,
            voice: None,
            status: status.into(),
        })
        .collect();
        let mut bar = None;
        let view: AnyView = match name {
            "field" | "field-selection" | "field-narrow" => {
                crate::widgets::text_field::preview(name, window, cx)
            }
            "start" | "start-empty" | "start-narrow" | "join" | "join-empty" | "join-failed"
            | "join-error" => {
                let mut recents: Vec<_> = [
                    "Pacific Avenue",
                    "Summer Demo with a rather long project title and an alternate ending",
                    "Ferry Song",
                ]
                .into_iter()
                .enumerate()
                .map(|(i, title)| Recent {
                    path: PathBuf::from("~/Music/Moss").join(title),
                    name: title.into(),
                    when: ["Today, 9:47 AM", "Yesterday", "Dec 4, 2026 · 20:43"][i].into(),
                    shared_with: if i == 0 {
                        vec!["Jamie".into(), "Max".into()]
                    } else {
                        vec![]
                    },
                    missing: i == 2,
                    shared: None,
                })
                .collect();
                if name == "start-empty" {
                    recents.clear();
                }
                let templates = ["Band", "Podcast with two microphones", "Rock", "Trailer"];
                let template = |name: &str| Template {
                    path: PathBuf::from("Templates").join(name),
                    name: name.into(),
                };
                let data = StartData {
                    templates: match recents.is_empty() {
                        true => Vec::new(),
                        false => templates.map(template).into(),
                    },
                    recents,
                    reopen_last: false,
                    suggested_name: "Untitled 3".into(),
                    default_folder: "~/Music/Moss".into(),
                };
                cx.new(|cx| {
                    let mut view = StartWindow::new(data, name.starts_with("join"), window, cx);
                    for (recent, tracks) in view.data.recents.iter().zip(SONGS) {
                        let picture = Rc::new(Picture::of(&song(tracks), None));
                        view.pictures.insert(recent.path.clone(), Ok(picture));
                    }
                    if name.starts_with("join") {
                        view.show_join(window, cx);
                        if name == "join-error" {
                            view.invite.update(cx, |field, cx| {
                                field.set_value("moss://127.0.0.1".into(), false, cx)
                            });
                        }
                        if matches!(name, "join" | "join-failed") {
                            let mut studio = Group::new(
                                SavedServer::parse("studio.moss.test:8443", &"ab".repeat(32))
                                    .expect("fixture address"),
                            );
                            let mut band = Group::new(
                                SavedServer::parse("band.moss.test:443", &"cd".repeat(32))
                                    .expect("fixture address"),
                            );
                            let song = |id, title: &str, names: &[&str]| ListedSession {
                                project: [id; 16],
                                name: title.into(),
                                secret: [0; 32],
                                changed: 1797160800 - u64::from(id) * 3600,
                                people: names
                                    .iter()
                                    .enumerate()
                                    .map(|(i, name)| moss_sharing::Person {
                                        id: [i as u8; 16],
                                        name: (*name).into(),
                                        colour: theme::person(i + id as usize),
                                        status: vec![],
                                    })
                                    .collect(),
                            };
                            studio.sessions.push(song(
                                1,
                                "Pacific Avenue",
                                &["Jamie Rivera", "Sam Lee"],
                            ));
                            studio.sessions.push(song(2, "Summer Demo", &[]));
                            view.data.recents[0].shared = Some(SharedCopy {
                                server: "studio.moss.test:8443".into(),
                                project: [1; 16],
                                left: false,
                            });
                            if name == "join-failed" {
                                band.error = Some(
                                    "Couldn’t reach the sharing server. Check your connection."
                                        .into(),
                                );
                            } else {
                                band.sessions.push(song(3, "Ferry Song", &["Max Reyes"]));
                            }
                            view.groups = vec![studio, band];
                        }
                    }
                    view
                })
                .into()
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
                                people,
                                together: true,
                                call: Some(CallData {
                                    on: true,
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
                                    "Split a region",
                                ][i % 4]
                                    .into(),
                                time: UNIX_EPOCH
                                    + Duration::from_secs(1797159600 - i as u64 * 18000),
                                undone: i == 1,
                                saved: i % 4 == 0,
                                conflict: i == 2,
                                can_undo: i % 4 != 0 && i % 3 == 0,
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
                bar = Some(if state == ShareState::NotShared {
                    vec![]
                } else {
                    people.clone()
                });
                cx.new(|cx| {
                    let mut dialog = ShareDialog::new(window, cx);
                    let people = if is_new { vec![] } else { people };
                    dialog.set_data(
                        ShareData {
                            state,
                            unsent: if name == "offline" { 4 } else { 0 },
                            uploads: Some(0),
                            upload_errors: vec![],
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
                            missing: if name == "share-ask-files" { 2 } else { 0 },
                            not_moved: (name == "share-not-moved").then(|| {
                                "Could not reach studio.moss.test:8443. Check the server.".into()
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
        Preview { view, bar }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::Rig;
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
            missing: *title == "Chorus",
            shared: None,
            when: "Today".into(),
            shared_with: vec![],
        });
        StartData {
            recents: recents.collect(),
            templates: Vec::new(),
            reopen_last: false,
            default_folder: "Music".into(),
            suggested_name: "Untitled 3".into(),
        }
    }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let p = cx.debug_bounds(id).unwrap().center();
        cx.simulate_click(p, Default::default());
    }

    #[test]
    fn suggests_the_first_gap_without_creating_a_project() {
        let folder = std::env::temp_dir().join(format!("moss-start-{}", std::process::id()));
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
    fn choose_forget_or_open_panel(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(data(), true, window, cx));
        let mut events = cx.events(&view);
        cx.simulate_resize(size(px(425.), px(420.)));
        cx.simulate_keystrokes("down down enter");
        assert!(events.try_recv().is_err());
        click(cx, "forget-1");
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

    fn with_templates() -> StartData {
        let template = |name: &str| Template {
            name: name.into(),
            path: Path::new("Templates").join(name),
        };
        StartData {
            templates: ["Band", "Rock"].map(template).into(),
            ..data()
        }
    }

    #[gpui::test]
    fn a_project_begins_from_the_chosen_template(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(with_templates(), true, window, cx));
        cx.simulate_resize(size(px(600.), px(470.)));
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
        cx.simulate_resize(size(px(600.), px(600.)));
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
        let music = |song: &str| Some(format!("Music/{song}"));
        assert_eq!(stage_with(&["New", "Verse", "Bridge"]), music("Verse"));
        assert_eq!(stage_with(&["New", "Chorus", "Bridge"]), music("Bridge"));
        assert_eq!(stage_with(&["New", "Chorus"]), music("New"));
        assert_eq!(stage_with(&["Chorus"]), None);
    }

    #[gpui::test]
    fn command_return_opens_the_song_and_creates_nothing(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(with_templates(), true, window, cx));
        cx.simulate_resize(size(px(600.), px(600.)));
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
        cx.simulate_keystrokes("cmd-enter");
        opens("Verse");
        cx.simulate_input("Song");
        press(cx, "template-1", MouseButton::Left, 1);
        cx.simulate_keystrokes("cmd-enter");
        opens("Verse");
        press(cx, "recent-2", MouseButton::Left, 1);
        cx.simulate_keystrokes("cmd-enter");
        opens("Bridge");

        // A missing one stays closed.
        let mut events = cx.events(&view);
        cx.simulate_keystrokes("up cmd-enter");
        // A held key opens nothing, and the input method keeps the keys that are for it.
        cx.simulate_keystrokes("up up");
        let held = gpui::Keystroke::parse("cmd-enter").unwrap();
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
        cx.simulate_keystrokes("cmd-enter enter");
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
        cx.simulate_resize(size(px(600.), px(600.)));
        view.update(cx, |this, cx| {
            assert!(this.pictures.values().all(|it| it.is_ok()));
            assert_eq!(this.pictures.len(), 2 + templates.len());
            assert_eq!(this.unread(), None);
            this.pictures.clear();
            this.stage = Some(recents[2].clone());
            for path in [&recents[2], &recents[0]].into_iter().chain(&templates) {
                assert_eq!(this.unread(), Some(path.as_path()));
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
        cx.simulate_resize(size(px(600.), px(470.)));
        let events = Rc::new(std::cell::RefCell::new(Vec::new()));
        cx.update(|_, cx| {
            let events = events.clone();
            cx.subscribe(&view, move |_, event: &StartEvent, _| {
                events.borrow_mut().push(event.clone())
            })
            .detach();
        });
        click(cx, "choose-project");
        cx.simulate_keystrokes("cmd-enter");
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
        let (mut before, mut after) = (songs(&rig), songs(&rig));
        before.recents.truncate(1);
        let gone = after.recents.remove(0).path;
        let last = after.recents[1].path.clone();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut view = StartWindow::new(before, false, window, cx);
            // It has begun with this one.
            assert!(view.reading.is_some());
            std::fs::remove_dir_all(&gone).unwrap();
            view.set_data(after, window, cx);
            view
        });
        view.read_with(cx, |this, _| {
            assert_eq!(this.stage.as_ref(), Some(&last));
            assert!(this.pictures[&last].is_ok());
            assert_eq!(this.unread(), None);
        });
        click(cx, "recent-1");
    }

    #[gpui::test]
    fn the_right_button_opens_the_menu_of_a_template(cx: &mut TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|window, cx| StartWindow::new(with_templates(), true, window, cx));
        cx.simulate_resize(size(px(600.), px(470.)));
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
        cx.simulate_resize(size(px(600.), px(470.)));
        let mut events = cx.events(&view);
        press(cx, "template-1", MouseButton::Right, 1);
        click(cx, "template-rename");
        for (name, problem) in [
            ("Band", "already a template named “Band”"),
            ("a/b", "without a slash"),
            (".hidden", "period"),
        ] {
            cx.simulate_keystrokes("cmd-a");
            cx.simulate_input(name);
            cx.simulate_keystrokes("enter");
            let told = cx.read(|cx| view.read(cx).error().unwrap_or_default().to_owned());
            assert!(told.contains(problem), "{told}");
            assert!(events.try_recv().is_err());
        }
        cx.simulate_keystrokes("cmd-a");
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
        cx.simulate_resize(size(px(600.), px(470.)));
        press(cx, "template-1", MouseButton::Right, 1);
        click(cx, "template-rename");
        cx.simulate_input("a/b");
        cx.simulate_keystrokes("enter");
        assert!(cx.read(|cx| view.read(cx).error().is_some()));
        cx.simulate_input("c");
        assert!(cx.read(|cx| view.read(cx).error().is_none()));
    }

    #[gpui::test]
    fn half_a_row_shows_that_there_are_more_templates(cx: &mut TestAppContext) {
        let many = (0..20).map(|number| Template {
            name: number.to_string(),
            path: Path::new("Templates").join(number.to_string()),
        });
        let many = StartData {
            templates: many.collect(),
            ..data()
        };
        let (_, cx) = cx.add_window_view(|window, cx| StartWindow::new(many, true, window, cx));
        let mut last = 0.;
        for height in [470., 800., 1200.] {
            cx.simulate_resize(size(px(600.), px(height)));
            let list = cx.debug_bounds("templates").unwrap().size.height;
            let rows = list / px(TEMPLATE_HEIGHT);
            assert_eq!(rows.fract(), 0.5, "at {height}");
            assert!(rows > last && rows < 20., "{rows} at {height}");
            last = rows;
        }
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
            cx.simulate_keystrokes("cmd-v enter");
            assert!(cx.read(|cx| view.read(cx).error.is_some()));
            assert!(events.try_recv().is_err());
        }
        cx.write_to_clipboard(ClipboardItem::new_string(format!(" {invite}\n")));
        cx.simulate_keystrokes("cmd-v enter");
        assert!(cx.debug_bounds("back-to-invite").is_some());
        assert!(events.try_recv().is_err());
        cx.simulate_input("../test");
        cx.simulate_keystrokes("enter");
        assert!(cx.read(|cx| view.read(cx).error.is_some()));
        assert!(events.try_recv().is_err());
        cx.simulate_keystrokes("cmd-a");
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

    fn wait_for(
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
        let store = ProjectStore {
            profile: rig.profile.folder().to_owned(),
            projects: rig.folder().to_owned(),
        };
        std::fs::create_dir(rig.song()).unwrap();
        let data = store.start_data(None).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            StartWindow::new(data, false, window, cx).with_profile(rig.profile.clone())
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
            cx.simulate_keystrokes("cmd-a cmd-v enter");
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
            matches!(&event, StartEvent::OpenSession {path, left: false, ..} if path == &copy.canonicalize().unwrap())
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
            matches!(&event, StartEvent::OpenSession {path, left: true, ..} if path == &copy.canonicalize().unwrap())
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
        cx.simulate_keystrokes("cmd-v enter");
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
            when: String::new(),
            missing: false,
            shared_with: vec![],
            shared: Some(SharedCopy {
                server: "b.test:443".into(),
                project: [1; 16],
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
            v.keep_session();
            cx.notify();
        });
        cx.simulate_keystrokes("enter");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::OpenSession {path, left: false, ..}) if path == Path::new("Local.moss"))
        );
        view.update(cx, |v, cx| {
            v.groups[0].sessions.pop();
            v.keep_session();
            assert!(v.chosen_session().is_none());
            cx.notify();
        });
        cx.simulate_keystrokes("enter");
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn join_refreshes_every_ten_seconds_only_while_active(cx: &mut TestAppContext) {
        let rig = Rig::without_project("Sam");
        let (view, cx) = cx.add_window_view(|window, cx| {
            StartWindow::new(
                StartData::without_recents("Music".into()),
                false,
                window,
                cx,
            )
            .with_profile(rig.profile.clone())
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
        assert_eq!(advance(cx, 10), 2);
    }
}
