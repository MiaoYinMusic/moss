//! The controls of the stage: how the device plays, which sample is open, and the line with what
//! belongs to this sample.

use super::controls::{AFTER, CROSSFADE, LOOP, REVERSE, milliseconds, way_of};
use super::*;
use crate::widgets::icons::icon;
use crate::widgets::parameters::ms;
use gpui::{FontWeight, SharedString, Stateful};
use instrument::named;
use moss_project_session::LoopWay;
use parts::look::{DIM, INK, datum, own_choice, sign_tabs, switch, tabs};

/// A field or a button that has nothing to do here, and the same for a knob.
const STILL: f32 = 0.45;

pub(super) fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    if panel.open.page != SAMPLE {
        return div();
    }
    let params = panel.parameters.read(cx);
    let low = is_low(layout);
    let view = sample(&panel.data, panel.open);
    let foot = if low { 263. } else { 399. };
    let line = match (view, params.value(MODE)) {
        (None, _) => None,
        (Some(view), CLASSIC) => Some(loop_line(panel, view, foot, cx)),
        (Some(view), ONE_SHOT) => Some(plain_line(panel, view, foot, cx)),
        // Its cuts come with the slices.
        (Some(_), _) => Some(end_line(panel, foot, None, cx)),
    };
    let stage = div().children(line);
    if panel.is_browsing() {
        return stage;
    }
    let top = if low { 53. } else { 57. };
    let mode = parts::placed((339., top, 251., 24.)).child(tabs(params, MODE));
    let stage = stage.child(mode).child(tools(panel, view, top, cx));
    stage.children(view.is_none().then(|| empty(panel, low, cx)))
}

/// Play, the sample that is open, and the button that adds one.
fn tools(panel: &Panel, view: Option<&ZoneView>, top: f32, cx: &Context<Panel>) -> Div {
    let slot = panel.data.slot;
    let plus = square(Icon::Plus, 14.).bg(rgb(0x363a3c));
    let plus = named(plus, "add-sample".into(), t!("Add Sample"));
    let plus = plus.tooltip(widgets::tip(t!("Add Sample")));
    let plus = panel.pressed(plus, "add-sample", cx, move |_, _, _, cx| {
        cx.emit(PanelEvent::AddSamples(slot));
    });
    let plus = div().size(px(26.)).flex_none().child(plus);
    let row = parts::placed((600., top - 1., 276., 26.)).flex();
    let row = row.justify_end().items_center().gap(px(5.));
    row.children(view.map(|view| play(panel, view, cx)))
        .children(view.map(|view| picker(panel, view, cx)))
        .child(plus)
}

/// The face of a button with no word.
fn square(sign: Icon, size: f32) -> Div {
    let sign = icon(sign, size, rgb(INK).into());
    let face = centered().size_full().rounded(px(5.)).cursor_pointer();
    face.hover(|s| s.bg(rgb(0x414548))).child(sign)
}

/// A mouse holds the note as long as it is down. A key has no such end, so the next one ends it.
fn play(panel: &Panel, view: &ZoneView, cx: &Context<Panel>) -> Div {
    let zone = view.id;
    let face = named(square(Icon::Play, 15.), "play-sample".into(), t!("Play"));
    let face = face.tooltip(widgets::tip(t!("Play")));
    let face = panel.pressed(face, "play-sample", cx, move |panel, _, _, cx| {
        let was_held = panel.selection.held.take() == Some(zone);
        // The others play to their end, and a second press stops them.
        if !was_held && panel.value(MODE, cx) == CLASSIC {
            panel.selection.held = Some(zone);
        }
        cx.emit(PanelEvent::Preview(zone, !was_held));
    });
    div().size(px(26.)).flex_none().child(face)
}

/// The samples of the list: the first recording of each that takes turns, and each file once if it
/// is cut into slices.
pub(super) fn listed(data: &PanelData, is_slicing: bool) -> Vec<&ZoneView> {
    let mut all: Vec<&ZoneView> = Vec::new();
    for view in &data.zones {
        if !is_slicing || all.iter().all(|known| known.zone.file != view.zone.file) {
            all.push(view);
        }
    }
    all
}

fn picker(panel: &Panel, view: &ZoneView, cx: &Context<Panel>) -> Div {
    let is_slicing = panel.value(MODE, cx) == SLICE;
    let all = listed(&panel.data, is_slicing);
    let is_here = |known: &&ZoneView| match is_slicing {
        true => known.zone.file == view.zone.file,
        false => known.id == view.turn_of.unwrap_or(view.id),
    };
    let chosen = all.iter().position(is_here).unwrap_or(0);
    let names = all.iter().map(|view| view.label().into()).collect();
    let ids: Vec<_> = all.iter().map(|view| view.id).collect();
    let (n, count) = (chosen + 1, all.len());
    let also: SharedString = t!("{n} of {count}", n, count).into();
    let choose = move |panel: &mut Panel, item: usize, cx: &mut Context<Panel>| {
        let (open, chosen) = (panel.open, Some(ids[item].raw()));
        panel.show(Open { chosen, ..open }, cx);
    };
    let list = own_choice(
        panel,
        "sample",
        n!("Sample"),
        names,
        (chosen, Some(also)),
        choose,
        cx,
    );
    div().min_w_0().max_w(px(192.)).child(list)
}

