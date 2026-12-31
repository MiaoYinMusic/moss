//! The menu of a slot, and the [browser](browser) for the instrument of a new track. Only
//! the visible rows are built, even during a scan.

mod browser;

use std::{collections::BTreeSet, mem::discriminant, rc::Rc};

use gpui::{
    AnyElement, App, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter, FocusHandle,
    Focusable, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle,
    ScrollStrategy, SharedString, Size, Stateful, Subscription, UniformList,
    UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use moss_plugin_host::{Format, PluginId};
use moss_project_model::{BuiltIn, Device, MidiEffect};
use moss_project_session::{Effect, Instrument, PluginFavorites, PluginGroup, catalog_key};

use crate::commands::as_mac;
use crate::favorites::{self, FavoritesMenu, Subject};
use crate::mixer::channel_strip::{SlotData, SlotState, StripEvent};
use crate::widgets::Floating;
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::widgets::words::{self, Text};
use crate::{widgets, widgets::theme};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginChoice {
    pub key: String,
    pub name: String,
    pub vendor: String,
    pub category: String,
    pub instrument: bool,
    pub built_in: Option<Effect>,
    pub midi: Option<MidiEffect>,
    pub native: Option<Instrument>,
}

impl PluginChoice {
    pub fn comes_with_moss(&self) -> bool {
        self.built_in.is_some() || self.native.is_some() || self.midi.is_some()
    }

    /// What a search finds beside the name of Moss's own, which stays English.
    fn search_words(&self) -> &'static str {
        let name = (self.built_in.map(Effect::name))
            .or(self.native.map(Instrument::name))
            .or(self.midi.map(MidiEffect::name));
        name.map_or("", |name| words::text("search", name))
    }

    fn format(&self) -> Option<Format> {
        Some(self.key.parse::<PluginId>().ok()?.format)
    }

    /// As the window shows it.
    fn format_label(&self) -> &'static str {
        match self.format() {
            None => t!("Built-in"),
            Some(Format::AudioUnit) => t!("Audio Unit"),
            Some(format) => format.name(),
        }
    }

    /// Without the format, which the library adds if there are several with this name.
    pub fn plain_name(&self) -> &str {
        let format = self.format().map(|format| format!(" ({})", format.name()));
        (format.as_deref())
            .and_then(|format| self.name.strip_suffix(format))
            .unwrap_or(&self.name)
    }
}

#[derive(Clone, PartialEq)]
pub struct PluginCatalog {
    pub choices: Vec<PluginChoice>,
    /// Keys, most recent first. Shared by both panels.
    pub recent: Vec<String>,
    pub favorites: Rc<PluginFavorites>,
    pub scanning: Option<(usize, usize)>,
}

/// One that comes with Moss.
fn built_in(device: Device, category: Text) -> PluginChoice {
    PluginChoice {
        key: catalog_key(&device).unwrap_or_default(),
        name: device.name().into(),
        vendor: "Moss".into(),
        category: category.0.into(),
        instrument: device.is_instrument(),
        built_in: None,
        midi: None,
        native: None,
    }
}

