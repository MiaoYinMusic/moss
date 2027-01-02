//! Parameter details supplied by the window.
use super::*;
use gpui::SharedString;

type Read = dyn Fn(&str) -> Option<f64>;

#[derive(Clone, Default)]
pub struct Note {
    /// Why it has no effect now, in the language of the window.
    pub quiet: Option<&'static str>,
    /// Somebody else has it in the hand: their name.
    pub hand: Option<SharedString>,
    /// What the window calls it where the whole name is too long, such as "Low Cut" for
    /// "Detector Low Cut". A reader and the tip say the whole one.
    pub name: Option<&'static str>,
    /// What it is called here, also for a reader and in the tip, where the window says something
    /// else of it than the song keeps, such as the seconds of High Decay for the per cent of
    /// Damping.
    pub whole_name: Option<&'static str>,
    /// Say the parameter's group as part of its name.
    pub grouped: bool,
    /// Instead of the value of the table, such as "1/8 D" or "Off".
    pub says: Option<String>,
    /// Smaller behind the value, such as the "375 ms" of "1/8 D".
    pub also: Option<String>,
    /// What the pointer learns there, unless `quiet` says why the control has no effect.
    pub tip: Option<String>,
    /// Reads a typed value before the table does.
    pub typed: Option<Rc<Read>>,
    /// Up makes it smaller, and the ring runs the other way round.
    pub turned: bool,
    /// For the list of a choice.
    pub lines: Lines,
    /// How far one arrow turns it, where its range says nothing about that, such as a place in a
    /// file. The wheel turns it as far for each point.
    pub step: Option<OwnStep>,
    /// The thing this number edits only takes whole values.
    pub whole: bool,
    /// Where a number of the window itself goes back to, if that is not the same for each thing
    /// that it can stand for, such as the end of a file.
    pub usual: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OwnStep {
    pub plain: f64,
    /// With Shift.
    pub fine: f64,
}

impl Note {
    fn same_picture(&self, other: &Self) -> bool {
        self.quiet == other.quiet
            && self.hand == other.hand
            && self.name == other.name
            && self.whole_name == other.whole_name
            && self.grouped == other.grouped
            && self.says == other.says
            && self.also == other.also
            && self.tip == other.tip
            && self.turned == other.turned
            && match (&self.lines, &other.lines) {
                (Lines::Groups(before), Lines::Groups(after)) => before == after,
                _ => std::mem::discriminant(&self.lines) == std::mem::discriminant(&other.lines),
            }
    }
}

impl Parameters {
    /// Returns true when the controls look different with them.
    pub fn set_notes(&mut self, notes: BTreeMap<u16, Note>) -> bool {
        let empty = Note::default();
        let changed = self.notes.keys().chain(notes.keys()).any(|id| {
            !self
                .notes
                .get(id)
                .unwrap_or(&empty)
                .same_picture(notes.get(id).unwrap_or(&empty))
        });
        self.notes = notes;
        changed
    }

    pub fn note(&self, id: u16) -> Option<&Note> {
        self.notes.get(&id)
    }

    /// The name as shown in the panel.
    pub fn name(&self, id: u16) -> &'static str {
        self.note(id)
            .and_then(|note| note.name.or(note.whole_name))
            .unwrap_or_else(|| name_of(self.parameter(id)))
    }

    /// The name for a reader and for the tip.
    pub fn whole_name(&self, id: u16) -> SharedString {
        let p = self.parameter(id);
        let note = self.note(id);
        let name = note
            .and_then(|note| note.whole_name)
            .unwrap_or_else(|| name_of(p));
        if !p.group.is_empty() && note.is_some_and(|note| note.grouped) {
            let group = crate::words::text("", p.group);
            crate::t!("{group} {name}", group, name).into()
        } else {
            name.into()
        }
    }

    /// The sign of the item that is chosen now, for a field that shows it.
    pub fn sign(&self, id: u16) -> Option<Div> {
        let Lines::Signs(sign) = &self.note(id)?.lines else {
            return None;
        };
        Some(sign(self.parameter(id).item(self.value(id))))
    }

    /// The value with what stands behind it.
    pub(super) fn spoken(&self, id: u16) -> String {
        let also = self.note(id).and_then(|note| note.also.as_deref());
        match also {
            Some(also) => format!("{} {also}", self.says(id)),
            None => self.says(id),
        }
    }

    /// The value as shown in the panel.
    pub fn says(&self, id: u16) -> String {
        let p = self.parameter(id);
        self.note(id)
            .and_then(|note| note.says.clone())
            .unwrap_or_else(|| value_of(p, self.value(id)))
    }

    pub(super) fn read_value(&self, id: u16, text: &str) -> Option<f64> {
        let p = self.parameter(id);
        let value = self
            .note(id)
            .and_then(|note| note.typed.as_ref())
            .and_then(|parse| parse(text))
            .or_else(|| super::text::typed(p, text))?;
        Some(self.rounded(id, p.clamp(value)))
    }

    pub(super) fn direction(&self, id: u16) -> i8 {
        if self.note(id).is_some_and(|note| note.turned) {
            -1
        } else {
            1
        }
    }

    /// Where the ring stands, from 0 at its left end to 1 at its right end.
    pub fn unit(&self, id: u16) -> f32 {
        ring_unit(self.parameter(id), self.value(id), self.direction(id) < 0)
    }

    /// What the pointer learns at a control that turns these: what the window says of it, and then
    /// why it has no effect, or else what its note adds.
    pub(super) fn hint(&self, own: Option<String>, ids: &[u16]) -> Option<String> {
        let notes = || ids.iter().filter_map(|&id| self.note(id));
        let quiet = notes().find_map(|note| note.quiet.map(str::to_owned));
        let more = quiet.or_else(|| notes().find_map(|note| note.tip.clone()));
        match (own, more) {
            (Some(own), Some(more)) => Some(format!("{own} · {more}")),
            (own, more) => own.or(more),
        }
    }

    /// What a screen reader says of the control for these numbers besides its value. Of a grip that
    /// turns two, somebody else can hold either.
    pub fn description(&self, ids: &[u16]) -> Option<String> {
        let id = *ids.first()?;
        let mut words = Vec::new();
        words.extend(self.hint(None, &[id]));
        if self.automated.contains(&id) {
            words.push(crate::t!("Automated").into());
        }
        if let Some(who) = ids.iter().find_map(|&id| self.hand(id)) {
            words.push(crate::t!("{who} is turning this control", who));
        }
        (!words.is_empty()).then(|| words.join(crate::t!(", " as list)))
    }
}

pub(super) fn ring_unit(p: &Parameter, value: f64, turned: bool) -> f32 {
    let unit = p.items().map_or_else(
        || p.to_unit(value),
        |items| (p.item(value) as f64 / (items.len() - 1) as f64).min(1.),
    ) as f32;
    if turned { 1. - unit } else { unit }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_place_runs_backwards_and_ends_at_the_last_known_item() {
        static MODE: Parameter = moss_sound_kit::list(3, "Mode", &["A", "B", "C"], 128, 1.);
        let place = Place {
            bounds: Bounds::default(),
            parameter: &MODE,
            turned: true,
        };
        assert_eq!(place.unit(0.), 1.);
        assert_eq!(place.unit(1.), 0.5);
        assert_eq!(place.unit(2.), 0.);
        assert_eq!(place.unit(75.), 0.);
    }
}
