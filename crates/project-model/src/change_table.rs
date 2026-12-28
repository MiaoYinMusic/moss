//! The document: a table of values in which the latest writer wins.

use std::collections::{BTreeMap, HashMap, hash_map};

use crate::change::Write;
use crate::project::value::Birth;
use crate::{Bend, Change, ChangeId, Field, FileHash, ObjectId, Ticks, Value};

/// What everybody who works on a project agrees about.
///
/// It maps `(object, field)` to a value. Where two changes wrote the same one,
/// the greater [`ChangeId`] wins. So the order in which changes arrive does not
/// matter, nor does it matter if one arrives twice. Nothing is ever removed,
/// and nothing here knows what the values mean. [`Project`](crate::Project)
/// makes sense of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Document {
    records: HashMap<ObjectId, Record>,
}

/// The values of one object, in no particular order.
#[derive(Clone, Debug, Default)]
pub(crate) struct Record {
    entries: Vec<(Field, Entry)>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub value: Value,
    /// The change that put the value here.
    pub stamp: ChangeId,
    /// The change that wrote the value for the first time.
    pub origin: ChangeId,
}

impl Document {
    /// Adds what `change` wrote, except where somebody has written later.
    pub fn merge(&mut self, change: &Change) {
        for write in &change.writes {
            self.write(write.object, write.field, write.entry(change.id));
        }
    }

    /// The same for one value, see [`crate::Project::refresh`]: what has changed is `touched`.
    /// Returns whether the object has become something else, so that all has to be looked at.
    pub(crate) fn merge_write(
        &mut self,
        id: ChangeId,
        write: &Write,
        touched: &mut Vec<ObjectId>,
    ) -> bool {
        let is_other = write.field == Field::BIRTH
            && self
                .entry(write.object, Field::BIRTH)
                .is_some_and(|old| old.value != write.value);
        let is_newer = self.write(write.object, write.field, write.entry(id));
        touched.extend(is_newer.then_some(write.object));
        is_newer && is_other
    }

    /// Whether the value has changed hands.
    pub(crate) fn write(&mut self, object: ObjectId, field: Field, entry: Entry) -> bool {
        let entries = &mut self.records.entry(object).or_default().entries;
        match entries.iter_mut().find(|(f, _)| *f == field) {
            Some((_, old)) if old.stamp > entry.stamp => return false,
            Some((_, old)) => *old = entry,
            None => entries.push((field, entry)),
        }
        true
    }

    /// Puts back what was there before a change that is not going to happen.
    pub(crate) fn restore(&mut self, object: ObjectId, field: Field, entry: Option<Entry>) {
        let hash_map::Entry::Occupied(mut record) = self.records.entry(object) else {
            return;
        };
        let entries = &mut record.get_mut().entries;
        entries.retain(|(f, _)| *f != field);
        entries.extend(entry.map(|entry| (field, entry)));
        if entries.is_empty() {
            record.remove();
        }
    }

    pub(crate) fn record(&self, object: ObjectId) -> Option<&Record> {
        self.records.get(&object)
    }

    pub(crate) fn entry(&self, object: ObjectId, field: Field) -> Option<&Entry> {
        self.record(object)?.entry(field)
    }

    /// The value, or [`Value::Unset`].
    pub(crate) fn value(&self, object: ObjectId, field: Field) -> &Value {
        self.entry(object, field)
            .map_or(&Value::Unset, |entry| &entry.value)
    }

    pub(crate) fn objects(&self) -> impl Iterator<Item = (ObjectId, &Record)> {
        self.records.iter().map(|(id, record)| (*id, record))
    }

