//! A second small set of numbers in a window. They are no knobs of the device: the voices of one
//! key, or a menu that stands for two parameters. They get the hand, the wheel, the keys, the
//! typed value and the focus of the others.

use super::*;
use moss_project_model::{SliceEdit, Zone, ZoneId};

type Numbers = BTreeMap<u16, f64>;

pub(in crate::effect_panel) struct Own {
    /// Their ids are none of the device. `Shown::values` and the notes have them too.
    pub parameters: fn() -> &'static [Parameter],
    /// Where they stand, made of what the song has.
    pub values: fn(&Shown) -> Numbers,
    /// What they are about, as the song has it. If this changes, they mean something else, and a
    /// hand that pulls or types one of them lets go.
    pub about: fn(&Shown) -> Vec<f64>,
    /// What it means for the song that a hand has left them like this. `Shown` has what they leave
    /// out, such as the rest of the thing that is open.
    pub turn: fn(&Numbers, &Shown) -> Turned,
}

pub(in crate::effect_panel) enum Turned {
    /// These knobs of the device, which one hears while the hand still turns. The active one
    /// comes first when the number stands for a choice between knobs.
    Knobs(Vec<(u16, f64)>),
    /// This key plays these notes, as soon as the hand lets go.
    Chord(u8, Vec<u8>),
    /// This sample is so now, which one hears while the hand still turns.
    Zone(ZoneId, Zone),
    /// The same for the slices of a file: this is heard meanwhile, and that is written then.
    Slices {
        id: ZoneId,
        held: SliceEdit,
        then: SliceEdit,
    },
    /// Whatever has nothing in between, such as the way of a loop.
    Once(PanelEvent),
}

