//! Selection properties and the selected and output channel strips.

use std::rc::Rc;

use gpui::{
    App, Context, Div, Entity, EventEmitter, FocusHandle, KeyDownEvent, MouseButton, Pixels, Point,
    Window, div, prelude::*, px,
};
use moss_ui_kit::words::{self, Text};

use crate::mixer::channel_strip::{Positions, StripData, StripEvent, StripKind, WIDTH};
use crate::mixer::plugin_menu::PluginCatalog;
use crate::mixer::{Levels, Mixer};
use crate::widgets::icons::{Icon, icon};
use crate::widgets::{Floating, MenuKey, MenuKeys, MenuLine, Menus};
use crate::{widgets, widgets::theme};

/// None means the control does not apply, e.g. velocity on audio or a locked
/// MIDI region. Use Some(Off) for a MIDI region with quantization turned off.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionData {
    pub id: u128,
    pub name: String,
    pub muted: bool,
    pub looped: bool,
    pub quantize: Option<Quantize>,
    pub transpose: Option<i8>,
    pub fine_tune: Option<i8>,
    pub velocity: Option<i8>,
    pub gain_db: Option<f32>,
    pub colour: Option<u32>,
    pub fades_ms: Option<(f64, f64)>,
    pub follow_tempo: Option<bool>,
    pub reverse: bool,
    pub reverse_reason: Option<&'static str>,
    pub stretch: f64,
    pub curves: (i8, i8),
    pub fade_type: moss_project_model::FadeType,
    pub version: Option<RegionVersion>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RegionVersion {
    pub status: &'static str,
    pub pinned: Option<u128>,
    pub choices: Vec<(u128, String)>,
}

