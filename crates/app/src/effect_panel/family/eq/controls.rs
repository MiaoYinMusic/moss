//! The controls at the title, above the plot, and on the selected band's card.

use super::*;
use crate::widgets::icons::icon;
use crate::widgets::parameters::{Press, button};
use gpui::{BoxShadow, FontWeight, SharedString, rgba};
use look::{Ring, Slot};
use parts::{Frame, placed};

const SCALES: [u8; 3] = [6, 12, 24];
const CELL: f32 = 94.;
const STRIDE: f32 = 98.;

pub(super) fn title(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Placed {
    let (frame, chain) = panel.title_side_chain(layout, cx);
    if panel.data.side_chain.is_none() {
        return vec![(frame, chain)];
    }
    let (_, live) = panel.family.as_ref().expect("a family window");
    let (own, shown) = (panel.own::<Eq>(cx), live.read(cx).shown());
    // A curve can give a band its Range, too.
    let moves = |curves: &plot::Curves| curves.bands.iter().any(|band| band.travel.is_some());
    if moves(&own.set(&shown)) || moves(&own.heard(&shown)) {
        return vec![(frame, chain)];
    }
    let (x, y, w, h) = frame;
    let room = 206.;
    let row = div()
        .size_full()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(12.))
        .child(
            div()
                .max_w(px(room - 12.))
                .truncate()
                .text_size(px(12.))
                .text_color(theme::text_dim())
                .debug_selector(|| "side-chain-hint".into())
                .child(t!("Set a Range to use Side Chain")),
        )
        .child(chain.w_auto().max_w(px(w)).flex_none());
    vec![((x - room, y, w + room, h), row)]
}

pub(super) fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let own = panel.own::<Eq>(cx);
    let (start, y, ..) = layout.stage_end();
    let right = layout.width - 24.;
    let label_end = right - 238.;
    let solo = alone(panel, cx).map(|n| {
        look::notice(
            panel,
            "solo-notice",
            t!("Solo {n}", n).into(),
            |panel, cx| {
                panel.solo = false;
                cx.notify();
            },
            cx,
        )
    });
    let analyzer = look::own_choice(
        panel,
        "analyzer",
        n!("Analyzer"),
        Analyzer::ALL.map(Analyzer::name).into(),
        (own.analyzer as usize, None),
        |panel, item, cx| panel.tell(cx, |eq: &mut Eq| eq.analyzer = Analyzer::ALL[item]),
        cx,
    );
    let chosen = SCALES.iter().position(|&db| db == own.scale);
    let chosen = chosen.expect("an EQ scale");
    let scale = look::own_choice_named(
        panel,
        "scale",
        t!("Scale" as eq),
        SCALES
            .map(|db| SharedString::from(t!("±{db} dB", db)))
            .into(),
        (chosen, None),
        |panel, item, cx| panel.tell(cx, |eq: &mut Eq| eq.scale = SCALES[item]),
        cx,
    );
    let (x, top, ..) = layout.stage();
    div()
        .child(
            area(start, y + 3., label_end - start, 24.)
                .flex()
                .items_center()
                .justify_end()
                .gap(px(8.))
                .children(solo)
                .child(
                    div()
                        .flex_none()
                        .text_color(theme::text_dim())
                        .debug_selector(|| "analyzer-label".into())
                        .child(t!("Analyzer")),
                ),
        )
        .child(area(right - 230., y + 3., 134., 24.).child(analyzer))
        .child(area(right - 88., y + 7., 1., 16.).child(look::divider().size_full()))
        .child(area(right - 79., y + 3., 79., 24.).child(scale))
        .children(BANDS.into_iter().enumerate().map(|(i, band)| {
            let x = x + 8. + i as f32 * STRIDE;
            area(x, top + 259., CELL, 26.).child(strip_band(panel, band, cx))
        }))
        .child(grips::points(panel, layout.stage(), cx))
}

/// A press on this element chooses the band, counted from 0.
pub(super) fn chooses<E: InteractiveElement>(element: E, band: usize, cx: &Context<Panel>) -> E {
    let chosen = Some(band as u128 + 1);
    let choose = cx.listener(move |panel, _: &MouseDownEvent, _, cx| {
        cx.stop_propagation();
        let open = panel.open;
        panel.show(Open { chosen, ..open }, cx);
    });
    element.on_mouse_down(MouseButton::Left, choose)
}