impl Default for PluginCatalog {
    fn default() -> Self {
        let effects = Effect::ALL.iter().map(|&effect| {
            let device = Device::BuiltIn(BuiltIn {
                effect: effect.number(),
                name: effect.name().into(),
            });
            PluginChoice {
                built_in: Some(effect),
                ..built_in(device, n!("Audio FX"))
            }
        });
        let instruments = Instrument::known().iter().map(|&kind| {
            let device = Device::Instrument {
                number: kind.number(),
                name: kind.name().into(),
            };
            PluginChoice {
                native: Some(kind),
                ..built_in(device, n!("Instrument"))
            }
        });
        let midi = MidiEffect::ALL.map(|effect| PluginChoice {
            midi: Some(effect),
            ..built_in(Device::MidiFx(effect), n!("MIDI FX"))
        });
        Self {
            choices: effects.chain(instruments).chain(midi).collect(),
            recent: vec![],
            favorites: Rc::default(),
            scanning: None,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub midi: bool,
    pub track: u128,
    pub instrument: bool,
    pub position: usize,
    pub slot: Option<SlotData>,
}

/// What a plug-in is chosen for.
enum Purpose {
    Slot(Target),
    /// There is no slot yet. The key of what is chosen so far, `None` is Empty.
    NewTrack {
        chosen: Option<String>,
        /// How many the list shows at once, so that it ends inside the window.
        rows: usize,
    },
}

impl Purpose {
    fn slot(&self) -> Option<&SlotData> {
        match self {
            Self::Slot(target) => target.slot.as_ref(),
            Self::NewTrack { .. } => None,
        }
    }

    fn fits(&self, choice: &PluginChoice) -> bool {
        let (midi, instrument) = match self {
            Self::Slot(target) => (target.midi, target.instrument),
            Self::NewTrack { .. } => (false, true),
        };
        choice.instrument == instrument && choice.midi.is_some() == midi
    }

    fn row_height(&self) -> Pixels {
        match self {
            Self::Slot(_) => px(24.),
            Self::NewTrack { .. } => px(28.),
        }
    }

    /// How many rows the menu shows at once.
    fn rows_in_view(&self) -> usize {
        match self {
            Self::Slot(_) => 12,
            Self::NewTrack { rows, .. } => *rows,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Row {
    /// No instrument, for a new track.
    Empty,
    /// The headings of the favorites and of the plug-ins that come with Moss.
    Favorites,
    Moss,
    TakeOver,
    Remove,
    Bypass,
    SideChain,
    Restart,
    Category(String),
    Vendor(String),
    /// One that somebody has made.
    Group(String),
    /// Below the heading of the favorites. It can have another row further down.
    Favorite(usize),
    Plugin(usize),
}

impl Row {
    fn is_heading(&self) -> bool {
        matches!(self, Self::Favorites | Self::Moss)
    }

    fn choice<'a>(&self, catalog: &'a PluginCatalog) -> Option<&'a PluginChoice> {
        match self {
            Self::Favorite(i) | Self::Plugin(i) => Some(&catalog.choices[*i]),
            _ => None,
        }
    }

    /// In English, for the ids and the order.
    fn name<'a>(&'a self, catalog: &'a PluginCatalog) -> &'a str {
        match self {
            Self::Moss => "Moss",
            Self::Category(name) | Self::Vendor(name) | Self::Group(name) => name,
            Self::Favorite(i) | Self::Plugin(i) => &catalog.choices[*i].name,
            _ => self.words().map_or("", |words| words.0),
        }
    }

    /// As the window shows it.
    fn label<'a>(&'a self, catalog: &'a PluginCatalog) -> &'a str {
        match self {
            Self::Category(name) => category_label(name),
            Self::Vendor(name) => vendor_label(name),
            _ => (self.words()).map_or_else(|| self.name(catalog), |words| words.look_up()),
        }
    }

    /// Those with words of Moss, not with a name.
    fn words(&self) -> Option<Text> {
        Some(match self {
            Self::Empty => n!("Empty"),
            Self::Favorites => n!("Favorites"),
            Self::TakeOver => n!("Take Over"),
            Self::Remove => n!("No Plug-in"),
            Self::SideChain => n!("Side Chain"),
            Self::Bypass => n!("Bypass"),
            Self::Restart => n!("Restart"),
            _ => return None,
        })
    }
}

/// What makers of plug-ins write themselves is not among them.
const CATEGORIES: [Text; 32] = [
    n!("Analyzer"),
    n!("Audio FX"),
    n!("Audio Units"),
    n!("Channel Strip"),
    n!("Delay"),
    n!("Distortion"),
    n!("Drum"),
    n!("Drums"),
    n!("Dynamics"),
    n!("EQ"),
    n!("External"),
    n!("Filter"),
    n!("Generator"),
    n!("Guitar"),
    n!("Instrument"),
    n!("MIDI FX"),
    n!("Mastering"),
    n!("Microphone"),
    n!("Modulation"),
    n!("Multi"),
    n!("Network"),
    n!("Other"),
    n!("Piano"),
    n!("Pitch Shift"),
    n!("Restoration"),
    n!("Reverb"),
    n!("Sampler"),
    n!("Spatial"),
    n!("Synth"),
    n!("Tools"),
    n!("Up-Downmix"),
    n!("Vocals"),
];

fn category(choice: &PluginChoice) -> &str {
    if choice.category.is_empty() {
        n!("Other").0
    } else {
        &choice.category
    }
}

/// As the window shows it.
fn category_label(category: &str) -> &str {
    if category == "Bass" {
        // The instrument, and not the note below a chord.
        return t!("Bass" as category);
    }
    let known = CATEGORIES.iter().find(|known| known.0 == category);
    known.map_or(category, |known| known.look_up())
}

const NO_VENDOR: Text = n!("Unknown");

fn vendor(choice: &PluginChoice) -> &str {
    if choice.vendor.is_empty() {
        NO_VENDOR.0
    } else {
        &choice.vendor
    }
}

fn vendor_label(vendor: &str) -> &str {
    if vendor == NO_VENDOR.0 {
        NO_VENDOR.look_up()
    } else {
        vendor
    }
}

pub(crate) struct PluginMenu {
    purpose: Purpose,
    catalog: Rc<PluginCatalog>,
    field: Entity<TextField>,
    /// Gets the keys back.
    pub previous: Option<FocusHandle>,
    folder: Option<Row>,
    rows: Vec<Row>,
    selected: usize,
    scroll: UniformListScrollHandle,
    filter_scroll: ScrollHandle,
    /// The thumb beside the list for a new track.
    rail: widgets::Rail,
    /// What the right button has opened.
    context: Option<(Point<Pixels>, Entity<FavoritesMenu>, Subscription)>,
    error: Option<String>,
}

pub(crate) struct Dismiss(pub Option<StripEvent>);
impl EventEmitter<Dismiss> for PluginMenu {}

/// The instrument for a new track, `None` is Empty. [`Dismiss`] follows.
pub(crate) struct Picked(pub Option<PluginChoice>);
impl EventEmitter<Picked> for PluginMenu {}

impl PluginMenu {
    pub fn new(
        target: Target,
        catalog: Rc<PluginCatalog>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| TextField::new(t!("Search Plug-ins"), cx));
        Self::with(Purpose::Slot(target), field, catalog, window, cx)
    }

    fn with(
        purpose: Purpose,
        field: Entity<TextField>,
        catalog: Rc<PluginCatalog>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let previous = window.focused(cx);
        field.focus_handle(cx).focus(window, cx);
        cx.subscribe_in(&field, window, |this, _, event, window, cx| match event {
            TextFieldEvent::Cancelled => this.dismiss(None, window, cx),
            TextFieldEvent::Confirmed => this.choose(this.selected, window, cx),
            TextFieldEvent::Changed => {
                // Choosing a group ends a search, too.
                if !this.field.read(cx).text().is_empty() {
                    this.folder = None;
                }
                this.refresh(cx);
            }
        })
        .detach();
        let mut menu = Self {
            purpose,
            field,
            previous,
            catalog,
            folder: None,
            rows: vec![],
            selected: 0,
            scroll: UniformListScrollHandle::default(),
            filter_scroll: ScrollHandle::default(),
            rail: Default::default(),
            context: None,
            error: None,
        };
        menu.refresh(cx);
        menu
    }

    pub fn has_keys(&self, window: &Window, cx: &App) -> bool {
        self.context.is_some() || self.field.focus_handle(cx).is_focused(window)
    }

    pub fn dismiss(&self, event: Option<StripEvent>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = &self.previous {
            previous.focus(window, cx);
        } else {
            window.blur(cx);
        }
        cx.emit(Dismiss(event));
    }

    /// Leaves the rows where they are on the screen as far as that is possible.
    pub fn set_catalog(&mut self, catalog: Rc<PluginCatalog>, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.catalog, catalog);
        let new = &self.catalog;
        // A star moves nothing before the next search or the next menu. The pointer is on
        // it, and a second click has to take it back.
        if old.choices == new.choices
            && old.recent == new.recent
            && old.favorites.groups() == new.favorites.groups()
        {
            return cx.notify();
        }
        if let Some(Row::Group(name)) = &mut self.folder {
            match new.favorites.group(name) {
                // Somebody may have changed only upper and lower case.
                Ok(group) => *name = group.name().to_owned(),
                Err(_) => {
                    self.folder = None;
                    return self.refresh(cx);
                }
            }
        }
        let before = std::mem::take(&mut self.rows);
        self.rows = self.items(&self.query(cx));
        let find = |index: usize, in_place| self.find(before.get(index)?, &old, in_place);
        let was_in_view = self.is_in_view(self.selected);
        let list = self.scroll.0.borrow().base_handle.clone();
        let mut offset = list.offset();
        let row = self.purpose.row_height();
        let top = (-offset.y / row) as usize;
        if top > 0
            && let Some((from, to)) =
                (top..before.len()).find_map(|index| Some((index, find(index, true)?)))
        {
            offset.y = (offset.y + row * from as f32 - row * to as f32).min(px(0.));
            list.set_offset(offset);
        }
        let selected = find(self.selected, true).or_else(|| find(self.selected, false));
        let selected = selected.unwrap_or(self.selected);
        if was_in_view {
            self.highlight(selected, cx);
        } else {
            self.selected = self.beside_heading(selected);
            cx.notify();
        }
    }

    /// Where a row of the `old` catalogue is now. With `in_place`, only in the same part
    /// of the menu.
    fn find(&self, row: &Row, old: &PluginCatalog, in_place: bool) -> Option<usize> {
        let key = row.choice(old).map(|choice| &choice.key);
        let group = match row {
            Row::Group(name) => self.catalog.favorites.group(name).ok(),
            _ => None,
        };
        let group = group.map(PluginGroup::name);
        self.rows.iter().position(|other| {
            let is_same = match (key, other) {
                (Some(_), _) => other.choice(&self.catalog).map(|choice| &choice.key) == key,
                (None, Row::Group(name)) => Some(name.as_str()) == group,
                (None, _) => other == row,
            };
            is_same && (!in_place || discriminant(other) == discriminant(row))
        })
    }

    fn query(&self, cx: &App) -> String {
        self.field.read(cx).text().trim().to_lowercase()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        self.rows = self.items(&query);
        if let Purpose::NewTrack { .. } = self.purpose {
            self.show_filter();
        }
        let first = self.chosen_row().filter(|_| query.is_empty());
        self.highlight(first.unwrap_or(0), cx);
    }

    fn items(&self, query: &str) -> Vec<Row> {
        if let Purpose::NewTrack { .. } = self.purpose {
            return self.instruments(query);
        }
        let mut rows = Vec::new();
        if let Some(slot) = self.purpose.slot() {
            if slot.state == SlotState::NeedsUpdate {
                if slot.locked_by.is_none() {
                    rows.push(Row::Remove)
                }
                return rows;
            }
            if slot.locked_by.is_some() {
                rows.push(Row::TakeOver);
                // It runs here if it is on a bus.
                if matches!(slot.state, SlotState::Crashed(_)) {
                    rows.push(Row::Restart);
                }
                // Everybody can skip or remove an effect, but not edit it.
                if !slot.instrument && !slot.midi {
                    rows.extend([Row::Bypass, Row::Remove]);
                }
                return rows;
            }
            if query.is_empty() && self.folder.is_none() {
                if matches!(slot.state, SlotState::Crashed(_)) {
                    rows.push(Row::Restart);
                }
                rows.extend([Row::Bypass, Row::Remove]);
                if slot.can_key {
                    rows.push(Row::SideChain);
                }
            }
        }
        let choices = self.catalog.choices.iter().enumerate();
        let choices = choices.filter(|(_, p)| self.purpose.fits(p));
        let favorites = &self.catalog.favorites;
        let is_starred = |p: &PluginChoice| favorites.is_starred(&p.key);
        if let Some(Row::Group(name)) = &self.folder {
            let group = favorites.group(name).ok();
            let found = choices.filter(|(_, p)| group.is_some_and(|g| g.contains(&p.key)));
            return by_name(found).map(Row::Plugin).collect();
        }
        if self.folder.is_none() {
            let found = choices.clone();
            let found = found.filter(|(_, p)| is_starred(p) && matches_query(p, query));
            let mut starred = by_name(found).peekable();
            // What is found has no heading, as other plug-ins can follow at once.
            if starred.peek().is_some() && query.is_empty() {
                rows.push(Row::Favorites);
            }
            rows.extend(starred.map(Row::Favorite));
            if query.is_empty() {
                let fits =
                    |group: &&PluginGroup| (choices.clone()).any(|(_, p)| group.contains(&p.key));
                let groups = favorites.groups().iter().filter(fits);
                rows.extend(groups.map(|group| Row::Group(group.name().into())));
            }
            let mut effects = choices
                .clone()
                .filter(|(_, p)| p.comes_with_moss() && matches_query(p, query))
                // What one searches for is listed once.
                .filter(|(_, p)| query.is_empty() || !is_starred(p))
                .peekable();
            if effects.peek().is_some() {
                rows.push(Row::Moss);
                rows.extend(effects.map(|(i, _)| Row::Plugin(i)));
            }
        }
        let choices = choices.filter(|(_, p)| !p.comes_with_moss());
        if query.is_empty() && self.folder.is_none() {
            let before = rows.len();
            for key in &self.catalog.recent {
                let mut choices = choices.clone();
                if let Some((i, _)) = choices.find(|(_, p)| &p.key == key && !is_starred(p)) {
                    rows.push(Row::Plugin(i));
                }
                if rows.len() - before >= 8 {
                    break;
                }
            }
            let mut categories = BTreeSet::new();
            let mut vendors = BTreeSet::new();
            for (_, p) in choices {
                categories.insert(category(p));
                vendors.insert(vendor(p));
            }
            rows.extend(categories.into_iter().map(|s| Row::Category(s.into())));
            rows.extend(vendors.into_iter().map(|s| Row::Vendor(s.into())));
        } else {
            let mut found: Vec<_> = choices
                .filter(|(_, p)| match &self.folder {
                    Some(Row::Category(name)) => category(p) == name,
                    Some(Row::Vendor(name)) => vendor(p) == name,
                    _ => matches_query(p, query) && !is_starred(p),
                })
                .collect();
            found.sort_by_key(|(_, p)| &p.name);
            rows.extend(found.into_iter().map(|(i, _)| Row::Plugin(i)));
        }
        rows
    }

    fn highlight(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = self.beside_heading(index);
        self.scroll.scroll_to_item(
            if index == 0 { 0 } else { self.selected },
            ScrollStrategy::Nearest,
        );
        cx.notify();
    }

    /// The headings cannot be selected. No two follow each other.
    fn beside_heading(&self, index: usize) -> usize {
        let index = index.min(self.rows.len().saturating_sub(1));
        if !self.rows.get(index).is_some_and(Row::is_heading) {
            index
        } else if index > 0 && index < self.selected {
            index - 1
        } else {
            index + 1
        }
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(folder) = self.folder.take() {
            self.refresh(cx);
            let index = self.rows.iter().position(|row| *row == folder).unwrap_or(0);
            self.highlight(index, cx);
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // What the right button has opened has its own keys.
        if self.context.is_some() {
            return;
        }
        let in_browser = matches!(self.purpose, Purpose::NewTrack { .. });
        match event.keystroke.key.as_str() {
            "d" if as_mac(event.keystroke.modifiers) == Modifiers::command() => {
                if !widgets::is_held(event, cx) {
                    self.star_selected(cx);
                }
            }
            "up" => self.highlight(self.selected.saturating_sub(1), cx),
            "down" => self.highlight(self.selected + 1, cx),
            // With a modifier they are for the caret.
            "left" | "right" if in_browser && event.keystroke.modifiers.modified() => return,
            key @ ("left" | "right") if in_browser => self.next_filter(key == "right", cx),
            "left" => self.back(cx),
            "right" => {
                if matches!(
                    self.rows.get(self.selected),
                    Some(Row::Category(_) | Row::Vendor(_) | Row::Group(_))
                ) {
                    self.choose(self.selected, window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn toggle_star(&mut self, key: &str, cx: &mut Context<Self>) {
        let result = favorites::toggle_star(key, cx);
        self.error = result.err().map(|error| words::say(&error));
        cx.notify();
    }

    fn star_selected(&mut self, cx: &mut Context<Self>) {
        let row = self.rows.get(self.selected);
        let Some(choice) = row.and_then(|row| row.choice(&self.catalog)) else {
            return;
        };
        let key = choice.key.clone();
        if self.is_in_view(self.selected) {
            self.toggle_star(&key, cx);
        } else {
            // Nobody can mean a plug-in that is scrolled away, so this only shows it.
            self.highlight(self.selected, cx);
        }
    }

    fn is_in_view(&self, index: usize) -> bool {
        let offset = self.scroll.0.borrow().base_handle.offset();
        let top = (-offset.y / self.purpose.row_height()) as usize;
        (top..top + self.purpose.rows_in_view()).contains(&index)
    }

    /// What the right button is for on a row.
    fn subject(&self, index: usize) -> Option<Subject> {
        match self.rows.get(index)? {
            Row::Group(name) => {
                let shown = self.rows.iter().filter_map(|row| match row {
                    Row::Group(name) => Some(name.clone()),
                    _ => None,
                });
                Some(Subject::Group(name.clone(), shown.collect()))
            }
            row => Some(Subject::Plugin(row.choice(&self.catalog)?.key.clone())),
        }
    }

    fn open_context(
        &mut self,
        subject: Subject,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = cx.new(|cx| FavoritesMenu::new(subject, window, cx));
        let closed = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
            this.close_context(window, cx)
        });
        self.error = None;
        self.context = Some((at, menu, closed));
        cx.notify();
    }

    fn close_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.context = None;
        self.field.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(index).cloned() else {
            return;
        };
        let Purpose::Slot(target) = &self.purpose else {
            cx.emit(Picked(row.choice(&self.catalog).cloned()));
            return self.dismiss(None, window, cx);
        };
        let event = match row {
            Row::Empty | Row::Favorites | Row::Moss => return,
            Row::Category(_) | Row::Vendor(_) | Row::Group(_) => {
                self.folder = Some(row);
                return self.refresh(cx);
            }
            Row::Favorite(i) | Row::Plugin(i) => {
                let choice = self.catalog.choices[i].clone();
                match &target.slot {
                    Some(slot) => StripEvent::ReplacePlugin {
                        slot: slot.id,
                        choice,
                    },
                    None => StripEvent::AddPlugin {
                        track: target.track,
                        choice,
                        position: target.position,
                    },
                }
            }
            _ => {
                let Some(data) = &target.slot else {
                    return;
                };
                let slot = data.id;
                match row {
                    Row::SideChain => StripEvent::SideChain {
                        slot,
                        at: window.mouse_position(),
                    },
                    Row::TakeOver => StripEvent::TakeOverPlugin { slot },
                    Row::Remove => StripEvent::RemovePlugin { slot },
                    Row::Restart => StripEvent::RestartPlugin { slot },
                    _ => StripEvent::BypassPlugin {
                        slot,
                        bypassed: !data.bypassed,
                    },
                }
            }
        };
        self.dismiss(Some(event), window, cx);
    }

    /// What a click on a row does, and how it is found. The rest is for the two looks.
    fn row_frame(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        let row = &self.rows[index];
        let name = row.name(&self.catalog).to_owned();
        let id = (row.choice(&self.catalog)).map_or(&name, |choice| &choice.key);
        let subject = self.subject(index);
        let drawn = (row.clone(), self.catalog.clone());
        let frame = div()
            .id((SharedString::from(id.clone()), index))
            .group(group_of_row(index))
            .debug_selector(|| format!("menu-{name}"))
            .relative()
            .w_full()
            .flex()
            .items_center()
            .h(self.purpose.row_height())
            .cursor_pointer()
            .when(index == self.selected, |d| d.bg(theme::accent_soft()))
            .on_any_mouse_down(
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if !widgets::wants_menu(event) {
                        return;
                    }
                    let Some(subject) = &subject else { return };
                    // The highlight shows what the menu is about, unless the rows have
                    // just changed.
                    if this.subject(index).as_ref() == Some(subject) {
                        this.selected = index;
                    }
                    this.open_context(subject.clone(), event.position, window, cx);
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                // Other rows can be there since this one was drawn.
                let (row, catalog) = &drawn;
                if widgets::is_primary_click(event.modifiers())
                    && let Some(index) = this.find(row, catalog, false)
                {
                    this.choose(index, window, cx);
                }
            }));
        let label = row.label(&self.catalog).to_owned();
        widgets::findable(frame, "plugin-choice", label)
    }

    /// At the end of its row.
    fn star(&self, index: usize, size: f32, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let choice = self.rows[index].choice(&self.catalog)?;
        let is_on = self.catalog.favorites.is_starred(&choice.key);
        let is_marked = index == self.selected;
        let key = choice.key.clone();
        let toggle = cx.listener(move |this, _, _, cx| this.toggle_star(&key, cx));
        let line = group_of_row(index);
        Some(favorites::star(
            &choice.name,
            is_on,
            is_marked,
            size,
            line,
            None,
            toggle,
        ))
    }

    fn row(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        if let Purpose::NewTrack { .. } = self.purpose {
            return self.instrument_row(index, cx).into_any_element();
        }
        let row = &self.rows[index];
        let label = row.label(&self.catalog).to_owned();
        if row.is_heading() {
            let id = match row {
                Row::Moss => "menu-Moss",
                _ => "menu-Favorites",
            };
            let height = self.purpose.row_height();
            return widgets::text(id, label)
                .h(height)
                .line_height(height)
                .px_2()
                .text_size(px(11.))
                .text_color(theme::text_dim())
                .font_weight(gpui::FontWeight::MEDIUM)
                .into_any_element();
        }
        let choice = row.choice(&self.catalog);
        let slot = self.purpose.slot();
        let with = slot.and_then(|slot| slot.taken_with.as_ref());
        let detail = match row {
            Row::TakeOver => with.map_or_else(String::new, |instrument| {
                t!("with {instrument}", instrument)
            }),
            Row::Plugin(_) | Row::Favorite(_)
                if choice.is_some_and(PluginChoice::comes_with_moss) =>
            {
                String::new()
            }
            Row::Plugin(_) if self.folder.is_none() && self.query(cx).is_empty() => {
                t!("Recent").into()
            }
            Row::Plugin(_) | Row::Favorite(_) => choice
                .map_or("", |choice| vendor_label(vendor(choice)))
                .into(),
            Row::Group(_) => format!("{}  ›", t!("Group")),
            Row::Category(_) => format!("{}  ›", t!("Category")),
            Row::Vendor(_) => format!("{}  ›", t!("Manufacturer")),
            _ => String::new(),
        };
        let selected = index == self.selected;
        self.row_frame(index, cx)
            .gap_2()
            .px_2()
            .rounded(px(5.))
            .hover(|d| d.bg(theme::control_hover()))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(
                div()
                    .max_w(px(110.))
                    .truncate()
                    .text_size(px(11.))
                    .when(!selected, |d| d.text_color(theme::text_dim()))
                    .child(detail),
            )
            .when(matches!(row, Row::Bypass), |row| {
                row.child(widgets::check(slot.is_some_and(|slot| slot.bypassed)))
            })
            .children(self.star(index, 14., cx))
            .into_any_element()
    }

    fn slot_menu(&self, target: &Target, size: Size<Pixels>, cx: &Context<Self>) -> Div {
        let slot = target.slot.as_ref();
        let owner = slot.and_then(|slot| slot.locked_by.as_deref());
        let title = match &self.folder {
            Some(folder) => format!("‹  {}", folder.label(&self.catalog)),
            None if owner.is_some() => {
                let plugin = slot.map_or("", |slot| &slot.name);
                let who = owner.unwrap_or_default();
                t!("{plugin} · Locked by {who}", plugin, who)
            }
            None if target.midi => t!("MIDI FX").into(),
            None if target.instrument => t!("Software Instrument").into(),
            None => t!("Audio FX").into(),
        };
        let rows = self.rows.len().min(self.purpose.rows_in_view());
        let height = self.purpose.row_height() * rows as f32;
        div()
            .w(px(286.).min(size.width))
            .p_1()
            .gap_1()
            .floating()
            .child(
                div()
                    .id("folder")
                    .px_2()
                    .pt(px(3.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .truncate()
                    .when(self.folder.is_some(), |d| {
                        d.cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.back(cx)))
                    })
                    .child(title),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    // There is nothing to find, but the keys come through the field.
                    .when(owner.is_some(), |d| d.h(px(0.)).overflow_hidden())
                    .child(div().flex_1().min_w_0().child(self.field.clone())),
            )
            .child(match self.rows.is_empty() {
                true => {
                    let nothing = match &self.folder {
                        Some(Row::Group(_)) => t!("Nothing in this group fits this slot"),
                        _ => t!("No matching plug-ins"),
                    };
                    let line = div().p_2().text_color(theme::text_dim());
                    line.child(nothing).into_any_element()
                }
                false => {
                    let list = self.list(cx).w_full();
                    list.h(height.min(size.height - px(100.)))
                        .into_any_element()
                }
            })
    }

    fn list(&self, cx: &Context<Self>) -> UniformList {
        let rows = cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
            range.map(|i| this.row(i, cx)).collect::<Vec<_>>()
        });
        uniform_list("choices", self.rows.len(), rows).track_scroll(&self.scroll)
    }
}

