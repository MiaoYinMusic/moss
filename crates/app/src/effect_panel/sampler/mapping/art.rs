//! The pictures of Mapping, with wave columns kept independently of the lights.

use super::*;
use drawing::{Shape, filled, rounded, rounded_line, straight};
use gpui::{Background, FontWeight, Hsla, linear_color_stop, linear_gradient};
use look::{DIM, GOLD, GREEN, INK, signal};
use moss_project_model::FileHash;
use moss_project_session::{FileState, Peaks, sampler::layer_gain};
use std::rc::Rc;
use std::sync::Arc;

const FADE: u32 = 0xabc698;
pub(in crate::effect_panel::sampler) const WAVE: u32 = 0xb9c9c7;
pub(in crate::effect_panel::sampler) const PALE: u32 = 0xc1f49a;
const DARK: u32 = 0x253923;

#[derive(Default)]
pub(super) struct Visible {
    zones: BTreeMap<ZoneId, ZoneId>,
    keys: BTreeSet<u8>,
    rows: BTreeSet<ZoneId>,
}

#[derive(Default, PartialEq)]
struct Lights {
    zones: BTreeMap<ZoneId, u8>,
    keys: BTreeMap<u8, u8>,
}

impl Visible {
    fn of(shown: &Shown, map: Map, zones: &[PlacedZone], rows: Option<&zone::Rows>) -> Self {
        let mut visible = Self::default();
        if let Some(rows) = rows {
            visible.rows.extend(rows.shown().map(|(_, view)| view.id));
        }
        if !shown.is_on {
            return visible;
        }
        let right = if shown.is_browsing {
            px(PRESETS)
        } else {
            px(900.)
        };
        for (i, zone) in zones.iter().enumerate() {
            let b = zone.area;
            let corner = point(b.right().min(right), b.bottom());
            let covered = zones[i + 1..]
                .iter()
                .any(|front| front.area.contains(&b.origin) && front.area.contains(&corner));
            if b.left() < right && !covered {
                visible.zones.insert(zone.view.id, zone.view.id);
            }
        }
        for turn in &shown.data.turns {
            if let Some(of) = turn.turn_of.filter(|id| visible.zones.contains_key(id)) {
                visible.zones.insert(turn.id, of);
            }
        }
        let keys = map.keys().places(bounds(map.keyboard()));
        visible.keys = keys
            .filter(|(_, _, b)| b.left() < right)
            .map(|(key, ..)| key)
            .collect();
        visible
    }

    fn lights(&self, view: &View) -> Lights {
        let mut lights = Lights::default();
        for voice in view.voices.iter().flatten() {
            let level = (voice.level.clamp(0., 1.) * 32.).round() as u8;
            if level == 0 {
                continue;
            }
            if let Some(&zone) = self.zones.get(&voice.zone) {
                let old = lights.zones.entry(zone).or_default();
                *old = (*old).max(level);
            }
            if self.keys.contains(&voice.key) {
                let old = lights.keys.entry(voice.key).or_default();
                *old = (*old).max(level);
            }
        }
        lights
    }

    pub(super) fn is_new(&self, old: &View, now: &View) -> bool {
        self.lights(old) != self.lights(now)
            || self
                .rows
                .iter()
                .any(|&id| zone::plays(old, id) != zone::plays(now, id))
    }
}

#[derive(Default)]
pub(in crate::effect_panel::sampler) struct Waves(RefCell<BTreeMap<ZoneId, Columns>>);

#[derive(Clone)]
pub(in crate::effect_panel::sampler) struct Columns {
    file: FileHash,
    peaks: Arc<Peaks>,
    ends: (u64, u64),
    reverse: bool,
    pub(in crate::effect_panel::sampler) values: Rc<Vec<f32>>,
}

impl Columns {
    pub(in crate::effect_panel::sampler) fn of(&self, into: &mut Vec<f64>) {
        into.extend(
            (self.file.0.as_chunks::<4>().0.iter())
                .map(|bytes| f64::from(u32::from_le_bytes(*bytes))),
        );
        let wide = |n: u64| [f64::from(n as u32), f64::from((n >> 32) as u32)];
        into.extend(wide(Arc::as_ptr(&self.peaks) as usize as u64));
        into.extend(wide(self.ends.0));
        into.extend(wide(self.ends.1));
        into.extend([f64::from(self.reverse as u8), self.values.len() as f64]);
    }
}

