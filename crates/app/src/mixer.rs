//! The same row of strips is used for the bottom panel and the inspector.

use std::{collections::HashMap, rc::Rc};

use gpui::{App, Context, Entity, EventEmitter, ScrollHandle, Window, div, prelude::*};

use crate::channel_strip::{ChannelStrip, Positions, RackRows, StripData, StripEvent, min_height};
use crate::plugin_menu::PluginCatalog;
use crate::theme;
use crate::ui::{self, Floating};
use crate::workspace::Workspace;
use gpui::{DismissEvent, Div, FocusHandle, KeyDownEvent, Modifiers, px, rgb};
use moss_model::{Field, ObjectId, TrackId};

/// The id of the track, linear amplitudes and the peak in dBFS.
pub type Levels = (u128, [f32; 2], f32);

#[derive(Default)]
pub struct Mixer {
    order: Vec<u128>,
    strips: HashMap<u128, Entity<ChannelStrip>>,
    catalog: Rc<PluginCatalog>,
    rack_scroll: ScrollHandle,
    pub(crate) preferred_height: f32,
    observing: bool,
    regions: Vec<moss_model::ClipId>,
}

impl EventEmitter<StripEvent> for Mixer {}

impl Mixer {
    /// Preserve gestures, editors and meter history when tracks move.
    pub fn set_data(&mut self, strips: Vec<StripData>, cx: &mut Context<Self>) {
        install_groups(cx);
        // set_data runs while the workspace is borrowed by the bridge.
        if !self.observing {
            let mixer = cx.weak_entity();
            cx.defer(move |cx| {
                if let Some(doc) = crate::program::project(cx).cloned() {
                    let _ = mixer.update(cx, |this, cx| {
                        if !this.observing {
                            this.observing = true;
                            cx.observe(&doc, Self::follow_selection).detach();
                        }
                    });
                }
            });
        }
        let rows = strips
            .iter()
            .map(StripData::rows)
            .fold(RackRows::default(), RackRows::include);
        self.preferred_height = rows.preferred_height();
        let mut old = std::mem::take(&mut self.strips);
        self.order.clear();
        for data in strips {
            let track = data.track;
            let strip = if let Some(strip) = old.remove(&track) {
                strip.update(cx, |strip, cx| strip.update(rows, data, cx));
                strip
            } else {
                let strip = cx.new(|cx| ChannelStrip::new(data, cx));
                strip.update(cx, |strip, cx| {
                    strip.align(rows, &self.rack_scroll, cx);
                    strip.set_catalog(self.catalog.clone(), cx);
                });
                cx.subscribe(&strip, |_, _, event, cx| cx.emit(event.clone()))
                    .detach();
                strip
            };
            self.strips.insert(track, strip);
            self.order.push(track);
        }
        cx.notify();
    }

    fn follow_selection(&mut self, doc: Entity<Workspace>, cx: &mut Context<Self>) {
        let w = doc.read(cx);
        if w.is_closed() || self.regions == w.selection().regions {
            return;
        }
        let selected = &w.selection().regions;
        let mut next = selected.clone();
        // Only expand the new part of a selection. Re-expanding the existing
        // members on every update would relay clicks into unrelated groups.
        if w.project().groups().next().is_some() && w.session().groups_active() {
            let mut seen: std::collections::HashSet<_> = selected.iter().copied().collect();
            for &id in selected.iter().filter(|id| !self.regions.contains(id)) {
                for other in w.session().grouped_regions(id) {
                    if seen.insert(other) {
                        next.push(other);
                    }
                }
            }
            if selected.len() < self.regions.len() {
                let removed: std::collections::HashSet<_> = self
                    .regions
                    .iter()
                    .filter(|id| !seen.contains(id))
                    .flat_map(|&id| w.session().grouped_regions(id))
                    .collect();
                next.retain(|id| !removed.contains(id));
            }
        }
        self.regions.clone_from(&next);
        if next != *selected {
            let track = w.selection().track;
            doc.update(cx, |w, cx| w.select(track, next, cx));
        }
    }

