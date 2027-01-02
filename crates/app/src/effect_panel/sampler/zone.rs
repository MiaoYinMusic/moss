//! The Mapping cards and the recordings of the selected zone.

use super::controls::{
    CHOKE, FINE, GAIN, InHand, KEYS_HIGH, KEYS_LOW, PAN, REVERSE, ROOT, VELOCITY_HIGH, VELOCITY_LOW,
};
use super::mapping::art::{Columns, PALE, WAVE, Waves, outline};
use super::*;
use crate::widgets::{icons::icon, parameters::Press};
use family::live::{Picture, bounds};
use gpui::{Role, ScrollEvent, SharedString, Stateful};
use moss_project_model::{MOST_TURNS, TURNS_FULL};
use moss_project_session::{FileState, sampler::View};
use moss_ui_kit::parameters::{Lines, List};
use parts::look::{DIM, GREEN, INK, action, datum, knobs, running, signal, switch};
use std::{cell::Cell, rc::Rc};

const MAP: &str = "mapping-map";
const ADD: &str = "add-turns";
const LIST: &str = "mapping-turns";
pub(super) const REMOVE: &str = "mapping-remove-zone";
const FRAME_LEFT: f32 = 594.;
const FRAME_WIDE: f32 = 252.;
const ROW_WAVE: f32 = 68.;
const WAVE_AT: Frame = (24., 480., 506., 58.);
const WAVE_WIDE: f32 = 475.;

/// One scroll position for the rows, and independent columns for each width.
#[derive(Default)]
pub(super) struct State {
    first: Cell<usize>,
    chosen: Cell<Option<ZoneId>>,
    wheel: Cell<f32>,
    sample: Waves,
    rows: Waves,
}

impl State {
    pub(super) fn forget(&mut self) {
        self.first.set(0);
        self.chosen.set(None);
        self.wheel.set(0.);
    }
}

fn recordings(data: &PanelData, first: ZoneId) -> impl Iterator<Item = &ZoneView> {
    let zone = data.zones.iter().filter(move |view| view.id == first);
    let turns = data
        .turns
        .iter()
        .filter(move |view| view.turn_of == Some(first));
    zone.chain(turns)
}

pub(super) fn remove(panel: &mut Panel, id: ZoneId, cx: &mut Context<Panel>) {
    if panel.data.samples().any(|view| view.id == id) {
        panel.give_up_numbers(cx);
        cx.emit(PanelEvent::Remove(id));
    }
}

fn add(panel: &mut Panel, first: ZoneId, cx: &mut Context<Panel>) {
    let event = PanelEvent::AddTurns(first);
    if panel.running.as_ref().is_some_and(|now| now.event == event) {
        cx.emit(event);
    } else if panel.data.zones.iter().any(|view| view.id == first) {
        if recordings(&panel.data, first).count() >= MOST_TURNS {
            cx.emit(PanelEvent::Complain(TURNS_FULL.into()));
        } else {
            cx.emit(event);
        }
    }
}

fn command(key: &'static str, name: &'static str, contents: Div) -> Stateful<Div> {
    let face = centered().rounded(px(5.)).cursor_pointer();
    let face = face.bg(rgb(0x363a3c)).hover(|s| s.bg(rgb(0x414548)));
    let face = face
        .text_size(px(12.))
        .font_weight(gpui::FontWeight::SEMIBOLD);
    instrument::named(face.child(contents), key.into(), name)
}

pub(super) fn tools(panel: &Panel, top: f32, cx: &Context<Panel>) -> Div {
    if panel.is_browsing() {
        return div();
    }
    let plus = parts::placed((850., top - 1., 26., 26.)).child(stage::add_sample(panel, true, cx));
    let map = mapping::selected(&panel.data, panel.open)
        .map(|first| parts::placed((790., top, 55., 24.)).child(map_menu(panel, first.id, cx)));
    div().children(map).child(plus)
}