impl Waves {
    pub(in crate::effect_panel::sampler) fn retain(&self, keep: impl Fn(ZoneId) -> bool) {
        self.0.borrow_mut().retain(|id, _| keep(*id));
    }

    pub(in crate::effect_panel::sampler) fn of(
        &self,
        view: &ZoneView,
        wide: f32,
    ) -> Option<Columns> {
        let (peaks, samples) = view.peaks.as_ref().zip(view.samples.as_ref())?;
        if !matches!(view.state, FileState::Ready | FileState::OnDisk) {
            return None;
        }
        let Zone {
            file,
            start,
            end,
            reverse,
            ..
        } = view.zone;
        let ends = (start, end);
        let end = (end as usize).min(peaks.frames());
        let start = (start as usize).min(end);
        let length = end - start;
        // A short sample has fewer blocks than columns, and one of them over many is a step.
        let count = (wide.round() as usize).min(length / peaks.block(0)).max(2);
        let mut all = self.0.borrow_mut();
        if let Some(known) = all.get(&view.id)
            && known.file == file
            && known.ends == ends
            && known.reverse == reverse
            && known.values.len() == count
            && Arc::ptr_eq(&known.peaks, peaks)
        {
            return Some(known.clone());
        }
        let level = peaks.level_for(length / count / 4);
        // A block that lies over an end has a part of the next or the last hit of the file in it,
        // so there the samples themselves say how loud it is.
        let block = peaks.block(level);
        let first = start.next_multiple_of(block);
        let last = if end < peaks.frames() {
            end / block * block
        } else {
            end
        };
        let one_by_one = |a: usize, b: usize| {
            let samples = samples.get(2 * a..2 * b).unwrap_or_default();
            samples.iter().fold(0_f32, |most, it| most.max(it.abs()))
        };
        let mut values: Vec<_> = (0..count)
            .map(|i| {
                let a = start + length * i / count;
                let b = start + length * (i + 1) / count;
                let (from, to) = (a.max(first), b.min(last));
                if from >= to {
                    return one_by_one(a, b);
                }
                let (lo, hi) = peaks.range(level, from..to);
                let edges = one_by_one(a, from).max(one_by_one(to, b));
                (-lo).max(hi).max(edges)
            })
            .collect();
        let loudest = values.iter().copied().fold(0., f32::max);
        if loudest > 0. {
            for value in &mut values {
                *value = (*value / loudest).sqrt();
            }
        }
        if reverse {
            values.reverse();
        }
        let columns = Columns {
            file,
            peaks: peaks.clone(),
            ends,
            reverse,
            values: Rc::new(values),
        };
        all.insert(view.id, columns.clone());
        Some(columns)
    }
}

struct Face {
    area: Rect,
    chosen: bool,
    choke: bool,
    wave_area: Rect,
    wave: Option<Columns>,
    broken: bool,
    progress: Option<f32>,
    fades: Vec<[Pos; 2]>,
}

impl Face {
    fn new(zone: PlacedZone, map: Map, choke: u8, fades: &Fades, waves: &Waves) -> Self {
        let b = zone.area;
        let name = zone.name_room();
        let progress = match zone.view.state {
            FileState::Loading(part) | FileState::Downloading(part) => Some(part.clamp(0., 1.)),
            FileState::OnDisk if zone.view.peaks.is_none() => Some(0.),
            _ => None,
        };
        let beside = if name { 9. } else { 1. };
        let top = if name {
            if map.small { 20. } else { 28. }
        } else {
            0.
        };
        let width = f32::from(b.size.width);
        let height = f32::from(b.size.height);
        let high = if name {
            height - top - if map.small { 6. } else { 10. }
        } else {
            height.min(30.)
        };
        let y = if name { top } else { (height - high) * 0.5 };
        let wave_area = bounds((
            f32::from(b.left()) + beside,
            f32::from(b.top()) + y,
            (width - 2. * beside).max(0.),
            high.max(0.),
        ));
        let wave = (high >= 1. && width >= 2. * beside + 1.)
            .then(|| waves.of(zone.view, wave_area.size.width.into()))
            .flatten();
        Self {
            area: b,
            chosen: zone.chosen,
            choke: choke != 0 && choke == zone.view.zone.choke,
            wave_area,
            wave,
            broken: files::problem(zone.view.state).is_some(),
            progress,
            fades: fades.lines(map, zone),
        }
    }

