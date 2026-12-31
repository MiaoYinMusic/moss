//! The Edit Alternatives dialog. All songs lie on one axis of time below each other, so that
//! what is longer or somewhere else can be seen.

use std::rc::Rc;

use gpui::{
    App, Bounds, Context, DismissEvent, Div, Entity, EventEmitter, FocusHandle, FontWeight,
    HighlightStyle, KeyDownEvent, MouseButton, Pixels, ScrollHandle, SharedString, Stateful,
    StyleRefinement, StyledText, Subscription, Window, canvas, div, prelude::*, px,
};
use moss_project_model::{Alternative, ChangeId, TrackId};
use moss_project_session::{Session, SessionError};
use moss_ui_kit::words;

use super::alternative_card::date;
use super::alternative_pictures::{AlternativePictures, Known, WorkElsewhere, paint_line, rows_of};
use super::alternatives::{problem, shown_name, small};
use crate::project_window::workspace::{ProjectChanged, Workspace};
use crate::song_picture::{Picture, Scale, clock_text};
use crate::widgets::icons::{Icon, icon};
use crate::widgets::{empty_dialog, over_window};
use crate::{widgets, widgets::theme};

const WIDTH: f32 = 794.0;
const HEAD: f32 = 72.0;
const ROW: f32 = 106.0;
const FOOT: f32 = 56.0;
const EDGE: f32 = 20.0;
const CORNER: f32 = 16.0;
/// Where the pictures begin, and how large they are.
const LEFT: f32 = 202.0;
const PICTURE: f32 = 462.0;
const HEIGHT: f32 = 80.0;
/// What stays free above and below the dialog.
const AROUND: f32 = 24.0;
/// The buttons in the row under the pointer light up.
const GROUP: &str = "alternative-row";

pub(super) struct AlternativeList {
    document: Entity<Workspace>,
    pictures: Entity<AlternativePictures>,
    focus: FocusHandle,
    /// With when they were changed last.
    rows: Vec<(Alternative, SharedString)>,
    open: ChangeId,
    selected: ChangeId,
    shows_deleted: bool,
    renaming: Option<Rename>,
    problem: Option<SharedString>,
    scroll: ScrollHandle,
    _watching: [Subscription; 3],
}

struct Rename {
    id: ChangeId,
    original: String,
    editor: widgets::Editor,
}

impl EventEmitter<DismissEvent> for AlternativeList {}

fn rows(session: &Session) -> Vec<(Alternative, SharedString)> {
    let last = session.editor().last_changes();
    let mut rows = Vec::new();
    for it in session.alternatives() {
        let time = date(last[&it.id]);
        rows.push((it, time));
    }
    rows
}

/// The time below all pictures: how wide a second is, and how many are between two lines.
#[derive(Clone, Copy)]
struct Axis {
    second: f32,
    step: u32,
}

impl Axis {
    fn of(longest: f64) -> Self {
        const STEPS: [u32; 13] = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1_800, 3_600];
        /// Between two numbers.
        const DISTANCE: f32 = 58.0;
        // The end of the longest one can be seen as well.
        let second = PICTURE / (longest * 1.05) as f32;
        let mut steps = STEPS.into_iter();
        let step = steps.find(|step| *step as f32 * second >= DISTANCE);
        let step = step.unwrap_or_else(|| (DISTANCE / second / 3_600.0).ceil() as u32 * 3_600);
        Self { second, step }
    }

    /// The seconds, and where they are.
    fn lines(self) -> impl Iterator<Item = (u32, f32)> {
        let lines = (0..).map(move |line| line * self.step);
        lines
            .map(move |seconds| (seconds, seconds as f32 * self.second))
            .take_while(|(_, x)| *x < PICTURE)
    }
}

/// In one line. What is not as in Main is brighter.
fn facts(song: &Picture, main: Option<&Picture>, all: &[fn(&Picture) -> Option<String>]) -> Div {
    let bright = HighlightStyle::color(theme::text());
    let (mut text, mut marks) = (String::new(), Vec::new());
    for fact in all {
        let Some(it) = fact(song) else { continue };
        if !text.is_empty() {
            text += "  ·  ";
        }
        let start = text.len();
        text += &it;
        if main.is_some_and(|main| fact(main).as_ref() != Some(&it)) {
            marks.push((start..text.len(), bright));
        }
    }
    let text = StyledText::new(text).with_highlights(marks);
    let line = div().truncate().text_size(px(12.0));
    line.text_color(theme::text_dim()).child(text)
}

