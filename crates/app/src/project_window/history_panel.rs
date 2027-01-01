//! Undo History. Only visible edits need text shaping or date formatting.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::presenters::wave_synth::change_label;
use crate::project_window::people_panel::PersonData;
use crate::widgets::icons::{Icon, icon};
use crate::{widgets, widgets::theme};
use gpui::{
    Context, Div, EventEmitter, ListAlignment, ListState, SharedString, Window, div, list,
    prelude::*, px,
};

#[derive(Clone)]
pub struct HistoryLine {
    pub id: [u8; 16],
    pub person: PersonData,
    /// In English, unless an agent has written it or a part of it.
    pub label: String,
    pub time: SystemTime,
    pub undone: bool,
    pub saved: bool,
    pub conflict: bool,
    pub can_undo: bool,
    pub by_agent: bool,
    pub detail: Option<Detail>,
    pub fold: Option<Fold>,
}

impl HistoryLine {
    /// Finds the same row again after something new. A line for several steps and its first part
    /// have the same newest step, and another one can join them.
    fn row(&self) -> (bool, [u8; 16]) {
        match self.fold {
            Some(Fold::Whole { id, .. }) => (false, id),
            Some(Fold::Part { .. }) => (true, self.id),
            None => (false, self.id),
        }
    }
}

/// What a step in the mixer has moved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detail {
    /// The tracks, as they are called now.
    pub of: String,
    /// The old and the new value. Empty if the label says it, or if there are several.
    pub value: String,
}

