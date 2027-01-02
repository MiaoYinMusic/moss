//! What one does with a whole pad: give it another sound or the pad of a kit in the card over the
//! strike, copy it onto another one, or bring back what the loaded preset has on it.

use super::live::{Beat, PALE};
use super::shapes::{self, Numbers, Outline};
use super::*;
use drawing::Shape;
use family::gesture::{Hand, Phase};
use gpui::{Keystroke, Modifiers, canvas};
use instrument::preset_name;
use moss_project_session::Instrument;
use moss_project_session::drums::NAMES;
use parts::look::signal;
use parts::over::{Card, Command, Line};
use std::rc::Rc;
use std::sync::LazyLock;

const LISTED: u32 = 0x86cfab; // A sound in the card.

/// The groups of the sounds with their numbers, column by column.
pub(super) const GROUPS: [&[(Text, &[usize])]; 3] = [
    &[
        (n!("Kicks"), &[0, 1, 2, 3, 4]),
        (n!("Snares"), &[5, 6, 7, 8, 9]),
    ],
    &[
        (n!("Toms"), &[13, 14, 15, 16, 17, 18, 19]),
        (n!("Rim & Clap"), &[10, 11, 12]),
    ],
    &[
        (n!("Hats"), &[21, 22, 23, 24, 25]),
        (n!("Cymbals"), &[26, 27, 28, 29]),
        (n!("Percussion"), &[20, 30, 31]),
    ],
];

pub(super) static SOUNDS: Card = Card {
    name: name_of_chosen,
    columns: |_| {
        let group = |&(name, sounds): &(Text, &[usize])| {
            let title = Line::Title(name.look_up().into());
            let sounds = sounds
                .iter()
                .map(|&n| Line::Item(n, Text(NAMES[n]).look_up().into()));
            [title].into_iter().chain(sounds).collect::<Vec<_>>()
        };
        let column = |groups: &[(Text, &[usize])]| groups.iter().flat_map(group).collect();
        GROUPS.into_iter().map(column).collect()
    },
    height: 23.,
    chosen: |panel, cx| {
        let params = panel.parameters.read(cx);
        let sound = params.value(knob(panel.open, Of::Sound)) as usize;
        let tried = panel.own::<Beat>(cx).tried.as_ref();
        Some(tried.map_or(sound, |(item, _)| *item))
    },
    draw: |panel, item, cx| {
        let name = div()
            .min_w_0()
            .truncate()
            .child(Text(NAMES[item]).look_up());
        let row = div().flex().items_center().gap(px(6.));
        row.child(shape(panel, item, (28., 18.), cx)).child(name)
    },
    choose: |panel, item, cx| {
        let sound = (knob(panel.open, Of::Sound), item as f64);
        try_out(panel, item, vec![sound], cx);
    },
    end,
    head,
    foot: Some(foot),
    free: |_| Vec::new(),
};

pub(super) static KITS: Card = Card {
    name: name_of_chosen,
    columns: |_| {
        let names = Instrument::Drums.presets().into_iter().enumerate();
        let mut lines = names.map(|(n, name)| Line::Item(n, preset_name(name).into()));
        let half = kits().len().div_ceil(2);
        vec![lines.by_ref().take(half).collect(), lines.collect()]
    },
    height: 43.,
    chosen: |panel, cx| {
        if let Some((item, _)) = &panel.own::<Beat>(cx).tried {
            return Some(*item);
        }
        let pad = chosen(panel.open);
        let params = panel.parameters.read(cx);
        let is_there = |(id, value): (u16, f64)| {
            let unit = |value| params.parameter(id).to_unit(value);
            (unit(value) - unit(params.value(id))).abs() < 1e-4
        };
        let mut all = kits().iter();
        all.position(|kit| of_pad(kit, pad).into_iter().all(is_there))
    },
    draw: |panel, item, cx| {
        let pad = chosen(panel.open);
        let sound = Text(NAMES[sound_of(&kits()[item], pad).min(NAMES.len() - 1)]).look_up();
        let name = preset_name(Instrument::Drums.presets()[item]);
        let sound = div()
            .truncate()
            .font_weight(FontWeight::NORMAL)
            .child(sound);
        let sound = sound.text_color(rgb(look::DIM));
        let words = div().min_w_0().line_height(px(16.));
        let words = words
            .child(div().truncate().text_size(px(12.)).child(name))
            .child(sound);
        let row = div().flex().items_center().gap(px(10.));
        row.child(shape(panel, item, (56., 30.), cx)).child(words)
    },
    choose: |panel, item, cx| {
        let knobs = of_pad(&kits()[item], chosen(panel.open));
        try_out(panel, item, knobs, cx);
    },
    end,
    head,
    foot: Some(foot),
    free: |_| Vec::new(),
};