    /// Something moves by itself, or in the other panel. Emits no event.
    pub fn follow(&self, track: u128, positions: &Positions, cx: &mut App) {
        if let Some(strip) = self.strips.get(&track) {
            strip.update(cx, |strip, cx| strip.follow(positions, cx));
        }
    }

    pub fn set_catalog(&mut self, catalog: Rc<PluginCatalog>, cx: &mut App) {
        for strip in self.strips.values() {
            strip.update(cx, |strip, cx| strip.set_catalog(catalog.clone(), cx));
        }
        self.catalog = catalog;
    }

    /// Called on the UI thread. Only meters whose readings change notify GPUI.
    pub fn set_levels(&self, levels: &[Levels], cx: &mut App) {
        for (track, values, peak) in levels {
            if let Some(strip) = self.strips.get(track) {
                strip.update(cx, |strip, cx| strip.set_levels(*values, *peak, cx));
            }
        }
    }

    pub fn minimum_height(&self) -> f32 {
        min_height()
    }
}

impl Render for Mixer {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("mixer")
            .debug_selector(|| "mixer".into())
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .overflow_scroll()
            .bg(theme::window())
            .text_color(theme::text_dim())
            .text_xs()
            .when(self.order.is_empty(), |d| {
                d.items_center().justify_center().child("No Tracks")
            })
            .children(self.order.iter().map(|track| self.strips[track].clone()))
    }
}

gpui::actions!(daw, [ToggleGroups]);

struct GroupCommands;
impl gpui::Global for GroupCommands {}

fn install_groups(cx: &mut App) {
    if cx.has_global::<GroupCommands>() {
        return;
    }
    cx.set_global(GroupCommands);
    cx.bind_keys([gpui::KeyBinding::new(
        "shift-g",
        ToggleGroups,
        Some("Daw && !TextField"),
    )]);
    cx.on_action(|_: &ToggleGroups, cx| {
        if let Some(doc) = crate::program::project(cx).cloned() {
            toggle_groups(&doc, cx);
        }
    });
}

fn toggle_groups(doc: &Entity<Workspace>, cx: &mut App) {
    doc.update(cx, |w, cx| {
        w.with_session(cx, |s| s.set_groups_active(!s.groups_active()))
    });
}

pub(crate) fn select_strips(
    doc: &Entity<Workspace>,
    track: u128,
    modifiers: Modifiers,
    cx: &mut App,
) {
    let track = TrackId::from_raw(track);
    doc.update(cx, |w, cx| {
        w.with_session(cx, |s| {
            let order: Vec<_> = s.project().strips_in_order().iter().map(|t| t.id).collect();
            let mut next = Vec::new();
            if modifiers.shift {
                let anchor = s.selected_track().unwrap_or(track);
                let index = |t| order.iter().position(|id| *id == t);
                if let (Some(a), Some(b)) = (index(anchor), index(track)) {
                    next.extend_from_slice(&order[a.min(b)..=a.max(b)]);
                }
            } else if modifiers.platform {
                next.extend(
                    order
                        .into_iter()
                        .filter(|&t| s.strip_selected(t) != (t == track)),
                );
            }
            s.select_strips(&next);
        })
    });
}

#[derive(Default, PartialEq)]
pub(crate) struct GroupSlot {
    names: Vec<String>,
    pub colours: Vec<u32>,
    pub active: bool,
    pub selected: Option<bool>,
}

impl GroupSlot {
    pub fn read(w: &Workspace, id: u128) -> Self {
        let track = TrackId::from_raw(id);
        let (names, colours) = w
            .project()
            .groups_of(track)
            .map(|g| (g.name.clone(), g.colour))
            .unzip();
        Self {
            names,
            colours,
            active: w.session().groups_active(),
            selected: Some(w.session().strip_selected(track)),
        }
    }

