//! Edit instruments and samples, and choose presets.

use super::*;
use crate::piano_roll::key_name;
use crate::widgets::editor_paint::{rect, vertical};
use moss_project_model::{Zone, ZoneId};
use moss_project_session::{FileState, PADS, SAMPLE_RATE};

#[derive(Default)]
pub(super) struct Selection {
    pad: usize,
    pub(super) input: Option<u8>,
    zone: Option<ZoneId>,
    playing: Option<u8>,
    preset: Option<usize>,
    menu: bool,
    trim: Option<Trim>,
}

#[derive(Clone, Copy)]
struct Trim {
    id: ZoneId,
    handle: usize,
    x: Pixels,
    initial: Zone,
    preview: Zone,
    frames: u64,
}

fn button(text: impl Into<gpui::SharedString>, lit: bool) -> Div {
    centered()
        .rounded(px(5.))
        .bg(if lit {
            theme::accent_soft()
        } else {
            theme::control()
        })
        .text_color(if lit { theme::accent() } else { theme::text() })
        .cursor_pointer()
        .child(text.into())
}

impl Panel {
    pub(super) fn preset_button(&self, cx: &Context<Self>) -> Option<gpui::Stateful<Div>> {
        let names = match self.data.effect {
            Face::Instrument(i) => i.presets(),
            Face::Midi(fx) => fx.presets(),
            _ => return None,
        };
        if names.is_empty() {
            return None;
        }

        let name = self
            .selection
            .preset
            .and_then(|i| names.get(i))
            .copied()
            .unwrap_or("Presets");
        Some(
            widgets::findable(
                button(format!("{name}   ▾"), self.selection.menu).relative(),
                "instrument-presets",
                name,
            )
            .w(px(181.))
            .h(px(24.))
            .debug_selector(|| "instrument-presets".into())
            .id("instrument-presets")
            .accessibility_id("instrument-presets")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|p, _, _, cx| {
                    p.selection.menu = !p.selection.menu;
                    cx.notify();
                }),
            ),
        )
    }
    pub(super) fn preset_menu(&self, cx: &Context<Self>) -> Option<Div> {
        let names = match self.data.effect {
            Face::Instrument(i) => i.presets(),
            Face::Midi(fx) => fx.presets(),
            _ => return None,
        };
        if names.is_empty() {
            return None;
        }
        if !self.selection.menu {
            return None;
        }

        Some(
            area(
                f32::from(dimensions(self.data.effect).width) - 229.,
                32.,
                194.,
                10. + 26. * names.len() as f32,
            )
            .bg(theme::panel())
            .rounded(px(6.))
            .border_1()
            .border_color(theme::outline())
            .shadow_lg()
            .p(px(4.))
            .occlude()
            .on_mouse_down_out(cx.listener(|p, _, _, cx| {
                p.selection.menu = false;
                cx.notify();
            }))
            .children(names.into_iter().enumerate().map(|(i, name)| {
                widgets::findable(div().relative(), format!("preset-{i}"), name)
                    .w_full()
                    .h(px(26.))
                    .pl(px(10.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .id(("preset", i))
                    .debug_selector(move || format!("preset-{i}"))
                    .accessibility_id(format!("preset-{i}"))
                    .rounded(px(4.))
                    .hover(|s| s.bg(theme::control_hover()))
                    .child(name)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |p, _, _, cx| {
                            p.selection.menu = false;
                            p.selection.preset = Some(i);
                            cx.emit(PanelEvent::Preset(p.data.slot, i));
                            cx.notify();
                        }),
                    )
            })),
        )
    }
    pub(super) fn instrument(&self, kind: Instrument, cx: &Context<Self>) -> Div {
        let body = div().absolute().inset_0();
        match kind {
            Instrument::Synth => {
                let rows = [
                    (
                        "Oscillators",
                        [2016, 2017, 2018, 2019, 2020, 2021, 2022, 2023],
                    ),
                    ("Filter", [2000, 2001, 2002, 2003, 2004, 2031, 2005, 2014]),
                    (
                        "Envelopes",
                        [2006, 2007, 2008, 2009, 2010, 2011, 2012, 2013],
                    ),
                    (
                        "Modulation",
                        [2024, 2025, 2026, 2027, 2028, 2015, 2029, 2030],
                    ),
                ];
                body.children(rows.into_iter().enumerate().map(|(i, (name, ids))| {
                    self.group(area(10., 43. + 111. * i as f32, 878., 106.), name, &ids, cx)
                }))
            }
            Instrument::Drums => {
                let mut body = body;
                for (i, (key, name)) in PADS.into_iter().enumerate() {
                    let pad = widgets::findable(
                        button(name, self.selection.pad == i).relative(),
                        format!("pad-{key}"),
                        name,
                    )
                    .flex_col()
                    .gap(px(4.))
                    .size_full()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::text_dim())
                            .child(key_name(key)),
                    )
                    .id(("pad", i))
                    .debug_selector(move || format!("pad-{key}"))
                    .accessibility_id(format!("pad-{key}"))
                    .hover(|s| s.bg(theme::control_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |p, _, _, cx| {
                            p.selection.pad = i;
                            p.play(key, cx);
                        }),
                    );
                    body = body.child(
                        area(
                            12. + 148. * (i % 4) as f32,
                            45. + 67. * (3 - i / 4) as f32,
                            140.,
                            60.,
                        )
                        .child(pad),
                    );
                }
                let ids: [u16; 5] =
                    std::array::from_fn(|j| 2100 + (self.selection.pad * 5 + j) as u16);
                body.child(self.group(
                    area(12., 316., 584., 111.),
                    PADS[self.selection.pad].1,
                    &ids,
                    cx,
                ))
            }
            Instrument::Sampler => self.sampler(body, cx),
        }
    }
    fn play(&mut self, key: u8, cx: &mut Context<Self>) {
        self.selection.playing = Some(key);
        cx.emit(PanelEvent::Play(self.data.slot, key, true));
        cx.notify();
    }
    fn sampler(&self, body: Div, cx: &Context<Self>) -> Div {
        let rows = [
            [2040, 2000, 2001, 2002, 2003, 2004, 2005, 2015, 2014],
            [2006, 2007, 2008, 2009, 2010, 2011, 2012, 2013, 0],
        ];
        let mut body = body.children(rows.iter().enumerate().map(|(i, row)| {
            let ids = &row[..9 - i];
            self.row(
                area(10., 356. + i as f32 * 97., 878., 90.)
                    .bg(theme::card())
                    .rounded(px(6.)),
                ids,
                cx,
            )
        }));
        let zones = &self.data.zones;
        let current = zones
            .iter()
            .position(|z| Some(z.id) == self.selection.zone)
            .unwrap_or(0);
        let Some(view) = zones.get(current) else {
            return body.child(
                area(10., 45., 878., 300.)
                    .bg(theme::lcd())
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(15.))
                    .child("Drop an audio file or region here to load a sample"),
            );
        };
        let id = view.id;
        let z = self.selection.trim.map_or(view.zone, |t| t.preview);
        let frames = view
            .peaks
            .as_ref()
            .map_or(z.end, |peaks| peaks.frames() as u64)
            .max(1);
        let wave = area(10., 45., 878., 163.).bg(theme::lcd()).rounded(px(6.));
        let mut wave = if let Some(peaks) = view.peaks.clone() {
            let slices: Vec<_> = zones
                .iter()
                .filter(|s| s.zone.file == z.file && s.id != id)
                .map(|s| s.zone.start)
                .collect();
            wave.child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        let scale = b.size.width / (frames as f32);
                        let x = |n: u64| b.left() + scale * (n as f32);
                        let region = Rect::from_corners(
                            point(x(z.start), b.top()),
                            point(x(z.end), b.bottom()),
                        );
                        rect(w, region, theme::accent_soft());
                        if let Some((a, end)) = z.sustain {
                            rect(
                                w,
                                Rect::from_corners(point(x(a), b.top()), point(x(end), b.bottom())),
                                theme::cycle().opacity(0.13),
                            );
                        }
                        let level = peaks.level_for((frames / 878) as usize);
                        for i in 0..878 {
                            let start = (i * frames / 878) as usize;
                            let end = (((i + 1) * frames / 878) as usize).max(start + 1);
                            let (lo, hi) = peaks.range(level, start..end);
                            let y = b.center().y;
                            vertical(
                                w,
                                b.left() + px(i as f32),
                                y - px(hi * 59.),
                                y - px(lo * 59.) + px(1.),
                                theme::accent(),
                            );
                        }
                        for &slice in &slices {
                            vertical(w, x(slice), b.top(), b.bottom(), theme::text_dim());
                        }
                    },
                )
                .size_full(),
            )
        } else {
            let status = match view.state {
                FileState::Downloading(v) => format!("Receiving sample   {:.0}%", 100. * v),
                FileState::Loading(v) => format!("Loading sample   {:.0}%", 100. * v),
                FileState::Damaged => "Unreadable sample · Load another file".into(),
                _ => "Waiting for sample · This zone is silent".into(),
            };
            wave.flex().items_center().justify_center().child(status)
        };
        let mut markers = vec![(z.start, "Start", 0.), (z.end, "End", 0.)];
        if let Some((a, b)) = z.sustain {
            markers.extend([
                (a, "Loop In", 142.),
                (b, "Loop Out", 142.),
                (b - z.crossfade, "Fade", 116.),
            ])
        }
        for (handle, (at, label, y)) in markers.into_iter().enumerate() {
            let x = (878. * at as f32 / frames as f32).clamp(0., 876.);
            let color = if handle < 2 {
                theme::accent()
            } else {
                theme::cycle()
            };
            let left = if handle == 1 || handle == 3 {
                x - 58.
            } else {
                x
            };
            wave = wave.child(area(x, 0., 1., 163.).bg(color)).child(
                widgets::findable(
                    area(left.clamp(0., 818.), y, 60., 21.),
                    format!("sample-{handle}"),
                    label,
                )
                .rounded(px(4.))
                .bg(color)
                .text_color(theme::on(color))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.))
                .child(label)
                .cursor(CursorStyle::ResizeLeftRight)
                .debug_selector(move || format!("sample-{handle}"))
                .id(("sample", handle))
                .accessibility_id(format!("sample-{handle}"))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |p, e: &MouseDownEvent, _, cx| {
                        p.selection.trim = Some(Trim {
                            id,
                            handle,
                            x: e.position.x,
                            initial: z,
                            preview: z,
                            frames,
                        });
                        cx.notify();
                    }),
                ),
            );
        }
        body = body.child(wave);
        let first = current / 10 * 10;
        for (i, s) in zones.iter().enumerate().skip(first).take(10) {
            let key = s.zone.root;
            let name = if s.state == FileState::Ready {
                key_name(key)
            } else {
                "Waiting".into()
            };
            let zone = s.id;
            body = body.child(
                area(45. + (i - first) as f32 * 81., 217., 76., 52.).child(
                    widgets::findable(
                        button(name, i == current).relative(),
                        format!("zone-{i}"),
                        format!("Key {}", key_name(key)),
                    )
                    .flex_col()
                    .size_full()
                    .child(
                        div()
                            .text_color(theme::text_dim())
                            .text_size(px(10.))
                            .child(match s.zone.keys {
                                (low, high) if low == high => key_name(low),
                                (low, high) => format!("{} – {}", key_name(low), key_name(high)),
                            }),
                    )
                    .debug_selector(move || format!("zone-{i}"))
                    .id(("zone", i))
                    .accessibility_id(format!("zone-{i}"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |p, _, _, cx| {
                            p.selection.zone = Some(zone);
                            p.play(key, cx);
                        }),
                    ),
                ),
            );
        }
        for (x, text, index) in [
            (10., "‹", current.saturating_sub(1)),
            (858., "›", (current + 1).min(zones.len() - 1)),
        ] {
            let zone = zones[index].id;
            body = body.child(area(x, 217., 30., 52.).child(
                button(text, false).size_full().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |p, _, _, cx| {
                        p.selection.zone = Some(zone);
                        cx.notify();
                    }),
                ),
            ));
        }
        for (i, label) in ["Loop", "Reverse", "Map from C1", "Remove"]
            .into_iter()
            .enumerate()
        {
            let lit = match i {
                0 => z.sustain.is_some(),
                1 => z.reverse,
                _ => false,
            };
            body = body.child(
                area(10. + 112. * i as f32, 280., 105., 28.).child(
                    widgets::findable(
                        button(label, lit).relative(),
                        format!("sampler-{label}"),
                        label,
                    )
                    .size_full()
                    .debug_selector(move || format!("sampler-{label}"))
                    .id(("sampler", i))
                    .accessibility_id(format!("sampler-{label}"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |p, _, _, cx| {
                            let mut next = z;
                            match i {
                                0 => {
                                    next.sustain = z.sustain.is_none().then_some((z.start, z.end));
                                    next.crossfade = 0;
                                }
                                1 => next.reverse = !z.reverse,
                                2 => return cx.emit(PanelEvent::Map(p.data.slot)),
                                _ => return cx.emit(PanelEvent::Remove(id)),
                            }
                            cx.emit(PanelEvent::Zone(id, next));
                        }),
                    ),
                ),
            );
        }
        let summary = format!(
            "Zone {} of {}    ·    {:.3} – {:.3} s    ·    Fade {:.0} ms",
            current + 1,
            zones.len(),
            z.start as f64 / SAMPLE_RATE,
            z.end as f64 / SAMPLE_RATE,
            z.crossfade as f64 / SAMPLE_RATE * 1000.
        );
        body = body.child(area(465., 286., 420., 20.).child(summary));
        let fields = [
            format!("Root {}", key_name(z.root)),
            format!("Low {}", key_name(z.keys.0)),
            format!("High {}", key_name(z.keys.1)),
            format!("Vel Lo {}", z.velocities.0),
            format!("Vel Hi {}", z.velocities.1),
            format!("{:.1} dB", z.gain_db),
            format!("Pan {:.2}", z.pan),
            format!("{:.0} ct", z.cents),
            format!("Choke {}", z.choke),
        ];
        for (i, label) in fields.into_iter().enumerate() {
            body = body.child(
                area(10. + 98. * i as f32, 317., 93., 29.).child(
                    widgets::findable(
                        button(label.clone(), false).relative(),
                        format!("zone-field-{i}"),
                        label,
                    )
                    .size_full()
                    .cursor(CursorStyle::ResizeUpDown)
                    .id(("zone-field", i))
                    .accessibility_id(format!("zone-field-{i}"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |p, e: &MouseDownEvent, _, cx| {
                            p.selection.trim = Some(Trim {
                                id,
                                handle: 5 + i,
                                x: e.position.y,
                                initial: z,
                                preview: z,
                                frames,
                            });
                            cx.notify();
                        }),
                    ),
                ),
            );
        }
        body
    }

    pub(super) fn sample_tracker(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.selection.playing.is_none() && self.selection.trim.is_none() {
            return None;
        }
        let view = cx.weak_entity();
        Some(widgets::pointer_tracker(move |pos, _, cx| {
            let _ = view.update(cx, |p, cx| {
                if let Some(pos) = pos {
                    if let Some(t) = p.selection.trim.as_mut() {
                        t.move_to(if t.handle < 5 { pos.x } else { pos.y });
                        cx.notify();
                    }
                } else {
                    if let Some(key) = p.selection.playing.take() {
                        cx.emit(PanelEvent::Play(p.data.slot, key, false));
                    }
                    if let Some(t) = p.selection.trim.take()
                        && t.preview != t.initial
                    {
                        cx.emit(PanelEvent::Zone(t.id, t.preview));
                    }
                    cx.notify();
                }
            });
        }))
    }
}