/// The fields that open the first card.
pub(super) static FIELDS: LazyLock<Vec<u16>> = LazyLock::new(|| {
    let sound = |pad| knobs_of_pad(pad)[Of::Sound as usize];
    (0..PADS.len()).map(sound).collect()
});

/// All numbers of each kit.
pub(super) fn kits() -> &'static [BTreeMap<u16, f64>] {
    static KITS: LazyLock<Vec<BTreeMap<u16, f64>>> = LazyLock::new(|| {
        let kits = (0..).map_while(|n| Instrument::Drums.preset(n));
        kits.map(|kit| kit.into_iter().collect()).collect()
    });
    &KITS
}

/// The twenty numbers of a pad.
pub(super) fn of_pad(values: &BTreeMap<u16, f64>, pad: usize) -> Numbers {
    let value = |id| {
        let usual = || Instrument::Drums.parameter(id).map_or(0., |it| it.default);
        values.get(&id).copied().unwrap_or_else(usual)
    };
    knobs_of_pad(pad).map(|id| (id, value(id))).into()
}

/// The shapes that the open card needs, and all that they depend on. Of a sound that is all else
/// the pad has.
pub(super) fn listed(card: &Card, values: &BTreeMap<u16, f64>, pad: usize) -> (usize, Numbers) {
    if std::ptr::eq(card, &KITS) {
        return (pad, Vec::new());
    }
    let mut numbers = shapes::numbers(values, pad);
    numbers.retain(|(id, _)| *id != knobs_of_pad(pad)[Of::Sound as usize]);
    (pad, numbers)
}

/// Works them out, behind the window.
pub(super) fn shapes_of(&(pad, ref numbers): &(usize, Numbers)) -> Vec<Outline> {
    if numbers.is_empty() {
        let kits = kits().iter();
        return kits
            .map(|kit| shapes::on_a_pad(&shapes::numbers(kit, pad), pad))
            .collect();
    }
    let id = knobs_of_pad(pad)[Of::Sound as usize];
    let with = |sound: usize| {
        let mut numbers = numbers.clone();
        numbers.push((id, sound as f64));
        shapes::in_a_list(&numbers, pad)
    };
    (0..NAMES.len()).map(with).collect()
}

fn shape(panel: &Panel, item: usize, (wide, high): (f32, f32), cx: &Context<Panel>) -> Div {
    let is_kits = panel.has_card(&KITS);
    let chosen = if is_kits { KITS.chosen } else { SOUNDS.chosen };
    let shapes = panel.own::<Beat>(cx).listed(is_kits);
    let shape = shapes.and_then(|shapes| shapes.get(item)).cloned();
    let color = match chosen(panel, cx) == Some(item) {
        true => PALE,
        false => LISTED,
    };
    let ink = signal(!panel.data.bypassed, color);
    let paint = move |b: Rect, w: &mut Window| {
        let shape = shape.and_then(|shape| pads::sound(&shape, 1., b, ink));
        let shape: Option<Shape> = shape;
        if let Some((path, color)) = shape {
            w.paint_path(path, color);
        }
    };
    let picture = canvas(|_, _, _| (), move |b, (), w, _| paint(b, w));
    let frame = div().flex_none().w(px(wide)).h(px(high));
    frame.child(picture.size_full())
}

