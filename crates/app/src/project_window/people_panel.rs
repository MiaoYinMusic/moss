//! Presence and transfers. Everyone who follows listens to the same room.

use gpui::{Context, Div, ElementId, EventEmitter, Hsla, Window, div, prelude::*, px};
use moss_project_model::{Alternative, ChangeId, PersonId};
use moss_project_session::MOST_VOLUME_DB;
use std::collections::BTreeSet;

use crate::presenters::together::{self, Together};
use crate::widgets::icons::{Icon, icon};
use crate::{widgets, widgets::theme};

/// The left end of the slider for a voice. There it is silent.
pub const QUIETEST_DB: f32 = -36.0;

#[derive(Clone, PartialEq)]
pub struct PersonData {
    pub id: [u8; 16],
    pub name: String,
    pub colour: Hsla,
    pub you: bool,
    /// None while everybody is in Main.
    pub place: Option<Place>,
    pub status: String,
    pub online: bool,
    /// Has chosen Together.
    pub together: bool,
    /// Only their Moss can do it. Until then, the song here has two steps that do not fit.
    pub has_to_take_back: bool,
    /// None is not in the call.
    pub voice: Option<VoiceData>,
}

/// Where somebody is, as seen from the alternative that is open here.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Here(Alternative),
    There(Alternative),
    /// It can arrive here a moment after its people.
    Arriving,
    /// Their Moss knows no other one.
    OnlyMain {
        is_here: bool,
    },
}

#[derive(Clone, Copy, PartialEq)]
pub struct VoiceData {
    pub microphone: bool,
    pub talking: bool,
    /// Minus infinity silences them on this Mac.
    pub volume_db: f32,
}

/// The switch for the call in this project.
#[derive(Clone, PartialEq)]
pub struct CallData {
    /// Whether the person hears it. None where Moss has no calls yet.
    pub on: Option<bool>,
    pub problem: Option<&'static str>,
}

#[derive(PartialEq)]
pub enum TransferKind {
    Sending,
    Receiving,
    Rendering { current: usize, total: usize },
}

#[derive(PartialEq)]
pub struct Transfer {
    pub name: String,
    pub fraction: Option<f32>,
    pub kind: TransferKind,
}

#[derive(Default, PartialEq)]
pub struct PeopleData {
    pub people: Vec<PersonData>,
    /// None while the project is not shared.
    pub together: Option<Together>,
    pub started_by: Option<String>,
    pub connection: String,
    /// None while there can be no call.
    pub call: Option<CallData>,
    /// Nobody can leave this alternative now. A click on Go There says why.
    pub is_stuck: bool,
    pub playback_differences: Option<(Vec<PersonId>, String)>,
    pub transfers: Vec<Transfer>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PeopleEvent {
    /// As a click on the tab of that alternative does.
    GoThere(ChangeId),
    SetTogether(bool),
    HearCall(bool),
    SetVolume {
        person: [u8; 16],
        db: f32,
    },
}

#[derive(Default)]
pub struct PeoplePanel {
    data: PeopleData,
}

impl EventEmitter<PeopleEvent> for PeoplePanel {}

impl PeoplePanel {
    pub fn set_data(&mut self, data: PeopleData, cx: &mut Context<Self>) {
        if data != self.data {
            self.data = data;
            cx.notify();
        }
    }

    pub fn show_speakers(&mut self, talking: &BTreeSet<PersonId>, cx: &mut Context<Self>) {
        for person in &mut self.data.people {
            if let Some(voice) = &mut person.voice {
                voice.talking = talking.contains(&PersonId::from_bytes(person.id));
            }
        }
        cx.notify();
    }

    pub fn data(&self) -> &PeopleData {
        &self.data
    }
}

impl Place {
    pub fn is_here(&self) -> bool {
        matches!(self, Self::Here(_) | Self::OnlyMain { is_here: true })
    }

    /// Where Go There goes.
    pub fn way(&self) -> Option<ChangeId> {
        match self {
            Self::There(it) => (!it.is_gone && !it.needs_update).then_some(it.id),
            Self::OnlyMain { is_here } => (!is_here).then_some(ChangeId::MAIN),
            Self::Here(_) | Self::Arriving => None,
        }
    }

    pub fn words(&self) -> String {
        match self {
            Self::Here(it) | Self::There(it) if it.id == ChangeId::MAIN => t!("In Main").into(),
            Self::Here(it) | Self::There(it) => t!("In “{alternative}”", alternative = it.name),
            Self::Arriving => t!("In an alternative that is still arriving").into(),
            Self::OnlyMain { .. } => t!("Only in Main, with an older version of Moss").into(),
        }
    }