/// Rename, Delete and Restore stand in all rows, but are only drawn as buttons in the one
/// under the pointer.
fn row_button(name: &str, index: usize, label: &'static str, is_on: bool) -> Stateful<Div> {
    let dim = theme::text_dim();
    let button = widgets::frame(format!("alternative-{name}-{index}"), label)
        .w(px(94.0))
        .text_size(px(13.0))
        // Or the row would end the name that is typed.
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        });
    match is_on {
        true => button
            .text_color(dim)
            .cursor_pointer()
            .group_hover(GROUP, |it| {
                it.bg(theme::control()).text_color(theme::text())
            })
            .hover(|it| it.bg(theme::control_hover()).text_color(theme::text())),
        false => button.text_color(dim.opacity(0.5)),
    }
}

impl AlternativeList {
    pub fn new(
        document: Entity<Workspace>,
        pictures: Entity<AlternativePictures>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        pictures.update(cx, |it, _| it.want());
        let session = document.read(cx).session();
        let open = session.editor().alternative();
        let this = Self {
            focus,
            rows: rows(session),
            open,
            selected: open,
            shows_deleted: false,
            renaming: None,
            problem: None,
            scroll: ScrollHandle::new(),
            _watching: [
                cx.observe(&pictures, |_, _, cx| cx.notify()),
                cx.subscribe_in(
                    &document,
                    window,
                    |this, _, _: &ProjectChanged, window, cx| {
                        this.refresh(window, cx);
                    },
                ),
                cx.subscribe_in(
                    &pictures,
                    window,
                    |this, _, _: &WorkElsewhere, window, cx| {
                        this.refresh(window, cx);
                    },
                ),
            ],
            pictures,
            document,
        };
        this.show_selected();
        this
    }

    fn in_main_list(&self, it: &Alternative) -> bool {
        !it.is_gone || it.id == self.open
    }

    fn shown(&self) -> impl Iterator<Item = &(Alternative, SharedString)> {
        self.rows.iter().filter(|(it, _)| self.in_main_list(it))
    }

