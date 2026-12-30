//! Finds a loop in a sample, and the keys of several by their pitch. A thread listens to them,
//! and then the zones change in one step.

use std::{rc::Rc, sync::Arc};

use moss_project_model::{SlotId, Sound, Zone, ZoneId};
use moss_time_stretch::steady_pitch;

use super::background_task::Task;
use super::dropped_sample::tune;
use crate::sampler::{Loop, find_loop, steady_part};
use crate::{AgentEdit, SAMPLE_RATE, Session, SessionError};

/// Whoever wants to know asks [`SampleSearch::poll`] until there is an answer.
pub struct SampleSearch {
    task: Task<Found>,
    by: Option<AgentEdit>,
    _is_under_way: Rc<()>,
}

/// Each with the zone as it was then.
enum Found {
    Loop(ZoneId, Zone, Loop),
    Pitches(Vec<(ZoneId, Zone, Option<f64>)>),
}

impl Session {
    /// Gives a sample the longest loop that is hard to hear, in its steady part.
    pub fn find_loop(
        &self,
        id: ZoneId,
        by: Option<AgentEdit>,
    ) -> Result<SampleSearch, SessionError> {
        let zone = self.project().sound(id).ok_or_else(gone)?.zone;
        let samples = self.loaded(&zone)?;
        let task = Task::start(move |_| {
            let part = zone.start as usize..zone.end as usize;
            let found = steady_part(&samples, part).and_then(|steady| {
                // Two seconds say what its pitch is.
                let first = 2 * steady.start..2 * steady.end.min(steady.start + 96000);
                let cents = steady_pitch(&samples[first], |_| true);
                let hertz = cents.map(|cents| 440. * ((cents - 6900.) / 1200.).exp2());
                find_loop(&samples, steady, hertz.map(|hertz| SAMPLE_RATE / hertz))
            });
            let found = found.ok_or_else(|| {
                SessionError::say(
                    "This sample has no steady part for a loop. Set one by hand, or play it as One Shot.",
                )
            })?;
            Ok(Found::Loop(id, zone, found))
        });
        Ok(SampleSearch {
            task,
            by,
            _is_under_way: self.sounds.pending_file_jobs.clone(),
        })
    }

    /// Puts each sample that has a pitch on the key of that pitch. It plays as far as the
    /// middle between two of them. The others keep their keys. Recordings that take turns with
    /// one of them get into tune with it.
    pub fn map_by_pitch(
        &self,
        slot: SlotId,
        by: Option<AgentEdit>,
    ) -> Result<SampleSearch, SessionError> {
        let sounds = self.project().sounds_in_order(slot);
        let samples = sounds.map(|it| Ok((it.id, it.zone, self.loaded(&it.zone)?)));
        let samples = samples.collect::<Result<Vec<_>, SessionError>>()?;
        let task = Task::start(move |signals| {
            let count = samples.len() as f32;
            let of = |(i, (id, zone, samples)): (usize, (ZoneId, Zone, Arc<[f32]>))| {
                let part = &samples[2 * zone.start as usize..2 * zone.end as usize];
                let pitch = steady_pitch(part, |p| signals.report((i as f32 + p) / count));
                (id, zone, pitch)
            };
            Ok(Found::Pitches(
                samples.into_iter().enumerate().map(of).collect(),
            ))
        });
        Ok(SampleSearch {
            task,
            by,
            _is_under_way: self.sounds.pending_file_jobs.clone(),
        })
    }

    fn loaded(&self, zone: &Zone) -> Result<Arc<[f32]>, SessionError> {
        let samples = self.frames(zone.file);
        let samples = samples.filter(|samples| samples.len() as u64 >= 2 * zone.end);
        samples.ok_or_else(|| SessionError::say("Wait until the samples have loaded."))
    }
}

fn gone() -> SessionError {
    SessionError::say("Choose a sample that is still in the project.")
}

impl SampleSearch {
    pub fn progress(&self) -> f32 {
        self.task.progress()
    }