    /// Why nobody can go there, if the words do not say it.
    pub fn why_not(&self) -> Option<String> {
        match self {
            Self::There(it) if it.is_gone => Some(t!("It has been deleted.").into()),
            Self::There(it) if it.needs_update => Some(t!(
                "Update Moss to open “{alternative}”.",
                alternative = it.name
            )),
            _ => None,
        }
    }
}

impl PersonData {
    /// Right now.
    pub(crate) fn talks(&self) -> bool {
        self.voice.is_some_and(|voice| voice.talking)
    }

    /// For what a face remembers from one frame to the next.
    pub(crate) fn face_id(&self) -> ElementId {
        let [.., a, b, c, d, e, f, g, h] = self.id;
        let id = u64::from_be_bytes([a, b, c, d, e, f, g, h]);
        ElementId::NamedInteger("face".into(), id)
    }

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
            .when(self.talks(), |badge| {
                badge.border_2().border_color(theme::accent())
            })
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

    /// The same place on the right for each person who has a way there.
    fn go_there(&self, row: usize, panel: &PeoplePanel, cx: &Context<PeoplePanel>) -> Option<Div> {
        let id = self.place.as_ref()?.way()?;
        let button = widgets::button(format!("go-there-{row}"), t!("Go There"))
            .h(px(20.0))
            .px_2()
            .text_xs()
            .when(panel.data.is_stuck, |button| button.opacity(0.45))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(PeopleEvent::GoThere(id))));
        Some(div().flex_none().child(button))
    }

    pub(crate) fn row(&self, go_there: Option<Div>) -> Div {
        let place = self.place.as_ref();
        let detail = match (self.online, place.map(Place::words)) {
            (false, _) => t!("Offline").into(),
            (true, None) => self.status.clone(),
            (true, Some(place)) if self.status.is_empty() => place,
            (true, Some(place)) => format!("{place} · {}", self.status),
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
                            .when(self.you, |row| row.child(dim(t!("(you)")))),
                    )
                    .when(!detail.is_empty(), |row| {
                        row.child(dim(detail).line_clamp(2))
                    })
                    .children(
                        (place.and_then(Place::why_not)).map(|reason| dim(reason).line_clamp(2)),
                    )
                    .when(self.has_to_take_back, |row| {
                        // It matters just as much while they are offline.
                        let line = dim(t!("A step is not taken back yet"));
                        row.child(line.text_color(theme::cycle()).line_clamp(2))
                    }),
            )
            .children(go_there)
            .children(self.voice.map(|voice| {
                let (shape, color) = match voice.microphone {
                    true => (Icon::Microphone, theme::accent()),
                    false => (Icon::MicrophoneOff, theme::text_dim()),
                };
                icon(shape, 16.0, color).flex_none()
            }))
    }

    /// How loud they are here. It is below what they do.
    fn volume(&self, window: &mut Window, cx: &mut Context<PeoplePanel>) -> Option<Div> {
        let voice = self.voice.filter(|_| !self.you)?;
        let (person, is_silent) = (self.id, voice.volume_db < QUIETEST_DB);
        let name = u128::from_be_bytes(person);
        let shape = if is_silent {
            Icon::SpeakerOff
        } else {
            Icon::Speaker
        };
        let tip = match is_silent {
            true => t!("Hear {who}", who = self.name),
            false => t!("Do not hear {who}", who = self.name),
        };
        let silence =
            widgets::icon_button(format!("silence-{name:x}"), tip.clone(), shape, is_silent)
                .tooltip(widgets::tip(tip))
                .on_click(cx.listener(move |_, _, _, cx| {
                    let db = if is_silent { 0.0 } else { f32::NEG_INFINITY };
                    cx.emit(PeopleEvent::SetVolume { person, db });
                }));
        let panel = cx.entity();
        let range = MOST_VOLUME_DB - QUIETEST_DB;
        let slider = widgets::slider(
            format!("voice-{name:x}"),
            (voice.volume_db - QUIETEST_DB) / range,
            window,
            cx,
            move |value, _, cx| {
                let db = match (QUIETEST_DB + value * range).round() {
                    QUIETEST_DB => f32::NEG_INFINITY,
                    db => db,
                };
                panel.update(cx, |_, cx| cx.emit(PeopleEvent::SetVolume { person, db }));
            },
        );
        let value = match is_silent {
            true => t!("Silent").to_owned(),
            false if voice.volume_db.abs() < 0.5 => "0 dB".to_owned(),
            false => format!("{:+.0} dB", voice.volume_db),
        };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .pl(px(26.0))
                .pb_1()
                .child(silence)
                .child(slider)
                .child(dim(value)),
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
            TransferKind::Rendering { current, total } => {
                t!("{current} of {total}", current, total)
            }
            _ => fraction.map_or_else(String::new, |f| format!("{:.0} %", f * 100.)),
        };
        (text, fraction)
    }

    fn row(&self) -> Div {
        let what = match self.kind {
            TransferKind::Sending => t!("Sending {job}", job = self.name),
            TransferKind::Receiving => t!("Receiving {job}", job = self.name),
            TransferKind::Rendering { .. } => t!("Rendering {job}", job = self.name),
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
                    .child(div().flex_1().min_w_0().truncate().child(what))
                    .child(dim(progress)),
            )
            .children(fraction.map(|f| widgets::progress(f).mt_1()))
    }
}

