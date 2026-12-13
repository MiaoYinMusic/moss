//! The slot menu. Only the visible rows are built, even during a scan.

use std::{collections::BTreeSet, rc::Rc};

use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    ScrollStrategy, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};

use crate::channel_strip::{SlotData, SlotState, StripEvent};
use crate::text_field::{TextField, TextFieldEvent};
use crate::{theme, ui};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginChoice {
    pub key: String,
    pub name: String,
    pub vendor: String,
    pub category: String,
    pub instrument: bool,
}

#[derive(Default, PartialEq)]
pub struct PluginCatalog {
    pub choices: Vec<PluginChoice>,
    /// Keys, most recent first. Shared by both panels.
    pub recent: Vec<String>,
    pub scanning: Option<(usize, usize)>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub track: u128,
    pub instrument: bool,
    pub position: usize,
    pub slot: Option<SlotData>,
}

#[derive(Clone, PartialEq, Eq)]
enum Row {
    TakeOver,
    Remove,
    Bypass,
    Restart,
    Category(String),
    Vendor(String),
    Plugin(usize),
}

impl Row {
    fn label(&self, catalog: &PluginCatalog) -> String {
        match self {
            Self::TakeOver => "Take Over".into(),
            Self::Remove => "No Plug-in".into(),
            Self::Bypass => "Bypass".into(),
            Self::Restart => "Restart".into(),
            Self::Category(name) | Self::Vendor(name) => name.clone(),
            Self::Plugin(i) => catalog.choices[*i].name.clone(),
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

    pub fn set_catalog(&mut self, catalog: Rc<PluginCatalog>, cx: &mut Context<Self>) {
        let selected = self.rows.get(self.selected).cloned();
        let key = match selected {
            Some(Row::Plugin(i)) => Some(self.catalog.choices[i].key.clone()),
            _ => None,
        };
        self.catalog = catalog;
        self.refresh(cx);
        let index = self.rows.iter().position(|row| match row {
            Row::Plugin(i) => Some(&self.catalog.choices[*i].key) == key.as_ref(),
            other => Some(other) == selected.as_ref(),
        });
        self.highlight(index.unwrap_or(0), cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.field.read(cx).text().trim().to_lowercase();
        self.rows = self.items(&query);
        self.highlight(0, cx);
    }

    fn items(&self, query: &str) -> Vec<Row> {
        let mut rows = Vec::new();
        if let Some(slot) = &self.target.slot {
            if slot.locked_by.is_some() {
                rows.push(Row::TakeOver);
                // Everybody can skip or remove an effect, but not edit it.
                if !slot.instrument {
                    rows.extend([Row::Bypass, Row::Remove]);
                }
                return rows;
            }
            if query.is_empty() && self.folder.is_none() {
                if matches!(slot.state, SlotState::Crashed(_)) {
                    rows.push(Row::Restart);
                }
                rows.extend([Row::Bypass, Row::Remove]);
            }
        }
        let choices = self
            .catalog
            .choices
            .iter()
            .enumerate()
            .filter(|(_, p)| p.instrument == self.target.instrument);
        if query.is_empty() && self.folder.is_none() {
            for key in &self.catalog.recent {
                if let Some((i, _)) = choices.clone().find(|(_, p)| &p.key == key) {
                    rows.push(Row::Plugin(i));
                }
                if rows.len() >= 8 {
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
                    _ => {
                        let text =
                            format!("{} {} {}", p.name, vendor(p), category(p)).to_lowercase();
                        query.split_whitespace().all(|part| text.contains(part))
                    }
                })
                .collect();
            found.sort_by_key(|(_, p)| &p.name);
            rows.extend(found.into_iter().map(|(i, _)| Row::Plugin(i)));
        }
        rows
    }

    fn highlight(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = index.min(self.rows.len().saturating_sub(1));
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(folder) = self.folder.take() {
            self.refresh(cx);
            let index = self.rows.iter().position(|row| *row == folder).unwrap_or(0);
            self.highlight(index, cx);
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "up" => self.highlight(self.selected.saturating_sub(1), cx),
            "down" => self.highlight(self.selected + 1, cx),
            "left" => self.back(cx),
            "right" => {
                if matches!(
                    self.rows.get(self.selected),
                    Some(Row::Category(_) | Row::Vendor(_))
                ) {
                    self.choose(self.selected, window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(index).cloned() else {
            return;
        };
        let event = match row {
            Row::Category(_) | Row::Vendor(_) => {
                self.folder = Some(row);
                return self.refresh(cx);
            }
            Row::Plugin(i) => {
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
        let name = row.label(&self.catalog);
        let slot = self.target.slot.as_ref();
        let with = slot.and_then(|slot| slot.taken_with.as_ref());
        let with = with.map(|instrument| format!("with {instrument}"));
        let detail = match row {
            Row::TakeOver => with.as_deref().unwrap_or_default(),
            Row::Plugin(_)
                if self.folder.is_none() && self.field.read(cx).text().trim().is_empty() =>
            {
                "Recent"
            }
            Row::Plugin(i) => vendor(&self.catalog.choices[*i]),
            Row::Category(_) => "Category  ›",
            Row::Vendor(_) => "Manufacturer  ›",
            Row::Bypass if self.target.slot.as_ref().is_some_and(|s| s.bypassed) => "✓",
            _ => "",
        };
        let id = match row {
            Row::Plugin(i) => self.catalog.choices[*i].key.clone(),
            _ => name.clone(),
        };
        let selected = index == self.selected;
        let row = div()
            .id((gpui::SharedString::from(id), index))
            .debug_selector(|| format!("menu-{name}"))
            .relative()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .h(px(24.))
            .cursor_pointer()
            .when(selected, |d| d.bg(theme::accent()))
            .hover(|d| d.bg(theme::control_hover()))
            .on_click(cx.listener(move |this, _, window, cx| this.choose(index, window, cx)));
        ui::findable(row, "plugin-choice", name.clone())
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(
                div()
                    .max_w(px(110.))
                    .truncate()
                    .text_size(px(11.))
                    .when(!selected, |d| d.text_color(theme::text_dim()))
                    .child(detail.to_owned()),
            )
    }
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
            .rounded_md()
            .shadow_lg()
            .bg(theme::panel())
            .border_1()
            .border_color(theme::border())
            .text_color(theme::text())
            .text_size(px(13.))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .capture_key_down(cx.listener(Self::key))
            .child(
                div()
                    .id("folder")
                    .px_1()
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
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_dim())
                            .child("Search"),
                    )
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
                d.child(
                    list.h(px(24. * self.rows.len().min(12) as f32).min(size.height - px(100.))),
                )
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