/// Several steps that moved the same control in a row. The parts come right after the whole
/// line, and are only shown once it is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fold {
    /// `id` is the oldest step.
    Whole {
        id: [u8; 16],
        steps: usize,
    },
    Part {
        of: [u8; 16],
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryEvent {
    /// With all steps that this line stands for.
    Undo {
        id: [u8; 16],
    },
    /// One step of a [`Fold`].
    UndoPart {
        id: [u8; 16],
    },
    GoBackTo {
        id: [u8; 16],
    },
}

pub struct HistoryPanel {
    lines: Vec<HistoryLine>,
    current: Option<usize>,
    authors: Vec<usize>,
    filter: Option<usize>,
    choosing: bool,
    visible: Vec<usize>,
    /// The folds that show their parts.
    open: HashSet<[u8; 16]>,
    /// The labels in the language of the window. That takes too long for all of them at once,
    /// and for each time that a line is drawn.
    said: HashMap<String, SharedString>,
    list: ListState,
}

impl Default for HistoryPanel {
    fn default() -> Self {
        Self {
            lines: Vec::new(),
            current: None,
            authors: Vec::new(),
            filter: None,
            choosing: false,
            visible: Vec::new(),
            open: HashSet::new(),
            said: HashMap::new(),
            list: ListState::new(0, ListAlignment::Top, px(100.)),
        }
    }
}

impl EventEmitter<HistoryEvent> for HistoryPanel {}

impl HistoryPanel {
    pub fn lines(&self) -> &[HistoryLine] {
        &self.lines
    }

    /// For somebody who opens it, or another alternative.
    pub fn go_to_top(&mut self) {
        self.choosing = false;
        self.list.scroll_to(gpui::ListOffset::default());
    }

    /// Most recent first, in server order. Clocks can disagree. The line at the top stays there,
    /// unless it is the newest one.
    pub fn set_data(&mut self, lines: Vec<HistoryLine>, cx: &mut Context<Self>) {
        let mut top = self.list.logical_scroll_top();
        let anchor = self.visible.get(top.item_ix).map(|&i| self.lines[i].row());
        self.current = lines.iter().position(|line| !line.undone);
        // A person and an agent working for them have different labels
        // but the same person id. Let the user filter them separately.
        let mut seen = HashSet::new();
        self.authors = (0..lines.len())
            .filter(|&i| seen.insert((lines[i].person.id, lines[i].person.name.as_str())))
            .collect();
        let filter = self.filter.and_then(|old| {
            let previous = &self.lines[old].person;
            self.authors.iter().copied().find(|&i| {
                let p = &lines[i].person;
                p.id == previous.id && p.name == previous.name
            })
        });
        self.lines = lines;
        self.apply_filter(filter, cx);
        if (top.item_ix != 0 || top.offset_in_item != px(0.)) && !self.visible.is_empty() {
            top.item_ix = self
                .visible
                .iter()
                .position(|&i| Some(self.lines[i].row()) == anchor)
                .unwrap_or(top.item_ix.min(self.visible.len() - 1));
            self.list.scroll_to(top);
        }
    }

    fn apply_filter(&mut self, filter: Option<usize>, cx: &mut Context<Self>) {
        self.filter = filter;
        self.find_visible();
        self.list.reset(self.visible.len());
        cx.notify();
    }

    fn find_visible(&mut self) {
        let is_visible = |line: &HistoryLine| {
            let by_author = self.filter.is_none_or(|index| {
                let (a, b) = (&self.lines[index].person, &line.person);
                a.id == b.id && a.name == b.name
            });
            by_author && !matches!(line.fold, Some(Fold::Part { of }) if !self.open.contains(&of))
        };
        let visible = (0..self.lines.len()).filter(|&i| is_visible(&self.lines[i]));
        self.visible = visible.collect();
    }

    /// Shows or hides the parts of the fold in this row, and leaves the list where it is.
    fn toggle_fold(&mut self, index: usize, cx: &mut Context<Self>) {
        let line = self.visible.get(index).map(|&i| &self.lines[i]);
        let Some(Fold::Whole { id, steps }) = line.and_then(|line| line.fold) else {
            return;
        };
        let below = index + 1;
        if self.open.remove(&id) {
            self.list.splice(below..below + steps, 0);
        } else {
            self.open.insert(id);
            self.list.splice(below..below, steps);
        }
        self.find_visible();
        cx.notify();
    }

    fn filter_button(&self, cx: &Context<Self>) -> Div {
        let author = self.filter.map(|i| &self.lines[i].person);
        let label = author.map_or(t!("Everyone"), |person| &person.name);
        widgets::panel_title(t!("Undo History")).child(
            div().flex_1().min_w_0().flex().justify_end().child(
                div()
                    .id("filter")
                    .debug_selector(|| "filter".into())
                    .flex()
                    .min_w_0()
                    .gap_1()
                    .items_center()
                    .h(px(24.))
                    .px_2()
                    .rounded_md()
                    .bg(theme::control())
                    .hover(|s| s.bg(theme::control_hover()))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.choosing = !this.choosing;
                        cx.notify();
                    }))
                    .child(div().min_w_0().truncate().text_xs().child(label.to_owned()))
                    .child(widgets::chevron()),
            ),
        )
    }

    fn filters(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let options = std::iter::once(None).chain(self.authors.iter().copied().map(Some));
        div()
            .id("authors")
            .max_h(px(140.))
            .overflow_y_scroll()
            .bg(theme::lane())
            .children(options.enumerate().map(|(index, id)| {
                let person = id.map(|i| &self.lines[i].person);
                div()
                    .id(("author", index))
                    .debug_selector(move || format!("author-{index}"))
                    .px_3()
                    .h(px(26.))
                    .flex()
                    .gap_2()
                    .items_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::control_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choosing = false;
                        this.apply_filter(id, cx);
                    }))
                    .child(widgets::check(id == self.filter))
                    .children(person.map(|p| dot(p.colour)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(person.map_or(t!("Everyone"), |p| &p.name).to_owned()),
                    )
            }))
    }

    fn row(&mut self, index: usize, cx: &Context<Self>) -> Div {
        let i = self.visible[index];
        let line = &self.lines[i];
        let id = line.id;
        let label = match line.by_agent {
            true => line.label.clone().into(),
            false => (self.said.entry(line.label.clone()))
                .or_insert_with_key(|label| change_label(label).into())
                .clone(),
        };
        let (day, clock) = local_time(line.time);
        let is_part = matches!(line.fold, Some(Fold::Part { .. }));
        // Parts can be older than the line below them.
        let mut above = self.visible[..index].iter().rev().map(|&i| &self.lines[i]);
        let above = above.find(|line| !matches!(line.fold, Some(Fold::Part { .. })));
        let first = !is_part && above.is_none_or(|above| local_time(above.time).0 != day);
        let current = self.current == Some(i);
        // The first part is the same step as the line above it.
        let part = if is_part { "part-" } else { "" };
        let author = || {
            div()
                .flex()
                .items_center()
                .gap_1()
                .h(px(24.))
                .text_xs()
                .child(dot(line.person.colour))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .child(line.person.name.clone()),
                )
        };
        let row = div()
            .group("edit")
            .relative()
            .px(px(10.))
            .when(is_part, |row| row.pl(px(26.)))
            .py_1()
            .border_l_2()
            .border_color(if current {
                theme::accent()
            } else {
                theme::panel()
            })
            .when(current, |row| {
                row.bg(theme::control()).debug_selector(|| "current".into())
            })
            .when(line.undone, |row| row.text_color(theme::text_dim()))
            .hover(|s| s.bg(theme::control_hover()))
            .child(
                author()
                    .group_hover("edit", |s| s.invisible())
                    .when(current, |row| row.child(t!("Current")))
                    .when(line.undone, |row| row.child(t!("Undone")))
                    .child(div().flex_none().text_color(theme::text_dim()).child(clock)),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .when(line.conflict, |row| {
                        row.child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(theme::cycle())
                                .child(t!("Conflict")),
                        )
                    })
                    .when(line.saved, |row| {
                        row.text_color(theme::accent())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                    })
                    .child(widgets::text("history-label", label).truncate()),
            )
            .children(self.detail(index, line, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .h(px(24.))
                    .text_xs()
                    .absolute()
                    .top_1()
                    .left(px(if is_part { 24. } else { 8. }))
                    .right_2()
                    .invisible()
                    .group_hover("edit", |s| s.visible())
                    .when(line.can_undo, |row| {
                        row.child(
                            widgets::button(
                                format!("undo-{part}{}", u128::from_be_bytes(id)),
                                t!("Undo"),
                            )
                            .debug_selector(move || format!("undo-edit-{index}"))
                            .on_click(cx.listener(
                                move |_, _, _, cx| {
                                    cx.emit(match is_part {
                                        true => HistoryEvent::UndoPart { id },
                                        false => HistoryEvent::Undo { id },
                                    })
                                },
                            )),
                        )
                    })
                    .child(
                        widgets::toggle(
                            format!("go-back-{part}{}", u128::from_be_bytes(id)),
                            t!("Go Back to Here"),
                            true,
                        )
                        .debug_selector(move || format!("restore-{index}"))
                        .on_click(
                            cx.listener(move |_, _, _, cx| cx.emit(HistoryEvent::GoBackTo { id })),
                        ),
                    ),
            );
        div()
            .debug_selector(move || format!("edit-{index}"))
            .when(first, |item| {
                item.child(
                    div()
                        .px_3()
                        .py_1()
                        .bg(theme::lane())
                        .text_xs()
                        .text_color(theme::text_dim())
                        .child(day),
                )
            })
            .child(row)
    }
}

