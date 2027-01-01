//! The Sampler's zones and their keyboard. The same places are used to draw and to take a zone.

pub(super) mod art;
#[cfg(test)]
#[path = "mapping_tests.rs"]
mod mapping_tests;

use super::controls::{InHand, KEYS_HIGH, KEYS_LOW, MAPPED, ROOT, VELOCITY_HIGH, VELOCITY_LOW};
use super::live::Sounding;
use super::*;
use crate::widgets::parameters::Press;
use family::live::{Picture, bounds};
use gpui::{Role, ScrollEvent};
use moss_project_model::Zone;
use moss_project_session::sampler::View;
use parts::look::{Way, grip_on};
use parts::notes::{Keys, Touch, key_name, sounding};
use parts::tags::{Side, names};
use std::cell::{Cell, RefCell};
use std::cmp::Reverse;

pub(super) const LAYER_FADE: u16 = 2048;
const LEFT: f32 = 42.;
const KEY: f32 = 14.;
const COUNT: u8 = 60;
/// From this C on one sees all keys that are left.
const HIGHEST: u8 = 72;
const PRESETS: f32 = 446.;
const FIELD: &str = "mapping-zones";
/// The field Layer Fade is 100 wide.
const FADE_LEFT: f32 = 685.;
const LINE_LEFT: f32 = 341.;
const CHOKE: u32 = 0xedbc83;

/// A recording that takes turns uses its zone's map.
pub(in crate::effect_panel) fn selected(data: &PanelData, open: Open) -> Option<&ZoneView> {
    let view = sample(data, open)?;
    match view.turn_of {
        Some(id) => data
            .zones
            .iter()
            .find(|view| view.id == id)
            .or(data.zones.first()),
        None => Some(view),
    }
}

fn ordered(data: &PanelData) -> Vec<&ZoneView> {
    let mut zones: Vec<_> = data.zones.iter().collect();
    zones.sort_by_key(|view| (view.zone.keys.0, view.zone.velocities.0));
    zones
}

/// A missing zone gives its place to the following one, or the preceding one at the end.
pub(in crate::effect_panel) fn after_removal(
    before: &PanelData,
    now: &PanelData,
    id: ZoneId,
) -> Option<ZoneId> {
    let old = ordered(before);
    let at = old.iter().position(|view| view.id == id)?;
    old[at + 1..]
        .iter()
        .chain(old[..at].iter().rev())
        .find(|view| now.zones.iter().any(|zone| zone.id == view.id))
        .map(|view| view.id)
        .or_else(|| ordered(now).first().map(|view| view.id))
}

#[derive(Default)]
pub(super) struct State {
    seen: Cell<Option<(ZoneId, (u8, u8))>>,
    lowest: Cell<Option<u8>>,
    over: Cell<Option<ZoneId>>,
    wheel: Cell<f32>,
    visible: RefCell<art::Visible>,
    waves: art::Waves,
    pub cards: zone::State,
}

impl State {
    fn lowest(&self, shown: &Shown, chosen: Option<&InHand>) -> u8 {
        let chosen = chosen.map(|now| (now.view.id, now.view.zone.keys));
        if let Some(lowest) = self.lowest.get() {
            if shown.before.is_some() || shown.held.is_some() || self.seen.replace(chosen) == chosen
            {
                return lowest;
            }
            let Some((_, range)) = chosen else {
                return lowest;
            };
            let lowest = reveal(range, lowest);
            self.lowest.set(Some(lowest));
            return lowest;
        }

        let mut all = shown.data.zones.iter().map(|view| view.zone.keys);
        let extremes = all
            .next()
            .map(|first| all.fold(first, |(low, high), (a, b)| (low.min(a), high.max(b))));
        let fits = |(low, high), from| from <= low && high < from + COUNT;
        let lowest = match extremes {
            None => 36,
            Some(range) if fits(range, 36) => 36,
            Some(range) if fits(range, c_of(range.0)) => c_of(range.0),
            Some(_) => chosen.map_or(36, |(_, range)| reveal(range, 36)),
        };
        // The empty keyboard is the default view, but the first imported zone still gets fitted.
        if extremes.is_some() {
            self.lowest.set(Some(lowest));
            self.seen.set(chosen);
        }
        lowest
    }
}

