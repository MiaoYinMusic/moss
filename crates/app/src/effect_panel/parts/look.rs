//! The finish of the family frame, cards and controls.

use super::tags::{Name, Side};
use super::{Frame, card, heading, placed};
use crate::effect_panel::drawing::{Shape, orbit, rounded};
use crate::effect_panel::{Listening, Panel, PanelEvent, Pos, Rect, instrument::named, pull::Pull};
use crate::widgets::editor_paint::path;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::parameters::{Handle, Lines, List, Parameters, around, centered, circle};
use crate::widgets::theme;
use crate::widgets::tip;
use crate::widgets::words::Text;
use gpui::{
    AnyElement, App, Background, BoxShadow, Context, CursorStyle, Div, FontWeight, Hsla, Pixels,
    SharedString, Stateful, Svg, Window, canvas, div, fill, linear_color_stop, linear_gradient,
    point, prelude::*, px, rgb, rgba, size,
};
use moss_effects::{Kind, Parameter};
use std::rc::Rc;
use std::time::SystemTime;

const FRAME: u32 = 0x242627; // Around the stage and cards.
const EDGE: u32 = 0xffffff1c; // The frame and title seam.
pub(in crate::effect_panel) const INK: u32 = 0xe8eaea; // Values and pointers.
pub(in crate::effect_panel) const DIM: u32 = 0xb6bcbd; // Secondary labels.
const LEAD: u32 = 0xd4d8d9; // The names of large knobs.
const FIELD: u32 = 0x363a3c; // Stage choices and the off button.
const DATUM: u32 = 0x343839; // Compact fields.
const HOVER: u32 = 0x414548; // A field under the pointer.
const STAGE: [u32; 2] = [0x151918, 0x101213]; // The recessed stage when on.
const STAGE_OFF: [u32; 2] = [0x171819, 0x111213]; // The stage when bypassed.
const CARD: [u32; 2] = [0x303334, 0x2c2f30]; // The raised cards.
const FACE: [u32; 2] = [0x474b4e, 0x303436]; // The center of a knob.
const RIM: [u32; 2] = [0x74797b, 0x2b2e30]; // The bevel around the face.
const GRIP: u32 = 0xeef3ee; // A handle on a picture.
pub(in crate::effect_panel) const HELD: u32 = 0xc7ff90; // A grip in the hand.
pub(in crate::effect_panel) const HELD_TEXT: u32 = 0xc0f89a; // Its name, and the number that it turns.
const OUTLINE: u32 = 0x0c100f; // Around a grip.
pub(in crate::effect_panel) const VIOLET: Hsla = theme::other_hand();
const WHOLE_RANGE: f32 = 160.; // How far a hand pulls from one end to the other, as at a knob.
const DISC: u32 = 0x17191a; // The shadow under the knob.
const MARK: u32 = 0x666b6c; // A short tick around a large knob.
pub(in crate::effect_panel) const SILVER: u32 = 0x9a9ea0; // The unfilled arc and long ticks.
const GREY: u32 = 0xc2c7c8; // Signals when bypassed.
pub(in crate::effect_panel) const GREEN: u32 = 0x8cc860; // Rings and pictures.
pub(in crate::effect_panel) const GOLD: u32 = 0xe6b840; // Automation dots and preset stars.
pub(in crate::effect_panel) const LIT: u32 = 0xa4dc7d; // Text and icons on a lit button.
const LIT_FIELD: u32 = 0x3c5130; // Behind a lit button.
const LIT_OFF: u32 = 0x494e50; // The same when bypassed.
const NOTICE: u32 = 0xedc456; // Behind the words that one hears something else than the sound.
const NOTICE_HOVER: u32 = 0xf3d07a; // The same under the pointer.
const NOTICE_INK: u32 = 0x171510; // These words.
const SEAM: u32 = 0xffffff12; // Dividers and the lip below the stage.
const UPPER_LIGHT: u32 = 0xffffff09; // Light on the top of a card or field.
const FRAME_SHADOW: [u32; 2] = [0x00000055, 0x00000033]; // Near and far frame shadows.
const CARD_SHADOW: u32 = 0x00000022; // Under a card.
const STAGE_SHADOW: u32 = 0x00000077; // Inside the stage.

/// Use for signals, including gold and violet, so bypass has one palette.
pub(in crate::effect_panel) fn signal(on: bool, color: u32) -> Hsla {
    rgb(if on { color } else { GREY }).into()
}

/// Behind what is lit or open.
pub(in crate::effect_panel) fn lit_field(on: bool) -> u32 {
    if on { LIT_FIELD } else { LIT_OFF }
}

fn gradient([top, bottom]: [u32; 2]) -> Background {
    linear_gradient(
        180.,
        linear_color_stop(rgb(top), 0.),
        linear_color_stop(rgb(bottom), 1.),
    )
}

fn shade(y: f32, blur: f32, color: u32) -> BoxShadow {
    BoxShadow::new(px(0.), px(y), rgba(color).into()).blur_radius(px(blur))
}

pub(in crate::effect_panel) fn frame(frame: Div) -> Div {
    frame.rounded(px(8.)).bg(rgb(FRAME)).shadow(vec![
        shade(10., 30., FRAME_SHADOW[0]),
        shade(2., 6., FRAME_SHADOW[1]),
        shade(0., 0., EDGE).spread_radius(px(1.)).inset(),
    ])
}

pub(in crate::effect_panel) fn title_edge() -> Hsla {
    rgba(EDGE).into()
}

pub(in crate::effect_panel) fn power(on: bool) -> (Hsla, Hsla) {
    let background = if on { LIT_FIELD } else { FIELD };
    (signal(on, LIT), rgb(background).into())
}

pub(in crate::effect_panel) fn stage(frame: Frame, on: bool) -> Div {
    placed(frame)
        .rounded(px(7.))
        .bg(gradient(if on { STAGE } else { STAGE_OFF }))
        .shadow(vec![
            shade(1., 3., STAGE_SHADOW).inset(),
            shade(1., 0., SEAM),
        ])
}

/// Marks a picture drawn before there is any real sound to show.
pub(in crate::effect_panel) fn example(frame: Frame) -> Div {
    placed(frame).child(word(t!("Example")))
}

/// Says whether a picture shows an example or what is played.
pub(in crate::effect_panel) fn word(says: &'static str) -> Div {
    div()
        .text_right()
        .text_size(px(11.))
        .text_color(rgb(DIM))
        .child(says)
}

pub(in crate::effect_panel) fn lit_card(frame: Frame, name: Text) -> Stateful<Div> {
    lit(open_card(frame, name))
}

/// A card without a face. `Alive::grounds` names its frame, and its pictures lie between the two.
pub(in crate::effect_panel) fn open_card(frame: Frame, name: Text) -> Stateful<Div> {
    card(frame, name.0).aria_label(name.look_up())
}

pub(in crate::effect_panel) fn lit<E: Styled>(card: E) -> E {
    card.rounded(px(7.)).bg(gradient(CARD)).shadow(vec![
        shade(1., 0., UPPER_LIGHT).inset(),
        shade(1., 1., CARD_SHADOW),
    ])
}

#[derive(Clone, Copy)]
pub(in crate::effect_panel) enum Way {
    Across,
    /// The same, smaller, where many stand in a row.
    Fine,
    FineUp,
    /// The keyboard draws this dot until somebody holds it.
    Dot,
    Up,
    Both,
    /// To all sides as well, with a round face.
    Round,
}

fn grip_color(held: bool, other_hand: bool, quiet: bool) -> Hsla {
    if held {
        rgb(HELD).into()
    } else if other_hand {
        VIOLET
    } else {
        rgb(if quiet { 0x919899 } else { GRIP }).into()
    }
}

impl Way {
    fn cursor(self) -> CursorStyle {
        match self {
            Self::Across | Self::Fine | Self::Dot => CursorStyle::ResizeLeftRight,
            Self::Up | Self::FineUp => CursorStyle::ResizeUpDown,
            Self::Both | Self::Round => CursorStyle::OpenHand,
        }
    }
}

/// The square around the bars of a grip. Like a bar, which is 5 thick, it has an odd number of points:
/// GPUI rounds each distance to whole pixels, and with one pixel for a point a half would lift the bar
/// from the line that it lies on.
pub(in crate::effect_panel) const AROUND_BARS: f32 = 25.;

