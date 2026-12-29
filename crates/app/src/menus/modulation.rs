//! What moves a knob of a Wave Synth, in the menu of that knob. It does all that a drag from a
//! source does.

use moss_project_model::{Automated, SlotId};
use moss_project_session::wave_synth::{Modulation, SOURCES, TARGETS, is_centred, modulations};

use super::mixing::further;
use super::*;
use crate::effect_panel::PanelEvent;
use crate::presenters::effects::Effects;
use crate::presenters::wave_synth::{FIRST_AMOUNT, amount_text, source_name};

/// One that changes a modulation.
fn change(label: impl Into<SharedString>, checked: bool, event: PanelEvent) -> Item {
    choice(label, checked, move |shell, cx| {
        shell.document.update(cx, |w, cx| {
            w.change(cx, |session| Effects::event(session, &event));
        });
    })
}

impl ProjectWindow {
    fn modulations_of(&self, slot: SlotId, target: usize, cx: &Context<Self>) -> Vec<Modulation> {
        let mut all = modulations(self.document.read(cx).project(), slot);
        all.retain(|m| m.target == target);
        all
    }

    fn name_of_source(&self, slot: SlotId, source: usize, cx: &Context<Self>) -> String {
        let slot = self.document.read(cx).project().slot(slot);
        slot.map_or_else(String::new, |slot| source_name(slot, source))
    }

    /// A section for each source that moves this knob, and one to add another.
    pub(super) fn modulation_items(&self, of: Automated, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let Automated::Knob(slot, id) = of else {
            return Vec::new();
        };
        let project = self.document.read(cx).project();
        let is_wave = (project.slot(slot))
            .is_some_and(|slot| moss_project_session::wave_synth::is_wave_synth(&slot.device));
        let target = TARGETS.iter().position(|target| *target == id);
        let Some(target) = target.filter(|_| is_wave) else {
            return Vec::new();
        };
        let of_source = |m: Modulation| {
            let source = m.source;
            let both = Modulation { both: !m.both, ..m };
            let via = match m.via {
                Some(via) => t!("Via: {name}", name = self.name_of_source(slot, via, cx)),
                None => t!("Via").into(),
            };
            let name = self.name_of_source(slot, source, cx);
            let popup = Popup::Via {
                slot,
                source,
                target,
            };
            let slot = slot.raw();
            vec![
                heading(format!("{name}   {}", amount_text(m.amount))),
                change(
                    t!("Both Directions"),
                    m.both,
                    PanelEvent::Assign {
                        slot,
                        modulation: both,
                    },
                ),
                further(via, false, popup),
                change(
                    t!("Remove"),
                    false,
                    PanelEvent::Unassign {
                        slot,
                        pair: (source, target),
                    },
                ),
            ]
        };
        let there = self.modulations_of(slot, target, cx).into_iter();
        let mut sections: Vec<_> = there.map(of_source).collect();
        let more = Popup::Modulate { slot, target };
        sections.push(vec![further(t!("Modulate With"), false, more)]);
        sections
    }

    /// The sources for a knob. One that moves it already goes away again.
    pub(super) fn source_items(
        &self,
        slot: SlotId,
        target: usize,
        cx: &Context<Self>,
    ) -> Vec<Vec<Item>> {
        let there = self.modulations_of(slot, target, cx);
        let item = |source: usize| {
            let is_there = there.iter().any(|m| m.source == source);
            let slot_id = slot.raw();
            let event = match is_there {
                true => PanelEvent::Unassign {
                    slot: slot_id,
                    pair: (source, target),
                },
                false => PanelEvent::Assign {
                    slot: slot_id,
                    modulation: Modulation {
                        source,
                        target,
                        amount: FIRST_AMOUNT,
                        both: is_centred(source),
                        via: None,
                    },
                },
            };
            change(self.name_of_source(slot, source, cx), is_there, event)
        };
        sections(item)
    }

    pub(super) fn via_items(
        &self,
        slot: SlotId,
        (source, target): (usize, usize),
        cx: &Context<Self>,
    ) -> Vec<Vec<Item>> {
        let there = self.modulations_of(slot, target, cx);
        let Some(now) = there.into_iter().find(|m| m.source == source) else {
            return Vec::new();
        };
        let to = |label: String, via| {
            let event = PanelEvent::Assign {
                slot: slot.raw(),
                modulation: Modulation { via, ..now },
            };
            change(label, now.via == via, event)
        };
        let mut all = vec![vec![to(t!("Off").into(), None)]];
        all.extend(sections(|via| {
            to(self.name_of_source(slot, via, cx), Some(via))
        }));
        all
    }
}

/// The envelopes, the LFOs, the macros and the others.
fn sections(item: impl Fn(usize) -> Item) -> Vec<Vec<Item>> {
    let parts = [0..3, 3..7, 7..11, 11..SOURCES.len()];
    parts.map(|part| part.map(&item).collect()).into()
}
