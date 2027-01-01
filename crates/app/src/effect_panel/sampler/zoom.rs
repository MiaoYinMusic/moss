//! Which part of the file one sees: the wheel, two fingers, the bar below the wave and Z.

use super::controls::{END, LOOP_END, LOOP_START, START};
use super::cuts::{self, BORDER};
use super::ends::focus;
use super::live::{Sounding, drawn};
use super::stage::square;
use super::wave::{LEFT, Rows, WIDE};
use super::*;
use crate::commands::{ZoomIn, ZoomOut, ZoomToFit};
use family::gesture::{Hand, Phase};
use gpui::{PinchEvent, ScrollEvent, Stateful};
use instrument::named;
use instrument::waveform::{View, WIDTH, Wheel};
use moss_project_model::FileHash;
use std::cell::Cell;
use std::rc::Rc;

/// It belongs to the file, so another one is shown whole. What pulls something on the wave has the
/// same place, because the wave can move below the hand.
#[derive(Clone, Default)]
pub(super) struct Zoom {
    now: Kept,
    /// What Z goes back to.
    before: Kept,
    wheel: Rc<Cell<Wheel>>,
    /// Where one was when a hand began to pull something on the wave.
    at_press: Kept,
    goes_on: Rc<Cell<bool>>,
}

type Kept = Rc<Cell<Option<(FileHash, View)>>>;

impl Zoom {
    pub fn of(&self, view: &ZoneView) -> View {
        kept(&self.now, view).unwrap_or_else(|| View::whole(view.frames()))
    }

    pub fn set(&self, view: &ZoneView, part: View) {
        self.now.set(Some((view.zone.file, part)));
    }

    pub fn change(&self, view: &ZoneView, change: impl FnOnce(&mut View)) {
        let mut part = self.of(view);
        change(&mut part);
        self.set(view, part);
    }

    /// With this frame in the middle, so many times closer than the whole file.
    #[cfg(any(test, feature = "capture"))]
    pub fn look_at(&self, view: &ZoneView, frame: f64, closer: f64) {
        let mut part = View::whole(view.frames());
        part.zoom(0.5, closer);
        part.pan(frame - part.span * 0.5);
        self.set(view, part);
    }

    /// A hand pulls something on the wave, which can move below it until the hand lets go.
    pub fn begin(&self, view: &ZoneView) -> View {
        let part = self.of(view);
        if kept(&self.at_press, view).is_none() {
            self.at_press.set(Some((view.zone.file, part)));
        }
        part
    }

    pub fn go(&self, view: &ZoneView, part: View, goes_on: bool) {
        self.set(view, part);
        self.goes_on.set(goes_on);
    }

    /// Whether the wave moves while the hand rests.
    pub fn goes_on(&self) -> bool {
        self.goes_on.get()
    }

    /// No hand pulls anything there. If one did and has turned nothing, nobody has called
    /// [`Self::let_go`].
    pub fn rests(&self) {
        self.let_go(false);
    }

    /// What a hand has given up has not been, and neither has the way of the wave.
    pub fn let_go(&self, is_kept: bool) {
        if let Some(before) = self.at_press.take().filter(|_| !is_kept) {
            self.now.set(Some(before));
        }
        self.goes_on.set(false);
    }

    /// The whole sample, and then what one saw of it before.
    fn go_there_or_back(&self, view: &ZoneView) {
        let part = self.of(view);
        let next = if part.is_whole() {
            kept(&self.before, view).unwrap_or_else(|| closer(view))
        } else {
            self.before.set(Some((view.zone.file, part)));
            View::whole(view.frames())
        };
        self.set(view, next);
    }
}

fn kept(place: &Kept, view: &ZoneView) -> Option<View> {
    let (file, part) = place.get()?;
    ((file, part.frames) == (view.zone.file, view.frames())).then_some(part)
}

/// Around the seam of the loop, or what one hears of the file.
fn closer(view: &ZoneView) -> View {
    let (zone, frames) = (&view.zone, view.frames() as f64);
    let heard = (zone.end - zone.start) as f64;
    let middle = (zone.start as f64 + zone.end as f64) * 0.5;
    let (middle, span) = match zone.sustain {
        Some((_, end)) => (end as f64, frames / 6.),
        None if heard < frames => (middle, heard),
        None => (middle, frames / 6.),
    };
    let mut part = View::whole(view.frames());
    part.zoom(0., frames / span);
    part.pan(middle - part.span * 0.5);
    part
}