/// The bars of a grip, with a dark edge around both of them and, in the hand, a green line around
/// the edge.
fn grip_face(way: Way, color: Hsla, held: bool) -> Div {
    let bars: &[_] = match way {
        Way::Across => &[(5., 16.)],
        Way::Fine => &[(4., 10.)],
        Way::FineUp => &[(10., 4.)],
        Way::Up => &[(16., 5.)],
        Way::Both => &[(5., 16.), (16., 5.)],
        Way::Round => &[(8., 8.)],
        Way::Dot => &[(4., 4.)],
    };
    let layer = |edge: f32, color: Hsla, hover: u32| {
        bars.iter().map(move |&(width, height)| {
            let (width, height) = (width + 2. * edge, height + 2. * edge);
            placed((
                (AROUND_BARS - width) * 0.5,
                (AROUND_BARS - height) * 0.5,
                width,
                height,
            ))
            .rounded_full()
            .bg(color)
            .group_hover("picture-grip", move |s| s.bg(rgb(hover)))
        })
    };
    let line = if held {
        rgb(GREEN).into()
    } else {
        gpui::transparent_black()
    };
    div()
        .relative()
        .flex_none()
        .size(px(AROUND_BARS))
        .children(layer(2.5, line, GREEN))
        .children(layer(1.5, rgb(OUTLINE).into(), OUTLINE))
        .children(layer(0., color, HELD))
}

/// The name of a grip at `at` that turns these numbers, for `tags::names`.
pub(in crate::effect_panel) fn name(params: &Parameters, at: Pos, ids: &[u16]) -> Name {
    Name {
        at,
        ids: ids.to_vec(),
        says: (ids.iter())
            .map(|&id| (params.name(id).to_owned(), params.says(id)))
            .collect(),
        hand: ids.iter().find_map(|&id| params.hand(id).cloned()),
        is_held: ids.iter().any(|&id| params.holds(id)),
        is_quiet: ids.iter().all(|&id| is_quiet(params, id)),
        side: Side::Right,
        has_grip: true,
        has_leader: true,
        is_needed: false,
        ink: INK,
        handle: None,
        bounds: None,
    }
}

/// The name of something that has no grip, such as a layer of a sound that ends at `at`. A hand
/// pulls the name itself up and down.
pub(in crate::effect_panel) fn name_to_pull(
    params: &Parameters,
    at: Pos,
    id: u16,
    key: String,
) -> Name {
    let pull = Pull::new(key, None, Some((id, WHOLE_RANGE)));
    let tip = grip_tip(params, &pull);
    let face = div()
        .size_full()
        .rounded(px(3.))
        .cursor(Way::Up.cursor())
        .hover(|s| s.bg(rgba(0xffffff18)));
    let handle = params.handle(face, pull.says(tip)).occlude();
    Name {
        handle: Some(handle),
        ..name(params, at, &[id])
    }
    .without_grip()
}

/// What a grip says under the pointer.
fn grip_tip(params: &Parameters, pull: &Pull) -> String {
    let says = |&id: &u16| format!("{} {}", params.whole_name(id), params.says(id));
    let said: Vec<_> = pull.ids().iter().map(says).collect();
    said.join(" · ")
}

/// A grip whose middle is at `at` in the element around it.
pub(in crate::effect_panel) fn grip_at(params: &Parameters, at: Pos, way: Way, pull: Pull) -> Div {
    let (half, whole) = (px(AROUND_BARS / 2.), px(AROUND_BARS));
    let target = (at.x - half, at.y - half, whole, whole);
    grip(params, at, way, pull, target)
}

/// The same grip with its own hit area, where two grips stand close to one another.
pub(in crate::effect_panel) fn grip_on(
    params: &Parameters,
    at: Pos,
    way: Way,
    pull: Pull,
    target: Rect,
) -> Div {
    let place = (
        target.left(),
        target.top(),
        target.size.width,
        target.size.height,
    );
    grip(params, at, way, pull, place)
}

/// The same face, 24 points wide, for something whose number is another one until a hand takes it,
/// such as the border of a slice that is not open.
pub(in crate::effect_panel) fn free_grip(way: Way) -> Div {
    let face = grip_face(way, grip_color(false, false, false), false);
    face.cursor(way.cursor()).group("picture-grip")
}

/// The same for a line in a picture that is so long and begins at `start`. One can pull all of it,
/// 7.5 points to each side, and `at` on it stand the bars. With `Way::Up` it lies, with `Way::Across`
/// it stands.
pub(in crate::effect_panel) fn line_grip(
    params: &Parameters,
    start: Pos,
    length: f32,
    at: Pos,
    way: Way,
    pull: Pull,
) -> Div {
    let half = px(7.5);
    let target = match way {
        Way::Across | Way::Fine => (start.x - half, start.y, 2. * half, px(length)),
        _ => (start.x, start.y - half, px(length), 2. * half),
    };
    grip(params, at, way, pull, target)
}

/// A rail with its own hit area, apart from the bar that stands on it.
pub(in crate::effect_panel) fn grip_rail(params: &Parameters, target: Frame, pull: Pull) -> Div {
    let tip = grip_tip(params, &pull);
    let face = div()
        .size_full()
        .cursor(Way::Up.cursor())
        .group("picture-grip");
    placed(target).child(params.handle(face, pull.says(tip)).occlude())
}

fn grip(
    params: &Parameters,
    at: Pos,
    way: Way,
    pull: Pull,
    (x, y, width, height): (Pixels, Pixels, Pixels, Pixels),
) -> Div {
    let ids = pull.ids();
    let held = ids.iter().any(|&id| params.holds(id));
    let others = ids.iter().any(|&id| params.hand(id).is_some());
    let quiet = ids.iter().all(|&id| is_quiet(params, id));
    let bars = (!matches!(way, Way::Dot) || held || others).then(|| {
        grip_face(way, grip_color(held, others, quiet), held)
            .absolute()
            .left(at.x - px(AROUND_BARS / 2.) - x)
            .top(at.y - px(AROUND_BARS / 2.) - y)
            .when(others, |bars| {
                let key = pull.key();
                bars.debug_selector(move || format!("hand-on-{key}"))
            })
    });
    let face = div()
        .relative()
        .size_full()
        .cursor(way.cursor())
        .group("picture-grip")
        .children(bars);
    let tip = grip_tip(params, &pull);
    let target = div().absolute().left(x).top(y).w(width).h(height);
    let handle = params.handle(face, pull.says(tip));
    target.child(handle.block_mouse_except_scroll())
}

pub(in crate::effect_panel) fn divider() -> Div {
    div().w(px(1.)).h_full().bg(rgba(SEAM))
}

#[derive(Clone, Copy)]
pub(in crate::effect_panel) enum Ring {
    Large,
    Middle,
    Small,
}

impl Ring {
    fn diameter(self) -> f32 {
        match self {
            Self::Large => 74.,
            Self::Middle => 50.,
            Self::Small => 40.,
        }
    }

    fn large(self) -> bool {
        matches!(self, Self::Large)
    }

    fn paint(
        self,
        b: super::Rect,
        zero: Option<f32>,
        [from, unit]: [f32; 2],
        marks: &[(f32, bool)],
        on: bool,
        w: &mut Window,
    ) {
        let large = self.large();
        let line = if large { 4. } else { 3. };
        let radius = (self.diameter() - line) * 0.5;
        let face = radius - if large { 6. } else { 3.5 };
        let at = |u, r| around(b, u, r);
        let mark = |w: &mut Window, u, inner, outer, width, color| {
            path(w, [at(u, inner), at(u, outer)], width, color);
        };
        for &(at, is_long) in marks {
            let (end, width, color) = match is_long {
                true => (9., 1.4, SILVER),
                false => (7., 1., MARK),
            };
            let (inner, outer) = (radius + 5., radius + end);
            mark(w, at, inner, outer, width, rgb(color).into());
        }
        circle(
            w,
            b.center() + point(px(0.), px(2.)),
            face + 1.,
            rgb(DISC).into(),
        );
        for (r, colors) in [(face, RIM), (face - 1.2, FACE)] {
            let disc = super::Rect::centered_at(b.center(), size(px(2. * r), px(2. * r)));
            w.paint_quad(fill(disc, gradient(colors)).corner_radii(px(r)));
        }
        for (from, to, color) in [
            (0., 1., Hsla::from(rgb(SILVER)).opacity(0.38)),
            (from, unit, signal(on, GREEN)),
        ] {
            if from != to {
                path(
                    w,
                    (0..=48).map(|i| at(from + (to - from) * i as f32 / 48., radius)),
                    line,
                    color,
                );
            }
        }
        if let Some(zero) = zero {
            mark(w, zero, radius + 2.5, radius + 6., 1.5, rgb(DIM).into());
        }
        mark(
            w,
            unit,
            face * 0.4,
            face - 1.,
            if large { 3. } else { 2. },
            rgb(INK).into(),
        );
    }
}

/// The marks around a large ring, and which of them are long: one for each entry of a list, else 31.
/// The one at the top is short where an arc begins beside it, so that it does not look like zero.
fn marks(p: &Parameter, zero: Option<f32>) -> Vec<(f32, bool)> {
    let (count, long) = match p.items() {
        Some(items) => (items.len(), 1),
        None => (31, 5),
    };
    let last = count.saturating_sub(1).max(1) as f32;
    let is_zero_beside = zero.is_some_and(|zero| (zero - 0.5).abs() > 0.01);
    (0..count)
        .map(|n| {
            let at = n as f32 / last;
            (at, n % long == 0 && !(is_zero_beside && at == 0.5))
        })
        .collect()
}

