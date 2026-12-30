//! The menus of channel strips and of the lanes of automation.

use moss_project_model::{Automated, SendId, SlotId, Tap};
use moss_project_session::AutomationMode;

use super::*;
use crate::settings::MoveAutomation;
use crate::settings_window;
use crate::timeline::automation::control_name;
use crate::timeline::track_header::mode_name;
use crate::widgets::text_field::TextFieldEvent;

/// More knobs than this, and one can search them.
const MANY: usize = 30;
/// The most that are listed at once.
const LISTED: usize = 200;

pub(super) const MODES: [AutomationMode; 4] = [
    AutomationMode::Read,
    AutomationMode::Touch,
    AutomationMode::Latch,
    AutomationMode::Write,
];

/// One that opens another menu in its place.
pub(super) fn further(label: impl Into<SharedString>, checked: bool, popup: Popup) -> Item {
    Item {
        key: "▸".into(),
        ..choice(label, checked, move |shell, cx| {
            shell.open_popup = Some(popup);
            cx.notify();
        })
    }
}

impl ProjectWindow {
    /// The buses that a track can go to without going round in circles.
    fn buses_for(&self, track: TrackId, cx: &Context<Self>) -> Vec<(TrackId, String)> {
        let project = self.document.read(cx).project();
        let buses = project.buses().into_iter();
        let buses = buses.filter(|bus| bus.id != track && !project.would_cycle(track, bus.id));
        buses.map(|bus| (bus.id, bus.name.clone())).collect()
    }

    pub(super) fn send_items(
        &self,
        track: TrackId,
        send: Option<SendId>,
        cx: &Context<Self>,
    ) -> Vec<Vec<Item>> {
        let project = self.document.read(cx).project();
        let send = match send.map(|id| project.send(id).copied()) {
            Some(None) => return Vec::new(),
            Some(send) => send,
            None => None,
        };
        let id = send.map(|send| send.id);
        let buses = self.buses_for(track, cx).into_iter().map(|(bus, name)| {
            let is_there = send.is_some_and(|send| send.to == bus);
            choice(name, is_there, move |shell, cx| {
                shell.document.update(cx, |w, cx| {
                    w.edit(cx, |e| match id {
                        Some(id) => e.set_send_target(id, bus),
                        None => e.add_send(track, bus).map(drop),
                    });
                });
            })
        });
        let new = choice(t!("New Bus"), false, move |shell, cx| {
            shell.document.update(cx, |w, cx| {
                w.edit(cx, |e| match id {
                    None => e.add_send_to_new_bus(track, "").map(drop),
                    Some(id) => e.group(n!("Change Send").0, |e| {
                        let bus = e.add_track(TrackKind::Bus, "", None)?;
                        e.set_send_target(id, bus)
                    }),
                });
            });
        });
        let mut menu = vec![buses.collect(), vec![new]];
        let Some(send) = send else {
            return menu;
        };
        let id = send.id;
        let taps = [
            (Tap::PostPan, t!("Post Pan")),
            (Tap::PostFader, t!("Post Fader")),
            (Tap::PreFader, t!("Pre Fader")),
        ];
        menu.push(
            taps.map(|(tap, label)| {
                choice(label, send.tap == tap, move |shell, cx| {
                    (shell.document).update(cx, |w, cx| w.edit(cx, |e| e.set_send_tap(id, tap)));
                })
            })
            .into(),
        );
        let bypass = choice(t!("Bypass"), send.bypassed, move |shell, cx| {
            let event = StripEvent::BypassSend {
                send: id.raw(),
                bypassed: !send.bypassed,
            };
            shell.strip_event(&event, cx);
        });
        let remove = choice(t!("No Send"), false, move |shell, cx| {
            (shell.document).update(cx, |w, cx| w.edit(cx, |e| e.remove_send(id)));
        });
        menu.push(vec![bypass, remove]);
        menu
    }

