//! The menus of channel strips and of the lanes of automation.

use moss_model::{Automated, SendId, SlotId, Tap};
use moss_session::AutomationMode;

use super::*;

const MODES: [(AutomationMode, &str); 4] = [
    (AutomationMode::Read, "Read"),
    (AutomationMode::Touch, "Touch"),
    (AutomationMode::Latch, "Latch"),
    (AutomationMode::Write, "Write"),
];

/// One that opens another menu in its place.
fn further(label: impl Into<SharedString>, checked: bool, popup: Popup) -> Item {
    Item {
        key: "▸".into(),
        ..choice(label, checked, move |shell, cx| {
            shell.open_popup = Some(popup);
            cx.notify();
        })
    }
}

impl Shell {
    /// The buses that a track can go to without going round in circles.
    fn buses_for(&self, track: TrackId, cx: &Context<Self>) -> Vec<(TrackId, String)> {
        let project = self.document.read(cx).project();
        let buses = project.buses().into_iter();
        let buses = buses.filter(|bus| bus.id != track && !project.reaches(bus.id, track));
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
        let new = choice("New Bus", false, move |shell, cx| {
            shell.document.update(cx, |w, cx| {
                w.edit(cx, |e| match id {
                    None => e.add_send_to_new_bus(track, "").map(drop),
                    Some(id) => e.group("Change Send", |e| {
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
            (Tap::PostPan, "Post Pan"),
            (Tap::PostFader, "Post Fader"),
            (Tap::PreFader, "Pre Fader"),
        ];
        menu.push(
            taps.map(|(tap, label)| {
                choice(label, send.tap == tap, move |shell, cx| {
                    (shell.document).update(cx, |w, cx| w.edit(cx, |e| e.set_send_tap(id, tap)));
                })
            })
            .into(),
        );
        let bypass = choice("Bypass", send.bypassed, move |shell, cx| {
            let event = StripEvent::BypassSend {
                send: id.raw(),
                bypassed: !send.bypassed,
            };
            shell.strip_event(&event, cx);
        });
        let remove = choice("No Send", false, move |shell, cx| {
            (shell.document).update(cx, |w, cx| w.edit(cx, |e| e.remove_send(id)));
        });
        menu.push(vec![bypass, remove]);
        menu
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
        let new = choice("New Bus", false, move |shell, cx| {
            shell.document.update(cx, |w, cx| {
                w.edit(cx, |e| e.group_into_bus(&[track], ""));
            });
        });
        vec![
            main.into_iter().collect(),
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
            true => "Off for Everybody",
            false => "Off",
        };
        let off = choice(label, is_off, move |shell, cx| {
            shell.document.update(cx, |w, cx| {
                w.edit(cx, |e| e.ignore_automation(&[track], !is_off));
            });
        });
        let modes = MODES.map(|(mode, label)| {
            choice(label, !is_off && mode == now, move |shell, cx| {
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
                        Automated::Level(_) => format!("Send to {name}"),
                        _ => name,
                    };
                    self.show_item((track, lane), of, name, cx)
                };
                sections.push(group.items.into_iter().map(item).collect());
                continue;
            };
            let is_here = group.items.iter().any(|(of, _)| Some(*of) == now);
            let popup = Popup::Knobs { track, lane, slot };
            effects.push(further(group.group, is_here, popup));
        }
        sections.push(effects);
        sections
    }

    pub(super) fn knob_items(
        &self,
        track: TrackId,
        lane: usize,
        slot: SlotId,
        cx: &Context<Self>,
    ) -> Vec<Vec<Item>> {
        let groups = self.document.read(cx).session().movables(track);
        let group = groups.into_iter().find(|group| group.slot == Some(slot));
        let items = group.into_iter().flat_map(|group| group.items);
        let items = items.map(|(of, name)| self.show_item((track, lane), of, name, cx));
        vec![items.collect()]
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
        let name = t.automation.name_of(of).to_owned();
        let has_curve = project.curve(of).is_some();
        let is_off = (project.track(track)).is_some_and(|track| track.ignores_automation);
        let add = choice("Create Automation Point", false, move |shell, cx| {
            shell.document.update(cx, |w, cx| {
                let curve = w.project().curve(of).map(|curve| curve.at(at as f64));
                let value = curve.or_else(|| w.session().value_of(of));
                if let Some(value) = value {
                    w.edit(cx, |e| e.add_points(of, &[(at, value)]));
                }
            });
        });
        let delete = choice(
            format!("Delete {name} Automation"),
            false,
            move |shell, cx| {
                (shell.timeline).update(cx, |t, cx| t.delete_curves(&[of], cx));
            },
        );
        let off = choice("Automation Off", is_off, move |shell, cx| {
            shell.document.update(cx, |w, cx| {
                w.edit(cx, |e| e.ignore_automation(&[track], !is_off));
            });
        });
        vec![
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
        ]
    }

    /// The menu of a knob in the panel of one of Moss's own effects, or of a fader.
    pub(super) fn knob_menu(&self, of: Automated, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let w = self.document.read(cx);
        let Some(track) = w.project().track_of(of) else {
            return Vec::new();
        };
        let show = choice("Show Automation", false, move |shell, cx| {
            shell.show_automation(track, of, cx);
        });
        let delete = choice("Delete Automation", false, move |shell, cx| {
            (shell.timeline).update(cx, |t, cx| t.delete_curves(&[of], cx));
        });
        let has_curve = w.project().curve(of).is_some();
        vec![
            vec![show],
            has_curve.then_some(delete).into_iter().collect(),
        ]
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