    pub fn label(&self) -> String {
        if !self.active && self.selected.is_some() {
            return "Groups Off".into();
        }
        match self.names.as_slice() {
            [] => "Group".into(),
            [name] => name.clone(),
            [first, rest @ ..] => format!("{first} +{}", rest.len()),
        }
    }

    pub fn tip(&self) -> String {
        if self.names.is_empty() {
            "Choose a group".into()
        } else {
            self.names.join(", ")
        }
    }
}

pub(crate) struct GroupPanel {
    document: Entity<Workspace>,
    track: TrackId,
    focus: FocusHandle,
    back: Option<FocusHandle>,
    selected: Option<ObjectId>,
    editing: Option<ui::Editor>,
}

impl EventEmitter<DismissEvent> for GroupPanel {}

impl GroupPanel {
    pub fn new(
        document: Entity<Workspace>,
        track: u128,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let back = window.focused(cx);
        focus.focus(window, cx);
        cx.observe(&document, |_, _, cx| cx.notify()).detach();
        Self {
            document,
            track: TrackId::from_raw(track),
            focus,
            back,
            selected: None,
            editing: None,
        }
    }

    pub fn settings_open(&self) -> bool {
        self.selected.is_some()
    }

    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(back) = &self.back {
            back.focus(window, cx);
        }
        cx.emit(DismissEvent);
    }

    fn settings(&mut self, id: ObjectId, cx: &mut Context<Self>) {
        self.selected = Some(id);
        // Re-anchor the popup at the centre of the project window.
        cx.notify();
    }

    fn rename(&mut self, id: ObjectId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self.document.read(cx).project().group(id) else {
            return;
        };
        self.editing = Some(ui::Editor::open(
            g.name.clone(),
            window,
            cx,
            move |this: &mut Self, text, cx| {
                !text.is_empty()
                    && this
                        .document
                        .update(cx, |w, cx| w.edit(cx, |e| e.rename_group(id, text)))
                        .is_some()
            },
            |this| this.editing = None,
        ));
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let created = self.document.update(cx, |w, cx| {
            let tracks = w.session().selected_strips(self.track);
            w.edit(cx, |e| {
                let mut n = 1;
                while e.project().groups().any(|g| g.name == format!("Group {n}")) {
                    n += 1;
                }
                e.add_group(&format!("Group {n}"), theme::person(n - 1), &tracks)
            })
        });
        if let Some(id) = created {
            self.settings(id, cx);
            self.rename(id, window, cx);
        }
    }

    fn menu(&self, cx: &Context<Self>) -> Div {
        let doc = self.document.read(cx);
        let project = doc.project();
        let track = self.track;
        let first = project
            .groups_of(track)
            .next()
            .or_else(|| project.groups().next())
            .map(|g| g.id);
        let rows = project.groups().map(|g| {
            let id = g.id;
            let on = project.group_members(id).any(|t| t == track);
            ui::menu_row(format!("choose-group-{}", id.raw()), g.name.clone(), on)
                .child(
                    div()
                        .ml_auto()
                        .size(px(8.))
                        .rounded_full()
                        .bg(rgb(g.colour)),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.document.update(cx, |w, cx| {
                        let tracks = w.session().selected_strips(track);
                        w.edit(cx, |e| e.set_group_membership(id, &tracks, !on));
                    });
                    this.dismiss(window, cx);
                }))
        });
        div()
            .w(px(220.))
            .p_1()
            .flex()
            .flex_col()
            .child(
                ui::menu_row("new-group", "New Group", false)
                    .on_click(cx.listener(|this, _, w, cx| this.create(w, cx))),
            )
            .child(
                div()
                    .id("group-choices")
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .child(div().my_1().h(px(1.)).bg(theme::divider()))
            .child(
                ui::menu_row("group-settings", "Group Settings…", false)
                    .when(first.is_none(), |d| d.opacity(0.45))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(id) = first {
                            this.settings(id, cx);
                        }
                    })),
            )
            .child(
                ui::menu_row(
                    "groups-active",
                    "Groups Active",
                    doc.session().groups_active(),
                )
                .child(div().ml_auto().text_color(theme::text_dim()).child("⇧G"))
                .on_click(cx.listener(|this, _, window, cx| {
                    toggle_groups(&this.document, cx);
                    this.dismiss(window, cx);
                })),
            )
    }

    fn group_list(&self, id: ObjectId, colour: u32, cx: &Context<Self>) -> Div {
        let project = self.document.read(cx).project();
        let groups = project.groups().map(|g| {
            let other = g.id;
            let row = div()
                .id(format!("group-name-{}", other.raw()))
                .flex()
                .items_center()
                .gap_2()
                .h(px(30.))
                .px_2()
                .rounded_md()
                .child(
                    div()
                        .flex_none()
                        .size(px(9.))
                        .rounded_full()
                        .bg(rgb(g.colour)),
                )
                .when(other == id, |d| d.bg(theme::accent_soft()));
            if other == id
                && let Some(edit) = &self.editing
            {
                row.child(div().flex_1().min_w_0().child(edit.field.clone()))
            } else {
                row.hover(|d| d.bg(theme::lit()))
                    .cursor_pointer()
                    .child(ui::text("group-name", g.name.clone()).truncate())
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.settings(other, cx);
                        this.rename(other, w, cx);
                    }))
            }
        });
        let colours = (0..theme::TRACK_COLOURS).map(|i| {
            let c = theme::person(i);
            div()
                .id(("group-color", i))
                .size(px(16.))
                .rounded_full()
                .bg(rgb(c))
                .cursor_pointer()
                .when(c == colour, |d| d.border_2().border_color(theme::text()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.document
                        .update(cx, |w, cx| w.edit(cx, |e| e.set_group_colour(id, c)));
                }))
        });

        column()
            .w(px(187.))
            .child(heading("Groups"))
            .child(
                div()
                    .id("group-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .children(groups),
            )
            .child(div().flex().gap_1().my_3().children(colours))
            .child(
                ui::button("delete-group", "Delete Group").on_click(cx.listener(
                    move |this, _, w, cx| {
                        this.document
                            .update(cx, |w, cx| w.edit(cx, |e| e.delete_group(id)));
                        this.dismiss(w, cx);
                    },
                )),
            )
    }

    fn switches(&self, id: ObjectId, cx: &Context<Self>) -> Div {
        let project = self.document.read(cx).project();
        let Some(group) = project.group(id) else {
            return div();
        };
        let switch = |field: Field, label: &'static str| {
            let on = group.links(field);
            ui::checkbox(format!("group-switch-{}", field.0), on)
                .h(px(25.))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.document.update(cx, |w, cx| {
                        w.edit(cx, |e| e.set_group_setting(id, field, !on))
                    });
                }))
        };
        let switches = [
            (Field::GROUP_VOLUME, "Volume"),
            (Field::GROUP_MUTE, "Mute"),
            (Field::GROUP_PAN, "Pan"),
            (Field::GROUP_SOLO, "Solo"),
            (Field::GROUP_RECORD_ENABLE, "Record Enable"),
            (Field::GROUP_AUTOMATION_MODE, "Automation Mode"),
            (Field::GROUP_COLOUR, "Color"),
            (Field::GROUP_REGION_SELECTION, "Region Selection"),
            (Field::GROUP_QUANTIZE_LOCKED, "Quantize Locked"),
        ];

        let sends = Field::GROUP_SENDS
            .into_iter()
            .enumerate()
            .map(|(i, field)| {
                let on = group.links(field);
                ui::toggle(format!("group-send-{i}"), (i + 1).to_string(), on)
                    .w(px(22.))
                    .px_0()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.document.update(cx, |w, cx| {
                            w.edit(cx, |e| e.set_group_setting(id, field, !on))
                        });
                    }))
            });
        column()
            .w(px(223.))
            .child(heading("Linked Controls"))
            .children(switches.map(|(field, label)| switch(field, label)))
            .child(div().mt_2().text_color(theme::text_dim()).child("Sends"))
            .child(div().flex().justify_between().mt_1().children(sends))
    }

    fn members(&self, id: ObjectId, cx: &Context<Self>) -> Div {
        let project = self.document.read(cx).project();
        let current: std::collections::HashSet<_> = project.group_members(id).collect();
        let members = project
            .strips_in_order()
            .into_iter()
            .enumerate()
            .map(|(i, t)| {
                let track = t.id;
                let on = current.contains(&track);
                ui::checkbox(format!("group-member-{i}"), on)
                    .h(px(26.))
                    .w_full()
                    .child(div().min_w_0().truncate().child(t.name.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.document.update(cx, |w, cx| {
                            w.edit(cx, |e| e.set_group_membership(id, &[track], !on))
                        });
                    }))
            });

        column().flex_1().child(heading("Members")).child(
            div()
                .id("group-members")
                .flex_1()
                .overflow_y_scroll()
                .children(members),
        )
    }

    fn editor(&self, id: ObjectId, cx: &Context<Self>) -> Div {
        let project = self.document.read(cx).project();
        let Some(group) = project.group(id) else {
            return self.menu(cx);
        };

        let line = || div().w(px(1.)).bg(theme::divider());
        div()
            .w(px(610.))
            .flex()
            .flex_col()
            .child(
                ui::panel_title("Group Settings").child(
                    ui::close("close-groups")
                        .on_click(cx.listener(|this, _, w, cx| this.dismiss(w, cx))),
                ),
            )
            .child(div().h(px(1.)).bg(theme::divider()))
            .child(
                div()
                    .flex()
                    .h(px(336.))
                    .child(self.group_list(id, group.colour, cx))
                    .child(line())
                    .child(self.switches(id, cx))
                    .child(line())
                    .child(self.members(id, cx)),
            )
    }
}

