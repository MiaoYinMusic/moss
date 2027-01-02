//! Browse, try and manage the presets of a factory device.

use super::instrument::named;
use super::library::{self, List, Listed};
use super::parts::{Frame, card, heading, placed};
use super::wave::menus::Of;
use super::*;
use crate::file_dialogs::ask;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::widgets::words;
use gpui::{
    AnyElement, Focusable, FontWeight, ScrollHandle, ScrollStrategy, Stateful, Subscription,
    UniformListScrollHandle, uniform_list,
};
use moss_project_session::instrument_presets::{InstrumentPresets, checked, next_to};
use moss_project_session::{GROUPS, SessionError};

/// The size of the name in the row of the window.
const NAME: Pixels = px(23.);
/// What the arrow of the list, the star, the steps and the space between them take of that row.
const BESIDE_NAME: f32 = 129.;

/// A name that is too long for its room is smaller, as long as one can still read it as the title.
/// `width` measures it, because small letters stand further apart than large ones.
pub(super) fn name_size(room: Pixels, width: impl Fn(Pixels) -> Pixels) -> Pixels {
    let smaller = [22., 21., 20., 19., 18., 17., 16.].map(px);
    let mut sizes = std::iter::once(NAME).chain(smaller);
    sizes.find(|&size| width(size) <= room).unwrap_or(px(16.))
}

/// Frames inside the browser card, except for the card itself.
#[derive(Clone, Copy)]
pub(super) struct Places {
    pub whole: Frame,
    pub shelves: Shelves,
    pub search: Frame,
    pub list: Frame,
    pub columns: usize,
    pub column_gap: f32,
    pub row: f32,
    pub background: Option<u32>,
    pub buttons: Option<[Frame; 3]>,
    pub sizes: Sizes,
}

#[derive(Clone, Copy)]
pub(super) enum Shelves {
    Wave {
        first: Frame,
        first_step: f32,
        categories: Frame,
        category_step: f32,
        dividers: [Frame; 2],
    },
    Column(Frame),
}

#[derive(Clone, Copy)]
pub(super) struct Sizes {
    search_pad: f32,
    rail: f32,
    problem: f32,
    shelf_gap: f32,
    shelf_pad: f32,
    shelf_text: f32,
    cell_gap: f32,
    cell_pad: f32,
    cell_text: f32,
    star: f32,
    pub(super) sketch: (f32, f32),
    category: Option<f32>,
}

impl Sizes {
    pub(super) const WAVE: Self = Self {
        search_pad: 9.,
        rail: 10.,
        problem: 0.,
        shelf_gap: 9.,
        shelf_pad: 12.,
        shelf_text: 13.,
        cell_gap: 8.,
        cell_pad: 5.,
        cell_text: 13.,
        star: 14.,
        sketch: (40., 14.),
        category: Some(56.),
    };
    pub(super) const BELOW: Self = Self {
        search_pad: 6.,
        rail: 8.,
        problem: 20.,
        shelf_gap: 5.,
        shelf_pad: 6.,
        shelf_text: 11.,
        cell_gap: 4.,
        cell_pad: 4.,
        cell_text: 12.,
        star: 16.,
        sketch: (82., 21.),
        category: None,
    };
    /// In the narrow list of a large window.
    pub(super) const RIGHT: Self = Self {
        sketch: (40., 21.),
        ..Self::BELOW
    };
}

impl Places {
    fn column_width(self) -> f32 {
        (self.list.2 - self.column_gap * (self.columns - 1) as f32) / self.columns as f32
    }

    fn depth(self, count: usize) -> usize {
        count.div_ceil(self.columns)
    }
}

#[derive(Clone, Copy)]
pub(super) struct FormPlaces {
    title: Frame,
    name: Frame,
    category: Frame,
    problem: Frame,
    ok: Frame,
    cancel: Frame,
    background: Option<u32>,
}

impl FormPlaces {
    pub(super) const WAVE: Self = Self {
        title: (16., 11., 560., 18.),
        name: (16., 38., 300., 24.),
        category: (330., 38., 140., 24.),
        problem: (16., 70., 560., 34.),
        ok: (596., 29., 90., 24.),
        cancel: (596., 59., 90., 24.),
        background: None,
    };

    fn family(width: f32, background: u32, categories: bool) -> Self {
        let right = width - 104.;
        let title_width = right - 16.;
        let problem_top = if categories { 102. } else { 70. };
        Self {
            title: (8., 11., title_width, 18.),
            name: (8., 38., (width - 120.).min(300.), 24.),
            category: (8., 70., 140., 24.),
            problem: (8., problem_top, title_width, 34.),
            ok: (right, 29., 96., 24.),
            cancel: (right, 59., 96., 24.),
            background: Some(background),
        }
    }
}

/// What the list has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Shelf {
    #[default]
    All,
    Favorites,
    /// Those that somebody has saved here.
    Own,
    /// A place in the categories of this device.
    Category(&'static str),
}

pub(super) fn shelves(device: Face, all: &[Listed]) -> Vec<Shelf> {
    let categories = device.categories();
    let groups: &[_] = if categories.is_empty() {
        &GROUPS
    } else {
        categories
    };
    let wave = device == Face::Instrument(Instrument::WaveSynth);
    let mut shelves = vec![Shelf::All, Shelf::Favorites, Shelf::Own];
    shelves.extend(
        groups
            .iter()
            .copied()
            .filter(|group| wave || all.iter().any(|it| it.preset.category() == *group))
            .map(Shelf::Category),
    );
    shelves
}

impl Shelf {
    fn has(self, preset: &InstrumentPreset) -> bool {
        match self {
            Self::All => true,
            Self::Favorites => preset.is_starred,
            Self::Own => preset.is_own(),
            Self::Category(name) => name == preset.category(),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::All => t!("All"),
            Self::Favorites => t!("Favorites"),
            Self::Own => t!("My Presets"),
            Self::Category(name) => category_name(name),
        }
    }

    fn id(self) -> String {
        match self {
            Self::All => "shelf-all".into(),
            Self::Favorites => "shelf-favorites".into(),
            Self::Own => "shelf-own".into(),
            Self::Category(name) => format!("shelf-{name}"),
        }
    }
}