    fn of(&self, into: &mut Vec<f64>) {
        into.extend(rect_of(self.area));
        into.extend([self.chosen as u8, self.choke as u8].map(f64::from));
        into.push(f64::from(self.progress.unwrap_or(-1.)));
        into.push(self.fades.len() as f64);
        into.extend(
            self.fades
                .iter()
                .flatten()
                .flat_map(|p| [p.x, p.y])
                .map(f64::from),
        );
        into.extend([self.wave.is_some(), self.broken].map(|yes| f64::from(u8::from(yes))));
        if self.wave.is_some() || self.broken {
            into.extend(rect_of(self.wave_area));
        }
        if let Some(wave) = &self.wave {
            wave.of(into);
        }
    }

    fn draw(&self, origin: Pos, level: u8, on: bool) -> Vec<Shape> {
        let lit = level > 0;
        let b = Rect::new(self.area.origin + origin, self.area.size);
        let radius = 5_f32.min(f32::from(b.size.height.min(b.size.width)) * 0.5);
        let colors = if lit {
            [
                blend(0x55764a, PALE, level),
                blend(0x374c31, 0x99c879, level),
            ]
        } else if self.chosen && on {
            [0x364d32, 0x293f27]
        } else {
            [0x3a4142, 0x292e2f]
        };
        let [top, bottom] = colors.map(rgb);
        let fill: Background = linear_gradient(
            180.,
            linear_color_stop(top, 0.),
            linear_color_stop(bottom, 1.),
        );
        let mut shapes: Vec<_> = rounded(b, px(radius), fill).into_iter().collect();
        let (edge, line) = if self.chosen {
            (signal(on, PALE), 2.)
        } else if self.choke {
            (signal(on, CHOKE), 2.)
        } else {
            (rgb(0x494f50).into(), 1.)
        };
        if radius >= line {
            shapes.extend(rounded_line(b, radius, line, edge));
        }
        if let Some(wave) = &self.wave {
            let b = Rect::new(self.wave_area.origin + origin, self.wave_area.size);
            let ink = signal(
                on,
                if lit {
                    DARK
                } else if self.chosen {
                    PALE
                } else {
                    WAVE
                },
            );
            shapes.extend(outline(b, &wave.values, ink));
        }
        if self.broken {
            let area = Rect::new(self.wave_area.origin + origin, self.wave_area.size);
            shapes.extend(broken(area, signal(on, GOLD)));
        }
        if let Some(progress) = self.progress
            && b.size.width >= px(4.)
            && b.size.height >= px(4.)
        {
            let left = b.left() + px(2.);
            let y = b.bottom() - px(2.);
            let width = b.size.width - px(4.);
            let line = |width, ink| straight(&[point(left, y), point(left + width, y)], 2., ink);
            shapes.extend(line(width, rgb(0x181c1b).into()));
            if progress > 0. {
                shapes.extend(line(width * progress, signal(on, GREEN)));
            }
        }
        shapes.extend(
            self.fades.iter().filter_map(|line| {
                straight(&line.map(|point| origin + point), 1., signal(on, FADE))
            }),
        );
        shapes
    }
}

fn broken(b: Rect, ink: Hsla) -> Vec<Shape> {
    let side = b.size.width.min(b.size.height).min(px(16.));
    if side < px(6.) {
        let half = b.size.width.min(px(6.)) * 0.5;
        let ends = [-half, half].map(|x| b.center() + point(x, px(0.)));
        return straight(&ends, 1., ink).into_iter().collect();
    }
    let at = |(x, y)| b.center() + point(side * x, side * y);
    [
        [(-0.4, -0.12), (-0.4, 0.12)],
        [(-0.2, -0.35), (-0.2, 0.35)],
        [(0., -0.45), (0., 0.12)],
        [(0.13, 0.12), (0.43, 0.42)],
        [(0.13, 0.42), (0.43, 0.12)],
    ]
    .into_iter()
    .filter_map(|line| straight(&line.map(at), 1., ink))
    .collect()
}