fn map_menu(panel: &Panel, first: ZoneId, cx: &Context<Panel>) -> Stateful<Div> {
    let slot = panel.data.slot;
    let event = PanelEvent::MapByPitch(slot);
    let name = n!("Map");
    if let Some(now) = panel.running.as_ref().filter(|now| now.event == event) {
        let says = format!("{} %", now.percent).into();
        let end = move |_: &mut Panel, cx: &mut Context<Panel>| cx.emit(event.clone());
        return running(panel, MAP, name, says, end, cx).px_0();
    }
    let triangle = icon(Icon::TriangleDown, 9., rgb(INK).into());
    let label = centered().gap(px(4.)).child(name.look_up()).child(triangle);
    let face = command(MAP, name.look_up(), label);
    let view = cx.weak_entity();
    let list = List {
        items: [t!("Map from C1"), t!("Map by Pitch"), t!("Add Round Robin")]
            .map(Into::into)
            .into(),
        chosen: None,
        lines: Lines::Names,
        choose: Rc::new(move |line, cx| {
            view.update(cx, |panel, cx| match line {
                0 if !panel.data.zones.is_empty() => cx.emit(PanelEvent::Map(slot)),
                1 if !panel.data.zones.is_empty() => cx.emit(PanelEvent::MapByPitch(slot)),
                2 => add(panel, first, cx),
                _ => {}
            })
            .ok();
        }),
    };
    panel
        .parameters
        .read(cx)
        .stop_list(face, MAP, cx, move |_| list.clone())
}

pub(super) fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let (_, live) = panel.family.as_ref().expect("the window of the Sampler");
    let shown = live.read(cx).shown();
    let small = is_low(layout);
    let Some(hand) = InHand::of(&shown) else {
        let add = div()
            .flex_none()
            .child(stage::add_sample(panel, false, cx).px(px(11.)));
        let card = parts::placed(layout.knobs()).flex();
        let card = card.items_center().justify_center().child(add);
        return div().when(!panel.is_browsing(), |cards| cards.child(card));
    };
    let open = hand.recording();
    let first = hand.view.id;
    let rows = Rows::of(&shown, layout, &hand);
    let top = top_of(layout);
    let head = zone_head(panel, open, first, rows.all.len(), top, cx);
    let wave = (!small).then(|| wave_button(panel, open, cx));
    let fields = fields(panel, small, cx);
    let turns = turns_head(panel, first, top, cx);
    div()
        .child(head)
        .children(wave)
        .child(fields)
        .child(turns)
        .child(rows.controls(panel, cx))
}

fn top_of(layout: Layout) -> f32 {
    if is_low(layout) { 306. } else { 449. }
}

fn heading(says: impl Into<SharedString>) -> Div {
    parts::heading(says).min_w_0().truncate()
}

fn zone_head(
    panel: &Panel,
    open: &ZoneView,
    first: ZoneId,
    count: usize,
    top: f32,
    cx: &Context<Panel>,
) -> Div {
    let start = parts::placed((24., top, 24., 24.)).child(stage::play(panel, open, cx));
    let name = open.name.clone();
    let title = heading(name.clone()).flex_1();
    let title = title
        .id("mapping-sample-name")
        .debug_selector(|| "mapping-sample-name".into())
        .role(Role::Note)
        .aria_label(name.clone())
        .tooltip(widgets::tip(name));
    let reverse = switch(panel.numbers(cx), REVERSE, n!("Reverse"));
    let remove = action(
        panel,
        REMOVE,
        n!("Remove"),
        false,
        move |panel, cx| self::remove(panel, first, cx),
        cx,
    )
    .capture_any_mouse_down(cx.listener(|panel, e: &MouseDownEvent, w, cx| {
        if e.button == MouseButton::Left {
            mapping::focus_map(panel, w, cx);
        }
    }))
    .w_auto();
    // The name beside it can be that of a single recording.
    let remove = remove.when(count > 1, |button| {
        let says = t!("Remove all {count} recordings in this zone", count);
        button.aria_label(says.clone()).tooltip(widgets::tip(says))
    });
    let line = parts::placed((55., top, 476., 24.))
        .flex()
        .items_center()
        .gap(px(8.));
    div()
        .child(start)
        .child(line.child(title).child(reverse).child(remove))
}