fn column() -> Div {
    div().flex().flex_col().p_3().min_w_0()
}

fn heading(label: &'static str) -> Div {
    div().text_color(theme::text_dim()).mb_2().child(label)
}

impl Render for GroupPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.document.read(cx).is_closed() {
            return div();
        }
        let body = match self.selected {
            None => self.menu(cx),
            Some(id) => self.editor(id, cx),
        };
        div()
            .floating()
            .occlude()
            .text_size(px(12.))
            .text_color(theme::text())
            .track_focus(&self.focus)
            .key_context("TextField")
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" && this.editing.is_none() {
                    this.dismiss(w, cx);
                }
                cx.stop_propagation();
            }))
            .child(body)
    }
}

#[cfg(any(test, feature = "capture"))]
pub(crate) mod examples {
    use super::*;
    use crate::channel_strip::{
        AutomationData, PluginChoice, SendData, SlotData, SlotState, StripKind,
    };
    use crate::inspector::{Quantize, RegionData};
    use moss_model::Tap;
    use moss_session::AutomationMode;

    pub fn catalog() -> Rc<PluginCatalog> {
        Rc::new(PluginCatalog {
            choices: (0..400)
                .map(|i| PluginChoice {
                    name: format!("{} {i}", ["Halo", "Piano", "Warm EQ", "Chorus"][i % 4]),
                    key: i.to_string(),
                    vendor: ["North", "Lake", "Forest"][i % 3].into(),
                    category: ["Synth", "Keys", "EQ", "Modulation"][i % 4].into(),
                    instrument: i % 4 < 2,
                    built_in: None,
                    native: None,
                    midi: None,
                })
                .chain(PluginCatalog::default().choices)
                .collect(),
            recent: vec!["2".into(), "0".into(), "7".into(), "9".into()],
            scanning: Some((400, 512)),
        })
    }