impl RegionVersion {
    /// What the list offers, or nothing if there is only one version.
    fn lines(&self) -> Vec<(Option<u128>, String)> {
        if self.choices.is_empty() && self.pinned.is_none() {
            return Vec::new();
        }
        let choices = self.choices.iter();
        let choices = choices.map(|(id, name)| (Some(*id), name.clone()));
        std::iter::once((None, t!("Automatic").to_owned()))
            .chain(choices)
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quantize {
    Off,
    Quarter,
    Eighth,
    Sixteenth,
    ThirtySecond,
    QuarterTriplet,
    EighthTriplet,
    SixteenthTriplet,
    ThirtySecondTriplet,
}

impl Quantize {
    pub(crate) const ALL: [Self; 9] = [
        Self::Off,
        Self::Quarter,
        Self::Eighth,
        Self::Sixteenth,
        Self::ThirtySecond,
        Self::QuarterTriplet,
        Self::EighthTriplet,
        Self::SixteenthTriplet,
        Self::ThirtySecondTriplet,
    ];

    /// For a division of a whole note, as the LCD has it. Finer ones than there are
    /// become the finest.
    pub fn of_division(division: u8) -> Self {
        match division {
            0..=4 => Self::Quarter,
            5..=6 => Self::QuarterTriplet,
            7..=8 => Self::Eighth,
            9..=12 => Self::EighthTriplet,
            13..=16 => Self::Sixteenth,
            17..=24 => Self::SixteenthTriplet,
            25..=32 => Self::ThirtySecond,
            _ => Self::ThirtySecondTriplet,
        }
    }

    /// In English, as it is also an id.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Off => n!("Off").0,
            Self::Quarter => "1/4",
            Self::Eighth => "1/8",
            Self::Sixteenth => "1/16",
            Self::ThirtySecond => "1/32",
            Self::QuarterTriplet => n!("1/4 Triplet").0,
            Self::EighthTriplet => n!("1/8 Triplet").0,
            Self::SixteenthTriplet => n!("1/16 Triplet").0,
            Self::ThirtySecondTriplet => n!("1/32 Triplet").0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum RegionEvent {
    Rename {
        regions: Vec<u128>,
        name: String,
    },
    SetMute {
        regions: Vec<u128>,
        muted: bool,
    },
    SetLoop {
        regions: Vec<u128>,
        looped: bool,
    },
    ApplyMidi(Vec<u128>),
    SetQuantize {
        options: moss_project_model::QuantizeOptions,
        regions: Vec<u128>,
        quantize: Quantize,
    },
    FineTune {
        regions: Vec<u128>,
        cents: i8,
    },
    SetTranspose {
        regions: Vec<u128>,
        semitones: i8,
    },
    SetVelocity {
        regions: Vec<u128>,
        offset: i8,
    },
    Reverse {
        regions: Vec<u128>,
        reverse: bool,
    },
    Stretch {
        regions: Vec<u128>,
        percent: f64,
    },
    Curve {
        regions: Vec<u128>,
        incoming: bool,
        curve: i8,
    },
    FadeType {
        regions: Vec<u128>,
        kind: moss_project_model::FadeType,
    },
    SetFade {
        regions: Vec<u128>,
        fade_in: bool,
        ms: f64,
    },
    SetColour {
        regions: Vec<u128>,
        colour: Option<u32>,
    },
    FollowTempo {
        regions: Vec<u128>,
        follow: bool,
    },
    PinVersion {
        region: u128,
        version: Option<u128>,
    },
    SetGain {
        regions: Vec<u128>,
        db: f32,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum Property {
    Quantize(QField),
    RegionName,
    TrackName,
    FineTune,
    Transpose,
    Velocity,
    Gain,
    FadeIn,
    FadeOut,
    Stretch,
    CurveIn,
    CurveOut,
}

struct QuantizeMenu {
    at: Point<Pixels>,
    keys: MenuKeys,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum QField {
    Swing,
    Strength,
    Range,
}

impl QField {
    pub const ALL: [Self; 3] = [Self::Swing, Self::Strength, Self::Range];
    /// In English, as it is also an id.
    pub fn label(self) -> &'static str {
        match self {
            Self::Swing => n!("Q-Swing").0,
            Self::Strength => n!("Q-Strength").0,
            Self::Range => n!("Q-Range").0,
        }
    }
    pub fn value(self, q: moss_project_model::QuantizeOptions) -> String {
        match self {
            Self::Swing => format!("{:.0}", q.swing * 100.),
            Self::Strength => format!("{:.0}", q.strength * 100.),
            Self::Range => (q.range / moss_project_model::TICKS_PER_SHOWN_TICK).to_string(),
        }
    }
    pub fn set(self, q: &mut moss_project_model::QuantizeOptions, text: &str) -> bool {
        let Ok(v) = text.trim_end_matches('%').trim().parse::<i64>() else {
            return false;
        };
        match self {
            Self::Swing if (1..=99).contains(&v) => q.swing = v as f64 / 100.,
            Self::Strength if (0..=100).contains(&v) => q.strength = v as f64 / 100.,
            Self::Range if (-960..=960).contains(&v) => {
                q.range = v * moss_project_model::TICKS_PER_SHOWN_TICK
            }
            _ => return false,
        }
        true
    }
}

pub struct Inspector {
    pub q: moss_project_model::QuantizeOptions,
    has_fx: bool,
    mixer: Entity<Mixer>,
    regions: Vec<RegionData>,
    track: Option<(u128, String, StripKind)>,
    follow_tempo: Option<bool>,
    menu: Option<QuantizeMenu>,
    version_open: bool,
    version_keys: MenuKeys,
    more: bool,
    edit: Option<(Property, widgets::Editor)>,
}

impl EventEmitter<RegionEvent> for Inspector {}
impl EventEmitter<StripEvent> for Inspector {}

impl Inspector {
    #[cfg(test)]
    pub(crate) fn selected_gain(&self) -> Option<f32> {
        self.regions.first()?.gain_db
    }

    pub fn new(cx: &mut Context<Self>) -> Self {
        let mixer = cx.new(|_| Mixer::default());
        cx.subscribe(&mixer, |_, _, event, cx| cx.emit(event.clone()))
            .detach();
        Self {
            mixer,
            q: Default::default(),
            has_fx: false,
            regions: vec![],
            track: None,
            follow_tempo: None,
            menu: None,
            version_open: false,
            version_keys: MenuKeys::default(),
            more: false,
            edit: None,
        }
    }

    pub fn set_data(
        &mut self,
        regions: Vec<RegionData>,
        selected: Option<StripData>,
        output: StripData,
        follow_tempo: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        self.has_fx = selected
            .as_ref()
            .is_some_and(|d| d.slots.iter().any(|s| s.midi && !s.bypassed));
        let track = selected.as_ref().map(|s| (s.track, s.name.clone(), s.kind));
        if self.track.as_ref().map(|t| t.0) != track.as_ref().map(|t| t.0)
            || self
                .regions
                .iter()
                .map(|r| r.id)
                .ne(regions.iter().map(|r| r.id))
            || self.regions.iter().zip(&regions).any(|(a, b)| {
                a.transpose.is_some() != b.transpose.is_some()
                    || a.velocity.is_some() != b.velocity.is_some()
                    || a.quantize.is_some() != b.quantize.is_some()
                    || a.gain_db.is_some() != b.gain_db.is_some()
            })
        {
            self.menu = None;
            self.version_open = false;
            self.version_keys.reset();
            self.edit = None;
        }
        self.track = track;
        self.regions = regions;
        self.follow_tempo = follow_tempo;
        let selected = selected.filter(|s| s.track != output.track);
        let strips = selected.into_iter().chain([output]).collect();
        self.mixer.update(cx, |m, cx| m.set_data(strips, cx));
        cx.notify();
    }

    /// Something moves by itself, or in the other panel. Emits no event.
    pub fn follow(&self, track: u128, positions: &Positions, cx: &mut App) {
        self.mixer
            .update(cx, |m, cx| m.follow(track, positions, cx));
    }

    pub fn set_catalog(&self, catalog: Rc<PluginCatalog>, cx: &mut App) {
        self.mixer.update(cx, |m, cx| m.set_catalog(catalog, cx));
    }

    pub fn set_levels(&self, levels: &[Levels], cx: &mut App) {
        self.mixer.update(cx, |m, cx| m.set_levels(levels, cx));
    }

    fn ids(&self) -> Vec<u128> {
        self.regions.iter().map(|r| r.id).collect()
    }

    fn accept(&mut self, property: Property, text: &str, cx: &mut Context<Self>) -> bool {
        if text.is_empty() {
            return false;
        }
        let regions = self.ids();
        let event = match property {
            Property::Quantize(field) => return field.set(&mut self.q, text),
            Property::TrackName => {
                if let Some((track, _, _)) = &self.track {
                    cx.emit(StripEvent::Rename {
                        track: *track,
                        name: text.into(),
                    });
                }
                return true;
            }
            Property::RegionName => RegionEvent::Rename {
                regions,
                name: text.into(),
            },
            Property::FineTune => {
                let Ok(cents @ -100..=100) = text.parse::<i8>() else {
                    return false;
                };
                RegionEvent::FineTune { regions, cents }
            }
            Property::Transpose | Property::Velocity => {
                let Ok(value @ -127..=127) = text.parse::<i8>() else {
                    return false;
                };
                if property == Property::Transpose {
                    RegionEvent::SetTranspose {
                        regions,
                        semitones: value,
                    }
                } else {
                    RegionEvent::SetVelocity {
                        regions,
                        offset: value,
                    }
                }
            }
            Property::FadeIn | Property::FadeOut => {
                let Ok(ms) = text.parse::<f64>() else {
                    return false;
                };
                if !ms.is_finite() || ms < 0. {
                    return false;
                }
                RegionEvent::SetFade {
                    regions,
                    fade_in: property == Property::FadeIn,
                    ms,
                }
            }
            Property::Stretch => {
                let Ok(percent) = text.trim_end_matches('%').trim().parse::<f64>() else {
                    return false;
                };
                RegionEvent::Stretch { regions, percent }
            }
            Property::CurveIn | Property::CurveOut => {
                let Ok(curve @ -99..=99) = text.parse::<i8>() else {
                    return false;
                };
                RegionEvent::Curve {
                    regions,
                    incoming: property == Property::CurveIn,
                    curve,
                }
            }
            Property::Gain => {
                let Ok(db) = text.parse::<f32>() else {
                    return false;
                };
                if !db.is_finite() {
                    return false;
                }
                RegionEvent::SetGain { regions, db }
            }
        };
        cx.emit(event);
        true
    }

    fn editable(
        &self,
        property: Property,
        id: &'static str,
        text: String,
        value: String,
        cx: &Context<Self>,
    ) -> Div {
        let row = div().flex_1().min_w_0();
        if let Some((subject, editor)) = &self.edit
            && *subject == property
        {
            return row.child(editor.field.clone());
        }
        row.child(
            widgets::findable(div().relative(), id, text.clone())
                .id(id)
                .debug_selector(|| id.into())
                .truncate()
                .cursor_text()
                .rounded_sm()
                .px_1()
                .line_height(px(21.))
                .hover(|d| d.bg(theme::control_hover()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &gpui::MouseDownEvent, w, cx| {
                        if e.click_count == 2 {
                            let editor = widgets::Editor::open(
                                value.clone(),
                                w,
                                cx,
                                move |this: &mut Self, text, cx| this.accept(property, text, cx),
                                |this| this.edit = None,
                            );
                            this.edit = Some((property, editor));
                        }
                    }),
                )
                .child(text),
        )
    }

    fn region_box(&self, cx: &Context<Self>) -> Div {
        let mut panel = box_frame();
        let regions = &self.regions;
        let Some(first) = regions.first() else {
            return panel.child(header(t!("Region")).child(t!("No Selection")));
        };
        let name = if regions.len() == 1 {
            first.name.clone()
        } else {
            t!(regions.len(), "{n} Region" | "{n} Regions")
        };
        let mute = common(regions, |r| r.muted);
        let looped = common(regions, |r| r.looped);
        let mixed = |label: &str, on: Option<bool>| match on {
            None => format!("– {label}"),
            Some(_) => label.to_owned(),
        };
        let toggle = |label: Text, on: Option<bool>| {
            widgets::toggle(label.0, mixed(label.look_up(), on), on == Some(true))
                .h(px(22.))
                .flex_1()
        };
        panel = panel
            .child(header(t!("Region")).child(self.editable(
                Property::RegionName,
                "region-name",
                name,
                first.name.clone(),
                cx,
            )))
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .pb_1()
                    .child(
                        toggle(n!("Mute"), mute).on_click(cx.listener(move |this, _, _, cx| {
                            cx.emit(RegionEvent::SetMute {
                                regions: this.ids(),
                                muted: mute != Some(true),
                            });
                        })),
                    )
                    .child(toggle(n!("Loop"), looped).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.emit(RegionEvent::SetLoop {
                                regions: this.ids(),
                                looped: looped != Some(true),
                            });
                        },
                    ))),
            );
        if regions.iter().all(|r| r.quantize.is_some()) {
            let q = common(regions, |r| r.quantize).flatten();
            let name = if q == Some(Quantize::Off) {
                t!("Apply…")
            } else {
                q.map_or("—", |q| words::text("", q.label()))
            };
            panel = panel.child(
                header(t!("Quantize")).child(
                    widgets::button("quantize", name)
                        .h(px(22.))
                        .flex_1()
                        .px_2()
                        .gap_1()
                        .justify_end()
                        .child(widgets::chevron())
                        .on_click(cx.listener(move |this, e: &gpui::ClickEvent, w, cx| {
                            let previous = w.focused(cx);
                            let focus = cx.focus_handle();
                            focus.focus(w, cx);
                            let selected = Quantize::ALL
                                .iter()
                                .position(|a| Some(*a) == q)
                                .unwrap_or(0);
                            this.menu = Some(QuantizeMenu {
                                at: e.position(),
                                keys: MenuKeys::at(selected),
                                focus,
                                previous,
                            });
                            cx.notify();
                        })),
                ),
            );
        }
        let number = |label: Text, property, value: Option<String>| {
            let shown = match &value {
                Some(text) if matches!(property, Property::FadeIn | Property::FadeOut) => {
                    format!("{text} ms")
                }
                Some(text)
                    if matches!(
                        property,
                        Property::Quantize(QField::Strength | QField::Swing)
                    ) =>
                {
                    format!("{text} %")
                }
                Some(text) if property == Property::Stretch => format!("{text} %"),
                Some(text) if property == Property::Gain => format!("{text} dB"),
                Some(text) => text.clone(),
                None => "—".into(),
            };
            header(label.look_up()).child(
                self.editable(property, label.0, shown, value.unwrap_or_default(), cx)
                    .text_right()
                    .font_features(widgets::even_digits())
                    .bg(theme::lcd())
                    .rounded(px(5.)),
            )
        };
        // Swing, strength and range are for notes. Recordings have a list of their own.
        if regions.iter().all(|r| r.velocity.is_some()) {
            panel = panel.child(
                widgets::toggle("region-more", t!("More"), self.more)
                    .h(px(22.))
                    .child(widgets::chevron())
                    .on_click(cx.listener(|p, _, _, cx| {
                        p.more = !p.more;
                        cx.notify();
                    })),
            );
            if self.more {
                for field in QField::ALL {
                    panel = panel.child(number(
                        Text(field.label()),
                        Property::Quantize(field),
                        Some(field.value(self.q)),
                    ));
                }
            }
            if self.has_fx {
                panel = panel.child(
                    widgets::button("apply-midi-fx", t!("Apply MIDI Effects to Region"))
                        .h(px(24.))
                        .justify_center()
                        .on_click(cx.listener(|p, _, _, cx| {
                            cx.emit(RegionEvent::ApplyMidi(p.ids()));
                        })),
                );
            }
        }
        if regions.iter().all(|r| {
            r.transpose.is_some() && r.fine_tune.is_some() == regions[0].fine_tune.is_some()
        }) {
            panel = panel.child(number(
                n!("Transpose"),
                Property::Transpose,
                common(regions, |r| r.transpose)
                    .flatten()
                    .map(|n| format!("{n:+}")),
            ));
        }
        if regions.iter().all(|r| r.fine_tune.is_some()) {
            panel = panel.child(number(
                n!("Fine Tune"),
                Property::FineTune,
                common(regions, |r| r.fine_tune)
                    .flatten()
                    .map(|n| format!("{n:+}")),
            ));
        }
        if regions.iter().all(|r| r.velocity.is_some()) {
            panel = panel.child(number(
                n!("Velocity"),
                Property::Velocity,
                common(regions, |r| r.velocity)
                    .flatten()
                    .map(|n| format!("{n:+}")),
            ));
        }
        if regions.iter().all(|r| r.gain_db.is_some()) {
            panel = panel.child(number(
                n!("Gain"),
                Property::Gain,
                common(regions, |r| r.gain_db)
                    .flatten()
                    .map(|n| format!("{n:+.1}")),
            ));
        }
        if regions.iter().all(|r| r.fades_ms.is_some()) {
            for (label, property) in [
                (n!("Fade In"), Property::FadeIn),
                (n!("Fade Out"), Property::FadeOut),
            ] {
                let value = common(regions, |r| {
                    r.fades_ms
                        .map(|(a, b)| if property == Property::FadeIn { a } else { b })
                });
                panel = panel.child(number(
                    label,
                    property,
                    value.flatten().map(|ms| format!("{ms:.1}")),
                ));
            }
        }
        if regions.iter().all(|r| r.follow_tempo.is_some()) {
            let follow = common(regions, |r| r.follow_tempo).flatten();
            panel = panel.child(
                widgets::toggle(
                    "follow",
                    mixed(t!("Follow Tempo"), follow),
                    follow == Some(true),
                )
                .h(px(22.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.emit(RegionEvent::FollowTempo {
                        regions: this.ids(),
                        follow: follow != Some(true),
                    });
                })),
            );
        }
        if regions.iter().all(|r| r.fades_ms.is_some()) {
            use moss_project_model::FadeType;
            let stretch =
                common(regions, |r| r.stretch).map(|s| format!("{}", (s * 10000.).round() / 100.));
            panel = panel
                .child(number(n!("Stretch"), Property::Stretch, stretch))
                .child(
                    widgets::toggle("region-more", t!("More"), self.more)
                        .h(px(22.))
                        .child(widgets::chevron())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.more = !this.more;
                            cx.notify();
                        })),
                );
            if self.more {
                let reason = regions.iter().find_map(|r| r.reverse_reason);
                let checked = common(regions, |r| r.reverse) == Some(true);
                let reverse = widgets::checkbox("region-reverse", checked)
                    .child(t!("Reverse"))
                    .h(px(22.));
                panel = if let Some(reason) = reason {
                    panel
                        .child(
                            reverse
                                .opacity(0.5)
                                .cursor_default()
                                .tooltip(widgets::tip(reason)),
                        )
                        .child(div().text_xs().text_color(theme::text_dim()).child(reason))
                } else {
                    panel.child(reverse.on_click(cx.listener(move |this, _, _, cx| {
                        cx.emit(RegionEvent::Reverse {
                            regions: this.ids(),
                            reverse: !checked,
                        })
                    })))
                };
                let curve = |incoming| {
                    common(regions, |r| if incoming { r.curves.0 } else { r.curves.1 })
                        .map(|n| format!("{n:+}"))
                };
                panel = panel
                    .child(number(n!("In Curve"), Property::CurveIn, curve(true)))
                    .child(number(n!("Out Curve"), Property::CurveOut, curve(false)));
                let kind = common(regions, |r| r.fade_type);
                let buttons = [
                    ("Out", t!("Out" as fade), FadeType::Out),
                    ("X", "X", FadeType::X),
                    ("EqP", "EqP", FadeType::EqP),
                    ("X S", "X S", FadeType::XS),
                ];
                panel = panel.child(div().flex().gap_1().children(buttons.map(
                    |(id, label, value)| {
                        widgets::toggle(id, label, Some(value) == kind)
                            .flex_1()
                            .h(px(22.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.emit(RegionEvent::FadeType {
                                    regions: this.ids(),
                                    kind: value,
                                })
                            }))
                    },
                )));
            }
        }
        if let [region] = regions.as_slice()
            && let Some(version) = &region.version
        {
            let mut row = header(t!("Version"));
            let lines = version.lines();
            if lines.is_empty() {
                row = row.child(version.status);
            } else {
                panel =
                    panel.child(row.child(div().text_color(theme::text()).child(version.status)));
                row = div().w_full().child(widgets::popup(
                    "version",
                    lines,
                    &version.pinned,
                    self.version_open,
                    Some(&self.version_keys),
                    cx.listener(
                        |this, version: &Option<Option<u128>>, _, cx| match version {
                            Some(version) => this.pin_version(*version, cx),
                            None => {
                                this.version_open = !this.version_open;
                                this.version_keys.reset();
                                cx.notify();
                            }
                        },
                    ),
                ));
            }
            panel = panel.child(row);
        }
        panel.child(self.colours(cx))
    }

    fn pin_version(&mut self, version: Option<u128>, cx: &mut Context<Self>) {
        self.version_open = false;
        self.version_keys.reset();
        if let [region] = self.regions.as_slice() {
            let region = region.id;
            cx.emit(RegionEvent::PinVersion { region, version });
        }
        cx.notify();
    }

    fn colours(&self, cx: &Context<Self>) -> Div {
        let selected = common(&self.regions, |r| r.colour);
        let choices = std::iter::once(None)
            .chain((0..8).map(|i| Some(u32::from(theme::track(i).wave.to_rgb()) >> 8)));
        div()
            .flex()
            .h(px(24.))
            .items_center()
            .justify_between()
            .children(choices.enumerate().map(|(i, colour)| {
                let tip = if colour.is_none() {
                    t!("Use Track Color")
                } else {
                    t!("Set Region Color")
                };
                div()
                    .id(("region-color", i))
                    .debug_selector(|| format!("region-color-{i}"))
                    .size(px(18.))
                    .rounded_full()
                    .cursor_pointer()
                    .border_2()
                    .border_color(if Some(colour) == selected {
                        theme::text()
                    } else {
                        theme::card()
                    })
                    .bg(colour.map_or_else(theme::lcd, |c| gpui::rgb(c).into()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(colour.is_none(), |d| {
                        d.child(icon(Icon::Reset, 10.0, theme::text()))
                    })
                    .tooltip(widgets::tip(tip))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.emit(RegionEvent::SetColour {
                            regions: this.ids(),
                            colour,
                        })
                    }))
            }))
    }

    fn track_box(&self, cx: &Context<Self>) -> Div {
        let Some((track, name, kind)) = &self.track else {
            return box_frame().child(header(t!("Track")).child(t!("No Selection")));
        };
        let shape = match kind {
            StripKind::Audio => Icon::Wave,
            StripKind::Instrument => Icon::Keys,
            StripKind::Folder => Icon::Folder,
            StripKind::Bus | StripKind::Output => Icon::Mixer,
        };
        let mut panel = box_frame().child(
            header(t!("Track"))
                .child(icon(shape, 14.0, theme::text()))
                .child(self.editable(
                    Property::TrackName,
                    "track-name",
                    name.clone(),
                    name.clone(),
                    cx,
                )),
        );
        if *kind == StripKind::Audio
            && !self.regions.iter().any(|r| r.follow_tempo.is_some())
            && let Some(follow) = self.follow_tempo
        {
            let track = *track;
            panel = panel.child(
                widgets::toggle("follow", t!("Follow Tempo"), follow)
                    .h(px(22.))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(StripEvent::SetFollowTempo {
                            track,
                            follow: !follow,
                        })
                    })),
            );
        }
        panel
    }

    /// Use this before taking the inspector out of the window.
    pub fn close_popups(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        self.version_open = false;
        self.version_keys.reset();
        self.mixer.update(cx, |mixer, cx| mixer.close_popups(cx));
        cx.notify();
    }

    /// Before that, too. The hand can still be on a fader.
    pub fn let_go(&self, cx: &mut App) {
        self.mixer.update(cx, |mixer, cx| mixer.let_go(cx));
    }

    fn close_quantize(&mut self, choice: Option<Quantize>, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.take() {
            if let Some(previous) = menu.previous {
                previous.focus(w, cx);
            } else {
                w.blur(cx);
            }
            if let Some(quantize) = choice {
                cx.emit(RegionEvent::SetQuantize {
                    options: self.q,
                    regions: self.ids(),
                    quantize,
                });
            }
            cx.notify();
        }
    }

    fn quantize_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &self.menu else { return };
        widgets::keep_key(&e.keystroke, cx);
        match menu.keys.press(e, &[true; Quantize::ALL.len()], cx) {
            Some(MenuKey::Choose(line)) => self.close_quantize(Some(Quantize::ALL[line]), w, cx),
            Some(MenuKey::Close) => self.close_quantize(None, w, cx),
            None => cx.notify(),
        }
    }

    pub(super) fn shows_popup(&self, cx: &App) -> bool {
        self.menu.is_some() || self.mixer.read(cx).shows_menu(cx)
    }

    fn quantize_menu(&self, menu: &QuantizeMenu, cx: &Context<Self>) -> Div {
        let list = div()
            .occlude()
            .w(px(142.))
            .p_1()
            .floating()
            .track_focus(&menu.focus)
            .key_context("TextField")
            .on_key_down(cx.listener(Self::quantize_key))
            .children(Quantize::ALL.into_iter().enumerate().map(|(i, q)| {
                let row = div()
                    .id(q.label())
                    .debug_selector(|| q.label().into())
                    .h(px(23.))
                    .line_height(px(23.))
                    .px_2()
                    .cursor_pointer()
                    .rounded(px(5.))
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.close_quantize(Some(q), w, cx)),
                    )
                    .child(words::text("", q.label()));
                menu.keys.line(i, row)
            }));
        widgets::popup_at(
            menu.at,
            list,
            cx.listener(|this, _, w, cx| this.close_quantize(None, w, cx)),
        )
    }
}