fn name_of_chosen(panel: &Panel) -> Text {
    Text(PADS[chosen(panel.open)].1)
}

/// The key of the pad, and the buttons of both cards.
fn head(panel: &Panel, cx: &Context<Panel>) -> Div {
    let key = key_name(PADS[chosen(panel.open)].0);
    let row = Pages {
        name: n!("Sounds"),
        names: vec![t!("Sounds").into(), t!("Kits").into()],
        chosen: usize::from(panel.has_card(&KITS)),
        signs: &[],
        dots: &[],
        hands: &[],
    };
    let open = |panel: &mut Panel, page: usize, cx: &mut Context<Panel>| {
        panel.ask_for_card([&SOUNDS, &KITS][page], cx);
    };
    let row = pages(panel, (0., 0., 168., 24.), row, open, cx);
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_between()
        .pr(px(48.))
        .child(div().text_color(rgb(look::DIM)).child(key))
        .child(div().flex_none().w(px(168.)).h(px(24.)).child(row))
}

fn foot(panel: &Panel, cx: &Context<Panel>) -> Div {
    let pad = chosen(panel.open);
    let is_quiet = in_preset(panel, pad, cx).is_none();
    let press = move |panel: &mut Panel, cx: &mut Context<Panel>| reset(panel, pad, cx);
    let name = n!("Reset Pad");
    div().child(look::action(panel, "reset-pad", name, is_quiet, press, cx))
}

/// These numbers are heard until the card closes.
fn try_out(panel: &mut Panel, item: usize, knobs: Numbers, cx: &mut Context<Panel>) {
    panel.tell(cx, |own: &mut Beat| own.tried = Some((item, knobs.clone())));
    let slot = panel.data.slot;
    cx.emit(PanelEvent::Turn {
        slot,
        knobs,
        finished: false,
    });
    let (_, live) = panel.family.as_ref().expect("a family window");
    let is_playing = live.read(cx).shown().song.is_playing;
    if !is_playing {
        tap(panel, chosen(panel.open), cx);
    }
}

const CHANGE_PAD: &str = n!("Change Pad").0;

fn end(panel: &mut Panel, keep: bool, cx: &mut Context<Panel>) {
    let Some((_, knobs)) = panel.tell(cx, |own: &mut Beat| own.tried.take()) else {
        return;
    };
    let slot = panel.data.slot;
    match keep {
        true => cx.emit(PanelEvent::ChangeKnobs {
            slot,
            label: CHANGE_PAD,
            knobs,
        }),
        false => cx.emit(PanelEvent::LetGo {
            slot,
            knobs: knobs.into_iter().map(|(id, _)| id).collect(),
        }),
    }
}

/// Strikes a pad without a hand on it.
pub(super) fn tap(panel: &mut Panel, pad: usize, cx: &mut Context<Panel>) {
    if panel.data.bypassed {
        return;
    }
    let key = PADS[pad].0;
    panel.strike(key, Some(USUAL_VELOCITY), cx);
    panel.release(key, cx);
}

/// What the preset that the title names has on a pad, or new Drums if there is none. Nothing if the
/// loaded one is not there any more.
fn in_preset(panel: &Panel, pad: usize, cx: &App) -> Option<Numbers> {
    let all = panel.preset_list(cx);
    let Some((n, _)) = panel.loaded(&all) else {
        let is_new = panel.data.sound.name.is_empty();
        return is_new.then(|| of_pad(&BTreeMap::new(), pad));
    };
    let sound = all[n].preset.sound().ok()?;
    Some(of_pad(&sound.values, pad))
}