/// With a sample there is a wave here.
fn empty(panel: &Panel, low: bool, cx: &Context<Panel>) -> Div {
    let slot = panel.data.slot;
    let middle = if low { 189. } else { 259. };
    let words = t!("Drop an audio file or region here to load a sample");
    let words = div()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(words);
    let words = centered().flex_col().gap(px(13.)).children([
        div().child(icon(Icon::Wave, 46., rgb(look::GREEN).into())),
        words,
    ]);
    let press = move |_: &mut Panel, cx: &mut Context<Panel>| {
        cx.emit(PanelEvent::AddSamples(slot));
    };
    let (key, name) = ("add-first-sample", n!("Add Sample"));
    let add = look::first_action(panel, key, name, Icon::Plus, press, cx);
    // As wide as its words.
    let add = centered().child(div().flex_none().child(add));
    let words = parts::placed((12., middle - 59., 876., 69.)).child(words);
    let add = parts::placed((12., middle + 30., 876., 28.)).child(add);
    div().child(words).child(add)
}

fn small(says: impl Into<SharedString>) -> Div {
    let word = div().flex_none().text_size(px(11.)).text_color(rgb(DIM));
    word.child(says.into())
}

/// How the sample loops. Each group keeps its place, whatever the loop does.
fn loop_line(panel: &Panel, view: &ZoneView, top: f32, cx: &Context<Panel>) -> Div {
    let params = panel.numbers(cx);
    let way = way_of(view);
    let group = |x: f32, wide: f32| {
        let group = parts::placed((x, top, wide, 24.)).flex();
        group.items_center().gap(px(6.))
    };
    let signs = [None, Some(Icon::OneWay), Some(Icon::BothWays)];
    let ways = div().w(px(92.)).child(sign_tabs(params, LOOP, &signs));
    let ways = group(23., 140.).child(small(t!("Loop"))).child(ways);
    let fade = group(171., 128.).map(|group| match way {
        LoopWay::Forward => group.child(datum(params, CROSSFADE)),
        LoopWay::Off => group.child(still_fade(t!("Loop Is Off"))),
        LoopWay::Both => group.child(still_fade(t!("Forward Loop Only"))),
    });
    let line = div().child(ways).child(fade);
    if panel.is_browsing() {
        return line;
    }
    let choices = div().w(px(192.)).map(|choices| match way {
        LoopWay::Off => choices.child(still_choices()),
        _ => choices.child(tabs(params, AFTER)),
    });
    let after = group(323., 290.).child(small(t!("After Release")));
    let find = find_loop(panel, view, cx);
    line.child(after.child(choices))
        .child(end_line(panel, top, Some(find), cx))
}

/// How long the sample is that plays to its end.
fn plain_line(panel: &Panel, view: &ZoneView, top: f32, cx: &Context<Panel>) -> Div {
    let length = milliseconds(view.zone.end - view.zone.start) * 0.001;
    let length = t!("{length} s", length = format_args!("{length:.3}"));
    let length = div().font_weight(FontWeight::SEMIBOLD).child(length);
    let row = parts::placed((23., top, 200., 24.)).flex();
    let row = row.items_center().gap(px(4.)).text_size(px(11.));
    let row = row.child(small(t!("Length"))).child(length);
    div().child(row).child(end_line(panel, top, None, cx))
}

/// What stands at the right end of the line. It lies below the presets.
fn end_line(panel: &Panel, top: f32, first: Option<Div>, cx: &Context<Panel>) -> Div {
    if panel.is_browsing() {
        return div();
    }
    let row = parts::placed((616., top, 261., 24.)).flex();
    let row = row.justify_end().gap(px(8.)).children(first);
    let reverse = switch(panel.numbers(cx), REVERSE, n!("Reverse"));
    row.child(div().flex_none().child(reverse))
}

/// Moss listens to the sample for this. Meanwhile the button says how far it is, and ends it.
fn find_loop(panel: &Panel, view: &ZoneView, cx: &Context<Panel>) -> Div {
    let event = PanelEvent::FindLoop(view.id);
    let (key, name) = ("find-loop", n!("Find Loop"));
    let running = panel.running.as_ref().filter(|now| now.event == event);
    let press = move |_: &mut Panel, cx: &mut Context<Panel>| cx.emit(event.clone());
    let face = match running {
        Some(now) => {
            let says = format!("{} %", now.percent).into();
            look::running(panel, key, name, says, press, cx)
        }
        None => look::action(panel, key, name, false, press, cx),
    };
    div().flex_none().w(px(67.)).child(face)
}

/// A song has no place for a fade without a loop that goes forward, so nothing can be pulled.
fn still_fade(why: &'static str) -> Stateful<Div> {
    let face = centered().w_full().h(px(24.)).justify_between();
    let face = face.px(px(6.)).rounded(px(5.)).bg(rgb(0x343839));
    let face = face.text_size(px(11.)).text_color(rgb(DIM)).opacity(STILL);
    let value = div().font_weight(FontWeight::SEMIBOLD).child(ms(0.));
    face.child(t!("Crossfade"))
        .child(value)
        .debug_selector(|| "still-fade".into())
        .id("still-fade")
        .tooltip(widgets::tip(why))
}

/// The same for what a loop does when the key is up. None of the two is lit.
fn still_choices() -> Stateful<Div> {
    let choice = |(n, name)| {
        let face = centered().flex_1().h(px(24.)).px(px(10.)).rounded(px(5.));
        let face = face.debug_selector(move || format!("still-after-{n}"));
        face.bg(rgb(0x363a3c)).child(name)
    };
    let choices = [(0, t!("Keep Looping")), (1, t!("Play to End"))].map(choice);
    let row = div().flex().gap(px(4.)).text_size(px(11.)).opacity(STILL);
    row.font_weight(FontWeight::SEMIBOLD)
        .children(choices)
        .id("still-after")
        .tooltip(widgets::tip(t!("Loop Is Off")))
}