fn wave_button(panel: &Panel, open: &ZoneView, cx: &Context<Panel>) -> Div {
    let (x, y, wide, high) = WAVE_AT;
    let waiting =
        open.peaks.is_none() || !matches!(open.state, FileState::Ready | FileState::OnDisk);
    let damaged = open.state == FileState::Damaged;
    let button_wide = if damaged { wide - 173. } else { wide };
    let status = waiting.then(|| match open.state {
        FileState::Missing => files::missing(),
        FileState::Unsupported(_) | FileState::Damaged => {
            files::problem(open.state).unwrap_or_default().into()
        }
        _ => {
            let (says, part) = files::waiting(open);
            format!("{says} · {:.0} %", part.clamp(0., 1.) * 100.)
        }
    });
    let words = status
        .as_ref()
        .map(|says| heading(says.clone()).flex_1().text_color(rgb(DIM)));
    let name = t!("Open on the Sample Page");
    let face = centered()
        .justify_end()
        .px(px(5.))
        .cursor_pointer()
        .rounded(px(5.));
    let arrow = icon(Icon::ChevronRight, 12., rgb(INK).into()).flex_none();
    let face = face.hover(parts::lit_softly).children(words).child(arrow);
    let key = "mapping-sample-wave";
    let face = instrument::named(face, key.into(), name);
    let face = face.when_some(status, |face, says| face.aria_value(says));
    let id = open.id;
    let face = panel.pressed(face, key, cx, move |panel, _, _, cx| {
        if panel.data.samples().any(|view| view.id == id) {
            panel.show(
                Open {
                    page: SAMPLE,
                    chosen: Some(id.raw()),
                    part: None,
                },
                cx,
            );
        }
    });
    let button = parts::placed((x, y, button_wide, high)).child(face);
    div().child(button).when(damaged, |wave| {
        let place = parts::placed((x + button_wide + 4., y + 17., 164., 24.));
        wave.child(place.child(files::replace(panel, open, cx)))
    })
}

fn fields(panel: &Panel, small: bool, cx: &Context<Panel>) -> Div {
    let params = panel.numbers(cx);
    let (top, step, height, rings_top, rings_height) = if small {
        (355., 29., 25., 347., 99.)
    } else {
        (550., 35., 29., 550., 99.)
    };
    let field =
        |x, y, wide, id| parts::placed((x, y, wide, height)).child(datum(params, id).h(px(height)));
    let row = |y, name, [low, high]: [u16; 2]| {
        let label = parts::placed((23., y, 61., height)).flex().items_center();
        let label = label.text_size(px(11.)).text_color(rgb(DIM)).child(name);
        div()
            .child(label)
            .child(field(88., y, 86., low))
            .child(field(179., y, 86., high))
    };
    let line = parts::placed((277., rings_top, 1., rings_height)).child(look::divider());
    let dials = [
        Slot::new(GAIN, Middle).wide(85.),
        Slot::new(PAN, Small).wide(85.),
        Slot::new(FINE, Small).wide(83.),
    ];
    let rings = parts::placed((277.5, rings_top, 253., rings_height)).child(knobs(
        params,
        !panel.data.bypassed,
        dials,
    ));
    div()
        .child(field(23., top, 118., ROOT))
        .child(field(147., top, 118., CHOKE))
        .child(row(top + step, t!("Keys" as range), [KEYS_LOW, KEYS_HIGH]))
        .child(row(
            top + 2. * step,
            t!("Velocity"),
            [VELOCITY_LOW, VELOCITY_HIGH],
        ))
        .child(line)
        .child(rings)
}

