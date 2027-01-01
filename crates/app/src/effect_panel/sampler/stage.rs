//! The controls of the stage: how the device plays, which sample is open, and the line with what
//! belongs to this sample.

use super::controls::{AFTER, CROSSFADE, InHand, LOOP, REVERSE, milliseconds, way_of};
use super::cuts::{
    CUT_BY, DIVISION, FIRST_KEY, ORDER, PARTS, SENSITIVITY, SLICE_KEY, Slices, TEMPO, WAYS,
};
use super::live::Sounding;
use super::*;
use crate::widgets::icons::icon;
use crate::widgets::parameters::ms;
use gpui::{FontWeight, SharedString, Stateful};
use instrument::named;
use instrument::waveform::slices::Way;
use moss_project_model::slice_set;
use moss_project_session::LoopWay;
use parts::look::{DIM, INK, choice, datum, own_choice, sign_tabs, switch, tabs};
use parts::notes::key_name;
use std::collections::{HashMap, HashSet};

/// A field or a button that has nothing to do here, and the same for a knob.
const STILL: f32 = 0.45;

pub(super) fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let of_files = files::of_the_stage(panel, layout, cx);
    match panel.open.page {
        SAMPLE => {}
        MAPPING => return mapping::stage(panel, layout, cx).child(of_files),
        _ => return modulation::stage(panel, layout, cx).child(of_files),
    }
    let params = panel.parameters.read(cx);
    if panel.numbers(cx).in_hand().is_none() {
        // In a small window the controls are made before the wave.
        panel.own::<Sounding>(cx).zoom.rests();
    }
    let low = is_low(layout);
    let (_, pictures) = panel.family.as_ref().expect("the window of a Sampler");
    let now = InHand::of(&pictures.read(cx).shown());
    let now = now.as_ref();
    let view = now.map(|now| &now.view);
    let foot = if low { 263. } else { 399. };
    let line = now.map(|InHand { view, slices, .. }| match slices {
        Some(slices) => cut_line(panel, view, slices, foot, cx),
        None if mode_now(panel, cx) == CLASSIC => loop_line(panel, view, foot, cx),
        None => plain_line(panel, view, foot, cx),
    });
    let wave = live::drawn(&panel.data, panel.open).map(|_| zoom::surface(layout, cx));
    // All of this still counts, and it will be heard when the file is here.
    let waits = view.is_some() && wave.is_none();
    let later = |part: Div| part.when(waits, |part| part.opacity(0.62));
    let stage = zoom::keys(div(), cx).children(wave);
    let stage = stage.children(zoom::bar(panel, layout, cx));
    let stage = stage.children(line.map(later));
    let stage = stage
        .children(ends::grips(panel, layout, cx))
        .child(of_files);
    if panel.is_browsing() {
        return stage;
    }
    let top = if low { 53. } else { 57. };
    let mode = parts::placed((339., top, 251., 24.)).child(tabs(params, MODE));
    stage
        .child(later(mode))
        .child(later(tools(panel, view, top, cx)))
}

/// Play, the sample that is open, and the button that adds one.
fn tools(panel: &Panel, view: Option<&ZoneView>, top: f32, cx: &Context<Panel>) -> Div {
    let row = parts::placed((600., top - 1., 276., 26.)).flex();
    let row = row.justify_end().items_center().gap(px(5.));
    row.children(view.map(|view| div().size(px(26.)).flex_none().child(play(panel, view, cx))))
        .children(view.map(|view| picker(panel, view, cx)))
        .child(
            div()
                .size(px(26.))
                .flex_none()
                .child(add_sample(panel, true, cx)),
        )
}

/// Both pages offer the same file dialog, also before the first sample.
pub(super) fn add_sample(panel: &Panel, compact: bool, cx: &Context<Panel>) -> Stateful<Div> {
    let slot = panel.data.slot;
    let press = move |_: &mut Panel, cx: &mut Context<Panel>| {
        cx.emit(PanelEvent::AddSamples(slot));
    };
    let name = n!("Add Sample");
    if !compact {
        return look::first_action(panel, "add-first-sample", name, Icon::Plus, press, cx);
    }
    let (key, says) = ("add-sample", name.look_up());
    let face = square(Icon::Plus, 14.).bg(rgb(0x363a3c));
    let face = named(face, key.into(), says).tooltip(widgets::tip(says));
    panel.pressed(face, key, cx, move |panel, _, _, cx| press(panel, cx))
}

/// The face of a button with no word.
pub(super) fn square(sign: Icon, size: f32) -> Div {
    let sign = icon(sign, size, rgb(INK).into());
    let face = centered().size_full().rounded(px(5.)).cursor_pointer();
    face.hover(|s| s.bg(rgb(0x414548))).child(sign)
}

