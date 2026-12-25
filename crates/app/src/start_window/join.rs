//! Working on a song with others: by an invitation, or from the list of a server.

use std::time::{Duration, UNIX_EPOCH};

use gpui::{
    ClickEvent, Context, Div, FontWeight, Hsla, MouseButton, SharedString, Stateful, canvas, div,
    linear_color_stop, linear_gradient, prelude::*, px, relative, rgb,
};
use moss_project_model::PersonId;
use moss_sharing::{ListedSession, Person};

use super::picture::{self, Picture};
use super::recents::mark;
use super::stage::{self, MOST_PEOPLE, SIGNS, more_people, paint_lanes, paint_line};
use super::{
    Group, Page, SessionKey, StartWindow, Step, dim, green_button, heading, online_person,
    small_button,
};
use crate::project_window::history_panel::local_time;
use crate::timeline::paint::colors;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::theme::TrackColors;
use crate::{widgets, widgets::theme};

/// The fields need all of it, so it does not shrink with the window.
const STAGE: f32 = 230.;
const TITLE: f32 = 20.;
const LANES: f32 = 192.;
/// Left of the lanes, for the badges.
const BADGES: f32 = 52.;
/// The first people have a lane each. The last one is for the others.
const MOST_LANES: usize = 6;
const LEAST_LANES: usize = 4;
const BARS: usize = 32;
const ROW: f32 = 85.;

impl StartWindow {
    pub(super) fn join_page(&self, cx: &Context<Self>) -> Div {
        let below = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .px(px(16.))
            .pt(px(16.))
            .child(heading("Sessions").h(px(22.)).mx(px(8.)).mb(px(10.)))
            .child(self.session_list(cx));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .line_height(relative(1.3))
            .child(
                stage::strip(STAGE)
                    .child(self.invitation(cx))
                    .child(self.session_stage()),
            )
            .child(below)
    }

