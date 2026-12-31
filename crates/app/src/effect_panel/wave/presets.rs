//! The sounds by name: the one that is loaded, with arrows to the next ones, and the page on which
//! somebody looks for another one, gives it a star or saves an own one.

use super::library::{self, Listed};
use super::stage::sketch;
use super::*;
use crate::file_dialogs::ask;
use crate::widgets::text_field::{TextField, TextFieldEvent};
use gpui::{Focusable, ScrollStrategy, Subscription, UniformListScrollHandle, uniform_list};
use moss_project_session::SessionError;
use moss_project_session::instrument_presets::{
    CATEGORIES, InstrumentPreset, InstrumentPresets, Sound, checked, next_to,
};
use moss_project_session::wave_synth::{is_prepared, prepare};

/// The card with all of them, below the Stage.
pub(super) const CARD: Frame = (12., 164., 1040., 496.);
/// The name of the sound on the large Stage, with its star and the arrows.
pub(super) const NAME: Frame = (26., 56., 480., 32.);
/// Inside of it: what is on the left, and the list.
const SHELVES: (f32, f32) = (12., 189.);
const LIST: Frame = (230., 54., 794., 420.);
const LINE: f32 = 30.;
/// From one column of the list to the next, and how wide one is.
const COLUMN: (f32, f32) = (405., 389.);
/// How wide a macro is in the card of the sound.
const MACRO: f32 = 90.;

/// What the list has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Shelf {
    #[default]
    All,
    Favorites,
    /// Those that somebody has saved here.
    Own,
    /// A place in [`CATEGORIES`].
    Category(usize),
}

impl Shelf {
    fn all() -> impl DoubleEndedIterator<Item = Self> {
        let categories = (0..CATEGORIES.len()).map(Self::Category);
        [Self::All, Self::Favorites, Self::Own]
            .into_iter()
            .chain(categories)
    }

    fn has(self, preset: &InstrumentPreset) -> bool {
        match self {
            Self::All => true,
            Self::Favorites => preset.is_starred,
            Self::Own => preset.is_own(),
            Self::Category(n) => preset.category() == CATEGORIES[n],
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::All => t!("All"),
            Self::Favorites => t!("Favorites"),
            Self::Own => t!("My Presets"),
            Self::Category(n) => category_name(NAMES[n].0),
        }
    }

    fn id(self) -> String {
        match self {
            Self::All => "shelf-all".into(),
            Self::Favorites => "shelf-favorites".into(),
            Self::Own => "shelf-own".into(),
            Self::Category(n) => format!("shelf-{}", CATEGORIES[n]),
        }
    }
}

/// Such as “Bass”, which is an instrument here and no tone control.
fn category_name(english: &'static str) -> &'static str {
    words::text("category", english)
}

/// The names of [`CATEGORIES`].
const NAMES: [Text; 10] = [
    n!("Bass" as category),
    n!("Lead" as category),
    n!("Pad" as category),
    n!("Keys" as category),
    n!("Pluck" as category),
    n!("Strings" as category),
    n!("Brass" as category),
    n!("Bell" as category),
    n!("FX" as category),
    n!("Other" as category),
];

/// What the page has beside the presets, while it is open.
#[derive(Default)]
pub(in crate::effect_panel) struct Browser {
    search: Option<Field>,
    /// Whether what somebody types now goes there.
    is_searching: bool,
    /// The last sound of the slot that does not come from this page. Escape brings it back.
    before: Option<Sound>,
    /// The one that somebody tries here, with the macros as this window has turned them.
    tried: Option<Sound>,
    form: Option<Form>,
    /// The preset whose menu was opened last, and the lines of that menu. They stay, whatever
    /// happens to the list below it.
    asked: (String, Vec<Command>),
    /// Why something did not happen.
    problem: Option<String>,
    scroll: UniformListScrollHandle,
    rail: widgets::Rail,
}

impl Browser {
    /// Where somebody types.
    fn field(&self, w: &Window, cx: &App) -> Option<&Field> {
        let form = self.form.as_ref().map(|form| &form.name);
        let mut fields = [form, self.search.as_ref()].into_iter().flatten();
        fields.find(|field| field.field.focus_handle(cx).is_focused(w))
    }

    /// What this window does to the sound.
    pub(in crate::effect_panel) fn note(&mut self, event: &PanelEvent) {
        if let PanelEvent::LoadPreset { preset, .. } = event {
            self.tried = preset.to_sound().ok();
        }
        let Some(tried) = &mut self.tried else { return };
        match event {
            PanelEvent::Turn {
                knobs,
                finished: true,
                ..
            } => {
                for &(id, value) in knobs {
                    let knob = parameter(id);
                    match knob.clamp(value) {
                        value if value == knob.default => tried.knobs.remove(&id),
                        value => tried.knobs.insert(id, value),
                    };
                }
            }
            PanelEvent::Reset { knobs, .. } => tried.knobs.retain(|id, _| !knobs.contains(id)),
            PanelEvent::NameMacro { n, name, .. } => tried.macros[*n] = name.trim().into(),
            PanelEvent::NamePreset { name, .. } => tried.name.clone_from(name),
            _ => {}
        }
    }

    /// The slot has another sound. If it is not the one that is tried here, somebody else has
    /// changed it, or an undo, and Escape must not take that back.
    pub(in crate::effect_panel) fn follow(&mut self, sound: &Sound) {
        if self.before.is_some() && self.tried.as_ref() != Some(sound) {
            self.before = Some(sound.clone());
            self.tried = None;
        }
    }

    /// How many lines the menu of a preset has.
    pub(super) fn count_commands(&self) -> usize {
        self.asked.1.len()
    }

    /// Before each picture.
    pub(super) fn look(&mut self, w: &Window, cx: &App) {
        let search = self.search.as_ref();
        self.is_searching = search.is_some_and(|it| it.field.focus_handle(cx).is_focused(w));
    }

    /// Whether it gets the arrows, too, although somebody types.
    pub(super) fn has_focus(&self, w: &Window, cx: &App) -> bool {
        let field = self.field(w, cx);
        field.is_some_and(|field| !field.field.read(cx).is_composing())
    }
}

struct Field {
    field: Entity<TextField>,
    _events: Subscription,
}

impl Field {
    fn text(&self, cx: &App) -> String {
        self.field.read(cx).text().to_owned()
    }
}

/// Asks for a name, and for the category of a sound that is saved.
struct Form {
    /// The one that gets another name. `None` saves the sound.
    old: Option<String>,
    name: Field,
    category: usize,
}

/// A line in the menu of a preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Star(bool),
    Save,
    SaveAs,
    Rename,
    Show,
    Trash,
}

