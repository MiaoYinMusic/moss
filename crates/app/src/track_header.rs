//! Header controls use the same geometry for hit testing and painting.

use crate::mixer::Levels;
use crate::theme;
use crate::timeline::{Gesture, Timeline, passed_threshold};
use crate::timeline_paint::{Painter, colors};
use gpui::{Bounds, Context, Hsla, MouseDownEvent, Pixels, Point, Window, point, px, rgb, size};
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
    name: Rect,
    buttons: [Rect; 3],
    volume: Rect,
    pan: Rect,
    compact: bool,
}

fn rect(at: Pt, x: f32, y: f32, width: f32, height: f32) -> Rect {
    Bounds::new(at + point(px(x), px(y)), size(px(width), px(height)))
}

impl Header {
    fn new(t: &Timeline, index: usize) -> Self {
        let headers = t.areas.headers;
        let at = headers.origin + point(px(0.), px(t.viewport.y_of_track(index)));
        let height = t.viewport.track_height();
        let compact = height < 48.;
        let y = if compact {
            height / 2. - 9.
        } else {
            height / 2. + 2.
        };
        let x = if compact { 140. } else { 36. };
        Self {
            row: rect(at, 0., 0., headers.size.width.into(), height),
            name: rect(
                at,
                36.,
                if compact { y } else { y - 23. },
                if compact { 100. } else { 164. },
                18.,
            ),
            buttons: [0., 22., 44.].map(|dx| rect(at, x + dx, y, 20., 18.)),
            volume: rect(at, 107., y, 68., 18.),
            pan: rect(at, 183., y - 2., 22., 22.),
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
                let value = values[0].max(values[1]).clamp(0., 1.);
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
        if p.y >= self.areas.seek.bottom() {
            return;
        }
        match f32::from(p.x - self.areas.headers.left()) {
            8.0..=38.0 => self.new_tracks(cx),
            44.0..=74.0 => self.duplicate_track(cx),
            108.0..=202.0 => self.scissors = !self.scissors,
            _ => {}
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

// Match the channel strip's expanded travel near unity.
fn volume(p: Pt, area: Rect) -> f64 {
    let x = f64::from((p.x - area.left()) / area.size.width).clamp(0., 1.);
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

pub fn tools(t: &Timeline, p: &mut Painter) {
    let origin = point(t.areas.headers.left(), t.areas.cycle.top());
    for (x, width, label, on) in [
        (8., 30., "+", false),
        (44., 30., "⧉", false),
        (
            108.,
            94.,
            if t.scissors {
                "✂  Scissors"
            } else {
                "↖  Pointer"
            },
            t.scissors,
        ),
    ] {
        let b = rect(origin, x, 8., width, 22.);
        p.rounded(
            b,
            4.,
            if on {
                theme::accent()
            } else {
                theme::control()
            },
        );
        p.label(
            label,
            b.origin + point(px(if width > 40. { 16. } else { 10. }), px(4.)),
            b,
            theme::text(),
        );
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
        p.rect(visible, theme::control_hover());
    }
    p.rect(
        rect(row.origin, 0., 0., 4., row.size.height.into()).intersect(&headers),
        color,
    );
    let name = layout.name;
    let number = point(row.left() + px(10.), name.top() + px(2.));
    p.label((index + 1).to_string(), number, visible, theme::text_dim());
    let locked = w
        .project()
        .instrument(track.id)
        .is_some_and(|s| s.owner.is_some_and(|id| id != w.me()));
    let title = if locked {
        format!("🔒 {}", track.name)
    } else {
        track.name.clone()
    };
    p.label(
        title,
        name.origin + point(px(0.), px(2.)),
        name.intersect(&headers),
        theme::text(),
    );
    for (i, (label, on, lit)) in [
        ("M", track.muted, rgb(0x70cceb).into()),
        ("S", state.soloed, theme::cycle()),
        ("R", state.armed, theme::playhead()),
    ]
    .into_iter()
    .enumerate()
    {
        let b = layout.buttons[i];
        if !b.intersects(&headers) || i == 2 && locked {
            continue;
        }
        let bg = if on {
            lit
        } else if selected {
            theme::panel()
        } else {
            theme::control_hover()
        };
        p.rounded(b.intersect(&headers), 3., bg);
        let fg = if on {
            theme::window()
        } else if i == 0 && state.silenced {
            rgb(0x70cceb).into()
        } else if i == 2 {
            rgb(0xff9289).into()
        } else {
            theme::text()
        };
        p.label(label, b.origin + point(px(5.), px(2.)), visible, fg);
    }
    if !layout.compact {
        let center = layout.buttons[0].center().y;
        icon(
            p,
            point(row.left() + px(18.), center),
            track.kind,
            color,
            visible,
        );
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
        let at = layout.volume.origin;
        let level = t.levels.get(&track.id).copied().unwrap_or_default();
        let meter = rect(at, 0., 7., 68., 5.);
        if meter.intersects(&headers) {
            p.rounded(meter.intersect(&headers), 2., theme::lcd());
            if level > 0. {
                p.rect(
                    rect(at, 0., 8., 68. * level.sqrt(), 3.).intersect(&headers),
                    rgb(0x5ace94).into(),
                );
            }
        }
        let knob = rect(at, 68. * fraction(db) - 3., 2., 6., 14.);
        if knob.intersects(&headers) {
            p.rounded(knob.intersect(&headers), 2., theme::text_dim());
        }
        let b = layout.pan;
        if b.intersects(&headers) {
            p.rounded(b.intersect(&headers), 11., theme::lcd());
            let angle = pan as f32 * 2.35;
            let dot = rect(
                b.center(),
                7. * angle.sin() - 2.,
                -7. * angle.cos() - 2.,
                4.,
                4.,
            );
            if dot.intersects(&headers) {
                p.rounded(dot.intersect(&headers), 2., color);
            }
        }
    }
    if row.bottom() < headers.bottom() {
        p.horizontal_line(row.bottom(), row.left(), row.right(), theme::border());
    }
}

fn icon(p: &mut Painter, center: Pt, kind: TrackKind, color: Hsla, visible: Rect) {
    for i in 0..5 {
        let height = match kind {
            TrackKind::Instrument => 12.,
            TrackKind::Audio => [4., 9., 16., 11., 5.][i],
        };
        let bar = rect(center, i as f32 * 3. - 7., -height / 2., 2., height);
        if bar.intersects(&visible) {
            p.rect(bar.intersect(&visible), color);
        }
        if kind == TrackKind::Instrument && i != 2 && i != 4 {
            let key = rect(center, i as f32 * 3. - 6., -6., 2., 7.);
            if key.intersects(&visible) {
                p.rect(key.intersect(&visible), theme::window());
            }
        }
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
