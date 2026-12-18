//! Where the tempo of the song changes, and how one leads to the next.

use std::collections::BTreeSet;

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

    /// Changes this tempo point. `None` is the tempo at the start of the song.
    pub fn set_tempo_of(&mut self, id: Option<PointId>, bpm: Bpm) -> Result<(), EditError> {
        let Some(id) = id else {
            return self.set_bpm(bpm);
        };
        let of = Automated::Tempo;
        let points = self.project.points(of);
        let Some(point) = points.iter().find(|it| it.id == id) else {
            return Err(EditError::Impossible(
                "This change of the tempo is gone. Select another one.",
            ));
        };
        let value = bpm.get();
        self.change_points(of, &[Point { value, ..*point }], "Change Tempo")
    }

    /// A new tempo from here on. A ramp that leads past `tick` goes through it, and
    /// keeps its course if `bpm` is `None`. Returns `None` for the start of the song.
    pub fn add_tempo_point(
        &mut self,
        tick: Ticks,
        bpm: Option<Bpm>,
    ) -> Result<Option<PointId>, EditError> {
        self.edit(ChangeKind::Edit, "New Tempo Point", |editor| {
            let before = editor.project.tempo_point_at(tick);
            let bpm = bpm.unwrap_or_else(|| editor.project.tempo().bpm_at(tick as f64));
            if before.tick == tick {
                editor.set_tempo_of(before.id, bpm)?;
                return Ok(before.id);
            }
            let [first, second] = editor.project.ramp_split_at(tick);
            editor.put_bend(before.id, first);
            let id = editor.put_point(Automated::Tempo, tick, bpm.get())?;
            editor.put_bend(Some(id), second);
            Ok(Some(id))
        })
    }

    fn put_bend(&mut self, id: Option<PointId>, bend: Option<f64>) {
        match id {
            Some(id) => self.put(id, Field::BEND, bend),
            None => self.put(ObjectId::PROJECT, Field::BEND, bend),
        }
    }

    /// Deletes tempo points. If a ramp led to them and nothing comes after it now, it
    /// is gone too, and does not come back with the next point.
    pub(super) fn drop_tempo(&mut self, goes: impl Fn(&Point) -> bool) {
        let points = self.project.points(Automated::Tempo);
        let ids: BTreeSet<_> = points
            .iter()
            .filter(|it| goes(it))
            .map(|it| it.id)
            .collect();
        let is_gone = |id: Option<PointId>| id.is_some_and(|id| ids.contains(&id));
        let mut rest = self.project.tempo_points().collect::<Vec<_>>();
        let last = rest.last().map(|it| it.id);
        rest.retain(|it| !is_gone(it.id));
        self.drop_points(Automated::Tempo, goes);
        if let Some(new) = rest.last()
            && last != Some(new.id)
            && new.bend.is_some()
        {
            self.put_bend(new.id, None);
        }
    }

    /// Takes all changes of the tempo at `tick` and later away. What is before them
    /// sounds as it did.
    pub fn clear_tempo_from(&mut self, tick: Ticks) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Delete Tempo Changes", |editor| {
            let before = editor
                .project
                .tempo_points()
                .take_while(|it| it.tick < tick);
            let before = before.last().map_or((None, 0), |it| (it.id, it.tick));
            let is_cut = (editor.project).has_tempo_ramp(&(tick..tick.saturating_add(1)));
            let tempo = editor.project.tempo().clone();
            editor.drop_points(Automated::Tempo, |point| point.tick >= tick);
            if tick <= 0 || is_cut {
                editor.put_bend(before.0, None);
                editor.tempo_steps(&tempo, before.1, tick, 0)?;
            }
            Ok(())
        })
    }

    /// `None` holds the value until the next point. Zero makes a linear ramp. The last
    /// point can have one too: it leads to what is added after it.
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
                if crate::project::mixing::point(id, of, &editor.document).is_some()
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
            editor.note_mix(crate::change::MixEdit::Ride(
                of,
                first..last.saturating_add(1),
            ));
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