fn turns_head(panel: &Panel, first: ZoneId, top: f32, cx: &Context<Panel>) -> Div {
    let event = PanelEvent::AddTurns(first);
    let name = n!("Add");
    let press = move |panel: &mut Panel, cx: &mut Context<Panel>| add(panel, first, cx);
    let button = match panel.running.as_ref().filter(|now| now.event == event) {
        Some(now) => running(
            panel,
            ADD,
            name,
            format!("{} %", now.percent).into(),
            press,
            cx,
        ),
        None => {
            let sign = icon(Icon::Plus, 14., rgb(INK).into());
            let face = centered().gap(px(5.)).child(sign).child(name.look_up());
            let face =
                command(ADD, name.look_up(), face).tooltip(widgets::tip(t!("Add Round Robin")));
            panel.pressed(face, ADD, cx, move |panel, _, _, cx| press(panel, cx))
        }
    };
    let title = parts::placed((561., top, 247., 24.))
        .flex()
        .items_center()
        .child(heading(t!("Round Robin")));
    div()
        .child(title)
        .child(parts::placed((819., top, 58., 24.)).child(button))
}

pub(in crate::effect_panel::sampler) struct Rows<'a> {
    all: Vec<&'a ZoneView>,
    first: usize,
    count: usize,
    open: ZoneId,
    area: Frame,
    row: f32,
    step: f32,
}

impl<'a> Rows<'a> {
    pub(super) fn of(shown: &'a Shown, layout: Layout, hand: &'a InHand) -> Self {
        let state = &shown.own::<live::Sounding>().mapping.cards;
        let all: Vec<_> = recordings(shown.data, hand.view.id).collect();
        let open = hand.recording().id;
        let (x, y, w, row, step) = if is_low(layout) {
            (559., 334., 320., 29., 32.)
        } else {
            (561., 481., 316., 38., 42.)
        };
        let [_, card] = mapping::frames(layout);
        let room = card.1 + card.3 - y - 9.;
        let count = (1 + ((room - row) / step) as usize).min(4);
        let mut first = state.first.get().min(all.len().saturating_sub(count));
        if state.chosen.replace(Some(open)) != Some(open) {
            state.wheel.set(0.);
            if let Some(selected) = all.iter().position(|view| view.id == open) {
                first = first.clamp((selected + 1).saturating_sub(count), selected);
            }
        }
        state.first.set(first);
        let area = (x, y, w, row + step * (count - 1) as f32);
        Self {
            all,
            first,
            count,
            open,
            area,
            row,
            step,
        }
    }

