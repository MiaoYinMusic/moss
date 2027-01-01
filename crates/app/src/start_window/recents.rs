//! The recent songs. One of them is on the stage.

use gpui::{ClickEvent, Context, Div, FontWeight, Stateful, Window, div, prelude::*, px, rgb};

use super::{Recent, StartEvent, StartWindow, dim, folder, heading, small_button, stage};
use crate::song_picture::{self, Picture};
use crate::widgets::icons::{Icon, icon};
use crate::{widgets, widgets::theme};

pub(super) const ROW: f32 = 43.;
/// Around the list, together with the heading.
const REST: f32 = 60.;
/// For the names of those who share a song, if the window has it.
const PEOPLE: f32 = 188.;
const WIDE: f32 = 960.;

/// If the rows of this height do not fit, they are a little lower or higher, so that a third of
/// one shows that the list goes on.
pub(super) fn row_height(row: f32, rows: usize, room: f32) -> f32 {
    if rows as f32 * row <= room {
        return row;
    }
    room / ((room / row - 1. / 3.).round().max(1.) + 1. / 3.)
}

/// At the left edge of the row that is on the stage.
pub(super) fn mark() -> Div {
    div()
        .absolute()
        .left_0()
        .top(px(7.))
        .bottom(px(7.))
        .w(px(3.))
        .rounded(px(2.))
        .bg(theme::text())
}

impl StartWindow {
    pub(super) fn recents(&self, window: &Window, cx: &Context<Self>) -> Div {
        let recents = &self.data.recents;
        let height = row_height(ROW, recents.len(), stage::room_below(window) - REST);
        let rows = recents.iter().enumerate();
        let list = div()
            .id("recents")
            .debug_selector(|| "recents".into())
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .when(recents.is_empty(), |list| {
                list.child(dim(t!("No recent projects.").into()).px_2())
            })
            .children(rows.map(|(i, recent)| {
                let row = self.recent(i, recent, window, cx);
                row.flex_none().h(px(height))
            }));
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .px(px(16.))
            .pt(px(16.))
            .pb(px(12.))
            .child(
                heading(t!("Recent Projects"))
                    .h(px(22.))
                    .mx(px(8.))
                    .mb(px(10.)),
            )
            .child(list)
    }

    fn recent(
        &self,
        i: usize,
        recent: &Recent,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let is_on_stage = self.stage.as_ref() == Some(&recent.path);
        let (path, chosen) = (recent.path.clone(), recent.path.clone());
        let color = rgb(if recent.missing { 0xa0a4a6 } else { 0xacb0b2 });
        let folder = folder(path.parent().unwrap_or(&path));
        let folder = folder
            .debug_selector(move || format!("recent-folder-{i}"))
            .mt(px(1.))
            .text_size(px(11.5))
            .text_color(color);
        let width = f32::from(window.viewport_size().width);
        // Without much room it is for the name. The rest is also on the stage.
        let is_wide = width >= WIDE;
        let is_lit = is_on_stage && self.is_in_list(window);
        let behind = if is_lit {
            theme::card()
        } else {
            theme::panel()
        };
        let people = if is_wide {
            let people = self.people(recent, 22., behind);
            let room = (PEOPLE + (width - WIDE) * 0.3).min(340.);
            people.map(|it| it.w(px(room)).flex_none().gap(px(7.)).into_any_element())
        } else {
            self.badges(recent, 22., 2, behind)
                .map(|it| it.into_any_element())
        };
        let (when, when_room) = match recent.when.split_once(" · ") {
            Some((day, _)) if !is_wide => (day.to_owned(), 78.),
            _ => (recent.when.clone(), 128.),
        };
        let forget = small_button(format!("forget-{i}"), t!("Remove from List"))
            .mr(px(8.))
            .text_color(theme::text())
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(StartEvent::Forget { path: path.clone() });
            }));
        let name = div()
            .id("name")
            .debug_selector(move || format!("recent-name-{i}"))
            .truncate()
            .text_size(px(13.5))
            .font_weight(FontWeight::MEDIUM)
            .tooltip(widgets::tip(recent.name.clone()))
            .child(recent.name.clone());
        let names = div().flex_1().min_w_0().child(name).child(folder);
        let row = div()
            .id("row")
            .debug_selector(move || format!("recent-{i}"))
            .group(stage::ROW)
            .relative();
        let row = widgets::findable(row, "recent", recent.name.clone())
            .size_full()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(8.))
            .rounded(px(7.))
            .text_size(px(12.))
            .when(is_lit, |row| row.bg(theme::card()))
            .when(is_on_stage, |row| row.child(mark()))
            .when(recent.missing, |row| row.text_color(color))
            .child(self.small_picture(recent))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(names)
                    .map(|it| match recent.missing {
                        true if is_wide => it.child(forget),
                        true => it,
                        false => it.children(people),
                    }),
            )
            .child(
                // A date is longer in other languages.
                dim(when)
                    .debug_selector(move || format!("recent-when-{i}"))
                    .flex_none()
                    .min_w(px(when_room))
                    .text_right(),
            )
            .cursor_pointer()
            .hover(|style| style.bg(theme::card()))
            .on_any_mouse_down(cx.listener({
                let subject = super::Subject::Project(recent.path.clone());
                move |this, event, window, cx| this.open_menu_of(&subject, event, window, cx)
            }))
            .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                this.stage = Some(chosen.clone());
                this.give_keys(true, window, cx);
                if click.click_count() == 2 {
                    this.open_stage(cx);
                }
            }));
        let line = div()
            .absolute()
            .top_0()
            .left(px(8.))
            .right(px(8.))
            .h(px(1.));
        div()
            .id(i)
            .relative()
            .child(row)
            .when(i > 0, |it| it.child(line.bg(gpui::white().opacity(0.055))))
    }

    fn small_picture(&self, recent: &Recent) -> Div {
        let place = div()
            .relative()
            .flex_none()
            .w(px(68.))
            .h(px(31.))
            .rounded(px(song_picture::CORNER))
            .bg(rgb(0x121415))
            .overflow_hidden();
        let sign = match self.pictures.get(&recent.path) {
            _ if recent.missing => icon(Icon::MissingFile, 18., theme::text_dim()),
            Some(Err(_)) => icon(Icon::Warning, 18., theme::cycle()),
            Some(Ok(picture)) => {
                let warning = icon(Icon::Warning, 14., theme::cycle());
                // Dark behind it, as the regions have all colours.
                let warning = div()
                    .p(px(2.))
                    .rounded(px(4.))
                    .bg(rgb(0x121415))
                    .child(warning);
                let warning = warning.absolute().right(px(2.)).top(px(2.));
                let place = place.child(Picture::small(picture));
                return place.when(picture.is_damaged, |it| it.child(warning));
            }
            None => return place,
        };
        place.flex().items_center().justify_center().child(sign)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_as_high_as_their_number_allows() {
        assert_eq!(row_height(ROW, 6, 264.), ROW);
        assert_eq!(row_height(ROW, 7, 264.), 264. / (6. + 1. / 3.));
        assert_eq!(row_height(ROW, 7, 204.), 204. / (4. + 1. / 3.));
    }
}
