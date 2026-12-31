//! Whose hand is on a number: here, or that of somebody else who works on the same song.
use super::*;
use gpui::{FontWeight, SharedString, Stateful, rgb};

impl Parameters {
    /// What somebody here pulls, types or chooses from a list: one number, or the first two of a
    /// grip. They stay the same from the press until it is over, whatever it has turned by then.
    /// Whoever goes to another app and leaves a list open has nothing in the hand.
    pub fn in_use(&self) -> [Option<u16>; 2] {
        if let Some(drag) = &self.drag {
            return drag.both;
        }
        let typed = self.edit.as_ref().map(|edit| edit.id);
        let list = self.choices.as_ref().filter(|_| !self.is_away);
        let chosen = list.and_then(|choices| match choices.of {
            Of::Knob(id) => Some(id),
            Of::Own(_) => None,
        });
        // A field can also stand for something else, such as a name.
        let id = typed.or(chosen);
        [id.filter(|id| self.values.contains_key(id)), None]
    }

    /// Who else has it in the hand.
    pub fn hand(&self, id: u16) -> Option<&SharedString> {
        self.note(id)?.hand.as_ref()
    }

    /// Their name, to stand beside the number.
    pub fn hand_tag(&self, id: u16) -> Option<Div> {
        let name = self.hand(id)?.clone();
        let tag = div().debug_selector(move || format!("hand-{id}"));
        Some(
            tag.max_w(px(56.))
                .flex_none()
                .truncate()
                .px(px(3.))
                .rounded(px(5.))
                .text_size(px(11.))
                .line_height(px(14.))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(0x151219))
                .bg(theme::other_hand())
                .child(name),
        )
    }

    /// The same over the upper right corner of what it is put into, so far above it. The name has
    /// its room even if that is a point of a picture.
    pub fn hand_over_corner(&self, id: u16, above: f32) -> Option<Div> {
        let room = div().absolute().top(px(-above)).right(px(-3.)).w(px(60.));
        Some(room.flex().justify_end().child(self.hand_tag(id)?))
    }

    /// The numbers that `draw` has a control for. Nothing of it is seen.
    pub fn drawn_by(&self, draw: impl FnOnce()) -> BTreeSet<u16> {
        // Where a field can be is said by what one sees.
        let fields = self.stops.fields.take();
        self.asked.replace(Some(BTreeSet::new()));
        draw();
        self.stops.fields.replace(fields);
        self.asked.take().unwrap_or_default()
    }

    /// Whether somebody only wants to know what would be drawn.
    pub fn is_asked(&self) -> bool {
        self.asked.borrow().is_some()
    }

    /// For a window whose controls have no look of their own for the hand of somebody else: each
    /// of them gets a frame and the name.
    pub fn set_framed(&mut self) {
        self.is_framed = true;
    }

    /// `ids` are those that this control turns. The name stands over the corner on the right,
    /// where words are rare, and leaves a grip free, which can be a point of a picture.
    pub(super) fn framed(
        &self,
        control: Stateful<Div>,
        ids: &[u16],
        is_grip: bool,
    ) -> Stateful<Div> {
        let held = ids.iter().find(|&&id| self.hand(id).is_some());
        let above = if is_grip { 13. } else { 8. };
        let Some(tag) = held
            .filter(|_| self.is_framed)
            .and_then(|&id| self.hand_over_corner(id, above))
        else {
            return control;
        };
        let frame = div()
            .absolute()
            .inset_0()
            .border(px(1.5))
            .border_color(theme::other_hand())
            .rounded(px(if is_grip { 8. } else { 5. }));
        control.child(frame).child(tag)
    }
}