    pub fn region() -> RegionData {
        RegionData {
            id: 23,
            name: "Verse · Keys".into(),
            muted: false,
            looped: true,
            quantize: Some(Quantize::Sixteenth),
            transpose: Some(-2),
            fine_tune: None,
            velocity: Some(12),
            gain_db: Some(-1.5),
            colour: None,
            fades_ms: None,
            reverse: false,
            reverse_reason: None,
            stretch: 1.,
            curves: (0, 0),
            fade_type: Default::default(),
            follow_tempo: None,
            version: Some(crate::inspector::RegionVersion {
                status: "Pinned",
                pinned: Some(2),
                choices: vec![(2, "Piano with room reverb".into()), (1, "Dry".into())],
            }),
        }
    }

    pub fn strip(i: usize) -> StripData {
        let kind = match i {
            0 | 2 | 5 => StripKind::Instrument,
            6 => StripKind::Bus,
            7 => StripKind::Output,
            _ => StripKind::Audio,
        };
        let mut slots = vec![];
        let mut add = |name: &str, instrument, state, locked: Option<&str>| {
            slots.push(SlotData {
                midi: false,
                id: (i * 10 + slots.len() + 1) as u128,
                name: name.into(),
                instrument,
                can_key: false,
                outputs: 0,
                connected: 0,
                state,
                locked_by: locked.map(String::from),
                taken_with: None,
                window_open: i == 2,
                bypassed: i == 4,
            })
        };
        match i {
            0 => {
                add("Glass Piano", true, SlotState::Ready, None);
                add("Studio Plate", false, SlotState::Ready, Some("Mira"));
                add("Warm EQ", false, SlotState::Ready, None);
            }
            1 => add(
                "De-Esser",
                false,
                SlotState::Crashed("The process ended.".into()),
                None,
            ),
            2 => add("Analog Keys with Oscillators", true, SlotState::Ready, None),
            3 => add(
                "Delay",
                false,
                SlotState::Missing("Not installed".into()),
                None,
            ),
            4 => add("Compressor", false, SlotState::Ready, None),
            6 => add("Chorus", false, SlotState::Late, None),
            _ => {}
        }
        let peak_db = [-4.2, 1.2, -8., -21., -3., f32::NEG_INFINITY, -9., -0.5][i];
        let level = 10f32.powf(peak_db / 20.);
        StripData {
            track: i as u128,
            kind,
            slots,
            sends: match i {
                1 => vec![
                    SendData {
                        id: 101,
                        to: "Room".into(),
                        level_db: -12.,
                        tap: Tap::PostPan,
                        bypassed: false,
                    },
                    SendData {
                        id: 102,
                        to: "Long Echo".into(),
                        level_db: f32::NEG_INFINITY,
                        tap: Tap::PreFader,
                        bypassed: true,
                    },
                ],
                _ => vec![],
            },
            output: match i {
                7 => None,
                4 => Some("Drums and Bass".into()),
                _ => Some("Stereo Out".into()),
            },
            automation: AutomationData {
                mode: [
                    AutomationMode::Read,
                    AutomationMode::Touch,
                    AutomationMode::Latch,
                    AutomationMode::Write,
                ][i % 4],
                has_curves: i < 4,
                is_ignored: false,
            },
            name: [
                "Glass Piano",
                "Vocal double with harmonies",
                "Bass",
                "Guitar",
                "Drums",
                "Synth",
                "Room",
                "Stereo Out",
            ][i]
                .into(),
            color: theme::track(i).wave,
            volume_db: [-6.5, -1., 0., -15., 2., f32::NEG_INFINITY, -3., 0.][i],
            pan: [-0.4, 0., 0., 0.75, -1., 1., -0.15, 0.][i],
            muted: i == 3,
            soloed: i == 2,
            silenced_by_solo: i == 4,
            monitoring: false,
            armed: (kind == StripKind::Audio).then_some(i == 1),
            input: (kind == StripKind::Audio).then(moss_model::InputChannels::default),
            levels: [level, 0.8 * level],
            peak_db,
            selected: i == 0,
        }
    }
}