    /// Somebody can have deleted what is selected, and the name that is typed there.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rows = rows(self.document.read(cx).session());
        let selected_is_shown = self.shown().any(|(it, _)| it.id == self.selected);
        let can_keep_renaming = self.renaming.as_ref().is_none_or(|rename| {
            self.rows
                .iter()
                .any(|(it, _)| it.id == rename.id && !it.is_gone)
        });
        if !selected_is_shown || !can_keep_renaming {
            self.select_open(window, cx);
        }
        self.pictures.update(cx, |it, _| it.want());
        cx.notify();
    }

    fn select_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.renaming = None;
        self.focus.focus(window, cx);
        self.select(self.open, cx);
        self.show_selected();
    }

    fn select(&mut self, id: ChangeId, cx: &mut Context<Self>) {
        self.selected = id;
        self.problem = None;
        cx.notify();
    }

    /// Its place in the list.
    fn place(&self) -> usize {
        let mut shown = self.shown();
        shown
            .position(|(it, _)| it.id == self.selected)
            .unwrap_or(0)
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let ids: Vec<_> = self.shown().map(|(it, _)| it.id).collect();
        let there = self.place().saturating_add_signed(by).min(ids.len() - 1);
        self.select(ids[there], cx);
        self.show_selected();
    }

    fn show_selected(&self) {
        self.scroll.scroll_to_item(self.place());
    }

    /// Returns whether it was done.
    fn edit(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Session) -> Result<(), SessionError>,
    ) -> bool {
        let result = self.document.update(cx, |w, cx| w.attempt(cx, edit));
        self.problem = (result.err()).map(|problem| words::say(&problem.to_string()).into());
        self.rows = rows(self.document.read(cx).session());
        cx.notify();
        self.problem.is_none()
    }

    fn rename(&mut self, id: ChangeId, window: &mut Window, cx: &mut Context<Self>) {
        // Once more in the same row changes nothing.
        if self.renaming.as_ref().is_some_and(|it| it.id == id) {
            return;
        }
        let Some((it, _)) = self.shown().find(|(it, _)| it.id == id && !it.is_gone) else {
            return;
        };
        let close = |this: &mut Self| {
            this.renaming = None;
            this.problem = None;
        };
        let name = it.name.clone();
        // Whatever is typed in another row ends, and the list gets the keys back afterwards.
        self.renaming = None;
        self.focus.focus(window, cx);
        let editor = widgets::Editor::open(name.clone(), window, cx, Self::accept_name, close);
        self.renaming = Some(Rename {
            id,
            original: name,
            editor,
        });
        self.select(id, cx);
    }

    /// Somebody else can have given it another name meanwhile. That stays if nothing was typed.
    fn accept_name(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        let Some(rename) = &self.renaming else {
            return true;
        };
        if name.trim() == rename.original.as_str() {
            return true;
        }
        let id = rename.id;
        self.edit(cx, |session| session.rename_alternative(id, name))
    }

    fn can_delete(&self, id: ChangeId) -> bool {
        id != self.open && id != ChangeId::MAIN
    }

    fn delete(&mut self, id: ChangeId, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_delete(id) && self.edit(cx, |session| session.delete_alternative(id)) {
            self.select_open(window, cx);
        }
    }

    /// Keeps a name that is still typed, as Return does.
    fn done(&mut self, cx: &mut Context<Self>) {
        if let Some(rename) = &self.renaming {
            let name = rename.editor.field.read(cx).text().to_owned();
            if !self.accept_name(&name, cx) {
                return;
            }
        }
        cx.emit(DismissEvent);
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
            "up" => self.step(-1, cx),
            "down" => self.step(1, cx),
            "enter" | "escape" if !widgets::is_held(event, cx) => cx.emit(DismissEvent),
            "backspace" | "delete" => self.delete(self.selected, window, cx),
            // Musical Typing would play it.
            _ => {}
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    /// The name, or the field in which it is typed.
    fn render_name(&self, it: &Alternative) -> Div {
        if let Some(rename) = self.renaming.as_ref().filter(|rename| rename.id == it.id) {
            return div()
                .debug_selector(|| "alternative-name".into())
                // Or the row would take the keys away from it.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(rename.editor.field.clone());
        }
        let name = div().min_w_0().truncate().text_size(px(14.0));
        div()
            .h(px(22.0))
            .flex()
            .items_center()
            .gap_2()
            .child(name.font_weight(FontWeight::SEMIBOLD).child(shown_name(it)))
            .when(it.id == self.open, |name| {
                let status = if it.is_gone {
                    widgets::text("alternative-deleted-status", t!("Deleted"))
                        .text_color(theme::text_dim())
                } else {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .text_color(theme::accent())
                        .child(icon(Icon::Check, 12.0, theme::accent()))
                        .child(t!("Open" as alternatives))
                };
                name.child(status.flex_none().text_size(px(11.0)))
            })
    }

    fn render_buttons(&self, index: usize, it: &Alternative, cx: &Context<Self>) -> Div {
        let id = it.id;
        let buttons = div().flex().flex_col().gap(px(4.0));
        if it.is_gone {
            let restore = cx.listener(move |this, _, _, cx| {
                this.edit(cx, |session| session.restore_alternative(id));
            });
            return buttons
                .child(row_button("restore", index, t!("Restore"), true).on_click(restore));
        }
        if id == ChangeId::MAIN {
            return buttons;
        }
        let rename = cx.listener(move |this, _, window, cx| this.rename(id, window, cx));
        let delete = cx.listener(move |this, _, window, cx| this.delete(id, window, cx));
        let can_delete = self.can_delete(id);
        buttons
            .child(row_button("rename", index, t!("Rename"), true).on_click(rename))
            .child(
                row_button("delete", index, t!("Delete"), can_delete)
                    .when(can_delete, |button| button.on_click(delete)),
            )
    }

    fn render_row(
        &self,
        index: usize,
        (it, time): &(Alternative, SharedString),
        pictures: &Pictures,
        cx: &Context<Self>,
    ) -> Div {
        let (id, is_selected) = (it.id, self.selected == it.id);
        let in_main_list = self.in_main_list(it);
        let known = pictures.of(it);
        let main = pictures.main.as_ref().map(|it| &it.picture);
        let when = time.clone();
        let time = small(time.clone())
            .debug_selector(move || format!("alternative-date-{index}-{when}"))
            .text_size(px(11.0))
            .mt(px(2.0));
        let text = div()
            .w(px(LEFT - EDGE - 12.0))
            .flex()
            .flex_col()
            .child(self.render_name(it))
            .children(known.map(|it| {
                let first: [fn(&Picture) -> _; 3] = [
                    |it| Some(it.tempo_text()),
                    Picture::key_text,
                    |it| Some(it.length_text()),
                ];
                facts(&it.picture, main, &first)
            }))
            .children(known.map(|it| {
                let second: [fn(&Picture) -> _; 2] =
                    [|it| Some(it.bars_text()), |it| Some(it.tracks_text())];
                facts(&it.picture, main, &second)
            }))
            .when(it.needs_update, |text| {
                text.child(small(t!("Needs a newer Moss")))
            })
            .child(time);
        let line = div().absolute().top_0().left_0().right_0().h(px(1.0));
        let bar = div()
            .absolute()
            .left(px(8.0))
            .top(px((ROW - HEIGHT) / 2.0))
            .w(px(3.0))
            .h(px(HEIGHT))
            .rounded(px(1.0))
            .bg(theme::text());
        let row = div()
            .debug_selector(move || format!("alternative-{index}"))
            .group(GROUP)
            .relative()
            .flex_none()
            .h(px(ROW))
            .pl(px(EDGE))
            .flex()
            .items_center()
            .when(is_selected, |row| row.bg(theme::card()))
            .when(in_main_list, |row| {
                row.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        // Also ends a rename.
                        this.focus.focus(window, cx);
                        this.select(id, cx);
                    }),
                )
            })
            .child(line.bg(theme::divider()))
            .when(is_selected, |row| row.child(bar))
            .child(text.when(!in_main_list, |text| text.opacity(0.6)))
            .child(
                div()
                    .ml(px(12.0))
                    .w(px(PICTURE))
                    .h(px(HEIGHT))
                    .when(it.is_gone, |picture| picture.opacity(0.5))
                    .children(known.map(|it| pictures.draw(it))),
            )
            .child(self.render_buttons(index, it, cx).ml(px(16.0)));
        widgets::findable(row, format!("alternative-{index}"), shown_name(it))
    }

    fn render_foot(&self, cx: &Context<Self>) -> Div {
        let sign = match self.shows_deleted {
            true => Icon::Chevron,
            false => Icon::ChevronRight,
        };
        let has_deleted = self.rows.iter().any(|(it, _)| !self.in_main_list(it));
        let deleted = has_deleted.then(|| {
            let title = div()
                .id("alternatives-deleted")
                .debug_selector(|| "alternatives-deleted".into())
                .relative()
                .flex_none()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(12.0))
                .text_color(theme::text().opacity(0.8))
                .cursor_pointer()
                .child(icon(sign, 12.0, theme::text().opacity(0.8)))
                .child(t!("Deleted Alternatives"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.shows_deleted = !this.shows_deleted;
                    if this.shows_deleted {
                        this.scroll.scroll_to_item(this.shown().count());
                    }
                    cx.notify();
                }));
            widgets::findable(title, "alternatives-deleted", t!("Deleted Alternatives"))
        });
        let done = widgets::primary("alternatives-done", t!("Done"))
            .w(px(84.0))
            .h(px(28.0))
            .rounded(px(7.0))
            .on_click(cx.listener(|this, _, _, cx| this.done(cx)));
        let middle = div().flex_1().min_w_0().text_right();
        div()
            .flex_none()
            .h(px(FOOT))
            .px(px(EDGE))
            .flex()
            .items_center()
            .gap(px(16.0))
            .rounded_b(px(CORNER))
            .bg(theme::panel())
            .border_t_1()
            .border_color(theme::divider())
            .children(deleted)
            .child(middle.children(self.problem.clone().map(problem)))
            .child(done)
    }
}

