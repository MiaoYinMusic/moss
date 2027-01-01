//! Find which queued changes a listener needs for Main's playback tempo.

use std::collections::{HashMap, HashSet};

use crate::project::value::Birth;
use crate::{Automated, ChangeId, Document, Editor, Field, ObjectId, Project, Value};

pub(super) struct CheckedTempo {
    first: ChangeId,
    last: ChangeId,
    steps: usize,
    through: Option<ChangeId>,
}

impl Editor {
    /// The first queued edit through which a send gives Main its current tempo, if needed.
    pub fn outgoing_tempo(&mut self) -> Option<ChangeId> {
        if self.alternative() != ChangeId::MAIN {
            return None;
        }
        let (first, last) = (self.outgoing.first()?.id, self.outgoing.last()?.id);
        let steps = self.history.steps.len();
        if let Some(checked) = &self.outgoing_tempo
            && (checked.first, checked.last, checked.steps) == (first, last, steps)
        {
            return checked.through;
        }
        let through = self.tempo_through();
        self.outgoing_tempo = Some(CheckedTempo {
            first,
            last,
            steps,
            through,
        });
        through
    }

    fn tempo_through(&self) -> Option<ChangeId> {
        let steps = || {
            self.outgoing
                .iter()
                .filter_map(move |it| self.history.step(it.id))
        };
        let births: HashSet<_> = steps()
            .flat_map(|step| step.change.writes.iter().zip(&step.before))
            .filter(|(write, before)| {
                write.field == Field::BIRTH
                    && (tempo_point(&write.value)
                        || before.as_ref().is_some_and(|old| tempo_point(&old.value)))
            })
            .map(|(write, _)| write.object)
            .collect();
        let mut before = HashMap::new();
        let mut queued = Vec::new();
        for step in steps() {
            let mut writes = Vec::new();
            for (write, old) in step.change.writes.iter().zip(&step.before) {
                if tempo_field(write.object, write.field)
                    && (write.object == ObjectId::PROJECT
                        || births.contains(&write.object)
                        || tempo_point(self.document.value(write.object, Field::BIRTH)))
                {
                    before
                        .entry((write.object, write.field))
                        .or_insert_with(|| old.clone());
                    writes.push(write);
                }
            }
            if !writes.is_empty() {
                queued.push((step.change.id, writes));
            }
        }
        let first = self.history.place(queued.first()?.0)?;

        let points = self.project.points(Automated::Tempo);
        let objects: HashSet<_> = points
            .iter()
            .map(|point| point.id.0)
            .chain(before.keys().map(|&(object, _)| object))
            .chain(std::iter::once(ObjectId::PROJECT))
            .collect();
        let mut available = Document::default();
        for object in objects {
            if let Some(record) = self.document.record(object) {
                for (field, entry) in record
                    .entries()
                    .filter(|(field, _)| tempo_field(object, *field))
                {
                    available.write(object, field, entry.clone());
                }
            }
        }
        for (&(object, field), entry) in &before {
            available.restore(object, field, entry.clone());
        }
        // A received write can lose to an edit that is still here. It counts without that edit.
        let withheld: HashSet<_> = queued.iter().map(|(id, _)| *id).collect();
        for step in &self.history.steps[first..] {
            if !withheld.contains(&step.change.id) {
                for write in &step.change.writes {
                    if before.contains_key(&(write.object, write.field)) {
                        available.write(write.object, write.field, write.entry(step.change.id));
                    }
                }
            }
        }
        let tempo = self.project.tempo();
        if Project::of(&available).tempo() == tempo {
            return None;
        }
        let ((last, _), earlier) = queued.split_last()?;
        for (id, writes) in earlier {
            for write in writes {
                available.write(write.object, write.field, write.entry(*id));
            }
            if Project::of(&available).tempo() == tempo {
                return Some(*id);
            }
        }
        Some(*last)
    }
}

fn tempo_point(value: &Value) -> bool {
    matches!(
        value,
        Value::Birth(Birth::Point {
            of: Automated::Tempo,
            ..
        })
    )
}

fn tempo_field(object: ObjectId, field: Field) -> bool {
    if object == ObjectId::PROJECT {
        matches!(field, Field::BPM | Field::BEND)
    } else {
        matches!(
            field,
            Field::BIRTH | Field::DELETED | Field::START | Field::AMOUNT | Field::BEND
        )
    }
}
