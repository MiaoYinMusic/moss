//! The Create Track Stack dialog: a card for each kind of stack, its name and its color.

use gpui::{
    App, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, FontWeight, Hsla, KeyDownEvent,
    LineCap, LineJoin, PathBuilder, PathStyle, Stateful, StrokeOptions, Window, div, prelude::*,
    px, rgb,
};
use moss_project_model::{StackKind, TrackId};
use moss_ui_kit::words::{self, Text};

use crate::project_window::cards::{self, Drawing};
use crate::project_window::track_dialogs::Dialog;
use crate::timeline::Timeline;
use crate::timeline::paint::colors;
use crate::timeline::track_header::icon_of;
use crate::widgets::icons::icon;
use crate::widgets::text_field::TextField;
use crate::widgets::{self, theme};

/// Leaves [`GRID`] for each drawing.
const WIDTH: f32 = 522.0;
const GRID: [f32; 2] = [212.0, 72.0];
/// More tracks are counted.
const MOST_ICONS: usize = 3;

/// What is chosen in the dialog.
pub struct NewStack {
    /// Those that were selected. Later the selection can move to others by itself.
    tracks: Vec<TrackId>,
    kind: StackKind,
    colour: Option<u32>,
    pub name: Entity<TextField>,
    focus: FocusHandle,
    /// Had the keys before the dialog.
    previous: Option<FocusHandle>,
}

struct Card {
    kind: StackKind,
    id: &'static str,
    name: Text,
    key: &'static str,
    about: [Text; 2],
    /// Of the drawing, as [`theme::track`] counts them.
    colour: usize,
    paint: fn(&mut Drawing, Hsla),
}

const CARDS: [Card; 2] = [
    Card {
        kind: StackKind::Folder,
        id: "folder-stack",
        name: n!("Folder Stack"),
        key: "F",
        about: [
            n!("One fader controls all tracks."),
            n!("Each keeps its own output."),
        ],
        colour: 3,
        paint: paint_folder,
    },
    Card {
        kind: StackKind::Summing,
        id: "summing-stack",
        name: n!("Summing Stack"),
        key: "S",
        about: [
            n!("One bus mixes all tracks."),
            n!("They share effects and one output."),
        ],
        colour: 2,
        paint: paint_sum,
    },
];

