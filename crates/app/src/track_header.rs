//! Header controls use the same geometry for hit testing and painting.

use crate::icons::Icon;
use crate::mixer::Levels;
use crate::theme;
use crate::timeline::{Gesture, Timeline, passed_threshold};
use crate::timeline_paint::{Painter, colors};
use gpui::{Bounds, Context, Corners, MouseDownEvent, Pixels, Point, Window, point, px, size};
use moss_model::{Track, TrackId, TrackKind};

type Pt = Point<Pixels>;
type Rect = Bounds<Pixels>;

#[derive(Clone, Copy, Debug)]
enum Control {
    Order(usize),
    Volume(f64),
    Pan { initial: f64, value: f64 },
}

#[derive(Clone, Copy, Debug)]
pub struct HeaderDrag {
    track: TrackId,
    pressed: Pt,
    control: Control,
    moved: bool,
}

struct Header {
    row: Rect,
    /// Shows what kind of track it is, in its colour.
    tile: Rect,
    name: Rect,
    /// Mute, solo and record.
    buttons: [Rect; 3],
    volume: Rect,
    pan: Rect,
    compact: bool,
}

/// Mute and solo share one shape, and this is half of it.
const BUTTON: (f32, f32) = (25., 19.);
const VOLUME: (f32, f32) = (62., 14.);

fn rect(at: Pt, x: f32, y: f32, width: f32, height: f32) -> Rect {
    Bounds::new(at + point(px(x), px(y)), size(px(width), px(height)))
}

impl Header {
    fn new(t: &Timeline, index: usize) -> Self {
        let headers = t.areas.headers;
        let at = headers.origin + point(px(0.), px(t.viewport.y_of_track(index)));
        let width = headers.size.width.into();
        let height = t.viewport.track_height();
        let middle = height / 2.;
        let compact = height < 48.;
        let (w, h) = BUTTON;
        let (tile, left, buttons, y) = match compact {
            true => (18., 52., width - 8. - 3. * w - 6., middle - h / 2.),
            false => (30., 66., 66., middle + 2.),
        };
        let name = match compact {
            true => rect(at, left, middle - 9., buttons - left - 6., 18.),
            false => rect(at, left, y - 23., width - left - 10., 18.),
        };
        Self {
            row: rect(at, 0., 0., width, height),
            tile: rect(at, 28., middle - tile / 2., tile, tile),
            name,
            buttons: [0., w, 2. * w + 6.].map(|dx| rect(at, buttons + dx, y, w, h)),
            volume: rect(at, 153., y + (h - VOLUME.1) / 2., VOLUME.0, VOLUME.1),
            pan: rect(at, 221., middle + 1., 21., 21.),
            compact,
        }
    }
}

impl Timeline {
    pub fn set_levels(&mut self, levels: &[Levels], cx: &mut Context<Self>) {
        let mut changed = false;
        for (track, values, _) in levels {
            if let Some(track) = track {
                let id = TrackId::from_raw(*track);
                let old = self.levels.get(&id).copied().unwrap_or_default();
                // Falls slowly: a device may deliver less often than this is drawn.
                let value = [0, 1].map(|side| {
                    let level = values[side].clamp(0., 1.).max(old[side] * 0.83);
                    if level < 0.001 { 0. } else { level }
                });
                changed |= self.levels.insert(id, value) != Some(value);
            }
        }
        if changed {
            cx.notify();
        }
    }

    pub fn reveal(&mut self, id: TrackId, cx: &Context<Self>) {
        if let Some(i) = self.row_of(id, cx) {
            let extent = self.extent(cx);
            let top = self.viewport.y_of_track(i);
            let dy = top.clamp(0., (extent.height - self.viewport.track_height()).max(0.)) - top;
            self.viewport.pan(0., dy, extent);
        }
    }

