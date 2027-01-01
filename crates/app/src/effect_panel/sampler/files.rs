//! What stands in the place of the wave: what one can do on an empty page, how far a file has
//! come, why it cannot be read, and what becomes of one that somebody drags over the window.

use super::live::drawn;
use super::wave::Rows;
use super::*;
use crate::widgets::icons::icon;
use crate::widgets::words;
use gpui::{FontWeight, Role, SharedString, rgba};
use moss_project_session::FileState;
use parts::look::{DIM, GOLD, GREEN};

/// So much of the stage is left of the presets.
const BESIDE_PRESETS: f32 = 446.;
/// The ground of the stage over the wave, of which one sees a quarter then.
const COVER: u32 = 0x131615bf;

pub(super) fn of_the_stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let rows = Rows::of(layout);
    let right = if panel.is_browsing() {
        BESIDE_PRESETS
    } else {
        888.
    };
    // The rows, and what a screen reader says of them.
    let middle = |key: &'static str, says: String, words: Vec<Div>| {
        let top = rows.top - 14.;
        let place = (32., top, right - 52., rows.axis + 20. - top);
        let face = centered().flex_col().gap(px(9.)).size_full();
        let place = parts::placed(place).child(face.children(words));
        let place = place.debug_selector(move || key.into()).id(key);
        div().child(place.role(Role::Note).aria_label(says))
    };
    if let Some(preview) = &panel.preview {
        let (says, color) = match preview.invalid {
            true => (t!("Cannot import {file}", file = preview.name), GOLD),
            false => (
                t!("Add “{name}” as a new sample", name = preview.name),
                GREEN,
            ),
        };
        let top = rows.top - 22.;
        let high = rows.axis + 21. - top;
        let cover = parts::placed((14., top, right - 16., high)).bg(rgba(COVER));
        let cover = drawn(&panel.data, panel.open).map(|_| cover);
        let line = (13., 45., 874., layout.rows[0] - 2.);
        let line = parts::placed(line).rounded(px(6.)).border_2();
        let line = line.border_color(rgb(color));
        let line = line.debug_selector(|| "landing".into());
        let words = middle("lands", says.clone(), vec![strong(says)]);
        return div().children(cover).child(line).child(words);
    }
    if panel.open.page != SAMPLE {
        if panel.open.page == MAPPING && panel.data.zones.is_empty() && !panel.is_browsing() {
            let says = t!("Drop an audio file or region here to load a sample");
            let face = centered().flex_col().gap(px(9.)).size_full();
            let words = parts::placed(mapping::empty_frame(layout))
                .debug_selector(|| "empty".into())
                .id("mapping-empty")
                .role(Role::Note)
                .aria_label(says)
                .child(face.children(empty(panel, says, cx)));
            return div().child(words);
        }
        return div();
    }
    let Some(view) = sample(&panel.data, panel.open) else {
        let says = t!("Drop an audio file or region here to load a sample");
        return match panel.is_browsing() {
            true => div(),
            false => middle("empty", says.into(), empty(panel, says, cx)),
        };
    };
    if drawn(&panel.data, panel.open).is_some() {
        return div();
    }
    let name = &view.name;
    let (says, words) = match view.state {
        FileState::Downloading(part) => on_its_way(t!("Receiving {job}", job = name), part),
        FileState::Loading(part) => on_its_way(t!("Loading {job}", job = name), part),
        FileState::OnDisk | FileState::Ready => on_its_way(t!("Loading {job}", job = name), 0.),
        FileState::Missing => {
            let says = t!("Waiting for sample · This zone is silent");
            (says.into(), vec![strong(says), small(name.clone())])
        }
        // The file can be fine, and another one would not be read either.
        FileState::Unsupported(why) => unreadable(words::text("", why), name),
        FileState::Damaged => {
            let id = view.id;
            let press = move |_: &mut Panel, cx: &mut Context<Panel>| {
                cx.emit(PanelEvent::ReplaceSample(id));
            };
            let (key, other) = ("replace-sample", n!("Choose Another File…"));
            let other = look::action(panel, key, other, false, press, cx);
            let (says, mut words) = unreadable(t!("This file cannot be read"), name);
            words.push(div().flex_none().child(other.px(px(10.))));
            (says, words)
        }
    };
    middle("file-state", says, words)
}

fn strong(says: impl Into<SharedString>) -> Div {
    let word = div().max_w_full().truncate().child(says.into());
    let word = word.text_size(px(13.)).line_height(px(18.));
    word.font_weight(FontWeight::SEMIBOLD)
}

fn small(says: impl Into<SharedString>) -> Div {
    let word = div().max_w_full().truncate().child(says.into());
    word.text_size(px(11.)).text_color(rgb(DIM))
}

fn unreadable(why: &'static str, name: &str) -> (String, Vec<Div>) {
    let sign = div().child(icon(Icon::Broken, 30., rgb(GOLD).into()));
    let words = vec![sign, strong(why), small(name.to_owned())];
    (format!("{why}, {name}"), words)
}

/// The name, a bar and the percent.
fn on_its_way(says: String, part: f32) -> (String, Vec<Div>) {
    let part = part.clamp(0., 1.);
    let done = div().h_full().w(px(200. * part)).rounded_full();
    let bar = div().w(px(200.)).h(px(4.)).rounded_full();
    let bar = bar.bg(rgba(0xffffff20)).child(done.bg(rgb(GREEN)));
    let bar = bar.debug_selector(|| "file-bar".into());
    let percent = format!("{:.0} %", 100. * part);
    let label = format!("{says}, {percent}");
    (label, vec![strong(says), bar, small(percent)])
}

/// With a sample there is a wave here.
fn empty(panel: &Panel, says: &'static str, cx: &Context<Panel>) -> Vec<Div> {
    let slot = panel.data.slot;
    let press = move |_: &mut Panel, cx: &mut Context<Panel>| {
        cx.emit(PanelEvent::AddSamples(slot));
    };
    let (key, name) = ("add-first-sample", n!("Add Sample"));
    let add = look::first_action(panel, key, name, Icon::Plus, press, cx);
    vec![
        div().child(icon(Icon::Wave, 46., rgb(GREEN).into())),
        strong(says).text_size(px(12.)).mt(px(4.)),
        // As wide as its words.
        div().flex_none().mt(px(6.)).child(add),
    ]
}