impl Panel {
    pub(in crate::effect_panel) fn new_numbers(
        family: &Family,
        is_whole: bool,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Parameters>> {
        let own = family.own.as_ref()?;
        let numbers = cx.new(|cx| {
            let mut numbers = Parameters::new((own.parameters)(), cx);
            if is_whole {
                numbers.set_whole();
            }
            // So that a list opens at its field.
            numbers.say_places();
            numbers
        });
        cx.subscribe(&numbers, |panel, set, edit: &Edit, cx| {
            panel.touch(&set, Some(edit), cx);
            let event = panel.number_event(edit, cx);
            if let Some(event) = &event {
                if let (PanelEvent::Chord(_, key, notes), Some((_, live))) = (event, &panel.family)
                {
                    live.update(cx, |live, cx| live.take_chord(*key, notes, cx));
                }
                panel.settle(event, cx);
                panel.is_unanswered |= event.zone().is_some();
                // What was typed can be more than the sample has.
                let is_over = matches!(edit, Edit::Turn { finished: true, .. } | Edit::Reset(_));
                if is_over && matches!(event, PanelEvent::DropZones) {
                    panel.sync_numbers(cx);
                }
            } else if !matches!(edit, Edit::Menu { .. }) {
                // The song does not change, and so neither do they.
                panel.sync_numbers(cx);
            }
            event.into_iter().for_each(|event| cx.emit(event));
        })
        .detach();
        cx.observe(&numbers, |panel, set, cx| {
            panel.touch(&set, None, cx);
            panel.follow_family(cx);
            // The hits would cut the sample as it was before this step.
            if !panel.is_unanswered {
                panel.check_waiting(cx);
            }
            cx.notify();
        })
        .detach();
        Some(numbers)
    }

    /// The numbers of `Family::own`. Panics if the family has none.
    pub(in crate::effect_panel) fn numbers<'a>(&self, cx: &'a App) -> &'a Parameters {
        let numbers = self.numbers.as_ref().expect("a family with `own`");
        numbers.read(cx)
    }

    /// Those of the device, and then those of `Family::own`.
    pub(in crate::effect_panel) fn sets(&self) -> impl Iterator<Item = &Entity<Parameters>> {
        std::iter::once(&self.parameters).chain(&self.numbers)
    }

    pub(in crate::effect_panel) fn number_event(
        &self,
        edit: &Edit,
        cx: &App,
    ) -> Option<PanelEvent> {
        let (family, live) = self.family.as_ref()?;
        let own = family.own.as_ref()?;
        let (numbers, live) = (self.numbers(cx).values(), live.read(cx));
        let turned = (own.turn)(numbers, &live.shown());
        let slot = self.data.slot;
        let finished = match edit {
            Edit::Turn { finished, .. } => *finished,
            Edit::Reset(_) => true,
            Edit::LetGo(_) => false,
            Edit::Menu { id, at } => {
                let Turned::Knobs(knobs) = turned else {
                    return None;
                };
                let of_number = self.knobs_of(*id, cx);
                let (knob, _) = knobs
                    .into_iter()
                    .find(|(knob, _)| of_number.contains(knob))?;
                return Some(PanelEvent::OpenMenu {
                    slot,
                    knob,
                    at: *at,
                });
            }
        };
        if finished || matches!(edit, Edit::LetGo(_)) {
            live.let_go(numbers, finished);
        }
        match turned {
            Turned::Knobs(knobs) if knobs.is_empty() => None,
            Turned::Knobs(knobs) if matches!(edit, Edit::LetGo(_)) => Some(PanelEvent::LetGo {
                slot,
                knobs: knobs.into_iter().map(|(id, _)| id).collect(),
            }),
            Turned::Knobs(knobs) => Some(PanelEvent::Turn {
                slot,
                knobs,
                finished,
            }),
            Turned::Chord(key, notes) => finished.then_some(PanelEvent::Chord(slot, key, notes)),
            Turned::Zone(..) if matches!(edit, Edit::LetGo(_)) => Some(PanelEvent::DropZones),
            Turned::Zone(id, zone) if finished => Some(PanelEvent::Zone(id, zone)),
            Turned::Zone(id, zone) => Some(PanelEvent::HoldZone(id, zone)),
            Turned::Slices { .. } if matches!(edit, Edit::LetGo(_)) => Some(PanelEvent::DropZones),
            Turned::Slices { id, then, .. } if finished => Some(PanelEvent::Slice(id, then)),
            Turned::Slices { id, held, .. } => Some(PanelEvent::HoldSlices(id, held)),
            Turned::Once(PanelEvent::DropZones) => Some(PanelEvent::DropZones),
            Turned::Once(event) => finished.then_some(event),
        }
    }

    /// The sample can have no room for what a number says now, such as an end behind its file. So
    /// the numbers stand where the sample will be, and the next step begins there.
    fn settle(&self, event: &PanelEvent, cx: &mut Context<Self>) {
        let (family, live) = self.family.as_ref().expect("the window of these numbers");
        let own = family.own.as_ref().expect("its numbers are here");
        let mut data = self.data.clone();
        let samples = data.zones.iter_mut().chain(&mut data.turns);
        match event {
            PanelEvent::Zone(id, zone) => {
                let changed = samples.filter(|view| view.id == *id);
                changed.for_each(|view| view.zone = *zone);
            }
            PanelEvent::Slice(id, SliceEdit::Move(to)) => {
                let old = self.data.zones.iter().find(|view| view.id == *id);
                let Some(old) = old.map(|view| view.zone) else {
                    return;
                };
                for view in samples.filter(|view| view.zone.file == old.file) {
                    match view.id == *id {
                        true => view.zone.start = *to,
                        false if view.zone.end == old.start => view.zone.end = *to,
                        false => {}
                    }
                }
            }
            _ => return,
        }
        let values = (own.values)(&live.read(cx).shown_of(&data));
        let numbers = self.numbers.as_ref().expect("its numbers are here");
        numbers.update(cx, |numbers, cx| {
            if numbers.update_values(&values) {
                cx.notify();
            }
        });
    }

    /// Ends what a hand does there, before they stand for something else.
    pub(in crate::effect_panel) fn finish_numbers(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<PanelEvent> {
        let own = self.family.as_ref()?.0.own.as_ref()?;
        let ids: Vec<_> = (own.parameters)().iter().map(|p| p.id).collect();
        let numbers = self.numbers.as_ref()?;
        let edit = numbers.update(cx, |numbers, cx| numbers.finish_hidden(&ids, cx))?;
        let event = self.number_event(&edit, cx)?;
        self.settle(&event, cx);
        Some(event)
    }

    /// Lets go of what a hand turns there, because the thing that it belongs to is gone.
    pub(in crate::effect_panel) fn give_up_numbers(&self, cx: &mut Context<Self>) {
        let Some(numbers) = &self.numbers else { return };
        let edit = numbers.update(cx, |numbers, cx| {
            cx.notify();
            let edit = numbers.finish(false);
            // Also of a list or a typed value.
            numbers.escape(cx);
            edit
        });
        if let Some(event) = edit.and_then(|edit| self.number_event(&edit, cx)) {
            cx.emit(event);
        }
    }

    /// Lets go of them if they are about something else with this data. Before the window gets it,
    /// so that what the hand has done until now still means the same.
    pub(in crate::effect_panel) fn check_numbers(&self, data: &PanelData, cx: &mut Context<Self>) {
        let Some((Family { own: Some(own), .. }, live)) = &self.family else {
            return;
        };
        let about = |data: &PanelData| (own.about)(&live.read(cx).shown_of(data));
        if about(&self.data) != about(data) {
            self.begin_anew(cx);
        }
    }

    /// The same for what is heard, because a curve can have moved what they are about.
    pub(in crate::effect_panel) fn check_heard(&self, news: &Numbers, cx: &mut Context<Self>) {
        let Some((Family { own: Some(own), .. }, live)) = &self.family else {
            return;
        };
        if self.numbers(cx).in_use() == [None; 2] {
            return;
        }
        let now = live.read(cx).shown();
        let mut heard = now.heard.clone();
        heard.extend(news);
        let mut next = live.read(cx).shown();
        next.heard = &heard;
        if (own.about)(&now) != (own.about)(&next) {
            self.begin_anew(cx);
        }
    }

    fn begin_anew(&self, cx: &mut Context<Self>) {
        self.give_up_numbers(cx);
        // The field of a typed value closes after this, and its number can only change then.
        let panel = cx.weak_entity();
        cx.defer(move |cx| {
            panel.update(cx, |panel, cx| panel.sync_numbers(cx)).ok();
        });
    }

    /// The song or what is open in the window can be different now. After `follow_family`.
    pub(in crate::effect_panel) fn sync_numbers(&self, cx: &mut App) {
        let Some(((family, live), numbers)) = self.family.as_ref().zip(self.numbers.as_ref())
        else {
            return;
        };
        let own = family.own.as_ref().expect("its numbers are here");
        let values = (own.values)(&live.read(cx).shown());
        numbers.update(cx, |numbers, cx| {
            if numbers.sync(&values, &BTreeSet::new()) {
                cx.notify();
            }
        });
    }
}