impl HistoryPanel {
    /// The tracks, what became of the value, and how many steps this line stands for.
    fn detail(&self, index: usize, line: &HistoryLine, cx: &Context<Self>) -> Option<Div> {
        let detail = line.detail.as_ref()?;
        let fold = match line.fold {
            Some(Fold::Whole { id, steps }) => Some((self.open.contains(&id), steps)),
            _ => None,
        };
        let row = div()
            .flex()
            .items_center()
            .gap_2()
            .min_h(px(18.))
            .text_xs()
            .text_color(theme::text_dim())
            .child(
                widgets::text("history-track", detail.of.clone())
                    .min_w_0()
                    .truncate(),
            )
            .when(!detail.value.is_empty(), |row| {
                row.child(widgets::text("history-value", detail.value.clone()).flex_none())
            })
            .children(fold.map(|(is_open, steps)| {
                let sign = match is_open {
                    true => Icon::Chevron,
                    false => Icon::ChevronRight,
                };
                let label = t!(steps, "{n} change" | "{n} changes");
                let button = div()
                    .id(("history-fold", index))
                    .debug_selector(move || format!("fold-{index}"))
                    .ml_auto()
                    .flex_none()
                    .flex()
                    .items_center()
                    .rounded_sm()
                    .pl_1()
                    .cursor_pointer()
                    .hover(|s| s.text_color(theme::text()))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_fold(index, cx)))
                    .child(label.clone())
                    .child(icon(sign, 12., theme::text_dim()));
                widgets::findable(button, format!("fold-{index}"), label)
            }));
        Some(row)
    }
}