/// Such as “Bass”, which is an instrument here and no tone control.
pub(super) fn category_name(english: &'static str) -> &'static str {
    match english {
        "Vocals" => t!("Vocals" as category),
        "Drums" => t!("Drums" as category),
        "Guitar" => t!("Guitar" as category),
        "Mix" => t!("Mix" as category),
        "Bass" => t!("Bass" as category),
        "Lead" => t!("Lead" as category),
        "Pad" => t!("Pad" as category),
        "Keys" => t!("Keys" as category),
        "Pluck" => t!("Pluck" as category),
        "Strings" => t!("Strings" as category),
        "Brass" => t!("Brass" as category),
        "Bell" => t!("Bell" as category),
        "FX" => t!("FX" as category),
        "Other" => t!("Other" as category),
        _ => words::text("category", english),
    }
}

/// What the page has beside the presets, while it is open.
#[derive(Default)]
pub(super) struct Browser {
    search: Option<Field>,
    /// Whether what somebody types now goes there.
    is_searching: bool,
    search_by_key: bool,
    open: bool,
    form: Option<Form>,
    /// The preset whose menu was opened last, and the lines of that menu. They stay, whatever
    /// happens to the list below it.
    asked: (String, Vec<Command>),
    /// Why something did not happen.
    problem: Option<String>,
    scroll: UniformListScrollHandle,
    rail: widgets::Rail,
    shelf_scroll: ScrollHandle,
    shelf_rail: widgets::Rail,
}

impl Browser {
    /// Where somebody types.
    fn field(&self, w: &Window, cx: &App) -> Option<&Field> {
        let form = self.form.as_ref().map(|form| &form.name);
        let mut fields = [form, self.search.as_ref()].into_iter().flatten();
        fields.find(|field| field.field.focus_handle(cx).is_focused(w))
    }

    /// How many lines the menu of a preset has.
    pub(super) fn count_commands(&self) -> usize {
        self.asked.1.len()
    }

    /// Before each picture.
    pub(super) fn look(&mut self, w: &Window, cx: &App) {
        let search = self.search.as_ref();
        self.is_searching = search.is_some_and(|it| it.field.focus_handle(cx).is_focused(w));
        self.search_by_key = self.is_searching && w.last_input_was_keyboard();
    }

    pub(super) fn search_focus(&self, cx: &App) -> Option<gpui::FocusHandle> {
        let search = self.search.as_ref()?;
        Some(search.field.focus_handle(cx))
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

/// A preset that somebody has chosen and that the window does not have yet.
pub(super) struct Coming {
    name: String,
    /// While its tables are made. Without them the song has been asked.
    pub(super) tables: Option<gpui::Task<()>>,
    /// Somebody has closed the browser with it.
    pub(super) is_kept: bool,
}

impl Coming {
    pub(super) fn new(name: &str, tables: Option<gpui::Task<()>>) -> Self {
        Self {
            name: name.into(),
            tables,
            is_kept: false,
        }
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

/// Those of our own presets are translated, and what a person has written is not. The Wave Synth
/// has its names in English everywhere.
pub(super) fn name_and_use(preset: &InstrumentPreset) -> (&str, &str) {
    let (name, good_for) = (preset.name.as_str(), preset.good_for());
    if preset.is_own() || preset.device == Face::Instrument(Instrument::WaveSynth) {
        return (name, good_for);
    }
    (
        words::found("preset", name).unwrap_or(name),
        words::found("", good_for).unwrap_or(good_for),
    )
}

/// How a word of a search is compared.
pub(super) fn is_found(preset: &InstrumentPreset, words: &str) -> bool {
    let (name, good_for) = name_and_use(preset);
    let category = category_name(preset.category());
    preset.is_found(words, &format!("{category} {name} {good_for}"))
}

impl Panels {
    /// What has become of a sound that somebody saves. The form stays until it is a file.
    pub fn saved(
        &self,
        slot: u128,
        result: Result<(), String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = self.get(slot) {
            view.panel.update(cx, |panel, cx| {
                panel.browser.problem = result.err().map(|why| words::say(&why));
                if panel.browser.problem.is_none() {
                    panel.close_form(w, cx);
                }
                cx.notify();
            });
        }
    }
}

impl Panel {
    pub(super) fn preset_list(&self, cx: &App) -> List {
        self.catalog
            .as_ref()
            .map_or_else(List::default, |list| list.read(cx).clone())
    }

    pub(super) fn is_browsing(&self) -> bool {
        self.browser.open
    }

    fn places(&self, w: &Window) -> Places {
        self.layout(w).map_or(wave::PLACES, Layout::preset_places)
    }

    /// The one that the slot has, and whether somebody has changed the sound since.
    pub(super) fn loaded(&self, all: &[Listed]) -> Option<(usize, bool)> {
        preset_there(all, &self.data.sound)
    }

    /// The places of those that the list shows, in its order.
    fn shown(&self, all: &[Listed], cx: &App) -> Vec<usize> {
        let words = self.browser.search.as_ref().map(|field| field.text(cx));
        let words = words.unwrap_or_default();
        let is_shown = |it: &Listed| self.shelf.has(&it.preset) && is_found(&it.preset, &words);
        (0..all.len()).filter(|n| is_shown(&all[*n])).collect()
    }

    /// Opens the page. A search can begin at once.
    pub(super) fn browse(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        library::read(self.data.effect, cx);
        if self.is_wave() {
            self.open_wave_presets(cx);
        } else {
            if matches!(self.shelf, Shelf::Category(_)) {
                self.catalog_changed(&self.preset_list(cx), cx);
            }
            self.finish_preset_gesture(cx);
            self.close_card(true, cx);
            self.close_lists(cx);
        }
        self.browser.open = true;
        self.follow_family(cx);
        self.check_waiting(cx);
        self.use_search_field(w, cx);
        self.scroll_to_loaded(w, cx);
    }

    /// From any page.
    pub(super) fn search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.is_wave()
            && let Some(form) = &self.browser.form
        {
            form.name.field.focus_handle(cx).focus(w, cx);
            return;
        }
        if self.is_browsing() {
            self.use_search_field(w, cx);
        } else {
            self.browse(w, cx);
        }
    }

    pub(super) fn should_keep_preset(&self) -> bool {
        self.data.is_tried || (self.is_browsing() && self.loading.is_some())
    }

    /// Keep what already sounds and stop waiting for any other choice.
    pub(super) fn keep_preset(&mut self, cx: &mut Context<Self>) {
        if self.should_keep_preset() {
            cx.emit(PanelEvent::KeepTried {
                slot: self.data.slot,
            });
            self.loading = None;
        }
    }

    /// Whether the tables of a chosen preset are still being made.
    pub(super) fn is_coming(&self) -> bool {
        self.loading.as_ref().is_some_and(|it| it.tables.is_some())
    }

    /// Whether the song has been asked for a preset and the window does not know the answer. It
    /// still has the name of the one before.
    fn is_asked(&self) -> bool {
        self.loading.is_some() && !self.is_coming()
    }

    /// Keeps the sound for somebody who goes on elsewhere. One that is still to come is not lost.
    pub(super) fn settle_preset(&mut self, cx: &mut Context<Self>) {
        if !self.is_coming() {
            self.keep_preset(cx);
        }
    }

    pub(super) fn reset_browser(&mut self, cx: &mut Context<Self>) {
        if self.is_browsing() {
            self.settle_preset(cx);
            if let Some(coming) = &mut self.loading {
                coming.is_kept = true;
            }
        }
        self.browser = Browser::default();
    }

    fn accept_presets(&mut self, cx: &mut Context<Self>) {
        if self.is_wave() {
            self.close_wave_presets(cx);
        } else {
            self.reset_browser(cx);
            self.menu = None;
            self.reveal.want(None);
            self.follow_family(cx);
            cx.notify();
        }
    }

    pub(super) fn leave_presets(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.is_browsing() {
            return false;
        }
        if !self.cancel_presets(cx) {
            self.accept_presets(cx);
        }
        true
    }

    fn use_search_field(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.browser.search.is_none() {
            let field = cx.new(|cx| TextField::new(t!("Search Presets"), cx).bare().tab_stop());
            let events = cx.subscribe_in(&field, w, |p, _, event, w, cx| match event {
                TextFieldEvent::Changed => {
                    p.browser.problem = None;
                    p.browser.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
                TextFieldEvent::Confirmed => p.use_search(w, cx),
                // A list or a pull is given up before the browser.
                TextFieldEvent::Cancelled => {
                    p.escape(cx);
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

    /// Return in the search tries the first match, or keeps the current sound and closes
    /// the browser if it already matches.
    fn use_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let all = self.preset_list(cx);
        let shown = self.shown(&all, cx);
        let is_ready = |n: usize| all[n].preset.sound().is_ok();
        let loaded = self.loaded(&all).map(|(n, _)| n);
        if loaded.is_some_and(|n| is_ready(n) && shown.contains(&n)) {
            return self.accept_presets(cx);
        }
        // One that cannot be read says why, if there is no other.
        if let Some(first) = shown.iter().find(|n| is_ready(**n)).or(shown.first()) {
            self.load_preset(&all[*first].preset, false, w, cx);
            self.browser.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    /// The keys go back to the song, so Space can play it.
    fn load_preset(
        &mut self,
        preset: &InstrumentPreset,
        revert: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.loading = None;
        self.browser.problem = None;
        if let Err(why) = preset.sound() {
            self.complain(why, cx);
        } else {
            let slot = self.data.slot;
            let boxed = Box::new(preset.clone());
            let event = if self.is_browsing() && !revert {
                PanelEvent::TryPreset {
                    slot,
                    preset: Some(boxed),
                }
            } else {
                PanelEvent::LoadPreset {
                    slot,
                    preset: boxed,
                }
            };
            self.finish_preset_gesture(cx);
            if self.is_wave() {
                self.prepare_wave_preset(preset, event, cx);
            } else {
                cx.emit(event);
                self.loading = Some(Coming::new(&preset.name, None));
            }
        }
        self.stop_typing(w, cx);
        cx.notify();
    }

    fn stop_typing(&self, w: &mut Window, cx: &mut App) {
        if self.browser.field(w, cx).is_some() {
            w.blur(cx);
        }
    }

    /// The list goes on with the arrows and Return.
    pub(super) fn stop_searching(&self, w: &mut Window, cx: &mut App) {
        if self.browser.form.is_none() {
            self.stop_typing(w, cx);
        }
    }

    /// Another window is in the hand now.
    pub(super) fn give_up_keys(&self, w: &mut Window, cx: &mut Context<Self>) {
        for set in self.sets() {
            set.update(cx, |p, cx| {
                p.leave(w, cx);
                cx.notify();
            });
        }
        // Tab may have come from the search.
        self.stop_typing(w, cx);
    }

    /// Loads the next one of those that are shown, or the one before.
    pub(super) fn step(&mut self, back: bool, w: &mut Window, cx: &mut Context<Self>) {
        let all = self.preset_list(cx);
        let shown = self.shown(&all, cx);
        let presets = shown.iter().map(|n| &all[*n].preset);
        let coming = self.loading.as_ref().map(|coming| &coming.name);
        let now = coming.unwrap_or_else(|| self.name_there(&all));
        let next = next_to(presets, now, back);
        if let Some(next) = next {
            self.load_preset(next, false, w, cx);
            self.reveal.want(Some(format!("preset-{}", next.name)));
            let is_next = |n: &usize| all[*n].preset.name == next.name;
            if let Some(place) = shown.iter().position(is_next) {
                self.scroll_to(place, shown.len(), w);
            }
        }
    }

    /// They go down the first column and then down the second.
    fn scroll_to(&self, place: usize, count: usize, w: &Window) {
        let row = place % self.places(w).depth(count).max(1);
        let scroll = &self.browser.scroll;
        scroll.scroll_to_item(row, ScrollStrategy::Nearest);
    }

    fn scroll_to_loaded(&self, w: &Window, cx: &App) {
        let all = self.preset_list(cx);
        let shown = self.shown(&all, cx);
        let loaded = self.loaded(&all).map(|(n, _)| n);
        let place = shown.iter().position(|n| Some(*n) == loaded);
        if let Some(place) = place {
            self.scroll_to(place, shown.len(), w);
        }
    }

    /// The search gets the keys back that the form had.
    fn close_form(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let was_open = self.browser.form.take().is_some();
        if was_open && self.is_browsing() && !self.is_wave() {
            self.use_search_field(w, cx);
        }
    }

    /// What Escape does on the page: it closes the form, or brings back the sound that was there
    /// before somebody tried others. Returns false if there is no form.
    fn cancel_presets(&mut self, cx: &mut Context<Self>) -> bool {
        if self.browser.form.take().is_some() {
            self.browser.problem = None;
            cx.notify();
            return true;
        }
        let was_loading = self.loading.take_if(|coming| !coming.is_kept).is_some();
        // The one that somebody has kept takes the place of the trial as soon as it is ready.
        let is_kept = self.loading.is_some();
        if (self.data.is_tried && !is_kept) || was_loading {
            cx.emit(PanelEvent::TryPreset {
                slot: self.data.slot,
                preset: None,
            });
        }
        self.browser.open = false;
        false
    }

    /// The form takes the place of everything that Tab could reach below it, so Tab stays there.
    /// Returns false without a form.
    pub(super) fn tab_in_form(
        &mut self,
        back: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(form) = &self.browser.form else {
            return false;
        };
        let name = form.name.field.focus_handle(cx);
        let search = self.browser.search_focus(cx);
        let keys = &["preset-category", "preset-ok", "preset-cancel"];
        self.parameters.update(cx, |params, cx| {
            params.tab_in_form(&name, keys, search, back, w, cx);
        });
        true
    }

    /// Returns false for a key that does nothing here.
    pub(super) fn preset_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.browser.is_searching && !self.browser.search_by_key && w.last_input_was_keyboard() {
            cx.notify();
        }
        let key = &event.keystroke;
        let is_typing = self.browser.field(w, cx).is_some();
        if cfg!(target_os = "macos")
            && key.key == "enter"
            && key.modifiers.control
            && !key.modifiers.platform
            && !key.modifiers.shift
        {
            // As in lists of the Mac, the menu of what is chosen.
            let all = self.preset_list(cx);
            if let Some((n, _)) = self.loaded(&all) {
                let place = self.shown(&all, cx).iter().position(|it| *it == n);
                let at = self.below(place.unwrap_or(0), &all, w, cx);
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
                        let count = self.data.effect.categories().len();
                        if count > 0 {
                            let step = if back { count - 1 } else { 1 };
                            form.category = (form.category + step) % count;
                            cx.notify();
                        }
                    }
                    None => self.step(back, w, cx),
                }
            }
            "left" | "right" if !is_typing && self.browser.form.is_some() => {}
            "left" | "right" if !is_typing => {
                let shelves = shelves(self.data.effect, &self.preset_list(cx));
                let now = shelves.iter().position(|it| *it == self.shelf);
                let step = if key.key == "left" {
                    shelves.len() - 1
                } else {
                    1
                };
                let next = (now.unwrap_or(0) + step) % shelves.len();
                self.open_shelf(shelves[next], cx);
                if !self.is_wave() {
                    self.browser.shelf_scroll.scroll_to_item(next);
                }
            }
            "enter" if !is_typing && !widgets::is_held(event, cx) => {
                if self.browser.form.is_some() {
                    self.confirm_form(w, cx);
                } else {
                    self.accept_presets(cx);
                }
            }
            _ => return false,
        }
        true
    }

    fn open_shelf(&mut self, shelf: Shelf, cx: &mut Context<Self>) {
        self.shelf = shelf;
        self.browser.problem = None;
        self.browser.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    pub(super) fn catalog_changed(&mut self, all: &[Listed], cx: &mut Context<Self>) {
        if matches!(self.shelf, Shelf::Category(_))
            && !self.is_wave()
            && !all.iter().any(|it| self.shelf.has(&it.preset))
        {
            self.open_shelf(Shelf::All, cx);
            self.browser.shelf_scroll.scroll_to_item(0);
        } else {
            cx.notify();
        }
    }

    // ---- save and change ---------------------------------------------------

    /// Changes the files, and says what went wrong.
    fn change_files(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&InstrumentPresets) -> Result<(), SessionError>,
    ) -> bool {
        let Some(files) = library::files(cx) else {
            return false;
        };
        let problem = change(&files).err().map(|why| why.to_string());
        library::read(self.data.effect, cx);
        cx.notify();
        let is_done = problem.is_none();
        if self.is_browsing() {
            self.browser.problem = problem.map(|why| words::say(&why));
        } else if let Some(why) = problem {
            cx.emit(PanelEvent::Complain(why));
        }
        is_done
    }

    fn star(&mut self, name: &str, on: bool, cx: &mut Context<Self>) {
        let device = self.data.effect;
        self.change_files(cx, |files| files.star(device, name, on));
    }

    /// Writes the sound into the own one that is loaded. Any other needs a name.
    pub(super) fn save(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.is_asked() {
            return;
        }
        let all = self.preset_list(cx);
        let loaded = self.loaded(&all).map(|(n, _)| &all[n].preset);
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
        self.loading = None;
        cx.emit(PanelEvent::SavePreset {
            slot: self.data.slot,
            name,
            category,
            replace,
        });
    }

    /// Asks for the name of the sound, or for another one of the preset `old`.
    pub(super) fn open_form(
        &mut self,
        old: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let all = self.preset_list(cx);
        let loaded = self.loaded(&all).map(|(n, _)| &all[n].preset);
        let category = loaded.map(InstrumentPreset::category);
        let categories = self.data.effect.categories();
        let category = categories.iter().position(|it| Some(*it) == category);
        let name = old.clone().unwrap_or_else(|| self.name_there(&all).clone());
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
                if !p.is_wave() {
                    p.use_search_field(w, cx);
                }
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
            category: category.unwrap_or(categories.len().saturating_sub(1)),
        });
        cx.notify();
    }

    fn confirm_form(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(form), Some(files)) = (&self.browser.form, library::files(cx)) else {
            return;
        };
        form.name.field.focus_handle(cx).focus(w, cx);
        let category = self
            .data
            .effect
            .categories()
            .get(form.category)
            .copied()
            .unwrap_or("");
        let old = form.old.clone();
        let name = match checked(&form.name.text(cx)) {
            Ok(name) => name,
            Err(why) => return self.complain(why, cx),
        };
        if let Some(old) = old {
            let device = self.data.effect;
            let all = self.preset_list(cx);
            let was_loaded = self
                .loaded(&all)
                .is_some_and(|(n, _)| all[n].preset.name == old);
            let is_done =
                self.change_files(cx, |files| files.rename(device, &old, &name).map(drop));
            if is_done {
                self.close_form(w, cx);
                if was_loaded {
                    let slot = self.data.slot;
                    // To rename a file is no choice of its sound, so the trial goes on.
                    let renamed = self.data.is_tried.then(|| files.named(device, &name).ok());
                    cx.emit(match renamed.flatten() {
                        Some(preset) => PanelEvent::TryPreset {
                            slot,
                            preset: Some(Box::new(preset)),
                        },
                        None => PanelEvent::NamePreset { slot, name },
                    });
                }
            }
            return;
        }
        let Some(there) = files.in_the_way(self.data.effect, &name) else {
            return self.save_as(name, category, false, cx);
        };
        if let Err(why) = there.sound() {
            return self.complain(why, cx);
        }
        let field = form.name.field.downgrade();
        let question = t!("Replace the preset “{name}”?", name = there.name);
        let detail = t!("Songs that use it keep their sound.");
        let buttons = &[n!("Replace"), n!("Cancel")];
        let answer = ask(&question, Some(detail), buttons, w, cx);
        cx.spawn(async move |this, cx| {
            if answer.await == Some(0) {
                this.update(cx, |p, cx| {
                    if let Some(form) = &p.browser.form
                        && field.upgrade().as_ref() == Some(&form.name.field)
                    {
                        p.save_as(name, category, true, cx);
                    }
                })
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
                    let device = p.data.effect;
                    p.change_files(cx, |files| files.delete(device, &name, crate::macos::trash));
                };
                this.update(cx, trash).ok();
            }
        })
        .detach();
    }

    // ---- the menus ---------------------------------------------------------

    /// What can be done with a preset.
    fn commands(&self, preset: &InstrumentPreset, cx: &App) -> Vec<Command> {
        let all = self.preset_list(cx);
        let loaded = self.loaded(&all);
        let loaded = loaded.filter(|(n, _)| all[*n].preset.name == preset.name);
        let is_edited = loaded.is_some_and(|(_, is_edited)| is_edited);
        let is_own = preset.is_own();
        let mut all = vec![Command::Star(!preset.is_starred)];
        all.extend((is_own && is_edited).then_some(Command::Save));
        all.extend(loaded.map(|_| Command::SaveAs));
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
        let all = self.preset_list(cx);
        let mut presets = all.iter().map(|it| &it.preset);
        let Some(preset) = presets.find(|it| it.name == name) else {
            return;
        };
        let command = commands.get(item).copied();
        match command.filter(|it| self.commands(preset, cx).contains(it)) {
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
    pub(super) fn preset_selection_menu(&mut self, w: &Window, cx: &mut Context<Self>) -> bool {
        if !self.is_browsing() {
            return false;
        }
        let all = self.preset_list(cx);
        if let Some((n, _)) = self.loaded(&all) {
            let place = self.shown(&all, cx).iter().position(|it| *it == n);
            let at = self.below(place.unwrap_or(0), &all, w, cx);
            let list = self.browser.scroll.0.borrow().base_handle.bounds();
            // A panel that is higher than the window can have scrolled, and the list with it.
            let Places {
                whole,
                list: at_list,
                ..
            } = self.places(w);
            let origin = list.origin - point(px(whole.0 + at_list.0), px(whole.1 + at_list.1));
            let viewport = gpui::Bounds::new(Pos::default(), w.viewport_size());
            let at = crate::app_menu::menu_position(at + origin, list.intersect(&viewport));
            self.open_preset_menu(&all[n].preset, at - origin, cx);
            self.show_mark();
        }
        true
    }

    fn open_preset_menu(&mut self, preset: &InstrumentPreset, at: Pos, cx: &mut Context<Self>) {
        self.browser.asked = (preset.name.clone(), self.commands(preset, cx));
        self.open_menu(Of::Preset(at), Some(0), cx);
    }

    /// Below a row, in panel coordinates.
    fn below(&self, place: usize, all: &[Listed], w: &Window, cx: &App) -> Pos {
        let places = self.places(w);
        let deep = places.depth(self.shown(all, cx).len()).max(1);
        let scrolled = self.browser.scroll.0.borrow().base_handle.offset().y;
        let (column, row) = (place / deep, place % deep);
        let step = places.column_width() + places.column_gap;
        let x = places.whole.0 + places.list.0 + step * column as f32 + 34.;
        let y = places.whole.1 + places.list.1 + places.row * (row + 1) as f32;
        point(px(x), px(y) + scrolled)
    }

    fn preset_menus(&self, extent: (f32, f32), cx: &Context<Self>) -> Option<gpui::Deferred> {
        const ITEM: f32 = 26.;
        let menu = self.menu.as_ref()?;
        let (names, at, wide): (Vec<String>, _, _) = match menu.of {
            Of::Preset(at) => {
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
            Of::Category(at) => {
                let names = self
                    .data
                    .effect
                    .categories()
                    .iter()
                    .map(|&name| category_name(name).into());
                (names.collect(), at, 140.)
            }
            _ => return None,
        };
        let high = ITEM * names.len() as f32 + 11.;
        let x = f32::from(at.x).min(extent.0 - wide - 12.);
        let y = f32::from(at.y).min(extent.1 - high - 8.);
        let lines = names.into_iter().enumerate().map(|(n, name)| {
            let line = self.menu_line(format!("item-{n}"), name.clone(), n, cx);
            let line = menu.keys.line(n, line.child(name));
            area(5., 5. + ITEM * n as f32, wide - 12., ITEM - 1.).child(line)
        });
        let frame = (x, y, wide, high);
        Some(gpui::deferred(self.menu_box(frame, cx).children(lines)))
    }

    // ---- drawing -----------------------------------------------------------

    /// The name in English, as the files and the song have it.
    fn name_there<'a>(&'a self, all: &'a [Listed]) -> &'a String {
        let loaded = self.loaded(all).map(|(n, _)| &all[n].preset.name);
        loaded.unwrap_or(&self.data.sound.name)
    }

    /// The name of the sound and whether somebody has changed it since.
    pub(super) fn sound_name(&self, all: &[Listed]) -> (String, bool) {
        let sound = &self.data.sound;
        if let Some((n, is_edited)) = self.loaded(all) {
            let (name, _) = name_and_use(&all[n].preset);
            return (name.into(), is_edited);
        }
        if !sound.name.is_empty() {
            return (sound.name.clone(), false);
        }
        if self.is_wave() {
            return (t!("Presets").into(), false);
        }
        let default = InstrumentPreset::default_of(self.data.effect);
        (t!("Default").into(), default.differs_from(sound))
    }

    /// The same for a screen reader.
    pub(super) fn sound_said(&self, all: &[Listed]) -> String {
        match self.sound_name(all) {
            (name, true) => format!("{name} {}", t!("(Edited)")),
            (name, false) => name,
        }
    }

    pub(super) fn star_of(
        &self,
        preset: &InstrumentPreset,
        size: f32,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (name, on) = (preset.name.clone(), preset.is_starred);
        let panel = cx.weak_entity();
        let toggle = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            let star = |p: &mut Self, cx: &mut Context<Self>| p.star(&name, !on, cx);
            panel.update(cx, star).ok();
        };
        let ink = (self.has_look() && on).then(|| look::signal(!self.data.bypassed, look::GOLD));
        let (said, _) = name_and_use(preset);
        crate::favorites::star(said, on, true, size, "preset".into(), ink, toggle)
    }

    fn preset_buttons(&self, frames: [Frame; 3], all: &[Listed], cx: &Context<Self>) -> [Div; 3] {
        let loaded = self.loaded(all).map(|(n, _)| &all[n].preset);
        let edited = self.edited_preset(all);
        let revert_tip = t!("Change the sound of a loaded preset to use Revert.");
        let save_tip = if loaded.is_some_and(|preset| !preset.is_own()) {
            t!("Save As… keeps a copy.")
        } else {
            t!("Change a preset of your own to use Save.")
        };
        let press = |frame: Frame,
                     id: &'static str,
                     label: &'static str,
                     disabled: Option<&'static str>,
                     does: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let face = match disabled {
                Some(_) => look::closed_button(),
                None => look::plain_button(false, false),
            };
            let face = face.font_weight(FontWeight::SEMIBOLD).child(label);
            let face = named(face, id.into(), label);
            let face = if let Some(tip) = disabled {
                face.aria_description(tip).tooltip(widgets::tip(tip))
            } else {
                self.pressed(face, id, cx, move |p, _, w, cx| does(p, w, cx))
            };
            placed(frame).child(face)
        };
        let [revert, save, save_as] = frames;
        [
            press(
                revert,
                "preset-revert",
                t!("Revert"),
                edited.is_none().then_some(revert_tip),
                |p, w, cx| {
                    if p.is_asked() {
                        return;
                    }
                    let all = p.preset_list(cx);
                    if let Some(preset) = p.edited_preset(&all) {
                        p.load_preset(preset, true, w, cx);
                    }
                },
            ),
            press(
                save,
                "preset-save",
                t!("Save"),
                (!edited.is_some_and(InstrumentPreset::is_own)).then_some(save_tip),
                |p, w, cx| {
                    let all = p.preset_list(cx);
                    if p.edited_preset(&all).is_some_and(InstrumentPreset::is_own) {
                        p.save(w, cx);
                    }
                },
            ),
            press(
                save_as,
                "preset-save-as",
                t!("Save As…"),
                None,
                |p, w, cx| p.open_form(None, w, cx),
            ),
        ]
    }

    /// The shared browser, with its device's frames.
    pub(super) fn preset_page(
        &self,
        body: Div,
        places: Places,
        extent: (f32, f32),
        cx: &Context<Self>,
    ) -> Div {
        if let Some(background) = places.background {
            let categories = !self.data.effect.categories().is_empty();
            let form = FormPlaces::family(places.whole.2, background, categories);
            if let Some(form) = self.preset_form(places.whole, form, cx) {
                return body.child(form).children(self.preset_menus(extent, cx));
            }
        }
        let all = self.preset_list(cx);
        let shown = self.shown(&all, cx);
        let problem = self
            .browser
            .problem
            .clone()
            .filter(|_| self.browser.form.is_none());
        let buttons = places
            .buttons
            .map(|frames| self.preset_buttons(frames, &all, cx));
        let search = self.browser.search.as_ref().map(|search| {
            let color = if self.browser.is_searching {
                theme::text_dim()
            } else {
                theme::outline()
            };
            let field = div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(search.field.clone());
            let field = div()
                .size_full()
                .px(px(places.sizes.search_pad))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(color)
                .bg(theme::lcd())
                .child(icon(Icon::Search, 16., theme::text_dim()))
                .child(field);
            placed(places.search)
                .id("preset-search-frame")
                .debug_selector(|| "search-presets".into())
                .capture_key_down(cx.listener(|_, _, _, cx| cx.notify()))
                .capture_any_mouse_down(cx.listener(|_, _, _, cx| cx.notify()))
                .child(field)
                .when(self.browser.search_by_key, |search| {
                    // An overlay leaves the text and icon in the same place.
                    search.child(
                        placed((0., 0., places.search.2, places.search.3))
                            .rounded(px(6.))
                            .border_2()
                            .border_color(theme::text())
                            .debug_selector(|| "preset-search-ring".into()),
                    )
                })
        });
        let (x, y, wide, high) = places.list;
        let list_height = high - problem.as_ref().map_or(0., |_| places.sizes.problem);
        let nothing = shown.is_empty().then(|| {
            let has_words = self
                .browser
                .search
                .as_ref()
                .is_some_and(|search| !search.text(cx).trim().is_empty());
            let text = match self.shelf {
                _ if has_words => t!("No matching presets"),
                Shelf::Favorites => t!("Click the star of a preset to add it here."),
                Shelf::Own => t!("What you save with Save As… is here."),
                _ => t!("No matching presets"),
            };
            area(x, y + 40., wide, 20.)
                .text_center()
                .text_color(theme::text_dim())
                .child(text)
        });
        let rows = cx.processor(move |p, range: std::ops::Range<usize>, _, cx| {
            let all = p.preset_list(cx);
            let shown = p.shown(&all, cx);
            let depth = places.depth(shown.len());
            let width = places.column_width();
            let loaded = p.loaded(&all).map(|(n, _)| n);
            range
                .map(|row| {
                    let cells = (0..places.columns).filter_map(|column| {
                        let n = *shown.get(row + depth * column).filter(|_| row < depth)?;
                        let mark = p.reveal.mark(&format!("preset-{}", all[n].preset.name));
                        let x = (width + places.column_gap) * column as f32;
                        let cell = area(x, 0., width, places.row);
                        Some(
                            cell.child(p.preset_line(n, &all[n], loaded == Some(n), places, cx))
                                .children(mark),
                        )
                    });
                    div().relative().w_full().h(px(places.row)).children(cells)
                })
                .collect::<Vec<_>>()
        });
        let count = places.depth(shown.len());
        let list = uniform_list("presets", count, rows).track_scroll(&self.browser.scroll);
        let list = area(x, y, wide, list_height).child(list.size_full());
        let rail = self
            .browser
            .rail
            .draw(&self.browser.scroll.0.borrow().base_handle);
        let rail = area(x + wide, y, places.sizes.rail, list_height)
            .child(rail.when(places.background.is_some(), |rail| rail.w(px(4.))));
        let problem = problem.map(|text| {
            area(x, y + list_height + 1., wide, 18.)
                .truncate()
                .id("preset-problem")
                .tooltip(widgets::tip(text.clone()))
                .debug_selector(|| "preset-problem".into())
                .role(gpui::Role::Note)
                .aria_label(text.clone())
                .text_color(theme::alarm())
                .child(text)
        });
        let page = card(places.whole, t!("Presets"))
            .when_some(places.background, |page, background| {
                page.bg(gpui::rgb(background)).rounded(px(7.)).occlude()
            })
            .children(self.preset_shelves(places, &all, cx))
            .children(search)
            .child(list)
            .child(rail)
            .children(nothing)
            .children(problem)
            .children(buttons.into_iter().flatten());
        body.child(page).children(self.preset_menus(extent, cx))
    }

    fn edited_preset<'a>(&self, all: &'a [Listed]) -> Option<&'a InstrumentPreset> {
        let loaded = self.loaded(all).filter(|(_, is_edited)| *is_edited);
        loaded.map(|(n, _)| &all[n].preset)
    }

    fn preset_shelves(
        &self,
        places: Places,
        all: &[Listed],
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let lines = shelves(self.data.effect, all);
        let sizes = places.sizes;
        match places.shelves {
            Shelves::Wave {
                first,
                first_step,
                categories,
                category_step,
                dividers,
            } => {
                let dividers = dividers.map(|frame| placed(frame).bg(theme::divider()));
                let lines = lines.into_iter().enumerate().map(|(n, shelf)| {
                    let mut frame = if n < 3 { first } else { categories };
                    frame.1 += if n < 3 {
                        first_step * n as f32
                    } else {
                        category_step * (n - 3) as f32
                    };
                    placed(frame).child(self.shelf(shelf, sizes, cx))
                });
                dividers
                    .into_iter()
                    .chain(lines)
                    .map(|line| line.into_any_element())
                    .collect()
            }
            Shelves::Column((left, top, wide, high)) => {
                let note = (self.data.effect == Face::Instrument(Instrument::Sampler)).then(|| {
                    area(left, top + high - 56., wide, 56.)
                        .flex()
                        .items_end()
                        .text_size(px(11.))
                        .line_height(px(14.))
                        .text_color(theme::text_dim())
                        .overflow_hidden()
                        .debug_selector(|| "sampler-preset-note".into())
                        .child(
                            div()
                                .w_full()
                                .child(t!("Presets set the knobs. Your samples stay.")),
                        )
                });
                let high = if note.is_some() { high - 60. } else { high };
                let height = 24. * lines.len() as f32;
                let scrolls = height > high;
                let row_width = if scrolls { wide - 4. } else { wide };
                let lines = lines.into_iter().map(|shelf| {
                    div()
                        .flex_none()
                        .w(px(row_width))
                        .h(px(24.))
                        .child(self.shelf(shelf, sizes, cx))
                });
                let scroll = &self.browser.shelf_scroll;
                let column = area(left, top, wide, high);
                let shelves = area(0., 0., wide, high)
                    .id("preset-shelves")
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .children(lines);
                let column = column.child(shelves).when(scrolls, |column| {
                    column.child(self.browser.shelf_rail.draw(scroll).w(px(4.)))
                });
                std::iter::once(column)
                    .chain(note)
                    .map(|element| element.into_any_element())
                    .collect()
            }
        }
    }

    pub(super) fn family_preset_row(&self, layout: Layout, w: &Window, cx: &Context<Self>) -> Div {
        let all = self.preset_list(cx);
        let (name, edited) = self.sound_name(&all);
        // It can come from the song of somebody else, and only a single line can be measured.
        let name = name.replace(['\n', '\r'], " ");
        let run = [gpui::TextRun {
            len: name.len(),
            font: gpui::Font {
                weight: FontWeight::SEMIBOLD,
                ..crate::widgets::font()
            },
            color: theme::text(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
        let size = name_size(px(layout.preset_row().2 - BESIDE_NAME), |size| {
            let line = name.clone().into();
            (w.text_system().shape_line(line, size, &run, None)).width
        });
        let on = !self.data.bypassed;
        let browsing = self.is_browsing();
        let sign = if browsing {
            Icon::ChevronUp
        } else {
            Icon::Chevron
        };
        let label = div()
            .min_w_0()
            .truncate()
            .text_size(size)
            .line_height(px(30.))
            .font_weight(FontWeight::SEMIBOLD);
        let face = div()
            .flex()
            .items_center()
            .min_w_0()
            .h_full()
            .gap(px(5.))
            .px(px(4.))
            .rounded(px(5.))
            .cursor_pointer()
            .hover(parts::lit_softly)
            .child(label.child(name.clone()))
            .child(div().flex_none().child(icon(sign, 17., theme::text())));
        let face = named(face, "preset-name".into(), self.sound_said(&all))
            .w_auto()
            .tooltip(widgets::tip(name));
        let face = self.pressed(face, "preset-name", cx, |p, _, w, cx| {
            if p.is_browsing() {
                w.blur(cx);
                p.accept_presets(cx);
            } else {
                p.browse(w, cx);
            }
        });
        let loaded = self.loaded(&all).map(|(n, _)| &all[n].preset);
        let star = centered()
            .flex_none()
            .size(px(28.))
            .children(loaded.map(|it| self.star_of(it, 20., cx)))
            .when(loaded.is_none(), |star| {
                star.child(icon(Icon::Star, 20., theme::text_dim()))
            });
        let arrow = |id: &'static str, label: &'static str, sign, back| {
            let face = look::plain_button(false, false)
                .bg(gpui::rgba(0xffffff0c))
                .child(icon(sign, 17., theme::text()));
            let face = named(face, id.into(), label).size(px(28.)).flex_none();
            self.pressed(face, id, cx, move |p, _, w, cx| p.step(back, w, cx))
        };
        let arrows = div()
            .ml(px(5.))
            .flex()
            .gap(px(2.))
            .flex_none()
            .child(arrow(
                "preset-previous",
                t!("Previous Preset"),
                Icon::ChevronLeft,
                true,
            ))
            .child(arrow(
                "preset-next",
                t!("Next Preset"),
                Icon::ChevronRight,
                false,
            ));
        placed(layout.preset_row())
            .flex()
            .items_center()
            .gap(px(4.))
            .child(face)
            .child(star)
            .child(arrows)
            .when(edited, |row| {
                row.child(
                    area(-6., 12., 6., 6.)
                        .rounded_full()
                        .bg(look::signal(on, look::GREEN))
                        .debug_selector(|| "preset-edited".into()),
                )
            })
    }

    pub(super) fn preset_form(
        &self,
        frame: Frame,
        places: FormPlaces,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let form = self.browser.form.as_ref()?;
        let (title, accept) = match &form.old {
            Some(name) => (t!("Rename {name}", name), t!("Rename")),
            None => (t!("Save Preset").into(), t!("Save")),
        };
        let categories = self.data.effect.categories();
        let category = categories
            .get(form.category)
            .filter(|_| form.old.is_none())
            .map(|&name| {
                let name = category_name(name);
                let face = look::plain_button(false, false)
                    .pl(px(18.))
                    .pr(px(10.))
                    .gap(px(8.));
                let face = face
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .child(icon(Icon::TriangleDown, 12., theme::text_dim()));
                let choose = named(face, "preset-category".into(), t!("Category"));
                let choose = choose.aria_value(name);
                let choose = self.pressed(choose, "preset-category", cx, move |p, _, _, cx| {
                    let now = p.browser.form.as_ref().map(|form| form.category);
                    let (x, y, _, height) = places.category;
                    let at = point(px(frame.0 + x), px(frame.1 + y + height));
                    p.open_menu(Of::Category(at), now, cx);
                });
                placed(places.category).child(choose)
            });
        let ok = look::plain_button(false, true).child(accept);
        let ok = named(ok, "preset-ok".into(), accept);
        let ok = self.pressed(ok, "preset-ok", cx, |p, _, w, cx| p.confirm_form(w, cx));
        let ok = placed(places.ok).child(ok);
        let text = t!("Cancel");
        let cancel = look::plain_button(false, false).child(text);
        let cancel = named(cancel, "preset-cancel".into(), text);
        let cancel = self.pressed(cancel, "preset-cancel", cx, move |p, _, w, cx| {
            p.cancel_presets(cx);
            if places.background.is_some() {
                p.use_search_field(w, cx);
            }
        });
        let cancel = placed(places.cancel).child(cancel);
        let problem = self.browser.problem.clone().map(|text| {
            placed(places.problem)
                .text_color(theme::alarm())
                .id("preset-problem")
                .debug_selector(|| "preset-problem".into())
                .role(gpui::Role::Note)
                .aria_label(text.clone())
                .child(text)
        });
        Some(
            card(frame, t!("Save Preset"))
                .when_some(places.background, |card, background| {
                    card.bg(gpui::rgb(background)).rounded(px(7.)).occlude()
                })
                .child(placed(places.title).child(heading(title).truncate()))
                .child(placed(places.name).child(form.name.field.clone()))
                .children(category)
                .children(problem)
                .child(ok)
                .child(cancel),
        )
    }

    fn shelf(&self, shelf: Shelf, sizes: Sizes, cx: &Context<Self>) -> Stateful<Div> {
        let is_open = self.shelf == shelf;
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
            .gap(px(sizes.shelf_gap))
            .px(px(sizes.shelf_pad))
            .rounded(px(5.))
            .cursor_pointer()
            .text_size(px(sizes.shelf_text))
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

    fn preset_line(
        &self,
        n: usize,
        listed: &Listed,
        is_loaded: bool,
        places: Places,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let preset = &listed.preset;
        let (name, good_for) = name_and_use(preset);
        let name = name.to_owned();
        let problem = preset.sound().err().map(|why| words::say(&why.to_string()));
        let family = places.background.is_some();
        let (color, dim) = match (is_loaded, &problem) {
            (true, _) => (gpui::rgb(0xb4e98d).into(), theme::text_dim()),
            (_, None) => (theme::text(), theme::text_dim()),
            (_, Some(_)) => (
                theme::text_dim().opacity(0.6),
                theme::text_dim().opacity(0.6),
            ),
        };
        let front = match (family, is_loaded) {
            (true, true) => gpui::rgb(0xc1f49a).into(),
            (true, false) => gpui::rgb(0xb5c2be).into(),
            (false, true) => color,
            (false, false) => dim,
        };
        let sizes = places.sizes;
        let title = div()
            .text_size(px(sizes.cell_text))
            .when(family, |title| title.font_weight(FontWeight::SEMIBOLD))
            .when(!family || preset.is_own(), |title| {
                title.min_w_0().truncate()
            })
            .when(family && !preset.is_own(), |title| {
                title.flex_none().whitespace_nowrap()
            })
            .child(name.clone());
        let folder = preset.is_own() && (!family || good_for.is_empty());
        let folder = folder.then(|| icon(Icon::Folder, if family { 11. } else { 14. }, dim));
        let check = is_loaded.then(|| icon(Icon::Check, 14., color));
        let face = div()
            .flex()
            .items_center()
            .rounded(px(5.))
            .cursor_pointer()
            .text_color(color);
        let star = self.star_of(preset, sizes.star, cx);
        let face = if family {
            let text = div()
                .min_w_0()
                .flex_1()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(title)
                .children(folder)
                .when(!good_for.is_empty(), |text| {
                    text.child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(dim)
                            .child(good_for.to_owned()),
                    )
                });
            face.pr(px(sizes.cell_pad))
                .gap(px(sizes.cell_gap))
                .child(star.size(px(24.)))
                .child(text)
                .children(check)
        } else {
            face.px(px(sizes.cell_pad))
                .gap(px(sizes.cell_gap))
                .child(star)
                .child(title)
                .children(folder)
                .children(check)
                .child(div().flex_1())
        };
        let face = face
            .child(
                div()
                    .flex_none()
                    .w(px(sizes.sketch.0))
                    .h(px(sizes.sketch.1))
                    .debug_selector(move || format!("preset-sketch-{n}"))
                    .child(listed.sketch.picture(front).size_full()),
            )
            .when_some(sizes.category, |face, width| {
                face.child(
                    div()
                        .flex_none()
                        .w(px(width))
                        .text_right()
                        .text_color(dim)
                        .child(category_name(preset.category())),
                )
            });
        let tip = match &problem {
            Some(why) => Some(why.clone()),
            None if good_for.is_empty() => family.then(|| name.clone()),
            None if family => Some(format!("{name}\n{good_for}")),
            None => Some(good_for.to_owned()),
        };
        let said = problem.or_else(|| {
            let is_shown = family && !good_for.is_empty();
            is_shown.then(|| good_for.to_owned())
        });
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
            .when_some(tip, |line, tip| line.tooltip(widgets::tip(tip)))
            .when_some(said, |line, said| line.aria_description(said))
            .on_click(cx.listener(move |p, event: &gpui::ClickEvent, w, cx| {
                if widgets::is_primary_click(event.modifiers()) {
                    p.load_preset(&wanted, false, w, cx);
                }
            }))
            .on_any_mouse_down(cx.listener(move |p, event: &MouseDownEvent, w, cx| {
                if widgets::wants_menu(event) {
                    let at = if let Some(rings) = &p.rings {
                        event.position - rings.read(cx).origin.get()
                    } else {
                        let all = p.preset_list(cx);
                        let place = p
                            .shown(&all, cx)
                            .iter()
                            .position(|&it| it == n)
                            .unwrap_or(0);
                        p.below(place, &all, w, cx)
                    };
                    p.open_preset_menu(&asked, at, cx);
                }
            }))
    }
}