/// Where the arc of a knob begins, if not at its left end: a number that goes both ways from zero
/// begins there. A level begins at the left, because it is an amount and only its scale has a zero.
fn arc_start(p: &Parameter, is_level: bool) -> Option<f32> {
    match p.kind {
        Kind::Range { min, max, .. } if !is_level && min < 0. && max > 0. => {
            Some(p.to_unit(0.) as f32)
        }
        _ => None,
    }
}

/// The ring of a knob, without its name and its value.
pub(super) fn dial(params: &Parameters, slot: &Slot, on: bool) -> Div {
    let radius = slot.ring.diameter() * 0.5 + 3.;
    let hand = params.hand(slot.id).is_some().then(|| {
        let edge = move |b, (), w: &mut Window, _: &mut App| orbit(w, b, radius, 1.5, VIOLET);
        canvas(|_, _, _| (), edge).absolute().inset_0()
    });
    ring(params, slot, slot.ring.large(), on)
        .children(hand)
        .children(params.place(slot.id))
}

/// The same for a window that says itself where its rings are and who holds them.
pub(in crate::effect_panel) fn ring(
    params: &Parameters,
    slot: &Slot,
    has_marks: bool,
    on: bool,
) -> Div {
    let &Slot { id, ring, .. } = slot;
    let p = params.parameter(id);
    let unit = params.unit(id);
    let turned = params.note(id).is_some_and(|note| note.turned);
    let zero = arc_start(p, slot.is_level).map(|zero| if turned { 1. - zero } else { zero });
    let from = zero.unwrap_or(0.);
    let marks = if has_marks {
        marks(p, zero)
    } else {
        Vec::new()
    };
    div()
        .relative()
        .flex_none()
        .size(px(ring.diameter()))
        .when(is_quiet(params, id), |d| d.opacity(0.45))
        .child(
            canvas(
                |_, _, _| (),
                move |b, (), w, _| ring.paint(b, zero, [from, unit], &marks, on, w),
            )
            .size_full(),
        )
}

pub(in crate::effect_panel) fn knob(params: &Parameters, slot: &Slot, on: bool) -> Div {
    let &Slot { id, ring, .. } = slot;
    let root = centered().relative().size_full();
    if let Some(editor) = params.editor(id) {
        return root.child(editor);
    }
    let quiet = is_quiet(params, id);
    let large = ring.large() || slot.leads;
    let ink = if params.holds(id) {
        signal(on, HELD_TEXT)
    } else {
        rgb(if large && !quiet { LEAD } else { DIM }).into()
    };
    let name = centered()
        .h(px(17.))
        .max_w_full()
        .gap(px(4.))
        .text_size(px(if large { 12. } else { 11. }))
        .text_color(ink)
        .when(large, |d| d.font_weight(FontWeight::SEMIBOLD))
        .child(name_in(params, slot))
        .children(automation(params, id, on))
        .children(hand_tag(params, id));
    let dial = centered()
        .w_full()
        .flex_1()
        .pr(px(2. * slot.left))
        .child(dial(params, slot, on));
    let value = centered()
        .h(px(17.))
        .text_size(px(if large { 14. } else { 12. }))
        // On one line with the smaller values beside it.
        .when(large, |d| d.pb(px(2.)))
        .child(value(params, id, on));
    let face = centered()
        .size_full()
        .flex_col()
        .rounded(px(5.))
        .cursor(CursorStyle::ResizeUpDown)
        .child(name)
        .child(dial)
        .child(value);
    root.child(params.ring_knob(face, id))
}

pub(super) fn drawn_name(params: &Parameters, id: u16) -> Div {
    named_as(id, params.name(id))
}

/// The same for a knob, whose place can have a shorter name.
pub(super) fn name_in(params: &Parameters, slot: &Slot) -> Div {
    let name = slot.short.unwrap_or_else(|| params.name(slot.id));
    named_as(slot.id, name)
}

fn named_as(id: u16, name: &'static str) -> Div {
    div()
        .min_w_0()
        .truncate()
        .debug_selector(move || format!("name-{id}"))
        .child(name)
}

/// How wide a knob with its name is where a button stands beside it.
const DIAL: f32 = 90.;

/// A knob in a row: its share of the row and what stands beside its ring.
pub(in crate::effect_panel) struct Slot {
    pub(super) id: u16,
    ring: Ring,
    is_level: bool,
    leads: bool,
    width: Option<f32>,
    left: f32,
    short: Option<&'static str>,
    beside: Vec<AnyElement>,
}

impl Slot {
    pub fn new(id: u16, ring: Ring) -> Self {
        Self {
            id,
            ring,
            is_level: false,
            leads: false,
            width: None,
            left: 0.,
            short: None,
            beside: Vec::new(),
        }
    }

    /// An amount of sound, such as the level of a drum: its arc fills from the left end.
    pub fn level(mut self) -> Self {
        self.is_level = true;
        self
    }

    /// One of the main knobs, also where the window has no room for a large ring.
    pub fn leads(mut self) -> Self {
        self.leads = true;
        self
    }

    pub fn wide(mut self, points: f32) -> Self {
        self.width = Some(points);
        self
    }

    /// Its ring stands so far left of the middle, and the button at the right end. The name and
    /// the value get the whole slot, for a long one such as "1/16 D 187.5 ms".
    pub fn ring_left(mut self, points: f32) -> Self {
        self.left = points;
        self
    }

    /// What stands beside a ring that has no room for the whole name. The pointer and a reader
    /// still learn that one.
    pub fn short(mut self, name: &'static str) -> Self {
        self.short = Some(name);
        self
    }

    pub fn beside(mut self, element: impl IntoElement) -> Self {
        self.beside.push(element.into_any_element());
        self
    }
}

impl From<(u16, Ring)> for Slot {
    fn from((id, ring): (u16, Ring)) -> Self {
        Self::new(id, ring)
    }
}

/// A card that has nothing but knobs.
pub(in crate::effect_panel) fn knob_row(
    frame: Frame,
    name: Text,
    params: &Parameters,
    on: bool,
    slots: impl IntoIterator<Item: Into<Slot>>,
) -> Stateful<Div> {
    lit_card(frame, name).child(knobs(params, on, slots))
}

/// The same with its name in the first 80 points, such as that of a drum.
pub(in crate::effect_panel) fn named_knob_row(
    frame: Frame,
    name: Text,
    params: &Parameters,
    on: bool,
    slots: impl IntoIterator<Item: Into<Slot>>,
) -> Stateful<Div> {
    knob_row_behind(80., frame, name, params, on, slots)
}

/// The same with a short name in so many points, where five knobs need the room.
pub(in crate::effect_panel) fn knob_row_behind(
    wide: f32,
    frame: Frame,
    name: Text,
    params: &Parameters,
    on: bool,
    slots: impl IntoIterator<Item: Into<Slot>>,
) -> Stateful<Div> {
    let lead = centered()
        .relative()
        .w(px(wide))
        .h_full()
        .flex_none()
        .px(px(8.))
        .child(heading(name.look_up()).min_w_0().truncate())
        .child(line_before().left(px(wide - 1.)));
    lit_card(frame, name)
        .flex()
        .child(lead)
        .child(knobs(params, on, slots).flex_1().min_w_0())
}

/// A line at the left end of a slot, as high as the rings.
fn line_before() -> Div {
    div()
        .absolute()
        .left_0()
        .top(gpui::relative(0.22))
        .h(gpui::relative(0.56))
        .child(divider())
}

/// Knobs beside each other over the whole element around them. A card that has a picture too is an
/// `open_card` with these in it.
pub(in crate::effect_panel) fn knobs(
    params: &Parameters,
    on: bool,
    slots: impl IntoIterator<Item: Into<Slot>>,
) -> Div {
    let mut previous = None::<Ring>;
    div()
        .size_full()
        .flex()
        .items_center()
        .children(slots.into_iter().map(|slot| {
            let slot = slot.into();
            let ring = slot.ring;
            let divider_before = previous
                .replace(ring)
                .is_some_and(|prior| !(prior.large() && ring.large()));
            let dial = knob(params, &slot, on);
            cell(slot, dial).when(divider_before, |d| d.child(line_before()))
        }))
}

/// The share of a knob in a row, with what stands beside its ring.
pub(super) fn cell(slot: Slot, dial: Div) -> Div {
    let Slot {
        ring,
        width,
        left,
        beside,
        ..
    } = slot;
    let cell = centered().relative().min_w_0().h_full();
    let cell = match width {
        Some(w) => cell.w(px(w)).flex_none(),
        None => cell.flex_1(),
    };
    if beside.is_empty() {
        return cell.child(dial);
    }
    let buttons = div().flex_none().flex().flex_col().gap(px(4.)).occlude();
    if left > 0. {
        let end = centered().absolute().top_0().bottom_0().right(px(8.));
        return cell.child(dial).child(end.child(buttons.children(beside)));
    }
    // The dial keeps room for its name. What the eye sees is centered: the ring, the gap and the
    // buttons.
    let edge = (DIAL - ring.diameter()) * 0.5;
    let gap = if ring.large() { 18. } else { 9. };
    let dial = div().flex_none().w(px(DIAL)).h_full().child(dial);
    cell.child(dial.ml(px(-edge)).mr(px(gap - edge)))
        .child(buttons.children(beside))
}

