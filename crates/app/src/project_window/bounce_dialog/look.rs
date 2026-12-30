//! How the Bounce window looks: the song in view, and below it what the file is.

use gpui::{
    AnyElement, App, BoxShadow, Context, DismissEvent, Div, Focusable, FontWeight, KeyDownEvent,
    SharedString, Stateful, Window, div, linear_color_stop, linear_gradient, prelude::*, px, rgb,
    rgba,
};
use moss_project_session::{FileKind, FileRate, Format, NamedRange, Normalize, WRITES_M4A};

use super::BounceDialog;
use crate::project_window::bounce_picture::{self, Picture};
use crate::project_window::bounce_range::{Edge, NAMES};
use crate::project_window::cards;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::{self, theme};

/// Of the window, unless a language needs more.
const WIDTH: f32 = 592.0;
pub const MOST_WIDTH: f32 = 620.0;
/// While it asks for a resolution. Its place on the screen is that of a window of this height,
/// so that File Type stays under the pointer when that row goes.
pub const HEIGHT: f32 = HEADER + RANGE + 175.0 + FOOT;
const HEADER: f32 = 48.0;
const RANGE: f32 = 199.0;
const FOOT: f32 = 62.0;
const PICTURE: f32 = 128.0;
const PADDING: f32 = 20.0;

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
        let words = NAMES.map(range_name);
        // Between the buttons, beside the fields, and between both.
        let gaps = 2.0 * 3.0 + 3.0 * 8.0 + 5.0 + 12.0;
        let texts = sum(&words, 12.0) + sum(&[t!("Start"), t!("End")], 12.0) + gaps;
        let (with_icons, without) = (texts + 3.0 * 42.0, texts + 3.0 * 22.0);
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
                width: (without + 2.0 * 84.0 + 2.0 * PADDING).clamp(WIDTH, MOST_WIDTH),
                field: 84.0,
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

fn width_of(text: &str, size: f32, window: &Window) -> f32 {
    let mut style = window.text_style();
    style.font_weight = FontWeight::SEMIBOLD;
    let run = style.to_run(text.len());
    let text = SharedString::from(text.to_owned());
    let line = (window.text_system()).shape_line(text, px(size), &[run], None);
    f32::from(line.width).ceil()
}