    /// Asks for the link, and then for the name of the copy.
    fn invitation(&self, cx: &Context<Self>) -> Div {
        let names_copy = matches!(self.page, Page::Join(Step::Copy { .. }));
        // A long reason needs its room.
        let has_title = !names_copy || self.error.is_none();
        let title = div()
            .flex_none()
            .mb(px(if names_copy { 9. } else { 16. }))
            .text_size(px(29.))
            .font_weight(FontWeight::BOLD)
            .child("Join");
        let label = match names_copy {
            true => "Folder Name",
            false => "Invitation or server link",
        };
        let leave_session = cx.listener(|this, _, _, cx| {
            if this.chosen_session().is_some() {
                this.page = Page::Join(Step::Link);
                this.work = None;
                cx.notify();
            }
        });
        let field = div()
            .flex_none()
            .mt(px(7.))
            .on_mouse_down(MouseButton::Left, leave_session)
            .child(self.field().clone());
        let button = if names_copy {
            green_button("choose-project", "Join")
                .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx)))
        } else {
            // The green one is that of the chosen session, as soon as there are any.
            let button = match self.sessions().next() {
                Some(_) => small_button("continue-link", "Continue").text_size(px(13.)),
                None => green_button("continue-link", "Continue"),
            };
            button.on_click(cx.listener(|this, _, window, cx| this.follow_link(window, cx)))
        };
        let checking = self.is_checking();
        div()
            .flex_none()
            .w(px(268.))
            .px(px(24.))
            .flex()
            .flex_col()
            .when(has_title, |it| it.child(title))
            .child(div().flex_none().text_color(rgb(0xacb0b2)).child(label))
            .child(field)
            .when(names_copy, |it| it.child(self.location(cx).mt(px(8.))))
            .child(button.mt(px(8.)).h(px(32.)).rounded(px(7.)))
            .when(checking, |it| {
                it.child(dim("Checking the server…".into()).mt(px(6.)))
            })
            .children(self.messages().map(|it| it.mt(px(6.))))
    }

    /// The one that is chosen, or of which a copy gets its name now.
    fn session_on_stage(&self) -> Option<(&Group, &ListedSession)> {
        self.sessions().find(|(group, song)| match &self.page {
            Page::Join(Step::Session(key)) => group.key(song) == *key,
            Page::Join(Step::Copy { invite, .. }) => {
                group.server.address() == &invite.address && song.project == invite.project
            }
            _ => false,
        })
    }

    /// Who is in the session and who is about to be, or what is in the copy on this Mac.
    fn session_stage(&self) -> Div {
        let session = self.session_on_stage();
        let title = session.map(|(_, song)| {
            let name = div()
                .min_w_0()
                .truncate()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(song.name.clone());
            let date = song.people.is_empty().then(|| changed(song));
            let date = date.map(|date| dim(date).flex_none());
            [Some(name), date].into_iter().flatten()
        });
        let title = div()
            .flex_none()
            .h(px(TITLE))
            .ml(px(BADGES))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .children(title.into_iter().flatten());
        let copy = session.and_then(|(group, song)| self.local_copy(&group.key(song)));
        let copy = copy.filter(|(path, _)| self.pictures.get(*path).is_some_and(Result::is_ok));
        let people = session.map_or(&[][..], |(_, song)| &song.people);
        let lanes = match copy {
            Some((path, _)) => {
                let lanes = self.arrangement(path).size_full();
                div().pl(px(BADGES - SIGNS)).child(lanes)
            }
            None => people_lanes(people),
        };
        div()
            .debug_selector(|| "session-stage".into())
            .flex_1()
            .min_w_0()
            .mr(px(23.))
            .child(title)
            .child(lanes.h(px(LANES)))
    }

    fn session_list(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let list = div()
            .id("sessions")
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        let line = |text: String| {
            div()
                .px(px(8.))
                .pb(px(7.))
                .child(dim(text).text_size(px(13.)))
        };
        if self.groups.is_empty() {
            let server = "A server link shows all listed songs of a server. Whoever has the \
                          server finds it in Settings › Sharing › Copy Link.";
            return list
                .child(line("An invitation opens one song.".into()))
                .child(line(server.into()));
        }
        let mut list = list;
        let mut row = 0;
        for (i, group) in self.groups.iter().enumerate() {
            if self.groups.len() > 1 {
                let address = line(group.server.address().to_string());
                list = list.child(address.when(i > 0, |it| it.pt(px(12.))));
            }
            if let Some(reason) = &group.error {
                let reason = div()
                    .flex_1()
                    .text_size(px(12.))
                    .text_color(theme::cycle())
                    .child(reason.clone());
                let retry = widgets::button(format!("retry-sessions-{i}"), "Try Again")
                    .on_click(cx.listener(move |this, _, _, cx| this.fetch(i, cx)));
                let error = div().px(px(8.)).pb(px(7.)).flex().items_center().gap_2();
                list = list.child(error.child(reason).child(retry));
            } else if group.sessions.is_empty() {
                let message = if group.server.link().is_none() {
                    "Add this server with a key to see its sessions."
                } else if group.request.is_some() {
                    "Loading sessions…"
                } else {
                    "No sessions on this server yet. Projects that are shared through it appear here."
                };
                list = list.child(line(message.into()));
            }
            for song in &group.sessions {
                list = list.child(self.session_row(row, group.key(song), song, cx));
                row += 1;
            }
        }
        list
    }

    fn session_row(
        &self,
        i: usize,
        key: SessionKey,
        song: &ListedSession,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_chosen = self.chosen_session() == Some(&key);
        // Also while a copy of it gets its name.
        let is_on_stage = self.session_on_stage();
        let is_on_stage = is_on_stage.is_some_and(|(_, it)| std::ptr::eq(it, song));
        let copy = self.local_copy(&key);
        let names: Vec<_> = song.people.iter().map(|it| &*it.name).collect();
        let names = names.join(", ");
        let info = match names.is_empty() {
            true => dim(changed(song)).text_size(px(13.)),
            false => {
                let online = format!("{names} online");
                let info = div().id("names").truncate().child(online.clone());
                let info = info.tooltip(widgets::tip(online));
                widgets::findable(div().relative(), "session-people", names).child(info)
            }
        };
        let local = copy.map(|(_, left)| {
            let text = match left {
                true => "On this Mac · Left",
                false => "On this Mac",
            };
            let color = rgb(0xacb0b2);
            widgets::findable(div().relative(), "session-local", text)
                .mt(px(5.))
                .flex()
                .items_center()
                .gap(px(5.))
                .text_size(px(12.))
                .text_color(color)
                .child(icon(Icon::Mac, 15., color.into()))
                .child(text)
        });
        let rejoins = is_chosen && copy.is_some_and(|(_, left)| left);
        let warning = widgets::text(
            "rejoin-warning",
            "Rejoining will send changes made since you left to everyone.",
        );
        let warning = warning.mt(px(2.)).text_size(px(12.));
        let name = div()
            .id("name")
            .truncate()
            .text_size(px(17.))
            .font_weight(FontWeight::SEMIBOLD)
            .tooltip(widgets::tip(song.name.clone()))
            .child(song.name.clone());
        let name = div().flex_1().min_w_0().child(name).children(local);
        let line = div()
            .absolute()
            .top_0()
            .left(px(8.))
            .right(px(8.))
            .h(px(1.));
        let id = format!("{}-{:032x}", key.0, u128::from_be_bytes(key.1));
        let row = div()
            .id(SharedString::from(id))
            .debug_selector(move || format!("session-{i}"))
            .relative();
        widgets::findable(row, "session", song.name.clone())
            .flex_none()
            .h(px(ROW))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(20.))
            .rounded(px(7.))
            .cursor_pointer()
            .hover(|style| style.bg(theme::card()))
            .child(line.bg(gpui::white().opacity(0.094)))
            .when(is_on_stage, |row| row.child(mark()))
            .child(self.session_picture(copy.map(|it| it.0), &song.people))
            .child(name.when(rejoins, |it| it.child(warning)))
            .child(info.flex_none().w(px(250.)))
            .child(session_button(i, copy.map(|it| it.1), is_chosen, &key, cx))
            .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                this.turn_to(Page::Join(Step::Session(key.clone())), window, cx);
                if click.click_count() == 2 {
                    this.open_session(&key, window, cx);
                }
            }))
    }

    /// What is in the copy on this Mac, else who is there.
    fn session_picture(&self, copy: Option<&std::path::Path>, people: &[Person]) -> Div {
        const BEHIND: u32 = 0x121415;
        let place = div()
            .flex_none()
            .w(px(88.))
            .h(px(38.))
            .rounded(px(picture::CORNER))
            .bg(rgb(BEHIND))
            .overflow_hidden();
        let picture = copy.and_then(|path| self.pictures.get(path)?.as_ref().ok());
        if let Some(picture) = picture {
            return place.child(Picture::small(picture));
        }
        let place = place.flex().items_center().justify_center();
        if people.is_empty() {
            return place.child(icon(Icon::People, 19., rgb(0x8c9092).into()));
        }
        let (size, text) = if people.len() < 3 {
            (32., 14.)
        } else {
            (22., 11.)
        };
        // Each one cuts a little out of the one before it.
        let badge = |badge: Div| {
            let badge = badge.size(px(size)).text_size(px(text));
            let ring = div().flex_none().p(px(2.)).mx(px(-3.)).rounded_full();
            ring.bg(rgb(BEHIND)).child(badge)
        };
        let more = people.len().saturating_sub(MOST_PEOPLE);
        let badges = people.iter().take(MOST_PEOPLE);
        place
            .children(badges.map(|it| badge(online_person(it).badge())))
            .when(more > 0, |it| it.child(badge(more_people(more))))
    }
}