pub(in crate::effect_panel) fn detail_card(
    frame: Frame,
    name: Text,
    art: gpui::Canvas<()>,
    params: &Parameters,
    ids: &[u16],
) -> Stateful<Div> {
    lit_card(frame, name)
        .p(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .w(px(116.))
                .flex_none()
                .child(heading(name.look_up()))
                .child(
                    div()
                        .h(px(36.))
                        .rounded(px(5.))
                        .bg(rgb(STAGE_OFF[1]))
                        .child(art.size_full()),
                ),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .gap(px(4.))
                .children(ids.chunks(2).map(|ids| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .children(ids.iter().map(|&id| datum(params, id)))
                })),
        )
}

/// The dark ground of a small picture on a card, as its first shape.
pub(in crate::effect_panel) fn ground(b: super::Rect) -> Option<Shape> {
    rounded(b, px(5.), rgb(STAGE_OFF[1]))
}

pub(in crate::effect_panel) fn datum(params: &Parameters, id: u16) -> Div {
    edited(params, id, datum_face(params, id, [6., 4.], 0.))
}

/// The same where a row of them has little room.
pub(in crate::effect_panel) fn narrow_datum(params: &Parameters, id: u16) -> Div {
    edited(params, id, datum_face(params, id, [4., 2.], 0.))
}

/// A field whose picture supplies its face. Leave room for the picture below its words.
pub(in crate::effect_panel) fn datum_over_picture(params: &Parameters, id: u16, foot: f32) -> Div {
    let face = datum_face(params, id, [6., 4.], foot);
    let face = face.bg(rgba(0)).pb(px(foot));
    edited_with_hover(params, id, face, rgba(0xffffff0d).into())
}

pub(in crate::effect_panel) fn datum_ground(b: super::Rect, quiet: bool) -> Option<Shape> {
    rounded(b, px(5.), field_color(DATUM, quiet))
}

fn datum_face(params: &Parameters, id: u16, [inset, gap]: [f32; 2], foot: f32) -> Div {
    let p = params.parameter(id);
    let quiet = is_quiet(params, id);
    field(DATUM, inset, quiet)
        .gap(px(gap))
        .children(params.place(id))
        .justify_between()
        .when(matches!(p.kind, Kind::Range { .. }), |d| {
            d.cursor(CursorStyle::ResizeUpDown)
        })
        .child(
            div()
                .flex()
                .items_center()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .text_color(rgb(DIM))
                .child(drawn_name(params, id))
                .children(automation(params, id, true)),
        )
        .children(params.hand_over_corner(id, 8. + foot / 2.))
        .child(value(params, id, true))
        .children(triangle(params, id))
}

/// The sign of a field that opens a list.
fn triangle(params: &Parameters, id: u16) -> Option<Svg> {
    params.parameter(id).items()?;
    let color = field_color(INK, is_quiet(params, id));
    Some(icon(Icon::TriangleDown, 11., color))
}

pub(in crate::effect_panel) fn choice(params: &Parameters, id: u16) -> Div {
    let under = automation(params, id, true);
    let face = chosen(params, id, 10., under);
    edited(params, id, face.children(params.place(id)))
}

/// The same for the Wave Synth, which opens its lists in the middle of the window and so needs no
/// place of the field.
pub(in crate::effect_panel) fn choice_without_place(params: &Parameters, id: u16) -> Div {
    let under = automation(params, id, true);
    edited(params, id, chosen(params, id, 10., under))
}

/// The sign, the name and the triangle side by side.
fn chosen(params: &Parameters, id: u16, inset: f32, under: impl IntoIterator<Item = Div>) -> Div {
    choice_face(params, id, inset, under)
        .children(params.sign(id).map(|sign| sign.flex_none()))
        .child(value(params, id, true))
        .children(triangle(params, id))
}

/// A stage choice whose contents set its width. Its automation can belong to another set.
pub(in crate::effect_panel) fn compact_choice(
    params: &Parameters,
    id: u16,
    dot: Option<Div>,
) -> Div {
    let dot = dot.map(|dot| dot.absolute().left(px(1.)).top(px(3.)));
    let edge = other_edge(params.hand(id).is_some());
    let face = chosen(params, id, 6., dot.into_iter().chain(edge))
        .children(params.place(id))
        .w_auto()
        .flex_none()
        .whitespace_nowrap();
    edited(params, id, face).w_auto().flex_none()
}

/// A number alone in its field, whose name stands beside it.
pub(in crate::effect_panel) fn number(params: &Parameters, id: u16) -> Div {
    let face = field(DATUM, 4., is_quiet(params, id))
        .cursor(CursorStyle::ResizeUpDown)
        .children(params.place(id))
        .children(readout(params, id));
    edited(params, id, face)
}

/// The same face for a value supplied by the song.
pub(in crate::effect_panel) fn choice_text(text: impl Into<SharedString>) -> Div {
    field(FIELD, 6., false)
        .shadow(vec![shade(1., 0., UPPER_LIGHT).inset()])
        .w_auto()
        .h(px(24.))
        .flex_none()
        .whitespace_nowrap()
        .cursor_default()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(DIM))
        .child(text.into())
}

fn other_edge(held: bool) -> Option<Div> {
    held.then(|| {
        div()
            .absolute()
            .inset_0()
            .rounded(px(5.))
            .border(px(1.))
            .border_color(VIOLET)
    })
}

/// The same with room to spare: the sign and the name begin at the left, and the triangle stands at
/// the right.
pub(in crate::effect_panel) fn wide_choice(params: &Parameters, id: u16) -> Div {
    let face = choice_face(params, id, 7., None)
        .children(params.place(id))
        .children(params.sign(id).map(|sign| sign.flex_none()))
        .child(value(params, id, true).flex_1().min_w_0())
        .children(automation(params, id, true))
        .children(triangle(params, id).map(|sign| sign.flex_none()));
    edited(params, id, face)
}

/// The name of somebody else stands over `under`.
fn choice_face(
    params: &Parameters,
    id: u16,
    inset: f32,
    under: impl IntoIterator<Item = Div>,
) -> Div {
    field(FIELD, inset, is_quiet(params, id))
        .shadow(vec![shade(1., 0., UPPER_LIGHT).inset()])
        .children(under)
        .children(hand_on_corner(params, id))
}

/// The same for a choice that is no parameter, such as the scale of a picture. `choose` gets the
/// number of the item. `now` is the name in the field, and `also` stands dim behind it, such as how
/// many there are.
pub(in crate::effect_panel) fn own_choice(
    panel: &Panel,
    key: &'static str,
    name: Text,
    items: Vec<SharedString>,
    (chosen, now, also): (usize, SharedString, Option<SharedString>),
    choose: impl Fn(&mut Panel, usize, &mut Context<Panel>) + 'static,
    cx: &Context<Panel>,
) -> Div {
    own_choice_named(
        panel,
        key,
        name.look_up(),
        items,
        (chosen, now, also),
        choose,
        cx,
    )
}

/// The same for a name that has its own context in the catalogue.
pub(in crate::effect_panel) fn own_choice_named(
    panel: &Panel,
    key: &'static str,
    name: &'static str,
    items: Vec<SharedString>,
    (chosen, now, also): (usize, SharedString, Option<SharedString>),
    choose: impl Fn(&mut Panel, usize, &mut Context<Panel>) + 'static,
    cx: &Context<Panel>,
) -> Div {
    let face = field(FIELD, 10., false)
        .justify_between()
        .shadow(vec![shade(1., 0., UPPER_LIGHT).inset()])
        .hover(|s| s.bg(rgb(HOVER)))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(now.clone()),
        )
        .children(also.map(|also| div().flex_none().text_color(rgb(DIM)).child(also)))
        .child(icon(Icon::TriangleDown, 11., rgb(INK).into()).flex_none());
    // A long name ends in three dots in the field.
    let face = named(face, key.into(), name)
        .tooltip(tip(now.to_string()))
        .aria_value(now);
    let view = cx.weak_entity();
    let list = List {
        items,
        chosen: Some(chosen),
        lines: Lines::Names,
        choose: Rc::new(move |item, cx| {
            view.update(cx, |panel, cx| choose(panel, item, cx)).ok();
        }),
    };
    let params = panel.parameters.read(cx);
    let face = params.stop_list(face, key, cx, move |_| list.clone());
    div().w_full().h(px(24.)).child(face)
}

pub(in crate::effect_panel) fn is_quiet(params: &Parameters, id: u16) -> bool {
    params.note(id).is_some_and(|note| note.quiet.is_some())
}