fn reset(panel: &mut Panel, pad: usize, cx: &mut Context<Panel>) {
    let Some(knobs) = in_preset(panel, pad, cx) else {
        return;
    };
    // What somebody tries in the card is gone then.
    panel.tell(cx, |own: &mut Beat| own.tried = None);
    let slot = panel.data.slot;
    cx.emit(PanelEvent::ChangeKnobs {
        slot,
        label: CHANGE_PAD,
        knobs,
    });
}

/// Puts what is on one pad now onto another one, which keeps its key.
fn copy(panel: &mut Panel, from: usize, to: usize, cx: &mut Context<Panel>) {
    let knobs = of_pad(panel.parameters.read(cx).values(), from);
    let ids = knobs_of_pad(to).into_iter();
    let knobs = ids.zip(knobs).map(|(id, (_, value))| (id, value)).collect();
    let slot = panel.data.slot;
    cx.emit(PanelEvent::ChangeKnobs {
        slot,
        label: CHANGE_PAD,
        knobs,
    });
}

pub(super) fn copy_pad(panel: &mut Panel, pad: usize, cx: &mut Context<Panel>) {
    panel.tell(cx, |own: &mut Beat| own.copied = Some(pad));
}

pub(super) fn paste_pad(panel: &mut Panel, pad: usize, cx: &mut Context<Panel>) {
    if let Some(from) = panel.own::<Beat>(cx).copied.filter(|from| *from != pad) {
        copy(panel, from, pad, cx);
    }
}

/// Copy and Paste while the pads have the keys or after a click on one. Returns false for every
/// other key.
pub(super) fn copy_key(panel: &mut Panel, key: &Keystroke, cx: &mut Context<Panel>) -> bool {
    let pad = chosen(panel.open);
    if key.modifiers != Modifiers::secondary_key(cx) {
        return false;
    }
    match key.key.as_str() {
        "c" => copy_pad(panel, pad, cx),
        "v" => paste_pad(panel, pad, cx),
        _ => return false,
    }
    true
}

/// The menu of a pad.
pub(super) fn commands(panel: &Panel, pad: usize, cx: &App) -> Vec<Command> {
    let command = |name: &'static str, run: fn(&mut Panel, usize, &mut Context<Panel>)| Command {
        name: name.into(),
        run: Rc::new(move |panel: &mut Panel, cx: &mut Context<Panel>| run(panel, pad, cx)),
    };
    let mut all = vec![command(t!("Copy Pad"), copy_pad)];
    if panel.own::<Beat>(cx).copied.is_some() {
        all.push(command(t!("Paste Pad"), paste_pad));
    }
    if in_preset(panel, pad, cx).is_some() {
        all.push(command(t!("Reset Pad"), reset));
    }
    all.push(command(t!("Choose Sound…"), |panel, pad, cx| {
        choose(panel, pad, cx);
        panel.ask_for_card(&SOUNDS, cx);
    }));
    all
}

/// A drag with Option takes a pad to another one.
pub(super) fn carry(
    panel: &mut Panel,
    pad: usize,
    press: &gpui::MouseDownEvent,
    layout: Layout,
    cx: &mut Context<Panel>,
) {
    let page = panel.open.page;
    let over = move |hand: Hand| {
        let is_over =
            |to: &usize| family::live::bounds(grid(layout, page, *to)).contains(&hand.now);
        (0..PADS.len()).find(is_over).filter(|to| *to != pad)
    };
    // If a friend changes it now, it is another one.
    let thing =
        move |panel: &Panel, cx: &App| Some(of_pad(panel.parameters.read(cx).values(), pad));
    let follow = move |panel: &mut Panel, hand: Hand, phase, cx: &mut Context<Panel>| {
        let to = over(hand);
        let target = to.filter(|_| phase == Phase::Moves);
        panel.tell(cx, |own: &mut Beat| own.target = target);
        if let Some(to) = to.filter(|_| phase == Phase::Ends) {
            copy(panel, pad, to, cx);
            choose(panel, to, cx);
        }
    };
    panel.take_hold(press, thing, follow, cx);
}