/// `left` is `None` without a copy on this Mac.
fn session_button(
    i: usize,
    left: Option<bool>,
    is_chosen: bool,
    key: &SessionKey,
    cx: &Context<StartWindow>,
) -> Stateful<Div> {
    let label = match left {
        None => "Join",
        Some(false) => "Open",
        Some(true) => "Rejoin",
    };
    let button = match is_chosen {
        true => green_button("choose-project", label),
        false => small_button(format!("open-session-{i}"), label).text_size(px(13.)),
    };
    // The first click on Rejoin only shows what it will do.
    let opens = is_chosen || left != Some(true);
    let key = key.clone();
    button
        .w(px(98.))
        .h(px(29.))
        .rounded(px(7.))
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.turn_to(Page::Join(Step::Session(key.clone())), window, cx);
            if opens {
                this.open_session(&key, window, cx);
            }
        }))
}

fn changed(song: &ListedSession) -> String {
    let time = UNIX_EPOCH.checked_add(Duration::from_secs(song.changed));
    let time = time.map(local_time);
    time.map_or(String::new(), |(day, clock)| format!("{day} · {clock}"))
}

pub(super) fn person_colors(person: &Person) -> TrackColors {
    match person.colour {
        0 => theme::track(PersonId::from_bytes(person.id).raw() as usize % theme::TRACK_COLOURS),
        colour => colors(0, Some(colour), false),
    }
}