/// A mouse holds the note as long as it is down. A key has no such end, so the next one ends it.
pub(super) fn play(panel: &Panel, view: &ZoneView, cx: &Context<Panel>) -> Stateful<Div> {
    let zone = view.id;
    let face = named(square(Icon::Play, 15.), "play-sample".into(), t!("Play"));
    let face = face.tooltip(widgets::tip(t!("Play")));
    panel.pressed(face, "play-sample", cx, move |panel, _, _, cx| {
        if panel.data.samples().any(|view| view.id == zone) {
            listen(panel, zone, cx);
        }
    })
}

pub(super) fn listen(panel: &mut Panel, zone: ZoneId, cx: &mut Context<Panel>) {
    let was_held = panel.selection.held.take() == Some(zone);
    // The others play to their end, and a second press stops them.
    if !was_held && mode_now(panel, cx) == CLASSIC {
        panel.selection.held = Some(zone);
    }
    cx.emit(PanelEvent::Preview(zone, !was_held));
}

/// Opens the sample and plays it to its end. A Classic loop needs the Play button.
pub(super) fn audition(panel: &mut Panel, id: ZoneId, cx: &mut Context<Panel>) {
    let Some(view) = panel.data.zones.iter().find(|view| view.id == id) else {
        return;
    };
    let loops = mode_now(panel, cx) == CLASSIC && view.zone.sustain.is_some();
    cuts::open(panel, id, cx);
    panel.selection.held = None;
    cx.emit(PanelEvent::StopSample(panel.data.slot));
    if !loops {
        cx.emit(PanelEvent::Preview(id, true));
    }
}

/// One line per zone or slice set, and which line contains the open zone.
pub(super) fn listed(data: &PanelData, is_slicing: bool, first: ZoneId) -> (Vec<&ZoneView>, usize) {
    // One pass over the zones finds those of each file.
    let mut files: HashMap<_, Vec<_>> = HashMap::new();
    for view in &data.zones {
        if is_slicing && view.turn_of.is_none() {
            let of_file = files.entry(view.zone.file).or_default();
            of_file.push((view.id, view.zone));
        }
    }
    let mut all = Vec::new();
    let mut seen = HashSet::new();
    let mut chosen = 0;
    for view in &data.zones {
        if seen.contains(&view.id) {
            continue;
        }
        if view.id == first {
            chosen = all.len();
        }
        if is_slicing && view.turn_of.is_none() {
            for (id, _) in slice_set(view.id, files[&view.zone.file].iter().copied()) {
                seen.insert(id);
                if id == first {
                    chosen = all.len();
                }
            }
        }
        all.push(view);
    }
    (all, chosen)
}

fn names(all: &[&ZoneView]) -> Vec<SharedString> {
    let mut counts = HashMap::new();
    for view in all {
        *counts.entry(view.name.as_str()).or_insert(0) += 1;
    }
    all.iter()
        .map(|view| {
            if counts[view.name.as_str()] > 1 {
                format!("{}  {}", view.name, key_name(view.zone.root)).into()
            } else {
                view.name.clone().into()
            }
        })
        .collect()
}

fn picker(panel: &Panel, view: &ZoneView, cx: &Context<Panel>) -> Div {
    let is_slicing = mode_now(panel, cx) == SLICE;
    let (all, chosen) = listed(&panel.data, is_slicing, view.turn_of.unwrap_or(view.id));
    let names = names(&all);
    // Another recording of a round robin can be open, and the list has only the first one.
    let now = match view.name == all[chosen].name {
        true => names[chosen].clone(),
        false => view.name.clone().into(),
    };
    let ids: Vec<_> = all.iter().map(|view| view.id).collect();
    let (n, count) = (chosen + 1, all.len());
    let also: SharedString = t!("{n} of {count}", n, count).into();
    let choose = move |panel: &mut Panel, item: usize, cx: &mut Context<Panel>| {
        if let Some(id) = ids.get(item).copied() {
            audition(panel, id, cx);
        }
    };
    let list = own_choice(
        panel,
        "sample",
        n!("Sample"),
        names,
        (chosen, now, Some(also)),
        choose,
        cx,
    );
    div().min_w_0().max_w(px(192.)).child(list)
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
        .child(end_line(panel, view, top, Some(find), cx))
}

/// How long the sample is that plays to its end.
fn plain_line(panel: &Panel, view: &ZoneView, top: f32, cx: &Context<Panel>) -> Div {
    let length = milliseconds(view.zone.end - view.zone.start) * 0.001;
    let length = t!("{length} s", length = format_args!("{length:.3}"));
    let length = div().font_weight(FontWeight::SEMIBOLD).child(length);
    let row = parts::placed((23., top, 200., 24.)).flex();
    let row = row.items_center().gap(px(4.)).text_size(px(11.));
    let row = row.child(small(t!("Length"))).child(length);
    div().child(row).child(end_line(panel, view, top, None, cx))
}