impl Timeline {
    pub fn stack_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        let previous = window.focused(cx);
        focus.focus(window, cx);
        self.dialog = Some(Dialog::Stack(NewStack {
            tracks: self.document.read(cx).session().selected_tracks(),
            kind: StackKind::Summing,
            colour: None,
            name: cx.new(|cx| TextField::new("", cx).bare()),
            focus,
            previous,
        }));
        cx.notify();
    }

    /// Without the dialog.
    pub fn stack_selected_tracks(&mut self, kind: StackKind, cx: &mut Context<Self>) {
        let tracks = self.document.read(cx).session().selected_tracks();
        self.create_stack(&tracks, kind, "", None, cx);
    }

    /// Without a name or a color Moss chooses them.
    fn create_stack(
        &mut self,
        tracks: &[TrackId],
        kind: StackKind,
        name: &str,
        colour: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        self.document.update(cx, |w, cx| {
            let stack = w.change(cx, |s| s.create_track_stack(tracks, kind, name, colour));
            if let Some(stack) = stack {
                w.select_track(stack, cx);
            }
        });
        cx.notify();
    }

    /// The tracks that go in, as the model counts them, or why there can be no stack.
    pub fn tracks_for_stack(
        &self,
        form: &NewStack,
        cx: &App,
    ) -> Result<Vec<TrackId>, &'static str> {
        if form.tracks.contains(&TrackId::OUTPUT) {
            return Err(n!("Deselect Stereo Out. It can’t be in a stack.").0);
        }
        let project = self.document.read(cx).project();
        let tracks = project.track_roots(&form.tracks);
        match tracks.is_empty() {
            true => Err(n!("These tracks are gone. Select others.").0),
            false => Ok(tracks),
        }
    }

    /// Leaves the dialog open if it says that there can be no stack.
    fn create_chosen_stack(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Dialog::Stack(form)) = &self.dialog
            && let Ok(tracks) = self.tracks_for_stack(form, cx)
            && let Some(form) = self.close_stack_dialog(window, cx)
        {
            let name = form.name.read(cx).text().to_owned();
            self.create_stack(&tracks, form.kind, &name, form.colour, cx);
        }
    }

    pub fn close_stack_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<NewStack> {
        let dialog = (self.dialog).take_if(|dialog| matches!(dialog, Dialog::Stack(_)));
        let Some(Dialog::Stack(form)) = dialog else {
            return None;
        };
        let previous = form.previous.as_ref().unwrap_or(&self.focus);
        previous.focus(window, cx);
        cx.notify();
        Some(form)
    }

    fn change_stack_form(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut NewStack)) {
        if let Some(Dialog::Stack(form)) = &mut self.dialog {
            change(form);
            cx.notify();
        }
    }

    /// Every key ends in the dialog.
    fn stack_dialog_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        widgets::keep_key(&event.keystroke, cx);
        let modifiers = event.keystroke.modifiers;
        if widgets::is_held(event, cx) || modifiers.platform || modifiers.alt || modifiers.control {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => {
                self.close_stack_dialog(window, cx);
            }
            "tab" => {
                if let Some(Dialog::Stack(form)) = &self.dialog {
                    match form.name.focus_handle(cx).is_focused(window) {
                        true => form.focus.focus(window, cx),
                        false => cards::enter_field(&form.name, window, cx),
                    }
                }
            }
            "enter" => self.create_chosen_stack(window, cx),
            "left" | "right" => self.change_stack_form(cx, |form| {
                let mut kinds = CARDS.iter().map(|card| card.kind);
                form.kind = kinds.find(|kind| *kind != form.kind).unwrap_or(form.kind);
            }),
            key => {
                let mut cards = CARDS.iter();
                if let Some(card) = cards.find(|card| card.key.eq_ignore_ascii_case(key)) {
                    self.change_stack_form(cx, |form| form.kind = card.kind);
                    self.create_chosen_stack(window, cx);
                }
            }
        }
    }

    // ---- drawing -----------------------------------------------------------

    pub(super) fn render_stack_dialog(
        &self,
        form: &NewStack,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let tracks = self.tracks_for_stack(form, cx);
        let create = cards::create_button("create-stack").map(|button| match &tracks {
            Ok(_) => button.on_click(cx.listener(|this, _, window, cx| {
                this.create_chosen_stack(window, cx);
            })),
            Err(_) => button.opacity(0.5).cursor_default(),
        });
        let cancel = cards::cancel_button().on_click(cx.listener(|this, _, window, cx| {
            this.close_stack_dialog(window, cx);
        }));
        let choices = CARDS.map(|card| {
            let is_chosen = card.kind == form.kind;
            render_card(card, is_chosen, cx)
        });
        let content = div()
            .child(cards::title(t!("Create Track Stack")))
            .child(div().flex().gap(px(12.0)).px(px(18.0)).children(choices))
            .child(self.render_name_and_colour(form, window, cx))
            .child(
                cards::footer()
                    .child(match &tracks {
                        Ok(tracks) => self.render_tracks(tracks, cx),
                        Err(problem) => widgets::text("stack-problem", words::text("", problem))
                            .flex_1()
                            .text_size(px(12.0))
                            .text_color(theme::text_dim()),
                    })
                    .child(cancel)
                    .child(create),
            );
        let name = form.name.clone();
        cards::dialog(form.focus.clone(), content)
            .debug_selector(|| "new-stack".into())
            .w(px(WIDTH))
            .capture_key_down(cx.listener(move |this, event, window, cx| {
                if cards::ends_typing(event, &name, cx) {
                    this.stack_dialog_key(event, window, cx);
                }
            }))
            .on_key_down(cx.listener(Self::stack_dialog_key))
    }

    fn render_name_and_colour(
        &self,
        form: &NewStack,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let editor = self.document.read(cx).session().editor();
        let automatic = editor.automatic_stack_name(form.kind);
        (form.name).update(cx, |field, _| field.set_placeholder(automatic));
        let name = cards::well("new-stack-name", &form.name, window, cx)
            .flex_1()
            .h(px(30.0))
            .px(px(8.0))
            .rounded(px(6.0));
        let choose = |this: &mut Self, colour, cx: &mut Context<Self>| {
            this.change_stack_form(cx, |form| form.colour = colour);
        };
        div()
            .h(px(30.0))
            .mx(px(18.0))
            .my(px(12.0))
            .flex()
            .items_center()
            .gap(px(20.0))
            .child(cards::labelled(42.0, t!("Name"), name).flex_1())
            .child(
                div()
                    .flex()
                    .gap(px(5.0))
                    .children(cards::colour_dots(form.colour, choose, cx)),
            )
    }

    fn render_tracks(&self, tracks: &[TrackId], cx: &App) -> Div {
        let project = self.document.read(cx).project();
        let tracks: Vec<_> = tracks.iter().filter_map(|&id| project.track(id)).collect();
        let icons = tracks.iter().take(MOST_ICONS).map(|track| {
            let back = colors(track.created, track.colour, false).wave;
            div()
                .size(px(16.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .bg(back)
                .child(icon(icon_of(track.kind), 11.0, theme::on(back)))
        });
        let names: Vec<_> = tracks.iter().map(|track| track.name.as_str()).collect();
        let mut names = names.join(t!(", " as list));
        if tracks.len() > MOST_ICONS {
            names = t!(
                tracks.len(),
                "{n} Track: {names}" | "{n} Tracks: {names}",
                names
            );
        }
        div()
            .flex_1()
            .min_w_0()
            .mr(px(6.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_none().flex().gap(px(3.0)).children(icons))
            .child(
                widgets::text("stack-tracks", names)
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(rgb(0xafb4b6)),
            )
    }
}

fn render_card(card: Card, is_chosen: bool, cx: &Context<Timeline>) -> Stateful<Div> {
    let (kind, name) = (card.kind, card.name.look_up());
    let about = (card.about).map(|line| {
        div()
            .h(px(15.0))
            .line_height(px(15.0))
            .child(line.look_up())
    });
    let content = cards::card(card.id, is_chosen)
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            this.change_stack_form(cx, |form| form.kind = kind);
            if event.click_count() == 2 {
                this.create_chosen_stack(window, cx);
            }
        }))
        .child(drawing(&card))
        .child(cards::card_name(name, card.key, is_chosen).mb(px(11.0)))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(0xc0c4c6))
                .children(about),
        );
    widgets::findable(content, card.id, name)
}