    pub(super) fn side_chain_items(&self, slot: SlotId, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let project = self.document.read(cx).project();
        let Some(current) = project.slot(slot) else {
            return vec![];
        };
        let item = |id: Option<TrackId>, name: String| {
            choice(name, current.side_chain == id, move |shell, cx| {
                shell
                    .document
                    .update(cx, |w, cx| w.edit(cx, |e| e.set_side_chain(&[slot], id)));
            })
        };
        let choices = project
            .strips_in_order()
            .into_iter()
            .filter(|t| {
                t.kind != moss_project_model::TrackKind::Folder
                    && t.id != TrackId::OUTPUT
                    && !project.would_cycle(t.id, current.track)
            })
            .map(|t| item(Some(t.id), t.name.clone()));
        vec![vec![item(None, t!("None").into())], choices.collect()]
    }

    pub(super) fn output_items(&self, track: TrackId, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let project = self.document.read(cx).project();
        let now = project.track(track).and_then(|track| track.output);
        let item = |to: TrackId, name: String| {
            choice(name, now == Some(to), move |shell, cx| {
                (shell.document).update(cx, |w, cx| w.edit(cx, |e| e.set_output(&[track], to)));
            })
        };
        let main = project.track(TrackId::OUTPUT);
        let main = main.map(|main| item(TrackId::OUTPUT, main.name.clone()));
        let buses = self.buses_for(track, cx).into_iter();
        let new = choice(t!("New Bus"), false, move |shell, cx| {
            shell.document.update(cx, |w, cx| {
                w.edit(cx, |e| e.group_into_bus(&[track], ""));
            });
        });
        vec![
            main.into_iter()
                .chain([choice(t!("No Output"), now.is_none(), move |shell, cx| {
                    shell
                        .document
                        .update(cx, |w, cx| w.edit(cx, |e| e.set_output(&[track], None)));
                })])
                .collect(),
            buses.map(|(bus, name)| item(bus, name)).collect(),
            vec![new],
        ]
    }

    /// Each person has their own mode. Off is for everybody.
    pub(super) fn mode_items(&self, track: TrackId, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let w = self.document.read(cx);
        let project = w.project();
        let is_off = (project.track(track)).is_some_and(|track| track.ignores_automation);
        let now = w.session().automation_mode(track);
        let label = match project.people().len() > 1 {
            true => t!("Off for Everybody"),
            false => t!("Off"),
        };
        let off = choice(label, is_off, move |shell, cx| {
            shell.document.update(cx, |w, cx| {
                w.edit(cx, |e| e.ignore_automation(&[track], !is_off));
            });
        });
        let modes = MODES.map(|mode| {
            choice(mode_name(mode), !is_off && mode == now, move |shell, cx| {
                shell.document.update(cx, |w, cx| {
                    if is_off {
                        w.edit(cx, |e| e.ignore_automation(&[track], false));
                    }
                    w.with_session(cx, |session| session.set_automation_mode(&[track], mode));
                });
            })
        });
        vec![vec![off], modes.into()]
    }

    fn show_item(
        &self,
        place: (TrackId, usize),
        of: Automated,
        label: String,
        cx: &Context<Self>,
    ) -> Item {
        let project = self.document.read(cx).project();
        // As in Logic, one sees what has a curve already.
        let label = match project.curve(of) {
            Some(_) => format!("{label} ●"),
            None => label,
        };
        let now = self.timeline.read(cx).shown_in_lane(place.0, place.1, cx);
        choice(label, now == Some(of), move |shell, cx| {
            (shell.timeline).update(cx, |t, cx| t.show_in_lane(place.0, place.1, of, cx));
        })
    }

