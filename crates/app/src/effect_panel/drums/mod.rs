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
use parts::over::on_menu_key;
use parts::pages::{Pages, pages};
use parts::tiles::{Row, controls, knobs};

#[cfg(all(feature = "offscreen", feature = "capture"))]
mod bench;
#[cfg(feature = "capture")]
pub(super) mod captures;
mod grips;
mod heard;
mod live;
mod mix;
mod pads;
#[cfg(test)]
mod play_tests;
mod shapes;
#[cfg(test)]
mod sound_tests;
mod sounds;
#[cfg(test)]
mod tests;
mod tiles;

#[cfg(all(feature = "offscreen", feature = "capture"))]
pub(crate) use bench::measure;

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

/// The same while Anna has some numbers in the hand. One hand holds only one, but this shows each
/// place where one sees it.
#[cfg(any(test, feature = "capture"))]
static HELD: Family = Family {
    notes: |shown| {
        let mut notes = notes(shown);
        for id in held_by_anna() {
            notes.entry(id).or_default().hand = Some("Anna".into());
        }
        notes
    },
    ..DRUMS
};
#[cfg(any(test, feature = "capture"))]
fn held_by_anna() -> Vec<u16> {
    #[cfg(test)]
    if let Some(id) = tests::HELD_ALONE.get() {
        return vec![id];
    }
    let of = |pad: usize, of: Of| knobs_of_pad(pad)[of as usize];
    vec![
        of(0, Of::Decay),
        of(0, Of::Strike),
        of(0, Of::Sound),
        of(5, Of::Tune),
        of(9, Of::Room),
        of(10, Of::Level),
        GLUE,
        KIT_LEVEL,
        LO_FI,
    ]
}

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

/// The numbers in the four tiles.
const LAYERS: [Of; 5] = [Of::Body, Of::Strike, Of::Noise, Of::NoiseDecay, Of::Room];
const SHAPE: [Of; 6] = [
    Of::Sweep,
    Of::SweepTime,
    Of::Attack,
    Of::Hold,
    Of::Drive,
    Of::Filter,
];
const RESPONSE: [Of; 3] = [Of::Velocity, Of::VelTone, Of::Choke];
const ROOM_AND_VARY: [u16; 4] = [VARY, ROOM_DECAY, ROOM_GATE, LO_FI];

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

/// Where the row above the pads and the strike begins.
fn head_at(layout: Layout) -> f32 {
    let (_, y, ..) = layout.stage();
    y + if is_low(layout) { 9. } else { 13. }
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
    let (x, ..) = layout.stage();
    let top = head_at(layout);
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
        .child(parts::placed((x + 444., top, 274., 24.)).child(head(panel, cx)))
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

/// All pads. They are one stop for Tab, and the arrows go from one to the next. What one sees of
/// them lies below, in `pads.rs` and `mix.rs`.
fn pads(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Stateful<Div> {
    let params = panel.parameters.read(cx);
    let (now, page) = (chosen(panel.open), panel.open.page);
    let pads = PADS.into_iter().enumerate().map(|(n, (key, name))| {
        let name = Text(name).look_up();
        let sound = params.says(knobs_of_pad(n)[Of::Sound as usize]);
        let face = div().size_full().rounded(px(7.)).cursor_pointer();
        let face = face.when(page == MIX, |face| {
            face.child(mix::handles(params, n, layout))
        });
        // Its numbers are not all to be seen, so the pad itself says it.
        let mut of_pad = knobs_of_pad(n).into_iter();
        let is_held = n != now && of_pad.any(|id| look::hand(params, id).is_some());
        let face = face.when(is_held, |face| {
            let line = div().absolute().inset_0().rounded(px(7.)).border_2();
            let line = line.border_color(look::VIOLET);
            face.child(line.debug_selector(move || format!("hand-on-pad-{n}")))
        });
        let face = named(face, name_of_pad(n), name)
            .role(gpui::Role::Button)
            .aria_selected(n == now)
            .aria_value(format!("{}, {sound}", key_name(key)));
        let menu = move |panel: &Panel, cx: &App| sounds::commands(panel, n, cx);
        let face = panel.with_menu(face, name_of_pad(n), menu, cx);
        let struck = move |panel: &mut Panel, press: &MouseDownEvent, cx: &mut Context<Panel>| {
            choose(panel, n, cx);
            if press.modifiers.alt {
                sounds::carry(panel, n, press, layout, cx);
            }
        };
        let face = parts::notes::pad(face, key, struck, cx);
        parts::placed(grid(layout, page, n)).child(face)
    });
    let keys = cx.listener(move |panel, event: &KeyDownEvent, _, cx| {
        match Press::of(event, cx) {
            _ if sounds::copy_key(panel, event, cx) => {}
            Some(Press::Step { across, up, .. }) => choose(panel, beside(now, across, up), cx),
            Some(Press::Click) => sounds::tap(panel, now, cx),
            _ => return,
        }
        cx.stop_propagation();
    });
    let all = div().id("drum-pads").role(gpui::Role::Group);
    let all = params.stop(all.aria_label(t!("Kit")), "pads", cx);
    let all = on_menu_key(all, cx, move |panel, cx| {
        panel.open_menu_of(&name_of_pad(now), cx);
    });
    all.size_full().children(pads).on_key_down(keys)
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
        0 => row(rest, &LAYERS.map(id), &[104., 104., 104., 130.]),
        1 => row(rest, &SHAPE.map(id), &[102., 124., 87., 88., 87.]),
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
        _ => row(rest, &ROOM_AND_VARY, &[]),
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