fn group_of_row(index: usize) -> SharedString {
    format!("choice-{index}").into()
}

fn by_name<'a>(
    found: impl Iterator<Item = (usize, &'a PluginChoice)>,
) -> impl Iterator<Item = usize> {
    let mut found: Vec<_> = found.map(|(i, p)| (p.name.to_lowercase(), i)).collect();
    found.sort();
    found.into_iter().map(|(_, i)| i)
}

/// Whether it has all words of the query, which has small letters only.
pub(crate) fn matches_query(choice: &PluginChoice, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let (format, format_label) = match choice.format() {
        Some(Format::AudioUnit) => ("Audio Units AU", choice.format_label()),
        Some(format) => (format.name(), ""),
        None => ("", ""),
    };
    let (vendor, category) = (vendor(choice), category(choice));
    // In both languages.
    let text = [
        &choice.name,
        choice.search_words(),
        vendor,
        vendor_label(vendor),
        category,
        category_label(category),
        format,
        format_label,
    ];
    let text = text.join(" ").to_lowercase();
    query.split_whitespace().all(|part| text.contains(part))
}

#[test]
fn a_clap_menu_item_is_found_by_its_format() {
    let item = PluginChoice {
        key: PluginId::clap("org.test.echo").to_string(),
        name: "Echo".into(),
        vendor: "Maker".into(),
        category: "Delay".into(),
        instrument: false,
        built_in: None,
        native: None,
        midi: None,
    };
    assert!(matches_query(&item, "echo clap"));
    assert!(!matches_query(&item, "vst3"));
}