/// The same choice as in the control bar.
fn halves(together: &Together, window: &mut Window, cx: &mut Context<PeoplePanel>) -> Div {
    let light = together.light(None, window, cx);
    let halves = [false, true].map(|on| {
        let tip = together::tip(cx.entity(), on, |panel| panel.data.together.as_ref());
        let choose = cx.listener(move |_, _, _, cx| cx.emit(PeopleEvent::SetTogether(on)));
        together.half(on, None, &light, choose).tooltip(tip)
    });
    together.with_light(halves, None, &light, window)
}

impl Render for PeoplePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = &self.data;
        let people: Vec<_> = (data.people.iter().enumerate())
            .map(|(row, person)| {
                let id = PersonId::from_bytes(person.id);
                let warning = data.playback_differences.as_ref().and_then(|(ids, text)| {
                    ids.contains(&id)
                        .then(|| dim(text.clone()).pl(px(30.)).text_color(theme::cycle()))
                });
                div()
                    .child(person.row(person.go_there(row, self, cx)))
                    .children(warning)
                    .children(person.volume(window, cx))
            })
            .collect();
        let call = data.call.as_ref().map(|call| {
            let hears = call.on.map(|on| {
                widgets::checkbox("hear-call", on)
                    .child(t!("Hear the call"))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(PeopleEvent::HearCall(!on))))
            });
            div()
                .px_3()
                .pt_1()
                .children(hears)
                .children(call.problem.map(|problem| dim(problem).pt_1()))
        });
        let halves = data.together.as_ref().map(|it| halves(it, window, cx));
        div()
            .w(px(280.))
            .max_w_full()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme::panel())
            .border_l_1()
            .border_color(theme::border())
            .text_size(px(13.0))
            .text_color(theme::text())
            .child(
                div()
                    .pb_2()
                    .flex_none()
                    .border_b_1()
                    .border_color(theme::divider())
                    .child(widgets::panel_title(t!("People")).children(halves))
                    .when(!data.connection.is_empty(), |header| {
                        header.child(dim(data.connection.clone()).px_3())
                    })
                    .children(
                        data.started_by
                            .as_ref()
                            .map(|name| dim(t!("Leading · {who}", who = name)).px_3().truncate()),
                    )
                    .children(call),
            )
            .child(
                div()
                    .id("people")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_3()
                    .py_2()
                    .when(data.people.is_empty(), |list| {
                        list.child(dim(t!("No one is here yet.")))
                    })
                    .children(people)
                    .child(
                        div()
                            .mt_2()
                            .pt_2()
                            .mb_1()
                            .border_t_1()
                            .border_color(theme::border())
                            .child(t!("Transfers")),
                    )
                    .when(data.transfers.is_empty(), |list| {
                        list.child(dim(t!("No transfers in progress.")))
                    })
                    .children(data.transfers.iter().map(Transfer::row)),
            )
    }
}

