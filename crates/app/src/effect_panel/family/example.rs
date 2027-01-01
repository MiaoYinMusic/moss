//! Family frames for hidden tests and screenshots.

use super::*;
use drawing::{spot, straight};
use live::{Picture, Wants};
use parts::look::{GREEN, Ring::*, Slot, Way, choice, detail_card, grip_at, knob_row, signal};
use parts::tags::{Side, names};
use pull::Pull;
use sketch::Sketch;
use std::rc::Rc;
use widgets::parameters::Lines;

pub(in crate::effect_panel) mod dynamics;
pub(in crate::effect_panel) mod notes;
pub(in crate::effect_panel) mod random;
pub(in crate::effect_panel) mod tiles;

const TYPE: u16 = 0;
const SIZE: u16 = 1;
const DECAY: u16 = 2;
const PRE_DELAY: u16 = 3;
const DRY: u16 = 10;
const WET: u16 = 11;
const PRE_DELAY_NOTE: u16 = 17;

pub(in crate::effect_panel) const REVERB: Family = Family {
    sizes: |_| &[Layout::EFFECT],
    title: |_, _, _| Vec::new(),
    aside: |panel| is_on_a_bus(&panel.data).then_some(FROM_THE_TRACK),
    stage,
    cards,
    notes,
    live: || Box::new(Reverb::default()),
    sketch: |values, size| Sketch::wave(&tail(values), size),
    own: None,
};

fn tail(values: &BTreeMap<u16, f64>) -> Vec<f32> {
    (0..32)
        .map(|i| {
            let t = i as f32 / 32.;
            (t * 74.).sin() * (1. - t).powf(2. / values[&DECAY] as f32)
        })
        .collect()
}

#[cfg(feature = "capture")]
pub(in crate::effect_panel) const OTHERS: Family = Family {
    notes: |shown| {
        let mut notes = notes(shown);
        for id in [SIZE, 5] {
            notes.entry(id).or_default().hand = Some("Anna".into());
        }
        notes
    },
    ..REVERB
};

// The words of the examples are not in the language files, because no released Moss has them.
const FROM_THE_TRACK: &str = "Dry comes from the track";

/// A bus that only gets sends plays no dry sound, because the tracks are heard already.
fn is_on_a_bus(data: &PanelData) -> bool {
    data.fitted.contains(&(DRY, Some(0.)))
}

/// Without reverb in the sound, what shapes it has no effect, and Dry has none on such a bus.
fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let is_zero = |id| shown.heard.get(&id) == Some(&0.);
    let mut quiet = BTreeMap::new();
    if is_zero(WET) {
        quiet.extend((0..DRY).map(|id| (id, "Wet is at 0 %")));
    }
    if is_zero(DRY) && is_on_a_bus(shown.data) {
        quiet.insert(DRY, FROM_THE_TRACK);
    }
    let note = |(id, quiet)| {
        let note = Note {
            quiet: Some(quiet),
            ..Note::default()
        };
        (id, note)
    };
    let mut notes: BTreeMap<_, _> = quiet.into_iter().map(note).collect();
    // So far the sound goes in this time.
    let meters = shown.values[&PRE_DELAY] * 0.343;
    notes.entry(PRE_DELAY).or_default().also = Some(format!("{meters:.0} m"));
    let color = signal(shown.is_on, GREEN);
    let sign = move |item| first_sound(item, color);
    notes.entry(TYPE).or_default().lines = Lines::Signs(Rc::new(sign));
    // T, plain and D below each other.
    let note = notes.entry(PRE_DELAY_NOTE).or_default();
    note.lines = Lines::Grid(3);
    note.name = Some("Note");
    notes
}

