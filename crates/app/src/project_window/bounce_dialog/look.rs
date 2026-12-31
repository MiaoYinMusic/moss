//! How the Bounce window looks: the song in view, and below it what the file is.

use gpui::{
    AccessibleAction, AnyElement, App, BoxShadow, Context, CursorStyle, DismissEvent, Div,
    FontWeight, MouseButton, MouseDownEvent, Role, SharedString, Stateful, Toggled, Window, canvas,
    div, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba,
};
use moss_project_session::{FileKind, FileRate, Format, NamedRange, Normalize, WRITES_M4A};

use super::BounceDialog;
use super::input::{Choice, Drag, Part, Stop};
use crate::project_window::bounce_picture::{self, Picture};
use crate::project_window::bounce_range::{Edge, NAMES, size_text};
use crate::project_window::cards;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::{self, theme};

/// Of the window, unless a language needs more.
const WIDTH: f32 = 592.0;
const MOST_WIDTH: f32 = 620.0;
/// Of a field, if the words are long: room for “401 4 4 240”.
const NARROW: f32 = 87.0;
/// While it asks for a resolution. Its place on the screen is that of a window of this height,
/// so that File Type stays under the pointer when that row goes.
pub const HEIGHT: f32 = HEADER + RANGE + 175.0 + FOOT;
const HEADER: f32 = 48.0;
const RANGE: f32 = 199.0;
const FOOT: f32 = 62.0;
const PICTURE: f32 = 128.0;
const PADDING: f32 = 20.0;
/// Between two buttons of a group.
const GAP: f32 = 3.0;
/// Between the name of a setting and its buttons.
const BESIDE_LABEL: f32 = 18.0;

const LABEL: u32 = 0xc6cacb;
const DIM: u32 = 0xabb0b2;
const RULE: u32 = 0xffffff14;
const LIGHT: u32 = 0xb2e691;

/// What the words of a language leave room for.
pub struct Room {
    pub width: f32,
    /// Of a field with a position.
    field: f32,
    has_icons: bool,
    /// Of the names of the settings.
    label: f32,
}

impl Room {
    pub fn new(window: &Window) -> Self {
        let sum = |texts: &[&str], size| -> f32 {
            let widths = texts.iter().map(|text| width_of(text, size, window));
            widths.sum()
        };
        let words = NAMES.map(|name| name_of(Choice::Range(name)).1);
        // Between the buttons, beside the fields, and between both.
        let gaps = 2.0 * GAP + 3.0 * 8.0 + 5.0 + 12.0;
        let texts = sum(&words, 12.0) + sum(&[t!("Start"), t!("End")], 12.0) + gaps;
        let [with_icons, without] = [true, false].map(|it| texts + 3.0 * beside_name(it));
        let labels = SETTINGS.map(|name| width_of(name.look_up(), 13.0, window));
        let label = labels.into_iter().fold(76.0, f32::max);
        let inside = WIDTH - 2.0 * PADDING;
        match with_icons + 2.0 * 98.0 <= inside {
            true => Self {
                width: WIDTH,
                field: 98.0,
                has_icons: true,
                label,
            },
            false => Self {
                width: (without + 2.0 * NARROW + 2.0 * PADDING).clamp(WIDTH, MOST_WIDTH),
                field: NARROW,
                has_icons: false,
                label,
            },
        }
    }
}

const SETTINGS: [moss_ui_kit::words::Text; 4] = [
    n!("File Type"),
    n!("Resolution"),
    n!("Sample Rate"),
    n!("Normalize"),
];

/// What the button of a range needs beside its name: room at both sides, and that of its icon.
fn beside_name(has_icon: bool) -> f32 {
    if has_icon { 42.0 } else { 20.0 }
}

/// What each button of a setting needs beside its name, if all of them have `inside`: as much room
/// at both sides as the check mark takes on the left. Only long names have to do with less.
pub fn beside_choice(inside: f32, names: &[f32]) -> f32 {
    let gaps = GAP * (names.len() as f32 - 1.0);
    let rest = inside - gaps - names.iter().sum::<f32>();
    (rest / names.len() as f32).clamp(50.0, 62.0)
}