    /// Changes the zones when it is done. Do not ask again afterwards.
    pub fn poll(&self, session: &mut Session) -> Option<Result<(), SessionError>> {
        let found = self.task.poll()?;
        Some(found.and_then(|found| self.put(session, found)))
    }

    fn put(&self, session: &mut Session, found: Found) -> Result<(), SessionError> {
        let project = session.project();
        // What somebody has changed meanwhile, this did not hear.
        let is_as_heard = |id, heard: &Zone| {
            let now = project.zone(id).map(|(_, zone)| *zone);
            now.is_some_and(|now| {
                (now.file, now.start, now.end) == (heard.file, heard.start, heard.end)
            })
        };
        let (label, zones, looped) = match found {
            Found::Loop(id, heard, found) => {
                if !is_as_heard(id, &heard) {
                    return Err(gone());
                }
                let zone = Zone {
                    sustain: Some((found.start, found.end)),
                    crossfade: found.fade,
                    ..*project.zone(id).ok_or_else(gone)?.1
                };
                ("Find Loop", vec![(id, zone)], Some(id))
            }
            Found::Pitches(all) => {
                let heard = (all.into_iter())
                    .filter(|(id, heard, _)| is_as_heard(*id, heard))
                    .filter_map(|(id, _, cents)| Some((project.sound(id)?, cents?)));
                let (firsts, turns): (Vec<_>, Vec<_>) =
                    heard.partition(|(sound, _)| sound.turn_of.is_none());
                let mut zones: Vec<_> = (firsts.into_iter())
                    .map(|(Sound { id, mut zone, .. }, cents)| {
                        tune(&mut zone, cents);
                        (id, zone)
                    })
                    .collect();
                if zones.is_empty() {
                    return Err(SessionError::say(
                        "None of these samples stays on one pitch. Map them by hand.",
                    ));
                }
                let roots: Vec<_> = zones.iter().map(|(_, zone)| zone.root).collect();
                for (_, zone) in &mut zones {
                    zone.keys = keys_of(zone.root, &roots);
                }
                let in_tune = |(turn, cents): &(Sound, f64)| {
                    let first = zones.iter().find(|(id, _)| Some(*id) == turn.turn_of)?;
                    let zone = Zone {
                        cents: f64::from(first.1.root) * 100. - cents,
                        ..turn.zone
                    };
                    // Further away it is another sound.
                    zone.valid().then_some((turn.id, zone))
                };
                let turns: Vec<_> = turns.iter().filter_map(in_tune).collect();
                zones.extend(turns);
                ("Map by Pitch", zones, None)
            }
        };
        let editor = &mut session.core.editor;
        crate::session::job_edit(editor, self.by.as_ref(), label, |e| {
            for (id, zone) in zones {
                e.change_zone(id, zone)?;
            }
            match looped {
                // Its fade was heard around a loop of its whole length.
                Some(id) if e.project().sound(id).is_some_and(|it| it.release.is_none()) => {
                    e.set_loop_release(id, true)
                }
                _ => Ok(()),
            }
        })?;
        Ok(())
    }
}

/// From the middle between a root and the one below it to the middle above it.
fn keys_of(root: u8, roots: &[u8]) -> (u8, u8) {
    let middle = |a: u8, b: u8| ((u16::from(a) + u16::from(b)) / 2) as u8;
    let below = roots.iter().copied().filter(|other| *other < root).max();
    let above = roots.iter().copied().filter(|other| *other > root).min();
    (
        below.map_or(0, |below| middle(below, root) + 1),
        above.map_or(127, |above| middle(root, above)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_meet_in_the_middle_between_two_roots() {
        let roots = [48, 60, 61, 72];
        let keys = roots.map(|root| keys_of(root, &roots));
        assert_eq!(keys, [(0, 54), (55, 60), (61, 66), (67, 127)]);
        // Two layers of one root have the same keys.
        assert_eq!(keys_of(60, &[60, 60]), (0, 127));
    }
}