/// The list of versions. The one of Quantize has a focus of its own.
impl Menus for Inspector {
    fn menu_lines(&self, _: &App) -> Vec<MenuLine<Self>> {
        let [region] = self.regions.as_slice() else {
            return Vec::new();
        };
        let version = region.version.iter().filter(|_| self.version_open);
        version
            .flat_map(RegionVersion::lines)
            .map(|(id, name)| {
                let pin = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                    this.pin_version(id, cx);
                };
                MenuLine::new("version", name, false, pin)
            })
            .collect()
    }

    fn menu_keys(&self) -> &MenuKeys {
        &self.version_keys
    }

    fn close_menu(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.version_open = false;
        self.version_keys.reset();
        cx.notify();
    }
}

fn common<T: PartialEq>(regions: &[RegionData], get: impl Fn(&RegionData) -> T) -> Option<T> {
    let value = get(regions.first()?);
    regions.iter().all(|r| get(r) == value).then_some(value)
}

fn box_frame() -> Div {
    div()
        .flex_none()
        .flex()
        .flex_col()
        .mx(px(6.))
        .mt(px(6.))
        .px(px(9.))
        .py(px(5.))
        .gap(px(2.))
        .rounded_lg()
        .bg(theme::card())
}

fn header(label: &'static str) -> Div {
    div().flex().items_center().h(px(26.)).gap_1().child(
        div()
            .w(px(70.))
            .truncate()
            .text_color(theme::text_dim())
            .child(label),
    )
}