/// How fast a type of space rises, and how it fades.
fn first_sound(space: usize, color: Hsla) -> Div {
    let value = |id| match id {
        TYPE => space as f64,
        _ => Effect::Reverb.parameters()[usize::from(id)].default,
    };
    let echoes = moss_effects::reverb_echoes(&value, 120.);
    let arrives = (echoes.arrives_ms - echoes.pre_ms) as f32;
    let bars = (0..11u8).map(|i| {
        let t = f32::from(i) / 10.;
        let h = 13. * (-2. * t).exp() * ((t + 0.04) * 330. / arrives).min(1.);
        area(1.25 + 2.2 * f32::from(i), 15. - h, 1.5, h).bg(color)
    });
    div().relative().w(px(26.)).h(px(16.)).children(bars)
}

fn plot(layout: Layout) -> Frame {
    let (x, y, w, h) = layout.stage();
    (x + 54., y + 46., w - 78., h - 62.)
}

fn end(decay: f64, size: f64, w: f32, h: f32) -> (f32, f32) {
    let unit = |id: u16, value| Effect::Reverb.parameters()[id as usize].to_unit(value) as f32;
    (
        w * (0.12 + 0.86 * unit(DECAY, decay)),
        h * (0.94 - 0.4 * unit(SIZE, size)),
    )
}

pub(in crate::effect_panel) fn tail_at(params: &Parameters, layout: Layout) -> Pos {
    let (x, y, w, h) = plot(layout);
    let (end_x, end_y) = end(params.value(DECAY), params.value(SIZE), w, h);
    point(px(x) + px(end_x), px(y) + px(end_y))
}

fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let (right, top, wide, _) = layout.stage_end();
    div()
        .child(area(right + wide - 98., top + 3., 98., 24.).child(choice(params, TYPE)))
        .child(area(right + wide - 262., top + 7., 90., 16.).child(t!("Level")))
        .child(tail_handle(panel, layout, cx))
}

fn tail_handle(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let (x, y, w, h) = plot(layout);
    let pull = Pull::new(
        "reverb-tail".into(),
        Some((DECAY, 0.86 * w)),
        Some((SIZE, 0.4 * h)),
    );
    let at = tail_at(params, layout) - point(px(x), px(y));
    // Clear of the lines, with a line of its own to the grip.
    let beside = Side::At(at + point(px(24.), px(-28.)));
    let inside = Bounds::new(Pos::default(), size(px(w), px(h)));
    let name = look::name(params, at, &[DECAY, SIZE]);
    let name = name.side(beside).within(inside);
    area(x, y, w, h)
        .child(names(vec![name], Vec::new()).size_full())
        .child(grip_at(params, at, Way::Both, pull))
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let dials = [
        Slot::new(DECAY, Large),
        Slot::new(PRE_DELAY, Middle).wide(156.),
        Slot::new(SIZE, Middle),
        Slot::new(9, Small),
        Slot::new(DRY, Middle),
        Slot::new(WET, Large),
    ];
    let [tone, texture] = Layout::split(layout.cards(), None);
    let color = signal(on, GREEN);
    let tail = drawing::sketch(&tail(params.values()), color);
    let taps = drawing::sketch(&[0., 1., -0.8, 0.7, -0.5, 0.4, -0.3, 0.2, 0.], color);

    div()
        .child(knob_row(layout.knobs(), n!("Reverb"), params, on, dials))
        .child(detail_card(tone, n!("Tone"), tail, params, &[4, 5, 6]))
        .child(detail_card(
            texture,
            n!("Texture"),
            taps,
            params,
            &[8, 7, PRE_DELAY_NOTE],
        ))
}

#[derive(Default)]
struct Reverb {
    level: [f32; 2],
}

impl Alive for Reverb {
    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let old = std::mem::replace(&mut self.level, news.meters.output);
        Wants::pictures(old != self.level)
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let (right, top, wide, _) = layout.stage_end();
        vec![
            tail_picture(shown, layout),
            level_picture(shown, (right + wide - 168., top + 8., 64., 14.), self.level),
        ]
    }
}