/// Draws it only if something in it has changed, and not in each frame while the song plays.
pub(super) struct Kept(pub Entity<AlternativeList>);

impl Render for Kept {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let place = StyleRefinement::default().absolute().inset_0();
        self.0.clone().cached(place)
    }
}

/// Those that are shown, as far as they are known.
struct Pictures {
    all: Vec<(ChangeId, Rc<Known>)>,
    main: Option<Rc<Known>>,
    axis: Axis,
    lanes: Rc<[TrackId]>,
}

impl Pictures {
    fn new<'a>(all: &AlternativePictures, shown: impl Iterator<Item = &'a Alternative>) -> Self {
        let shown = shown.filter_map(|it| Some((it.id, all.get(it.id)?.clone())));
        let all: Vec<_> = shown.collect();
        let songs = || all.iter().map(|(_, it)| &it.picture);
        let longest = songs().map(Picture::width_in_seconds).fold(1.0, f64::max);
        let main = all.iter().find(|(id, _)| *id == ChangeId::MAIN);
        Self {
            main: main.map(|(_, it)| it.clone()),
            axis: Axis::of(longest),
            lanes: rows_of(songs()).into(),
            all,
        }
    }

    fn of(&self, it: &Alternative) -> Option<&Rc<Known>> {
        let known = self.all.iter().find(|(id, _)| *id == it.id);
        known.map(|(_, known)| known)
    }

    fn draw(&self, it: &Rc<Known>) -> impl IntoElement + use<> {
        let (it, lanes, axis) = (it.clone(), self.lanes.clone(), self.axis);
        let end = self.main.as_ref().map(|main| main.picture.seconds as f32);
        let end = end.filter(|end| *end > 0.0);
        let paint = move |place: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            let left = place.left();
            let lines = axis.lines().skip(1).map(|(_, x)| left + px(x));
            let scale = Scale::of_seconds(&it.picture, left, px(axis.second));
            it.paint(place, &lanes, &scale, lines, window);
            // Where Main ends.
            if let Some(end) = end {
                let end = left + px(end * axis.second);
                paint_line(end, place, gpui::white().opacity(0.22), window);
            }
        };
        canvas(|_, _, _| (), paint).size_full()
    }

    /// The time above the pictures.
    fn ruler(&self) -> Div {
        const LABEL: f32 = 56.0;
        let mark = |(seconds, x): (u32, f32)| {
            let label = small(clock_text(seconds.into()))
                .absolute()
                .top(px(46.0))
                .w(px(LABEL))
                .text_size(px(11.0));
            let line = div()
                .absolute()
                .left(px(x))
                .top(px(HEAD - 7.0))
                .w(px(1.0))
                .h(px(7.0))
                .bg(gpui::white().opacity(0.2));
            let label = match seconds {
                0 => label.left_0(),
                _ => label.left(px(x - LABEL / 2.0)).text_center(),
            };
            [label, line]
        };
        let marks = (!self.all.is_empty()).then(|| self.axis.lines().flat_map(mark));
        div()
            .absolute()
            .left(px(LEFT))
            .top_0()
            .children(marks.into_iter().flatten())
    }
}

