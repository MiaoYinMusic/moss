//! Working on a song with others: by an invitation, or from the list of a server.

use std::time::{Duration, UNIX_EPOCH};

use gpui::{
    ClickEvent, Context, Div, FontWeight, Hsla, MouseButton, SharedString, Stateful, Window,
    canvas, div, linear_color_stop, linear_gradient, prelude::*, px, relative, rgb,
};
use moss_project_model::PersonId;
use moss_sharing::ListedSession;

use super::frame::{FOOTER, TOOLBAR, height_below_menus};
use super::recents::{mark, row_height};
use super::stage::{self, SIGNS, more_people, paint_lanes, paint_line};
use super::{
    BELOW_LINK, Group, Page, SessionKey, StartWindow, Step, dim, green_button, heading,
    online_person, small_button,
};
use crate::project_window::history_panel::local_time;
use crate::project_window::people_panel::PersonData;
use crate::project_window::workspace::free_colour;
use crate::song_picture::{self, Picture};
use crate::timeline::paint::colors;
use crate::widgets::icons::{Icon, icon};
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
pub(super) const ROW: f32 = 56.;
/// Above the list, together with the heading.
const ABOVE: f32 = 48.;
/// In the small picture of a session. With more people there is also their number.
const MOST_PEOPLE: usize = 3;

impl StartWindow {
    pub(super) fn join_page(&self, window: &Window, cx: &Context<Self>) -> Div {
        let below = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .px(px(16.))
            .pt(px(16.))
            .child(heading(t!("Sessions")).h(px(22.)).mx(px(8.)).mb(px(10.)))
            .child(self.session_list(window, cx));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .line_height(relative(1.3))
            .child(
                stage::strip(STAGE)
                    .child(self.invitation(window, cx))
                    .child(self.session_stage()),
            )
            .child(below)
    }

