//! The window of the Drums: sixteen pads with the shape of their sound, the strike of the one that
//! is chosen, and its knobs.

use super::*;
use crate::piano_roll::key_name;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::parameters::Press;
use crate::widgets::words::Text;
use family::live::Shown;
use family::{Family, Layout, Open, Placed};
use gpui::{FontWeight, Stateful, rgb};
use instrument::named;
use live::Beat;
use moss_project_session::PADS;
use moss_project_session::drums::{Of, knobs_of_pad, pad_corner, uses};
use parts::Frame;
use parts::look::{self, Ring::*, Slot, named_knob_row};
use parts::pages::{Pages, pages};
use parts::tiles::{Row, controls, knobs};

#[cfg(feature = "capture")]
pub(super) mod captures;
mod grips;
mod live;
mod mix;
mod shapes;
#[cfg(test)]
mod tests;
mod tiles;

/// The buttons of the pages stand beside the preset.
const LARGE: Layout = Layout::LARGE.with_preset_width(289.);
const LOW: Layout = Layout::LOW.with_preset_width(289.);

pub(super) const DRUMS: Family = Family {
    sizes: |_| &[LARGE, LOW],
    title,
    aside: |_| None,
    stage,
    cards,
    notes,
    live: || Box::new(Beat::default()),
    sketch: live::sketch,
    own: None,
};

/// `Open::page` of the mixer. The other page is 0.
const MIX: u8 = 1;

const VARY: u16 = 2180;
const ROOM_DECAY: u16 = 2181;
const ROOM_LEVEL: u16 = 2182;
const ROOM_GATE: u16 = 2183;
const GLUE: u16 = 2184;
const KIT_DRIVE: u16 = 2185;
const LO_FI: u16 = 2186;
const KIT_LEVEL: u16 = 2187;

/// How hard a pad is struck without a hand on it: by Return, and in the pictures.
const USUAL_VELOCITY: u8 = 104;

/// The pad that is chosen. Until somebody chooses one it is the Kick.
fn chosen(open: Open) -> usize {
    open.chosen.map_or(0, |pad| pad as usize)
}

/// A knob of the chosen pad.
fn knob(open: Open, of: Of) -> u16 {
    knobs_of_pad(chosen(open))[of as usize]
}

/// The number of the sound on a pad.
fn sound_of(values: &BTreeMap<u16, f64>, pad: usize) -> usize {
    values[&knobs_of_pad(pad)[Of::Sound as usize]] as usize
}

/// Whether this knob does something on this sound. The five that every version has always do.
fn is_used(sound: usize, of: Of) -> bool {
    let bit = (of as usize).checked_sub(Of::Sound as usize);
    bit.is_none_or(|bit| uses(sound) & (1 << bit) != 0)
}

fn is_low(layout: Layout) -> bool {
    layout == LOW
}

/// Where a pad is. The low keys lie at the bottom, as on pads of hardware.
fn grid(layout: Layout, page: u8, pad: usize) -> Frame {
    let (x, y, ..) = layout.stage();
    let (top, [wide, high], gap) = match (is_low(layout), page) {
        (false, _) => (56., [101., 76.], 6.),
        // Over the whole stage: beside the strike there is no room for the bars.
        (true, MIX) => (40., [209.5, 48.], 4.),
        (true, _) => (48., [101., 44.], 4.),
    };
    let (column, row) = ((pad % 4) as f32, (3 - pad / 4) as f32);
    let (x, y) = (x + 10. + (wide + 6.) * column, y + top + (high + gap) * row);
    (x, y, wide, high)
}

fn name_of_pad(pad: usize) -> String {
    format!("pad-{}", PADS[pad].0)
}

/// The pad on this side of another one, which stays the same at the edge.
fn beside(pad: usize, across: i8, up: i8) -> usize {
    let on = |at: usize, by: i8| at.saturating_add_signed(by.into()).min(3);
    4 * on(pad / 4, up) + on(pad % 4, across)
}

fn choose(panel: &mut Panel, pad: usize, cx: &mut Context<Panel>) {
    let chosen = Some(pad as u128);
    let open = panel.open;
    panel.show(Open { chosen, ..open }, cx);
}

fn title(panel: &Panel, _: Layout, cx: &Context<Panel>) -> Placed {
    let width = 218.;
    let level = panel.title_level(KIT_LEVEL, n!("Kit Level"), width, (width - 157., 100.), cx);
    vec![((623., 5., width, 24.), level)]
}

fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let (x, y, ..) = layout.stage();
    let top = y + if is_low(layout) { 9. } else { 13. };
    let row = Pages {
        name: n!("View"),
        names: vec![t!("Pads").into(), t!("Mix").into()],
        chosen: panel.open.page.into(),
        dots: &[],
    };
    let open = |panel: &mut Panel, page: usize, cx: &mut Context<Panel>| {
        let open = panel.open;
        let page = page as u8;
        panel.show(Open { page, ..open }, cx);
    };
    div()
        .size_full()
        .child(pages(panel, (x + 309., top, 126., 24.), row, open, cx))
        .child(pads(panel, layout, cx))
        .child(parts::placed((x + 444., top, 290., 24.)).child(head(panel, cx)))
        .children(grips::grips(panel, layout, cx))
}

/// The name and the key of the chosen pad, and the menu of its sound.
fn head(panel: &Panel, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let (key, name) = PADS[chosen(panel.open)];
    let dim = |text: String| div().flex_none().text_color(rgb(look::DIM)).child(text);
    let sound = look::choice(params, knob(panel.open, Of::Sound));
    let title = parts::heading(Text(name).look_up()).text_size(px(15.));
    div()
        .size_full()
        .flex()
        .items_center()
        .gap(px(7.))
        .child(title)
        .child(dim(key_name(key)))
        .child(div().flex_none().h(px(16.)).child(look::divider()))
        .child(dim(t!("Sound").into()))
        .child(div().min_w_0().max_w(px(132.)).child(sound))
}