fn c_of(key: u8) -> u8 {
    key - key % 12
}

fn reveal((low, high): (u8, u8), from: u8) -> u8 {
    let to = if low <= from && high >= from + COUNT - 1 {
        from
    } else if low < from || high >= c_of(low) + COUNT {
        c_of(low)
    } else if high >= from + COUNT {
        c_of(high - COUNT + 12)
    } else {
        from
    };
    to.min(HIGHEST)
}

#[derive(Clone, Copy)]
struct Map {
    lowest: u8,
    small: bool,
}

impl Map {
    fn of(shown: &Shown, layout: Layout, chosen: Option<&InHand>) -> Self {
        let own = &shown.own::<Sounding>().mapping;
        Self {
            lowest: own.lowest(shown, chosen),
            small: is_low(layout),
        }
    }

    fn keys(self) -> Keys {
        Keys {
            from: self.lowest,
            count: COUNT.min(128 - self.lowest),
        }
    }

    fn end(self) -> u8 {
        self.lowest + self.keys().count
    }

    fn x(self, key: u8) -> f32 {
        LEFT + KEY * (f32::from(key) - f32::from(self.lowest))
    }

    fn top(self) -> f32 {
        if self.small { 87. } else { 97. }
    }

    fn line_top(self) -> f32 {
        if self.small { 53. } else { 57. }
    }

    fn foot(self) -> f32 {
        if self.small { 238. } else { 361. }
    }

    fn step(self) -> f32 {
        (self.foot() - self.top()) / 127.
    }

    fn y(self, velocity: f32) -> f32 {
        self.foot() - (velocity - 1.) * self.step()
    }

    fn field(self) -> Frame {
        (
            LEFT,
            self.top(),
            self.x(self.end()) - LEFT,
            self.foot() - self.top(),
        )
    }

    fn keyboard(self) -> Frame {
        (
            LEFT,
            self.foot() + 5.,
            self.keys().natural_width(24.),
            if self.small { 41. } else { 57. },
        )
    }

    fn root(self, zone: Zone) -> Option<Pos> {
        self.keys().dot(bounds(self.keyboard()), zone.root)
    }
}

#[derive(Clone, Copy)]
struct PlacedZone<'a> {
    view: &'a ZoneView,
    area: Rect,
    chosen: bool,
    stacked: bool,
}

impl PlacedZone<'_> {
    fn name_room(self) -> bool {
        self.area.size.width >= px(56.) && self.area.size.height >= px(36.)
    }
}

/// From the lowest: larger zones below smaller ones, but the chosen one above all that do not lie
/// inside of it. So the mouse reaches each of them.
fn places<'a>(map: Map, data: &'a PanelData, now: Option<&'a InHand>) -> Vec<PlacedZone<'a>> {
    let chosen = now.map(|now| now.view.id);
    let view = |view: &'a ZoneView| {
        now.filter(|now| now.view.id == view.id)
            .map_or(view, |now| &now.view)
    };
    let mut stacks = BTreeMap::<_, Vec<_>>::new();
    for (i, view) in data.zones.iter().map(view).enumerate() {
        stacks
            .entry((view.zone.keys, view.zone.velocities))
            .or_default()
            .push((i, view));
    }
    let mut placed = Vec::new();
    for ((keys, velocities), mut stack) in stacks {
        let first = stack[0].0;
        if let Some(at) = stack.iter().position(|(_, view)| Some(view.id) == chosen) {
            stack[..=at].rotate_right(1);
        }
        let count = stack.len().min(3);
        let area_of = |(low, high): (u8, u8)| u32::from(high) - u32::from(low) + 1;
        let size = area_of(keys) * area_of(velocities);
        let inside = now.is_some_and(|now| {
            let zone = now.view.zone;
            let contains = |(a, b), (c, d)| a <= c && d <= b;
            contains(zone.keys, keys)
                && contains(zone.velocities, velocities)
                && (keys, velocities) != (zone.keys, zone.velocities)
        });
        let x = map.x(keys.0.max(map.lowest));
        let right = map.x((keys.1 + 1).min(map.end()));
        let y = map.y(f32::from(velocities.1) + 1.);
        let foot = map.y(f32::from(velocities.0));
        if right <= x {
            continue;
        }
        for (depth, (_, view)) in stack.into_iter().enumerate() {
            let step = 5. * count.saturating_sub(depth + 1) as f32;
            let width = right - x;
            let height = foot - y;
            let inset = |span: f32| ((span - 1.) * 0.5).clamp(0., 1.5);
            let (dx, dy) = (inset(width), inset(height));
            let reduce = |span: f32| step.min((span - 7.).max(0.));
            let area = bounds((
                x + dx,
                y + dy,
                (width - 2. * dx - reduce(width)).max(1.),
                (height - 2. * dy - reduce(height)).max(1.),
            ));
            let chosen = Some(view.id) == chosen;
            let stacked = count > 1;
            let layer = if inside { 2 } else { u8::from(chosen) };
            placed.push((
                (layer, Reverse(size), first, Reverse(depth)),
                PlacedZone {
                    view,
                    area,
                    chosen,
                    stacked,
                },
            ));
        }
    }
    placed.sort_unstable_by_key(|(order, _)| *order);
    placed.into_iter().map(|(_, zone)| zone).collect()
}