fn rect_of(b: Rect) -> [f64; 4] {
    [b.left(), b.top(), b.size.width, b.size.height].map(|p| f64::from(f32::from(p)))
}

fn blend(low: u32, high: u32, level: u8) -> u32 {
    let level = u32::from(level);
    [0, 8, 16]
        .into_iter()
        .map(|shift| {
            let a = (low >> shift) & 255;
            let b = (high >> shift) & 255;
            ((a * (32 - level) + b * level) / 32) << shift
        })
        .sum()
}

pub(in crate::effect_panel::sampler) fn outline(
    b: Rect,
    values: &[f32],
    ink: Hsla,
) -> Option<Shape> {
    let step = b.size.width / (values.len() - 1) as f32;
    let at = |i: usize, sign: f32| {
        let height = (b.size.height * (0.5 * values[i])).max(px(0.5));
        point(b.left() + step * i as f32, b.center().y + height * sign)
    };
    let up = (0..values.len()).map(|i| at(i, -1.));
    let down = (0..values.len()).rev().map(|i| at(i, 1.));
    filled(&up.chain(down).collect::<Vec<_>>(), ink)
}

struct Fades {
    width: f64,
    borders: [[u128; 2]; 128],
}

impl Fades {
    fn of(shown: &Shown, now: Option<&InHand>) -> Self {
        let width = shown.heard.get(&LAYER_FADE).copied().unwrap_or_default();
        let mut borders = [[0; 2]; 128];
        if width > 0. {
            for view in &shown.data.zones {
                let view = now
                    .filter(|now| now.view.id == view.id)
                    .map_or(view, |now| &now.view);
                if view.state != FileState::Ready {
                    continue;
                }
                let zone = view.zone;
                let (low, high) = zone.velocities;
                for key in zone.keys.0..=zone.keys.1 {
                    let [begins, ends] = &mut borders[usize::from(key)];
                    *begins |= 1 << low;
                    *ends |= 1 << high;
                }
            }
        }
        Self { width, borders }
    }

    fn lines(&self, map: Map, zone: PlacedZone) -> Vec<[Pos; 2]> {
        if self.width <= 0. || zone.view.state != FileState::Ready {
            return Vec::new();
        }
        let b = zone.area;
        let (keys, velocities) = (zone.view.zone.keys, zone.view.zone.velocities);
        let (low, high) = velocities;
        let meets = |key: u8| {
            let [starts, ends] = self.borders[usize::from(key)];
            [
                ends & (1 << (low - 1)) != 0,
                high < 127 && starts & (1 << (high + 1)) != 0,
            ]
        };
        let mut lines = Vec::new();
        let range = keys.0.max(map.lowest)..(keys.1 + 1).min(map.end());
        let y = |v| px(map.y(f32::from(v) + 0.5));
        let mut start = range.start;
        while start < range.end {
            let sides = meets(start);
            let end = (start + 1..range.end)
                .find(|&key| meets(key) != sides)
                .unwrap_or(range.end);
            let left = px(map.x(start)).max(b.left());
            let right = px(map.x(end)).min(b.right());
            let width = ((right - left) * 0.5).min(px(7.));
            if width >= px(1.) {
                for (edge, met) in sides.into_iter().enumerate() {
                    if met
                        && let Some((silent, full)) =
                            fade_ends(velocities, sides, edge == 1, self.width)
                    {
                        lines.push([point(left, y(silent)), point(left + width, y(full))]);
                        lines.push([point(right, y(silent)), point(right - width, y(full))]);
                    }
                }
            }
            start = end;
        }
        lines
    }
}

/// A very thin layer may never reach full gain. The line then ends at its loudest velocity.
fn fade_ends(velocities: (u8, u8), meets: [bool; 2], upper: bool, width: f64) -> Option<(u8, u8)> {
    let velocity = |i| if upper { 128 - i } else { i };
    let gain = |i| layer_gain(velocity(i), velocities, meets, width);
    let heard = (1..=127).find(|&i| gain(i) > 0.)?;
    let mut full = heard;
    let mut peak = gain(heard);
    for i in heard + 1..=127 {
        let next = gain(i);
        if peak == 1. || next < peak {
            break;
        }
        if next > peak {
            full = i;
            peak = next;
        }
    }
    Some((velocity(heard.saturating_sub(1).max(1)), velocity(full)))
}