fn dot(colour: gpui::Hsla) -> Div {
    div().size(px(8.)).rounded_full().flex_none().bg(colour)
}

impl Render for HistoryPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(280.))
            .max_w_full()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme::border())
            .bg(theme::panel())
            .text_color(theme::text())
            .text_size(px(13.0))
            .child(self.filter_button(cx))
            .when(self.choosing, |panel| panel.child(self.filters(cx)))
            .when(self.visible.is_empty(), |panel| {
                panel.child(
                    div()
                        .p_2()
                        .text_color(theme::text_dim())
                        .child(t!("No changes yet.")),
                )
            })
            .child(
                list(
                    self.list.clone(),
                    cx.processor(|this, index, _, cx| this.row(index, cx).into_any_element()),
                )
                .min_h_0()
                .flex_1(),
            )
            .when(!self.visible.is_empty(), |panel| {
                panel.child(div().p_2().flex_none()
                .border_t_1().border_color(theme::border()).text_xs().text_color(theme::text_dim())
                .child(t!("Going back adds a change you can undo. All later edits stay in history.")))
            })
    }
}

pub(crate) fn local_time(time: SystemTime) -> (String, String) {
    let Some([_, min, hour, day, month, year, ..]) = local_fields(time) else {
        return (t!("Unknown date").into(), "—".into());
    };
    let month = short_month(month);
    let year = i64::from(year) + 1900;
    (
        t!("{month} {day}, {year}", month, day, year),
        format!("{hour:02}:{min:02}"),
    )
}

/// January is 0.
fn short_month(index: i32) -> &'static str {
    [
        t!("Jan" as month),
        t!("Feb" as month),
        t!("Mar" as month),
        t!("Apr" as month),
        t!("May" as month),
        t!("Jun" as month),
        t!("Jul" as month),
        t!("Aug" as month),
        t!("Sep" as month),
        t!("Oct" as month),
        t!("Nov" as month),
        t!("Dec" as month),
    ][index as usize]
}

fn long_month(index: i32) -> &'static str {
    [
        t!("January" as month),
        t!("February" as month),
        t!("March" as month),
        t!("April" as month),
        t!("May" as month),
        t!("June" as month),
        t!("July" as month),
        t!("August" as month),
        t!("September" as month),
        t!("October" as month),
        t!("November" as month),
        t!("December" as month),
    ][index as usize]
}

/// In few words if it is read `now`.
pub(super) fn file_time(time: SystemTime, now: Option<SystemTime>) -> String {
    let Some([_, min, hour, day, month, year, _, ordinal, _]) = local_fields(time) else {
        return t!("Unknown date").into();
    };
    let year = i64::from(year) + 1900;
    let short = short_month(month);
    let date = match now.and_then(local_fields) {
        Some([_, _, _, _, _, y, _, n, _]) if i64::from(y) + 1900 == year => match n - ordinal {
            0 => t!("Today").into(),
            1 => t!("Yesterday").into(),
            _ => t!("{month} {day}", month = short, day),
        },
        Some([_, _, _, _, _, y, _, 0, _])
            if i64::from(y) + 1900 == year + 1 && month == 11 && day == 31 =>
        {
            t!("Yesterday").into()
        }
        Some(_) => t!("{month} {day}, {year}", month = short, day, year),
        None => t!(
            "{month} {day}, {year}",
            month = long_month(month),
            day,
            year
        ),
    };
    let time = format!("{hour:02}:{min:02}");
    t!("{date}, {time}", date, time)
}