fn tail_picture(shown: &Shown, layout: Layout) -> Picture {
    let (_, _, w, h) = plot(layout);
    let heard = (shown.heard[&DECAY], shown.heard[&SIZE]);
    let set = (shown.values[&DECAY], shown.values[&SIZE]);
    let heard_at = end(heard.0, heard.1, w, h);
    let set_at = end(set.0, set.1, w, h);
    let color = signal(shown.is_on, GREEN);
    Picture {
        at: plot(layout),
        of: vec![heard.0, heard.1, set.0, set.1],
        draw: Box::new(move |b| {
            let tail = |(x, y): (f32, f32), band: f32| {
                let peak = h * (0.1 + 0.55 * band);
                (0..49)
                    .map(|i| {
                        let t = i as f32 / 48.;
                        let rise = (t / 0.08).min(1.);
                        let fall = ((t - 0.08) / 0.92).max(0.).powf(0.7);
                        b.origin + point(px(t * x), px(h + (peak - h) * rise + (y - peak) * fall))
                    })
                    .collect::<Vec<_>>()
            };
            let mut shapes: Vec<_> = (0..18)
                .filter_map(|n| {
                    let band = n as f32 / 17.;
                    straight(&tail(heard_at, band), 1.2, color.opacity(0.35 + 0.6 * band))
                })
                .collect();
            if heard != set {
                let white = gpui::Hsla::from(gpui::rgb(0xffffff));
                shapes.extend(straight(&tail(set_at, 0.5), 1.4, white.opacity(0.55)));
                let at = b.origin + point(px(heard_at.0), px(heard_at.1));
                shapes.extend(spot(at, 3., white));
            }
            shapes
        }),
    }
}

fn level_picture(shown: &Shown, at: Frame, [l, r]: [f32; 2]) -> Picture {
    let color = signal(shown.is_on, GREEN);
    let bars = (l.max(r).clamp(0., 1.).sqrt() * 16.).round() as usize;
    Picture {
        at,
        of: vec![bars as f64],
        draw: Box::new(move |b| {
            (0..bars)
                .filter_map(|i| {
                    let a = b.origin + point(px(2. + 4. * i as f32), px(1.));
                    straight(&[a, a + point(px(0.), px(12.))], 2., color)
                })
                .collect()
        }),
    }
}