/// As wide as it gets when it is lit, so that nothing moves then.
fn width_of(text: &str, size: f32, window: &Window) -> f32 {
    let mut style = window.text_style();
    style.font_weight = FontWeight::SEMIBOLD;
    let run = style.to_run(text.len());
    let text = SharedString::from(text.to_owned());
    let line = (window.text_system()).shape_line(text, px(size), &[run], None);
    f32::from(line.width).ceil()
}

// ---- its parts -------------------------------------------------------------

fn light(y: f32, color: u32) -> BoxShadow {
    BoxShadow::new(px(0.0), px(y), rgba(color).into())
}

/// The ground of a button as it is, under the pointer and while it is pressed, its text, and the
/// light around its inside.
struct Look {
    grounds: [u32; 3],
    text: u32,
    weight: FontWeight,
    edge: BoxShadow,
}

impl Look {
    fn quiet() -> Self {
        Self {
            grounds: [0x363a3c, 0x44484b, 0x303435],
            text: 0xe8eaea,
            weight: FontWeight::MEDIUM,
            edge: light(1.0, 0xffffff09).inset(),
        }
    }

    /// One of several, with `edge` around it.
    fn lit(edge: u32) -> Self {
        Self {
            grounds: [0x3c5130, 0x455e36, 0x344729],
            text: LIGHT,
            weight: FontWeight::SEMIBOLD,
            edge: light(0.0, edge).spread_radius(px(1.0)).inset(),
        }
    }

    /// It cannot be pressed.
    fn dimmed(ground: u32, text: u32) -> Self {
        Self {
            grounds: [ground; 3],
            text,
            weight: FontWeight::MEDIUM,
            edge: light(0.0, 0),
        }
    }

    fn go() -> Self {
        Self {
            grounds: [0x8cc860, 0xa1d978, 0x79b64d],
            text: 0x111311,
            weight: FontWeight::SEMIBOLD,
            edge: light(1.0, 0xffffff30).inset(),
        }
    }

    fn icon(&self, sign: Icon, size: f32) -> gpui::Svg {
        icon(sign, size, rgb(self.text).into())
    }
}