fn group(shown: &Shown, now: Option<&InHand>) -> u8 {
    let over = shown.own::<Sounding>().mapping.over.get();
    let over = over.and_then(|id| shown.data.zones.iter().find(|view| view.id == id));
    over.filter(|view| view.zone.choke != 0)
        .or_else(|| now.map(|now| &now.view))
        .map_or(0, |view| view.zone.choke)
}

pub(super) fn pictures(shown: &Shown, view: &View, layout: Layout) -> Vec<Picture> {
    let own = &shown.own::<Sounding>().mapping;
    let now = InHand::of(shown);
    let now = now.as_ref();
    let map = Map::of(shown, layout, now);
    let all = places(map, shown.data, now);
    let rows = now.map(|hand| zone::Rows::of(shown, layout, hand));
    let visible = Visible::of(shown, map, &all, rows.as_ref());
    let lights = visible.lights(view);
    own.visible.replace(visible);
    // A file that is no longer mapped need not stay in the window's wave cache.
    own.waves
        .retain(|id| shown.data.zones.iter().any(|view| view.id == id));
    let fades = Fades::of(shown, now);
    let group = group(shown, now);
    let faces: Rc<Vec<_>> = Rc::new(
        all.iter()
            .copied()
            .map(|zone| Face::new(zone, map, group, &fades, &own.waves))
            .collect(),
    );
    let lines = now.is_some();
    let on = shown.is_on;
    // A face inside the chosen one is in front of it, also in the resting picture.
    let front = all.iter().position(|zone| zone.chosen).unwrap_or(all.len());
    let quiet = map_picture(map, &faces, lines, on, |i, _| (i < front).then_some(0));
    let chosen = map_picture(map, &faces, false, on, |i, _| (i >= front).then_some(0));
    // A lit rectangle sits over the resting picture. Put back any faces that lie in front of it.
    let mut in_front = BTreeSet::new();
    for (i, zone) in all.iter().enumerate() {
        if lights.zones.contains_key(&zone.view.id) {
            in_front.insert(i);
        }
        if in_front.iter().any(|&j| all[j].area.intersects(&zone.area)) {
            in_front.insert(i);
        }
    }
    let light = map_picture(map, &faces, false, on, |i, _| {
        in_front.contains(&i).then(|| {
            lights
                .zones
                .get(&all[i].view.id)
                .copied()
                .unwrap_or_default()
        })
    });
    let [wave, rows] = zone::pictures(shown, view, layout, rows.as_ref(), now);
    vec![
        quiet,
        chosen,
        light,
        keyboard(map, now, lights.keys, on),
        wave,
        rows,
    ]
}

fn map_picture(
    map: Map,
    faces: &Rc<Vec<Face>>,
    lines: bool,
    on: bool,
    level: impl Fn(usize, &Face) -> Option<u8>,
) -> Picture {
    let zones: Vec<_> = faces
        .iter()
        .enumerate()
        .filter_map(|(i, face)| Some((i, level(i, face)?)))
        .collect();
    let mut of = vec![
        f64::from(lines as u8),
        f64::from(map.lowest),
        f64::from(on as u8),
    ];
    for &(i, level) in &zones {
        of.push(f64::from(level));
        faces[i].of(&mut of);
    }
    let faces = faces.clone();
    Picture {
        at: map.field(),
        of,
        draw: Box::new(move |b| {
            let origin = b.origin - point(px(LEFT), px(map.top()));
            let mut shapes = if lines { grid(map, origin) } else { Vec::new() };
            shapes.extend(
                zones
                    .iter()
                    .flat_map(|&(i, level)| faces[i].draw(origin, level, on)),
            );
            shapes
        }),
    }
}

const TICKS: [u8; 5] = [1, 32, 64, 96, 127];