    /// What a lane can show.
    pub(super) fn parameter_items(
        &self,
        track: TrackId,
        lane: usize,
        cx: &Context<Self>,
    ) -> Vec<Vec<Item>> {
        let w = self.document.read(cx);
        let now = self.timeline.read(cx).shown_in_lane(track, lane, cx);
        let mut sections = Vec::new();
        let mut effects = Vec::new();
        for group in w.session().movables(track) {
            let Some(slot) = group.slot else {
                let item = |(of, name): (Automated, String)| {
                    let name = match of {
                        Automated::Level(_) => t!("Send to {name}", name),
                        _ => control_name(w.project(), of, name),
                    };
                    self.show_item((track, lane), of, name, cx)
                };
                sections.push(group.items.into_iter().map(item).collect());
                continue;
            };
            let is_here = group.items.iter().any(|(of, _)| Some(*of) == now);
            let popup = Popup::Knobs { track, lane, slot };
            let item = further(group.group, is_here, popup);
            effects.push(match group.items.len() > MANY {
                true => Item {
                    run: Rc::new(move |shell, window, cx| shell.search(popup, window, cx)),
                    ..item
                },
                false => item,
            });
        }
        sections.push(self.last_touched(track, lane, cx).into_iter().collect());
        sections.push(effects);
        sections
    }

    /// The parameter that was turned last in the window of a plug-in on this track.
    fn last_touched(&self, track: TrackId, lane: usize, cx: &Context<Self>) -> Option<Item> {
        let session = self.document.read(cx).session();
        let (slot, id) = session.last_touched()?;
        let of = Automated::Parameter(slot, id);
        let name = (session.project().track_of(of) == Some(track)).then(|| session.name_of(of))?;
        let label = t!("Last Touched: {name}", name = name?);
        Some(self.show_item((track, lane), of, label, cx))
    }

    /// Opens a list that is too long to look through, with a field to type into.
    fn search(&mut self, popup: Popup, window: &mut Window, cx: &mut Context<Self>) {
        let back = window.focused(cx);
        let field = cx.new(|cx| TextField::new(t!("Search Parameters"), cx));
        field.focus_handle(cx).focus(window, cx);
        cx.subscribe_in(
            &field,
            window,
            move |shell, _, event, window, cx| match event {
                TextFieldEvent::Cancelled => shell.close_popup(window, cx),
                TextFieldEvent::Changed => {
                    shell.popup_keys.reset();
                    cx.notify();
                }
                TextFieldEvent::Confirmed => {
                    let first = shell.popup_items(popup, window, cx).into_iter().flatten();
                    if let Some(item) = { first }.next() {
                        shell.close_popup(window, cx);
                        (item.run)(shell, window, cx);
                    }
                }
            },
        )
        .detach();
        self.parameter_search = Some(Search { field, back });
        self.open_popup = Some(popup);
        cx.notify();
    }

    pub(super) fn knob_items(
        &self,
        track: TrackId,
        lane: usize,
        slot: SlotId,
        cx: &Context<Self>,
    ) -> Vec<Vec<Item>> {
        let w = self.document.read(cx);
        let project = w.project();
        let groups = w.session().movables(track);
        let group = groups.into_iter().find(|group| group.slot == Some(slot));
        let items = group.into_iter().flat_map(|group| group.items);
        let item = |(of, name)| {
            let name = control_name(project, of, name);
            self.show_item((track, lane), of, name, cx)
        };
        let Some(Search { field, .. }) = &self.parameter_search else {
            return vec![items.map(item).collect()];
        };
        let query = field.read(cx).text().to_lowercase();
        // Also by the English name.
        let is_found = |(of, name): &(Automated, String)| {
            let shown = control_name(project, *of, name.clone()).to_lowercase();
            let name = name.to_lowercase();
            (query.split_whitespace()).all(|part| shown.contains(part) || name.contains(part))
        };
        let found = items.filter(is_found);
        let (with, without): (Vec<_>, Vec<_>) =
            found.partition(|(of, _)| project.curve(*of).is_some());
        let more = without.len().saturating_sub(LISTED);
        let mut others: Vec<_> = without.into_iter().take(LISTED).map(item).collect();
        if more > 0 {
            let label = t!("{more} more. Type a part of the name", more);
            others.push(dimmed(label));
        }
        vec![with.into_iter().map(item).collect(), others]
    }