/// With something in its middle, which `label` says for scripts and VoiceOver.
fn button(
    id: &'static str,
    label: &'static str,
    look: Look,
    content: impl IntoElement,
) -> Stateful<Div> {
    let [ground, hover, press] = look.grounds.map(rgb);
    let is_dimmed = hover == ground;
    let button = div()
        .id(id)
        .debug_selector(|| id.into())
        .aria_label(label)
        .relative()
        .h(px(29.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .bg(ground)
        .text_color(rgb(look.text))
        .font_weight(look.weight)
        .whitespace_nowrap()
        .when(!is_dimmed, |button| {
            button
                .shadow(vec![look.edge, light(1.0, 0x00000022).blur_radius(px(1.0))])
                .cursor_pointer()
                .hover(|style| style.bg(hover))
                .active(|style| style.bg(press))
        })
        .child(content);
    widgets::findable(button, id, label)
}

fn section(padding: [f32; 2]) -> Div {
    let [top, bottom] = padding;
    div()
        .px(px(PADDING))
        .pt(px(top))
        .pb(px(bottom))
        .flex()
        .flex_col()
}

impl BounceDialog {
    fn header(&self, window: &Window, cx: &App) -> Div {
        let song = self.document.read(cx).project().name().to_owned();
        let [length, size] = self.length_and_size(cx);
        // Room for most of them, or the length would move while somebody drags.
        let length_width = width_of("0:00", 13.0, window);
        let size_width = width_of(&size_text(99.9e6), 12.0, window) + 13.0;
        let title = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(9.0))
            .text_size(px(16.0))
            .font_weight(FontWeight(650.0))
            .child(icon(Icon::Bounce, 21.0, theme::accent()))
            .child(t!("Bounce"));
        let name = widgets::text("bounce-song-name", song.clone())
            .id("bounce-song-name")
            .min_w_0()
            .truncate()
            .pl(px(13.0))
            .line_height(px(19.0))
            .border_l_1()
            .border_color(rgba(0xffffff24))
            .text_size(px(14.0))
            .font_weight(FontWeight(550.0))
            .text_color(rgb(0xc9cdce))
            .tooltip(widgets::tip(song.clone()));
        let length = div()
            .id("bounce-length-tip")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_color(rgb(0xd4d8d9))
            .child(icon(Icon::Clock, 16.0, rgb(DIM).into()))
            .child(widgets::text("bounce-length", length).min_w(px(length_width)))
            .tooltip(widgets::tip(t!("Length of the range")));
        let size = div()
            .id("bounce-size-tip")
            .flex_none()
            .min_w(px(size_width.max(78.0)))
            .pl(px(12.0))
            .line_height(px(19.0))
            .border_l_1()
            .border_color(rgba(0xffffff20))
            .flex()
            .justify_end()
            .text_size(px(12.0))
            .text_color(rgb(DIM))
            .child(widgets::text("bounce-size", size))
            .tooltip(widgets::tip(t!(
                "Expected size of the file, without the tail"
            )));
        div()
            .h(px(HEADER))
            .px(px(PADDING))
            .flex()
            .items_center()
            .gap(px(13.0))
            .rounded_t(px(12.0))
            .border_b_1()
            .border_color(rgba(RULE))
            .bg(downwards(0x2d3031, 0x292c2d))
            .child(title)
            // A song that was never saved has none yet.
            .child((div().flex_1().min_w_0().flex()).when(!song.is_empty(), |it| it.child(name)))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(length)
                    .child(size),
            )
    }

    fn picture(&mut self, room: &Room, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let width = self.shown_width(cx);
        let points = room.width - 2.0 * (PADDING + bounce_picture::MARGIN);
        // They glide in the song and not on the screen, so another width moves nothing.
        let scale = width as f32 / points;
        let is_held = self.drag.as_ref().is_some_and(Drag::is_moving);
        self.drawn = self.place().map(|range| {
            Edge::BOTH.map(|edge| {
                let id = match edge {
                    Edge::Start => "bounce-start-way",
                    Edge::End => "bounce-end-way",
                };
                let goal = edge.of(range) as f32;
                let at = widgets::glide_to(id, goal, 0.1 * scale, is_held, window, cx);
                // It can come from behind the song, where the picture has ended at once.
                at.min(width as f32)
            })
        });
        let frame = self.drawn.map(|edges| edges.map(|tick| tick / scale));
        let picture = Picture {
            lines: self.lines(cx),
            bars: self.document.read(cx).project().bars().clone(),
            width,
            frame,
        };
        let grips =
            frame.map(|frame| Edge::BOTH.map(|edge| self.grip(edge, frame, points, window, cx)));
        let can_move = self.can_move(cx);
        let middle = frame.map(|[start, end]| {
            let middle = div()
                .id("bounce-range")
                .debug_selector(|| "bounce-range".into())
                .absolute()
                .top(px(bounce_picture::RULER))
                .left(px(bounce_picture::MARGIN + start))
                .w(px((end - start).max(1.0)))
                .h(px(bounce_picture::LANES))
                .when(can_move, |middle| {
                    middle.cursor(CursorStyle::OpenHand).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.press(Part::Whole, event.position, points, cx);
                        }),
                    )
                })
                // While it is held, a hint would lie over the picture.
                .when(can_move && self.drag.is_none(), |middle| {
                    middle.tooltip(widgets::tip(t!("Drag to move the range")))
                });
            widgets::findable(middle, "bounce-range", "")
        });
        let this = cx.weak_entity();
        let tracker = self.drag.as_ref().map(|drag| {
            let tracker = widgets::pointer_tracker(move |now, _, cx| {
                // Fails only if the window has closed meanwhile.
                let _ = this.update(cx, |this, cx| this.drag_to(now, cx));
            });
            let cursor = drag.cursor();
            let paint = move |_, (), window: &mut Window, _: &mut App| {
                window.set_window_cursor_style(cursor);
            };
            div()
                .absolute()
                .child(tracker)
                .child(canvas(|_, _, _| (), paint).absolute())
        });
        div()
            .debug_selector(|| "bounce-picture".into())
            .relative()
            .h(px(PICTURE))
            .rounded(px(7.0))
            .bg(downwards(0x111314, 0x151718))
            .shadow(vec![
                light(1.0, 0x000000bb).blur_radius(px(4.0)).inset(),
                light(1.0, 0xffffff16),
            ])
            .child(picture.draw().absolute().inset_0())
            .children(middle)
            .children(grips.into_iter().flatten())
            .children(tracker)
    }

    fn range_row(&self, room: &Room, window: &Window, cx: &Context<Self>) -> Div {
        // In a language with long words the names give way, and never a field.
        let ranges = self.group(Stop::Ranges, t!("Range"), room, window, cx);
        let ranges = ranges.flex_initial().min_w_0();
        let fields = Edge::BOTH.map(|edge| {
            let (id, label) = match edge {
                Edge::Start => ("bounce-start", t!("Start")),
                Edge::End => ("bounce-end", t!("End")),
            };
            let field = self.field(edge);
            let is_focused = self.handle(Stop::Field(edge)).is_focused(window);
            let (border, ring) = match (self.is_wrong(edge, cx), is_focused) {
                (true, _) => (0xff958b, 0xff958b55),
                (_, true) => (0x8cc860, 0x8cc86066),
                _ => (0x0c0d0d, 0),
            };
            let well = cards::well(id, field, window, cx)
                .role(Role::TextInput)
                // VoiceOver looks for the keys here, and the field itself has no role.
                .track_focus(self.handle(Stop::Field(edge)))
                .aria_label(label)
                .aria_value(field.read(cx).text().to_owned())
                .tooltip(widgets::tip(t!("Bar, beat, division and tick")))
                .w(px(room.field))
                .h(px(28.0))
                .px(px(2.0))
                .rounded(px(5.0))
                .bg(theme::lcd())
                .border_color(rgb(border))
                .shadow(vec![
                    light(1.0, 0x00000088).blur_radius(px(3.0)).inset(),
                    light(1.0, RULE),
                    light(0.0, ring).spread_radius(px(1.0)),
                ])
                .when(ring == 0, |well| {
                    well.hover(|style| style.border_color(rgb(0x64696a)))
                })
                .text_size(px(13.0))
                .text_color(theme::text())
                .font_weight(FontWeight::MEDIUM)
                .font_features(widgets::even_digits());
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(label)
                .child(well)
        });
        let [start, end] = fields;
        div()
            .mt(px(11.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(ranges)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(px(13.0))
                    .text_size(px(12.0))
                    .text_color(rgb(0xc7cbcc))
                    .child(start)
                    .child(end),
            )
    }

    /// Buttons of which one is lit. Those of a setting are of the same width. VoiceOver says
    /// `name`, and the button that the arrow keys start from.
    fn group(
        &self,
        group: Stop,
        name: &'static str,
        room: &Room,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let is_range = group == Stop::Ranges;
        let choices = self.choices(group);
        let size = if is_range { 12.0 } else { 13.0 };
        let widths: Vec<f32> = (choices.iter())
            .map(|&choice| width_of(name_of(choice).1, size, window))
            .collect();
        let beside = match is_range {
            true => beside_name(room.has_icons),
            false => {
                let inside = room.width - 2.0 * PADDING - room.label - BESIDE_LABEL;
                beside_choice(inside, &widths)
            }
        };
        let at_hand = self.at_hand(group);
        let ringed = self.ring(group, window).and(at_hand);
        let buttons = choices.into_iter().zip(widths).map(|(choice, width)| {
            let (id, label) = name_of(choice);
            let (is_lit, is_there) = (self.is_lit(choice), self.is_there(choice));
            let look = match (is_there, is_lit) {
                (false, _) => Look::dimmed(0x212324, 0x93999b),
                (_, true) if is_range => Look::lit(0x99d86b80),
                (_, true) => Look::lit(0xa2df711f),
                (_, false) => Look::quiet(),
            };
            let content = match choice {
                Choice::Range(range) => {
                    let (sign, size) = sign_of(range);
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .when(room.has_icons, |it| {
                            let beside = px((15.0 - size) / 2.0);
                            it.child(look.icon(sign, size).mx(beside))
                        })
                        .child(div().truncate().child(label))
                }
                _ => div().relative().child(label).children(is_lit.then(|| {
                    (look.icon(Icon::Check, 17.0).absolute())
                        .left(px(-23.0))
                        .top(px(1.5))
                })),
            };
            let button = button(id, label, look, content)
                .role(Role::RadioButton)
                .aria_toggled(match is_lit {
                    true => Toggled::True,
                    false => Toggled::False,
                })
                .when(at_hand == Some(choice), |button| {
                    button.aria_active_descendant()
                })
                .children((ringed == Some(choice)).then(ring));
            let button = match is_range {
                true => (button.h(px(28.0)).min_w_0().w(px(width + beside)))
                    .px(px(10.0))
                    .text_size(px(size)),
                false => (button.flex_1().min_w(px(width + beside))).px(px(25.0)),
            };
            match is_there {
                true => button.on_click(cx.listener(move |this, _, _, cx| this.choose(choice, cx))),
                false => button.tooltip(widgets::tip(why_not(choice))),
            }
        });
        div()
            .id(name)
            .role(Role::RadioGroup)
            .aria_label(name)
            .track_focus(self.handle(group))
            .flex_1()
            .flex()
            .gap(px(GAP))
            .children(buttons)
    }

    /// Whether the keys are there and somebody uses them. After a click nobody needs to see it.
    fn ring(&self, stop: Stop, window: &Window) -> Option<()> {
        let is_seen = self.handle(stop).is_focused(window) && window.last_input_was_keyboard();
        is_seen.then_some(())
    }

    fn settings(&self, room: &Room, window: &Window, cx: &Context<Self>) -> Div {
        let groups = [Stop::Kind, Stop::Resolution, Stop::Rate, Stop::Normalize];
        let rows = groups.into_iter().zip(SETTINGS);
        let rows = rows.filter(|&(group, _)| self.is_shown(group));
        let rows = rows.map(|(group, name)| {
            let name = name.look_up();
            let label = div()
                .flex_none()
                .w(px(room.label))
                .flex()
                .justify_end()
                .whitespace_nowrap()
                .text_color(rgb(LABEL))
                .child(name);
            let why = (group == Stop::Kind && !WRITES_M4A).then(|| {
                div()
                    .flex_none()
                    .text_size(px(12.0))
                    .text_color(rgb(DIM))
                    .child(t!("M4A files can only be written on a Mac."))
            });
            div()
                .flex()
                .items_center()
                .gap(px(BESIDE_LABEL))
                .child(label)
                .child(self.group(group, name, room, window, cx))
                .children(why)
        });
        section([16.0, 16.0]).gap(px(9.0)).children(rows)
    }

    /// What the file is and what happens to its level, or the one thing that is wrong.
    fn message(&self) -> AnyElement {
        let text = |id: &'static str, text: SharedString| {
            widgets::text(id, text)
                .text_size(px(12.0))
                .line_height(px(16.0))
        };
        if let Some(problem) = self.refusal() {
            return text("bounce-problem", problem.clone())
                .id("bounce-problem")
                .role(Role::Alert)
                .aria_label(problem.clone())
                .text_color(rgb(0xffaca3))
                .line_clamp(3)
                .tooltip(widgets::tip(problem))
                .into_any_element();
        }
        let peak = format!("{:.0}", self.format.highest_dbtp());
        let kind = match self.format.kind {
            FileKind::Wav(_) => t!("Stereo, not compressed. The tail after the end is kept."),
            FileKind::M4a => t!("Stereo AAC, 256 kbit/s. The tail after the end is kept."),
        };
        let level = match self.normalize {
            Normalize::Off => t!("The level stays as it is.").to_owned(),
            Normalize::OverloadProtection => t!(
                "A true peak above {peak} dBTP is turned down to {peak} dBTP.",
                peak
            ),
            Normalize::On => t!("The true peak becomes {peak} dBTP.", peak),
        };
        div()
            .flex()
            .items_center()
            .gap(px(7.0))
            .text_color(rgb(DIM))
            .child(icon(Icon::Info, 15.0, rgb(DIM).into()))
            .child(
                div()
                    .min_w_0()
                    .child(text("bounce-kind", kind.into()))
                    .child(text("bounce-level", level.into())),
            )
            .into_any_element()
    }

    fn foot(&self, window: &Window, cx: &Context<Self>) -> Div {
        let label = t!("Cancel");
        let cancel = button("bounce-cancel", label, Look::quiet(), label)
            .min_w(px(72.0))
            .px(px(12.0))
            .role(Role::Button)
            .track_focus(self.handle(Stop::Cancel))
            .children(self.ring(Stop::Cancel, window).map(|()| ring()))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)));
        let is_ready = self.ready().is_some();
        let look = match is_ready {
            true => Look::go(),
            // As wide as when it can be pressed.
            false => Look {
                weight: FontWeight::SEMIBOLD,
                ..Look::dimmed(0x363a3c, 0xb6bcbf)
            },
        };
        let label = t!("Bounce…");
        let content = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(label)
            .child(look.icon(Icon::Return, 15.0));
        let bounce = button("bounce-ok", label, look, content)
            .min_w(px(94.0))
            .px(px(12.0))
            .role(Role::Button)
            .track_focus(self.handle(Stop::Bounce))
            .children(self.ring(Stop::Bounce, window).map(|()| ring()))
            .when(is_ready, |button| {
                button.on_click(cx.listener(|this, _, _, cx| this.choose_file(cx)))
            });
        div()
            .h(px(FOOT))
            .px(px(PADDING))
            .flex()
            .items_center()
            .gap(px(16.0))
            .rounded_b(px(12.0))
            .border_t_1()
            .border_color(rgba(RULE))
            .bg(rgb(0x212324))
            .child(div().flex_1().min_w_0().child(self.message()))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(px(9.0))
                    .child(cancel)
                    .child(bounce),
            )
    }
}