pub(super) fn frames(layout: Layout) -> [Frame; 2] {
    Layout::split(layout.knobs(), Some([530., 338.]))
}

pub(super) fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    zone::cards(panel, layout, cx)
}

/// The last zone takes the map, its card and the wave away, including their stops for Tab.
pub(in crate::effect_panel) fn keep_focus(panel: &Panel, w: &mut Window, cx: &mut Context<Panel>) {
    if !panel.data.zones.is_empty() || panel.sampler_family(cx).is_none() {
        return;
    }
    let params = panel.parameters.read(cx);
    if panel.numbers(cx).has_focus(w) || params.stop_focus(zone::REMOVE, cx).is_focused(w) {
        let key = if panel.is_browsing() {
            n!("Page").0
        } else {
            "add-first-sample"
        };
        params.stop_focus(key, cx).focus(w, cx);
    }
}

pub(super) fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let (_, live) = panel.family.as_ref().expect("the window of the Sampler");
    let shown = live.read(cx).shown();
    let now = InHand::of(&shown);
    let map = Map::of(&shown, layout, now.as_ref());
    let right = if panel.is_browsing() {
        PRESETS
    } else {
        layout.width
    };
    let wide = (right - LEFT).min(map.keyboard().2);
    let keys = Touch {
        id: "mapping-keys",
        keys: map.keys(),
        cursor: None,
        play: sounding(cx),
    };
    let keyboard = parts::placed(map.keyboard()).child(keys.sliding(wide, cx));
    let wheel = cx.listener(move |panel, event: &ScrollEvent, _, cx| {
        let delta = event.delta.pixel_delta(px(20.));
        let by = if delta.x == px(0.) && event.modifiers.shift {
            delta.y
        } else {
            delta.x
        };
        let at = panel.parameters.read(cx).inside(event.position);
        let foot = map.keyboard().1 + map.keyboard().3;
        if by == px(0.)
            || at.x < px(12.)
            || at.x >= px(right)
            || !(px(map.top())..=px(foot)).contains(&at.y)
        {
            return;
        }
        cx.stop_propagation();
        if busy(panel, cx) {
            return;
        }
        let wheel = &panel.own::<Sounding>(cx).mapping.wheel;
        let travel = (wheel.get() - f32::from(by)).clamp(-220., 220.);
        let steps = (travel / 20.) as i16;
        wheel.set(travel % 20.);
        if steps != 0 {
            scroll(panel, map.lowest, steps, cx);
        }
    });
    let all = places(map, &panel.data, now.as_ref());
    let stage = parts::placed((0., 0., layout.width, layout.height))
        .on_scroll(wheel)
        .when(!panel.is_browsing(), |stage| {
            let fade = look::narrow_datum(panel.parameters.read(cx), LAYER_FADE);
            stage.child(
                parts::placed((FADE_LEFT, map.line_top(), 100., 24.))
                    .debug_selector(|| "mapping-layer-fade".into())
                    .child(fade),
            )
        })
        .child(zone::tools(panel, map.line_top(), cx));
    let Some(now) = &now else {
        return stage.child(keyboard);
    };
    let (x, y, w, h) = map.field();
    let field = parts::placed((x, y, w.min(right - x), h)).id(FIELD);
    let field = zone_stop(panel, field, now, cx)
        .on_hover(cx.listener(|panel, over: &bool, _, cx| {
            if !over {
                point_at(panel, None, cx);
            }
        }))
        .children(
            all.iter()
                .copied()
                .filter_map(|zone| zone_body(cx, map, zone, right)),
        );
    let chosen = all.iter().find(|zone| zone.chosen).copied();
    stage
        .child(field)
        .child(keyboard)
        .children(arrows(panel, map, right, cx))
        .child(grips(panel.numbers(cx), map, chosen, now, right, layout))
}

