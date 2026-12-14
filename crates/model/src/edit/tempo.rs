//! Where the tempo of the song changes, and how one leads to the next.

use super::finite;
use crate::{
    Automated, Bpm, ChangeKind, EditError, Editor, Field, ObjectId, Point, PointId, Ticks,
};

impl Editor {
    /// Changes the last tempo point at or before the playhead.
    pub fn set_tempo_at(&mut self, tick: Ticks, bpm: Bpm) -> Result<(), EditError> {
        let of = Automated::Tempo;
        let list = self.project.points(of);
        match list.iter().rev().find(|p| p.tick > 0 && p.tick <= tick) {
            Some(p) => self.change_points(
                of,
                &[Point {
                    value: bpm.get(),
                    ..*p
                }],
                "Change Tempo",
            ),
            None => self.set_bpm(bpm),
        }
    }

    /// None holds the value until the next point. Zero makes a linear ramp.
    pub fn bend_points(
        &mut self,
        of: Automated,
        ids: &[PointId],
        bend: Option<f64>,
    ) -> Result<(), EditError> {
        if of != Automated::Tempo {
            return Err(EditError::WrongKind(
                "choose tempo points to make a tempo ramp",
            ));
        }
        let bend = limited(bend)?;
        self.edit(ChangeKind::Edit, "Change Tempo Ramp", |editor| {
            for &id in ids {
                if crate::mixing::point(id, of, &editor.document).is_some()
                    && editor.project.bend(id) != bend
                {
                    editor.put(id, Field::BEND, bend);
                }
            }
            Ok(())
        })
    }

    /// The same for the tempo at the start of the song, which is not a point.
    pub fn bend_tempo_start(&mut self, bend: Option<f64>) -> Result<(), EditError> {
        let bend = limited(bend)?;
        self.edit(ChangeKind::Edit, "Change Tempo Ramp", |editor| {
            if editor.project.start_bend != bend {
                editor.put(ObjectId::PROJECT, Field::BEND, bend);
            }
            Ok(())
        })
    }

    /// Puts tempo changes in the place of those between the first and the last of
    /// them. Each has a time, a tempo and a bend as in [`Self::bend_points`]. One
    /// at zero becomes the tempo at the start of the song.
    pub fn write_tempo(
        &mut self,
        changes: &[(Ticks, Bpm, Option<f64>)],
    ) -> Result<Vec<PointId>, EditError> {
        let of = Automated::Tempo;
        self.edit(ChangeKind::Edit, "Write Tempo", |editor| {
            let first = changes.iter().map(|change| change.0).min();
            let last = changes.iter().map(|change| change.0).max();
            let (Some(first), Some(last)) = (first, last) else {
                return Ok(Vec::new());
            };
            editor.drop_points(of, |point| (first..=last).contains(&point.tick));
            let mut ids = Vec::new();
            for (tick, bpm, bend) in changes {
                let bend = limited(*bend)?;
                if *tick == 0 {
                    editor.put(ObjectId::PROJECT, Field::BPM, bpm.get());
                    editor.put(ObjectId::PROJECT, Field::BEND, bend);
                    continue;
                }
                let id = editor.put_point(of, *tick, bpm.get())?;
                if bend.is_some() {
                    editor.put(id, Field::BEND, bend);
                }
                ids.push(id);
            }
            Ok(ids)
        })
    }
}

fn limited(bend: Option<f64>) -> Result<Option<f64>, EditError> {
    Ok(bend
        .map(finite)
        .transpose()?
        .map(|bend| bend.clamp(-1., 1.)))
}