    /// How many values it has.
    pub fn len(&self) -> usize {
        self.records.values().map(|r| r.entries.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

impl PartialEq for Record {
    fn eq(&self, other: &Self) -> bool {
        self.entries.len() == other.entries.len()
            && (self.entries.iter()).all(|(field, entry)| other.entry(*field) == Some(entry))
    }
}

impl Record {
    pub fn entry(&self, field: Field) -> Option<&Entry> {
        let mut entries = self.entries.iter();
        entries.find(|(f, _)| *f == field).map(|(_, entry)| entry)
    }

    pub fn entries(&self) -> impl Iterator<Item = (Field, &Entry)> {
        self.entries.iter().map(|(field, entry)| (*field, entry))
    }

    fn value(&self, field: Field) -> &Value {
        self.entry(field)
            .map_or(&Value::Unset, |entry| &entry.value)
    }

    /// `None` if the object has not arrived yet, or if only a newer version of
    /// Moss knows its kind.
    pub fn birth(&self) -> Option<&Birth> {
        match self.value(Field::BIRTH) {
            Value::Birth(birth) => Some(birth),
            _ => None,
        }
    }

    /// The change that created the object.
    pub fn created(&self) -> ChangeId {
        let birth = self.entry(Field::BIRTH);
        birth.map_or(ChangeId::NOBODY, |entry| entry.origin)
    }

    pub fn is_deleted(&self) -> bool {
        self.flag(Field::DELETED)
    }

    // A value of the wrong kind counts as not set.

    pub fn flag(&self, field: Field) -> bool {
        matches!(self.value(field), Value::Flag(true))
    }

    pub fn integer(&self, field: Field) -> Option<Ticks> {
        match self.value(field) {
            Value::Integer(value) => Some(*value),
            _ => None,
        }
    }

    pub fn number(&self, field: Field) -> Option<f64> {
        match self.value(field) {
            Value::Number(value) if value.is_finite() => Some(*value),
            _ => None,
        }
    }

    /// What no Moss has written yet counts as straight.
    pub fn bend(&self) -> Bend {
        let bend = self.number(Field::LINE_BEND);
        bend.and_then(Bend::new).unwrap_or_default()
    }

    pub fn text(&self, field: Field) -> &str {
        match self.value(field) {
            Value::Text(text) => text,
            _ => "",
        }
    }

    pub fn object(&self, field: Field) -> Option<ObjectId> {
        match self.value(field) {
            Value::Object(id) => Some(*id),
            _ => None,
        }
    }

    pub fn file(&self, field: Field) -> Option<FileHash> {
        match self.value(field) {
            Value::File(hash) => Some(*hash),
            _ => None,
        }
    }

    pub fn colour(&self) -> Option<u32> {
        (self.integer(Field::COLOUR)).and_then(|rgb| u32::try_from(rgb).ok())
    }

    /// The knobs of a built-in effect that somebody has turned.
    pub fn knobs(&self) -> BTreeMap<u16, f64> {
        let values = self.entries().filter_map(|(field, entry)| {
            let Value::Number(value) = entry.value else {
                return None;
            };
            let knob = field.as_parameter()?;
            value.is_finite().then_some((knob, value))
        });
        values.collect()
    }

    pub fn raw(&self, field: Field) -> &Value {
        self.value(field)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::change::Write;
    use crate::{Author, ChangeKind, PersonId};

    /// Change `time` of a session sets two values to its own time.
    fn change(time: u64, session: u64) -> Change {
        let author = Author {
            person: PersonId::from_raw(1),
            agent: None,
        };
        let id = ChangeId { time, session };
        let mut change = Change::new(id, author, ChangeKind::Edit, "");
        change.writes = [1, 1 + (time % 2) as u16]
            .map(|field| Write {
                object: ObjectId::from_raw(u128::from(time % 3)),
                field: Field(field),
                value: Value::Integer((time * 10 + session) as i64),
                origin: None,
            })
            .to_vec();
        change
    }

    fn merged<'a>(changes: impl IntoIterator<Item = &'a Change>) -> Document {
        let mut document = Document::default();
        changes
            .into_iter()
            .for_each(|change| document.merge(change));
        document
    }

    #[test]
    fn the_order_and_repetitions_do_not_matter() {
        let changes: Vec<_> = (1..40).map(|i| change(i / 2, i % 2)).collect();
        let expected = merged(&changes);
        assert_eq!(merged(changes.iter().rev()), expected);
        assert_eq!(merged(changes.iter().chain(&changes)), expected);
        let (odd, even): (Vec<_>, Vec<_>) = changes.iter().partition(|c| c.id.session == 1);
        assert_eq!(merged(even.into_iter().chain(odd)), expected);
    }

    #[test]
    fn the_later_one_wins_and_then_the_greater_session() {
        let newest = |changes: &[Change]| {
            let document = merged(changes);
            document
                .record(ObjectId::PROJECT)
                .and_then(|r| r.integer(Field(1)))
        };
        assert_eq!(newest(&[change(6, 1), change(3, 9)]), Some(61));
        assert_eq!(newest(&[change(6, 1), change(6, 2)]), Some(62));
        assert_eq!(newest(&[change(6, 2), change(6, 1)]), Some(62));
    }

    #[test]
    fn a_withdrawn_write_leaves_nothing_behind() {
        let mut document = merged(&[change(3, 1)]);
        let before = document.clone();
        let entry = document.entry(ObjectId::PROJECT, Field(1)).cloned();
        let newer = Entry {
            value: Value::Unset,
            stamp: ChangeId {
                time: 9,
                session: 1,
            },
            origin: ChangeId::NOBODY,
        };
        let new_object = ObjectId::from_raw(50);
        assert!(document.write(ObjectId::PROJECT, Field(1), newer.clone()));
        assert!(document.write(new_object, Field(1), newer));
        assert_ne!(document, before);
        document.restore(ObjectId::PROJECT, Field(1), entry);
        document.restore(new_object, Field(1), None);
        assert_eq!(document, before);
    }
}