fn strip_band(panel: &Panel, band: EqBand, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let n = number(band);
    let selected = band == chosen(panel.open);
    let on = params.value(band.on) != 0.;
    let ink = color(index(band), on && !panel.data.bypassed);
    let has_hand = !selected && band.ids().iter().any(|&id| params.hand(id).is_some());
    let shape = TYPES[params.parameter(band.kind).item(params.value(band.kind))];
    let name = t!("Band {n}", n);
    let key = format!("band-{n}");
    let kind = params.says(band.kind);
    let edge = BoxShadow::new(px(0.), px(0.), ink)
        .spread_radius(px(1.5))
        .inset();
    let select = centered()
        .justify_start()
        .gap(px(8.))
        .pl(px(14.))
        .hover(|face| face.bg(rgba(0xffffff0c)))
        .cursor_pointer()
        .text_color(ink)
        .font_weight(FontWeight::SEMIBOLD)
        .child(n.to_string())
        .child(sign(shape, ink))
        .children(has_hand.then(look::hand_dot));
    let select = instrument::named(select, key, t!("{band}, {kind}", band = name, kind))
        .role(gpui::Role::Tab)
        .aria_selected(selected);
    let select = chooses(select, index(band), cx);
    let power = params.knob(
        power_face(on, !panel.data.bypassed, false)
            .children(curve_mark(params, band.on))
            .children(params.hand_over_corner(band.on, 8.)),
        band.on,
    );
    div()
        .size_full()
        .rounded(px(5.))
        .bg(rgb(if selected { 0x2d3132 } else { 0x262a2b }))
        .shadow(vec![
            BoxShadow::new(px(0.), px(1.), rgba(0xffffff08).into()).inset(),
        ])
        .child(area(0., 1., 70., 24.).child(look::say_hand(select, has_hand)))
        .child(area(70., 1., 24., 24.).child(power))
        .when(selected, |cell| {
            cell.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(5.))
                    .shadow(vec![edge]),
            )
        })
}

/// A button that is only as large as its sign has the mark of a curve in its corner.
fn curve_mark(params: &Parameters, id: u16) -> Option<Div> {
    let dot = look::automation(params, id, !params.is_off())?;
    Some(dot.absolute().top(px(2.)).left(px(2.)))
}

fn power_face(on: bool, enabled: bool, in_card: bool) -> Div {
    let ink = if on {
        look::signal(enabled, 0xb6ed90)
    } else {
        rgb(look::SILVER).into()
    };
    centered()
        .relative()
        .size_full()
        .rounded_full()
        .cursor_pointer()
        .when(in_card, |face| face.bg(look::power(on && enabled).1))
        .hover(|face| face.bg(theme::control_hover()))
        .child(icon(Icon::Power, 16., ink))
}

pub(super) fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let band = chosen(panel.open);
    let kind = EqType::of(params.value(band.kind));
    let on = !panel.data.bypassed;
    let dial =
        |x, y, w, h, id, ring| area(x, y, w, h).child(look::knob(params, &Slot::new(id, ring), on));
    let gain = if kind.is_cut() {
        slopes(params, band.slope)
    } else {
        dial(232., 0., 92., 124., band.gain, Ring::Large)
    };
    let field = |x, y, w, id| area(x, y, w, 24.).child(look::datum(params, id));
    div().child(
        look::open_card(layout.knobs(), n!("EQ"))
            .debug_selector(|| "eq-card".into())
            .child(identity(panel, band, cx))
            .child(dial(140., 0., 92., 124., band.frequency, Ring::Large))
            .child(gain)
            .child(dial(324., 0., 56., 124., band.q, Ring::Middle))
            .child(dynamics(panel, layout, band, cx))
            .child(dial(388., 36., 74., 80., band.range, Ring::Middle))
            .child(field(468., 64., 174., band.attack))
            .child(field(468., 92., 174., band.release))
            .child(area(663., 12., 125., 16.).child(parts::heading(t!("Output"))))
            .child(field(658., 36., 130., AMOUNT))
            .child(field(658., 64., 130., OUTPUT_GAIN))
            .child(
                area(658., 92., 130., 24.).child(
                    look::switch(params, AUTO_GAIN, n!("Auto Gain"))
                        .w_full()
                        .gap(px(5.)),
                ),
            )
            .children(
                [140., 380., 650.]
                    .map(|x| area(x, 12., 1., 100.).child(look::divider().size_full())),
            )
            .when(!kind.is_cut(), |card| {
                card.child(area(324., 27., 1., 70.).child(look::divider().size_full()))
            })
            .children(
                panel
                    .listening
                    .as_ref()
                    .filter(|message| matches!(message, Listening::Failed(_)))
                    .map(|message| {
                        area(385., 4., 260., 24.)
                            .h_auto()
                            .child(look::message(panel, message, cx))
                    }),
            ),
    )
}