/// Around the button that the keys go to.
fn ring() -> Div {
    div()
        .absolute()
        .inset(px(-3.0))
        .rounded(px(8.0))
        .border_2()
        .border_color(rgb(LIGHT))
}

impl BounceDialog {
    /// The edge of the range, and what to take hold of it with. It stands outside the range, so
    /// that the two never cover each other.
    fn grip(
        &self,
        edge: Edge,
        [start, end]: [f32; 2],
        points: f32,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (id, label, left, line) = match edge {
            Edge::Start => ("bounce-in", t!("Start"), start - 14.0, 13.0),
            Edge::End => ("bounce-out", t!("End"), end - 4.0, 4.0),
        };
        let hint = match edge {
            Edge::Start => t!("Drag to move the start"),
            Edge::End => t!("Drag to move the end"),
        };
        let handle = self.handle(Stop::Grip(edge)).clone();
        let is_ringed = self.ring(Stop::Grip(edge), window).is_some();
        let is_held = (self.drag.as_ref()).is_some_and(|drag| drag.holds(edge));
        let color = rgb(match is_held || is_ringed {
            true => 0xccf7a9,
            false => 0xa2db77,
        });
        let part = |[left, top, width, height]: [f32; 4]| {
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width))
                .h(px(height))
        };
        let green =
            |place| (part(place).bg(color)).group_hover(id, |style| style.bg(rgb(0xccf7a9)));
        let slit = (part([4.0, 8.0, 2.0, 14.0]).rounded(px(1.0))).bg(rgb(0x314529));
        let position = self.field(edge).read(cx).text().to_owned();
        let press = handle.clone();
        let grip = part([
            bounce_picture::MARGIN + left,
            bounce_picture::RULER - 3.0,
            18.0,
            94.0,
        ])
        .id(id)
        .debug_selector(|| id.into())
        .group(id)
        .track_focus(&handle)
        .role(Role::Slider)
        .aria_label(label)
        .aria_value(position)
        .cursor(CursorStyle::ResizeLeftRight)
        .when(self.drag.is_none(), |grip| grip.tooltip(widgets::tip(hint)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                // The window would take the keys from it.
                cx.stop_propagation();
                window.prevent_default();
                press.focus(window, cx);
                this.press(Part::Edge(edge), event.position, points, cx);
            }),
        )
        .child(green([line, 2.0, 1.0, 90.0]))
        .child(
            green([4.0, 32.0, 10.0, 30.0])
                .rounded(px(3.0))
                .shadow(vec![light(1.0, 0x00000088).blur_radius(px(3.0))])
                .child(slit),
        )
        .when(is_ringed, |grip| {
            let ring = div().absolute().inset(px(-1.0)).rounded(px(4.0));
            grip.child(ring.border_2().border_color(rgb(0xe1f9d0)))
        });
        let actions = [AccessibleAction::Increment, AccessibleAction::Decrement];
        let grip = actions.into_iter().fold(grip, |grip, action| {
            let this = cx.weak_entity();
            grip.on_a11y_action(action, move |_, _, cx| {
                // Fails only if the window has closed meanwhile.
                let _ = this.update(cx, |this, cx| this.nudge(edge, action, cx));
            })
        });
        widgets::findable(grip, id, label)
    }
}