fn field_color(color: u32, quiet: bool) -> Hsla {
    Hsla::from(rgb(color)).opacity(if quiet { 0.45 } else { 1. })
}

pub(in crate::effect_panel) fn automation(params: &Parameters, id: u16, on: bool) -> Option<Div> {
    params.dot(id).map(|d| d.flex_none().bg(signal(on, GOLD)))
}

pub(in crate::effect_panel) fn hand_tag(params: &Parameters, id: u16) -> Option<Div> {
    params.hand_tag(id)
}

/// On the button of something that is closed: somebody else is in there.
pub(in crate::effect_panel) fn hand_dot() -> Div {
    let dot = div().debug_selector(|| "hand-dot".into());
    dot.flex_none().size(px(6.)).rounded_full().bg(VIOLET)
}

/// The same for a screen reader, which does not see the dot.
pub(in crate::effect_panel) fn say_hand(button: Stateful<Div>, has_hand: bool) -> Stateful<Div> {
    button.when(has_hand, |button| {
        button.aria_description(t!("Somebody else is in there"))
    })
}

/// The name for a field or a button, which has no room for one more: over its upper corner.
fn hand_on_corner(params: &Parameters, id: u16) -> Option<Div> {
    // A window with frames has the name on them.
    let own = || params.hand_over_corner(id, 8.);
    (!params.has_frames()).then(own).flatten()
}

fn field(background: u32, inset: f32, quiet: bool) -> Div {
    centered()
        .relative()
        .size_full()
        .rounded(px(5.))
        .bg(field_color(background, quiet))
        .gap(px(4.))
        .px(px(inset))
        .text_size(px(11.))
        .cursor_pointer()
}

pub(in crate::effect_panel) fn value(params: &Parameters, id: u16, on: bool) -> Div {
    let also = params.note(id).and_then(|note| note.also.clone());
    let value = div()
        .flex_none()
        .font_weight(FontWeight::SEMIBOLD)
        .when(is_quiet(params, id), |d| d.text_color(rgb(DIM)))
        .when(params.holds(id), |d| d.text_color(signal(on, HELD_TEXT)))
        .child(params.says(id));
    let Some(also) = also else { return value };
    let also = div()
        .text_size(px(11.))
        .text_color(rgb(DIM))
        .debug_selector(move || format!("also-{id}"))
        .child(also);
    let both = div().flex_none().flex().items_baseline().gap(px(6.));
    both.child(value).child(also)
}

/// A button that is green while its switch is on. It is as wide as its name unless it is told
/// otherwise.
pub(in crate::effect_panel) fn switch(params: &Parameters, id: u16, name: Text) -> Stateful<Div> {
    switch_with(params, id, None, name)
}

/// The same with a sign before its name.
pub(in crate::effect_panel) fn switch_with(
    params: &Parameters,
    id: u16,
    shape: Option<Icon>,
    name: Text,
) -> Stateful<Div> {
    switch_named(params, id, shape, name.look_up()).children(params.place(id))
}

/// The same with the name that the number has in the song, for the Wave Synth, which needs no place
/// of it.
pub(in crate::effect_panel) fn own_switch(params: &Parameters, id: u16) -> Stateful<Div> {
    switch_named(params, id, None, params.name(id))
}

fn switch_named(
    params: &Parameters,
    id: u16,
    shape: Option<Icon>,
    name: &'static str,
) -> Stateful<Div> {
    let is_lit = params.value(id) != 0.;
    let quiet = is_quiet(params, id);
    let (face, ink) = button_of(params, is_lit, quiet);
    let color = field_color(ink, quiet);
    let also = params.note(id).and_then(|note| note.also.clone());
    let face = face
        .children(shape.map(|shape| icon(shape, 16., color)))
        .child(name)
        .children(also.map(|also| {
            div()
                .debug_selector(move || format!("also-{id}"))
                .font_features(crate::widgets::even_digits())
                .child(also)
        }))
        .children(automation(params, id, true))
        .children(hand_on_corner(params, id));
    params.knob(face, id)
}

/// Gives a seed another number, as one step. It stands beside the field of the seed.
pub(in crate::effect_panel) fn die(panel: &Panel, id: u16, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let quiet = is_quiet(params, id);
    let face = button(false, quiet)
        .px_0()
        .child(icon(Icon::Die, 17., field_color(INK, quiet)));
    let key = format!("die-{id}");
    let face = named(face, key.clone(), t!("New Seed")).tooltip(tip(t!("New Seed")));
    let target = panel.parameters.downgrade();
    let throw = move |_, _: &mut Window, cx: &mut App| {
        let clock = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        // A Mac counts whole microseconds.
        let clock = clock.map_or(0, |time| time.as_micros());
        let throw = |params: &mut Parameters, cx: &mut Context<Parameters>| {
            let seed = another(params.parameter(id), params.value(id), clock);
            params.set(vec![(id, seed)], cx);
        };
        target.update(cx, throw).ok();
    };
    let die = params.stop_button(face, &key, cx, throw);
    div().flex_none().size(px(24.)).child(die)
}

/// One of the whole numbers of a parameter, but not the one that it has now.
fn another(p: &Parameter, now: f64, clock: u128) -> f64 {
    let Kind::Range { min, max, .. } = p.kind else {
        return now;
    };
    let number = min + (clock % (max - min) as u128) as f64;
    if number < now { number } else { number + 1. }
}

/// The items of a choice as buttons side by side; the chosen one is green.
pub(in crate::effect_panel) fn tabs(params: &Parameters, id: u16) -> Div {
    tabs_of(params, id, usize::MAX, 4., |face, tab| {
        face.flex_1().child(tab.label)
    })
}

/// The same, each as wide as its word. Nobody can choose those from `count` on, and one sees them
/// only while they are chosen, such as Custom.
pub(in crate::effect_panel) fn tabs_to_choose(params: &Parameters, id: u16, count: usize) -> Div {
    tabs_of(params, id, count, 4., |face, tab| {
        face.flex_none().px(px(9.)).child(tab.label)
    })
}

/// The same with a sign in the place of a name, such as the curve of a filter. The pointer and a
/// reader learn the name.
pub(in crate::effect_panel) fn sign_tabs(
    params: &Parameters,
    id: u16,
    signs: &[Option<Icon>],
) -> Div {
    let quiet = is_quiet(params, id);
    tabs_of(params, id, usize::MAX, 4., |face, tab| {
        let face = face.flex_1().px_0();
        let Some(sign) = signs[tab.item] else {
            return face.child(tab.label);
        };
        let over = div().absolute().inset_0().id((tab.label, usize::from(id)));
        face.child(icon(sign, 16., field_color(tab.ink, quiet)))
            .child(over.tooltip(tip(tab.label)))
    })
}

/// Tabs for short names in a small space.
pub(in crate::effect_panel) fn compact_tabs(params: &Parameters, id: u16) -> Div {
    tabs_of(params, id, usize::MAX, 4., |face, tab| {
        face.flex_1().px(px(5.)).child(tab.label)
    })
}

/// The same for many short items, such as numbers. Each is 24 wide, and they are two apart.
pub(in crate::effect_panel) fn narrow_tabs(params: &Parameters, id: u16) -> Div {
    tabs_of(params, id, usize::MAX, 2., |face, tab| {
        face.w(px(24.)).px_0().child(tab.label)
    })
}

/// A row of taller tabs, with a small picture over each word.
pub(in crate::effect_panel) fn pictured_tabs(
    params: &Parameters,
    id: u16,
    picture: impl Fn(usize, Hsla) -> gpui::Canvas<()>,
) -> Div {
    tabs_of(params, id, usize::MAX, 4., |face, tab| {
        let picture = picture(tab.item, rgb(tab.ink).into());
        face.w(px(90.))
            .h(px(44.))
            .px_0()
            .flex_col()
            .gap(px(3.))
            .child(picture.w(px(34.)).h(px(15.)))
            .child(tab.label)
    })
}

struct Tab {
    item: usize,
    label: &'static str,
    ink: u32,
}

fn tabs_of(
    params: &Parameters,
    id: u16,
    count: usize,
    gap: f32,
    face: impl Fn(Div, Tab) -> Div,
) -> Div {
    let quiet = is_quiet(params, id);
    let frame = div()
        .relative()
        .flex()
        .gap(px(gap))
        .children(params.place(id));
    params
        .each_item_of(frame, id, count, |item, label, is_lit| {
            let dot = automation(params, id, !params.is_off()).filter(|_| is_lit);
            let (button, ink) = button_of(params, is_lit, quiet);
            face(button, Tab { item, label, ink }).children(dot)
        })
        .children(hand_on_corner(params, id))
}