pub(super) fn is_held(panel: &Panel, cx: &App) -> bool {
    let has_hand = |set: &Entity<Parameters>| set.read(cx).in_hand().is_some();
    panel.gesture.is_some() || panel.sets().any(has_hand)
}

/// Nothing moves below a hand that holds something.
pub(super) fn look(
    panel: &mut Panel,
    w: &Window,
    cx: &mut Context<Panel>,
    look: impl FnOnce(&Zoom, &ZoneView),
) {
    if is_held(panel, cx) {
        return;
    }
    let Some(view) = sample(&panel.data, panel.open).cloned() else {
        return;
    };
    keep_keys(panel, w, cx);
    panel.tell(cx, |own: &mut Sounding| look(&own.zoom, &view));
    // Closer, the numbers say more and go in smaller steps.
    panel.follow_notes(cx);
}

fn keep_keys(panel: &Panel, w: &Window, cx: &Context<Panel>) {
    let focused = panel.numbers(cx).focused(w);
    panel.own::<Sounding>(cx).stays.set(focused);
}

/// How far a place in the main window is from the left end of the wave, as a part of its width.
fn across(panel: &Panel, at: Pos, cx: &App) -> f64 {
    let at = panel.parameters.read(cx).inside(at);
    f64::from((f32::from(at.x) - LEFT) / WIDE)
}

/// Lies over the whole wave, below its grips.
pub(super) fn surface(layout: Layout, cx: &Context<Panel>) -> Stateful<Div> {
    let rows = Rows::of(layout);
    let (left, top) = (12., rows.top - 20.);
    let wheel = cx.listener(move |panel, e: &ScrollEvent, w, cx| {
        let pos = panel.parameters.read(cx).inside(e.position);
        let over_wave = (px(LEFT)..=px(LEFT + WIDE)).contains(&pos.x)
            && (px(rows.top)..=px(rows.foot)).contains(&pos.y);
        if !over_wave && !widgets::wheel_zooms(e.modifiers) {
            return;
        }
        cx.stop_propagation();
        let at = across(panel, e.position, cx);
        look(panel, w, cx, |zoom, view| {
            let mut wheel = zoom.wheel.get();
            let zooms = wheel.zooms(e);
            zoom.wheel.set(wheel);
            zoom.change(view, |part| {
                if zooms {
                    let way = f64::from(widgets::wheel_zoom(e));
                    part.zoom(at, (way * 0.01).exp());
                } else if over_wave {
                    let way = f64::from(f32::from(e.delta.pixel_delta(px(20.)).x));
                    part.pan(part.first - way * part.span / WIDTH);
                }
            });
        });
    });
    let pinch = cx.listener(|panel, e: &PinchEvent, w, cx| {
        let at = across(panel, e.position, cx);
        look(panel, w, cx, |zoom, view| {
            zoom.change(view, |part| part.zoom(at, 1. + f64::from(e.delta)));
        });
    });
    let press = cx.listener(|panel, e: &MouseDownEvent, w, cx| {
        if e.click_count > 1 || is_held(panel, cx) {
            return;
        }
        let Some(view) = sample(&panel.data, panel.open) else {
            return;
        };
        let at = across(panel, e.position, cx) as f32 * WIDE;
        let frame = panel.own::<Sounding>(cx).zoom.of(view).frame_at(at);
        let turn_of = view.turn_of;
        cuts::press(panel, frame, cx);
        // The arrows go on from there.
        let own = panel.own::<Sounding>(cx);
        let has_slices = panel.value(MODE, cx) == SLICE && turn_of.is_none();
        let id = if has_slices {
            BORDER
        } else {
            // A loop end may have lost its stop when the loop went away.
            let seen = panel.numbers(cx).homes();
            [own.end.get(), START, LOOP_START, LOOP_END, END]
                .into_iter()
                .find(|id| seen.contains_key(id))
                .unwrap_or(START)
        };
        focus(panel, id, w, cx);
    });
    let wave = parts::placed((LEFT - left, rows.top - top, WIDE, rows.foot - rows.top))
        .id("wave")
        .on_mouse_down(MouseButton::Left, press)
        .debug_selector(|| "wave".into())
        .on_pinch(pinch);
    // The grips and their labels can lie just above or below the wave.
    parts::placed((left, top, 888. - left, rows.axis + 12. - top))
        .id("sample-wheel")
        .on_scroll(wheel)
        .child(wave)
}