fn grid(map: Map, origin: Pos) -> Vec<Shape> {
    let row = |v| [LEFT, map.x(map.end())].map(|x| origin + point(px(x), px(map.y(f32::from(v)))));
    let column = |key| [map.top(), map.foot()].map(|y| origin + point(px(map.x(key)), px(y)));
    let across = TICKS
        .into_iter()
        .filter_map(|v| straight(&row(v), 1., rgb(0x2e3334)));
    let upright = (map.lowest..=map.end()).filter_map(|key| {
        let ink = if key % 12 == 0 { 0x373c3d } else { 0x25292a };
        straight(&column(key), 1., rgb(ink))
    });
    across.chain(upright).collect()
}

fn keyboard(map: Map, now: Option<&InHand>, lights: BTreeMap<u8, u8>, on: bool) -> Picture {
    let keys = map.keys();
    let zone = now.map(|now| now.view.zone);
    let root = zone
        .map(|zone| zone.root)
        .filter(|&key| (map.lowest..map.end()).contains(&key));
    let range = zone.map(|zone| {
        (
            zone.keys.0.max(map.lowest),
            (zone.keys.1 + 1).min(map.end()),
        )
    });
    let range = range.filter(|(a, b)| a < b);
    let mut of = vec![
        f64::from(keys.from),
        f64::from(root.unwrap_or(128)),
        f64::from(on as u8),
    ];
    of.extend(range.map_or([128; 2], |(lo, hi)| [lo, hi]).map(f64::from));
    of.extend(
        lights
            .iter()
            .flat_map(|(&key, &level)| [f64::from(key), f64::from(level)]),
    );
    let lit: Vec<_> = lights
        .into_iter()
        .map(|(key, level)| (key, blend(0x59794b, PALE, level)))
        .collect();
    let dots: Vec<_> = root.into_iter().collect();
    Picture {
        at: map.keyboard(),
        of,
        draw: Box::new(move |b| {
            let mut shapes = keys.wide(b, &lit, &dots, on);
            if let Some((lo, hi)) = range {
                let bar =
                    [lo, hi].map(|key| point(b.left() + px(map.x(key) - LEFT), b.top() - px(3.)));
                shapes.extend(drawing::edged(&bar, 2., rgb(0x151917), signal(on, GREEN)));
            }
            shapes
        }),
    }
}

pub(super) fn words(shown: &Shown, view: &View, layout: Layout) -> Vec<(Frame, Div)> {
    let now = InHand::of(shown);
    let now = now.as_ref();
    let map = Map::of(shown, layout, now);
    let mut all = map.keys().names(map.keyboard());
    let Some(now) = now else { return all };
    all.extend(TICKS.map(|v| {
        let text = div()
            .text_size(px(11.))
            .line_height(px(14.))
            .text_color(rgb(DIM))
            .text_right()
            .child(v.to_string());
        ((12., map.y(f32::from(v)) - 7., 24., 14.), text)
    }));
    let zones = places(map, shown.data, Some(now));
    let group = group(shown, Some(now));
    let on = shown.is_on;
    let lamps = shown
        .own::<Sounding>()
        .mapping
        .visible
        .borrow()
        .lights(view);
    for (i, zone) in zones.iter().copied().enumerate() {
        let lit_group = group != 0 && group == zone.view.zone.choke;
        let lit = lamps.zones.contains_key(&zone.view.id);
        all.extend(zone_words(map, zone, &zones[i + 1..], lit_group, lit, on));
    }
    all.extend(zone::words(shown, view, layout, now));
    let over = shown.own::<Sounding>().mapping.over.get();
    let (zone, is_open) = zones
        .iter()
        .find(|zone| shown.before.is_none() && Some(zone.view.id) == over)
        .map_or((&now.view, true), |zone| (zone.view, zone.chosen));
    let is_small = zones
        .iter()
        .position(|z| z.view.id == zone.id)
        .is_none_or(|i| name_place(map, zones[i], &zones[i + 1..]).is_none());
    let moved = shown.before.is_some_and(|before| {
        let pair = |ids: [u16; 2]| ids.iter().all(|id| before.get(id) != shown.values.get(id));
        pair([KEYS_LOW, KEYS_HIGH]) || pair([VELOCITY_LOW, VELOCITY_HIGH])
    });
    // The presets leave room for the name alone.
    let reason = files::problem(zone.state).filter(|_| !shown.is_browsing);
    if is_small || is_open && moved || reason.is_some() {
        let right = if shown.is_browsing {
            PRESETS
        } else {
            FADE_LEFT - 12.
        };
        let face = div()
            .size_full()
            .flex()
            .items_center()
            .justify_end()
            .text_size(px(11.));
        let word = div()
            .min_w_0()
            .truncate()
            .text_right()
            .text_color(rgb(INK))
            .child(summary(zone));
        let reason = reason.map(|reason| {
            div()
                .flex_none()
                .ml(px(4.))
                .whitespace_nowrap()
                .text_color(rgb(DIM))
                .debug_selector(|| "mapping-file-reason".into())
                .child(format!("· {reason}"))
        });
        let face = face.child(word).children(reason);
        all.push(((LINE_LEFT, map.line_top(), right - LINE_LEFT, 24.), face));
    }
    all
}

