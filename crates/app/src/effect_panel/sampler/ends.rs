//! The grips on the wave: where the sample begins and ends, its loop with the fade at the seam, and
//! where a note begins.

use super::controls::{CROSSFADE, END, InHand, LOOP_END, LOOP_START, START, milliseconds};
use super::cuts::{BORDER, Slices};
use super::live::Sounding;
use super::wave::{Fade, LEFT, Rows, Scene, WIDE, place_of};
use super::zoom::{Zoom, is_held, look};
use super::*;
use crate::effect_panel::pull::Pull;
use crate::widgets::icons::icon;
use crate::widgets::parameters::Press;
use gpui::{KeyDownEvent, canvas};
use instrument::named;
use instrument::waveform::View;
use moss_project_session::SAMPLE_RATE as FRAMES;
use parts::look::{DIM, VIOLET, Way, free_grip, grip_at, name};
use parts::tags::{Name, Side, names};

/// From left to right. They are one stop for Tab, and the arrows go from one to the next.
const ENDS: [u16; 4] = [START, LOOP_START, LOOP_END, END];
/// How far the line of a name is from its grip, and from the edge of the stage.
const BESIDE: f32 = 18.;
const AWAY: f32 = 24.;

/// Something on the wave that a hand pulls to a side.
struct Grip {
    id: u16,
    /// It is the border of this slice, which is not the one that is open, and which one it is.
    closed: Option<(ZoneId, usize)>,
    frame: f64,
    /// Where it belongs, and where it is because others are there.
    home: Pos,
    at: Pos,
    way: Way,
    /// Its place is further to this side than one sees.
    is_beyond: bool,
}

pub(super) fn across(x: f32) -> Pixels {
    px(LEFT + x)
}