/// The keys of the main window, while the focus is somewhere in this part of the window.
pub(super) fn keys(part: Div, cx: &Context<Panel>) -> Div {
    let zoom = |factor: f64| {
        move |panel: &mut Panel, w: &mut Window, cx: &mut Context<Panel>| {
            let at = across(panel, w.mouse_position(), cx);
            let at = if (0. ..=1.).contains(&at) { at } else { 0.5 };
            look(panel, w, cx, |zoom, view| {
                zoom.change(view, |part| part.zoom(at, factor));
            });
        }
    };
    let (closer, further) = (zoom(1.25), zoom(0.8));
    part.on_action(cx.listener(move |panel, _: &ZoomIn, w, cx| closer(panel, w, cx)))
        .on_action(cx.listener(move |panel, _: &ZoomOut, w, cx| further(panel, w, cx)))
        .on_action(cx.listener(|panel, _: &ZoomToFit, w, cx| {
            look(panel, w, cx, Zoom::go_there_or_back);
        }))
}

/// Shows which part of the file one sees, and moves it. Without a zoom there is none.
pub(super) fn bar(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Option<Div> {
    let view = drawn(&panel.data, panel.open)?;
    let part = panel.own::<Sounding>(cx).zoom.of(view);
    if part.is_whole() {
        return None;
    }
    let top = if is_low(layout) { 249. } else { 386. };
    let bar = Bar::of(part);
    let rail = parts::placed((0., 5., WIDE, 4.)).rounded(px(2.));
    let thumb = parts::placed((bar.at, 5., bar.wide, 4.)).rounded(px(2.));
    let thumb = thumb.debug_selector(|| "wave-thumb".into());
    let press = cx.listener(|panel, e: &MouseDownEvent, w, cx| take_bar(panel, e, w, cx));
    let bar = parts::placed((LEFT, top, WIDE, 14.))
        .debug_selector(|| "wave-bar".into())
        .cursor(CursorStyle::ResizeLeftRight)
        .on_mouse_down(MouseButton::Left, press)
        .child(rail.bg(gpui::rgba(0xffffff10)))
        .child(thumb.bg(gpui::rgba(0xffffff55)));
    Some(bar)
}

/// The bright part of it.
#[derive(Clone, Copy)]
struct Bar {
    at: f32,
    wide: f32,
    /// So many frames for each point that it is pulled.
    pace: f64,
}

impl Bar {
    fn of(part: View) -> Self {
        let wide = (WIDTH * part.span / part.frames as f64).max(24.);
        let pace = (part.frames as f64 - part.span) / (WIDTH - wide);
        Self {
            at: (part.first / pace) as f32,
            wide: wide as f32,
            pace,
        }
    }
}

fn take_bar(panel: &mut Panel, press: &MouseDownEvent, w: &Window, cx: &mut Context<Panel>) {
    let Some(view) = sample(&panel.data, panel.open) else {
        return;
    };
    keep_keys(panel, w, cx);
    let zoom = panel.own::<Sounding>(cx).zoom.clone();
    let before = zoom.of(view);
    let bar = Bar::of(before);
    let at = f32::from(panel.parameters.read(cx).inside(press.position).x) - LEFT;
    let mut from = before;
    if !(bar.at..=bar.at + bar.wide).contains(&at) {
        from.pan(f64::from(at - bar.wide * 0.5) * bar.pace);
    }
    let file = |panel: &Panel| sample(&panel.data, panel.open).map(|view| view.zone.file);
    let follow = move |panel: &mut Panel, hand: Hand, phase, cx: &mut Context<Panel>| {
        let Some(view) = sample(&panel.data, panel.open).cloned() else {
            return;
        };
        let mut part = from;
        let way = f64::from((hand.now.x - hand.from.x) / px(1.));
        part.pan(from.first + way * bar.pace);
        let part = if phase == Phase::IsGivenUp {
            before
        } else {
            part
        };
        panel.tell(cx, |own: &mut Sounding| own.zoom.set(&view, part));
    };
    panel.take_hold(press, move |panel, _| file(panel), follow, cx);
}

/// Stands at the right end of the line of controls.
pub(super) fn whole_button(panel: &Panel, view: &ZoneView, cx: &Context<Panel>) -> Option<Div> {
    if panel.own::<Sounding>(cx).zoom.of(view).is_whole() {
        return None;
    }
    let name = t!("Whole Sample");
    let face = square(Icon::Whole, 16.).bg(rgb(0x363a3c));
    let face = named(face, "whole-sample".into(), name).tooltip(widgets::tip(name));
    let face = panel.pressed(face, "whole-sample", cx, |panel, _, w, cx| {
        look(panel, w, cx, Zoom::go_there_or_back);
    });
    Some(div().w(px(30.)).h(px(24.)).flex_none().child(face))
}
