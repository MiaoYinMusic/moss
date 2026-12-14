//! The same row of strips is used for the bottom panel and the inspector.

use std::{collections::HashMap, rc::Rc};

use gpui::{App, Context, Entity, EventEmitter, ScrollHandle, Window, div, prelude::*};

use crate::channel_strip::{ChannelStrip, Positions, RackRows, StripData, StripEvent, min_height};
use crate::plugin_menu::PluginCatalog;
use crate::theme;

/// The id of the track, linear amplitudes and the peak in dBFS.
pub type Levels = (u128, [f32; 2], f32);

#[derive(Default)]
pub struct Mixer {
    order: Vec<u128>,
    strips: HashMap<u128, Entity<ChannelStrip>>,
    catalog: Rc<PluginCatalog>,
    rack_scroll: ScrollHandle,
    pub(crate) preferred_height: f32,
}

impl EventEmitter<StripEvent> for Mixer {}

impl Mixer {
    /// Preserve gestures, editors and meter history when tracks move.
    pub fn set_data(&mut self, strips: Vec<StripData>, cx: &mut Context<Self>) {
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