/// All pads. They are one stop for Tab, and the arrows go from one to the next.
fn pads(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Stateful<Div> {
    let params = panel.parameters.read(cx);
    let (now, page) = (chosen(panel.open), panel.open.page);
    let pads = PADS.into_iter().enumerate().map(|(n, (key, name))| {
        let name = Text(name).look_up();
        let sound = params.says(knobs_of_pad(n)[Of::Sound as usize]);
        let face = div().size_full().rounded(px(7.)).cursor_pointer();
        let face = face.child(match page {
            MIX => mix::face(params, n, layout, !panel.data.bypassed),
            _ => face_of_pad(params, n, layout),
        });
        let face = named(face, name_of_pad(n), name)
            .role(gpui::Role::Button)
            .aria_selected(n == now)
            .aria_value(format!("{}, {sound}", key_name(key)));
        let face = parts::notes::pad(face, key, move |panel, cx| choose(panel, n, cx), cx);
        parts::placed(grid(layout, page, n)).child(face)
    });
    let keys = cx.listener(move |panel, event: &KeyDownEvent, _, cx| {
        match Press::of(event, cx) {
            Some(Press::Step { across, up, .. }) => choose(panel, beside(now, across, up), cx),
            Some(Press::Click) => {
                let key = PADS[now].0;
                panel.strike(key, Some(USUAL_VELOCITY), cx);
                panel.release(key, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    });
    let all = div().id("drum-pads").role(gpui::Role::Group);
    let all = params.stop(all.aria_label(t!("Kit")), "pads", cx);
    all.size_full().children(pads).on_key_down(keys)
}

/// What stands on a pad. Its ground and the shape of its sound lie below, in `Beat::pictures`.
fn face_of_pad(params: &Parameters, pad: usize, layout: Layout) -> Div {
    let (key, name) = PADS[pad];
    let choke = params.value(knobs_of_pad(pad)[Of::Choke as usize]);
    let line = div()
        .px(px(5.))
        .pt(px(5.))
        .flex()
        .justify_between()
        .gap(px(3.))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .child(div().min_w_0().truncate().child(Text(name).look_up()))
        .child(
            div()
                .flex_none()
                .text_color(rgb(look::DIM))
                .child(key_name(key)),
        );
    let (_, _, _, high) = grid(layout, 0, pad);
    // Pads with the same number cut each other off.
    let group = (choke != 0.).then(|| {
        parts::placed((70., high - 19., 26., 16.))
            .flex()
            .items_center()
            .justify_end()
            .gap(px(3.))
            .text_size(px(11.))
            .child(icon(Icon::Link, 11., rgb(look::INK).into()))
            .child(format!("{choke}"))
    });
    div().size_full().child(line).children(group)
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let id = |of| knob(panel.open, of);
    let [pad, kit] = Layout::split(layout.knobs(), Some([530., 338.]));
    let low = is_low(layout);
    let large = |of| match low {
        true => Slot::new(id(of), Middle).leads(),
        false => Slot::new(id(of), Large).wide(102.),
    };
    let (tone, level) = match low {
        true => (Small, Small),
        false => (Middle, Middle),
    };
    let of_pad = [
        large(Of::Tune),
        large(Of::Decay),
        Slot::new(id(Of::Tone), tone),
        Slot::new(id(Of::Level), level).level(),
        Slot::new(id(Of::Pan), Small),
    ];
    let of_kit = [
        Slot::new(ROOM_LEVEL, Middle).level(),
        Slot::new(GLUE, Small),
        Slot::new(KIT_DRIVE, Small),
    ];
    let name = Text(PADS[chosen(panel.open)].1);
    let beside = |row: Row| part(panel, row, low, cx);
    div()
        .child(named_knob_row(pad, name, params, on, of_pad))
        .child(named_knob_row(kit, n!("Kit"), params, on, of_kit))
        .child(controls(panel, layout, beside, cx))
}

/// The knobs of an open tile, with the room that each name needs in a low window.
fn part(panel: &Panel, Row { part, rest, .. }: Row, low: bool, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let id = |of| knob(panel.open, of);
    let levels = [Of::Body, Of::Strike, Of::Noise].map(id);
    let row = |at: Frame, ids: &[u16], wide: &[f32]| {
        let slots = ids.iter().enumerate().map(|(n, id)| {
            let slot = Slot::new(*id, Small);
            let slot = if levels.contains(id) {
                slot.level()
            } else {
                slot
            };
            match wide.get(n).filter(|_| low) {
                Some(wide) => slot.wide(*wide),
                None => slot,
            }
        });
        knobs(params, at, on, slots)
    };
    match part {
        0 => {
            let all = [Of::Body, Of::Strike, Of::Noise, Of::NoiseDecay, Of::Room];
            row(rest, &all.map(id), &[104., 104., 104., 130.])
        }
        1 => {
            let all = [
                Of::Sweep,
                Of::SweepTime,
                Of::Attack,
                Of::Hold,
                Of::Drive,
                Of::Filter,
            ];
            row(rest, &all.map(id), &[102., 124., 87., 88., 87.])
        }
        2 => {
            let (x, y, w, h) = rest;
            let left = w - if low { 249. } else { 241. };
            let choke = id(Of::Choke);
            let name = div()
                .text_center()
                .text_size(px(11.))
                .text_color(rgb(look::DIM))
                .child(params.name(choke));
            let top = if low { 18. } else { 32. };
            let buttons = look::narrow_tabs(params, choke).size_full();
            div()
                .child(row(
                    (x, y, left, h),
                    &[Of::Velocity, Of::VelTone].map(id),
                    &[],
                ))
                .child(
                    parts::placed((x + left, y + if low { 0. } else { 1. }, 232., 17.)).child(name),
                )
                .child(parts::placed((x + left, y + top, 232., 24.)).child(buttons))
        }
        _ => row(rest, &[VARY, ROOM_DECAY, ROOM_GATE, LO_FI], &[]),
    }
}

fn hertz(hertz: f64) -> String {
    match hertz {
        ..999.5 => format!("{hertz:.0} Hz"),
        _ => format!("{:.1} kHz", hertz / 1000.),
    }
}

/// What the filter does and where.
fn filter(way: f64) -> Option<String> {
    let pass = if way < 0. { "LP" } else { "HP" };
    Some(format!("{pass} {}", hertz(pad_corner(way)?)))
}

fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let pad = chosen(shown.open);
    let ids = knobs_of_pad(pad);
    let id = |of: Of| ids[of as usize];
    let sound = sound_of(shown.values, pad);
    let mut notes = BTreeMap::<u16, Note>::new();
    for of in [
        Of::Strike,
        Of::Body,
        Of::Noise,
        Of::NoiseDecay,
        Of::Sweep,
        Of::SweepTime,
    ] {
        if !is_used(sound, of) {
            notes.entry(id(of)).or_default().quiet = Some(t!("Not Used by This Sound"));
        }
    }
    for id in [KIT_DRIVE, LO_FI] {
        let tip = t!("The picture shows the pad without it");
        notes.entry(id).or_default().tip = Some(tip.into());
    }
    let corner = filter(shown.values[&id(Of::Filter)]);
    notes.entry(id(Of::Filter)).or_default().says = corner;
    // Some have no effect at 0, and a gate of 0 ms would sound as if there was no room. A level
    // is silent at its left end.
    let levels = (0..PADS.len()).map(|pad| knobs_of_pad(pad)[Of::Level as usize]);
    let levels = levels.chain([Of::Body, Of::Strike, Of::Noise].map(id));
    let levels = levels.chain([ROOM_LEVEL]).map(|id| (id, shapes::OFF));
    let others = [id(Of::Drive), id(Of::Filter), ROOM_GATE, KIT_DRIVE, LO_FI];
    for (id, off) in levels.chain(others.map(|id| (id, 0.))) {
        if shown.values[&id] == off {
            notes.entry(id).or_default().says = Some(t!("Off").into());
        }
    }
    notes
}
