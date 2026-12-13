//! Presence and transfers. The owner decides who to follow and runs playback.

use gpui::{Context, Div, EventEmitter, Hsla, Window, div, prelude::*, px, relative};

use crate::{theme, ui};

#[derive(Clone)]
pub struct PersonData {
    pub id: [u8; 16],
    pub name: String,
    pub colour: Hsla,
    pub you: bool,
    pub status: String,
    pub online: bool,
}

pub enum TransferKind {
    Sending,
    Receiving,
    Rendering { current: usize, total: usize },
}

pub struct Transfer {
    pub name: String,
    pub fraction: Option<f32>,
    pub kind: TransferKind,
}

#[derive(Default)]
pub struct PeopleData {
    pub people: Vec<PersonData>,
    pub together: bool,
    pub started_by: Option<String>,
    pub following: Option<[u8; 16]>,
    pub transfers: Vec<Transfer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeopleEvent {
    SetTogether(bool),
    Follow(Option<[u8; 16]>),
}

#[derive(Default)]
pub struct PeoplePanel {
    data: PeopleData,
}

impl EventEmitter<PeopleEvent> for PeoplePanel {}

impl PeoplePanel {
    pub fn set_data(&mut self, data: PeopleData, cx: &mut Context<Self>) {
        self.data = data;
        cx.notify();
    }

    fn person(&self, person: &PersonData, cx: &Context<Self>) -> Div {
        let id = person.id;
        let active = self.data.following == Some(id);
        person.row().when(!person.you && person.online, |row| {
            let label = if active { "Following" } else { "Follow" };
            row.child(
                ui::toggle(format!("follow-{}", u128::from_be_bytes(id)), label, active)
                    .text_xs()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(PeopleEvent::Follow((!active).then_some(id)));
                    })),
            )
        })
    }
}

impl PersonData {
    pub(crate) fn badge(&self) -> Div {
        let mut words = self.name.split_whitespace();
        let first = words.next().and_then(|word| word.chars().next());
        let last = words.next_back().and_then(|word| word.chars().next());
        let initials = first
            .into_iter()
            .chain(last)
            .collect::<String>()
            .to_uppercase();
        div()
            .flex_none()
            .size(px(22.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(self.colour)
            .text_size(px(11.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(if self.colour.l > 0.55 {
                theme::lcd()
            } else {
                theme::text()
            })
            .child(initials)
    }

    pub(crate) fn row(&self) -> Div {
        let detail = if self.online {
            self.status.clone()
        } else {
            "Offline".into()
        };
        div()
            .flex()
            .flex_none()
            .gap_2()
            .items_center()
            .py_1()
            .when(!self.online, |row| row.text_color(theme::text_dim()))
            .child(self.badge())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .items_center()
                            .child(div().min_w_0().truncate().child(self.name.clone()))
                            .when(self.you, |row| row.child(dim("(you)"))),
                    )
                    .when(!detail.is_empty(), |row| {
                        row.child(dim(detail).line_clamp(2))
                    }),
            )
    }
}

fn dim(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .flex_none()
        .text_xs()
        .text_color(theme::text_dim())
        .child(text.into())
}

impl Transfer {
    fn progress(&self) -> (String, Option<f32>) {
        let fraction = self
            .fraction
            .filter(|f| f.is_finite())
            .map(|f| f.clamp(0., 1.));
        let text = match self.kind {
            TransferKind::Rendering { current, total } => format!("{current} of {total}"),
            _ => fraction.map_or_else(String::new, |f| format!("{:.0} %", f * 100.)),
        };
        (text, fraction)
    }

    fn row(&self) -> Div {
        let verb = match self.kind {
            TransferKind::Sending => "Sending",
            TransferKind::Receiving => "Receiving",
            TransferKind::Rendering { .. } => "Rendering",
        };
        let (progress, fraction) = self.progress();
        div()
            .flex_none()
            .py_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("{verb} {}", self.name)),
                    )
                    .child(dim(progress)),
            )
            .children(fraction.map(|f| {
                div()
                    .mt_1()
                    .h(px(3.))
                    .bg(theme::control())
                    .child(div().h_full().w(relative(f)).bg(theme::accent()))
            }))
    }
}