fn zone_words(
    map: Map,
    zone: PlacedZone,
    later: &[PlacedZone],
    bright: bool,
    lit: bool,
    on: bool,
) -> Vec<(Frame, Div)> {
    let b = zone.area;
    let mut words = Vec::new();
    let visible = |place: Frame| {
        later
            .iter()
            .all(|later| !later.area.intersects(&bounds(place)))
    };
    if let Some(area) = name_place(map, zone, later) {
        let ink = if files::problem(zone.view.state).is_some() {
            DIM
        } else if lit {
            DARK
        } else {
            INK
        };
        let word = div()
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(ink))
            .size_full()
            .line_height(px(14.))
            .truncate()
            .child(zone.view.name.clone());
        words.push((area, word));
    }
    let choke = zone.view.zone.choke;
    let wide = (choke.to_string().len() * 6) as f32;
    let room = f32::from(b.size.width);
    if choke != 0 && room >= wide && b.size.height >= px(22.) {
        // Above the grip, and in the middle where it has little room.
        let aside = if zone.name_room() {
            7.
        } else {
            (room - wide) * 0.5
        };
        let area = (
            f32::from(b.right()) - wide - aside,
            f32::from(b.bottom()) - 17.,
            wide,
            11.,
        );
        if visible(area) {
            let ink = if bright {
                signal(on, CHOKE)
            } else {
                rgb(if lit { DARK } else { DIM }).into()
            };
            let word = div()
                .text_size(px(9.))
                .line_height(px(11.))
                .text_color(ink)
                .text_center()
                .child(choke.to_string());
            let id = zone.view.id.raw();
            words.push((
                area,
                word.debug_selector(move || format!("mapping-choke-{id}")),
            ));
        }
    }
    words
}

fn name_place(map: Map, zone: PlacedZone, later: &[PlacedZone]) -> Option<Frame> {
    let b = zone.area;
    if !zone.name_room() {
        return None;
    }
    let y = f32::from(b.top()) + if map.small { 5. } else { 8. };
    let area = (
        f32::from(b.left()) + 14.,
        y,
        f32::from(b.size.width) - 23.,
        14.,
    );
    later
        .iter()
        .all(|zone| !zone.area.intersects(&bounds(area)))
        .then_some(area)
}

fn summary(view: &ZoneView) -> String {
    let (lo, hi) = view.zone.keys;
    let keys = if lo == hi {
        key_name(lo)
    } else {
        format!("{}–{}", key_name(lo), key_name(hi))
    };
    let (lo, hi) = view.zone.velocities;
    let choke = view.zone.choke;
    let name = &view.name;
    if choke == 0 {
        format!("{name} · {keys} · {lo}–{hi}")
    } else {
        let group = t!("Choke {choke}", choke);
        format!("{name} · {keys} · {lo}–{hi} · {group}")
    }
}

pub(super) fn spoken(view: &ZoneView) -> String {
    let (low, high) = view.zone.keys;
    let (soft, hard) = view.zone.velocities;
    let name = t!(
        "{name}, keys {low} to {high}, velocity {soft} to {hard}",
        name = view.name,
        low = key_name(low),
        high = key_name(high),
        soft,
        hard
    );
    match files::problem(view.state) {
        Some(reason) => format!("{name} · {reason}"),
        None => name,
    }
}