    /// Asks for the link, and then for the name of the copy. Below there is always the room for
    /// a message, so that nothing moves.
    fn invitation(&self, window: &Window, cx: &Context<Self>) -> Div {
        let names_copy = matches!(self.page, Page::Join(Step::Copy { .. }));
        let title = div()
            .flex_none()
            .mb(px(12.))
            .text_size(px(29.))
            .font_weight(FontWeight::BOLD)
            .child(t!("Join"));
        let label = match names_copy {
            true => heading(t!("Folder Name")).mt(px(6.)),
            false => (div().flex_none())
                .text_color(rgb(0xacb0b2))
                .child(t!("Invitation or server link")),
        };
        let leave_session = cx.listener(|this, _, _, cx| this.leave_session(cx));
        let field = div()
            .flex_none()
            .mt(px(7.))
            .on_mouse_down(MouseButton::Left, leave_session)
            .child(self.field().clone());
        let button = if names_copy {
            green_button("choose-project", t!("Join"))
                .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx)))
        } else {
            // The green one is that of the chosen session, as soon as there are any.
            let button = match self.sessions().next() {
                Some(_) => small_button("continue-link", t!("Continue")).text_size(px(13.)),
                None => green_button("continue-link", t!("Continue")),
            };
            button.on_click(cx.listener(|this, _, window, cx| this.follow_link(window, cx)))
        };
        let checking = dim(t!("Checking the server…").into()).into_any_element();
        let message = match self.is_checking() {
            true => Some(checking),
            false => (self.message(BELOW_LINK, window)).map(|it| it.into_any_element()),
        };
        let form = div()
            .flex()
            .flex_col()
            .when(!names_copy, |it| it.child(title))
            .child(label)
            .child(field)
            .when(names_copy, |it| it.child(self.location(cx).mt(px(8.))))
            .child(button.mt(px(8.)).h(px(32.)).rounded(px(7.)));
        div()
            .flex_none()
            .w(px(268.))
            .h_full()
            .pt(px(24.))
            .child(form.mx(px(24.)))
            // A little wider, up to the lanes.
            .child(div().mt(px(7.)).ml(px(24.)).children(message))
    }

    /// The one that is chosen, or of which a copy gets its name now.
    pub(super) fn session_on_stage(&self) -> Option<(&Group, &ListedSession)> {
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
        let copy = session.and_then(|(group, song)| self.local_copy(&group.key(song)));
        let copy = copy.filter(|(path, _)| self.pictures.get(*path).is_some_and(Result::is_ok));
        let title = session.map(|(_, song)| {
            let name = div()
                .min_w_0()
                .truncate()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(song.name.clone());
            let about = match (song.people.is_empty(), copy) {
                (true, _) => Some(changed(song)),
                // Else they have the lanes.
                (false, Some(_)) => Some(online(song)),
                (false, None) => None,
            };
            let about = about.map(|about| dim(about).max_w(relative(0.5)));
            [Some(name), about].into_iter().flatten()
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
        let people = session.map(|(group, song)| self.people_there(&group.key(song), song));
        let lanes = match copy {
            Some((path, _)) => {
                let lanes = self.arrangement(path).size_full();
                div().pl(px(BADGES - SIGNS)).child(lanes)
            }
            None => people_lanes(&people.unwrap_or_default()),
        };
        div()
            .debug_selector(|| "session-stage".into())
            .flex_1()
            .min_w_0()
            .mr(px(23.))
            .child(title)
            .child(lanes.h(px(LANES)))
    }

    /// Everybody in the colour that they have in the song, as far as this Mac knows it.
    fn people_there(&self, key: &SessionKey, song: &ListedSession) -> Vec<PersonData> {
        let copy = self.local_copy(key);
        let copy = copy.and_then(|(path, _)| self.pictures.get(path)?.as_ref().ok());
        let mut chosen: Vec<_> = (song.people.iter())
            .map(|it| (PersonId::from_bytes(it.id), it.colour))
            .map(|(id, colour)| (id, (colour != 0).then_some(colour)))
            .collect();
        chosen.sort();
        let people = song.people.iter().map(|it| {
            let known = copy.and_then(|copy| copy.people.iter().find(|known| known.id == it.id));
            let person = online_person(it);
            let colour = match known {
                Some(known) => known.colour,
                None if it.colour == 0 => free_colour(&chosen, PersonId::from_bytes(it.id)),
                None => person.colour,
            };
            PersonData { colour, ..person }
        });
        people.collect()
    }

    fn session_list(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let list = div()
            .id("sessions")
            .debug_selector(|| "sessions".into())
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
            let server = t!(
                "A server link shows all listed songs of a server. Whoever has the server finds it \
                 in Settings › Sharing › Copy Link."
            );
            return list
                .child(line(t!("An invitation opens one song.").into()))
                .child(line(server.into()));
        }
        let footer = if self.has_footer(cx) { FOOTER } else { 0. };
        let room = height_below_menus(window) - TOOLBAR - STAGE - ABOVE - footer;
        let height = row_height(ROW, self.sessions().count(), room);
        let on_stage = self.session_on_stage().map(|(_, song)| song);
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
                let retry = widgets::button(format!("retry-sessions-{i}"), t!("Try Again"))
                    .on_click(cx.listener(move |this, _, _, cx| this.fetch(i, cx)));
                let error = div().px(px(8.)).pb(px(7.)).flex().items_center().gap_2();
                list = list.child(error.child(reason).child(retry));
            } else if group.sessions.is_empty() {
                let message = if group.server.link().is_none() {
                    t!("Add this server with a key to see its sessions.")
                } else if group.request.is_some() {
                    t!("Loading sessions…")
                } else {
                    t!(
                        "No sessions on this server yet. Projects that are shared through it appear here."
                    )
                };
                list = list.child(line(message.into()));
            }
            for song in &group.sessions {
                let is_on_stage = on_stage.is_some_and(|it| std::ptr::eq(it, song));
                let line = self.session_row(row, group.key(song), song, is_on_stage, cx);
                list = list.child(line.h(px(height)));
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
        is_on_stage: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let is_chosen = self.chosen_session() == Some(&key);
        let copy = self.local_copy(&key);
        let rejoins = is_chosen && copy.is_some_and(|(_, left)| left);
        let info = if rejoins {
            widgets::text(
                "rejoin-warning",
                t!("Rejoining will send changes made since you left to everyone."),
            )
            .text_size(px(12.))
        } else if song.people.is_empty() {
            dim(changed(song)).text_size(px(13.))
        } else {
            let online = online(song);
            let info = div().id("names").truncate().child(online.clone());
            let info = info.tooltip(widgets::tip(online));
            widgets::findable(div().relative(), "session-people", names(song)).child(info)
        };
        let local = copy.map(|(_, left)| {
            let text = match left {
                true => t!("On this {computer} · You left", computer = computer!()),
                false => t!("On this {computer}", computer = computer!()),
            };
            let text = SharedString::from(text);
            let color = rgb(0xacb0b2);
            widgets::findable(div().relative(), "session-local", text.clone())
                .mt(px(1.))
                .flex()
                .items_center()
                .gap(px(5.))
                .text_size(px(12.))
                .text_color(color)
                .child(icon(Icon::Mac, 15., color.into()))
                .child(text)
        });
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
        // The one on the stage does the same, once the copy has its name.
        let button = (is_chosen || !is_on_stage)
            .then(|| session_button(i, copy.map(|it| it.1), is_chosen, &key, cx));
        let people = self.people_there(&key, song);
        let id = format!("{}-{:032x}", key.0, u128::from_be_bytes(key.1));
        let row = div()
            .id(SharedString::from(id))
            .debug_selector(move || format!("session-{i}"))
            .relative();
        widgets::findable(row, "session", song.name.clone())
            .flex_none()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(20.))
            .rounded(px(7.))
            .cursor_pointer()
            .hover(|style| style.bg(theme::card()))
            .child(line.bg(gpui::white().opacity(0.094)))
            .when(is_on_stage, |row| row.child(mark()))
            .child(self.session_picture(copy.map(|it| it.0), &people))
            .child(name)
            .child(info.flex_none().w(px(250.)))
            .child(div().flex_none().w(px(BUTTON)).children(button))
            .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                this.turn_to(Page::Join(Step::Session(key.clone())), window, cx);
                if click.click_count() == 2 {
                    this.open_session(&key, window, cx);
                }
            }))
    }

    /// What is in the copy on this Mac, else who is there.
    fn session_picture(&self, copy: Option<&std::path::Path>, people: &[PersonData]) -> Div {
        const BEHIND: u32 = 0x121415;
        let place = div()
            .flex_none()
            .w(px(88.))
            .h(px(38.))
            .rounded(px(song_picture::CORNER))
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
            .children(badges.map(|it| badge(it.badge())))
            .when(more > 0, |it| it.child(badge(more_people(more))))
    }
}

