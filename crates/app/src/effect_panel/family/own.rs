//! A second small set of numbers in a window. They are no knobs of the device: the voices of one
//! key, or a menu that stands for two parameters. They get the hand, the wheel, the keys, the
//! typed value and the focus of the others.

use super::*;
use moss_project_model::{Zone, ZoneId};

type Numbers = BTreeMap<u16, f64>;

pub(in crate::effect_panel) struct Own {
    /// Their ids are none of the device. `Shown::values` and the notes have them too.
    pub parameters: fn() -> &'static [Parameter],
    /// Where they stand, made of what the song has.
    pub values: fn(&Shown) -> Numbers,
    /// What it means for the song that a hand has left them like this. `Shown` has what they leave
    /// out, such as the rest of the thing that is open.
    pub turn: fn(&Numbers, &Shown) -> Turned,
}

#[cfg_attr(all(not(test), feature = "capture"), expect(dead_code))]
pub(in crate::effect_panel) enum Turned {
    /// These knobs of the device, which one hears while the hand still turns.
    Knobs(Vec<(u16, f64)>),
    /// This key plays these notes, as soon as the hand lets go.
    Chord(u8, Vec<u8>),
    /// This sample is so now, which one hears while the hand still turns.
    Zone(ZoneId, Zone),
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
            let mut numbers = Parameters::new((own.parameters)(), None, cx);
            if is_whole {
                numbers.set_whole();
            }
            // So that a list opens at its field.
            numbers.say_places();
            numbers
        });
        cx.subscribe(&numbers, |panel, set, edit: &Edit, cx| {
            panel.touch(&set, Some(edit), cx);
            if let Some(event) = panel.number_event(edit, cx) {
                cx.emit(event);
            }
        })
        .detach();
        cx.observe(&numbers, |panel, set, cx| {
            panel.touch(&set, None, cx);
            panel.follow_family(cx);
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
        let finished = match edit {
            Edit::Turn { finished, .. } => *finished,
            Edit::Reset(_) => true,
            Edit::LetGo(_) => false,
            Edit::Menu { .. } => return None,
        };
        let slot = self.data.slot;
        match (own.turn)(self.numbers(cx).values(), &live.read(cx).shown()) {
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
            Turned::Once(event) => finished.then_some(event),
        }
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
        self.number_event(&edit, cx)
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
