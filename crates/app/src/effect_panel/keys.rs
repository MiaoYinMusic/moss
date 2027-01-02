//! Which of the floating panel's controls takes a key.

use super::*;
use crate::widgets::parameters::Press;

/// Whether Tab goes to the stop before, as with Shift. `None` for all other keys.
pub(super) fn goes_back(event: &KeyDownEvent) -> Option<bool> {
    let key = &event.keystroke;
    let mut other = key.modifiers;
    other.shift = false;
    (key.key == "tab" && !other.modified()).then_some(key.modifiers.shift)
}

impl Panels {
    /// Whether the last press was in a panel whose open page takes the plain keys.
    pub fn takes_keys(&self, cx: &App) -> bool {
        let front = self.front_in_hand();
        front.is_some_and(|front| front.panel.read(cx).takes_keys())
    }

    /// Returns false if the key is for somebody else.
    pub fn page_key(
        &self,
        event: &KeyDownEvent,
        is_typing: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let front = self.front_in_hand().map(|front| front.panel.clone());
        let press =
            |p: &mut Panel, cx: &mut Context<Panel>| p.page_key(event, is_typing, window, cx);
        front.is_some_and(|panel| panel.update(cx, press))
    }

    /// Gives up one thing in the panel that has the keys.
    pub fn escape(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(front) = self.front_in_hand() else {
            return false;
        };
        let (slot, panel) = (front.slot, front.panel.clone());
        if panel.update(cx, Panel::escape) {
            return true;
        }
        let p = panel.read(cx);
        if p.is_wave() || p.family.is_some() {
            self.close(slot, cx);
            return true;
        }
        false
    }
}

impl Panel {
    fn takes_keys(&self) -> bool {
        self.is_browsing() || self.layers.has_card() || self.wave.takes_keys()
    }

    fn page_key(
        &mut self,
        event: &KeyDownEvent,
        is_typing: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // One hand at a time: an arrow would load a preset over what the hand pulls.
        let is_held = |params: &Entity<Parameters>| params.read(cx).in_hand().is_some();
        if self.sets().any(is_held)
            || self.amounts.as_ref().is_some_and(is_held)
            || self.gesture.is_some()
        {
            return Press::of(event, cx).is_some();
        }
        if !is_typing && let Some(is_taken) = self.card_key(event, w, cx) {
            return is_taken;
        }
        let key = &event.keystroke;
        if self.family.is_some()
            && !self.is_wave()
            && let Some(back) = goes_back(event)
            && (!is_typing || self.browser.has_focus(w, cx))
        {
            return self.tab_in_form(back, w, cx) || {
                let search = self.browser.search_focus(cx);
                let sets: Vec<_> = self.sets().collect();
                Parameters::tab_with(&sets, search.as_ref(), back, w, cx)
            };
        }
        if is_typing {
            let is_free = matches!(key.key.as_str(), "up" | "down") && !key.modifiers.modified();
            return is_free && self.browser.has_focus(w, cx) && self.preset_key(event, w, cx);
        }
        // The Wave Synth can change tabs even while the browser is open.
        if self.is_wave() {
            return self.wave_key(event, w, cx);
        }
        // A control with the focus comes before the list, and Return presses the button that Tab
        // has reached.
        if self.family.is_some() {
            if self.sets().any(|set| set.read(cx).reads_own_keys(w)) {
                return false;
            }
            if (self.sets()).any(|set| set.update(cx, |p, cx| p.key(event, w, cx))) {
                return true;
            }
            let is_press = matches!(Press::of(event, cx), Some(Press::Click));
            // After a click nobody sees that the pads have the keys, so Return is not for them.
            let has_button =
                |set: &Parameters, w: &Window| set.has_focus(w) && !set.has_lent_keys(w);
            if is_press && self.sets().any(|set| has_button(set.read(cx), w)) {
                return false;
            }
        }
        self.is_browsing()
            && !sampler::zone::rows_have_focus(self, w, cx)
            && !(matches!(key.key.as_str(), "left" | "right")
                && w.context_stack()
                    .iter()
                    .any(|it| it.contains("PanelArrows")))
            && self.preset_key(event, w, cx)
    }

    pub(super) fn escape(&mut self, cx: &mut Context<Self>) -> bool {
        if (self.sets()).any(|set| set.update(cx, Parameters::escape))
            || self
                .amounts
                .as_ref()
                .is_some_and(|p| p.update(cx, Parameters::escape))
        {
            return true;
        }
        let is_wave = self.is_wave();
        if is_wave
            && (self
                .rings
                .as_ref()
                .is_some_and(|rings| rings.update(cx, |rings, cx| rings.put_back(cx)))
                || self.put_effect_back(cx))
        {
            return true;
        }
        if self.let_go(false, cx) {
            return true;
        }
        if self.close_card(false, cx) {
            return true;
        }
        if (is_wave || self.family.is_some()) && self.leave_presets(cx) {
            return true;
        }
        if self.open.part.is_some() {
            self.show(
                family::Open {
                    part: None,
                    ..self.open
                },
                cx,
            );
            return true;
        }
        if self.open.page != 0 {
            self.show(
                family::Open {
                    page: 0,
                    ..self.open
                },
                cx,
            );
            return true;
        }
        is_wave && self.close_part(cx)
    }
}