/// The same for a switch that lets one hear something else than the sound, such as the detector:
/// gold while it is on, as its notice.
pub(in crate::effect_panel) fn monitor(
    params: &Parameters,
    id: u16,
    shape: Option<Icon>,
    name: Text,
) -> Stateful<Div> {
    let (is_on, quiet) = (params.value(id) != 0., is_quiet(params, id));
    let name = name.look_up();
    let face = match is_on && params.is_off() {
        true => signed(button_of(params, true, quiet), quiet, shape, name),
        false => monitor_face(is_on, quiet, shape, name),
    };
    let face = face
        .gap(px(6.))
        .children(params.place(id))
        .children(automation(params, id, true))
        .children(hand_on_corner(params, id));
    params.knob(face, id)
}

pub(in crate::effect_panel) fn monitor_face(
    on: bool,
    quiet: bool,
    shape: Option<Icon>,
    name: &'static str,
) -> Div {
    let face = if on {
        (gold(quiet), NOTICE_INK)
    } else {
        (button(false, quiet), INK)
    };
    signed(face, quiet, shape, name)
}

fn signed((face, ink): (Div, u32), quiet: bool, shape: Option<Icon>, name: &'static str) -> Div {
    face.children(shape.map(|shape| icon(shape, 14., field_color(ink, quiet))))
        .child(name)
}

/// A button that does something once and is no number, such as Reset. It fills the width around it.
pub(in crate::effect_panel) fn action(
    panel: &Panel,
    key: &'static str,
    name: Text,
    is_quiet: bool,
    press: impl Fn(&mut Panel, &mut Context<Panel>) + 'static,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    action_with(panel, key, name, is_quiet, None, press, cx)
}

/// The same with a sign beside its name.
pub(in crate::effect_panel) fn action_with(
    panel: &Panel,
    key: &'static str,
    name: Text,
    is_quiet: bool,
    shape: Option<Icon>,
    press: impl Fn(&mut Panel, &mut Context<Panel>) + 'static,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    let name = name.look_up();
    let face = monitor_face(false, is_quiet, shape, name);
    let face = named(face, key.into(), name).h(px(24.));
    panel.pressed(face, key, cx, move |panel, _, _, cx| press(panel, cx))
}

/// The same for what an empty page asks for first, in the color of what is lit and with a sign.
pub(in crate::effect_panel) fn first_action(
    panel: &Panel,
    key: &'static str,
    name: Text,
    sign: Icon,
    press: impl Fn(&mut Panel, &mut Context<Panel>) + 'static,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    let name = name.look_up();
    let (face, ink) = button_on(panel.data.bypassed, true, false);
    let face = face.gap(px(6.)).text_size(px(12.));
    let face = face.child(icon(sign, 14., rgb(ink).into())).child(name);
    let face = named(face, key.into(), name).h(px(28.));
    panel.pressed(face, key, cx, move |panel, _, _, cx| press(panel, cx))
}

/// The same button while that takes its time. `says` stands in it, and a click ends it.
pub(in crate::effect_panel) fn running(
    panel: &Panel,
    key: &'static str,
    name: Text,
    says: SharedString,
    end: impl Fn(&mut Panel, &mut Context<Panel>) + 'static,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    let name = name.look_up();
    // Who hears the window must know, too, how far it is.
    let all = format!("{name}, {says}");
    let (face, _) = button_on(panel.data.bypassed, true, false);
    let face = named(face.child(says), key.into(), name).h(px(24.));
    let face = face.aria_label(all);
    panel.pressed(face, key, cx, move |panel, _, _, cx| end(panel, cx))
}

/// How a device does that listens to the song, or why it has set nothing. A click ends that. A
/// reason takes the width around it and as many lines as it needs, so draw it after what may lie
/// below.
pub(in crate::effect_panel) fn message(
    panel: &Panel,
    listening: &Listening,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    let key = "listening";
    let cross = |ink: u32| icon(Icon::Close, 14., rgb(ink).into());
    let face = match listening {
        Listening::Heard(n, all) => {
            let says: SharedString = t!("Listening {n} / {all} s", n, all).into();
            let words = div().whitespace_nowrap().child(says.clone());
            let (face, ink) = button_on(panel.data.bypassed, true, false);
            let face = face.child(words).child(cross(ink));
            named(face, key.into(), says).w_auto().h(px(24.))
        }
        Listening::Failed(why) => {
            let says: SharedString = why.clone().into();
            let words = div().flex_1().min_w_0().line_height(px(16.));
            let words = words.child(says.clone());
            let face = button(false, false).child(words).child(cross(INK));
            named(face, key.into(), says).w_full().h_auto().py(px(4.))
        }
    };
    let slot = panel.data.slot;
    let end = move |_: &mut Panel, _, _: &mut Window, cx: &mut Context<Panel>| {
        cx.emit(PanelEvent::StopListening { slot });
    };
    let face = face.gap(px(6.)).tooltip(tip(t!("Click to end")));
    let face = face.occlude();
    panel.pressed(face, key, cx, end)
}

/// Says in the preset row that one hears something else than the sound. All of it, not only its
/// cross, calls `end`. As the first in the stage it is the first stop behind the presets.
pub(in crate::effect_panel) fn notice(
    panel: &Panel,
    key: &'static str,
    says: SharedString,
    end: impl Fn(&mut Panel, &mut Context<Panel>) + 'static,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    let ink: Hsla = rgb(NOTICE_INK).into();
    let face = gold(false)
        .gap(px(6.))
        .child(icon(Icon::Headphones, 14., ink))
        .child(div().whitespace_nowrap().child(says.clone()))
        .child(icon(Icon::Close, 14., ink));
    let face = named(face, key.into(), says)
        .w_auto()
        .h(px(24.))
        .tooltip(tip(t!("Click to end")));
    panel.pressed(face, key, cx, move |panel, _, _, cx| end(panel, cx))
}

fn button_ink(is_lit: bool, quiet: bool) -> u32 {
    match (quiet, is_lit) {
        (true, _) => DIM,
        (_, true) => LIT,
        (_, false) => INK,
    }
}

/// A button without its words, for a place that has its own size and its own text.
pub(in crate::effect_panel) fn plain_button(is_off: bool, is_lit: bool) -> Div {
    pressable(button_colors(is_off, is_lit, false), false)
}

/// The same where a press does nothing now.
pub(in crate::effect_panel) fn closed_button() -> Div {
    pressable([INK, FIELD, FIELD], false)
        .opacity(0.45)
        .cursor_default()
}

/// The light on the upper edge of what one can press.
pub(in crate::effect_panel) fn raised<E: Styled>(face: E) -> E {
    face.shadow(vec![shade(1., 0., UPPER_LIGHT).inset()])
}

fn button(is_lit: bool, quiet: bool) -> Div {
    button_on(false, is_lit, quiet).0
}

/// The same for a number of the device, which has no green while the device is off. Returns the
/// color of its words, too.
fn button_of(params: &Parameters, is_lit: bool, quiet: bool) -> (Div, u32) {
    button_on(params.is_off(), is_lit, quiet)
}

fn button_on(is_off: bool, is_lit: bool, quiet: bool) -> (Div, u32) {
    let colors = button_colors(is_off, is_lit, quiet);
    (push_button(colors, quiet), colors[0])
}

/// Of the words, behind them, and the same under the pointer.
fn button_colors(is_off: bool, is_lit: bool, quiet: bool) -> [u32; 3] {
    let ink = button_ink(is_lit, quiet);
    match (is_lit, is_off) {
        (true, true) => [if quiet { ink } else { GREY }, LIT_OFF, LIT_OFF],
        (true, false) => [ink, LIT_FIELD, LIT_FIELD],
        (false, _) => [ink, FIELD, HOVER],
    }
}

fn gold(quiet: bool) -> Div {
    push_button([NOTICE_INK, NOTICE, NOTICE_HOVER], quiet)
}

fn push_button(colors: [u32; 3], quiet: bool) -> Div {
    pressable(colors, quiet)
        .gap(px(4.))
        .px(px(10.))
        .text_size(px(11.))
        .h(px(24.))
        .flex_none()
        .font_weight(FontWeight::SEMIBOLD)
}

fn pressable([ink, background, hover]: [u32; 3], quiet: bool) -> Div {
    raised(centered())
        .relative()
        .rounded(px(5.))
        .bg(field_color(background, quiet))
        .cursor_pointer()
        .text_color(rgb(ink))
        .hover(move |s| s.bg(field_color(hover, quiet)))
}

fn edited(params: &Parameters, id: u16, face: Div) -> Div {
    let hover = field_color(HOVER, is_quiet(params, id));
    edited_with_hover(params, id, face, hover)
}

fn edited_with_hover(params: &Parameters, id: u16, face: Div, hover: Hsla) -> Div {
    let root = centered().w_full().h(px(24.));
    match params.editor(id) {
        Some(editor) => root.child(editor),
        None => root.child(params.knob(face, id).hover(move |s| s.bg(hover))),
    }
}