impl Trim {
    fn move_to(&mut self, x: Pixels) {
        if self.handle >= 5 {
            let d = f64::from(f32::from(self.x - x));
            let shift = |n: u8| n.saturating_add_signed(d.round() as i8).min(127);
            let mut z = self.initial;
            match self.handle - 5 {
                0 => z.root = shift(z.root),
                1 => z.keys.0 = shift(z.keys.0).min(z.keys.1),
                2 => z.keys.1 = shift(z.keys.1).max(z.keys.0),
                3 => z.velocities.0 = shift(z.velocities.0).clamp(1, z.velocities.1),
                4 => z.velocities.1 = shift(z.velocities.1).max(z.velocities.0),
                5 => z.gain_db = (z.gain_db + d * 0.25).clamp(-96., 24.),
                6 => z.pan = (z.pan + d * 0.01).clamp(-1., 1.),
                7 => z.cents = (z.cents + d).clamp(-1200., 1200.),
                _ => z.choke = shift(z.choke),
            }
            self.preview = z;
            return;
        }
        let delta = (f64::from(f32::from(x - self.x)) * self.frames as f64 / 878.).round() as i64;
        let mut z = self.initial;
        let (mut a, mut b) = z.sustain.unwrap_or((z.start, z.end));
        let shift = |n: u64| n.saturating_add_signed(delta);
        match self.handle {
            0 => z.start = shift(z.start).min(z.end - 1),
            1 => z.end = shift(z.end).min(self.frames).max(z.start + 1),
            2 => a = shift(a).clamp(z.start, b - 1),
            3 => b = shift(b).clamp(a + 1, z.end),
            _ => z.crossfade = z.crossfade.saturating_add_signed(-delta),
        }
        if z.sustain.is_some() {
            a = a.clamp(z.start, z.end - 1);
            b = b.clamp(a + 1, z.end);
            z.crossfade = z.crossfade.min((b - a) / 2);
            z.sustain = Some((a, b));
        }
        self.preview = z;
    }
}