#[cfg(any(test, feature = "capture"))]
pub(crate) fn person(id: u8) -> PersonData {
    PersonData {
        id: u128::from(id).to_be_bytes(),
        name: format!("Player {id}"),
        colour: theme::accent(),
        you: id == 0,
        place: None,
        status: String::new(),
        online: true,
        together: false,
        has_to_take_back: false,
        voice: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::together::Me;
    use gpui::{TestAppContext, size};

    #[gpui::test]
    fn there_is_one_choice_for_the_whole_room(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(|_, _| PeoplePanel::default());
        let mut events = cx.events(&panel);
        let data = |me| PeopleData {
            people: vec![
                person(0),
                person(1),
                PersonData {
                    online: false,
                    ..person(2)
                },
            ],
            together: Some(Together::pretend(me, &["Anna"], 0)),
            ..Default::default()
        };
        panel.update(cx, |panel, cx| panel.set_data(data(Me::Alone), cx));
        cx.simulate_resize(size(px(212.), px(500.)));
        assert!(cx.debug_bounds("follow-0").is_none());
        assert!(cx.debug_bounds("follow-2").is_none());
        assert!(cx.debug_bounds("follow-1").is_none());
        // What is lit already does nothing.
        for (me, on) in [(Me::Alone, true), (Me::Here, false)] {
            panel.update(cx, |panel, cx| panel.set_data(data(me), cx));
            cx.run_until_parked();
            for half in ["people-alone", "people-together"] {
                let p = cx.debug_bounds(half).unwrap();
                assert!(p.right() <= px(212.));
                cx.simulate_click(p.center(), Default::default());
            }
            assert_eq!(events.try_recv().unwrap(), PeopleEvent::SetTogether(on));
            assert!(events.try_recv().is_err());
        }
        panel.update(cx, |p, cx| p.set_data(PeopleData::default(), cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("people-alone").is_none());
    }

    #[gpui::test]
    fn each_voice_has_a_volume_and_the_call_a_switch(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(|_, _| PeoplePanel::default());
        let mut events = cx.events(&panel);
        let voice = |volume_db| VoiceData {
            microphone: true,
            talking: true,
            volume_db,
        };
        let data = |volume_db| PeopleData {
            people: vec![
                PersonData {
                    voice: Some(voice(0.)),
                    ..person(0)
                },
                PersonData {
                    voice: Some(voice(volume_db)),
                    ..person(1)
                },
                person(2),
            ],
            call: Some(CallData {
                on: Some(true),
                problem: None,
            }),
            ..Default::default()
        };
        panel.update(cx, |panel, cx| panel.set_data(data(0.), cx));
        cx.simulate_resize(size(px(280.), px(500.)));
        let nobody = ["silence-0", "voice-0", "silence-2", "voice-2"];
        assert!(nobody.iter().all(|id| cx.debug_bounds(id).is_none()));

        let click = |cx: &mut gpui::VisualTestContext, id: &'static str| {
            let at = cx.debug_bounds(id).unwrap().center();
            cx.simulate_click(at, Default::default());
        };
        let one = person(1).id;
        let volume = |db| PeopleEvent::SetVolume { person: one, db };
        click(cx, "silence-1");
        assert_eq!(events.try_recv().unwrap(), volume(f32::NEG_INFINITY));
        click(cx, "voice-1");
        assert_eq!(events.try_recv().unwrap(), volume(-12.));
        // All the way to the left is silent as well.
        let slider = cx.debug_bounds("voice-1").unwrap();
        let left = gpui::point(slider.left() + px(1.), slider.center().y);
        cx.simulate_click(left, Default::default());
        assert_eq!(events.try_recv().unwrap(), volume(f32::NEG_INFINITY));
        panel.update(cx, |p, cx| p.set_data(data(f32::NEG_INFINITY), cx));
        cx.run_until_parked();
        click(cx, "silence-1");
        assert_eq!(events.try_recv().unwrap(), volume(0.));

        // Somebody stops talking while the slider is held.
        let at = |x: f32| gpui::point(slider.left() + slider.size.width * x, slider.center().y);
        let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::default());
        cx.simulate_mouse_down(at(0.5), left, none);
        assert_eq!(events.try_recv().unwrap(), volume(-12.));
        panel.update(cx, |p, cx| {
            p.set_data(data(-12.), cx);
            p.show_speakers(&BTreeSet::new(), cx);
            assert!(!p.data().people[1].talks());
        });
        cx.run_until_parked();
        cx.simulate_mouse_move(at(1.5), left, none);
        assert_eq!(events.try_recv().unwrap(), volume(MOST_VOLUME_DB));
        cx.simulate_mouse_up(at(1.5), left, none);
        cx.simulate_mouse_move(at(0.5), None, none);
        assert!(events.try_recv().is_err());

        click(cx, "hear-call");
        assert_eq!(events.try_recv().unwrap(), PeopleEvent::HearCall(false));
        // Without calls there is nothing to switch, and without a server not even the reason.
        let without = CallData {
            on: None,
            problem: Some("No calls here"),
        };
        for call in [Some(without), None] {
            let data = PeopleData {
                call,
                ..Default::default()
            };
            panel.update(cx, |p, cx| p.set_data(data, cx));
            cx.run_until_parked();
            assert!(cx.debug_bounds("hear-call").is_none());
        }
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