    pub fn step_track(&mut self, step: isize, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let Some(id) = w.selection().track else {
            return;
        };
        if let Some(i) = self.row_of(id, cx).and_then(|i| i.checked_add_signed(step))
            && let Some(t) = w.project().tracks_in_order().get(i)
        {
            let id = t.id;
            self.selected_signature = None;
            self.document.update(cx, |w, cx| w.select_track(id, cx));
            self.reveal(id, cx);
        }
    }

    pub fn add_track(&mut self, kind: TrackKind, cx: &mut Context<Self>) {
        self.dialog = None;
        let after = self.document.read(cx).selection().track;
        let id = self
            .document
            .update(cx, |w, cx| w.edit(cx, |e| e.add_track(kind, "", after)));
        if let Some(id) = id {
            self.select(Some(id), vec![], cx);
            self.reveal(id, cx);
        }
        cx.notify();
    }

    pub fn duplicate_track(&mut self, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let Some(id) = w.selection().track else {
            return;
        };
        // Until a catalog is attached, only copy devices we own.
        let local: Vec<_> = w
            .project()
            .slots(id)
            .iter()
            .filter(|slot| slot.owner.is_none_or(|owner| owner == w.me()))
            .map(|slot| slot.device.clone())
            .collect();
        let new = self.document.update(cx, |w, cx| {
            w.edit(cx, |e| {
                e.duplicate_track(id, |device| local.contains(device))
            })
        });
        if let Some(id) = new {
            self.select(Some(id), vec![], cx);
            self.reveal(id, cx);
        }
    }

    /// Makes the sound that people without its instrument hear, once more.
    pub fn render_track(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            if let Some(id) = w.selection().track
                && let Err(error) = w.session_mut().render_track(id)
            {
                w.complain(error.to_string(), cx);
            }
        });
    }

    pub fn mute_track(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.document.read(cx).selection().track {
            self.mute(id, cx);
        }
    }

    fn mute(&self, id: TrackId, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            if let Some(t) = w.project().track(id) {
                let muted = !t.muted;
                w.edit(cx, |e| e.mute_tracks(&[id], muted));
            }
        });
    }

    pub fn solo_track(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            if let Some(id) = w.selection().track {
                w.toggle_solo(id, false, cx);
            }
        });
    }

    pub fn arm_track(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            if let Some(id) = w.selection().track {
                w.toggle_arm(id, cx);
            }
        });
    }

    pub fn press_tools(&mut self, p: Pt, cx: &mut Context<Self>) {
        let [new, duplicate] = tool_buttons(self);
        if new.contains(&p) {
            self.new_tracks(cx);
        } else if duplicate.contains(&p) {
            self.duplicate_track(cx);
        }
    }

    pub fn press_header(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let p = event.position;
        let Some(id) = self.track_under(p, cx) else {
            return;
        };
        let Some(row) = self.row_of(id, cx) else {
            return;
        };
        let layout = Header::new(self, row);
        let alt = event.modifiers.alt;
        if let Some(i) = layout.buttons.iter().position(|b| b.contains(&p)) {
            match i {
                0 => self.mute(id, cx),
                1 => self.document.update(cx, |w, cx| w.toggle_solo(id, alt, cx)),
                _ => self.document.update(cx, |w, cx| w.toggle_arm(id, cx)),
            }
            return;
        }
        let control = if !layout.compact && layout.volume.contains(&p) {
            Control::Volume(if alt { 0. } else { volume(p, layout.volume) })
        } else if !layout.compact && layout.pan.contains(&p) {
            let initial = self
                .document
                .read(cx)
                .project()
                .track(id)
                .map_or(0., |t| t.pan);
            Control::Pan {
                initial,
                value: if alt { 0. } else { initial },
            }
        } else {
            self.selected_signature = None;
            self.document.update(cx, |w, cx| w.select_track(id, cx));
            if event.click_count == 2 && layout.name.contains(&p) {
                return self.rename_track(id, window, cx);
            }
            Control::Order(row)
        };
        self.gesture = Some(Gesture::Header(HeaderDrag {
            track: id,
            pressed: p,
            control,
            moved: false,
        }));
    }

    pub fn move_header(&self, mut d: HeaderDrag, p: Pt, cx: &Context<Self>) -> HeaderDrag {
        d.moved |= passed_threshold(d.pressed, p);
        if !d.moved {
            return d;
        }
        match &mut d.control {
            Control::Order(i) => {
                let y =
                    f32::from(p.y - self.areas.headers.top()) + self.viewport.track_height() * 0.5;
                *i = self
                    .viewport
                    .track_at(y)
                    .unwrap_or_default()
                    .min(self.document.read(cx).project().track_count());
            }
            Control::Volume(v) => *v = volume(p, Header::new(self, 0).volume),
            Control::Pan { initial, value } => {
                let delta = p - d.pressed;
                *value = (*initial + f32::from(delta.x - delta.y) as f64 / 64.).clamp(-1., 1.);
            }
        }
        d
    }

    pub fn release_header(&mut self, d: HeaderDrag, cx: &mut Context<Self>) {
        let id = d.track;
        self.document.update(cx, |w, cx| match d.control {
            Control::Order(i) if d.moved => {
                let tracks = w.project().tracks_in_order();
                let Some(old) = tracks.iter().position(|t| t.id == id) else {
                    return;
                };
                if i == old || i == old + 1 {
                    return;
                }
                let below = tracks.get(i).map(|t| t.id);
                w.edit(cx, |e| e.move_tracks(&[id], below));
            }
            Control::Order(_) => {}
            Control::Volume(v) => {
                w.edit(cx, |e| e.set_volume(id, v));
            }
            Control::Pan { value, .. } => {
                w.edit(cx, |e| e.set_pan(id, value));
            }
        });
    }
}