/// One for each person, and one for whoever joins them.
fn people_lanes(people: &[Person]) -> Div {
    let count = (people.len() + 1).clamp(LEAST_LANES, MOST_LANES);
    let height = LANES / count as f32;
    let grid = canvas(
        |_, _, _| (),
        move |place, (), window, _| {
            paint_lanes(place, (count, height), window);
            for i in 0..BARS {
                let x = place.left() + place.size.width * (i as f32 / BARS as f32);
                paint_line(x, (place.top(), place.bottom()), i % 4 == 0, window);
            }
        },
    );
    let lanes = (0..count).map(|i| {
        let rest = people.len().saturating_sub(i);
        let note = |text| {
            div()
                .size_full()
                .px(px(8.))
                .flex()
                .items_center()
                .child(dim(text))
        };
        let lane = match people.get(i) {
            Some(_) if i + 1 == MOST_LANES => {
                note(format!("+{rest}")).debug_selector(|| "lane-more".into())
            }
            Some(person) => person_region(person, height),
            None if i == people.len() => note("You".into())
                .debug_selector(|| format!("lane-you-{i}"))
                .rounded(px(4.))
                .border_1()
                .border_dashed()
                .border_color(gpui::white().opacity(0.22)),
            None => div(),
        };
        div().h(px(height)).pb(px(2.)).child(lane)
    });
    let grid = grid
        .absolute()
        .left(px(BADGES))
        .right_0()
        .top_0()
        .bottom_0();
    let lanes = div().pl(px(BADGES)).children(lanes);
    div().relative().child(grid).child(lanes)
}