/// A headless preview. It never starts the engine or the plug-in browser.
#[cfg(feature = "capture")]
pub(crate) fn capture(
    show: &str,
    mute: bool,
    capture: Option<(std::path::PathBuf, std::time::Duration)>,
) -> Result<(), String> {
    use crate::inspector::Inspector;
    use examples::*;
    use gpui::{HeadlessAppContext, px, size};
    let Some((path, delay)) = capture.filter(|_| mute) else {
        return Err("Use --mute --capture PATH 0 with --show.".into());
    };
    let (width, height) = match show {
        "mixer" | "plugins" => (896., 440.),
        "narrow" => (296., 385.),
        "inspector" | "empty" => (224., 770.),
        _ => return Err("Choose --show mixer, narrow, plugins, inspector or empty.".into()),
    };
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        std::sync::Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let bounds = size(px(width), px(height));
    let window = if matches!(show, "inspector" | "empty") {
        cx.open_window(bounds, |_, cx| {
            cx.new(|cx| {
                let mut panel = Inspector::new(cx);
                let selected = show == "inspector";
                let audio = std::env::var_os("MOSS_CAPTURE_AUDIO_REGION").is_some();
                panel.set_data(
                    if !selected {
                        vec![]
                    } else if audio {
                        vec![crate::inspector::RegionData {
                            name: "Lead vocal with backing harmonies".into(),
                            fades_ms: Some((12., 820.)),
                            follow_tempo: Some(true),
                            quantize: None,
                            transpose: None,
                            velocity: None,
                            version: None,
                            ..region()
                        }]
                    } else {
                        vec![region()]
                    },
                    selected.then(|| strip(usize::from(audio))),
                    strip(7),
                    None,
                    cx,
                );
                panel.set_catalog(catalog(), cx);
                panel
            })
        })
        .map(gpui::AnyWindowHandle::from)
    } else {
        cx.open_window(bounds, |_, cx| {
            cx.new(|cx| {
                let mut mixer = Mixer::default();
                mixer.set_data((0..8).map(strip).collect(), cx);
                mixer.set_catalog(catalog(), cx);
                mixer
            })
        })
        .map(gpui::AnyWindowHandle::from)
    }
    .map_err(|e| e.to_string())?;
    cx.advance_clock(delay);
    cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
        .map_err(|e| e.to_string())?;
    if show == "plugins" {
        use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, point};
        let position = point(px(56.), px(79.));
        cx.update_window(window, |_, w, cx| {
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position,
                    button: MouseButton::Left,
                    click_count: 1,
                    modifiers: Default::default(),
                    first_mouse: false,
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position,
                    button: MouseButton::Left,
                    click_count: 1,
                    modifiers: Default::default(),
                }),
                cx,
            );
        })
        .map_err(|e| e.to_string())?;
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))
            .map_err(|e| e.to_string())?;
    }
    cx.capture_screenshot(window)
        .map_err(|e| e.to_string())?
        .save(path)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use examples::strip;
    use gpui::{Modifiers, MouseButton, ScrollDelta, ScrollEvent, TestAppContext, point, px, size};

    #[gpui::test]
    fn inspector_opens_the_menu_for_the_strip_under_the_pointer(cx: &mut TestAppContext) {
        use crate::{channel_strip::WIDTH, inspector::Inspector};
        let (inspector, cx) = cx.add_window_view(|_, cx| {
            let mut inspector = Inspector::new(cx);
            let mut selected = strip(1);
            selected.output = Some("Room".into());
            inspector.set_data(vec![], Some(selected), strip(6), None, cx);
            inspector
        });
        cx.simulate_resize(size(px(WIDTH * 2.), px(600.)));
        let mut events = cx.events::<StripEvent, _>(&inspector);
        let output = cx.debug_bounds("output-slot").unwrap();
        for (track, x) in [(1, 0.), (6, WIDTH)] {
            let offset = point(px(x) - output.left() + px(7.), px(0.));
            cx.simulate_click(output.center() + offset, Modifiers::default());
            assert_eq!(
                events.try_recv().unwrap(),
                StripEvent::OpenOutputs {
                    track,
                    at: output.bottom_left() + offset
                }
            );
        }
        inspector.update(cx, |i, cx| {
            i.set_data(vec![], Some(strip(7)), strip(7), None, cx)
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("strip-name").unwrap().center().x > px(WIDTH));
    }

    #[gpui::test]
    fn unequal_racks_align_and_scroll_together_above_the_faders(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, cx| {
            let mut mixer = Mixer::default();
            let mut keys = strip(0);
            let voice = strip(1);
            let mut send = voice.sends[0].clone();
            send.id = 33;
            keys.sends.push(send);
            mixer.set_data(vec![keys, voice, strip(7)], cx);
            mixer
        });
        cx.simulate_resize(size(px(336.), px(385.)));
        let keys = cx.debug_bounds("send-33").unwrap();
        let voice = cx.debug_bounds("send-101").unwrap();
        assert_eq!(keys.top(), voice.top());
        assert!(keys.top() > cx.debug_bounds("slot-3").unwrap().bottom());
        let pan = cx.debug_bounds("pan").unwrap();
        let name = cx.debug_bounds("strip-name").unwrap();
        assert!(name.bottom() <= px(385.));
        let position = cx.debug_bounds("slot-3").unwrap().center();
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(-100.))),
            ..Default::default()
        });
        let after = cx.debug_bounds("send-33").unwrap();
        assert!(after.top() < keys.top());
        assert_eq!(after.top(), cx.debug_bounds("send-101").unwrap().top());
        assert!(
            cx.debug_bounds("send-102").unwrap().bottom()
                <= cx.debug_bounds("rack").unwrap().bottom()
        );
        assert_eq!(pan, cx.debug_bounds("pan").unwrap());
        assert_eq!(name, cx.debug_bounds("strip-name").unwrap());
    }

    #[gpui::test]
    fn scroll_and_move_an_effect_between_tracks(cx: &mut TestAppContext) {
        let (mixer, cx) = cx.add_window_view(|_, cx| {
            let mut mixer = Mixer::default();
            mixer.set_data((0..8).map(strip).collect(), cx);
            mixer
        });
        cx.simulate_resize(size(px(240.), px(420.)));
        let mut events = cx.events(&mixer);
        let from = cx.debug_bounds("slot-3").unwrap().center();
        let to = cx.debug_bounds("slot-11").unwrap().center();
        let none = Modifiers::default();
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(from + point(px(12.), px(0.)), MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::MovePlugin {
                slot: 3,
                track: 1,
                position: 0
            }
        );
        assert!(events.try_recv().is_err());
        cx.simulate_event(ScrollEvent {
            position: to,
            delta: ScrollDelta::Pixels(point(px(-112.), px(0.))),
            ..Default::default()
        });
        assert!(cx.debug_bounds("slot-11").unwrap().center().x < to.x);
    }

    #[gpui::test]
    fn sixty_channels_keep_their_identity_across_reordering(cx: &mut TestAppContext) {
        let mut data: Vec<_> = (0..60)
            .map(|i| StripData {
                track: i,
                ..strip(5)
            })
            .collect();
        let levels: Vec<_> = data.iter().map(|d| (d.track, [0.1, 0.3], -1.)).collect();
        let mixer = cx.new(|cx| {
            let mut mixer = Mixer::default();
            mixer.set_data(data.clone(), cx);
            mixer
        });
        let first = cx.read(|cx| mixer.read(cx).strips[&0].clone());
        mixer.update(cx, |m, cx| {
            m.set_levels(&levels, cx);
            data.reverse();
            m.set_data(data, cx);
            assert_eq!(m.order[59], 0);
            assert_eq!(m.strips[&0], first);
        });
    }
}