/// How far the middle of the handle stays away from the ends of its groove.
const END: f32 = VOLUME.1 / 2.;

// Match the channel strip's expanded travel near unity.
fn volume(p: Pt, area: Rect) -> f64 {
    let usable = area.size.width - px(2. * END);
    let x = f64::from((p.x - area.left() - px(END)) / usable).clamp(0., 1.);
    if x <= 0.3 {
        (40. * (x / 0.3).log10() - 20.).max(-96.)
    } else {
        (x - 0.3) * 26. / 0.7 - 20.
    }
}

fn fraction(db: f64) -> f32 {
    if db <= -20. {
        0.3 * 10f32.powf((db as f32 + 20.) / 40.)
    } else {
        0.3 + 0.7 * (db as f32 + 20.) / 26.
    }
}

/// Above the headers: one for new tracks, and one that duplicates a track.
fn tool_buttons(t: &Timeline) -> [Rect; 2] {
    let origin = point(t.areas.headers.left(), t.areas.cycle.top());
    let height = f32::from(t.areas.seek.bottom() - origin.y);
    [8., 40.].map(|x| rect(origin, x, (height - 22.) / 2., 28., 22.))
}

pub fn tools(t: &Timeline, p: &mut Painter) {
    for (b, icon) in tool_buttons(t)
        .into_iter()
        .zip([Icon::Plus, Icon::Duplicate])
    {
        p.rounded(b, 5., theme::control());
        p.icon(icon, b.center(), 15., b, theme::text());
    }
}