/// Its id, and what it says.
fn name_of(choice: Choice) -> (&'static str, &'static str) {
    match choice {
        Choice::Range(NamedRange::Song) => ("bounce-song", t!("Whole Song")),
        Choice::Range(NamedRange::Cycle) => ("bounce-cycle", t!("Cycle Range")),
        Choice::Range(NamedRange::Regions) => ("bounce-selected", t!("Selected Regions")),
        Choice::Wav => ("bounce-wav", "WAV"),
        Choice::M4a => ("bounce-m4a", "M4A"),
        Choice::Resolution(Format::Pcm16) => ("bounce-16", t!("16-bit")),
        Choice::Resolution(Format::Pcm24) => ("bounce-24", t!("24-bit")),
        Choice::Resolution(Format::Float32) => ("bounce-32", t!("32-bit float")),
        Choice::Rate(FileRate::Hz44100) => ("bounce-44", "44.1 kHz"),
        Choice::Rate(FileRate::Hz48000) => ("bounce-48", "48 kHz"),
        Choice::Normalize(Normalize::Off) => ("bounce-off", t!("Off")),
        Choice::Normalize(Normalize::OverloadProtection) => {
            ("bounce-overload", t!("Overload Protection Only"))
        }
        Choice::Normalize(Normalize::On) => ("bounce-on", t!("On")),
    }
}