#[gpui::test]
fn a_press_before_the_next_frame_is_for_the_row_that_was_there(cx: &mut gpui::TestAppContext) {
    use gpui::{InputEvent, MouseUpEvent};
    let folder = crate::presenters::support::TempFolder::new("drawn-rows");
    let (profile, _) = moss_project_session::Profile::open(folder.path()).unwrap();
    let profile = Rc::new(profile);
    cx.update(|cx| favorites::install(profile.clone(), cx));
    let target = Target {
        midi: false,
        track: 0,
        instrument: false,
        position: 0,
        slot: None,
    };
    let (menu, cx) =
        cx.add_window_view(|window, cx| PluginMenu::new(target, Rc::default(), window, cx));
    cx.simulate_resize(gpui::size(px(400.), px(600.)));
    let chosen = Rc::new(std::cell::RefCell::new(Vec::new()));
    let events = chosen.clone();
    cx.update(|_, cx| {
        let listen = move |_, Dismiss(event): &Dismiss, _: &mut App| {
            if let Some(StripEvent::AddPlugin { choice, .. }) = event {
                events.borrow_mut().push(choice.name.clone());
            }
        };
        cx.subscribe(&menu, listen).detach();
    });
    let next = |left: usize, group: Option<&str>| {
        let mut next = PluginCatalog::default();
        next.choices.retain(|choice| choice.built_in.is_some());
        next.choices.drain(..next.choices.len() - left);
        if let Some(group) = group {
            let mut favorites = moss_project_session::PluginFavorites::default();
            favorites.add_group(group).unwrap();
            favorites.set_in_group(group, "moss:3", true).unwrap();
            next.favorites = Rc::new(favorites);
        }
        Rc::new(next)
    };
    let press = |cx: &mut gpui::VisualTestContext, row, button, next| {
        let position = cx.debug_bounds(row).unwrap().center();
        cx.update(|window, cx| {
            menu.update(cx, |menu, cx| menu.set_catalog(next, cx));
            let down = MouseDownEvent {
                button,
                position,
                click_count: 1,
                ..Default::default()
            };
            let up = MouseUpEvent {
                button,
                position,
                click_count: 1,
                ..Default::default()
            };
            window.dispatch_event(down.to_platform_input(), cx);
            window.dispatch_event(up.to_platform_input(), cx);
        });
    };
    press(cx, "menu-Reverb", MouseButton::Left, next(6, None));
    assert_eq!(*chosen.borrow(), ["Reverb"]);
    press(cx, "star-Reverb", MouseButton::Left, next(5, None));
    let starred = profile.plugin_favorites().current();
    assert_eq!(starred.starred().collect::<Vec<_>>(), ["moss:3"]);
    // This one is gone.
    let vocals = next(4, Some("Vocals"));
    press(cx, "menu-Compressor", MouseButton::Left, vocals);
    assert_eq!(chosen.borrow().len(), 1);
    // Somebody changes only upper and lower case, also while the group is open.
    let vocals = next(4, Some("VOCALS"));
    press(cx, "menu-Vocals", MouseButton::Left, vocals);
    menu.update(cx, |menu, cx| {
        assert!(menu.folder == Some(Row::Group("VOCALS".into())));
        menu.set_catalog(next(4, Some("vocals")), cx);
        menu.back(cx);
        assert!(menu.rows[menu.selected] == Row::Group("vocals".into()));
    });
    press(cx, "menu-Gate", MouseButton::Right, next(1, None));
    assert!(cx.debug_bounds("favorite").is_some());
    assert_eq!(chosen.borrow().len(), 1);
}