pub fn paint_header(
    t: &Timeline,
    index: usize,
    track: &Track,
    p: &mut Painter,
    cx: &Context<Timeline>,
) {
    let layout = Header::new(t, index);
    let row = layout.row;
    let headers = t.areas.headers;
    if !row.intersects(&headers) {
        return;
    }
    let w = t.document.read(cx);
    let state = w.track_state(track.id);
    let selected = w.selection().track == Some(track.id);
    let color = colors(index, track.colour, false).wave;
    let visible = row.intersect(&headers);
    if selected {
        p.rect(row, theme::control());
    }
    let middle = row.center().y;
    let number = (index + 1).to_string();
    // About 6 px for each digit, in the middle of what is left of the tile.
    let left = px(14. - 3.2 * number.len() as f32);
    let at = point(row.left() + left, middle - px(7.));
    p.label(number, at, visible, theme::text_dim());
    let tile = layout.tile;
    let width = f32::from(tile.size.width);
    let icon = match track.kind {
        TrackKind::Instrument => Icon::Keys,
        TrackKind::Audio => Icon::Wave,
    };
    let quiet = track.muted || state.silenced;
    let back = if quiet { theme::control_hover() } else { color };
    p.rounded(tile, width * 0.25, back);
    p.icon(icon, tile.center(), width * 0.66, visible, theme::on(back));
    let locked = w
        .project()
        .instrument(track.id)
        .is_some_and(|s| s.owner.is_some_and(|id| id != w.me()));
    let name = layout.name;
    p.label(
        track.name.clone(),
        name.origin + point(px(0.), px(2.)),
        name.intersect(&headers),
        theme::text(),
    );
    let off = match selected {
        true => theme::panel(),
        false => theme::control(),
    };
    for (i, (label, on, lit)) in [
        ("M", track.muted, theme::mute()),
        ("S", state.soloed, theme::cycle()),
        ("R", state.armed, theme::alarm()),
    ]
    .into_iter()
    .enumerate()
    {
        let b = layout.buttons[i];
        if i == 2 && locked {
            // Nobody else can play it.
            p.icon(Icon::Lock, b.center(), 13., visible, theme::text_dim());
            continue;
        }
        let bg = if on { lit } else { off };
        let round = b.size.height / 2.;
        let mut corners = Corners::all(round);
        if i == 0 {
            (corners.top_right, corners.bottom_right) = (px(0.), px(0.));
        } else if i == 1 {
            (corners.top_left, corners.bottom_left) = (px(0.), px(0.));
        }
        p.shape(b, corners, bg);
        let fg = if on {
            theme::on(lit)
        } else if i == 0 && state.silenced {
            theme::mute()
        } else if i == 2 {
            theme::alarm()
        } else {
            theme::text()
        };
        let half = if i == 0 { 4.8 } else { 3.8 };
        let at = point(b.center().x - px(half), b.center().y - px(7.));
        p.label(label, at, visible, fg);
    }
    if !track.muted && !state.soloed {
        let line = layout.buttons[1];
        let line = rect(line.origin, 0., 4., 1., f32::from(line.size.height) - 8.);
        p.rect(line, theme::divider());
    }
    if !layout.compact {
        let mut db = track.volume_db;
        let mut pan = track.pan;
        if let Some(Gesture::Header(d)) = t.gesture
            && d.track == track.id
        {
            match d.control {
                Control::Volume(v) => db = v,
                Control::Pan { value, .. } => pan = value,
                _ => {}
            }
        }
        let groove = layout.volume;
        let levels = t.levels.get(&track.id).copied().unwrap_or_default();
        let knob = groove.left() + px(END) + (groove.size.width - px(2. * END)) * fraction(db);
        p.level_groove(groove, levels, knob);
        let round = |center: Pt, size: f32| rect(center, -size / 2., -size / 2., size, size);
        let center = layout.pan.center();
        p.rounded(round(center, 21.), 10.5, theme::lcd());
        p.rounded(round(center, 15.), 7.5, theme::lit());
        let angle = pan as f32 * 2.35;
        let dot = point(
            center.x + px(5. * angle.sin()),
            center.y - px(5. * angle.cos()),
        );
        p.rounded(round(dot, 3.), 1.5, theme::text());
    }
    if row.bottom() < headers.bottom() {
        p.horizontal_line(row.bottom(), row.left(), row.right(), theme::border());
    }
}

pub fn insertion(t: &Timeline, p: &mut Painter) {
    if let Some(Gesture::Header(HeaderDrag {
        control: Control::Order(i),
        moved: true,
        ..
    })) = t.gesture
    {
        let y = t.areas.headers.top() + px(t.viewport.y_of_track(i));
        let at = point(t.areas.headers.left(), y);
        p.rect(
            rect(at, 0., -1., t.areas.headers.size.width.into(), 2.),
            theme::accent(),
        );
    }
}