// ---- how the sound flows ---------------------------------------------------

/// Of the three tracks in each drawing.
const LANES: [f32; 3] = [14.0, 36.0, 58.0];
/// Of a cable. What only controls something is thinner.
const CABLE: f32 = 2.5;
const CONTROL: f32 = 1.25;

fn drawing(card: &Card) -> Div {
    let colours = theme::track(card.colour);
    let effects = (card.kind == StackKind::Summing).then(|| {
        div()
            .absolute()
            .top(px(30.0))
            .left(px(89.0))
            .w(px(34.0))
            .text_center()
            .text_size(px(11.0))
            .line_height(px(14.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(colours.wave)
            .child("FX")
    });
    cards::region(colours, GRID, card.paint)
        .relative()
        .children(effects)
}

/// One fader has a hand on those of all tracks, each of which has its own way out.
fn paint_folder(to: &mut Drawing, ink: Hsla) {
    const HAND: f32 = 25.0;
    let housing = rgb(0x1c1528).into();
    let control = rgb(0xd4d8d9).into();
    // Begins and ends with a whole dash.
    let dash = px(82.0 / 27.0);
    let mut link = line(CONTROL).dash_array(&[dash, dash]);
    link.move_to(to.at(50.0, HAND));
    link.line_to(to.at(132.0, HAND));
    to.path(link, control);
    let mut link = line(CONTROL);
    for y in [22.0, 44.0] {
        link.move_to(to.at(132.0, y));
        link.line_to(to.at(132.0, y + 6.0));
    }
    to.path(link, control);
    fader(to, 12.0, HAND, housing, ink);
    let mut cables = line(CABLE);
    for y in LANES {
        cables.move_to(to.at(70.0, y));
        cables.line_to(to.at(120.0, y));
        cables.move_to(to.at(144.0, y));
        arrow(to, &mut cables, y);
    }
    to.path(cables, ink);
    for y in LANES {
        plug(to, 70.0, y, ink);
        to.block([120.0, y - 8.0, 24.0, 16.0], 3.5, housing);
        to.block([131.0, y - 6.0, 2.0, 12.0], 1.0, ink);
        to.block([125.0, y - 3.5, 14.0, 7.0], 2.0, ink);
        to.block([127.0, y - 0.75, 10.0, 1.5], 0.5, housing);
    }
}

/// All tracks come together in one strip with effects and a fader.
fn paint_sum(to: &mut Drawing, ink: Hsla) {
    let housing = rgb(0x241a11).into();
    let [top, middle, bottom] = LANES;
    let mut cables = line(CABLE);
    for y in [top, bottom] {
        cables.move_to(to.at(15.0, y));
        cables.line_to(to.at(36.0, y));
        cables.cubic_bezier_to(to.at(77.0, middle), to.at(56.0, y), to.at(57.0, middle));
    }
    for (from, until) in [(15.0, 89.0), (123.0, 135.0)] {
        cables.move_to(to.at(from, middle));
        cables.line_to(to.at(until, middle));
    }
    cables.move_to(to.at(173.0, middle));
    arrow(to, &mut cables, middle);
    to.path(cables, ink);
    for y in LANES {
        plug(to, 15.0, y, ink);
    }
    to.block([89.0, 15.0, 34.0, 42.0], 5.0, housing);
    for y in [34.0, 45.0] {
        to.block([94.0, y, 24.0, 7.0], 2.0, ink);
    }
    fader(to, 135.0, 32.5, housing, ink);
}

/// With round ends and corners.
fn line(width: f32) -> PathBuilder {
    PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
        line_width: width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    }))
}

/// Where a cable leaves the drawing.
fn arrow(to: &Drawing, cable: &mut PathBuilder, y: f32) {
    cable.line_to(to.at(198.0, y));
    cable.move_to(to.at(194.0, y - 4.0));
    cable.line_to(to.at(198.0, y));
    cable.line_to(to.at(194.0, y + 4.0));
}

fn plug(to: &mut Drawing, x: f32, y: f32, ink: Hsla) {
    to.block([x - 4.5, y - 4.5, 9.0, 9.0], 4.5, ink);
}

fn fader(to: &mut Drawing, x: f32, cap: f32, housing: Hsla, ink: Hsla) {
    const TOP: f32 = 12.0;
    let ticks = [[3.5, 3.5], [31.0, 3.5]];
    to.fader([x, TOP], cap - TOP, ticks, [housing, housing], ink);
}