/// A field that gives each of its numbers a turn and a stop of its own. One of them can be a list.
pub(in crate::effect_panel) fn double(
    params: &Parameters,
    name: Text,
    ids: &[u16],
    inset: f32,
) -> Div {
    let quiet = ids.iter().all(|&id| is_quiet(params, id));
    field(DATUM, 0., quiet)
        .h(px(24.))
        .gap_0()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pl(px(inset))
                .truncate()
                .text_color(rgb(DIM))
                .child(name.look_up()),
        )
        .children(ids.iter().enumerate().map(|(index, &id)| {
            // A name of its own, such as "Release" for "Ducking Release".
            let name = params.note(id).and_then(|note| note.name);
            let name = name.map(|_| drawn_name(params, id).text_color(rgb(DIM)));
            let is_last = index + 1 == ids.len();
            let face = half(params, id)
                .when(is_last, |face| face.pr(px(inset)))
                .children(name)
                .children(readout(params, id));
            centered()
                .h_full()
                .flex_none()
                .when(index != 0, |d| d.child(divider().h(gpui::relative(0.56))))
                .child(edited_half(params, id, face))
        }))
}

/// One of the numbers of [`shares`].
#[derive(Clone, Copy)]
pub(in crate::effect_panel) struct Share {
    pub id: u16,
    /// In points. All of them together are as wide as the field.
    pub width: f32,
    /// Its name stands at the left and its value at the right. Else the value stands in the middle.
    pub has_name: bool,
}

/// A field whose numbers keep their shares of it, so that the line between them and what stands
/// beside it stay where they are while a number changes. The name belongs to the first number and
/// turns it, too.
pub(in crate::effect_panel) fn shares<const N: usize>(
    params: &Parameters,
    shares: [Share; N],
    inset: f32,
) -> Div {
    let quiet = shares.iter().all(|share| is_quiet(params, share.id));
    let parts = (0..).zip(shares).map(|(n, share)| {
        let Share {
            id,
            width,
            has_name,
        } = share;
        let name = has_name.then(|| {
            let name = drawn_name(params, id).text_color(rgb(DIM));
            name.flex_1()
        });
        let face = half(params, id)
            .w_full()
            .when(has_name, |face| face.px(px(inset)))
            .children(name)
            .children(readout(params, id));
        let line = divider().absolute().left_0().top(gpui::relative(0.22));
        div()
            .relative()
            .flex_none()
            .w(px(width))
            .h_full()
            .child(edited_half(params, id, face))
            .when(n > 0, |part| part.child(line.h(gpui::relative(0.56))))
    });
    let parts: Vec<_> = parts.collect();
    field(DATUM, 0., quiet).h(px(24.)).gap_0().children(parts)
}

fn half(params: &Parameters, id: u16) -> Div {
    centered()
        .relative()
        .h_full()
        .px(px(4.))
        .gap(px(4.))
        .rounded(px(5.))
        .cursor(match params.parameter(id).items() {
            Some(_) => CursorStyle::PointingHand,
            None => CursorStyle::ResizeUpDown,
        })
        .children(params.place(id))
}

/// What stands at the right end of a field.
fn readout(params: &Parameters, id: u16) -> impl Iterator<Item = AnyElement> {
    let parts = [
        automation(params, id, true).map(Div::into_any_element),
        hand_on_corner(params, id).map(Div::into_any_element),
        Some(value(params, id, true).into_any_element()),
        triangle(params, id).map(Svg::into_any_element),
    ];
    parts.into_iter().flatten()
}

fn edited_half(params: &Parameters, id: u16, face: Div) -> Div {
    let part = div().relative().h_full();
    if let Some(editor) = params.editor(id) {
        // Leave room for the same readout while the other numbers keep their places.
        part.child(face.invisible())
            .child(editor.absolute().inset_0().h_full())
    } else {
        let hover = field_color(HOVER, is_quiet(params, id));
        part.child(params.knob(face, id).hover(move |s| s.bg(hover)))
    }
}