/// Accounts for daylight saving at the time of the edit. None before 1970.
#[cfg(windows)]
fn local_fields(time: SystemTime) -> Option<[i32; 9]> {
    let seconds = time.duration_since(UNIX_EPOCH).ok()?.as_secs() as libc::time_t;
    // SAFETY: all-zero is valid for this plain C struct.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are to locals, and only the call writes into the second.
    let error = unsafe { libc::localtime_s(&mut tm, &seconds) };
    (error == 0).then_some([
        tm.tm_sec,
        tm.tm_min,
        tm.tm_hour,
        tm.tm_mday,
        tm.tm_mon,
        tm.tm_year,
        tm.tm_wday,
        tm.tm_yday,
        tm.tm_isdst,
    ])
}

/// Darwin's localtime_r accounts for daylight saving at the time of the edit.
/// The first nine fields of struct tm are ints, followed by the offset and zone.
#[cfg(unix)]
pub(crate) fn local_fields(time: SystemTime) -> Option<[i32; 9]> {
    #[repr(C)]
    struct Tm {
        fields: [i32; 9],
        offset: i64,
        zone: *const std::ffi::c_char,
    }
    unsafe extern "C" {
        fn localtime_r(time: &i64, result: *mut Tm) -> *mut Tm;
    }
    let seconds = match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64) - i64::from(e.duration().subsec_nanos() > 0),
    };
    let mut result = Tm {
        fields: [0; 9],
        offset: 0,
        zone: std::ptr::null(),
    };
    // SAFETY: time_t is i64 on Apple silicon. Both arguments live through
    // the call and the output is exclusively borrowed. We never use zone.
    let valid = !unsafe { localtime_r(&seconds, &mut result) }.is_null();
    valid.then_some(result.fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_window::people_panel::person;
    use gpui::{TestAppContext, size};
    use std::time::Duration;

    fn line(index: u32) -> HistoryLine {
        HistoryLine {
            id: u128::from(index).to_le_bytes(),
            person: person((index % 2) as u8),
            label: format!("Moved {index} regions"),
            time: UNIX_EPOCH + Duration::from_secs(u64::from(index) * 86400),
            undone: index == 99999,
            saved: false,
            conflict: false,
            can_undo: index.is_multiple_of(2),
            by_agent: false,
            detail: None,
            fold: None,
        }
    }

    #[test]
    fn yesterday_is_the_day_before_also_at_new_year() {
        let hour = Duration::from_secs(3600);
        // Noon on 1 January 2027, wherever this computer is.
        let noon = (0..=48)
            .map(|h| UNIX_EPOCH + Duration::from_secs(1_798_675_200) + h * hour)
            .find(|&t| matches!(local_fields(t), Some([_, _, 12, 1, 0, 127, ..])))
            .unwrap();
        let day = |january: u32| noon + 24 * hour * january - 24 * hour;
        let before = noon - 24 * hour;
        for (made, now, date) in [
            (day(1), day(1), "Today, 12:"),
            (before, day(1), "Yesterday, 12:"),
            (before - 24 * hour, day(1), "Dec 30, 2026, 12:"),
            (day(1), day(2), "Yesterday, 12:"),
            // Two days ago.
            (before, day(2), "Dec 31, 2026, 12:"),
            (day(1), day(3), "Jan 1, 12:"),
        ] {
            let text = file_time(made, Some(now));
            assert!(text.starts_with(date), "{text}");
        }
    }

    #[gpui::test]
    fn hundred_thousand_edits_filter_and_restore_by_id(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| HistoryPanel::default());
        let mut events = cx.events(&view);
        view.update(cx, |panel, cx| {
            panel.set_data((0..100000).rev().map(line).collect(), cx)
        });
        cx.simulate_resize(size(px(235.), px(500.)));
        assert!(cx.debug_bounds("current").is_some());
        assert!(cx.debug_bounds("edit-99999").is_none());
        let list = cx.read(|cx| view.read(cx).list.clone());
        list.scroll_to_end();
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert!(cx.debug_bounds("edit-99999").is_some());
        for selector in ["filter", "author-1"] {
            let p = cx.debug_bounds(selector).unwrap().center();
            cx.simulate_click(p, Default::default());
        }
        assert!(cx.debug_bounds("current").is_none());
        assert_eq!(cx.read(|cx| view.read(cx).visible.len()), 50000);
        let row = cx.debug_bounds("edit-1").unwrap();
        cx.simulate_mouse_move(row.center(), None, Default::default());
        let p = cx.debug_bounds("restore-1").unwrap().center();
        cx.simulate_click(p, Default::default());
        assert_eq!(
            events.try_recv().unwrap(),
            HistoryEvent::GoBackTo { id: line(99997).id }
        );
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn a_fold_opens_in_place_and_its_parts_act_alone(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| HistoryPanel::default());
        let mut events = cx.events(&view);
        let detail = |value: &str| {
            Some(Detail {
                of: "Bass".into(),
                value: value.into(),
            })
        };
        let of = line(2).id;
        let data = || {
            vec![
                HistoryLine {
                    detail: detail("0.0 → -6.0 dB"),
                    fold: Some(Fold::Whole { id: of, steps: 2 }),
                    ..line(4)
                },
                HistoryLine {
                    detail: detail("-3.0 → -6.0 dB"),
                    fold: Some(Fold::Part { of }),
                    ..line(4)
                },
                HistoryLine {
                    detail: detail("0.0 → -3.0 dB"),
                    fold: Some(Fold::Part { of }),
                    ..line(2)
                },
                line(0),
            ]
        };
        view.update(cx, |panel, cx| panel.set_data(data(), cx));
        cx.simulate_resize(size(px(280.), px(600.)));
        assert!(cx.debug_bounds("edit-2").is_none());
        let click = |cx: &mut gpui::VisualTestContext, row: &'static str, button| {
            let row = cx.debug_bounds(row).unwrap().center();
            cx.simulate_mouse_move(row, None, Default::default());
            let at = cx.debug_bounds(button).unwrap().center();
            cx.simulate_click(at, Default::default());
        };
        click(cx, "edit-0", "undo-edit-0");
        assert_eq!(
            events.try_recv().unwrap(),
            HistoryEvent::Undo { id: line(4).id }
        );
        click(cx, "edit-0", "fold-0");
        assert!(cx.debug_bounds("edit-3").is_some());
        click(cx, "edit-1", "undo-edit-1");
        assert_eq!(
            events.try_recv().unwrap(),
            HistoryEvent::UndoPart { id: line(4).id }
        );
        click(cx, "edit-2", "restore-2");
        assert_eq!(
            events.try_recv().unwrap(),
            HistoryEvent::GoBackTo { id: line(2).id }
        );
        // It stays open when something new comes.
        view.update(cx, |panel, cx| panel.set_data(data(), cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("edit-3").is_some());
        click(cx, "edit-0", "fold-0");
        assert!(cx.debug_bounds("edit-2").is_none());
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn an_open_fold_stays_where_it_is_when_something_new_comes(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| HistoryPanel::default());
        // Above it `new` other lines, and as the newest of its steps `newest`.
        let data = |new: u32, newest: u32| {
            let of = line(50).id;
            let steps: Vec<_> = (50..=newest).rev().collect();
            let whole = Fold::Whole {
                id: of,
                steps: steps.len(),
            };
            let folded = |step, fold| HistoryLine {
                fold: Some(fold),
                ..line(step)
            };
            let mut lines: Vec<_> = (60..60 + new).rev().map(line).collect();
            lines.push(folded(newest, whole));
            lines.extend(steps.iter().map(|step| folded(*step, Fold::Part { of })));
            lines.extend((0..50).rev().map(line));
            lines
        };
        view.update(cx, |panel, cx| panel.set_data(data(1, 51), cx));
        cx.simulate_resize(size(px(235.), px(500.)));
        view.update(cx, |panel, cx| {
            panel.toggle_fold(1, cx);
            for (row, is_part) in [(1, false), (2, true), (3, true), (4, false)] {
                panel.set_data(data(1, 51), cx);
                panel.list.scroll_to(gpui::ListOffset {
                    item_ix: row,
                    offset_in_item: px(7.),
                });
                let id = panel.lines[panel.visible[row]].id;
                panel.set_data(data(3, 51), cx);
                let top = panel.list.logical_scroll_top();
                assert_eq!((top.item_ix, top.offset_in_item), (row + 2, px(7.)));
                let now = &panel.lines[panel.visible[top.item_ix]];
                assert_eq!((now.id, now.row().0), (id, is_part));
            }
            // The line in front of its parts gets another step.
            panel.list.scroll_to(gpui::ListOffset {
                item_ix: 3,
                offset_in_item: px(7.),
            });
            panel.set_data(data(4, 52), cx);
            assert_eq!(panel.list.logical_scroll_top().item_ix, 4);
        });
    }

    #[gpui::test]
    fn a_new_step_leaves_the_list_where_it_is(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| HistoryPanel::default());
        view.update(cx, |panel, cx| {
            panel.set_data((0..1000).rev().map(line).collect(), cx)
        });
        cx.simulate_resize(size(px(235.), px(500.)));
        view.update(cx, |panel, cx| {
            panel.list.scroll_to(gpui::ListOffset {
                item_ix: 500,
                offset_in_item: px(7.),
            });
            cx.notify();
        });
        cx.run_until_parked();
        let filter = cx.debug_bounds("filter").unwrap().center();
        cx.simulate_click(filter, Default::default());
        view.update(cx, |panel, cx| {
            panel.set_data((0..=1000).rev().map(line).collect(), cx)
        });
        cx.run_until_parked();
        cx.read(|cx| {
            let panel = view.read(cx);
            let top = panel.list.logical_scroll_top();
            assert_eq!(panel.lines[panel.visible[top.item_ix]].id, line(499).id);
            assert_eq!(top.offset_in_item, px(7.));
        });
        assert!(cx.debug_bounds("author-0").is_some());
    }

    #[gpui::test]
    fn the_list_follows_new_steps_only_at_the_very_top(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| HistoryPanel::default());
        view.update(cx, |panel, cx| {
            panel.set_data((0..40).rev().map(line).collect(), cx)
        });
        cx.simulate_resize(size(px(235.), px(500.)));
        view.update(cx, |panel, cx| {
            panel.set_data((0..=40).rev().map(line).collect(), cx);
            let top = panel.list.logical_scroll_top();
            assert_eq!((top.item_ix, top.offset_in_item), (0, px(0.)));
            assert_eq!(panel.lines[panel.visible[0]].id, line(40).id);

            panel.list.scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: px(7.),
            });
            panel.set_data((0..=41).rev().map(line).collect(), cx);
            let top = panel.list.logical_scroll_top();
            assert_eq!((top.item_ix, top.offset_in_item), (1, px(7.)));
            assert_eq!(panel.lines[panel.visible[top.item_ix]].id, line(40).id);
        });
    }

    #[gpui::test]
    fn a_missing_step_leaves_the_list_at_the_same_filtered_index(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| HistoryPanel::default());
        view.update(cx, |panel, cx| {
            panel.set_data((0..100).rev().map(line).collect(), cx)
        });
        cx.simulate_resize(size(px(235.), px(500.)));
        for selector in ["filter", "author-2"] {
            let p = cx.debug_bounds(selector).unwrap().center();
            cx.simulate_click(p, Default::default());
        }
        assert!(cx.debug_bounds("author-0").is_none());
        view.update(cx, |panel, cx| {
            panel.list.scroll_to(gpui::ListOffset {
                item_ix: 8,
                offset_in_item: px(7.),
            });
            assert_eq!(panel.lines[panel.visible[8]].id, line(82).id);
            panel.set_data((0..=100).rev().filter(|&i| i != 82).map(line).collect(), cx);
            let top = panel.list.logical_scroll_top();
            assert_eq!((top.item_ix, top.offset_in_item), (8, px(7.)));
            assert_eq!(panel.lines[panel.visible[8]].id, line(84).id);

            panel.set_data(vec![line(2), line(1), line(0)], cx);
            assert!(panel.list.logical_scroll_top().item_ix < panel.visible.len());
            panel.set_data(Vec::new(), cx);
            assert_eq!(panel.list.logical_scroll_top().item_ix, 0);
        });
    }
}