fn person_region(person: &Person, height: f32) -> Div {
    let colors = person_colors(person);
    let shade = |from: Hsla, to: Hsla, start, end| {
        let gradient = linear_gradient(
            180.,
            linear_color_stop(from, start),
            linear_color_stop(to, end),
        );
        div().absolute().inset_0().rounded(px(4.)).bg(gradient)
    };
    let (white, black) = (gpui::white(), gpui::black());
    let size = (height - 4.).min(36.);
    let badge = online_person(person)
        .badge()
        .absolute()
        .left(px(-8. - size))
        .top(px((height - size) / 2.))
        .size(px(size))
        .text_size(px(16.));
    let name = div()
        .relative()
        .h(px(16.))
        .px(px(8.))
        .rounded_t(px(4.))
        .bg(colors.title)
        .line_height(px(16.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(white)
        .truncate()
        .child(person.name.clone());
    div()
        .relative()
        .size_full()
        .rounded(px(4.))
        .bg(colors.body)
        .child(shade(white.opacity(0.047), white.opacity(0.), 0., 0.7))
        .child(shade(black.opacity(0.), black.opacity(0.07), 0.7, 1.))
        .child(name)
        .child(badge)
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use gpui::{TestAppContext, VisualTestContext};

    fn session(id: u8, people: &[&str]) -> ListedSession {
        let people = people
            .iter()
            .enumerate()
            .map(|(i, name)| moss_sharing::Person {
                id: [i as u8; 16],
                name: (*name).into(),
                colour: 0x33_66_99,
                status: Vec::new(),
            });
        ListedSession {
            project: [id; 16],
            secret: [0; 32],
            name: format!("Song {id}"),
            people: people.collect(),
            changed: 1,
        }
    }

    /// The first song is only on the server, the second one also here, and the third one was
    /// left.
    fn sessions<'a>(
        cx: &'a mut TestAppContext,
    ) -> (Entity<StartWindow>, &'a mut VisualTestContext) {
        let copy = |id, left| Recent {
            name: "Copy".into(),
            path: format!("Copy {id}.moss").into(),
            when: String::new(),
            missing: false,
            shared_with: vec![],
            shared: Some(SharedCopy {
                server: "a.test:443".into(),
                project: [id; 16],
                left,
            }),
        };
        let mut data = StartData::without_recents("Music".into());
        data.recents = vec![copy(2, false), copy(3, true)];
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut view = StartWindow::new(data, false, window, cx);
            view.show_join(window, cx);
            let server = SavedServer::parse("a.test:443", &"ab".repeat(32));
            let mut group = Group::new(server.unwrap());
            group.sessions = vec![
                session(1, &["Anna", "Ben"]),
                session(2, &[]),
                session(3, &[]),
            ];
            view.groups = vec![group];
            view
        });
        cx.simulate_resize(gpui::size(px(976.), px(640.)));
        (view, cx)
    }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let place = cx.debug_bounds(id).unwrap().center();
        cx.simulate_click(place, Default::default());
    }

    #[gpui::test]
    fn every_session_has_its_button(cx: &mut TestAppContext) {
        let (view, cx) = sessions(cx);
        let mut events = cx.events(&view);
        click(cx, "open-session-1");
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::OpenSession { path, left: false, .. })
                if path == Path::new("Copy 2.moss"))
        );
        assert!(events.try_recv().is_err(), "the row does not open it again");
        // The button of the chosen one is that of the window.
        assert!(cx.debug_bounds("open-session-1").is_none());
        assert!(cx.debug_bounds("choose-project").is_some());
    }

    #[gpui::test]
    fn who_rejoins_reads_the_warning_first(cx: &mut TestAppContext) {
        let (view, cx) = sessions(cx);
        let mut events = cx.events(&view);
        assert!(cx.debug_bounds("rejoin-warning").is_none());
        let button = cx.debug_bounds("open-session-2");
        click(cx, "open-session-2");
        assert!(events.try_recv().is_err());
        let warning = cx.debug_bounds("rejoin-warning").unwrap();
        // The next click hits it without another look, and what it does is in the same row.
        assert_eq!(cx.debug_bounds("choose-project"), button);
        let row = cx.debug_bounds("session-2").unwrap();
        assert!(warning.top() > row.top() && warning.bottom() < row.bottom());
        click(cx, "choose-project");
        assert!(matches!(
            events.try_recv(),
            Ok(StartEvent::OpenSession { left: true, .. })
        ));
    }

    #[gpui::test]
    fn the_stage_has_a_lane_for_each_person_and_one_for_you(cx: &mut TestAppContext) {
        let (view, cx) = sessions(cx);
        assert!(
            cx.debug_bounds("lane-you-0").is_some(),
            "before anything is chosen"
        );
        click(cx, "session-0");
        assert!(cx.debug_bounds("lane-you-2").is_some());
        let mut show = |count: usize| {
            view.update(cx, |view, cx| {
                view.groups[0].sessions[0] = session(1, &["Anna"; 20][..count]);
                cx.notify();
            });
            cx.run_until_parked();
            let more = cx.debug_bounds("lane-more").is_some();
            (cx.debug_bounds("lane-you-5").is_some(), more)
        };
        assert_eq!(show(5), (true, false));
        assert_eq!(show(6), (false, true));
    }

    #[gpui::test]
    fn all_of_a_copy_is_in_reach_in_the_smallest_window(cx: &mut TestAppContext) {
        let (view, cx) = sessions(cx);
        cx.simulate_resize(gpui::size(px(800.), px(470.)));
        click(cx, "open-session-0");
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            assert!(matches!(view.page, Page::Join(Step::Copy { .. })));
            let long = "The server did not answer. Check your internet connection and the \
                        invitation, or ask whoever sent it for a new one.";
            view.set_error(long, cx);
        });
        cx.run_until_parked();
        let sessions = cx.debug_bounds("session-0").unwrap();
        for id in [
            "text-field",
            "project-folder",
            "choose-project",
            "start-error",
        ] {
            let place = cx.debug_bounds(id).unwrap();
            assert!(
                place.top() > px(46.) && place.bottom() < sessions.top(),
                "{id} {place:?}"
            );
        }
    }
}