impl Render for PluginMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = window.viewport_size();
        let menu = match &self.purpose {
            Purpose::Slot(target) => self.slot_menu(target, size, cx),
            Purpose::NewTrack { .. } => self.browser(size, cx),
        };
        menu.occlude()
            .max_h(size.height)
            .flex()
            .flex_col()
            .text_color(theme::text())
            .text_size(px(13.))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .capture_key_down(cx.listener(Self::key))
            .when_some(self.error.clone(), |d, error| {
                d.child(
                    widgets::text("favorites-problem", error)
                        .px_1()
                        .text_xs()
                        .text_color(theme::cycle()),
                )
            })
            .when_some(self.context.as_ref(), |d, (at, menu, _)| {
                let view = cx.weak_entity();
                d.child(widgets::popup_at(
                    *at,
                    menu.clone(),
                    move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.close_context(window, cx));
                    },
                ))
            })
            .when_some(self.catalog.scanning, |d, (done, total)| {
                d.child(
                    div()
                        .px_1()
                        .text_xs()
                        .text_color(theme::text_dim())
                        .child(t!("Scanning {done} of {total}", done, total)),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No test in this program turns the switch of the Wave Synth.
    #[test]
    fn menus_offer_only_finished_instruments() {
        let choices = PluginCatalog::default().choices.into_iter();
        let instruments = choices.filter(|choice| choice.instrument);
        let names: Vec<_> = instruments.map(|choice| choice.name).collect();
        assert_eq!(names, ["Synth", "Drums", "Sampler"]);
    }
}