/// The pictures of `--capture`.
#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures {
    use super::*;
    use crate::effect_panel::capture::{
        EXAMPLE_METERS, FamilyCapture, open_list, parameters, press_tab, readings,
    };
    use gpui::{MouseMoveEvent, PlatformInput};

    const PLAIN: FamilyCapture =
        FamilyCapture::new(Face::Fx(Effect::Reverb), Layout::EFFECT, &REVERB);

    pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
        ("effect-family", PLAIN),
        (
            "effect-family-presets",
            FamilyCapture {
                browse: true,
                ..PLAIN
            },
        ),
        (
            "effect-family-focus",
            FamilyCapture {
                input: Some(tab),
                ..PLAIN
            },
        ),
        (
            "effect-family-hand",
            FamilyCapture {
                input: Some(pull_tail),
                ..PLAIN
            },
        ),
        (
            "effect-family-list",
            FamilyCapture {
                input: Some(|panels, w, cx| open_list(panels, TYPE, w, cx)),
                ..PLAIN
            },
        ),
        (
            "effect-family-grid",
            FamilyCapture {
                input: Some(|panels, w, cx| open_list(panels, PRE_DELAY_NOTE, w, cx)),
                ..PLAIN
            },
        ),
        (
            "effect-family-typed",
            FamilyCapture {
                browse: true,
                input: Some(type_at_tail),
                ..PLAIN
            },
        ),
        (
            "effect-family-form",
            FamilyCapture {
                browse: true,
                input: Some(save_as),
                ..PLAIN
            },
        ),
        (
            "effect-family-others",
            FamilyCapture {
                family: &OTHERS,
                ..PLAIN
            },
        ),
        (
            "effect-family-automation",
            FamilyCapture {
                prepare: Some(automation),
                ..PLAIN
            },
        ),
        (
            "effect-family-quiet",
            FamilyCapture {
                prepare: Some(quiet),
                ..PLAIN
            },
        ),
        (
            "effect-family-bus",
            FamilyCapture {
                prepare: Some(bus),
                ..PLAIN
            },
        ),
        (
            "effect-family-off",
            FamilyCapture {
                prepare: Some(off),
                ..PLAIN
            },
        ),
    ];

    /// To the first knob, behind the title and the preset.
    fn tab(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
        let params = parameters(panels, cx);
        while params.read(cx).focused(w).is_none() {
            press_tab(w, cx);
        }
    }

    fn save_as(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
        let panel = panels.read(cx).get(1).expect("the window").panel.clone();
        panel.update(cx, |panel, cx| panel.open_form(None, w, cx));
        w.draw(cx).clear(cx);
        press_tab(w, cx);
    }

    fn type_at_tail(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
        press_tail(panels, 2, w, cx);
    }

    fn press_tail(
        panels: &Entity<Panels>,
        click_count: usize,
        w: &mut Window,
        cx: &mut App,
    ) -> Pos {
        let at = {
            let floating = panels.read(cx).get(1).expect("the Reverb window");
            let panel = floating.panel.read(cx);
            let layout = panel.layout(w).expect("the family layout");
            floating.origin.expect("the window has been placed")
                + tail_at(panel.parameters.read(cx), layout)
        };
        w.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                position: at,
                button: MouseButton::Left,
                click_count,
                ..MouseDownEvent::default()
            }),
            cx,
        );
        at
    }

    fn pull_tail(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
        let at = press_tail(panels, 1, w, cx);
        w.refresh();
        w.draw(cx).clear(cx);
        w.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at + point(px(-40.), px(-20.)),
                pressed_button: Some(MouseButton::Left),
                ..MouseMoveEvent::default()
            }),
            cx,
        );
    }

    fn automation(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
        let heard = BTreeMap::from([(1, 142.), (2, 4.9), (3, 86.)]);
        data.automated.extend(heard.keys().copied());
        let slot = data.slot;
        panels.set_data(vec![data], cx);
        panels.hear(
            slot,
            &News {
                meters: EXAMPLE_METERS,
                ..News::quiet(&heard)
            },
            cx,
        );
    }

    fn quiet(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
        data.values.insert(11, 0.);
        panels.set_data(vec![data], cx);
        readings(panels, cx);
    }

    /// On a strip that only gets sends, where the song asks for no Dry.
    fn bus(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
        let fitted = [(10, 0.), (11, 100.)];
        data.values.extend(fitted);
        data.sound.knobs.extend(fitted);
        data.fitted = fitted.map(|(id, value)| (id, Some(value))).to_vec();
        panels.set_data(vec![data], cx);
        readings(panels, cx);
    }

    fn off(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
        data.bypassed = true;
        panels.set_data(vec![data], cx);
        readings(panels, cx);
    }
}

#[cfg(test)]
pub(in crate::effect_panel) mod tests {
    use super::*;
    use gpui::{FocusHandle, TestAppContext, VisualTestContext};