    /// For a place in a lane of automation.
    pub(super) fn curve_items(
        &self,
        track: TrackId,
        of: Automated,
        at: Ticks,
        cx: &Context<Self>,
    ) -> Vec<Vec<Item>> {
        let w = self.document.read(cx);
        let project = w.project();
        let t = self.timeline.read(cx);
        let (name, _) = t.automation.name_of(of);
        let has_curve = project.curve(of).is_some();
        let is_off = (project.track(track)).is_some_and(|track| track.ignores_automation);
        let add = choice(t!("Create Automation Point"), false, move |shell, cx| {
            shell.document.update(cx, |w, cx| {
                let curve = w.project().curve(of).map(|curve| curve.at(at as f64));
                let value = curve.or_else(|| w.session().value_of(of));
                if let Some(value) = value {
                    w.edit(cx, |e| e.add_points(of, &[(at, value)]));
                }
            });
        });
        let delete = choice(
            t!("Delete {name} Automation", name),
            false,
            move |shell, cx| {
                (shell.timeline).update(cx, |t, cx| t.delete_curves(&[of], cx));
            },
        );
        let off = choice(t!("Automation Off"), is_off, move |shell, cx| {
            shell.document.update(cx, |w, cx| {
                w.edit(cx, |e| e.ignore_automation(&[track], !is_off));
            });
        });
        let mut groups = vec![
            vec![
                command::<Cut>(false),
                command::<Copy>(false),
                command::<Paste>(false),
                command::<DeleteSelection>(false),
            ],
            vec![
                add,
                command::<PointAtBorders>(false),
                command::<PointsAtBorders>(false),
            ],
            has_curve
                .then_some(delete)
                .into_iter()
                .chain([
                    command::<DeleteTrackAutomation>(false),
                    command::<ThinAutomation>(false),
                ])
                .collect(),
            vec![off, command::<ToggleAutomation>(t.automation.is_shown)],
        ];
        if let Some(t) = project.track(track)
            && t.kind.has_clips()
            && of != Automated::Tempo
            && !(t.kind == TrackKind::Instrument && matches!(of, Automated::Parameter(..)))
        {
            let current = settings_window::move_automation(cx);
            let choices = MoveAutomation::ALL.map(|it| {
                choice(it.label().look_up(), it == current, move |shell, cx| {
                    shell
                        .timeline
                        .update(cx, |t, cx| t.set_move_automation(it, cx));
                })
            });
            groups.push(
                [heading(t!("Move Track Automation with Regions"))]
                    .into_iter()
                    .chain(choices)
                    .collect(),
            );
        }
        groups
    }

    /// The menu of a knob in the panel of one of Moss's own effects, or of a fader.
    pub(super) fn knob_menu(&self, of: Automated, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let w = self.document.read(cx);
        let Some(track) = w.project().track_of(of) else {
            return Vec::new();
        };
        let fixed = match of {
            Automated::Knob(slot, id) => w
                .project()
                .slot(slot)
                .and_then(|slot| moss_project_session::built_in_parameter(slot, id))
                .is_some_and(|parameter| parameter.fixed),
            _ => false,
        };
        let show = choice(t!("Show Automation"), false, move |shell, cx| {
            shell.show_automation(track, of, cx);
        });
        let delete = choice(t!("Delete Automation"), false, move |shell, cx| {
            (shell.timeline).update(cx, |t, cx| t.delete_curves(&[of], cx));
        });
        let has_curve = w.project().curve(of).is_some();
        let mut sections = self.modulation_items(of, cx);
        sections.push((!fixed).then_some(show).into_iter().collect());
        sections.push(has_curve.then_some(delete).into_iter().collect());
        sections
    }

    /// Brings the curve of a knob into view. Also gives a bus a row for it.
    pub fn show_automation(&mut self, track: TrackId, of: Automated, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            let shown = w.project().track(track).is_some_and(|track| track.is_shown);
            if !shown {
                w.edit(cx, |e| e.show_in_tracks(&[track], true));
            }
            w.select(Some(track), vec![], cx);
        });
        self.timeline.update(cx, |t, cx| {
            if !t.automation.is_shown {
                t.toggle_automation(cx);
            }
            t.show_in_lane(track, 0, of, cx);
            t.reveal(track, cx);
        });
    }
}