/// How a word of a search is compared.
fn is_found(preset: &InstrumentPreset, words: &str) -> bool {
    preset.is_found(words, category_name(preset.category()))
}

impl Panel {
    /// The one that the slot got last, if this computer has it.
    fn loaded(&self, all: &[Listed]) -> Option<usize> {
        let name = &self.data.wave.sound.name;
        let is_it = |it: &Listed| it.preset.name == *name;
        (!name.is_empty()).then(|| all.iter().position(is_it))?
    }

    /// The places of those that the list shows, in its order.
    fn shown(&self, all: &[Listed], cx: &App) -> Vec<usize> {
        let words = self.browser.search.as_ref().map(|field| field.text(cx));
        let words = words.unwrap_or_default();
        let is_shown =
            |it: &Listed| self.wave.shelf.has(&it.preset) && is_found(&it.preset, &words);
        (0..all.len()).filter(|n| is_shown(&all[*n])).collect()
    }

    /// Opens the page. A search can begin at once.
    fn browse(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        library::read(cx);
        self.go(self.wave.at(Page::Presets), cx);
        self.browser.before = Some(self.data.wave.sound.clone());
        self.use_search_field(w, cx);
        self.scroll_to_loaded(cx);
    }

    /// From any page.
    pub(in crate::effect_panel) fn search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        match self.wave.page {
            Page::Presets => self.use_search_field(w, cx),
            _ => self.browse(w, cx),
        }
    }

    fn use_search_field(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.browser.search.is_none() {
            let field = cx.new(|cx| TextField::new(t!("Search Presets"), cx).bare());
            let events = cx.subscribe_in(&field, w, |p, _, event, w, cx| match event {
                TextFieldEvent::Changed => {
                    p.browser.problem = None;
                    p.browser.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
                TextFieldEvent::Confirmed => p.use_search(w, cx),
                TextFieldEvent::Cancelled => {
                    p.close_part(cx);
                }
            });
            self.browser.search = Some(Field {
                field,
                _events: events,
            });
        }
        if let Some(search) = &self.browser.search {
            search.field.focus_handle(cx).focus(w, cx);
        }
        cx.notify();
    }

    /// Return in the search loads the first one that it has found. If the sound is one of them,
    /// it stays, and the page closes.
    fn use_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let all = library::list(cx);
        let shown = self.shown(&all, cx);
        let loaded = self.loaded(&all);
        if loaded.is_some_and(|loaded| shown.contains(&loaded)) {
            return self.go(self.wave.at(Page::Sound), cx);
        }
        if let Some(first) = shown.first() {
            self.load_preset(&all[*first].preset, w, cx);
            self.browser.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    /// The keys go back to the song, so the space bar plays it.
    fn load_preset(&mut self, preset: &InstrumentPreset, w: &mut Window, cx: &mut Context<Self>) {
        self.loading = None;
        self.browser.problem = match preset.sound() {
            Ok(sound) => {
                let event = PanelEvent::LoadPreset {
                    slot: self.data.slot,
                    preset: Box::new(preset.clone()),
                };
                let knobs = sound.values.iter().map(|(id, value)| (*id, *value));
                let is_missing = |knob: &(u16, f64)| !is_prepared(knob.0, knob.1);
                let missing: Vec<_> = knobs.filter(is_missing).collect();
                let tables = if missing.is_empty() {
                    cx.emit(event);
                    None
                } else {
                    // The old sound plays on, because the first time a table takes longer than
                    // a picture of the window.
                    let tables = cx.background_spawn(async move {
                        for (id, value) in missing {
                            prepare(id, value);
                        }
                    });
                    Some(cx.spawn(async move |panel, cx| {
                        tables.await;
                        let load = |p: &mut Self, cx: &mut Context<Self>| {
                            if let Some((_, tables)) = &mut p.loading {
                                *tables = None;
                            }
                            cx.emit(event);
                        };
                        panel.update(cx, load).ok();
                    }))
                };
                self.loading = Some((preset.name.clone(), tables));
                None
            }
            Err(why) => Some(words::say(&why.to_string())),
        };
        if self.browser.field(w, cx).is_some() {
            w.blur(cx);
        }
        cx.notify();
    }

    /// Loads the next one of those that are shown, or the one before.
    fn step(&mut self, back: bool, w: &mut Window, cx: &mut Context<Self>) {
        let all = library::list(cx);
        let shown = self.shown(&all, cx);
        let presets = shown.iter().map(|n| &all[*n].preset);
        let coming = self.loading.as_ref().map(|(name, _)| name);
        let now = coming.unwrap_or(&self.data.wave.sound.name);
        let next = next_to(presets, now, back);
        if let Some(next) = next {
            self.load_preset(next, w, cx);
            self.reveal.want(Some(format!("preset-{}", next.name)));
            let is_next = |n: &usize| all[*n].preset.name == next.name;
            if let Some(place) = shown.iter().position(is_next) {
                self.scroll_to(place, shown.len());
            }
        }
    }

    /// They go down the first column and then down the second.
    fn scroll_to(&self, place: usize, count: usize) {
        let row = place % count.div_ceil(2).max(1);
        let scroll = &self.browser.scroll;
        scroll.scroll_to_item(row, ScrollStrategy::Nearest);
    }

    fn scroll_to_loaded(&self, cx: &App) {
        let all = library::list(cx);
        let shown = self.shown(&all, cx);
        let loaded = self.loaded(&all);
        let place = shown.iter().position(|n| Some(*n) == loaded);
        if let Some(place) = place {
            self.scroll_to(place, shown.len());
        }
    }

    /// What Escape does on the page: it closes the form, or brings back the sound that was there
    /// before somebody tried others. Returns false if there is no form.
    pub(super) fn cancel_presets(&mut self, cx: &mut Context<Self>) -> bool {
        if self.browser.form.take().is_some() {
            self.browser.problem = None;
            cx.notify();
            return true;
        }
        self.loading = None;
        let before = self.browser.before.take();
        if let Some(before) = before.filter(|before| {
            let tried = self.browser.tried.as_ref();
            tried.is_some_and(|tried| tried != before)
        }) {
            cx.emit(PanelEvent::PutSound {
                slot: self.data.slot,
                sound: Box::new(before),
            });
        }
        false
    }

    /// Returns false for a key that does nothing here.
    pub(super) fn preset_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        let is_typing = self.browser.field(w, cx).is_some();
        if cfg!(target_os = "macos")
            && key.key == "enter"
            && key.modifiers.control
            && !key.modifiers.platform
            && !key.modifiers.shift
        {
            // As in lists of the Mac, the menu of what is chosen.
            let all = library::list(cx);
            if let Some(n) = self.loaded(&all) {
                let place = self.shown(&all, cx).iter().position(|it| *it == n);
                let at = self.below(place.unwrap_or(0), &all, cx);
                self.open_preset_menu(&all[n].preset, at, cx);
                self.show_mark();
            }
            return true;
        }
        if key.modifiers.modified() {
            return false;
        }
        match key.key.as_str() {
            "up" | "down" => {
                let back = key.key == "up";
                match &mut self.browser.form {
                    Some(form) => {
                        let step = if back { CATEGORIES.len() - 1 } else { 1 };
                        form.category = (form.category + step) % CATEGORIES.len();
                        cx.notify();
                    }
                    None => self.step(back, w, cx),
                }
            }
            "left" | "right" if !is_typing => {
                let shelves: Vec<_> = Shelf::all().collect();
                let now = shelves.iter().position(|it| *it == self.wave.shelf);
                let step = if key.key == "left" {
                    shelves.len() - 1
                } else {
                    1
                };
                self.open_shelf(shelves[(now.unwrap_or(0) + step) % shelves.len()], cx);
            }
            "enter" if !is_typing && !widgets::is_held(event, cx) => {
                self.go(self.wave.at(Page::Sound), cx);
            }
            _ => return false,
        }
        true
    }

    fn open_shelf(&mut self, shelf: Shelf, cx: &mut Context<Self>) {
        self.wave.shelf = shelf;
        self.browser.problem = None;
        self.browser.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    // ---- save and change ---------------------------------------------------

    /// Changes the files, and says what went wrong.
    fn change_files(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&InstrumentPresets) -> Result<(), SessionError>,
    ) -> bool {
        let files = library::files(cx);
        let result = files.map_or(Ok(()), |files| change(&files));
        self.browser.problem = result.err().map(|why| words::say(&why.to_string()));
        library::read(cx);
        cx.notify();
        self.browser.problem.is_none()
    }

    fn star(&mut self, name: &str, on: bool, cx: &mut Context<Self>) {
        self.change_files(cx, |files| files.star(name, on));
    }

    /// Writes the sound into the own one that is loaded. Any other needs a name.
    fn save(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let all = library::list(cx);
        let loaded = self.loaded(&all).map(|n| &all[n].preset);
        match loaded.filter(|it| it.is_own() && it.sound().is_ok()) {
            Some(own) => self.save_as(own.name.clone(), own.category(), true, cx),
            None => self.open_form(None, w, cx),
        }
    }

    fn save_as(
        &mut self,
        name: String,
        category: &'static str,
        replace: bool,
        cx: &mut Context<Self>,
    ) {
        cx.emit(PanelEvent::SavePreset {
            slot: self.data.slot,
            name,
            category,
            replace,
        });
        // What is saved is not lost any more, so Escape does not bring back an older sound.
        self.browser.tried = None;
        self.browser.form = None;
        self.browser.problem = None;
        cx.notify();
    }

    /// Asks for the name of the sound, or for another one of the preset `old`.
    fn open_form(&mut self, old: Option<String>, w: &mut Window, cx: &mut Context<Self>) {
        let all = library::list(cx);
        let loaded = self.loaded(&all).map(|n| &all[n].preset);
        let category = loaded.map(InstrumentPreset::category);
        let category = CATEGORIES.iter().position(|it| Some(*it) == category);
        let name = old.clone().unwrap_or(self.data.wave.sound.name.clone());
        let field = cx.new(|cx| TextField::with_value(name, cx));
        field.focus_handle(cx).focus(w, cx);
        let events = cx.subscribe_in(&field, w, |p, _, event, w, cx| match event {
            TextFieldEvent::Changed => {
                p.browser.problem = None;
                cx.notify();
            }
            TextFieldEvent::Confirmed => p.confirm_form(w, cx),
            TextFieldEvent::Cancelled => {
                p.cancel_presets(cx);
            }
        });
        let name = Field {
            field,
            _events: events,
        };
        self.browser.problem = None;
        self.browser.form = Some(Form {
            old,
            name,
            category: category.unwrap_or(CATEGORIES.len() - 1),
        });
        cx.notify();
    }

    fn confirm_form(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(form), Some(files)) = (&self.browser.form, library::files(cx)) else {
            return;
        };
        let category = CATEGORIES[form.category];
        let old = form.old.clone();
        let name = match checked(&form.name.text(cx)) {
            Ok(name) => name,
            Err(why) => return self.complain(why, cx),
        };
        if let Some(old) = old {
            let is_done = self.change_files(cx, |files| files.rename(&old, &name).map(drop));
            if is_done {
                self.browser.form = None;
                if self.data.wave.sound.name == old {
                    let slot = self.data.slot;
                    cx.emit(PanelEvent::NamePreset { slot, name });
                }
            }
            return;
        }
        let Some(there) = files.in_the_way(&name) else {
            return self.save_as(name, category, false, cx);
        };
        if let Err(why) = there.sound() {
            return self.complain(why, cx);
        }
        let question = t!("Replace the preset “{name}”?", name = there.name);
        let detail = t!("Songs that use it keep their sound.");
        let buttons = &[n!("Replace"), n!("Cancel")];
        let answer = ask(&question, Some(detail), buttons, w, cx);
        cx.spawn(async move |this, cx| {
            if answer.await == Some(0) {
                this.update(cx, |p, cx| p.save_as(name, category, true, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn complain(&mut self, why: SessionError, cx: &mut Context<Self>) {
        self.browser.problem = Some(words::say(&why.to_string()));
        cx.notify();
    }

    fn trash_preset(&mut self, name: String, w: &mut Window, cx: &mut Context<Self>) {
        let question = t!("Move the preset “{name}” to the Trash?", name);
        let detail = t!("Songs that use it keep their sound.");
        let buttons = &[n!("Move to Trash"), n!("Cancel")];
        let answer = ask(&question, Some(detail), buttons, w, cx);
        cx.spawn(async move |this, cx| {
            if answer.await == Some(0) {
                let trash = |p: &mut Self, cx: &mut Context<Self>| {
                    p.change_files(cx, |files| files.delete(&name, crate::macos::trash));
                };
                this.update(cx, trash).ok();
            }
        })
        .detach();
    }

    // ---- the menus ---------------------------------------------------------

    /// What can be done with a preset.
    fn commands(&self, preset: &InstrumentPreset) -> Vec<Command> {
        let is_loaded = preset.name == self.data.wave.sound.name;
        let is_edited = is_loaded && preset.differs_from(&self.data.wave.sound);
        let is_own = preset.is_own();
        let mut all = vec![Command::Star(!preset.is_starred)];
        all.extend((is_own && is_edited).then_some(Command::Save));
        all.extend(is_loaded.then_some(Command::SaveAs));
        all.extend((is_own && preset.sound().is_ok()).then_some(Command::Rename));
        if let Some(file) = preset.file() {
            all.push(Command::Show);
            all.extend(crate::macos::can_trash(file).then_some(Command::Trash));
        }
        all
    }

    /// Does nothing if that is not possible any more, or somebody else has done it.
    pub(super) fn use_command(&mut self, item: usize, w: &mut Window, cx: &mut Context<Self>) {
        let (name, commands) = std::mem::take(&mut self.browser.asked);
        let all = library::list(cx);
        let mut presets = all.iter().map(|it| &it.preset);
        let Some(preset) = presets.find(|it| it.name == name) else {
            return;
        };
        let command = commands.get(item).copied();
        match command.filter(|it| self.commands(preset).contains(it)) {
            Some(Command::Star(on)) => self.star(&name, on, cx),
            Some(Command::Save) => self.save(w, cx),
            Some(Command::SaveAs) => self.open_form(None, w, cx),
            Some(Command::Rename) => self.open_form(Some(name), w, cx),
            Some(Command::Show) => {
                if let Some(file) = preset.file() {
                    cx.reveal_path(file);
                }
            }
            Some(Command::Trash) => self.trash_preset(name, w, cx),
            None => {}
        }
    }

    pub(super) fn choose_category(&mut self, category: usize, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.browser.form {
            form.category = category;
            cx.notify();
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub(in crate::effect_panel) fn preset_selection_menu(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.wave.page != Page::Presets {
            return false;
        }
        let all = library::list(cx);
        if let Some(n) = self.loaded(&all) {
            let place = self.shown(&all, cx).iter().position(|it| *it == n);
            let at = self.below(place.unwrap_or(0), &all, cx);
            let list = self.browser.scroll.0.borrow().base_handle.bounds();
            let origin = self
                .rings
                .as_ref()
                .map_or(Pos::default(), |rings| rings.read(cx).origin.get());
            let viewport = gpui::Bounds::new(Pos::default(), window.viewport_size());
            let at = crate::app_menu::menu_position(at + origin, list.intersect(&viewport));
            self.open_preset_menu(&all[n].preset, at - origin, cx);
            self.show_mark();
        }
        true
    }

    fn open_preset_menu(&mut self, preset: &InstrumentPreset, at: Pos, cx: &mut Context<Self>) {
        self.browser.asked = (preset.name.clone(), self.commands(preset));
        self.open_menu(menus::Of::Preset(at), Some(0), cx);
    }

    /// Below a line of the list, in the window of the synth.
    fn below(&self, place: usize, all: &[Listed], cx: &App) -> Pos {
        let deep = self.shown(all, cx).len().div_ceil(2).max(1);
        let scrolled = self.browser.scroll.0.borrow().base_handle.offset().y;
        let (column, row) = (place / deep, place % deep);
        let x = CARD.0 + LIST.0 + COLUMN.0 * column as f32 + 34.;
        let y = CARD.1 + LIST.1 + LINE * (row + 1) as f32;
        point(px(x), px(y) + scrolled)
    }

    fn preset_menus(&self, cx: &Context<Self>) -> Option<gpui::Deferred> {
        const ITEM: f32 = 26.;
        let menu = self.menu.as_ref()?;
        let (names, at, wide): (Vec<String>, _, _) = match menu.of {
            menus::Of::Preset(at) => {
                let commands = self.browser.asked.1.iter();
                let names = commands.map(|command| match command {
                    Command::Star(true) => t!("Add to Favorites"),
                    Command::Star(false) => t!("Remove from Favorites"),
                    Command::Save => t!("Save"),
                    Command::SaveAs => t!("Save As…"),
                    Command::Rename => t!("Rename…"),
                    Command::Show => crate::start_window::SHOW.look_up(),
                    Command::Trash => t!("Move to Trash"),
                });
                (names.map(Into::into).collect(), at, 190.)
            }
            menus::Of::Category => {
                let names = NAMES.iter().map(|name| category_name(name.0).into());
                let (x, y, ..) = SMALL_MACROS;
                (names.collect(), point(px(x + 330.), px(y + 62.)), 140.)
            }
            _ => return None,
        };
        let high = ITEM * names.len() as f32 + 11.;
        let x = f32::from(at.x).min(SIZE.0 - wide - 12.);
        let y = f32::from(at.y).min(SIZE.1 - high - 8.);
        let lines = names.into_iter().enumerate().map(|(n, name)| {
            let line = self.menu_line(format!("item-{n}"), name.clone(), n, cx);
            let line = menu.keys.line(n, line.child(name));
            area(5., 5. + ITEM * n as f32, wide - 12., ITEM - 1.).child(line)
        });
        let frame = (x, y, wide, high);
        Some(gpui::deferred(self.menu_box(frame, cx).children(lines)))
    }

    // ---- drawing -----------------------------------------------------------

    /// The name of the sound and whether somebody has changed it since.
    fn sound_name(&self, all: &[Listed]) -> (String, bool) {
        let sound = &self.data.wave.sound;
        if sound.name.is_empty() {
            return (t!("Presets").into(), false);
        }
        let loaded = self.loaded(all).map(|n| &all[n].preset);
        let is_edited = loaded.is_some_and(|it| it.sound().is_ok() && it.differs_from(sound));
        (sound.name.clone(), is_edited)
    }

    /// The same for a screen reader.
    fn sound_said(&self, all: &[Listed]) -> String {
        match self.sound_name(all) {
            (name, true) => format!("{name} {}", t!("(Edited)")),
            (name, false) => name,
        }
    }

    fn star_of(&self, preset: &InstrumentPreset, size: f32, cx: &Context<Self>) -> Stateful<Div> {
        let (name, on) = (preset.name.clone(), preset.is_starred);
        let panel = cx.weak_entity();
        let toggle = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            let star = |p: &mut Self, cx: &mut Context<Self>| p.star(&name, !on, cx);
            panel.update(cx, star).ok();
        };
        crate::favorites::star(&preset.name, on, true, size, "preset".into(), toggle)
    }

    /// On the Stage. The large one has the name, its star and the arrows, a small one the way back.
    pub(super) fn stage_title(&self, cx: &Context<Self>) -> Div {
        let all = library::list(cx);
        let (name, is_edited) = self.sound_name(&all);
        let edited = is_edited.then(|| {
            let edited = div().flex_none().text_color(theme::text_dim());
            edited.text_size(px(12.)).child(t!("(Edited)"))
        });
        let line = div().size_full().flex().items_center();
        let face = div().h_full().flex().items_center().rounded(px(6.));
        let face = face.cursor_pointer().hover(lit_softly);
        let bold = |text: String, size| {
            let text = div().min_w_0().truncate().child(text);
            text.text_size(px(size)).font_weight(FontWeight::SEMIBOLD)
        };
        if self.wave.page != Page::Sound {
            let text = match self.wave.page {
                Page::Presets => t!("Sound" as synth).into(),
                _ => name,
            };
            let edited = edited.filter(|_| self.wave.page != Page::Presets);
            let face = face.px(px(6.)).gap(px(6.));
            let face = face.child(icon(Icon::Back, 13., theme::text()));
            let face = face.child(bold(text, 13.)).children(edited);
            let open = self.wave.at(Page::Sound);
            let back = self.opens(face, "stage", t!("Back"), open, cx).w_auto();
            return area(20., 49., 316., 24.).child(line.child(back.max_w_full()));
        }
        let open = face.px(px(8.)).gap(px(8.)).max_w(px(330.));
        let open = open.child(bold(name, 22.).line_height(px(28.)));
        let open = open.children(edited);
        let open = open.child(icon(Icon::Chevron, 16., theme::text()));
        let open = named(open, "preset-name".into(), self.sound_said(&all)).w_auto();
        let open = open.on_mouse_down(
            MouseButton::Left,
            cx.listener(|p, _, w, cx| p.browse(w, cx)),
        );
        let star = self.loaded(&all).map(|n| {
            let star = self.star_of(&all[n].preset, 18., cx);
            div().ml(px(8.)).child(star)
        });
        let arrow = |id: &'static str, text: &'static str, sign, back| {
            let face = button("", false).child(icon(sign, 14., theme::text()));
            let arrow = named(face, id.into(), text).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, _, w, cx| p.step(back, w, cx)),
            );
            let arrow = arrow.hover(|s| s.bg(theme::control_hover()));
            div().flex_none().size(px(28.)).child(arrow)
        };
        let arrows = div().ml(px(14.)).flex().gap(px(2.));
        let arrows = arrows
            .child(arrow(
                "preset-previous",
                t!("Previous Preset"),
                Icon::Back,
                true,
            ))
            .child(arrow(
                "preset-next",
                t!("Next Preset"),
                Icon::ChevronRight,
                false,
            ));
        let line = line.child(open).children(star).child(arrows);
        placed(NAME).child(line)
    }

    /// The list.
    pub(super) fn preset_page(&self, body: Div, cx: &Context<Self>) -> Div {
        let all = library::list(cx);
        let shown = self.shown(&all, cx);
        let shelves = Shelf::all().enumerate().map(|(n, shelf)| {
            // A line lies between the two kinds.
            let y = if n < 3 {
                12. + 35. * n as f32
            } else {
                129. + 35.5 * (n - 3) as f32
            };
            area(SHELVES.0, y, SHELVES.1, 32.).child(self.shelf(shelf, cx))
        });
        let search = self.browser.search.as_ref().map(|search| {
            let color = match self.browser.is_searching {
                true => theme::accent(),
                false => theme::outline(),
            };
            let grey = theme::text_dim();
            let field = div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(search.field.clone());
            area(LIST.0, 12., LIST.2, 30.)
                .px(px(9.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(color)
                .bg(theme::lcd())
                .debug_selector(|| "search-presets".into())
                .child(icon(Icon::Search, 16., grey))
                .child(field)
        });
        let nothing = shown.is_empty().then(|| {
            let has_words = (self.browser.search.as_ref())
                .is_some_and(|search| !search.text(cx).trim().is_empty());
            let text = match self.wave.shelf {
                _ if has_words => t!("No matching presets"),
                Shelf::Favorites => t!("Click the star of a preset to add it here."),
                Shelf::Own => t!("What you save with Save As… is here."),
                _ => t!("No matching presets"),
            };
            let (x, y, wide, _) = LIST;
            let line = area(x, y + 40., wide, 20.).text_center();
            line.text_color(theme::text_dim()).child(text)
        });
        let rows = cx.processor(|p, range: std::ops::Range<usize>, _, cx| {
            let all = library::list(cx);
            let shown = p.shown(&all, cx);
            let deep = shown.len().div_ceil(2);
            let row = |row: usize| {
                let cells = [row, row + deep].into_iter().enumerate();
                let cells = cells.filter_map(|(column, place)| {
                    let n = *shown.get(place).filter(|_| column == 0 || row < deep)?;
                    let mark = (p.reveal).mark(&format!("preset-{}", all[n].preset.name));
                    let cell = area(COLUMN.0 * column as f32, 0., COLUMN.1, LINE);
                    Some(cell.child(p.preset_line(n, &all[n], cx)).children(mark))
                });
                div().relative().w_full().h(px(LINE)).children(cells)
            };
            range.map(row).collect::<Vec<_>>()
        });
        let count = shown.len().div_ceil(2);
        let list = uniform_list("presets", count, rows).track_scroll(&self.browser.scroll);
        let (x, y, wide, high) = LIST;
        let list = area(x, y, wide, high).child(list.size_full());
        let rail = (self.browser.rail).draw(&self.browser.scroll.0.borrow().base_handle);
        let rail = area(x + wide, y, 10., high).child(rail);
        let problem = self.browser.problem.clone();
        let problem = problem.filter(|_| self.browser.form.is_none()).map(|text| {
            let line = area(x, y + high + 1., wide, 18.).truncate();
            let line = line.debug_selector(|| "preset-problem".into());
            line.text_color(theme::alarm()).child(text)
        });
        let page = card(CARD, t!("Presets"))
            .child(area(16., 122., 181., 1.).bg(theme::divider()))
            .child(area(213., 0., 1., CARD.3).bg(theme::divider()))
            .children(shelves)
            .children(search)
            .child(list)
            .child(rail)
            .children(nothing)
            .children(problem);
        body.child(page).children(self.preset_menus(cx))
    }

    /// The name of the sound, its macros, and the buttons that save it, or the form for that.
    pub(super) fn sound_card(&self, body: Div, cx: &Context<Self>) -> Div {
        if let Some(form) = &self.browser.form {
            return body.child(self.form(form, cx));
        }
        let all = library::list(cx);
        let (name, is_edited) = self.sound_name(&all);
        let loaded = self.loaded(&all).map(|n| &all[n].preset);
        let title = div().min_w_0().truncate().text_size(px(18.));
        let title = title.line_height(px(24.)).font_weight(FontWeight::SEMIBOLD);
        let line = area(16., 32., 214., 26.).flex().items_center().gap(px(6.));
        let title = title
            .id("preset-sound")
            .role(gpui::Role::Note)
            .aria_label(self.sound_said(&all));
        let line = line.child(title.child(name));
        let line = line.children(loaded.map(|it| self.star_of(it, 16., cx)));
        let from = loaded.map(|it| {
            let from = if it.is_own() {
                t!("My Presets")
            } else {
                "Moss"
            };
            let divider = div().w(px(1.)).h(px(12.)).bg(theme::divider());
            let edited = is_edited.then(|| t!("(Edited)"));
            area(16., 62., 214., 16.)
                .flex()
                .items_center()
                .gap(px(8.))
                .text_color(theme::text_dim())
                .child(category_name(it.category()))
                .child(divider)
                .child(from)
                .children(edited)
        });
        let macros = (0..4).map(|n| {
            let cell = area(230. + MACRO * n as f32, 0., MACRO, SMALL_MACROS.3);
            cell.child(self.one_macro(n, MACRO, cx))
        });
        let press =
            |id: &'static str, text, y, does: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                let button = named(button(text, false), id.into(), text);
                let button = button
                    .hover(|s| s.bg(theme::control_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |p, _, w, cx| does(p, w, cx)),
                    );
                area(596., y, 90., 24.).child(button)
            };
        let save = press("preset-save", t!("Save"), 29., Self::save);
        let save_as = press("preset-save-as", t!("Save As…"), 59., |p, w, cx| {
            p.open_form(None, w, cx);
        });
        let sound = card(SMALL_MACROS, t!("Sound" as synth));
        let sound = sound.child(line).children(from).children(macros);
        body.child(sound.child(save).child(save_as))
    }

    fn form(&self, form: &Form, cx: &Context<Self>) -> Stateful<Div> {
        let (title, accept) = match &form.old {
            Some(name) => (t!("Rename {name}", name), t!("Rename")),
            None => (t!("Save Preset").into(), t!("Save")),
        };
        let category = form.old.is_none().then(|| {
            let name = category_name(NAMES[form.category].0);
            let face = button("", false).px(px(10.)).gap(px(8.));
            let face = face
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(icon(Icon::TriangleDown, 12., theme::text_dim()));
            let choose = named(face, "preset-category".into(), t!("Category"));
            let choose = choose.aria_value(name).on_mouse_down(
                MouseButton::Left,
                cx.listener(|p, _, _, cx| {
                    let now = p.browser.form.as_ref().map(|form| form.category);
                    p.open_menu(menus::Of::Category, now, cx);
                }),
            );
            area(330., 38., 140., 24.).child(choose)
        });
        let press = |id: &'static str, text, y, lit| {
            let face = named(button(text, lit), id.into(), text);
            (area(596., y, 90., 24.), face)
        };
        let (at, ok) = press("preset-ok", accept, 29., true);
        let ok = at.child(ok.on_mouse_down(
            MouseButton::Left,
            cx.listener(|p, _, w, cx| p.confirm_form(w, cx)),
        ));
        let (at, cancel) = press("preset-cancel", t!("Cancel"), 59., false);
        let cancel = at.child(cancel.on_mouse_down(
            MouseButton::Left,
            cx.listener(|p, _, _, cx| {
                p.cancel_presets(cx);
            }),
        ));
        let problem = self.browser.problem.clone().map(|text| {
            let line = area(16., 70., 560., 34.).text_color(theme::alarm());
            line.debug_selector(|| "preset-problem".into()).child(text)
        });
        card(SMALL_MACROS, t!("Save Preset"))
            .child(area(16., 11., 560., 18.).child(heading(title).truncate()))
            .child(area(16., 38., 300., 24.).child(form.name.field.clone()))
            .children(category)
            .children(problem)
            .child(ok)
            .child(cancel)
    }

    fn shelf(&self, shelf: Shelf, cx: &Context<Self>) -> Stateful<Div> {
        let is_open = self.wave.shelf == shelf;
        let color = if is_open {
            theme::accent()
        } else {
            theme::text()
        };
        let sign = match shelf {
            Shelf::All => Some(Icon::Globals),
            Shelf::Favorites => Some(Icon::Star),
            Shelf::Own => Some(Icon::Folder),
            Shelf::Category(_) => None,
        };
        let name = shelf.name();
        let face = div()
            .flex()
            .items_center()
            .gap(px(9.))
            .px(px(12.))
            .rounded(px(5.))
            .cursor_pointer()
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color)
            .children(sign.map(|sign| icon(sign, 15., color)))
            .child(div().truncate().child(name));
        named(face, shelf.id(), name)
            .role(gpui::Role::Tab)
            .aria_selected(is_open)
            .map(|line| match is_open {
                true => line.bg(theme::accent_soft()),
                false => line.hover(|s| s.bg(theme::control_hover().opacity(0.5))),
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, _, _, cx| p.open_shelf(shelf, cx)),
            )
    }

    fn preset_line(&self, n: usize, listed: &Listed, cx: &Context<Self>) -> Stateful<Div> {
        let preset = &listed.preset;
        let name = preset.name.clone();
        let is_loaded = name == self.data.wave.sound.name;
        let problem = preset.sound().err().map(|why| words::say(&why.to_string()));
        let (color, dim) = match (is_loaded, &problem) {
            (true, _) => (theme::accent(), theme::accent()),
            (_, None) => (theme::text(), theme::text_dim()),
            (_, Some(_)) => (
                theme::text_dim().opacity(0.6),
                theme::text_dim().opacity(0.6),
            ),
        };
        let sign = |sign| icon(sign, 14., dim);
        let title = div().min_w_0().truncate().text_size(px(13.));
        let face = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(5.))
            .rounded(px(5.))
            .cursor_pointer()
            .text_color(color)
            .child(self.star_of(preset, 14., cx))
            .child(title.child(name.clone()))
            .children(preset.is_own().then(|| sign(Icon::Folder)))
            .children(is_loaded.then(|| sign(Icon::Check)))
            .child(div().flex_1())
            .child(sketch(&listed.wave, dim).flex_none().w(px(40.)).h(px(14.)))
            .child(
                div()
                    .flex_none()
                    .w(px(56.))
                    .text_right()
                    .text_color(dim)
                    .child(category_name(preset.category())),
            );
        let wanted = std::rc::Rc::new(preset.clone());
        let asked = wanted.clone();
        named(face, format!("preset-{n}"), name)
            .group("preset")
            .role(gpui::Role::ListItem)
            .aria_selected(is_loaded)
            .map(|line| match is_loaded {
                true => line.bg(theme::accent_soft()),
                false => line.hover(|s| s.bg(theme::control_hover().opacity(0.5))),
            })
            .when_some(problem, |line, why| {
                line.aria_description(why.clone())
                    .tooltip(widgets::tip(why))
            })
            .on_click(cx.listener(move |p, event: &gpui::ClickEvent, w, cx| {
                if widgets::is_primary_click(event.modifiers()) {
                    p.load_preset(&wanted, w, cx);
                }
            }))
            .on_any_mouse_down(cx.listener(move |p, event: &MouseDownEvent, _, cx| {
                if widgets::wants_menu(event) {
                    let rings = p.rings.as_ref();
                    let corner = rings.map(|rings| rings.read(cx).origin.get());
                    let at = event.position - corner.unwrap_or_default();
                    p.open_preset_menu(&asked, at, cx);
                }
            }))
    }
}