impl Render for Inspector {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("inspector-panel")
            .flex_none()
            .w(px(2. * WIDTH))
            .h_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .bg(theme::panel())
            .text_color(theme::text())
            .text_size(px(12.))
            .child(self.region_box(cx))
            .child(self.track_box(cx))
            .child(
                div()
                    .flex_1()
                    .mt(px(6.))
                    .min_h(px(self.mixer.read(cx).minimum_height() + 1.))
                    .border_t_1()
                    .border_color(theme::border())
                    // Keep Stereo Out under the same pointer when selection clears.
                    .when(
                        self.track.as_ref().is_none_or(|t| t.2 == StripKind::Output),
                        |d| d.pl(px(WIDTH)),
                    )
                    .child(self.mixer.clone()),
            )
            .children(self.menu.as_ref().map(|menu| self.quantize_menu(menu, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mixer::examples::{region, strip};
    use gpui::{Modifiers, MouseDownEvent, TestAppContext, VisualTestContext, size};

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let at = cx.debug_bounds(id).unwrap().center();
        cx.simulate_click(at, Modifiers::default());
    }

    #[gpui::test]
    fn mixed_values_are_applied_to_the_whole_selection(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut inspector = Inspector::new(cx);
            let mut other = region();
            other.id = 99;
            other.muted = true;
            other.velocity = Some(4);
            inspector.set_data(
                vec![region(), other],
                Some(strip(0)),
                strip(7),
                Some(true),
                cx,
            );
            inspector
        });
        cx.simulate_resize(size(px(224.), px(720.)));
        let mut events = cx.events::<RegionEvent, _>(&view);
        assert!(cx.debug_bounds("follow").is_none());
        click(cx, "Mute");
        assert_eq!(
            events.try_recv().unwrap(),
            RegionEvent::SetMute {
                regions: vec![23, 99],
                muted: true
            }
        );
        click(cx, "quantize");
        click(cx, "1/16 Triplet");
        assert_eq!(
            events.try_recv().unwrap(),
            RegionEvent::SetQuantize {
                regions: vec![23, 99],
                options: Default::default(),
                quantize: Quantize::SixteenthTriplet
            }
        );
        click(cx, "quantize");
        cx.simulate_keystrokes("down escape");
        assert!(events.try_recv().is_err());
        let position = cx.debug_bounds("Velocity").unwrap().center();
        cx.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count: 2,
            first_mouse: false,
            modifiers: Modifiers::default(),
        });
        cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
        cx.simulate_input("-15");
        cx.simulate_keystrokes("enter");
        assert_eq!(
            events.try_recv().unwrap(),
            RegionEvent::SetVelocity {
                regions: vec![23, 99],
                offset: -15
            }
        );
    }

    #[gpui::test]
    fn audio_and_empty_selection_keep_output_in_place(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut inspector = Inspector::new(cx);
            let audio = RegionData {
                transpose: None,
                velocity: None,
                fades_ms: Some((0., 0.)),
                ..region()
            };
            inspector.set_data(vec![audio], Some(strip(1)), strip(7), Some(false), cx);
            inspector
        });
        cx.simulate_resize(size(px(224.), px(720.)));
        let mut events = cx.events::<StripEvent, _>(&view);
        for id in ["Transpose", "Velocity"] {
            assert!(cx.debug_bounds(id).is_none());
        }
        assert!(cx.debug_bounds("Gain").is_some());
        click(cx, "region-more");
        assert!(cx.debug_bounds("region-reverse").is_some());
        assert!(cx.debug_bounds("Q-Swing").is_none());
        click(cx, "region-more");
        click(cx, "follow");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::SetFollowTempo {
                track: 1,
                follow: true
            }
        );
        click(cx, "R");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::SetArmed {
                track: 1,
                armed: false,
                exclusive: false,
            }
        );
        view.update(cx, |v, cx| v.set_data(vec![], None, strip(7), None, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("Gain").is_none());
        assert!(cx.debug_bounds("strip-name").unwrap().center().x > px(WIDTH));
        click(cx, "peak");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::ResetPeak { track: 7 }
        );
    }
}