fn busy(panel: &Panel, cx: &App) -> bool {
    panel.gesture.is_some()
        || panel.sounding.is_some()
        || panel.sets().any(|set| set.read(cx).in_hand().is_some())
}

fn scroll(panel: &Panel, from: u8, by: i16, cx: &mut Context<Panel>) {
    if busy(panel, cx) {
        return;
    }
    let from = panel
        .own::<Sounding>(cx)
        .mapping
        .lowest
        .get()
        .unwrap_or(from);
    let next = (i16::from(from) + 12 * by).clamp(0, HIGHEST.into()) as u8;
    if next != from {
        panel.tell(cx, |own: &mut Sounding| {
            own.mapping.lowest.set(Some(next));
            own.mapping.over.set(None);
        });
    }
}

fn arrows(panel: &Panel, map: Map, right: f32, cx: &Context<Panel>) -> Vec<Div> {
    let [left, end] = panel
        .data
        .zones
        .iter()
        .fold([false; 2], |[left, end], view| {
            [
                left || view.zone.keys.0 < map.lowest,
                end || view.zone.keys.1 >= map.end(),
            ]
        });
    let (_, y, width, _) = map.keyboard();
    [
        (
            left,
            15.,
            -1,
            Icon::ChevronLeft,
            "mapping-earlier",
            t!("Previous Octave"),
        ),
        (
            end,
            LEFT + width - 24.,
            1,
            Icon::ChevronRight,
            "mapping-later",
            t!("Next Octave"),
        ),
    ]
    .into_iter()
    .filter(move |(show, x, ..)| *show && *x + 24. <= right)
    .map(move |(_, x, way, icon, id, says)| {
        let face = instrument::named(stage::square(icon, 15.).bg(rgb(0x363a3c)), id.into(), says);
        let face = face.tooltip(widgets::tip(says));
        let face = panel.pressed(face, id, cx, move |panel, _, _, cx| {
            scroll(panel, map.lowest, way, cx);
        });
        parts::placed((x, y + 2., 24., 24.)).child(face)
    })
    .collect()
}

fn choose(panel: &mut Panel, id: ZoneId, cx: &mut Context<Panel>) {
    // One of its recordings can be open already.
    let is_open = |turn: &ZoneView| Some(turn.id.raw()) == panel.open.chosen;
    let mut turns = panel.data.turns.iter();
    if turns.any(|turn| is_open(turn) && turn.turn_of == Some(id)) {
        return;
    }
    if panel.data.zones.iter().any(|view| view.id == id) && panel.open.chosen != Some(id.raw()) {
        panel.show(
            Open {
                chosen: Some(id.raw()),
                ..panel.open
            },
            cx,
        );
    }
}