/// A list and a number that has a meaning only with some of its entries, such as the kind of a
/// filter and its frequency. At the first entry, Off, the list has the whole field.
pub(in crate::effect_panel) fn list_and_number(
    params: &Parameters,
    name: Text,
    [list, number]: [u16; 2],
    inset: f32,
) -> Div {
    let quiet = is_quiet(params, list);
    let is_off = params.parameter(list).item(params.value(list)) == 0;
    let words = div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_color(rgb(DIM))
        .child(name.look_up());
    let face = half(params, list)
        .w_full()
        .pl(px(inset))
        .child(words)
        .children(readout(params, list));
    field(DATUM, 0., quiet)
        .h(px(24.))
        .gap_0()
        .child(edited_half(params, list, face).flex_1().min_w_0())
        .when(!is_off, |field| {
            let face = half(params, number)
                .pr(px(inset))
                .children(readout(params, number));
            field.child(
                centered()
                    .h_full()
                    .flex_none()
                    .child(divider().h(gpui::relative(0.56)))
                    .child(edited_half(params, number, face)),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect_panel::tests::{center, double as double_click};
    use crate::widgets::parameters::{Note, name_of};
    use gpui::{
        Context, Entity, KeyDownEvent, Keystroke, Modifiers, MouseButton, TestAppContext,
        VisualTestContext,
    };
    use moss_effects::Effect;

    struct Controls(Entity<Parameters>);

    impl Render for Controls {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let p = self.0.read(cx);
            let button = div()
                .w(px(44.))
                .h(px(24.))
                .debug_selector(|| "beside".into());
            let row = knob_row(
                (20., 56., 280., 120.),
                n!("Reverb"),
                p,
                true,
                [
                    Slot::new(2, Ring::Large),
                    Slot::new(3, Ring::Middle).wide(80.),
                    Slot::new(1, Ring::Middle).beside(button),
                ],
            );
            let field = placed((20., 18., 280., 24.)).child(double(p, n!("Tone"), &[5, 6], 7.));
            p.panel(
                div().size_full().child(field).child(row),
                size(px(320.), px(200.)),
            )
        }
    }

    struct Shared(Entity<Parameters>);

    impl Render for Shared {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let p = self.0.read(cx);
            let share = |id, width, has_name| Share {
                id,
                width,
                has_name,
            };
            let field = shares(p, [share(13, 110., true), share(14, 60., false)], 5.);
            let field = placed((20., 18., 170., 24.)).child(field);
            p.panel(div().size_full().child(field), size(px(320.), px(200.)))
        }
    }

    #[gpui::test]
    fn numbers_keep_their_shares_of_a_field_whatever_they_say(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let p = cx.new(|cx| Parameters::new(Effect::Reverb.parameters(), cx));
            cx.observe(&p, |_, _, cx| cx.notify()).detach();
            Shared(p)
        });
        cx.simulate_resize(size(px(320.), px(200.)));
        let halves = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            ["knob-13", "knob-14"].map(|id| cx.debug_bounds(id).unwrap())
        };
        let [amount, hertz] = halves(cx);
        assert_eq!([amount, hertz].map(|b| b.size.width), [px(110.), px(60.)]);
        assert_eq!(hertz.left(), amount.right());
        let p = cx.read(|cx| view.read(cx).0.clone());
        p.update(cx, |p, cx| p.set(vec![(13, 25.), (14, 1000.)], cx));
        assert_eq!(halves(cx), [amount, hertz]);
        // Its name turns the first number.
        let name = cx.debug_bounds("name-13").unwrap();
        assert!(amount.contains(&name.center()) && name.left() < amount.center().x);
        let old = cx.read(|cx| p.read(cx).value(13));
        drag_up(cx, "name-13");
        cx.read(|cx| assert!(p.read(cx).value(13) > old));
    }

    /// The filter of the side chain in the Compressor: Off, Low Cut or High Cut, and its place.
    const FILTER: [u16; 2] = [21, 22];

    struct Lists(Entity<Parameters>);

    impl Render for Lists {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let p = self.0.read(cx);
            let field = placed((20., 18., 280., 24.)).child(double(p, n!("Filter"), &FILTER, 7.));
            p.panel(div().size_full().child(field), size(px(320.), px(200.)))
        }
    }

    #[gpui::test]
    fn a_half_of_a_field_can_be_a_list_that_opens_there(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let p = cx.new(|cx| {
                let mut p = Parameters::new(Effect::Compressor.parameters(), cx);
                p.say_places();
                p
            });
            cx.observe(&p, |_, _, cx| cx.notify()).detach();
            Lists(p)
        });
        cx.simulate_resize(size(px(320.), px(200.)));
        let at = center(cx, "knob-21");
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
        let half = cx.debug_bounds("knob-21").unwrap();
        let list = cx.debug_bounds("options").unwrap();
        assert_eq!(list.top(), half.bottom() + px(4.));
        assert!(list.left() <= half.left() && list.right() >= half.right() - px(8.));
        let at = center(cx, "option-2");
        cx.simulate_click(at, Modifiers::none());
        cx.read(|cx| assert_eq!(view.read(cx).0.read(cx).value(21), 2.));
    }

    #[test]
    fn a_large_ring_has_a_mark_for_each_entry_of_a_list_and_else_31() {
        let all = Effect::Compressor.parameters();
        let of = |id| marks(all.iter().find(|p| p.id == id).unwrap(), None);
        assert_eq!(of(FILTER[0]), [(0., true), (0.5, true), (1., true)]);
        let all = of(FILTER[1]);
        assert_eq!(all.len(), 31);
        assert_eq!(all.iter().filter(|(_, is_long)| *is_long).count(), 7);
        assert_eq!((all[0], all[30]), ((0., true), (1., true)));
    }

    #[test]
    fn the_mark_at_the_top_is_long_unless_zero_lies_beside_it() {
        let top = |effect: Effect| {
            let p = &effect.parameters()[0];
            marks(p, arc_start(p, false))[15]
        };
        assert_eq!(top(Effect::Limiter), (0.5, true), "zero is at the top");
        assert_eq!(top(Effect::Gain), (0.5, false));
        assert_eq!(
            top(Effect::Compressor),
            (0.5, true),
            "it begins at the left"
        );
    }

    #[test]
    fn a_die_never_throws_the_same_number_again_and_can_throw_all_others() {
        let p = moss_effects::Parameter {
            kind: Kind::Range {
                min: 1.,
                mid: 2.,
                max: 4.,
                unit: moss_effects::Unit::Count,
            },
            ..Effect::Gain.parameters()[0]
        };
        for (now, others) in [(1., [2., 3., 4.]), (3., [1., 2., 4.]), (4., [1., 2., 3.])] {
            assert_eq!([9, 10, 11].map(|clock| another(&p, now, clock)), others);
        }
    }

    #[test]
    fn a_level_fills_from_the_left_and_a_gain_from_zero() {
        let parameters = Effect::Gain.parameters();
        let start = |id, is_level| {
            let p = parameters.iter().find(|p| p.id == id).unwrap();
            arc_start(p, is_level)
        };
        assert!(start(0, false).is_some_and(|zero| 0.6 < zero && zero < 0.7));
        assert_eq!(start(1, false), Some(0.5));
        assert_eq!(start(0, true), None);
        assert_eq!(start(2, false), None, "a width has no sides");
    }

    fn controls(cx: &mut TestAppContext) -> (Entity<Parameters>, &mut VisualTestContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let p = cx.new(|cx| {
                let mut p = Parameters::new(Effect::Reverb.parameters(), cx);
                let note = Note {
                    quiet: Some(t!("Bypassed")),
                    says: Some(t!("Off").into()),
                    ..Note::default()
                };
                p.set_notes([(2, note)].into());
                p
            });
            cx.observe(&p, |_, _, cx| cx.notify()).detach();
            Controls(p)
        });
        cx.simulate_resize(gpui::size(px(320.), px(200.)));
        (cx.read(|cx| view.read(cx).0.clone()), cx)
    }

    fn drag_up(cx: &mut VisualTestContext, id: &'static str) {
        let at = center(cx, id);
        let to = at - point(px(0.), px(16.));
        let left = MouseButton::Left;
        let none = Modifiers::none();
        cx.simulate_mouse_down(at, left, none);
        cx.simulate_mouse_move(to, left, none);
        cx.simulate_mouse_up(to, left, none);
    }

    #[gpui::test]
    fn a_quiet_family_knob_still_turns_and_says_why(cx: &mut TestAppContext) {
        let (p, cx) = controls(cx);
        cx.simulate_accessibility_activation();
        let tree = cx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
            w.debug_a11y_tree_json().unwrap()
        });
        assert!(tree.contains(t!("Off")));
        assert!(tree.contains(t!("Bypassed")));
        let before = cx.read(|cx| p.read(cx).value(2));
        drag_up(cx, "knob-2");
        cx.read(|cx| assert!(p.read(cx).value(2) > before));
    }

    #[gpui::test]
    fn a_number_that_says_something_else_has_that_name_for_a_reader_and_in_the_tip(
        cx: &mut TestAppContext,
    ) {
        let (p, cx) = controls(cx);
        cx.update(|_, cx| {
            p.update(cx, |p, cx| {
                let note = Note {
                    whole_name: Some(t!("High Decay")),
                    says: Some("1.5 s".into()),
                    ..Note::default()
                };
                p.set_notes([(1, note)].into());
                cx.notify();
            });
        });
        cx.simulate_accessibility_activation();
        let tree = cx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
            w.debug_a11y_tree_json().unwrap()
        });
        let song = name_of(&Effect::Reverb.parameters()[1]);
        assert!(
            tree.contains(t!("High Decay")) && !tree.contains(song),
            "{tree}"
        );
        let pull = Pull::new("tail".into(), Some((1, 20.)), None);
        let tip = cx.read(|cx| grip_tip(p.read(cx), &pull));
        assert_eq!(tip, format!("{} 1.5 s", t!("High Decay")));
    }

    #[gpui::test]
    fn a_double_field_turns_and_tabs_through_each_number_on_its_own(cx: &mut TestAppContext) {
        let (p, cx) = controls(cx);
        let values =
            |cx: &mut VisualTestContext| cx.read(|cx| [5, 6].map(|id| p.read(cx).value(id)));
        let high = values(cx)[1];
        for expected in [[20., high], [20., 1000.]] {
            cx.update(|w, cx| {
                assert!(Parameters::tab(&[&p], false, w, cx));
                let event = KeyDownEvent {
                    keystroke: Keystroke::parse("home").unwrap(),
                    is_held: false,
                    prefer_character_input: false,
                };
                assert!(p.update(cx, |p, cx| p.key(&event, w, cx)));
            });
            assert_eq!(values(cx), expected);
        }

        let [low, high] = values(cx);
        drag_up(cx, "knob-5");
        let [new_low, same_high] = values(cx);
        assert!(new_low > low);
        assert_eq!(same_high, high);
        drag_up(cx, "knob-6");
        let [same_low, new_high] = values(cx);
        assert_eq!(same_low, new_low);
        assert!(new_high > high);

        double_click(cx, "knob-5");
        assert!(cx.debug_bounds("text-field").is_some());
        assert!(cx.debug_bounds("knob-6").is_some());
        cx.simulate_input("160 Hz");
        cx.simulate_keystrokes("enter");
        assert_eq!(values(cx), [160., new_high]);
    }

    #[gpui::test]
    fn a_fixed_slot_takes_its_width_and_the_others_share_the_rest(cx: &mut TestAppContext) {
        let (_, cx) = controls(cx);
        let [large, fixed, dial, button] =
            ["knob-2", "knob-3", "knob-1", "beside"].map(|id| cx.debug_bounds(id).unwrap());
        assert_eq!([large, fixed].map(|b| b.size.width), [px(100.), px(80.)]);
        // The ring of 50 and the button have 9 between them, and their middle is that of the slot.
        let ring = dial.center().x - px(25.)..dial.center().x + px(25.);
        assert_eq!(button.left() - ring.end, px(9.));
        assert_eq!((ring.start + button.right()) * 0.5, px(250.));
    }

    struct RowAndCard(Entity<Parameters>);

    impl Render for RowAndCard {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let p = self.0.read(cx);
            let slots = |ids: [u16; 2]| ids.map(|id| (id, Ring::Large));
            let row = knob_row((0., 0., 200., 100.), n!("Reverb"), p, true, slots([2, 3]));
            let card = open_card((0., 100., 300., 100.), n!("Tone"));
            let half = placed((0., 0., 200., 100.)).child(knobs(p, true, slots([1, 9])));
            let whole = div().size_full().child(row).child(card.child(half));
            p.panel(whole, size(px(320.), px(200.)))
        }
    }

    #[gpui::test]
    fn knobs_stand_in_a_part_of_a_card_as_in_a_row(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, cx| {
            RowAndCard(cx.new(|cx| Parameters::new(Effect::Reverb.parameters(), cx)))
        });
        let mut at = |id| cx.debug_bounds(id).unwrap();
        for (row, card) in [("knob-2", "knob-1"), ("knob-3", "knob-9")] {
            let below = at(row) + point(px(0.), px(100.));
            assert_eq!(at(card), below);
        }
    }

    #[gpui::test]
    fn a_grip_says_its_names_and_values(cx: &mut TestAppContext) {
        let p = cx.new(|cx| Parameters::new(Effect::Reverb.parameters(), cx));
        cx.read(|cx| {
            let p = p.read(cx);
            let pull = Pull::new("tail".into(), Some((2, 20.)), Some((1, 20.)));
            let first = name_of(p.parameter(2));
            let second = name_of(p.parameter(1));
            let expected = format!("{first} {} · {second} {}", p.says(2), p.says(1));
            assert_eq!(grip_tip(p, &pull), expected);
        });
    }

    #[test]
    fn a_grip_shows_the_hand_or_the_quiet_state() {
        assert_eq!(grip_color(false, false, false), Hsla::from(rgb(GRIP)));
        assert_eq!(grip_color(false, false, true), Hsla::from(rgb(0x919899)));
        assert_eq!(grip_color(false, true, true), VIOLET);
        assert_eq!(grip_color(true, true, true), Hsla::from(rgb(HELD)));
    }
}