fn identity(panel: &Panel, band: EqBand, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let n = number(band);
    let on = params.value(band.on) != 0.;
    let enabled = !panel.data.bypassed;
    let key = "card-band-power";
    let name = t!("Band {n}", n);
    let power = instrument::named(
        power_face(on, enabled, true).children(curve_mark(params, band.on)),
        key.into(),
        t!("Power for {band}", band = &name),
    )
    .role(gpui::Role::Switch)
    .aria_toggled(if on {
        gpui::Toggled::True
    } else {
        gpui::Toggled::False
    });
    let power = panel.pressed(power, key, cx, move |panel, at, w, cx| {
        let id = chosen(panel.open).on;
        panel
            .parameters
            .update(cx, |p, cx| p.apply(id, Press::Click, at, w, cx));
    });
    let solo = solo_switch(panel, cx);
    let list = |id, y| area(0., y, 126., 24.).child(look::wide_choice(params, id));
    area(7., 17., 126., 90.)
        .child(
            div()
                .flex()
                .items_center()
                .w_full()
                .h(px(24.))
                .child(div().size(px(24.)).flex_none().child(power))
                .child(
                    centered()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(index(band), on && enabled))
                        .child(name),
                )
                .child(solo.w_auto().px(px(7.)).gap(px(4.)).flex_none()),
        )
        .child(list(band.kind, 33.))
        .child(list(band.channels, 66.))
}

fn solo_switch(panel: &Panel, cx: &Context<Panel>) -> gpui::Stateful<Div> {
    let key = "solo";
    let on = alone(panel, cx).is_some();
    let why = live::solo_refusal(panel, cx);
    let name = t!("Solo");
    let face = look::monitor_face(on, why.is_some(), Some(Icon::Headphones), name);
    let face = instrument::named(face, key.into(), name)
        .role(gpui::Role::Switch)
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .when_some(why, |face, why| face.tooltip(widgets::tip(why)));
    panel.pressed(face, key, cx, |panel, _, _, cx| {
        panel.solo = !panel.solo && live::solo_refusal(panel, cx).is_none();
        if panel.solo {
            let slot = panel.data.slot;
            cx.emit(PanelEvent::Solo { slot });
        }
        cx.notify();
    })
}

fn slopes(params: &Parameters, id: u16) -> Div {
    let grid = area(3., 34., 90., 56.).flex().flex_wrap().gap(px(4.));
    let tabs = params.each_item(grid, id, |label, lit| {
        let number = label.split_once(' ').map_or(label, |(number, _)| number);
        button(number, lit)
            .when(lit && params.is_off(), |face| {
                let background = gpui::rgb(look::lit_field(false));
                face.bg(background).text_color(look::signal(false, 0))
            })
            .relative()
            .size(px(26.))
            .flex_none()
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .when(lit, |face| {
                face.children(curve_mark(params, id))
                    .children(params.hand_over_corner(id, 8.))
            })
    });
    let label = |y, name| {
        area(0., y, 92., 17.)
            .flex()
            .justify_center()
            .text_size(px(11.))
            .text_color(theme::text_dim())
            .child(name)
    };
    area(232., 0., 92., 124.)
        .child(label(0., t!("Slope")))
        .child(tabs)
        .child(label(107., t!("dB/oct")))
}

pub(super) fn detector_frame(layout: Layout) -> Frame {
    let (x, y, ..) = layout.knobs();
    (x + 452., y + 8., 90., 24.)
}

pub(super) fn threshold_frame(layout: Layout) -> Frame {
    let (x, y, ..) = layout.knobs();
    (x + 468., y + 36., 174., 24.)
}

fn dynamics(panel: &Panel, layout: Layout, band: EqBand, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let quiet = look::is_quiet(params, band.threshold);
    let (x, y, ..) = layout.knobs();
    let (dx, dy, w, h) = detector_frame(layout);
    let (tx, ty, tw, th) = threshold_frame(layout);
    let key = "set-from-sound";
    let name = n!("Set from Sound");
    let set = match panel.listening {
        Some(Listening::Heard(n, all)) => {
            let progress = SharedString::from(format!("{n} / {all} s"));
            look::running(
                panel,
                key,
                name,
                progress.clone(),
                |panel, cx| {
                    cx.emit(PanelEvent::StopListening {
                        slot: panel.data.slot,
                    });
                },
                cx,
            )
            .aria_value(progress)
        }
        _ => look::action(
            panel,
            key,
            name,
            live::cannot_listen(panel, cx),
            |panel, cx| {
                cx.emit(PanelEvent::SetThreshold {
                    slot: panel.data.slot,
                    band: number(chosen(panel.open)),
                });
            },
            cx,
        ),
    };
    div()
        .absolute()
        .inset_0()
        .child(
            area(385., 8., 66., 24.)
                .flex()
                .items_center()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .when(quiet, |head| head.text_color(theme::text_dim()))
                .child(t!("Dynamics")),
        )
        .child(
            area(dx - x, dy - y, w - 43., h)
                .flex()
                .items_center()
                .justify_end()
                .text_size(px(11.))
                .text_color(theme::text_dim())
                .child(t!("Detector")),
        )
        .child(area(551., 8., 94., 24.).child(set.w_full().px(px(5.))))
        .child(
            placed((tx - x, ty - y, tw, th))
                .child(look::datum_over_picture(params, band.threshold, 5.))
                .children(grips::threshold(params, band)),
        )
}
