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

pub(super) fn problem(state: FileState) -> Option<&'static str> {
    match state {
        FileState::Missing => Some(t!("Waiting for sample")),
        FileState::Damaged => Some(t!("This file cannot be read")),
        FileState::Unsupported(why) => Some(words::text("", why)),
        _ => None,
    }
}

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
        FileState::Missing => {
            let says = missing();
            (says.clone(), vec![strong(says), small(name.clone())])
        }
        // The file can be fine, and another one would not be read either.
        FileState::Unsupported(why) => unreadable(words::text("", why), name),
        FileState::Damaged => {
            let (says, mut words) = unreadable(t!("This file cannot be read"), name);
            words.push(div().flex_none().child(replace(panel, view, cx)));
            (says, words)
        }
        _ => {
            let (says, part) = waiting(view);
            on_its_way(says, part, !panel.data.bypassed)
        }
    };
    middle("file-state", says, words)
}

pub(super) fn waiting(view: &ZoneView) -> (String, f32) {
    let name = &view.name;
    match view.state {
        FileState::Downloading(part) => (t!("Receiving {job}", job = name), part),
        FileState::Loading(part) => (t!("Loading {job}", job = name), part),
        _ => (t!("Loading {job}", job = name), 0.),
    }
}

pub(super) fn missing() -> String {
    format!(
        "{} · {}",
        t!("Waiting for sample"),
        t!("This zone is silent")
    )
}

pub(super) fn replace(panel: &Panel, view: &ZoneView, cx: &Context<Panel>) -> gpui::Stateful<Div> {
    // A friend can have replaced it since this was drawn.
    let shown = (view.id, view.zone.file);
    let press = move |panel: &mut Panel, cx: &mut Context<Panel>| {
        let mut samples = panel.data.samples();
        if samples.any(|view| (view.id, view.zone.file) == shown) {
            cx.emit(PanelEvent::ReplaceSample(shown.0, shown.1));
        }
    };
    look::action(
        panel,
        "replace-sample",
        n!("Choose Another File…"),
        false,
        press,
        cx,
    )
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
fn on_its_way(says: String, part: f32, on: bool) -> (String, Vec<Div>) {
    let part = part.clamp(0., 1.);
    let done = div().h_full().w(px(200. * part)).rounded_full();
    let bar = div().w(px(200.)).h(px(4.)).rounded_full();
    let bar = bar
        .bg(rgba(0xffffff20))
        .child(done.bg(look::signal(on, GREEN)));
    let bar = bar.debug_selector(|| "file-bar".into());
    let percent = format!("{:.0} %", 100. * part);
    let label = format!("{says}, {percent}");
    (label, vec![strong(says), bar, small(percent)])
}

/// With a sample there is a wave here.
fn empty(panel: &Panel, says: &'static str, cx: &Context<Panel>) -> Vec<Div> {
    let add = stage::add_sample(panel, false, cx);
    let color = look::signal(!panel.data.bypassed, GREEN);
    vec![
        div().child(icon(Icon::Wave, 46., color)),
        strong(says).text_size(px(12.)).mt(px(4.)),
        // As wide as its words.
        div().flex_none().mt(px(6.)).child(add),
    ]
}