impl Render for PeoplePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = &self.data;
        div()
            .w(px(280.))
            .max_w_full()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme::panel())
            .border_l_1()
            .border_color(theme::border())
            .text_sm()
            .text_color(theme::text())
            .child(
                div()
                    .p_2()
                    .flex_none()
                    .border_b_1()
                    .border_color(theme::border())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child("People")
                            .child(
                                ui::toggle("together", "Play Together", data.together).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        cx.emit(PeopleEvent::SetTogether(!this.data.together));
                                    }),
                                ),
                            ),
                    )
                    .children(
                        data.started_by
                            .as_ref()
                            .map(|name| dim(format!("Started by {name}")).mt_1().truncate()),
                    ),
            )
            .child(
                div()
                    .id("people")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .when(data.people.is_empty(), |list| {
                        list.child(dim("No one is here yet."))
                    })
                    .children(data.people.iter().map(|person| self.person(person, cx)))
                    .child(
                        div()
                            .mt_2()
                            .pt_2()
                            .mb_1()
                            .border_t_1()
                            .border_color(theme::border())
                            .child("Transfers"),
                    )
                    .when(data.transfers.is_empty(), |list| {
                        list.child(dim("No transfers in progress."))
                    })
                    .children(data.transfers.iter().map(Transfer::row)),
            )
    }
}

#[cfg(test)]
pub(crate) fn person(id: u8) -> PersonData {
    PersonData {
        id: u128::from(id).to_be_bytes(),
        name: format!("Player {id}"),
        colour: theme::accent(),
        you: id == 0,
        status: String::new(),
        online: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, size};

    #[gpui::test]
    fn follows_only_another_online_person_and_switches_playback(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(|_, _| PeoplePanel::default());
        let mut events = cx.events(&panel);
        let data = |following| PeopleData {
            people: vec![
                person(0),
                person(1),
                PersonData {
                    online: false,
                    ..person(2)
                },
            ],
            following,
            ..Default::default()
        };
        panel.update(cx, |panel, cx| panel.set_data(data(None), cx));
        cx.simulate_resize(size(px(212.), px(500.)));
        assert!(cx.debug_bounds("follow-0").is_none());
        assert!(cx.debug_bounds("follow-2").is_none());
        for selector in ["together", "follow-1"] {
            let p = cx.debug_bounds(selector).unwrap().center();
            cx.simulate_click(p, Default::default());
        }
        assert_eq!(events.try_recv().unwrap(), PeopleEvent::SetTogether(true));
        assert_eq!(
            events.try_recv().unwrap(),
            PeopleEvent::Follow(Some(person(1).id))
        );
        panel.update(cx, |panel, cx| panel.set_data(data(Some(person(1).id)), cx));
        cx.run_until_parked();
        let p = cx.debug_bounds("follow-1").unwrap().center();
        cx.simulate_click(p, Default::default());
        assert_eq!(events.try_recv().unwrap(), PeopleEvent::Follow(None));
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn transfer_counts_and_percentages() {
        let mut transfer = Transfer {
            kind: TransferKind::Sending,
            name: "Piano.wav".into(),
            fraction: Some(0.43),
        };
        assert_eq!(transfer.progress(), ("43 %".into(), Some(0.43)));
        transfer.fraction = Some(1.01);
        assert_eq!(transfer.progress(), ("100 %".into(), Some(1.)));
        transfer.kind = TransferKind::Rendering {
            current: 2,
            total: 3,
        };
        transfer.fraction = Some(f32::NAN);
        assert_eq!(transfer.progress(), ("2 of 3".into(), None));
    }
}