    pub(in crate::effect_panel) fn open_example<'a>(
        cx: &'a mut TestAppContext,
        device: Face,
        family: &'static Family,
    ) -> (Entity<Panels>, &'a mut VisualTestContext) {
        let (panels, cx) = cx.add_window_view(|_, cx| {
            let sound = Sound {
                device: Some(device),
                ..Sound::default()
            };
            let mut data = preview::data(device, 7, sound);
            if device == Face::Midi(MidiEffect::Velocity) {
                notes::set_limits(&mut data);
            }
            let mut panels = Panels::default();
            panels.open_as(data, Some(family), cx);
            panels
        });
        cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 480.)));
        (panels, cx)
    }

    #[gpui::test]
    fn nothing_of_the_examples_vanishes_without_retina(cx: &mut TestAppContext) {
        let looks = [homes::Look::default()];
        for (device, family) in [
            (Face::Fx(Effect::Reverb), &REVERB),
            (Face::Fx(Effect::Compressor), &dynamics::DYNAMICS),
            (Face::Midi(MidiEffect::Velocity), &notes::NOTES),
            (Face::Midi(MidiEffect::Randomizer), &random::RANDOM),
            (Face::Instrument(Instrument::Drums), &tiles::TILES),
        ] {
            homes::nothing_vanishes_without_retina(device, family, &looks, cx);
        }
    }

    struct Host {
        panels: Entity<Panels>,
        focus: FocusHandle,
        tabs: usize,
        spaces: usize,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .track_focus(&self.focus)
                .child(self.panels.clone())
                .capture_key_down(cx.listener(|host, event: &KeyDownEvent, w, cx| {
                    let typing = w
                        .context_stack()
                        .into_iter()
                        .any(|it| it.contains("TextField"));
                    let handled = host
                        .panels
                        .update(cx, |panels, cx| panels.page_key(event, typing, w, cx));
                    if handled {
                        if event.keystroke.key == "tab" {
                            host.tabs += 1;
                        }
                        cx.stop_propagation();
                    }
                }))
                .on_key_down(cx.listener(|host, event: &KeyDownEvent, _, _| {
                    if event.keystroke.key == "space" {
                        host.spaces += 1;
                    }
                }))
        }
    }

    #[gpui::test]
    fn a_family_tabs_from_the_search_and_space_still_reaches_the_window(cx: &mut TestAppContext) {
        let (host, cx) = cx.add_window_view(|w, cx| {
            let focus = cx.focus_handle();
            focus.focus(w, cx);
            let panels = cx.new(|cx| {
                let mut panels = Panels::default();
                let device = Face::Fx(Effect::Reverb);
                let sound = Sound {
                    device: Some(device),
                    ..Sound::default()
                };
                panels.open_as(preview::data(device, 7, sound), Some(&REVERB), cx);
                panels
            });
            Host {
                panels,
                focus,
                tabs: 0,
                spaces: 0,
            }
        });
        cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 480.)));
        let panels = cx.read(|cx| host.read(cx).panels.clone());
        let panel = cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone());
        let params = cx.read(|cx| panel.read(cx).parameters.clone());
        let in_panel = |w: &mut Window, cx: &mut App| {
            assert!(params.read(cx).has_focus(w));
            w.focused(cx).unwrap()
        };

        cx.simulate_keystrokes("tab");
        let first = cx.update(in_panel);
        cx.simulate_keystrokes("tab shift-tab space");
        assert_eq!(cx.update(in_panel), first);
        cx.read(|cx| assert_eq!((host.read(cx).tabs, host.read(cx).spaces), (3, 1)));

        cx.update(|w, cx| params.update(cx, |p, cx| p.type_value(DECAY, w, cx)));
        cx.simulate_keystrokes("tab");
        cx.read(|cx| assert_eq!(host.read(cx).tabs, 3));
        cx.update(|_, cx| assert!(params.update(cx, Parameters::escape)));

        cx.update(|w, cx| panel.update(cx, |p, cx| p.search(w, cx)));
        cx.run_until_parked();
        cx.update(|w, cx| {
            let p = panel.read(cx);
            assert!(p.is_browsing());
            assert!(p.browser.has_focus(w, cx));
        });
        cx.simulate_keystrokes("tab space");
        cx.update(in_panel);
        cx.read(|cx| assert_eq!((host.read(cx).tabs, host.read(cx).spaces), (4, 2)));

        // The keys of the list are not for a control that has the focus ring.
        while cx.update(|w, cx| params.read(cx).focused(w)) != Some(0) {
            cx.simulate_keystrokes("tab");
        }
        let usual = cx.read(|cx| params.read(cx).value(0));
        cx.simulate_keystrokes("right enter");
        cx.read(|cx| {
            assert_eq!(params.read(cx).value(0), usual + 1.);
            assert!(params.read(cx).has_menu() && panel.read(cx).is_browsing());
        });
    }
}