fn zone_stop(
    panel: &Panel,
    field: gpui::Stateful<Div>,
    now: &InHand,
    cx: &Context<Panel>,
) -> gpui::Stateful<Div> {
    let field = field.role(Role::Group).aria_label(art::spoken(&now.view));
    let field = panel
        .numbers(cx)
        .stop(field, FIELD, cx)
        .key_context("PanelKeys PanelArrows");
    field.on_key_down(cx.listener(|panel, e: &KeyDownEvent, _, cx| {
        let Some(zone) = selected(&panel.data, panel.open) else {
            return;
        };
        match Press::of(e, cx) {
            Some(Press::Step { across, .. }) if across != 0 => {
                let all = ordered(&panel.data);
                let at = all
                    .iter()
                    .position(|view| view.id == zone.id)
                    .expect("the selected zone");
                let next = (at as isize + isize::from(across)).rem_euclid(all.len() as isize);
                choose(panel, all[next as usize].id, cx);
            }
            _ if !e.keystroke.modifiers.modified()
                && matches!(e.keystroke.key.as_str(), "delete" | "backspace") =>
            {
                super::zone::remove(panel, zone.id, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }))
}

fn point_at(panel: &Panel, to: Option<ZoneId>, cx: &mut Context<Panel>) {
    if panel.own::<Sounding>(cx).mapping.over.get() != to {
        panel.tell(cx, |own: &mut Sounding| own.mapping.over.set(to));
    }
}

pub(super) fn focus_map(panel: &Panel, w: &mut Window, cx: &mut Context<Panel>) {
    panel.numbers(cx).stop_focus(FIELD, cx).focus(w, cx);
}

fn zone_body(
    cx: &Context<Panel>,
    map: Map,
    placed: PlacedZone,
    right: f32,
) -> Option<gpui::Stateful<Div>> {
    let b = placed.area;
    let width = b.right().min(px(right)) - b.left();
    if width < px(1.) {
        return None;
    }
    let id = placed.view.id;
    let name = format!("mapping-zone-{}", id.raw());
    let frame = (
        f32::from(b.left()) - LEFT,
        f32::from(b.top()) - map.top(),
        width.into(),
        b.size.height.into(),
    );
    let press = cx.listener(move |panel, e: &MouseDownEvent, w, cx| {
        cx.stop_propagation();
        let Some(view) = panel.data.zones.iter().find(|view| view.id == id) else {
            return;
        };
        let pull = move_zone(
            map,
            view.zone,
            e.position,
            e.modifiers.shift,
            e.modifiers.platform,
        )
        .with_focus(FIELD);
        choose(panel, id, cx);
        point_at(panel, Some(id), cx);
        let set = panel.numbers.clone().expect("the numbers of the Sampler");
        set.update(cx, |set, cx| set.grab(pull, e, w, cx));
    });
    let over = cx.listener(move |panel, over: &bool, _, cx| {
        if !busy(panel, cx) {
            let here = panel.own::<Sounding>(cx).mapping.over.get();
            if *over || here == Some(id) {
                point_at(panel, over.then_some(id), cx);
            }
        }
    });
    Some(
        parts::placed(frame)
            .id(name.clone())
            .debug_selector(move || name.clone())
            .cursor(CursorStyle::OpenHand)
            // The wheel moves the keys below.
            .block_mouse_except_scroll()
            .on_hover(over)
            .on_mouse_down(MouseButton::Left, press),
    )
}

fn move_zone(map: Map, zone: Zone, from: Pos, one_way: bool, with_root: bool) -> pull::Pull {
    let ids = [KEYS_LOW, KEYS_HIGH, VELOCITY_LOW, VELOCITY_HIGH];
    let turns = ids.into_iter().chain(with_root.then_some(ROOT)).collect();
    let first = Cell::new(None);
    pull::Pull::to("mapping-move".into(), turns, from, move |at| {
        let (x, y) = travel(map, from, at);
        let (mut x, mut y) = (x.round() as i16, y.round() as i16);
        if one_way && (x != 0 || y != 0 || first.get().is_some()) {
            let along = first
                .get()
                .unwrap_or_else(|| (at.x - from.x).abs() >= (at.y - from.y).abs());
            first.set(Some(along));
            if along { y = 0 } else { x = 0 }
        }
        let (a, b) = from_range(zone.keys);
        let (c, d) = from_range(zone.velocities);
        let (low, high) = if with_root {
            (a.min(zone.root.into()), b.max(zone.root.into()))
        } else {
            (a, b)
        };
        let x = x.clamp(-low, 127 - high);
        let y = y.clamp(1 - c, 127 - d);
        ids.into_iter()
            .zip([a + x, b + x, c + y, d + y])
            .chain(with_root.then_some((ROOT, i16::from(zone.root) + x)))
            .map(|(id, n)| (id, f64::from(n)))
            .collect()
    })
    .direct()
}

fn travel(map: Map, from: Pos, to: Pos) -> (f32, f32) {
    (
        f32::from(to.x - from.x) / KEY,
        f32::from(from.y - to.y) / map.step(),
    )
}

fn from_range((a, b): (u8, u8)) -> (i16, i16) {
    (a.into(), b.into())
}

struct Grip {
    at: Pos,
    target: Rect,
    way: Way,
    ids: Vec<u16>,
}

fn sides(map: Map, chosen: PlacedZone) -> Vec<Grip> {
    let b = chosen.area;
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let (x, y) = (b.center().x, b.center().y);
    let (low, high) = chosen.view.zone.keys;
    let [left, right] = [low >= map.lowest, high < map.end()];
    let mut grips = Vec::new();
    let mut add = |at, target: Rect, way, ids| {
        // Here the parts that look out behind the front zone still take a press.
        let target = if chosen.stacked {
            let end = point(
                target.right().min(b.right()),
                target.bottom().min(b.bottom()),
            );
            Rect::from_corners(target.origin, end)
        } else {
            target
        };
        grips.push(Grip {
            at,
            target,
            way,
            ids,
        });
    };
    let center = |at, w, h| Rect::centered_at(at, size(px(w), px(h)));
    let across = ((w - 6.) * 0.5).clamp(2., 10.);
    let up = ((h - 6.) * 0.5).clamp(0., 10.);
    let offset = if w < 30. {
        (h / 2. - 7.).clamp(0., 24.)
    } else {
        0.
    };
    for (show, x, y, id) in [
        (left, b.left(), y, KEYS_LOW),
        (right, b.right(), y + px(offset), KEYS_HIGH),
    ] {
        if show {
            add(
                point(x, y),
                center(point(x, y), 2. * across, 14.),
                Way::Fine,
                vec![id],
            );
        }
    }
    for (edge, sign, id) in [
        (b.top(), -1., VELOCITY_HIGH),
        (b.bottom(), 1., VELOCITY_LOW),
    ] {
        let at = point(x, edge);
        let hit = point(x, edge + px(sign * (5. - up)));
        add(at, center(hit, 14., 10.), Way::FineUp, vec![id]);
        if w >= 48. && h >= 48. {
            for (show, side, key) in [(left, b.left(), KEYS_LOW), (right, b.right(), KEYS_HIGH)] {
                if show {
                    let at = point(side, edge);
                    add(at, center(at, 13., 13.), Way::Round, vec![key, id]);
                }
            }
        }
    }
    grips
}

fn side_pull(map: Map, zone: Zone, grip: &Grip) -> pull::Pull {
    let ids = grip.ids.clone();
    let key = if ids.len() == 2 {
        format!("mapping-grip-{}-{}", ids[0], ids[1])
    } else {
        format!("mapping-grip-{}", ids[0])
    };
    let from = grip.at;
    pull::Pull::to(key, ids.clone(), from, move |at| {
        let (x, y) = travel(map, from, at);
        let (a, b) = from_range(zone.keys);
        let (c, d) = from_range(zone.velocities);
        let (x, y) = (x.round() as i16, y.round() as i16);
        ids.iter()
            .map(|&id| {
                let value = match id {
                    KEYS_LOW => (a + x).clamp(0, b),
                    KEYS_HIGH => (b + x).clamp(a, 127),
                    VELOCITY_LOW => (c + y).clamp(1, d),
                    _ => (d + y).clamp(c, 127),
                };
                (id, f64::from(value))
            })
            .collect()
    })
}

fn grips(
    params: &Parameters,
    map: Map,
    chosen: Option<PlacedZone>,
    now: &InHand,
    right: f32,
    layout: Layout,
) -> Div {
    let mut faces = div();
    let mut words = Vec::new();
    let mut taken = Vec::new();
    let whole = params.holds(KEYS_LOW)
        && params.holds(KEYS_HIGH)
        && params.holds(VELOCITY_LOW)
        && params.holds(VELOCITY_HIGH);
    let corner = [KEYS_LOW, KEYS_HIGH].iter().any(|&id| params.holds(id))
        && [VELOCITY_LOW, VELOCITY_HIGH]
            .iter()
            .any(|&id| params.holds(id));
    let has_hand = |ids: &[u16]| ids.iter().any(|&id| params.hand(id).is_some());
    let limit = bounds((
        12.,
        map.top() - 25.,
        right - 12.,
        map.foot() - map.top() + 25. + map.keyboard().3,
    ));
    if let Some(chosen) = chosen {
        let b = chosen.area;
        if has_hand(&MAPPED) {
            let end = b.right().min(px(right));
            if end - b.left() >= px(2.) {
                faces = faces.child(
                    parts::placed((
                        b.left().into(),
                        b.top().into(),
                        (end - b.left()).into(),
                        b.size.height.into(),
                    ))
                    .debug_selector(|| "mapping-violet-zone".into())
                    .rounded(px(5.))
                    .border_2()
                    .border_color(look::VIOLET),
                );
            }
        }
        let visible =
            |grip: &Grip| grip.target.right() <= px(right) && grip.at.x + px(8.) <= px(right);
        for grip in sides(map, chosen).into_iter().filter(visible) {
            let held = !whole
                && (grip.ids.len() == 2) == corner
                && grip.ids.iter().all(|&id| params.holds(id));
            let tag = held || grip.ids.len() == 1 && has_hand(&grip.ids);
            if tag {
                let mut name = look::name(params, grip.at, &grip.ids).within(limit);
                if name.at.x > limit.center().x {
                    name = name.side(Side::Left);
                }
                words.push(name);
            }
            taken.push(grip.target);
            let pull = side_pull(map, chosen.view.zone, &grip).with_focus(FIELD);
            faces = faces.child(grip_on(params, grip.at, grip.way, pull, grip.target));
        }
    }
    let b = bounds(map.keyboard());
    if let Some(at) = map
        .root(now.view.zone)
        .filter(|at| at.x + px(7.) <= px(right))
    {
        let target = Rect::centered_at(at, size(px(14.), px(14.)));
        let places: Vec<_> = map
            .keys()
            .places(b)
            .map(|(key, _, b)| (key, b.center().x))
            .collect();
        let pull = pull::Pull::to("mapping-root".into(), vec![ROOT], at, move |to| {
            let (key, _) = places
                .iter()
                .min_by(|a, b| {
                    f32::from((a.1 - to.x).abs()).total_cmp(&f32::from((b.1 - to.x).abs()))
                })
                .expect("visible keys");
            vec![(ROOT, f64::from(*key))]
        });
        if !whole && (params.holds(ROOT) || has_hand(&[ROOT])) {
            words.push(
                look::name(params, at, &[ROOT])
                    .side(Side::Above)
                    .within(limit),
            );
        }
        faces = faces.child(grip_on(params, at, Way::Dot, pull, target));
        taken.push(target);
    }
    faces.when(!words.is_empty(), |faces| {
        faces.child(
            parts::placed((0., 0., right, layout.height))
                .child(names(words, taken).absolute().inset_0()),
        )
    })
}

/// Whether a zone or a key that can be seen has a different light.
pub(super) fn is_new(state: &State, old: &View, now: &View) -> bool {
    state.visible.borrow().is_new(old, now)
}

pub(super) fn pictures(shown: &Shown, view: &View, layout: Layout) -> Vec<Picture> {
    art::pictures(shown, view, layout)
}

pub(super) fn words(shown: &Shown, view: &View, layout: Layout) -> Vec<(Frame, Div)> {
    art::words(shown, view, layout)
}