fn range_name(name: NamedRange) -> &'static str {
    match name {
        NamedRange::Song => t!("Whole Song"),
        NamedRange::Cycle => t!("Cycle Range"),
        NamedRange::Regions => t!("Selected Regions"),
    }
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
    fn header(&self, cx: &App) -> Div {
        let song = self.document.read(cx).project().name().to_owned();
        let [length, size] = self.length_and_size(cx);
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
            .border_l_1()
            .border_color(rgba(0xffffff24))
            .text_size(px(14.0))
            .font_weight(FontWeight(550.0))
            .text_color(rgb(0xc9cdce))
            .tooltip(widgets::tip(song));
        let length = div()
            .id("bounce-length-tip")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_color(rgb(0xd4d8d9))
            .child(icon(Icon::Clock, 15.0, rgb(DIM).into()))
            .child(widgets::text("bounce-length", length))
            .tooltip(widgets::tip(t!("Length of the range")));
        let size = div()
            .id("bounce-size-tip")
            .flex_none()
            .min_w(px(78.0))
            .pl(px(12.0))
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
            .child(div().flex_1().min_w_0().flex().child(name))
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

    fn picture(&mut self, room: &Room, cx: &mut Context<Self>) -> Div {
        let width = self.shown_width(cx);
        let points = room.width - 2.0 * (PADDING + bounce_picture::MARGIN);
        let frame = self.place().map(|range| {
            let place = |edge: Edge| edge.of(range) as f64 / width as f64 * f64::from(points);
            Edge::BOTH.map(|edge| place(edge) as f32)
        });
        let picture = Picture {
            lines: self.lines(cx),
            bars: self.document.read(cx).project().bars().clone(),
            width,
            frame,
        };
        let grips = frame.map(|frame| {
            Edge::BOTH.map(|edge| {
                let [start, end] = frame;
                match edge {
                    Edge::Start => grip(edge).left(px(bounce_picture::MARGIN + start - 14.0)),
                    Edge::End => grip(edge).left(px(bounce_picture::MARGIN + end - 4.0)),
                }
            })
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
            .children(grips.into_iter().flatten())
    }

    fn range_row(&self, room: &Room, window: &Window, cx: &Context<Self>) -> Div {
        let lit = self.lit();
        let buttons = NAMES.map(|name| {
            let (id, sign, why) = match name {
                NamedRange::Song => ("bounce-song", Icon::Song, t!("The song has no regions.")),
                NamedRange::Cycle => (
                    "bounce-cycle",
                    Icon::Cycle,
                    t!("There is no cycle range. Drag one in the ruler first."),
                ),
                NamedRange::Regions => (
                    "bounce-selected",
                    Icon::Selection,
                    t!("No regions are selected."),
                ),
            };
            let label = range_name(name);
            let is_there = self.named.get(name).is_some();
            let look = match (is_there, lit == Some(name)) {
                (false, _) => Look::dimmed(0x212324, 0x93999b),
                (_, true) => Look::lit(0x99d86b80),
                (_, false) => Look::quiet(),
            };
            let content = div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .when(room.has_icons, |it| it.child(look.icon(sign, 15.0)))
                .child(label);
            let button = button(id, label, look, content);
            let button = match is_there {
                false => button.tooltip(widgets::tip(why)),
                true => button.on_click(cx.listener(move |this, _, _, cx| this.choose(name, cx))),
            };
            (button.flex_none().h(px(28.0)))
                .px(px(11.0))
                .text_size(px(12.0))
        });
        let fields = Edge::BOTH.map(|edge| {
            let (id, label) = match edge {
                Edge::Start => ("bounce-start", t!("Start")),
                Edge::End => ("bounce-end", t!("End")),
            };
            let field = self.field(edge);
            let is_focused = field.focus_handle(cx).is_focused(window);
            let (border, ring) = match (self.is_wrong(edge, cx), is_focused) {
                (true, _) => (0xff958b, 0xff958b55),
                (_, true) => (0x8cc860, 0x8cc86066),
                _ => (0x0c0d0d, 0),
            };
            let well = cards::well(id, field, window, cx)
                .w(px(room.field))
                .h(px(28.0))
                .px(px(4.0))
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
            .child(div().flex().gap(px(3.0)).children(buttons))
            .child(
                div()
                    .flex()
                    .gap(px(13.0))
                    .text_size(px(12.0))
                    .text_color(rgb(0xc7cbcc))
                    .child(start)
                    .child(end),
            )
    }

    /// Buttons of the same width, of which one is lit.
    fn choices<T: Copy + PartialEq + 'static>(
        &self,
        choices: impl IntoIterator<Item = (T, &'static str, &'static str)>,
        chosen: T,
        choose: fn(&mut Self, T),
        cx: &Context<Self>,
    ) -> Div {
        let buttons = choices.into_iter().map(|(value, id, label)| {
            let look = match value == chosen {
                true => Look::lit(0xa2df711f),
                false => Look::quiet(),
            };
            let check = (value == chosen).then(|| {
                (look.icon(Icon::Check, 14.0).absolute())
                    .left(px(-21.0))
                    .top(px(2.0))
            });
            let content = div().relative().child(label).children(check);
            button(id, label, look, content)
                .flex_1()
                .px(px(25.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    choose(this, value);
                    if !this.is_unread {
                        this.problem = None;
                    }
                    cx.notify();
                }))
        });
        div().flex_1().flex().gap(px(3.0)).children(buttons)
    }

    fn settings(&self, room: &Room, cx: &Context<Self>) -> Div {
        let is_wav = self.format.kind != FileKind::M4a;
        let kinds = [(true, "bounce-wav", "WAV"), (false, "bounce-m4a", "M4A")];
        let kinds = kinds.into_iter().filter(|it| it.0 || WRITES_M4A);
        let kinds = self.choices(kinds, is_wav, Self::set_wav, cx);
        let kinds = kinds.when(!WRITES_M4A, |row| {
            row.items_center().gap(px(12.0)).child(
                div()
                    .flex_none()
                    .text_size(px(12.0))
                    .text_color(rgb(DIM))
                    .child(t!("M4A files can only be written on a Mac.")),
            )
        });
        let resolutions = [
            (Format::Pcm16, "bounce-16", t!("16-bit")),
            (Format::Pcm24, "bounce-24", t!("24-bit")),
            (Format::Float32, "bounce-32", t!("32-bit float")),
        ];
        let resolutions = self.choices(resolutions, self.resolution, Self::set_resolution, cx);
        let rates = [
            (FileRate::Hz44100, "bounce-44", "44.1 kHz"),
            (FileRate::Hz48000, "bounce-48", "48 kHz"),
        ];
        let set_rate = |this: &mut Self, rate| this.format.rate = rate;
        let rates = self.choices(rates, self.format.rate, set_rate, cx);
        let normalize = [
            (Normalize::Off, "bounce-off", t!("Off")),
            (
                Normalize::OverloadProtection,
                "bounce-overload",
                t!("Overload Protection Only"),
            ),
            (Normalize::On, "bounce-on", t!("On")),
        ];
        let set_normalize = |this: &mut Self, normalize| this.normalize = normalize;
        let normalize = self.choices(normalize, self.normalize, set_normalize, cx);
        let rows = [
            Some(kinds),
            is_wav.then_some(resolutions),
            Some(rates),
            Some(normalize),
        ];
        let rows = rows.into_iter().zip(SETTINGS).filter_map(|(row, name)| {
            let label = div()
                .flex_none()
                .w(px(room.label))
                .flex()
                .justify_end()
                .whitespace_nowrap()
                .text_color(rgb(LABEL))
                .child(name.look_up());
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(18.0))
                    .child(label)
                    .child(row?),
            )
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

    fn foot(&self, cx: &Context<Self>) -> Div {
        let label = t!("Cancel");
        let cancel = button("bounce-cancel", label, Look::quiet(), label)
            .min_w(px(72.0))
            .px(px(12.0))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)));
        let is_ready = self.ready().is_some();
        let look = match is_ready {
            true => Look::go(),
            false => Look::dimmed(0x363a3c, 0xb6bcbf),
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

/// The edge of the range, and what to take hold of it with. It stands outside the range, so
/// that the two never cover each other.
fn grip(edge: Edge) -> Div {
    let color = rgb(0xa2db77);
    let (id, line) = match edge {
        Edge::Start => ("bounce-in", 13.0),
        Edge::End => ("bounce-out", 4.0),
    };
    let handle = div()
        .absolute()
        .top(px(32.0))
        .left(px(4.0))
        .w(px(10.0))
        .h(px(30.0))
        .rounded(px(3.0))
        .bg(color)
        .shadow(vec![light(1.0, 0x00000088).blur_radius(px(3.0))])
        .child(
            div()
                .absolute()
                .top(px(8.0))
                .left(px(4.0))
                .w(px(2.0))
                .h(px(14.0))
                .rounded(px(1.0))
                .bg(rgb(0x314529)),
        );
    div()
        .debug_selector(|| id.into())
        .absolute()
        .top(px(bounce_picture::RULER - 3.0))
        .w(px(18.0))
        .h(px(94.0))
        .child(
            div()
                .absolute()
                .top(px(2.0))
                .left(px(line))
                .w(px(1.0))
                .h(px(90.0))
                .bg(color),
        )
        .child(handle)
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
        let room = Room::new(window);
        let range = section([15.0, 16.0])
            .border_b_1()
            .border_color(rgba(RULE))
            .bg(rgb(0x292c2d))
            .child(self.picture(&room, cx))
            .child(self.range_row(&room, window, cx));
        let content = div()
            .w(px(room.width))
            .child(self.header(cx))
            .child(range)
            .child(self.settings(&room, cx))
            .child(self.foot(cx));
        // Over everything else, or the parts would cover it.
        let border = div()
            .absolute()
            .inset_0()
            .rounded(px(12.0))
            .border_1()
            .border_color(rgba(0xffffff24))
            .shadow(vec![light(1.0, 0xffffff18).inset()]);
        let dialog = cards::dialog(self.focus.clone(), content)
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
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                cx.stop_propagation();
                match event.keystroke.key.as_str() {
                    _ if event.is_held => {}
                    "enter" => this.choose_file(cx),
                    "escape" => cx.emit(DismissEvent),
                    _ => {}
                }
            }));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme::shade())
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.0))
            .text_color(theme::text())
            .font_features(widgets::even_digits())
            .child(div().h(px(HEIGHT)).flex().items_start().child(dialog))
    }
}