/// Its icon, and the size at which it looks as large as the others. All take the same room.
fn sign_of(name: NamedRange) -> (Icon, f32) {
    match name {
        NamedRange::Song => (Icon::Song, 15.0),
        NamedRange::Cycle => (Icon::Cycle, 17.5),
        NamedRange::Regions => (Icon::Selection, 15.0),
    }
}

/// Of a button that is dimmed.
fn why_not(choice: Choice) -> &'static str {
    match choice {
        Choice::Range(NamedRange::Cycle) => {
            t!("There is no cycle range. Drag one in the ruler first.")
        }
        Choice::Range(NamedRange::Regions) => t!("No regions are selected."),
        _ => t!("The song has no regions."),
    }
}

fn downwards(from: u32, to: u32) -> gpui::Background {
    linear_gradient(
        180.0,
        linear_color_stop(rgb(from), 0.0),
        linear_color_stop(rgb(to), 1.0),
    )
}

impl Render for BounceDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.keep_the_keys(window, cx);
        let room = Room::new(window);
        let range = section([15.0, 16.0])
            .border_b_1()
            .border_color(rgba(RULE))
            .bg(rgb(0x292c2d))
            .child(self.picture(&room, window, cx))
            .child(self.range_row(&room, window, cx));
        let content = div()
            .w(px(room.width))
            .child(self.header(window, cx))
            .child(range)
            .child(self.settings(&room, window, cx))
            .child(self.foot(window, cx));
        // Over everything else, or the parts would cover it.
        let border = div()
            .absolute()
            .inset_0()
            .rounded(px(12.0))
            .border_1()
            .border_color(rgba(0xffffff24))
            .shadow(vec![light(1.0, 0xffffff18).inset()]);
        let dialog = cards::dialog(self.focus.clone(), content)
            .id("bounce")
            .debug_selector(|| "bounce".into())
            .relative()
            .border_0()
            .rounded(px(12.0))
            .bg(theme::panel())
            .shadow(vec![
                light(0.0, 0x080909ff).spread_radius(px(1.0)),
                light(18.0, 0x00000099).blur_radius(px(54.0)),
                light(4.0, 0x00000055).blur_radius(px(12.0)),
            ])
            .child(border)
            .role(Role::Dialog)
            .aria_label(t!("Bounce"))
            .capture_key_down(cx.listener(Self::capture_key))
            .capture_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, window, cx| {
                // Return acts on the press. GPUI would click the focused button on release.
                if event.keystroke.key == "enter"
                    && matches!(this.focused(window), Some(Stop::Cancel | Stop::Bounce))
                {
                    cx.stop_propagation();
                }
            }))
            // Musical Typing would play the others.
            .on_key_down(|event, _, cx| widgets::keep_key(&event.keystroke, cx));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme::shade())
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.0))
            .font_weight(FontWeight(450.0))
            .text_color(theme::text())
            .font_features(widgets::even_digits())
            .child(div().h(px(HEIGHT)).flex().items_start().child(dialog))
    }
}