/// What cuts the sample, and which keys play its slices.
fn cut_line(panel: &Panel, view: &ZoneView, slices: &Slices, top: f32, cx: &Context<Panel>) -> Div {
    let numbers = panel.numbers(cx);
    // Cut by hand and with keys of one's own, the words need all of it.
    let row = || div().flex().items_center().gap(px(4.));
    let wide = |wide: f32, field: Div| div().flex_none().w(px(wide)).child(field);
    let tool = row()
        .flex_none()
        .map(|row| match WAYS[numbers.value(CUT_BY) as usize] {
            Way::Hits => row.child(wide(100., sensitivity(numbers))),
            Way::Beats => row
                .child(wide(54., choice(numbers, DIVISION)))
                .child(wide(108., datum(numbers, TEMPO))),
            Way::Equal => row.child(wide(72., datum(numbers, PARTS))),
            Way::Manual if cuts::has_turns(&panel.data, view.id) => row,
            Way::Manual => {
                let hint = small(t!("Click the wave to split"));
                row.child(hint.debug_selector(|| "split-hint".into()))
            }
        });
    let says: SharedString = cuts::says(panel.own::<Sounding>(cx), slices).into();
    let count = div().min_w_0().truncate().text_size(px(11.));
    let count = count.text_color(rgb(DIM)).child(says.clone());
    let count = count.debug_selector(|| "slices".into()).id("slices");
    let cut = row().flex_1().min_w_0().child(small(t!("Cut By")));
    let long = match WAYS[numbers.value(CUT_BY) as usize] {
        Way::Hits => 88.,
        Way::Manual => 80.,
        Way::Beats | Way::Equal => 68.,
    };
    let cut = cut.child(wide(long, choice(numbers, CUT_BY))).child(tool);
    let cut = cut.child(count.tooltip(widgets::tip(says)));
    if panel.is_browsing() {
        return parts::placed((23., top, 423., 24.)).flex().child(cut);
    }
    let keys = row()
        .flex_none()
        .child(wide(84., datum(numbers, FIRST_KEY)));
    let keys = keys.child(look::tabs_to_choose(numbers, ORDER, 3));
    let keys = keys.child(wide(62., datum(numbers, SLICE_KEY)));
    let keys = keys.child(wide(76., learn(panel, view, cx)));
    let line = parts::placed((23., top, 854., 24.)).flex().gap(px(6.));
    line.child(cut)
        .child(keys)
        .child(ends(panel, view, None, cx))
}

/// The field with a line as long as the number is high.
fn sensitivity(numbers: &Parameters) -> Div {
    let long = 90. * numbers.unit(SENSITIVITY);
    let line = div().absolute().left(px(5.)).bottom(px(1.)).h(px(2.));
    let line = line.w(px(long)).rounded_full();
    let line = line.bg(look::signal(!numbers.is_off(), look::GREEN));
    div()
        .relative()
        .child(datum(numbers, SENSITIVITY))
        .child(line)
}

/// The next key that somebody plays becomes that of the open slice.
fn learn(panel: &Panel, view: &ZoneView, cx: &Context<Panel>) -> Div {
    let zone = view.id;
    let waits = panel.selection.learn == Some(zone);
    let (key, name) = ("learn-key", n!("Learn Key"));
    let press = move |panel: &mut Panel, _: &mut Context<Panel>| {
        panel.selection.learn = (!waits).then_some(zone);
    };
    let face = match waits {
        true => look::running(panel, key, name, t!("Play a Key…").into(), press, cx),
        false => look::action(panel, key, name, false, press, cx),
    };
    div().child(face)
}

/// What stands at the right end of the line. It lies below the presets.
fn end_line(
    panel: &Panel,
    view: &ZoneView,
    top: f32,
    first: Option<Div>,
    cx: &Context<Panel>,
) -> Div {
    if panel.is_browsing() {
        return div();
    }
    let row = parts::placed((616., top, 261., 24.)).flex();
    row.justify_end().child(ends(panel, view, first, cx))
}

fn ends(panel: &Panel, view: &ZoneView, first: Option<Div>, cx: &Context<Panel>) -> Div {
    let whole = zoom::whole_button(panel, view, cx);
    let reverse = switch(panel.numbers(cx), REVERSE, n!("Reverse"));
    let row = div().flex_none().flex().gap(px(8.)).children(whole);
    let row = row.children(first);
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