impl Render for AlternativeList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_shown = |it: &Alternative| self.in_main_list(it) || self.shows_deleted;
        let shown = self.rows.iter().map(|(it, _)| it).filter(|it| is_shown(it));
        let pictures = Pictures::new(self.pictures.read(cx), shown);
        let all = || self.rows.iter().enumerate();
        let there = all().filter(|(_, (it, _))| self.in_main_list(it));
        let deleted = all().filter(|(_, (it, _))| self.shows_deleted && !self.in_main_list(it));
        let rows = there.chain(deleted);
        let rows: Vec<_> = rows
            .map(|(index, row)| self.render_row(index, row, &pictures, cx))
            .collect();
        let head = div()
            .relative()
            .flex_none()
            .h(px(HEAD))
            .px(px(EDGE))
            .pt(px(16.0))
            .text_size(px(17.0))
            .font_weight(FontWeight::SEMIBOLD)
            .child(t!("Edit Alternatives"))
            .child(pictures.ruler().font_weight(FontWeight::NORMAL));
        let room = f32::from(window.viewport_size().height) - HEAD - FOOT - 2.0 * AROUND;
        let list = div()
            .id("alternative-rows")
            .debug_selector(|| "alternative-rows".into())
            .flex()
            .flex_col()
            .max_h(px(room.max(ROW)))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .bg(theme::panel())
            .children(rows);
        let dialog = empty_dialog("edit-alternatives")
            .w(px(WIDTH))
            .rounded(px(CORNER))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(head)
            .child(list)
            .child(self.render_foot(cx));
        over_window(dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_of_the_time_have_room_and_the_longest_song_ends_before_the_edge() {
        let axis = Axis::of(91.4);
        let lines: Vec<_> = axis.lines().map(|(seconds, _)| seconds).collect();
        assert_eq!(lines, [0, 15, 30, 45, 60, 75, 90]);
        for longest in [2.0, 16.0, 240.0, 3_000.0, 90_000.0] {
            let axis = Axis::of(longest);
            assert!(longest as f32 * axis.second < PICTURE);
            let lines: Vec<_> = axis.lines().map(|(_, x)| x).collect();
            assert!(
                lines.windows(2).all(|it| it[1] - it[0] >= 58.0),
                "{longest}"
            );
            assert!((3..9).contains(&lines.len()), "{longest}: {}", lines.len());
        }
    }
}