const BUTTON: f32 = 98.;

/// `left` is `None` without a copy on this Mac.
fn session_button(
    i: usize,
    left: Option<bool>,
    is_chosen: bool,
    key: &SessionKey,
    cx: &Context<StartWindow>,
) -> Stateful<Div> {
    let label = match left {
        None => t!("Join"),
        Some(false) => t!("Open"),
        Some(true) => t!("Rejoin"),
    };
    let button = match is_chosen {
        true => green_button("choose-project", label),
        false => small_button(format!("open-session-{i}"), label).text_size(px(13.)),
    };
    // The first click on Rejoin only shows what it will do.
    let opens = is_chosen || left != Some(true);
    let key = key.clone();
    button
        .w(px(BUTTON))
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

fn names(song: &ListedSession) -> String {
    let names: Vec<_> = song.people.iter().map(|it| &*it.name).collect();
    names.join(t!(", " as list))
}

fn online(song: &ListedSession) -> String {
    t!("{names} online", names = names(song))
}

/// One for each person, and one for whoever joins them.
fn people_lanes(people: &[PersonData]) -> Div {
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
            None if i == people.len() => note(t!("You" as who).into())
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

fn person_region(person: &PersonData, height: f32) -> Div {
    let colour = u32::from(person.colour.to_rgb()) >> 8;
    let colors = colors(0, Some(colour), false);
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
    let badge = person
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
    use crate::presenters::support::{Rig, TempFolder};
    use crate::project_window::layout::MENUS_HEIGHT;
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
    fn sessions(cx: &mut TestAppContext) -> (Entity<StartWindow>, &mut VisualTestContext) {
        let copy = |id, left| Recent {
            name: "Copy".into(),
            path: format!("Copy {id}.moss").into(),
            id: None,
            when: String::new(),
            missing: false,
            can_trash: true,
            shared_with: vec![],
            shared: Some(SharedCopy {
                server: "a.test:443".into(),
                project: [id; 16],
                person: PersonId::from_raw(1),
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
        cx.simulate_resize(gpui::size(px(976.), px(640. + MENUS_HEIGHT)));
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
    fn a_refresh_leaves_the_list_where_it_is(cx: &mut TestAppContext) {
        let (view, cx) = sessions(cx);
        view.update(cx, |view, cx| {
            view.groups[0].sessions = (1..=20).map(|id| session(id, &[])).collect();
            cx.notify();
        });
        click(cx, "session-0");
        let position = cx.debug_bounds("sessions").unwrap().center();
        cx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-300.))),
            ..Default::default()
        });
        cx.run_until_parked();
        let before = cx.debug_bounds("session-0").unwrap();
        let list = cx.debug_bounds("sessions").unwrap();
        assert!(before.bottom() < list.top(), "{before:?} is in {list:?}");
        view.update(cx, |view, cx| {
            view.keep_session(cx);
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("session-0"), Some(before));
        assert!(cx.read(|cx| view.read(cx).chosen_session().is_some()));
    }

    #[gpui::test]
    fn a_copy_gets_a_name_that_is_free_in_its_folder(cx: &mut TestAppContext) {
        let (view, cx) = sessions(cx);
        let folder = TempFolder::new("copy");
        std::fs::create_dir(folder.path().join("Song 1.moss")).unwrap();
        let move_to = |folder: &Path, cx: &mut VisualTestContext| {
            let data = StartData::in_folder(Vec::new(), folder.to_owned()).unwrap();
            cx.update(|window, cx| view.update(cx, |view, cx| view.set_data(data, window, cx)));
            cx.run_until_parked();
            cx.read(|cx| view.read(cx).field().read(cx).text().to_owned())
        };
        click(cx, "open-session-0");
        cx.run_until_parked();
        assert_eq!(move_to(folder.path(), cx), "Song 1 2");
        assert_eq!(move_to(&folder.path().join("Other"), cx), "Song 1");
        cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
        cx.simulate_input("Mine");
        assert_eq!(move_to(folder.path(), cx), "Mine");
    }

    #[gpui::test]
    fn an_invitation_to_a_session_of_the_list_is_that_session(cx: &mut TestAppContext) {
        let (view, cx) = sessions(cx);
        let mut events = cx.events(&view);
        let follow = |id: u8, cx: &mut VisualTestContext| {
            cx.update(|window, cx| view.update(cx, |view, cx| view.show_join(window, cx)));
            let invite = Invite {
                address: "a.test:443".parse().unwrap(),
                project: [id; 16],
                secret: [0; 32],
            };
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(invite.to_string()));
            cx.simulate_keystrokes(&crate::commands::pressed("cmd-a cmd-v enter"));
            cx.run_until_parked();
        };
        follow(1, cx);
        let name = cx.read(|cx| view.read(cx).field().read(cx).text().to_owned());
        assert_eq!(name, "Song 1");
        follow(2, cx);
        assert!(
            matches!(events.try_recv(), Ok(StartEvent::OpenSession { path, left: false, .. })
                if path == Path::new("Copy 2.moss"))
        );
        follow(3, cx);
        assert!(events.try_recv().is_err());
        assert!(cx.debug_bounds("rejoin-warning").is_some());
        follow(4, cx);
        let name = cx.read(|cx| view.read(cx).field().read(cx).text().to_owned());
        assert_eq!(name, "Untitled");
    }

    #[gpui::test]
    fn the_copy_on_the_stage_has_its_waves(cx: &mut TestAppContext) {
        let (view, cx) = sessions(cx);
        let copy = PathBuf::from("Copy 3.moss");
        view.update(cx, |view, _| {
            let picture = Picture::of(&Default::default(), None);
            view.pictures.insert(copy.clone(), Ok(Rc::new(picture)));
        });
        let song = |cx: &mut VisualTestContext| {
            cx.read(|cx| view.read(cx).waves.as_ref().map(|it| it.song.clone()))
        };
        assert_eq!(song(cx), None);
        click(cx, "session-2");
        assert_eq!(song(cx), Some(copy));
        click(cx, "new-project");
        assert_eq!(song(cx), None);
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

    /// The warning is in the row of the list, and that can be out of sight.
    #[gpui::test]
    fn the_warning_is_in_sight_before_one_rejoins(cx: &mut TestAppContext) {
        let (view, cx) = sessions(cx);
        let mut events = cx.events(&view);
        view.update(cx, |view, cx| {
            view.groups[0].sessions = (1..=20).map(|id| session(id, &[])).collect();
            cx.notify();
        });
        let is_in_sight = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            let warning = cx.debug_bounds("rejoin-warning").unwrap();
            let list = cx.debug_bounds("sessions").unwrap();
            warning.top() >= list.top() && warning.bottom() <= list.bottom()
        };
        let scroll = |cx: &mut VisualTestContext, by: gpui::Pixels| {
            let position = cx.debug_bounds("sessions").unwrap().center();
            cx.simulate_event(gpui::ScrollEvent {
                position,
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), -by)),
                ..Default::default()
            });
        };
        click(cx, "session-2");
        assert!(is_in_sight(cx));
        scroll(cx, px(400.));
        assert!(!is_in_sight(cx));
        cx.simulate_keystrokes("enter");
        assert!(events.try_recv().is_err());
        assert!(is_in_sight(cx));

        // Half of the button is left of the row.
        let button = cx.debug_bounds("choose-project").unwrap();
        let top = cx.debug_bounds("sessions").unwrap().top();
        scroll(cx, button.center().y - top);
        assert!(!is_in_sight(cx));
        let rest = gpui::point(button.center().x, top + px(5.));
        cx.simulate_click(rest, Default::default());
        assert!(events.try_recv().is_err());
        assert!(is_in_sight(cx));
        cx.simulate_keystrokes("enter");
        assert!(matches!(
            events.try_recv(),
            Ok(StartEvent::OpenSession { left: true, .. })
        ));
    }

    /// Two profiles on one Mac put their projects into the same folder.
    #[gpui::test]
    fn the_copy_of_another_profile_is_not_opened(cx: &mut TestAppContext) {
        let mut jo = Rig::new("Jo");
        jo.share().unwrap();
        jo.close();
        let sam = Rig::without_project("Sam");
        let copy = moss_project_session::Session::shared_project(&jo.song()).unwrap();
        let key = (copy.server.clone(), copy.project);
        let mut data = StartData::without_recents("Music".into());
        data.copies = vec![(jo.song(), copy)];
        let (view, cx) = cx.add_window_view(|window, cx| StartWindow::new(data, false, window, cx));
        view.update(cx, |view, _| {
            view.profile = Some(jo.profile.clone());
            assert!(view.local_copy(&key).is_some());
            view.profile = Some(sam.profile.clone());
            assert!(view.local_copy(&key).is_none());
        });
    }

    #[gpui::test]
    fn copies_that_are_not_shown_are_not_read(cx: &mut TestAppContext) {
        let sam = Rig::without_project("Sam");
        let (view, cx) = sessions(cx);
        view.update(cx, |view, _| {
            view.profile = Some(sam.profile.clone());
            let copies = std::mem::take(&mut view.data.recents).into_iter();
            let copies = copies.map(|it| (it.path, it.shared.unwrap()));
            view.data.copies = copies.collect();
            for (_, copy) in &mut view.data.copies {
                copy.person = sam.profile.me().id;
            }
            view.stage = None;
            view.stamps.clear();
            assert!(view.unread().is_some());
            view.page = Page::New;
            assert_eq!(view.unread(), None);
        });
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
    fn somebody_has_the_same_colour_as_in_the_song(cx: &mut TestAppContext) {
        let (view, cx) = sessions(cx);
        // Nobody has chosen a colour, and both would get the same one.
        let mut song = session(2, &["Anna", "Ben"]);
        for (person, id) in song.people.iter_mut().zip([9, 1]) {
            person.id = PersonId::from_raw(id).to_bytes();
            person.colour = 0;
        }
        view.update(cx, |view, _| {
            let key = view.groups[0].key(&song);
            let colours = |view: &StartWindow| {
                let people = view.people_there(&key, &song);
                [people[0].colour, people[1].colour]
            };
            let track = |i| theme::track(i).wave;
            assert_eq!(colours(view), [track(2), track(1)]);
            // In the song there was somebody before them.
            let mut picture = Picture::of(&Default::default(), None);
            picture.people = vec![PersonData {
                colour: track(4),
                ..online_person(&song.people[0])
            }];
            let path = PathBuf::from("Copy 2.moss");
            view.pictures.insert(path, Ok(Rc::new(picture)));
            assert_eq!(colours(view), [track(4), track(1)]);
        });
    }

    #[gpui::test]
    fn a_message_moves_nothing_here_either(cx: &mut TestAppContext) {
        let (view, cx) = sessions(cx);
        for step in [
            ["text-field", "continue-link"],
            ["text-field", "choose-project"],
        ] {
            let places = |cx: &mut VisualTestContext| {
                cx.run_until_parked();
                step.map(|id| cx.debug_bounds(id).unwrap())
            };
            let before = places(cx);
            let long = "Could not reach the sharing server studio.moss.test:8443. Check the \
                        internet connection, or ask the owner whether the server is running.";
            view.update(cx, |view, cx| view.set_error(long, cx));
            assert_eq!(places(cx), before);
            let error = cx.debug_bounds("start-error").unwrap();
            let list = cx.debug_bounds("sessions").unwrap();
            assert!(error.top() > before[1].bottom() && error.bottom() < list.top());
            if step[1] == "continue-link" {
                click(cx, "open-session-0");
            }
        }
    }

    #[gpui::test]
    fn half_a_dozen_sessions_are_in_sight(cx: &mut TestAppContext) {
        let (view, cx) = sessions(cx);
        view.update(cx, |view, cx| {
            view.groups[0].sessions = (1..=20).map(|id| session(id, &[])).collect();
            cx.notify();
        });
        click(cx, "session-2");
        for (height, rows) in [(640., 4.), (470., 2.)] {
            cx.simulate_resize(gpui::size(px(800.), px(height + MENUS_HEIGHT)));
            let [list, row, chosen] =
                ["sessions", "session-0", "session-2"].map(|id| cx.debug_bounds(id).unwrap());
            let shown = list.size.height / row.size.height;
            assert!(shown > rows, "{shown} at {height}");
            assert!(chosen.top() >= list.top() && chosen.bottom() <= list.bottom());
        }
    }

    #[gpui::test]
    fn the_marked_session_has_no_second_button(cx: &mut TestAppContext) {
        let (_, cx) = sessions(cx);
        click(cx, "open-session-0");
        cx.run_until_parked();
        assert!(cx.debug_bounds("choose-project").is_some());
        assert!(cx.debug_bounds("open-session-0").is_none());
        assert!(cx.debug_bounds("open-session-1").is_some());
    }

    #[gpui::test]
    fn a_server_that_is_silent_for_a_moment_changes_no_choice(cx: &mut TestAppContext) {
        let (view, cx) = sessions(cx);
        click(cx, "session-1");
        let mut is_kept = |change: &dyn Fn(&mut Group)| {
            view.update(cx, |view, cx| {
                change(&mut view.groups[0]);
                view.keep_session(cx);
                view.chosen_session().is_some()
            })
        };
        assert!(is_kept(&|group| {
            group.error = Some("It did not answer.".into());
            group.sessions.clear();
        }));
        // Then Moss asks it again.
        assert!(is_kept(&|group| {
            group.error = None;
            group.request = Some(gpui::Task::ready(()));
        }));
        // And it answers.
        assert!(is_kept(&|group| {
            group.request = None;
            group.sessions = vec![session(2, &[])];
        }));
        assert!(!is_kept(&|group| group.sessions.clear()));
    }

    #[gpui::test]
    fn all_of_a_copy_is_in_reach_in_the_smallest_window(cx: &mut TestAppContext) {
        let (view, cx) = sessions(cx);
        cx.simulate_resize(gpui::size(px(800.), px(470. + MENUS_HEIGHT)));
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