/// What one pulls on the wave of this sample, as the hand has it now.
pub(super) fn grips(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Option<Div> {
    let (_, live) = panel.family.as_ref()?;
    let shown = live.read(cx).shown();
    live::drawn(shown.data, shown.open)?;
    let now = InHand::of(&shown)?;
    let own = shown.own::<Sounding>();
    let numbers = panel.numbers(cx);
    let params = panel.parameters.read(cx);
    let scene = own.scene(&now, &shown, layout);
    let all = placed(&scene, own, numbers, params);
    // The presets lie over the rest.
    let right = if panel.is_browsing() { 446. } else { 888. };
    let is_seen = |grip: &&Grip| grip.at.x + px(12.) <= px(right);
    let stop = stop(&all, own.end.get());
    let lines = all.iter().filter(is_seen);
    let lines = lines.filter(|grip| grip.at != grip.home);
    let lines = lines.map(|Grip { home, at, .. }| {
        let (top, high) = (home.y.min(at.y), (at.y - home.y).abs());
        let line = div().absolute().left(home.x - px(0.5)).top(top);
        line.w(px(1.)).h(high).bg(rgb(DIM))
    });
    // Somebody else has it in the hand.
    let theirs = all.iter().filter(is_seen).filter(|grip| {
        let is_line = grip.id == BORDER || ENDS.contains(&grip.id);
        is_line && grip.closed.is_none() && numbers.hand(grip.id).is_some()
    });
    let Rows { top, axis, .. } = scene.rows;
    let theirs = theirs.map(|Grip { home, .. }| {
        let line = div().absolute().left(home.x - px(0.5)).top(px(top));
        line.w(px(1.)).h(px(axis - top)).bg(VIOLET)
    });
    let faces = all.iter().filter(is_seen).map(|grip| {
        let pull = pull(grip, &now, own);
        if let Some((id, n)) = grip.closed {
            return closed_border(grip, n, id, pull, cx);
        }
        let set = if grip.id == START_OFFSET {
            params
        } else {
            numbers
        };
        let pull = match stop == Some(grip.id) || grip.id == BORDER {
            true => pull.with_own_keys(),
            false => pull,
        };
        let face = grip_at(set, grip.at, grip.way, pull);
        let face = face.when(grip.is_beyond, |face| face.opacity(0.45));
        match grip.id {
            CROSSFADE | START_OFFSET => div().child(face),
            BORDER => slice_keys(div().child(face), grip.at, cx),
            id => keys(face, id, grip.at, cx),
        }
    });
    let labels = all.iter().filter(is_seen);
    let labels = labels.filter(|grip| !grip.is_beyond && grip.closed.is_none());
    let labels = labels.filter_map(|grip| {
        let set = if grip.id == START_OFFSET {
            params
        } else {
            numbers
        };
        label(grip, &scene, set, right, pull(grip, &now, own), cx)
    });
    let first = now.slices.as_ref().map(|slices| slices.chosen);
    let first = first.filter(|n| *n == 0 && numbers.hand(BORDER).is_some());
    let first = first.map(|_| {
        let at = first_key(&scene);
        let below = point(at.x - px(13.), at.y + px(18.));
        name(numbers, at, &[BORDER]).side(Side::At(below))
    });
    let labels = names(labels.chain(first).collect(), Vec::new());
    let labels = labels.absolute().inset_0();
    let goes_on = own.zoom.goes_on() && numbers.in_hand().is_some();
    let of_the_slice = now.slices.as_ref().map(|slices| {
        let listen = listen(panel, &scene, slices, right, cx);
        let first = (slices.chosen == 0).then(|| first_slice(&scene, numbers, cx));
        div().children(listen).children(first)
    });
    Some(
        parts::placed((0., 0., layout.width, layout.height))
            .children(theirs)
            .children(lines)
            .child(labels)
            .children(of_the_slice)
            .children(faces)
            .children(goes_on.then(|| go_on(cx))),
    )
}

/// Those that one sees. The ones in a hand stay at their place, and the others make room.
fn placed(scene: &Scene, own: &Sounding, numbers: &Parameters, params: &Parameters) -> Vec<Grip> {
    let Rows { top, axis, foot } = scene.rows;
    let zone = &scene.view.zone;
    let upper = top - 7.;
    let mut wanted = vec![
        (START, None, scene.ends.0 as f64, axis, Way::Across),
        (END, None, scene.ends.1 as f64, axis, Way::Across),
    ];
    if let Some((from, to)) = scene.lap() {
        wanted.push((LOOP_START, None, from as f64, upper, Way::Across));
        wanted.push((LOOP_END, None, to as f64, upper, Way::Across));
        let fade = Fade::of(scene.view);
        let fade = fade.filter(|_| zone.crossfade > 0 || numbers.holds(CROSSFADE));
        let middle = own.middle(scene);
        wanted.extend(fade.map(|fade| (CROSSFADE, None, fade.from, middle, Way::Round)));
    }
    let borders = scene.slices.iter().flat_map(|slices| {
        let all = slices.all.iter().enumerate().skip(1);
        all.map(|(n, (id, zone))| {
            // Beyond its neighbour the grip is still where the hand is.
            let frame = match n == slices.chosen && slices.goes {
                true => numbers.value(BORDER) * FRAMES,
                false => zone.start as f64,
            };
            let closed = (n != slices.chosen).then_some((*id, n));
            (BORDER, closed, frame, upper, Way::Fine)
        })
    });
    let (open, closed): (Vec<_>, Vec<_>) = borders.partition(|border| border.1.is_none());
    wanted.extend(open);
    wanted.push((START_OFFSET, None, scene.first(), upper, Way::Round));
    wanted.extend(closed);
    let (end, stays) = (own.end.get(), own.stays.get());
    let sees_an_end = wanted
        .iter()
        .any(|(id, _, frame, ..)| ENDS.contains(id) && place_of(scene.part, *frame).is_some());
    let grip = |(id, closed, frame, y, way): (u16, Option<(ZoneId, usize)>, f64, f32, Way)| {
        let place = place_of(scene.part, frame);
        // Tab needs one of them, also if they are all out of sight.
        let is_beyond = place.is_none();
        let is_stop = match id {
            BORDER => closed.is_none(),
            id => (!sees_an_end && id == end) || (ENDS.contains(&id) && stays == Some(id)),
        };
        let edge = || scene.part.along(frame).clamp(0., WIDE);
        let place = place.or_else(|| is_stop.then(edge))?;
        let home = point(across(place), px(y));
        Some(Grip {
            id,
            closed,
            frame,
            home,
            at: home,
            way,
            is_beyond,
        })
    };
    let mut all: Vec<Grip> = wanted.into_iter().filter_map(grip).collect();
    let is_held = |grip: &Grip| match grip.id {
        START_OFFSET => params.holds(START_OFFSET),
        id => grip.closed.is_none() && numbers.holds(id),
    };
    all.sort_by_key(|grip| !is_held(grip));
    let middle = px((top + foot) * 0.5);
    let mut free: Vec<Grip> = Vec::new();
    for mut grip in all {
        let is_free = |at: Pos| {
            let near = |other: &Grip| {
                let way = other.at - at;
                way.x.abs() < px(AWAY - 0.01) && way.y.abs() < px(AWAY - 0.01)
            };
            !free.iter().any(near)
        };
        let side = if grip.home.y < middle { AWAY } else { -AWAY };
        // One more than there can be others. Of slices there can be too many, and the keys or a
        // closer look reach those that have no room.
        let count = if grip.closed.is_some() { 2 } else { 7 };
        let mut places = (0..count).map(|n| grip.home + point(px(0.), px(side * n as f32)));
        match places.find(|at| is_free(*at)) {
            Some(at) => grip.at = at,
            None if grip.closed.is_some() => continue,
            None => {}
        }
        free.push(grip);
    }
    free
}

/// The end that Tab reaches: the one that was chosen, or the first that one sees.
fn stop(all: &[Grip], chosen: u16) -> Option<u16> {
    let has = |id: &u16| all.iter().any(|grip| grip.id == *id);
    let ends = [chosen].into_iter().chain(ENDS);
    ends.into_iter().find(has)
}

/// The border of a slice that is not open. The hand that takes it opens its slice.
fn closed_border(grip: &Grip, n: usize, id: ZoneId, pull: Pull, cx: &Context<Panel>) -> Div {
    let press = cx.listener(move |panel, e: &MouseDownEvent, w, cx| {
        cx.stop_propagation();
        cuts::open(panel, id, cx);
        focus(panel, BORDER, w, cx);
        let set = panel.numbers.clone().expect("the numbers of a sample");
        set.update(cx, |set, cx| set.grab(pull.clone(), e, w, cx));
    });
    let says = format!("{} {}", t!("Border"), n);
    let face = named(free_grip(grip.way), format!("border-{n}"), says);
    let place = div().absolute().left(grip.at.x - px(12.));
    let place = place.top(grip.at.y - px(12.)).size(px(24.));
    place.child(face.block_mouse_except_scroll().on_any_mouse_down(press))
}

/// The middle of the name of the key that plays the first slice.
fn first_key(scene: &Scene) -> Pos {
    let x = scene.part.along(scene.ends.0 as f64).clamp(0., WIDE - 36.);
    point(across(x + 22.), px(scene.rows.top - 7.))
}

/// The first slice begins where the sample does and has no border, but the keys reach it too.
fn first_slice(scene: &Scene, numbers: &Parameters, cx: &Context<Panel>) -> Div {
    let at = first_key(scene);
    let pull = Pull::to("first-slice".into(), vec![BORDER], at, |_| Vec::new());
    let face = div().size_full().rounded(px(3.));
    let face = numbers.handle(face, pull.with_own_keys());
    // There is nothing to pull.
    let face = div().size_full().child(face);
    let face = face.capture_any_mouse_down(cx.listener(|panel, _: &MouseDownEvent, w, cx| {
        cx.stop_propagation();
        focus(panel, BORDER, w, cx);
    }));
    let place = div().absolute().left(at.x - px(15.)).top(at.y - px(9.));
    slice_keys(place.w(px(30.)).h(px(18.)).child(face), at, cx)
}

/// The button on the slice that is open.
fn listen(
    panel: &Panel,
    scene: &Scene,
    slices: &Slices,
    right: f32,
    cx: &Context<Panel>,
) -> Option<Div> {
    let (id, zone) = slices.all[slices.chosen];
    let [from, to] = [zone.start, zone.end].map(|frame| scene.part.along(frame as f64));
    let (from, to) = (from.max(0.), to.min(WIDE));
    let x = LEFT + (from + to) * 0.5;
    if to - from < 24. || x + 12. > right {
        return None;
    }
    let sign = icon(Icon::Play, 13., rgb(0x172212).into());
    let [green, brighter] = [0xb8ef91, 0xdefaba].map(|color| look::signal(scene.is_on, color));
    let face = centered().rounded_full().bg(green);
    let face = face.cursor_pointer().hover(move |s| s.bg(brighter));
    let name = t!("Play");
    let face = named(face.child(sign), "play-slice".into(), name).tooltip(widgets::tip(name));
    let face = panel.pressed(face, "play-slice", cx, move |panel, _, _, cx| {
        stage::listen(panel, id, cx);
    });
    Some(parts::placed((x - 12., scene.rows.foot - 26., 24., 24.)).child(face.occlude()))
}

fn pull(grip: &Grip, now: &InHand, own: &Sounding) -> Pull {
    let key = match grip.closed {
        Some((_, n)) => format!("border-{n}"),
        None => format!("grip-{}", grip.id),
    };
    let (id, home) = (grip.id, grip.home);
    let (view, zoom) = (now.view.clone(), own.zoom.clone());
    let x = |at: Pos| f32::from(at.x) - LEFT;
    let zone = view.zone;
    if id == START_OFFSET {
        let part = zoom.of(&view);
        let length = (zone.end - zone.start) as f64;
        return Pull::to(key, vec![id], home, move |at| {
            let frame = part.frame_at(x(at));
            let late = match zone.reverse {
                true => zone.end as f64 - frame,
                false => frame - zone.start as f64,
            };
            vec![(id, (late / length * 100.).clamp(0., 100.))]
        });
    }
    if id == CROSSFADE {
        // The grip is where the fade begins, even if the loop has to start later to fit it.
        let from = zoom.of(&view).frame_at(x(home));
        let way = if zone.reverse { 1. } else { -1. };
        return Pull::to(key, vec![id], home, move |at| {
            let frame = zoom.follow(&view, x(at));
            let fade = zone.crossfade as f64 + way * (frame - from);
            vec![(id, milliseconds(fade.max(0.).round() as u64))]
        });
    }
    let frame = grip.frame;
    let beyond = grip.is_beyond;
    let pace = zoom.of(&view).span / f64::from(WIDE);
    let file_frames = view.frames();
    let frame_at = move |at: Pos| {
        if beyond {
            frame + f64::from((at.x - home.x) / px(1.)) * pace
        } else {
            zoom.follow(&view, x(at))
        }
    };
    if let Some(slices) = now.slices.as_ref().filter(|_| id == BORDER) {
        let n = grip.closed.map_or(slices.chosen, |(_, n)| n);
        let (low, high) = (slices.all[n - 1].1.start, slices.all[n].1.end);
        let goes = own.cutting.goes.clone();
        return Pull::to(key, vec![id], home, move |at| {
            let frame = frame_at(at).round();
            if !beyond {
                goes.set(frame <= low as f64 || frame >= high as f64);
            }
            vec![(id, frame / FRAMES)]
        });
    }
    // With Option both ends move, as far as there is room for them.
    let (first, second, from, to, room) = match (id, zone.sustain) {
        (LOOP_START | LOOP_END, Some((from, to))) => {
            (LOOP_START, LOOP_END, from, to, (zone.start, zone.end))
        }
        _ => {
            let (from, to) = now.ends();
            (START, END, from, to, (0, file_frames))
        }
    };
    let [from, to, low, high] = [from, to, room.0, room.1].map(|frame| frame as f64);
    let paired_frame_at = frame_at.clone();
    let pull = Pull::to(key, vec![id], home, move |at| {
        vec![(id, frame_at(at).round() / FRAMES)]
    });
    pull.with_option(home, move |at| {
        let way = (paired_frame_at(at) - frame).round();
        let way = way.clamp(low - from, high - to);
        vec![
            (first, (from + way) / FRAMES),
            (second, (to + way) / FRAMES),
        ]
    })
}

/// The name of a grip and its value, which one can type and turn. That of the fade and of a border
/// is there while it is in a hand.
fn label(
    grip: &Grip,
    scene: &Scene,
    set: &Parameters,
    right: f32,
    pull: Pull,
    cx: &Context<Panel>,
) -> Option<Name> {
    let id = grip.id;
    let y = match id {
        // The names of the keys have the upper row.
        START_OFFSET if scene.slices.is_some() => scene.rows.top - 9. + AWAY,
        LOOP_START | LOOP_END | START_OFFSET => scene.rows.top - 9.,
        _ => scene.rows.foot + 9.,
    };
    let at = match id {
        // Its line goes down to the name.
        BORDER => point(grip.at.x, px(y)),
        _ => grip.at,
    };
    let says = name(set, at, &[id]);
    let is_quiet = match id {
        CROSSFADE | BORDER => true,
        START_OFFSET => scene.slices.is_some(),
        _ => false,
    };
    if is_quiet && !says.is_held && says.hand.is_none() {
        return None;
    }
    let x = f32::from(grip.at.x);
    let side = match x - LEFT <= WIDE * 0.5 {
        true => Side::At(point(px(x + BESIDE), px(y))),
        false => Side::EndsAt(point(px(x - BESIDE), px(y))),
    };
    let row = family::live::bounds((20., y - 8., right - 20., 16.));
    let says = says.side(side);
    if !ENDS.contains(&id) {
        return Some(says);
    }
    let face = div().size_full().rounded(px(3.));
    let face = face.cursor(CursorStyle::ResizeLeftRight);
    let face = face.hover(|s| s.bg(gpui::rgba(0xffffff18)));
    let handle = set.handle(face, pull.named(format!("name-{id}"))).occlude();
    let choose = cx.listener(move |panel, _: &MouseDownEvent, w, cx| choose(panel, id, w, cx));
    let handle = handle.capture_any_mouse_down(choose);
    Some(Name {
        handle: Some(handle),
        ..says.within(row)
    })
}

/// Left and right go to the next of them, up and down move this one by a point, and with Shift by
/// one sample.
fn keys(face: Div, id: u16, at: Pos, cx: &Context<Panel>) -> Div {
    let choose = cx.listener(move |panel, _: &MouseDownEvent, w, cx| choose(panel, id, w, cx));
    let key = cx.listener(move |panel, event: &KeyDownEvent, w, cx| {
        let Some(press) = Press::of(event, cx) else {
            return;
        };
        cx.stop_propagation();
        if is_held(panel, cx) {
            return;
        }
        match press {
            Press::Step { across, .. } if across != 0 => go_beside(panel, id, across, w, cx),
            press => {
                let set = panel.numbers.clone().expect("the numbers of a sample");
                set.update(cx, |set, cx| set.apply(id, press, at, w, cx));
                show(panel, id, w, cx);
            }
        }
    });
    let wrapper = div().child(face).capture_any_mouse_down(choose);
    wrapper.on_key_down(key)
}

/// The slices are one stop. Left and right open the next one, up and down move its border, Delete
/// takes the border away and Return plays the slice.
fn slice_keys(face: Div, at: Pos, cx: &Context<Panel>) -> Div {
    face.on_key_down(cx.listener(move |panel, event: &KeyDownEvent, w, cx| {
        let key = &event.keystroke;
        let removes = !key.modifiers.modified() && matches!(&*key.key, "delete" | "backspace");
        let press = Press::of(event, cx);
        if press.is_none() && !removes {
            return;
        }
        cx.stop_propagation();
        if is_held(panel, cx) {
            return;
        }
        match press {
            Some(Press::Step { across, .. }) if across != 0 => {
                cuts::open_beside(panel, across, cx);
                focus(panel, BORDER, w, cx);
                show(panel, BORDER, w, cx);
            }
            Some(Press::Click) => {
                let open = sample(&panel.data, panel.open).map(|view| view.id);
                open.into_iter().for_each(|id| stage::listen(panel, id, cx));
            }
            Some(press) => {
                let set = panel.numbers.clone().expect("the numbers of a sample");
                set.update(cx, |set, cx| set.apply(BORDER, press, at, w, cx));
                show(panel, BORDER, w, cx);
            }
            None => {
                cuts::join(panel, cx);
                focus(panel, BORDER, w, cx);
            }
        }
    }))
}

fn choose(panel: &mut Panel, id: u16, w: &mut Window, cx: &mut Context<Panel>) {
    panel.tell(cx, |own: &mut Sounding| own.end.set(id));
    focus(panel, id, w, cx);
}

pub(super) fn focus(panel: &Panel, id: u16, w: &mut Window, cx: &mut Context<Panel>) {
    let set = panel.numbers.clone().expect("the numbers of a sample");
    set.update(cx, |set, cx| set.give_keys(id, w, cx));
}

fn go_beside(panel: &mut Panel, id: u16, way: i8, w: &mut Window, cx: &mut Context<Panel>) {
    let Some(view) = sample(&panel.data, panel.open) else {
        return;
    };
    let loops = view.zone.sustain.is_some() && mode_now(panel, cx) == CLASSIC;
    let ends = ENDS.into_iter();
    let ends = ends.filter(|end| loops || matches!(*end, START | END));
    let ends: Vec<_> = ends.collect();
    let now = ends.iter().position(|end| *end == id).unwrap_or(0);
    let next = now.saturating_add_signed(way.into()).min(ends.len() - 1);
    choose(panel, ends[next], w, cx);
    show(panel, ends[next], w, cx);
}

/// Brings it to where one sees it.
fn show(panel: &mut Panel, id: u16, w: &Window, cx: &mut Context<Panel>) {
    let frame = panel.numbers(cx).value(id) * FRAMES;
    look(panel, w, cx, |zoom, view| zoom.show(view, frame));
}

/// While the hand is beside the wave, the wave moves below it.
fn go_on(cx: &Context<Panel>) -> gpui::Canvas<()> {
    let panel = cx.weak_entity();
    let ask = move |_, (), w: &mut Window, _: &mut App| {
        w.on_next_frame(move |_, cx| {
            let ask = |panel: &mut Panel, cx: &mut Context<Panel>| {
                if let Some(set) = panel.numbers.clone() {
                    set.update(cx, |set, cx| set.ask_grip(cx));
                }
                panel.tell(cx, |_: &mut Sounding| ());
            };
            panel.update(cx, ask).ok();
        });
    };
    canvas(|_, _, _| (), ask).absolute()
}

impl Zoom {
    /// The frame below a hand that pulls something, from the left end of the wave. Beside the wave
    /// the next part of the file comes.
    fn follow(&self, view: &ZoneView, x: f32) -> f64 {
        let mut part = self.begin(view);
        let inside = x.clamp(0., WIDE);
        let before = part.first;
        let over = f64::from((x - inside).clamp(-40., 40.));
        part.pan(before + over * part.span / f64::from(WIDE));
        self.go(view, part, part.first != before);
        part.frame_at(inside)
    }

    fn show(&self, view: &ZoneView, frame: f64) {
        self.change(view, |part: &mut View| {
            if place_of(*part, frame).is_none() {
                part.pan(frame - part.span * 0.5);
            }
        });
    }
}