    pub(super) fn shown(&self) -> impl Iterator<Item = (Frame, &'a ZoneView)> + '_ {
        let (x, y, w, _) = self.area;
        self.all
            .iter()
            .skip(self.first)
            .take(self.count)
            .enumerate()
            .map(move |(n, &view)| ((x, y + self.step * n as f32, w, self.row), view))
    }

    fn controls(&self, panel: &Panel, cx: &Context<Panel>) -> Div {
        let max = self.all.len().saturating_sub(self.count);
        let step = self.step;
        let scroll = cx.listener(move |panel, e: &ScrollEvent, _, cx| {
            let by = -f32::from(e.delta.pixel_delta(px(step)).y);
            if by == 0. || max == 0 {
                return;
            }
            cx.stop_propagation();
            let state = &panel.own::<live::Sounding>(cx).mapping.cards;
            let from = state.first.get();
            let travel = (state.wheel.get() + by).clamp(-step * max as f32, step * max as f32);
            let steps = (travel / step) as isize;
            let to = from.saturating_add_signed(steps).min(max);
            state.wheel.set(travel % step);
            if to != from {
                panel.tell(cx, |own: &mut live::Sounding| {
                    own.mapping.cards.first.set(to)
                });
            }
        });
        let list = parts::placed(self.area)
            .id(LIST)
            .debug_selector(|| LIST.into())
            .role(Role::List)
            .aria_label(t!("Round Robin"));
        let list = panel.numbers(cx).stop(list, LIST, cx);
        let list = list
            .on_key_down(cx.listener(|panel, e: &KeyDownEvent, _, cx| {
                if row_key(panel, e, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_scroll(scroll);
        let keys = list.children(self.shown().map(|((x, y, w, h), view)| {
            let row = parts::placed((0., y - self.area.1, w, h));
            row_buttons(row, view, self.open, x, h, cx)
        }));
        div().child(keys)
    }
}

/// The list stays below the browser and keeps its own arrows when it has focus.
pub(in crate::effect_panel) fn rows_have_focus(panel: &Panel, w: &Window, cx: &App) -> bool {
    panel.open.page == MAPPING
        && panel.sampler_family(cx).is_some()
        && panel.numbers(cx).stop_focus(LIST, cx).is_focused(w)
}

fn choose(panel: &mut Panel, id: ZoneId, cx: &mut Context<Panel>) {
    let Some(first) = mapping::selected(&panel.data, panel.open) else {
        return;
    };
    if recordings(&panel.data, first.id).any(|view| view.id == id) {
        panel.show(
            Open {
                chosen: Some(id.raw()),
                ..panel.open
            },
            cx,
        );
    }
}

fn row_key(panel: &mut Panel, e: &KeyDownEvent, cx: &mut Context<Panel>) -> bool {
    let Some(first) = mapping::selected(&panel.data, panel.open) else {
        return false;
    };
    let Some(open) = sample(&panel.data, panel.open) else {
        return false;
    };
    let id = open.id;
    match Press::of(e, cx) {
        Some(Press::Step { up, .. }) if up != 0 => {
            let all: Vec<_> = recordings(&panel.data, first.id)
                .map(|view| view.id)
                .collect();
            let Some(at) = all.iter().position(|known| *known == id) else {
                return false;
            };
            let to = at
                .saturating_add_signed(-isize::from(up))
                .min(all.len() - 1);
            if to != at {
                choose(panel, all[to], cx);
            }
        }
        Some(Press::Click) => stage::listen(panel, id, cx),
        _ if !e.keystroke.modifiers.modified()
            && matches!(e.keystroke.key.as_str(), "delete" | "backspace") =>
        {
            if id != first.id {
                remove(panel, id, cx);
            }
        }
        _ => return false,
    }
    true
}

fn row_buttons(
    row: Div,
    view: &ZoneView,
    open: ZoneId,
    left: f32,
    h: f32,
    cx: &Context<Panel>,
) -> Div {
    let id = view.id;
    let select = div()
        .cursor_pointer()
        .rounded(px(5.))
        .hover(parts::lit_softly);
    let select = instrument::named(
        select,
        format!("mapping-turn-{}", id.raw()),
        view.name.clone(),
    )
    .role(Role::ListItem)
    .aria_selected(id == open)
    .tooltip(widgets::tip(view.name.clone()))
    .block_mouse_except_scroll()
    .on_mouse_down(
        MouseButton::Left,
        cx.listener(move |panel, _, w, cx| {
            cx.stop_propagation();
            panel.numbers(cx).stop_focus(LIST, cx).focus(w, cx);
            choose(panel, id, cx);
        }),
    );
    let play = row_button(Icon::Play, t!("Play"), format!("mapping-play-{}", id.raw()))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |panel, _, _, cx| {
                cx.stop_propagation();
                if panel.data.samples().any(|view| view.id == id) {
                    stage::listen(panel, id, cx);
                }
            }),
        );
    let remove = view.turn_of.map(|_| {
        row_button(
            Icon::Close,
            t!("Remove"),
            format!("mapping-remove-{}", id.raw()),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |panel, _, w, cx| {
                cx.stop_propagation();
                panel.numbers(cx).stop_focus(LIST, cx).focus(w, cx);
                remove(panel, id, cx);
            }),
        )
    });
    let button = |x| parts::placed((x - left - 12., (h - 24.) * 0.5, 24., 24.));
    row.child(button(577.).child(play))
        .child(parts::placed((FRAME_LEFT - left, 0., FRAME_WIDE, h)).child(select))
        .children(remove.map(|remove| button(862.).child(remove)))
}

fn row_button(sign: Icon, name: &'static str, key: String) -> Stateful<Div> {
    instrument::named(stage::square(sign, 15.), key, name)
        .tooltip(widgets::tip(name))
        .block_mouse_except_scroll()
}

pub(super) fn plays(view: &View, id: ZoneId) -> bool {
    view.voices
        .iter()
        .flatten()
        .any(|voice| voice.zone == id && voice.level > 0.)
}

pub(super) fn words(
    shown: &Shown,
    view: &View,
    layout: Layout,
    hand: &InHand,
) -> Vec<(Frame, Div)> {
    let on = shown.is_on;
    let rows = Rows::of(shown, layout, hand);
    rows.shown()
        .map(|((_, y, _, h), row)| {
            let ink = if plays(view, row.id) {
                signal(on, PALE)
            } else {
                rgb(INK).into()
            };
            let name = heading(row.name.clone()).text_color(ink);
            let x = FRAME_LEFT + 6. + ROW_WAVE + 8.;
            let label = div()
                .size_full()
                .flex()
                .items_center()
                .child(name.max_w_full());
            ((x, y, FRAME_LEFT + FRAME_WIDE - x - 6., h), label)
        })
        .collect()
}

pub(super) fn pictures(
    shown: &Shown,
    view: &View,
    layout: Layout,
    rows: Option<&Rows>,
    hand: Option<&InHand>,
) -> [Picture; 2] {
    let own = &shown.own::<live::Sounding>().mapping.cards;
    if hand.is_none() {
        own.chosen.set(None);
        own.first.set(0);
        own.wheel.set(0.);
    }
    let has_sample = |id| shown.data.samples().any(|view| view.id == id);
    own.sample.retain(has_sample);
    own.rows.retain(has_sample);
    let open = hand.map(InHand::recording).filter(|_| !is_low(layout));
    [
        sample_picture(open, &own.sample, shown.is_on),
        row_picture(rows, view, &own.rows, shown.is_on),
    ]
}

fn sample_picture(open: Option<&ZoneView>, waves: &Waves, on: bool) -> Picture {
    let wave = open.and_then(|open| waves.of(open, WAVE_WIDE));
    let has_open = open.is_some();
    let mut of = [on, has_open, wave.is_some()]
        .map(|yes| f64::from(yes as u8))
        .to_vec();
    if let Some(wave) = &wave {
        wave.of(&mut of);
    }
    let progress = open.and_then(progress);
    of.push(f64::from(progress.unwrap_or(-1.)));
    Picture {
        at: WAVE_AT,
        of,
        draw: Box::new(move |b| {
            if !has_open {
                return Vec::new();
            }
            let mut shapes: Vec<_> = drawing::rounded(b, px(5.), rgb(0x121415))
                .into_iter()
                .collect();
            let at = Rect::new(
                b.origin + point(px(7.), px(4.)),
                size(px(WAVE_WIDE), px(50.)),
            );
            if let Some(wave) = &wave {
                shapes.extend(outline(at, &wave.values, signal(on, WAVE)));
                for x in [at.left(), at.right()] {
                    let line = [point(x, at.top()), point(x, at.bottom())];
                    shapes.extend(drawing::straight(&line, 1., rgb(INK)));
                }
            }
            if let Some(part) = progress {
                shapes.extend(bar(at, part, on));
            }
            shapes
        }),
    }
}

fn progress(view: &ZoneView) -> Option<f32> {
    match view.state {
        FileState::Loading(part) | FileState::Downloading(part) => Some(part.clamp(0., 1.)),
        _ => None,
    }
}

fn bar(b: Rect, part: f32, on: bool) -> Vec<drawing::Shape> {
    let y = b.bottom() - px(2.);
    let line = |part: f32, ink: Hsla| {
        let ends = [point(b.left(), y), point(b.left() + b.size.width * part, y)];
        drawing::straight(&ends, 2., ink)
    };
    let mut shapes: Vec<_> = line(1., rgb(0x494f50).into()).into_iter().collect();
    if b.size.width * part >= px(1.) {
        shapes.extend(line(part, signal(on, GREEN)));
    }
    shapes
}

struct RowPaint {
    at: Frame,
    wave: Option<Columns>,
    progress: Option<f32>,
    selected: bool,
    lit: bool,
}

impl RowPaint {
    fn of(&self, of: &mut Vec<f64>) {
        of.extend(
            [
                self.at.0,
                self.at.1,
                self.at.2,
                self.at.3,
                self.progress.unwrap_or(-1.),
            ]
            .map(f64::from),
        );
        of.extend([self.selected, self.lit, self.wave.is_some()].map(|b| f64::from(b as u8)));
        if let Some(wave) = &self.wave {
            wave.of(of);
        }
    }

    fn draw(&self, offset: Pos, on: bool) -> Vec<drawing::Shape> {
        let b = bounds(self.at);
        let b = Rect::new(b.origin + offset, b.size);
        let ground = if self.lit {
            rgb(look::lit_field(on))
        } else {
            rgb(0x36393a)
        };
        let mut shapes: Vec<_> = drawing::rounded(b, px(5.), ground).into_iter().collect();
        let frame = Rect::new(
            point(offset.x + px(FRAME_LEFT), b.top()),
            size(px(FRAME_WIDE), b.size.height),
        );
        if self.selected {
            shapes.extend(drawing::rounded_line(frame, 5., 1., signal(on, GREEN)));
        }
        let wave_area = Rect::new(
            frame.origin + point(px(6.), px(2.)),
            size(px(ROW_WAVE), b.size.height - px(4.)),
        );
        if let Some(wave) = &self.wave {
            let ink = signal(on, if self.lit { PALE } else { WAVE });
            shapes.extend(outline(wave_area, &wave.values, ink));
        } else if let Some(part) = self.progress {
            shapes.extend(bar(wave_area, part, on));
        }
        shapes
    }
}

fn row_picture(rows: Option<&Rows>, view: &View, waves: &Waves, on: bool) -> Picture {
    let at = rows.map_or((550., 440., 338., 220.), |rows| rows.area);
    let mut of = vec![f64::from(on as u8)];
    let mut paint = Vec::new();
    let mut thumb = None;
    if let Some(rows) = rows {
        for (at, row) in rows.shown() {
            let face = RowPaint {
                at,
                wave: waves.of(row, ROW_WAVE),
                progress: progress(row),
                selected: row.id == rows.open,
                lit: plays(view, row.id),
            };
            face.of(&mut of);
            paint.push(face);
        }
        if rows.all.len() > rows.count {
            let fraction = at.3 / rows.all.len() as f32;
            thumb = Some((rows.first as f32 * fraction, rows.count as f32 * fraction));
        }
    }
    of.extend(
        thumb
            .map_or([-1.; 2], |(start, len)| [start, len])
            .map(f64::from),
    );
    Picture {
        at,
        of,
        draw: Box::new(move |b| {
            let offset = b.origin - point(px(at.0), px(at.1));
            let mut shapes: Vec<_> = paint.iter().flat_map(|row| row.draw(offset, on)).collect();
            if let Some((start, len)) = thumb {
                let x = b.right() + px(4.);
                let line = |start, len| [start, start + len].map(|y| point(x, b.top() + px(y)));
                shapes.extend(drawing::straight(&line(0., at.3), 1., rgb(0x494f50)));
                shapes.extend(drawing::straight(&line(start, len), 2., rgb(DIM)));
            }
            shapes
        }),
    }
}
