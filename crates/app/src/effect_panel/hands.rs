//! Whose hand is on which number, for every window at once: what the person here holds, for the
//! others, and what they hold.

use super::*;
use family::own::{Own, Turned};
use gpui::SharedString;

/// What the others hold: the device and the number, each with the name to show.
pub type Hands = BTreeMap<(u128, u16), SharedString>;

/// The numbers of a device that one hand holds.
pub type Held = [Option<u16>; 2];

/// What a panel knows of hands.
#[derive(Default)]
pub(super) struct AtNumbers {
    /// What was held or turned last here, and whether nobody has taken it yet.
    last: Held,
    is_new: bool,
    /// What the others hold of this device.
    others: BTreeMap<u16, SharedString>,
}

fn both(ids: impl IntoIterator<Item = u16>) -> Held {
    let mut ids = ids.into_iter();
    [ids.next(), ids.next()]
}

fn is_some(held: &Held) -> bool {
    held[0].is_some()
}

impl Panels {
    /// What the person here holds now, or has done since the last call, however quickly.
    pub fn take_held(&mut self, cx: &mut App) -> Option<(u128, Held)> {
        let mut held = None;
        for window in self.stack.iter().rev() {
            let own = window.panel.update(cx, |panel, cx| panel.take_held(cx));
            held = held.or(own.map(|own| (window.slot, own)));
        }
        held
    }

    /// Draws only the windows where it says something else than before.
    pub fn set_hands(&mut self, hands: Hands, cx: &mut App) {
        if self.hands != hands {
            self.hands = hands;
            for window in &self.stack {
                self.show_hands(window, cx);
            }
        }
    }

    pub(super) fn show_hands(&self, window: &Floating, cx: &mut App) {
        let of_device = (window.slot, 0)..=(window.slot, u16::MAX);
        let others = self.hands.range(of_device);
        let others = others.map(|((_, id), name)| (*id, name.clone())).collect();
        window.panel.update(cx, |panel, cx| {
            if panel.at_numbers.others != others {
                panel.at_numbers.others = others;
                panel.follow_notes(cx);
                cx.notify();
            }
        });
    }
}

impl Panel {
    /// All that somebody can turn here: the numbers of the device, those of `Family::own`, and the
    /// amounts of the Wave Synth.
    pub(super) fn all_sets(&self) -> impl Iterator<Item = &Entity<Parameters>> {
        self.sets().chain(&self.amounts)
    }

    /// Somebody here has taken or turned something of this set. In between, nothing may get lost:
    /// a click is over before the next look at it.
    pub(super) fn touch(&mut self, set: &Entity<Parameters>, edit: Option<&Edit>, cx: &App) {
        let turned = match edit {
            Some(Edit::Turn { values, .. }) => both(values.iter().map(|(id, _)| *id)),
            Some(Edit::Reset(ids)) => both(ids.iter().copied()),
            Some(Edit::LetGo(_) | Edit::Menu { .. }) => return,
            None => set.read(cx).in_use(),
        };
        let held = self.of_device(set, turned, cx);
        // A grip that has turned one of its two numbers is still the same grip.
        let last = self.at_numbers.last;
        let is_part = held.iter().flatten().all(|id| last.contains(&Some(*id)));
        if is_some(&held) {
            if !is_part {
                self.at_numbers.last = held;
            }
            self.at_numbers.is_new = true;
        }
    }

    fn take_held(&mut self, cx: &App) -> Option<Held> {
        let is_new = std::mem::take(&mut self.at_numbers.is_new);
        let now = (self.all_sets())
            .map(|set| self.of_device(set, set.read(cx).in_use(), cx))
            .find(is_some);
        // What was held before says nothing about the next one.
        self.at_numbers.last = now
            .or(is_new.then_some(self.at_numbers.last))
            .unwrap_or_default();
        Some(self.at_numbers.last).filter(is_some)
    }

    /// Everybody knows only the numbers of the device, so an own one stands for the knobs that it
    /// turns.
    fn of_device(&self, set: &Entity<Parameters>, held: Held, cx: &App) -> Held {
        match self.numbers.as_ref() == Some(set) {
            true => both(
                held.into_iter()
                    .flatten()
                    .flat_map(|id| self.knobs_of(id, cx)),
            ),
            false => held,
        }
    }

    /// The knobs that this number of `Family::own` turns.
    fn knobs_of(&self, id: u16, cx: &App) -> Vec<u16> {
        let own = self
            .family
            .as_ref()
            .and_then(|(family, live)| Some((family.own.as_ref()?, live)));
        let Some((own, live)) = own else {
            return Vec::new();
        };
        own.knobs_of(id, self.numbers(cx).values(), &live.read(cx).shown())
    }

    /// Whose hand each number of this set has. One's own hand wins.
    pub(super) fn hands_of(&self, set: &Entity<Parameters>, cx: &App) -> Vec<(u16, SharedString)> {
        let others = &self.at_numbers.others;
        if others.is_empty() {
            return Vec::new();
        }
        let in_use = set.read(cx).in_use();
        let name = |id: u16| match self.numbers.as_ref() == Some(set) {
            true => self.knobs_of(id, cx).iter().find_map(|id| others.get(id)),
            false => others.get(&id),
        };
        let ids = set.read(cx).values().keys().copied();
        let ids = ids.filter(|id| !in_use.contains(&Some(*id)));
        ids.filter_map(|id| Some((id, name(id)?.clone()))).collect()
    }
}

impl Own {
    fn knobs_of(
        &self,
        id: u16,
        numbers: &BTreeMap<u16, f64>,
        shown: &family::live::Shown,
    ) -> Vec<u16> {
        let parameter = (self.parameters)()
            .iter()
            .find(|parameter| parameter.id == id);
        let Some(parameter) = parameter else {
            return Vec::new();
        };
        let at = |unit: f64| {
            let to = match parameter.items() {
                Some(items) => parameter.value_of((unit * (items.len() - 1) as f64) as usize),
                None => parameter.from_unit(unit),
            };
            let mut numbers = numbers.clone();
            numbers.insert(id, to);
            match (self.turn)(&numbers, shown) {
                Turned::Knobs(knobs) => knobs,
                // They are notes, and no number of the device.
                Turned::Chord(..) => Vec::new(),
            }
        };
        let (low, high) = (at(0.), at(1.));
        let knobs = low.iter().filter(|knob| !high.contains(knob));
        knobs.map(|(id, _)| *id).collect()
    }
}
