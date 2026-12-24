//! The slot menu. Only the visible rows are built, even during a scan.

use std::{collections::BTreeSet, mem::discriminant, rc::Rc};

use gpui::{
    App, ClickEvent, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable,
    KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, Pixels, Point, ScrollStrategy,
    SharedString, Subscription, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use moss_project_model::{BuiltIn, Device, MidiEffect};
use moss_project_session::{Effect, Instrument, PluginFavorites, PluginGroup, catalog_key};

use crate::favorites::{self, FavoritesMenu, Subject};
use crate::mixer::channel_strip::{SlotData, SlotState, StripEvent};
use crate::widgets::Floating;
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::{widgets, widgets::theme};

/// How high a row is.
const ROW: Pixels = px(24.);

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
fn built_in(device: Device, category: &str) -> PluginChoice {
    PluginChoice {
        key: catalog_key(&device).unwrap_or_default(),
        name: device.name().into(),
        vendor: "Moss".into(),
        category: category.into(),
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
                ..built_in(device, "Audio FX")
            }
        });
        let instruments = Instrument::ALL.into_iter().map(|kind| {
            let device = Device::Instrument {
                number: kind.number(),
                name: kind.name().into(),
            };
            PluginChoice {
                native: Some(kind),
                ..built_in(device, "Instrument")
            }
        });
        let midi = MidiEffect::ALL.map(|effect| PluginChoice {
            midi: Some(effect),
            ..built_in(Device::MidiFx(effect), "MIDI FX")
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

#[derive(Clone, PartialEq, Eq)]
enum Row {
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

    fn label(&self, catalog: &PluginCatalog) -> String {
        match self {
            Self::Favorites => "Favorites".into(),
            Self::Moss => "Moss".into(),
            Self::TakeOver => "Take Over".into(),
            Self::Remove => "No Plug-in".into(),
            Self::SideChain => "Side Chain".into(),
            Self::Bypass => "Bypass".into(),
            Self::Restart => "Restart".into(),
            Self::Category(name) | Self::Vendor(name) | Self::Group(name) => name.clone(),
            Self::Favorite(i) | Self::Plugin(i) => catalog.choices[*i].name.clone(),
        }
    }
}

fn category(choice: &PluginChoice) -> &str {
    if choice.category.is_empty() {
        "Other"
    } else {
        &choice.category
    }
}

fn vendor(choice: &PluginChoice) -> &str {
    if choice.vendor.is_empty() {
        "Unknown"
    } else {
        &choice.vendor
    }
}

pub(crate) struct PluginMenu {
    target: Target,
    catalog: Rc<PluginCatalog>,
    field: Entity<TextField>,
    previous: Option<FocusHandle>,
    folder: Option<Row>,
    rows: Vec<Row>,
    selected: usize,
    scroll: UniformListScrollHandle,
    /// The row whose star was changed. It should not move away from the pointer.
    touched: Option<usize>,
    /// What the right button has opened.
    context: Option<(Point<Pixels>, Entity<FavoritesMenu>, Subscription)>,
    error: Option<String>,
}

pub(crate) struct Dismiss(pub Option<StripEvent>);
impl EventEmitter<Dismiss> for PluginMenu {}

impl PluginMenu {
    pub fn new(
        target: Target,
        catalog: Rc<PluginCatalog>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let previous = window.focused(cx);
        let field = cx.new(|cx| TextField::new("Search Plug-ins", cx));
        field.focus_handle(cx).focus(window, cx);
        cx.subscribe_in(&field, window, |this, _, event, window, cx| match event {
            TextFieldEvent::Cancelled => this.dismiss(None, window, cx),
            TextFieldEvent::Confirmed => this.choose(this.selected, window, cx),
            TextFieldEvent::Changed => {
                this.folder = None;
                this.refresh(cx);
            }
        })
        .detach();
        let mut menu = Self {
            target,
            field,
            previous,
            catalog,
            folder: None,
            rows: vec![],
            selected: 0,
            scroll: UniformListScrollHandle::default(),
            touched: None,
            context: None,
            error: None,
        };
        menu.refresh(cx);
        menu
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
        if let Some(Row::Group(name)) = &self.folder
            && self.catalog.favorites.group(name).is_err()
        {
            self.folder = None;
            return self.refresh(cx);
        }
        let before = std::mem::take(&mut self.rows);
        self.rows = self.items(&self.query(cx));
        let touched = self.touched.take();
        let anchor = touched.unwrap_or(self.selected);
        // One that is gone cannot stay, but the next one can.
        let moved = (anchor..before.len())
            .chain((0..anchor).rev())
            .find_map(|index| Some((index, self.find(before.get(index)?, &old, true)?)));
        if let Some((from, to)) = moved {
            let list = self.scroll.0.borrow().base_handle.clone();
            let mut offset = list.offset();
            offset.y = (offset.y + ROW * from as f32 - ROW * to as f32).min(px(0.));
            list.set_offset(offset);
        }
        let row = before.get(self.selected);
        let find = |in_place| row.and_then(|row| self.find(row, &old, in_place));
        if let Some(index) = find(true) {
            self.selected = index;
        } else {
            let index = find(false).unwrap_or(self.selected);
            if touched.is_none() {
                return self.highlight(index, cx);
            }
            self.selected = self.beside_heading(index);
        }
        cx.notify();
    }

    /// Where a row of the `old` catalogue is now. With `in_place`, only in the same part
    /// of the menu.
    fn find(&self, row: &Row, old: &PluginCatalog, in_place: bool) -> Option<usize> {
        let key = row.choice(old).map(|choice| &choice.key);
        self.rows.iter().position(|other| {
            let is_same = match key {
                Some(_) => other.choice(&self.catalog).map(|choice| &choice.key) == key,
                None => other == row,
            };
            is_same && (!in_place || discriminant(other) == discriminant(row))
        })
    }

    fn query(&self, cx: &App) -> String {
        self.field.read(cx).text().trim().to_lowercase()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.rows = self.items(&self.query(cx));
        self.highlight(0, cx);
    }

    fn items(&self, query: &str) -> Vec<Row> {
        let mut rows = Vec::new();
        if let Some(slot) = &self.target.slot {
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
        let choices = self.catalog.choices.iter().enumerate().filter(|(_, p)| {
            p.instrument == self.target.instrument && p.midi.is_some() == self.target.midi
        });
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
            if starred.peek().is_some() {
                rows.push(Row::Favorites);
                rows.extend(starred.map(Row::Favorite));
            }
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
        match event.keystroke.key.as_str() {
            "d" if event.keystroke.modifiers == Modifiers::command() => {
                if !event.is_held {
                    self.toggle_star(self.selected, cx);
                }
            }
            "up" => self.highlight(self.selected.saturating_sub(1), cx),
            "down" => self.highlight(self.selected + 1, cx),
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

    fn toggle_star(&mut self, index: usize, cx: &mut Context<Self>) {
        let row = self.rows.get(index);
        if let Some(choice) = row.and_then(|row| row.choice(&self.catalog)) {
            self.error = favorites::toggle_star(&choice.key, cx).err();
            cx.notify();
        }
    }

    fn open_context(
        &mut self,
        index: usize,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subject = match &self.rows[index] {
            Row::Group(name) => Subject::Group(name.clone()),
            row => match row.choice(&self.catalog) {
                Some(choice) => Subject::Plugin(choice.key.clone()),
                None => return,
            },
        };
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
        let event = match row {
            Row::Favorites | Row::Moss => return,
            Row::Category(_) | Row::Vendor(_) | Row::Group(_) => {
                self.folder = Some(row);
                return self.refresh(cx);
            }
            Row::Favorite(i) | Row::Plugin(i) => {
                let choice = self.catalog.choices[i].clone();
                match &self.target.slot {
                    Some(slot) => StripEvent::ReplacePlugin {
                        slot: slot.id,
                        choice,
                    },
                    None => StripEvent::AddPlugin {
                        track: self.target.track,
                        choice,
                        position: self.target.position,
                    },
                }
            }
            _ => {
                let Some(data) = &self.target.slot else {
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

    fn row(&self, index: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let row = &self.rows[index];
        let row_kind = row;
        let name = row.label(&self.catalog);
        if row.is_heading() {
            let id = match row {
                Row::Moss => "menu-Moss",
                _ => "menu-Favorites",
            };
            return widgets::text(id, name)
                .h(ROW)
                .line_height(ROW)
                .px_2()
                .text_size(px(11.))
                .text_color(theme::text_dim())
                .font_weight(gpui::FontWeight::MEDIUM)
                .into_any_element();
        }
        let choice = row.choice(&self.catalog);
        let slot = self.target.slot.as_ref();
        let with = slot.and_then(|slot| slot.taken_with.as_ref());
        let with = with.map(|instrument| format!("with {instrument}"));
        let detail = match row {
            Row::TakeOver => with.as_deref().unwrap_or_default(),
            Row::Plugin(_) | Row::Favorite(_)
                if choice.is_some_and(PluginChoice::comes_with_moss) =>
            {
                ""
            }
            Row::Plugin(_) if self.folder.is_none() && self.query(cx).is_empty() => "Recent",
            Row::Plugin(_) | Row::Favorite(_) => choice.map_or("", vendor),
            Row::Group(_) => "Group  ›",
            Row::Category(_) => "Category  ›",
            Row::Vendor(_) => "Manufacturer  ›",
            _ => "",
        };
        let id = choice.map_or(&name, |choice| &choice.key).clone();
        let selected = index == self.selected;
        let line = SharedString::from(format!("choice-{index}"));
        let star = choice.map(|choice| {
            let is_on = self.catalog.favorites.is_starred(&choice.key);
            favorites::star(&name, is_on, selected, line.clone()).on_click(cx.listener(
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.touched = Some(index);
                    this.toggle_star(index, cx);
                    if this.error.is_some() {
                        this.touched = None;
                    }
                },
            ))
        });
        let row = div()
            .id((SharedString::from(id), index))
            .group(line)
            .debug_selector(|| format!("menu-{name}"))
            .relative()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .h(ROW)
            .cursor_pointer()
            .rounded(px(5.))
            .when(selected, |d| d.bg(theme::accent_soft()))
            .hover(|d| d.bg(theme::control_hover()))
            .on_any_mouse_down(
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if widgets::wants_menu(event) {
                        this.open_context(index, event.position, window, cx);
                    }
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if !event.modifiers().control {
                    this.choose(index, window, cx);
                }
            }));
        widgets::findable(row, "plugin-choice", name.clone())
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(
                div()
                    .max_w(px(110.))
                    .truncate()
                    .text_size(px(11.))
                    .when(!selected, |d| d.text_color(theme::text_dim()))
                    .child(detail.to_owned()),
            )
            .when(matches!(row_kind, Row::Bypass), |row| {
                row.child(widgets::check(slot.is_some_and(|slot| slot.bypassed)))
            })
            .children(star)
            .into_any_element()
    }
}

fn by_name<'a>(
    found: impl Iterator<Item = (usize, &'a PluginChoice)>,
) -> impl Iterator<Item = usize> {
    let mut found: Vec<_> = found.map(|(i, p)| (p.name.to_lowercase(), i)).collect();
    found.sort();
    found.into_iter().map(|(_, i)| i)
}

fn matches_query(choice: &PluginChoice, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let format = match choice.key.parse::<moss_plugin_host::PluginId>() {
        Ok(id) if id.format == moss_plugin_host::Format::AudioUnit => "Audio Units AU",
        Ok(id) => id.format.name(),
        Err(()) => "",
    };
    let text = format!(
        "{} {} {} {format}",
        choice.name,
        vendor(choice),
        category(choice)
    )
    .to_lowercase();
    query.split_whitespace().all(|part| text.contains(part))
}

#[test]
fn a_clap_menu_item_is_found_by_its_format() {
    let item = PluginChoice {
        key: moss_plugin_host::PluginId::clap("org.test.echo").to_string(),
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

impl Render for PluginMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = uniform_list(
            "choices",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range.map(|i| this.row(i, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .w_full();
        let slot = self.target.slot.as_ref();
        let owner = slot.and_then(|slot| slot.locked_by.as_deref());
        let title = match &self.folder {
            Some(folder) => format!("‹  {}", folder.label(&self.catalog)),
            None if owner.is_some() => {
                let plugin = self.target.slot.as_ref().map_or("", |slot| &slot.name);
                format!("{plugin} · Locked by {}", owner.unwrap_or_default())
            }
            None if self.target.midi => "MIDI FX".into(),
            None if self.target.instrument => "Software Instrument".into(),
            None => "Audio FX".into(),
        };
        let size = window.viewport_size();
        div()
            .occlude()
            .w(px(286.).min(size.width))
            .max_h(size.height)
            .flex()
            .flex_col()
            .p_1()
            .gap_1()
            .floating()
            .text_color(theme::text())
            .text_size(px(13.))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .capture_key_down(cx.listener(Self::key))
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
            .when(self.rows.is_empty(), |d| {
                d.child(
                    div()
                        .p_2()
                        .text_color(theme::text_dim())
                        .child("No matching plug-ins"),
                )
            })
            .when(!self.rows.is_empty(), |d| {
                d.child(list.h((ROW * self.rows.len().min(12) as f32).min(size.height - px(100.))))
            })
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
                        .child(format!("Scanning {done} of {total}")),
                )
            })
    }
}
